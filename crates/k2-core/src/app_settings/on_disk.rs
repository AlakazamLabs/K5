//! The settings file as it stands, and saving over it. A save starts from
//! what the file says, never from a guess: while it is damaged or can't be
//! read nothing is saved, and a field that doesn't fit its type keeps its
//! text until somebody sets it. Only [`super::reset`] goes past a damaged
//! file, and keeps that one beside it.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind::NotFound;
use std::path::{Path, PathBuf};

use k2_client::settings_fields::{field_by_field, find, set};
use parking_lot::Mutex;
use serde_json::{Map, Value};

use super::{deep_merge, env_truthy, normalize_legacy_apps, settings_file, write_settings_file, AppSettings};

/// What a refused save says to anybody: nothing about the file.
pub const CANT_SAVE: &str = "Settings can't be saved just now. This server's owner can fix it.";

/// The settings read from the file, and its fields that aren't used: where
/// they are and what is in them.
#[derive(Clone)]
pub(super) struct Read {
    pub settings: AppSettings,
    unused: Vec<(Vec<String>, Value)>,
}

enum Disk {
    /// The settings, and the file's bytes.
    Good(Box<Read>, Vec<u8>),
    Missing,
    /// It was read and isn't settings (an empty one too). Its bytes.
    Damaged(Vec<u8>),
    Unreadable(String),
}

fn read(file: &Path) -> Disk {
    let raw = match fs::read(file) {
        Ok(raw) => raw,
        // Nothing has this name. A link that leads nowhere is something.
        Err(e) if e.kind() == NotFound && fs::symlink_metadata(file).is_err_and(|e| e.kind() == NotFound) => return Disk::Missing,
        Err(e) => return Disk::Unreadable(e.to_string()),
    };
    match serde_json::from_slice(&raw) {
        Ok(Value::Object(obj)) => Disk::Good(Box::new(fields(obj)), raw),
        _ => Disk::Damaged(raw),
    }
}

fn fields(mut obj: Map<String, Value>) -> Read {
    if obj.contains_key("projects") && !obj.contains_key("projectSettings") {
        if let Some(v) = obj.remove("projects") {
            obj.insert("projectSettings".to_string(), v);
        }
    }
    normalize_legacy_apps(&mut obj, env_truthy("K2_APPS"));
    // 0.46.3: Garden access is always on; an older file's `false`
    // (the retired switch) no longer counts.
    obj.remove("gardenAccess");
    let defaults = serde_json::to_value(AppSettings::default()).unwrap_or_default();
    let obj = Value::Object(obj);
    let mut whole = defaults.clone();
    deep_merge(&mut whole, &obj);
    let mut r = match serde_json::from_value(whole) {
        Ok(settings) => Read { settings, unused: Vec::new() },
        Err(_) => one_by_one(defaults, &obj),
    };
    // These five read anything, as their default.
    let odd = [
        ("pushE2E", obj.get("pushE2E").is_some_and(|v| v.as_str().and_then(crate::push::e2e::PushE2eMode::from_wire).is_none())),
        ("completionSound", obj.get("completionSound").is_some_and(|v| !v.as_str().is_some_and(|n| super::COMPLETION_SOUNDS.contains(&n)))),
        ("completionSoundVolume", obj.get("completionSoundVolume").is_some_and(|v| super::completion_sound_volume_from(v).is_none())),
        ("useAgentPane", obj.get("useAgentPane").is_some_and(|v| serde_json::from_value::<BTreeMap<String, bool>>(v.clone()).is_err())),
        ("multiplayerTypesOff", obj.get("multiplayerTypesOff").is_some_and(|v| !v.is_object())),
    ];
    r.unused.extend(odd.into_iter().filter(|(_, odd)| *odd).map(|(k, _)| (vec![k.to_string()], obj[k].clone())));
    note_fields(&r.unused);
    r
}

/// One line in the log for the fields that aren't used: their names, never
/// what is in them.
fn note_fields(unused: &[(Vec<String>, Value)]) {
    static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let names: Vec<String> = unused.iter().map(|(at, _)| at.iter().take(2).cloned().collect::<Vec<_>>().join(".")).collect();
    let mut said = SAID.lock();
    if *said != names {
        if !names.is_empty() {
            log_debug!("[app_settings] settings.json: not a value for its field, so at the default: {}", names.join(", "));
        }
        *said = names;
    }
}

/// The last file with a field of the wrong type, and how it reads.
static LAST: Mutex<Option<(Value, Read)>> = Mutex::new(None);

fn one_by_one(defaults: Value, obj: &Value) -> Read {
    if let Some((_, r)) = LAST.lock().as_ref().filter(|(o, _)| o == obj) {
        return r.clone();
    }
    let empty = Map::new();
    let reads = |v: &Value| serde_json::from_value::<AppSettings>(v.clone()).is_ok();
    let (v, bad) = field_by_field(defaults, obj.as_object().unwrap_or(&empty), &reads);
    let r = Read {
        settings: serde_json::from_value(v).unwrap_or_default(),
        unused: bad.into_iter().filter_map(|at| find(obj, &at).cloned().map(|v| (at, v))).collect(),
    };
    *LAST.lock() = Some((obj.clone(), r.clone()));
    r
}

/// One line in the log when the file stops being usable, not one per read.
fn note(trouble: Option<String>) {
    static SAID: Mutex<Option<String>> = Mutex::new(None);
    let mut said = SAID.lock();
    if *said != trouble {
        if let Some(t) = &trouble {
            log_debug!("[app_settings] settings.json {t}: this server runs on the default settings and saves none");
        }
        *said = trouble;
    }
}

/// The settings to go by now.
pub(super) fn in_use(file: &Path) -> AppSettings {
    let (settings, trouble) = match read(file) {
        Disk::Good(r, _) => (r.settings, None),
        Disk::Missing => (AppSettings::default(), None),
        Disk::Damaged(_) => (AppSettings::default(), Some("is damaged".to_string())),
        Disk::Unreadable(why) => (AppSettings::default(), Some(format!("can't be read ({why})"))),
    };
    note(trouble);
    settings
}

/// Why the settings can't be told right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CantTell {
    /// The file is there and can't be read. Try again.
    Unreadable,
    /// It was read and isn't settings, or a field asked for doesn't fit.
    Damaged,
}

/// For a step that sets a switch by itself: one that is neither true nor
/// false in the file isn't its to guess.
pub(super) fn switch_reads(obj: &Map<String, Value>, key: &str) -> Result<(), String> {
    match obj.get(key) {
        Some(v) if !v.is_boolean() => Err(format!("{key} is neither true nor false in settings.json, so it stays as it is")),
        _ => Ok(()),
    }
}

/// The settings, only if the file says them right now, `needed` (wire names)
/// among them: for whoever must not take "can't be read" for "nothing is
/// set". No file at all is an answer: nothing is set.
pub fn load_surely(needed: &[&str]) -> Result<AppSettings, CantTell> {
    match read(&settings_file()) {
        Disk::Good(r, _) if r.unused.iter().any(|(at, _)| at.first().is_some_and(|k| needed.contains(&k.as_str()))) => Err(CantTell::Damaged),
        Disk::Good(r, _) => Ok(r.settings),
        Disk::Missing => Ok(AppSettings::default()),
        Disk::Damaged(_) => Err(CantTell::Damaged),
        Disk::Unreadable(_) => Err(CantTell::Unreadable),
    }
}

/// What a save starts from: the file, or the defaults where there is none.
/// `Err` ([`CANT_SAVE`]): it is damaged or can't be read.
pub(super) fn before_saving() -> Result<Read, String> {
    match read(&settings_file()) {
        Disk::Good(r, _) => Ok(*r),
        Disk::Missing => Ok(Read { settings: AppSettings::default(), unused: Vec::new() }),
        Disk::Damaged(_) | Disk::Unreadable(_) => Err(CANT_SAVE.to_string()),
    }
}

impl Read {
    /// Save `settings`. A field that wasn't used keeps its text, unless
    /// `changed` sets it.
    pub fn save(self, settings: &AppSettings, changed: &Value) -> Result<(), String> {
        let mut v = serde_json::to_value(settings).map_err(|e| format!("serialize settings: {e}"))?;
        for (at, was) in self.unused.iter().filter(|(at, _)| !sets(changed, at)) {
            // Out first: the text goes back as it was, not merged.
            set(&mut v, at, &Value::Null);
            set(&mut v, at, was);
        }
        write(&v)
    }
}

/// Does `changed` say something for the field at `at`?
fn sets(changed: &Value, at: &[String]) -> bool {
    let mut v = changed;
    for k in at {
        match v.as_object() {
            Some(o) => match o.get(k) {
                Some(x) => v = x,
                None => return false,
            },
            // A plain value in place of the object the field is in.
            None => return !v.is_null(),
        }
    }
    true
}

fn write(settings: &Value) -> Result<(), String> {
    super::ensure_dir();
    let json = serde_json::to_string_pretty(settings).map_err(|e| format!("serialize settings: {e}"))?;
    write_settings_file(&json)?;
    // Sew S27: `ownerAccounts` picks the `k2:owner` chat profile's name.
    crate::tool_hook::kick_reconcile();
    Ok(())
}

/// Where a reset would keep the file there now.
fn beside(file: &Path) -> PathBuf {
    let free = |n: &u32| fs::symlink_metadata(file.with_extension(format!("json.damaged-{n}"))).is_err();
    file.with_extension(format!("json.damaged-{}", (1..).find(free).unwrap_or(u32::MAX)))
}

/// Save `make(what the settings were)` over whatever can be read. A file that
/// isn't read whole is kept beside it first; answers its name there.
pub(super) fn start_over(make: impl FnOnce(AppSettings) -> AppSettings) -> Result<(AppSettings, Option<String>), String> {
    let file = settings_file();
    let (was, keep) = match read(&file) {
        Disk::Unreadable(_) => return Err(CANT_SAVE.to_string()),
        Disk::Missing => (AppSettings::default(), None),
        Disk::Good(r, _) if r.unused.is_empty() => (r.settings, None),
        Disk::Good(r, raw) => (r.settings, Some(raw)),
        Disk::Damaged(raw) => (AppSettings::default(), Some(raw)),
    };
    let kept_as = match keep {
        None => None,
        Some(raw) => {
            let to = beside(&file);
            crate::fs_atomic::atomic_write_private(&to, &raw)
                .map_err(|e| format!("the damaged settings file couldn't be kept beside the new one, so nothing was changed: {e}"))?;
            super::restrict_mode_if_wider(&to);
            to.file_name().map(|n| n.to_string_lossy().into_owned())
        }
    };
    let settings = make(was);
    write(&serde_json::to_value(&settings).map_err(|e| format!("serialize settings: {e}"))?)?;
    Ok((settings, kept_as))
}

/// Why nothing can be saved and what to do about it, for the server's owner
/// alone: it names the file. `None`: the file is fine by now.
pub fn cant_save_for_the_owner() -> Option<String> {
    let file = settings_file();
    match read(&file) {
        Disk::Good(..) | Disk::Missing => None,
        Disk::Unreadable(why) => Some(format!(
            "Settings weren't saved: this server's settings file can't be read just now ({why}). The file stays as it is: {}. Try again; if it goes on, check who may read that file.",
            file.display()
        )),
        Disk::Damaged(_) => {
            let kept = beside(&file);
            Some(format!(
                "Settings weren't saved: this server's settings file is damaged. The file stays as it is, and until it is mended the server runs on the default settings. Either mend the file, {}, or choose \"Reset all settings\" in Settings, General: every setting goes back to its default, and the damaged file is kept beside it as {}.",
                file.display(),
                kept.file_name().unwrap_or_default().to_string_lossy()
            ))
        }
    }
}

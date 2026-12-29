//! A person's answer to the invitation on Home: `seen` (Show me) or
//! `declined` (No thanks). One small file, by the login's id, so it holds on
//! all their computers. Opens no history and no database.

use std::collections::BTreeMap;
use std::path::PathBuf;

use chrono::{TimeZone, Utc};
use parking_lot::Mutex;

/// What a choice may be.
pub const CHOICES: &[&str] = &["seen", "declined"];

/// How [`load`] begins its words for a file that is there but isn't ours.
const DAMAGED: &str = "look-back choices damaged";

/// Person key → year → choice.
type Store = BTreeMap<String, BTreeMap<String, String>>;

static FILE: Mutex<()> = Mutex::new(());

pub fn path() -> PathBuf {
    crate::paths::k2_home().join("look-back").join("choices.json")
}

fn load() -> Result<Store, String> {
    match std::fs::read(path()) {
        Ok(raw) => serde_json::from_slice(&raw).map_err(|e| format!("{DAMAGED}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Store::new()),
        Err(e) => Err(format!("look-back choices: {e}")),
    }
}

/// `person`'s stored choice for `year`; None: never answered.
pub fn get(person: &str, year: i32) -> Result<Option<String>, String> {
    let _g = FILE.lock();
    Ok(load()?.get(person).and_then(|y| y.get(&year.to_string())).filter(|c| CHOICES.contains(&c.as_str())).cloned())
}

/// Store `choice` (one of [`CHOICES`]) for `person`. `people`: the keys of the
/// logins there are; a removed login's choice goes.
pub fn set(person: &str, year: i32, choice: &str, people: &[String]) -> Result<(), String> {
    if !CHOICES.contains(&choice) {
        return Err(format!("not a choice: {choice}"));
    }
    let _g = FILE.lock();
    let mut all = match load() {
        // Set aside, never overwritten: other people's choices were in it.
        Err(e) if e.starts_with(DAMAGED) => {
            super::unread("the choices", &e);
            std::fs::rename(path(), path().with_extension("damaged")).map_err(|e| format!("look-back choices: {e}"))?;
            Store::new()
        }
        read => read?,
    };
    all.retain(|k, _| k == super::who::OWNER_KEY || people.contains(k));
    all.entry(person.to_string()).or_default().insert(year.to_string(), choice.to_string());
    write(&path(), &all)
}

/// Write one of this module's small files: whole or not at all, for the
/// server's own user only.
pub(super) fn write(path: &std::path::Path, value: &impl serde::Serialize) -> Result<(), String> {
    let failed = |e: String| format!("look-back {}: {e}", path.display());
    let raw = serde_json::to_vec(value).map_err(|e| failed(e.to_string()))?;
    let dir = path.parent().ok_or_else(|| failed("no folder".into()))?;
    crate::fs_atomic::create_private_dir_all(dir).map_err(|e| failed(e.to_string()))?;
    crate::fs_atomic::atomic_write_private(path, &raw).map_err(|e| failed(e.to_string()))
}

/// Is `now` inside the time the invitation is offered: 26 December of `year`
/// to 31 January, by the server's clock (UTC)?
pub fn offered(year: i32, now: i64) -> bool {
    let day = |y, m, d| Utc.with_ymd_and_hms(y, m, d, 0, 0, 0).single().map_or(i64::MAX, |t| t.timestamp());
    now >= day(year, 12, 26) && now < day(year + 1, 2, 1)
}

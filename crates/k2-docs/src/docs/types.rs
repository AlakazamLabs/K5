//! Which file type of its core a file is, and whether that type is on
//! ([`k2_core::docs_types`] holds the ids, the names and the setting).
//!
//! - **One place says a file's type**: [`type_of`], by its name, from the
//!   packs' own tables. The extension lists `GET /cli/docs/cores` shows are
//!   worked out from it ([`rows`]), so an extension is in exactly one.
//! - **One place says whether a file may be a live doc**: [`opens`] (the
//!   core that serves it now, whether that is on, whether its type is off
//!   there). The gate of every docs route and of the Live socket asks it on
//!   the resolved file ([`cores::gate`]), and `GET /cli/docs/cores?path=`
//!   answers it to the app.
//! - **Off is as a core's off** ([`cores`]): `403 type_off`, and a type turned
//!   off with files open writes them out and closes them.
//! - **People still see a preview**: the slides, the drawing and the scene's
//!   pictures are drawn for a person from the file itself, with no live doc
//!   ([`preview_only`]).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, MutexGuard, OnceLock};

use k2_core::docs_cores;
use k2_core::docs_types::{types_of, FileType, TypesOff, OTHER};
use k2_daemon_ctx::CliResponse;
use k2_core::log_debug;
use k2_mpc_base::session::{AuditEvent, ConnId};
use k2_mpc_base::store::DocKey;
use k2_mpc_text::types::{MatchedBy, NOT_TEXT};
use k2_mpc_text::{Family, Lookup};
use serde_json::{json, Value};

use super::blob_packs::{self, BlobKind};
use super::caller::DocCaller;
use super::{cores, held, routes, target, watch};

/// Access Audit: a core's file types were switched.
pub const AUDIT_TYPES: &str = "doc-core-types";

/// The refusal's code.
pub const TYPE_OFF: &str = "type_off";

// ── a file's type ───────────────────────────────────────────────────────

// The tables below are K2's groups for people over the kit's detection, not
// kit families, and the one hand-written place: every other type comes from
// the packs' own maps. A test puts each extension the packs know in exactly
// one type.

/// Stylesheets and pages, out of the text pack's code and markup groups.
const WEB: &[&str] = &["html", "htm", "xhtml", "css", "scss", "sass", "less", "styl", "svg"];
/// XML that is data or settings, out of the pack's markup group.
const XML_DATA: &[&str] = &[
    "xml", "xsl", "xslt", "xsd", "dtd", "rss", "atom", "wsdl", "xaml", "csproj", "fsproj", "vbproj", "props", "targets", "resx",
];
/// The groups of the any-file core; every other file of it is [`OTHER`].
const ANY_FILE_GROUPS: &[(&str, &[&str])] = &[
    ("images", &["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "icns", "heic", "heif", "avif", "tif", "tiff", "svgz"]),
    ("pdf", &["pdf"]),
    ("documents", &["doc", "docx", "odt", "pages", "epub"]),
    ("spreadsheets", &["xls", "xlsx", "ods", "numbers"]),
    // A `.pptx` is here while the Slides core is off.
    ("presentations", &["ppt", "pptx", "odp", "key"]),
    ("artwork", &["psd", "psb", "ai", "indd", "xcf", "kra", "sketch", "afdesign", "afphoto"]),
    ("media", &["mp3", "wav", "ogg", "flac", "m4a", "aac", "opus", "mp4", "webm", "mov", "mkv", "avi", "m4v"]),
];

fn listed(list: &[&str], ext: &str) -> bool {
    list.iter().any(|e| e.eq_ignore_ascii_case(ext))
}

fn text_type(rel: &str) -> &'static str {
    let Lookup::Known { group, by } = k2_mpc_text::lookup(rel) else { return OTHER };
    if by == MatchedBy::Extension {
        let ext = blob_packs::extension(rel).unwrap_or_default();
        if listed(WEB, ext) {
            return "web";
        }
        if listed(XML_DATA, ext) {
            return "data";
        }
    }
    match group.ty.family {
        Family::Text => "plain",
        Family::CsvAsText => "tables",
        Family::Config => "data",
        Family::Code => "code",
        Family::Markup | Family::Diagram => OTHER,
    }
}

fn any_file_type(rel: &str) -> &'static str {
    let ext = blob_packs::extension(rel).unwrap_or_default();
    ANY_FILE_GROUPS.iter().find(|(_, exts)| listed(exts, ext)).map_or(OTHER, |(id, _)| id)
}

/// The type `rel` has in `core`, the core that serves it, by its name.
pub fn type_of(core: &str, rel: &str) -> &'static str {
    match core {
        docs_cores::MARKDOWN => "markdown",
        docs_cores::TEXT => text_type(rel),
        docs_cores::SLIDES => "pptx",
        docs_cores::TIMELINE | docs_cores::FAB | docs_cores::BLEND | docs_cores::CAD => match blob_packs::kind_by_name(rel) {
            BlobKind::Otio => "otio",
            BlobKind::Fcpxml => "fcpxml",
            BlobKind::Prproj => "prproj",
            BlobKind::Photoplot => "photoplot",
            BlobKind::Drill => "drill",
            BlobKind::Blend => "blend",
            BlobKind::Dxf => "dxf",
            BlobKind::Dwg => "dwg",
            BlobKind::Any | BlobKind::Psd => OTHER,
        },
        _ => any_file_type(rel),
    }
}

/// Every extension K2's tables name, each once, with its core (while that is
/// on) and its type there.
fn extensions() -> &'static [(&'static str, &'static str, &'static str)] {
    static ALL: OnceLock<Vec<(&'static str, &'static str, &'static str)>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut seen = HashSet::new();
        k2_mpc_markdown::EXTENSIONS
            .iter()
            .copied()
            .chain(k2_mpc_text::types::extensions())
            .chain(NOT_TEXT.iter().copied())
            .chain(
                [
                    target::DESIGN_EXTENSIONS,
                    blob_packs::PSD_EXTENSIONS,
                    blob_packs::TIMELINE_EXTENSIONS,
                    blob_packs::PHOTOPLOT_EXTENSIONS,
                    blob_packs::DRILL_EXTENSIONS,
                    blob_packs::BLEND_EXTENSIONS,
                    blob_packs::DXF_EXTENSIONS,
                    blob_packs::DWG_EXTENSIONS,
                ]
                .into_iter()
                .flatten()
                .copied(),
            )
            .filter(|e| seen.insert(*e))
            .map(|e| {
                let name = format!("x.{e}");
                let core = if target::is_board_file(&name) { docs_cores::BOARD } else { cores::core_of_path(&name) };
                (e, core, type_of(core, &name))
            })
            .collect()
    })
}

// ── the switches ────────────────────────────────────────────────────────

/// The setting as this process has it (set at [`boot`] and by [`sync`]).
fn mirror() -> MutexGuard<'static, TypesOff> {
    static OFF: OnceLock<Mutex<TypesOff>> = OnceLock::new();
    OFF.get_or_init(Default::default).lock().unwrap_or_else(|p| p.into_inner())
}

/// At boot: the stored switches.
pub(super) fn boot(stored: &TypesOff) {
    *mirror() = stored.clone();
}

/// Bring the process in line with the stored switches `after` (a settings
/// update or reset), as `by`: the switches first, then every open doc they
/// refuse now is written out and closed ([`cores::close_refused`]), then for
/// every core whose types changed one audit line and the events of a core's
/// own switch, so every client asks again.
pub fn sync(after: &TypesOff, by: &str) -> Report {
    let rt = super::runtime().ok();
    sync_with(after, by, rt.as_deref().map(|r| r as &dyn cores::CloseSessions))
}

/// What a change of the types did (`multiplayerTypesReport` on the settings
/// answer), as a core's own report ([`cores::Report`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// `(core, type, on)` for every type that changed.
    pub changed: Vec<(&'static str, &'static str, bool)>,
    pub closed: usize,
    pub written: usize,
    /// `(workspace-relative path, why)` of each file that couldn't be
    /// written: the change is kept, and written when its type is on again.
    pub failed: Vec<(String, String)>,
    /// At most 5 of the closed docs' paths.
    pub paths: Vec<String>,
}

impl Report {
    pub fn is_empty(&self) -> bool {
        self.changed.is_empty()
    }

    pub fn to_json(&self) -> Value {
        json!({
            "changed": self.changed.iter().map(|(c, t, on)| json!({ "core": c, "type": t, "on": on })).collect::<Vec<_>>(),
            "closed": self.closed,
            "written": self.written,
            "failed": self.failed.iter().map(|(p, e)| json!({ "path": p, "error": e })).collect::<Vec<_>>(),
            "paths": self.paths,
        })
    }
}

/// The last change of one type (`lastChange` in its row; memory only, as a
/// core's: the audit keeps it for good).
#[derive(Debug, Clone)]
struct LastChange {
    on: bool,
    by: String,
    at: i64,
    closed: usize,
    written: usize,
    /// The files that still aren't written, and why; one goes once it is
    /// ([`settle`]), also after its type is on again.
    failed: Vec<(DocKey, String)>,
}

type LastChanges = HashMap<(&'static str, &'static str), LastChange>;

fn last_changes() -> MutexGuard<'static, LastChanges> {
    static LAST: OnceLock<Mutex<LastChanges>> = OnceLock::new();
    LAST.get_or_init(Default::default).lock().unwrap_or_else(|p| p.into_inner())
}

/// The type a closed doc has now.
fn type_now(key: &DocKey) -> (&'static str, &'static str) {
    let core = cores::core_now(&key.path);
    (core, type_of(core, &key.path))
}

/// Docs a core's switch closed (as `by`) because the core that serves them now
/// is another one: the files that couldn't be written are named at their type,
/// also when that was never switched since the start.
pub(super) fn note_failed(done: &[cores::Closed], by: &str) {
    let mut last = last_changes();
    for c in done {
        let Some(e) = &c.error else { continue };
        let ty = type_now(&c.key);
        let l = last.entry(ty).or_insert_with(|| LastChange {
            on: !mirror().is_off(ty.0, ty.1),
            by: by.to_string(),
            at: chrono::Utc::now().timestamp(),
            closed: 0,
            written: 0,
            failed: Vec::new(),
        });
        l.closed += 1;
        l.failed.retain(|(k, _)| *k != c.key);
        l.failed.push((c.key.clone(), e.clone()));
    }
}

/// From the docs timer: a file that couldn't be written is, once its doc is
/// open again and the file holds it.
pub(super) fn settle(rt: &super::Runtime) {
    let waiting: Vec<DocKey> = last_changes().values().flat_map(|l| l.failed.iter().map(|(k, _)| k.clone())).collect();
    for key in waiting.into_iter().filter(|k| rt.is_on_disk(k)) {
        for l in last_changes().values_mut() {
            l.failed.retain(|(k, _)| *k != key);
        }
    }
}

pub(crate) fn sync_with(after: &TypesOff, by: &str, closer: Option<&dyn cores::CloseSessions>) -> Report {
    let _flip = cores::flip_lock().lock().unwrap_or_else(|p| p.into_inner());
    let before = cores::switching(|| std::mem::replace(&mut *mirror(), after.clone()));
    let changed = docs_cores::CORES.iter().any(|c| after.off_in(c.id) != before.off_in(c.id));
    let done = if changed { cores::close_refused(closer, by) } else { Vec::new() };
    let failed = done.iter().filter(|c| c.error.is_some()).count();
    let mut report = Report {
        closed: done.len(),
        written: done.iter().filter(|c| c.written).count(),
        failed: done.iter().filter_map(|c| Some((c.key.path.clone(), c.error.clone()?))).collect(),
        paths: done.iter().take(cores::MAX_PATHS).map(|c| c.key.path.clone()).collect(),
        ..Report::default()
    };
    for core in docs_cores::CORES {
        let off = after.off_in(core.id);
        if off == before.off_in(core.id) {
            continue;
        }
        let said = if off.is_empty() { "-".to_string() } else { off.join(",") };
        super::host::audit(AUDIT_TYPES, by, format!("core={} off={said}", core.id));
        log_debug!("[docs] {}: file types that are off: {said} (by {by}; closed {}, failed {failed})", core.name, done.len());
        for t in types_of(core.id) {
            let on = !off.contains(&t.id);
            if on != before.is_off(core.id, t.id) {
                continue;
            }
            report.changed.push((core.id, t.id, on));
            let of_type: Vec<&cores::Closed> = done.iter().filter(|c| type_now(&c.key) == (core.id, t.id)).collect();
            let mut last = last_changes();
            // What an earlier switch couldn't write still isn't.
            let mut left = last.remove(&(core.id, t.id)).map(|l| l.failed).unwrap_or_default();
            left.retain(|(k, _)| of_type.iter().all(|c| c.key != *k));
            left.extend(of_type.iter().filter_map(|c| Some((c.key.clone(), c.error.clone()?))));
            last.insert(
                (core.id, t.id),
                LastChange {
                    on,
                    by: by.to_string(),
                    at: chrono::Utc::now().timestamp(),
                    closed: of_type.len(),
                    written: of_type.iter().filter(|c| c.written).count(),
                    failed: left,
                },
            );
        }
        let on = cores::is_on(core.id);
        crate::events::emit(crate::events::DocsEvent::DocCoresChanged {
            cores: cores::snapshot(),
            core: core.id.to_string(),
            on,
            by: cores::display_name(by),
        });
        k2_core::agent_hooks::emit(
            k2_core::agent_hooks::HookEvent::SyncSettings,
            json!({ "multiplayerCores": cores::snapshot(), "core": core.id, "on": on, "multiplayerTypesOff": after }),
        );
    }
    report
}

/// `types` in a core's row of `GET /cli/docs/cores`: each with what is open of
/// it now (`open`, as the core's own: `docs` are the open ones) and its last
/// change.
pub(super) fn rows(core: &str, caller: &DocCaller, docs: &[cores::OpenDoc]) -> Vec<Value> {
    let off = mirror().off_in(core);
    let last = last_changes().clone();
    types_of(core)
        .iter()
        .map(|t| {
            let exts: Vec<&str> = extensions().iter().filter(|(_, c, ty)| *c == core && *ty == t.id).map(|(e, _, _)| *e).collect();
            json!({
                "id": t.id,
                "name": t.name,
                "extensions": exts,
                "on": !off.contains(&t.id),
                "open": cores::open_json(docs.iter().filter(|d| type_now(&d.key) == (core, t.id))),
                "lastChange": last.iter().find(|((c, id), _)| *c == core && *id == t.id).map(|(_, l)| json!({
                    "on": l.on,
                    "by": l.by,
                    "at": l.at,
                    "closed": l.closed,
                    "written": l.written,
                    "failed": l.failed.iter().filter(|(k, _)| cores::may_see(caller, k)).map(|(k, e)| json!({ "path": k.path, "error": e })).collect::<Vec<_>>(),
                })),
            })
        })
        .collect()
}

// ── may it be a live doc ────────────────────────────────────────────────

/// How a file opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Opens {
    /// The core that serves it now.
    pub core: &'static str,
    pub core_on: bool,
    /// Its type is switched off in that core.
    pub type_off: bool,
}

impl Opens {
    /// In multiplayer; else the usual way.
    pub fn multiplayer(self) -> bool {
        self.core_on && !self.type_off
    }
}

/// The one answer for every door, by the file's name alone. A board is a
/// tier-0 file to the docs routes and its own core's here; a file whose own
/// core is off is the any-file core's.
pub fn opens(path: &str) -> Opens {
    let core = if target::is_board_file(path) { docs_cores::BOARD } else { cores::core_now(path) };
    Opens { core, core_on: cores::is_on(core), type_off: off_type(core, path).is_some() }
}

/// The type of `rel` in `core`, the core that serves it, when it is off.
pub fn off_type(core: &str, rel: &str) -> Option<&'static FileType> {
    let id = type_of(core, rel);
    mirror().is_off(core, id).then(|| types_of(core).iter().find(|t| t.id == id)).flatten()
}

/// Whether any type is off (known to this version).
pub(super) fn any_off() -> bool {
    let off = mirror();
    docs_cores::CORES.iter().any(|c| !off.off_in(c.id).is_empty())
}

/// Why a file isn't live, or takes no edits in its preview, while `t` is off.
pub(super) fn off_words(t: &FileType) -> String {
    format!("Multiplayer is off for {} on this server.", t.name)
}

/// The refusal for a file whose type is off: `403 type_off`, exit 3. No card
/// asks to turn it on: the file is there to edit the ordinary way.
pub fn type_off(core: &str, t: &FileType, rel: &str) -> CliResponse {
    let r = super::caller::refusal(
        "403 Forbidden",
        TYPE_OFF,
        format!("{} Edit the file the ordinary way.", off_words(t)),
    );
    let mut v: Value = serde_json::from_str(&r.body).unwrap_or_default();
    v["error"]["core"] = json!(core);
    v["error"]["type"] = json!(t.id);
    v["error"]["path"] = json!(rel);
    v["error"]["exit"] = json!(k2_mpc_base::tools::exit::REFUSED);
    CliResponse { body: v.to_string(), ..r }
}

/// The refusal for a doc that would be made or moved at `rel`, when the core
/// that serves it there is off, or its type in it.
pub(super) fn refused_at(rel: &str) -> Option<CliResponse> {
    let core = cores::core_now(rel);
    if !cores::is_on(core) {
        return Some(cores::core_off(core, rel));
    }
    off_type(core, rel).map(|t| type_off(core, t, rel))
}

/// Whether `caller`'s call `path` on `t` is a person looking at the preview
/// of a file whose type is off (its core is on): drawn from the file, with no
/// live doc ([`super::file_preview`]). By who the caller is: an agent's
/// passport never, whatever it sends.
pub(super) fn preview_only(caller: &DocCaller, path: &str, t: &target::Target) -> bool {
    let core = cores::core_for(t);
    caller.is_person()
        && matches!(path, super::preview::route::PREVIEW | super::cad::DRAW)
        && cores::is_on(core)
        && off_type(core, &t.rel).is_some()
}

/// Who is in each open document, by connection, as the kit says it: every
/// join and leave, an idle one's too (any `doc` command joins for a while).
fn members() -> MutexGuard<'static, HashMap<DocKey, HashMap<ConnId, String>>> {
    static IN: OnceLock<Mutex<HashMap<DocKey, HashMap<ConnId, String>>>> = OnceLock::new();
    IN.get_or_init(Default::default).lock().unwrap_or_else(|p| p.into_inner())
}

/// The kit's events, told with the session locked: this lock only.
pub(super) fn on_audit(ev: &AuditEvent) {
    match ev {
        AuditEvent::Joined { key, pid, conn, .. } => {
            members().entry(key.clone()).or_default().insert(*conn, pid.clone());
        }
        AuditEvent::Left { key, conn, .. } => {
            let mut all = members();
            if let Some(m) = all.get_mut(key) {
                m.remove(conn);
                if m.is_empty() {
                    all.remove(key);
                }
            }
        }
        AuditEvent::DocDeleted { key, .. } => {
            members().remove(key);
            // Nothing of it is kept any more.
            for l in last_changes().values_mut() {
                l.failed.retain(|(k, _)| k != key);
            }
        }
        AuditEvent::SessionClosed { key, .. }
        | AuditEvent::Demoted { key, .. }
        | AuditEvent::Promoted { key, .. }
        | AuditEvent::EngineSwitched { key, .. } => {
            members().remove(key);
        }
        _ => {}
    }
}

/// The document has another name.
pub(super) fn rekey(old: &DocKey, new: &DocKey) {
    let mut all = members();
    if let Some(m) = all.remove(old) {
        all.insert(new.clone(), m);
    }
    drop(all);
    for l in last_changes().values_mut() {
        l.failed.iter_mut().filter(|(k, _)| k == old).for_each(|(k, _)| *k = new.clone());
    }
}

/// The runtime is released.
pub(super) fn clear() {
    members().clear();
}

/// Whether `pid` is in the document at `key` on any connection.
fn is_in(key: &DocKey, pid: &str) -> bool {
    members().get(key).is_some_and(|m| m.values().any(|p| p == pid))
}

/// Who else is live in the file at the absolute `path` now, whatever the
/// switches say: `{others, lease}`, with `lease` (`{name, label,
/// expiresMs}`) when somebody else holds a whole-file doc. Null when no
/// session of it is loaded, and just the same when the caller may not read
/// it. Never loads one.
pub(super) fn live_now(caller: &DocCaller, path: &str) -> Value {
    let Ok(rt) = super::runtime() else { return Value::Null };
    let path = Path::new(path);
    if !path.is_absolute() {
        return Value::Null;
    }
    // As the documents' index names it: links followed, the disk's spelling.
    let Some(file) = watch::canonical(path) else { return Value::Null };
    let Some((key, _)) = rt.docs_at(&file).into_iter().find(|(_, is_file)| *is_file) else { return Value::Null };
    if held::readable(caller, &key.space, &key.path, rt.store().as_deref()).is_none() {
        return Value::Null;
    }
    let me = caller.pid();
    let (participants, lease) = if let Some(s) = rt.manager.get(&key) {
        (s.status().map_or(0, |st| st.participants), None)
    } else if let Some(b) = rt.manager.get_blob(&key) {
        b.status().map_or((0, None), |st| (st.participants, st.lease))
    } else {
        return Value::Null;
    };
    let mine = usize::from(is_in(&key, &me));
    let lease = lease.filter(|l| l.pid != me).map(|l| {
        json!({ "name": l.name, "label": routes::pid_label(&l.pid), "expiresMs": l.expires_ms })
    });
    json!({ "others": participants.saturating_sub(mine), "lease": lease })
}

#[cfg(test)]
#[path = "types_tests.rs"]
mod tests;

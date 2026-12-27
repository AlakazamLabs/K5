//! Which file type of its core a file is, and how a PERSON opens it
//! ([`k2_core::docs_types`] holds the ids, the names and the setting).
//!
//! - **One place says a file's type**: [`type_of`], by its name, from the
//!   packs' own tables. The extension lists `GET /cli/docs/cores` shows are
//!   worked out from it ([`rows`]), so an extension is in exactly one.
//! - **One place says how a person's door opens a path**:
//!   [`opens_for_person`] (its core, whether that is on, whether its type is
//!   off). It is a default, not a gate: the docs routes, the Live socket and
//!   agents never ask it, so an open session goes on and a person may still
//!   open a file live on purpose.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, MutexGuard, OnceLock};

use k2_core::docs_cores;
use k2_core::docs_types::{types_of, TypesOff, OTHER};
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
        docs_cores::BOARD => "board",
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
/// update or reset), as `by`: for every core whose types changed, one audit
/// line and the events of a core's own switch, so every client asks again.
/// Nothing is closed, nothing is refused.
pub fn sync(after: &TypesOff, by: &str) {
    let before = std::mem::replace(&mut *mirror(), after.clone());
    for core in docs_cores::CORES {
        let off = after.off_in(core.id);
        if off == before.off_in(core.id) {
            continue;
        }
        let said = if off.is_empty() { "-".to_string() } else { off.join(",") };
        super::host::audit(AUDIT_TYPES, by, format!("core={} off={said}", core.id));
        log_debug!("[docs] {}: file types people open the usual way: {said} (by {by})", core.name);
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
}

/// `types` in a core's row of `GET /cli/docs/cores`.
pub(super) fn rows(core: &str) -> Vec<Value> {
    let off = mirror().off_in(core);
    types_of(core)
        .iter()
        .map(|t| {
            let exts: Vec<&str> = extensions().iter().filter(|(_, c, ty)| *c == core && *ty == t.id).map(|(e, _, _)| *e).collect();
            json!({ "id": t.id, "name": t.name, "extensions": exts, "on": !off.contains(&t.id) })
        })
        .collect()
}

// ── a person's door ─────────────────────────────────────────────────────

/// How a path opens for a person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Opens {
    /// The core that serves it now.
    pub core: &'static str,
    pub core_on: bool,
    /// People switched its type off in that core.
    pub type_off: bool,
}

impl Opens {
    /// In multiplayer; else the usual way.
    pub fn multiplayer(self) -> bool {
        self.core_on && !self.type_off
    }
}

/// The one answer for every door that opens files for people, by the file's
/// name alone. A board is a tier-0 file to the docs routes and its own
/// core's here; a file whose own core is off is the any-file core's.
pub fn opens_for_person(path: &str) -> Opens {
    let core = if target::is_board_file(path) { docs_cores::BOARD } else { cores::core_now(path) };
    Opens { core, core_on: cores::is_on(core), type_off: mirror().is_off(core, type_of(core, path)) }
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
        AuditEvent::SessionClosed { key, .. }
        | AuditEvent::DocDeleted { key, .. }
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

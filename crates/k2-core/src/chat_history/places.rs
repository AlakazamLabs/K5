//! Where a chat was held, asked by its id alone.
//!
//! Every tool files its chats its own way: by folder (Claude Code, Cursor,
//! Grok), in one store (Codex, Gemini, Pi) or in a database (Hermes, agy).
//! [`ChatPlaces`] looks an id up in the files of its own tool, and of no
//! other, and says which folder the chat names, or, where it names none, what
//! the tool called the folder's place.
//!
//! A tool's files are listed once, when the first id of that tool is asked
//! for, by their names; only the files of the id asked for are opened. So one
//! question and three hundred cost one walk.

use std::cell::OnceCell;

use super::*;

/// One place a chat's file lies in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// The folder the chat itself names.
    pub folder: Option<String>,
    /// What the tool made of the folder's path for its own place
    /// ([`claude_project_hash`], Cursor's md5); `None` for a tool that
    /// doesn't file by folder.
    pub filed_as: Option<String>,
    /// The chat's file, where it has one of its own.
    pub file: Option<PathBuf>,
}

/// A tool's chat files by the chat's id, or by the part of it that the files'
/// names have.
type Files = OnceCell<HashMap<String, Vec<PathBuf>>>;

/// Finds chats by id. Keep one for a whole list of ids.
#[derive(Default)]
pub struct ChatPlaces {
    claude: Files,
    cursor: Files,
    grok: Files,
    codex: Files,
    gemini: Files,
    pi: Files,
    claude_history: OnceCell<HashMap<String, String>>,
    gemini_folders: OnceCell<HashMap<String, String>>,
}

impl ChatPlaces {
    /// Every place `provider` keeps the chat `id` in; empty: it has none
    /// such, or doesn't say where.
    pub fn of(&self, provider: &str, id: &str) -> Vec<Place> {
        if !crate::llm_accounts::pins::valid_conversation_id(id) {
            return Vec::new();
        }
        let files = |of: &Files, all: fn() -> HashMap<String, Vec<PathBuf>>, key: &str| of.get_or_init(all).get(key).cloned().unwrap_or_default();
        // An id of another length than a UUID's has no entry of its own.
        let by_end = |of: &Files, all: fn() -> HashMap<String, Vec<PathBuf>>, id: &str| match id.len() {
            UUID_LEN => files(of, all, id),
            _ => of.get_or_init(all).values().flatten().filter(|f| ends_with_id(&stem_of(f), id)).cloned().collect(),
        };
        match provider {
            "claude" => {
                let found = files(&self.claude, claude_files, id);
                if !found.is_empty() {
                    return found.into_iter().map(|f| Place { folder: claude_transcript_cwd(&f), filed_as: f.parent().map(name_of), file: Some(f) }).collect();
                }
                // Only its history still knows it (the file is gone).
                named(self.claude_history.get_or_init(|| folders(parse_claude_sessions(None))).get(id).cloned())
            }
            "cursor" => {
                let dirs = files(&self.cursor, || dirs_two_down(crate::paths::home_dir().map(|h| h.join(".cursor").join("chats"))), id);
                let real = dirs.into_iter().filter(|d| d.join("store.db").is_file());
                real.map(|d| Place { folder: None, filed_as: d.parent().map(name_of), file: Some(d.join("store.db")) }).collect()
            }
            "grok" => files(&self.grok, || dirs_two_down(grok_sessions_roots()), id).iter().flat_map(|d| named(grok_folder(d))).collect(),
            "codex" => by_end(&self.codex, codex_files, id).iter().flat_map(|f| named(codex_folder(f, id))).collect(),
            // The name has the start of the id only.
            "gemini" => files(&self.gemini, gemini_files, id.get(..8).unwrap_or(id))
                .iter()
                .filter(|f| first_line(f).is_some_and(|h| h.get("sessionId").and_then(|v| v.as_str()) == Some(id)))
                .flat_map(|f| {
                    let slug = f.ancestors().nth(2).map(name_of).unwrap_or_default();
                    named(Some(self.gemini_folders.get_or_init(gemini_slug_to_cwd_map).get(&slug).cloned().unwrap_or_default()))
                })
                .collect(),
            "pi" => by_end(&self.pi, pi_files, id)
                .iter()
                .filter_map(|f| first_line(f))
                .filter(|h| h.get("id").and_then(|v| v.as_str()) == Some(id))
                .flat_map(|h| named(Some(text(&h, "/cwd"))))
                .collect(),
            "hermes" => named(hermes_state_db_path().and_then(|p| hermes_folder_in_db(&p, id))),
            "agy" => named(agy::agy_folder_of(id)),
            _ => Vec::new(),
        }
    }
}

/// `None`: no such chat. An empty folder: one that names none.
fn named(folder: Option<String>) -> Vec<Place> {
    folder.map(|f| Place { folder: Some(f).filter(|f| !f.is_empty()), filed_as: None, file: None }).into_iter().collect()
}

fn name_of(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn text(v: &serde_json::Value, at: &str) -> String {
    v.pointer(at).and_then(|v| v.as_str()).unwrap_or_default().to_string()
}

const UUID_LEN: usize = 36;

fn stem_of(file: &Path) -> String {
    file.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

/// Does `stem` end with `id`, or with `<id>_<rollout>` (a Codex thread that
/// was taken back to an earlier turn)?
fn ends_with_id(stem: &str, id: &str) -> bool {
    stem.match_indices(id).any(|(at, _)| stem[..at].ends_with(['-', '_']) && matches!(stem[at + id.len()..].chars().next(), None | Some('_')))
}

/// The files by the UUIDs their names end with ([`ends_with_id`]); one with
/// none is kept too, for the ids of another length.
fn by_uuid(all: impl Iterator<Item = PathBuf>) -> HashMap<String, Vec<PathBuf>> {
    let mut out: HashMap<String, Vec<PathBuf>> = HashMap::new();
    let last = |s: &str| s.len().checked_sub(UUID_LEN).and_then(|from| s.get(from..)).unwrap_or(s).to_string();
    for file in all.filter(|f| f.extension().is_some_and(|e| e == "jsonl")) {
        let stem = stem_of(&file);
        if let Some((thread, _)) = stem.rsplit_once('_') {
            out.entry(last(thread)).or_default().push(file.clone());
        }
        out.entry(last(&stem)).or_default().push(file);
    }
    out
}

fn first_line(file: &Path) -> Option<serde_json::Value> {
    let mut line = String::new();
    BufReader::new(File::open(file).ok()?).read_line(&mut line).ok()?;
    serde_json::from_str(&line).ok()
}

fn folders(rows: Result<Vec<ChatSession>, String>) -> HashMap<String, String> {
    rows.unwrap_or_default().into_iter().map(|s| (s.session_id, s.project)).collect()
}

fn listed(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect()
}

/// The `.jsonl` files of `all` by what `key` makes of their stems.
fn by_name(all: impl Iterator<Item = PathBuf>, key: fn(&str) -> &str) -> HashMap<String, Vec<PathBuf>> {
    let mut out: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for file in all.filter(|f| f.extension().is_some_and(|e| e == "jsonl")) {
        let stem = stem_of(&file);
        out.entry(key(&stem).to_string()).or_default().push(file);
    }
    out
}

fn claude_files() -> HashMap<String, Vec<PathBuf>> {
    by_name(crate::session_homes::roots(Tool::Claude, "projects").iter().flat_map(|p| listed(p)).flat_map(|d| listed(&d)), |stem| stem)
}

/// `rollout-<time>-<id>[_<rollout>].jsonl`.
fn codex_files() -> HashMap<String, Vec<PathBuf>> {
    let mut all = Vec::new();
    for root in crate::session_homes::roots(Tool::Codex, "sessions") {
        for_each_codex_rollout(&root, &mut |f| all.push(f.path()));
    }
    by_uuid(all.into_iter())
}

/// `<slug>/chats/session-<time>-<first 8 of the id>.jsonl`.
fn gemini_files() -> HashMap<String, Vec<PathBuf>> {
    let tmp = crate::paths::home_dir().map(|h| h.join(".gemini").join("tmp"));
    by_name(tmp.iter().flat_map(|t| listed(t)).flat_map(|slug| listed(&slug.join("chats"))), |stem| stem.rsplit('-').next().unwrap_or(stem))
}

/// `<folder>/<time>_<id>.jsonl`.
fn pi_files() -> HashMap<String, Vec<PathBuf>> {
    let root = crate::paths::home_dir().map(|h| h.join(".pi").join("agent").join("sessions"));
    by_uuid(root.iter().flat_map(|r| listed(r)).flat_map(|d| listed(&d)))
}

/// `<root>/<folder>/<id>`, by the id.
fn dirs_two_down(roots: impl IntoIterator<Item = PathBuf>) -> HashMap<String, Vec<PathBuf>> {
    let mut out: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for dir in roots.into_iter().flat_map(|r| listed(&r)).flat_map(|d| listed(&d)) {
        out.entry(name_of(&dir)).or_default().push(dir);
    }
    out
}

fn grok_folder(dir: &Path) -> Option<String> {
    let summary = fs::read_to_string(dir.join("summary.json")).ok()?;
    let summary = serde_json::from_str::<serde_json::Value>(&summary).ok()?;
    let subagent = [text(&summary, "/session_kind"), text(&summary, "/info/session_kind")].iter().any(|k| k == "subagent");
    (!subagent).then(|| text(&summary, "/info/cwd"))
}

fn codex_folder(file: &Path, id: &str) -> Option<String> {
    let header = first_line(file)?;
    let payload = header.get("payload")?;
    (text(payload, "/id") == id && !codex_payload_is_subagent(payload)).then(|| text(payload, "/cwd"))
}

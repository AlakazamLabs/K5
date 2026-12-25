//! Where a chat was held, asked by its id alone.
//!
//! Every tool files its chats its own way: by folder (Claude Code, Cursor,
//! Grok), in one store (Codex, Gemini, Pi) or in a database (Hermes, agy).
//! [`ChatPlaces`] looks an id up in the tool's own files and says which
//! folder the chat names, or, where it names none, what the tool called the
//! folder's place. The whole-store walks run once, when the first id of that
//! tool is asked for.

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
}

/// Finds chats by id. Keep one for a whole list of ids.
#[derive(Default)]
pub struct ChatPlaces {
    claude: OnceCell<HashMap<String, Vec<PathBuf>>>,
    claude_history: OnceCell<HashMap<String, String>>,
    codex: OnceCell<HashMap<String, String>>,
    gemini: OnceCell<HashMap<String, String>>,
    pi: OnceCell<HashMap<String, String>>,
}

impl ChatPlaces {
    /// Every place `provider` keeps the chat `id` in; empty: it has none
    /// such, or doesn't say where.
    pub fn of(&self, provider: &str, id: &str) -> Vec<Place> {
        if !crate::llm_accounts::pins::valid_conversation_id(id) {
            return Vec::new();
        }
        let named = |folder: Option<String>| folder.map(|f| Place { folder: Some(f).filter(|f| !f.is_empty()), filed_as: None }).into_iter().collect();
        match provider {
            "claude" => match self.claude.get_or_init(claude_files).get(id) {
                Some(files) => files.iter().map(|f| Place { folder: claude_transcript_cwd(f), filed_as: f.parent().map(name_of) }).collect(),
                // Only its history still knows it (the file is gone).
                None => named(self.claude_history.get_or_init(|| folders(parse_claude_sessions(None))).get(id).cloned()),
            },
            "cursor" => cursor_places(id),
            "grok" => named(grok_folder(id)),
            "codex" => named(self.codex.get_or_init(|| folders(parse_codex_sessions(None))).get(id).cloned()),
            "gemini" => named(self.gemini.get_or_init(|| folders(parse_gemini_sessions(None))).get(id).cloned()),
            "pi" => named(self.pi.get_or_init(|| folders(parse_pi_sessions(None))).get(id).cloned()),
            "hermes" | "agy" => named(folder_in_shared_store(id)),
            _ => Vec::new(),
        }
    }
}

fn name_of(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn folders(rows: Result<Vec<ChatSession>, String>) -> HashMap<String, String> {
    rows.unwrap_or_default().into_iter().map(|s| (s.session_id, s.project)).collect()
}

/// Every Claude chat file of every Claude home, by the chat's id.
fn claude_files() -> HashMap<String, Vec<PathBuf>> {
    let mut out: HashMap<String, Vec<PathBuf>> = HashMap::new();
    let list = |dir: &Path| fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    for projects in crate::session_homes::roots(Tool::Claude, "projects") {
        for file in list(&projects).flat_map(|dir| list(&dir).collect::<Vec<_>>()) {
            if file.extension().is_some_and(|e| e == "jsonl") {
                out.entry(file.file_stem().unwrap_or_default().to_string_lossy().into_owned()).or_default().push(file);
            }
        }
    }
    out
}

fn cursor_places(id: &str) -> Vec<Place> {
    let Some(chats) = crate::paths::home_dir().map(|h| h.join(".cursor").join("chats")) else { return Vec::new() };
    let dirs = fs::read_dir(chats).into_iter().flatten().flatten().map(|e| e.path());
    dirs.filter(|d| d.join(id).join("store.db").is_file()).map(|d| Place { folder: None, filed_as: Some(name_of(&d)) }).collect()
}

fn grok_folder(id: &str) -> Option<String> {
    let transcript = crate::chat_continue::locate_continue_transcript("grok", id, "")?;
    let summary = fs::read_to_string(transcript.with_file_name("summary.json")).ok()?;
    let summary: serde_json::Value = serde_json::from_str(&summary).ok()?;
    Some(summary.pointer("/info/cwd").and_then(|v| v.as_str()).unwrap_or_default().to_string())
}

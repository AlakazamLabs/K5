//! Which chats a login below Admin has to do with: those of the registered
//! workspaces.
//!
//! The tools keep every chat of the server's account in one place, those
//! begun outside any workspace too. [`MemberChats::has`] is the one answer to
//! "is this chat a workspace's", and every `/cli/chat/*` door that names or
//! lists chats asks it. A chat whose folder nothing tells is none.
//!
//! **Who it holds.** A live Connect login below Admin
//! ([`crate::fs_scope::scoped_login`]). For everyone else there is no
//! [`MemberChats`], and the doors answer for every chat.
//!
//! **The answer** for a chat that is no workspace's is the one for a chat
//! that doesn't exist.

use std::collections::HashMap;

use k2_core::chat_history::{md5_hex, ChatPlaces, ChatSession, ClaudeFolders, Place};
use serde_json::Value;

use crate::cli_response::CliResponse;
use crate::fs_scope::Reach;

/// The chats of the registered workspaces. Read once per request.
pub struct MemberChats {
    reach: Reach,
    /// The workspaces' folders, as a tool may have been given them.
    folders: Vec<String>,
    claude: std::cell::OnceCell<Vec<ClaudeFolders>>,
    /// The folders asked about, each looked up once.
    asked: std::cell::RefCell<HashMap<String, bool>>,
    places: ChatPlaces,
}

impl MemberChats {
    /// For the login of a GET's params; `None`: a caller this doesn't hold.
    pub fn of(params: &HashMap<String, String>) -> Option<MemberChats> {
        crate::fs_scope::scoped_login_in(params).map(|_| MemberChats::now())
    }

    fn now() -> MemberChats {
        let reach = Reach::now();
        let listed = k2_core::projects_ops::projects_list().unwrap_or_default().into_iter().map(|p| p.path).filter(|p| reach.has_folder(p));
        let folders = listed.chain(reach.roots().iter().map(|r| r.to_string_lossy().into_owned())).collect();
        MemberChats { reach, folders, claude: Default::default(), asked: Default::default(), places: ChatPlaces::default() }
    }

    /// Is this chat a registered workspace's?
    pub fn has(&self, provider: &str, id: &str) -> bool {
        let (provider, id) = (provider.trim(), id.trim());
        let places = self.places.of(provider, id);
        places.iter().any(|p| self.has_place(provider, p)) || (places.iter().all(|p| p.folder.is_none() && provider != "cursor") && self.known(provider, id))
    }

    /// `provider:id`, as the names and pins are kept.
    pub fn has_key(&self, key: &str) -> bool {
        key.split_once(':').is_some_and(|(provider, id)| self.has(provider, id))
    }

    /// A listed chat. The list has read its folder already, or has it by the
    /// same rule ([`ClaudeFolders`]); an archived one's is where it was archived.
    pub fn has_row(&self, row: &ChatSession) -> bool {
        if !row.project.is_empty() && !row.archived {
            return self.in_a_workspace(&row.project);
        }
        self.has(&row.provider, &row.session_id)
    }

    fn in_a_workspace(&self, folder: &str) -> bool {
        *self.asked.borrow_mut().entry(folder.to_string()).or_insert_with(|| self.reach.has_folder(folder))
    }

    fn has_place(&self, provider: &str, place: &Place) -> bool {
        if place.folder.as_ref().is_some_and(|f| self.in_a_workspace(f)) {
            return true;
        }
        match (&place.filed_as, &place.file) {
            // A chat that names no folder, or one of another computer, is
            // where Claude filed it, when that surely can only be here.
            (Some(filed), Some(file)) if provider == "claude" => {
                let ours = self.claude.get_or_init(|| self.folders.iter().map(|f| ClaudeFolders::of(f)).collect());
                ours.iter().any(|w| w.fits(filed) && w.has(file))
            }
            // Cursor files by folder alone.
            (Some(filed), _) => self.folders.iter().any(|f| md5_hex(f.as_bytes()) == *filed),
            _ => false,
        }
    }

    /// What K2 itself recorded, for a chat its tool says no folder of: a
    /// workspace's tab, main chat, imported or archived chat, or a tab that
    /// runs now.
    fn known(&self, provider: &str, id: &str) -> bool {
        use k2_core::workspace_session_handles as handles;
        let pane = handles::normalize_pane_key(id);
        let recorded = k2_core::db::read(|conn| {
            let of_tab = conn.query_row(
                "SELECT project_id FROM workspace_tab_sessions WHERE pane_group_id = ?1 LIMIT 1",
                rusqlite::params![pane],
                |r| r.get::<_, String>(0),
            );
            let project = of_tab.ok().or_else(|| handles::project_id_for_session_id(conn, id).ok().flatten());
            let folder = project.and_then(|p| conn.query_row("SELECT path FROM projects WHERE id = ?1", rusqlite::params![p], |r| r.get::<_, String>(0)).ok());
            folder.or_else(|| {
                conn.query_row(
                    "SELECT archive_project_path FROM chat_session_names WHERE provider = ?1 AND session_id = ?2 AND archived = 1",
                    rusqlite::params![provider, id],
                    |r| r.get::<_, Option<String>>(0),
                )
                .ok()
                .flatten()
            })
        });
        if let Some(folder) = recorded {
            return self.reach.has_folder(&folder);
        }
        crate::v2_session_map::lookup_by_agent_name(&format!("tab-{pane}"))
            .and_then(|s| s.cwd.as_ref().map(|c| self.reach.has_folder(&c.to_string_lossy())))
            .unwrap_or(false)
    }
}

/// The POST doors that name one chat, before their handlers run: `Some` is
/// the answer for a chat that is no workspace's. A body the handler can't
/// read goes on to its own 400.
pub fn gate(path: &str, query: &str, owner_token: &str, body: &[u8]) -> Option<CliResponse> {
    let (id_field, continued) = match path {
        "/cli/chat/rename" | "/cli/chat/toggle-pin" | "/cli/chat/release-names" | "/cli/chat/archive" | "/cli/chat/restore" => ("session_id", false),
        "/cli/chat/continue-seed" => ("sessionId", true),
        _ => return None,
    };
    crate::fs_scope::scoped_login(query, owner_token)?;
    let v: Value = serde_json::from_slice(body).ok()?;
    let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
    let (provider, id) = (text("provider"), text(id_field));
    let passes = match provider.is_empty() || id.is_empty() {
        // The seed's own handler answers a request that names no chat.
        true => continued,
        false => MemberChats::now().has(&provider, &id),
    };
    if passes {
        return None;
    }
    if continued {
        // What the seed says when it finds no such chat.
        return Some(match text("mode").as_str() {
            "full" => CliResponse::bad_request("no readable transcript"),
            _ => CliResponse::bad_request("no turns"),
        });
    }
    Some(CliResponse {
        status: "404 Not Found",
        content_type: "application/json",
        body: serde_json::json!({ "error": "chat not found", "code": "chat_not_found" }).to_string(),
    })
}

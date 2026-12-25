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

use k2_core::chat_history::{claude_project_hash, md5_hex, ChatPlaces, ChatSession, Place};
use serde_json::Value;

use crate::cli_response::CliResponse;
use crate::fs_scope::Reach;

/// The chats of the registered workspaces. Read once per request.
pub struct MemberChats {
    reach: Reach,
    /// The workspaces' folders, as a tool may have been given them.
    folders: Vec<String>,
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
        MemberChats { reach, folders, places: ChatPlaces::default() }
    }

    /// Is this chat a registered workspace's?
    pub fn has(&self, provider: &str, id: &str) -> bool {
        let (provider, id) = (provider.trim(), id.trim());
        let places = self.places.of(provider, id);
        // Cursor files by folder alone. Claude's name for a folder fits more
        // than one: without the chat's own word it tells nothing.
        let mut told = places.iter().filter(|p| p.folder.is_some() || provider == "cursor").peekable();
        match told.peek() {
            Some(_) => told.any(|p| self.has_place(provider, p)),
            None => self.known(provider, id),
        }
    }

    /// `provider:id`, as the names and pins are kept.
    pub fn has_key(&self, key: &str) -> bool {
        key.split_once(':').is_some_and(|(provider, id)| self.has(provider, id))
    }

    /// A listed chat. The row's folder counts where it is the chat's own
    /// word; Claude's may be the folder the list was asked for.
    pub fn has_row(&self, row: &ChatSession) -> bool {
        if row.provider != "claude" && !row.archived && !row.project.is_empty() {
            return self.reach.has_folder(&row.project);
        }
        self.has(&row.provider, &row.session_id)
    }

    fn has_place(&self, provider: &str, place: &Place) -> bool {
        match (&place.folder, &place.filed_as) {
            // A chat that came with a cloned workspace may name a folder of
            // the computer it came from: then its place here counts.
            (Some(f), Some(filed)) if !std::path::Path::new(f).exists() => self.reach.has_folder(f) || self.filed(provider, filed),
            (Some(f), _) => self.reach.has_folder(f),
            (None, Some(filed)) => self.filed(provider, filed),
            (None, None) => false,
        }
    }

    fn filed(&self, provider: &str, filed: &str) -> bool {
        self.folders.iter().any(|f| match provider {
            "cursor" => md5_hex(f.as_bytes()) == filed,
            _ => claude_project_hash(f) == filed,
        })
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
    if provider.is_empty() || id.is_empty() || MemberChats::now().has(&provider, &id) {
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

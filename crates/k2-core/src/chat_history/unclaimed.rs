//! The newest conversation of a folder that no other chat has.
//!
//! Two questions, two answers when another chat has the folder's newest:
//! - what to RESUME ([`detect_session_for_chat`], [`skip_claimed`]): the
//!   newest one nobody has;
//! - what a chat that JUST STARTED is in ([`newest_if_free`]): none. Its
//!   own isn't written yet, and an older one is never it.

use std::collections::HashSet;

use super::*;

/// `newest`, a provider's newest conversation for `project_path`, or, when
/// another chat has it (`claimed`), the newest one begun in that very folder
/// that nobody has and the provider can resume (Claude's history also names
/// chats that are gone). A worktree has no second choice: some providers'
/// lists don't tell its conversations from its project's.
pub fn skip_claimed(
    provider: &str,
    project_path: &str,
    newest: Option<String>,
    claimed: &HashSet<String>,
) -> Option<String> {
    let newest = newest?;
    if !claimed.contains(&newest) {
        return Some(newest);
    }
    if resolve_root_project_path(project_path) != project_path {
        return None;
    }
    let resume = crate::workspace::provider_resume::provider_resume_for_provider(provider)?;
    let filter = Some(project_path);
    let mut listed = match provider {
        "claude" => parse_claude_sessions(filter),
        "cursor" => parse_cursor_sessions(filter),
        "gemini" => parse_gemini_sessions(filter),
        "pi" => parse_pi_sessions(filter),
        "codex" => parse_codex_sessions(filter),
        "grok" => parse_grok_sessions(filter),
        "hermes" => parse_hermes_sessions(filter),
        "agy" => parse_agy_sessions(filter),
        _ => return None,
    }
    .map_err(|e| crate::log_debug!("[chat-history] list {provider} conversations: {e}"))
    .ok()?;
    let folder = project_path.trim_end_matches('/');
    listed.sort_by_key(|s| std::cmp::Reverse(s.timestamp));
    listed
        .into_iter()
        // Cursor names no folder: it lists this one's only.
        .filter(|s| s.project.is_empty() || same_cwd(&s.project, folder))
        .map(|s| s.session_id)
        .find(|id| !claimed.contains(id) && resume.session_file_exists(id, project_path))
}

/// Every conversation a chat other than the pinned one of the workspace at
/// `project_path` has.
fn claimed_by_tabs(project_path: &str) -> HashSet<String> {
    let db = crate::db::shared();
    let conn = db.lock();
    let project_id = crate::workspace::agent_identity::resolve_project_id(&conn, project_path).unwrap_or_default();
    crate::sidecar::claimed_by_other_chats(&conn, &project_id, &project_id)
}

/// The conversation to resume in `folder` for one chat of the workspace at
/// `project_path`: the tab of `pane_group_id`, or its pinned chat (`None`).
/// A tab K2 already knows the conversation of gets that one; otherwise
/// [`detect_active_session`], or the newest no other chat has.
pub fn detect_session_for_chat(
    provider: &str,
    folder: &str,
    project_path: &str,
    pane_group_id: Option<&str>,
) -> Result<Option<String>, String> {
    let claimed = match pane_group_id {
        Some(pane) => {
            let db = crate::db::shared();
            let conn = db.lock();
            // By the pane alone: a worktree tab's folder is no workspace.
            let own: Option<String> = conn
                .query_row(
                    "SELECT MAX(session_id) FROM workspace_tab_sessions \
                     WHERE pane_group_id = ?1 AND TRIM(session_id) != ''",
                    [pane],
                    |r| r.get(0),
                )
                .map_err(|e| format!("read the tab's conversation: {e}"))?;
            if own.is_some() {
                return Ok(own);
            }
            crate::sidecar::claimed_conversation_ids(&conn)
        }
        None => claimed_by_tabs(project_path),
    };
    Ok(skip_claimed(provider, folder, detect_active_session(provider, folder)?, &claimed))
}

/// [`detect_active_session`] for the pinned chat of the workspace at
/// `project_path`, or none when another chat has that conversation.
pub fn newest_if_free(provider: &str, project_path: &str) -> Result<Option<String>, String> {
    let claimed = claimed_by_tabs(project_path);
    Ok(detect_active_session(provider, project_path)?.filter(|id| !claimed.contains(id)))
}

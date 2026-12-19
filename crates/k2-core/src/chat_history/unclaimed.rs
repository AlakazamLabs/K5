//! The newest conversation of a folder that no other open chat has.
//!
//! Two questions, two answers when an open chat has the folder's newest:
//! - what to RESUME ([`newest_to_resume`], [`skip_held`]): the newest other
//!   one begun in that folder;
//! - what a chat that JUST STARTED is in ([`newest_unless_held`]): none. Its
//!   own isn't written yet, and an older one is never it.
//!
//! "Has" is [`crate::sidecar::held_by_open_chats`]: a closed tab has nothing.

use std::collections::HashSet;

use super::*;

/// `newest`, a provider's newest conversation for `folder`, or, when an open
/// chat has it (`held`), the newest one begun in that very folder that none
/// has and the provider can resume (Claude's history also names chats that
/// are gone).
pub fn skip_held(provider: &str, folder: &str, newest: Option<String>, held: &HashSet<String>) -> Option<String> {
    let newest = newest?;
    if !held.contains(&newest) {
        return Some(newest);
    }
    let resume = crate::workspace::provider_resume::provider_resume_for_provider(provider)?;
    let folder = folder.trim_end_matches('/');
    // Listed for the whole project, so each one names the folder it ran in.
    let root = resolve_root_project_path(folder);
    let filter = Some(root);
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
    listed.sort_by_key(|s| std::cmp::Reverse(s.timestamp));
    listed
        .into_iter()
        // Cursor names no folder: what it lists is the project's own.
        .filter(|s| if s.project.is_empty() { folder == root } else { same_folder(&s.project, folder) })
        .map(|s| s.session_id)
        .find(|id| !held.contains(id) && resume.session_file_exists(id, folder))
}

/// One folder, also when the two spell it differently (a symlink, letter
/// case on a Mac).
fn same_folder(a: &str, b: &str) -> bool {
    same_cwd(a, b) || matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// What the open chats of the workspace at `project_path` have, but for the
/// one asking: the tab of `pane_group_id`, or the pinned chat (`None`).
fn held_by_others(provider: &str, project_path: &str, pane_group_id: Option<&str>) -> HashSet<String> {
    let project_id = {
        let db = crate::db::shared();
        let conn = db.lock();
        crate::workspace::agent_identity::resolve_project_id(&conn, project_path)
    };
    project_id.map_or_else(HashSet::new, |id| {
        crate::sidecar::held_by_open_chats(&id, provider, pane_group_id.unwrap_or(&id))
    })
}

/// The conversation to resume in `folder` for a chat of the workspace at
/// `project_path`: a new tab (`pane_group_id`), or its pinned chat (`None`).
pub fn newest_to_resume(
    provider: &str,
    folder: &str,
    project_path: &str,
    pane_group_id: Option<&str>,
) -> Result<Option<String>, String> {
    let newest = detect_active_session(provider, folder)?;
    Ok(skip_held(provider, folder, newest, &held_by_others(provider, project_path, pane_group_id)))
}

/// [`detect_active_session`] for the pinned chat of the workspace at
/// `project_path` that just started, or none when an open tab has that one.
pub fn newest_unless_held(provider: &str, project_path: &str) -> Result<Option<String>, String> {
    let held = held_by_others(provider, project_path, None);
    Ok(detect_active_session(provider, project_path)?.filter(|id| !held.contains(id)))
}

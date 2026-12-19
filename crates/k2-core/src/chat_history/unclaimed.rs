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
/// chat has it (`held`) or the provider found none under that spelling of
/// the folder, the newest one begun in that very folder that none has and
/// the provider can resume (Claude's history also names chats that are
/// gone).
pub fn skip_held(provider: &str, folder: &str, newest: Option<String>, held: &HashSet<String>) -> Option<String> {
    match newest {
        Some(newest) if !held.contains(&newest) => Some(newest),
        _ => newest_in_folder(provider, folder, held),
    }
}

/// The newest conversation of `provider` begun in `folder`, under any
/// spelling of it ([`Family::spellings`]), that isn't in `skip` and can be
/// resumed.
pub fn newest_in_folder(provider: &str, folder: &str, skip: &HashSet<String>) -> Option<String> {
    let resume = crate::workspace::provider_resume::provider_resume_for_provider(provider)?;
    // Listed for the whole project, so each one names the folder it ran in.
    let family = Family::of(folder);
    let mut listed = Vec::new();
    for root in family.spellings() {
        let filter = Some(root);
        let found = match provider {
            "claude" => parse_claude_sessions(filter),
            "cursor" => parse_cursor_sessions(filter),
            "gemini" => parse_gemini_sessions(filter),
            "pi" => parse_pi_sessions(filter),
            "codex" => parse_codex_sessions(filter),
            "grok" => parse_grok_sessions(filter),
            "hermes" => parse_hermes_sessions(filter),
            "agy" => parse_agy_sessions(filter),
            _ => return None,
        };
        match found {
            Ok(found) => listed.extend(found.into_iter().map(|s| (s, root))),
            Err(e) => crate::log_debug!("[chat-history] list {provider} conversations: {e}"),
        }
    }
    listed.sort_by_key(|(s, _)| std::cmp::Reverse(s.timestamp));
    listed
        .into_iter()
        .filter(|(s, _)| !skip.contains(&s.session_id))
        // Cursor names no folder: what it lists is the project's own.
        .filter(|(s, root)| same_folder(if s.project.is_empty() { root } else { &s.project }, folder))
        .find(|(s, root)| resume.session_file_exists(&s.session_id, root))
        .map(|(s, _)| s.session_id)
}

/// The conversation to resume in `folder` for a chat of the workspace at
/// `project_path`: a new tab (`pane_group_id`), or its pinned chat (`None`).
pub fn newest_to_resume(
    provider: &str,
    folder: &str,
    project_path: &str,
    pane_group_id: Option<&str>,
) -> Result<Option<String>, String> {
    let newest = detect_active_session(provider, without_end_slash(folder))?;
    Ok(skip_held(provider, folder, newest, &crate::sidecar::held_by_open_chats(project_path, provider, pane_group_id)))
}

/// [`detect_active_session`] for the pinned chat of the workspace at
/// `project_path` that just started, or none when an open tab has that one.
pub fn newest_unless_held(provider: &str, project_path: &str) -> Result<Option<String>, String> {
    let held = crate::sidecar::held_by_open_chats(project_path, provider, None);
    let newest = detect_active_session(provider, project_path)?;
    let newest = newest.or_else(|| newest_in_folder(provider, project_path, &HashSet::new()));
    Ok(newest.filter(|id| !held.contains(id)))
}

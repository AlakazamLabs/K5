//! Whose workspace a request is for, and whether the paths it names stay in
//! the asker's own, for the card rules (`permission::generic`).

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use super::said::{self, Said};
use super::walls::Refused;
use crate::fs_scope::{self, Reach};

/// The line for files and git: no general card does what an agent's own
/// shell, its person or another agent does.
pub(crate) const FILES_REASON: &str =
    "Use your own shell for files and git in your workspace. For another folder, ask your person in the Thread; for another workspace, message its agent.";

/// A path as the routes read it: `~/` is the user home.
fn expand(v: &str) -> PathBuf {
    let home = v.strip_prefix('~').filter(|rest| rest.is_empty() || rest.starts_with('/')).zip(k2_core::paths::home_dir());
    match home {
        Some((rest, home)) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(v),
    }
}

/// The request names a path outside the asker's own workspace, or one in it
/// that a link leads out of. A card runs as a person, who reaches more.
pub(crate) fn outside(req: &Refused<'_>, said: Option<&Said>) -> bool {
    let folders: Vec<(PathBuf, String)> = k2_core::projects_ops::projects_list()
        .unwrap_or_default()
        .into_iter()
        .filter(|p| !p.path.trim().is_empty())
        .map(|p| (fs_scope::resolve(&p.path).unwrap_or_else(|| PathBuf::from(&p.path)), p.id))
        .collect();
    let Some((own, _)) = folders.iter().find(|(_, id)| id == req.workspace_id) else { return true };
    let reach = Reach::with_roots(vec![own.clone()]);
    let leaves = |p: &Path| {
        let Some(real) = fs_scope::resolve(&p.to_string_lossy()) else { return true };
        // The CLI names the agent's own folder on every request.
        real != *own
            && (reach.refusal_for(&real).is_some()
                || reach.check_tree(&real).is_err()
                || folders.iter().any(|(f, id)| id != req.workspace_id && (f.starts_with(&real) || (real.starts_with(f) && f.starts_with(own)))))
    };
    said::texts(req, said).iter().any(|v| {
        let v = expand(v);
        let path = own.join(&v);
        is_there(&v, &path, own) && leaves(&path)
    })
}

/// Does this text name a place, and not only a word? It goes up, it is
/// there, or a folder on the way to it is (or a link, wherever it leads).
fn is_there(v: &Path, path: &Path, own: &Path) -> bool {
    let on_the_way = |p: &Path| p.parent().is_some() && p != own && !own.starts_with(p) && std::fs::symlink_metadata(p).is_ok();
    v.components().any(|c| c == Component::ParentDir)
        || std::fs::symlink_metadata(path).is_ok()
        || path.ancestors().skip(1).any(on_the_way)
        || (v.is_absolute() && path.ancestors().skip(1).any(|p| p.parent().is_some() && own.starts_with(p) && p != own))
}

/// The line for a request that acts for the workspace `id`, which is named
/// only to an agent that is connected to it.
pub(crate) fn other_reason(asker: &str, id: &str, plain: &str) -> String {
    if !k2_core::connections::are_local_peers(asker, id) {
        return plain.to_string();
    }
    let handle = super::present::workspace_handle(id);
    format!("It acts for {handle}'s workspace, and an agent acts only for its own: message {handle} to do it.")
}

/// The same request, from its kept parts.
pub(crate) fn kept<'a>(
    workspace_id: &'a str,
    method: &'a str,
    path: &'a str,
    params: &'a HashMap<String, String>,
    body: Option<&'a Value>,
) -> Refused<'a> {
    static NO_ANSWER: Value = Value::Null;
    Refused { status: 403, method, path, params, body, response: &NO_ANSWER, workspace_id }
}

#[cfg(test)]
#[path = "whose_tests.rs"]
mod tests;

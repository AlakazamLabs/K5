//! What a fenced session reads of the system folders where they are too full
//! to be listed entry by entry.
//!
//! A system folder with something closed in it (another workspace, K5's own
//! files) is opened by its other entries, and a view with more of them than
//! a start can carry is refused ([`super::spec_json`]). A server's `/tmp` can
//! hold that many, and no session needs what others left there: each has a
//! temp folder of its own. So a `/tmp` that is too full stays closed as a
//! whole and the session starts. `/var` and `/opt` hold what programs need,
//! and keep the refusal.

use super::*;

/// The read-only rules, and whether `/tmp` was left closed for them.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Listed {
    pub ro: Vec<String>,
    pub tmp_closed: bool,
}

/// `base` resolved and opened around `closed` ([`resolve_then_carve`]), when
/// that takes at most `room` bytes. Else, in this order:
/// 1. with `tmp` (each name of `/tmp`) closed, where it was listed. That is
///    less than before: the rule for `/tmp` and every entry of it go, and what
///    has a rule of its own there (this workspace, K5's programs) keeps it.
/// 2. Around `there` too: `closed` without the registered folders that are
///    gone. One is counted as long as that costs no start, since it can come
///    back while the session runs (a disk, a worktree made again).
///
/// Where nothing fits, the first list: the start is refused with its words.
pub(super) fn listed(base: &[String], closed: Vec<PathBuf>, there: impl FnOnce() -> Vec<PathBuf>, tmp: &[PathBuf], room: usize) -> Listed {
    let whole = resolve_then_carve(base, &closed);
    if size(&whole) <= room {
        return Listed { ro: whole, tmp_closed: false };
    }
    let tmp_closed = closed.iter().any(|c| tmp.iter().any(|t| c != t && c.starts_with(t)));
    let fits = |mut around: Vec<PathBuf>| {
        if tmp_closed {
            around.extend(tmp.iter().cloned());
        }
        let ro = resolve_then_carve(base, &around);
        (size(&ro) <= room).then_some(Listed { ro, tmp_closed })
    };
    // Without a `/tmp` to close, the first step is the list that didn't fit.
    if let Some(l) = Some(closed).filter(|_| tmp_closed).and_then(&fits).or_else(|| fits(there())) {
        return l;
    }
    Listed { ro: whole, tmp_closed: false }
}

/// The bytes `rules` take in the start's plan.
pub(super) fn size(rules: &[String]) -> usize {
    serde_json::to_string(rules).map_or(usize::MAX, |t| t.len())
}

/// Is a registered folder gone (and not only out of reach)? A link that leads
/// nowhere is there, also when its name ends in a slash.
pub(super) fn is_gone(p: &Path) -> bool {
    std::fs::symlink_metadata(p.components().collect::<PathBuf>()).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

/// What people read in the terminal of a session that got no `/tmp`.
pub(super) fn words() -> String {
    format!(
        "this server's system folders hold more entries than the folder fence can list, so it keeps /tmp closed, where other workspaces \
         or {}'s own files lie. This agent can't read /tmp; it has a temp folder of its own.",
        crate::brand::PRODUCT_NAME
    )
}

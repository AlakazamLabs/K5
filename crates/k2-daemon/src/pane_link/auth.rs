//! Who may call `/pane/*` (§3.3).
//!
//! 1. **The peer check, on every call:** the caller must be the session's
//!    direct PTY child, matched by pid and process start time against what
//!    S8 recorded at spawn (`pane_sessions.pty_pid`, `pty_start_time`).
//!    The peer pid comes from the socket (`socket_peer_pid`), the start
//!    time from the process table (`ProcKey` / `ProcessTable`). A platform
//!    that can't report the peer is refused. Before the PTY child is
//!    recorded the answer is "not ready, retry", never a refusal for good.
//! 2. **The credential:** hello redeems the claim with the pane's secret
//!    (`k2_core::pane::sessions::redeem`); later requests present the
//!    secret in `X-K2-Pane-Link`, compared in constant time.
//! 3. **The hook token is refused** on every `/pane/*` route: the agent
//!    below the pane holds it.
//!
//! **Under Agent Isolation.** With identity only, the exec helper
//! exec()s, so the PTY child is the pane and this check means what it
//! says. With the fence on, the fence's socket block keeps the helper as
//! the PTY child and the helper makes every `connect()` itself, on the
//! caller's behalf: the socket's peer is then the helper for every process
//! in the session, the vendor CLI and its tools included, so this check
//! would pass them all. It fails OPEN there, not closed. That is why a
//! fenced session never takes the pane: the launch keeps typed keys
//! (`fenced`, decided before the mint) and `finish_pane_start` refuses one
//! that got through.

use k2_core::agent_hooks::owner::{ProcKey, ProcessTable};

/// What the peer check decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerVerdict {
    /// The caller is the session's PTY child.
    Pane,
    /// The PTY child is not recorded yet: retry shortly.
    NotReady,
    /// Refused: not the PTY child, a recycled pid, or a platform that
    /// can't say who called.
    Refused(&'static str),
}

/// How long a "not ready" pane waits before it retries, in milliseconds.
pub const NOT_READY_RETRY_MS: u64 = 250;

/// Is the socket's peer (`peer_pid`, from the OS) the PTY child recorded
/// at spawn (`recorded`)? Pid and start time must both match.
pub fn peer_is_pane(recorded: Option<ProcKey>, peer_pid: Option<u32>, table: &dyn ProcessTable) -> PeerVerdict {
    let Some(peer_pid) = peer_pid else {
        return PeerVerdict::Refused("this platform can't report the calling process");
    };
    let Some(recorded) = recorded else {
        return PeerVerdict::NotReady;
    };
    if i64::from(peer_pid) != i64::from(recorded.pid) {
        return PeerVerdict::Refused("not the session's PTY child");
    }
    match table.info(recorded.pid) {
        Some(info) if info.start_time == recorded.start_time => PeerVerdict::Pane,
        Some(_) => PeerVerdict::Refused("the PTY child's pid was reused"),
        None => PeerVerdict::Refused("the PTY child is gone"),
    }
}

/// Does the request carry the session's hook token (or any bearer, or a
/// `token=` query)? Such a request is refused on `/pane/*`.
pub fn carries_hook_token(head: &str, query: &str) -> bool {
    let has_auth_header = head.lines().skip(1).any(|l| {
        l.split_once(':').is_some_and(|(name, _)| name.trim().eq_ignore_ascii_case("authorization"))
    });
    // The key percent-decoded, so `%74oken=` is `token=` too.
    let has_token_query = query.split('&').any(|kv| percent_decode(kv.split('=').next().unwrap_or("")) == "token");
    has_auth_header || has_token_query
}

/// `%XX` decoded (and `+` as a space, as a form decoder reads it); a bad
/// escape is kept as it is.
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok());
                match hex {
                    Some(v) => {
                        out.push(v);
                        i += 3;
                    }
                    None => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use k2_core::agent_hooks::owner::ProcInfo;

    struct Table(Vec<ProcInfo>);
    impl ProcessTable for Table {
        fn info(&self, pid: i32) -> Option<ProcInfo> {
            self.0.iter().copied().find(|p| p.pid == pid)
        }
    }

    fn table() -> Table {
        Table(vec![
            ProcInfo { pid: 500, ppid: 400, start_time: 9_000 },
            // The pane's own child and a same-uid sibling.
            ProcInfo { pid: 501, ppid: 500, start_time: 9_100 },
            ProcInfo { pid: 502, ppid: 400, start_time: 9_200 },
        ])
    }

    const PANE: ProcKey = ProcKey { pid: 500, start_time: 9_000 };

    #[test]
    fn only_the_recorded_pty_child_passes() {
        assert_eq!(peer_is_pane(Some(PANE), Some(500), &table()), PeerVerdict::Pane);
        assert!(matches!(peer_is_pane(Some(PANE), Some(501), &table()), PeerVerdict::Refused(_)), "the pane's child");
        assert!(matches!(peer_is_pane(Some(PANE), Some(502), &table()), PeerVerdict::Refused(_)), "a sibling");
    }

    /// A recycled pid: the same pid, another start time.
    #[test]
    fn a_recycled_pid_is_refused() {
        let recycled = ProcKey { pid: 500, start_time: 8_999 };
        assert_eq!(
            peer_is_pane(Some(recycled), Some(500), &table()),
            PeerVerdict::Refused("the PTY child's pid was reused")
        );
        assert!(matches!(peer_is_pane(Some(ProcKey { pid: 777, start_time: 1 }), Some(777), &table()), PeerVerdict::Refused(_)));
    }

    #[test]
    fn no_peer_is_refused_and_no_record_is_not_ready() {
        assert!(matches!(peer_is_pane(Some(PANE), None, &table()), PeerVerdict::Refused(_)));
        assert!(matches!(peer_is_pane(None, None, &table()), PeerVerdict::Refused(_)), "no peer beats no record");
        assert_eq!(peer_is_pane(None, Some(500), &table()), PeerVerdict::NotReady);
    }

    #[test]
    fn any_bearer_or_token_query_counts_as_the_hook_token() {
        assert!(carries_hook_token("POST /pane/ack HTTP/1.1\r\nAuthorization: Bearer x.y\r\n", ""));
        assert!(carries_hook_token("POST /pane/ack HTTP/1.1\r\nauthorization: Basic x\r\n", ""));
        assert!(carries_hook_token("GET /pane/commands HTTP/1.1\r\n", "pane_run_id=r&token=x.y"));
        assert!(!carries_hook_token("POST /pane/ack HTTP/1.1\r\nX-K2-Pane-Link: abc\r\n", "pane_run_id=r"));
        // A percent-encoded key is the same key.
        assert!(carries_hook_token("GET /pane/commands HTTP/1.1\r\n", "pane_run_id=r&%74oken=x.y"));
        assert!(carries_hook_token("GET /pane/commands HTTP/1.1\r\n", "%74%6F%6B%65%6E=x"));
        assert!(!carries_hook_token("GET /pane/commands HTTP/1.1\r\n", "tokens=x&%zz=1&%7"));
    }
}

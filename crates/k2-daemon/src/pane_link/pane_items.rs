//! The pane's own link items: the driver's log lines and its audit records.
//!
//! - **`log`** lines are content-free by the driver's rule, but the daemon
//!   treats them as untrusted text: each is cut to
//!   [`MAX_LOG_LINE_BYTES`], every control character and newline becomes a
//!   space (one item, one line), each session may write
//!   [`LOG_LINES_PER_WINDOW`] lines per [`LOG_WINDOW`] (the rest are dropped
//!   and counted, and the count is logged when the next window opens), and
//!   a line is never parsed or acted on. It goes to the daemon's log under
//!   the K2 session id.
//! - **`audit`** records are typed (a never-ask answer, a refused request):
//!   handed to every sink's [`PaneEventSink::on_audit`](super::sink::PaneEventSink::on_audit)
//!   through the dispatch point and noted in the log.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use k2_core::log_debug;
use k5_agent_link::{AuditKind, LinkAudit, LinkLog, LogLevel, MAX_LOG_LINE_BYTES};

use super::sink::{self, PaneSessionRef};

/// How many log lines one session may write per window.
pub const LOG_LINES_PER_WINDOW: u32 = 30;
/// The rate limit's window.
pub const LOG_WINDOW: Duration = Duration::from_secs(60);
/// The most bytes of an audit record's method or vendor session id kept.
pub const AUDIT_FIELD_MAX_BYTES: usize = 128;

/// `text` made safe for one log line: every control character (newlines,
/// escapes, bidi controls) becomes a space, then it is cut to `max` bytes at
/// a character boundary.
pub fn sanitize(text: &str, max: usize) -> String {
    let mut out: String = text
        .chars()
        .map(|c| {
            let bidi = matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}');
            if c.is_control() || bidi {
                ' '
            } else {
                c
            }
        })
        .collect();
    if out.len() > max {
        let mut end = max;
        while !out.is_char_boundary(end) {
            end -= 1;
        }
        out.truncate(end);
    }
    out
}

/// Per-session windows of the log's rate limit.
#[derive(Debug, Default)]
pub struct RateLimit {
    windows: HashMap<String, Window>,
}

#[derive(Debug)]
struct Window {
    start: Instant,
    admitted: u32,
    dropped: u64,
}

/// What the rate limit says about one line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admit {
    /// Write it; `dropped_before` lines of this session were dropped in the
    /// window that just closed (log that first).
    Yes { dropped_before: u64 },
    /// Drop it (counted).
    No,
}

impl RateLimit {
    pub fn admit(&mut self, session: &str, now: Instant) -> Admit {
        let w = self.windows.entry(session.to_owned()).or_insert(Window { start: now, admitted: 0, dropped: 0 });
        if now.duration_since(w.start) >= LOG_WINDOW {
            let dropped_before = w.dropped;
            *w = Window { start: now, admitted: 1, dropped: 0 };
            return Admit::Yes { dropped_before };
        }
        if w.admitted < LOG_LINES_PER_WINDOW {
            w.admitted += 1;
            Admit::Yes { dropped_before: 0 }
        } else {
            w.dropped += 1;
            Admit::No
        }
    }
}

fn limit() -> &'static Mutex<RateLimit> {
    static LIMIT: OnceLock<Mutex<RateLimit>> = OnceLock::new();
    LIMIT.get_or_init(|| Mutex::new(RateLimit::default()))
}

fn level_word(l: LogLevel) -> &'static str {
    match l {
        LogLevel::Warn => "warn",
        _ => "info",
    }
}

/// One `log` item: written (true) or dropped by the rate limit (false).
pub fn on_log(session: &PaneSessionRef<'_>, log: &LinkLog) -> bool {
    let sid = session.session_id;
    let admit = limit().lock().unwrap_or_else(|e| e.into_inner()).admit(sid, Instant::now());
    match admit {
        Admit::No => false,
        Admit::Yes { dropped_before } => {
            if dropped_before > 0 {
                log_debug!("[pane-log] session={sid}: {dropped_before} driver log lines dropped (over {LOG_LINES_PER_WINDOW} per {}s)", LOG_WINDOW.as_secs());
            }
            log_debug!("[pane-log] session={sid} {}: {}", level_word(log.level), sanitize(&log.line, MAX_LOG_LINE_BYTES));
            true
        }
    }
}

/// One `audit` item: to every sink, and one log line.
pub fn on_audit(session: &PaneSessionRef<'_>, seq: u64, audit: &LinkAudit) {
    let sid = session.session_id;
    sink::each("on_audit", sid, |s| s.on_audit(session, seq, audit));
    let kind = match audit.kind {
        AuditKind::AutoAnswer => "auto_answer",
        AuditKind::RefusedRequest => "refused_request",
    };
    log_debug!(
        "[pane-audit] session={sid} seq={seq}: {kind} method={} vendor_session={}",
        sanitize(&audit.method, AUDIT_FIELD_MAX_BYTES),
        sanitize(&audit.session_id, AUDIT_FIELD_MAX_BYTES)
    );
}

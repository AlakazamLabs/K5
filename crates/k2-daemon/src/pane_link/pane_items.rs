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
//!   their `method` and `session_id` are cut to
//!   [`MAX_AUDIT_FIELD_BYTES`] and cleaned before any sink sees them, then
//!   they are handed to every sink's [`PaneEventSink::on_audit`](super::sink::PaneEventSink::on_audit)
//!   through the dispatch point and noted in the log. The pane folds
//!   repeats into one record with a `count` and limits them a minute;
//!   `at_ms` is the pane's clock.
//! - The rate limit's windows age out: a session silent for
//!   [`WINDOW_FORGET`] loses its entry (its last dropped count is logged
//!   then), so the map can't grow for ever.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use k2_core::log_debug;
use k5_agent_link::{AuditKind, LinkAudit, LinkLog, LogLevel, MAX_AUDIT_FIELD_BYTES, MAX_LOG_LINE_BYTES};

use super::sink::{self, PaneSessionRef};

/// How many log lines one session may write per window.
pub const LOG_LINES_PER_WINDOW: u32 = 30;
/// The rate limit's window.
pub const LOG_WINDOW: Duration = Duration::from_secs(60);
/// A session's window is forgotten after this long without a line.
pub const WINDOW_FORGET: Duration = Duration::from_secs(10 * 60);

/// `text` made safe for one log line: every control character (newlines,
/// escapes, bidi controls) becomes a space, then it is cut to `max` bytes at
/// a character boundary.
pub fn sanitize(text: &str, max: usize) -> String {
    let mut out: String = text
        .chars()
        .map(|c| {
            let bidi = matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}');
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
    last: Instant,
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
        let w = self.windows.entry(session.to_owned()).or_insert(Window { start: now, last: now, admitted: 0, dropped: 0 });
        w.last = now;
        if now.duration_since(w.start) >= LOG_WINDOW {
            let dropped_before = w.dropped;
            *w = Window { start: now, last: now, admitted: 1, dropped: 0 };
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

    /// Forget the windows of sessions silent for [`WINDOW_FORGET`]; returns
    /// each forgotten session that still had dropped lines, with the count.
    pub fn sweep(&mut self, now: Instant) -> Vec<(String, u64)> {
        let mut reported = Vec::new();
        self.windows.retain(|sid, w| {
            let keep = now.duration_since(w.last) < WINDOW_FORGET;
            if !keep && w.dropped > 0 {
                reported.push((sid.clone(), w.dropped));
            }
            keep
        });
        reported
    }

    /// How many sessions it holds a window for.
    pub fn len(&self) -> usize {
        self.windows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.windows.is_empty()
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
    let now = Instant::now();
    let (admit, forgotten) = {
        let mut l = limit().lock().unwrap_or_else(|e| e.into_inner());
        (l.admit(sid, now), l.sweep(now))
    };
    for (other, dropped) in forgotten {
        log_debug!("[pane-log] session={other}: {dropped} driver log lines dropped (over {LOG_LINES_PER_WINDOW} per {}s), then silent", LOG_WINDOW.as_secs());
    }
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

/// One `audit` item, its strings cut and cleaned first: to every sink, and
/// one log line.
pub fn on_audit(session: &PaneSessionRef<'_>, seq: u64, audit: &LinkAudit) {
    let sid = session.session_id;
    let audit = LinkAudit {
        method: sanitize(&audit.method, MAX_AUDIT_FIELD_BYTES),
        session_id: sanitize(&audit.session_id, MAX_AUDIT_FIELD_BYTES),
        ..audit.clone()
    };
    let audit = &audit;
    sink::each("on_audit", sid, |s| s.on_audit(session, seq, audit));
    let kind = match audit.kind {
        AuditKind::AutoAnswer => "auto_answer",
        AuditKind::RefusedRequest => "refused_request",
    };
    log_debug!("[pane-audit] session={sid} seq={seq}: {kind} ×{} method={} vendor_session={}", audit.count, audit.method, audit.session_id);
}

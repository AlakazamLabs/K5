//! The screen marker scan for titleless CLIs (DA28 / A13, Q12).
//!
//! Hermes and cursor-agent set no terminal title and ring no bell, so
//! with no hook and no transcript the daemon reads the bottom of their
//! grid once a second for the harness's own **interrupt marker**: the
//! hint a TUI shows only while a turn runs. Never prose: `waiting for`,
//! `thinking...` and friends also appear in ordinary answers, which is
//! why the renderer's phrase scan (deleted in S5) lit "working" on chat
//! text.
//!
//! A marker on screen is working evidence (`evidence: screen`). Idle
//! comes from the marker being gone for [`MARKER_GONE_MS`], or the bell.

/// How often a session's grid is read.
pub const SCAN_EVERY_MS: i64 = 1_000;

/// A marker absent this long ends the working state it started.
pub const MARKER_GONE_MS: i64 = 3_000;

/// Rows searched, counted up from the last non-blank row of the grid (a
/// TUI's footer sits at the bottom; a short screen's at its last line).
pub const SCAN_WINDOW_ROWS: usize = 15;

/// Per-harness interrupt markers (lower-case), from the 2026-07 TUI
/// signal study (the list `lib/agent-signals.ts` carried for these two).
pub fn markers_for(harness: &str) -> &'static [&'static str] {
    match harness {
        // Busy footer "msg=interrupt · /queue · /bg · /steer · Ctrl+C cancel".
        "hermes" => &["msg=interrupt"],
        // Mid-turn input bar.
        "cursor" | "cursor-agent" => &["ctrl+c to stop"],
        // Antigravity's footer while a turn runs (`? for shortcuts` when
        // not). Read only on a hooked row, for the Esc it sends no `Stop`
        // for ([`agy_interrupted`]).
        "agy" => &["esc to cancel"],
        _ => &[],
    }
}

/// Antigravity's line after a turn cut short by Esc (1.6.1: "Interrupted ·
/// What should Antigravity CLI do instead?"), standing over its idle
/// prompt: below it only what an idle screen has (blank rows, the `>`
/// input row, the `? for shortcuts` footer and its mode line, the
/// `[hh:mm:ss] … running` rows of commands it left in the background, box
/// rules), and the input row among them. A line an earlier turn left above
/// a newer turn's output is none.
pub fn agy_interrupted(rows: &[String]) -> bool {
    let end = rows.iter().rposition(|r| !r.trim().is_empty()).map_or(0, |i| i + 1);
    let from = end.saturating_sub(SCAN_WINDOW_ROWS);
    let view = &rows[from..end];
    let Some(at) = view.iter().rposition(|r| {
        let lower = r.to_lowercase();
        lower.contains("interrupted") && lower.contains("do instead")
    }) else {
        return false;
    };
    let below = &view[at + 1..];
    below.iter().all(|r| agy_idle_row(r)) && below.iter().any(|r| r.trim_start().starts_with('>'))
}

/// A row of Antigravity's idle screen under its last answer.
fn agy_idle_row(row: &str) -> bool {
    let t = row.trim();
    let lower = t.to_lowercase();
    let after_glyph = t.trim_start_matches(|c: char| !c.is_alphanumeric() && c != '[' && c != '>');
    t.is_empty()
        || t.starts_with('>')
        || lower.contains("? for shortcuts")
        || (t.contains('\u{00b7}') && t.chars().count() <= 80 && !lower.contains("interrupted"))
        || is_task_row(after_glyph)
        || t.chars().all(|c| matches!(c, '\u{2500}'..='\u{257f}' | ' '))
}

/// `[hh:mm:ss] <command> running` (or `done`): a background command's row.
fn is_task_row(t: &str) -> bool {
    let b = t.as_bytes();
    b.len() > 10
        && b[0] == b'['
        && b[9] == b']'
        && b[1..9].iter().enumerate().all(|(i, c)| if i == 2 || i == 5 { *c == b':' } else { c.is_ascii_digit() })
}

/// The Esc agy sends no `Stop` for, read off its screen on a hooked row
/// that isn't idle: its busy footer gone and its "Interrupted" line over
/// the idle prompt ([`agy_interrupted`]), both for [`MARKER_GONE_MS`]. On
/// every scan, so neither an Esc before the first scan saw the footer nor
/// one after a prompt that hid it is missed.
#[derive(Debug, Clone, Default)]
pub struct AgyEscWatch {
    since: Option<i64>,
}

impl AgyEscWatch {
    /// One scan at `now`. `true`: the turn was cut short (once per hold).
    pub fn observe(&mut self, busy: bool, present: bool, interrupted: bool, now: i64) -> bool {
        if !busy || present || !interrupted {
            self.since = None;
            return false;
        }
        let since = *self.since.get_or_insert(now);
        if now - since >= MARKER_GONE_MS {
            self.since = None;
            return true;
        }
        false
    }
}

/// Is any of `markers` in the last [`SCAN_WINDOW_ROWS`] non-blank-ended
/// rows of `rows`?
pub fn rows_show_marker(markers: &[&str], rows: &[String]) -> bool {
    if markers.is_empty() {
        return false;
    }
    let end = rows.iter().rposition(|r| !r.trim().is_empty()).map_or(0, |i| i + 1);
    let from = end.saturating_sub(SCAN_WINDOW_ROWS);
    rows[from..end].iter().any(|row| {
        let lower = row.to_lowercase();
        markers.iter().any(|m| lower.contains(m))
    })
}

/// One session's scan state.
#[derive(Debug, Clone, Default)]
pub struct ScreenScan {
    asserted: bool,
    last_seen: Option<i64>,
}

impl ScreenScan {
    /// One scan at `now`. `Some(true)`: the marker is on screen (working
    /// evidence, every scan it is seen). `Some(false)`: it has been gone
    /// [`MARKER_GONE_MS`] after asserting working. `None`: nothing to say.
    pub fn observe(&mut self, present: bool, now: i64) -> Option<bool> {
        if present {
            self.asserted = true;
            self.last_seen = Some(now);
            return Some(true);
        }
        if self.asserted && self.last_seen.is_some_and(|t| now - t >= MARKER_GONE_MS) {
            self.asserted = false;
            return Some(false);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(lines: &[&str]) -> Vec<String> {
        let mut rows = vec![String::new(); 30];
        let n = rows.len();
        for (i, l) in lines.iter().enumerate() {
            rows[n - lines.len() + i] = l.to_string();
        }
        rows
    }

    /// T-S3h (pure): a marker is working; prose is not; the marker gone
    /// 3 s is idle.
    #[test]
    fn markers_not_prose() {
        let hermes = markers_for("hermes");
        let cursor = markers_for("cursor");
        assert!(rows_show_marker(hermes, &screen(&["⠋ pondering (｡•́︿•̀｡)", "msg=interrupt · /queue · Ctrl+C cancel"])));
        assert!(rows_show_marker(cursor, &screen(&["  Ctrl+C to stop"])));
        // Prose the renderer's phrase list used to match.
        for prose in ["I'm waiting for the build to finish.", "Thinking... about it", "working..."] {
            assert!(!rows_show_marker(hermes, &screen(&[prose])), "{prose}");
            assert!(!rows_show_marker(cursor, &screen(&[prose])), "{prose}");
        }
        // Claude, Codex, Grok have titles; a shell has nothing to scan.
        for h in ["claude", "codex", "grok", "shell", ""] {
            assert!(markers_for(h).is_empty(), "{h}");
        }
        // Only the bottom window counts (older output above it is history).
        let mut rows = screen(&[]);
        rows[0] = "msg=interrupt".into();
        assert!(rows_show_marker(hermes, &rows), "a short screen's last line is its bottom");
        for (i, row) in rows.iter_mut().enumerate().skip(1) {
            *row = format!("later output {i}");
        }
        assert!(!rows_show_marker(hermes, &rows));
    }

    #[test]
    fn marker_gone_three_seconds_is_idle() {
        let mut s = ScreenScan::default();
        assert_eq!(s.observe(false, 0), None, "nothing asserted yet");
        assert_eq!(s.observe(true, 1_000), Some(true));
        assert_eq!(s.observe(true, 2_000), Some(true));
        assert_eq!(s.observe(false, 3_000), None);
        assert_eq!(s.observe(false, 4_999), None);
        assert_eq!(s.observe(false, 5_000), Some(false));
        assert_eq!(s.observe(false, 9_000), None, "idle is said once");
    }

    /// Antigravity 1.6.1: its busy footer, and the line after Esc (from a
    /// recorded screen, the prompt's text left out).
    #[test]
    fn agy_busy_footer_and_its_interrupted_line() {
        let busy = screen(&["  Running command... 5s", "", "esc to cancel                                    auto \u{00b7} model"]);
        assert!(rows_show_marker(markers_for("agy"), &busy));
        let after = screen(&[
            "  \u{23bf}  Interrupted \u{00b7} What should Antigravity CLI do instead?",
            "",
            ">",
            "? for shortcuts",
        ]);
        assert!(!rows_show_marker(markers_for("agy"), &after));
        assert!(agy_interrupted(&after));
        let done = screen(&["  Done: 3 files", "", ">", "? for shortcuts"]);
        assert!(!agy_interrupted(&done), "a turn that ended on its own");
        assert!(!agy_interrupted(&screen(&["the word interrupted in an answer"])));
        assert!(markers_for("claude").is_empty() && markers_for("codex").is_empty(), "no other CLI gains a scan");
    }

    fn fixture(text: &str) -> Vec<String> {
        let lines: Vec<&str> = text.lines().collect();
        screen(&lines)
    }

    const ESC_IDLE: &str = include_str!("fixtures/agy-1.6.1/screens/esc-idle.txt");
    const SECOND_TURN: &str = include_str!("fixtures/agy-1.6.1/screens/second-turn.txt");
    const HOOKS_PANEL: &str = include_str!("fixtures/agy-1.6.1/screens/hooks-panel.txt");
    const BUSY: &str = include_str!("fixtures/agy-1.6.1/screens/busy.txt");

    /// Recorded screens: the "Interrupted" line over the idle prompt (a
    /// background command's row between them) counts; the same line above
    /// a newer turn's output doesn't; a panel or a busy turn has none.
    #[test]
    fn agy_interrupted_only_over_its_idle_prompt() {
        assert!(agy_interrupted(&fixture(ESC_IDLE)));
        assert!(!rows_show_marker(markers_for("agy"), &fixture(ESC_IDLE)));
        assert!(!agy_interrupted(&fixture(SECOND_TURN)), "an earlier turn's line over newer output");
        assert!(!agy_interrupted(&fixture(HOOKS_PANEL)));
        assert!(!agy_interrupted(&fixture(BUSY)));
        assert!(rows_show_marker(markers_for("agy"), &fixture(BUSY)));
        let mut no_prompt: Vec<&str> = ESC_IDLE.lines().collect();
        no_prompt.retain(|l| !l.trim_start().starts_with('>'));
        assert!(!agy_interrupted(&screen(&no_prompt)), "no idle prompt under it");
    }

    /// Scans of one turn: (screen, ms). `true` once the turn reads as cut short.
    fn watch(scans: &[(&str, i64)]) -> Option<i64> {
        let mut w = AgyEscWatch::default();
        scans.iter().find_map(|(text, at)| {
            let rows = fixture(text);
            w.observe(true, rows_show_marker(markers_for("agy"), &rows), agy_interrupted(&rows), *at).then_some(*at)
        })
    }

    /// Esc before the first scan saw the busy footer: caught all the same,
    /// once the line has stood 3 s.
    #[test]
    fn an_esc_before_the_first_scan_is_caught() {
        let scans: Vec<(&str, i64)> = (0..6).map(|i| (ESC_IDLE, 1_000 * i)).collect();
        assert_eq!(watch(&scans), Some(MARKER_GONE_MS));
    }

    /// A panel hid the footer for longer than 3 s, then Esc: caught once its
    /// line stands; the panel alone never ends the turn.
    #[test]
    fn an_esc_after_a_panel_that_hid_the_footer_is_caught() {
        let mut scans: Vec<(&str, i64)> = vec![(BUSY, 0)];
        scans.extend((1..8).map(|i| (HOOKS_PANEL, 1_000 * i)));
        assert_eq!(watch(&scans), None, "a panel is no interrupt");
        scans.extend((8..14).map(|i| (ESC_IDLE, 1_000 * i)));
        assert_eq!(watch(&scans), Some(8_000 + MARKER_GONE_MS));
    }

    /// A newer turn under an earlier "Interrupted", its footer hidden: never
    /// ended; the same screen without the newer turn is.
    #[test]
    fn an_earlier_interrupted_line_never_ends_a_newer_turn() {
        let scans: Vec<(&str, i64)> = (0..10).map(|i| (SECOND_TURN, 1_000 * i)).collect();
        assert_eq!(watch(&scans), None);
        let scans: Vec<(&str, i64)> = (0..10).map(|i| (ESC_IDLE, 1_000 * i)).collect();
        assert!(watch(&scans).is_some());
    }

    /// An idle row is never read, and the line must hold: one scan, or a
    /// footer back in between, starts the wait again.
    #[test]
    fn the_line_must_hold_on_a_busy_row() {
        let mut w = AgyEscWatch::default();
        assert!(!w.observe(false, false, true, 0) && !w.observe(false, false, true, 5_000), "an idle row");
        assert!(!w.observe(true, false, true, 6_000));
        assert!(!w.observe(true, true, true, 7_000), "the footer is back");
        assert!(!w.observe(true, false, true, 8_000));
        assert!(!w.observe(true, false, true, 10_999));
        assert!(w.observe(true, false, true, 11_000));
    }
}

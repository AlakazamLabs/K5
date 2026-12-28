//! What is written down of an admin agent's typing into another agent's
//! terminal: one row each time, with who, which terminal, what its screen's
//! last lines showed, what was typed and why. How people read it.

use k2_core::admin_agent::{self as core, kind, Action, NewAction};
use serde::{Deserialize, Serialize};

use crate::admin_agent::history::target_name;

/// The writer of a row: typing into a terminal.
pub(crate) const TYPED: &str = "question.type";
/// The screen's last lines kept, and the longest of what was typed.
const SCREEN_LINES: usize = 12;
const KEPT_CHARS: usize = 2000;

/// What a row keeps beside its columns.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Detail {
    /// The terminal (`agent-handle` or `agent-handle/sidecar-handle`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// What its screen's last lines showed right before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<String>,
    /// What was typed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typed: Option<String>,
}

/// Text an agent wrote, as it may be kept or shown: what can't be seen or
/// turns text round goes, and vault values and what looks like a secret are
/// hidden. The one way, for the record and the owners' notice.
pub(crate) fn masked(text: &str) -> String {
    let clean = crate::overlay_routes::strip_untrusted_controls(text);
    k2_core::agent_hooks::tool_line::redact(&k2_core::redaction::redact(&clean))
}

/// `text`, masked, its line breaks kept, cut with `…` where it goes on.
pub(crate) fn command(text: &str) -> String {
    let clean = crate::overlay_routes::strip_untrusted_controls(text);
    let lines: Vec<String> = k2_core::redaction::redact(&clean).lines().map(k2_core::agent_hooks::tool_line::redact).collect();
    let all = lines.join("\n");
    if all.chars().count() <= KEPT_CHARS {
        return all;
    }
    format!("{}…", all.chars().take(KEPT_CHARS - 1).collect::<String>())
}

/// Keys as people name them: what can't be seen is never lost from the
/// record (`<esc>`, `<enter>`, `<down>`, `<0x03>`).
pub(crate) fn readable(text: &str) -> String {
    const NAMED: [(&str, &str); 10] = [
        ("\x1b[A", "<up>"),
        ("\x1b[B", "<down>"),
        ("\x1b[C", "<right>"),
        ("\x1b[D", "<left>"),
        ("\x1b", "<esc>"),
        ("\r\n", "<enter>"),
        ("\r", "<enter>"),
        ("\t", "<tab>"),
        ("\x7f", "<backspace>"),
        ("\x08", "<backspace>"),
    ];
    let mut out = String::new();
    let mut rest = text;
    'next: while let Some(c) = rest.chars().next() {
        for (seq, name) in NAMED {
            if let Some(after) = rest.strip_prefix(seq) {
                out.push_str(name);
                rest = after;
                continue 'next;
            }
        }
        if c.is_control() && c != '\n' {
            out.push_str(&format!("<0x{:02x}>", u32::from(c)));
        } else {
            out.push(c);
        }
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// The row of one write into `session` of agent `target`, before it goes
/// in: what its screen's last lines show now, what is typed (with its Enter
/// when `submit`), why. Its id, 0 when it couldn't be written.
pub(crate) fn typed(admin: &str, target: &str, session: &crate::session_lookup::LiveSession, text: &str, submit: bool, why: &str) -> i64 {
    #[cfg(test)]
    if NOT_WRITTEN.with(|n| n.get()) {
        return 0;
    }
    let address = super::told::who(target, &session.session_id().to_string()).address;
    let rows = session.visible_text_rows();
    let last: Vec<&str> = rows.iter().map(|r| r.trim_end()).filter(|r| !r.is_empty()).collect();
    let screen = last[last.len().saturating_sub(SCREEN_LINES)..].join("\n");
    let keys = format!("{}{}", readable(text), if submit { "<enter>" } else { "" });
    let d = Detail { address: Some(address), screen: Some(command(&screen)), typed: Some(command(&keys)) };
    let detail = serde_json::to_string(&d).unwrap_or_default();
    let why = masked(why);
    let Some(db) = k2_core::db::try_shared() else { return 0 };
    let conn = db.lock();
    let row = NewAction { admin, target, kind: kind::REPLY, writer: TYPED, outcome: "applied", why: &why, detail: Some(&detail), at: chrono::Utc::now().timestamp(), ..Default::default() };
    core::log_action(&conn, &row).unwrap_or_else(|e| {
        k2_core::log_debug!("ERROR [admin-agent] a write into a terminal can't be written down: {e}");
        0
    })
}

/// The Enter after row `row`'s text was held back: the row says what went in.
pub(crate) fn without_enter(row: i64) {
    let Some(db) = k2_core::db::try_shared() else { return };
    let conn = db.lock();
    let cut = |d: &str| {
        let mut d: Detail = serde_json::from_str(d).ok()?;
        d.typed = d.typed.map(|t| t.strip_suffix("<enter>").map(str::to_string).unwrap_or(t));
        serde_json::to_string(&d).ok()
    };
    if let Err(e) = core::set_typed_detail(&conn, row, cut) {
        k2_core::log_debug!("ERROR [admin-agent] row {row}: that its Enter was held back can't be written down: {e}");
    }
}

/// Row `row`'s keys didn't go in after all.
pub(crate) fn failed(row: i64) {
    let Some(db) = k2_core::db::try_shared() else { return };
    let conn = db.lock();
    if let Err(e) = core::typing_failed(&conn, row) {
        k2_core::log_debug!("ERROR [admin-agent] row {row}: a failed write can't be marked: {e}");
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: the record can't be written on this thread.
    pub(crate) static NOT_WRITTEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(crate) fn is_ours(s: &Action) -> bool {
    kind::QUESTIONS.contains(&s.kind.as_str())
}

fn detail(s: &Action) -> Detail {
    s.detail.as_deref().and_then(|d| serde_json::from_str(d).ok()).unwrap_or_default()
}

/// What was typed, for the list.
pub(crate) fn about(s: &Action) -> Option<String> {
    is_ours(s).then(|| detail(s).typed).flatten()
}

/// What a row says, done and as something asked for; `None`: not one of ours.
pub(crate) fn phrases(s: &Action) -> Option<(String, String)> {
    if !is_ours(s) {
        return None;
    }
    let who = detail(s).address.unwrap_or_else(|| target_name(s));
    Some((format!("Answered in the terminal of {who}"), format!("answer in the terminal of {who}")))
}

/// Why one of ours was refused, in plain words; `None`: not a code of ours.
pub(crate) fn refused_for(code: &str) -> Option<&'static str> {
    Some(match code {
        "person_typing" => "a person was typing there",
        "typing_limit" => "it had typed there as often as it may in an hour",
        "not_recorded" => "its answer couldn't be written down",
        "not_manageable" => "that terminal isn't one of an agent it answers for",
        "write_failed" => "its keys didn't go in",
        _ => return None,
    })
}

/// What the daily summary says of `n` answers.
pub(crate) fn summary(n: usize, _handed: usize) -> Option<String> {
    match n {
        0 => None,
        1 => Some("answered 1 question in an agent's terminal".to_string()),
        n => Some(format!("answered {n} questions in agents' terminals")),
    }
}

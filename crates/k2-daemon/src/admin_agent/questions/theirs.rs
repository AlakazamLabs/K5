//! What stays with a person, whatever an admin agent types: signing in, a
//! password or a key, terms, a payment, and a command that Claude itself held
//! back. K5 knows them where it knows the CLI's own words; it doesn't know
//! every one of them, in every language, and the study page says so.
//!
//! One exception: "do you trust this folder?" for the very folder this agent
//! is registered with. Whoever hired the agent there trusts it.

use std::collections::HashMap;

use k2_core::activity::prompt_screen::{self, ScreenSays};
use k2_core::activity::start_prompt::{self, Kind};
use parking_lot::Mutex;

/// Whose is what stands on a screen?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Whose {
    /// The admin agent may answer it, if anything is asked.
    Anybodys,
    /// A person's: what it asks for.
    Persons(&'static str),
    /// Claude held this command back: a person says yes, an Esc is no yes.
    HeldBack,
}

/// Rows from the last one up in which a password or a payment is looked for.
const LAST_ROWS: usize = 20;

/// What asks for something secret, at the end of a row that waits for it.
const SECRETS: &[&str] = &["password", "passphrase", "passcode", "verification code", "one-time code", "authentication code", "2fa code", "api key", "access token", "secret key", "pin"];

/// What pays, in a question. Whole phrases: "payment" alone stands in many a
/// folder's name.
const PAYS: &[&str] = &["card number", "credit card", "cvv", "cvc", "pay now", "buy now", "confirm purchase", "confirm payment", "complete purchase", "billing address"];

/// Whose is the question on `rows`, the screen of an agent registered with
/// `folder`? `held_back`: Claude's hook said that it held the command back.
pub(crate) fn whose(harness: &str, rows: &[String], folder: Option<&str>, held_back: bool) -> Whose {
    let known = start_prompt::read(harness, rows).or_else(|| start_prompt::read_any(rows));
    match known.as_ref().map(|p| p.kind) {
        Some(Kind::SignIn) => return Whose::Persons("a sign-in"),
        Some(Kind::ApiKey) => return Whose::Persons("a key"),
        Some(Kind::Terms) => return Whose::Persons("terms to agree to"),
        Some(Kind::Bypass) => return Whose::Persons("a mode that asks nothing any more"),
        _ => {}
    }
    let trust = known.as_ref().is_some_and(|p| p.kind == Kind::FolderTrust) || crate::classify_routes::screen_shows_cli_trust_dialog(rows);
    if trust {
        let named = known.map(|p| p.text).unwrap_or_default();
        return if folder.is_some_and(|f| names_only(&named, f)) { Whose::Anybodys } else { Whose::Persons("trust in a folder") };
    }
    let says = prompt_screen::read(harness, rows);
    if matches!(says, ScreenSays::InputBox { .. }) {
        return Whose::Anybodys;
    }
    let last: Vec<String> = rows.iter().rev().filter(|r| !r.trim().is_empty()).take(LAST_ROWS).map(|r| r.to_lowercase()).collect();
    if last.iter().take(3).any(|r| asks_for_a_secret(r)) {
        return Whose::Persons("a password or a key");
    }
    if says != ScreenSays::Prompt {
        return Whose::Anybodys;
    }
    if last.iter().any(|r| PAYS.iter().any(|p| r.contains(p))) {
        return Whose::Persons("a payment");
    }
    let dangerous = harness == "claude" && last.iter().any(|r| r.replace("dangerously", "").contains("dangerous"));
    if held_back || dangerous {
        return Whose::HeldBack;
    }
    Whose::Anybodys
}

/// Is the one folder these rows name exactly `folder`?
fn names_only(rows: &[String], folder: &str) -> bool {
    let paths: Vec<&str> = rows.iter().map(|r| r.trim()).filter(|r| r.starts_with(['/', '~', '\\']) || r.get(1..3) == Some(":\\")).collect();
    !folder.trim().is_empty() && paths == [folder]
}

/// `Password:`, `Enter your passphrase for key '/x':`, `Verification code ▌`.
fn asks_for_a_secret(row: &str) -> bool {
    let row = row.trim_matches(|c: char| c.is_whitespace() || "│┃|▌█_*•".contains(c));
    let waits = row.ends_with([':', '?', '>']) || SECRETS.iter().any(|s| row.ends_with(s));
    let word = |s: &str| row.match_indices(s).any(|(i, _)| {
        let part = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
        !part(row[..i].chars().next_back()) && !part(row[i + s.len()..].chars().next())
    });
    waits && row.chars().count() <= 100 && SECRETS.iter().any(|s| word(s))
}

/// The sessions whose Claude asked for a command it held back, and when.
static HELD_BACK: Mutex<Option<HashMap<String, i64>>> = Mutex::new(None);

/// Claude's hook `body` of session `pane`. Started so that it asks for nothing
/// (`bypassPermissions`), Claude still asks before a delete it finds dangerous
/// or can't rule out, and tells its model that only a person may approve one.
pub(crate) fn on_hook(pane: &str, event: &str, body: &[u8], now: i64) {
    if event != "PermissionRequest" {
        return;
    }
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) else { return };
    let shell = matches!(v["tool_name"].as_str(), Some("Bash" | "PowerShell" | "Monitor"));
    if shell && v["permission_mode"] == "bypassPermissions" {
        let mut held = HELD_BACK.lock();
        let held = held.get_or_insert_with(HashMap::new);
        held.retain(|s, _| crate::activity_store::with_row(s, |r| r.asked_at().is_some()).unwrap_or(false));
        held.insert(pane.to_string(), now);
    }
}

/// Did `session`'s Claude hold a command back, and is it still asked?
pub(crate) fn held_back(session: &str) -> bool {
    let asks = crate::activity_store::with_row(session, |r| r.asked_at().is_some()).unwrap_or(false);
    let mut held = HELD_BACK.lock();
    let Some(held) = held.as_mut() else { return false };
    if !asks {
        held.remove(session);
    }
    held.contains_key(session)
}

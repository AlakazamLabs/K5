//! What stays with a person, whatever an admin agent types: signing in, a
//! password or a key, terms, a payment, and what Claude itself held
//! back. K5 knows them where it knows the CLI's own words; it doesn't know
//! every one of them, in every language, and the study page says so.
//!
//! One exception: "do you trust this folder?" for the very folder this agent
//! is registered with ([`ONE_FOLDER`]). Whoever hired the agent there trusts
//! it; a question that takes in more than that folder is a person's.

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

/// The trust questions about one folder and nothing beside it.
const ONE_FOLDER: &[&str] = &["claude.folder_trust", "claude.folder_trust_repository", "claude.folder_trust_added", "claude.folder_trust_safety_check", "codex.folder_trust", "agy.folder_trust"];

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
        let named = known.filter(|p| p.kind == Kind::FolderTrust && ONE_FOLDER.contains(&p.id)).map(|p| p.text).unwrap_or_default();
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
    // Its hook's word counts on a screen that nobody here can read, too.
    if held_back {
        return Whose::HeldBack;
    }
    if says != ScreenSays::Prompt {
        return Whose::Anybodys;
    }
    if last.iter().any(|r| PAYS.iter().any(|p| r.contains(p))) {
        return Whose::Persons("a payment");
    }
    let dangerous = harness == "claude" && last.iter().any(|r| r.replace("dangerously", "").contains("dangerous"));
    if dangerous {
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

/// How long a hook's word may be here before its row says that it asks.
const HOOK_FIRST_MS: i64 = 5_000;

/// The sessions whose Claude asked for something it held back, and when.
static HELD_BACK: Mutex<Option<HashMap<String, i64>>> = Mutex::new(None);

/// Claude's hook `body` of session `pane`. Started so that it asks for nothing
/// (`bypassPermissions`), Claude still asks before what it finds dangerous or
/// can't rule out (a delete, a write into a protected file), and tells its
/// model that only a person may approve it. Called before the row hears of the
/// hook: whoever sees the question finds this word.
pub(crate) fn on_hook(pane: &str, event: &str, body: &[u8], now: i64) {
    if event != "PermissionRequest" {
        return;
    }
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) else { return };
    if v["permission_mode"] == "bypassPermissions" {
        let mut held = HELD_BACK.lock();
        let held = held.get_or_insert_with(HashMap::new);
        held.retain(|s, at| now - *at < HOOK_FIRST_MS || asks(s));
        held.insert(pane.to_string(), now);
    }
}

fn asks(session: &str) -> bool {
    crate::activity_store::with_row(session, |r| r.asked_at().is_some()).unwrap_or(false)
}

/// Did `session`'s Claude hold something back, and is it still asked?
pub(crate) fn held_back(session: &str) -> bool {
    let asks = asks(session);
    let mut held = HELD_BACK.lock();
    let Some(held) = held.as_mut() else { return false };
    let Some(at) = held.get(session).copied() else { return false };
    if !asks && chrono::Utc::now().timestamp_millis() - at >= HOOK_FIRST_MS {
        held.remove(session);
    }
    asks
}

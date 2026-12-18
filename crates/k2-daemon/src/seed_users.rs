//! K2 Cloud S2 (prd-k2-cloud-hosted-servers §6) — boot-time seed-users
//! file: `~/.k2/seed-users.json`, consumed ONCE and DELETED.
//!
//! Lets a golden image / cloud-init provision connect-user accounts
//! without hitting HTTP and without a password ever being echoed to a
//! shell or polled port. Shape:
//!
//! ```json
//! [
//!   { "username": "acme",       "password": "temp-…", "role": "owner",
//!     "mustChangePassword": true },
//!   { "username": "k2cloud-ops","password": "…",      "role": "admin" }
//! ]
//! ```
//!
//! Contract (all enforced here, tested in
//! `tests/it_misc/provision_users_integration.rs`):
//!
//! - The file is DELETED in every outcome — parse failure, per-user
//!   failures, success — immediately after it is read, so plaintext
//!   passwords never linger on disk. Consume-once.
//! - Users are created via the SAME `connect_users` write the HTTP routes
//!   use (`add_user_with_role`). It runs before the database is open, so
//!   nothing it calls may need `db::shared()`.
//! - Each row stands alone: one that can't be read or made never stops the
//!   others. The log names every row that made no login, why, and how to
//!   add it by hand. It never holds a value of a row that was refused, so
//!   a password put in the wrong field isn't printed either.
//! - A username that already exists is SKIPPED (logged) — never
//!   modified, so a re-flashed seed file can't rotate a live customer's
//!   password or role out from under them.
//! - A malformed file / malformed row logs LOUDLY and is still deleted.
//! - An `owner` row is made only on the server's first start (no K2
//!   database yet): owner logins made later take this computer's own user
//!   check (`connect_users_routes::owner_login_gate`), and a file in
//!   `~/.k2` is no such check. Other rows apply as before.
//!
//! Called from `main.rs` once the config dir exists, before/independent
//! of the listeners. Idempotent + instant no-op when the file is absent
//! (every normal boot).

use k2_core::connect_users::{self, Role};
use k2_core::{brand::CLI_NAME, cli_name, log_debug};

/// Path to the consume-once seed file: `~/.k2/seed-users.json`.
pub fn seed_file_path() -> std::path::PathBuf {
    k2_core::paths::k2_home()
        .join("seed-users.json")
}

/// One row of the seed file ([`read_row`]).
struct SeedUser {
    username: String,
    password: String,
    /// "owner" | "admin" | "member". The retired "viewer" fails the row
    /// with [`connect_users::VIEWER_ROLE_REMOVED`] (nobody is created).
    role: String,
    must_change_password: bool,
}

/// A row's fields, or what is wrong with it (the field's name, never its
/// value).
fn read_row(row: &serde_json::Value) -> Result<SeedUser, String> {
    let text = |key: &str| {
        row.get(key)
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .ok_or_else(|| format!("\"{key}\" is missing or isn't text"))
    };
    let must_change_password = match row.get("mustChangePassword") {
        None => false,
        Some(v) => v.as_bool().ok_or("\"mustChangePassword\" must be true or false")?,
    };
    Ok(SeedUser { username: text("username")?, password: text("password")?, role: text("role")?, must_change_password })
}

/// What the log and the outcome call a row: its username when that could be
/// a login's name, else its place in the file.
fn row_name(row: &serde_json::Value, at: usize) -> String {
    row.get("username")
        .and_then(|v| v.as_str())
        .filter(|u| connect_users::normalize_username(u).is_ok())
        .map(str::to_string)
        .unwrap_or_else(|| format!("entry {}", at + 1))
}

/// Per-user outcome, returned so the integration suite can assert the
/// exact results (and boot logging stays honest).
#[derive(Debug, PartialEq, Eq)]
pub enum SeedOutcome {
    /// Created with the requested role (+ flag when requested).
    Created,
    /// Username already exists — untouched.
    SkippedExists,
    /// Creation/role/flag failed; carries the reason.
    Failed(String),
}

/// Consume `~/.k2/seed-users.json` if present: create each user, then
/// DELETE the file. Returns `(username, outcome)` per row (empty when
/// the file is absent or unparseable). Never panics — boot must proceed
/// regardless.
pub fn consume_seed_file() -> Vec<(String, SeedOutcome)> {
    let path = seed_file_path();
    if !path.exists() {
        return Vec::new();
    }
    log_debug!("[daemon/seed-users] found {} — consuming", path.display());

    // Read, then delete IMMEDIATELY — before parsing, before applying —
    // so no failure mode below can leave plaintext passwords on disk.
    let raw = std::fs::read_to_string(&path);
    match std::fs::remove_file(&path) {
        Ok(()) => log_debug!("[daemon/seed-users] deleted {} (consume-once)", path.display()),
        Err(e) => log_debug!(
            "[daemon/seed-users] ERROR: could not delete {}: {e} — plaintext seed passwords may remain on disk; remove it manually",
            path.display()
        ),
    }

    let raw = match raw {
        Ok(r) => r,
        Err(e) => {
            log_debug!("[daemon/seed-users] ERROR: read {}: {e} — no users seeded", path.display());
            return Vec::new();
        }
    };
    let rows: Vec<serde_json::Value> = match serde_json::from_str(&raw) {
        Ok(r) => r,
        Err(e) => {
            log_debug!(
                "[daemon/seed-users] ERROR: malformed seed file (expected a JSON array of {{username,password,role[,mustChangePassword]}}), line {} column {} — no users seeded; file already deleted. Add each login with '{CLI_NAME} users add <name> --role <role>' on this computer.",
                e.line(),
                e.column()
            );
            return Vec::new();
        }
    };

    let first_start = is_first_start(&k2_core::paths::k2_home());
    let mut results = Vec::with_capacity(rows.len());
    for (at, value) in rows.iter().enumerate() {
        let name = row_name(value, at);
        let outcome = match read_row(value) {
            Ok(row) => {
                let outcome = apply_row(&row, first_start);
                if outcome == SeedOutcome::Created {
                    log_debug!(
                        "[daemon/seed-users] created '{name}' role={} mustChangePassword={}",
                        row.role,
                        row.must_change_password
                    );
                }
                outcome
            }
            Err(why) => SeedOutcome::Failed(why),
        };
        match &outcome {
            SeedOutcome::Created => {}
            SeedOutcome::SkippedExists => {
                log_debug!("[daemon/seed-users] '{name}' already exists — skipped (not modified)")
            }
            SeedOutcome::Failed(e) => log_debug!("[daemon/seed-users] ERROR: '{name}' not seeded: {e}"),
        }
        results.push((name, outcome));
    }
    let failed: Vec<&str> =
        results.iter().filter(|(_, o)| matches!(o, SeedOutcome::Failed(_))).map(|(n, _)| n.as_str()).collect();
    if !failed.is_empty() {
        log_debug!(
            "[daemon/seed-users] ERROR: {} of {} logins in the seed file were not made: {}. The file is read only once: add each one with '{CLI_NAME} users add <name> --role <role>' on this computer.",
            failed.len(),
            results.len(),
            failed.join(", ")
        );
    }
    results
}

/// The text of an owner row on a server that has started before.
pub const OWNER_ROW_AFTER_FIRST_START: &str =
    concat!("an owner or admin login from the seed file is made only on the server's first start; the owner adds one in person (", cli_name!(), " users set-role asks for this computer's own user check)");

/// This server's first start: the K2 database isn't there yet (it is
/// opened right after the seed file is read).
pub fn is_first_start(k2_home: &std::path::Path) -> bool {
    !k2_home.join("k2.db").exists() && !k2_home.join("k2so.db").exists()
}

fn apply_row(row: &SeedUser, first_start: bool) -> SeedOutcome {
    let role = match Role::parse_wire(&row.role) {
        Ok(r) => r,
        Err(e) if e == connect_users::VIEWER_ROLE_REMOVED => return SeedOutcome::Failed(e),
        // Not parse_wire's text: it quotes the value.
        Err(_) => return SeedOutcome::Failed("invalid role (expected owner|admin|member|voice_chat)".to_string()),
    };
    // 0.46.20: an Admin row too (a file in ~/.k2 is no person's check).
    if matches!(role, Role::Owner | Role::Admin) && !first_start {
        return SeedOutcome::Failed(OWNER_ROW_AFTER_FIRST_START.to_string());
    }
    // Existing user → skip, never modify. role_for_user resolves any
    // stored account (every row has a role, defaulted on load).
    if connect_users::role_for_user(&row.username).is_some() {
        return SeedOutcome::SkippedExists;
    }
    // prd-voice-chat-only-members-v1 V5: made at its role and password
    // flag in one write (a voice_chat row is never a Member, even briefly).
    let new = connect_users::NewLogin {
        role: Some(role),
        must_change_password: row.must_change_password,
        shares: Default::default(),
        fixed_password: false,
    };
    if let Err(e) = connect_users::add_user_with_role(&row.username, &row.password, None, None, &new) {
        return SeedOutcome::Failed(format!("add_user: {e}"));
    }
    SeedOutcome::Created
}

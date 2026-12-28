//! A login's name when the login is made or removed: what is kept under the
//! name (saved messages, Home pages, devices) belongs to one login, and the
//! owner's linked logins (`ownerAccounts`) are logins that exist.

use rusqlite::{params, Connection, Transaction, TransactionBehavior};

/// Item tables and, last, the table with the count, for each kind of sync.
const KEPT: [(&[&str], &str); 2] = [
    (&["stash_items"], "stash_people"),
    (&["homes_items", "homes_chat_items", "homes_project_items", "homes_devices"], "homes_people"),
];

/// What an earlier login of this name left, kept whole under a name of its
/// own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Aside {
    /// `gone:<name>:<id>`; a login's name has no colon.
    pub name: String,
    pub rows: usize,
}

/// `login` starts with nothing saved: what stands under its name moves to a
/// name no login can have, all of it or nothing. The counts go on, so a
/// device that synced under this name before keeps the copy it has. `None`
/// when nothing stands there.
pub(crate) fn set_aside(conn: &Connection, login: &str) -> rusqlite::Result<Option<Aside>> {
    if !crate::homes_sync::tables_exist(conn) || !crate::stash_sync::tables_exist(conn) {
        return Ok(None);
    }
    let name = format!("gone:{login}:{}", uuid::Uuid::new_v4());
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let mut rows = 0;
    for (items, people) in KEPT {
        for table in items {
            rows += tx.execute(&format!("UPDATE {table} SET person = ?2 WHERE person = ?1"), params![login, name])?;
        }
        if tx.execute(&format!("UPDATE {people} SET person = ?2 WHERE person = ?1"), params![login, name])? > 0 {
            tx.execute(&format!("INSERT INTO {people} (person, seq, floor) SELECT ?1, seq + 1, 0 FROM {people} WHERE person = ?2"), params![login, name])?;
        }
    }
    tx.commit()?;
    Ok((rows > 0).then_some(Aside { name, rows }))
}

/// The access log's line about it, with the name everything is kept under.
pub(crate) fn log_aside(login: &str, a: &Aside) {
    let outcome = format!("rows={} kept-as={}", a.rows, a.name);
    crate::auth_audit::record(&crate::auth_audit::AuditEvent::new("login.kept-aside", login, outcome, "-", "-", "daemon"));
}

/// Takes `login` off the owner's linked logins, with a line in the access log
/// when it was there. An error means the list couldn't be read or saved.
pub(crate) fn unlink(login: &str) -> Result<(), String> {
    let is = |l: &String| l.trim().eq_ignore_ascii_case(login);
    let mut linked = crate::app_settings::load_surely(&["ownerAccounts"]).map_err(|_| crate::app_settings::CANT_SAVE)?.owner_accounts;
    if !linked.iter().any(is) {
        return Ok(());
    }
    linked.retain(|l| !is(l));
    crate::app_settings::update(serde_json::json!({ "ownerAccounts": linked }))?;
    let outcome = format!("accounts={}", linked.join(","));
    crate::auth_audit::record(&crate::auth_audit::AuditEvent::new("owner.accounts.set", crate::notify_prefs::OWNER, outcome, "-", "-", "daemon"));
    Ok(())
}

#[cfg(test)]
#[path = "login_names_tests.rs"]
mod tests;

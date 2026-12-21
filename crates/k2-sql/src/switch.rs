//! `k2 db cluster switch <db> --to <cluster>` (prd-app-supabase-compat-v1
//! §11.1 addendum): point one database at a cluster `restore-to` made from
//! its current one, or back at the one it was switched away from.
//!
//! K2 finds a database by name: the newest active `sql_databases` row with
//! that name names its cluster ([`super::cluster::for_db`]); every DSN, App
//! URL, door and psql follows it. A restored cluster holds the same
//! database names, so nothing reaches it until that row moves. The switch:
//!
//! 1. **Checks**: the target is K2's, on the same major, and either a
//!    promoted restore of the database's current cluster (forward) or the
//!    cluster the database was switched away from (rollback); the database
//!    exists there, owned by `<db>_migrator`.
//! 2. **Shows the moment** the data goes back to and what is lost; nothing
//!    changes until the caller confirms (`--yes`).
//! 3. **Closes the old copy** (`ALLOW_CONNECTIONS false` and its sessions
//!    ended: no write lands on both) and opens the target's.
//! 4. **Repoints the row in one transaction** with the switch's own record:
//!    exactly one active row per name before, during and after.
//! 4b. **Sets K2's own logins again** on the target (`<db>_migrator`,
//!    `<db>_agent`, then each granted workspace's login) to their passwords
//!    now: a restored cluster keeps no login until K2 does.
//!    Before the workspaces' logins, the database's grants are set to
//!    the server's record: the copy has those of its own moment.
//! 5. **Re-creates each App's side** on the target: its login and password,
//!    `DATABASE_URL` / `DATABASE_MIGRATE_URL` with the new port, its door
//!    and nft ports, a re-host (`k2 app db connect` again, same login).
//! 6. **Archiving** on a restored target, and a base backup, so it can be
//!    restored to a time in turn.
//! 7. The old cluster is **kept, closed**, for the rollback
//!    (`switch <db> --to <old>`).
//!
//! No new root-helper verb: the SQL runs through the helper's `psql
//! --cluster <M>-<name>` as every other K2 cluster change does.

use serde_json::{json, Value};

use super::cluster::{self, Cluster, EnsureError};
use super::secrets::SecretStore;
use super::sysops::SystemOps;

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn token(t: i64) -> String {
    k2_root_proto::pg_restore::UtcTime::from_epoch(t).token()
}

/// A database name the helper's psql takes (`[a-z0-9_]{1,63}`).
fn db_name_ok(d: &str) -> bool {
    !d.is_empty() && d.len() <= 63 && d.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn psql(ops: &dyn SystemOps, c: &Cluster, db: &str, sql: &str) -> Result<String, EnsureError> {
    crate::ops::one_query::refuse_su_input(Some(sql.as_bytes()))
        .and_then(|()| c.helper_psql(ops, db, &["-v", "ON_ERROR_STOP=1", "-tA"], Some(sql.as_bytes())))
        .map_err(|e| EnsureError::Helper(format!("{} -d {db}: {e}", c.label())))
}

/// Which way a switch goes, and the moment its data goes back to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Direction {
    /// To a restore of the current cluster: data after the restore's moment
    /// stays behind in the old cluster.
    Restore { moment: i64 },
    /// Back to the cluster it was switched away from: writes since that
    /// switch stay behind in the restored one.
    Rollback { since: i64 },
}

/// The database's active row: (id, project).
fn active_row(db: &str) -> Result<(String, String), EnsureError> {
    let h = k2_core::db::shared();
    let conn = h.lock();
    let mut st = conn
        .prepare("SELECT id, project_id FROM sql_databases WHERE name = ?1 AND status = 'active'")
        .map_err(|e| EnsureError::Helper(e.to_string()))?;
    let rows: Vec<(String, String)> = st
        .query_map(rusqlite::params![db], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| EnsureError::Helper(e.to_string()))?
        .flatten()
        .collect();
    match rows.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(EnsureError::NotFound(format!("no active database named {db}"))),
        _ => Err(EnsureError::Refused(format!("{} active rows are named {db}: the switch won't guess which one moves", rows.len()))),
    }
}

/// How many active rows carry `db`'s name (tests read it).
pub fn active_rows_named(db: &str) -> i64 {
    let h = k2_core::db::shared();
    let conn = h.lock();
    conn.query_row("SELECT count(*) FROM sql_databases WHERE name = ?1 AND status = 'active'", rusqlite::params![db], |r| r.get(0))
        .unwrap_or(-1)
}

/// `restore-to`'s record of a restored cluster: (source name, moment).
fn restored_of(c: &Cluster) -> Option<(String, i64)> {
    let h = k2_core::db::shared();
    let conn = h.lock();
    conn.query_row(
        "SELECT restored_from, restored_to FROM pg_cluster_pitr WHERE major = ?1 AND name = ?2 AND restored_from IS NOT NULL",
        rusqlite::params![c.major as i64, c.name],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
    )
    .ok()
}

/// The database's last switch: (from cluster, to cluster, at).
fn last_switch(db: &str) -> Option<(String, String, i64)> {
    let h = k2_core::db::shared();
    let conn = h.lock();
    conn.query_row(
        "SELECT from_cluster, to_cluster, at FROM pg_db_switches WHERE db_name = ?1 ORDER BY at DESC, rowid DESC LIMIT 1",
        rusqlite::params![db],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .ok()
}

#[cfg(test)]
pub(crate) mod test_seam {
    //! Tests: fail the repoint after its UPDATE, inside the transaction.
    use std::cell::Cell;
    thread_local! { pub static FAIL_REPOINT: Cell<bool> = const { Cell::new(false) }; }
}

/// Step 4: the row and the switch's record, in one transaction. A failure
/// anywhere rolls both back.
fn repoint(id: &str, db: &str, from: &Cluster, to: &Cluster, dir: &Direction, by: &str) -> Result<(), EnsureError> {
    let h = k2_core::db::shared();
    let conn = h.lock();
    let tx = conn.unchecked_transaction().map_err(|e| EnsureError::Helper(format!("begin: {e}")))?;
    let n = tx
        .execute(
            "UPDATE sql_databases SET cluster_major = ?2, cluster_name = ?3 WHERE id = ?1 AND status = 'active'",
            rusqlite::params![id, to.major as i64, to.name],
        )
        .map_err(|e| EnsureError::Helper(format!("repoint: {e}")))?;
    if n != 1 {
        return Err(EnsureError::Helper(format!("repoint touched {n} rows; nothing changed")));
    }
    #[cfg(test)]
    if test_seam::FAIL_REPOINT.with(|f| f.get()) {
        return Err(EnsureError::Helper("injected failure after the UPDATE".into()));
    }
    let (kind, moment) = match dir {
        Direction::Restore { moment } => ("restore", *moment),
        Direction::Rollback { since } => ("rollback", *since),
    };
    tx.execute(
        "INSERT INTO pg_db_switches (db_name, database_id, from_cluster, to_cluster, kind, moment, at, by) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        rusqlite::params![db, id, from.name, to.name, kind, moment, now(), by],
    )
    .map_err(|e| EnsureError::Helper(format!("record the switch: {e}")))?;
    tx.commit().map_err(|e| EnsureError::Helper(format!("commit: {e}")))
}

/// K2's own logins of `db` with their passwords now (LOGIN again): the
/// migrator, the workspace's agent, each granted workspace's login. The
/// SQL goes to the helper's psql on stdin, never argv; a role whose secret
/// K2 doesn't hold is left as it is (named in the answer). `shared`: the
/// granted workspaces' logins, else the database's own two.
fn rekey_sql(secrets: &dyn SecretStore, db: &str, db_id: &str, shared: bool) -> Result<(String, Vec<String>, Vec<String>), EnsureError> {
    let (agent_ref, migrator_ref, grants) = {
        let h = k2_core::db::shared();
        let conn = h.lock();
        let (a, m): (Option<String>, Option<String>) = conn
            .query_row("SELECT agent_secret_ref, migrator_secret_ref FROM sql_databases WHERE id = ?1", rusqlite::params![db_id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .map_err(|e| EnsureError::Helper(format!("read {db}'s logins: {e}")))?;
        // A workspace gone from this server signs in nowhere: its login
        // stays as it is (without LOGIN where it was just made).
        let mut st = conn
            .prepare(
                "SELECT g.project_id, CASE WHEN EXISTS (SELECT 1 FROM projects p WHERE p.id = g.project_id) THEN g.agent_secret_ref END \
                 FROM sql_grants g WHERE g.database_id = ?1 AND g.agent_secret_ref IS NOT NULL ORDER BY g.project_id",
            )
            .map_err(|e| EnsureError::Helper(e.to_string()))?;
        let g: Vec<(String, Option<String>)> = st
            .query_map(rusqlite::params![db_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| EnsureError::Helper(e.to_string()))?
            .flatten()
            .collect();
        (a, m, g)
    };
    let want: Vec<(String, Option<String>)> = if shared {
        grants.into_iter().map(|(p, r)| (super::ops::groups::login_of(db, &p), r)).filter(|(login, _)| !login.is_empty()).collect()
    } else {
        vec![(format!("{db}_migrator"), migrator_ref), (format!("{db}_agent"), agent_ref)]
    };
    let (mut sql, mut done, mut skipped) = (String::new(), Vec::new(), Vec::new());
    for (role, sref) in want {
        match sref.map(|r| secrets.resolve(&r)) {
            Some(Ok(Some(pw))) => {
                let set = super::ops::alter_role_password_sql(&role, &pw);
                if shared {
                    // One an operator switched off there stays off.
                    let off = format!("SELECT 1 FROM pg_catalog.pg_authid WHERE rolname = {} AND NOT rolcanlogin AND rolpassword IS NOT NULL", super::ops::pg_quote_literal(&role));
                    sql.push_str(&format!("DO $k2set$ BEGIN IF NOT EXISTS ({off}) THEN {set} END IF; END $k2set$;"));
                } else {
                    sql.push_str(&set);
                }
                sql.push('\n');
                done.push(role);
            }
            _ => skipped.push(role),
        }
    }
    Ok((sql, done, skipped))
}

/// The target of a switch before who may use it is set: the superuser gets
/// in, nobody else (a limit of 0 doesn't hold for superusers). The limit
/// first, so there is no moment without either; whoever was in it goes.
fn own_only_sql(db: &str) -> String {
    format!("ALTER DATABASE \"{db}\" CONNECTION LIMIT 0;\nALTER DATABASE \"{db}\" ALLOW_CONNECTIONS true;\n\
         SELECT count(pg_catalog.pg_terminate_backend(s.pid)) FROM pg_catalog.pg_stat_activity s JOIN pg_catalog.pg_roles r ON r.oid = s.usesysid WHERE s.datname = '{db}' AND NOT r.rolsuper;\n")
}

fn open_sql(db: &str, open: bool) -> String {
    if open {
        format!("ALTER DATABASE \"{db}\" ALLOW_CONNECTIONS true;\nALTER DATABASE \"{db}\" CONNECTION LIMIT -1;\nSELECT 0;\n")
    } else {
        format!(
            "ALTER DATABASE \"{db}\" ALLOW_CONNECTIONS false;\n\
             SELECT count(pg_catalog.pg_terminate_backend(pid)) FROM pg_catalog.pg_stat_activity WHERE datname = '{db}' AND pid <> pg_catalog.pg_backend_pid();\n"
        )
    }
}

fn switching() -> &'static std::sync::Mutex<std::collections::HashSet<String>> {
    static S: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
    S.get_or_init(Default::default)
}

/// Does anyone hold this database now? It takes nothing itself.
#[cfg(test)]
pub(crate) fn is_held(db: &str) -> bool {
    switching().lock().unwrap_or_else(|e| e.into_inner()).contains(db)
}

#[cfg(test)]
thread_local! {
    static BEFORE_HOLD: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

/// `then` happens right before this thread next asks to hold a database: what
/// another change did while this one was on its way there.
#[cfg(test)]
pub(crate) fn before_the_next_hold(then: impl FnOnce() + 'static) {
    BEFORE_HOLD.set(Some(Box::new(then)));
}

/// What this thread has of one database.
#[derive(Default)]
struct Here {
    db: String,
    /// Holds this thread took ([`DbBusy::take`], and each step inside one).
    own: usize,
    /// How often it is inside a [`Detached`] hold ([`Entered`], and each step
    /// inside one).
    entered: usize,
}

/// Which hold a [`DbBusy`] or an [`Entered`] counts on.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Part {
    /// This thread's: the database is free when the last of them is dropped.
    Own,
    /// A [`Detached`] hold's: only that one frees the database.
    Entered,
}

impl Here {
    fn count(&mut self, part: Part) -> &mut usize {
        match part {
            Part::Own => &mut self.own,
            Part::Entered => &mut self.entered,
        }
    }
}

thread_local! {
    /// What this thread has: a step inside another one goes on.
    static HELD: std::cell::RefCell<Vec<Here>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn count_in(db: &str, part: Part) {
    HELD.with(|h| {
        let mut h = h.borrow_mut();
        let i = h.iter().position(|x| x.db == db).unwrap_or_else(|| {
            h.push(Here { db: db.to_string(), ..Here::default() });
            h.len() - 1
        });
        *h[i].count(part) += 1;
    });
}

/// `true`: that was the last one of its part.
fn count_out(db: &str, part: Part) -> bool {
    HELD.with(|h| {
        let mut h = h.borrow_mut();
        let Some(i) = h.iter().position(|x| x.db == db) else { return false };
        let n = h[i].count(part);
        *n -= 1;
        let last = *n == 0;
        if h[i].own == 0 && h[i].entered == 0 {
            h.remove(i);
        }
        last
    })
}

/// How [`DbBusy::hold`]'s refusal begins: the database's name follows.
pub(crate) const BUSY: &str = "another change to ";

/// How long a change waits for the one before it.
#[cfg(not(test))]
const BUSY_WAIT: std::time::Duration = std::time::Duration::from_secs(10);
#[cfg(test)]
const BUSY_WAIT: std::time::Duration = std::time::Duration::from_millis(300);

/// One change at a time to a database: a switch, a restore, a migration,
/// a dump, a drop, a grant, a revoke, a bind, a role step, an App's connect
/// and disconnect, an import, turning the Supabase layer on, a handover,
/// and a Postgres move ([`Detached`]). Held from the first step to the
/// record. A step inside another on the same thread goes on.
#[derive(Debug)]
pub(crate) struct DbBusy {
    db: String,
    part: Part,
    /// Dropped on the thread it was taken on.
    _here: std::marker::PhantomData<*const ()>,
}
impl DbBusy {
    /// One more of `part` on this thread.
    fn new(db: &str, part: Part) -> Self {
        count_in(db, part);
        Self { db: db.to_string(), part, _here: std::marker::PhantomData }
    }
    /// Once more, when this thread holds it already or is inside a
    /// [`Detached`] hold of it.
    fn again(db: &str) -> Option<Self> {
        let part = HELD.with(|h| h.borrow().iter().find(|x| x.db == db).map(|x| if x.own > 0 { Part::Own } else { Part::Entered }))?;
        Some(Self::new(db, part))
    }
    /// At once, or an error, on the thread that has it too: for the start of
    /// a change, which is never part of another. A step inside a change asks
    /// with [`DbBusy::hold`].
    pub(crate) fn take(db: &str) -> Result<Self, EnsureError> {
        let mut s = switching().lock().unwrap_or_else(|e| e.into_inner());
        if !s.insert(db.to_string()) {
            return Err(EnsureError::Refused(format!(
                "busy: another change to {db} is running (a switch, migrate, dump, restore, drop, grant, role step, App connect or Postgres move); try again when it ends"
            )));
        }
        Ok(Self::new(db, Part::Own))
    }
    /// At once, or an error for the person who asked: for a step that holds
    /// something others wait for (`db drop`).
    pub(crate) fn at_once(db: &str) -> Result<Self, super::ops::OpsError> {
        Self::take(db).map_err(|_| Self::is_busy(db))
    }
    fn is_busy(db: &str) -> super::ops::OpsError {
        super::ops::OpsError::NotReady(format!(
            "{BUSY}{db} is running (a switch, a restore, a migration, a grant, a role step or an App's connect): try again when it is done; nothing changed"
        ))
    }
    /// After a short wait at most ([`BUSY_WAIT`]); at once inside a step that
    /// has it. Whoever has the server-wide turn never waits here: a change
    /// that holds the database may be waiting for the turn.
    pub(crate) fn hold(db: &str) -> Result<Self, super::ops::OpsError> {
        #[cfg(test)]
        if let Some(then) = BEFORE_HOLD.take() {
            then();
        }
        if let Some(again) = Self::again(db) {
            return Ok(again);
        }
        let until = std::time::Instant::now() + if super::ops::turn::held() { std::time::Duration::ZERO } else { BUSY_WAIT };
        loop {
            match Self::take(db) {
                Ok(b) => return Ok(b),
                Err(_) if std::time::Instant::now() < until => std::thread::sleep(std::time::Duration::from_millis(50)),
                Err(_) => return Err(Self::is_busy(db)),
            }
        }
    }
    /// Wait for the lock, at most `limit`; at once inside a step that has it.
    /// `None`: it never came free.
    pub(crate) fn wait(db: &str, limit: std::time::Duration) -> Option<Self> {
        if let Some(again) = Self::again(db) {
            return Some(again);
        }
        let until = std::time::Instant::now() + limit;
        loop {
            match Self::take(db) {
                Ok(b) => return Some(b),
                Err(_) if std::time::Instant::now() < until => std::thread::sleep(std::time::Duration::from_millis(100)),
                Err(_) => return None,
            }
        }
    }
    /// A hold that moves to another thread (a Postgres move's worker): never
    /// taken again by the thread that started it.
    pub(crate) fn take_detached(db: &str) -> Result<Detached, EnsureError> {
        let mut s = switching().lock().unwrap_or_else(|e| e.into_inner());
        if !s.insert(db.to_string()) {
            return Err(EnsureError::Refused(format!("busy: another change to {db} is running; try again when it ends")));
        }
        Ok(Detached(db.to_string()))
    }
}
impl Drop for DbBusy {
    fn drop(&mut self) {
        if count_out(&self.db, self.part) && self.part == Part::Own {
            switching().lock().unwrap_or_else(|e| e.into_inner()).remove(&self.db);
        }
    }
}

/// [`DbBusy::take_detached`]: free once this goes, on whichever thread.
#[derive(Debug)]
pub(crate) struct Detached(String);
impl Drop for Detached {
    fn drop(&mut self) {
        switching().lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
    }
}

/// This thread does the work of a [`Detached`] hold until it is dropped: a
/// step here goes on inside that hold, as inside one of the thread's own.
#[derive(Debug)]
pub(crate) struct Entered {
    db: String,
    _here: std::marker::PhantomData<*const ()>,
}
impl Entered {
    /// Only for whoever has the [`Detached`] hold of `db`.
    pub(crate) fn new(db: &str) -> Self {
        count_in(db, Part::Entered);
        Self { db: db.to_string(), _here: std::marker::PhantomData }
    }
}
impl Drop for Entered {
    fn drop(&mut self) {
        // The hold itself is the worker's: only this thread is out of it.
        count_out(&self.db, Part::Entered);
    }
}

/// A database's lock for a change that goes on outside this crate: an App's
/// connect makes the roles and then its record, both under one hold. Taken
/// and dropped on one thread; steps in here on that thread go on inside it.
pub struct Held(#[allow(dead_code)] DbBusy);

/// [`DbBusy::hold`] for such a change.
pub fn hold_database(db: &str) -> Result<Held, super::ops::OpsError> {
    DbBusy::hold(db).map(Held)
}

/// The target set up while nobody else can connect: K2's logins with their
/// passwords now, a login for each workspace it was shared with since, K2's
/// helpers, and every right as the server's records say. The roles its
/// agent made may do no more there than their record says now; the last
/// answer has a line for each that was changed for it. `since`: the moment
/// the target is of.
fn prepare(
    ops: &dyn SystemOps,
    secrets: &dyn SecretStore,
    db: &str,
    id: &str,
    to: &Cluster,
    since: Option<i64>,
) -> Result<(super::ops::settle::Said, Vec<String>, Vec<String>, Vec<String>), EnsureError> {
    let there = |what: &str, why: &str| EnsureError::Helper(format!("{what} on {}: {why}; {db} was not switched", to.label()));
    psql(ops, to, "postgres", &own_only_sql(db))?;
    let row = super::ops::active_row_by_name(db).map_err(|e| there("its record", e.hint()))?;
    let roles = crate::db_roles::as_recorded::no_more_than_recorded(ops, to, &row, since).map_err(|e| there("the roles its agent made", &e.hint))?;
    super::ops::ensure_logins(ops, secrets, &row, to).map_err(|e| there("the logins of those it is shared with", e.hint()))?;
    let (mut done, mut skipped) = (Vec::new(), Vec::new());
    for shared in [false, true] {
        let (sql, d, s) = rekey_sql(secrets, db, id, shared)?;
        if !sql.is_empty() {
            let sql = format!("{}{sql}", crate::db_roles::sql::QUIET_ALL_SQL);
            psql(ops, to, "postgres", &sql).map_err(|e| there(&format!("setting {db}'s logins"), &crate::db_roles::sql::scrub(&e.hint().replace(&sql, "[sql]"))))?;
        }
        done.extend(d);
        skipped.extend(s);
    }
    super::ops::ensure_k2_helpers_on(ops, &row, to).map_err(|e| there("its setup", e.hint()))?;
    let said = super::ops::settle::settle(ops, &row, to, false, true).map_err(|e| there("who may use it", e.hint()))?;
    Ok((said, done, skipped, roles))
}

/// When the database left its older major, while that copy is kept.
fn moved_at(id: &str) -> Option<i64> {
    k2_core::db::shared().lock().query_row("SELECT moved_at FROM sql_databases WHERE id = ?1", [id], |r| r.get(0)).ok().flatten()
}

/// [`prepare`] for a database that goes back to its copy on major `m`
/// (`db upgrade --rollback`): the same setup, before its record names that
/// copy. What it answers is said with the way back.
pub fn prepare_on_major(ops: &dyn SystemOps, secrets: &dyn SecretStore, db: &str, m: u32) -> Result<Vec<String>, String> {
    let run = || -> Result<Vec<String>, EnsureError> {
        let (id, _) = active_row(db)?;
        let to = cluster::for_major(m).ok_or_else(|| EnsureError::NotFound(format!("no cluster of Postgres {m} on record")))?;
        prepare(ops, secrets, db, &id, &to, moved_at(&id)).map(|(_, _, _, roles)| roles)
    };
    run().map_err(|e| e.hint().to_string())
}

/// Which way a switch of `db` from `from` to `to` goes, if it is one at all:
/// to a restore of `from`, or back to where it was switched away from.
fn direction(db: &str, from: &Cluster, to: &Cluster) -> Option<Direction> {
    match (restored_of(to), last_switch(db)) {
        (Some((src, moment)), _) if src == from.name => Some(Direction::Restore { moment }),
        (_, Some((f, t, at))) if f == to.name && t == from.name => Some(Direction::Rollback { since: at }),
        _ => None,
    }
}

/// The change lock, for the daemon's own steps around a database (an App's
/// disconnect, a handover): free again when this goes.
#[derive(Debug)]
pub struct Hold(#[allow(dead_code)] DbBusy);

/// Hold `db`, waiting at most `wait` for a change that is running. Refused
/// while it moves or is copied live: what changes here now wouldn't be there.
pub fn hold(db: &str, wait: std::time::Duration) -> Result<Hold, super::ops::OpsError> {
    super::ops::refuse_if_moving(db)?;
    match DbBusy::wait(db, wait) {
        // A move may have begun while this waited.
        Some(b) => super::ops::refuse_if_moving(db).map(|()| Hold(b)),
        None => Err(super::ops::OpsError::Refused("busy", format!("another change of {db} is running; try again when it ends. Nothing was changed"))),
    }
}

/// `k2 db cluster switch <db> --to <cluster> [--yes]`. Without `confirm`
/// it changes nothing and answers the moment and what would be lost.
pub fn switch(ops: &dyn SystemOps, secrets: &dyn SecretStore, db: &str, to_spec: &str, confirm: bool, by: &str) -> Result<Value, EnsureError> {
    if !db_name_ok(db) {
        return Err(EnsureError::Usage(format!("{db:?} is not a {} database name", k2_core::brand::PRODUCT_NAME)));
    }
    let (id, project) = active_row(db)?;
    let from = cluster::for_db(db).map_err(EnsureError::NotFound)?;
    let to = cluster::named_target(to_spec, None)?;
    if to.major != from.major || to.name == from.name {
        return Err(EnsureError::Usage(format!(
            "{db} is on {}; --to names {}: a switch goes to another cluster of the same major",
            from.label(),
            to.label()
        )));
    }
    if to.owner_project.as_deref().is_some_and(|o| o != project) {
        return Err(EnsureError::NotYours(format!("{} is another workspace's cluster", to.label())));
    }
    let dir = match direction(db, &from, &to) {
        Some(d) => d,
        None => {
            return Err(EnsureError::Refused(format!(
                concat!("{} is neither a restore of {} (`", k2_core::cli_name!(), " db cluster restore {} --to <time> --as <new>`) nor the cluster {} was switched away from; nothing changed"),
                to.label(),
                from.label(),
                from.name,
                db
            )))
        }
    };
    let owner = psql(ops, &to, "postgres", &format!("SELECT pg_catalog.pg_get_userbyid(datdba) FROM pg_catalog.pg_database WHERE datname = '{db}';\n"))?;
    if owner.trim() != format!("{db}_migrator") {
        return Err(EnsureError::Refused(format!(
            "{} has no database {db} owned by {db}_migrator (it answered {:?}); nothing changed",
            to.label(),
            owner.trim()
        )));
    }
    let apps = crate::host::get().connections_on_db(db);
    let (moment, lost) = match &dir {
        Direction::Restore { moment } => (
            *moment,
            format!(
                "{db} goes back to {} UTC: every write to it on {} after that moment is left behind there (the cluster is kept, closed, for a rollback); logins and passwords go back to that moment too, so {} sets each App's again",
                token(*moment),
                from.label(),
                k2_core::brand::PRODUCT_NAME
            ),
        ),
        Direction::Rollback { since } => (
            *since,
            format!(
                "{db} goes back to {} as it was when it was switched away at {} UTC: every write to it on {} since then is left behind there (kept, closed)",
                to.label(),
                token(*since),
                from.label()
            ),
        ),
    };
    let kind = if matches!(dir, Direction::Restore { .. }) { "restore" } else { "rollback" };
    let preview = json!({
        "db": db, "from": from.label(), "to": to.label(), "kind": kind, "moment": token(moment), "lost": lost,
        "apps": apps.iter().map(|(a, n)| json!({"app": a, "as": n})).collect::<Vec<_>>(),
    });
    if !confirm {
        let mut v = preview;
        v["ok"] = json!(false);
        v["needsConfirm"] = json!(true);
        return Ok(v);
    }
    let _busy = DbBusy::take(db)?;
    if let Some(why) = crate::host::get().db_held(db) {
        return Err(EnsureError::Refused(why));
    }
    // What was read above may have changed until the database was held:
    // another switch may have ended meanwhile. Read again, and go on only
    // when it is still the same and isn't on the move; the Apps are read
    // again in any case.
    super::ops::refuse_if_moving(db).map_err(|e| EnsureError::Refused(e.hint().to_string()))?;
    let now = cluster::for_db(db).map_err(EnsureError::NotFound)?;
    if active_row(db)?.0 != id || now.name != from.name || direction(db, &now, &to).as_ref() != Some(&dir) {
        return Err(EnsureError::Refused(format!(
            "{db} changed while this switch waited for it (it is on {} now); nothing changed. Look again with `{} db cluster switch {db} --to {}`",
            now.label(),
            k2_core::cli_name!(),
            to.name
        )));
    }
    let apps = crate::host::get().connections_on_db(db);
    let active = super::ops::active_row_by_name(db).map_err(|e| EnsureError::NotFound(e.hint().to_string()))?;
    crate::db_roles::refuse_open_reach(ops, &to, &id, db).map_err(|e| EnsureError::Refused(e.hint))?;
    // 3. The old copy closes; the target's lets the superuser in alone.
    psql(ops, &from, "postgres", &open_sql(db, false))?;
    let back = |e: EnsureError| {
        for (cl, open) in [(&to, false), (&from, true)] {
            if let Err(b) = psql(ops, cl, "postgres", &open_sql(db, open)) {
                eprintln!("[db] switch {db}: undoing on {}: {}", cl.label(), b.hint());
            }
        }
        e
    };
    // 3b. There: K2's own setup and logins, and who may use it, from the
    // server's records now. Whatever of it fails, nothing is switched.
    let (said, rekeyed, not_rekeyed, roles) = prepare(ops, secrets, db, &id, &to, Some(moment)).map_err(back)?;
    // 4. The row, in one transaction; then the target opens. The people of
    // the moment it goes back to come with it: no removal from before may
    // take them.
    crate::host::get().before_restore(db);
    repoint(&id, db, &from, &to, &dir, by).map_err(back)?;
    let opened = psql(ops, &to, "postgres", &open_sql(db, true)).map_err(|e| e.hint().to_string());
    // A restore before this that couldn't set who may use it is settled too.
    if let Err(e) = super::ops::settle::unmark(&id) {
        eprintln!("[db] switch {db}: {}", e.hint());
    }
    // 5. Each App's side on the target.
    let mut app_results = Vec::new();
    let mut apps_ok = true;
    for (app, as_name) in &apps {
        match crate::host::get().reconnect_for_switch(by, app, as_name) {
            Ok(v) => app_results.push(json!({"app": app, "as": as_name, "ok": true, "check": v.get("check"), "rehost": v.get("rehost")})),
            Err((code, hint)) => {
                apps_ok = false;
                app_results.push(json!({"app": app, "as": as_name, "ok": false, "error": code, "hint": hint}));
            }
        }
    }
    // 6. A restored target archives and gets a base backup.
    let mut archive = Value::Null;
    if kind == "restore" && !to.wal_archive {
        archive = match cluster::archive_named(ops, &to, true) {
            Ok(_) => match super::pitr::basebackup(ops, &to) {
                Ok(b) => json!({"walArchive": true, "baseBackup": b["backup"]["stamp"]}),
                Err(e) => json!({"walArchive": true, "baseBackupError": e.hint()}),
            },
            Err(e) => json!({"walArchive": false, "error": e.hint()}),
        };
    }
    eprintln!("[db] switch {db} {} -> {} ({kind}) by {by}", from.label(), to.label());
    let mut v = preview;
    v["ok"] = json!(apps_ok && opened.is_ok());
    v["switched"] = json!(true);
    v["apps"] = json!(app_results);
    v["archive"] = archive;
    v["loginsSet"] = json!(rekeyed);
    let mut notes = said.tell(&active, &mut v);
    if !roles.is_empty() {
        v["rolesAsRecorded"] = json!(roles);
        notes.extend(roles);
    }
    if let Err(e) = opened {
        notes.push(format!("{db} is on {} now but couldn't be opened there ({e}): the rollback command takes it back", to.label()));
    }
    if !notes.is_empty() {
        v["notes"] = json!(notes);
    }
    if !not_rekeyed.is_empty() {
        v["loginsNotSet"] = json!(not_rekeyed);
    }
    // Logins the workspace's agent made: the restore turned them off, and
    // their passwords are from that moment.
    match crate::db_roles::recorded_logins(&id) {
        Ok(l) if !l.is_empty() => {
            v["roleLogins"] = json!(l);
            v["roleLoginsNext"] = json!(l.iter().map(|n| format!("{} db role password {n} --db {db}", k2_core::brand::CLI_NAME)).collect::<Vec<_>>());
        }
        Ok(_) => {}
        Err(e) => eprintln!("[db] switch {db}: its own logins weren't read: {}", e.hint),
    }
    v["rollback"] = json!(format!(
        concat!(k2_core::cli_name!(), " db cluster switch {} --to {} (kept, closed, until then)"),
        db, from.name
    ));
    Ok(v)
}

#[cfg(test)]
#[path = "switch_tests.rs"]
mod tests;

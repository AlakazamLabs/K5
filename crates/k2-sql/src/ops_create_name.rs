//! Which name a new database gets, and its record.
//!
//! A new database has its name and its two roles to itself. No record here
//! has that name, a dropped one neither, so nothing that remembers a dropped
//! database (an App, a saved URL, a backup) ever finds a new one in its
//! place. No cluster has a database of that name, or a role named as one of
//! its two. It has no `__` and no `_` at its end: `<database>__…` is how the
//! roles made for one database start. The `--id` is another thing: a dropped
//! record gives it up to the next database made with it.

use std::collections::{HashMap, HashSet};

use super::{
    ws_login::{only_a_name, sign_in_sql, Login}, default_agent_role, pg_ident_for_project, pg_quote_ident, pg_quote_literal, refuse_dangerous_role_sql,
    su_psql, Cluster, OpsError, SecretStore, SystemOps,
};
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};

/// The longest name of a new database, in bytes: `<name>_migrator` has to
/// fit Postgres's 63.
pub(super) const MAX_NAME: usize = 63 - "_migrator".len();

fn unread(e: rusqlite::Error) -> OpsError {
    OpsError::Engine(format!("read the database records: {e}"))
}

/// The live database a create without `--id` and `--name` answers: the one
/// named `base`, or after a drop `base_2`, `base_3` …, the oldest first. One
/// that got its number from its own `--id` is not it.
pub(super) fn live_default(conn: &rusqlite::Connection, project_id: &str, base: &str) -> Result<Option<String>, OpsError> {
    let mut st = conn
        .prepare("SELECT name, client_id FROM sql_databases WHERE project_id = ?1 AND status = 'active' ORDER BY created_at, rowid")
        .map_err(unread)?;
    let rows = st
        .query_map([project_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))
        .map_err(unread)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(unread)?;
    Ok(rows
        .into_iter()
        .find(|(name, id)| match name.strip_prefix(base) {
            Some("") => true,
            Some(rest) => rest
                .strip_prefix('_')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && id.as_deref().map(slug).as_deref() != Some(n)),
            None => false,
        })
        .map(|(name, _)| name))
}

/// `name` with each run of `_` as one, and none at its end.
fn single(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if c != '_' || !out.ends_with('_') {
            out.push(c);
        }
    }
    out.truncate(out.trim_end_matches('_').len());
    out
}

fn slug(client_id: &str) -> String {
    single(&client_id.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect::<String>())
}

/// What a second database made with `--id` is named after.
pub(super) fn stem_for_id(base: &str, client_id: &str) -> String {
    format!("{base}_{}", slug(client_id))
}

/// `--id` names one database of the workspace: one of the other kind (`test`
/// or not) that is there has it.
pub(super) fn refuse_id_in_use(conn: &rusqlite::Connection, project_id: &str, client_id: &str, test: bool) -> Result<(), OpsError> {
    let other = if test { "active" } else { "test" };
    let there = conn.query_row(
        "SELECT name FROM sql_databases WHERE project_id = ?1 AND client_id = ?2 AND status = ?3",
        [project_id, client_id, other],
        |r| r.get::<_, String>(0),
    );
    match there {
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(()),
        Err(e) => Err(unread(e)),
        Ok(name) => Err(OpsError::Refused(
            "id_in_use",
            format!(
                "--id {client_id} is this workspace's {} database {name}, so no new one was made. Choose another --id",
                if test { "live" } else { "test" }
            ),
        )),
    }
}

/// What has a name already: the records (a bind role among them), the other
/// workspaces' own names, and every cluster's databases and roles.
struct Taken {
    /// Name, and is it only a dropped one's?
    recorded: HashMap<String, bool>,
    bind_roles: HashSet<String>,
    /// `ws_<id>` of every other workspace, and of this one.
    others: Vec<String>,
    own_ident: String,
    databases: HashMap<String, String>,
    roles: HashMap<String, String>,
    own_login: String,
    /// The workspace's own login on the cluster the database goes on
    /// (`ws_<id>_agent`: the workspace's on every database shared with it, so
    /// it may be there before its first database), and whether it inherits.
    own: Login,
    own_inherits: bool,
    /// The cluster where that login isn't one K2 can use.
    own_is_not_ours: Option<String>,
}

/// The new database's name, and its workspace's own login as found.
pub(super) struct Found {
    pub name: String,
    pub own: Login,
    pub own_inherits: bool,
}

impl Taken {
    /// `kept`: the password K2 has for the workspace's own login.
    fn load(ops: &dyn SystemOps, project_id: &str, on: &Cluster, kept: Option<&str>) -> Result<Self, OpsError> {
        let mut t = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let mut recorded = HashMap::new();
            let mut st = conn.prepare("SELECT name, status = 'dropped' FROM sql_databases").map_err(unread)?;
            for r in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))).map_err(unread)? {
                let (name, dropped) = r.map_err(unread)?;
                *recorded.entry(name).or_insert(true) &= dropped;
            }
            let mut st = conn.prepare("SELECT bind_role FROM sql_databases WHERE bind_role IS NOT NULL").map_err(unread)?;
            let bind_roles = st.query_map([], |r| r.get::<_, String>(0)).map_err(unread)?.collect::<rusqlite::Result<_>>().map_err(unread)?;
            let mut st = conn.prepare("SELECT id FROM projects WHERE id != ?1").map_err(unread)?;
            let others = st
                .query_map([project_id], |r| r.get::<_, String>(0))
                .map_err(unread)?
                .map(|id| id.map(|id| pg_ident_for_project(&id)))
                .collect::<rusqlite::Result<_>>()
                .map_err(unread)?;
            Self {
                recorded,
                bind_roles,
                others,
                own_ident: pg_ident_for_project(project_id),
                databases: HashMap::new(),
                roles: HashMap::new(),
                own_login: default_agent_role(project_id),
                own: Login::Missing,
                own_inherits: false,
                own_is_not_ours: None,
            }
        };
        let mut all = super::cluster::k2_clusters();
        if !all.iter().any(|c| c.port == on.port) {
            all.push(on.clone());
        }
        let names = names_sql(&t.own_login)?;
        for cl in &all {
            let out = su_psql(ops, cl, "postgres", &["-v", "ON_ERROR_STOP=1", "-tA"], Some(names.as_bytes())).map_err(|e| {
                OpsError::NotReady(format!(
                    "Postgres {} can't say which names it has, so no database was made ({}). '{CLI_NAME} db clusters' shows its state",
                    cl.label(),
                    e.hint()
                ))
            })?;
            for line in out.lines().map(str::trim) {
                if let Some(d) = line.strip_prefix("d ") {
                    t.databases.entry(d.into()).or_insert_with(|| cl.label());
                    continue;
                }
                let (found, inherits, r) = match line.split_once(' ') {
                    Some(("r", r)) => (Login::On, false, r),
                    Some(("n", r)) => (Login::NameOnly, false, r),
                    Some(("i", r)) => (Login::NameOnly, true, r),
                    Some(("x", r)) => (Login::Off, false, r),
                    _ => continue,
                };
                t.roles.entry(r.into()).or_insert_with(|| cl.label());
                if r != t.own_login {
                    continue;
                }
                if cl.port == on.port {
                    (t.own, t.own_inherits) = (found, inherits);
                }
                // A login has one password on every cluster: the one kept.
                let ours = match found {
                    Login::On => kept.is_some_and(|pw| has_password(ops, cl, r, pw)),
                    Login::Off => false,
                    _ => true,
                };
                if !ours {
                    t.own_is_not_ours = Some(cl.label());
                }
            }
        }
        Ok(t)
    }

    /// Why `name` can't be a new database's, if it can't.
    fn why(&self, name: &str) -> Option<String> {
        match self.recorded.get(name) {
            Some(true) => return Some(format!("{name} was the name of a database that was dropped, and a new one never gets such a name")),
            Some(false) => return Some(format!("another database on this server is named {name}")),
            None => {}
        }
        if let Some(on) = self.databases.get(name) {
            return Some(format!("Postgres {on} has a database named {name} (a kept copy, or an unfinished create)"));
        }
        if self.is_another_workspaces(name) {
            return Some(format!("{name} is a name of another workspace's own databases and login"));
        }
        if let Some(on) = self.own_is_not_ours.as_ref().filter(|_| format!("{name}_agent") == self.own_login) {
            return Some(format!("Postgres {on} has a role named {} that {PRODUCT_NAME} didn't make or has no password for", self.own_login));
        }
        // The workspace's own login is checked above; as a database's bind
        // role it is another's, like any other.
        [format!("{name}_migrator"), format!("{name}_agent")].into_iter().find_map(|r| {
            let on = self.roles.get(&r).filter(|_| r != self.own_login).map(|on| format!("Postgres {on} has a role named {r}"));
            on.or_else(|| self.bind_roles.contains(&r).then(|| format!("{r} is the bind role of a database here")))
        })
    }
}

impl Taken {
    /// `ws_<id>`, or one that starts with it (`ws_<id>_test`), of another
    /// workspace, also one that isn't on this server.
    fn is_another_workspaces(&self, name: &str) -> bool {
        let of = |ident: &&String| name.strip_prefix(ident.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('_'));
        // Of `ws_a` and `ws_a_b`, `ws_a_b_test` is the longer one's.
        let own = Some(&self.own_ident).filter(of).map_or(0, |o| o.len());
        self.others.iter().filter(of).any(|o| o.len() > own) || (own == 0 && is_workspace_ident(name))
    }
}

/// `ws_<uuid>` with or without a database's `--id` after it: the name of a
/// workspace's database, also one whose record is gone.
fn is_workspace_ident(base: &str) -> bool {
    let Some(rest) = base.strip_prefix("ws_") else { return false };
    let b = rest.as_bytes();
    b.len() >= 36
        && b[..36].iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'_',
            _ => c.is_ascii_digit() || (b'a'..=b'f').contains(c),
        })
        && b.get(36).is_none_or(|c| *c == b'_')
}

/// Every database (`d`) and role: one that signs in (`r`), only a name (`n`,
/// or `i` when it inherits) as the login `own` would be, anything else that
/// can't (`x`). Only `own`'s answer is read as more than a name.
fn names_sql(own: &str) -> Result<String, OpsError> {
    let only = only_a_name(own)?;
    Ok(format!(
        "SELECT 'd ' || datname FROM pg_catalog.pg_database UNION ALL SELECT CASE WHEN a.rolcanlogin THEN 'r ' WHEN NOT ({only}) THEN 'x ' \
         WHEN a.rolinherit THEN 'i ' ELSE 'n ' END || a.rolname FROM pg_catalog.pg_authid a;"
    ))
}

/// Does `role` sign in on `cl` with `pw`? Read from what Postgres stores; a
/// password kept in another way than its default can't be told from here, and
/// counts as the same.
fn has_password(ops: &dyn SystemOps, cl: &Cluster, role: &str, pw: &str) -> bool {
    let sql = format!("SELECT coalesce(rolpassword, '-') FROM pg_catalog.pg_authid WHERE rolname = {};", pg_quote_literal(role));
    su_psql(ops, cl, "postgres", &["-v", "ON_ERROR_STOP=1", "-tA"], Some(sql.as_bytes())).is_ok_and(|v| super::passwords::is_password_of(v.trim(), pw) != Some(false))
}

/// The name of the new database: `stem`, or the first free one of `stem_2`,
/// `stem_3` … A name someone chose is never swapped for another.
/// Asked before anything is made; a cluster that doesn't answer is an error.
pub(super) fn free_name(ops: &dyn SystemOps, project_id: &str, on: &Cluster, stem: &str, chosen: bool, test: bool, kept: Option<&str>) -> Result<Found, OpsError> {
    check_chosen(stem, chosen)?;
    let taken = Taken::load(ops, project_id, on, kept)?;
    // The name of the workspace's own test database stays free for it.
    let for_the_test = (!test).then(|| format!("{}_test", pg_ident_for_project(project_id)));
    let why = |n: &str| {
        if for_the_test.as_deref() == Some(n) {
            return Some(format!("{n} is the name of this workspace's test database"));
        }
        taken.why(n)
    };
    if chosen {
        return match why(stem) {
            None => Ok(Found { name: stem.to_string(), own: taken.own, own_inherits: taken.own_inherits }),
            Some(w) => Err(OpsError::Refused("name_in_use", format!("{w}, so no new one was made. Choose another --name"))),
        };
    }
    let name = (1u32..).map(|n| numbered(stem, n)).find(|n| why(n).is_none()).expect("an unbounded range always finds a free name");
    Ok(Found { name, own: taken.own, own_inherits: taken.own_inherits })
}

/// A name someone chose that no new database may have, whatever there is:
/// asked before anything is made or asked of a server.
pub(super) fn check_chosen(stem: &str, chosen: bool) -> Result<(), OpsError> {
    if chosen && stem.len() > MAX_NAME {
        return Err(OpsError::Usage(format!(
            "the database name '{stem}' is {} characters long and a new one may have {MAX_NAME} (its roles' names are longer)",
            stem.len()
        )));
    }
    let plain = single(stem);
    if chosen && plain != stem {
        let instead = if plain.is_empty() { String::new() } else { format!(": --name {plain} is fine") };
        return Err(OpsError::Usage(format!("the name of a new database can't have two _ in a row or one at its end, and '{stem}' has{instead}")));
    }
    if chosen && stem.starts_with("pg_") {
        return Err(OpsError::Usage(format!("'{stem}' can't be a database's name here: Postgres keeps role names that start with pg_ for itself")));
    }
    Ok(())
}

/// `stem`, `stem_2`, `stem_3` …, cut to fit [`MAX_NAME`], never with a `__`.
fn numbered(stem: &str, n: u32) -> String {
    let suffix = if n < 2 { String::new() } else { format!("_{n}") };
    let head: String = single(stem).chars().take(MAX_NAME - suffix.len()).collect();
    format!("{}{suffix}", head.trim_end_matches('_'))
}

/// One thing a create made, to be taken away again when it can't finish.
enum Made {
    Role(String),
    /// The workspace's own login was only a name (that inherited, or not),
    /// and signs in now.
    SignIn(String, bool),
    Database,
    Secret(String),
}

/// A database being made, one statement at a time. Each thing is noted once
/// Postgres has made it, and only those are taken away again. A role or a
/// database that is there already stops the create and stays as it is.
pub(super) struct Unfinished<'a> {
    ops: &'a dyn SystemOps,
    secrets: &'a dyn SecretStore,
    cl: &'a Cluster,
    name: &'a str,
    made: Vec<Made>,
}

impl<'a> Unfinished<'a> {
    pub fn new(ops: &'a dyn SystemOps, secrets: &'a dyn SecretStore, cl: &'a Cluster, name: &'a str) -> Self {
        Self { ops, secrets, cl, name, made: Vec::new() }
    }

    fn su(&self, sql: &str) -> Result<(), OpsError> {
        su_psql(self.ops, self.cl, "postgres", &["-v", "ON_ERROR_STOP=1"], Some(sql.as_bytes())).map(|_| ())
    }

    /// One statement that makes `what`.
    fn make(&mut self, what: &str, sql: &str, made: Made) -> Result<(), OpsError> {
        self.su(sql).map_err(|e| {
            if !e.hint().contains("already exists") {
                return e;
            }
            OpsError::Refused("name_in_use", format!("{what} appeared on the server while the database was being made. It was left as it was, and no database was made. Try again"))
        })?;
        self.made.push(made);
        Ok(())
    }

    /// A login of this database alone.
    pub fn role(&mut self, role: &str, password: &str) -> Result<(), OpsError> {
        let sql = super::create_role_sql(role, password);
        refuse_dangerous_role_sql(&sql)?;
        self.make(&format!("the role {role}"), &sql, Made::Role(role.into()))
    }

    /// The workspace's own login: made when it is missing, let in when it is
    /// only a name, and left alone when it signs in.
    pub fn own_login(&mut self, role: &str, password: &str, found: Login, inherits: bool) -> Result<(), OpsError> {
        match found {
            Login::Missing => self.role(role, password),
            Login::On => Ok(()),
            Login::Off => Err(OpsError::Engine(format!("internal: {role} is not the workspace's to use"))),
            Login::NameOnly => {
                let sql = sign_in_sql(role, password)?;
                self.make(&format!("the login {role}"), &sql, Made::SignIn(role.into(), inherits))
            }
        }
    }

    pub fn database(&mut self, owner: &str) -> Result<(), OpsError> {
        let sql = format!("CREATE DATABASE {} OWNER {};", pg_quote_ident(self.name), pg_quote_ident(owner));
        self.make(&format!("a database named {}", self.name), &sql, Made::Database)
    }

    /// Keep `secret`; its reference.
    pub fn secret(&mut self, kind: &str, secret: &str) -> Result<String, OpsError> {
        let sref = self.secrets.store(kind, secret).map_err(OpsError::Engine)?;
        self.made.push(Made::Secret(sref.clone()));
        Ok(sref)
    }

    pub fn done(mut self) {
        self.made.clear();
    }
}

impl Drop for Unfinished<'_> {
    fn drop(&mut self) {
        while let Some(m) = self.made.pop() {
            let gone = match &m {
                Made::Role(r) => self.su(&format!("DROP ROLE IF EXISTS {};", pg_quote_ident(r))),
                Made::SignIn(r, inherits) => {
                    let inherit = if *inherits { "INHERIT" } else { "NOINHERIT" };
                    self.su(&format!("ALTER ROLE {} NOLOGIN PASSWORD NULL {inherit};", pg_quote_ident(r)))
                }
                Made::Database => self.su(&format!(
                    "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = {};\nDROP DATABASE IF EXISTS {};",
                    pg_quote_literal(self.name),
                    pg_quote_ident(self.name)
                )),
                Made::Secret(sref) => self.secrets.delete(sref).map_err(OpsError::Engine),
            };
            if let Err(e) = gone {
                eprintln!("[db] create {}: cleaning up after a failure: {}", self.name, e.hint());
            }
        }
    }
}

/// The record of a new database.
pub(super) struct Record<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub name: &'a str,
    pub client_id: Option<&'a str>,
    pub status: &'a str,
    pub agent_ref: &'a str,
    pub migrator_ref: &'a str,
    pub created_at: i64,
}

/// Write it. A dropped record with the same `--id` gives the id up, in the
/// same transaction, and keeps everything else.
pub(super) fn record(r: &Record<'_>, cl: &Cluster) -> Result<(), OpsError> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let write = || -> rusqlite::Result<()> {
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE sql_databases SET client_id = NULL WHERE project_id = ?1 AND client_id = ?2 AND status = 'dropped'",
            rusqlite::params![r.project_id, r.client_id],
        )?;
        tx.execute(
            "INSERT INTO sql_databases (id, project_id, name, client_id, status, \
             agent_secret_ref, migrator_secret_ref, created_at, cluster_major, cluster_name) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            rusqlite::params![
                r.id,
                r.project_id,
                r.name,
                r.client_id,
                r.status,
                r.agent_ref,
                r.migrator_ref,
                r.created_at,
                (cl.major > 0).then_some(cl.major as i64),
                cl.is_named().then(|| cl.name.clone())
            ],
        )?;
        tx.commit()
    };
    write().map_err(|e| OpsError::Engine(format!("catalog insert: {e}")))
}

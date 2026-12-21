//! What `k2 db restore` does with the dump's grants file, and the roles a
//! dump needs to be read.
//!
//! The file lies in the workspace's own folder, so it gives nobody access:
//! who may use the database is what this server's records say ([`super::settle`]).
//! A workspace the file names and the records don't is in the answer with
//! the `k2 db grant` that shares it again, and who may run that: an agent
//! whose workspace owns the database may, without a person.
//!
//! A dump's policies and grants name roles, and Postgres refuses one that
//! isn't there. So each role the file or the records name is made when
//! missing: a name without a login or a right. Those nothing names after
//! the restore go again.

use super::groups::{create_sql, group_role};
use super::{
    caller_can_manage, create_nologin_role_sql, default_agent_role, grants_for, load_grants_sidecar,
    normalize_relations, pg_quote_ident, pg_quote_literal, pg_role_exists, project_name,
    refuse_sidecar_role, relations_for, su_psql, turn, validate_level, ws_login, DbRow,
    GrantsSidecar, OpsError,
};
use crate::cluster::Cluster;
use crate::secrets::SecretStore;
use crate::sysops::SystemOps;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Mutex;

const STOP: [&str; 2] = ["-v", "ON_ERROR_STOP=1"];

/// The largest grants file read, and the most workspaces in one: each is two
/// or three roles to make.
pub(super) const MAX_FILE: usize = 256 * 1024;
const MAX_GRANTS: usize = 500;

/// A workspace the grants file names and the records don't.
struct Without {
    note: String,
    answer: serde_json::Value,
}

/// What the restore does about the workspaces the file and the records
/// name.
pub(super) struct Plan {
    without: Vec<Without>,
    /// Logins of the recorded ones (workspace ids), and their grants' roles.
    recorded: Vec<String>,
    /// Roles only the file names.
    names: Vec<String>,
    /// For a dump of another database: each grant's role there, and here.
    pub(super) grant_roles: Vec<(String, String)>,
}

/// A workspace as `k2 db grant` takes it: its name when only one has it,
/// else its id. Quoted for a shell when it needs it.
pub(super) fn workspace_word(conn: &rusqlite::Connection, project_id: &str) -> String {
    let alone = |name: &String| {
        conn.query_row("SELECT count(*) FROM projects WHERE name = ?1", [name], |r| r.get::<_, i64>(0)).is_ok_and(|n| n == 1)
    };
    let word = project_name(conn, project_id).filter(alone).unwrap_or_else(|| project_id.to_string());
    if !word.is_empty() && !word.starts_with('-') && word.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b)) {
        word
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// The `k2 db grant` that gives a grant back as the file has it.
pub(super) fn grant_command(who: &str, db: &str, level: &str, can_manage: bool, relations: &[(String, String)]) -> String {
    let mut c = format!("{CLI_NAME} db grant {who} --db {db} --level {level}");
    for (schema, name) in relations {
        c.push_str(&format!(" --relation {schema}.{name}"));
    }
    if can_manage {
        c.push_str(" --manage");
    }
    c
}

/// An id a server makes for a workspace.
fn is_id(project_id: &str) -> bool {
    uuid::Uuid::parse_str(project_id).is_ok_and(|u| u.to_string() == project_id)
}

/// The dump's grants file, when it has one. Without one and with no grant
/// on record there is no telling which roles the dump names.
pub(super) fn read(
    ops: &dyn SystemOps,
    row: &DbRow,
    ws_path: &str,
    dump_rel: &str,
    dump_src: &Path,
) -> Result<Option<GrantsSidecar>, OpsError> {
    let file = load_grants_sidecar(ops, ws_path, dump_rel, dump_src)?;
    let none = || {
        let db = k2_core::db::shared();
        let conn = db.lock();
        grants_for(&conn, &row.id).is_empty()
    };
    if file.is_none() && none() {
        return Err(OpsError::NotReady(format!(
            "restore needs {dump_rel}.grants.json so grant LOGINs exist before pg_restore (dump policies BIND). Re-dump with this daemon, or grant the workspaces first."
        )));
    }
    Ok(file)
}

/// The workspace has no database to restore into, so one is made first. A
/// dump nothing here can read, and a grants file that is missing or isn't
/// one, stop before that.
pub(super) fn check_before_create(ops: &dyn SystemOps, project_id: &str, ws_path: &str, dump_rel: &str, dump_src: &Path) -> Result<(), OpsError> {
    let (want, _) = crate::cluster::default_major();
    let there = crate::cluster::k2_clusters().into_iter().find(|c| c.major == want && !c.is_named());
    let (cl, newer_to_come) = there.map_or_else(|| (crate::cluster::primary(), true), |c| (c, false));
    if let Err(e) = super::restore_run::pick(ops, &cl, &dump_src.to_string_lossy()) {
        // Making the database also installs its Postgres, which may read a
        // dump that the older one here can't.
        let mut first = [0u8; 5];
        let is_dump = std::fs::File::open(dump_src).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut first)).is_ok() && first == *b"PGDMP";
        if !(newer_to_come && is_dump) {
            return Err(e);
        }
    }
    let row = DbRow {
        id: String::new(),
        name: super::pg_ident_for_project(project_id),
        project_id: project_id.to_string(),
        agent_secret_ref: None,
        migrator_secret_ref: None,
        status: "active".into(),
        bind_role: None,
    };
    plan(&row, read(ops, &row, ws_path, dump_rel, dump_src)?, None).map(|_| ())
}

/// The database a restore made, and what became of `DATABASE_URL`.
pub(crate) struct MadeOne {
    pub name: String,
    pub kept: serde_json::Value,
}

/// Make the workspace's database for a restore. One that was made in the
/// meantime is somebody's, and not this restore's to write over.
/// With the new database's lock, taken before the turn goes: nothing comes
/// between its create and the restore into it.
pub(super) fn make_one(ops: &dyn SystemOps, secrets: &dyn SecretStore, project_id: &str) -> Result<(MadeOne, crate::switch::DbBusy), OpsError> {
    let _turn = super::turn::take();
    if let Some(there) = super::own_default_row(project_id) {
        return Err(OpsError::NotReady(format!(
            "{0} was made for this workspace at the same moment, so nothing was restored. To restore over it, name it: --db {0}",
            there.name
        )));
    }
    let cap = super::project_cap(&k2_core::db::shared().lock(), project_id);
    let v = super::create_database(ops, secrets, project_id, cap, None, None)?;
    let made = MadeOne { name: v["name"].as_str().unwrap_or_default().to_string(), kept: crate::vault_url::keep(project_id, &v) };
    let busy = crate::switch::DbBusy::at_once(&made.name)?;
    Ok((made, busy))
}

/// Reads all of the file before anything is made or changed: an entry that
/// can't be is an error. `copied_from`: the other database the dump is of, as
/// the dump itself says.
pub(super) fn plan(row: &DbRow, file: Option<GrantsSidecar>, copied_from: Option<&str>) -> Result<Plan, OpsError> {
    let may_grant = caller_can_manage(
        crate::host::get().request_principal().map(|p| p.workspace_uuid).as_deref(),
        row,
    )
    .is_ok();
    let h = k2_core::db::shared();
    let conn = h.lock();
    let recorded: Vec<String> = grants_for(&conn, &row.id).into_iter().map(|g| g.project_id).collect();
    let mut plan = Plan { without: Vec::new(), recorded, names: Vec::new(), grant_roles: Vec::new() };
    let Some(file) = file else { return Ok(plan) };
    let same = file.database_id.as_deref() == Some(row.id.as_str());
    if file.grants.len() > MAX_GRANTS {
        return Err(OpsError::Usage(format!("the grants file names {} workspaces; at most {MAX_GRANTS} can be", file.grants.len())));
    }
    let from = file.database_name.as_deref().filter(|n| !n.is_empty()).or(copied_from).unwrap_or(&row.name);
    if from.len() > 63 || !from.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') {
        return Err(OpsError::Usage("the grants file's databaseName isn't a database's name".into()));
    }
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for g in &file.grants {
        let level = validate_level(&g.level)?;
        let relations = g.relations.as_deref().map(normalize_relations).transpose()?;
        let role = default_agent_role(&g.project_id);
        if let Some(named) = g.role.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
            refuse_sidecar_role(named)?;
            if named != role {
                return Err(OpsError::Usage(format!("grants sidecar role {named} is not its workspace's own ({role})")));
            }
        }
        // Ids that read as one role are one workspace's, whatever their
        // letters: the one on record, when there is one.
        if !seen.insert(role.clone()) {
            return Err(OpsError::Usage(format!("the grants file names {role}'s workspace twice")));
        }
        if from != row.name {
            plan.grant_roles.push((group_role(from, &g.project_id), group_role(&row.name, &g.project_id)));
        }
        if role == default_agent_role(&row.project_id) || role == super::settle::agent_of(&row.name) || plan.recorded.iter().any(|p| default_agent_role(p) == role) {
            continue;
        }
        let here = project_name(&conn, &g.project_id);
        if here.is_some() || is_id(&g.project_id) {
            plan.names.extend([role, group_role(from, &g.project_id), group_role(&row.name, &g.project_id)]);
        }
        let who = workspace_word(&conn, &g.project_id);
        let mut command = grant_command(&who, &row.name, level, g.can_manage, relations.as_deref().unwrap_or(&[]));
        let why = match (&here, same, &relations) {
            (None, ..) => format!("{PRODUCT_NAME} has no such workspace on this server"),
            (_, true, _) => "its grant was taken back after this dump".to_string(),
            (_, _, None) => "a restore gives nobody access by itself, and this dump doesn't record whether its grant was limited to some tables".to_string(),
            _ => "a restore gives nobody access by itself".to_string(),
        };
        if relations.is_none() {
            command.push_str(" --relation <schema.table>");
        }
        let limit = if relations.is_none() { " (one --relation for each table it was limited to; without any: every table)" } else { "" };
        let (by, do_it) = match (&here, may_grant) {
            (None, _) => ("nobody", "Once it has one".to_string()),
            (_, true) => ("you", "You can run this to share it again".to_string()),
            (_, false) => ("person", "This needs your person (an Owner or Admin of this server)".to_string()),
        };
        // The id is the file's word: shown on one line, whatever is in it.
        let shown: String = who.chars().map(|c| if c.is_control() { '?' } else { c }).collect();
        let command: String = command.chars().map(|c| if c.is_control() { '?' } else { c }).collect();
        plan.without.push(Without {
            note: format!("workspace {shown} has no access to {}: {why}. {do_it}: {command}{limit}", row.name),
            answer: serde_json::json!({
                "projectId": g.project_id, "workspace": here, "level": level, "canManage": g.can_manage,
                "why": why, "command": command, "by": by,
            }),
        });
    }
    plan.names.sort();
    plan.names.dedup();
    Ok(plan)
}

/// The login of a workspace on record, on this cluster.
pub(super) fn ensure_login(ops: &dyn SystemOps, secrets: &dyn SecretStore, cl: &Cluster, project_id: &str) -> Result<(), OpsError> {
    let role = default_agent_role(project_id);
    let _turn = turn::take();
    // A workspace that is gone from this server signs in nowhere: its grant
    // needs the name only.
    let gone = project_name(&k2_core::db::shared().lock(), project_id).is_none();
    match ws_login::state(ops, cl, &role)? {
        ws_login::Login::Missing if gone => {
            su_psql(ops, cl, "postgres", &STOP, Some(create_nologin_role_sql(&role).as_bytes()))?;
        }
        ws_login::Login::Missing | ws_login::Login::NameOnly if !gone => {
            ws_login::mint(ops, secrets, &role, true, cl)?;
        }
        _ => {}
    }
    Ok(())
}

/// Roles made for restores alone, by the cluster's port, and how many
/// restores need each now: the last of them drops it.
static LENT: Mutex<BTreeMap<(u16, String), usize>> = Mutex::new(BTreeMap::new());

fn lent() -> std::sync::MutexGuard<'static, BTreeMap<(u16, String), usize>> {
    LENT.lock().unwrap_or_else(|e| e.into_inner())
}

impl Plan {
    /// Every role the dump may name, made when it is missing. Answers the
    /// ones made for the file alone, here or by another restore that runs
    /// now. After an error none of those is
    /// left.
    pub(super) fn make_roles(&self, ops: &dyn SystemOps, secrets: &dyn SecretStore, row: &DbRow, cl: &Cluster) -> Result<Vec<String>, OpsError> {
        let _turn = turn::take();
        let mut made = Vec::new();
        match self.make(ops, secrets, row, cl, &mut made) {
            Ok(()) => Ok(made),
            Err(e) => {
                if let Err(b) = unmake_roles(ops, cl, &made) {
                    eprintln!("[db] {}: roles made for a restore stay: {}", row.name, b.hint());
                }
                Err(e)
            }
        }
    }

    fn make(&self, ops: &dyn SystemOps, secrets: &dyn SecretStore, row: &DbRow, cl: &Cluster, made: &mut Vec<String>) -> Result<(), OpsError> {
        for id in &self.recorded {
            ensure_login(ops, secrets, cl, id)?;
            su_psql(ops, cl, "postgres", &STOP, Some(create_sql(&group_role(&row.name, id)).as_bytes()))?;
        }
        for role in &self.names {
            // One that is there stays as it is, whoever's it is.
            let key = (cl.port, role.clone());
            if !pg_role_exists(ops, cl, role)? {
                su_psql(ops, cl, "postgres", &STOP, Some(create_nologin_role_sql(role).as_bytes()))?;
            } else if !lent().contains_key(&key) {
                continue;
            }
            *lent().entry(key).or_insert(0) += 1;
            made.push(role.clone());
        }
        Ok(())
    }

    /// One line per workspace left without access.
    pub(super) fn notes(&self) -> Vec<String> {
        self.without.iter().map(|w| w.note.clone()).collect()
    }

    /// The same for `--json` readers.
    pub(super) fn answer(&self) -> Vec<serde_json::Value> {
        self.without.iter().map(|w| w.answer.clone()).collect()
    }
}

/// The roles [`Plan::make_roles`] answered, dropped again when no other
/// restore needs them and nothing names them. One that stays (a policy is
/// for it) has no login and no right; one that has a password by now is
/// somebody's login and stays too.
pub(super) fn unmake_roles(ops: &dyn SystemOps, cl: &Cluster, made: &[String]) -> Result<(), OpsError> {
    let _turn = turn::take();
    let done: Vec<&String> = made.iter().filter(|r| no_longer_lent(cl.port, r)).collect();
    if done.is_empty() {
        return Ok(());
    }
    let sql: String = done
        .into_iter()
        .map(|r| {
            let only_a_name = format!("SELECT 1 FROM pg_catalog.pg_authid WHERE rolname = {} AND NOT rolcanlogin AND rolpassword IS NULL", pg_quote_literal(r));
            format!("DO $k2$ BEGIN IF EXISTS ({only_a_name}) THEN DROP ROLE {}; END IF; EXCEPTION WHEN dependent_objects_still_exist THEN NULL; END $k2$;\n", pg_quote_ident(r))
        })
        .collect();
    su_psql(ops, cl, "postgres", &STOP, Some(sql.as_bytes()))?;
    Ok(())
}

/// One restore less needs `role`: was it the last?
fn no_longer_lent(port: u16, role: &str) -> bool {
    let (mut l, key) = (lent(), (port, role.to_string()));
    match l.get_mut(&key) {
        Some(n) if *n > 1 => {
            *n -= 1;
            false
        }
        _ => {
            l.remove(&key);
            true
        }
    }
}

/// The tables each grant is limited to, as the grants file records them
/// (an empty list: every table).
pub(super) fn relations_recorded(
    conn: &rusqlite::Connection,
    database_id: &str,
    project_id: &str,
) -> Result<Vec<String>, OpsError> {
    Ok(relations_for(conn, database_id, project_id)?
        .into_iter()
        .map(|(schema, name)| format!("{schema}.{name}"))
        .collect())
}

/// Inside the privilege sync's loop over schemas `sch`, for a role that
/// reads every table: if a write grant on every table once reached it here
/// (it left default privileges to INSERT), everything it holds goes, before
/// the read grant is made again. `k2 db grant` takes a grant's rights away
/// itself before it makes a narrower one; this is for a grant that is
/// lowered any other way.
pub(super) fn lowered_writer_sql(mig_lit: &str, role_lit: &str) -> String {
    format!(
        "    IF EXISTS (\n\
           SELECT 1 FROM pg_catalog.pg_default_acl d\n\
           JOIN pg_catalog.pg_namespace dn ON dn.oid = d.defaclnamespace\n\
           CROSS JOIN LATERAL pg_catalog.aclexplode(d.defaclacl) x\n\
           WHERE dn.nspname = sch AND d.defaclobjtype = 'r' AND x.privilege_type = 'INSERT'\n\
             AND pg_catalog.pg_get_userbyid(d.defaclrole) = {mig_lit} AND pg_catalog.pg_get_userbyid(x.grantee) = {role_lit}\n\
         ) THEN\n\
         {own}\
           EXECUTE format('ALTER DEFAULT PRIVILEGES FOR ROLE %I IN SCHEMA %I REVOKE ALL ON TABLES FROM %I', {mig_lit}, sch, {role_lit});\n\
           EXECUTE format('ALTER DEFAULT PRIVILEGES FOR ROLE %I IN SCHEMA %I REVOKE ALL ON SEQUENCES FROM %I', {mig_lit}, sch, {role_lit});\n\
         END IF;\n",
        own = super::owner_tables::on_own_sql("REVOKE ALL", "REVOKE ALL", "FROM", role_lit, " CASCADE"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::{self, sync_grants_for};
    use crate::secrets::MemSecretStore;
    use crate::sysops::FakeSystemOps;
    use serde_json::{json, Value};

    struct Fx {
        ops: FakeSystemOps,
        secrets: MemSecretStore,
        owner: String,
        other: String,
        path: String,
        db: String,
        db_id: String,
    }

    const FILE: &str = ".k2/db/dumps/x.dump";

    fn fx() -> Fx {
        k2_core::db::init_for_tests();
        let path = std::env::temp_dir().join(format!("k2-sql-grants-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(path.join(".k2/db/dumps")).unwrap();
        std::fs::write(path.join(FILE), b"").unwrap();
        let path = path.to_string_lossy().into_owned();
        let (owner, other) = (
            uuid::Uuid::new_v4().to_string(),
            uuid::Uuid::new_v4().to_string(),
        );
        {
            let h = k2_core::db::shared();
            let conn = h.lock();
            for t in ["sql_grants", "sql_server", "sql_clusters", "sql_databases"] {
                conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
            }
            conn.execute("INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', 16, 'localhost', 1)", [])
                .unwrap();
            for (id, name, p) in [
                (&owner, format!("own-{}", &owner[..6]), path.clone()),
                (
                    &other,
                    format!("the other {}", &other[..6]),
                    format!("{path}-o"),
                ),
            ] {
                conn.execute(
                    "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
                    [id, &name, &p],
                )
                .unwrap();
            }
        }
        let (ops, secrets) = (FakeSystemOps::baked(), MemSecretStore::default());
        let db = ops::create_database(&ops, &secrets, &owner, 1, None, None).unwrap()["name"]
            .as_str()
            .unwrap()
            .to_string();
        let db_id = ops::target_row(&owner, Some(&db)).unwrap().id;
        Fx {
            ops,
            secrets,
            owner,
            other,
            path,
            db,
            db_id,
        }
    }

    impl Fx {
        /// The grants file, for `database`, with `relations` as given
        /// (`None`: a file that doesn't say).
        fn file(&self, database: &str, level: &str, relations: Option<Value>) {
            let mut g = json!({"projectId": self.other, "level": level, "canManage": false, "role": default_agent_role(&self.other)});
            if let Some(r) = relations {
                g["relations"] = r;
            }
            let v = json!({"databaseId": database, "databaseName": self.db, "grants": [g]});
            std::fs::write(format!("{}/{FILE}.grants.json", self.path), v.to_string()).unwrap();
        }
        fn restore(&self) -> Result<Value, OpsError> {
            ops::restore(&self.ops, &self.secrets, &self.owner, &self.path, FILE)
        }
        fn record(&self) -> Vec<(String, Vec<String>)> {
            let h = k2_core::db::shared();
            let conn = h.lock();
            sync_grants_for(&conn, &self.db_id)
                .unwrap()
                .into_iter()
                .map(|g| {
                    (
                        g.level,
                        g.relations
                            .into_iter()
                            .map(|(s, n)| format!("{s}.{n}"))
                            .collect(),
                    )
                })
                .collect()
        }
    }

    /// What the file says is a database's name and a list of a sane size, or
    /// the restore stops before it makes or changes anything.
    #[test]
    fn a_grants_file_that_cant_be_one_changes_nothing() {
        let _g = crate::sql_server_test_lock();
        let f = fx();
        std::fs::create_dir_all(std::path::Path::new(&f.path).join(FILE).parent().unwrap()).unwrap();
        std::fs::write(format!("{}/{FILE}", f.path), b"").unwrap();
        let grant = json!({"projectId": f.other, "level": "read", "relations": []});
        let many: Vec<Value> = (0..501).map(|_| json!({"projectId": uuid::Uuid::new_v4().to_string(), "level": "read", "relations": []})).collect();
        let long = format!("{}\u{e9}", "d".repeat(47));
        for (what, file) in [
            ("a name cut inside a letter", json!({"databaseName": long, "grants": [grant]})),
            ("a name with quotes", json!({"databaseName": "a\"b", "grants": [grant]})),
            ("too many workspaces", json!({"databaseName": f.db, "grants": many})),
            ("a file of another kind", json!({"databaseName": f.db, "grants": [grant], "more": "x".repeat(300 * 1024)})),
        ] {
            std::fs::write(format!("{}/{FILE}.grants.json", f.path), file.to_string()).unwrap();
            let before = f.ops.pg.lock().unwrap().helper_sql.len();
            let e = f.restore().expect_err(what);
            assert_eq!(e.code(), "usage", "{what}: {}", e.hint());
            let ran: Vec<String> = f.ops.pg.lock().unwrap().helper_sql[before..].to_vec();
            assert!(!ran.iter().any(|s| s.contains("CREATE ROLE") || s.contains("REVOKE")), "{what}: {ran:?}");
        }
    }

    #[test]
    fn a_dump_records_the_tables_a_grant_is_limited_to() {
        let _g = crate::sql_server_test_lock();
        let f = fx();
        let limit = ["app.b".to_string(), "public.a".to_string()];
        ops::grant_access(
            &f.ops, &f.secrets, None, &f.db, &f.other, "read", false, &limit,
        )
        .unwrap();
        ops::dump(&f.ops, &f.secrets, &f.owner, &f.path, Some(FILE)).unwrap();
        let read = |f: &Fx| -> Value {
            serde_json::from_slice(
                &std::fs::read(format!("{}/{FILE}.grants.json", f.path)).unwrap(),
            )
            .unwrap()
        };
        assert_eq!(
            read(&f)["grants"][0]["relations"],
            json!(["app.b", "public.a"])
        );
        ops::grant_access(
            &f.ops,
            &f.secrets,
            None,
            &f.db,
            &f.other,
            "read",
            false,
            &[],
        )
        .unwrap();
        ops::dump(&f.ops, &f.secrets, &f.owner, &f.path, Some(FILE)).unwrap();
        assert_eq!(
            read(&f)["grants"][0]["relations"],
            json!([]),
            "every table is said, not left out"
        );
    }

    #[test]
    fn the_file_gives_nobody_access_and_the_answer_has_the_commands() {
        let _g = crate::sql_server_test_lock();
        for (relations, tail) in [
            (Some(json!(["app.b"])), "--level write --relation app.b"),
            (Some(json!([])), "--level write"),
            (None, "--level write --relation <schema.table>"),
            (Some(Value::Null), "--level write --relation <schema.table>"),
        ] {
            let f = fx();
            let silent = relations.as_ref().is_none_or(Value::is_null);
            f.file("another", "write", relations);
            let v = f.restore().unwrap();
            assert_eq!(v["ok"], true, "{v}");
            assert!(f.record().is_empty(), "{:?}", f.record());
            let command = format!("{CLI_NAME} db grant 'the other {}' --db {} {tail}", &f.other[..6], f.db);
            let note = v["notes"][0].as_str().unwrap();
            assert!(note.contains("gives nobody access by itself") && note.contains(&format!("You can run this to share it again: {command}")), "{v}");
            assert_eq!(note.contains("doesn't record whether its grant was limited"), silent, "{v}");
            let g = &v["grantsNotRestored"][0];
            assert_eq!(
                (g["projectId"].as_str(), g["command"].as_str(), g["by"].as_str()),
                (Some(f.other.as_str()), Some(command.as_str()), Some("you")),
                "{v}"
            );
        }
        // A limit that isn't a table's name is refused, never read as none,
        // and before anything is closed or made.
        let f = fx();
        f.file("another", "read", Some(json!(["pg_catalog.pg_authid"])));
        let before = f.ops.pg.lock().unwrap().helper_sql.len();
        assert_eq!(f.restore().unwrap_err().code(), "usage");
        assert_eq!(f.ops.pg.lock().unwrap().helper_sql.len(), before);
    }

    /// Who may run the commands is asked of `db grant`'s own rule.
    #[test]
    fn the_answer_says_who_may_run_a_command() {
        let _g = crate::sql_server_test_lock();
        let f = fx();
        f.file("another", "read", Some(json!([])));
        let row = ops::target_row(&f.owner, Some(&f.db)).unwrap();
        let said = |who: Option<&str>| {
            let p = who.map(|w| crate::host::HookPrincipal { workspace_uuid: w.to_string(), agent_address: String::new() });
            crate::host::with_test_principal(p, || {
                let file = read(&f.ops, &row, &f.path, FILE, &std::path::Path::new(&f.path).join(FILE)).unwrap();
                let plan = plan(&row, file, None).unwrap();
                (plan.answer()[0]["by"].as_str().unwrap().to_string(), plan.notes()[0].clone())
            })
        };
        let (by, note) = said(Some(&f.owner));
        assert!(by == "you" && note.contains("You can run this"), "the owner workspace's agent: {note}");
        let (by, note) = said(Some(&f.other));
        assert!(by == "person" && note.contains("This needs your person (an Owner or Admin of this server)"), "{note}");
    }

    #[test]
    fn one_workspace_is_named_once_whatever_its_letters() {
        let _g = crate::sql_server_test_lock();
        let f = fx();
        ops::grant_access(&f.ops, &f.secrets, None, &f.db, &f.other, "read", false, &[]).unwrap();
        let g = |id: &str| json!({"projectId": id, "level": "write", "relations": []});
        let write = |grants: Value| std::fs::write(format!("{}/{FILE}.grants.json", f.path), json!({"databaseId": f.db_id, "grants": grants}).to_string()).unwrap();
        for id in [f.other.to_uppercase(), f.other.replace('-', "_")] {
            write(json!([g(&id)]));
            let v = f.restore().unwrap();
            assert!(v.get("grantsNotRestored").is_none(), "{id}: the one on record: {v}");
            assert_eq!(f.record(), [("read".to_string(), vec![])]);
        }
        write(json!([g(&f.other), g(&f.other.to_uppercase())]));
        let e = f.restore().unwrap_err();
        assert!(e.code() == "usage" && e.hint().contains("twice"), "{}", e.hint());
    }

    /// The server can't be set: others stay out, it is on record as
    /// waiting, and the next change to who may use it finishes it first.
    #[test]
    fn a_database_that_could_not_be_set_stays_closed_until_it_is() {
        let _g = crate::sql_server_test_lock();
        let f = fx();
        ops::grant_access(&f.ops, &f.secrets, None, &f.db, &f.other, "read", false, &[]).unwrap();
        f.file(&f.db_id, "read", Some(json!([])));
        f.ops.pg.lock().unwrap().refuse_sql = Some("$k2settle$".into());
        let e = f.restore().unwrap_err();
        assert!(e.hint().contains("is closed to the workspaces and Apps it is shared with") && e.hint().contains("tries again every hour"), "{}", e.hint());
        assert!(ops::settle::waits(&f.db_id).unwrap().is_some());
        let last = f.ops.pg.lock().unwrap().helper_sql.last().unwrap().clone();
        let door = f.ops.pg.lock().unwrap().helper_sql.iter().rev().find(|s| s.contains("$k2door$")).unwrap().clone();
        assert!(door.contains(&format!("'{}_agent'", f.db)) && !door.contains(&default_agent_role(&f.other)), "only its own login comes back: {door} {last}");
        let e = ops::grant_access(&f.ops, &f.secrets, None, &f.db, &f.other, "write", false, &[]).unwrap_err();
        assert!(e.hint().contains("is closed to"), "{}", e.hint());
        assert_eq!(f.record(), [("read".to_string(), vec![])]);
        f.ops.pg.lock().unwrap().refuse_sql = None;
        ops::grant_access(&f.ops, &f.secrets, None, &f.db, &f.other, "write", false, &[]).unwrap();
        assert!(ops::settle::waits(&f.db_id).unwrap().is_none());
        assert_eq!(f.record(), [("write".to_string(), vec![])]);
    }

    #[test]
    fn over_the_same_database_the_servers_record_stands() {
        let _g = crate::sql_server_test_lock();
        let f = fx();
        ops::grant_access(
            &f.ops,
            &f.secrets,
            None,
            &f.db,
            &f.other,
            "read",
            false,
            &["public.a".to_string()],
        )
        .unwrap();
        for relations in [None, Some(json!([])), Some(json!(["app.b"]))] {
            f.file(&f.db_id, "write", relations);
            let v = f.restore().unwrap();
            assert!(v.get("notes").is_none(), "{v}");
            assert_eq!(
                f.record(),
                [("read".to_string(), vec!["public.a".to_string()])]
            );
        }
        // Taken back since the dump: it stays taken back.
        ops::revoke_access(&f.ops, None, &f.db, &f.other).unwrap();
        f.file(&f.db_id, "write", Some(json!(["app.b"])));
        let v = f.restore().unwrap();
        assert!(f.record().is_empty());
        let note = v["notes"][0].as_str().unwrap();
        assert!(
            note.contains("taken back after this dump")
                && note.ends_with("--level write --relation app.b"),
            "{v}"
        );
    }

    #[test]
    fn a_file_can_name_only_a_workspaces_own_role() {
        let _g = crate::sql_server_test_lock();
        let f = fx();
        let v = json!({"databaseId": "x", "grants": [{"projectId": f.other, "level": "read", "relations": [], "role": format!("{}_migrator", f.db)}]});
        std::fs::write(format!("{}/{FILE}.grants.json", f.path), v.to_string()).unwrap();
        let e = f.restore().unwrap_err();
        assert!(
            e.code() == "usage" && e.hint().contains("is not its workspace's own"),
            "{}",
            e.hint()
        );
    }

    /// The file may name a workspace this server never had: nothing that is
    /// there is changed for it.
    #[test]
    fn a_workspace_this_server_does_not_have_gets_a_name_and_nothing_else() {
        let _g = crate::sql_server_test_lock();
        let with = |id: &str, there: bool| {
            let f = fx();
            let role = default_agent_role(id);
            if there {
                f.ops.pg.lock().unwrap().roles.push(role.clone());
            }
            let before = f.ops.pg.lock().unwrap().helper_sql.len();
            let v = json!({"databaseId": "another", "grants": [{"projectId": id, "level": "write", "relations": []}]});
            std::fs::write(format!("{}/{FILE}.grants.json", f.path), v.to_string()).unwrap();
            let v = f.restore().unwrap();
            assert!(f.record().is_empty());
            let sql = f.ops.pg.lock().unwrap().helper_sql[before..].join("\n");
            assert!(
                !sql.contains("PASSWORD") && !sql.contains("WITH LOGIN"),
                "no login is made or changed: {sql}"
            );
            (v["notes"][0].as_str().unwrap().to_string(), sql, role)
        };
        let id = uuid::Uuid::new_v4().to_string();
        let (note, sql, role) = with(&id, false);
        assert!(
            sql.contains(&format!("CREATE ROLE \"{role}\" NOLOGIN")),
            "{sql}"
        );
        assert!(
            note.contains("no such workspace on this server") && note.contains(&id),
            "{note}"
        );
        let (_, sql, role) = with(&id, true);
        assert!(
            !sql.contains(&format!("CREATE ROLE \"{role}\"")),
            "one that is there stays as it is: {sql}"
        );
        for odd in ["x_test", "a; echo $(id)", "A-B"] {
            let (note, sql, role) = with(odd, false);
            assert!(
                !sql.contains(&format!("CREATE ROLE \"{role}\"")),
                "not an id a server makes: {sql}"
            );
            let word = if odd == "a; echo $(id)" {
                "'a; echo $(id)'"
            } else {
                odd
            };
            assert!(note.contains(&format!("db grant {word} --db ")), "{note}");
        }
    }
}

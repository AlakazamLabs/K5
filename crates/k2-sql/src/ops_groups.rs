//! The role a shared database gives another workspace: one per grant, made
//! for that database alone, never a login.
//!
//! - `<db>__ws_<hash>` ([`group_role`]) holds the grant's rights: tables,
//!   sequences, default privileges.
//! - The workspace's own login is a member of it and uses its rights
//!   (`INHERIT TRUE, SET FALSE`), and keeps CONNECT.
//! - The database's migrator may act as it (`INHERIT FALSE, SET TRUE`): the
//!   App-session lane runs there. It is a member of no other workspace's
//!   login.
//! - An App's group role uses its workspace's login on a database the
//!   workspace owns, and this role on one shared with it. It acts as
//!   neither.
//!
//! [`settle_roles`] makes all of that so, and again: at a grant, at every
//! privilege sync and after a move. [`super::settle`] does it with the
//! rights themselves, in one transaction: after a restore or a switch, and
//! at each start ([`boot`]).

use sha2::{Digest, Sha256};

use super::settle::{agent_of, migrator_of, own_roles, pg_name, How, Own, PassedOn, Strip};
use super::{
    active_row_by_name, cluster_of, default_agent_role, exec_as, grants_for, migrator_creds,
    owner_agent_password, pg_quote_ident, pg_quote_literal, refuse_dangerous_role_sql_compat,
    su_psql, sync_grants_for, vaulted_secret_for_role, DbRow, OpsError,
};
use crate::cluster::Cluster;
use crate::secrets::SecretStore;
use crate::sysops::SystemOps;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};

const STOP: [&str; 2] = ["-v", "ON_ERROR_STOP=1"];
const TAG: &str = "__ws_";

/// The role of `project_id`'s grant on `db`: `<db>__ws_<10 hex digits>` of
/// the pair's hash, the database's name cut so it fits Postgres's 63.
pub(crate) fn group_role(db: &str, project_id: &str) -> String {
    let h = Sha256::digest(format!("{db}\0{project_id}").as_bytes());
    let tag: String = h.iter().take(5).map(|b| format!("{b:02x}")).collect();
    format!("{}{TAG}{tag}", head(db))
}

/// As much of a database's name as its grants' roles carry.
fn head(db: &str) -> &str {
    &db[..db.len().min(63 - TAG.len() - 10)]
}

/// The `LIKE` pattern of the roles of `db`'s grants.
fn pattern(db: &str) -> String {
    let h = head(db)
        .replace('\\', "\\\\")
        .replace('_', "\\_")
        .replace('%', "\\%");
    format!("{h}\\_\\_ws\\_%")
}

/// `CREATE ROLE` for a grant's role, when it isn't there.
pub(super) fn create_sql(group: &str) -> String {
    format!(
        "DO $k2grp$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = {l}) THEN \
         CREATE ROLE {g} NOLOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS; END IF; END $k2grp$;\n",
        l = pg_quote_literal(group),
        g = pg_quote_ident(group),
    )
}

/// Every membership `member` has in a role `r` with `which`, taken away,
/// whoever granted it. Inside a `DO` block that declares `m record`.
fn leave(member: &str, which: &str) -> String {
    format!(
        "FOR m IN SELECT r.rolname AS grp, pg_catalog.pg_get_userbyid(x.grantor) AS gby FROM pg_catalog.pg_auth_members x \
         JOIN pg_catalog.pg_roles r ON r.oid = x.roleid WHERE pg_catalog.pg_get_userbyid(x.member) = {member} AND {which} LOOP\n\
         EXECUTE pg_catalog.format('REVOKE %I FROM %I GRANTED BY %I CASCADE', m.grp, {member}, m.gby);\n\
         END LOOP;\n",
        member = pg_quote_literal(member),
    )
}

/// An App connected to the database: its group role, and what that group
/// uses: the database's own login, a grant's role, or nothing (its
/// workspace's grant was taken back).
pub(super) struct App {
    pub group: String,
    pub from: Option<String>,
    /// Other roles the records make its group a member of: left alone
    /// whenever its memberships are set. None today.
    pub also: Vec<String>,
}

/// What [`settle_roles`] sets on one database.
pub(super) struct Wanted {
    /// Workspace id, its login.
    pub shared: Vec<(String, String)>,
    pub apps: Vec<App>,
    /// The database's own roles, its bind role among them.
    pub own: Own,
}

/// The login of `project_id` as someone `db` is shared with: empty when that
/// is the database's own, which always wins. After an App's handover the
/// database has another owner, and its live login still has the old one's
/// name (`ws_<old>_agent`). Such a grant is none: [`super::grants_for`] and
/// the other readers of the records leave it out, `db grant` refuses it
/// ([`super::owner_tables::refuse_own_login`]), and `db revoke` takes nothing
/// from that login.
pub(crate) fn login_of(db: &str, project_id: &str) -> String {
    let login = default_agent_role(project_id);
    if [agent_of(db), migrator_of(db)].contains(&pg_name(&login)) {
        return String::new();
    }
    login
}

pub(super) fn wanted(row: &DbRow, joining: Option<&str>) -> Result<Wanted, OpsError> {
    let h = k2_core::db::shared();
    let conn = h.lock();
    let mut ids: Vec<String> = grants_for(&conn, &row.id)
        .into_iter()
        .map(|g| g.project_id)
        .collect();
    if let Some(p) = joining.filter(|p| !ids.iter().any(|i| i == p)) {
        ids.push(p.to_string());
    }
    let shared: Vec<(String, String)> = ids
        .into_iter()
        .map(|p| (default_agent_role(&p), p))
        .map(|(l, p)| (p, l))
        .collect();
    let read = |e: rusqlite::Error| OpsError::Engine(format!("read App connections: {e}"));
    let mut st = conn
        .prepare("SELECT DISTINCT group_role, inherit_from FROM app_db_connections WHERE database_name = ?1 AND kind = 'box' ORDER BY 1, 2")
        .map_err(read)?;
    let rows = st
        .query_map([&row.name], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(read)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(read)?;
    let apps = rows
        .into_iter()
        .map(|(group, from)| {
            let from = if pg_name(&from) == agent_of(&row.name) {
                Some(agent_of(&row.name))
            } else {
                let role = |p: &str| group_role(&row.name, p);
                shared.iter().find(|(p, l)| *l == from || role(p) == from).map(|(p, _)| role(p))
            };
            App { group, from, also: Vec::new() }
        })
        .collect();
    Ok(Wanted {
        shared,
        apps,
        own: own_roles(row),
    })
}

/// The roles of the recorded grants, made when missing.
pub(super) fn creates(db: &str, w: &Wanted) -> Vec<String> {
    w.shared.iter().map(|(project, _)| create_sql(&group_role(db, project))).collect()
}

/// Every role the records give a place on `db`: each workspace it is shared
/// with, its grant's role, and the Apps that use one of those or the
/// database's own login.
pub(super) fn recorded_roles(db: &str, w: &Wanted) -> Vec<String> {
    let shared = w.shared.iter().flat_map(|(p, login)| [pg_name(login), group_role(db, p)]);
    let apps = w.apps.iter().filter(|a| a.from.is_some()).map(|a| pg_name(&a.group));
    shared.chain(apps).collect()
}

/// Each workspace's login uses its grant's role, and the migrator may act
/// as it. A role of that name that is something else is an error.
pub(super) fn join_sql(db: &str, w: &Wanted) -> String {
    let mig = migrator_of(db);
    let mut body = String::new();
    for (project, login) in &w.shared {
        let g = group_role(db, project);
        let mut known = vec![pg_quote_literal(login), pg_quote_literal(&mig)];
        known.extend(w.apps.iter().map(|a| pg_quote_literal(&a.group)));
        body.push_str(&format!(
            "IF EXISTS (SELECT 1 FROM pg_catalog.pg_roles r WHERE r.rolname = {gl} AND (r.rolcanlogin OR r.rolsuper OR r.rolcreatedb OR r.rolcreaterole \
             OR r.rolreplication OR r.rolbypassrls OR EXISTS (SELECT 1 FROM pg_catalog.pg_auth_members x WHERE x.member = r.oid) \
             OR EXISTS (SELECT 1 FROM pg_catalog.pg_auth_members x JOIN pg_catalog.pg_roles o ON o.oid = x.member WHERE x.roleid = r.oid \
             AND o.rolname <> ALL (ARRAY[{known}]::pg_catalog.text[]) AND (o.rolcanlogin OR o.rolname NOT LIKE E'%\\\\_app\\\\_%')))) THEN\n\
             RAISE EXCEPTION 'role % is not this database''s grant role', {gl};\n\
             END IF;\n\
             GRANT {g} TO {l} WITH INHERIT TRUE, SET FALSE;\n\
             GRANT {g} TO {m} WITH INHERIT FALSE, SET TRUE;\n",
            gl = pg_quote_literal(&g),
            g = pg_quote_ident(&g),
            l = pg_quote_ident(login),
            m = pg_quote_ident(&mig),
            known = known.join(", "),
        ));
    }
    in_do(&body)
}

/// What nobody is a member of, then what the records say: the
/// migrator of no login but the database's own, an App's group of what it
/// uses, the bind role and what else is recorded for it. `k2` (SQL: is the
/// membership `x`'s member a role K2 makes?): and none of those is a member
/// of the database's own roles.
pub(super) fn leave_sql(db: &str, w: &Wanted, k2: Option<&str>) -> String {
    let (mig, agent) = (migrator_of(db), agent_of(db));
    let mut own = w.own.literals();
    let mut body = leave(&mig, &format!("r.rolcanlogin AND r.rolname <> ALL (ARRAY[{}]::pg_catalog.text[])", own.join(", ")));
    for a in &w.apps {
        let also: Vec<String> = a.also.iter().map(|r| pg_quote_literal(r)).collect();
        body.push_str(&leave(&a.group, &format!("r.rolname <> ALL (ARRAY[{}]::pg_catalog.text[])", also.join(", "))));
        let Some(from) = &a.from else { continue };
        body.push_str(&format!(
            "IF EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = {gl}) AND EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = {fl}) THEN\n\
             GRANT {f} TO {g} WITH INHERIT TRUE, SET FALSE;\nEND IF;\n",
            gl = pg_quote_literal(&a.group),
            fl = pg_quote_literal(from),
            f = pg_quote_ident(from),
            g = pg_quote_ident(&a.group),
        ));
        if let Some(b) = w.own.bind().filter(|_| *from == agent) {
            body.push_str(&app_bind_sql(&a.group, b));
        }
    }
    if let Some(k2) = k2 {
        own.push(pg_quote_literal(&mig));
        let may: Vec<String> = own.iter().cloned().chain(w.apps.iter().map(|a| pg_quote_literal(&a.group))).collect();
        body.push_str(&format!(
            "FOR m IN SELECT pg_catalog.pg_get_userbyid(x.roleid) AS grp, pg_catalog.pg_get_userbyid(x.member) AS mem, pg_catalog.pg_get_userbyid(x.grantor) AS gby FROM pg_catalog.pg_auth_members x \
             WHERE pg_catalog.pg_get_userbyid(x.roleid) = ANY (ARRAY[{own}]::pg_catalog.text[]) AND pg_catalog.pg_get_userbyid(x.member) <> ALL (ARRAY[{may}]::pg_catalog.text[]) AND {k2} LOOP\n\
             EXECUTE pg_catalog.format('REVOKE %I FROM %I GRANTED BY %I CASCADE', m.grp, m.mem, m.gby);\n\
             END LOOP;\n",
            own = own.join(", "),
            may = may.join(", "),
        ));
    }
    in_do(&body)
}

fn in_do(body: &str) -> String {
    if body.is_empty() {
        return String::new();
    }
    format!("DO $k2grp$\nDECLARE\n  m record;\nBEGIN\n{body}END\n$k2grp$;\n")
}

/// The superuser SQL behind [`settle_roles`].
fn roles_sql(db: &str, w: &Wanted) -> String {
    format!("{}{}{}", creates(db, w).concat(), join_sql(db, w), leave_sql(db, w, None))
}

/// `SELECT` of what makes `role` too powerful for a bind role, a line each
/// after `power: `, its own or through any membership: Postgres's own
/// powers, and a login or a grant (those reach another database). Nothing:
/// it is fine.
pub(super) fn power_sql(role: &str) -> String {
    format!(
        "WITH RECURSIVE up(oid) AS (SELECT oid FROM pg_catalog.pg_roles WHERE rolname = {} \
         UNION SELECT via.roleid FROM pg_catalog.pg_auth_members via JOIN up ON via.member = up.oid) \
         SELECT 'power: ' || r.rolname || ': ' || w.what FROM pg_catalog.pg_roles r JOIN up ON up.oid = r.oid CROSS JOIN LATERAL (VALUES \
         (r.rolname LIKE E'pg\\\\_%', 'a role of Postgres''s own'), (r.rolsuper, 'SUPERUSER'), (r.rolcreaterole, 'CREATEROLE'), \
         (r.rolreplication, 'REPLICATION'), (r.rolbypassrls, 'BYPASSRLS'), (r.rolcreatedb, 'CREATEDB'), \
         (r.rolcanlogin, 'a login'), (r.rolname ~ '__ws_[0-9a-f]{{10}}$', 'another database''s grant')) AS w(has, what) WHERE w.has ORDER BY 1",
        pg_quote_literal(role)
    )
}

/// The bind role of a database's own login, granted again: not when the
/// role is one [`power_sql`] names (it keeps what it has).
pub(super) fn keep_bind_sql(bind: &str, agent: &str) -> String {
    format!(
        "DO $k2grp$ BEGIN IF NOT EXISTS ({}) THEN GRANT {} TO {}; END IF; END $k2grp$;",
        power_sql(bind),
        pg_quote_ident(bind),
        pg_quote_ident(agent)
    )
}

/// An App on a database with a bind role may `SET ROLE` to it, as its
/// workspace's own sessions do. Inside a `DO` block.
fn app_bind_sql(app_group: &str, bind: &str) -> String {
    format!(
        "IF EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = {gl}) AND EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = {bl} AND NOT rolcanlogin) AND NOT EXISTS ({power}) THEN\n\
         GRANT {b} TO {g} WITH INHERIT FALSE, SET TRUE;\nEND IF;\n",
        gl = pg_quote_literal(app_group),
        bl = pg_quote_literal(bind),
        power = power_sql(bind),
        b = pg_quote_ident(bind),
        g = pg_quote_ident(app_group),
    )
}

/// The bind role, when `row`'s database has one, for an App just connected
/// (`app_group`) with the database's own login's rights.
pub(super) fn bind_app(ops: &dyn SystemOps, row: &DbRow, app_group: &str) -> Result<(), OpsError> {
    let Some(b) = row
        .bind_role
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty() && bind_name_ok(b).is_ok())
    else {
        return Ok(());
    };
    let sql = format!(
        "DO $k2grp$ BEGIN\n{}END $k2grp$;\n",
        app_bind_sql(app_group, b)
    );
    su_psql(
        ops,
        &cluster_of(&row.name)?,
        "postgres",
        &STOP,
        Some(sql.as_bytes()),
    )?;
    Ok(())
}

/// Make the grants' roles and every membership on `row`'s database what
/// the server records (`joining`: a workspace about to be recorded). Runs
/// as the superuser; a second run changes nothing.
pub(crate) fn settle_roles(
    ops: &dyn SystemOps,
    row: &DbRow,
    joining: Option<&str>,
) -> Result<(), OpsError> {
    settle_wanted(ops, row, &wanted(row, joining)?)
}

fn settle_wanted(ops: &dyn SystemOps, row: &DbRow, w: &Wanted) -> Result<(), OpsError> {
    for (project, _) in &w.shared {
        refuse_dangerous_role_sql_compat(&create_sql(&group_role(&row.name, project)))?;
    }
    let sql = roles_sql(&row.name, w);
    su_psql(
        ops,
        &cluster_of(&row.name)?,
        "postgres",
        &STOP,
        Some(sql.as_bytes()),
    )?;
    record_apps(row, w)
}

/// An App on record with the login of a workspace it is shared with goes on
/// record with its grant's role.
fn record_apps(row: &DbRow, w: &Wanted) -> Result<(), OpsError> {
    let h = k2_core::db::shared();
    let conn = h.lock();
    for (project, login) in &w.shared {
        conn.execute(
            "UPDATE app_db_connections SET inherit_from = ?1 WHERE database_name = ?2 AND inherit_from = ?3",
            rusqlite::params![group_role(&row.name, project), row.name, login],
        )
        .map_err(|e| OpsError::Engine(format!("record App connections: {e}")))?;
    }
    Ok(())
}

/// As the migrator, before the privilege sync of one grant: what its
/// workspace's login holds directly (an App's own migration may grant it
/// there) goes to the grant's role instead. `write`
/// and `limited`: the grant. A limited grant carries nothing: the sync
/// gives it its tables. A policy for the login is for the role too, so it
/// still applies on the App-session lane.
///
/// It only gives. What the logins held goes after every grant has its own
/// ([`let_go_sql`]).
pub(super) fn carry_sql(
    login: &str,
    group: &str,
    write: bool,
    limited: bool,
) -> String {
    format!(
        "DO $k2carry$\n\
         DECLARE\n\
           l pg_catalog.oid := (SELECT oid FROM pg_catalog.pg_roles WHERE rolname = {ll});\n\
           g pg_catalog.oid := (SELECT oid FROM pg_catalog.pg_roles WHERE rolname = {gl});\n\
           r record;\n\
           what text;\n\
         BEGIN\n\
           IF l IS NULL OR g IS NULL THEN RETURN; END IF;\n\
           FOR r IN\n\
             SELECT n.nspname AS sch, c.relname AS rel, c.relkind AS kind, x.priv, x.col,\n\
               {keep} AND NOT (n.nspname = 'public' AND c.relname LIKE E'\\\\_k2\\\\_%') AND ({write} OR NOT EXISTS (\n\
                 SELECT 1 FROM pg_catalog.pg_default_acl d CROSS JOIN LATERAL pg_catalog.aclexplode(d.defaclacl) a\n\
                 WHERE d.defaclnamespace = n.oid AND d.defaclobjtype = 'r' AND a.grantee = l AND a.privilege_type = 'INSERT')) AS keep\n\
             FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace\n\
             CROSS JOIN LATERAL (\n\
               SELECT a.privilege_type AS priv, NULL::text AS col FROM pg_catalog.aclexplode(c.relacl) a WHERE a.grantee = l\n\
               UNION ALL SELECT a.privilege_type, t.attname::text FROM pg_catalog.pg_attribute t CROSS JOIN LATERAL pg_catalog.aclexplode(t.attacl) a\n\
                 WHERE t.attrelid = c.oid AND NOT t.attisdropped AND a.grantee = l) x\n\
             WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f', 'S') AND pg_catalog.pg_get_userbyid(c.relowner) = current_user AND {ours}\n\
           LOOP\n\
             what := CASE WHEN r.kind = 'S' THEN 'SEQUENCE' ELSE 'TABLE' END;\n\
             IF r.keep AND r.col IS NULL THEN\n\
               EXECUTE pg_catalog.format('GRANT %s ON %s %I.%I TO %I', r.priv, what, r.sch, r.rel, {gl});\n\
             ELSIF r.keep THEN\n\
               EXECUTE pg_catalog.format('GRANT %s (%I) ON TABLE %I.%I TO %I', r.priv, r.col, r.sch, r.rel, {gl});\n\
             END IF;\n\
           END LOOP;\n\
           FOR r IN\n\
             SELECT n.nspname AS sch, a.privilege_type AS priv FROM pg_catalog.pg_namespace n CROSS JOIN LATERAL pg_catalog.aclexplode(n.nspacl) a\n\
             WHERE a.grantee = l AND (pg_catalog.pg_get_userbyid(n.nspowner) = current_user OR n.nspname = 'public')\n\
           LOOP\n\
             IF {keep} AND r.priv <> 'USAGE' THEN\n\
               EXECUTE pg_catalog.format('GRANT %s ON SCHEMA %I TO %I', r.priv, r.sch, {gl});\n\
             END IF;\n\
           END LOOP;\n\
           FOR r IN\n\
             SELECT p.oid::pg_catalog.regprocedure::text AS sig FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace CROSS JOIN LATERAL pg_catalog.aclexplode(p.proacl) a\n\
             WHERE a.grantee = l AND pg_catalog.pg_get_userbyid(p.proowner) = current_user AND {ours}\n\
           LOOP\n\
             IF {keep} THEN EXECUTE pg_catalog.format('GRANT EXECUTE ON ROUTINE %s TO %I', r.sig, {gl}); END IF;\n\
           END LOOP;\n\
           FOR r IN\n\
             SELECT p.polname AS pol, n.nspname AS sch, c.relname AS rel,\n\
               (SELECT pg_catalog.string_agg(pg_catalog.quote_ident(pg_catalog.pg_get_userbyid(o)), ', ') FROM pg_catalog.unnest(p.polroles) o) AS who\n\
             FROM pg_catalog.pg_policy p JOIN pg_catalog.pg_class c ON c.oid = p.polrelid JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace\n\
             WHERE l = ANY (p.polroles) AND NOT g = ANY (p.polroles) AND NOT (0::pg_catalog.oid = ANY (p.polroles)) AND pg_catalog.pg_get_userbyid(c.relowner) = current_user\n\
           LOOP\n\
             EXECUTE pg_catalog.format('ALTER POLICY %I ON %I.%I TO %s, %I', r.pol, r.sch, r.rel, r.who, {gl});\n\
           END LOOP;\n\
         END\n\
         $k2carry$;\n",
        ll = pg_quote_literal(login),
        gl = pg_quote_literal(group),
        keep = !limited,
        ours = format!("NOT {}", super::settle::k2_schema_sql()),
    )
}

/// As the migrator, before [`let_go_sql`]: whoever has a right from `login`
/// gets the same one from the owner, so it doesn't go with the login's. A
/// role made by hand keeps what it had.
pub(super) fn hand_on_sql(login: &str) -> String {
    format!(
        "DO $k2carry$\n\
         DECLARE\n\
           l pg_catalog.oid := (SELECT oid FROM pg_catalog.pg_roles WHERE rolname = {ll});\n\
           r record;\n\
         BEGIN\n\
           FOR r IN\n\
             SELECT DISTINCT pg_catalog.format('GRANT %s%s ON %s TO %s%s', x.priv, CASE WHEN x.col IS NULL THEN '' ELSE pg_catalog.format(' (%I)', x.col) END, x.obj,\n\
               CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_catalog.quote_ident(pg_catalog.pg_get_userbyid(x.grantee)) END, CASE WHEN x.may THEN ' WITH GRANT OPTION' ELSE '' END) AS give\n\
             FROM (\n\
               SELECT pg_catalog.format('%s %I.%I', CASE WHEN c.relkind = 'S' THEN 'SEQUENCE' ELSE 'TABLE' END, n.nspname, c.relname) AS obj, NULL::text AS col, a.privilege_type AS priv, a.grantee, a.is_grantable AS may\n\
               FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace CROSS JOIN LATERAL pg_catalog.aclexplode(c.relacl) a\n\
               WHERE a.grantor = l AND pg_catalog.pg_get_userbyid(c.relowner) = current_user AND {ours}\n\
               UNION ALL SELECT pg_catalog.format('TABLE %I.%I', n.nspname, c.relname), t.attname::text, a.privilege_type, a.grantee, a.is_grantable\n\
               FROM pg_catalog.pg_attribute t JOIN pg_catalog.pg_class c ON c.oid = t.attrelid JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace CROSS JOIN LATERAL pg_catalog.aclexplode(t.attacl) a\n\
               WHERE a.grantor = l AND NOT t.attisdropped AND pg_catalog.pg_get_userbyid(c.relowner) = current_user AND {ours}\n\
               UNION ALL SELECT pg_catalog.format('SCHEMA %I', n.nspname), NULL, a.privilege_type, a.grantee, a.is_grantable\n\
               FROM pg_catalog.pg_namespace n CROSS JOIN LATERAL pg_catalog.aclexplode(n.nspacl) a\n\
               WHERE a.grantor = l AND (pg_catalog.pg_get_userbyid(n.nspowner) = current_user OR n.nspname = 'public') AND {ours}\n\
               UNION ALL SELECT pg_catalog.concat('ROUTINE ', p.oid::pg_catalog.regprocedure), NULL, a.privilege_type, a.grantee, a.is_grantable\n\
               FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace CROSS JOIN LATERAL pg_catalog.aclexplode(p.proacl) a\n\
               WHERE a.grantor = l AND pg_catalog.pg_get_userbyid(p.proowner) = current_user AND {ours}) x\n\
           LOOP\n\
             EXECUTE r.give;\n\
           END LOOP;\n\
         END\n\
         $k2carry$;\n",
        ll = pg_quote_literal(login),
        ours = format!("NOT {}", super::settle::k2_schema_sql()),
    )
}

/// As the migrator, after [`carry_sql`] for every grant: what `login` still
/// holds itself on the migrator's own goes. Without `cascade` a right it
/// passed on is an error of Postgres's.
pub(super) fn let_go_sql(login: &str, cascade: bool) -> String {
    format!(
        "DO $k2carry$\n\
         DECLARE\n\
           l pg_catalog.oid := (SELECT oid FROM pg_catalog.pg_roles WHERE rolname = {ll});\n\
           r record;\n\
         BEGIN\n\
           IF l IS NULL THEN RETURN; END IF;\n\
           FOR r IN\n\
             SELECT pg_catalog.format('%s %I.%I', CASE WHEN c.relkind = 'S' THEN 'SEQUENCE' ELSE 'TABLE' END, n.nspname, c.relname) AS what\n\
             FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace\n\
             WHERE pg_catalog.pg_get_userbyid(c.relowner) = current_user AND {ours} AND (EXISTS (SELECT 1 FROM pg_catalog.aclexplode(c.relacl) a WHERE a.grantee = l)\n\
               OR EXISTS (SELECT 1 FROM pg_catalog.pg_attribute t CROSS JOIN LATERAL pg_catalog.aclexplode(t.attacl) a WHERE t.attrelid = c.oid AND a.grantee = l))\n\
             UNION ALL SELECT pg_catalog.format('SCHEMA %I', n.nspname) FROM pg_catalog.pg_namespace n\n\
             WHERE (pg_catalog.pg_get_userbyid(n.nspowner) = current_user OR n.nspname = 'public') AND EXISTS (SELECT 1 FROM pg_catalog.aclexplode(n.nspacl) a WHERE a.grantee = l)\n\
             UNION ALL SELECT pg_catalog.concat('ROUTINE ', p.oid::pg_catalog.regprocedure) FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace\n\
             WHERE pg_catalog.pg_get_userbyid(p.proowner) = current_user AND {ours} AND EXISTS (SELECT 1 FROM pg_catalog.aclexplode(p.proacl) a WHERE a.grantee = l)\n\
           LOOP\n\
             EXECUTE pg_catalog.format('REVOKE ALL ON %s FROM %I{end}', r.what, {ll});\n\
           END LOOP;\n\
           FOR r IN\n\
             SELECT DISTINCT n.nspname AS sch, d.defaclobjtype AS kind FROM pg_catalog.pg_default_acl d\n\
             LEFT JOIN pg_catalog.pg_namespace n ON n.oid = d.defaclnamespace CROSS JOIN LATERAL pg_catalog.aclexplode(d.defaclacl) a\n\
             WHERE pg_catalog.pg_get_userbyid(d.defaclrole) = current_user AND a.grantee = l AND d.defaclobjtype IN ('r', 'S')\n\
           LOOP\n\
             EXECUTE pg_catalog.format('ALTER DEFAULT PRIVILEGES %s REVOKE ALL ON %s FROM %I', CASE WHEN r.sch IS NULL THEN '' ELSE pg_catalog.format('IN SCHEMA %I', r.sch) END,\n\
               CASE WHEN r.kind = 'S' THEN 'SEQUENCES' ELSE 'TABLES' END, {ll});\n\
           END LOOP;\n\
         END\n\
         $k2carry$;\n",
        end = if cascade { " CASCADE" } else { "" },
        ll = pg_quote_literal(login),
        ours = format!("NOT {}", super::settle::k2_schema_sql()),
    )
}

/// Every right `roles` have on `row`'s database, taken away, with the
/// sessions they hold there. `login` (empty: none): a workspace's login stops
/// being used by this database's migrator and Apps (it keeps its own
/// databases). `group`: its grant's role, which goes altogether, unless a
/// policy is for that role alone (then it stays, with no member and no
/// right). A right one of them passed on stops it, and the error says who
/// has it; nothing is taken then.
fn shut_out(ops: &dyn SystemOps, cl: &Cluster, row: &DbRow, login: &str, group: &str) -> Result<(), OpsError> {
    let db = &row.name;
    // Dropped behind the server's back: only the grant's role is left, and
    // the grant must not stay on record for that.
    if super::pg_database_gone(ops, cl, db)? {
        let sql = format!("DO $k2grp$ BEGIN DROP ROLE IF EXISTS {}; EXCEPTION WHEN dependent_objects_still_exist THEN NULL; END $k2grp$;", pg_quote_ident(group));
        su_psql(ops, cl, "postgres", &STOP, Some(sql.as_bytes()))?;
        return Ok(());
    }
    let mut out = vec![pg_quote_literal(&migrator_of(db))];
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        let read = |e: rusqlite::Error| OpsError::Engine(format!("read App connections: {e}"));
        let mut st = conn.prepare("SELECT DISTINCT group_role FROM app_db_connections WHERE database_name = ?1").map_err(read)?;
        let groups = st.query_map([db], |r| r.get::<_, String>(0)).map_err(read)?.collect::<rusqlite::Result<Vec<_>>>().map_err(read)?;
        out.extend(groups.iter().map(|g| pg_quote_literal(g)));
    }
    let roles = [login.to_string(), group.to_string()];
    let strip = super::settle::strip_sql(db, &own_roles(row), &Strip::Out(roles.to_vec()), PassedOn::Refused)?;
    let (ll, gl, g) = (pg_quote_literal(login), pg_quote_literal(group), pg_quote_ident(group));
    let sql = format!(
        "BEGIN;\nSET LOCAL lock_timeout = '10s';\n{strip}DO $k2grp$ DECLARE m record; BEGIN\n\
         FOR m IN SELECT pg_catalog.pg_get_userbyid(x.roleid) AS grp, pg_catalog.pg_get_userbyid(x.member) AS mem, pg_catalog.pg_get_userbyid(x.grantor) AS gby FROM pg_catalog.pg_auth_members x \
         WHERE pg_catalog.pg_get_userbyid(x.roleid) = {gl} OR (pg_catalog.pg_get_userbyid(x.roleid) = {ll} AND pg_catalog.pg_get_userbyid(x.member) = ANY (ARRAY[{out}]::pg_catalog.text[])) LOOP\n\
         EXECUTE pg_catalog.format('REVOKE %I FROM %I GRANTED BY %I CASCADE', m.grp, m.mem, m.gby);\n\
         END LOOP;\n\
         FOR m IN SELECT p.polname AS pol, n.nspname AS sch, c.relname AS rel, \
         (SELECT pg_catalog.string_agg(pg_catalog.quote_ident(pg_catalog.pg_get_userbyid(o)), ', ') FROM pg_catalog.unnest(p.polroles) o WHERE pg_catalog.pg_get_userbyid(o) <> {gl}) AS who \
         FROM pg_catalog.pg_policy p JOIN pg_catalog.pg_class c ON c.oid = p.polrelid JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
         WHERE (SELECT r.oid FROM pg_catalog.pg_roles r WHERE r.rolname = {gl}) = ANY (p.polroles) AND pg_catalog.cardinality(p.polroles) > 1 LOOP\n\
         EXECUTE pg_catalog.format('ALTER POLICY %I ON %I.%I TO %s', m.pol, m.sch, m.rel, m.who);\n\
         END LOOP;\n\
         BEGIN DROP ROLE IF EXISTS {g}; EXCEPTION WHEN dependent_objects_still_exist THEN NULL; END;\n\
         END $k2grp$;\nCOMMIT;\n\
         SELECT pg_catalog.count(pg_catalog.pg_terminate_backend(pid)) FROM pg_catalog.pg_stat_activity WHERE datname = {dl} AND usename = {ll} \
         AND NOT pg_catalog.has_database_privilege(usesysid, datid, 'CONNECT');",
        out = out.join(", "),
        dl = pg_quote_literal(db),
    );
    su_psql(ops, cl, db, &STOP, Some(sql.as_bytes())).map_err(|e| super::owner_tables::passed_on(ops, cl, db, &roles, e))?;
    Ok(())
}

/// A workspace's access to a database, taken away: its login's and its
/// grant's role's, and that of its Apps there.
pub(super) fn take_back(ops: &dyn SystemOps, row: &DbRow, project_id: &str) -> Result<(), OpsError> {
    shut_out(ops, &cluster_of(&row.name)?, row, &login_of(&row.name, project_id), &group_role(&row.name, project_id))
}

/// After `db drop`: `DROP ROLE` of the grants' roles named like `db`'s that
/// nothing in any database depends on, but those on record for another
/// database (a long name's first 48 characters may be another's too).
pub(super) fn drop_left_over_sql(db: &str) -> Result<String, OpsError> {
    let keep: Vec<String> = {
        let h = k2_core::db::shared();
        let conn = h.lock();
        conn.prepare("SELECT d.name, g.project_id FROM sql_grants g JOIN sql_databases d ON d.id = g.database_id")
            .and_then(|mut s| s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>())
            .map_err(|e| OpsError::Engine(format!("read grants: {e}")))?
            .into_iter()
            .map(|(d, p)| pg_quote_literal(&group_role(&d, &p)))
            .collect()
    };
    Ok(format!(
        "DO $k2grp$ DECLARE m record; BEGIN\n\
         FOR m IN SELECT r.rolname AS g FROM pg_catalog.pg_roles r WHERE r.rolname LIKE {like} AND r.rolname ~ '__ws_[0-9a-f]{{10}}$' AND NOT r.rolcanlogin \
         AND r.rolname <> ALL (ARRAY[{keep}]::pg_catalog.text[]) AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_shdepend s WHERE s.refclassid = 'pg_catalog.pg_authid'::pg_catalog.regclass AND s.refobjid = r.oid) LOOP\n\
         EXECUTE pg_catalog.format('DROP ROLE %I', m.g);\n\
         END LOOP; END $k2grp$;\n",
        like = pg_quote_literal(&pattern(db)),
        keep = keep.join(", "),
    ))
}

// ── the bind role ───────────────────────────────────────────────────────

/// May a database's bind role have this name? Never one Postgres or K2
/// makes roles by.
pub(super) fn bind_name_ok(role: &str) -> Result<(), OpsError> {
    let r = role.to_ascii_lowercase();
    let taken = r.starts_with("pg_")
        || r.starts_with("k2_")
        || r.starts_with("ws_")
        || r.contains(TAG)
        || r.contains("_app_")
        || ["_agent", "_migrator", "_authenticator"]
            .iter()
            .any(|s| r.ends_with(s))
        || ["anon", "authenticated", "service_role", "postgres"].contains(&r.as_str());
    if taken {
        return Err(OpsError::Usage(format!(
            "bind role {role} has a name {PRODUCT_NAME} or Postgres keeps for its own roles: pick another"
        )));
    }
    Ok(())
}

/// Give the database's login (and the Apps connected as it) the bind role
/// `new`, and take `old` away. A role that exists already is taken only
/// when it is this database's bind role now, and then only one without
/// Postgres's own powers ([`power_sql`]).
pub(super) fn rebind(ops: &dyn SystemOps, row: &DbRow, new: Option<&str>) -> Result<(), OpsError> {
    let cl = cluster_of(&row.name)?;
    let agent = format!("{}_agent", row.name);
    let old = row
        .bind_role
        .as_deref()
        .map(str::trim)
        .filter(|o| !o.is_empty() && *o != agent);
    let new = new.filter(|n| *n != agent);
    if let Some(n) = new {
        bind_name_ok(n)?;
        if Some(n) != old {
            if super::pg_role_exists(ops, &cl, n)? {
                return Err(OpsError::Refused(
                    "bind_role_taken",
                    format!("a role named {n} exists on this server already: {CLI_NAME} db bind makes the role itself, so pick a new name; nothing changed"),
                ));
            }
        } else {
            let sql = format!("{};", power_sql(n));
            let power = su_psql(
                ops,
                &cl,
                "postgres",
                &["-v", "ON_ERROR_STOP=1", "-tA"],
                Some(sql.as_bytes()),
            )?;
            let power: Vec<&str> = power
                .lines()
                .filter_map(|l| l.trim().strip_prefix("power: "))
                .collect();
            if !power.is_empty() {
                return Err(OpsError::Refused(
                    "bind_role_power",
                    format!(
                        "{n} can do more than a database's bind role may ({}), so it isn't bound again. It is still bound as it was: \
                         {CLI_NAME} db bind --db {} --role <new name> takes its place; nothing changed",
                        power.join("; "),
                        row.name
                    ),
                ));
            }
        }
    }
    let apps: Vec<String> = wanted(row, None)?
        .apps
        .into_iter()
        .filter(|a| a.from.as_deref() == Some(agent.as_str()))
        .map(|a| a.group)
        .collect();
    let holders = || std::iter::once(agent.as_str()).chain(apps.iter().map(String::as_str));
    let mut sql = String::new();
    if let Some(n) = new.filter(|n| Some(*n) != old) {
        sql.push_str(&super::create_nologin_role_sql(n));
        refuse_dangerous_role_sql_compat(&sql)?;
        sql.push('\n');
    }
    let mut body = String::new();
    if let Some(o) = old.filter(|o| Some(*o) != new) {
        for h in holders() {
            body.push_str(&format!(
                "FOR m IN SELECT pg_catalog.pg_get_userbyid(x.grantor) AS gby FROM pg_catalog.pg_auth_members x WHERE pg_catalog.pg_get_userbyid(x.roleid) = {ol} \
                 AND pg_catalog.pg_get_userbyid(x.member) = {hl} LOOP EXECUTE pg_catalog.format('REVOKE %I FROM %I GRANTED BY %I', {ol}, {hl}, m.gby); END LOOP;\n",
                ol = pg_quote_literal(o),
                hl = pg_quote_literal(h),
            ));
        }
    }
    if let Some(n) = new {
        body.push_str(&format!(
            "GRANT {} TO {} WITH INHERIT FALSE, SET TRUE;\n",
            pg_quote_ident(n),
            pg_quote_ident(&agent)
        ));
        for a in &apps {
            body.push_str(&app_bind_sql(a, n));
        }
    }
    if body.is_empty() {
        return Ok(());
    }
    sql.push_str(&format!(
        "DO $k2grp$\nDECLARE\n  m record;\nBEGIN\n{body}END\n$k2grp$;\n"
    ));
    su_psql(ops, &cl, "postgres", &STOP, Some(sql.as_bytes()))?;
    Ok(())
}

// ── at each start ───────────────────────────────────────────────────────

/// More wrong passwords than this on one cluster at once: the vault and
/// the server went apart (one of them restored, say), and setting them all
/// would lock out whatever uses them.
const MANY: usize = 3;

/// At each start: databases that still wait for their records
/// ([`super::settle::retry`]), then [`pass`] on every other one.
pub fn boot(ops: &dyn SystemOps, secrets: &dyn SecretStore) -> Vec<String> {
    let mut lines = super::settle::retry(ops);
    lines.extend(pass(ops, secrets, &mut Default::default()));
    lines
}

/// Every active database not in `done` (by id): its logins' passwords as
/// the vault has them, then its grants as this version keeps them. One that
/// is moving, busy or refuses now stays out of `done`, as it was, for the
/// next pass. One line per database something was said about, by a short
/// hash.
pub fn pass(ops: &dyn SystemOps, secrets: &dyn SecretStore, done: &mut std::collections::BTreeSet<String>) -> Vec<String> {
    let names: Vec<(String, String)> = {
        let h = k2_core::db::shared();
        let conn = h.lock();
        conn.prepare("SELECT id, name FROM sql_databases WHERE status = 'active' ORDER BY created_at")
            .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>())
            .unwrap_or_else(|e| {
                eprintln!("[db] read the databases: {e}");
                Vec::new()
            })
    };
    let rows: Vec<DbRow> = names
        .into_iter()
        .filter(|(id, name)| !done.contains(id) && !crate::pgmove::maint::moving(name) && !crate::pgmove::dual_k2::running(name))
        .filter_map(|(_, name)| active_row_by_name(&name).ok())
        .collect();
    if rows.is_empty() {
        return Vec::new();
    }
    let mut lines = check_passwords(ops, secrets, &rows);
    let mut odd_binds = Vec::new();
    for row in &rows {
        let id = crate::stale_sweep::role_hash(&row.name);
        if !matches!(super::settle::waits(&row.id), Ok(None)) {
            continue;
        }
        let Ok(_busy) = crate::switch::DbBusy::take(&row.name) else { continue };
        match boot_one(ops, row) {
            Ok(said) => {
                done.insert(row.id.clone());
                lines.extend(said.into_iter().map(|s| format!("{id}: {s}")));
            }
            Err(e) => lines.push(format!(
                "{id}: its grants are as they were; they are set at the next try ({})",
                words(&e, &row.name)
            )),
        }
        if row.bind_role.as_deref().map(str::trim).is_some_and(|b| !b.is_empty() && b != agent_of(&row.name) && bind_name_ok(b).is_err()) {
            odd_binds.push(row.name.clone());
        }
    }
    if !odd_binds.is_empty() && said_once("bind-roles-told-v1.json", &odd_binds) {
        crate::host::get().file_owner_notice(
            "Database bind roles to look at",
            &format!(
                "These databases have a bind role with a name {PRODUCT_NAME} or Postgres keeps for its own roles: {}. They still work as they are. \
                 To pick a role of the database's own: {CLI_NAME} db bind --db <database> --role <new name>.",
                odd_binds.join(", ")
            ),
        );
    }
    lines
}

/// Is there an active database [`pass`] hasn't done?
pub fn left(done: &std::collections::BTreeSet<String>) -> bool {
    let h = k2_core::db::shared();
    let conn = h.lock();
    conn.prepare("SELECT id FROM sql_databases WHERE status = 'active'")
        .and_then(|mut s| s.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>())
        .map_or(true, |ids| ids.iter().any(|i| !done.contains(i)))
}

/// Is this list new since the last time it was told? Kept in
/// `~/.k2/db/<file>`, so a start doesn't repeat it.
pub(super) fn said_once(file: &str, names: &[String]) -> bool {
    let p = k2_core::paths::k2_home().join("db").join(file);
    let body = serde_json::json!(names).to_string();
    if std::fs::read_to_string(&p).is_ok_and(|had| had == body) {
        return false;
    }
    let kept = p
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&p, &body));
    if let Err(e) = kept {
        eprintln!("[db] {}: {e}", p.display());
    }
    true
}

/// An error's first line without the database's name.
fn words(e: &OpsError, name: &str) -> String {
    e.hint()
        .lines()
        .next()
        .unwrap_or("")
        .replace(name, "…")
        .chars()
        .take(200)
        .collect()
}

/// One transaction: each grant's role is made and filled before anything
/// leaves the workspace's login, so an App has its tables at every moment,
/// and a database that says no (a busy table, after 2 s) stays as it was.
/// Nothing a recorded workspace has goes: it moves to the grant's role. What
/// a grant that was taken back left behind goes, and what a migration gave a
/// workspace that never had one stays ([`super::ungranted`]).
fn boot_one(ops: &dyn SystemOps, row: &DbRow) -> Result<Vec<String>, OpsError> {
    let (w, cl) = (wanted(row, None)?, cluster_of(&row.name)?);
    let grants = {
        let h = k2_core::db::shared();
        let conn = h.lock();
        sync_grants_for(&conn, &row.id)?
    };
    let (left, kept): (Vec<_>, Vec<_>) = super::ungranted::held(ops, row, &cl, &w)?.into_iter().partition(|h| h.granted);
    let left: Vec<String> = left.into_iter().map(|h| h.role).collect();
    let spare: Vec<String> = kept.iter().map(|h| h.role.clone()).collect();
    let strip = if left.is_empty() { Strip::Nothing } else { Strip::Out(left.clone()) };
    let how = How { strip, passed_on: PassedOn::Stays, open: false, missing_ok: true, spare: &spare, lock_timeout: "2s" };
    super::settle::set(ops, row, &cl, &w, &grants, &how)?;
    record_apps(row, &w)?;
    let mut lines = Vec::new();
    if !left.is_empty() {
        lines.push(format!("rights of {} role(s) with no grant on record were taken away: a grant that was taken back had left them", left.len()));
        tell_taken(row, &left);
    }
    lines.extend(super::ungranted::tell_kept(row, &kept));
    if w.shared.is_empty() {
        return Ok(lines);
    }
    // A policy that compares `current_user` with a workspace's login can't
    // be rewritten here: say so.
    let logins: Vec<String> = w.shared.iter().map(|(_, l)| pg_quote_literal(l)).collect();
    let n = su_psql(
        ops,
        &cl,
        &row.name,
        &["-v", "ON_ERROR_STOP=1", "-tA"],
        Some(
            format!(
                "SELECT 'k2policies:' OPERATOR(pg_catalog.||) pg_catalog.count(*) FROM pg_catalog.pg_policies p WHERE EXISTS (SELECT 1 FROM pg_catalog.unnest(ARRAY[{}]::pg_catalog.text[]) l \
                 WHERE pg_catalog.strpos(pg_catalog.concat(p.qual, p.with_check), l) > 0);",
                logins.join(", ")
            )
            .as_bytes(),
        ),
    )?;
    if let Some(n) = n.lines().find_map(|l| l.trim().strip_prefix("k2policies:")).and_then(|n| n.parse::<u64>().ok()).filter(|n| *n > 0) {
        lines.push(format!("{n} row security policies compare with a workspace's login by name; on App sessions the role is the grant's"));
    }
    Ok(lines)
}

/// The workspaces behind these roles on `row`'s database, by name; else the
/// role's.
pub(super) fn names_of(row: &DbRow, roles: &[String]) -> Vec<String> {
    let h = k2_core::db::shared();
    let conn = h.lock();
    let all: Vec<(String, String)> = conn
        .prepare("SELECT id, name FROM projects")
        .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
        .unwrap_or_default();
    let of = |role: &String| {
        if role == "PUBLIC" {
            return "everyone (PUBLIC)".to_string();
        }
        let ws = all.iter().find(|(id, _)| default_agent_role(id) == *role || group_role(&row.name, id) == *role);
        ws.map_or_else(|| format!("role {role}"), |(_, name)| format!("workspace {name}"))
    };
    roles.iter().map(of).collect::<std::collections::BTreeSet<_>>().into_iter().collect()
}

/// The owner, and the agent whose database it is, hear whose rights went
/// and how to give them back.
fn tell_taken(row: &DbRow, taken: &[String]) {
    let words = format!(
        "{} had a grant on database {} that was taken back. Rights from it were still there, and {PRODUCT_NAME} took them away at this start. \
         If one should have access: {CLI_NAME} db grant <workspace> --db {} --level read|write.",
        names_of(row, taken).join(", "),
        row.name,
        row.name
    );
    crate::host::get().file_owner_notice("Rights without a grant were taken away", &words);
    crate::host::get().tell_workspace(&row.project_id, &words);
}

/// The logins K2 keeps a password for on `row`'s database.
fn logins(secrets: &dyn SecretStore, row: &DbRow) -> Result<Vec<(String, String)>, OpsError> {
    let mut v = vec![(agent_of(&row.name), owner_agent_password(secrets, row)?)];
    v.push((migrator_of(&row.name), migrator_creds(secrets, row)?.1));
    let h = k2_core::db::shared();
    let conn = h.lock();
    for g in grants_for(&conn, &row.id) {
        let role = default_agent_role(&g.project_id);
        if let Some((_, pw)) = vaulted_secret_for_role(&conn, secrets, &role)? {
            v.push((role, pw));
        }
    }
    Ok(v)
}

/// Each login's password in Postgres is the vault's: compared with the
/// verifier Postgres stores, never by an error's words (those are in the
/// server's language). A few that aren't are set back and the owner told;
/// more than [`MANY`] on one cluster are left, and the owner told that.
fn check_passwords(ops: &dyn SystemOps, secrets: &dyn SecretStore, rows: &[DbRow]) -> Vec<String> {
    let mut lines = Vec::new();
    let mut on: Vec<(Cluster, Vec<Login>)> = Vec::new();
    for row in rows {
        match cluster_of(&row.name).and_then(|cl| Ok((cl, logins(secrets, row)?))) {
            Ok((cl, v)) => {
                let i = on.iter().position(|(c, _)| c.port == cl.port).unwrap_or_else(|| {
                    on.push((cl, Vec::new()));
                    on.len() - 1
                });
                for (role, pw) in v {
                    if !on[i].1.iter().any(|(r, ..)| *r == role) {
                        on[i].1.push((role, pw, row.name.clone()));
                    }
                }
            }
            Err(e) => lines.push(format!("{}: its logins' passwords weren't checked ({})", crate::stale_sweep::role_hash(&row.name), words(&e, &row.name))),
        }
    }
    for (cl, logins) in on {
        match wrong_passwords(ops, &cl, logins) {
            Ok(wrong) if wrong.is_empty() => {}
            Ok(wrong) if wrong.len() > MANY => {
                let names: Vec<String> = wrong.iter().map(|(r, ..)| r.clone()).collect();
                lines.push(format!("{} login passwords on {} aren't the vault's: none was changed", wrong.len(), cl.label()));
                if said_once(&format!("passwords-told-{}-v1.json", cl.port), &names) {
                    crate::host::get().file_owner_notice(
                        "Many database passwords don't match the vault",
                        &format!(
                            "On {} the passwords of {} logins aren't the ones {PRODUCT_NAME} keeps: {}. That happens when the server or {PRODUCT_NAME}'s vault was restored from another moment, so {PRODUCT_NAME} changed none of them. \
                             Bring the other one to the same moment: a login whose password matches again works at once.",
                            cl.label(),
                            wrong.len(),
                            names.join(", ")
                        ),
                    );
                }
            }
            Ok(wrong) => {
                for (role, pw, db) in wrong {
                    let sql = format!("ALTER ROLE {} PASSWORD {};", pg_quote_ident(&role), pg_quote_literal(&pw));
                    if su_psql(ops, &cl, "postgres", &STOP, Some(sql.as_bytes())).is_err() {
                        lines.push(format!("{}: a login's password isn't the vault's and couldn't be set back", crate::stale_sweep::role_hash(&db)));
                        continue;
                    }
                    lines.push(format!("{}: a login's password was set back to the vault's", crate::stale_sweep::role_hash(&db)));
                    crate::host::get().file_owner_notice(
                        "A database login's password was changed outside its server",
                        &format!(
                            "The login {role} (database {db}) no longer took the password {PRODUCT_NAME} keeps for it, so {PRODUCT_NAME} set that password again at its start. \
                             An interrupted password change can do this. If nobody changed it by hand, look at what used that login since the last start."
                        ),
                    );
                }
            }
            Err(e) => lines.push(format!("logins' passwords on {} weren't checked ({})", cl.label(), words(&e, ""))),
        }
    }
    lines
}

/// A role, the vault's password, a database it opens.
type Login = (String, String, String);

/// Those of `logins` whose stored verifier is another password's.
fn wrong_passwords(ops: &dyn SystemOps, cl: &Cluster, logins: Vec<Login>) -> Result<Vec<Login>, OpsError> {
    let names: Vec<String> = logins.iter().map(|(r, ..)| pg_quote_literal(r)).collect();
    let sql = format!(
        "SELECT pg_catalog.concat_ws(E'\\t', 'k2login', rolname, coalesce(rolpassword, '-')) FROM pg_catalog.pg_authid WHERE rolcanlogin AND rolname = ANY (ARRAY[{}]::pg_catalog.text[]);",
        names.join(", ")
    );
    let out = su_psql(ops, cl, "postgres", &["-v", "ON_ERROR_STOP=1", "-tA"], Some(sql.as_bytes()))?;
    let stored: std::collections::HashMap<&str, &str> = out
        .lines()
        .filter_map(|l| {
            let mut f = l.trim().split('\t');
            (f.next() == Some("k2login")).then(|| Some((f.next()?, f.next()?))).flatten()
        })
        .collect();
    Ok(logins
        .into_iter()
        .filter(|(role, pw, db)| match stored.get(role.as_str()) {
            None => false,
            Some(v) => !is_password_of(v, pw).unwrap_or_else(|| exec_as(ops, db, role, pw, "SELECT 1;").is_ok()),
        })
        .collect())
}

/// Is `pw` the password of this stored `SCRAM-SHA-256$<rounds>:<salt>$
/// <stored key>:<server key>`? With its own salt and rounds: a new verifier
/// of the same password never looks the same. `None`: another kind.
fn is_password_of(verifier: &str, pw: &str) -> Option<bool> {
    use base64::Engine as _;
    if verifier == "-" {
        return Some(false);
    }
    let (how, keys) = verifier.strip_prefix("SCRAM-SHA-256$")?.split_once('$')?;
    let (rounds, salt) = how.split_once(':')?;
    let rounds: u32 = rounds.parse().ok()?;
    let b64 = base64::engine::general_purpose::STANDARD;
    let (salt, stored) = (b64.decode(salt).ok()?, b64.decode(keys.split_once(':')?.0).ok()?);
    // K2's are Postgres's 4096. Far more isn't K2's, nor worth computing.
    if rounds > 1_000_000 {
        return Some(false);
    }
    // PBKDF2's first block (RFC 8018), then RFC 5802's StoredKey.
    let mut u = hmac(pw.as_bytes(), &[&salt[..], &[0, 0, 0, 1]].concat());
    let mut salted = u;
    for _ in 1..rounds {
        u = hmac(pw.as_bytes(), &u);
        salted.iter_mut().zip(u).for_each(|(s, b)| *s ^= b);
    }
    Some(Sha256::digest(hmac(&salted, b"Client Key"))[..] == stored[..])
}

/// HMAC-SHA-256 (RFC 2104).
fn hmac(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let pad = |x: u8| k.map(|b| b ^ x);
    let inner = Sha256::new().chain_update(pad(0x36)).chain_update(msg).finalize();
    Sha256::new().chain_update(pad(0x5c)).chain_update(inner).finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, bind: Option<&str>) -> DbRow {
        DbRow {
            id: "d".into(),
            name: name.into(),
            project_id: "a".into(),
            agent_secret_ref: None,
            migrator_secret_ref: None,
            status: "active".into(),
            bind_role: bind.map(str::to_string),
        }
    }

    #[test]
    fn a_grants_role_is_one_database_and_one_workspace() {
        let g = group_role("ws_a", "b");
        assert!(g.starts_with("ws_a__ws_") && g.len() == "ws_a__ws_".len() + 10, "{g}");
        assert_ne!(g, group_role("ws_a", "c"));
        // Postgres keeps 63 bytes: two long names that start alike differ.
        let (x, y) = (
            format!("{}x", "d".repeat(62)),
            format!("{}y", "d".repeat(62)),
        );
        let (gx, gy) = (group_role(&x, "b"), group_role(&y, "b"));
        assert!(gx.len() == 63 && gy.len() == 63 && gx != gy, "{gx} {gy}");
        assert!(k2_root_proto::pg_major::role_name_ok(&gx), "{gx}");
        assert_eq!(pattern("ws_a"), "ws\\_a\\_\\_ws\\_%");
    }

    #[test]
    fn a_login_acts_only_for_its_own_workspace() {
        let w = Wanted {
            shared: vec![("b".into(), "ws_b_agent".into())],
            apps: vec![App {
                group: "ws_a_app_shop".into(),
                from: Some("ws_a_agent".into()),
                also: vec!["ws_a__loader".into()],
            }],
            own: own_roles(&row("ws_a", Some("app_rw"))),
        };
        let sql = roles_sql("ws_a", &w);
        let g = group_role("ws_a", "b");
        assert!(
            sql.contains(&format!(
                "CREATE ROLE \"{g}\" NOLOGIN NOINHERIT NOSUPERUSER"
            )),
            "{sql}"
        );
        assert!(
            sql.contains(&format!(
                "GRANT \"{g}\" TO \"ws_b_agent\" WITH INHERIT TRUE, SET FALSE;"
            )),
            "{sql}"
        );
        assert!(
            sql.contains("GRANT \"ws_a_agent\" TO \"ws_a_app_shop\" WITH INHERIT TRUE, SET FALSE;"),
            "{sql}"
        );
        assert!(
            sql.contains("GRANT \"app_rw\" TO \"ws_a_app_shop\" WITH INHERIT FALSE, SET TRUE;"),
            "{sql}"
        );
        assert!(!sql.contains("GRANT \"ws_b_agent\" TO"), "{sql}");
        assert!(sql.contains("'ws_a_app_shop' AND r.rolname <> ALL (ARRAY['ws_a__loader']"), "a recorded membership is left alone: {sql}");
        refuse_dangerous_role_sql_compat(&create_sql(&g)).unwrap();
        crate::ops::app_roles_sql(
            "ws_a",
            "ws_a_app_shop",
            "ws_a_app_shop__g1",
            "p",
            "ws_a_agent",
        )
        .find("GRANT \"ws_a_agent\" TO \"ws_a_app_shop\" WITH INHERIT TRUE, SET FALSE;")
        .expect("an App uses its workspace's rights and never acts as it");
    }

    #[test]
    fn a_bind_role_is_never_named_like_a_role_the_server_makes() {
        for no in [
            "pg_monitor",
            "PG_x",
            "ws_b_agent",
            "shop_migrator",
            "shop_agent",
            "x__ws_0123456789",
            "a_app_b",
            "service_role",
            "anon",
            "k2_x",
        ] {
            assert!(bind_name_ok(no).is_err(), "{no}");
        }
        for yes in ["app_reader", "app_user", "reporting", "rw"] {
            bind_name_ok(yes).unwrap_or_else(|e| panic!("{yes}: {}", e.hint()));
        }
    }

    #[test]
    fn a_stored_verifier_is_read_with_its_own_salt() {
        // Made with Python's hashlib for "pencil", RFC 7677's salt.
        let v = "SCRAM-SHA-256$4096:W22ZaJ0SNY7soEsUEjb6gQ==$WG5d8oPm3OtcPnkdi4Uo7BkeZkBFzpcXkuLmtbsT4qY=:x";
        assert_eq!(is_password_of(v, "pencil"), Some(true));
        assert_eq!(is_password_of(v, "Pencil"), Some(false));
        assert_eq!(is_password_of("-", "pencil"), Some(false), "no password at all");
        assert_eq!(is_password_of("SCRAM-SHA-256$2000000000:W22ZaJ0SNY7soEsUEjb6gQ==$AAAA:x", "pencil"), Some(false));
        assert_eq!(is_password_of("md5d41d8cd98f00b204e9800998ecf8427e", "pencil"), None, "asked another way");
    }

    #[test]
    fn an_app_whose_workspace_lost_its_grant_uses_nothing() {
        let w = Wanted { shared: vec![], apps: vec![App { group: "ws_a_app_desk".into(), from: None, also: vec![] }], own: own_roles(&row("ws_a", Some("app_rw"))) };
        let sql = roles_sql("ws_a", &w);
        assert!(!sql.contains("GRANT "), "{sql}");
        assert!(sql.contains("'ws_a_app_desk' AND r.rolname <> ALL (ARRAY[]::pg_catalog.text[]) LOOP"), "every membership it has goes: {sql}");
        assert!(sql.contains("r.rolcanlogin AND r.rolname <> ALL (ARRAY['ws_a_agent', "), "with no grant at all the migrator is looked at too: {sql}");
    }
}

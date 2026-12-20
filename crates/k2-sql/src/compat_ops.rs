//! Postgres work for the Supabase-compatible layer (prd-app-supabase-compat-v1
//! §5, §9.3; lane A): the standard roles, the door's login, the `auth`
//! schema and the claims key on one App database, and the daemon's writes
//! of the App-user projection (`auth.users`). The canned SQL is
//! [`k2_root_proto::k2_auth`]; this file only sends it.
//!
//! Superuser work goes through the root helper's existing `pg psql` verb
//! (no new verb). `service_role` is the one BYPASSRLS role K2 makes, and
//! the role-SQL check allows exactly its statement
//! ([`super::ops::refuse_dangerous_role_sql_compat`]).

use k2_root_proto::k2_auth;

use super::ops::one_query::{exec_within, Limits};
use super::ops::{self, OpsError};
use super::secrets::{generate_secret, SecretStore};
use super::sysops::SystemOps;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};

/// The door's login: at most this many connections (lane C's pool is 10;
/// room for a restart overlap and the daemon's own sync).
pub const AUTHENTICATOR_CONN_LIMIT: u32 = 30;

/// Supabase's databases search text in english by default
/// (`default_text_search_config = 'pg_catalog.english'`); a cluster made
/// under the C locale says `simple`. `textSearch` without a config, and
/// `to_tsvector(text)` in the App's own SQL, must mean what they meant on
/// Supabase: the database gets english, unless its owner already set a
/// default of their own at the database level (kept as it is).
pub const TEXT_SEARCH_DEFAULT_SQL: &str = "DO $k2fts$ BEGIN \
     IF NOT EXISTS (SELECT 1 FROM pg_db_role_setting s JOIN pg_database d ON d.oid = s.setdatabase \
       WHERE d.datname = current_database() AND s.setrole = 0 \
         AND EXISTS (SELECT 1 FROM unnest(s.setconfig) c WHERE c LIKE 'default\\_text\\_search\\_config=%')) THEN \
       EXECUTE format('ALTER DATABASE %I SET default_text_search_config = %L', current_database(), 'pg_catalog.english'); \
     END IF; END $k2fts$;";

/// A database this workspace owns, by name (active only).
pub fn owned_db(project_id: &str, name: &str) -> Result<(String, String), OpsError> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let row = ops::load_active_by_name(&conn, project_id, name)
        .ok_or_else(|| OpsError::NotFound(format!("no database {name} in the App's workspace ({CLI_NAME} db list)")))?;
    Ok((row.id.clone(), row.name.clone()))
}

/// What turning the layer on made or kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnResult {
    pub authenticator: String,
    pub authenticator_secret_ref: String,
    pub claims_key_ref: String,
    /// Memberships of the standard roles that weren't K2's, revoked
    /// (`member>role`, comma-separated; empty when none).
    pub stripped: String,
}

fn su(ops: &dyn SystemOps, db: &str, sql: &str) -> Result<String, OpsError> {
    let cl = ops::cluster_of(db)?;
    ops::su_psql(ops, &cl, db, &["-v", "ON_ERROR_STOP=1", "-tA"], Some(sql.as_bytes()))
}

/// Cluster-wide SQL (roles) in database `postgres` of the cluster `db`
/// lives on (never the box's primary by default).
fn su_cluster(ops: &dyn SystemOps, db: &str, sql: &str) -> Result<String, OpsError> {
    let cl = ops::cluster_of(db)?;
    ops::su_psql(ops, &cl, "postgres", &["-v", "ON_ERROR_STOP=1", "-tA"], Some(sql.as_bytes()))
}

/// Schema `auth` here: `none`, ours (`k2_auth::AUTH_SCHEMA_OURS`: either
/// mark in `k2_auth::AUTH_SCHEMA_MARKS`) or someone else's (`other`).
pub fn auth_schema_owner(ops: &dyn SystemOps, db: &str) -> Result<String, OpsError> {
    Ok(su(ops, db, &k2_auth::auth_schema_owner_query())?.lines().last().unwrap_or("").trim().to_string())
}

/// Turn the layer on for `db` (idempotent). `existing`: the refs a
/// previous turn-on kept (the same password and key again). Order: refuse
/// a foreign `auth` schema before anything changes; the cluster's standard
/// roles; the door's login and the CONNECT wall; the `auth` schema; the
/// claims key.
/// `others`: the other compat databases of the box (their door logins and
/// migrators keep their memberships of the standard roles).
/// `database_id`: the one the App's workspace owns; it may wait for its turn,
/// and is looked at again then.
pub fn turn_on(ops: &dyn SystemOps, secrets: &dyn SecretStore, database_id: &str, db: &str, existing: Option<(&str, &str)>, others: &[String]) -> Result<OnResult, OpsError> {
    ops::require_running()?;
    ops::refuse_if_moving(db)?;
    let target = ops::row_by_id(database_id)?;
    let _busy = ops::lock_row(&target)?;
    // The layer finds its database by the name: it must be this one.
    if ops::active_row_by_name(db)?.id != target.id {
        return Err(OpsError::Refused(
            "compat_name_shared",
            format!("another live database is also called {db}; the layer needs a name of its own. Nothing was changed."),
        ));
    }
    let login = k2_auth::authenticator_role(db).ok_or_else(|| OpsError::Usage(format!("{db} can't have a door login (name)")))?;
    let (_busy, _) = ops::settle::changing(ops, &ops::active_row_by_name(db)?)?;
    match auth_schema_owner(ops, db)?.as_str() {
        "none" | k2_auth::AUTH_SCHEMA_OURS => {}
        other => {
            return Err(OpsError::Refused(
                "compat_auth_schema_taken",
                format!(
                    "{db} already has a schema named auth that {PRODUCT_NAME} didn't make ({other}): rename or drop it first \
                     (a Supabase dump: {CLI_NAME} db import supabase maps it)"
                ),
            ))
        }
    }
    // Memberships first (a pre-existing service_role's members must not
    // inherit BYPASSRLS), then K2's attributes, in one session.
    let mut authenticators = vec![login.clone()];
    let mut migrators = vec![format!("{db}_migrator")];
    for o in others.iter().filter(|o| o.as_str() != db) {
        authenticators.extend(k2_auth::authenticator_role(o));
        migrators.push(format!("{o}_migrator"));
    }
    let strip = k2_auth::standard_roles_strip_sql(&authenticators, &migrators).ok_or_else(|| OpsError::Usage(format!("{db}: not a role name")))?;
    let roles = format!("{strip}{}", k2_auth::standard_roles_sql());
    ops::refuse_dangerous_role_sql_compat(&roles)?;
    let out = su_cluster(ops, db, &roles)?;
    let stripped = out.lines().find_map(|l| l.trim().strip_prefix("k2-stripped:")).unwrap_or("").to_string();

    let resolve = |sref: &str| -> Result<Option<String>, OpsError> { secrets.resolve(sref).map_err(OpsError::Engine) };
    let (pw, pw_ref) = match existing.map(|(p, _)| p).map(|r| (r, resolve(r))) {
        Some((r, Ok(Some(pw)))) => (pw, r.to_string()),
        _ => {
            let pw = generate_secret().map_err(OpsError::Engine)?;
            let r = secrets.store("authenticator", &pw).map_err(OpsError::Engine)?;
            (pw, r)
        }
    };
    let login_sql = k2_auth::authenticator_sql(db, &login, &crate::db_roles::sql::verifier(&pw), AUTHENTICATOR_CONN_LIMIT)
        .ok_or_else(|| OpsError::Usage(format!("{db}: not a role name")))?;
    ops::refuse_dangerous_role_sql(&login_sql)?;
    ops::su_role_sql(ops, &ops::cluster_of(db)?, &login_sql)?;

    let schema = k2_auth::auth_schema_sql(db, &login).ok_or_else(|| OpsError::Usage(format!("{db}: not a role name")))?;
    su(ops, db, &schema)?;
    su(ops, db, TEXT_SEARCH_DEFAULT_SQL)?;

    let (key, key_ref) = match existing.map(|(_, k)| k).map(|r| (r, resolve(r))) {
        Some((r, Ok(Some(k)))) => (k, r.to_string()),
        _ => {
            let k = generate_secret().map_err(OpsError::Engine)?;
            let r = secrets.store("claims-key", &k).map_err(OpsError::Engine)?;
            (k, r)
        }
    };
    let key_sql = k2_auth::claims_key_sql(&key).ok_or_else(|| OpsError::Engine("claims key is not hex".into()))?;
    // As the key's owner, never the superuser: a trigger the App put on
    // the table must not run with superuser rights.
    let row = ops::active_row_by_name(db)?;
    let (mig_user, mig_pw) = ops::migrator_creds(secrets, &row)?;
    ops::exec_as(ops, db, &mig_user, &mig_pw, &key_sql)?;
    Ok(OnResult { authenticator: login, authenticator_secret_ref: pw_ref, claims_key_ref: key_ref, stripped })
}

/// Put the `auth` schema's canned SQL in again (idempotent, as a second
/// `k2 app compat on` does): a database whose layer an older K2 turned on
/// gets what this one adds (`auth.sessions` as K2's list, 0.46.19).
pub fn reinstall_auth_schema(ops: &dyn SystemOps, db: &str, login: &str) -> Result<(), OpsError> {
    ops::require_running()?;
    ops::refuse_if_moving(db)?;
    let schema = k2_auth::auth_schema_sql(db, login).ok_or_else(|| OpsError::Usage(format!("{db}: not a role name")))?;
    // The daemon's own upkeep runs this, with limits of its own.
    su(ops, db, &format!("SET lock_timeout = '2s';\nSET statement_timeout = '60s';\n{schema}")).map(|_| ())
}

/// Turn the door's login off (the `auth` schema, `auth.users` and the
/// CONNECT wall stay: the App's foreign keys point at `auth.users`).
pub fn turn_off(ops: &dyn SystemOps, db: &str, login: &str) -> Result<(), OpsError> {
    let sql = k2_auth::authenticator_off_sql(login).ok_or_else(|| OpsError::Usage(format!("{login}: not a role name")))?;
    // The database may be gone already; its login is still on the cluster.
    let Some(cl) = ops::cluster_of_or_was(None, db)? else { return Ok(()) };
    ops::su_psql(ops, &cl, "postgres", &["-v", "ON_ERROR_STOP=1", "-tA"], Some(sql.as_bytes())).map(|_| ())
}

/// Other compat databases in `db`'s cluster (the CLI warns: role names are
/// shared per cluster; a moved App should get its own).
pub fn neighbours_in_cluster(db: &str, compat_dbs: &[String]) -> Vec<String> {
    let Ok(mine) = ops::cluster_of(db) else { return Vec::new() };
    compat_dbs
        .iter()
        .filter(|d| d.as_str() != db)
        .filter(|d| ops::cluster_of(d).is_ok_and(|c| c.port == mine.port))
        .cloned()
        .collect()
}

/// What the standard roles can reach in the exposed schemas (for the
/// turn-on and anon warnings, §5.5): tables and views `anon` can read,
/// those it can write, and tables without row security that `anon` or
/// `authenticated` can read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Exposure {
    pub anon_read: u64,
    pub anon_write: u64,
    pub no_rls_readable: u64,
}

pub fn exposure(ops: &dyn SystemOps, db: &str, schemas: &[String]) -> Result<Exposure, OpsError> {
    let list = schemas.iter().map(|s| ops::pg_quote_literal(s)).collect::<Vec<_>>().join(", ");
    let sql = format!(
        "SELECT count(*) FILTER (WHERE has_table_privilege('anon', c.oid, 'SELECT')) || '|' || \
           count(*) FILTER (WHERE has_table_privilege('anon', c.oid, 'INSERT,UPDATE,DELETE')) || '|' || \
           count(*) FILTER (WHERE c.relkind IN ('r', 'p') AND NOT c.relrowsecurity \
             AND (has_table_privilege('anon', c.oid, 'SELECT') OR has_table_privilege('authenticated', c.oid, 'SELECT'))) \
         FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
         WHERE c.relkind IN ('r', 'p', 'v', 'm') AND n.nspname IN ({list});"
    );
    let out = su(ops, db, &sql)?;
    let n: Vec<u64> = out.lines().last().unwrap_or("").split('|').filter_map(|x| x.trim().parse().ok()).collect();
    match n.as_slice() {
        [r, w, x] => Ok(Exposure { anon_read: *r, anon_write: *w, no_rls_readable: *x }),
        _ => Err(OpsError::Engine(format!("exposure: unexpected answer {out:?}"))),
    }
}

/// The counts one projection write made.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct UsersWrite {
    pub inserted: u64,
    pub updated: u64,
    pub deleted: u64,
    /// Rows left in place that the write was neither given nor told to
    /// delete (`auth.users` only).
    pub unlisted: u64,
}

impl UsersWrite {
    pub fn changed(&self) -> bool {
        self.inserted + self.updated + self.deleted > 0
    }
}

/// The SQL that writes `rows` (a JSON array of
/// `apps::compat::users_sync::UserRow`: times in unix seconds) to
/// `auth.users` and deletes `delete_ids`, where the App's `ON DELETE` rules
/// fire. A listed row is never deleted, and a row in neither list never
/// either: it is counted. An App's own tables hang off these rows, so
/// "everything I wasn't told about" is no reason to delete one. Prints
/// `inserted|updated|deleted|unlisted`.
pub fn users_write_sql(rows_json: &str, delete_ids: &[String]) -> String {
    let rows = ops::pg_quote_literal(rows_json);
    let del_ids = ops::pg_quote_literal(&serde_json::Value::from(delete_ids).to_string());
    format!(
        "WITH want AS (\n\
           SELECT * FROM jsonb_to_recordset({rows}::jsonb) AS x(\n\
             id uuid, email text, raw_app_meta_data jsonb, raw_user_meta_data jsonb, created_at bigint,\n\
             last_sign_in_at bigint, email_confirmed boolean, banned boolean)\n\
         ), gone AS (\n\
           SELECT (x #>> '{{}}')::uuid AS id FROM jsonb_array_elements({del_ids}::jsonb) x\n\
         ), del AS (\n\
           DELETE FROM auth.users u WHERE u.id IN (SELECT g.id FROM gone g) AND u.id NOT IN (SELECT w.id FROM want w) RETURNING 1\n\
         ), up AS (\n\
           INSERT INTO auth.users AS u (id, email, raw_app_meta_data, raw_user_meta_data, created_at, updated_at,\n\
               last_sign_in_at, email_confirmed_at, banned_until)\n\
           SELECT id, email, coalesce(raw_app_meta_data, '{{}}'), coalesce(raw_user_meta_data, '{{}}'), to_timestamp(created_at), now(),\n\
               to_timestamp(last_sign_in_at), CASE WHEN email_confirmed THEN to_timestamp(created_at) END,\n\
               CASE WHEN banned THEN 'infinity'::timestamptz END FROM want\n\
           ON CONFLICT (id) DO UPDATE SET email = excluded.email, raw_app_meta_data = excluded.raw_app_meta_data,\n\
               raw_user_meta_data = excluded.raw_user_meta_data, created_at = excluded.created_at, updated_at = now(),\n\
               last_sign_in_at = excluded.last_sign_in_at, email_confirmed_at = excluded.email_confirmed_at,\n\
               banned_until = excluded.banned_until\n\
             WHERE (u.email, u.raw_app_meta_data, u.raw_user_meta_data, u.created_at, u.last_sign_in_at,\n\
                    u.email_confirmed_at, u.banned_until)\n\
               IS DISTINCT FROM (excluded.email, excluded.raw_app_meta_data, excluded.raw_user_meta_data, excluded.created_at,\n\
                    excluded.last_sign_in_at, excluded.email_confirmed_at, excluded.banned_until)\n\
           RETURNING (xmax = 0) AS inserted\n\
         )\n\
         SELECT (SELECT count(*) FROM up WHERE inserted) || '|' || (SELECT count(*) FROM up WHERE NOT inserted) || '|' || (SELECT count(*) FROM del) || '|' ||\n\
           (SELECT count(*) FROM auth.users u WHERE u.id NOT IN (SELECT w.id FROM want w) AND u.id NOT IN (SELECT g.id FROM gone g));"
    )
}

/// The people in `db`'s `auth.users` whose id isn't in `known`, by id. None
/// when the database has no `auth` schema of K2's (turning the layer on
/// makes it, or refuses one that is someone else's).
pub fn unlisted_users(ops: &dyn SystemOps, secrets: &dyn SecretStore, project_id: &str, db: &str, known: &[String]) -> Result<Vec<String>, OpsError> {
    if auth_schema_owner(ops, db)? != k2_auth::AUTH_SCHEMA_OURS {
        return Ok(Vec::new());
    }
    let known_ids = ops::pg_quote_literal(&serde_json::Value::from(known).to_string());
    let sql = format!(
        "SELECT u.id FROM auth.users u WHERE u.id NOT IN (SELECT (x #>> '{{}}')::uuid FROM jsonb_array_elements({known_ids}::jsonb) x) ORDER BY u.id;"
    );
    let out = as_migrator(ops, secrets, project_id, db, &sql, known.len())?;
    Ok(out.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
}

/// These people of `db`'s `auth.users`: their id, e-mail and when they were
/// made and last signed in, the newest first.
pub fn people_in(ops: &dyn SystemOps, secrets: &dyn SecretStore, project_id: &str, db: &str, ids: &[String]) -> Result<serde_json::Value, OpsError> {
    if ids.is_empty() {
        return Ok(serde_json::json!([]));
    }
    let list = ops::pg_quote_literal(&serde_json::Value::from(ids).to_string());
    let sql = format!(
        "SELECT coalesce(jsonb_agg(jsonb_build_object('id', u.id, 'email', u.email, 'created', to_char(u.created_at, 'YYYY-MM-DD'), 'lastSignIn', to_char(u.last_sign_in_at, 'YYYY-MM-DD')) \
                   ORDER BY u.created_at DESC NULLS LAST, u.id), '[]')::text \
           FROM auth.users u WHERE u.id IN (SELECT (x #>> '{{}}')::uuid FROM jsonb_array_elements({list}::jsonb) x);"
    );
    let out = as_migrator(ops, secrets, project_id, db, &sql, ids.len())?;
    let mut v: serde_json::Value = serde_json::from_str(out.lines().last().unwrap_or("").trim()).map_err(|e| OpsError::Engine(format!("auth.users: {e}")))?;
    // An address is what someone typed: nothing in it may act on a terminal.
    for p in v.as_array_mut().into_iter().flatten() {
        if let Some(e) = p["email"].as_str().map(|e| k2_core::federation::escape_capped(e, 320)) {
            p["email"] = e.into();
        }
    }
    Ok(v)
}

/// How many rows a projection's JSON array holds: what its time limit goes
/// by.
fn rows_in(rows_json: &str) -> usize {
    // Not an array: Postgres refuses it, whatever the limit.
    serde_json::from_str::<Vec<serde::de::IgnoredAny>>(rows_json).map_or(0, |rows| rows.len())
}

/// Write the projection as the database's migrator (it owns `auth.users`;
/// no App role can write it). See [`users_write_sql`] for what is deleted.
pub fn write_users(ops: &dyn SystemOps, secrets: &dyn SecretStore, project_id: &str, db: &str, rows_json: &str, delete_ids: &[String]) -> Result<UsersWrite, OpsError> {
    let out = as_migrator(ops, secrets, project_id, db, &users_write_sql(rows_json, delete_ids), rows_in(rows_json) + delete_ids.len())?;
    let line = out.lines().last().unwrap_or("").trim();
    let n: Vec<u64> = line.split('|').filter_map(|x| x.trim().parse().ok()).collect();
    match n.as_slice() {
        [i, u, d, left] => Ok(UsersWrite { inserted: *i, updated: *u, deleted: *d, unlisted: *left }),
        _ => Err(OpsError::Engine(format!("auth.users write: unexpected answer {line:?}"))),
    }
}

/// What the removal's statement begins with, to find it among the sessions.
const REMOVAL_MARK: &str = "/* k2_remove_people */";

/// Deletes these people from `auth.users`, and what refers to them by the
/// App's own rules, in one statement: all of them or nobody. Someone asked
/// for exactly this, on a database that may be large, so it has a
/// migration's limits and not the upkeep's. How many were there.
pub fn delete_people(ops: &dyn SystemOps, secrets: &dyn SecretStore, project_id: &str, db: &str, ids: &[String]) -> Result<u64, OpsError> {
    let out = as_migrator_within(ops, secrets, project_id, db, &removal_sql(ids), Limits::MIGRATION)?;
    let line = out.lines().last().unwrap_or("").trim();
    line.parse().map_err(|_| OpsError::Engine(format!("auth.users removal: unexpected answer {line:?}")))
}

/// The statement of [`delete_people`]. Postgres looks every 2 s whether the
/// client is still there, also while it waits for a lock: a daemon that is
/// gone deletes nobody. (Postgres on Windows can't look.)
pub fn removal_sql(ids: &[String]) -> String {
    let ids = ops::pg_quote_literal(&serde_json::Value::from(ids).to_string());
    let ends_with_us = if cfg!(windows) { "" } else { "SET client_connection_check_interval = 2000; " };
    format!(
        "{REMOVAL_MARK} {ends_with_us}WITH del AS (DELETE FROM auth.users u WHERE u.id IN (SELECT (x #>> '{{}}')::uuid FROM jsonb_array_elements({ids}::jsonb) x) RETURNING 1) \
         SELECT count(*) FROM del;"
    )
}

/// The lock a removal under way in `db` waits for, its dump or its delete,
/// and who holds it.
pub fn removal_waits_for(ops: &dyn SystemOps, db: &str) -> Result<Option<String>, OpsError> {
    let sql = format!(
        "SELECT jsonb_build_object('pid', b.pid, 'user', b.usename, 'state', b.state, 'table', (\
             SELECT format('%I.%I', n.nspname, c.relname) FROM pg_locks l JOIN pg_class c ON c.oid = l.relation JOIN pg_namespace n ON n.oid = c.relnamespace \
              WHERE l.pid = a.pid AND (NOT l.granted OR l.locktype = 'tuple') LIMIT 1)) \
           FROM pg_stat_activity a CROSS JOIN LATERAL unnest(pg_blocking_pids(a.pid)) AS p(pid) JOIN pg_stat_activity b ON b.pid = p.pid \
          WHERE a.datname = current_database() AND (a.query LIKE '{REMOVAL_MARK}%' OR a.application_name = 'pg_dump') LIMIT 1;"
    );
    let out = su(ops, db, &sql)?;
    let Some(v) = out.lines().last().and_then(|l| serde_json::from_str::<serde_json::Value>(l.trim()).ok()).filter(|v| v.is_object()) else { return Ok(None) };
    // Names are the App's: nothing in them may act on a terminal.
    let word = |k: &str| v[k].as_str().filter(|s| !s.is_empty()).map(|s| k2_core::federation::escape_capped(s, 200));
    let table = word("table").map(|t| format!(" on {t}")).unwrap_or_default();
    let who: Vec<String> = [word("user"), word("state")].into_iter().flatten().collect();
    Ok(Some(format!("waiting for a lock{table} that session {} ({}) holds; after 5 minutes of waiting nobody is deleted", v["pid"], who.join(", "))))
}

/// A foreign key that deleting a person has to look through without an
/// index: the whole table is read for each of them.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct NoIndex {
    pub table: String,
    /// Its columns, as `CREATE INDEX` takes them.
    pub columns: String,
    pub bytes: u64,
}

/// The foreign keys without an index on the way from `auth.users` down its
/// cascades, the largest tables first.
pub fn keys_without_index(ops: &dyn SystemOps, db: &str) -> Result<Vec<NoIndex>, OpsError> {
    let sql = "WITH RECURSIVE down(rel) AS (\
           SELECT 'auth.users'::regclass::oid UNION SELECT c.conrelid FROM pg_constraint c JOIN down d ON c.confrelid = d.rel WHERE c.contype = 'f' AND c.confdeltype = 'c'\
         ), keys AS (\
           SELECT DISTINCT c.conrelid, c.conkey FROM pg_constraint c JOIN down d ON c.confrelid = d.rel WHERE c.contype = 'f'\
             AND NOT EXISTS (SELECT 1 FROM pg_index i WHERE i.indrelid = c.conrelid AND i.indisvalid AND i.indpred IS NULL \
                              AND (i.indkey::int2[])[0:cardinality(c.conkey) - 1] @> c.conkey)\
         ), found AS (\
           SELECT format('%I.%I', n.nspname, r.relname) AS tab, pg_relation_size(r.oid) AS bytes,\
             (SELECT string_agg(format('%I', a.attname), ', ' ORDER BY x.ord) FROM unnest(k.conkey) WITH ORDINALITY x(num, ord) JOIN pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = x.num) AS cols \
             FROM keys k JOIN pg_class r ON r.oid = k.conrelid JOIN pg_namespace n ON n.oid = r.relnamespace ORDER BY 2 DESC, 1, 3 LIMIT 5\
         ) SELECT coalesce(jsonb_agg(jsonb_build_object('table', tab, 'columns', cols, 'bytes', bytes)), '[]') FROM found;";
    let out = su(ops, db, sql)?;
    let line = out.lines().last().unwrap_or("").trim();
    let mut found: Vec<NoIndex> = serde_json::from_str(line).map_err(|e| OpsError::Engine(format!("the keys without an index: {e}")))?;
    for k in &mut found {
        k.table = k2_core::federation::escape_capped(&k.table, 200);
        k.columns = k2_core::federation::escape_capped(&k.columns, 200);
    }
    Ok(found)
}

/// The SQL that sets `last_sign_in_at` on the listed people's `auth.users`
/// rows (unix seconds), and on no other row. Prints how many changed.
pub fn last_sign_ins_sql(rows: &[(String, i64)]) -> String {
    let want = serde_json::Value::Array(rows.iter().map(|(id, at)| serde_json::json!({ "id": id, "at": at })).collect());
    let want = ops::pg_quote_literal(&want.to_string());
    format!(
        "WITH up AS (\n\
           UPDATE auth.users u SET last_sign_in_at = to_timestamp(w.at), updated_at = now()\n\
             FROM jsonb_to_recordset({want}::jsonb) AS w(id uuid, at bigint)\n\
            WHERE u.id = w.id AND u.last_sign_in_at IS DISTINCT FROM to_timestamp(w.at)\n\
           RETURNING 1\n\
         )\n\
         SELECT count(*) FROM up;"
    )
}

/// Write them (see [`last_sign_ins_sql`]), as the database's migrator.
pub fn write_last_sign_ins(ops: &dyn SystemOps, secrets: &dyn SecretStore, project_id: &str, db: &str, rows: &[(String, i64)]) -> Result<u64, OpsError> {
    let out = as_migrator(ops, secrets, project_id, db, &last_sign_ins_sql(rows), rows.len())?;
    let line = out.lines().last().unwrap_or("").trim();
    line.parse().map_err(|_| OpsError::Engine(format!("auth.users last sign-ins: unexpected answer {line:?}")))
}

/// As the database's migrator (it owns `auth.users`, `k2.auth_sessions`
/// and `k2.signout_queue`; no App role writes them).
fn as_migrator(ops: &dyn SystemOps, secrets: &dyn SecretStore, project_id: &str, db: &str, sql: &str, rows: usize) -> Result<String, OpsError> {
    as_migrator_within(ops, secrets, project_id, db, sql, Limits::upkeep(rows))
}

fn as_migrator_within(ops: &dyn SystemOps, secrets: &dyn SecretStore, project_id: &str, db: &str, sql: &str, limits: Limits) -> Result<String, OpsError> {
    let row = {
        let h = k2_core::db::shared();
        let conn = h.lock();
        ops::load_active_by_name(&conn, project_id, db).ok_or_else(|| OpsError::NotFound(format!("no database {db}")))?
    };
    let (user, pw) = ops::migrator_creds(secrets, &row)?;
    exec_within(ops, db, &user, &pw, sql, limits)
}

/// The SQL that makes `k2.auth_sessions` (what `auth.sessions` and
/// `auth.refresh_tokens` show) equal `rows`, a JSON array of
/// `k2_core::skin::compat::AppSession` (times in unix seconds). Rows not
/// listed are deleted. It writes the table, never the views, so nothing is
/// queued. Prints `inserted|updated|deleted`.
pub fn sessions_write_sql(rows_json: &str) -> String {
    let rows = ops::pg_quote_literal(rows_json);
    format!(
        "WITH want AS (\n\
           SELECT * FROM jsonb_to_recordset({rows}::jsonb) AS x(\n\
             id uuid, user_id uuid, created_at bigint, updated_at bigint, not_after bigint, refreshed_at bigint, user_agent text)\n\
         ), del AS (\n\
           DELETE FROM k2.auth_sessions s WHERE NOT EXISTS (SELECT 1 FROM want w WHERE w.id = s.id) RETURNING 1\n\
         ), up AS (\n\
           INSERT INTO k2.auth_sessions AS s (id, user_id, created_at, updated_at, not_after, refreshed_at, user_agent)\n\
           SELECT id, user_id, to_timestamp(created_at), to_timestamp(updated_at), to_timestamp(not_after),\n\
               to_timestamp(refreshed_at) AT TIME ZONE 'UTC', user_agent FROM want\n\
           ON CONFLICT (id) DO UPDATE SET user_id = excluded.user_id, created_at = excluded.created_at, updated_at = excluded.updated_at,\n\
               not_after = excluded.not_after, refreshed_at = excluded.refreshed_at, user_agent = excluded.user_agent\n\
             WHERE (s.user_id, s.created_at, s.updated_at, s.not_after, s.refreshed_at, s.user_agent)\n\
               IS DISTINCT FROM (excluded.user_id, excluded.created_at, excluded.updated_at, excluded.not_after, excluded.refreshed_at, excluded.user_agent)\n\
           RETURNING (xmax = 0) AS inserted\n\
         )\n\
         SELECT (SELECT count(*) FROM up WHERE inserted) || '|' || (SELECT count(*) FROM up WHERE NOT inserted) || '|' || (SELECT count(*) FROM del);"
    )
}

fn counts(out: &str, what: &str) -> Result<UsersWrite, OpsError> {
    let line = out.lines().last().unwrap_or("").trim();
    let n: Vec<u64> = line.split('|').filter_map(|x| x.trim().parse().ok()).collect();
    match n.as_slice() {
        [i, u, d] => Ok(UsersWrite { inserted: *i, updated: *u, deleted: *d, unlisted: 0 }),
        _ => Err(OpsError::Engine(format!("{what} write: unexpected answer {line:?}"))),
    }
}

/// Write the sessions projection (see [`sessions_write_sql`]).
pub fn write_sessions(ops: &dyn SystemOps, secrets: &dyn SecretStore, project_id: &str, db: &str, rows_json: &str) -> Result<UsersWrite, OpsError> {
    counts(&as_migrator(ops, secrets, project_id, db, &sessions_write_sql(rows_json), rows_in(rows_json))?, "auth.sessions")
}

/// Most queued sign-outs one pass reads: [`SIGNOUT_READ_SQL`]'s LIMIT, as
/// a literal there (a test holds the two equal).
#[cfg(test)]
pub const SIGNOUT_BATCH: u32 = 500;

/// One queued sign-out: a DELETE on `auth.sessions` or
/// `auth.refresh_tokens` (`session_id` `None`: every session of the user).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signout {
    pub seq: i64,
    pub user_id: String,
    pub session_id: Option<String>,
    pub queued_by: String,
}

pub const SIGNOUT_READ_SQL: &str = "SELECT seq || '|' || user_id || '|' || coalesce(session_id::text, '') || '|' || queued_by \
     FROM k2.signout_queue ORDER BY seq LIMIT 500;";

/// The rows [`SIGNOUT_READ_SQL`] printed. A line that doesn't parse is an
/// error (never skipped: a sign-out must not be lost quietly).
pub fn parse_signouts(out: &str) -> Result<Vec<Signout>, OpsError> {
    let mut v = Vec::new();
    for line in out.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let mut it = line.splitn(4, '|');
        let (Some(seq), Some(user), Some(sid), Some(by)) = (it.next(), it.next(), it.next(), it.next()) else {
            return Err(OpsError::Engine(format!("k2.signout_queue: unexpected row {line:?}")));
        };
        let seq = seq.parse::<i64>().map_err(|_| OpsError::Engine(format!("k2.signout_queue: unexpected row {line:?}")))?;
        if uuid::Uuid::parse_str(user).is_err() || (!sid.is_empty() && uuid::Uuid::parse_str(sid).is_err()) {
            return Err(OpsError::Engine(format!("k2.signout_queue: unexpected row {line:?}")));
        }
        v.push(Signout { seq, user_id: user.to_string(), session_id: (!sid.is_empty()).then(|| sid.to_string()), queued_by: by.to_string() });
    }
    Ok(v)
}

/// The queued sign-outs, oldest first (at most [`SIGNOUT_BATCH`]).
pub fn read_signouts(ops: &dyn SystemOps, secrets: &dyn SecretStore, project_id: &str, db: &str) -> Result<Vec<Signout>, OpsError> {
    parse_signouts(&as_migrator(ops, secrets, project_id, db, SIGNOUT_READ_SQL, 0)?)
}

/// Forget the sign-outs up to and including `seq` (they were carried out).
pub fn done_signouts(ops: &dyn SystemOps, secrets: &dyn SecretStore, project_id: &str, db: &str, seq: i64) -> Result<(), OpsError> {
    as_migrator(ops, secrets, project_id, db, &format!("DELETE FROM k2.signout_queue WHERE seq <= {seq};"), 0).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_projection_s_rows_are_its_array_s_not_what_is_in_them() {
        assert_eq!(rows_in("[]"), 0);
        assert_eq!(rows_in(r#"[{"id":"a","raw_user_meta_data":{"list":[{"id":1},{"id":2},{"id":3}]}},{"id":"b"}]"#), 2);
        assert_eq!(rows_in("not json"), 0);
    }

    #[test]
    fn the_users_write_is_one_statement_with_quoted_rows() {
        let s = users_write_sql(r#"[{"id":"00000000-0000-0000-0000-000000000001","email":"o'neil@example.com"}]"#, &["00000000-0000-0000-0000-000000000002".into()]);
        assert!(s.contains("o''neil@example.com"), "{s}");
        assert!(!s.contains("{{") && !s.contains("}}"), "{s}");
        // Only the ids it is given, and never one it also writes.
        assert_eq!(s.matches("DELETE FROM").count(), 1, "{s}");
        assert!(s.contains("DELETE FROM auth.users u WHERE u.id IN (SELECT g.id FROM gone g) AND u.id NOT IN (SELECT w.id FROM want w)"), "{s}");
        assert!(s.contains("jsonb_array_elements('[\"00000000-0000-0000-0000-000000000002\"]'::jsonb)"), "{s}");
    }

    #[test]
    fn compat_on_sets_english_search_unless_the_owner_chose() {
        let s = TEXT_SEARCH_DEFAULT_SQL;
        assert!(s.contains("ALTER DATABASE %I SET default_text_search_config = %L") && s.contains("'pg_catalog.english'"), "{s}");
        assert!(s.contains("s.setrole = 0") && s.contains("IF NOT EXISTS"), "only a database-level default the owner set is kept: {s}");
        assert!(!s.contains("ALTER SYSTEM") && !s.contains("ALTER ROLE"), "never cluster-wide: {s}");
    }

    #[test]
    fn only_k2s_service_role_statement_may_bypass_rls() {
        let roles = k2_auth::standard_roles_sql();
        assert!(ops::refuse_dangerous_role_sql(k2_auth::SERVICE_ROLE_BYPASS_SQL).is_err(), "the plain check still refuses BYPASSRLS");
        assert!(ops::refuse_dangerous_role_sql_compat(&roles).is_ok());
        for bad in [
            &format!("{roles}\nALTER ROLE x BYPASSRLS;") as &str,
            &format!("{roles}\nCREATE ROLE y LOGIN SUPERUSER;"),
            &format!("{roles}\nALTER ROLE z CREATEROLE;"),
            "ALTER ROLE service_role WITH LOGIN BYPASSRLS;",
            "ALTER ROLE anon WITH NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION BYPASSRLS;",
            &format!("{}\nALTER ROLE x BYPASSRLS;", k2_auth::SERVICE_ROLE_BYPASS_SQL),
            &format!("{} SUPERUSER", k2_auth::SERVICE_ROLE_BYPASS_SQL),
        ] {
            assert!(ops::refuse_dangerous_role_sql_compat(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn the_sessions_write_replaces_the_table_never_the_views() {
        let s = sessions_write_sql(r#"[{"id":"00000000-0000-0000-0000-000000000001","user_id":"00000000-0000-0000-0000-000000000002","user_agent":"o'neil"}]"#);
        assert!(s.contains("o''neil"), "{s}");
        assert!(s.contains("DELETE FROM k2.auth_sessions s WHERE NOT EXISTS"), "{s}");
        assert!(s.contains("INSERT INTO k2.auth_sessions AS s"), "{s}");
        assert!(!s.contains("FROM auth.sessions") && !s.contains("INTO auth.sessions"), "the views queue sign-outs; the projection writes the table: {s}");
        assert!(!s.contains("{{") && !s.contains("}}"), "{s}");
    }

    #[test]
    fn queued_sign_outs_parse_or_fail_loudly() {
        let out = "3|00000000-0000-0000-0000-00000000000a||ws_authenticator\n4|00000000-0000-0000-0000-00000000000a|00000000-0000-0000-0000-0000000000b1|ws_migrator\n";
        let v = parse_signouts(out).unwrap();
        assert_eq!(v.len(), 2);
        assert_eq!(v[0], Signout { seq: 3, user_id: "00000000-0000-0000-0000-00000000000a".into(), session_id: None, queued_by: "ws_authenticator".into() });
        assert_eq!(v[1].session_id.as_deref(), Some("00000000-0000-0000-0000-0000000000b1"));
        assert!(parse_signouts("").unwrap().is_empty());
        for bad in ["x|00000000-0000-0000-0000-00000000000a||m", "5|not-a-uuid||m", "5|00000000-0000-0000-0000-00000000000a|zz|m", "5|only"] {
            assert!(parse_signouts(bad).is_err(), "{bad}");
        }
        assert!(SIGNOUT_READ_SQL.contains(&format!("LIMIT {SIGNOUT_BATCH};")), "{SIGNOUT_READ_SQL}");
    }

}

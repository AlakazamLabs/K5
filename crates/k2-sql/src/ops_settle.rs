//! Who may use a database after its content came back from somewhere else,
//! set in one step from the server's own records.
//!
//! `k2 db restore` and `k2 db cluster switch` bring back whatever rights a
//! dump or a copy holds. Nothing here compares them with anything: in one
//! transaction every right of every role K2 makes is taken away, with
//! PUBLIC's, and what the records say (`sql_grants`, the App connections)
//! is given. Nobody else is let in until that is done ([`close`], or a
//! connection limit of 0 on a switch's target).
//!
//! What stays as the content has it:
//!
//! - the database's own roles ([`Own`]): their rights are its App's
//!   migrations' business, and widen nothing for anybody else;
//! - roles K2 didn't make. Those, the bind role and the Supabase roles are
//!   listed in the answer;
//! - PUBLIC's use of K2's helpers, of extensions, and of functions that run
//!   as their caller.
//!
//! A `SECURITY DEFINER` function in a restored dump loses PUBLIC's EXECUTE,
//! and the database's own roles get it by name: a row policy that calls one
//! runs it as the role that reads, so without that an App's own reads fail
//! ("permission denied for function").

use super::groups::{self, Wanted};
use super::{
    active_row_by_name, cluster_of, pg_quote_ident, pg_quote_literal, privilege_sync_sql_from,
    su_psql, sync_grants_for, DbRow, OpsError, SyncGrant,
};
use crate::cluster::Cluster;
use crate::sysops::SystemOps;

const ROWS: [&str; 3] = ["-v", "ON_ERROR_STOP=1", "-tA"];

/// A role's or a database's name as Postgres keeps it: 63 bytes.
pub(super) fn pg_name(name: &str) -> String {
    let mut end = name.len().min(63);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    name[..end].to_string()
}
pub(super) fn agent_of(db: &str) -> String {
    pg_name(&format!("{db}_agent"))
}
pub(super) fn migrator_of(db: &str) -> String {
    pg_name(&format!("{db}_migrator"))
}
/// The Supabase layer's login for `db`.
fn authenticator_of(db: &str) -> Option<String> {
    k2_root_proto::k2_auth::authenticator_role(db)
}

fn text_array(names: &[String]) -> String {
    let lits: Vec<String> = names.iter().map(|n| pg_quote_literal(n)).collect();
    format!("ARRAY[{}]::pg_catalog.text[]", lits.join(", "))
}

/// The roles that are a database's own: the **one list** of them. They
/// belong to the workspace that owns the database, so their rights stay what
/// the content says. [`settle`] leaves them alone, gives them EXECUTE by name
/// where PUBLIC loses it, [`close`] shuts those that log in out, and the door
/// lets them back in. A new kind of such role is added in [`own_roles`].
pub(super) struct Own {
    /// By name: the database's login, and the Supabase layer's.
    names: Vec<String>,
    /// The Supabase layer's login. It comes back in only with the layer's
    /// setup done.
    layer: Option<String>,
    /// Its bind role. One with powers of Postgres's own isn't its own.
    bind: Option<String>,
}

pub(super) fn own_roles(row: &DbRow) -> Own {
    let layer = authenticator_of(&row.name);
    let names = std::iter::once(agent_of(&row.name)).chain(layer.clone()).collect();
    Own { names, layer, bind: row.bind_role.clone().filter(|b| groups::bind_name_ok(b).is_ok()) }
}

impl Own {
    /// The bind role, when there is one.
    pub(super) fn bind(&self) -> Option<&str> {
        self.bind.as_deref()
    }
    /// By name, as SQL literals.
    pub(super) fn literals(&self) -> Vec<String> {
        self.names.iter().chain(&self.bind).map(|n| pg_quote_literal(n)).collect()
    }
    /// SQL: is the role named by `n` one of them?
    pub(super) fn sql(&self, n: &str) -> String {
        let bind = self.bind.as_ref().map_or(String::new(), |b| {
            format!(" OR ({n} = {} AND NOT EXISTS ({}))", pg_quote_literal(b), groups::power_sql(b))
        });
        format!(
            "({n} = ANY ({}){bind} OR ({n} IN ('anon', 'authenticated', 'service_role') AND EXISTS (SELECT 1 FROM pg_catalog.pg_namespace lay WHERE lay.nspname = 'auth' AND pg_catalog.obj_description(lay.oid, 'pg_namespace') IN {})))",
            text_array(&self.names),
            k2_root_proto::k2_auth::auth_schema_marks_sql(),
        )
    }
}

/// SQL: is the role named by `n` one K2 makes? On record: every database's
/// own three (dropped ones too) and every App's. A dump can also name roles
/// this server has no record of: those by their exact shape, a workspace's
/// `ws_<uuid>_agent` (and its default database's other two) and a grant's
/// `…__ws_<10 hex digits>`.
pub(super) fn k2_role_sql(n: &str) -> Result<String, OpsError> {
    let h = k2_core::db::shared();
    let conn = h.lock();
    let read = |sql: &str| -> Result<Vec<String>, OpsError> {
        conn.prepare(sql)
            .and_then(|mut s| s.query_map([], |r| r.get::<_, String>(0))?.collect())
            .map_err(|e| OpsError::Engine(format!("read the records: {e}")))
    };
    let mut names: Vec<String> = Vec::new();
    for db in read("SELECT DISTINCT name FROM sql_databases")? {
        names.extend([agent_of(&db), migrator_of(&db)]);
        names.extend(authenticator_of(&db));
    }
    for r in read("SELECT DISTINCT group_role FROM app_db_connections UNION SELECT login_role FROM app_db_connections")? {
        names.push(pg_name(&r));
    }
    names.sort();
    names.dedup();
    Ok(format!(
        "({n} ~ '^ws_[0-9a-f]{{8}}(_[0-9a-f]{{4}}){{3}}_[0-9a-f]{{12}}_(agent|migrator|authenticator)$' OR {n} ~ '__ws_[0-9a-f]{{10}}$' OR {n} = ANY ({}))",
        text_array(&names)
    ))
}

/// The functions K2 installs in schemas `k2` and `auth`, by name.
fn k2_functions() -> Vec<String> {
    let all = [super::ensure_k2_helpers_sql(), k2_root_proto::k2_auth::auth_schema_sql("x", "x_authenticator").unwrap_or_default()].concat();
    let mut names: Vec<String> = Vec::new();
    for at in ["FUNCTION k2.", "FUNCTION auth."] {
        for rest in all.split(at).skip(1) {
            let name: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            names.push(format!("{}{name}", at.trim_start_matches("FUNCTION ")));
        }
    }
    names.sort();
    names.dedup();
    names
}

/// SQL: is the schema `n` one K2 made (its own, or the Supabase layer's
/// `auth`, by its mark)?
pub(super) fn k2_schema_sql() -> String {
    format!(
        "(\
         n.nspname = 'k2' OR (n.nspname = 'auth' AND pg_catalog.obj_description(n.oid, 'pg_namespace') IN {}))",
        k2_root_proto::k2_auth::auth_schema_marks_sql()
    )
}

/// SQL: every object of the database with rights written on it, as
/// `(what, owner, acl, pub)`. `what` is the object as GRANT names it; `pub`
/// what PUBLIC loses there (NULL: nothing, as in a new database). The
/// database itself is there without any too: then PUBLIC may connect.
pub(super) fn objects_sql() -> String {
    let ours = k2_schema_sql();
    let user = "n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname NOT LIKE 'pg\\_toast%' AND n.nspname NOT LIKE 'pg\\_temp\\_%'";
    let ext = |class: &str, oid: &str| format!("EXISTS (SELECT 1 FROM pg_catalog.pg_depend e WHERE e.classid = 'pg_catalog.{class}'::pg_catalog.regclass AND e.objid = {oid} AND e.deptype = 'e')");
    let rel = "pg_catalog.format('%s %I.%I', CASE WHEN c.relkind = 'S' THEN 'SEQUENCE' ELSE 'TABLE' END, n.nspname, c.relname)";
    let rel_pub = format!("CASE WHEN {ours} OR {} THEN NULL ELSE 'ALL' END", ext("pg_class", "c.oid"));
    format!(
        "SELECT {rel} AS what, c.relowner AS owner, c.relacl AS acl, {rel_pub} AS pub\n\
           FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace WHERE c.relacl IS NOT NULL AND {user}\n\
         UNION ALL SELECT {rel}, c.relowner, t.attacl, {rel_pub}\n\
           FROM pg_catalog.pg_attribute t JOIN pg_catalog.pg_class c ON c.oid = t.attrelid JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace WHERE t.attacl IS NOT NULL AND {user}\n\
         UNION ALL SELECT pg_catalog.format('SCHEMA %I', n.nspname), n.nspowner, n.nspacl,\n\
             CASE WHEN {ours} THEN NULL WHEN n.nspname = 'public' OR EXISTS (SELECT 1 FROM pg_catalog.pg_proc p WHERE p.pronamespace = n.oid AND {ext_proc}) THEN 'CREATE' ELSE 'ALL' END\n\
           FROM pg_catalog.pg_namespace n WHERE n.nspacl IS NOT NULL AND {user}\n\
         UNION ALL SELECT 'ROUTINE ' OPERATOR(pg_catalog.||) p.oid::pg_catalog.regprocedure::pg_catalog.text, p.proowner, p.proacl, NULL\n\
           FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace WHERE p.proacl IS NOT NULL AND {user}\n\
         UNION ALL SELECT pg_catalog.format('TYPE %I.%I', n.nspname, y.typname), y.typowner, y.typacl, NULL\n\
           FROM pg_catalog.pg_type y JOIN pg_catalog.pg_namespace n ON n.oid = y.typnamespace WHERE y.typacl IS NOT NULL AND {user}\n\
         UNION ALL SELECT pg_catalog.format('LANGUAGE %I', l.lanname), l.lanowner, l.lanacl, NULL FROM pg_catalog.pg_language l WHERE l.lanacl IS NOT NULL\n\
         UNION ALL SELECT pg_catalog.format('FOREIGN DATA WRAPPER %I', w.fdwname), w.fdwowner, w.fdwacl, NULL FROM pg_catalog.pg_foreign_data_wrapper w WHERE w.fdwacl IS NOT NULL\n\
         UNION ALL SELECT pg_catalog.format('FOREIGN SERVER %I', s.srvname), s.srvowner, s.srvacl, NULL FROM pg_catalog.pg_foreign_server s WHERE s.srvacl IS NOT NULL\n\
         UNION ALL SELECT pg_catalog.format('LARGE OBJECT %s', o.oid), o.lomowner, o.lomacl, 'ALL' FROM pg_catalog.pg_largeobject_metadata o WHERE o.lomacl IS NOT NULL\n\
         UNION ALL SELECT pg_catalog.format('DATABASE %I', d.datname), d.datdba, coalesce(d.datacl, pg_catalog.acldefault('d', d.datdba)), 'CREATE, CONNECT' FROM pg_catalog.pg_database d WHERE d.datname = pg_catalog.current_database()",
        ext_proc = ext("pg_proc", "p.oid"),
    )
}

/// Which roles lose everything they have on the database first.
pub(super) enum Strip {
    Nothing,
    /// These, and not their place in the database's door.
    Roles(Vec<String>),
    /// These, and the door.
    Out(Vec<String>),
    /// Every role K2 makes but the database's own, and PUBLIC. `dump`: the
    /// content came from a file, so its SECURITY DEFINER functions close.
    All { dump: bool },
}

/// A right one of those roles passed on to another (`WITH GRANT OPTION`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PassedOn {
    /// It stops the step, as Postgres says it: someone else would lose it
    /// without a word (`db grant`, `db revoke`).
    Refused,
    /// Whoever has it keeps it, from the owner now (a start).
    Stays,
    /// It goes with the one it came from (a restore, a switch).
    Goes,
}

/// The `DO` block that takes rights away. It ends with a look: a right it
/// couldn't take is an error, and the whole step is undone.
pub(super) fn strip_sql(db: &str, own: &Own, strip: &Strip, passed_on: PassedOn) -> Result<String, OpsError> {
    let stay = format!("r.rolname <> {} AND NOT {}", pg_quote_literal(&migrator_of(db)), own.sql("r.rolname"));
    let (who, public, door, definers) = match strip {
        Strip::Nothing => return Ok(String::new()),
        Strip::Roles(r) | Strip::Out(r) => {
            let r: Vec<String> = r.iter().map(|r| pg_name(r)).collect();
            (format!("{stay} AND r.rolname = ANY ({})", text_array(&r)), false, matches!(strip, Strip::Out(_)), false)
        }
        Strip::All { dump } => {
            // Only roles Postgres has something on record for here.
            let here = "EXISTS (SELECT 1 FROM pg_catalog.pg_shdepend s, pg_catalog.pg_database d WHERE d.datname = pg_catalog.current_database()\n\
                 AND s.refclassid = 'pg_catalog.pg_authid'::pg_catalog.regclass AND s.refobjid = r.oid\n\
                 AND (s.dbid = d.oid OR (s.dbid = 0 AND s.classid = 'pg_catalog.pg_database'::pg_catalog.regclass AND s.objid = d.oid)))";
            // The bind role is here only when it isn't the database's own.
            let bind = own.bind().map_or(String::new(), |b| format!(" OR r.rolname = {}", pg_quote_literal(b)));
            (format!("{stay} AND ({}{bind}) AND {here}", k2_role_sql("r.rolname")?), true, true, *dump)
        }
    };
    let objects = objects_sql();
    let end = if passed_on == PassedOn::Refused { "" } else { " CASCADE" };
    let on_door = if door { "" } else { " AND o.what NOT LIKE 'DATABASE %'" };
    let definers = if definers { definers_sql(own) } else { String::new() };
    Ok(format!(
        "DO $k2settle$\n\
         DECLARE\n\
           gone pg_catalog.oid[] := (SELECT coalesce(pg_catalog.array_agg(r.oid), '{{}}') FROM pg_catalog.pg_roles r WHERE NOT r.rolsuper AND {who});\n\
           it record;\n\
           whom pg_catalog.text;\n\
           onto pg_catalog.text;\n\
         BEGIN\n\
           CREATE TEMP TABLE k2_taken (who pg_catalog.oid) ON COMMIT PRESERVE ROWS;\n\
           FOR it IN\n\
             SELECT DISTINCT o.what, o.owner, a.grantee, a.grantor, CASE WHEN a.grantee = 0 THEN o.pub ELSE 'ALL' END AS lost\n\
             FROM ({objects}) o CROSS JOIN LATERAL pg_catalog.aclexplode(o.acl) a\n\
             WHERE (a.grantee = ANY (gone) OR ({public} AND a.grantee = 0 AND (o.pub = 'ALL' OR a.privilege_type = ANY (pg_catalog.string_to_array(o.pub, ', '))))){on_door}\n\
           LOOP\n\
             whom := CASE WHEN it.grantee = 0 THEN 'PUBLIC' ELSE pg_catalog.quote_ident(pg_catalog.pg_get_userbyid(it.grantee)) END;\n\
             BEGIN\n\
               -- A right is taken by who gave it: the owner, or a role that passed it on.\n\
               IF it.grantor <> it.owner THEN EXECUTE pg_catalog.format('SET LOCAL ROLE %I', pg_catalog.pg_get_userbyid(it.grantor)); END IF;\n\
               EXECUTE pg_catalog.format('REVOKE %s ON %s FROM %s{end}', it.lost, it.what, whom);\n\
             EXCEPTION WHEN insufficient_privilege THEN NULL; -- gone with the one it came from; looked at below\n\
             END;\n\
             SET LOCAL ROLE NONE;\n\
             INSERT INTO pg_temp.k2_taken VALUES (it.grantee);\n\
           END LOOP;\n\
           FOR it IN\n\
             SELECT DISTINCT pg_catalog.pg_get_userbyid(d.defaclrole) AS maker, n.nspname AS sch, a.grantee,\n\
               CASE d.defaclobjtype WHEN 'r' THEN 'TABLES' WHEN 'S' THEN 'SEQUENCES' WHEN 'f' THEN 'FUNCTIONS' WHEN 'T' THEN 'TYPES' WHEN 'n' THEN 'SCHEMAS' ELSE 'LARGE OBJECTS' END AS kind\n\
             FROM pg_catalog.pg_default_acl d LEFT JOIN pg_catalog.pg_namespace n ON n.oid = d.defaclnamespace CROSS JOIN LATERAL pg_catalog.aclexplode(d.defaclacl) a\n\
             WHERE a.grantee = ANY (gone) OR ({public} AND a.grantee = 0 AND d.defaclobjtype NOT IN ('f', 'T'))\n\
           LOOP\n\
             EXECUTE pg_catalog.format('ALTER DEFAULT PRIVILEGES FOR ROLE %I %s REVOKE ALL ON %s FROM %s', it.maker,\n\
               CASE WHEN it.sch IS NULL THEN '' ELSE pg_catalog.format('IN SCHEMA %I', it.sch) END, it.kind,\n\
               CASE WHEN it.grantee = 0 THEN 'PUBLIC' ELSE pg_catalog.quote_ident(pg_catalog.pg_get_userbyid(it.grantee)) END);\n\
             INSERT INTO pg_temp.k2_taken VALUES (it.grantee);\n\
           END LOOP;\n\
         {definers}\
           SELECT pg_catalog.string_agg(DISTINCT pg_catalog.format('%s on %s', CASE WHEN a.grantee = 0 THEN 'PUBLIC' ELSE pg_catalog.pg_get_userbyid(a.grantee)::pg_catalog.text END, o.what), '; ') INTO whom\n\
             FROM ({objects}) o CROSS JOIN LATERAL pg_catalog.aclexplode(o.acl) a\n\
             WHERE (a.grantee = ANY (gone) OR ({public} AND a.grantee = 0 AND (o.pub = 'ALL' OR a.privilege_type = ANY (pg_catalog.string_to_array(o.pub, ', '))))){on_door};\n\
           IF whom IS NOT NULL THEN RAISE EXCEPTION 'rights that could not be taken away: %', whom; END IF;\n\
         END\n\
         $k2settle$;\n"
    ))
}

/// Inside [`strip_sql`]'s block: SECURITY DEFINER functions PUBLIC may run,
/// but K2's, an extension's, and triggers (nobody calls those).
fn definers_sql(own: &Own) -> String {
    format!(
        "  CREATE TEMP TABLE k2_closed (sig pg_catalog.text) ON COMMIT PRESERVE ROWS;\n\
           FOR it IN\n\
             SELECT p.oid::pg_catalog.regprocedure::pg_catalog.text AS sig FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace\n\
             WHERE p.prosecdef AND n.nspname NOT IN ('pg_catalog', 'information_schema') AND p.prorettype NOT IN ('pg_catalog.trigger'::pg_catalog.regtype, 'pg_catalog.event_trigger'::pg_catalog.regtype)\n\
             AND pg_catalog.format('%s.%s', n.nspname, p.proname) <> ALL ({ours})\n\
             AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_depend e WHERE e.classid = 'pg_catalog.pg_proc'::pg_catalog.regclass AND e.objid = p.oid AND e.deptype = 'e')\n\
             AND EXISTS (SELECT 1 FROM pg_catalog.aclexplode(coalesce(p.proacl, pg_catalog.acldefault('f', p.proowner))) a WHERE a.grantee = 0)\n\
             ORDER BY 1\n\
           LOOP\n\
             EXECUTE pg_catalog.format('REVOKE EXECUTE ON ROUTINE %s FROM PUBLIC CASCADE', it.sig);\n\
             FOR onto IN SELECT q.rolname FROM pg_catalog.pg_roles q WHERE {own}\n\
             LOOP\n\
               EXECUTE pg_catalog.format('GRANT EXECUTE ON ROUTINE %s TO %I', it.sig, onto);\n\
             END LOOP;\n\
             INSERT INTO pg_temp.k2_closed VALUES (it.sig);\n\
           END LOOP;\n",
        ours = text_array(&k2_functions()),
        own = own.sql("q.rolname"),
    )
}

/// CONNECT for exactly those the records let in: the database's own roles
/// that log in, and (`all`) each workspace it is shared with and each App
/// connected to it. Without `all`, after a setup that failed: its own roles
/// but the Supabase layer's, and the owner's own Apps.
fn door_sql(db: &str, w: &Wanted, all: bool) -> String {
    let agent = agent_of(db);
    let layer = pg_quote_literal(w.own.layer.as_deref().unwrap_or_default());
    let mut names: Vec<String> = Vec::new();
    if all {
        names.extend(w.shared.iter().map(|(_, login)| pg_name(login)));
    }
    names.extend(w.apps.iter().filter(|a| a.from.as_deref().is_some_and(|f| all || f == agent)).map(|a| pg_name(&a.group)));
    format!(
        "DO $k2door$ DECLARE it record; BEGIN\n\
         FOR it IN SELECT q.rolname FROM pg_catalog.pg_roles q WHERE q.rolname = ANY ({names}) OR (q.rolcanlogin AND {own}{but}) LOOP\n\
         EXECUTE pg_catalog.format('GRANT CONNECT ON DATABASE %I TO %I', {db}, it.rolname);\n\
         END LOOP; END $k2door$;\n",
        names = text_array(&names),
        own = w.own.sql("q.rolname"),
        but = if all { String::new() } else { format!(" AND q.rolname <> {layer}") },
        db = pg_quote_literal(db),
    )
}

/// What [`set`] is asked to do beyond the records.
pub(super) struct How<'a> {
    pub strip: Strip,
    pub passed_on: PassedOn,
    /// Let the recorded ones in at the end.
    pub open: bool,
    /// A limit on a table that isn't there gives nothing there and is
    /// said, instead of failing the rest.
    pub missing_ok: bool,
    /// Roles without a grant the sweep of `public` leaves alone this time.
    pub spare: &'a [String],
    /// Postgres's `lock_timeout`: a busy database says no soon.
    pub lock_timeout: &'a str,
}

/// What the answer to a restore or a switch says about it.
#[derive(Default, Debug)]
pub(crate) struct Said {
    /// Role, what, rights, on how many, the first few.
    kept: Vec<(String, String, String, String, String)>,
    closed: Vec<String>,
    /// Grant's role, table.
    missing: Vec<(String, String)>,
    /// Roles without a grant on record the content had rights for.
    taken: Vec<String>,
}

/// Set `row`'s database on `cl` to `grants` (the records, or what is about
/// to be on record), in one transaction as the superuser.
pub(super) fn set(
    ops: &dyn SystemOps,
    row: &DbRow,
    cl: &Cluster,
    w: &Wanted,
    grants: &[SyncGrant],
    how: &How<'_>,
) -> Result<Said, OpsError> {
    for make in groups::creates(&row.name, w) {
        super::refuse_dangerous_role_sql_compat(&make)?;
    }
    let sql = set_sql(row, w, grants, how)?;
    let out = su_psql(ops, cl, &row.name, &ROWS, Some(sql.as_bytes()))?;
    crate::stale_sweep::log_swept(&row.name, &out);
    Ok(read_said(&out))
}

fn set_sql(row: &DbRow, w: &Wanted, grants: &[SyncGrant], how: &How<'_>) -> Result<String, OpsError> {
    let db = &row.name;
    let all = matches!(how.strip, Strip::All { .. });
    let hand_on = match &how.strip {
        Strip::Roles(r) | Strip::Out(r) if how.passed_on == PassedOn::Stays => {
            let each: String = r.iter().map(|r| groups::hand_on_sql(r)).collect();
            format!("SET LOCAL ROLE {};\n{each}SET LOCAL ROLE NONE;\n", pg_quote_ident(&migrator_of(db)))
        }
        _ => String::new(),
    };
    let k2 = if all { Some(k2_role_sql("pg_catalog.pg_get_userbyid(x.member)")?) } else { None };
    Ok(format!(
        "BEGIN;\nSET LOCAL lock_timeout = {lock};\n\
         {make}{strip}{join}SET LOCAL ROLE {mig};\n{sync}\nSET LOCAL ROLE NONE;\n{leave}{door}COMMIT;\n{report}",
        lock = pg_quote_literal(how.lock_timeout),
        make = groups::creates(db, w).concat(),
        strip = hand_on + &strip_sql(db, &w.own, &how.strip, how.passed_on)?,
        join = groups::join_sql(db, w),
        mig = pg_quote_ident(&migrator_of(db)),
        sync = privilege_sync_sql_from(db, grants, how.missing_ok, how.spare),
        leave = groups::leave_sql(db, w, k2.as_deref()),
        door = if how.open { door_sql(db, w, true) } else { String::new() },
        report = if all { report_sql(db, w, grants, how)? } else { String::new() },
    ))
}

/// The lines [`read_said`] reads, after the transaction.
fn report_sql(db: &str, w: &Wanted, grants: &[SyncGrant], how: &How<'_>) -> Result<String, OpsError> {
    let own: Vec<String> = w.own.names.iter().cloned().chain([migrator_of(db)]).collect();
    let objects = objects_sql();
    let mut s = format!(
        "SELECT pg_catalog.concat_ws(E'\\t', 'k2kept', x.who, x.kind, x.privs, x.n, x.few) FROM (\n\
           SELECT y.who, y.kind, y.privs, pg_catalog.count(*) AS n, pg_catalog.array_to_string((pg_catalog.array_agg(y.name ORDER BY y.name))[1:5], ', ') AS few FROM (\n\
             SELECT pg_catalog.pg_get_userbyid(a.grantee)::pg_catalog.text AS who, pg_catalog.lower(pg_catalog.split_part(o.what, ' ', 1)) AS kind, pg_catalog.substr(o.what, pg_catalog.strpos(o.what, ' ') + 1) AS name,\n\
               pg_catalog.string_agg(DISTINCT a.privilege_type, ', ' ORDER BY a.privilege_type) AS privs\n\
             FROM ({objects}) o CROSS JOIN LATERAL pg_catalog.aclexplode(o.acl) a JOIN pg_catalog.pg_roles r ON r.oid = a.grantee\n\
             WHERE NOT r.rolsuper AND a.grantee <> o.owner AND r.rolname NOT LIKE 'pg\\_%' AND r.rolname <> ALL ({own}) AND NOT {k2}\n\
               AND o.what !~ '^[A-Z]+ (k2|auth)\\.' AND o.what !~ '^SCHEMA (k2|auth)$'\n\
             GROUP BY 1, 2, 3) y GROUP BY 1, 2, 3 ORDER BY 1, 2, 3 LIMIT 200) x;\n",
        own = text_array(&own),
        k2 = k2_role_sql("r.rolname")?,
    );
    s.push_str(&format!(
        "SELECT DISTINCT pg_catalog.concat('k2taken', E'\\t', CASE WHEN t.who = 0 THEN 'PUBLIC' ELSE pg_catalog.pg_get_userbyid(t.who)::pg_catalog.text END) FROM pg_temp.k2_taken t WHERE t.who = 0 OR pg_catalog.pg_get_userbyid(t.who) <> ALL ({}) ORDER BY 1;\n",
        text_array(&groups::recorded_roles(db, w))
    ));
    if matches!(how.strip, Strip::All { dump: true }) {
        s.push_str("SELECT 'k2closed' OPERATOR(pg_catalog.||) E'\\t' OPERATOR(pg_catalog.||) sig FROM pg_temp.k2_closed ORDER BY 1;\n");
    }
    let limits: Vec<String> = grants
        .iter()
        .flat_map(|g| g.relations.iter().map(move |(sch, rel)| format!("({}, {}, {})", pg_quote_literal(&g.role), pg_quote_literal(sch), pg_quote_literal(rel))))
        .collect();
    if how.missing_ok && !limits.is_empty() {
        s.push_str(&format!(
            "SELECT pg_catalog.concat_ws(E'\\t', 'k2missing', v.g, pg_catalog.concat(v.s, '.', v.t)) FROM (VALUES {}) v(g, s, t) WHERE pg_catalog.to_regclass(pg_catalog.format('%I.%I', v.s, v.t)) IS NULL ORDER BY 1;\n",
            limits.join(", ")
        ));
    }
    Ok(s)
}

fn read_said(out: &str) -> Said {
    let mut said = Said::default();
    for line in out.lines() {
        let f: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
        match f[..] {
            ["k2kept", who, kind, privs, n, some] => said.kept.push((who.into(), kind.into(), privs.into(), n.into(), some.into())),
            ["k2closed", sig] => said.closed.push(sig.into()),
            ["k2missing", role, rel] => said.missing.push((role.into(), rel.into())),
            ["k2taken", role] => said.taken.push(role.into()),
            _ => {}
        }
    }
    said
}

impl Said {
    /// The answer's fields and its notes, one line each.
    pub(crate) fn tell(&self, row: &DbRow, v: &mut serde_json::Value) -> Vec<String> {
        let mut notes = Vec::new();
        if !self.kept.is_empty() {
            v["rightsKept"] = self
                .kept
                .iter()
                .map(|(role, on, rights, count, some)| serde_json::json!({"role": role, "on": on, "rights": rights, "count": count.parse::<u64>().unwrap_or(0), "first": some}))
                .collect();
            let mut roles: Vec<&str> = self.kept.iter().map(|k| k.0.as_str()).collect();
            roles.dedup();
            for role in roles {
                let what: Vec<String> = self.kept.iter().filter(|k| k.0 == role).map(|(_, on, rights, n, some)| format!("{rights} on {n} {on}(s): {some}")).collect();
                notes.push(format!("role {role} keeps the rights the restored content gives it ({})", what.join("; ")));
            }
        }
        if !self.closed.is_empty() {
            let grant = |sig: &str| format!("GRANT EXECUTE ON FUNCTION {sig} TO PUBLIC;");
            v["functionsClosed"] = self.closed.iter().map(|sig| serde_json::json!({"function": sig, "grant": grant(sig)})).collect();
            let shown: Vec<String> = self.closed.iter().take(10).map(|s| grant(s)).collect();
            let more = self.closed.len().saturating_sub(10);
            notes.push(format!(
                "{} function(s) run with their owner's rights (SECURITY DEFINER): not for everyone any more, only for this database's own roles. To open one to everyone again, in a migration: {}{}",
                self.closed.len(),
                shown.join(" "),
                if more > 0 { format!(" (and {more} more in --json)") } else { String::new() }
            ));
        }
        if !self.taken.is_empty() {
            let who = groups::names_of(row, &self.taken);
            v["notBroughtBack"] = serde_json::json!(who);
            notes.push(format!("the content also had rights for {}: not brought back, only grants on record count", who.join(", ")));
        }
        if !self.missing.is_empty() {
            let of = |role: &str| {
                let h = k2_core::db::shared();
                let conn = h.lock();
                super::grants_for(&conn, &row.id)
                    .into_iter()
                    .find(|g| groups::group_role(&row.name, &g.project_id) == role)
                    .and_then(|g| super::project_name(&conn, &g.project_id))
                    .unwrap_or_else(|| role.to_string())
            };
            v["limitsMissing"] = self.missing.iter().map(|(role, rel)| serde_json::json!({"workspace": of(role), "relation": rel})).collect();
            for (role, rel) in &self.missing {
                notes.push(format!("workspace {} is limited to {rel}, which this database doesn't have now: nothing there until it does", of(role)));
            }
        }
        notes
    }
}

/// After a restore, a switch or the way back: everything in `row`'s
/// database on `cl` as the records say, whatever is there, and (`open`) the
/// recorded ones let in.
pub(crate) fn settle(ops: &dyn SystemOps, row: &DbRow, cl: &Cluster, dump: bool, open: bool) -> Result<Said, OpsError> {
    let w = groups::wanted(row, None)?;
    let grants = {
        let h = k2_core::db::shared();
        let conn = h.lock();
        sync_grants_for(&conn, &row.id)?
    };
    set(ops, row, cl, &w, &grants, &How { strip: Strip::All { dump }, passed_on: PassedOn::Goes, open, missing_ok: true, spare: &[], lock_timeout: "30s" })
}

/// Nobody but the migrator comes in from here on: CONNECT goes from PUBLIC,
/// the database's own roles and every other role K2 makes, and the sessions
/// of those without it end.
pub(super) fn close(ops: &dyn SystemOps, row: &DbRow, cl: &Cluster) -> Result<(), OpsError> {
    let who = "pg_catalog.pg_get_userbyid(a.grantee)::pg_catalog.text";
    let sql = format!(
        "DO $k2door$ DECLARE it record; BEGIN\n\
         FOR it IN SELECT DISTINCT a.grantee, a.grantor, d.datdba, pg_catalog.pg_get_userbyid(a.grantee) AS n FROM pg_catalog.pg_database d CROSS JOIN LATERAL pg_catalog.aclexplode(coalesce(d.datacl, pg_catalog.acldefault('d', d.datdba))) a\n\
           WHERE d.datname = {dl} AND a.privilege_type = 'CONNECT' AND a.grantee <> d.datdba AND (a.grantee = 0 OR {own} OR {k2}) LOOP\n\
           IF it.grantor <> it.datdba THEN EXECUTE pg_catalog.format('SET LOCAL ROLE %I', pg_catalog.pg_get_userbyid(it.grantor)); END IF;\n\
           EXECUTE pg_catalog.format('REVOKE CONNECT ON DATABASE %I FROM %s CASCADE', {dl}, CASE WHEN it.grantee = 0 THEN 'PUBLIC' ELSE pg_catalog.quote_ident(it.n) END);\n\
           SET LOCAL ROLE NONE;\n\
         END LOOP; END $k2door$;\n\
         SELECT count(pg_catalog.pg_terminate_backend(s.pid)) FROM pg_catalog.pg_stat_activity s JOIN pg_catalog.pg_roles r ON r.oid = s.usesysid\n\
           WHERE s.datname = {dl} AND s.pid <> pg_catalog.pg_backend_pid() AND NOT r.rolsuper AND NOT pg_catalog.has_database_privilege(r.oid, s.datid, 'CONNECT');\n",
        dl = pg_quote_literal(&row.name),
        own = own_roles(row).sql(who),
        k2 = k2_role_sql(who)?,
    );
    su_psql(ops, cl, "postgres", &ROWS, Some(sql.as_bytes()))?;
    Ok(())
}

/// The step failed: the database's own login and its owner's Apps come
/// back in, nobody else.
fn open_own(ops: &dyn SystemOps, row: &DbRow, cl: &Cluster) -> Result<(), OpsError> {
    let sql = door_sql(&row.name, &groups::wanted(row, None)?, false);
    su_psql(ops, cl, "postgres", &ROWS, Some(sql.as_bytes()))?;
    Ok(())
}

/// A grant that could not be recorded: what the records say is set again, or
/// (`previous_existed` false) everything is taken back.
pub(super) fn restore_previous_privileges(ops: &dyn SystemOps, row: &DbRow, project_id: &str, previous_existed: bool) -> Result<(), OpsError> {
    if !previous_existed {
        return groups::take_back(ops, row, project_id);
    }
    let grants = sync_grants_for(&k2_core::db::shared().lock(), &row.id)?;
    set_anew(ops, row, project_id, &grants, None)
}

/// `project_id`'s rights on `row`'s database taken away whole, then
/// `grants` set, in one transaction: a narrower grant is what it says,
/// whatever was there, and a failure leaves what was.
pub(super) fn set_anew(ops: &dyn SystemOps, row: &DbRow, project_id: &str, grants: &[SyncGrant], joining: Option<&str>) -> Result<(), OpsError> {
    let w = groups::wanted(row, joining)?;
    let cl = cluster_of(&row.name)?;
    let roles = vec![groups::login_of(&row.name, project_id), groups::group_role(&row.name, project_id)];
    let how = How {
        strip: Strip::Roles(roles.clone()),
        passed_on: PassedOn::Refused,
        open: false,
        missing_ok: false,
        spare: &[],
        lock_timeout: "10s",
    };
    set(ops, row, &cl, &w, grants, &how).map(|_| ()).map_err(|e| super::owner_tables::passed_on(ops, &cl, &row.name, &roles, e))
}

/// A row policy on a table the grant covers may call a function its role
/// can't run: Postgres then refuses every read of that table. One line with
/// the GRANT that is missing. The grant stands whatever comes of this.
pub(super) fn policy_functions_note(ops: &dyn SystemOps, row: &DbRow, role: &str) -> Option<String> {
    let sql = format!(
        "SELECT DISTINCT 'k2needs' OPERATOR(pg_catalog.||) E'\\t' OPERATOR(pg_catalog.||) f.oid::pg_catalog.regprocedure::pg_catalog.text FROM pg_catalog.pg_roles r, pg_catalog.pg_policy p\n\
         JOIN pg_catalog.pg_depend d ON d.classid = 'pg_catalog.pg_policy'::pg_catalog.regclass AND d.objid = p.oid AND d.refclassid = 'pg_catalog.pg_proc'::pg_catalog.regclass\n\
         JOIN pg_catalog.pg_proc f ON f.oid = d.refobjid\n\
         WHERE r.rolname = {} AND pg_catalog.has_table_privilege(r.oid, p.polrelid, 'SELECT, INSERT, UPDATE, DELETE') AND NOT pg_catalog.has_function_privilege(r.oid, f.oid, 'EXECUTE') ORDER BY 1;",
        pg_quote_literal(role)
    );
    let out = cluster_of(&row.name).and_then(|cl| su_psql(ops, &cl, &row.name, &["-v", "ON_ERROR_STOP=1", "-tA"], Some(sql.as_bytes())));
    let out = out.map_err(|e| eprintln!("[db] {}: policies' functions weren't checked: {}", row.name, e.hint())).ok()?;
    let grants: Vec<String> = out
        .lines()
        .filter_map(|l| l.trim().strip_prefix("k2needs\t"))
        .map(|f| format!("GRANT EXECUTE ON FUNCTION {f} TO {};", pg_quote_ident(role)))
        .collect();
    (!grants.is_empty()).then(|| {
        format!("a table's row policy calls a function this workspace may not run, so it can't read that table yet. In a migration of {}: {}", row.name, grants.join(" "))
    })
}

// ── databases that still wait for it ────────────────────────────────────

/// One `app_settings` row: the databases closed to others until the
/// records are set, `{id: {name, why, dump, since}}`. Written before a
/// restore's first step, so a daemon that stops half way goes on with it.
const KEY: &str = "db_grants_pending_v1";

type Waiting = serde_json::Map<String, serde_json::Value>;

/// The map, and `change` on it: written back in the same hold of the lock
/// when `change` answers true.
fn waiting(change: impl FnOnce(&mut Waiting) -> bool) -> Result<Waiting, OpsError> {
    use rusqlite::OptionalExtension as _;
    let h = k2_core::db::shared();
    let conn = h.lock();
    let had: Option<String> = conn
        .query_row("SELECT value FROM app_settings WHERE key = ?1", [KEY], |r| r.get(0))
        .optional()
        .map_err(|e| OpsError::Engine(format!("read {KEY}: {e}")))?;
    let mut m: Waiting = match had {
        None => Waiting::new(),
        Some(v) => serde_json::from_str(&v).map_err(|e| OpsError::Engine(format!("read {KEY}: {e}")))?,
    };
    if change(&mut m) {
        let v = serde_json::Value::Object(m.clone()).to_string();
        conn.execute("INSERT OR REPLACE INTO app_settings (key, value) VALUES (?1, ?2)", [KEY, &v])
            .map_err(|e| OpsError::Engine(format!("write {KEY}: {e}")))?;
    }
    Ok(m)
}

fn mark(row: &DbRow, why: &str, dump: bool) -> Result<(), OpsError> {
    let v = serde_json::json!({"name": row.name, "why": why, "dump": dump, "since": super::now_secs()});
    waiting(|m| {
        m.insert(row.id.clone(), v);
        true
    })
    .map(|_| ())
}

pub(crate) fn unmark(id: &str) -> Result<(), OpsError> {
    waiting(|m| m.remove(id).is_some()).map(|_| ())
}

/// Why `id` waits and whether a dump brought its content. A record that
/// can't be read is an error: the database may be one that waits.
pub(super) fn waits(id: &str) -> Result<Option<(String, bool)>, OpsError> {
    Ok(waiting(|_| false)?.get(id).map(|v| (v["why"].as_str().unwrap_or("").to_string(), v["dump"].as_bool().unwrap_or(true))))
}

const STOPPED: &str = "a restore was interrupted";

/// Before a restore's first step: on record as waiting, then closed.
pub(super) fn begin(ops: &dyn SystemOps, row: &DbRow, cl: &Cluster) -> Result<(), OpsError> {
    mark(row, STOPPED, true)?;
    close(ops, row, cl).map_err(|e| {
        // Nothing was restored: as it was.
        let back = settle(ops, row, cl, false, true).map(|_| ()).and_then(|()| unmark(&row.id));
        OpsError::Engine(match back {
            Ok(()) => format!("{} couldn't be closed for the restore, so nothing was restored: {}", row.name, e.hint()),
            Err(b) => format!("{} couldn't be closed for the restore, so nothing was restored: {}; and it isn't open to others yet: {}", row.name, e.hint(), b.hint()),
        })
    })
}

/// After a restore, whatever came of it: K2's setup, the records, then the
/// door. When one fails, others stay out until a later try succeeds
/// ([`retry`]: at each start, every hour, and before the next change to who
/// may use it); the owner hears at once, the caller in this error.
pub(super) fn finish(ops: &dyn SystemOps, row: &DbRow, cl: &Cluster, dump: bool) -> Result<Said, OpsError> {
    // Each runs whatever the other did; the door opens only after both.
    let ensured = super::ensure_k2_helpers_on(ops, &row.name, cl);
    let set = settle(ops, row, cl, dump, ensured.is_ok());
    match (ensured, set) {
        (Ok(()), Ok(said)) => {
            unmark(&row.id)?;
            Ok(said)
        }
        (ensured, set) => {
            let new = waits(&row.id).ok().flatten().is_none_or(|(why, _)| why == STOPPED);
            let why: Vec<String> = [ensured.err(), set.err()].iter().flatten().map(|e| e.hint().to_string()).collect();
            let why = why.join("; ");
            let mut words = format!(
                "{} is closed to the workspaces and Apps it is shared with: who may use it couldn't be set after its content came back ({why}). Its own login works. {} tries again every hour and at each start, and at the next {} db grant, revoke or migrate.",
                row.name,
                k2_core::brand::PRODUCT_NAME,
                k2_core::brand::CLI_NAME,
            );
            if let Err(m) = mark(row, &why, dump) {
                words.push_str(&format!(" The note to try again couldn't be kept ({}).", m.hint()));
            }
            // Closed again first: what came back may have let others in.
            if let Err(o) = close(ops, row, cl).and_then(|()| open_own(ops, row, cl)) {
                words.push_str(&format!(" Its own login couldn't be let in either ({}).", o.hint()));
            }
            if new {
                crate::host::get().file_owner_notice("A database is closed to those it is shared with", &words);
                crate::host::get().tell_workspace(&row.project_id, &words);
            }
            Err(OpsError::Engine(words))
        }
    }
}

/// Before a change to who may use `row`'s database: when it still waits,
/// finish that first. An error when that can't be done now.
pub(super) fn first(ops: &dyn SystemOps, row: &DbRow) -> Result<(), OpsError> {
    if waits(&row.id)?.is_none() {
        return Ok(());
    }
    let _busy = crate::switch::DbBusy::take(&row.name)
        .map_err(|_| OpsError::NotReady(format!("a restore or a switch of {} is running: try again when it is done", row.name)))?;
    try_again(ops, row).map(|_| ())
}

fn try_again(ops: &dyn SystemOps, row: &DbRow) -> Result<(), OpsError> {
    let Some((_, dump)) = waits(&row.id)? else { return Ok(()) };
    finish(ops, row, &cluster_of(&row.name)?, dump)?;
    let words = format!("{} is open again to the workspaces and Apps it is shared with: who may use it is set as the records say.", row.name);
    crate::host::get().file_owner_notice("A database is shared again", &words);
    crate::host::get().tell_workspace(&row.project_id, &words);
    Ok(())
}

/// Every database that still waits, tried again. A line for each.
pub fn retry(ops: &dyn SystemOps) -> Vec<String> {
    let waiting = match waiting(|_| false) {
        Ok(m) => m,
        Err(e) => return vec![e.hint().to_string()],
    };
    let mut lines = Vec::new();
    for (id, v) in waiting {
        let name = v["name"].as_str().unwrap_or("").to_string();
        let Ok(row) = active_row_by_name(&name).map_err(|_| ()).and_then(|r| if r.id == id { Ok(r) } else { Err(()) }) else {
            // Dropped since.
            if let Err(e) = unmark(&id) {
                lines.push(e.hint().to_string());
            }
            continue;
        };
        if crate::pgmove::maint::moving(&name) || crate::pgmove::dual_k2::running(&name) {
            continue;
        }
        let Ok(_busy) = crate::switch::DbBusy::take(&name) else { continue };
        lines.push(match try_again(ops, &row) {
            Ok(()) => format!("{name}: open again to those it is shared with"),
            Err(e) => format!("{name}: still closed to those it is shared with ({})", e.hint()),
        });
    }
    lines
}

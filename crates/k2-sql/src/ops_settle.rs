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
use super::own_roles::K2Roles;
use super::{
    active_row_by_name, cluster_of, pg_quote_ident, pg_quote_literal, privilege_sync_sql_from,
    su_psql, sync_grants_for, DbRow, OpsError, SyncGrant,
};
use crate::cluster::Cluster;
use crate::sysops::SystemOps;

pub(super) const ROWS: [&str; 3] = ["-v", "ON_ERROR_STOP=1", "-tA"];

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
pub(super) fn authenticator_of(db: &str) -> Option<String> {
    k2_root_proto::k2_auth::authenticator_role(db)
}

pub(super) fn text_array(names: &[String]) -> String {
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
    /// Roles made for it with a mark: the database's inspect role and those
    /// its agent made, as `(name or "", mark)`. Each is its own only with the
    /// mark on it.
    marked: Vec<(String, String)>,
}

pub(super) fn own_roles(row: &DbRow) -> Result<Own, OpsError> {
    let k2 = K2Roles::load()?;
    let layer = authenticator_of(&row.name);
    let names = std::iter::once(agent_of(&row.name)).chain(layer.clone()).collect();
    let mut marked = vec![(String::new(), inspect_mark(&row.name))];
    marked.extend(made_by_agents(Some(&row.id)));
    Ok(Own { names, layer, bind: row.bind_role.clone().filter(|b| !k2.keeps(b)), marked })
}

/// The mark K2 puts on a database's inspect role.
fn inspect_mark(db: &str) -> String {
    format!("k2:platform:inspect:{db}")
}

/// The roles agents made with K2 (of one database, or all), as `(name,
/// mark)`: none where this server keeps no such record.
fn made_by_agents(database_id: Option<&str>) -> Vec<(String, String)> {
    let h = k2_core::db::shared();
    let conn = h.lock();
    let has = conn.query_row("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'db_roles'", [], |_| Ok(())).is_ok();
    if !has {
        return Vec::new();
    }
    let read = || -> rusqlite::Result<Vec<(String, String)>> {
        conn.prepare("SELECT pg_role, id FROM db_roles WHERE state <> 'dropped' AND (?1 IS NULL OR database_id = ?1)")?
            .query_map([database_id], |r| Ok((r.get::<_, String>(0)?, format!("k2:dbrole:{}", r.get::<_, String>(1)?))))?
            .collect()
    };
    read().unwrap_or_else(|e| {
        eprintln!("[db] the roles agents made weren't read: {e}");
        Vec::new()
    })
}

/// SQL: does the role named by `n` carry one of these marks (with this
/// name, where one is given)?
fn marked_sql(n: &str, marked: &[(String, String)]) -> String {
    if marked.is_empty() {
        return "false".into();
    }
    let (names, marks): (Vec<String>, Vec<String>) = marked.iter().cloned().unzip();
    format!(
        "EXISTS (SELECT 1 FROM pg_catalog.pg_roles k2r, ROWS FROM (pg_catalog.unnest({names}), pg_catalog.unnest({marks})) AS k2m(name, mark) \
         WHERE k2r.rolname = {n} AND (k2m.name = '' OR k2m.name = k2r.rolname) AND pg_catalog.shobj_description(k2r.oid, 'pg_authid') = k2m.mark)",
        names = text_array(&names),
        marks = text_array(&marks),
    )
}

impl Own {
    /// The bind role, when there is one.
    pub(super) fn bind(&self) -> Option<&str> {
        self.bind.as_deref()
    }
    /// The logins among them.
    pub(super) fn names(&self) -> &[String] {
        &self.names
    }
    /// By name, as SQL literals: and those its agent made, which are only
    /// ever spared by it.
    pub(super) fn literals(&self) -> Vec<String> {
        let made = self.marked.iter().map(|(n, _)| n).filter(|n| !n.is_empty());
        self.names.iter().chain(&self.bind).chain(made).map(|n| pg_quote_literal(n)).collect()
    }
    /// SQL: is the role named by `n` one of them?
    pub(super) fn sql(&self, n: &str) -> String {
        let bind = self.bind.as_ref().map_or(String::new(), |b| {
            format!(" OR ({n} = {} AND NOT EXISTS ({}))", pg_quote_literal(b), groups::power_sql(b))
        });
        format!(
            "({n} = ANY ({}){bind} OR ({n} IN ('anon', 'authenticated', 'service_role') AND {} AND EXISTS (SELECT 1 FROM pg_catalog.pg_namespace lay WHERE lay.nspname = 'auth' AND pg_catalog.obj_description(lay.oid, 'pg_namespace') IN {})) OR {})",
            text_array(&self.names),
            layer_on_sql(),
            k2_root_proto::k2_auth::auth_schema_marks_sql(),
            marked_sql(n, &self.marked),
        )
    }
}

/// SQL: is the role named by `n` one K2 made? Only with proof in the
/// server's records, never by its name alone: every database's own three
/// (dropped ones too), every App's recorded roles, the login of every
/// workspace the server has or that has a grant, and the role of a grant of
/// any of those on any of those databases (its name is the pair's hash); and
/// a role with K2's mark of a record: a database's inspect role, a role an
/// agent made (`k2:dbrole:<record>`), with the record's name.
/// A role named like one of them that has no such record is its owner's.
///
/// The one answer to "is this role K2's": everything that settles, takes
/// away or tells uses it.
pub(crate) fn k2_role_sql(n: &str) -> Result<String, OpsError> {
    let h = k2_core::db::shared();
    let conn = h.lock();
    let read = |sql: &str| -> Result<Vec<String>, OpsError> {
        conn.prepare(sql)
            .and_then(|mut s| s.query_map([], |r| r.get::<_, String>(0))?.collect())
            .map_err(|e| OpsError::Engine(format!("read the records: {e}")))
    };
    // `own_roles::K2Roles` reads these same records for its Rust answer, and
    // `own_roles_real_pg` keeps the two equal: a new record source goes in both.
    let dbs = read("SELECT DISTINCT name FROM sql_databases")?;
    let ids = read("SELECT id FROM projects UNION SELECT project_id FROM sql_grants")?;
    let mut names: Vec<String> = Vec::new();
    for db in &dbs {
        names.extend([agent_of(db), migrator_of(db)]);
        names.extend(authenticator_of(db));
    }
    for r in read("SELECT DISTINCT group_role FROM app_db_connections UNION SELECT login_role FROM app_db_connections")? {
        names.push(pg_name(&r));
    }
    names.extend(ids.iter().map(|p| pg_name(&super::default_agent_role(p))));
    names.sort();
    names.dedup();
    let heads: Vec<String> = dbs.iter().map(|d| groups::head(d).to_string()).collect();
    drop(conn);
    let mut marked: Vec<(String, String)> = dbs.iter().map(|d| (String::new(), inspect_mark(d))).collect();
    marked.extend(made_by_agents(None));
    Ok(format!(
        "({n} = ANY ({names}) OR {marked} OR EXISTS (SELECT 1 FROM ROWS FROM (pg_catalog.unnest({dbs}), pg_catalog.unnest({heads})) AS k2d(name, head), pg_catalog.unnest({ids}) AS k2p(id) \
         WHERE k2d.head = pg_catalog.left({n}, -15) AND pg_catalog.substr({n}, pg_catalog.length({n}) - 14, 5) = '__ws_' \
         AND pg_catalog.right({n}, 10) = pg_catalog.left(pg_catalog.encode(pg_catalog.sha256(pg_catalog.convert_to(k2d.name, 'UTF8') OPERATOR(pg_catalog.||) pg_catalog.decode('00', 'hex') OPERATOR(pg_catalog.||) pg_catalog.convert_to(k2p.id, 'UTF8')), 'hex'), 10)))",
        names = text_array(&names),
        marked = marked_sql(n, &marked),
        dbs = text_array(&dbs),
        heads = text_array(&heads),
        ids = text_array(&ids),
    ))
}

/// SQL: the logins and migrators of every recorded database with the
/// Supabase layer's roles, as `(login, migrator)` arrays: those may be
/// members of `anon`, `authenticated` and `service_role`, which the whole
/// cluster shares.
pub(super) fn layer_members() -> Result<(String, String), OpsError> {
    let h = k2_core::db::shared();
    let conn = h.lock();
    let dbs: Vec<String> = conn
        .prepare("SELECT DISTINCT name FROM sql_databases")
        .and_then(|mut s| s.query_map([], |r| r.get::<_, String>(0))?.collect())
        .map_err(|e| OpsError::Engine(format!("read the records: {e}")))?;
    let logins: Vec<String> = dbs.iter().filter_map(|d| authenticator_of(d)).collect();
    let migrators: Vec<String> = dbs.iter().map(|d| migrator_of(d)).collect();
    Ok((text_array(&logins), text_array(&migrators)))
}

/// The databases with the Supabase layer on, by the server's records
/// (`k2 app compat on` writes one for each, for a database there now): a
/// row left by a dropped database doesn't count for a new one of its name.
fn layer_dbs() -> Vec<String> {
    let h = k2_core::db::shared();
    let conn = h.lock();
    let read = || -> rusqlite::Result<Vec<String>> {
        conn.prepare(
            "SELECT DISTINCT a.database_name FROM app_compat a JOIN sql_databases d ON d.id = a.database_id AND d.name = a.database_name AND d.status = 'active'",
        )?.query_map([], |r| r.get::<_, String>(0))?.collect()
    };
    read().unwrap_or_else(|e| {
        eprintln!("[db] the databases with the Supabase layer weren't read: {e}");
        Vec::new()
    })
}

/// SQL: does this database have the Supabase layer, by the server's records?
/// Never by anything in the database: its migrator and a dump write there.
fn layer_on_sql() -> String {
    format!("pg_catalog.current_database() = ANY ({})", text_array(&layer_dbs()))
}

/// The SECURITY DEFINER functions K2's own setup `sql` gives PUBLIC, by
/// exact signature (`k2.set_claims(text)`): those it grants with `GRANT
/// EXECUTE ON FUNCTION … TO PUBLIC` and makes SECURITY DEFINER.
fn open_definers(sql: &str) -> Vec<String> {
    let mut definers: Vec<String> = Vec::new();
    for rest in sql.split("CREATE OR REPLACE FUNCTION ").skip(1) {
        let head = rest.split("AS $").next().unwrap_or(rest);
        if head.contains("SECURITY DEFINER") {
            definers.push(rest.chars().take_while(|c| *c != '(').collect());
        }
    }
    let mut sigs: Vec<String> = Vec::new();
    for rest in sql.split("GRANT EXECUTE ON FUNCTION ").skip(1) {
        let Some((list, _)) = rest.split_once(" TO PUBLIC;") else { continue };
        if list.contains(';') {
            continue;
        }
        for sig in list.split("), ") {
            let sig = if sig.ends_with(')') { sig.trim().to_string() } else { format!("{})", sig.trim()) };
            if definers.iter().any(|d| sig.split('(').next() == Some(d.as_str())) {
                sigs.push(sig);
            }
        }
    }
    sigs.sort();
    sigs.dedup();
    sigs
}

/// K2's helpers' and the Supabase layer's definers that stay PUBLIC's.
fn k2_open_definers() -> (Vec<String>, Vec<String>) {
    (
        open_definers(&super::ensure_k2_helpers_sql()),
        open_definers(&k2_root_proto::k2_auth::auth_schema_sql("x", "x_authenticator").unwrap_or_default()),
    )
}

/// SQL: is the schema `n` one K2 made (its own, or the Supabase layer's
/// `auth`: on a database the records say has the layer, with its mark)?
/// Never NULL: one without a comment isn't K2's.
pub(super) fn k2_schema_sql() -> String {
    format!(
        "(\
         n.nspname = 'k2' OR (n.nspname = 'auth' AND {} AND coalesce(pg_catalog.obj_description(n.oid, 'pg_namespace') IN {}, false)))",
        layer_on_sql(),
        k2_root_proto::k2_auth::auth_schema_marks_sql()
    )
}

/// SQL: every object of the database with rights written on it, as
/// `(what, owner, acl, pub)`. `what` is the object as GRANT names it; `pub`
/// what PUBLIC loses there (NULL: nothing, as in a new database). PUBLIC
/// keeps nothing on a relation but an extension's, K2's included (none of
/// K2's is PUBLIC's), and only USAGE on K2's schemas. The database itself
/// is there without any too: then PUBLIC may connect.
pub(super) fn objects_sql() -> String {
    let ours = k2_schema_sql();
    let user = "n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname NOT LIKE 'pg\\_toast%' AND n.nspname NOT LIKE 'pg\\_temp\\_%'";
    let ext = |class: &str, oid: &str| format!("EXISTS (SELECT 1 FROM pg_catalog.pg_depend e WHERE e.classid = 'pg_catalog.{class}'::pg_catalog.regclass AND e.objid = {oid} AND e.deptype = 'e')");
    let rel = "pg_catalog.format('%s %I.%I', CASE WHEN c.relkind = 'S' THEN 'SEQUENCE' ELSE 'TABLE' END, n.nspname, c.relname)";
    let rel_pub = format!("CASE WHEN {} THEN NULL ELSE 'ALL' END", ext("pg_class", "c.oid"));
    format!(
        "SELECT {rel} AS what, c.relowner AS owner, c.relacl AS acl, {rel_pub} AS pub\n\
           FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace WHERE c.relacl IS NOT NULL AND {user}\n\
         UNION ALL SELECT {rel}, c.relowner, t.attacl, {rel_pub}\n\
           FROM pg_catalog.pg_attribute t JOIN pg_catalog.pg_class c ON c.oid = t.attrelid JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace WHERE t.attacl IS NOT NULL AND {user}\n\
         UNION ALL SELECT pg_catalog.format('SCHEMA %I', n.nspname), n.nspowner, n.nspacl,\n\
             CASE WHEN {ours} OR n.nspname = 'public' OR EXISTS (SELECT 1 FROM pg_catalog.pg_proc p WHERE p.pronamespace = n.oid AND {ext_proc}) THEN 'CREATE' ELSE 'ALL' END\n\
           FROM pg_catalog.pg_namespace n WHERE n.nspacl IS NOT NULL AND {user}\n\
         UNION ALL SELECT 'ROUTINE ' OPERATOR(pg_catalog.||) p.oid::pg_catalog.regprocedure::pg_catalog.text, p.proowner, p.proacl, NULL\n\
           FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace WHERE p.proacl IS NOT NULL AND {user}\n\
         UNION ALL SELECT pg_catalog.format('TYPE %I.%I', n.nspname, y.typname), y.typowner, y.typacl, NULL\n\
           FROM pg_catalog.pg_type y JOIN pg_catalog.pg_namespace n ON n.oid = y.typnamespace WHERE y.typacl IS NOT NULL AND {user}\n\
         UNION ALL SELECT pg_catalog.format('LANGUAGE %I', l.lanname), l.lanowner, l.lanacl, NULL FROM pg_catalog.pg_language l WHERE l.lanacl IS NOT NULL\n\
         UNION ALL SELECT pg_catalog.format('FOREIGN DATA WRAPPER %I', w.fdwname), w.fdwowner, w.fdwacl, CASE WHEN {ext_fdw} THEN NULL ELSE 'ALL' END FROM pg_catalog.pg_foreign_data_wrapper w WHERE w.fdwacl IS NOT NULL\n\
         UNION ALL SELECT pg_catalog.format('FOREIGN SERVER %I', s.srvname), s.srvowner, s.srvacl, 'ALL' FROM pg_catalog.pg_foreign_server s WHERE s.srvacl IS NOT NULL\n\
         UNION ALL SELECT pg_catalog.format('LARGE OBJECT %s', o.oid), o.lomowner, o.lomacl, 'ALL' FROM pg_catalog.pg_largeobject_metadata o WHERE o.lomacl IS NOT NULL\n\
         UNION ALL SELECT pg_catalog.format('DATABASE %I', d.datname), d.datdba, coalesce(d.datacl, pg_catalog.acldefault('d', d.datdba)), 'CREATE, CONNECT' FROM pg_catalog.pg_database d WHERE d.datname = pg_catalog.current_database()",
        ext_proc = ext("pg_proc", "p.oid"),
        ext_fdw = ext("pg_foreign_data_wrapper", "w.oid"),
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
/// What one of those roles owns is the migrator's first ([`owners_sql`]),
/// but for the roles of `keep`.
pub(super) fn strip_sql(db: &str, own: &Own, strip: &Strip, passed_on: PassedOn, keep: &[String]) -> Result<String, OpsError> {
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
           makers pg_catalog.oid[] := (SELECT coalesce(pg_catalog.array_agg(r.oid), '{{}}') FROM pg_catalog.pg_roles r WHERE r.oid = ANY (gone) AND r.rolname <> ALL ({keep}));\n\
           it record;\n\
           ob record;\n\
           opened pg_catalog.text[];\n\
           whom pg_catalog.text;\n\
           onto pg_catalog.text;\n\
         BEGIN\n\
           CREATE TEMP TABLE k2_taken (who pg_catalog.oid) ON COMMIT PRESERVE ROWS;\n\
         {owners}\
           FOR it IN\n\
             SELECT DISTINCT o.what, o.owner, a.grantee, a.grantor, CASE WHEN a.grantee = 0 THEN o.pub ELSE 'ALL' END AS lost\n\
             FROM ({objects}) o CROSS JOIN LATERAL pg_catalog.aclexplode(o.acl) a\n\
             WHERE (a.grantee = ANY (gone) OR ({public} AND a.grantee = 0 AND (o.pub = 'ALL' OR a.privilege_type = ANY (pg_catalog.string_to_array(o.pub, ', '))))){on_door}\n\
           LOOP\n\
             whom := CASE WHEN it.grantee = 0 THEN 'PUBLIC' ELSE pg_catalog.quote_ident(pg_catalog.pg_get_userbyid(it.grantee)) END;\n\
             {revoke}\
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
           SELECT pg_catalog.string_agg(DISTINCT pg_catalog.format('%s for %s', CASE WHEN a.grantee = 0 THEN 'PUBLIC' ELSE pg_catalog.pg_get_userbyid(a.grantee)::pg_catalog.text END, pg_catalog.pg_get_userbyid(d.defaclrole)), '; ') INTO whom\n\
             FROM pg_catalog.pg_default_acl d CROSS JOIN LATERAL pg_catalog.aclexplode(d.defaclacl) a\n\
             WHERE a.grantee = ANY (gone) OR ({public} AND a.grantee = 0 AND d.defaclobjtype NOT IN ('f', 'T'));\n\
           IF whom IS NOT NULL THEN RAISE EXCEPTION 'default rights that could not be taken away: %', whom; END IF;\n\
         {definers}\
           SELECT pg_catalog.string_agg(DISTINCT pg_catalog.format('%s on %s', CASE WHEN a.grantee = 0 THEN 'PUBLIC' ELSE pg_catalog.pg_get_userbyid(a.grantee)::pg_catalog.text END, o.what), '; ') INTO whom\n\
             FROM ({objects}) o CROSS JOIN LATERAL pg_catalog.aclexplode(o.acl) a\n\
             WHERE (a.grantee = ANY (gone) OR ({public} AND a.grantee = 0 AND (o.pub = 'ALL' OR a.privilege_type = ANY (pg_catalog.string_to_array(o.pub, ', '))))){on_door};\n\
           IF whom IS NOT NULL THEN RAISE EXCEPTION 'rights that could not be taken away: %', whom; END IF;\n\
         END\n\
         $k2settle$;\n",
        keep = text_array(&keep.iter().map(|r| pg_name(r)).collect::<Vec<_>>()),
        owners = owners_sql(&migrator_of(db)),
        revoke = as_giver_sql("it", &format!("EXECUTE pg_catalog.format('REVOKE %s ON %s FROM %s{end}', it.lost, it.what, whom);")),
    ))
}

/// Inside a block with `opened`: `revoke`, as who gave the right `r` (its
/// `grantor` and `owner`): the owner, or a role that passed it on. Such a
/// role may have no way into the schema any more, so it gets one for that
/// moment.
fn as_giver_sql(r: &str, revoke: &str) -> String {
    format!(
        "opened := '{{}}';\n\
         BEGIN\n\
           IF {r}.grantor <> {r}.owner THEN\n\
             opened := ARRAY(SELECT n.nspname::pg_catalog.text FROM pg_catalog.pg_namespace n WHERE n.nspname NOT LIKE E'pg\\\\_%' AND NOT pg_catalog.has_schema_privilege({r}.grantor, n.oid, 'USAGE'));\n\
             FOR i IN 1 .. pg_catalog.cardinality(opened) LOOP EXECUTE pg_catalog.format('GRANT USAGE ON SCHEMA %I TO %I', opened[i], pg_catalog.pg_get_userbyid({r}.grantor)); END LOOP;\n\
             EXECUTE pg_catalog.format('SET LOCAL ROLE %I', pg_catalog.pg_get_userbyid({r}.grantor));\n\
           END IF;\n\
           {revoke}\n\
         EXCEPTION WHEN insufficient_privilege THEN opened := '{{}}'; -- gone with the one it came from; looked at below\n\
         END;\n\
         SET LOCAL ROLE NONE;\n\
         FOR i IN 1 .. pg_catalog.cardinality(opened) LOOP EXECUTE pg_catalog.format('REVOKE USAGE ON SCHEMA %I FROM %I CASCADE', opened[i], pg_catalog.pg_get_userbyid({r}.grantor)); END LOOP;\n"
    )
}

/// SQL: `pg_shdepend`'s rows `s` of what the role `who` owns in this
/// database (never a default right or a user mapping: those have no owner to
/// change; nor a session's temporary object, which goes with the session).
pub(super) fn owned_by(who: &str) -> String {
    format!(
        "s.dbid = (SELECT d.oid FROM pg_catalog.pg_database d WHERE d.datname = pg_catalog.current_database()) AND s.refclassid = 'pg_catalog.pg_authid'::pg_catalog.regclass\n\
         AND s.refobjid = {who} AND s.deptype = 'o' AND s.classid NOT IN ('pg_catalog.pg_default_acl'::pg_catalog.regclass, 'pg_catalog.pg_user_mapping'::pg_catalog.regclass)\n\
         AND NOT {}",
        temp_sql("s")
    )
}

/// SQL: is `pg_shdepend`'s row `s` a session's temporary object?
fn temp_sql(s: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM pg_catalog.pg_identify_object({s}.classid, {s}.objid, 0) k2t WHERE k2t.schema LIKE 'pg\\_temp%' OR k2t.schema LIKE 'pg\\_toast\\_temp%')"
    )
}

/// Inside a block with `makers` (roles), `it` and `ob`: everything they own
/// in this database is `mig`'s. A function or a view of theirs runs with its
/// caller's rights from then on: it was never `mig`'s word. `REASSIGN OWNED`
/// hands databases over too, so a role that has one is done object by
/// object, and so is one with a session's temporary object (`REASSIGN OWNED`
/// would reach it, which Postgres refuses; the session's objects go with
/// it): each partition by itself (a table's owner doesn't pass to its
/// partitions), and a partitioned table too (its key makes it depend on
/// itself), but not a sequence a table owns or what is part of another
/// object (those go with it), and an operator class or family with its
/// access method.
fn owners_sql(mig: &str) -> String {
    format!(
        "  CREATE TEMP TABLE k2_owned (who pg_catalog.text, what pg_catalog.text) ON COMMIT PRESERVE ROWS;\n\
           INSERT INTO pg_temp.k2_owned SELECT pg_catalog.pg_get_userbyid(s.refobjid), pg_catalog.concat(i.type, ' ', i.identity) FROM pg_catalog.pg_shdepend s CROSS JOIN LATERAL pg_catalog.pg_identify_object(s.classid, s.objid, 0) i WHERE {any};\n\
           CREATE TEMP TABLE k2_switched ON COMMIT PRESERVE ROWS AS SELECT pg_catalog.pg_get_userbyid(x.owner)::pg_catalog.text AS who, x.what, x.policies, x.change FROM ({runs}) x WHERE x.owner = ANY (makers);\n\
           FOR it IN SELECT change FROM pg_temp.k2_switched LOOP\n\
             EXECUTE it.change;\n\
           END LOOP;\n\
           FOR it IN SELECT DISTINCT r.oid AS id, r.rolname AS who, EXISTS (SELECT 1 FROM pg_catalog.pg_shdepend q WHERE q.refclassid = 'pg_catalog.pg_authid'::pg_catalog.regclass AND q.refobjid = r.oid AND q.deptype = 'o'\n\
               AND (q.dbid = 0 OR (q.dbid = (SELECT d.oid FROM pg_catalog.pg_database d WHERE d.datname = pg_catalog.current_database()) AND {temp}))) AS more\n\
             FROM pg_catalog.pg_roles r WHERE r.oid = ANY (makers) AND EXISTS (SELECT 1 FROM pg_catalog.pg_shdepend s WHERE {its})\n\
           LOOP\n\
             IF NOT it.more THEN\n\
               EXECUTE pg_catalog.format('REASSIGN OWNED BY %I TO %I', it.who, {ml});\n\
               CONTINUE;\n\
             END IF;\n\
             FOR ob IN SELECT i.type AS kind, CASE s.classid\n\
                 WHEN 'pg_catalog.pg_opclass'::pg_catalog.regclass THEN (SELECT pg_catalog.format('%I.%I USING %I', n.nspname, o.opcname, m.amname) FROM pg_catalog.pg_opclass o JOIN pg_catalog.pg_namespace n ON n.oid = o.opcnamespace JOIN pg_catalog.pg_am m ON m.oid = o.opcmethod WHERE o.oid = s.objid)\n\
                 WHEN 'pg_catalog.pg_opfamily'::pg_catalog.regclass THEN (SELECT pg_catalog.format('%I.%I USING %I', n.nspname, o.opfname, m.amname) FROM pg_catalog.pg_opfamily o JOIN pg_catalog.pg_namespace n ON n.oid = o.opfnamespace JOIN pg_catalog.pg_am m ON m.oid = o.opfmethod WHERE o.oid = s.objid)\n\
                 ELSE i.identity END AS name\n\
               FROM pg_catalog.pg_shdepend s CROSS JOIN LATERAL pg_catalog.pg_identify_object(s.classid, s.objid, 0) i WHERE {this}\n\
               AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_depend e JOIN pg_catalog.pg_class c ON c.oid = e.objid WHERE e.classid = s.classid AND e.objid = s.objid AND e.classid = 'pg_catalog.pg_class'::pg_catalog.regclass\n\
                 AND e.refclassid = e.classid AND e.refobjid <> e.objid AND (e.deptype = 'i' OR (e.deptype = 'a' AND c.relkind = 'S')))\n\
             LOOP\n\
               EXECUTE pg_catalog.format('ALTER %s %s OWNER TO %I', CASE ob.kind WHEN 'composite type' THEN 'TYPE' WHEN 'statistics object' THEN 'STATISTICS' WHEN 'foreign-data wrapper' THEN 'FOREIGN DATA WRAPPER' ELSE pg_catalog.upper(ob.kind) END, ob.name, {ml});\n\
             END LOOP;\n\
           END LOOP;\n\
           SELECT pg_catalog.string_agg(pg_catalog.pg_describe_object(s.classid, s.objid, 0), '; ') INTO whom FROM pg_catalog.pg_shdepend s WHERE {any};\n\
           IF whom IS NOT NULL THEN RAISE EXCEPTION 'objects whose owner could not be changed: %', whom; END IF;\n",
        ml = pg_quote_literal(mig),
        runs = super::names::runs_sql(),
        any = owned_by("ANY (makers)"),
        its = owned_by("r.oid"),
        this = owned_by("it.id"),
        temp = temp_sql("q"),
    )
}

/// What [`owners_sql`] did, as [`read_said`] reads it.
pub(super) const OWNED_LINES: &str = "SELECT pg_catalog.concat('k2owned ', coalesce(pg_catalog.jsonb_agg(pg_catalog.jsonb_build_object('who', o.who, 'what', o.what) ORDER BY o.who, o.what), '[]'::pg_catalog.jsonb))\n\
       FROM (SELECT who, what FROM pg_temp.k2_owned ORDER BY 1, 2 LIMIT 200) o;\n\
     SELECT pg_catalog.concat('k2switched ', coalesce(pg_catalog.jsonb_agg(pg_catalog.jsonb_build_object('role', who, 'what', what, 'policies', policies) ORDER BY who, what), '[]'::pg_catalog.jsonb)) FROM pg_temp.k2_switched;\n";

/// Roles that go (a disconnected App's): what they own in `db` is its
/// migrator's. With a function or view that runs with their rights all stays
/// as it is, and the role too: a policy may need it.
pub(super) fn own_again(ops: &dyn SystemOps, cl: &Cluster, db: &str, roles: &[String]) -> Result<(), OpsError> {
    let roles: Vec<String> = roles.iter().map(|r| pg_name(r)).collect();
    let sql = format!(
        "DO $k2settle$ DECLARE\n\
           makers pg_catalog.oid[] := (SELECT coalesce(pg_catalog.array_agg(r.oid), '{{}}') FROM pg_catalog.pg_roles r WHERE NOT r.rolsuper AND r.rolname = ANY ({}));\n\
           it record; ob record; whom pg_catalog.text;\n\
         BEGIN\n\
         IF EXISTS (SELECT 1 FROM ({}) x WHERE x.owner = ANY (makers)) THEN RETURN; END IF;\n\
         {}END $k2settle$;\n",
        text_array(&roles),
        super::names::runs_sql(),
        owners_sql(&migrator_of(db)),
    );
    su_psql(ops, cl, db, &ROWS, Some(sql.as_bytes())).map(|_| ())
}

/// Inside [`strip_sql`]'s block: SECURITY DEFINER functions PUBLIC may run,
/// but those K2's setup opens to PUBLIC (by exact signature; the Supabase
/// layer's only where the records say it is on), an extension's, and
/// triggers (nobody calls those). One in K2's own schemas closes and is
/// given to nobody: K2's setup says who runs those.
fn definers_sql(own: &Own) -> String {
    let (helpers, layer) = k2_open_definers();
    let open = |sigs: &[String]| format!("EXISTS (SELECT 1 FROM pg_catalog.unnest({}) k2s(sig) WHERE pg_catalog.to_regprocedure(k2s.sig) = p.oid)", text_array(sigs));
    format!(
        "  CREATE TEMP TABLE k2_closed (sig pg_catalog.text) ON COMMIT PRESERVE ROWS;\n\
           FOR it IN\n\
             SELECT p.oid::pg_catalog.regprocedure::pg_catalog.text AS sig, p.oid AS id, {schema} AS ours FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace\n\
             WHERE p.prosecdef AND n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname NOT LIKE 'pg\\_temp%' AND n.nspname NOT LIKE 'pg\\_toast%' AND p.prorettype NOT IN ('pg_catalog.trigger'::pg_catalog.regtype, 'pg_catalog.event_trigger'::pg_catalog.regtype)\n\
             AND NOT (n.nspname = 'k2' AND ({helpers} OR ({layer_on} AND {layer})))\n\
             AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_depend e WHERE e.classid = 'pg_catalog.pg_proc'::pg_catalog.regclass AND e.objid = p.oid AND e.deptype = 'e')\n\
             AND EXISTS (SELECT 1 FROM pg_catalog.aclexplode(coalesce(p.proacl, pg_catalog.acldefault('f', p.proowner))) a WHERE a.grantee = 0)\n\
             ORDER BY 1\n\
           LOOP\n\
             FOR ob IN SELECT DISTINCT a.grantor, p.proowner AS owner FROM pg_catalog.pg_proc p CROSS JOIN LATERAL pg_catalog.aclexplode(coalesce(p.proacl, pg_catalog.acldefault('f', p.proowner))) a WHERE p.oid = it.id AND a.grantee = 0 LOOP\n\
             {revoke}\
             END LOOP;\n\
             IF EXISTS (SELECT 1 FROM pg_catalog.pg_proc p CROSS JOIN LATERAL pg_catalog.aclexplode(coalesce(p.proacl, pg_catalog.acldefault('f', p.proowner))) a WHERE p.oid = it.id AND a.grantee = 0) THEN\n\
               RAISE EXCEPTION 'a function everyone may run could not be closed: %', it.sig;\n\
             END IF;\n\
             FOR onto IN SELECT q.rolname FROM pg_catalog.pg_roles q WHERE NOT it.ours AND {own}\n\
             LOOP\n\
               EXECUTE pg_catalog.format('GRANT EXECUTE ON ROUTINE %s TO %I', it.sig, onto);\n\
             END LOOP;\n\
             IF NOT it.ours THEN INSERT INTO pg_temp.k2_closed VALUES (it.sig); END IF;\n\
           END LOOP;\n",
        helpers = open(&helpers),
        layer_on = layer_on_sql(),
        layer = open(&layer),
        schema = k2_schema_sql(),
        revoke = as_giver_sql("ob", "EXECUTE pg_catalog.format('REVOKE EXECUTE ON ROUTINE %s FROM PUBLIC CASCADE', it.sig);"),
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
    /// Who owned what is the database's own now.
    pub owned: Vec<(String, String)>,
    /// Those among them that ran with their maker's rights, and don't now.
    pub switched: Vec<super::names::Runs>,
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
    read_said(&out)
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
    // An App of the owner's made its tables as itself: they stay its own.
    let own_apps = w.own_apps(db);
    let policies: String = grants.iter().filter(|g| !g.login.is_empty()).map(|g| groups::policies_sql(&g.login, &g.role)).collect();
    let reach: String = match how.passed_on {
        PassedOn::Stays => grants.iter().filter(|g| !g.login.is_empty()).map(|g| groups::reach_sql(db, &g.login, &g.role)).collect(),
        _ => String::new(),
    };
    // A restore or a switch: a session of one without CONNECT now came in
    // while the content changed. It ends before the door opens, and once
    // more after, for one that came back meanwhile.
    let out = if all {
        "DO $k2out$ BEGIN PERFORM pg_catalog.pg_terminate_backend(s.pid) FROM pg_catalog.pg_stat_activity s JOIN pg_catalog.pg_roles r ON r.oid = s.usesysid\n\
           WHERE s.datname = pg_catalog.current_database() AND s.pid <> pg_catalog.pg_backend_pid() AND NOT r.rolsuper AND NOT pg_catalog.has_database_privilege(r.oid, s.datid, 'CONNECT'); END $k2out$;\n"
    } else {
        ""
    };
    Ok(format!(
        "BEGIN;\nSET LOCAL lock_timeout = {lock};\n\
         {make}{strip}{join}SET LOCAL ROLE {mig};\n{sync}\nSET LOCAL ROLE NONE;\n{leave}{out}{door}COMMIT;\n{out}{report}",
        lock = pg_quote_literal(how.lock_timeout),
        make = groups::creates(db, w).concat(),
        strip = hand_on + &strip_sql(db, &w.own, &how.strip, how.passed_on, &own_apps)?,
        join = groups::join_sql(db, w)? + &reach + &policies,
        mig = pg_quote_ident(&migrator_of(db)),
        sync = privilege_sync_sql_from(db, grants, how.missing_ok, how.spare),
        leave = groups::leave_sql(db, w, all)?,
        door = if how.open { door_sql(db, w, true) } else { String::new() },
        report = if matches!(how.strip, Strip::Nothing) { String::new() } else { OWNED_LINES.to_string() } + &if all { report_sql(db, w, grants, how)? } else { String::new() },
    ))
}

/// The lines [`read_said`] reads, after the transaction.
fn report_sql(db: &str, w: &Wanted, grants: &[SyncGrant], how: &How<'_>) -> Result<String, OpsError> {
    let own: Vec<String> = w.own.names.iter().cloned().chain([migrator_of(db)]).collect();
    let objects = objects_sql();
    let mut s = format!(
        "SELECT {line} FROM (\n\
           SELECT y.who, y.kind, y.privs, pg_catalog.count(*) AS n, pg_catalog.array_to_string((pg_catalog.array_agg(y.name ORDER BY y.name))[1:5], ', ') AS few FROM (\n\
             SELECT pg_catalog.pg_get_userbyid(a.grantee)::pg_catalog.text AS who, pg_catalog.lower(pg_catalog.split_part(o.what, ' ', 1)) AS kind, pg_catalog.substr(o.what, pg_catalog.strpos(o.what, ' ') + 1) AS name,\n\
               pg_catalog.string_agg(DISTINCT a.privilege_type, ', ' ORDER BY a.privilege_type) AS privs\n\
             FROM ({objects}) o CROSS JOIN LATERAL pg_catalog.aclexplode(o.acl) a JOIN pg_catalog.pg_roles r ON r.oid = a.grantee\n\
             WHERE NOT r.rolsuper AND a.grantee <> o.owner AND r.rolname NOT LIKE 'pg\\_%' AND r.rolname <> ALL ({own}) AND NOT {k2}\n\
               AND o.what !~ '^[A-Z]+ (k2|auth)\\.' AND o.what !~ '^SCHEMA (k2|auth)$'\n\
             GROUP BY 1, 2, 3\n\
             UNION ALL SELECT r.rolname::pg_catalog.text, i.type, i.identity, 'OWNER' FROM pg_catalog.pg_roles r JOIN pg_catalog.pg_shdepend s ON {owned} CROSS JOIN LATERAL pg_catalog.pg_identify_object(s.classid, s.objid, 0) i\n\
             WHERE NOT r.rolsuper AND r.rolname NOT LIKE 'pg\\_%' AND r.rolname <> ALL ({own}) AND NOT {k2}) y GROUP BY 1, 2, 3 ORDER BY 1, 2, 3 LIMIT 200) x;\n",
        line = super::names::json_line("k2kept", "'who', x.who, 'kind', x.kind, 'privileges', x.privs, 'count', x.n, 'some', x.few", "x.who, x.kind, x.privs"),
        owned = owned_by("r.oid"),
        own = text_array(&own),
        k2 = k2_role_sql("r.rolname")?,
    );
    s.push_str(&format!(
        "SELECT {} FROM (SELECT DISTINCT CASE WHEN t.who = 0 THEN 'PUBLIC' ELSE pg_catalog.pg_get_userbyid(t.who)::pg_catalog.text END AS role FROM pg_temp.k2_taken t WHERE t.who = 0 OR pg_catalog.pg_get_userbyid(t.who) <> ALL ({})) y;\n",
        super::names::json_line("k2taken", "'role', y.role", "y.role"),
        text_array(&groups::recorded_roles(db, w))
    ));
    if matches!(how.strip, Strip::All { dump: true }) {
        s.push_str(&format!("SELECT {} FROM pg_temp.k2_closed c;\n", super::names::json_line("k2closed", "'sig', c.sig", "c.sig")));
    }
    let limits: Vec<String> = grants
        .iter()
        .flat_map(|g| g.relations.iter().map(move |(sch, rel)| format!("({}, {}, {})", pg_quote_literal(&g.role), pg_quote_literal(sch), pg_quote_literal(rel))))
        .collect();
    if how.missing_ok && !limits.is_empty() {
        s.push_str(&format!(
            "SELECT {} FROM (VALUES {}) v(g, s, t) WHERE pg_catalog.to_regclass(pg_catalog.format('%I.%I', v.s, v.t)) IS NULL;\n",
            super::names::json_line("k2missing", "'role', v.g, 'table', pg_catalog.concat(v.s, '.', v.t)", "v.g, v.s, v.t"),
            limits.join(", ")
        ));
    }
    Ok(s)
}

pub(super) fn read_said(out: &str) -> Result<Said, OpsError> {
    use super::names::json_rows;
    #[derive(serde::Deserialize)]
    struct Kept {
        who: String,
        kind: String,
        privileges: String,
        count: u64,
        some: String,
    }
    #[derive(serde::Deserialize)]
    struct Closed {
        sig: String,
    }
    #[derive(serde::Deserialize)]
    struct Missing {
        role: String,
        table: String,
    }
    #[derive(serde::Deserialize)]
    struct Taken {
        role: String,
    }
    #[derive(serde::Deserialize)]
    struct Owned {
        who: String,
        what: String,
    }
    Ok(Said {
        kept: json_rows::<Kept>(out, "k2kept")?.into_iter().map(|k| (k.who, k.kind, k.privileges, k.count.to_string(), k.some)).collect(),
        closed: json_rows::<Closed>(out, "k2closed")?.into_iter().map(|c| c.sig).collect(),
        missing: json_rows::<Missing>(out, "k2missing")?.into_iter().map(|m| (m.role, m.table)).collect(),
        taken: json_rows::<Taken>(out, "k2taken")?.into_iter().map(|t| t.role).collect(),
        owned: json_rows::<Owned>(out, "k2owned")?.into_iter().map(|o| (o.who, o.what)).collect(),
        switched: json_rows(out, "k2switched")?,
    })
}

impl Said {
    /// What changed its owner, in the answer and as notes: every function and
    /// view that runs with its caller's rights now, with the policies that
    /// use it.
    pub(super) fn tell_owned(&self, row: &DbRow, v: &mut serde_json::Value) -> Vec<String> {
        let mut notes = Vec::new();
        if !self.owned.is_empty() {
            v["ownedByTheDatabase"] = self.owned.iter().map(|(who, what)| serde_json::json!({"object": what, "was": groups::names_of(row, std::slice::from_ref(who))})).collect();
            let who: Vec<String> = self.owned.iter().map(|(w, _)| w.clone()).collect();
            notes.push(format!("{}: {}", groups::names_of(row, &who).join(", "), self.owned_words().trim_end()));
        }
        if !self.switched.is_empty() {
            v["runsAsCallerNow"] = self.switched.iter().map(|r| serde_json::json!({"object": r.what, "policies": r.policies})).collect();
            let each: Vec<String> = self.switched.iter().map(super::names::Runs::words).collect();
            notes.push(format!(
                "these ran with the rights of the one who made them, and run with their caller's now: {}. A policy that uses one may find fewer rows: if it needs more than its caller may read, make it again in a migration, as the database's own",
                each.join("; ")
            ));
        }
        notes
    }

    /// One sentence on what changed its owner; empty when nothing did.
    pub(super) fn owned_words(&self) -> String {
        let some: Vec<&str> = self.owned.iter().take(5).map(|(_, what)| what.as_str()).collect();
        match self.owned.len() {
            0 => String::new(),
            n => format!(
                "{n} object(s) they had made there ({}{}) are the database's own now. ",
                some.join(", "),
                if n > some.len() { ", …" } else { "" }
            ),
        }
    }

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
            let grant = |sig: &str| format!("GRANT EXECUTE ON ROUTINE {sig} TO PUBLIC;"); // a procedure too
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
        notes.extend(self.tell_owned(row, v));
        if !self.missing.is_empty() {
            let of = |role: &str| {
                let h = k2_core::db::shared();
                let conn = h.lock();
                super::grants_for(&conn, &row.id)
                    .into_iter()
                    .find(|g| [groups::group_role(&row.name, &g.project_id), super::default_agent_role(&g.project_id)].iter().any(|r| r == role))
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
    let w = groups::wanted(row, &[])?;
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
        own = own_roles(row)?.sql(who),
        k2 = k2_role_sql(who)?,
    );
    su_psql(ops, cl, "postgres", &ROWS, Some(sql.as_bytes()))?;
    Ok(())
}

/// While a restore runs the database is the superuser's, so nothing the
/// restore runs as its migrator can let anyone in: the migrator keeps
/// CREATE, TEMPORARY and CONNECT, and `public` is its own meanwhile where
/// it is the database owner's. What the migrator had on `public` by name
/// (as `k2 db create` gives it) is kept on record for [`give_back`].
fn hold_db(ops: &dyn SystemOps, row: &DbRow, cl: &Cluster) -> Result<(), OpsError> {
    let mig = migrator_of(&row.name);
    let (di, mi, ml) = (pg_quote_ident(&row.name), pg_quote_ident(&mig), pg_quote_literal(&mig));
    let sql = format!(
        "SELECT CASE WHEN n.nspowner = 'pg_database_owner'::pg_catalog.regrole THEN 'k2had:' OPERATOR(pg_catalog.||) coalesce((SELECT pg_catalog.string_agg(a.privilege_type OPERATOR(pg_catalog.||) CASE WHEN a.is_grantable THEN '+' ELSE '' END, ',')\n\
           FROM pg_catalog.aclexplode(n.nspacl) a WHERE a.grantee = (SELECT r.oid FROM pg_catalog.pg_roles r WHERE r.rolname = {ml})), '') ELSE 'k2had-' END FROM pg_catalog.pg_namespace n WHERE n.nspname = 'public';\n\
         DO $k2hold$ BEGIN IF (SELECT n.nspowner FROM pg_catalog.pg_namespace n WHERE n.nspname = 'public') = 'pg_database_owner'::pg_catalog.regrole THEN ALTER SCHEMA public OWNER TO {mi}; END IF; END $k2hold$;\n\
         ALTER DATABASE {di} OWNER TO CURRENT_USER;\n\
         GRANT CREATE, TEMPORARY, CONNECT ON DATABASE {di} TO {mi};\n"
    );
    let out = su_psql(ops, cl, &row.name, &ROWS, Some(sql.as_bytes()))?;
    if let Some(had) = out.lines().find_map(|l| l.trim().strip_prefix("k2had:")) {
        let had = had.to_string();
        waiting(|m| match m.get_mut(&row.id).and_then(|v| v.as_object_mut()) {
            Some(v) => {
                v.insert("publicHad".into(), serde_json::Value::String(had));
                true
            }
            None => false,
        })?;
    }
    Ok(())
}

/// After a restore: the database is its migrator's again, and `public` the
/// database owner's where [`hold_db`] made it the migrator's, with what the
/// migrator had there by name.
fn give_back(ops: &dyn SystemOps, row: &DbRow, cl: &Cluster) -> Result<(), OpsError> {
    let mig = migrator_of(&row.name);
    let (di, mi) = (pg_quote_ident(&row.name), pg_quote_ident(&mig));
    let had = waiting(|_| false)?.get(&row.id).and_then(|v| v["publicHad"].as_str().map(str::to_string));
    let public = had.map_or(String::new(), |had| {
        let again: String = had
            .split(',')
            .filter(|p| matches!(p.trim_end_matches('+'), "CREATE" | "USAGE"))
            .map(|p| format!("GRANT {} ON SCHEMA public TO {mi}{};\n", p.trim_end_matches('+'), if p.ends_with('+') { " WITH GRANT OPTION" } else { "" }))
            .collect();
        format!(
            "DO $k2hold$ BEGIN IF (SELECT n.nspowner FROM pg_catalog.pg_namespace n WHERE n.nspname = 'public') = (SELECT r.oid FROM pg_catalog.pg_roles r WHERE r.rolname = {ml}) THEN ALTER SCHEMA public OWNER TO pg_database_owner; END IF; END $k2hold$;\n{again}",
            ml = pg_quote_literal(&mig),
        )
    });
    let sql = format!("ALTER DATABASE {di} OWNER TO {mi};\n{public}");
    su_psql(ops, cl, &row.name, &ROWS, Some(sql.as_bytes())).map(|_| ())
}

/// The step failed: the database's own login and its owner's Apps come
/// back in, nobody else.
fn open_own(ops: &dyn SystemOps, row: &DbRow, cl: &Cluster) -> Result<(), OpsError> {
    let sql = door_sql(&row.name, &groups::wanted(row, &[])?, false);
    su_psql(ops, cl, "postgres", &ROWS, Some(sql.as_bytes()))?;
    Ok(())
}

/// A grant that could not be recorded: what the records say is set again, or
/// (`previous_existed` false) everything is taken back.
pub(super) fn restore_previous_privileges(ops: &dyn SystemOps, row: &DbRow, project_id: &str, previous_existed: bool) -> Result<(), OpsError> {
    if !previous_existed {
        return groups::take_back(ops, row, project_id).map(|_| ());
    }
    let grants = sync_grants_for(&k2_core::db::shared().lock(), &row.id)?;
    set_anew(ops, row, project_id, &grants, &[]).map(|_| ())
}

/// `project_id`'s rights on `row`'s database taken away whole, then
/// `grants` set, in one transaction: a narrower grant is what it says,
/// whatever was there, and a failure leaves what was.
pub(super) fn set_anew(ops: &dyn SystemOps, row: &DbRow, project_id: &str, grants: &[SyncGrant], joining: &[String]) -> Result<Said, OpsError> {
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
    set(ops, row, &cl, &w, grants, &how).map_err(|e| super::owner_tables::passed_on(ops, &cl, &row.name, &roles, e))
}

/// A row policy on a table the grant covers may call a function its role
/// can't run: Postgres then refuses every read of that table. One line with
/// the GRANT that is missing. The grant stands whatever comes of this.
pub(super) fn policy_functions_note(ops: &dyn SystemOps, row: &DbRow, role: &str) -> Option<String> {
    let sql = format!(
        "SELECT {line} FROM (SELECT DISTINCT f.oid::pg_catalog.regprocedure::pg_catalog.text AS f FROM pg_catalog.pg_roles r, pg_catalog.pg_policy p\n\
         JOIN pg_catalog.pg_depend d ON d.classid = 'pg_catalog.pg_policy'::pg_catalog.regclass AND d.objid = p.oid AND d.refclassid = 'pg_catalog.pg_proc'::pg_catalog.regclass\n\
         JOIN pg_catalog.pg_proc f ON f.oid = d.refobjid\n\
         WHERE r.rolname = {} AND pg_catalog.has_table_privilege(r.oid, p.polrelid, 'SELECT, INSERT, UPDATE, DELETE') AND NOT pg_catalog.has_function_privilege(r.oid, f.oid, 'EXECUTE')) y;",
        pg_quote_literal(role),
        line = super::names::json_line("k2needs", "'function', y.f", "y.f"),
    );
    let out = cluster_of(&row.name).and_then(|cl| su_psql(ops, &cl, &row.name, &["-v", "ON_ERROR_STOP=1", "-tA"], Some(sql.as_bytes())));
    let out = out.map_err(|e| eprintln!("[db] {}: policies' functions weren't checked: {}", row.name, e.hint())).ok()?;
    #[derive(serde::Deserialize)]
    struct Needs {
        function: String,
    }
    let needs = super::names::json_rows::<Needs>(&out, "k2needs").map_err(|e| eprintln!("[db] {}: policies' functions weren't checked: {}", row.name, e.hint())).ok()?;
    let grants: Vec<String> = needs.iter().map(|n| format!("GRANT EXECUTE ON FUNCTION {} TO {};", n.function, pg_quote_ident(role))).collect();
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

/// On record as waiting, and why. What [`hold_db`] keeps there (what the
/// migrator had on `public`) stays: a later step gives it back.
fn mark(row: &DbRow, why: &str, dump: bool) -> Result<(), OpsError> {
    let v = serde_json::json!({"name": row.name, "why": why, "dump": dump, "since": super::now_secs()});
    waiting(|m| {
        match m.get_mut(&row.id).and_then(|e| e.as_object_mut()) {
            Some(e) => {
                if let serde_json::Value::Object(new) = v {
                    e.extend(new);
                }
            }
            None => {
                m.insert(row.id.clone(), v);
            }
        }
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

/// Before a restore's first step: on record as waiting, then closed and
/// the superuser's ([`hold_db`]). The migrator, who restores, is then a
/// member of what the records say only.
pub(super) fn begin(ops: &dyn SystemOps, row: &DbRow, cl: &Cluster) -> Result<(), OpsError> {
    mark(row, STOPPED, true)?;
    close(ops, row, cl).and_then(|()| hold_db(ops, row, cl)).and_then(|()| groups::migrator_alone(ops, row, cl)).map_err(|e| {
        // Nothing was restored: as it was.
        let back = give_back(ops, row, cl).and_then(|()| settle(ops, row, cl, false, true)).map(|_| ()).and_then(|()| unmark(&row.id));
        OpsError::Engine(match back {
            Ok(()) => format!("{} couldn't be closed for the restore, so nothing was restored: {}", row.name, e.hint()),
            Err(b) => format!("{} couldn't be closed for the restore, so nothing was restored: {}; and it isn't open to others yet: {}", row.name, e.hint(), b.hint()),
        })
    })
}

/// After a restore, whatever came of it: the database its migrator's again,
/// K2's setup, the records, then the door. When one fails, others stay out until a later try succeeds
/// ([`retry`]: at each start, every hour, and before the next change to who
/// may use it); the owner hears at once, the caller in this error.
pub(super) fn finish(ops: &dyn SystemOps, row: &DbRow, cl: &Cluster, dump: bool) -> Result<Said, OpsError> {
    // Each runs whatever the other did; the door opens only after both.
    let ensured = give_back(ops, row, cl).and_then(|()| super::ensure_k2_helpers_on(ops, row, cl));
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
    let _busy = crate::switch::DbBusy::hold(&row.name)?;
    try_again(ops, row)
}

/// The start of a change to `row`'s content or to who may use it: alone from
/// here until the answer is dropped, with the record as it is now, and with
/// what still waited finished.
pub(crate) fn changing(ops: &dyn SystemOps, row: &DbRow) -> Result<(crate::switch::DbBusy, DbRow), OpsError> {
    // Its turn, then the database looked at again (`ops::lock_row`).
    let busy = super::lock_row(row)?;
    let now = active_row_by_name(&row.name)?;
    if now.id != row.id {
        return Err(OpsError::NotFound(format!("{} was dropped meanwhile", row.name)));
    }
    first(ops, &now)?;
    Ok((busy, now))
}

/// A restore this server didn't see the end of may go on in Postgres: every
/// session in the database ends, the migrator's too, and it is closed again.
fn stop_restore(ops: &dyn SystemOps, row: &DbRow, cl: &Cluster) -> Result<(), OpsError> {
    let sql = format!(
        "SELECT pg_catalog.count(pg_catalog.pg_terminate_backend(s.pid, 5000)) FROM pg_catalog.pg_stat_activity s JOIN pg_catalog.pg_roles r ON r.oid = s.usesysid\n\
           WHERE s.datname = {} AND s.pid <> pg_catalog.pg_backend_pid() AND NOT r.rolsuper;\n",
        pg_quote_literal(&row.name)
    );
    su_psql(ops, cl, "postgres", &ROWS, Some(sql.as_bytes()))?;
    close(ops, row, cl)
}

fn try_again(ops: &dyn SystemOps, row: &DbRow) -> Result<(), OpsError> {
    let Some((why, dump)) = waits(&row.id)? else { return Ok(()) };
    let cl = cluster_of(&row.name)?;
    if why == STOPPED {
        stop_restore(ops, row, &cl)?;
    }
    finish(ops, row, &cl, dump)?;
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
        let Ok(_busy) = crate::switch::DbBusy::take(&name) else {
            eprintln!("[db] {name}: who may use it is still to be set; another change is running, so it is tried again later");
            continue;
        };
        lines.push(match try_again(ops, &row) {
            Ok(()) => format!("{name}: open again to those it is shared with"),
            Err(e) => format!("{name}: still closed to those it is shared with ({})", e.hint()),
        });
    }
    lines
}

#[cfg(test)]
mod waiting_tests {
    /// A step that marks a database as waiting again keeps what the
    /// migrator had on `public` on record, for the step that gives it back.
    #[test]
    fn a_mark_again_keeps_what_public_had() {
        let _g = crate::sql_server_test_lock();
        k2_core::db::init_for_tests();
        let id = uuid::Uuid::new_v4().to_string();
        let row = super::super::DbRow {
            id: id.clone(),
            name: format!("held_{}", &id[..8]),
            project_id: "owner".into(),
            agent_secret_ref: None,
            migrator_secret_ref: None,
            status: "active".into(),
            bind_role: None,
        };
        super::mark(&row, super::STOPPED, true).unwrap();
        super::waiting(|m| {
            m.get_mut(&id).and_then(|v| v.as_object_mut()).unwrap().insert("publicHad".into(), "USAGE,CREATE".into());
            true
        })
        .unwrap();
        super::mark(&row, "the records couldn't be set", true).unwrap();
        let now = super::waiting(|_| false).unwrap();
        assert_eq!(now[&id]["publicHad"], "USAGE,CREATE", "{now:?}");
        assert_eq!(now[&id]["why"], "the records couldn't be set", "{now:?}");
        super::unmark(&id).unwrap();
    }

    /// The Supabase layer counts for a database there now only: a row left
    /// by a dropped one doesn't count for a new database of its name.
    #[test]
    fn the_layer_counts_for_the_database_there_now() {
        let _g = crate::sql_server_test_lock();
        k2_core::db::init_for_tests();
        let (old, new, on) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
        let (name, other) = (format!("lay_{}", &old[..8]), format!("lay_{}", &on[..8]));
        {
            let h = k2_core::db::shared();
            let conn = h.lock();
            for (id, n, status) in [(&old, &name, "dropped"), (&new, &name, "active"), (&on, &other, "active")] {
                conn.execute(
                    "INSERT INTO sql_databases (id, project_id, name, status, created_at) VALUES (?1, 'owner', ?2, ?3, 1)",
                    rusqlite::params![id, n, status],
                )
                .unwrap();
            }
            for (id, n) in [(&old, &name), (&on, &other)] {
                conn.execute(
                    "INSERT INTO app_compat (app_id, database_id, database_name, authenticator_role, authenticator_secret_ref, claims_key_ref, created_by, created_at, updated_at) \
                     VALUES (?1, ?1, ?2, 'a', 'r', 'c', 'owner', 1, 1)",
                    rusqlite::params![id, n],
                )
                .unwrap();
            }
        }
        let on_now = super::layer_dbs();
        assert!(on_now.contains(&other), "{on_now:?}");
        assert!(!on_now.contains(&name), "a dropped database's row counts for its successor: {on_now:?}");
        let h = k2_core::db::shared();
        let conn = h.lock();
        for id in [&old, &new, &on] {
            conn.execute("DELETE FROM app_compat WHERE database_id = ?1", [id]).unwrap();
            conn.execute("DELETE FROM sql_databases WHERE id = ?1", [id]).unwrap();
        }
    }
}

#[cfg(test)]
mod definer_tests {
    /// The definers K2's setup leaves PUBLIC's, read from that setup: by
    /// exact signature, and none it keeps from PUBLIC.
    #[test]
    fn k2s_open_definers_are_named_with_their_arguments() {
        let (helpers, layer) = super::k2_open_definers();
        assert_eq!(helpers, ["k2.actor_info()", "k2.skin_uid()"], "{helpers:?}");
        assert_eq!(layer, ["k2.claims()", "k2.set_claims(text)"], "{layer:?}");
        for not in ["k2.signout_queue_add(uuid, uuid)", "k2.set_principal(uuid)", "k2.clear_principal()", "k2.sessions_write()"] {
            assert!(!helpers.iter().chain(&layer).any(|s| s == not), "{not}");
        }
        let sql = "CREATE OR REPLACE FUNCTION k2.a(x int) RETURNS int SECURITY DEFINER AS $f$ SELECT 1 $f$;\n\
                   CREATE OR REPLACE FUNCTION k2.b() RETURNS int AS $f$ SELECT 'SECURITY DEFINER' $f$;\n\
                   GRANT EXECUTE ON FUNCTION k2.a(integer), k2.b() TO PUBLIC;\n\
                   GRANT EXECUTE ON FUNCTION k2.a(text) TO someone;\n";
        assert_eq!(super::open_definers(sql), ["k2.a(integer)"]);
    }
}

//! K2's own helpers in every workspace database (schema `k2`): the
//! canned SQL `k2 db create` installs as postgres, shared by the daemon
//! and the root helper's restore (0.46.4 drill A). The restore never
//! replays K2's own objects from a dump; it installs these instead, as
//! postgres, before any tenant object exists in the target (no tenant DDL
//! ever runs as postgres), and only the ones the dump lists ([`is_k2_entry`]).

/// The principal helpers. `k2.skin_uid()` is owned by the migrator: the
/// principal lock counts only when the definer (the migrator) owns it, as
/// for `k2.actor_info()`; any other `pg_temp.k2_principal_lock` is ignored.
///
/// `k2.set_principal(uuid)` and `k2.clear_principal()` are the App server's
/// own lane: no EXECUTE for PUBLIC here; [`server_role_grant_sql`] grants
/// them to the database's server login. `k2.skin_uid()` answers the
/// setting only for a session whose login holds that grant (directly or by
/// inheritance, never through PUBLIC or as the function's owner); any other
/// session gets the lock's principal or NULL, whatever the setting says.
///
/// Policies call it once per row when they don't wrap it in a sub-select,
/// so its cost matters (real_pg_helper_speed holds it to a ratio):
/// - no exception block: `to_regclass` answers NULL for a missing lock;
/// - a session with no temp schema can't have a lock at all;
/// - the right is read with `has_function_privilege`, and the ACL itself
///   only when that answer could come from PUBLIC, the function's owner or
///   a superuser. "EXECUTE WITH GRANT OPTION" is true for the owner, its
///   members and a superuser, so a login that may run the function, where
///   PUBLIC may not and that option is false, holds an explicit grant to
///   itself or to a role it inherits: what the ACL check looks for.
///
/// The lock's owner is read before the lock: a table or view the caller
/// made under that name is never planned or opened as the migrator.
pub const PRINCIPAL_HELPERS_SQL: &str = r#"CREATE SCHEMA IF NOT EXISTS k2;
GRANT USAGE ON SCHEMA k2 TO PUBLIC;
CREATE OR REPLACE FUNCTION k2.skin_uid() RETURNS uuid
LANGUAGE plpgsql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, pg_temp
AS $k2fn$
DECLARE
  rel oid;
  fn oid;
  locked uuid;
  setting text;
BEGIN
  IF pg_catalog.pg_my_temp_schema() <> 0 THEN
    rel := pg_catalog.to_regclass('pg_temp.k2_principal_lock');
    IF rel IS NOT NULL AND EXISTS (
      SELECT 1 FROM pg_catalog.pg_class c
      WHERE c.oid = rel
        AND c.relpersistence = 't'
        AND pg_catalog.pg_get_userbyid(c.relowner) = current_user
    ) THEN
      SELECT l.id INTO locked FROM pg_temp.k2_principal_lock l LIMIT 1;
      IF FOUND THEN
        RETURN locked;
      END IF;
    END IF;
    rel := pg_catalog.to_regclass('pg_temp.k2_actor_lock');
    IF rel IS NOT NULL AND EXISTS (
      SELECT 1 FROM pg_catalog.pg_class c
      WHERE c.oid = rel
        AND c.relpersistence = 't'
        AND pg_catalog.pg_get_userbyid(c.relowner) = current_user
    ) THEN
      SELECT l.principal INTO locked FROM pg_temp.k2_actor_lock l LIMIT 1;
      IF FOUND THEN
        RETURN locked;
      END IF;
    END IF;
  END IF;
  setting := nullif(current_setting('k2.skin_principal', true), '');
  IF setting IS NULL THEN
    RETURN NULL;
  END IF;
  fn := pg_catalog.to_regprocedure('k2.set_principal(uuid)');
  IF NOT pg_catalog.has_function_privilege(session_user, fn, 'EXECUTE') THEN
    RETURN NULL;
  END IF;
  IF NOT pg_catalog.has_function_privilege('public', fn, 'EXECUTE')
     AND NOT pg_catalog.has_function_privilege(session_user, fn, 'EXECUTE WITH GRANT OPTION') THEN
    RETURN setting::uuid;
  END IF;
  IF EXISTS (
    SELECT 1
    FROM pg_catalog.pg_proc p, pg_catalog.aclexplode(p.proacl) a
    WHERE p.oid = fn
      AND a.privilege_type = 'EXECUTE'
      AND a.grantee <> 0
      AND a.grantee <> p.proowner
      AND pg_catalog.pg_has_role(session_user, a.grantee, 'USAGE')
  ) THEN
    RETURN setting::uuid;
  END IF;
  RETURN NULL;
END;
$k2fn$;
GRANT EXECUTE ON FUNCTION k2.skin_uid() TO PUBLIC;
CREATE OR REPLACE FUNCTION k2.set_principal(p uuid) RETURNS void
LANGUAGE plpgsql
AS $k2fn$
BEGIN
  PERFORM set_config('k2.skin_principal', COALESCE(p::text, ''), true);
END;
$k2fn$;
REVOKE EXECUTE ON FUNCTION k2.set_principal(uuid) FROM PUBLIC;
CREATE OR REPLACE FUNCTION k2.clear_principal() RETURNS void
LANGUAGE sql
AS $k2fn$
  SELECT set_config('k2.skin_principal', '', true)
$k2fn$;
REVOKE EXECUTE ON FUNCTION k2.clear_principal() FROM PUBLIC;
CREATE OR REPLACE FUNCTION k2.principal_hygiene() RETURNS boolean
LANGUAGE sql
STABLE
AS $k2fn$
  SELECT coalesce(current_setting('k2.skin_principal', true), '') = ''
$k2fn$;
GRANT EXECUTE ON FUNCTION k2.principal_hygiene() TO PUBLIC;
"#;

/// `k2.actor_info()` / `k2.actor_kind()` / `k2.actor()`. `k2.actor_info()`
/// is owned by the migrator.
pub const ACTOR_HELPERS_SQL: &str = r#"CREATE OR REPLACE FUNCTION k2.actor_info() RETURNS jsonb
LANGUAGE plpgsql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, pg_temp
AS $k2fn$
DECLARE
  rel oid;
  info jsonb;
BEGIN
  IF pg_catalog.pg_my_temp_schema() = 0 THEN
    RETURN NULL;
  END IF;
  rel := pg_catalog.to_regclass('pg_temp.k2_actor_lock');
  IF rel IS NULL OR NOT EXISTS (
    SELECT 1 FROM pg_catalog.pg_class c
    WHERE c.oid = rel
      AND c.relpersistence = 't'
      AND pg_catalog.pg_get_userbyid(c.relowner) = current_user
  ) THEN
    RETURN NULL;
  END IF;
  SELECT pg_catalog.jsonb_build_object(
           'kind', l.kind,
           'actor', l.actor,
           'principal', l.principal,
           'pass', l.pass,
           'workspace', l.workspace,
           'on_behalf_of', l.on_behalf_of)
    INTO info
    FROM pg_temp.k2_actor_lock l
    LIMIT 1;
  RETURN info;
END;
$k2fn$;
GRANT EXECUTE ON FUNCTION k2.actor_info() TO PUBLIC;
CREATE OR REPLACE FUNCTION k2.actor_kind() RETURNS text
LANGUAGE sql
STABLE
SET search_path = pg_catalog, pg_temp
AS $k2fn$
  SELECT k2.actor_info() ->> 'kind'
$k2fn$;
GRANT EXECUTE ON FUNCTION k2.actor_kind() TO PUBLIC;
CREATE OR REPLACE FUNCTION k2.actor() RETURNS text
LANGUAGE sql
STABLE
SET search_path = pg_catalog, pg_temp
AS $k2fn$
  SELECT k2.actor_info() ->> 'actor'
$k2fn$;
GRANT EXECUTE ON FUNCTION k2.actor() TO PUBLIC;
"#;

/// The guard K2's internal-table policies call (the boot seal); owned by
/// the migrator.
pub const INTERNAL_TABLE_OK_SQL: &str = r#"CREATE OR REPLACE FUNCTION k2.internal_table_ok() RETURNS boolean
LANGUAGE plpgsql
STABLE
SET search_path = pg_catalog, pg_temp
AS $k2fn$
BEGIN
  IF k2.skin_uid() IS NOT NULL THEN
    RAISE EXCEPTION 'permission denied for an internal table' USING ERRCODE = 'insufficient_privilege';
  END IF;
  RETURN true;
END;
$k2fn$;
GRANT EXECUTE ON FUNCTION k2.internal_table_ok() TO PUBLIC;
"#;

/// The mark K2 puts on its own roles, as a comment on the role:
/// `k2:platform:<kind>:<database>`. Only a superuser (or whoever manages the
/// role) may set one, so an App's role can't carry it.
pub const PLATFORM_MARK: &str = "k2:platform:";

/// The query behind `k2.platform_roles()`: built-in names only, so it means
/// the same wherever it runs.
macro_rules! platform_roles_query {
    () => {
        r#"  SELECT r.rolname::text AS name,
         CASE WHEN pg_catalog.split_part(d.description, ':', 4) = pg_catalog.current_database() THEN pg_catalog.split_part(d.description, ':', 3) ELSE 'shared' END AS kind,
         pg_catalog.current_database()::text AS database
  FROM pg_catalog.pg_roles r
  JOIN pg_catalog.pg_shdescription d ON d.objoid = r.oid AND d.classoid = 'pg_catalog.pg_authid'::pg_catalog.regclass
  WHERE pg_catalog.starts_with(d.description, 'k2:platform:')
    AND (pg_catalog.split_part(d.description, ':', 4) = pg_catalog.current_database()
      OR EXISTS (
        SELECT 1 FROM pg_catalog.pg_database b, pg_catalog.aclexplode(b.datacl) a
        WHERE b.datname = pg_catalog.current_database() AND a.grantee = r.oid AND a.privilege_type = 'CONNECT'))
  ORDER BY 1"#
    };
}

/// What `k2.platform_roles()` answers (`name`, `kind`, `database`), as a
/// query. K2 itself asks with this, never through the function: the
/// function lives in a database whose owner may replace it.
pub const PLATFORM_ROLES_QUERY: &str = platform_roles_query!();

/// `k2.platform_roles()`: K2's own roles of this database, for checks that
/// look for stray logins. Its columns are `name`, `kind`, `database`, all
/// text, in that order, and don't change. It reads the marks
/// ([`PLATFORM_MARK`]), so its text is the same in every database. A role
/// marked for another database that may enter this one is `shared`. Never
/// PUBLIC's: [`platform_readers_sql`] says who may call it. For the
/// database's own use: K2 asks with [`PLATFORM_ROLES_QUERY`]. The migrator's,
/// like any function of the database's, so a root helper that doesn't know
/// it yet moves it along with the rest.
pub const PLATFORM_ROLES_SQL: &str = concat!(
    "CREATE OR REPLACE FUNCTION k2.platform_roles() RETURNS TABLE (name text, kind text, database text)\n\
     LANGUAGE sql\nSTABLE\nSET search_path = pg_catalog, pg_temp\nAS $k2fn$\n",
    platform_roles_query!(),
    "\n$k2fn$;\nREVOKE EXECUTE ON FUNCTION k2.platform_roles() FROM PUBLIC;\n"
);

/// K2's functions in schema `k2`, as `pg_restore -l` names them, with
/// whether the migrator owns them (else postgres).
pub const K2_FUNCTIONS: [(&str, bool); 9] = [
    ("skin_uid()", true),
    ("set_principal(uuid)", false),
    ("clear_principal()", false),
    ("principal_hygiene()", false),
    ("actor_info()", true),
    ("actor_kind()", false),
    ("actor()", false),
    ("internal_table_ok()", true),
    ("platform_roles()", true),
];

/// Built-in functions that run SQL given to them as text (or read a whole
/// table, schema or database by name): the parse filter can't see that
/// SQL, so the App-session lane refuses them by name and K2 takes EXECUTE
/// on them from PUBLIC in every database it manages. From PG17's
/// pg_catalog (the real-Postgres check lists the catalog's candidates).
/// `pg_dump` writes each of those down, and a restore as the database's
/// owner leaves them out ([`is_runner_acl`]).
pub const STRING_RUNNERS: &[&str] = &[
    "query_to_xml",
    "query_to_xmlschema",
    "query_to_xml_and_xmlschema",
    "cursor_to_xml",
    "cursor_to_xmlschema",
    "table_to_xml",
    "table_to_xmlschema",
    "table_to_xml_and_xmlschema",
    "schema_to_xml",
    "schema_to_xmlschema",
    "schema_to_xml_and_xmlschema",
    "database_to_xml",
    "database_to_xmlschema",
    "database_to_xml_and_xmlschema",
    "ts_stat",
    "ts_rewrite",
];

/// Superuser SQL: EXECUTE on every overload of [`STRING_RUNNERS`] taken
/// from PUBLIC in this database, and on the extension functions of the same
/// kind (tablefunc's, dblink's). Idempotent.
pub fn revoke_string_runners_sql() -> String {
    let names = STRING_RUNNERS.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(", ");
    format!(
        "DO $k2runners$\nDECLARE f regprocedure;\nBEGIN\n  FOR f IN SELECT p.oid::regprocedure FROM pg_catalog.pg_proc p \
         WHERE (p.proname IN ({names}) OR p.proname LIKE 'crosstab%' OR p.proname = 'connectby' OR p.proname LIKE 'dblink%') \
         AND (p.pronamespace = 'pg_catalog'::regnamespace OR EXISTS (SELECT 1 FROM pg_catalog.pg_depend d \
         WHERE d.classid = 'pg_catalog.pg_proc'::regclass AND d.objid = p.oid AND d.deptype = 'e')) LOOP\n    \
         EXECUTE format('REVOKE EXECUTE ON FUNCTION %s FROM PUBLIC', f);\n  END LOOP;\nEND\n$k2runners$;\n"
    )
}

/// The functions only the database's server login may run (the App
/// server's own principal lane).
pub const SERVER_ONLY_FUNCTIONS: [&str; 2] = ["set_principal(uuid)", "clear_principal()"];

/// The database's server login: `<db>_agent` beside `<db>_migrator`, the
/// login an App's own server connects as (`k2 db dsn` / `k2 db run`; an
/// App's own login from `k2 app db connect` on a database its workspace
/// owns is a member of it). `None`: not a K2 migrator name.
pub fn server_role_for_migrator(migrator: &str) -> Option<String> {
    let base = migrator.strip_suffix("_migrator").filter(|b| !b.is_empty())?;
    let role = format!("{base}_agent");
    crate::pg_major::role_name_ok(&role).then_some(role)
}

/// What [`server_role_grant_sql`] prints when the server login exists.
pub const SERVER_LOGIN_PRESENT: &str = "k2-server-login: present";
/// What [`server_role_grant_sql`] prints when it doesn't (nothing granted).
pub const SERVER_LOGIN_MISSING: &str = "k2-server-login: missing";

/// A role with the comment it must carry: a name alone doesn't say whose a
/// role is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkedRole {
    pub role: String,
    pub mark: String,
}

fn literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Is the role `x` (a row of `pg_roles`) one of `roles`, or one of `marked`
/// with its mark?
fn is_one_of(roles: &[&str], marked: &[MarkedRole]) -> String {
    let mut s = format!("x.rolname = ANY (ARRAY[{}]::text[])", roles.iter().map(|r| literal(r)).collect::<Vec<_>>().join(", "));
    for m in marked.iter().filter(|m| !roles.contains(&m.role.as_str())) {
        // A role with no comment has no mark: never NULL here.
        s.push_str(&format!(" OR (x.rolname = {} AND coalesce(pg_catalog.shobj_description(x.oid, 'pg_authid'), '') = {})", literal(&m.role), literal(&m.mark)));
    }
    format!("({s})")
}

/// EXECUTE on `functions` for `roles` and `marked` and no one else: any
/// other grantee's is taken away, and each role that exists (a marked one
/// with its mark) gets it. The functions' owner is left out of it.
fn only_these_run_sql(tag: &str, functions: &[&str], roles: &[&str], marked: &[MarkedRole]) -> String {
    let fns = functions.iter().map(|f| format!("'k2.{f}'")).collect::<Vec<_>>().join(", ");
    let who = is_one_of(roles, marked);
    format!(
        "DO ${tag}$\n\
         DECLARE\n\
           f regprocedure;\n\
           r text;\n\
         BEGIN\n\
           FOREACH f IN ARRAY ARRAY[{fns}]::regprocedure[] LOOP\n\
             FOR r IN SELECT DISTINCT x.rolname::text FROM pg_catalog.pg_proc p, pg_catalog.aclexplode(p.proacl) a, pg_catalog.pg_roles x\n\
               WHERE p.oid = f AND a.privilege_type = 'EXECUTE' AND a.grantee = x.oid AND a.grantee <> p.proowner AND NOT {who}\n\
             LOOP\n\
               EXECUTE pg_catalog.format('REVOKE EXECUTE ON FUNCTION %s FROM %I', f, r);\n\
             END LOOP;\n\
             FOR r IN SELECT x.rolname::text FROM pg_catalog.pg_roles x WHERE {who} LOOP\n\
               EXECUTE pg_catalog.format('GRANT EXECUTE ON FUNCTION %s TO %I', f, r);\n\
             END LOOP;\n\
           END LOOP;\n\
         END\n\
         ${tag}$;\n"
    )
}

/// EXECUTE on [`SERVER_ONLY_FUNCTIONS`] for the server login `role`, the
/// roles of the database its agent gave it to (`also`, from K2's records),
/// and no one else: never PUBLIC, the functions owned by the superuser that
/// runs it, any other grantee's EXECUTE taken away. A grant is made only
/// when the role exists; the last statement prints [`SERVER_LOGIN_PRESENT`]
/// or [`SERVER_LOGIN_MISSING`]. Idempotent; run as the superuser after the
/// helpers.
pub fn server_role_grant_sql(role: &str, also: &[MarkedRole]) -> String {
    let lit = literal(role);
    format!(
        "REVOKE EXECUTE ON FUNCTION k2.set_principal(uuid) FROM PUBLIC;\n\
         REVOKE EXECUTE ON FUNCTION k2.clear_principal() FROM PUBLIC;\n\
         ALTER FUNCTION k2.set_principal(uuid) OWNER TO CURRENT_USER;\n\
         ALTER FUNCTION k2.clear_principal() OWNER TO CURRENT_USER;\n\
         {only}\
         SELECT CASE WHEN EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = {lit}) \
         THEN '{SERVER_LOGIN_PRESENT}' ELSE '{SERVER_LOGIN_MISSING}' END;",
        only = only_these_run_sql("k2srv", &SERVER_ONLY_FUNCTIONS, &[role], also),
    )
}

/// EXECUTE on `k2.platform_roles()` for `readers` (the database's everyday
/// login, the inspect login), `marked` (its owner role) and no one else. Run
/// as the superuser after the function's owner is set.
pub fn platform_readers_sql(readers: &[String], marked: &[MarkedRole]) -> String {
    let who: Vec<&str> = readers.iter().map(String::as_str).collect();
    format!(
        "REVOKE EXECUTE ON FUNCTION k2.platform_roles() FROM PUBLIC;\n{}",
        only_these_run_sql("k2plat", &["platform_roles()"], &who, marked)
    )
}

fn all_sql() -> String {
    [PRINCIPAL_HELPERS_SQL, ACTOR_HELPERS_SQL, INTERNAL_TABLE_OK_SQL, PLATFORM_ROLES_SQL].concat()
}

/// One function's canned `CREATE OR REPLACE` + its `GRANT` (or, for
/// [`SERVER_ONLY_FUNCTIONS`], its `REVOKE … FROM PUBLIC`).
pub fn function_sql(sig: &str) -> Option<String> {
    K2_FUNCTIONS.iter().find(|(s, _)| *s == sig)?;
    let name = sig.split('(').next()?;
    let all = all_sql();
    let head = format!("CREATE OR REPLACE FUNCTION k2.{name}(");
    let at = all.find(&head)?;
    let rest = &all[at..];
    let end = rest[head.len()..].find("CREATE OR REPLACE FUNCTION").map(|i| i + head.len()).unwrap_or(rest.len());
    Some(rest[..end].to_string())
}

fn owner_ok(owner: &str, migrator: &str) -> bool {
    owner == "postgres" || owner == migrator
}

/// `sig` with its arguments' names, as `pg_restore -l` writes it on the
/// function's ACL and COMMENT entries (`set_principal(p uuid)`; the
/// FUNCTION entry itself says `set_principal(uuid)`). Read from the canned
/// SQL, whose names Postgres keeps.
fn named_sig(sig: &str) -> Option<String> {
    let sql = function_sql(sig)?;
    let rest = sql.strip_prefix("CREATE OR REPLACE FUNCTION k2.")?;
    Some(rest[..=rest.find(')')?].to_string())
}

/// Is this `pg_restore -l` line one of K2's own objects (the schema `k2`
/// itself, or one of [`K2_FUNCTIONS`], its ACL or comment), owned by
/// postgres or the database's migrator? Exact fields only. Those entries
/// are left out of the restore and installed from [`install_sql`].
/// Returns what it is: `"schema"` or the function's signature.
pub fn is_k2_entry(line: &str, migrator: &str) -> Option<String> {
    let f: Vec<&str> = line.split_whitespace().collect();
    let id_ok = f.first().and_then(|x| x.strip_suffix(';')).is_some_and(|x| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit()));
    if !id_ok || f.len() < 7 {
        return None;
    }
    let sig_ok = |s: &str| K2_FUNCTIONS.iter().any(|(k, _)| *k == s);
    // `<id>; 2615 <oid> SCHEMA - k2 <owner>`
    if f.len() == 7 && f[1] == "2615" && f[3] == "SCHEMA" && f[4] == "-" && f[5] == "k2" && owner_ok(f[6], migrator) {
        return Some("schema".into());
    }
    // `<id>; 1255 <oid> FUNCTION k2 <sig> <owner>`
    if f.len() == 7 && f[1] == "1255" && f[3] == "FUNCTION" && f[4] == "k2" && sig_ok(f[5]) && owner_ok(f[6], migrator) {
        return Some(f[5].to_string());
    }
    // `<id>; 0 0 ACL|COMMENT k2 FUNCTION <sig with argument names> <owner>`
    if f.len() >= 8 && f[1] == "0" && f[2] == "0" && (f[3] == "ACL" || f[3] == "COMMENT") && f[4] == "k2" && f[5] == "FUNCTION" && owner_ok(f[f.len() - 1], migrator) {
        let said = f[6..f.len() - 1].join(" ");
        let (sig, _) = K2_FUNCTIONS.iter().find(|(k, _)| *k == said || named_sig(k).is_some_and(|n| n == said))?;
        return Some(format!("{} {sig}", f[3]));
    }
    None
}

/// Is this `pg_restore -l` line the ACL of one of [`STRING_RUNNERS`]
/// (`<id>; 0 0 ACL pg_catalog FUNCTION query_to_xml(…) postgres`)? Only a
/// superuser may run it: as the database's migrator it fails ("permission
/// denied for function query_to_xml") or does nothing. K2's own setup takes
/// them from PUBLIC again after a restore. A grant on any other built-in is
/// not K2's and is left to the restore, which says it can't do it. No
/// schema but Postgres's own can be named `pg_…`, so no object of the
/// dump's own is ever taken for one.
pub fn is_runner_acl(line: &str) -> bool {
    let f: Vec<&str> = line.split_whitespace().collect();
    f.len() >= 8
        && f[0].strip_suffix(';').is_some_and(|x| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit()))
        && f[1..6] == ["0", "0", "ACL", "pg_catalog", "FUNCTION"]
        && f[6].split_once('(').is_some_and(|(name, _)| STRING_RUNNERS.contains(&name))
        && f[f.len() - 1] == "postgres"
}

/// The install the restore runs as postgres for what [`is_k2_entry`] left
/// out: the schema (owned by the migrator, its ACL comes from the dump as
/// the owner), each listed function (canned; owners as `k2 db create`
/// sets them). `None`: the migrator name isn't a role name.
pub fn install_sql(schema: bool, sigs: &[String], migrator: &str) -> Option<String> {
    if !crate::pg_major::role_name_ok(migrator) {
        return None;
    }
    let mut out = String::from("SET check_function_bodies = off;\n");
    if schema {
        out.push_str("CREATE SCHEMA k2;\n");
    }
    for (sig, _) in K2_FUNCTIONS.iter().filter(|(s, _)| sigs.iter().any(|x| x == s)) {
        out.push_str(&function_sql(sig)?);
    }
    for (sig, mig) in K2_FUNCTIONS.iter().filter(|(s, m)| *m && sigs.iter().any(|x| x == s)) {
        let _ = mig;
        out.push_str(&format!("ALTER FUNCTION k2.{sig} OWNER TO \"{migrator}\";\n"));
    }
    // The server-only functions came back with no EXECUTE for PUBLIC; the
    // server login gets it back when it exists on the target (the daemon's
    // setup after a move grants it again in any case).
    if SERVER_ONLY_FUNCTIONS.iter().all(|f| sigs.iter().any(|x| x == f)) {
        if let Some(role) = server_role_for_migrator(migrator) {
            out.push_str(&format!(
                "DO $k2srv$BEGIN IF EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = '{role}') THEN\n\
                 GRANT EXECUTE ON FUNCTION k2.set_principal(uuid) TO \"{role}\";\n\
                 GRANT EXECUTE ON FUNCTION k2.clear_principal() TO \"{role}\";\n\
                 END IF; END$k2srv$;\n"
            ));
        }
    }
    // So may the server login ask for the platform's own roles.
    if sigs.iter().any(|x| x == "platform_roles()") {
        if let Some(role) = server_role_for_migrator(migrator) {
            out.push_str(&format!(
                "DO $k2plat$BEGIN IF EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = '{role}') THEN\n\
                 GRANT EXECUTE ON FUNCTION k2.platform_roles() TO \"{role}\";\n\
                 END IF; END$k2plat$;\n"
            ));
        }
    }
    if schema {
        out.push_str(&format!("ALTER SCHEMA k2 OWNER TO \"{migrator}\";\n"));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_k2_function_has_its_canned_sql() {
        for (sig, _) in K2_FUNCTIONS {
            let s = function_sql(sig).unwrap_or_else(|| panic!("{sig}"));
            let name = sig.split('(').next().unwrap();
            assert!(s.starts_with(&format!("CREATE OR REPLACE FUNCTION k2.{name}(")), "{s}");
            assert_eq!(s.matches("CREATE OR REPLACE FUNCTION").count(), 1, "{s}");
            if SERVER_ONLY_FUNCTIONS.contains(&sig) || sig == "platform_roles()" {
                assert!(s.contains(&format!("REVOKE EXECUTE ON FUNCTION k2.{sig} FROM PUBLIC;")), "{s}");
                assert!(!s.contains("GRANT EXECUTE"), "no grant to anyone in the canned SQL: {s}");
            } else {
                assert!(s.contains(&format!("GRANT EXECUTE ON FUNCTION k2.{name}(")), "{s}");
            }
        }
        assert!(function_sql("evil()").is_none());
    }

    #[test]
    fn only_the_server_login_runs_set_principal() {
        let all = all_sql();
        for f in SERVER_ONLY_FUNCTIONS {
            assert!(!all.contains(&format!("GRANT EXECUTE ON FUNCTION k2.{f} TO PUBLIC")), "{f}: {all}");
            assert!(all.contains(&format!("REVOKE EXECUTE ON FUNCTION k2.{f} FROM PUBLIC;")), "{f}: {all}");
        }
        assert_eq!(all.matches("TO PUBLIC").count(), 7, "schema USAGE and the other six helpers keep PUBLIC: {all}");
        let g = server_role_grant_sql("ws_jobs_agent", &[]);
        assert!(
            g.starts_with(
                "REVOKE EXECUTE ON FUNCTION k2.set_principal(uuid) FROM PUBLIC;\n\
                 REVOKE EXECUTE ON FUNCTION k2.clear_principal() FROM PUBLIC;\n\
                 ALTER FUNCTION k2.set_principal(uuid) OWNER TO CURRENT_USER;\n\
                 ALTER FUNCTION k2.clear_principal() OWNER TO CURRENT_USER;\n"
            ),
            "{g}"
        );
        // Any other grantee loses EXECUTE; the server login gets it only
        // when it exists; the last line says which.
        assert!(g.contains("AND a.grantee <> p.proowner AND NOT (x.rolname = ANY (ARRAY['ws_jobs_agent']::text[]))"), "{g}");
        assert!(g.contains("EXECUTE pg_catalog.format('REVOKE EXECUTE ON FUNCTION %s FROM %I', f, r);"), "{g}");
        let cond = g.find("FROM pg_catalog.pg_roles x WHERE (x.rolname = ANY (ARRAY['ws_jobs_agent']::text[])) LOOP").expect("only a role that exists");
        let grant = g.find("EXECUTE pg_catalog.format('GRANT EXECUTE ON FUNCTION %s TO %I', f, r);").expect("grant");
        assert!(cond < grant, "{g}");
        // The roles the database's agent gave it to keep it, by their marks.
        let one = |role: &str| MarkedRole { role: role.into(), mark: "k2:dbrole:1".into() };
        let two = server_role_grant_sql("ws_jobs_agent", &[one("ws_jobs__server"), one("ws_jobs_agent")]);
        let who = "(x.rolname = ANY (ARRAY['ws_jobs_agent']::text[]) OR (x.rolname = 'ws_jobs__server' AND coalesce(pg_catalog.shobj_description(x.oid, 'pg_authid'), '') = 'k2:dbrole:1'))";
        assert_eq!(two.matches(who).count(), 2, "{two}");
        assert!(!g.contains("TO PUBLIC"), "{g}");
        assert!(g.trim_end().ends_with(&format!("THEN '{SERVER_LOGIN_PRESENT}' ELSE '{SERVER_LOGIN_MISSING}' END;")), "{g}");
        assert!(server_role_grant_sql("o'brien", &[]).contains("ARRAY['o''brien']"), "literal quoted");
        assert_eq!(server_role_for_migrator("ws_jobs_migrator").as_deref(), Some("ws_jobs_agent"));
        assert_eq!(server_role_for_migrator("_migrator"), None);
        assert_eq!(server_role_for_migrator("ws_jobs_owner"), None);
        // skin_uid honours the setting only for a holder of that grant.
        let skin = function_sql("skin_uid()").unwrap();
        assert!(skin.contains("pg_catalog.to_regprocedure('k2.set_principal(uuid)')"), "{skin}");
        assert!(skin.contains("a.grantee <> 0"), "never through PUBLIC: {skin}");
        assert!(skin.contains("a.grantee <> p.proowner"), "never as the owner: {skin}");
        assert!(skin.contains("pg_catalog.pg_has_role(session_user, a.grantee, 'USAGE')"), "{skin}");
        // The short way counts only when neither PUBLIC, the owner nor a
        // superuser can be the reason for the right.
        let public = skin.find("IF NOT pg_catalog.has_function_privilege('public', fn, 'EXECUTE')\n     AND NOT pg_catalog.has_function_privilege(session_user, fn, 'EXECUTE WITH GRANT OPTION') THEN\n    RETURN setting::uuid;").expect("short way");
        assert!(public < skin.find("aclexplode").unwrap(), "{skin}");
        assert!(!all.contains("EXCEPTION\n"), "no exception block: each one costs a subtransaction per row: {all}");
        let lock = skin.find("pg_temp.k2_principal_lock l").unwrap();
        let actor = skin.find("pg_temp.k2_actor_lock l").unwrap();
        let setting = skin.find("current_setting('k2.skin_principal', true)").unwrap();
        assert!(lock < actor && actor < setting, "the locks win over the setting: {skin}");
    }

    #[test]
    fn the_install_grants_the_server_login_back() {
        let sigs: Vec<String> = K2_FUNCTIONS.iter().map(|(s, _)| s.to_string()).collect();
        let s = install_sql(false, &sigs, "ws_jobs_migrator").unwrap();
        assert!(s.contains("REVOKE EXECUTE ON FUNCTION k2.set_principal(uuid) FROM PUBLIC;"), "{s}");
        assert!(s.contains("WHERE rolname = 'ws_jobs_agent') THEN\nGRANT EXECUTE ON FUNCTION k2.set_principal(uuid) TO \"ws_jobs_agent\";"), "{s}");
        assert!(s.contains("GRANT EXECUTE ON FUNCTION k2.clear_principal() TO \"ws_jobs_agent\";"), "{s}");
        assert!(!s.contains("set_principal(uuid) TO PUBLIC"), "{s}");
        // Not a K2 migrator name: no grant (the daemon's setup grants it).
        let s = install_sql(false, &sigs, "someone").unwrap();
        assert!(!s.contains("GRANT EXECUTE ON FUNCTION k2.set_principal"), "{s}");
    }

    #[test]
    fn k2_entries_are_matched_exactly() {
        let mig = "ws_jobs_migrator";
        assert_eq!(is_k2_entry("7; 2615 16500 SCHEMA - k2 ws_jobs_migrator", mig).as_deref(), Some("schema"));
        assert_eq!(is_k2_entry("7; 2615 16500 SCHEMA - k2 postgres", mig).as_deref(), Some("schema"));
        assert_eq!(is_k2_entry("9; 1255 16510 FUNCTION k2 actor() postgres", mig).as_deref(), Some("actor()"));
        assert_eq!(is_k2_entry("9; 1255 16511 FUNCTION k2 set_principal(uuid) postgres", mig).as_deref(), Some("set_principal(uuid)"));
        assert_eq!(is_k2_entry("10; 0 0 ACL k2 FUNCTION skin_uid() ws_jobs_migrator", mig).as_deref(), Some("ACL skin_uid()"));
        // The ACL and COMMENT entries name the arguments (pg_restore 16, 17).
        assert_eq!(is_k2_entry("3570; 0 0 ACL k2 FUNCTION set_principal(p uuid) postgres", mig).as_deref(), Some("ACL set_principal(uuid)"));
        assert_eq!(is_k2_entry("3570; 0 0 COMMENT k2 FUNCTION set_principal(p uuid) postgres", mig).as_deref(), Some("COMMENT set_principal(uuid)"));
        for not in [
            "9; 1255 16510 FUNCTION k2 whoami() ws_jobs_migrator",
            "9; 1255 16510 FUNCTION public actor() postgres",
            "9; 1255 16510 FUNCTION k2 actor() someone_else",
            "9; 1255 16510 FUNCTION k2 actor() postgres extra",
            "7; 2615 16500 SCHEMA - k2x ws_jobs_migrator",
            "7; 2615 16500 SCHEMA - evil ws_jobs_migrator",
            "10; 0 0 ACL - SCHEMA k2 ws_jobs_migrator",
            "x; 1255 16510 FUNCTION k2 actor() postgres",
            "11; 1259 16520 TABLE k2 actor() postgres",
            "10; 0 0 ACL k2 FUNCTION set_principal(q uuid) postgres",
            "10; 0 0 ACL k2 FUNCTION set_principal(p uuid, n integer) postgres",
            "10; 0 0 ACL k2 FUNCTION set_principal(p uuid) someone_else",
            "10; 0 0 ACL k2 FUNCTION whoami(p uuid) postgres",
            "10; 0 0 ACL public FUNCTION set_principal(p uuid) postgres",
        ] {
            assert_eq!(is_k2_entry(not, mig), None, "{not}");
        }
    }

    #[test]
    fn the_hardenings_revokes_are_told_from_the_dumps_own() {
        assert!(is_runner_acl("3576; 0 0 ACL pg_catalog FUNCTION query_to_xml(query text, nulls boolean, tableforest boolean, targetns text) postgres"));
        assert!(is_runner_acl("3587; 0 0 ACL pg_catalog FUNCTION ts_stat(query text, OUT word text, OUT ndoc integer, OUT nentry integer) postgres"));
        for not in [
            "3589; 0 0 ACL public FUNCTION crosstab(text) postgres",
            "3589; 0 0 ACL public FUNCTION query_to_xml(text) ws_jobs_migrator",
            "3589; 0 0 ACL pg_catalog FUNCTION pg_read_file(filename text) postgres",
            "3589; 0 0 ACL pg_catalog FUNCTION query_to_xml(query text) ws_jobs_migrator",
            "3568; 0 0 ACL app FUNCTION pg_catalog() ws_jobs_migrator",
            "240; 1255 16414 FUNCTION pg_catalog x() postgres",
            "12; 1259 16530 TABLE public x 13; 0 0 ACL pg_catalog FUNCTION y() ws_jobs_migrator",
            "3564; 0 0 ACL - SCHEMA pg_catalog postgres",
            "2166; 826 16389 DEFAULT ACL pg_catalog DEFAULT PRIVILEGES FOR TABLES ws_jobs_migrator",
            "; 0 0 ACL pg_catalog FUNCTION y() postgres",
        ] {
            assert!(!is_runner_acl(not), "{not}");
        }
    }

    #[test]
    fn the_install_is_canned_and_sets_k2s_owners() {
        let sigs: Vec<String> = ["actor()", "skin_uid()", "actor_info()"].iter().map(|s| s.to_string()).collect();
        let s = install_sql(true, &sigs, "ws_jobs_migrator").unwrap();
        assert!(s.starts_with("SET check_function_bodies = off;\nCREATE SCHEMA k2;\n"), "{s}");
        assert!(s.find("FUNCTION k2.skin_uid(").unwrap() < s.find("FUNCTION k2.actor_info(").unwrap());
        assert!(s.find("FUNCTION k2.actor_info(").unwrap() < s.find("FUNCTION k2.actor() RETURNS").unwrap(), "canned order");
        assert!(s.contains("ALTER FUNCTION k2.skin_uid() OWNER TO \"ws_jobs_migrator\";"));
        assert!(s.contains("ALTER FUNCTION k2.actor_info() OWNER TO \"ws_jobs_migrator\";"));
        assert!(!s.contains("ALTER FUNCTION k2.actor() OWNER"), "postgres keeps it");
        assert!(!s.contains("FUNCTION k2.set_principal(p uuid)"), "only what the dump lists");
        assert!(!s.contains("GRANT EXECUTE ON FUNCTION k2.set_principal"), "only what the dump lists");
        assert!(s.trim_end().ends_with("ALTER SCHEMA k2 OWNER TO \"ws_jobs_migrator\";"));
        assert!(install_sql(true, &sigs, "x\"; DROP").is_none());
        assert_eq!(install_sql(false, &[], "ws_jobs_migrator").unwrap(), "SET check_function_bodies = off;\n");
    }
}

//! What a database's catalog says about its roles and rights, as lines of
//! text, and what changed between two looks at it. Every privileged step
//! takes one before and one after, in the same session, and keeps both
//! hashes and the first changes.
//!
//! The lines cover roles (attributes, memberships with their options,
//! settings), rights (database, schemas, tables, columns, sequences,
//! functions, types, default privileges), owners, and policies. [`PARTS`] is
//! the list to add to when a step can change something else.
//!
//! The SQL runs as the superuser with `search_path` pinned to pg_catalog,
//! so the plain names below are Postgres's own. The two looks are temporary
//! tables of the session.

use crate::ops::pg_quote_literal;

/// The changes kept and shown.
pub const SHOWN: usize = 50;
/// One change's longest text.
const LINE: usize = 400;

/// `grantee may A,B` lines of one kind of object.
fn rights(kind: &str, name: &str, acl: &str, default: &str, owner: &str, from: &str) -> String {
    format!(
        "SELECT 'right on {kind} ' || {name} || ': ' || CASE WHEN a.grantee = 0 THEN 'everyone' ELSE pg_get_userbyid(a.grantee)::text END || ' may ' || \
         string_agg(a.privilege_type || CASE WHEN a.is_grantable THEN ' (and pass it on)' ELSE '' END, ', ' ORDER BY a.privilege_type) AS line \
         FROM {from}, aclexplode(coalesce({acl}, acldefault('{default}', {owner}))) a GROUP BY {name}, a.grantee"
    )
}

/// Not Postgres's own schemas, nor anyone's temporary ones.
const USER_SCHEMA: &str = "left(n.nspname, 3) <> 'pg_' AND n.nspname <> 'information_schema'";

/// The parts of a look. `scope`: the roles whose attributes, memberships
/// and settings are listed, as an array literal of names. A membership or a
/// setting of a role outside it isn't listed: that role is another
/// database's business.
fn parts(scope: &str) -> Vec<String> {
    let mine = format!(
        "(SELECT r.oid FROM pg_roles r WHERE r.rolname = ANY ({scope}) \
         UNION SELECT a.grantee FROM pg_database d, aclexplode(d.datacl) a WHERE d.datname = current_database())"
    );
    vec![
        format!(
            "SELECT 'role ' || r.rolname || ': ' || concat_ws(', ', CASE WHEN r.rolcanlogin THEN 'can log in' ELSE 'can''t log in' END, \
             CASE WHEN r.rolbypassrls THEN 'skips row security' END, CASE WHEN r.rolsuper THEN 'superuser' END, \
             CASE WHEN r.rolcreaterole THEN 'makes roles' END, CASE WHEN r.rolcreatedb THEN 'makes databases' END, \
             CASE WHEN r.rolreplication THEN 'replication' END, CASE WHEN NOT r.rolinherit THEN 'no inherit' END, \
             CASE WHEN r.rolconnlimit >= 0 THEN 'at most ' || r.rolconnlimit || ' connections' END) AS line \
             FROM pg_roles r WHERE r.oid IN {mine}"
        ),
        format!(
            "SELECT 'member ' || m.rolname || ' of ' || g.rolname || ': inherit ' || CASE WHEN am.inherit_option THEN 'yes' ELSE 'no' END || \
             ', set ' || CASE WHEN am.set_option THEN 'yes' ELSE 'no' END || ', admin ' || CASE WHEN am.admin_option THEN 'yes' ELSE 'no' END AS line \
             FROM pg_auth_members am JOIN pg_roles g ON g.oid = am.roleid JOIN pg_roles m ON m.oid = am.member \
             WHERE am.member IN {mine} AND (am.roleid IN {mine} OR left(g.rolname, 3) = 'pg_')"
        ),
        format!(
            "SELECT 'setting of ' || r.rolname || CASE WHEN s.setdatabase = 0 THEN ' everywhere: ' ELSE ' in this database: ' END || c AS line \
             FROM pg_db_role_setting s JOIN pg_roles r ON r.oid = s.setrole, unnest(s.setconfig) c \
             WHERE s.setrole IN {mine} AND s.setdatabase IN (0, (SELECT oid FROM pg_database WHERE datname = current_database()))"
        ),
        rights("database", "d.datname::text", "d.datacl", "d", "d.datdba", "(SELECT * FROM pg_database WHERE datname = current_database()) d"),
        rights("schema", "n.nspname::text", "n.nspacl", "n", "n.nspowner", &format!("(SELECT * FROM pg_namespace n WHERE {USER_SCHEMA}) n")),
        rights(
            "table",
            "c.oid::regclass::text",
            "c.relacl",
            "r",
            "c.relowner",
            &format!("(SELECT c.* FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f') AND {USER_SCHEMA}) c"),
        ),
        rights(
            "sequence",
            "c.oid::regclass::text",
            "c.relacl",
            "s",
            "c.relowner",
            &format!("(SELECT c.* FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.relkind = 'S' AND {USER_SCHEMA}) c"),
        ),
        // A column has no default rights: only the granted ones.
        format!(
            "SELECT 'right on column ' || c.oid::regclass::text || '.' || quote_ident(t.attname) || ': ' || \
             CASE WHEN a.grantee = 0 THEN 'everyone' ELSE pg_get_userbyid(a.grantee)::text END || ' may ' || \
             string_agg(a.privilege_type || CASE WHEN a.is_grantable THEN ' (and pass it on)' ELSE '' END, ', ' ORDER BY a.privilege_type) AS line \
             FROM pg_attribute t JOIN pg_class c ON c.oid = t.attrelid JOIN pg_namespace n ON n.oid = c.relnamespace, aclexplode(t.attacl) a \
             WHERE t.attacl IS NOT NULL AND NOT t.attisdropped AND {USER_SCHEMA} GROUP BY c.oid, t.attname, a.grantee"
        ),
        rights(
            "function",
            "p.oid::regprocedure::text",
            "p.proacl",
            "f",
            "p.proowner",
            &format!("(SELECT p.oid, p.proacl, p.proowner FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE {USER_SCHEMA}) p"),
        ),
        rights(
            "type",
            "t.oid::regtype::text",
            "t.typacl",
            "T",
            "t.typowner",
            &format!(
                "(SELECT t.oid, t.typacl, t.typowner FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace \
                 WHERE t.typtype IN ('e', 'd', 'r') AND {USER_SCHEMA}) t"
            ),
        ),
        "SELECT 'default right, made by ' || pg_get_userbyid(d.defaclrole) || coalesce(' in ' || n.nspname, '') || ' on ' || \
         CASE d.defaclobjtype WHEN 'r' THEN 'tables' WHEN 'S' THEN 'sequences' WHEN 'f' THEN 'functions' WHEN 'T' THEN 'types' ELSE 'schemas' END || ': ' || \
         CASE WHEN a.grantee = 0 THEN 'everyone' ELSE pg_get_userbyid(a.grantee)::text END || ' may ' || string_agg(a.privilege_type, ', ' ORDER BY a.privilege_type) AS line \
         FROM pg_default_acl d LEFT JOIN pg_namespace n ON n.oid = d.defaclnamespace, aclexplode(d.defaclacl) a GROUP BY d.oid, d.defaclrole, d.defaclobjtype, n.nspname, a.grantee"
            .to_string(),
        format!(
            "SELECT 'owner of ' || CASE c.relkind WHEN 'S' THEN 'sequence ' WHEN 'v' THEN 'view ' WHEN 'm' THEN 'view ' ELSE 'table ' END || \
             c.oid::regclass::text || ': ' || pg_get_userbyid(c.relowner) AS line FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f', 'S') AND {USER_SCHEMA}"
        ),
        format!("SELECT 'owner of schema ' || n.nspname || ': ' || pg_get_userbyid(n.nspowner) AS line FROM pg_namespace n WHERE {USER_SCHEMA}"),
        format!(
            "SELECT 'policy ' || quote_ident(p.polname) || ' on ' || c.oid::regclass::text || ': ' || \
             CASE p.polcmd WHEN 'r' THEN 'SELECT' WHEN 'a' THEN 'INSERT' WHEN 'w' THEN 'UPDATE' WHEN 'd' THEN 'DELETE' ELSE 'ALL' END || \
             CASE WHEN p.polpermissive THEN '' ELSE ' restrictive' END || ' to ' || \
             (SELECT string_agg(CASE WHEN x = 0 THEN 'everyone' ELSE pg_get_userbyid(x)::text END, ', ' ORDER BY x) FROM unnest(p.polroles) x) || \
             coalesce(' using ' || pg_get_expr(p.polqual, p.polrelid), '') || coalesce(' with check ' || pg_get_expr(p.polwithcheck, p.polrelid), '') AS line \
             FROM pg_policy p JOIN pg_class c ON c.oid = p.polrelid JOIN pg_namespace n ON n.oid = c.relnamespace WHERE {USER_SCHEMA}"
        ),
    ]
}

/// A temporary table `name` of the database's lines now. `roles`: the real
/// names of the database's roles (see [`parts`]); one that doesn't exist yet
/// is simply not there.
pub fn take_sql(name: &str, roles: &[String]) -> String {
    let scope = format!(
        "ARRAY[{}]::text[]",
        roles.iter().map(|r| pg_quote_literal(r)).collect::<Vec<_>>().join(", ")
    );
    format!(
        "CREATE TEMP TABLE {name} AS SELECT DISTINCT translate(line, chr(10) || chr(13), '  ') AS line FROM (\n{}\n) x;\n",
        parts(&scope).join("\nUNION ALL\n")
    )
}

/// The two looks' hashes, how many lines differ, and the first of them.
pub fn compare_sql(before: &str, after: &str) -> String {
    let hash = |which: &str, t: &str| {
        format!("SELECT 'k2snap|{which}|' || md5(coalesce(string_agg(line, chr(10) ORDER BY line COLLATE \"C\"), '')) FROM pg_temp.{t};\n")
    };
    let gone = format!("SELECT line FROM pg_temp.{before} EXCEPT SELECT line FROM pg_temp.{after}");
    let came = format!("SELECT line FROM pg_temp.{after} EXCEPT SELECT line FROM pg_temp.{before}");
    format!(
        "{}{}SELECT 'k2snap|count|' || ((SELECT count(*) FROM ({gone}) g) + (SELECT count(*) FROM ({came}) c));\n\
         SELECT 'k2chg|' || sign || left(line, {LINE}) FROM (SELECT '- ' AS sign, line FROM ({gone}) g UNION ALL SELECT '+ ', line FROM ({came}) c) x \
         ORDER BY line COLLATE \"C\", sign DESC LIMIT {SHOWN};\n",
        hash("before", before),
        hash("after", after),
    )
}

/// What [`compare_sql`] printed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Diff {
    pub before: String,
    pub after: String,
    pub count: i64,
    pub changes: Vec<String>,
}

/// `None`: the output isn't a whole comparison.
pub fn read(out: &str) -> Option<Diff> {
    let mut d = Diff::default();
    let mut seen = 0;
    for l in out.lines() {
        if let Some(h) = l.strip_prefix("k2snap|before|") {
            d.before = h.trim().to_string();
            seen += 1;
        } else if let Some(h) = l.strip_prefix("k2snap|after|") {
            d.after = h.trim().to_string();
            seen += 1;
        } else if let Some(n) = l.strip_prefix("k2snap|count|") {
            d.count = n.trim().parse().ok()?;
            seen += 1;
        } else if let Some(c) = l.strip_prefix("k2chg|") {
            d.changes.push(c.to_string());
        }
    }
    (seen == 3).then_some(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_comparison_is_read_back_whole_or_not_at_all() {
        let out = "SET\nCREATE ROLE\nk2snap|before|aa\nk2snap|after|bb\nk2snap|count|2\nk2chg|- role x: can't log in\nk2chg|+ role x: can log in\n";
        assert_eq!(
            read(out),
            Some(Diff { before: "aa".into(), after: "bb".into(), count: 2, changes: vec!["- role x: can't log in".into(), "+ role x: can log in".into()] })
        );
        assert_eq!(read("k2snap|before|aa\nk2snap|after|bb\n"), None);
        assert_eq!(read(""), None);
    }

    #[test]
    fn a_roles_name_is_quoted_into_the_look() {
        let s = take_sql("k2_before", &["jobs__loader".into(), "o'x".into()]);
        assert!(s.contains("ARRAY['jobs__loader', 'o''x']::text[]"), "{s}");
        assert!(s.starts_with("CREATE TEMP TABLE k2_before AS "), "{s}");
    }
}

//! Can the database's migration login, which makes `db dump`, read all of
//! it? The roles an agent makes never own anything (they get no CREATE; the
//! owner role has no session yet), so a table it can't read was given to
//! another role by hand. `db dump` says so before it starts, and `db doctor`
//! in the same words.

use super::{cluster_of_row, su_psql, DbRow, OpsError};
use crate::sysops::SystemOps;

/// One line per table, sequence or schema the migration login can't read:
/// which, whose, and the statement that gives it back. A view, a
/// materialized view or a foreign table isn't read by a dump, only
/// described, so it needs no right of its own.
pub(crate) fn unreadable(ops: &dyn SystemOps, row: &DbRow) -> Result<Vec<String>, OpsError> {
    let migrator = format!("{}_migrator", row.name);
    let who = super::pg_quote_literal(&migrator);
    let user_ns = "n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname NOT LIKE 'pg\\_%'";
    let not_extension = |cls: &str, oid: &str| format!("NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = '{cls}'::regclass AND d.objid = {oid} AND d.deptype = 'e')");
    // One JSON object a line: names may hold any character.
    let sql = format!(
        "SET default_transaction_read_only = on;\n\
         SELECT 'k2own|' || json_build_object('kind', 'SCHEMA', 'schema', n.nspname, 'name', n.nspname, 'owner', pg_get_userbyid(n.nspowner))::text \
         FROM pg_namespace n WHERE {user_ns} AND {ns_ext} AND NOT has_schema_privilege({who}, n.oid, 'USAGE') \
         UNION ALL \
         SELECT 'k2own|' || json_build_object('kind', CASE WHEN c.relkind = 'S' THEN 'SEQUENCE' ELSE 'TABLE' END, 'schema', n.nspname, 'name', c.relname, 'owner', pg_get_userbyid(c.relowner))::text \
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE c.relkind IN ('r', 'p', 'S') AND {user_ns} AND {rel_ext} \
         AND NOT CASE WHEN c.relkind = 'S' THEN has_sequence_privilege({who}, c.oid, 'SELECT') ELSE has_table_privilege({who}, c.oid, 'SELECT') END \
         ORDER BY 1;\n",
        ns_ext = not_extension("pg_namespace", "n.oid"),
        rel_ext = not_extension("pg_class", "c.oid"),
    );
    let out = su_psql(ops, &cluster_of_row(row)?, &row.name, &["-v", "ON_ERROR_STOP=1", "-tA"], Some(sql.as_bytes()))?;
    let m = super::pg_quote_ident(&migrator);
    out.lines()
        .filter_map(|l| l.strip_prefix("k2own|"))
        .map(|l| {
            let v: serde_json::Value = serde_json::from_str(l).map_err(|e| OpsError::Engine(format!("the dump check's answer can't be read: {e}")))?;
            let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
            let (kind, schema, name, owner) = (s("kind"), s("schema"), s("name"), s("owner"));
            let it = if kind == "SCHEMA" { super::pg_quote_ident(&schema) } else { format!("{}.{}", super::pg_quote_ident(&schema), super::pg_quote_ident(&name)) };
            let what = if kind == "SCHEMA" { format!("schema {schema}") } else { format!("{schema}.{name}") };
            Ok(format!(
                "{what} belongs to {owner}, which was given it by hand, and {migrator}, which makes the dump, can't read it. As the superuser, in {db}: ALTER {kind} {it} OWNER TO {m};",
                db = row.name
            ))
        })
        .collect()
}

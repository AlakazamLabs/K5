//! Can the database's migration login, which makes `db dump`, read all of
//! it? The roles an agent makes never own anything (they get no CREATE; the
//! owner role has no session yet), so a table it can't read was given to
//! another role by hand. `db dump` says so before it starts, and `db doctor`
//! in the same words.

use super::{cluster_of_row, su_psql, DbRow, OpsError};
use crate::sysops::SystemOps;

/// One line per table, view or sequence the migration login can't read:
/// which, whose, and the statement that gives it back.
pub(crate) fn unreadable(ops: &dyn SystemOps, row: &DbRow) -> Result<Vec<String>, OpsError> {
    let migrator = format!("{}_migrator", row.name);
    let who = super::pg_quote_literal(&migrator);
    let sql = format!(
        "SELECT 'k2own|' || n.nspname || '|' || c.relname || '|' || pg_get_userbyid(c.relowner) || '|' || CASE WHEN c.relkind = 'S' THEN 'SEQUENCE' ELSE 'TABLE' END \
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f', 'S') AND n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname NOT LIKE 'pg\\_%' \
         AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = 'pg_class'::regclass AND d.objid = c.oid AND d.deptype = 'e') \
         AND NOT CASE WHEN c.relkind = 'S' THEN has_sequence_privilege({who}, c.oid, 'SELECT') ELSE has_table_privilege({who}, c.oid, 'SELECT') END \
         ORDER BY 1;\n"
    );
    let out = su_psql(ops, &cluster_of_row(row)?, &row.name, &["-v", "ON_ERROR_STOP=1", "-tA"], Some(sql.as_bytes()))?;
    Ok(out
        .lines()
        .filter_map(|l| l.strip_prefix("k2own|"))
        .filter_map(|l| {
            let f: Vec<&str> = l.split('|').collect();
            let [schema, name, owner, kind] = f.as_slice() else { return None };
            let it = format!("{}.{}", super::pg_quote_ident(schema), super::pg_quote_ident(name));
            Some(format!(
                "{schema}.{name} belongs to {owner}, which was given it by hand, and {migrator}, which makes the dump, can't read it. As the superuser, in {db}: ALTER {kind} {it} OWNER TO {m};",
                db = row.name,
                m = super::pg_quote_ident(&migrator)
            ))
        })
        .collect())
}

//! Tables of a role that isn't the migrator, in a database K2 made: a role
//! a model made to own its tables, or an extension's superuser.
//!
//! The privilege sync ([`super::privilege_sync_sql`]) runs as the migrator,
//! and gives rights on what the migrator owns, object by object: Postgres
//! refuses `… ON ALL TABLES` as a whole when one table is another role's.
//! What another role owns keeps the rights its own SQL gave. `db grant` says
//! so: one that names such a table is refused, and one of the whole database
//! names the schemas it doesn't reach.
//!
//! Also here: which roles `db grant` and `db revoke` never touch.

use super::{pg_quote_ident, pg_quote_literal, su_psql, OpsError};
use crate::cluster::Cluster;
use crate::sysops::SystemOps;
use k2_core::brand::CLI_NAME;

/// Tables as `GRANT … ON ALL TABLES` counts them: views, partitioned,
/// foreign and materialized ones too.
const TABLES: &str = "'r', 'v', 'm', 'f', 'p'";

const ROWS: [&str; 3] = ["-v", "ON_ERROR_STOP=1", "-tA"];

/// Inside the sync's loop over schemas (`sch`): `tabs` and `seqs`, the
/// migrator's own there, as a list for `GRANT … ON TABLE` and
/// `… ON SEQUENCE`; NULL when there are none.
pub(super) fn own_lists_sql() -> String {
    let list = |kinds: &str| {
        format!(
            "(SELECT string_agg(format('%I.%I', sch, c.relname), ', ' ORDER BY c.relname) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = sch AND c.relkind IN ({kinds}) AND pg_get_userbyid(c.relowner) = current_user)"
        )
    };
    format!("    tabs := {};\n    seqs := {};\n", list(TABLES), list("'S'"))
}

/// Inside that loop: `give` on the migrator's own tables and `give_seq` on
/// its own sequences there. `to`: `TO` or `FROM`; `end`: ` CASCADE` or
/// nothing.
pub(super) fn on_own_sql(give: &str, give_seq: &str, to: &str, role_lit: &str, end: &str) -> String {
    format!(
        "    IF tabs IS NOT NULL THEN EXECUTE format('{give} ON TABLE %s {to} %I{end}', tabs, {role_lit}); END IF;\n\
         IF seqs IS NOT NULL THEN EXECUTE format('{give_seq} ON SEQUENCE %s {to} %I{end}', seqs, {role_lit}); END IF;\n"
    )
}

/// Inside the sync: `grant` on a table a limited grant names, unless it
/// belongs to another role by now (`ALTER TABLE … OWNER TO`): that must not
/// stop a migration, and [`check_named`] refuses it at the grant itself. One
/// that isn't there is an error, as Postgres says it.
pub(super) fn unless_others_sql(schema_lit: &str, table_lit: &str, grant: &str) -> String {
    format!(
        "  IF NOT EXISTS (SELECT 1 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = {schema_lit} AND c.relname = {table_lit} \
         AND pg_get_userbyid(c.relowner) <> current_user) THEN\n{grant}  END IF;\n"
    )
}

/// Inside the sync: `USAGE` on a named table's schema, where the migrator
/// can give it.
pub(super) fn usage_sql(schema_lit: &str, role_lit: &str) -> String {
    format!(
        "  IF has_schema_privilege(current_user, {schema_lit}, 'USAGE WITH GRANT OPTION') THEN\n\
             EXECUTE format('GRANT USAGE ON SCHEMA %I TO %I', {schema_lit}, {role_lit});\n  END IF;\n"
    )
}

/// Before `db grant --relation`: each name is a table the migrator owns, in
/// a schema of its own or `public`.
/// Postgres only warns when a right can't be given (a table everyone may
/// read already), so it is looked at here, never left to the `GRANT`.
pub(super) fn check_named(ops: &dyn SystemOps, cl: &Cluster, db_name: &str, relations: &[(String, String)]) -> Result<(), OpsError> {
    if relations.is_empty() {
        return Ok(());
    }
    let names: Vec<String> = relations.iter().map(|(s, t)| format!("({}, {})", pg_quote_literal(s), pg_quote_literal(t))).collect();
    let sql = format!(
        "SELECT {line} FROM (SELECT w.s, w.t, CASE WHEN c.oid IS NULL THEN 'gone' WHEN c.relkind NOT IN ({TABLES}) THEN 'kind' WHEN c.relowner <> m.oid THEN 'owner' ELSE 'schema' END AS why,\n\
           CASE WHEN c.relowner <> m.oid THEN pg_catalog.pg_get_userbyid(c.relowner) ELSE pg_catalog.pg_get_userbyid(n.nspowner) END::pg_catalog.text AS owner\n\
         FROM (VALUES {}) w(s, t) JOIN pg_catalog.pg_roles m ON m.rolname = {} LEFT JOIN pg_catalog.pg_namespace n ON n.nspname = w.s LEFT JOIN pg_catalog.pg_class c ON c.relnamespace = n.oid AND c.relname = w.t\n\
         WHERE c.oid IS NULL OR c.relkind NOT IN ({TABLES}) OR c.relowner <> m.oid OR (n.nspowner <> m.oid AND n.nspname <> 'public')) x;",
        names.join(", "),
        pg_quote_literal(&format!("{db_name}_migrator")),
        line = super::names::json_line("k2named", "'schema', x.s, 'table', x.t, 'why', x.why, 'owner', x.owner", "x.s, x.t"),
    );
    #[derive(serde::Deserialize)]
    struct Named {
        schema: String,
        table: String,
        why: String,
        owner: Option<String>,
    }
    let out = su_psql(ops, cl, db_name, &ROWS, Some(sql.as_bytes()))?;
    for n in super::names::json_rows::<Named>(&out, "k2named")? {
        let table = format!("{}.{}", n.schema, n.table);
        let owner = n.owner.unwrap_or_default();
        match n.why.as_str() {
            "gone" => return Err(OpsError::NotFound(format!("{db_name} has no table {table}. Nothing was changed."))),
            "kind" => return Err(OpsError::Usage(format!("{table} isn't a table or a view. Nothing was changed."))),
            what @ ("owner" | "schema") => {
                let whose = if what == "owner" { table.as_str() } else { n.schema.as_str() };
                return Err(OpsError::Refused(
                    "table_of_another_role",
                    format!("{whose} belongs to the role {owner}, so {CLI_NAME} db grant can't give rights there. Give the right in a migration as that role. Nothing was changed."),
                ))
            }
            _ => {}
        }
    }
    Ok(())
}

/// The schemas with tables a grant of the whole database doesn't reach. A
/// superuser's (an extension's) aren't a model's, and aren't named.
pub(super) fn not_reached(ops: &dyn SystemOps, cl: &Cluster, db_name: &str) -> Result<Vec<String>, OpsError> {
    let sql = format!(
        "SELECT {line} FROM (SELECT DISTINCT n.nspname::pg_catalog.text AS s FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace JOIN pg_catalog.pg_roles o ON o.oid = c.relowner\n\
         WHERE NOT o.rolsuper AND o.rolname <> {} AND c.relkind IN ({TABLES}) AND n.nspname NOT IN ('k2', 'auth', 'information_schema') AND n.nspname NOT LIKE 'pg\\_%') x;",
        pg_quote_literal(&format!("{db_name}_migrator")),
        line = super::names::json_line("k2other", "'schema', x.s", "x.s"),
    );
    #[derive(serde::Deserialize)]
    struct Other {
        schema: String,
    }
    let out = su_psql(ops, cl, db_name, &ROWS, Some(sql.as_bytes()))?;
    Ok(super::names::json_rows::<Other>(&out, "k2other")?.into_iter().map(|o| o.schema).collect())
}

/// The answer to a grant of the whole database says what it doesn't reach.
pub(super) fn say_not_reached(v: &mut serde_json::Value, role: &str, schemas: &[String]) {
    if schemas.is_empty() {
        return;
    }
    v["notReached"] = serde_json::json!(schemas);
    v["note"] = serde_json::json!(format!(
        "Some tables belong to another role of this database, and this grant doesn't reach them (schemas: {}). Give the right in a migration as that role, to {role}.",
        schemas.join(", ")
    ));
}

/// `db grant` and `db revoke` are for another workspace's login. The
/// database's own logins keep the name they were made with: after an App
/// went to another workspace with its database, the login it lives on is
/// still called after the workspace that gave it away. So the role counts
/// here, not whose the project is.
pub(super) fn refuse_own_login(db_name: &str, role: &str) -> Result<(), OpsError> {
    let own = [format!("{db_name}_agent"), format!("{db_name}_migrator")];
    let layer = k2_root_proto::k2_auth::authenticator_role(db_name);
    if own.iter().any(|o| o == role) || layer.as_deref() == Some(role) {
        return Err(OpsError::Refused(
            "own_login",
            format!("{role} is the login {db_name} itself runs on, so it can't be given rights here or lose them. That name stays with a database that changed hands. Nothing was changed."),
        ));
    }
    if role == "postgres" || role.starts_with("pg_") {
        return Err(OpsError::Refused("own_login", format!("{role} is one of Postgres's own roles. Nothing was changed.")));
    }
    Ok(())
}

/// [`passed_on`]'s code.
pub(super) const PASSED_ON: &str = "right_passed_on";

/// Postgres takes no right away from a role that passed it on (`WITH GRANT
/// OPTION`): `e` in words that help, who holds it and the line that takes it
/// back. Any other error as it is.
pub(super) fn passed_on(ops: &dyn SystemOps, cl: &Cluster, db_name: &str, roles: &[String], e: OpsError) -> OpsError {
    if !e.hint().contains("dependent privileges exist") {
        return e;
    }
    let names: Vec<String> = roles.iter().map(|r| pg_quote_literal(r)).collect();
    let sql = format!(
        "SELECT {line} FROM (SELECT x.kind, pg_catalog.pg_get_userbyid(x.owner)::pg_catalog.text AS owner, pg_catalog.pg_get_userbyid(a.grantor)::pg_catalog.text AS grantor, x.name,\n\
           pg_catalog.string_agg(DISTINCT CASE WHEN a.grantee = 0 THEN 'PUBLIC' ELSE pg_catalog.pg_get_userbyid(a.grantee)::pg_catalog.text END, ', ') AS holders\n\
         FROM (SELECT CASE WHEN c.relkind = 'S' THEN 'SEQUENCE' ELSE 'TABLE' END AS kind, c.relowner AS owner, c.relacl AS acl, pg_catalog.format('%I.%I', n.nspname, c.relname) AS name\n\
             FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace\n\
           UNION ALL SELECT 'TABLE', c.relowner, t.attacl, pg_catalog.format('%I.%I', n.nspname, c.relname) FROM pg_catalog.pg_attribute t JOIN pg_catalog.pg_class c ON c.oid = t.attrelid JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace\n\
           UNION ALL SELECT 'SCHEMA', n.nspowner, n.nspacl, pg_catalog.format('%I', n.nspname) FROM pg_catalog.pg_namespace n\n\
           UNION ALL SELECT 'DATABASE', d.datdba, d.datacl, pg_catalog.format('%I', d.datname) FROM pg_catalog.pg_database d WHERE d.datname = pg_catalog.current_database()) x,\n\
           LATERAL pg_catalog.aclexplode(x.acl) a WHERE pg_catalog.pg_get_userbyid(a.grantor) = ANY (ARRAY[{}]::pg_catalog.text[]) AND a.grantor <> x.owner\n\
         GROUP BY x.kind, x.owner, a.grantor, x.name) y;",
        names.join(", "),
        line = super::names::json_line("k2passed", "'kind', y.kind, 'owner', y.owner, 'grantor', y.grantor, 'name', y.name, 'holders', y.holders", "y.kind, y.owner, y.grantor, y.name"),
    );
    let out = match su_psql(ops, cl, db_name, &ROWS, Some(sql.as_bytes())) {
        Ok(o) => o,
        Err(_) => return e,
    };
    #[derive(serde::Deserialize)]
    struct Passed {
        kind: String,
        owner: String,
        grantor: String,
        name: String,
        holders: String,
    }
    let Ok(passed) = super::names::json_rows::<Passed>(&out, "k2passed") else { return e };
    // As the words below take them: kind, owner, giver, name, holders.
    let rows: Vec<[&str; 6]> = passed.iter().map(|p| ["k2passed", p.kind.as_str(), p.owner.as_str(), p.grantor.as_str(), p.name.as_str(), p.holders.as_str()]).collect();
    let Some(first) = rows.first() else { return e };
    let what: Vec<String> = rows.iter().take(5).map(|r| format!("{} has one on {} from {}", r[5], r[4], r[3])).collect();
    let more = if rows.len() > 5 { format!(" (and {} more)", rows.len() - 5) } else { String::new() };
    // One line: the things of one kind, owner and giver, with all the rest
    // that hangs on them.
    let same: Vec<&str> = rows.iter().filter(|r| r[1..4] == first[1..4]).map(|r| r[4]).collect();
    OpsError::Refused(
        PASSED_ON,
        format!(
            "Some of the rights were passed on, and have to go first: {}{more}. As the role {}, in a migration: REVOKE ALL ON {} {} FROM {} CASCADE; Then try again. Nothing was changed.",
            what.join("; "),
            first[2],
            first[1],
            same.join(", "),
            pg_quote_ident(first[3]),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_logins_a_database_runs_on_are_refused_by_name() {
        for own in ["ws_a_agent", "ws_a_migrator", "postgres", "pg_monitor"] {
            assert_eq!(refuse_own_login("ws_a", own).unwrap_err().code(), "own_login", "{own}");
        }
        let layer = k2_root_proto::k2_auth::authenticator_role("ws_a").expect("a name");
        assert_eq!(refuse_own_login("ws_a", &layer).unwrap_err().code(), "own_login");
        assert!(refuse_own_login("ws_a", "ws_b_agent").is_ok());
    }
}

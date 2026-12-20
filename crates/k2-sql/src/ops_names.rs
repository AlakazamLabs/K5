//! What in a database depends on a workspace's login itself, and not only on
//! the rights it has.
//!
//! - A policy, view or function that **names** the login
//!   (`pg_has_role(current_user, 'ws_…_agent', 'member')`). Sessions and Apps
//!   of a grant that moved to its own role don't have the login any more, so
//!   such a grant isn't moved: it stays on the login, and is served from
//!   there, until nothing names it.
//! - The login's **membership in a role made by hand**: what it has through
//!   that role its grant's own role can't have, as that one is a member of
//!   nothing. Such a grant stays on the login too.
//! - A SECURITY DEFINER function or a view that **runs with the rights of
//!   the one who made it**, when that is a workspace's login or App. A policy
//!   may need it to find any row. A start changes nothing about it. Where an
//!   access is taken away (a revoke, a narrower grant, a restore, a switch) it
//!   runs with its caller's rights from then on, and the answer names it.
//!
//! The database's agent and the server's owner are told once for each list;
//! `k2 db doctor` has it at any time. Only what Postgres knows is found: text
//! a function puts together when it runs isn't.

use super::groups::{self, Wanted};
use super::settle::{self, agent_of, migrator_of};
use super::{active_row_by_name, cluster_of, pg_quote_literal, su_psql, DbRow, OpsError};
use crate::cluster::Cluster;
use crate::sysops::SystemOps;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};

/// What runs with the rights of the one who made it, and the policies that
/// use it directly (`what (used by policy … on …)`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub(crate) struct Runs {
    pub role: String,
    pub what: String,
    pub policies: String,
}

/// SQL: SECURITY DEFINER functions and views that run as their owner, as
/// `(owner, what, policies, change)`; `change` makes each run as its caller.
/// A session's temporary ones aren't: they go with it.
pub(super) fn runs_sql() -> String {
    let used = |class: &str, oid: &str| {
        format!(
            "coalesce((SELECT pg_catalog.string_agg(DISTINCT pg_catalog.format('policy %I on %I.%I', pol.polname, pn.nspname, pc.relname), ', ') FROM pg_catalog.pg_depend e\n\
               JOIN pg_catalog.pg_policy pol ON pol.oid = e.objid JOIN pg_catalog.pg_class pc ON pc.oid = pol.polrelid JOIN pg_catalog.pg_namespace pn ON pn.oid = pc.relnamespace\n\
               WHERE e.classid = 'pg_catalog.pg_policy'::pg_catalog.regclass AND e.refclassid = 'pg_catalog.{class}'::pg_catalog.regclass AND e.refobjid = {oid}), '')"
        )
    };
    format!(
        "SELECT p.proowner AS owner, pg_catalog.concat('function ', p.oid::pg_catalog.regprocedure) AS what, {f} AS policies,\n\
             pg_catalog.format('ALTER ROUTINE %s SECURITY INVOKER', p.oid::pg_catalog.regprocedure) AS change FROM pg_catalog.pg_proc p\n\
             JOIN pg_catalog.pg_namespace fns ON fns.oid = p.pronamespace WHERE p.prosecdef AND fns.nspname NOT LIKE 'pg\\_temp%' AND fns.nspname NOT LIKE 'pg\\_toast%'\n\
         UNION ALL SELECT c.relowner, pg_catalog.format('view %I.%I', n.nspname, c.relname), {v},\n\
             pg_catalog.format('ALTER VIEW %I.%I SET (security_invoker = true)', n.nspname, c.relname)\n\
           FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace WHERE c.relkind = 'v' AND n.nspname NOT LIKE 'pg\\_temp%' AND n.nspname NOT LIKE 'pg\\_toast%'\n\
             AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_options_to_table(c.reloptions) o WHERE o.option_name = 'security_invoker' AND o.option_value::pg_catalog.bool)",
        f = used("pg_proc", "p.oid"),
        v = used("pg_class", "c.oid"),
    )
}

#[derive(Default, Debug)]
pub(super) struct Found {
    /// Login, what names it.
    pub names: Vec<(String, String)>,
    pub runs: Vec<Runs>,
}

impl Found {
    pub(super) fn naming(&self, login: &str) -> Vec<&str> {
        self.names.iter().filter(|(l, _)| l == login).map(|(_, p)| p.as_str()).collect()
    }
    pub(super) fn runs_as(&self, role: &str) -> Vec<&Runs> {
        self.runs.iter().filter(|r| r.role == role).collect()
    }
}

/// Look for both. `names` only for grants still on their login.
pub(super) fn look(ops: &dyn SystemOps, row: &DbRow, cl: &Cluster, w: &Wanted) -> Result<Found, OpsError> {
    let logins: Vec<String> = w.unmoved.iter().map(|l| format!("({})", pg_quote_literal(l))).collect();
    let user = "n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname NOT LIKE E'pg\\\\_%'";
    let ours = settle::k2_schema_sql();
    let mut sql = String::new();
    if !logins.is_empty() {
        sql.push_str(&format!(
            "SELECT {names} FROM (VALUES {logins}) l(login), (\n\
               SELECT pg_catalog.format('policy %I on %I.%I', p.polname, n.nspname, c.relname) AS what, pg_catalog.concat(pg_catalog.pg_get_expr(p.polqual, p.polrelid), ' ', pg_catalog.pg_get_expr(p.polwithcheck, p.polrelid)) AS def\n\
                 FROM pg_catalog.pg_policy p JOIN pg_catalog.pg_class c ON c.oid = p.polrelid JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace\n\
               UNION ALL SELECT pg_catalog.format('view %I.%I', n.nspname, c.relname), pg_catalog.pg_get_viewdef(c.oid)\n\
                 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace WHERE c.relkind IN ('v', 'm') AND {user} AND NOT {ours}\n\
               UNION ALL SELECT pg_catalog.concat('function ', p.oid::pg_catalog.regprocedure), CASE WHEN p.prokind IN ('f', 'p') THEN pg_catalog.pg_get_functiondef(p.oid) END\n\
                 FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace WHERE {user} AND NOT {ours}) p\n\
             WHERE pg_catalog.strpos(p.def, l.login) > 0;\n\
             SELECT {member} FROM (SELECT DISTINCT l.login, pg_catalog.format('its membership in role %I', g.rolname) AS what FROM (VALUES {logins}) l(login)\n\
               JOIN pg_catalog.pg_roles r ON r.rolname = l.login JOIN pg_catalog.pg_auth_members x ON x.member = r.oid JOIN pg_catalog.pg_roles g ON g.oid = x.roleid\n\
             WHERE (x.inherit_option OR x.set_option) AND NOT {k2}) p;\n",
            names = json_line("k2names", "'login', l.login, 'what', p.what", "l.login, p.what"),
            member = json_line("k2names", "'login', p.login, 'what', p.what", "p.login, p.what"),
            logins = logins.join(", "),
            k2 = settle::k2_role_sql("g.rolname")?,
        ));
    }
    let own_apps: Vec<String> = w.own_apps(&row.name).iter().map(|r| pg_quote_literal(r)).collect();
    sql.push_str(&format!(
        "SELECT {line} FROM ({runs}) x JOIN pg_catalog.pg_roles r ON r.oid = x.owner\n\
         WHERE NOT r.rolsuper AND r.rolname <> {mig} AND NOT {own} AND {k2} AND r.rolname <> ALL (ARRAY[{own_apps}]::pg_catalog.text[]);\n",
        line = json_line("k2runs", "'role', r.rolname, 'what', x.what, 'policies', x.policies", "r.rolname, x.what"),
        runs = runs_sql(),
        mig = pg_quote_literal(&migrator_of(&row.name)),
        own = w.own.sql("r.rolname"),
        k2 = settle::k2_role_sql("r.rolname")?,
        own_apps = own_apps.join(", "),
    ));
    read(&su_psql(ops, cl, &row.name, &settle::ROWS, Some(sql.as_bytes()))?)
}

fn read(out: &str) -> Result<Found, OpsError> {
    #[derive(serde::Deserialize)]
    struct Naming {
        login: String,
        what: String,
    }
    let names: Vec<Naming> = json_rows(out, "k2names")?;
    Ok(Found { names: names.into_iter().map(|n| (n.login, n.what)).collect(), runs: json_rows(out, "k2runs")? })
}

/// SQL: the one line of a query's rows, `<tag> <JSON array>`; `fields` as
/// `jsonb_build_object` takes them, in `order`. A name, whatever it holds
/// (a tab, a line break), is a JSON string there, and one line stays one.
pub(super) fn json_line(tag: &str, fields: &str, order: &str) -> String {
    format!(
        "pg_catalog.concat({}, coalesce(pg_catalog.jsonb_agg(pg_catalog.jsonb_build_object({fields}) ORDER BY {order}), '[]'::pg_catalog.jsonb))",
        pg_quote_literal(&format!("{tag} "))
    )
}

/// The rows of every [`json_line`] with this tag in psql's answer. One that
/// can't be read is an error, never a row less.
pub(super) fn json_rows<T: serde::de::DeserializeOwned>(out: &str, tag: &str) -> Result<Vec<T>, OpsError> {
    let mut all = Vec::new();
    for line in out.lines() {
        let Some(rows) = line.trim_end_matches('\r').strip_prefix(tag).and_then(|r| r.strip_prefix(' ')) else { continue };
        let rows: Vec<T> = serde_json::from_str(rows).map_err(|e| OpsError::Engine(format!("Postgres's answer ({tag}) can't be read: {e}")))?;
        all.extend(rows);
    }
    Ok(all)
}

impl Runs {
    pub(super) fn words(&self) -> String {
        if self.policies.is_empty() {
            self.what.clone()
        } else {
            format!("{} (used by {})", self.what, self.policies)
        }
    }
}

/// What to say about one role.
struct Say {
    role: String,
    who: String,
    words: String,
    stays: Vec<String>,
    runs: Vec<Runs>,
}

fn say(row: &DbRow, w: &Wanted, found: &Found) -> Vec<Say> {
    let db = &row.name;
    let mut roles: Vec<&str> = found.names.iter().map(|(l, _)| l.as_str()).chain(found.runs.iter().map(|r| r.role.as_str())).collect();
    roles.sort_unstable();
    roles.dedup();
    let one = |role: &str| {
        let who = groups::names_of(row, &[role.to_string()]).join(", ");
        let stays: Vec<String> = found.naming(role).iter().map(|s| s.to_string()).collect();
        let runs: Vec<Runs> = found.runs_as(role).into_iter().cloned().collect();
        let project = w.shared.iter().find(|(_, l)| l == role).map(|(p, _)| p);
        let mut words = Vec::new();
        if let Some(p) = project.filter(|_| !stays.is_empty()) {
            let own = groups::group_role(db, p);
            words.push(format!(
                "The grant of {who} on database {db} stays on the login {role}, because these depend on that login: {}. Nothing was changed, and all of it works. \
                 A grant's rights are on a role of its own now, here {own}, and the sessions and Apps of {who} have that role too, before and after the change. \
                 In a migration, write pg_has_role(current_user, '{own}', 'member') where they compare with {role} or ask pg_has_role for it. For a membership: give {own} the rights it has through that role, then take the membership from {role}. The next start of {PRODUCT_NAME} then moves the grant.",
                stays.join("; ")
            ));
        }
        if !runs.is_empty() {
            let all: Vec<String> = runs.iter().map(Runs::words).collect();
            let then = "makes them the database's own, run with their caller's rights, and the answer names each";
            let what = match project {
                Some(_) => format!("Nothing was changed. A revoke, a narrower grant, a restore or a switch {then}."),
                None => format!("It has no grant on record, and what it still has there stays, so that these go on working. {CLI_NAME} db revoke <workspace> --db {db}, a restore or a switch {then}."),
            };
            words.push(format!(
                "In database {db} these were made by {who} and run with its rights: {}. {what} If a policy needs one to find rows, make it again in a migration, so that it is the database's own.",
                all.join("; ")
            ));
        }
        Say { role: role.to_string(), who, words: words.join(" "), stays, runs }
    };
    roles.into_iter().map(one).filter(|s| !s.words.is_empty()).collect()
}

/// At a start: the database's agent and the owner hear about it, once for
/// each list.
pub(super) fn tell(row: &DbRow, w: &Wanted, found: &Found) -> Option<String> {
    let all = say(row, w, found);
    if all.is_empty() {
        return None;
    }
    let lines: Vec<String> = all.iter().flat_map(|s| s.stays.iter().cloned().chain(s.runs.iter().map(Runs::words)).map(|p| format!("{} {p}", s.role))).collect();
    if !groups::said_once(&format!("login-names-told-{}-v1.json", row.id), &lines) {
        return None;
    }
    let words: Vec<&str> = all.iter().map(|s| s.words.as_str()).collect();
    crate::host::get().file_owner_notice("A database depends on a workspace's login", &words.join("\n\n"));
    crate::host::get().tell_workspace(&row.project_id, &words.join("\n\n"));
    Some(format!("{} thing(s) depend on a workspace's login itself: left as they are, its agent was told", lines.len()))
}

/// The same for `k2 db doctor`.
pub(super) fn report(ops: &dyn SystemOps, name: &str) -> Result<Vec<serde_json::Value>, OpsError> {
    let row = active_row_by_name(name)?;
    let w = groups::wanted(&row, &[])?;
    let found = look(ops, &row, &cluster_of(name)?, &w)?;
    Ok(say(&row, &w, &found)
        .into_iter()
        .map(|s| {
            let runs: Vec<serde_json::Value> = s.runs.iter().map(|r| serde_json::json!({"object": r.what, "policies": r.policies})).collect();
            serde_json::json!({"database": name, "role": s.role, "who": s.who, "nameTheLogin": s.stays, "runWithItsRights": runs, "say": s.words})
        })
        .collect())
}

impl Wanted {
    /// The roles of the Apps of the database's own workspace.
    pub(super) fn own_apps(&self, db: &str) -> Vec<String> {
        let agent = agent_of(db);
        self.apps.iter().filter(|a| a.from.as_deref() == Some(agent.as_str())).flat_map(|a| std::iter::once(&a.group).chain(&a.logins).cloned()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The last one's list of policies may be empty: nothing is lost.
    #[test]
    fn the_last_one_counts_also_without_a_policy() {
        let out = r#"k2names [{"login": "ws_b_agent", "what": "policy mine on public.docs"}]
k2runs [{"role": "ws_b_agent", "what": "function app.f()", "policies": "policy p on public.docs"}, {"role": "ws_b_agent", "what": "view app.v", "policies": ""}]"#;
        let f = read(out).expect("read");
        assert_eq!(f.naming("ws_b_agent"), ["policy mine on public.docs"]);
        assert_eq!(f.runs_as("ws_b_agent").iter().map(|r| r.words()).collect::<Vec<_>>(), ["function app.f() (used by policy p on public.docs)", "view app.v"]);
        let said = settle::read_said(
            r#"k2owned [{"who": "ws_b_agent", "what": "table app.t"}]
k2switched [{"role": "ws_b_agent", "what": "view app.v", "policies": ""}]"#,
        )
        .expect("read");
        assert_eq!((said.owned.len(), said.switched.len()), (1, 1));
    }

    /// A name with a tab or a line break in it is one name: it can't make a
    /// line of its own, nor move another's fields.
    #[test]
    fn a_name_with_a_tab_or_a_line_break_is_one_name() {
        let out = "k2names [{\"login\": \"ws_b_agent\", \"what\": \"view public.\\\"x\\nk2runs\\tws_c_agent\\tview y\\t\\tend\\\"\"}]\nk2runs []";
        let f = read(out).expect("read");
        assert_eq!(f.names.len(), 1);
        assert!(f.runs.is_empty(), "{:?}", f.runs);
        assert!(f.names[0].1.contains("\nk2runs\t"), "{:?}", f.names);
        assert!(read("k2runs [{\"role\": 1}]").is_err(), "an answer that can't be read is an error");
    }
}

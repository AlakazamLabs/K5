//! Row-security policies that call a function without arguments bare, so
//! Postgres may run it for every row it reads: `owner = k2.skin_uid()`
//! instead of `owner = (SELECT k2.skin_uid())`. `db migrate` warns about
//! the ones a migration made or changed, `db doctor` lists them all.
//! Neither changes anything, and neither ever fails because of one.
//!
//! An App's own helper counts as much as K2's: the call the policy makes is
//! the one that runs per row, whatever is inside it. Not seen: a function
//! that takes a column (`can_see(id)`), which has to be written another way.

use super::*;

/// A function a policy depends on, by schema and name.
type Func = (String, String);

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
struct Policy {
    table: String,
    policy: String,
    qual: Option<String>,
    check: Option<String>,
    /// The functions without arguments it uses, none of Postgres's own
    /// (`now()` costs nothing) and none that is worked out once anyway
    /// (IMMUTABLE).
    functions: Vec<Func>,
}

/// One policy with bare calls.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Finding {
    pub table: String,
    pub policy: String,
    pub calls: Vec<String>,
    /// The statement that writes the policy with each call in a sub-select.
    pub fix: String,
}

/// The policies of a database that use such a function, as one JSON array.
/// Postgres records a policy's functions (its own excepted) in pg_depend.
const POLICIES_SQL: &str = "WITH k2_policy_calls AS (\n\
      SELECT p.oid, p.polname, p.polrelid, p.polqual, p.polwithcheck,\n\
        pg_catalog.jsonb_agg(DISTINCT pg_catalog.jsonb_build_array(fn.nspname, f.proname)) AS functions\n\
      FROM pg_catalog.pg_policy p\n\
      JOIN pg_catalog.pg_depend d ON d.classid = 'pg_catalog.pg_policy'::pg_catalog.regclass AND d.objid = p.oid\n\
        AND d.refclassid = 'pg_catalog.pg_proc'::pg_catalog.regclass\n\
      JOIN pg_catalog.pg_proc f ON f.oid = d.refobjid AND f.pronargs = 0 AND f.provolatile <> 'i'\n\
      JOIN pg_catalog.pg_namespace fn ON fn.oid = f.pronamespace AND fn.nspname <> 'pg_catalog'\n\
      GROUP BY p.oid, p.polname, p.polrelid, p.polqual, p.polwithcheck\n\
    )\n\
    SELECT coalesce(pg_catalog.jsonb_agg(pg_catalog.jsonb_build_object(\n\
        'table', pg_catalog.format('%I.%I', n.nspname, c.relname), 'policy', w.polname,\n\
        'qual', pg_catalog.pg_get_expr(w.polqual, w.polrelid), 'check', pg_catalog.pg_get_expr(w.polwithcheck, w.polrelid),\n\
        'functions', w.functions) ORDER BY n.nspname, c.relname, w.polname), '[]'::pg_catalog.jsonb)::text\n\
    FROM k2_policy_calls w\n\
    JOIN pg_catalog.pg_class c ON c.oid = w.polrelid\n\
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace\n\
    WHERE c.relname NOT LIKE E'\\\\_k2\\\\_%';";

fn read(out: &str) -> Result<Vec<Policy>, OpsError> {
    // The superuser's lane prints its SETs first.
    let line = out.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("");
    serde_json::from_str(line).map_err(|e| OpsError::Engine(format!("Postgres's answer about the policies can't be read: {e}")))
}

/// Where `expr` calls one of `functions` with no arguments and not in a
/// `(SELECT …)` that runs once: the byte range of each call, and its text.
/// A sub-select runs once when it reads no table and no column.
fn bare_calls(expr: &str, functions: &[Func]) -> Result<Vec<(std::ops::Range<usize>, String)>, OpsError> {
    const HEAD: &str = "SELECT ";
    let sql = format!("{HEAD}{expr}");
    let unreadable = || OpsError::Engine("a policy's expression can't be read".into());
    let parsed = pg_query::parse(&sql).map_err(|_| unreadable())?;
    let tree = serde_json::to_value(&parsed.protobuf).map_err(|_| unreadable())?;
    let empty = |v: &serde_json::Value| v.as_array().is_none_or(|a| a.is_empty());
    fn reads_a_column(v: &serde_json::Value) -> bool {
        match v {
            serde_json::Value::Object(m) => m.contains_key("ColumnRef") || m.values().any(reads_a_column),
            serde_json::Value::Array(a) => a.iter().any(reads_a_column),
            _ => false,
        }
    }
    let mut found = Vec::new();
    // The outermost SELECT is this function's own.
    let mut outermost = true;
    let mut stack = vec![(&tree, false)];
    while let Some((v, once)) = stack.pop() {
        match v {
            serde_json::Value::Object(m) => {
                let mut once = once;
                if let Some(sel) = m.get("SelectStmt") {
                    once = !std::mem::take(&mut outermost) && empty(&sel["from_clause"]) && !reads_a_column(sel);
                }
                if let Some(call) = m.get("FuncCall").filter(|c| !once && empty(&c["args"])) {
                    let parts: Vec<&str> =
                        call["funcname"].as_array().into_iter().flatten().filter_map(|p| p["node"]["String"]["sval"].as_str()).collect();
                    let ours = functions.iter().any(|(schema, name)| match parts[..] {
                        [s, n] => s == schema && n == name,
                        [n] => n == name,
                        _ => false,
                    });
                    let at = call["location"].as_u64().map_or(0, |l| l as usize);
                    if let (true, Some(len)) = (ours, sql.get(at..).and_then(|rest| rest.find("()"))) {
                        let range = at - HEAD.len()..at - HEAD.len() + len + 2;
                        found.push((range.clone(), expr[range].to_string()));
                    }
                }
                stack.extend(m.values().map(|v| (v, once)));
            }
            serde_json::Value::Array(a) => stack.extend(a.iter().map(|v| (v, once))),
            _ => {}
        }
    }
    found.sort_by_key(|(r, _)| r.start);
    Ok(found)
}

/// `expr` with each of `calls` in a sub-select.
fn wrapped(expr: &str, calls: &[(std::ops::Range<usize>, String)]) -> String {
    let mut s = expr.to_string();
    for (range, call) in calls.iter().rev() {
        s.replace_range(range.clone(), &format!("(SELECT {call})"));
    }
    s
}

fn finding(p: &Policy) -> Result<Option<Finding>, OpsError> {
    let (mut calls, mut clauses): (Vec<String>, String) = (Vec::new(), String::new());
    for (clause, expr) in [("USING", &p.qual), ("WITH CHECK", &p.check)] {
        let Some(expr) = expr else { continue };
        let bare = bare_calls(expr, &p.functions)?;
        if bare.is_empty() {
            continue;
        }
        clauses.push_str(&format!(" {clause} ({})", wrapped(expr, &bare)));
        for (_, call) in bare {
            if !calls.contains(&call) {
                calls.push(call);
            }
        }
    }
    Ok((!calls.is_empty()).then(|| Finding {
        fix: format!("ALTER POLICY {} ON {}{clauses};", pg_quote_ident(&p.policy), p.table),
        table: p.table.clone(),
        policy: p.policy.clone(),
        calls,
    }))
}

/// The policies as they are before a migration runs, or why they can't be
/// read (said once, by [`warnings`]; a migration never fails because of it).
pub(super) struct Before(Result<Vec<Policy>, String>);

pub(super) fn before(ops: &dyn SystemOps, db: &str, user: &str, password: &str) -> Before {
    Before(exec_as(ops, db, user, password, POLICIES_SQL).and_then(|out| read(&out)).map_err(|e| e.hint().to_string()))
}

/// What `db migrate` says: one line per policy that is new or changed since
/// `before` and has a bare call.
pub(super) fn warnings(ops: &dyn SystemOps, db: &str, user: &str, password: &str, before: &Before) -> Vec<String> {
    let found = || -> Result<Vec<Finding>, String> {
        let before = before.0.as_ref().map_err(String::clone)?;
        let now = exec_as(ops, db, user, password, POLICIES_SQL).and_then(|out| read(&out)).map_err(|e| e.hint().to_string())?;
        now.iter().filter(|p| !before.contains(p)).filter_map(|p| finding(p).transpose()).collect::<Result<_, _>>().map_err(|e| e.hint().to_string())
    };
    match found() {
        Ok(found) => found
            .iter()
            .map(|f| {
                format!(
                    "policy {} on {} calls {} bare, so it can run for every row. In a (SELECT …) it runs once: {} (why: {CLI_NAME} study db, POLICIES)",
                    pg_quote_ident(&f.policy),
                    f.table,
                    f.calls.join(" and "),
                    f.fix,
                )
            })
            .collect(),
        Err(e) => vec![format!("the migration is applied; its policies weren't checked for calls that run per row: {e}")],
    }
}

/// `v` with `warnings` in it when there are any.
pub(super) fn with_warnings(mut v: serde_json::Value, warnings: Vec<String>) -> serde_json::Value {
    if !warnings.is_empty() {
        v["warnings"] = warnings.into();
    }
    v
}

/// Every database's policies with a bare call, for `db doctor`, and the
/// databases that couldn't be read. Changes nothing.
pub(crate) fn in_databases(ops: &dyn SystemOps) -> (Vec<serde_json::Value>, Vec<String>) {
    let (mut found, mut unread) = (Vec::new(), Vec::new());
    let names: Result<Vec<String>, rusqlite::Error> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.prepare("SELECT name FROM sql_databases WHERE status != 'dropped' ORDER BY name")
            .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
    };
    let names = match names {
        Ok(names) => names,
        Err(e) => return (found, vec![format!("read the database records: {e}")]),
    };
    for name in names.iter().filter(|n| !crate::pgmove::maint::moving(n)) {
        let list = || -> Result<Vec<Finding>, OpsError> {
            let out = su_psql(ops, &cluster_of(name)?, name, &["-v", "ON_ERROR_STOP=1", "-tA"], Some(POLICIES_SQL.as_bytes()))?;
            read(&out)?.iter().filter_map(|p| finding(p).transpose()).collect()
        };
        match list() {
            Ok(list) => found.extend(list.into_iter().map(|f| {
                serde_json::json!({ "database": name, "table": f.table, "policy": f.policy, "calls": f.calls, "fix": f.fix })
            })),
            Err(e) => unread.push(format!("{name}: {}", e.hint())),
        }
    }
    (found, unread)
}

/// What `db doctor` says about [`in_databases`]; None when there is nothing
/// to say. The whole list is in `--json`.
pub(crate) fn hint(found: &[serde_json::Value], unread: &[String]) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(first) = found.first() {
        let s = |k: &str| first[k].as_str().unwrap_or("").to_string();
        let databases: std::collections::BTreeSet<&str> = found.iter().filter_map(|f| f["database"].as_str()).collect();
        let more = if found.len() > 1 { format!(" (all {} in policyCalls: {CLI_NAME} db doctor --json)", found.len()) } else { String::new() };
        parts.push(format!(
            "row-security policies that call a function bare, so it can run for every row: {} in {}. The first, in {}: {}{more}. \
             The database's own agent makes the change, in a migration ({CLI_NAME} study db, POLICIES)",
            found.len(),
            databases.into_iter().collect::<Vec<_>>().join(", "),
            s("database"),
            s("fix"),
        ));
    }
    if !unread.is_empty() {
        parts.push(format!("policies not checked ({})", unread.join("; ")));
    }
    (!parts.is_empty()).then(|| parts.join(". "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn funcs() -> Vec<Func> {
        [("k2", "skin_uid"), ("k2", "actor_kind"), ("auth", "jwt"), ("app", "my org"), ("app", "my_orgs"), ("speed", "least")]
            .iter()
            .map(|(s, n)| (s.to_string(), n.to_string()))
            .collect()
    }

    /// Expressions as `pg_get_expr` prints them.
    #[test]
    fn bare_calls_are_found_and_wrapped_ones_are_not() {
        for (expr, fixed) in [
            ("(owner = k2.skin_uid())", "(owner = (SELECT k2.skin_uid()))"),
            ("((owner = k2.skin_uid()) AND (k2.actor_kind() = 'guest'::text))", "((owner = (SELECT k2.skin_uid())) AND ((SELECT k2.actor_kind()) = 'guest'::text))"),
            ("(org = app.\"my org\"())", "(org = (SELECT app.\"my org\"()))"),
            ("(owner = speed.\"least\"())", "(owner = (SELECT speed.\"least\"()))"),
            // In the search_path it prints without its schema.
            ("(owner = skin_uid())", "(owner = (SELECT skin_uid()))"),
            ("(note = 'héé'::text) OR (owner = k2.skin_uid())", "(note = 'héé'::text) OR (owner = (SELECT k2.skin_uid()))"),
            ("(owner = COALESCE(k2.skin_uid(), other))", "(owner = COALESCE((SELECT k2.skin_uid()), other))"),
            // Inside a sub-select that reads a table: once per row of that table.
            (
                "(EXISTS ( SELECT 1\n   FROM members m\n  WHERE ((m.job = jobs.id) AND (m.person = k2.skin_uid()))))",
                "(EXISTS ( SELECT 1\n   FROM members m\n  WHERE ((m.job = jobs.id) AND (m.person = (SELECT k2.skin_uid())))))",
            ),
            // A sub-select that reads the row's column is worked out per row too.
            ("( SELECT (k2.skin_uid() = jobs.owner))", "( SELECT ((SELECT k2.skin_uid()) = jobs.owner))"),
        ] {
            let calls = bare_calls(expr, &funcs()).expect(expr);
            assert!(!calls.is_empty(), "{expr}");
            assert_eq!(wrapped(expr, &calls), fixed);
            assert_eq!(bare_calls(fixed, &funcs()).expect(fixed), vec![], "the fix has none left: {fixed}");
        }
        for fine in [
            "(owner = ( SELECT k2.skin_uid() AS skin_uid))",
            "((( SELECT (auth.jwt() ->> 'sub'::text)))::uuid = owner)",
            "(org IN ( SELECT app.my_orgs() AS my_orgs))",
            "(created < now())",
            "app.can_see(id)",
            "(note = 'k2.skin_uid()'::text)",
            "((owner = ( SELECT k2.skin_uid() AS skin_uid)) AND (( SELECT k2.actor_kind() AS actor_kind) = 'guest'::text))",
            "true",
        ] {
            assert_eq!(bare_calls(fine, &funcs()).expect(fine), vec![], "{fine}");
        }
        assert!(bare_calls("(owner = ", &funcs()).is_err(), "an unreadable expression is said, not skipped");
    }

    #[test]
    fn a_finding_names_each_call_once_and_writes_the_whole_fix() {
        let mut p = Policy {
            table: "public.notes".into(),
            policy: "my rows".into(),
            qual: Some("(owner = k2.skin_uid())".into()),
            check: Some("(owner = k2.skin_uid())".into()),
            functions: funcs(),
        };
        let f = finding(&p).expect("readable").expect("found");
        assert_eq!(f.calls, vec!["k2.skin_uid()"]);
        assert_eq!(f.fix, "ALTER POLICY \"my rows\" ON public.notes USING ((owner = (SELECT k2.skin_uid()))) WITH CHECK ((owner = (SELECT k2.skin_uid())));");
        // Only the clause that needs it is rewritten.
        p.check = Some("(owner = ( SELECT k2.skin_uid() AS skin_uid))".into());
        assert_eq!(finding(&p).unwrap().unwrap().fix, "ALTER POLICY \"my rows\" ON public.notes USING ((owner = (SELECT k2.skin_uid())));");
        p.qual = None;
        assert_eq!(finding(&p).unwrap(), None);
    }
}

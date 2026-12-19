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
use k2_core::inbox::hidden_or_break;

/// A function without arguments that a policy depends on.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
struct Func {
    schema: String,
    name: String,
    /// The call as `pg_get_expr` writes it: `app."my org"()`.
    call: String,
    kind: Kind,
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    /// Answers one value: wrapping it changes nothing but when it runs.
    Plain,
    /// Returns rows.
    Rows,
    /// An unnamed record: its columns are known only from the call itself.
    Record,
}

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
struct Policy {
    table: String,
    policy: String,
    qual: Option<String>,
    check: Option<String>,
    /// The STABLE functions without arguments it uses, none of Postgres's
    /// own (`now()` costs nothing). An IMMUTABLE one is worked out once
    /// anyway; a VOLATILE one is meant to run per row; an aggregate is
    /// always recorded as IMMUTABLE. None of them is here.
    functions: Vec<Func>,
}

/// One policy with bare calls. Its texts are safe to print.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Finding {
    pub table: String,
    pub policy: String,
    pub calls: Vec<String>,
    /// The statement that writes the policy with each call in a sub-select;
    /// None where that isn't certain to mean the same.
    pub fix: Option<String>,
    /// What to change by hand when there is no `fix`.
    pub by_hand: Option<String>,
}

/// The policies of a database that use such a function, as one JSON array.
/// Postgres records a policy's functions (its own excepted) in pg_depend.
/// The search_path decides which names `pg_get_expr` writes with their
/// schema, so it is set here: the owner's lane and the superuser's answer
/// the same text.
const POLICIES_SQL: &str = "SET search_path = pg_catalog, pg_temp;\n\
    WITH k2_policy_calls AS (\n\
      SELECT p.oid, p.polname, p.polrelid, p.polqual, p.polwithcheck,\n\
        pg_catalog.jsonb_agg(DISTINCT j.f ORDER BY j.f) AS functions\n\
      FROM pg_catalog.pg_policy p\n\
      JOIN pg_catalog.pg_depend d ON d.classid = 'pg_catalog.pg_policy'::pg_catalog.regclass AND d.objid = p.oid\n\
        AND d.refclassid = 'pg_catalog.pg_proc'::pg_catalog.regclass\n\
      JOIN pg_catalog.pg_proc f ON f.oid = d.refobjid AND f.pronargs = 0 AND f.provolatile = 's' AND f.prokind = 'f'\n\
      JOIN pg_catalog.pg_namespace fn ON fn.oid = f.pronamespace AND fn.nspname <> 'pg_catalog'\n\
      CROSS JOIN LATERAL (SELECT pg_catalog.jsonb_build_object('schema', fn.nspname, 'name', f.proname,\n\
        'call', pg_catalog.format('%I.%I()', fn.nspname, f.proname),\n\
        'kind', CASE WHEN f.proretset THEN 'rows' WHEN f.prorettype = 'pg_catalog.record'::pg_catalog.regtype THEN 'record' ELSE 'plain' END) AS f) j\n\
      GROUP BY p.oid, p.polname, p.polrelid, p.polqual, p.polwithcheck\n\
    )\n\
    SELECT coalesce(pg_catalog.jsonb_agg(pg_catalog.jsonb_build_object(\n\
        'table', pg_catalog.format('%I.%I', n.nspname, c.relname), 'policy', w.polname,\n\
        'qual', pg_catalog.pg_get_expr(w.polqual, w.polrelid), 'check', pg_catalog.pg_get_expr(w.polwithcheck, w.polrelid),\n\
        'functions', w.functions) ORDER BY n.nspname, c.relname, w.polname), '[]'::pg_catalog.jsonb)::text\n\
    FROM k2_policy_calls w\n\
    JOIN pg_catalog.pg_class c ON c.oid = w.polrelid\n\
    JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace\n\
    WHERE NOT (n.nspname = 'public' AND c.relname LIKE E'\\\\_k2\\\\_%');";

fn read(out: &str) -> Result<Vec<Policy>, OpsError> {
    // The superuser's lane prints its SETs first.
    let line = out.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("");
    serde_json::from_str(line).map_err(|e| OpsError::Engine(format!("Postgres's answer about the policies can't be read: {e}")))
}

/// `s` as it is printed: a control, bidi or invisible character in a name
/// or a text of the App's is written `\u{..}`, so it can't act on the
/// terminal of whoever reads the line.
fn shown(s: &str) -> String {
    k2_core::federation::escape_capped_keeping(s, usize::MAX, |c| !hidden_or_break(c))
}

/// `expr` on one line: the line breaks `pg_get_expr` puts between words are
/// spaces, one inside a name or a text stays.
fn one_line(expr: &str) -> Option<String> {
    if expr.is_empty() {
        return None;
    }
    let (mut out, mut at) = (String::with_capacity(expr.len()), 0);
    for t in pg_query::scan(expr).ok()?.tokens {
        let (start, end) = (usize::try_from(t.start).ok()?, usize::try_from(t.end).ok()?);
        let gap = expr.get(at..start)?;
        out.push_str(if gap.contains('\n') { " " } else { gap });
        out.push_str(expr.get(start..end)?);
        at = end;
    }
    out.push_str(expr.get(at..)?.trim_end());
    Some(out)
}

/// One bare call in an expression.
#[derive(Debug, Clone, PartialEq)]
struct Bare {
    call: String,
    /// Where it is, when putting it in a `(SELECT …)` there is certain to
    /// mean the same; else what to do by hand.
    at: Result<std::ops::Range<usize>, String>,
}

type Json = serde_json::Value;

/// What is around a place in the expression.
#[derive(Clone, Copy, Default)]
struct Around {
    /// In a sub-select that runs once: it reads no table and no column.
    once: bool,
    /// In a sub-select that reads a column of the row the policy is asked about.
    row: bool,
    /// The right side of ANY, ALL or SOME itself, or a cast of it.
    any: bool,
    /// A function in FROM.
    from: bool,
}

fn empty(v: &Json) -> bool {
    v.as_array().is_none_or(|a| a.is_empty())
}

/// Every value in `v` under the name `key`.
fn each<'a>(v: &'a Json, key: &str) -> Vec<&'a Json> {
    let (mut found, mut stack) = (Vec::new(), vec![v]);
    while let Some(v) = stack.pop() {
        match v {
            Json::Object(m) => {
                found.extend(m.get(key));
                stack.extend(m.values());
            }
            Json::Array(a) => stack.extend(a),
            _ => {}
        }
    }
    found
}

/// Does a sub-select with these columns read one from outside it?
/// `pg_get_expr` writes every column in a sub-select with its table's name.
fn reads_the_row(sel: &Json, columns: &[&Json]) -> bool {
    let tables = each(sel, "RangeVar").into_iter().filter(|t| t["alias"].is_null()).filter_map(|t| t["relname"].as_str());
    let names: Vec<&str> = each(sel, "alias").into_iter().filter_map(|a| a["aliasname"].as_str()).chain(tables).collect();
    columns.iter().any(|c| match c["fields"].as_array().map(Vec::as_slice) {
        Some([table, _, ..]) => table["node"]["String"]["sval"].as_str().is_none_or(|t| !names.contains(&t)),
        _ => true,
    })
}

const HEAD: &str = "SELECT ";

/// The calls in `expr` of one of `functions` that can run for every row:
/// not in a sub-select that runs once. None: the expression can't be read.
fn bare_calls(expr: &str, functions: &[Func]) -> Option<Vec<Bare>> {
    let parsed = pg_query::parse(&format!("{HEAD}{expr}")).ok()?;
    let tree = serde_json::to_value(&parsed.protobuf).ok()?;
    // The outermost SELECT is HEAD's.
    let target = each(&tree, "SelectStmt").into_iter().next()?.get("target_list")?;
    let mut found = Vec::new();
    walk(target, Around::default(), expr, functions, &mut found);
    found.sort_by_key(|(at, _)| *at);
    Some(found.into_iter().map(|(_, b)| b).collect())
}

fn walk(v: &Json, around: Around, expr: &str, functions: &[Func], found: &mut Vec<(i64, Bare)>) {
    use pg_query::protobuf::AExprKind;
    let m = match v {
        Json::Object(m) => m,
        Json::Array(a) => return a.iter().for_each(|v| walk(v, around, expr, functions, found)),
        _ => return,
    };
    let plain = Around { any: false, ..around };
    for (k, v) in m {
        match k.as_str() {
            "node" => walk(v, around, expr, functions, found),
            "TypeCast" => walk(&v["arg"], around, expr, functions, found),
            "SelectStmt" => {
                let columns = each(v, "ColumnRef");
                let once = empty(&v["from_clause"]) && columns.is_empty();
                walk(v, Around { once, row: reads_the_row(v, &columns), any: false, from: false }, expr, functions, found);
            }
            // Its rows are kept while the sub-select runs again, unless
            // Postgres writes its body into the sub-select.
            "RangeFunction" if around.row => walk(&v["functions"], Around { from: true, ..plain }, expr, functions, found),
            "RangeFunction" => {}
            "AExpr" if [AExprKind::AexprOpAny as i64, AExprKind::AexprOpAll as i64].contains(&v["kind"].as_i64().unwrap_or(0)) => {
                walk(&v["lexpr"], plain, expr, functions, found);
                walk(&v["rexpr"], Around { any: true, ..around }, expr, functions, found);
            }
            "FuncCall" => {
                found.extend(bare(v, around, expr, functions).map(|b| (v["location"].as_i64().unwrap_or(0), b)));
                walk(v, plain, expr, functions, found);
            }
            _ => walk(v, plain, expr, functions, found),
        }
    }
}

/// `call`, when it is of one of `functions` and can run for every row.
fn bare(call: &Json, around: Around, expr: &str, functions: &[Func]) -> Option<Bare> {
    if around.once || !empty(&call["args"]) {
        return None;
    }
    let parts: Vec<&str> = call["funcname"].as_array()?.iter().filter_map(|p| p["node"]["String"]["sval"].as_str()).collect();
    let f = functions.iter().find(|f| parts == [f.schema.as_str(), f.name.as_str()])?;
    let name = shown(&f.call);
    let by_hand = if around.from || f.kind == Kind::Rows {
        Some(format!("{name} returns rows: write the sub-select so that it reads no column of the policy's own table, as in org IN (SELECT o FROM {name} o)"))
    } else if around.any {
        Some(format!(
            "give the right side a cast, as in = ANY ((SELECT {name})::uuid[]), with the type the function returns: \
             without it Postgres takes ANY (SELECT …) for a list of rows and refuses it"
        ))
    } else if f.kind == Kind::Record {
        Some(format!("{name} returns a record: choose its column inside the sub-select, as in (SELECT ({name}).org)"))
    } else {
        None
    };
    let at = match by_hand {
        Some(by_hand) => Err(by_hand),
        None => place(call, f, expr).ok_or_else(|| format!("put {name} in a (SELECT …)")),
    };
    Some(Bare { call: name, at })
}

/// The bytes of `expr` that are this call, when they are exactly its text.
fn place(call: &Json, f: &Func, expr: &str) -> Option<std::ops::Range<usize>> {
    let start = usize::try_from(call["location"].as_i64()?).ok()?.checked_sub(HEAD.len())?;
    let at = start..start.checked_add(f.call.len())?;
    (expr.get(at.clone())? == f.call && !f.schema.contains("()") && !f.name.contains("()")).then_some(at)
}

/// `expr` with each of `calls`, in their order, in a sub-select.
fn wrapped(expr: &str, calls: &[std::ops::Range<usize>]) -> Option<String> {
    let (mut s, mut done) = (String::new(), 0);
    for at in calls {
        s.push_str(expr.get(done..at.start)?);
        s.push_str(&format!("(SELECT {})", expr.get(at.clone())?));
        done = at.end;
    }
    s.push_str(expr.get(done..)?);
    Some(s)
}

/// What there is to say about `p`, if anything. None inside: it can't be read.
fn finding(p: &Policy) -> Option<Option<Finding>> {
    let mut calls: Vec<String> = Vec::new();
    let mut by_hand: Vec<String> = Vec::new();
    let mut clauses = String::new();
    for (clause, expr) in [("USING", &p.qual), ("WITH CHECK", &p.check)] {
        let Some(expr) = expr else { continue };
        let expr = one_line(expr)?;
        let found = bare_calls(&expr, &p.functions)?;
        if found.is_empty() {
            continue;
        }
        let mut places = Vec::new();
        for b in found {
            match b.at {
                Ok(at) => places.push(at),
                Err(how) if !by_hand.contains(&how) => by_hand.push(how),
                Err(_) => {}
            }
            if !calls.contains(&b.call) {
                calls.push(b.call);
            }
        }
        clauses.push_str(&format!(" {clause} ({})", wrapped(&expr, &places)?));
    }
    if calls.is_empty() {
        return Some(None);
    }
    let fix = format!("ALTER POLICY {} ON {}{clauses};", pg_quote_ident(&p.policy), p.table);
    if by_hand.is_empty() && fix.chars().any(hidden_or_break) {
        by_hand.push("put each call in a (SELECT …); a name or a text of the policy has characters that can't be printed, so there is no line to copy".into());
    }
    let by_hand = (!by_hand.is_empty()).then(|| by_hand.join("; "));
    Some(Some(Finding {
        table: shown(&p.table),
        policy: shown(&p.policy),
        calls,
        fix: by_hand.is_none().then_some(fix),
        by_hand,
    }))
}

impl Finding {
    /// What to do about it: the statement, or the sentence.
    fn cure(&self) -> String {
        match (&self.fix, &self.by_hand) {
            (Some(fix), _) => format!("In a (SELECT …) it runs once: {fix}"),
            (None, how) => format!("To change by hand: {}", how.as_deref().unwrap_or("put the call in a (SELECT …)")),
        }
    }
}

/// Reading a policy's expression opens its table, so a lock someone holds
/// there holds the read up. Beside a migration it waits at most this, and
/// never longer than the migration's own lock wait: the warning never keeps
/// a migration from its own limits, nor from running.
const READ_LOCK_WAIT: std::time::Duration = std::time::Duration::from_millis(200);

/// The limits of a read beside a migration whose lock wait is `lock_cap`.
/// Never a lock wait of 0: to Postgres that is no limit at all.
fn read_limits(lock_cap: std::time::Duration) -> one_query::Limits {
    let lock = READ_LOCK_WAIT.min(lock_cap).max(std::time::Duration::from_millis(1));
    one_query::Limits { lock, statement: std::time::Duration::from_secs(10), total: std::time::Duration::from_secs(15) }
}

/// `db doctor`'s read, as the superuser: the same limits, set in the session.
fn doctor_sql() -> String {
    let l = read_limits(READ_LOCK_WAIT);
    format!("SET lock_timeout = '{}ms';\nSET statement_timeout = '{}ms';\n{POLICIES_SQL}", l.lock.as_millis(), l.statement.as_millis())
}

/// Did a read fail on one of its limits?
fn in_time(hint: &str) -> bool {
    let why = hint.to_ascii_lowercase();
    why.contains("lock timeout") || why.contains("statement timeout") || why.contains("time limit")
}

/// Why the policies weren't read.
#[derive(Debug, Clone, PartialEq)]
enum Unread {
    /// A lock or a time limit: said, in one line.
    InTime,
    /// Anything else: left to `db doctor`.
    Other,
}

fn read_within(ops: &dyn SystemOps, db: &str, user: &str, password: &str, lock_cap: std::time::Duration) -> Result<Vec<Policy>, Unread> {
    let out = one_query::exec_within(ops, db, user, password, POLICIES_SQL, read_limits(lock_cap))
        .map_err(|e| if in_time(e.hint()) { Unread::InTime } else { Unread::Other })?;
    read(&out).map_err(|_| Unread::Other)
}

/// The policies as they are before a migration runs, or why they weren't
/// read (then the migration's warnings are left out).
pub(super) struct Before(Result<Vec<Policy>, Unread>);

/// `lock_cap`: the migration's own lock wait.
pub(super) fn before(ops: &dyn SystemOps, db: &str, user: &str, password: &str, lock_cap: std::time::Duration) -> Before {
    Before(read_within(ops, db, user, password, lock_cap))
}

/// The line `db migrate` answers when the policies couldn't be read in time.
fn not_read_in_time() -> String {
    format!("the migration's policies weren't checked for calls that run per row: a table was locked or busy ({CLI_NAME} db doctor lists them later)")
}

/// What `db migrate` says: one line per policy that is new or changed since
/// `before` and has a bare call. What can't be read is left out here, and
/// said by `db doctor`: the migration is applied either way.
pub(super) fn warnings(ops: &dyn SystemOps, db: &str, user: &str, password: &str, before: &Before, lock_cap: std::time::Duration) -> Vec<String> {
    // Not read before: no second read for nothing.
    let before = match &before.0 {
        Ok(before) => before,
        Err(Unread::InTime) => return vec![not_read_in_time()],
        Err(Unread::Other) => return Vec::new(),
    };
    let now = match read_within(ops, db, user, password, lock_cap) {
        Ok(now) => now,
        Err(Unread::InTime) => return vec![not_read_in_time()],
        Err(Unread::Other) => return Vec::new(),
    };
    now.iter()
        .filter(|p| !before.contains(p))
        .filter_map(|p| finding(p).flatten())
        .map(|f| {
            format!(
                "policy {} on {} calls {} bare, so it can run for every row. {} (why: {CLI_NAME} study db, POLICIES)",
                pg_quote_ident(&f.policy),
                f.table,
                f.calls.join(" and "),
                f.cure(),
            )
        })
        .collect()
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
        let policies = cluster_of(name)
            .and_then(|cl| su_psql(ops, &cl, name, &["-v", "ON_ERROR_STOP=1", "-tA"], Some(doctor_sql().as_bytes())))
            .and_then(|out| read(&out));
        match policies {
            Ok(policies) => {
                for p in &policies {
                    match finding(p) {
                        Some(None) => {}
                        Some(Some(f)) => found.push(serde_json::json!({
                            "database": name, "table": f.table, "policy": f.policy, "calls": f.calls, "fix": f.fix, "byHand": f.by_hand
                        })),
                        None => unread.push(format!("{name}: the policy {} on {}", shown(&pg_quote_ident(&p.policy)), shown(&p.table))),
                    }
                }
            }
            Err(e) if in_time(e.hint()) => unread.push(format!("{name}: a table with a policy was locked or busy, so its policies weren't read this time")),
            Err(e) => unread.push(format!("{name}: {}", shown(e.hint()))),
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
        let cure = first["fix"].as_str().map_or_else(|| format!("policy {} on {}, to change by hand: {}", s("policy"), s("table"), s("byHand")), str::to_string);
        let more = if found.len() > 1 { format!(" (all {} in policyCalls: {CLI_NAME} db doctor --json)", found.len()) } else { String::new() };
        parts.push(format!(
            "row-security policies that call a function bare, so it can run for every row: {} in {}. The first, in {}: {}{more}. \
             The database's own agent makes the change, in a migration ({CLI_NAME} study db, POLICIES)",
            found.len(),
            databases.into_iter().collect::<Vec<_>>().join(", "),
            s("database"),
            cure,
        ));
    }
    if !unread.is_empty() {
        parts.push(format!("policies not checked ({})", unread.join("; ")));
    }
    (!parts.is_empty()).then(|| parts.join(". "))
}

#[cfg(test)]
#[path = "ops_policy_calls_tests.rs"]
mod tests;

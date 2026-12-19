//! Every plain table's row count in one database: the one counter, for a
//! restore drill ([`crate::pitr`]) and for an upgrade's check
//! ([`crate::pgmove`]).
//!
//! Each count is Postgres's own answer to `COPY <table> TO '/dev/null'`
//! (`COPY <rows>`): every row whatever the table's row security, whoever
//! owns it. `COPY` takes plain tables only, so a name that has become
//! something else since it was listed is refused, and the caller says so.
//! One column is enough (the shortest), in the server's own encoding.

use serde_json::Value;

/// Opens a script K2 runs as postgres in a database that has an owner: K2's
/// own limits and messages, whatever the database's settings say (`ALTER
/// DATABASE … SET`). Answers nothing. `transaction_timeout` is 17's.
pub(crate) const OWN_SETTINGS: &str = "\\set QUIET on\n\
SET client_min_messages = 'error';\n\
SET statement_timeout = 0;\n\
SET lock_timeout = 0;\n\
SET idle_in_transaction_session_timeout = 0;\n\
SET default_transaction_read_only = off;\n\
SELECT pg_catalog.current_setting('transaction_timeout', true) IS NOT NULL AS k2_has_it \\gset\n\
\\if :k2_has_it\n\
SET transaction_timeout = 0;\n\
\\endif\n\
\\set QUIET off\n";

/// For each table a line `["schema.table", oid, [the oids it inherits from]]`
/// and then its `COPY`, all at one moment.
const COUNTS: &str = "\\set VERBOSITY verbose\n\
BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;\n\
SELECT pg_catalog.format('SELECT %L', pg_catalog.json_build_array(n.nspname || '.' || c.relname, c.oid::int8, (\
WITH RECURSIVE up(o) AS (SELECT i.inhparent FROM pg_catalog.pg_inherits i WHERE i.inhrelid = c.oid \
UNION SELECT i.inhparent FROM pg_catalog.pg_inherits i JOIN up ON i.inhrelid = up.o) \
SELECT coalesce(pg_catalog.json_agg(o::int8), '[]') FROM up))), \
pg_catalog.format('COPY %I.%I %s TO ''/dev/null'' (ENCODING %L)', n.nspname, c.relname, (\
SELECT pg_catalog.format('(%I)', a.attname) FROM pg_catalog.pg_attribute a \
WHERE a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped AND a.attgenerated = '' \
ORDER BY a.attlen < 0, a.attlen, a.attstorage <> 'p', a.atttypmod < 0, a.atttypmod, a.attnum LIMIT 1), pg_catalog.getdatabaseencoding()) \
FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
WHERE c.relkind = 'r' AND n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname NOT LIKE 'pg\\_%' \
ORDER BY n.nspname || '.' || c.relname\n\
\\gexec\n\
COMMIT;\n";

/// Why there is no count.
#[derive(Debug, PartialEq)]
pub(crate) enum NoCount {
    /// A table was changed while they were counted: the sentence that says so.
    Changed(String),
    Failed(String),
}

impl NoCount {
    pub(crate) fn say(self) -> String {
        match self {
            NoCount::Changed(s) | NoCount::Failed(s) => s,
        }
    }
}

/// (`schema.table`, rows) of every plain table of `db`. A table others
/// inherit from counts theirs too, as a `SELECT` from it does. `run`: a psql
/// script as postgres in `db` (`-tA`, stop on error).
pub(crate) fn count(db: &str, run: impl FnOnce(&str) -> Result<String, String>) -> Result<Vec<(String, i64)>, NoCount> {
    let out = run(&format!("{OWN_SETTINGS}{COUNTS}")).map_err(|e| match changed(&e) {
        Some(what) => NoCount::Changed(format!(
            "changed: a table of database {db} was changed while the rows were counted ({what}), so the count stopped there; run it again"
        )),
        None => NoCount::Failed(e),
    })?;
    read(&out).map_err(NoCount::Failed)
}

/// Postgres's words when a listed table isn't there any more as it was
/// listed, by the error's code: another kind of relation, no such table,
/// schema or column, a column that can't be copied.
fn changed(said: &str) -> Option<String> {
    said.lines().find_map(|l| {
        let (code, what) = l.split_once("ERROR:  ")?.1.split_once(": ")?;
        matches!(code, "42809" | "42P01" | "3F000" | "42703" | "42P10").then(|| what.trim().to_string())
    })
}

fn read(out: &str) -> Result<Vec<(String, i64)>, String> {
    struct Table {
        name: String,
        oid: i64,
        of: Vec<i64>,
        rows: i64,
    }
    let mut all: Vec<Table> = Vec::new();
    let mut listed: Option<Table> = None;
    let (mut begun, mut done) = (false, false);
    for l in out.lines().filter(|l| !l.trim().is_empty()) {
        let bad = || format!("count answer {l:?}");
        if l == "BEGIN" && !begun {
            begun = true;
        } else if !begun || done {
            return Err(bad());
        } else if l == "COMMIT" && listed.is_none() {
            done = true;
        } else if let (Some(n), Some(t)) = (l.strip_prefix("COPY "), listed.as_mut()) {
            t.rows = n.trim().parse().ok().filter(|n| *n >= 0).ok_or_else(bad)?;
            all.extend(listed.take());
        } else if l.starts_with('[') && listed.is_none() {
            let v: Value = serde_json::from_str(l).map_err(|_| bad())?;
            if v.as_array().map(Vec::len) != Some(3) {
                return Err(bad());
            }
            let of = v[2].as_array().ok_or_else(bad)?.iter().map(|o| o.as_i64().ok_or_else(bad)).collect::<Result<_, _>>()?;
            listed = Some(Table { name: v[0].as_str().ok_or_else(bad)?.into(), oid: v[1].as_i64().ok_or_else(bad)?, of, rows: 0 });
        } else {
            return Err(bad());
        }
    }
    if !done {
        return Err("the count's answer stops before its end".into());
    }
    let under = |oid: i64| all.iter().filter(|t| t.of.contains(&oid)).map(|t| t.rows).sum::<i64>();
    Ok(all.iter().map(|t| (t.name.clone(), t.rows + under(t.oid))).collect())
}

#[cfg(test)]
#[path = "table_counts_fixture.rs"]
pub(crate) mod fixture;

#[cfg(test)]
#[path = "superuser_sites_tests.rs"]
mod superuser_sites;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_table_has_its_own_count_and_a_parent_its_childrens() {
        let out = "BEGIN\n[\"app.a|b\", 7, []]\nCOPY 2\n[\"app.child\", 8, [7]]\nCOPY 3\n[\"app.grandchild\", 9, [8, 7]]\nCOPY 4\n[\"app.new\\nline\", 10, []]\nCOPY 0\nCOMMIT\n";
        let want = [("app.a|b", 9), ("app.child", 7), ("app.grandchild", 4), ("app.new\nline", 0)];
        assert_eq!(read(out).unwrap(), want.map(|(t, n)| (t.to_string(), n)));
        assert_eq!(read("BEGIN\nCOMMIT").unwrap(), vec![]);
    }

    #[test]
    fn an_answer_that_is_not_whole_is_an_error() {
        for bad in [
            "",
            "BEGIN\n",
            "COMMIT\n",
            "BEGIN\n[\"a.b\", 1, []]\nCOMMIT\n",
            "BEGIN\n[\"a.b\", 1, []]\nCOPY 1\n",
            "BEGIN\n[\"a.b\", 1, []]\n[\"a.c\", 2, []]\nCOPY 1\nCOMMIT\n",
            "BEGIN\nCOPY 3\nCOMMIT\n",
            "BEGIN\n[\"a.b\", 1, []]\nCOPY x\nCOMMIT\n",
            "BEGIN\n[\"a.b\"]\nCOPY 1\nCOMMIT\n",
            "BEGIN\n[\"a.b\", 1, [], 2]\nCOPY 1\nCOMMIT\n",
            "BEGIN\n[\"a.b\", 1, []]\nCOPY -1\nCOMMIT\n",
            "SET\nBEGIN\nCOMMIT\n",
            "BEGIN\nCOMMIT\nCOPY 1\n",
            "BEGIN\nsomething\nCOMMIT\n",
        ] {
            assert!(read(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_changed_table_is_told_by_the_errors_code() {
        let say = |e: &str| count("shop", |_| Err(e.to_string()));
        for (code, what) in [
            ("42809", "cannot copy from view \"b\""),
            ("42P01", "relation \"app.b\" does not exist"),
            ("3F000", "schema \"app\" does not exist"),
            ("42703", "column \"id\" of relation \"b\" does not exist"),
            ("42P10", "column \"id\" is a generated column"),
        ] {
            let e = format!("psql exit 3: psql:<stdin>:20: ERROR:  {code}: {what}\nLOCATION:  somewhere, x.c:1");
            let Err(NoCount::Changed(s)) = say(&e) else { panic!("{code}") };
            assert!(s.contains(what) && s.contains("database shop") && !s.contains("LOCATION"), "{s}");
        }
        for other in ["psql exit 2: connection refused", "psql exit 3: ERROR:  57014: canceling statement due to statement timeout"] {
            assert_eq!(say(other), Err(NoCount::Failed(other.to_string())));
        }
    }
}

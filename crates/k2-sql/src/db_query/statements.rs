//! The SQL of one `k2 db query`, cut into statements with PostgreSQL's own
//! grammar (pg_query), and what can't run here said before anything does.
//!
//! SQL the grammar can't read isn't refused here: Postgres gets it and says
//! why, with its own words and position.

use pg_query::NodeEnum;

use crate::ops::one_query::Tok;

/// One statement of the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stmt {
    /// As the grammar read it, comments before it and all: what is sent is
    /// what was looked at, never a piece cut out of it.
    pub sql: String,
    /// Where `sql` starts in the whole text, in bytes.
    pub from: usize,
    /// Where its first word is, for the line an error names.
    pub at: usize,
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// `SELECT`, `VALUES`, `TABLE`.
    Select,
    /// `INSERT … SELECT`: into which table (its access rules aren't what
    /// decides which rows are read).
    InsertSelect { into: String },
    /// `INSERT … VALUES`.
    Insert,
    Update,
    Delete,
    Merge,
    /// The person's own `EXPLAIN …`.
    Explain,
    /// `CREATE TABLE … AS`.
    CreateAs,
    /// Anything else.
    Other,
    /// The grammar couldn't read it: Postgres says why.
    Unread,
}

impl Kind {
    /// `EXPLAIN` takes it.
    pub fn explainable(&self) -> bool {
        !matches!(self, Kind::Explain | Kind::Other)
    }

    /// Which rows it reads or changes can depend on a table's access rules.
    pub fn rows_follow_rules(&self) -> bool {
        matches!(self, Kind::Select | Kind::InsertSelect { .. } | Kind::Update | Kind::Delete | Kind::Merge | Kind::CreateAs)
    }

    /// The rights on a table it needs, beside SELECT.
    pub fn table_right(&self) -> Option<&'static str> {
        match self {
            Kind::Insert | Kind::InsertSelect { .. } => Some("INSERT"),
            Kind::Update => Some("UPDATE"),
            Kind::Delete => Some("DELETE"),
            _ => None,
        }
    }
}

/// The 1-based line of byte `at` in `sql`.
pub fn line_of(sql: &str, at: usize) -> usize {
    sql.as_bytes()[..at.min(sql.len())].iter().filter(|b| **b == b'\n').count() + 1
}

fn kind_of(node: Option<&NodeEnum>) -> Kind {
    match node {
        Some(NodeEnum::SelectStmt(_)) => Kind::Select,
        Some(NodeEnum::InsertStmt(i)) => {
            let from = i.select_stmt.as_ref().and_then(|n| n.node.as_ref());
            match from {
                Some(NodeEnum::SelectStmt(s)) if s.values_lists.is_empty() => {
                    Kind::InsertSelect { into: i.relation.as_ref().map(|r| r.relname.clone()).unwrap_or_default() }
                }
                _ => Kind::Insert,
            }
        }
        Some(NodeEnum::UpdateStmt(_)) => Kind::Update,
        Some(NodeEnum::DeleteStmt(_)) => Kind::Delete,
        Some(NodeEnum::MergeStmt(_)) => Kind::Merge,
        Some(NodeEnum::ExplainStmt(_)) => Kind::Explain,
        Some(NodeEnum::CreateTableAsStmt(_)) => Kind::CreateAs,
        _ => Kind::Other,
    }
}

/// How many bytes of white space and comments come before the statement:
/// for the line an error names.
fn lead(text: &str) -> usize {
    let mut at = 0;
    for (kind, piece) in crate::ops::one_query::tokens(text) {
        if !matches!(kind, Tok::Space | Tok::Comment) {
            break;
        }
        at += piece.len();
    }
    at
}

fn copy_needs_psql(line: usize) -> String {
    format!("line {line}: COPY to or from the client needs psql: {} db run -- psql. For a query's result as CSV: --csv", k2_core::brand::CLI_NAME)
}

/// The statements of `sql`, or why it can't run here (a usage error).
pub fn read(sql: &str, file: bool) -> Result<Vec<Stmt>, String> {
    if let Some((line, cmd)) = crate::ops::one_query::meta_command_at(sql) {
        // `\.` ends COPY … FROM STDIN's data: it is the COPY that can't run here.
        if cmd == "\\." {
            return Err(copy_needs_psql(line));
        }
        return Err(format!(
            "line {line}: {cmd} is psql's own command, not SQL. With psql itself: {} db run -- psql. To see your tables and columns: {0} db query --help (SEE WHAT IS THERE)",
            k2_core::brand::CLI_NAME
        ));
    }
    if sql.contains('\0') {
        return Err("the SQL holds a NUL character".into());
    }
    let Ok(parsed) = pg_query::parse(sql) else {
        return Ok(vec![Stmt { sql: sql.to_string(), from: 0, at: 0, kind: Kind::Unread }]);
    };
    let mut out = Vec::new();
    for raw in &parsed.protobuf.stmts {
        let from = usize::try_from(raw.stmt_location).unwrap_or(0).min(sql.len());
        let to = match usize::try_from(raw.stmt_len).unwrap_or(0) {
            0 => sql.len(),
            n => (from + n).min(sql.len()),
        };
        let text = sql.get(from..to).ok_or("the SQL's statements don't line up")?;
        let at = from + lead(text);
        let node = raw.stmt.as_ref().and_then(|n| n.node.as_ref());
        let line = line_of(sql, at);
        match node {
            Some(NodeEnum::TransactionStmt(t)) if !savepoint(t.kind()) => {
                let word = text[lead(text)..].split_whitespace().next().unwrap_or("COMMIT").trim_end_matches(';').to_uppercase();
                return Err(format!(
                    "line {line}: take {word} out: {} runs your SQL as one transaction and saves it at the end itself",
                    k2_core::brand::PRODUCT_NAME
                ));
            }
            Some(NodeEnum::CopyStmt(c)) if c.filename.is_empty() && !c.is_program => return Err(copy_needs_psql(line)),
            _ => {}
        }
        out.push(Stmt { sql: text.to_string(), from, at, kind: kind_of(node) });
    }
    match out.len() {
        0 => Err("there is no SQL statement in it".into()),
        n if n > 1 && !file => Err(format!("that is {n} statements: one at a time, or --file (several run as one transaction)")),
        _ => Ok(out),
    }
}

fn savepoint(k: pg_query::protobuf::TransactionStmtKind) -> bool {
    use pg_query::protobuf::TransactionStmtKind as K;
    matches!(k, K::TransStmtSavepoint | K::TransStmtRelease | K::TransStmtRollbackTo)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(sql: &str) -> Vec<Kind> {
        read(sql, true).unwrap_or_else(|e| panic!("{sql}: {e}")).into_iter().map(|s| s.kind).collect()
    }

    #[test]
    fn each_statement_with_its_place() {
        let sql = "-- first\nSELECT ';' AS x;\n\n  UPDATE t SET a = $q$;$q$;\nDELETE FROM t";
        let got = read(sql, true).unwrap();
        assert_eq!(got.iter().map(|s| s.kind.clone()).collect::<Vec<_>>(), [Kind::Select, Kind::Update, Kind::Delete]);
        assert_eq!(got[1].sql, "\n\n  UPDATE t SET a = $q$;$q$");
        assert_eq!((line_of(sql, got[1].at), line_of(sql, got[2].at)), (4, 5));
        assert!(sql[got[2].from..] == got[2].sql && sql[got[2].at..].starts_with("DELETE"));
    }

    /// What runs is the text Postgres's grammar read as that statement: a
    /// comment is never cut in the middle, whatever is nested in it.
    #[test]
    fn a_statement_is_sent_as_it_was_read() {
        let inside = "/* /* */ COMMIT AND CHAIN; -- */ SELECT 1";
        let got = read(&format!("DELETE FROM orders;\n{inside}"), true).unwrap();
        assert_eq!((got[1].sql.trim(), &got[1].kind), (inside, &Kind::Select));
        let got = read("/* /* */ DELETE FROM orders; -- */ SELECT 1", false).unwrap();
        assert_eq!((got[0].sql.as_str(), &got[0].kind), ("/* /* */ DELETE FROM orders; -- */ SELECT 1", &Kind::Select));
        assert_eq!(read("/* a /* b */ c */ SELECT 1", false).unwrap()[0].sql, "/* a /* b */ c */ SELECT 1");
        assert_eq!(read("-- note\rSELECT 1", false).unwrap()[0].sql, "-- note\rSELECT 1", "a carriage return ends the comment too");
        assert!(read("SELECT 1;\n/* a /* b */\n c */ COMMIT", true).unwrap_err().starts_with("line 3: take COMMIT out"));
        assert!(read("SELECT 1;\n-- note\r COMMIT", true).unwrap_err().starts_with("line 2: take COMMIT out"));
    }

    #[test]
    fn what_each_one_is() {
        assert_eq!(kinds("VALUES (1)"), [Kind::Select]);
        assert_eq!(kinds("INSERT INTO t VALUES (1)"), [Kind::Insert]);
        assert_eq!(kinds("INSERT INTO t SELECT * FROM u"), [Kind::InsertSelect { into: "t".into() }]);
        assert_eq!(kinds("EXPLAIN SELECT 1"), [Kind::Explain]);
        assert_eq!(kinds("CREATE TABLE t (x int)"), [Kind::Other]);
        assert_eq!(kinds("SELECT * FROM"), [Kind::Unread], "Postgres says what is wrong with it");
        assert!(!Kind::Explain.explainable() && !Kind::Other.explainable() && Kind::Update.explainable());
    }

    #[test]
    fn what_cannot_run_here_names_its_line() {
        let no = |sql: &str| read(sql, true).expect_err(sql);
        assert!(no("UPDATE t SET a = 1;\nCOMMIT;\nSELECT 1").starts_with("line 2: take COMMIT out"));
        assert!(no("begin;\nSELECT 1;").starts_with("line 1: take BEGIN out"));
        assert!(no("SELECT 1;\n-- keep it\n/* now */ COMMIT;").starts_with("line 3: take COMMIT out"));
        assert!(no("SELECT 1;\nROLLBACK").contains("line 2: take ROLLBACK out"));
        assert!(no("SELECT 1;\n\\dt").starts_with("line 2: \\dt is psql's own command"));
        assert!(no("COPY t TO STDOUT").contains("COPY"));
        for copy in ["COPY t FROM STDIN", "COPY t FROM STDIN;\n1\n\\.\n"] {
            assert!(no(copy).contains("COPY to or from the client needs psql"), "{copy}: {}", no(copy));
        }
        assert!(no("  -- nothing\n").contains("no SQL statement"));
        assert_eq!(kinds("SAVEPOINT a; SELECT 1; ROLLBACK TO a; RELEASE a").len(), 4);
        assert!(read("SELECT 1; SELECT 2", false).expect_err("one at a time").starts_with("that is 2 statements"));
        assert_eq!(read("SELECT 1;", false).unwrap().len(), 1, "a closing ; is no second statement");
    }
}

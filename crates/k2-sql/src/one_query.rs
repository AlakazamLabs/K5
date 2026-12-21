//! SQL a role runs goes to Postgres as one query, never through psql.
//!
//! psql reads its own meta-commands (`\` then a word) in what it is given,
//! anywhere outside a quoted literal, a quoted name or a comment: they act
//! on the machine psql runs on, not in the database. Postgres has none:
//! a backslash there is a syntax error. So the role-level runs (`k2 db
//! migrate`'s files, the import's statements, the store and rows doors,
//! K2's own role SQL) connect with tokio-postgres and send the text as one
//! simple query: one implicit transaction, the server's own error.
//!
//! [`meta_command_at`] finds the first backslash outside a literal, name or
//! comment, as psql's lexer would see it. `k2 db migrate` refuses a file
//! with one and names its line; K2's superuser runs (through the root
//! helper, which still uses psql, with `-X`) refuse one before sending.

use std::time::Duration;

use futures_util::StreamExt;

use crate::reply_limit;

/// One role-level run: where it connects and as whom. `psql` is the
/// client binary the test double records (the real run doesn't use it).
pub struct RoleSql<'a> {
    #[cfg_attr(not(test), allow(dead_code))]
    pub psql: &'a str,
    pub port: u16,
    pub db: &'a str,
    pub user: &'a str,
    pub password: &'a str,
    /// `SET ROLE` first, on the same connection.
    pub set_role: Option<&'a str>,
    /// How long it may take: every run has a limit.
    pub limits: Limits,
    /// The server process of a run that reached its outer limit, for
    /// [`run_to_its_end`] to end.
    pub left: &'a Left,
    /// A guest's run ([`Guest`]); its statements are here, not in `sql`.
    pub guest: Option<Guest<'a>>,
}

/// A guest's run: psql's own argument list, each `-c` a query of its own on
/// one connection, up to the first that fails. What comes back is what psql
/// prints for it, rows and errors alike, and the session is as psql sets it
/// up, with the server's look after the client besides: its limits are the
/// ones its statements set.
#[derive(Debug, Clone, Copy)]
pub struct Guest<'a> {
    pub args: &'a [String],
}

/// The most a guest's answer may hold: a longer one is not sent.
pub const GUEST_ANSWER_MOST: usize = 16 << 20;
/// The most one message of it may hold: [`GUEST_ANSWER_MOST`] and what the
/// message adds to the values of its most columns.
const GUEST_MESSAGE_MOST: usize = GUEST_ANSWER_MOST + (64 << 10);
/// What a run whose answer was longer says first.
pub const GUEST_ANSWER_CUT: &str = "the answer is over 16 MiB";

impl<'a> Guest<'a> {
    fn queries(self) -> impl Iterator<Item = &'a str> {
        self.args.windows(2).filter(|w| w[0] == "-c").map(|w| w[1].as_str())
    }
}

/// One server process: its pid and when it started (µs since 1970). The
/// two together never name another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Backend {
    pub pid: i32,
    pub started: i64,
}

pub type Left = std::sync::Mutex<Option<Backend>>;

/// This connection's own [`Backend`]. Everything in it is pg_catalog's by
/// name, whatever the database's search_path is.
const ME_SQL: &str = "SELECT a.pid, (EXTRACT(epoch FROM a.backend_start) OPERATOR(pg_catalog.*) 1000000)::pg_catalog.int8 \
     FROM pg_catalog.pg_stat_activity a WHERE a.pid OPERATOR(pg_catalog.=) pg_catalog.pg_backend_pid()";

/// Run `sql` ([`super::SystemOps::run_sql`]); a run that reached its outer
/// limit has its server process ended too, before this answers.
pub(crate) fn run_to_its_end(ops: &dyn super::SystemOps, cl: &crate::cluster::Cluster, c: &RoleSql<'_>, sql: &str) -> Result<Vec<u8>, String> {
    let r = ops.run_sql(c, sql);
    let left = c.left.lock().unwrap_or_else(|e| e.into_inner()).take();
    let Some(b) = left else { return r };
    r.map_err(|e| match end_backend(ops, cl, c.db, c.user, b) {
        Ok(()) => format!("{e}; its connection was ended; look at what is there before you run it again"),
        Err(why) => {
            eprintln!("[sql] {}: the server process {} couldn't be ended: {why}", c.db, b.pid);
            format!("{e}; it may still be running there; look at what is there before you run it again")
        }
    })
}

/// How long ending a server process may take in all: Postgres has 5 s for
/// it ([`end_backend`]'s SQL).
const HELPER_WAIT: Duration = Duration::from_secs(15);

/// `what`'s answer, waited for at most `limit`. It goes on by itself after
/// that, on a thread of its own: the root helper's process isn't ours to end.
pub(crate) fn within(limit: Duration, what: impl FnOnce() -> Result<String, String> + Send + 'static) -> Result<String, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new().name("sql-helper".into()).spawn(move || _ = tx.send(what())).map_err(|e| format!("a thread for it: {e}"))?;
    rx.recv_timeout(limit).unwrap_or_else(|e| match e {
        std::sync::mpsc::RecvTimeoutError::Timeout => Err(format!("no answer after {} s", limit.as_secs())),
        std::sync::mpsc::RecvTimeoutError::Disconnected => Err("it stopped without an answer".into()),
    })
}

/// End exactly `b`, a connection of `user` to `db`: as the cluster's
/// superuser, whose reserved connections are there when all others are
/// taken. One that is gone already is fine.
fn end_backend(ops: &dyn super::SystemOps, cl: &crate::cluster::Cluster, db: &str, user: &str, b: Backend) -> Result<(), String> {
    let sql = format!(
        "SELECT pg_catalog.pg_terminate_backend(a.pid, 5000) FROM pg_catalog.pg_stat_activity a \
          WHERE a.pid = {} AND (EXTRACT(epoch FROM a.backend_start) * 1000000)::pg_catalog.int8 = {} AND a.datname = {} AND a.usename = {};",
        b.pid,
        b.started,
        super::pg_quote_literal(db),
        super::pg_quote_literal(user)
    );
    refuse_su_input(Some(sql.as_bytes()))?;
    let argv = cl.helper_psql_argv(ops, "postgres", &["-v", "ON_ERROR_STOP=1", "-tA"]);
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    let out = ops.run_helper_within(&argv, sql.as_bytes(), HELPER_WAIT)?;
    if out.lines().any(|l| l.trim() == "f") {
        return Err("it was told to stop and is still there after 5 s".into());
    }
    Ok(())
}

/// How long one run in an App's database may take. A run that reaches a limit
/// is stopped and ends in an error that says which limit it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Waiting for a lock (`lock_timeout`).
    pub lock: Duration,
    /// One statement (`statement_timeout`).
    pub statement: Duration,
    /// All of it, the connection included, counted here: at the end the
    /// connection is closed.
    pub total: Duration,
}

impl Limits {
    const fn secs(lock: u64, statement: u64, total: u64) -> Limits {
        Limits { lock: Duration::from_secs(lock), statement: Duration::from_secs(statement), total: Duration::from_secs(total) }
    }

    /// A read or write that normally takes milliseconds: the store and rows
    /// doors, K2's own tables, the stale-grant sweep.
    pub const ORDINARY: Limits = Limits::secs(15, 60, 90);

    /// The person's own migration file and what K2 does right after it. The
    /// CLI waits an hour for it.
    pub const MIGRATION: Limits = Limits::secs(300, 3600, 3700);

    /// A guest's run: its statements set their own limits (10 s for the
    /// guest's, set before anything else runs), so only the outer one
    /// counts.
    pub const GUEST: Limits = Limits::secs(0, 0, 20);

    /// A database brought over from elsewhere. The CLI waits six hours.
    pub const IMPORT: Limits = Limits::secs(300, 6 * 3600, 6 * 3600 + 100);

    /// K2's own upkeep of an App's `auth` tables, for `rows` rows: short for
    /// a lock (it is tried again), and time that grows with the rows, two
    /// minutes at most.
    pub const fn upkeep(rows: usize) -> Limits {
        let grown = 10 + rows as u64 / 200;
        let statement = if grown > 120 { 120 } else { grown };
        Limits::secs(2, statement, statement + 5)
    }

    /// The connection's options: how text is read, and these limits.
    fn options(&self) -> String {
        format!(
            "{} -c lock_timeout={}ms -c statement_timeout={}ms",
            session_options(),
            self.lock.as_millis(),
            self.statement.as_millis()
        )
    }
}

/// What every connection starts with: how text is read, and the server's look
/// whether the client is still there (Postgres on Windows can't, and refuses
/// the connection).
fn session_options() -> String {
    format!("{}{}", k2_root_proto::pg_major::STANDARD_STRINGS, if cfg!(windows) { "" } else { " -c client_connection_check_interval=5s" })
}

/// [`super::exec_as`] with limits of its own.
pub(crate) fn exec_within(
    ops: &dyn super::SystemOps,
    db: &str,
    user: &str,
    password: &str,
    sql: &str,
    limits: Limits,
) -> Result<String, super::OpsError> {
    super::exec_as_role(ops, db, user, password, sql, None, limits)
}

/// The first psql meta-command in `sql`: its 1-based line and the command
/// (`\!`, `\o`, …). `None` when every backslash is inside a literal
/// (`'…'`, `E'…'`, `$tag$…$tag$`), a quoted name (`"…"`) or a comment.
///
/// psql reads `'…'` by the server's `standard_conforming_strings`: on, a
/// backslash in it is a character; off, it starts a sequence as in `E'…'`.
/// This is the reading with it on: every session K2 sends text through
/// psql in sets it on first ([`super::PIN_SEARCH_PATH`], `PGOPTIONS` on
/// the session lane), whatever the database's own setting says.
pub(crate) fn meta_command_at(sql: &str) -> Option<(usize, String)> {
    scan(sql, true)
}

/// One reading of `sql` (`standard`: `standard_conforming_strings` on).
pub(crate) fn scan(sql: &str, standard: bool) -> Option<(usize, String)> {
    let b = sql.as_bytes();
    let (mut i, mut line, mut stmt) = (0, 1, 0);
    // The last name or number read whole: where it began and ended.
    let mut word = (0, 0);
    while i < b.len() {
        match b[i] {
            b'\n' => {
                line += 1;
                i += 1;
            }
            b'\\' => {
                let mut j = i + 1;
                while j < b.len() && !b[j].is_ascii_whitespace() && b[j] != b'\\' && j - i < 16 {
                    j += 1;
                }
                return Some((line, String::from_utf8_lossy(&b[i..j.max(i + 1)]).into_owned()));
            }
            b'\'' => {
                // In E'…' a backslash starts a sequence (\n, \'); in '…' (standard strings) it is a character.
                let kind = prefix(b, i, word);
                let e_string = match kind {
                    Some(b'E') => true,
                    Some(_) => false,
                    None => !standard,
                };
                // In a bit or hex string (B'…', X'…') a doubled quote is no
                // quote of its own: the first ends it, the second opens a
                // plain string.
                let doubles = !matches!(kind, Some(b'B' | b'X'));
                i += 1;
                while i < b.len() {
                    match b[i] {
                        b'\\' if e_string => {
                            if b.get(i + 1) == Some(&b'\n') {
                                line += 1;
                            }
                            i += 2
                        }
                        b'\'' if doubles && i + 1 < b.len() && b[i + 1] == b'\'' => i += 2,
                        // It goes on in the next quotes, read the same way.
                        b'\'' => match continues(b, i + 1, b"\r") {
                            Some(q) => i = q + 1,
                            None => break,
                        },
                        c => {
                            if c == b'\n' {
                                line += 1;
                            }
                            i += 1;
                        }
                    }
                }
                i += 1;
            }
            b'"' => {
                i += 1;
                while i < b.len() {
                    if b[i] == b'"' {
                        if i + 1 < b.len() && b[i + 1] == b'"' {
                            i += 2;
                            continue;
                        }
                        break;
                    }
                    if b[i] == b'\n' {
                        line += 1;
                    }
                    i += 1;
                }
                i += 1;
            }
            b'-' if b.get(i + 1) == Some(&b'-') => {
                while i < b.len() && !ends_line(b[i]) {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let mut depth = 1;
                i += 2;
                while i < b.len() && depth > 0 {
                    if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                        depth += 1;
                        i += 2;
                    } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                        depth -= 1;
                        i += 2;
                    } else {
                        if b[i] == b'\n' {
                            line += 1;
                        }
                        i += 1;
                    }
                }
            }
            // `$tag$ … $tag$` where a piece begins; `$1` and the rest of
            // a name or a number are read whole below.
            b'$' => match dollar_quote(sql, i) {
                Some(end) => {
                    line += sql[i..end].bytes().filter(|c| *c == b'\n').count();
                    i = end;
                }
                None => {
                    word = (i, word_end(b, i));
                    i = word.1;
                }
            },
            c if c.is_ascii_digit() || name_start(c) || c == b'.' => {
                word = (i, word_end(b, i));
                i = word.1;
            }
            b';' => {
                i += 1;
                // psql reads what follows `COPY … FROM STDIN;` as its data,
                // up to a line `\.`, which is refused here.
                if copies_in(&sql[stmt..i - 1]) {
                    let rest = sql[i..].split_inclusive('\n').collect::<Vec<_>>();
                    let at = rest.iter().position(|l| l.trim_end_matches(['\n', '\r']) == "\\.").unwrap_or(1.min(rest.len()));
                    return Some((line + at, "\\.".into()));
                }
                stmt = i;
            }
            _ => i += 1,
        }
    }
    copies_in(&sql[stmt..]).then(|| (line, "\\.".into()))
}

/// Where the text after a quote at `from` goes on in another `'`: past
/// spaces and `--` comments with a line end (one of `ends`) among them.
/// psql reads a line at a time, so for it only `\r` is one.
fn continues(b: &[u8], from: usize, ends: &[u8]) -> Option<usize> {
    let (mut k, mut ended) = (from, false);
    while k < b.len() {
        match b[k] {
            b' ' | b'\t' | 0x0b | 0x0c => k += 1,
            c if ends.contains(&c) => (k, ended) = (k + 1, true),
            b'-' if b.get(k + 1) == Some(&b'-') => {
                while k < b.len() && !ends_line(b[k]) {
                    k += 1;
                }
            }
            b'\'' if ended => return Some(k),
            _ => return None,
        }
    }
    None
}

/// A name begins with a letter, `_` or a byte of a longer character.
fn name_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c >= 0x80
}

/// What goes on a name: those, digits and `$`.
fn name_part(c: u8) -> bool {
    name_start(c) || c.is_ascii_digit() || c == b'$'
}

/// The end of the name, number or parameter (`$1`) at `i`, as psql's lexer
/// reads one ([`number_end`]).
fn word_end(b: &[u8], i: usize) -> usize {
    match b[i] {
        c if name_start(c) => name_end(b, i),
        b'$' if b.get(i + 1).is_some_and(u8::is_ascii_digit) => number_end(b, i + 1, false),
        b'$' => i + 1,
        // `..` is a piece of its own; a point and digits begin a number.
        b'.' if b.get(i + 1) == Some(&b'.') => i + 2,
        b'.' if b.get(i + 1).is_some_and(u8::is_ascii_digit) => number_end(b, i, true),
        b'.' => i + 1,
        _ => number_end(b, i, true),
    }
}

fn name_end(b: &[u8], i: usize) -> usize {
    (i..b.len()).find(|k| !name_part(b[*k])).unwrap_or(b.len())
}

/// Where a number at `i` ends for psql (`psqlscan.l`), which takes the
/// longest piece any of its rules gives there:
/// - `decinteger`: digits, with one `_` between two of them;
/// - with `fractions`: `numeric`, a point and maybe more digits (not
///   `1..`, which is the number and then `..`), and `real`, an exponent
///   (`1e5`, `1.5E-5`), and `realfail`, an exponent's sign with no digits
///   after it (`1e-`, `1.5E+`), which is one piece with the sign;
/// - each of those with a name right after it is one piece with that name
///   (`1x`, `1_0.E`, `1e5$a$`, `0x1F`), so a `$` or a quote after such a
///   piece starts nothing of its own.
///
/// `fractions` off: a parameter's digits (`$1`, `$1x`).
fn number_end(b: &[u8], i: usize, fractions: bool) -> usize {
    // Where a decinteger from `j` may end: after each of its digits.
    let ints = |j: usize| {
        let (mut out, mut k) = (Vec::new(), j);
        while b.get(k).is_some_and(u8::is_ascii_digit) {
            out.push(k + 1);
            k += 1;
            if b.get(k) == Some(&b'_') && b.get(k + 1).is_some_and(u8::is_ascii_digit) {
                k += 1;
            }
        }
        out
    };
    // (how much a rule takes, where the piece then ends)
    let mut rules: Vec<(usize, usize)> = Vec::new();
    // `.5`: the number begins at its point, and has no other.
    let point = b.get(i) == Some(&b'.');
    let mut bases = if point { ints(i + 1) } else { ints(i) };
    if fractions {
        let ints_end = bases.last().copied().unwrap_or(i);
        match (b.get(ints_end), b.get(ints_end + 1)) {
            _ if point => {}
            (Some(b'.'), Some(b'.')) => rules.push((ints_end + 2, ints_end)),
            (Some(b'.'), _) => {
                bases.push(ints_end + 1);
                bases.extend(ints(ints_end + 1));
            }
            _ => {}
        }
        for base in bases.clone() {
            if !matches!(b.get(base), Some(b'e' | b'E')) {
                continue;
            }
            let signed = matches!(b.get(base + 1), Some(b'+' | b'-'));
            let from = base + 1 + usize::from(signed);
            match ints(from) {
                reals if !reals.is_empty() => bases.extend(reals),
                _ if signed => rules.push((from, from)),
                _ => {}
            }
        }
    }
    for e in bases {
        rules.push((e, e));
        if b.get(e).copied().is_some_and(name_start) {
            let end = name_end(b, e);
            rules.push((end, end));
        }
    }
    rules.into_iter().max_by_key(|(took, _)| *took).map_or(i + 1, |(_, end)| end)
}

/// The letter that makes the string at `i` (a quote) a kind of its own:
/// `E'…'`, `B'…'`, `X'…'` or `U&'…'`, each a piece of its own (`word`:
/// the last name read whole, so `xE'…'` and `1.E'…'` are not). `E` for
/// an escape string, else the letter of one whose backslashes are
/// characters whatever the setting.
fn prefix(b: &[u8], i: usize, word: (usize, usize)) -> Option<u8> {
    let lone = |at: usize| at > 0 && word == (at - 1, at);
    match b.get(i.wrapping_sub(1)).copied() {
        Some(c @ (b'E' | b'e' | b'B' | b'b' | b'X' | b'x')) if lone(i) => Some(c.to_ascii_uppercase()),
        Some(b'&') if i >= 2 && matches!(b[i - 2], b'U' | b'u') && lone(i - 1) => Some(b'U'),
        _ => None,
    }
}

/// The end of the dollar quote that begins at `i`, if one does there:
/// `$` and a tag of letters, digits and `_` not starting with a digit.
fn dollar_quote(sql: &str, i: usize) -> Option<usize> {
    let b = sql.as_bytes();
    let j = (i + 1..b.len()).find(|k| !(name_start(b[*k]) || b[*k].is_ascii_digit()))?;
    if b[j] != b'$' || b.get(i + 1).is_some_and(u8::is_ascii_digit) {
        return None;
    }
    let tag = &sql[i..=j];
    Some(sql[j + 1..].find(tag).map_or(b.len(), |e| j + 1 + e + tag.len()))
}

/// Is `stmt` a `COPY … FROM STDIN`?
fn copies_in(stmt: &str) -> bool {
    let mut depth = 0i32;
    let mut words = Vec::new();
    for (k, w) in tokens(stmt) {
        match (k, w) {
            (Tok::Other, "(") => depth += 1,
            (Tok::Other, ")") => depth -= 1,
            // Outside parentheses: `COPY (SELECT … FROM stdin) TO …` reads a table.
            (Tok::Word, w) if depth == 0 => words.push(w.to_ascii_uppercase()),
            _ => {}
        }
    }
    words.first().is_some_and(|w| w == "COPY") && words.windows(2).any(|w| w[0] == "FROM" && w[1] == "STDIN")
}

/// A migration file (`label`, workspace-relative) with a psql
/// meta-command: the refusal, naming the file and line.
pub(crate) fn refuse_in_migration(label: &str, sql: &str) -> Result<(), String> {
    match meta_command_at(sql) {
        Some((line, cmd)) => Err(format!(
            "{label}:{line}: {cmd} is a psql meta-command; migrations run directly against Postgres, which has none (a COPY … FROM stdin block too: use INSERT)"
        )),
        None => Ok(()),
    }
}

/// `s` as a string literal, as PostgreSQL's `quote_literal` writes it: with
/// a backslash in it, `E'…'` with the backslash doubled, so it reads the
/// same whatever `standard_conforming_strings` says.
pub(crate) fn quote_literal(s: &str) -> String {
    if s.contains('\\') {
        format!("E'{}'", s.replace('\\', "\\\\").replace('\'', "''"))
    } else {
        format!("'{}'", s.replace('\'', "''"))
    }
}

/// Text for K2's superuser runs: no NUL (psql reads a line only up to
/// one, so it and the line finder would disagree) and no meta-command.
pub(crate) fn refuse_su_input(stdin: Option<&[u8]>) -> Result<(), String> {
    let Some(s) = stdin else { return Ok(()) };
    if s.contains(&0) {
        return Err("internal: SQL holds a NUL byte; refused".into());
    }
    match meta_command_at(&String::from_utf8_lossy(s)) {
        Some((line, cmd)) => Err(format!("internal: SQL line {line} holds the psql meta-command {cmd}; refused")),
        None => Ok(()),
    }
}

/// A migration (`up`: its text upper-cased, comments out) may not change
/// how strings read: K2 quotes values for standard strings.
pub(crate) fn refuse_string_settings(up: &str) -> Result<(), String> {
    match ["STANDARD_CONFORMING_STRINGS", "BACKSLASH_QUOTE", "CLIENT_ENCODING"].into_iter().find(|s| up.contains(s)) {
        Some(s) => Err(format!(
            "migrations can't set {}: {} reads every value with standard strings on",
            s.to_ascii_lowercase(),
            k2_core::brand::PRODUCT_NAME
        )),
        None => Ok(()),
    }
}

/// The database's and the roles' stored settings (`ALTER DATABASE/ROLE …
/// SET`), as one line, from inside the database.
/// What can leave App code to run at COMMIT after `SET CONSTRAINTS ALL
/// IMMEDIATE`, in this database (this session's temp tables counted, other
/// sessions' left out), as `table.name, …`, or NULL when there is none:
/// - a user-defined deferrable constraint trigger: App code it runs can
///   defer again (by name or ALL) and queue another event;
/// - a deferrable exclusion constraint: its recheck evaluates its index
///   expressions and predicate, which can be App functions that do the same.
/// Postgres's other deferrable constraints run built-in code only (a
/// foreign key's check, a unique recheck: no expressions, and operator
/// classes need a superuser), and referential actions other than NO ACTION
/// are never deferred. The App lane's wrapper and a migration's settings
/// check refuse when this is not NULL.
pub(crate) const DEFERRABLE_TRIGGERS_SQL: &str = "SELECT pg_catalog.string_agg(x.n, ', ' ORDER BY x.n) FROM ( \
     SELECT pg_catalog.quote_ident(c.relname::pg_catalog.text) OPERATOR(pg_catalog.||) '.' \
     OPERATOR(pg_catalog.||) pg_catalog.quote_ident(t.tgname::pg_catalog.text) AS n \
     FROM pg_catalog.pg_trigger t JOIN pg_catalog.pg_class c ON c.oid OPERATOR(pg_catalog.=) t.tgrelid \
     JOIN pg_catalog.pg_namespace s ON s.oid OPERATOR(pg_catalog.=) c.relnamespace \
     WHERE t.tgdeferrable AND NOT t.tgisinternal \
     AND (NOT pg_catalog.starts_with(s.nspname::pg_catalog.text, 'pg_temp') OR s.oid OPERATOR(pg_catalog.=) pg_catalog.pg_my_temp_schema()) \
     UNION ALL \
     SELECT pg_catalog.quote_ident(c.relname::pg_catalog.text) OPERATOR(pg_catalog.||) '.' \
     OPERATOR(pg_catalog.||) pg_catalog.quote_ident(k.conname::pg_catalog.text) \
     FROM pg_catalog.pg_constraint k JOIN pg_catalog.pg_class c ON c.oid OPERATOR(pg_catalog.=) k.conrelid \
     JOIN pg_catalog.pg_namespace s ON s.oid OPERATOR(pg_catalog.=) c.relnamespace \
     WHERE k.contype OPERATOR(pg_catalog.=) 'x' AND k.condeferrable \
     AND (NOT pg_catalog.starts_with(s.nspname::pg_catalog.text, 'pg_temp') OR s.oid OPERATOR(pg_catalog.=) pg_catalog.pg_my_temp_schema()) \
     ) x";

pub(crate) const SETTINGS_SQL: &str = "SELECT coalesce(pg_catalog.string_agg(s.setdatabase::pg_catalog.text OPERATOR(pg_catalog.||) '/' \
     OPERATOR(pg_catalog.||) s.setrole::pg_catalog.text OPERATOR(pg_catalog.||) '=' OPERATOR(pg_catalog.||) pg_catalog.array_to_string(s.setconfig, ','), ';' \
     ORDER BY s.setdatabase, s.setrole), '') FROM pg_catalog.pg_db_role_setting s \
     WHERE s.setdatabase OPERATOR(pg_catalog.=) ANY (ARRAY[0::pg_catalog.oid, (SELECT d.oid FROM pg_catalog.pg_database d \
     WHERE d.datname OPERATOR(pg_catalog.=) pg_catalog.current_database())])";

/// A migration's text, then a check in the same transaction: if a stored
/// setting changed (the text check before it reads text, not SQL: a name
/// split across `EXECUTE`, `U&"…"` or a literal gets past it), the whole
/// migration rolls back. `SET CONSTRAINTS ALL IMMEDIATE` first: a deferred
/// constraint trigger the migration queued fires there, before the check,
/// not at COMMIT after it. A cursor WITH HOLD (its query runs at COMMIT,
/// after the check) is refused there too, and so is a user-defined
/// deferrable constraint trigger or a deferrable exclusion constraint
/// ([`DEFERRABLE_TRIGGERS_SQL`]): App code it runs can defer again and
/// queue work for COMMIT, after the check.
pub(crate) fn with_settings_check(sql: &str, before: &str) -> String {
    format!(
        "{sql}\n;\nSET CONSTRAINTS ALL IMMEDIATE;\nDO $k2settings$ DECLARE d pg_catalog.text; BEGIN PERFORM pg_catalog.set_config('search_path', 'pg_catalog, pg_temp', true); \
         IF NOT ({SETTINGS_SQL}) OPERATOR(pg_catalog.=) {} THEN \
         RAISE EXCEPTION 'the migration changed a database or role setting (ALTER DATABASE or ALTER ROLE … SET); nothing was applied'; \
         END IF; \
         IF EXISTS (SELECT 1 FROM pg_catalog.pg_cursors WHERE is_holdable) THEN \
         RAISE EXCEPTION 'the migration left a cursor WITH HOLD open (its query would run after this check); nothing was applied'; \
         END IF; \
         d := ({DEFERRABLE_TRIGGERS_SQL}); \
         IF d IS NOT NULL THEN \
         RAISE EXCEPTION 'the database has a deferrable constraint trigger or exclusion constraint (%); migrations don''t run with one in this release; nothing was applied', d; \
         END IF; END $k2settings$;\n",
        quote_literal(before)
    )
}

/// A migration's error, with K2's word on the one that comes from running
/// each file as one transaction.
pub(crate) fn migration_hint(e: super::OpsError) -> super::OpsError {
    match e {
        super::OpsError::Engine(m) if m.contains("cannot run inside a transaction block") => super::OpsError::Engine(format!(
            "{m}\nHINT:  each migration file runs as one transaction; CREATE INDEX CONCURRENTLY and the like can't run there: use CREATE INDEX"
        )),
        other => other,
    }
}

/// The built-ins that run SQL given as text, refused by name in the
/// App-session lane, and the SQL that takes them from PUBLIC in every
/// database K2 manages.
pub(crate) use k2_root_proto::k2_db::{revoke_string_runners_sql, STRING_RUNNERS};

/// What a piece of SQL text is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tok {
    /// A keyword, a name without quotes, a number.
    Word,
    /// `"…"`.
    Name,
    /// `'…'`, `E'…'` (the `E` is in it) or `$tag$…$tag$`.
    Text,
    Comment,
    Space,
    /// One character.
    Other,
}

/// What ends a `--` comment, for psql and Postgres alike.
fn ends_line(c: u8) -> bool {
    matches!(c, b'\n' | b'\r')
}

/// `sql` in pieces, all of it, in order. Reads as [`scan`] does, with
/// standard strings on, as a dump sets them.
pub(crate) fn tokens(sql: &str) -> Vec<(Tok, &str)> {
    let b = sql.as_bytes();
    let until = |from: usize, q: u8, escapes: bool, doubles: bool| {
        let mut i = from;
        while i < b.len() {
            match b[i] {
                b'\\' if escapes => i += 2,
                c if doubles && c == q && b.get(i + 1) == Some(&q) => i += 2,
                c if c == q => return i + 1,
                _ => i += 1,
            }
        }
        b.len()
    };
    // A string goes on in the next quotes after a line end, as Postgres
    // reads it ([`continues`]).
    let text = |from: usize, escapes: bool, doubles: bool| {
        let mut end = until(from, b'\'', escapes, doubles);
        while let Some(q) = (b.get(end - 1) == Some(&b'\'')).then(|| continues(b, end, b"\r\n")).flatten() {
            end = until(q + 1, b'\'', escapes, doubles);
        }
        end
    };
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let (kind, end) = match b[i] {
            c if c.is_ascii_whitespace() => (Tok::Space, (i..b.len()).find(|j| !b[*j].is_ascii_whitespace()).unwrap_or(b.len())),
            // A doubled quote ends a bit or hex string (`B` or `X` before it).
            b'\'' => (Tok::Text, text(i + 1, false, !matches!(out.last(), Some((Tok::Word, "B" | "b" | "X" | "x"))))),
            b'E' | b'e' if b.get(i + 1) == Some(&b'\'') => (Tok::Text, text(i + 2, true, true)),
            b'"' => (Tok::Name, until(i + 1, b'"', false, true)),
            b'-' if b.get(i + 1) == Some(&b'-') => (Tok::Comment, (i..b.len()).find(|j| ends_line(b[*j])).unwrap_or(b.len())),
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let (mut depth, mut j) = (1, i + 2);
                while j < b.len() && depth > 0 {
                    match (b[j], b.get(j + 1)) {
                        (b'/', Some(b'*')) => (depth, j) = (depth + 1, j + 2),
                        (b'*', Some(b'/')) => (depth, j) = (depth - 1, j + 2),
                        _ => j += 1,
                    }
                }
                (Tok::Comment, j)
            }
            b'$' => match dollar_quote(sql, i) {
                Some(end) => (Tok::Text, end),
                None if b.get(i + 1).is_some_and(u8::is_ascii_digit) => (Tok::Word, word_end(b, i)),
                None => (Tok::Other, i + 1),
            },
            c if c.is_ascii_digit() || name_start(c) => (Tok::Word, word_end(b, i)),
            b'.' if b.get(i + 1).is_some_and(u8::is_ascii_digit) => (Tok::Word, word_end(b, i)),
            b'.' if b.get(i + 1) == Some(&b'.') => (Tok::Other, i + 2),
            _ => (Tok::Other, i + 1),
        };
        let end = end.min(b.len());
        out.push((kind, &sql[i..end]));
        i = end;
    }
    out
}

/// Comments out of `sql` (`--` to the line's end, nested `/* */`), never
/// inside a literal, a quoted name or a dollar quote: what the migration
/// text checks read. Standard strings (as every K2 session reads them).
pub(crate) fn strip_comments(sql: &str) -> String {
    let b = sql.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let (mut i, mut word) = (0, (0, 0));
    while i < b.len() {
        match b[i] {
            b'-' if b.get(i + 1) == Some(&b'-') => {
                while i < b.len() && !ends_line(b[i]) {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let mut depth = 1;
                i += 2;
                while i < b.len() && depth > 0 {
                    if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                        depth += 1;
                        i += 2;
                    } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                out.push(b' ');
            }
            b'\'' | b'"' => {
                let q = b[i];
                let kind = if q == b'\'' { prefix(b, i, word) } else { None };
                let e_string = kind == Some(b'E');
                let doubles = !matches!(kind, Some(b'B' | b'X'));
                let start = i;
                i += 1;
                while i < b.len() {
                    if e_string && b[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if b[i] == q {
                        if doubles && b.get(i + 1) == Some(&q) {
                            i += 2;
                            continue;
                        }
                        // Postgres goes on in the next quotes after a line end.
                        if let Some(k) = (q == b'\'').then(|| continues(b, i + 1, b"\r\n")).flatten() {
                            i = k + 1;
                            continue;
                        }
                        break;
                    }
                    i += 1;
                }
                i = (i + 1).min(b.len());
                out.extend_from_slice(&b[start..i]);
            }
            c if c == b'$' || c == b'.' || c.is_ascii_digit() || name_start(c) => {
                let end = match dollar_quote(sql, i).filter(|_| c == b'$') {
                    Some(end) => end,
                    None => {
                        word = (i, word_end(b, i));
                        word.1
                    }
                };
                out.extend_from_slice(&b[i..end]);
                i = end;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A migration's top-level transaction control, read with Postgres's own
/// grammar (pg_query, as the guest doors read): each file is one
/// transaction (with the settings check at its end), so an outer
/// `BEGIN; … COMMIT;` is taken off and any other top-level `COMMIT`,
/// `ROLLBACK`, `END`, `ABORT`, `BEGIN`, `START TRANSACTION` or `PREPARE
/// TRANSACTION` is refused, naming it. `SAVEPOINT`, `RELEASE` and
/// `ROLLBACK TO` are SQL; `BEGIN ATOMIC` bodies are their function's. A
/// top-level `DECLARE … WITH HOLD` is refused too: its query runs at
/// COMMIT, after the settings check. A file the grammar can't read is
/// refused with the parser's message (Postgres would refuse it too).
pub(crate) fn migration_body(sql: &str) -> Result<String, String> {
    use pg_query::protobuf::TransactionStmtKind as K;
    use pg_query::NodeEnum;
    const CURSOR_OPT_HOLD: i32 = 0x0020;
    let parsed = pg_query::parse(sql).map_err(|e| format!("the file doesn't parse as SQL: {e}"))?;
    let stmts = &parsed.protobuf.stmts;
    let node = |i: usize| stmts[i].stmt.as_ref().and_then(|n| n.node.as_ref());
    let kind = |i: usize| match node(i) {
        Some(NodeEnum::TransactionStmt(t)) => Some(t.kind()),
        _ => None,
    };
    let n = stmts.len();
    let wrapped = n >= 2 && matches!(kind(0), Some(K::TransStmtBegin | K::TransStmtStart)) && kind(n - 1) == Some(K::TransStmtCommit);
    let inner = if wrapped { 1..n - 1 } else { 0..n };
    for i in inner.clone() {
        if let Some(NodeEnum::DeclareCursorStmt(d)) = node(i) {
            if d.options & CURSOR_OPT_HOLD != 0 {
                return Err("DECLARE … WITH HOLD: a held cursor's query runs after the migration's checks; take it out".into());
            }
        }
        let word = match kind(i) {
            None | Some(K::TransStmtSavepoint | K::TransStmtRelease | K::TransStmtRollbackTo) => continue,
            Some(K::TransStmtBegin | K::TransStmtStart) => "BEGIN",
            Some(K::TransStmtCommit) => "COMMIT",
            Some(K::TransStmtRollback) => "ROLLBACK",
            Some(K::TransStmtPrepare) => "PREPARE TRANSACTION",
            Some(K::TransStmtCommitPrepared) => "COMMIT PREPARED",
            Some(K::TransStmtRollbackPrepared) => "ROLLBACK PREPARED",
            Some(K::Undefined) => "a transaction statement",
        };
        return Err(format!("{word}: each migration file runs as one transaction; take it out (an outer BEGIN; … COMMIT; is fine)"));
    }
    if !wrapped {
        return Ok(sql.to_string());
    }
    // Each statement after the first starts just past the `;` before it.
    let at = |i: usize| usize::try_from(stmts[i].stmt_location).ok();
    match (at(1), at(n - 1)) {
        (Some(a), Some(z)) if a <= z => sql.get(a..z).map(str::to_string).ok_or_else(|| "the file's statements don't line up".to_string()),
        _ => Err("the file's statements don't line up".to_string()),
    }
}

/// The rows `sql` printed, as `psql -q -tA -F '\t'` printed them: one line
/// per row, tab between columns, a NULL as nothing.
/// [`ME_SQL`]'s answer.
fn backend_of(msgs: &[tokio_postgres::SimpleQueryMessage]) -> Result<Backend, String> {
    let row = msgs.iter().find_map(|m| match m {
        tokio_postgres::SimpleQueryMessage::Row(r) => Some(r),
        _ => None,
    });
    let of = |i: usize| row.and_then(|r| r.get(i));
    match (of(0).and_then(|p| p.parse().ok()), of(1).and_then(|t| t.parse().ok())) {
        (Some(pid), Some(started)) => Ok(Backend { pid, started }),
        _ => Err("database connection: it doesn't say which server process it has".into()),
    }
}

fn rows_text(msgs: &[tokio_postgres::SimpleQueryMessage]) -> Vec<u8> {
    let mut out = Vec::new();
    for m in msgs {
        if let tokio_postgres::SimpleQueryMessage::Row(r) = m {
            push_row(&mut out, r);
        }
    }
    out
}

/// One row as psql prints it unaligned: the values, a tab between them.
fn push_row(out: &mut Vec<u8>, r: &tokio_postgres::SimpleQueryRow) {
    for i in 0..r.len() {
        if i > 0 {
            out.push(b'\t');
        }
        out.extend_from_slice(r.get(i).unwrap_or("").as_bytes());
    }
    out.push(b'\n');
}

/// Postgres's own error as psql printed it (`ERROR:  …`, then its detail
/// and hint), so the callers that read those words keep working.
/// Tables another session holds a lock on that no write gets past.
const LOCKED_SQL: &str = "SELECT DISTINCT c.relname::pg_catalog.text FROM pg_catalog.pg_locks l \
       JOIN pg_catalog.pg_class c ON c.oid = l.relation \
       JOIN pg_catalog.pg_database d ON d.oid = l.database \
      WHERE l.granted AND l.pid <> pg_catalog.pg_backend_pid() AND d.datname = pg_catalog.current_database() \
        AND c.relkind IN ('r', 'p', 'm') AND c.oid >= 16384 \
        AND l.mode IN ('ShareLock', 'ShareRowExclusiveLock', 'ExclusiveLock', 'AccessExclusiveLock') ORDER BY 1 LIMIT 50";

/// What happened and what to do, when the server stopped a run at one of
/// its limits (Postgres says only "canceling statement due to …"); empty
/// for every other error. `took`: since the connection was there.
async fn limit_hint(client: &tokio_postgres::Client, e: &tokio_postgres::Error, sql: &str, l: Limits, took: Duration) -> String {
    let Some(d) = e.as_db_error() else { return String::new() };
    // A shorter limit the SQL set itself has another length.
    let length = |limit: Duration| if took >= limit { format!(" {}", span(limit)) } else { String::new() };
    if d.message().ends_with("due to lock timeout") {
        // A row's lock: Postgres names the table itself.
        let named = d.where_().and_then(|w| w.split_once("in relation \"")).and_then(|(_, r)| r.split_once('"')).map(|(t, _)| t.to_string());
        let on: Vec<String> = match named {
            Some(t) => vec![t],
            None => {
                let ask = tokio::time::timeout(Duration::from_secs(2), client.simple_query(LOCKED_SQL)).await;
                let rows = ask.ok().and_then(Result::ok).map(|m| rows_text(&m)).unwrap_or_default();
                String::from_utf8_lossy(&rows).lines().filter(|t| names(sql, t)).take(5).map(str::to_string).collect()
            }
        };
        let on = if on.is_empty() { String::new() } else { format!(" on {}", on.join(", ")) };
        return format!("\nHINT:  waited{} for a lock{on} that another session holds; nothing of it was applied; run it again when the App is quiet", length(l.lock));
    }
    if d.message().ends_with("due to statement timeout") {
        let of = Some(length(l.statement)).filter(|s| !s.is_empty()).map(|s| format!(" of{s}")).unwrap_or_default();
        return format!("\nHINT:  one statement reached its time limit{of} and was stopped; nothing of it was applied; do it in smaller steps, or run it again when the App is quiet");
    }
    String::new()
}

/// Whether `sql` has the name `table` in it, as a word of its own.
fn names(sql: &str, table: &str) -> bool {
    let (sql, table) = (sql.to_lowercase(), table.to_lowercase());
    let part = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    !table.is_empty()
        && sql.match_indices(&table).any(|(i, _)| !sql[..i].chars().next_back().is_some_and(part) && !sql[i + table.len()..].chars().next().is_some_and(part))
}

/// A limit in words: `5 minutes`, `1 hour`, `90 s`.
fn span(d: Duration) -> String {
    let s = d.as_secs();
    let many = |n: u64, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    match s {
        _ if s >= 3600 && s.is_multiple_of(3600) => many(s / 3600, "hour"),
        _ if s >= 60 && s.is_multiple_of(60) => many(s / 60, "minute"),
        _ => format!("{s} s"),
    }
}

/// An error for [`super::super::query::map_guest_engine`]: the words a
/// failed psql run starts with, the `ERROR:` line with its SQLSTATE, and
/// the names Postgres attaches, each on a line of its own. Never DETAIL,
/// HINT, QUERY or CONTEXT: they can hold row values.
fn psql_report(e: &tokio_postgres::Error) -> String {
    let Some(d) = e.as_db_error() else { return format!("psql: exit Some(2): database connection: {e}") };
    let mut m = format!("psql: exit Some(1): {}:  {}: {}", d.severity(), d.code().code(), d.message());
    let names = [("SCHEMA NAME", d.schema()), ("TABLE NAME", d.table()), ("COLUMN NAME", d.column()), ("DATATYPE NAME", d.datatype()), ("CONSTRAINT NAME", d.constraint())];
    for (name, v) in names {
        if let Some(v) = v {
            m.push_str(&format!("\n{name}:  {}", v.replace(['\n', '\r'], " ")));
        }
    }
    m
}

fn error_text(e: &tokio_postgres::Error) -> String {
    match e.as_db_error() {
        Some(d) => {
            let mut m = format!("ERROR:  {}", d.message());
            if let Some(x) = d.detail() {
                m.push_str(&format!("\nDETAIL:  {x}"));
            }
            if let Some(x) = d.hint() {
                m.push_str(&format!("\nHINT:  {x}"));
            }
            m
        }
        None => format!("database connection: {e}"),
    }
}

/// Run `sql` as `c.user` on loopback (scram, as psql did), `SET ROLE`
/// first when asked, within `c.limits`. On a thread of its own with its own runtime, so it
/// works from async and blocking callers alike.
pub(crate) fn run(c: &RoleSql<'_>, sql: &str) -> Result<Vec<u8>, String> {
    std::thread::scope(|s| {
        s.spawn(|| -> Result<Vec<u8>, String> {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| format!("database runtime: {e}"))?;
            rt.block_on(async {
                let mut cfg = tokio_postgres::Config::new();
                cfg.host("127.0.0.1")
                    .port(c.port)
                    .user(c.user)
                    .password(c.password)
                    .dbname(c.db)
                    .application_name(if c.guest.is_some() { "psql" } else { k2_core::brand::CLI_NAME })
                    // A database's own setting can't change how K2's quoted
                    // values read.
                    .options(if c.guest.is_some() { session_options() } else { c.limits.options() })
                    .connect_timeout(Duration::from_secs(10));
                let until = tokio::time::Instant::now() + c.limits.total;
                let stopped = || format!("stopped after {} with no answer from the database", span(c.limits.total));
                let (client, conn) = tokio::time::timeout_at(until, reply_limit::connect(&cfg, if c.guest.is_some() { GUEST_MESSAGE_MOST } else { reply_limit::OWN_MOST }))
                    .await
                    .map_err(|_| stopped())?
                    .map_err(|e| if c.guest.is_some() { psql_report(&e) } else { error_text(&e) })?;
                let cancel = client.cancel_token();
                let driver = tokio::spawn(conn);
                // Before anything of the App's runs on this connection.
                let me = match tokio::time::timeout_at(until, client.simple_query(ME_SQL)).await {
                    Ok(r) => backend_of(&r.map_err(|e| if c.guest.is_some() { psql_report(&e) } else { error_text(&e) })?)?,
                    Err(_) => {
                        driver.abort();
                        return Err(stopped());
                    }
                };
                let began = tokio::time::Instant::now();
                let run = async {
                    if let Some(role) = c.set_role {
                        client.batch_execute(&format!("SET ROLE {}", super::pg_quote_ident(role))).await?;
                    }
                    let Some(guest) = c.guest else { return client.simple_query(sql).await.map(|m| Some(rows_text(&m))) };
                    // Row by row: an answer over the most is never held whole.
                    let mut out = Vec::new();
                    for q in guest.queries() {
                        let mut rows = std::pin::pin!(client.simple_query_raw(q).await?);
                        while let Some(m) = rows.next().await {
                            if let tokio_postgres::SimpleQueryMessage::Row(r) = m? {
                                push_row(&mut out, &r);
                                if out.len() > GUEST_ANSWER_MOST {
                                    return Ok(None);
                                }
                            }
                        }
                    }
                    Ok(Some(out))
                };
                let Ok(ran) = tokio::time::timeout_at(until, run).await else {
                    let _ = tokio::time::timeout(Duration::from_secs(2), reply_limit::cancel(&cancel, &cfg)).await;
                    driver.abort();
                    *c.left.lock().unwrap_or_else(|e| e.into_inner()) = Some(me);
                    return Err(stopped());
                };
                let over = match &ran {
                    Ok(None) => Some(GUEST_ANSWER_CUT.to_string()),
                    Err(e) if reply_limit::is_over(e) => Some(if c.guest.is_some() { GUEST_ANSWER_CUT.to_string() } else { error_text(e) }),
                    _ => None,
                };
                if let Some(said) = over {
                    // Not one more row: the server process is ended, as at
                    // the outer limit.
                    driver.abort();
                    *c.left.lock().unwrap_or_else(|e| e.into_inner()) = Some(me);
                    return Err(said);
                }
                let ran = match ran {
                    Ok(out) => Ok(out.unwrap_or_default()),
                    Err(e) if c.guest.is_some() => Err(psql_report(&e)),
                    Err(e) => Err(error_text(&e) + &limit_hint(&client, &e, sql, c.limits, began.elapsed()).await),
                };
                drop(client);
                let _ = tokio::time::timeout(Duration::from_secs(2), driver).await;
                ran
            })
        })
        .join()
        .unwrap_or_else(|_| Err("the database call's thread stopped".into()))
    })
}

#[cfg(test)]
#[path = "one_query_real_pg.rs"]
mod real_pg;
#[cfg(test)]
#[path = "one_query_limits_real_pg.rs"]
mod limits_real_pg;
#[cfg(test)]
#[path = "one_query_guest_real_pg.rs"]
mod guest_real_pg;

#[cfg(test)]
mod tests {
    use super::meta_command_at as at;

    #[test]
    fn the_pieces_are_the_whole_text_and_read_as_psql_reads_it() {
        use super::{tokens, Tok};
        for sql in [
            "GRANT a TO \"b\"\"c\"; -- x 'y\nSELECT 'it''s \\', E'a\\'b', $q$ ' -- $$ $q$, $1, $$é$$ /* a /* b */ ' */ FROM t\\d",
            "SELECT 'open", "SELECT E'open\\", "/* open", "\"open", "$t$ open", "name$x$ E", "", "é 'ü'",
        ] {
            let t = tokens(sql);
            assert_eq!(t.iter().map(|(_, s)| *s).collect::<String>(), sql);
            let backslash = t.iter().any(|(k, s)| *k == Tok::Other && *s == "\\");
            assert_eq!(backslash, at(sql).is_some(), "{sql}: {t:?}");
        }
        let kinds: Vec<_> = tokens("a 'b' \"c\" E'd\\'' $$e$$ $1").into_iter().filter(|(k, _)| *k != Tok::Space).collect();
        assert_eq!(kinds, [(Tok::Word, "a"), (Tok::Text, "'b'"), (Tok::Name, "\"c\""), (Tok::Text, "E'd\\''"), (Tok::Text, "$$e$$"), (Tok::Word, "$1")]);
    }

    /// The App-session lane still uses psql (`-c` only, parsed SQL): it
    /// reads no psqlrc (`-X`) and a meta-command never reaches it.
    #[test]
    fn the_session_lane_reads_no_psqlrc_and_refuses_a_meta_command() {
        use super::super::{guest_psql_args, run_guest_psql, GuestConn};
        let g = GuestConn {
            db: "ws_x".into(),
            cluster: crate::cluster::Cluster::layout(17, 5432, "test"),
            mig_user: "ws_x_migrator".into(),
            mig_pw: "pw".into(),
            login: "ws_x_app".into(),
            actor: crate::actor::GuestActor {
                principal: "00000000-0000-4000-8000-000000000001".into(),
                kind: crate::actor::ACTOR_KIND_GUEST,
                actor: "guest:1".into(),
                pass: "p1".into(),
                workspace: None,
                on_behalf_of: None,
            },
            internal: vec![],
            claims: None,
        };
        for rows_only in [true, false] {
            assert!(guest_psql_args(&g, rows_only).iter().any(|a| a == "-X"), "rows_only={rows_only}");
        }
        let ops = crate::sysops::FakeSystemOps::default();
        let mut args = guest_psql_args(&g, true);
        args.extend(["-c".to_string(), "SELECT 1 \\! id".to_string()]);
        let e = run_guest_psql(&ops, &g, &args).expect_err("refused");
        assert!(format!("{e:?}").contains("\\!"), "{e:?}");
        assert!(ops.recorded().iter().all(|l| !l.starts_with("cmd ")), "no psql ran: {:?}", ops.recorded());
    }

    #[test]
    fn a_backslash_outside_literals_names_its_line_and_command() {
        assert_eq!(at("SELECT 1;\n\\! id\n"), Some((2, "\\!".into())));
        assert_eq!(at("CREATE TABLE t (x int);\n\\o /tmp/out\nSELECT 1;"), Some((2, "\\o".into())));
        // Mid-line is a meta-command too, for psql.
        assert_eq!(at("SELECT 1; \\gexec"), Some((1, "\\gexec".into())));
        assert_eq!(at("SELECT 1 \\g"), Some((1, "\\g".into())));
        // COPY … FROM stdin's data block ends with one.
        assert_eq!(at("COPY t FROM stdin;\n1\tx\n\\.\n"), Some((3, "\\.".into())));
        // After a literal on an earlier line, the line count holds.
        assert_eq!(at("SELECT 'a\nb';\n\\c other"), Some((3, "\\c".into())));
    }

    /// What psql's lexer does, case by case, including the texts a lexer
    /// that reads one of these wrongly would pass while psql runs a
    /// meta-command.
    #[test]
    fn the_line_finder_reads_as_psql_does() {
        // E'…': a backslash starts a sequence, so `\'` doesn't end it. A
        // lexer that read E'…' as a standard string would see the `\!`
        // inside it.
        assert_eq!(at("SELECT E'\\'' \\! id'"), Some((1, "\\!".into())));
        assert_eq!(at("SELECT E'a\\'b', 1;"), None);
        // standard_conforming_strings off: psql reads '…' like E'…', and
        // the same text is a literal with it on. K2 sets it on before
        // sending, so the on reading is the one that applies; each
        // reading matches psql's under its own setting.
        let hidden = "SELECT '\\'' \\! id'";
        assert_eq!(super::scan(hidden, true), None);
        assert_eq!(super::scan(hidden, false), Some((1, "\\!".into())));
        assert_eq!(super::scan("SELECT 'C:\\temp\\', 'x';", false), None, "off: \\' stays in the literal");
        // Tagged dollar quotes close only on the same tag; `$1` is a
        // parameter and `a$b$` a name, neither opens one.
        assert_eq!(at("SELECT $a$ x $b$ \\! y $a$;"), None);
        assert_eq!(at("SELECT $a$ x $a$ \\! y $a$"), Some((1, "\\!".into())));
        assert_eq!(at("SELECT $1 \\! x $1"), Some((1, "\\!".into())));
        assert_eq!(at("SELECT a$b$ \\! x $b$"), Some((1, "\\!".into())));
        // A line comment ends at a line feed or a carriage return.
        for end in ["\n", "\r", "\r\n"] {
            let sql = format!("SELECT 1 -- a \\! 'b{end}+ 2 \\g");
            assert_eq!(at(&sql).map(|(_, c)| c), Some("\\g".into()), "{end:?}");
            assert_eq!(super::strip_comments(&sql), format!("SELECT 1 {end}+ 2 \\g"));
            let t = super::tokens(&sql);
            assert_eq!(t.iter().filter(|(k, _)| *k == super::Tok::Comment).map(|(_, s)| *s).collect::<Vec<_>>(), ["-- a \\! 'b"]);
            assert_eq!(t.iter().map(|(_, s)| *s).collect::<String>(), sql);
        }
        // A string goes on in the next quotes, read the same way, when a
        // line end is between them: for psql only a carriage return, as
        // it reads a line at a time.
        assert_eq!(at("SELECT E'a'\r'\\'' \\! x\n';"), Some((1, "\\!".into())));
        assert_eq!(at("SELECT E'a' -- c\r '\\'' \\! x\n';"), Some((1, "\\!".into())));
        assert_eq!(at("SELECT E'a'\n'\\'' \\! x\n';"), None);
        assert_eq!(at("SELECT E'a' '\\'' \\! x\n';"), None);
        let joined = super::tokens("SELECT E'a'\r'\\'' x");
        assert!(joined.contains(&(super::Tok::Text, "E'a'\r'\\''")), "{joined:?}");
        assert_eq!(super::strip_comments("SELECT E'a' -- c\n'\\'--' -- x"), "SELECT E'a' -- c\n'\\'--' ");
        // After a number or a parameter, `$` opens a dollar quote; after a
        // name, or letters that go on from a number, it doesn't.
        for open in ["1", "12", "1.5", "$1", "1E-5"] {
            assert_eq!(at(&format!("SELECT {open}$a$ ' $a$ \\! x\n';")), Some((1, "\\!".into())), "{open}");
            assert_eq!(super::strip_comments(&format!("SELECT {open}$a$ -- $a$")), format!("SELECT {open}$a$ -- $a$"), "{open}");
        }
        for name in ["x1", "1e", "1x", "$1x", "1e5", "0x1F", "1_000"] {
            assert_eq!(at(&format!("SELECT {name}$a$ ' $a$ \\! x\n';")), None, "{name}");
        }
        // A number, a point and a letter are one piece for psql (`1.E`): the
        // quote after it starts a plain string.
        for n in ["1.E", "1.e", "12.5E", "1.5e", "1_0.E", "1_0.e", "1_0.5E"] {
            assert_eq!(at(&format!("SELECT {n}'\\' \\! x\n';")), Some((1, "\\!".into())), "{n}");
        }
        assert_eq!(super::strip_comments("SELECT 1.E'\\' -- x"), "SELECT 1.E'\\' ");
        // A `_` stays in a number only between two digits: `1_.E` is `1_`, a
        // point and an `E` of its own.
        assert_eq!(at("SELECT 1_.E'\\' \\! x\n';"), None);
        assert_eq!(at("SELECT 1..2 \\! x"), Some((1, "\\!".into())));
        // B'…', X'…' and U&'…' read a backslash as a character, whatever the
        // setting; E'…' as a sequence.
        for p in ["B", "b", "X", "x", "U&", "u&"] {
            assert_eq!(super::scan(&format!("SELECT {p}'0\\' \\! x\n';"), false), Some((1, "\\!".into())), "{p}");
        }
        assert_eq!(super::scan("SELECT E'0\\' \\! x\n';", false), None);
        // In B'…' and X'…' a doubled quote ends the string and opens a plain
        // one; in '…', N'…', E'…' and U&'…' it is a quote inside.
        for p in ["B", "b", "X", "x"] {
            assert_eq!(super::scan(&format!("SELECT {p}'1''\\' \\! x\n';"), false), None, "{p}, off: the plain string reads \\'");
            assert_eq!(super::scan(&format!("SELECT {p}'1''' \\! x\n';"), true), Some((1, "\\!".into())), "{p}, on");
        }
        for p in ["", "N", "U&"] {
            assert_eq!(super::scan(&format!("SELECT {p}'1'' \\! x\n';"), true), None, "{p:?}");
        }
        let t = super::tokens("SELECT B'1''2'");
        assert!(t.contains(&(super::Tok::Text, "'1'")) && t.contains(&(super::Tok::Text, "'2'")), "{t:?}");
        // An exponent's sign with no digits after it stays in the number
        // (`1e-`, psql's realfail): a `-` after it is no comment.
        for n in ["1e-", "99e-", "1E+", "1.e-", "1.5e-", "1_0e-"] {
            assert_eq!(at(&format!("SELECT {n}-\\! x")), Some((1, "\\!".into())), "{n}");
        }
        assert_eq!(at("SELECT .5e--\\! x"), Some((1, "\\!".into())));
        assert_eq!(at("SELECT 1e5--\\! x"), None, "a whole exponent, then a comment");
        assert_eq!(at("SELECT $1e--\\! x"), None, "a parameter takes the name e, then a comment");
        // A number may begin at its point (`.9`); then it has no other point,
        // and `..` is a piece of its own.
        assert_eq!(super::scan("SELECT .9.U&'\\' \\! x\n';", false), Some((1, "\\!".into())), ".9 then . then U&'…'");
        assert_eq!(at("SELECT ..5.E'\\' \\! x\n';"), Some((1, "\\!".into())), ".. then 5.E");
        assert_eq!(at("SELECT .5E'\\' \\! x\n';"), Some((1, "\\!".into())));
        // A backslash before a line end in E'…' still counts the line.
        assert_eq!(at("SELECT E'a\\\nb';\n\\! x"), Some((3, "\\!".into())));
        // What follows COPY … FROM STDIN is its data, up to a line `\.`.
        assert_eq!(at("COPY t FROM STDIN;\n'\n\\.\n"), Some((3, "\\.".into())));
        assert_eq!(at("copy t (x) from /* c */ stdin with (format text);\nx\n"), Some((2, "\\.".into())));
        assert_eq!(at("COPY t FROM STDIN"), Some((1, "\\.".into())));
        assert_eq!(at("SELECT 'COPY t FROM STDIN;'; COPY t TO STDOUT;"), None);
        assert_eq!(at("COPY (SELECT * FROM stdin) TO STDOUT;\n'\n\\! x\n';"), None, "a table named stdin, read");
        assert_eq!(at("COPY t FROM \"stdin\";\nx\n"), None, "a quoted name is no STDIN");
        // Nested comments end at their own depth, not the last `*/`.
        assert_eq!(at("/* a /* b */ \\! c */ SELECT 1;"), None);
        assert_eq!(at("/* a /* b */ */ \\! c"), Some((1, "\\!".into())));
        assert_eq!(at("/* x */ \\! y /* z */"), Some((1, "\\!".into())));
        // `$` continues a name: `a$e'…'` is a name then a standard string,
        // and `x$$` a name, not the start of a dollar quote.
        assert_eq!(at("SELECT a$e'x\\' \\! y"), Some((1, "\\!".into())));
        assert_eq!(at("SELECT x$$ \\! y $$"), Some((1, "\\!".into())));
        // A quoted name ends at `"` (doubled to stay in it).
        assert_eq!(at("SELECT \"a\"\"b\" \\! c"), Some((1, "\\!".into())));
    }

    #[test]
    fn quoting_reads_the_same_whatever_the_string_setting() {
        use super::quote_literal as q;
        assert_eq!(q("plain"), "'plain'");
        assert_eq!(q("it's"), "'it''s'");
        assert_eq!(q("a\\b"), "E'a\\\\b'");
        assert_eq!(q("x\\'); DROP TABLE t; --"), "E'x\\\\''); DROP TABLE t; --'");
        // Both readings of the quoted text keep it one literal.
        for v in ["x\\'); \\! id", "C:\\temp\\", "a''\\''b"] {
            let sql = format!("SELECT {};", q(v));
            assert_eq!(super::scan(&sql, true), None, "{sql}");
            assert_eq!(super::scan(&sql, false), None, "{sql}");
        }
    }

    #[test]
    fn comments_go_but_never_inside_a_literal() {
        use super::strip_comments as s;
        assert_eq!(s("SELECT 1; -- note\nSELECT 2;"), "SELECT 1; \nSELECT 2;");
        assert_eq!(s("SELECT '--x'; ALTER DATABASE d SET standard_conforming_strings = off;"), "SELECT '--x'; ALTER DATABASE d SET standard_conforming_strings = off;");
        assert_eq!(s("SELECT $$ -- in $$; /* a /* b */ c */ SELECT \"--\";"), "SELECT $$ -- in $$;   SELECT \"--\";");
        assert_eq!(s("SELECT E'\\'--'; -- gone"), "SELECT E'\\'--'; ");
    }

    #[test]
    fn a_migration_is_one_transaction() {
        use super::migration_body as m;
        assert_eq!(m("CREATE TABLE t (x int);").unwrap(), "CREATE TABLE t (x int);");
        assert_eq!(m("BEGIN;\nCREATE TABLE t (x int);\nCOMMIT;\n").unwrap().trim(), "CREATE TABLE t (x int);");
        for bad in ["CREATE TABLE t (x int);\nCOMMIT;\nCREATE TABLE u (x int);", "SELECT 1; ROLLBACK; SELECT 2;", "END; SELECT 1;", "SELECT 1; START TRANSACTION; SELECT 2;"] {
            assert!(m(bad).is_err(), "{bad}");
        }
        assert!(m("SAVEPOINT a; SELECT 1; ROLLBACK TO a;").is_ok());
        assert!(m("CREATE FUNCTION f() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1; END; SELECT 2;").is_ok());
        assert!(m("SELECT 'COMMIT; ROLLBACK;';").is_ok());
        assert!(m("DO $$ BEGIN COMMIT; END $$;").is_ok(), "a COMMIT inside a body is the body's");
        // 'BEGIN ATOMIC' in a literal, or as a column and its alias, is no body.
        for bad in [
            "SELECT 'BEGIN ATOMIC';\nCREATE TABLE a (x int);\nCOMMIT;\nCREATE TABLE b (x int);",
            "SELECT begin atomic FROM (SELECT 1 AS begin) s;\nCOMMIT;\nSELECT 1 END;",
            "DECLARE c CURSOR WITH HOLD FOR SELECT 1;",
            "BEGIN;\nDECLARE c CURSOR WITH HOLD FOR SELECT 1;\nCOMMIT;",
            "SELECT 1; PREPARE TRANSACTION 'x';",
        ] {
            assert!(m(bad).is_err(), "{bad}");
        }
        assert!(m("BEGIN; DECLARE c CURSOR FOR SELECT 1; CLOSE c; COMMIT;").is_ok());
        assert!(m("SELECT * FROM").unwrap_err().contains("doesn't parse"));
    }

    #[test]
    fn superuser_input_refuses_nul_and_meta_commands() {
        assert!(super::refuse_su_input(Some(b"SELECT 1;")).is_ok());
        assert!(super::refuse_su_input(Some(b"SELECT 'a\0b';")).unwrap_err().contains("NUL"));
        assert!(super::refuse_su_input(Some(b"SELECT 1;\n\\! id")).unwrap_err().contains("line 2"));
        assert!(super::refuse_string_settings("ALTER DATABASE X SET STANDARD_CONFORMING_STRINGS = OFF;").is_err());
        assert!(super::refuse_string_settings("ALTER ROLE X SET BACKSLASH_QUOTE = ON;").is_err());
        assert!(super::refuse_string_settings("CREATE TABLE T (X INT);").is_ok());
        assert!(super::revoke_string_runners_sql().contains("'query_to_xml', 'query_to_xmlschema'"));
    }

    #[test]
    fn backslashes_inside_literals_names_and_comments_are_sql() {
        for ok in [
            "SELECT 'C:\\temp', '\\d+';",
            "SELECT E'it\\'s \\n', E'\\\\';",
            "SELECT \"we\\ird\" FROM t;",
            "-- a comment with \\! in it\nSELECT 1;",
            "/* outer /* \\o nested */ still */ SELECT 1;",
            "CREATE FUNCTION f() RETURNS text LANGUAGE sql AS $$ SELECT '\\!' $$;",
            "DO $k2$ BEGIN RAISE NOTICE '\\o'; END $k2$;",
            "SELECT $1::text;",
            "SELECT 'it''s', 'a''\\';",
        ] {
            assert_eq!(at(ok), None, "{ok}");
        }
        // A standard string ends at its quote: a backslash after it counts.
        assert_eq!(at("SELECT 'x\\'; \\! id"), Some((1, "\\!".into())));
        // E'…' only right after a lone E: `ce'…'` is a name then a string.
        assert_eq!(at("SELECT ce'x\\' \\q"), Some((1, "\\q".into())));
    }
}

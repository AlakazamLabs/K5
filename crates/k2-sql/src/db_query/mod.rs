//! `k2 db query`: run one statement in the workspace's database and read
//! the result, with no `psql` (`POST /cli/db/sql`).
//!
//! - **The login** is the one `k2 db run` gets (`ops::dsn_for_db`,
//!   `ops::dsn_for_project_opts`), by the same rules for which database is
//!   meant. Its password stays in this process.
//! - **Read-only by default.** Without `write` the statement runs in a
//!   `READ ONLY` transaction that is rolled back; Postgres refuses a change
//!   itself. This guards against accidents. It is no wall: the same agent
//!   can pass `--write`, or run any program with the same login.
//! - **Values are parameters,** bound by Postgres's protocol, never text
//!   in the SQL.
//! - **The daemon makes the text** both CLIs print ([`render`]): the answer
//!   carries what goes to stdout, the notes for stderr and the exit code.
//! - **Nothing of it is logged** by the daemon: not the SQL, not a value,
//!   not a row. (Postgres's own log keeps the text of a statement that
//!   fails, without its parameters; its message may quote one.)
//! - **It has limits:** time, rows and bytes of an answer, the size of a
//!   request, and how many run at once ([`slots`]). It stops when its client
//!   goes away ([`client`]).

pub mod client;
pub mod render;
mod slots;
pub mod statements;
pub mod wire;

use std::time::{Duration, Instant};

use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_daemon_ctx::CliResponse;
use serde_json::{json, Map, Value};

use crate::identity::resolve_caller;
use crate::ops::OpsError;
use crate::routes::{err_json, ok_json, ops_err};
use render::{Column, Shape};
use statements::{Kind, Stmt};
use wire::{Conn, Cut, Fail, Login, PgError, Sink};

pub const ROUTE: &str = "/cli/db/sql";

pub const DEFAULT_ROWS: usize = 200;
pub const MAX_ROWS: usize = 100_000;
/// An answer's rows stop at this many bytes of values.
pub const MAX_BYTES: usize = 16 << 20;
/// The longest request: the SQL and its values. A session's own socket and
/// the shell's `curl` take no more.
pub const MAX_BODY: usize = 4 << 20;
/// The longest SQL text; reading it takes many times its size.
pub const MAX_SQL: usize = 1 << 20;
pub const DEFAULT_SECS: u64 = 30;
pub const MAX_SECS: u64 = 600;
/// A change whose COMMIT got no answer: what the client is told, and the
/// agent's activity list says.
pub const MAY_BE_SAVED: &str = "may be saved or not";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Table,
    Json,
    Csv,
}

/// What the CLI sends.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Ask {
    pub project: String,
    pub db: Option<String>,
    pub test: bool,
    pub actor: Option<String>,
    pub sql: String,
    /// The SQL is a file's: several statements may run, as one transaction.
    pub file: bool,
    /// `$1`, `$2`, …: each its type's text; null is NULL.
    pub params: Vec<Option<String>>,
    pub write: bool,
    pub dry_run: bool,
    pub explain: bool,
    pub analyze: bool,
    pub format: Format,
    pub limit: Option<usize>,
    pub timeout: Option<u64>,
}

/// Tables: (the name as SQL writes it, the bare name).
type Tables = Vec<(String, String)>;

impl Ask {
    /// What it changes is kept. (`--explain` runs nothing.)
    fn saves(&self) -> bool {
        self.write && !self.dry_run && !self.explain
    }
}

/// `POST /cli/db/sql`.
pub fn handle(body: &[u8]) -> CliResponse {
    let ask: Ask = match serde_json::from_slice(body) {
        Ok(a) => a,
        Err(e) => return err_json("400 Bad Request", "usage", format!("invalid JSON body: {e}")),
    };
    let stmts = match check(&ask) {
        Ok(s) => s,
        Err(hint) => return err_json("400 Bad Request", "usage", hint),
    };
    let (path, project) = match resolve_caller(&ask.project) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let _slot = match slots::take(&project) {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let at = match login(&ask, &path, &project) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    answer(&ask, &stmts, &at)
}

/// The usage errors, before anything is asked of Postgres.
fn check(a: &Ask) -> Result<Vec<Stmt>, String> {
    if a.dry_run && !a.write {
        return Err("--dry-run goes with --write: it shows what a change would do, then takes it back. Without --write nothing is changed anyway".into());
    }
    if a.explain && a.analyze {
        return Err("--explain shows the plan without running it, --analyze runs it and shows real times: give one".into());
    }
    let plan = a.explain || a.analyze;
    if plan && a.format == Format::Csv {
        return Err("a plan is text: leave --csv out".into());
    }
    if a.limit.is_some_and(|n| n == 0 || n > MAX_ROWS) {
        return Err(format!("--limit takes 1 to {MAX_ROWS}"));
    }
    if a.timeout.is_some_and(|n| n == 0 || n > MAX_SECS) {
        return Err(format!("--timeout takes 1 to {MAX_SECS} seconds"));
    }
    if a.params.iter().flatten().any(|v| v.contains('\0')) {
        return Err("a value holds a NUL character, which PostgreSQL's text can't".into());
    }
    if a.sql.len() > MAX_SQL {
        return Err(format!("the SQL is over {} MB. With psql: {CLI_NAME} db run -- psql -f <file>", MAX_SQL >> 20));
    }
    let stmts = statements::read(&a.sql, a.file)?;
    if stmts.len() > 1 {
        let one_only = [(!a.params.is_empty(), "--param"), (a.format == Format::Csv, "--csv"), (a.explain, "--explain"), (a.analyze, "--analyze")];
        if let Some((_, flag)) = one_only.iter().find(|(on, _)| *on) {
            return Err(format!("{flag} works only if the file holds one statement: this one holds {}", stmts.len()));
        }
    }
    if plan && !stmts[0].kind.explainable() {
        return Err(match stmts[0].kind {
            Kind::Explain => "the SQL is an EXPLAIN already: run it without --explain or --analyze".to_string(),
            _ => "only a SELECT, INSERT, UPDATE, DELETE or MERGE has a plan".to_string(),
        });
    }
    Ok(stmts)
}

/// The database and login the statement runs as.
struct At {
    login: Login,
    /// The workspace owns the database (else another workspace lets it in).
    owned: bool,
    test: bool,
    /// What the login's own answer adds, for the person.
    note: Option<String>,
}

/// Exactly `k2 db run`'s rules (`routes::handle_dsn`).
fn login(a: &Ask, path: &str, project: &str) -> Result<At, CliResponse> {
    let usage = |h: &str| Err(err_json("400 Bad Request", "usage", h));
    let migrator = match a.actor.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => false,
        Some("migrator") if a.test => true,
        Some("migrator") => return usage("--actor migrator goes with --test"),
        Some(_) => return usage("--actor must be migrator"),
    };
    let db = a.db.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if db.is_some() && a.test {
        return usage("--db does not go with --test (one test database per workspace)");
    }
    let v = crate::routes::dsn_value(path, project, db, a.test, migrator)?;
    let dsn = v["dsn"].as_str().unwrap_or_default();
    let cfg: tokio_postgres::Config = dsn.parse().map_err(|_| err_json("500 Internal Server Error", "engine", "the database's connection string doesn't read"))?;
    let name = cfg.get_dbname().unwrap_or_default().to_string();
    let user = cfg.get_user().unwrap_or_default().to_string();
    let port = cfg.get_ports().first().copied().unwrap_or(5432);
    held(&name, migrator).map_err(ops_err)?;
    Ok(At {
        owned: user == format!("{name}_agent") || migrator,
        test: a.test,
        note: v["note"].as_str().map(str::to_string),
        login: Login {
            port,
            db: name,
            user,
            password: cfg.get_password().map(|p| String::from_utf8_lossy(p).into_owned()).unwrap_or_default(),
        },
    })
}

/// The database is in a step nothing else may come between: a move to
/// another Postgres, or a removal of people. (A restore and a switch close
/// it to every login: [`closed`].) A table's owner changes its shape, so it
/// waits for a live copy too.
fn held(db: &str, owner: bool) -> Result<(), OpsError> {
    if owner || crate::pgmove::maint::moving(db) {
        crate::ops::refuse_if_moving(db)?;
    }
    crate::ops::refuse_if_held(db)
}

// ── the run ──────────────────────────────────────────────────────────

/// What one statement gave.
struct Outcome {
    cols: Vec<Column>,
    shapes: Vec<Shape>,
    sink: Sink,
    /// `UPDATE`, `CREATE TABLE`; `SELECT` for rows read.
    command: String,
    /// The rows a change touched.
    changed: Option<u64>,
    /// The tables whose access rules decided which rows were seen.
    rules: Vec<String>,
    /// The tables with access rules only a function of the SQL opened: they
    /// decided what it read, unless it runs as their owner.
    inside: Vec<String>,
    /// `--explain` / `--analyze`.
    plan: Option<String>,
}

/// Why a run stopped, and where.
struct Stopped {
    fail: Fail,
    at: Step,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Running this statement (its place in the file).
    Statement(usize),
    /// At the end, when Postgres checks what it put off.
    End,
    /// The connection broke while the changes were being saved.
    Saving,
}

struct Run<'a> {
    ask: &'a Ask,
    conn: Conn,
    limit: Duration,
    started: Instant,
    has_rules: bool,
    /// What the rest of the answer may still hold: the size limit is for
    /// all the results of a file together.
    room: usize,
    /// The database, asked again whether it is held before a change is saved.
    db: String,
    /// The transaction wrote something (Postgres gave it an id): a saved
    /// change, whatever the statements look like.
    wrote: bool,
}

impl Run<'_> {
    /// Postgres stops a statement at what is left of the time.
    fn arm(&mut self) -> Result<(), Fail> {
        let left = self.limit.saturating_sub(self.started.elapsed());
        if left.is_zero() {
            return Err(Fail::TimedOut);
        }
        let ms = left.as_millis().max(1).to_string();
        self.conn.ask("SELECT pg_catalog.set_config('statement_timeout', $1, true)", &[Some(ms)])?;
        Ok(())
    }

    fn begin(&mut self) -> Result<(), Fail> {
        self.conn.simple(if self.ask.write { "BEGIN" } else { "BEGIN READ ONLY" })?;
        self.arm()?;
        // Its snapshot also settles the transaction's mode: after a query,
        // `SET TRANSACTION READ WRITE` is too late.
        let r = self.conn.ask("SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_class WHERE relrowsecurity)::pg_catalog.text", &[])?;
        self.has_rules = r.first().and_then(|r| r[0].as_deref()) == Some("true");
        Ok(())
    }

    fn one(&mut self, s: &Stmt) -> Result<Outcome, Fail> {
        let before = if self.has_rules && s.kind.rows_follow_rules() { Some(self.tables_with_rules()?) } else { None };
        let mut read = self.conn.prepare(&s.sql)?;
        self.count_values(read.params.len())?;
        let plan = self.ask.explain || self.ask.analyze;
        let again = plan || before.is_some();
        let (rules, opened) = match before {
            Some(b) => self.rules_that_apply(s, b)?,
            None => Default::default(),
        };
        let prefix = match (self.ask.explain, self.ask.analyze) {
            (true, _) => "EXPLAIN ",
            (_, true) => "EXPLAIN (ANALYZE, BUFFERS) ",
            _ => "",
        };
        if again {
            // The question about the rules replaced it, or it is a plan's.
            read = self.conn.prepare(&format!("{prefix}{}", s.sql)).map_err(|f| moved(f, prefix.len()))?;
        }
        let cols = read.cols.unwrap_or_default();
        let rows = if plan { MAX_ROWS } else { self.ask.limit.unwrap_or(if self.ask.format == Format::Csv { MAX_ROWS } else { DEFAULT_ROWS }) };
        let per_row = cols.iter().map(|c| per_cell(self.ask.format, &c.name)).sum();
        let printed = match self.ask.format {
            Format::Json if !plan => render::json_len,
            Format::Csv => render::csv_len,
            _ => <[u8]>::len,
        };
        let mut sink = Sink::new(rows, self.room, per_row, printed);
        let tag = self.conn.execute(&self.ask.params, &mut sink, self.ask.write).map_err(|f| moved(f, prefix.len()))?;
        // The tags are looked at too: `COMMIT AND CHAIN` begins a new one. (A
        // `ROLLBACK TO` a savepoint has the tag ROLLBACK, and was read.)
        if !self.conn.in_transaction() || tag == "COMMIT" || (tag == "ROLLBACK" && s.kind == Kind::Unread) {
            return Err(Fail::Ended);
        }
        if sink.rows.iter().any(|r| r.len() != cols.len()) {
            return Err(Fail::Net("the server sent a row of another length than it said".into()));
        }
        if sink.cut == Some(Cut::Bytes) && sink.rows.is_empty() && self.room == MAX_BYTES {
            return Err(Fail::TooBig);
        }
        self.room = self.room.saturating_sub(sink.bytes());
        if plan {
            let text: Vec<String> = sink.rows.iter().map(|r| r.first().and_then(|v| v.as_ref()).map(|b| wire::text(b)).unwrap_or_default()).collect();
            return Ok(Outcome { cols: Vec::new(), shapes: Vec::new(), sink: Sink::new(0, 0, 0, <[u8]>::len), command: "EXPLAIN".into(), changed: None, rules, inside: Vec::new(), plan: Some(text.join("\n")) });
        }
        let inside = if again && s.kind == Kind::Select {
            self.tables_with_rules()?.into_iter().filter(|t| !opened.contains(t) && !rules.contains(&t.0)).map(|t| t.0).collect()
        } else {
            Vec::new()
        };
        let (command, count) = command_of(&tag);
        let changed = count.filter(|_| matches!(command.as_str(), "INSERT" | "UPDATE" | "DELETE" | "MERGE"));
        let (cols, shapes) = self.describe(cols)?;
        Ok(Outcome { cols, shapes, sink, command, changed, rules, inside, plan: None })
    }

    fn count_values(&self, wants: usize) -> Result<(), Fail> {
        let given = self.ask.params.len();
        if wants == given {
            return Ok(());
        }
        let n = |n: usize| if n == 1 { "1 value".to_string() } else { format!("{n} values") };
        let mut m = match wants {
            0 => format!("the SQL has no $1, and {} came with it", n(given)),
            _ => format!("the SQL asks for {} ($1{}), and {} came with it", n(wants), if wants > 1 { format!(" to ${wants}") } else { String::new() }, n(given)),
        };
        if wants < given {
            m.push_str(QUOTES);
        }
        Err(Fail::Pg(Box::new(PgError { code: USAGE.into(), message: m, ..Default::default() })))
    }

    /// The columns with their types' names, and what their values are.
    fn describe(&mut self, cols: Vec<wire::Col>) -> Result<(Vec<Column>, Vec<Shape>), Fail> {
        if cols.is_empty() {
            return Ok((Vec::new(), Vec::new()));
        }
        let list = |f: &dyn Fn(&wire::Col) -> String| Some(format!("{{{}}}", cols.iter().map(f).collect::<Vec<_>>().join(",")));
        let named = self.conn.ask(
            "SELECT pg_catalog.format_type(c.o, c.m), CASE WHEN t.typcategory = 'A' AND t.typdelim = ',' THEN t.typelem::pg_catalog.text END \
             FROM ROWS FROM (pg_catalog.unnest($1::pg_catalog.oid[]), pg_catalog.unnest($2::pg_catalog.int4[])) WITH ORDINALITY AS c(o, m, n) \
             LEFT JOIN pg_catalog.pg_type t ON t.oid OPERATOR(pg_catalog.=) c.o ORDER BY c.n",
            &[list(&|c| c.oid.to_string()), list(&|c| c.typmod.to_string())],
        )?;
        let names = render::unique_names(&cols.iter().map(|c| c.name.clone()).collect::<Vec<_>>());
        let mut out = (Vec::new(), Vec::new());
        for ((c, name), t) in cols.iter().zip(names).zip(named) {
            let kind = render::kind_of(c.oid);
            out.0.push(Column { name, type_name: t[0].clone().unwrap_or_default(), kind });
            out.1.push(match t[1].as_deref().and_then(|e| e.parse().ok()) {
                Some(e) => Shape::List(render::kind_of(e)),
                None => Shape::One(kind),
            });
        }
        Ok(out)
    }

    /// The tables this transaction has opened so far whose access rules hold
    /// for this login: `(name as SQL writes it, bare name)`. Postgres's own
    /// list: reading a statement locks every table it names, through views
    /// too, whatever the plan leaves out.
    fn tables_with_rules(&mut self) -> Result<Tables, Fail> {
        let r = self.conn.ask(
            "SELECT c.oid::pg_catalog.regclass::pg_catalog.text, c.relname::pg_catalog.text FROM pg_catalog.pg_class c \
             WHERE c.relrowsecurity AND c.relkind IN ('r', 'p') AND pg_catalog.row_security_active(c.oid) \
             AND EXISTS (SELECT 1 FROM pg_catalog.pg_locks l WHERE l.locktype = 'relation' AND l.pid = pg_catalog.pg_backend_pid() \
               AND l.relation = c.oid AND l.database = (SELECT d.oid FROM pg_catalog.pg_database d WHERE d.datname = pg_catalog.current_database())) \
             ORDER BY 1",
            &[],
        )?;
        Ok(r.into_iter().filter_map(|mut r| Some((r[0].take()?, r[1].take()?))).collect())
    }

    /// The tables whose access rules decide which rows `s` sees. Postgres
    /// answers it: asked to read the statement with row security off, it
    /// refuses when a rule would apply, and names the table. `before`: the
    /// tables an earlier statement of the file had opened. Also: the ones
    /// open once it is read.
    fn rules_that_apply(&mut self, s: &Stmt, before: Tables) -> Result<(Vec<String>, Tables), Fail> {
        let opened = self.tables_with_rules()?;
        self.conn.simple("SAVEPOINT k2_rules; SET LOCAL row_security = off")?;
        let named = match self.conn.prepare(&s.sql) {
            Ok(_) => None,
            Err(Fail::Pg(e)) if e.code == "42501" => Some(quoted(&e.message).unwrap_or_default()),
            // Not about the rules: the real run says it.
            Err(Fail::Pg(_)) => None,
            Err(f) => return Err(f),
        };
        self.conn.simple("ROLLBACK TO SAVEPOINT k2_rules; RELEASE SAVEPOINT k2_rules")?;
        let Some(named) = named else { return Ok((Vec::new(), opened)) };
        let target = match &s.kind {
            Kind::InsertSelect { into } => Some(into.as_str()),
            _ => None,
        };
        let mut out: Vec<String> = opened.iter().filter(|t| !before.contains(t)).filter(|t| Some(t.1.as_str()) != target).map(|t| t.0.clone()).collect();
        // Reached through a view whose owner the rules hold for, or opened
        // by an earlier statement.
        if !named.is_empty() && Some(named.as_str()) != target && !out.iter().any(|t| opened.iter().any(|o| o.0 == *t && o.1 == named)) {
            out.push(opened.iter().find(|o| o.1 == named).map_or(named, |o| o.0.clone()));
        }
        Ok((out, opened))
    }

    /// Save, or take everything back.
    fn finish(&mut self) -> Result<(), (Fail, Step)> {
        if self.ask.saves() {
            // Its answer is waited for, so a client that went away by now is
            // noticed before the COMMIT is sent.
            self.arm().map_err(|f| (f, Step::End))?;
            // A removal of people that began meanwhile: nothing is saved.
            if let Some(why) = crate::host::get().db_held(&self.db) {
                let _ = self.conn.simple("ROLLBACK");
                return Err((Fail::Held(why), Step::End));
            }
            // Postgres knows whether anything was written: a change through a
            // function or a CTE reads as a SELECT.
            let id = self.conn.ask("SELECT (pg_catalog.pg_current_xact_id_if_assigned() IS NOT NULL)::pg_catalog.text", &[]).map_err(|f| (f, Step::End))?;
            self.wrote = id.first().and_then(|r| r.first().cloned().flatten()).as_deref() == Some("true");
            // A COMMIT that is sent goes to its end, whoever left.
            return match self.conn.commit() {
                Ok(t) if t == "COMMIT" => Ok(()),
                Ok(t) => Err((Fail::Net(format!("PostgreSQL answered {t} to COMMIT: nothing was saved")), Step::End)),
                Err(f) => {
                    let at = commit_failed(&f);
                    Err((f, at))
                }
            };
        }
        if self.ask.dry_run {
            // What a COMMIT would check last.
            self.conn.simple("SET CONSTRAINTS ALL IMMEDIATE").map_err(|f| (f, Step::End))?;
        }
        self.conn.simple("ROLLBACK").map(|_| ()).map_err(|f| (f, Step::End))
    }
}

/// What one value takes in the answer beside its own text.
fn per_cell(f: Format, column: &str) -> usize {
    match f {
        Format::Json => column.len() + 6,
        // A table pads every value of a column to the widest.
        Format::Table => render::CELL_MAX + 3,
        Format::Csv => 1,
    }
}

/// This module's own usage error, in a [`PgError`]'s place.
const USAGE: &str = "usage";
const QUOTES: &str = ". Is the SQL in single quotes? Inside double quotes your shell replaces $1 before it gets here";

/// The server ended the session (a restart, or a database that closes): in a
/// COMMIT that says nothing about what was saved.
fn ended(e: &PgError) -> bool {
    matches!(e.code.as_str(), "57P01" | "57P02" | "57P05")
}

/// A COMMIT that Postgres refused saved nothing; one with no answer, or whose
/// session ended, may have.
fn commit_failed(f: &Fail) -> Step {
    match f {
        Fail::Pg(e) if !ended(e) => Step::End,
        _ => Step::Saving,
    }
}

/// The database takes no logins now, or ended this one's session: a restore,
/// a switch, a move and a way back close it (`ALLOW_CONNECTIONS false`, or a
/// limit of none), and the copy left behind gets another name.
fn closed(e: &PgError, connected: bool) -> bool {
    ended(e) || !connected && matches!(e.code.as_str(), "55000" | "53300" | "57P03" | "3D000")
}

/// An error's position, without the words put before the statement.
fn moved(f: Fail, by: usize) -> Fail {
    match f {
        Fail::Pg(mut e) => {
            e.position = e.position.and_then(|p| p.checked_sub(by)).filter(|p| *p > 0);
            Fail::Pg(e)
        }
        f => f,
    }
}

/// The name in `… for table "customers"`.
fn quoted(m: &str) -> Option<String> {
    let (a, b) = (m.find('"')?, m.rfind('"')?);
    (b > a).then(|| m[a + 1..b].to_string())
}

/// `INSERT 0 3` → (`INSERT`, 3); `CREATE TABLE` → (`CREATE TABLE`, none).
fn command_of(tag: &str) -> (String, Option<u64>) {
    let words: Vec<&str> = tag.split(' ').take_while(|w| !w.bytes().all(|b| b.is_ascii_digit())).collect();
    let n = tag.rsplit(' ').next().and_then(|w| w.parse().ok());
    (words.join(" "), n)
}

fn answer(ask: &Ask, stmts: &[Stmt], at: &At) -> CliResponse {
    let limit = Duration::from_secs(ask.timeout.unwrap_or(DEFAULT_SECS));
    let conn = match Conn::open(&at.login, limit, client::gone()) {
        Ok(c) => c,
        Err(f) => return refused(ask, at, stmts, None, &Stopped { fail: f, at: Step::Statement(0) }),
    };
    let mut run = Run { ask, conn, limit, started: Instant::now(), has_rules: false, room: MAX_BYTES, db: at.login.db.clone(), wrote: false };
    let db = at.login.db.clone();
    run.conn.watch(Some(Box::new(move || crate::host::get().db_held(&db))));
    let mut done = Vec::with_capacity(stmts.len());
    let mut stopped = run.begin().err().map(|fail| Stopped { fail, at: Step::Statement(0) });
    for (i, s) in stmts.iter().enumerate() {
        if stopped.is_some() {
            break;
        }
        let r = if i == 0 { Ok(()) } else { run.arm() };
        match r.and_then(|()| run.one(s)) {
            Ok(o) => done.push(o),
            Err(fail) => stopped = Some(Stopped { fail, at: Step::Statement(i) }),
        }
    }
    if stopped.is_none() {
        stopped = run.finish().err().map(|(fail, at)| Stopped { fail, at });
    }
    if let Some(s) = stopped {
        // A COMMIT with no answer, or SQL that ended the transaction it was
        // given: what it changed may be saved.
        if ask.write && (s.at == Step::Saving || matches!(s.fail, Fail::Ended)) {
            client::note_maybe_saved();
        }
        return refused(ask, at, stmts, Some(run.conn), &s);
    }
    let notices = std::mem::take(&mut run.conn.notices);
    run.conn.close();
    // Reads are no change, `--write` or not.
    if ask.saves() && run.wrote {
        client::note_saved();
    }
    let mut v = shown(ask, &at.login.db, done, notices);
    if let (Some(note), Some(notes)) = (&at.note, v["notes"].as_array_mut()) {
        notes.push(json!(note));
    }
    ok_json(v)
}

// ── the answer ───────────────────────────────────────────────────────

fn rows_word(n: u64) -> String {
    format!("{n} {}", if n == 1 { "row" } else { "rows" })
}

/// `customers has access rules: you see the rows they allow.`
fn rules_note(tables: &[String]) -> Option<String> {
    let (last, rest) = tables.split_last()?;
    Some(match rest {
        [] => format!("{last} has access rules: you see the rows they allow."),
        r => format!("{} and {last} have access rules: you see the rows they allow.", r.join(", ")),
    })
}

/// `customers has access rules, and a function read it: …`
fn inside_note(tables: &[String]) -> Option<String> {
    let (last, rest) = tables.split_last()?;
    Some(match rest {
        [] => format!("{last} has access rules, and a function read it: it may have seen only the rows they allow."),
        r => format!("{} and {last} have access rules, and a function read them: it may have seen only the rows they allow.", r.join(", ")),
    })
}

/// `{text, notes, exit}`: stdout, the lines for stderr, the exit code.
fn shown(ask: &Ask, db: &str, done: Vec<Outcome>, notices: Vec<String>) -> Value {
    let mut notes = notices.clone();
    let mut exit = 0;
    let named = |f: fn(&Outcome) -> &Vec<String>| {
        let mut t: Vec<String> = done.iter().flat_map(|o| f(o).clone()).collect();
        t.sort();
        t.dedup();
        t
    };
    let (rules, inside) = (named(|o| &o.rules), named(|o| &o.inside));
    // Each result's rows go once they are text: the two are never all there
    // at once.
    let text = match ask.format {
        Format::Json => {
            let each: Vec<String> = done.into_iter().map(|o| outcome_json(ask, &o)).collect();
            let mut head = format!("\"database\":{}", render::json_string(db));
            if ask.dry_run {
                head.push_str(",\"dryRun\":true");
            }
            if !notices.is_empty() {
                head.push_str(&format!(",\"notices\":{}", json!(notices)));
            }
            notes.clear();
            if ask.file {
                format!("{{{head},\"results\":[{}]}}\n", each.iter().map(|e| format!("{{{e}}}")).collect::<Vec<_>>().join(","))
            } else {
                format!("{{{head},{}}}\n", each.join(","))
            }
        }
        Format::Csv => {
            let Some(o) = done.into_iter().next() else { return Value::Null };
            if let Some(cut) = o.sink.cut {
                let n = rows_word(o.sink.rows.len() as u64);
                if cut == Cut::Rows && ask.limit.is_some_and(|l| l < MAX_ROWS) {
                    notes.push(format!("{n} printed, there are more (--limit)."));
                } else {
                    exit = 1;
                    let why = if cut == Cut::Bytes { format!("the answer reached {} MB", MAX_BYTES >> 20) } else { "that is the most it prints".to_string() };
                    notes.push(format!("NOT COMPLETE: the CSV stops after {n}, {why}. Page in SQL: WHERE id > $1 ORDER BY id LIMIT {MAX_ROWS}."));
                }
            }
            if let Some(n) = o.changed {
                notes.push(change_line(ask, &o, n));
            }
            if o.cols.is_empty() { String::new() } else { render::csv(&o.cols, &o.sink.rows) }
        }
        Format::Table => done.into_iter().map(|o| outcome_table(ask, &o)).collect::<Vec<_>>().join("\n"),
    };
    if ask.format != Format::Json {
        notes.extend(rules_note(&rules));
        notes.extend(inside_note(&inside));
        if ask.dry_run {
            notes.push("Dry run: nothing was saved. (Numbers a sequence gave out stay used.)".into());
        }
    }
    json!({ "ok": true, "text": text, "notes": notes, "exit": exit })
}

fn change_line(ask: &Ask, o: &Outcome, n: u64) -> String {
    format!("{}, {}{}", o.command, rows_word(n), if ask.dry_run { " (dry run: not saved)" } else { "" })
}

fn outcome_table(ask: &Ask, o: &Outcome) -> String {
    if let Some(p) = &o.plan {
        return format!("{}\n", render::lines(p));
    }
    let mut out = String::new();
    let n = o.sink.rows.len();
    if !o.cols.is_empty() {
        out.push_str(&render::table(&o.cols, &o.shapes, &o.sink.rows));
        let more = match o.sink.cut {
            None => String::new(),
            Some(Cut::Bytes) => format!(" shown, there are more: the answer reached {} MB", MAX_BYTES >> 20),
            Some(Cut::Rows) if n >= MAX_ROWS => " shown, there are more: that is the most it prints. Page in SQL with WHERE and LIMIT".to_string(),
            Some(Cut::Rows) => format!(" shown, there are more: --limit {}", (n * 5).min(MAX_ROWS)),
        };
        out.push_str(&format!("({}{more})\n", rows_word(n as u64)));
    }
    match o.changed {
        Some(n) => out.push_str(&format!("{}\n", change_line(ask, o, n))),
        None if o.cols.is_empty() => out.push_str(&format!("{}\n", if o.command.is_empty() { "done" } else { &o.command })),
        None => {}
    }
    out
}

/// One result's JSON members, in order.
fn outcome_json(ask: &Ask, o: &Outcome) -> String {
    let mut m: Vec<String> = Vec::new();
    if let Some(p) = &o.plan {
        m.push(format!("\"plan\":{}", render::json_string(p)));
        m.push(format!("\"ran\":{}", ask.analyze));
    } else {
        m.push(format!("\"columns\":{}", render::columns_json(&o.cols)));
        m.push(format!("\"rows\":{}", render::rows_json(&o.cols, &o.shapes, &o.sink.rows)));
        m.push(format!("\"rowCount\":{}", o.sink.rows.len()));
        m.push(format!("\"more\":{}", o.sink.cut.is_some()));
        if let Some(c) = o.sink.cut {
            m.push(format!("\"moreReason\":\"{}\"", if c == Cut::Rows { "limit" } else { "size" }));
        }
        if o.changed.is_some() || o.cols.is_empty() {
            m.push(format!("\"command\":{}", render::json_string(&o.command)));
        }
        if let Some(n) = o.changed {
            m.push(format!("\"changed\":{n}"));
        }
    }
    let rules = [o.rules.as_slice(), o.inside.as_slice()].concat();
    if !rules.is_empty() {
        m.push(format!("\"rowSecurity\":{}", json!(rules)));
    }
    m.join(",")
}

// ── errors ───────────────────────────────────────────────────────────

/// A run that stopped, in plain words: `error.text` for a person (stderr),
/// the fields for `--json`, and the exit code.
fn refused(ask: &Ask, at: &At, stmts: &[Stmt], conn: Option<Conn>, s: &Stopped) -> CliResponse {
    let secs = ask.timeout.unwrap_or(DEFAULT_SECS);
    let nth = match s.at {
        Step::Statement(i) => i,
        _ => stmts.len() - 1,
    };
    let stmt = &stmts[nth];
    let mut f = Map::new();
    let which = if stmts.len() > 1 && s.at != Step::End { format!("Statement {} of {}, ", nth + 1, stmts.len()) } else { String::new() };
    let unchanged = match (ask.write, stmts.len() > 1) {
        (true, true) => "Nothing was changed: none of the file's statements counts.",
        _ => "Nothing was changed.",
    };
    let mut lines: Vec<String> = Vec::new();
    let (code, message, exit);
    match &s.fail {
        _ if s.at == Step::Saving => {
            (code, exit) = ("outcome_unknown", 1);
            message = format!("The connection ended while the changes were being saved. They {MAY_BE_SAVED}: look before you run it again.");
        }
        Fail::Ended => {
            (code, exit) = ("outcome_unknown", 1);
            message = format!("the SQL ended the transaction {PRODUCT_NAME} runs it in, so it stopped there. What came before that may be saved: look before you run it again");
        }
        Fail::Gone => {
            (code, exit) = ("client_gone", 1);
            message = format!("whoever asked went away. {unchanged}");
        }
        Fail::Held(why) => {
            (code, exit) = (crate::ops::REMOVAL_RUNNING, 1);
            message = format!("{why}. {unchanged}");
        }
        Fail::Pg(e) if closed(e, conn.is_some()) => {
            (code, exit) = ("db_closed", 1);
            message = format!(
                "{} takes no connections right now ({}): a restore, a switch or a move closes a database while it runs. {unchanged} Try again when it is done",
                at.login.db,
                wire::plain(&e.message, 200)
            );
        }
        Fail::Pg(e) if e.code == USAGE => {
            (code, exit) = (USAGE, 2);
            message = e.message.clone();
        }
        Fail::Pg(e) if e.code == "25006" && !ask.write => {
            (code, exit) = ("needs_write", 2);
            message = format!("this would change data, and {CLI_NAME} db query only reads. To change it, add --write (--write --dry-run shows the change first). Nothing was changed.");
        }
        Fail::Pg(e) if e.code == "57014" => {
            (code, exit) = ("timeout", 1);
            message = timeout_words(secs, unchanged);
        }
        Fail::TimedOut => {
            (code, exit) = ("timeout", 1);
            message = timeout_words(secs, unchanged);
        }
        Fail::TooBig => {
            (code, exit) = ("too_big", 1);
            message = format!("one row alone is over {} MB: ask for fewer columns, or a part of the value, as in left(body, 1000). {unchanged}", MAX_BYTES >> 20);
        }
        Fail::Net(m) => {
            (code, exit) = ("engine", 1);
            message = format!("{m}. {unchanged}");
        }
        Fail::Pg(e) => {
            (code, exit) = ("sql_error", 1);
            message = wire::plain(&e.message, 2_000);
            f.insert("sqlstate".into(), json!(e.code));
            if let Some(p) = e.position {
                let place = Place::of(&ask.sql, stmt.from, p);
                lines.extend([format!("  {}", place.text), format!("  {}^", " ".repeat(place.caret))]);
                lines.push(format!("{which}{} {}, character {}. PostgreSQL's code: {}.", if which.is_empty() { "Line" } else { "line" }, place.line, place.column, e.code));
                f.insert("line".into(), json!(place.line));
                f.insert("character".into(), json!(place.column));
            } else if s.at == Step::End {
                lines.push(format!("PostgreSQL checked this at the end, after the last statement. Its code: {}.", e.code));
            } else if which.is_empty() {
                lines.push(format!("PostgreSQL's code: {}.", e.code));
            } else {
                lines.push(format!("{which}line {}. PostgreSQL's code: {}.", statements::line_of(&ask.sql, stmt.at), e.code));
            }
            for (key, word, v) in [("detail", "Detail", &e.detail), ("postgresHint", "Hint", &e.hint), ("context", "Where", &e.context)] {
                if let Some(v) = v {
                    lines.push(format!("{word}: {}", wire::plain(v, 400)));
                    f.insert(key.into(), json!(v));
                }
            }
            let next = next_step(ask, at, stmt, e, conn);
            if let Some(n) = next {
                f.insert("next".into(), json!(n));
                lines.push(n);
            }
            lines.push(unchanged.to_string());
        }
    }
    if !which.is_empty() {
        f.insert("statement".into(), json!(nth + 1));
    }
    let text = [vec![format!("Error: {message}")], lines].concat().join("\n");
    f.insert("code".into(), json!(code));
    f.insert("hint".into(), json!(message));
    f.insert("text".into(), json!(text));
    f.insert("exit".into(), json!(exit));
    let status = if matches!(s.fail, Fail::Held(_)) && s.at != Step::Saving { "423 Locked" } else { "400 Bad Request" };
    CliResponse { status, content_type: "application/json", body: json!({ "ok": false, "error": f }).to_string() }
}

fn timeout_words(secs: u64, unchanged: &str) -> String {
    format!(
        "stopped after {secs} {} (--timeout). {unchanged} It is slow (--explain shows the plan) or it waits for a lock: {CLI_NAME} db query --help says how to see which",
        if secs == 1 { "second" } else { "seconds" }
    )
}

/// Where an error is, in the text as given.
struct Place {
    line: usize,
    column: usize,
    /// The line, or the part of a long one around the place.
    text: String,
    caret: usize,
}

impl Place {
    /// `position`: the 1-based character in the statement that starts at
    /// byte `at` of `sql`.
    fn of(sql: &str, at: usize, position: usize) -> Place {
        const AROUND: usize = 60;
        // A slice off a character's edge would stop the thread with the SQL
        // in its message, and so in the log.
        let at = if sql.is_char_boundary(at) { at } else { 0 };
        let from = &sql[at..];
        let byte = at + from.char_indices().nth(position.saturating_sub(1)).map_or(from.len(), |(i, _)| i);
        let byte = byte.min(sql.len());
        let start = sql[..byte].rfind('\n').map_or(0, |i| i + 1);
        let end = sql[byte..].find('\n').map_or(sql.len(), |i| byte + i);
        let column = sql[start..byte].chars().count();
        let line: Vec<char> = sql[start..end].chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        let first = if line.len() > 2 * AROUND { column.saturating_sub(AROUND) } else { 0 };
        let shown: String = line.iter().skip(first).take(2 * AROUND).collect();
        Place { line: statements::line_of(sql, byte), column: column + 1, text: shown.trim_end().to_string(), caret: column - first }
    }
}

/// What to do about an error, where K2 knows more than Postgres says.
fn next_step(ask: &Ask, at: &At, stmt: &Stmt, e: &PgError, conn: Option<Conn>) -> Option<String> {
    if e.code == "42601" && !ask.params.is_empty() && !stmt.sql.contains('$') {
        return Some(format!("The SQL that arrived has no $1{QUOTES}."));
    }
    if e.code == "42P18" {
        return Some("PostgreSQL can't tell that value's type from its place: write it, as in $1::text.".into());
    }
    if e.code == "25001" {
        return Some(format!("{CLI_NAME} db query runs everything in a transaction, where this one can't run. With psql: {CLI_NAME} db run -- psql."));
    }
    if e.code == "25006" {
        return Some("This database takes no changes now (its login or server is set to read only).".into());
    }
    if e.code != "42501" {
        return None;
    }
    if let Some(t) = e.message.contains("row-level security").then(|| quoted(&e.message)).flatten() {
        return Some(format!("{t} has access rules (CREATE POLICY), and they don't allow this row for this login."));
    }
    if !at.owned {
        return Some(format!(
            "The database is another workspace's, and this is all it lets yours do. Its agent or an Owner can allow more: {CLI_NAME} db grant <your workspace> --db {} --level write",
            at.login.db
        ));
    }
    if matches!(stmt.kind, Kind::Other | Kind::CreateAs) {
        return Some(migration_step(at, None));
    }
    let mut conn = conn?;
    conn.more_time(Duration::from_secs(5));
    conn.simple("ROLLBACK").ok()?;
    let table = ["for table ", "for view ", "for materialized view ", "for sequence ", "for relation "].iter().find_map(|w| e.message.split_once(w)).map(|(_, t)| t.to_string())?;
    let found = conn
        .ask(
            "SELECT c.oid::pg_catalog.regclass::pg_catalog.text, pg_catalog.pg_get_userbyid(c.relowner)::pg_catalog.text, \
               pg_catalog.array_to_string(ARRAY(SELECT r FROM pg_catalog.unnest($2::pg_catalog.text[]) r WHERE NOT pg_catalog.has_table_privilege(c.oid, r)), ', ') \
             FROM pg_catalog.pg_class c WHERE c.relname::pg_catalog.text = $1 AND c.relkind IN ('r', 'p', 'v', 'm', 'f') \
               AND NOT (SELECT pg_catalog.bool_and(pg_catalog.has_table_privilege(c.oid, r)) FROM pg_catalog.unnest($2::pg_catalog.text[]) r)",
            &[Some(table), Some(format!("{{SELECT{}}}", stmt.kind.table_right().map(|r| format!(",{r}")).unwrap_or_default()))],
        )
        .ok()?;
    let [row] = found.as_slice() else { return None };
    let (name, owner, rights) = (row[0].as_deref()?, row[1].as_deref()?, row[2].as_deref()?);
    // The command below is for a shell: no name that would end its quotes.
    if name.contains(|c: char| c == '\'' || c.is_control()) {
        return None;
    }
    let migrator = format!("{}_migrator", at.login.db);
    if owner != migrator {
        return Some(format!("{name} belongs to {owner}, not to {migrator} ({CLI_NAME} db migrate): only {owner} can give your login ({}) {rights} on it.", at.login.user));
    }
    Some(format!("{name} belongs to {migrator}, the login of {CLI_NAME} db migrate. {}", migration_step(at, Some((name, rights)))))
}

/// The command that does it as the tables' owner.
fn migration_step(at: &At, grant: Option<(&str, &str)>) -> String {
    let sql = match grant {
        Some((table, rights)) => format!("GRANT {rights} ON {table} TO {};", crate::ops::pg_quote_ident(&at.login.user)),
        None => "<your SQL>".to_string(),
    };
    if at.test {
        return format!("On the test database its owner does it: {CLI_NAME} db query --write --test --actor migrator '{sql}'");
    }
    let what = match grant {
        Some(_) => "To get in, put the GRANT in a migration",
        None => "The tables belong to another login: this goes in a migration",
    };
    let name = match grant {
        Some((t, _)) => format!("grant_{}", t.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect::<String>()),
        None => "<name>".into(),
    };
    let version = chrono::Utc::now().format("%Y%m%d%H%M%S");
    format!("{what}:\n  {CLI_NAME} db migrate --db {} --sql - --version {version} --name {name} <<'SQL'\n  {sql}\n  SQL", at.login.db)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(sql: &str) -> Ask {
        Ask { sql: sql.into(), ..Default::default() }
    }

    #[test]
    fn flags_that_do_not_fit_are_said_before_postgres_is_asked() {
        let no = |a: Ask| check(&a).expect_err("refused");
        assert!(no(Ask { dry_run: true, ..ask("SELECT 1") }).starts_with("--dry-run goes with --write"));
        assert!(no(Ask { explain: true, analyze: true, ..ask("SELECT 1") }).contains("give one"));
        assert!(no(Ask { limit: Some(0), ..ask("SELECT 1") }).contains("1 to 100000"));
        assert!(no(Ask { timeout: Some(601), ..ask("SELECT 1") }).contains("1 to 600"));
        assert!(no(Ask { explain: true, ..ask("EXPLAIN SELECT 1") }).contains("already"));
        assert!(no(Ask { explain: true, ..ask("CREATE TABLE t (x int)") }).contains("has a plan"));
        assert!(no(ask("SELECT 1; SELECT 2")).contains("--file"));
        let two = || Ask { file: true, ..ask("SELECT 1; SELECT 2") };
        assert!(no(Ask { params: vec![None], ..two() }).starts_with("--param works only if the file holds one statement"));
        assert!(no(Ask { format: Format::Csv, ..two() }).starts_with("--csv works only"));
        assert!(no(Ask { analyze: true, ..two() }).starts_with("--analyze works only"));
        assert_eq!(check(&two()).unwrap().len(), 2);
        assert!(check(&Ask { explain: true, ..ask("UPDATE t SET a = 1") }).is_ok(), "a plan needs no --write");
    }

    #[test]
    fn the_sql_has_a_length() {
        let long = format!("SELECT 1 -- {}", "x".repeat(MAX_SQL));
        assert!(check(&ask(&long)).expect_err("refused").starts_with("the SQL is over 1 MB. With psql:"));
        assert!(check(&ask(&long[..MAX_SQL])).is_ok(), "exactly the limit runs");
    }

    #[test]
    fn a_closed_database_is_told_from_an_error_of_the_sql() {
        let e = |code: &str| PgError { code: code.into(), ..Default::default() };
        assert!(closed(&e("55000"), false) && closed(&e("53300"), false) && closed(&e("57P03"), false) && closed(&e("3D000"), false));
        assert!(!closed(&e("55000"), true), "the SQL's own error has that code too");
        assert!(closed(&e("57P01"), true) && ended(&e("57P01")));
        assert!(!closed(&e("28P01"), false) && !ended(&e("57014")));
        let commit = |code: &str| commit_failed(&Fail::Pg(Box::new(e(code))));
        assert_eq!((commit("23503"), commit("57P01")), (Step::End, Step::Saving), "a session that ended may have saved it");
        assert_eq!((commit_failed(&Fail::TimedOut), commit_failed(&Fail::Net("closed".into()))), (Step::Saving, Step::Saving));
    }

    #[test]
    fn a_command_tag_gives_its_words_and_count() {
        assert_eq!(command_of("INSERT 0 3"), ("INSERT".into(), Some(3)));
        assert_eq!(command_of("UPDATE 0"), ("UPDATE".into(), Some(0)));
        assert_eq!(command_of("CREATE TABLE"), ("CREATE TABLE".into(), None));
        assert_eq!(command_of(""), ("".into(), None));
    }

    #[test]
    fn a_place_is_the_files_line_and_the_caret_is_under_it() {
        let sql = "SELECT 1;\n\nSELECT 'é', emial\nFROM t";
        let at = sql.find("SELECT 'é'").unwrap();
        let p = Place::of(sql, at, 13);
        assert_eq!((p.line, p.column, p.text.as_str(), p.caret), (3, 13, "SELECT 'é', emial", 12));
        let end = Place::of("SELECT", 0, 7);
        assert_eq!((end.line, end.column, end.caret), (1, 7, 6), "past the end");
        assert_eq!(Place::of("é", 1, 2).line, 1, "a place inside a character is read from the start");
        assert_eq!(Place::of("é", 9, 1).line, 1, "and so is one past the end");
        let long = format!("SELECT {}, nope", "1, ".repeat(200));
        let p = Place::of(&long, 0, long.len() - 3);
        assert_eq!(p.text.chars().nth(p.caret), Some('n'), "{}", p.text);
        assert!(p.text.chars().count() <= 120);
    }

    #[test]
    fn the_rules_note_names_every_table() {
        let n = |t: &[&str]| rules_note(&t.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(n(&[]), None);
        assert_eq!(n(&["customers"]).unwrap(), "customers has access rules: you see the rows they allow.");
        assert_eq!(n(&["a", "b", "c"]).unwrap(), "a, b and c have access rules: you see the rows they allow.");
        assert_eq!(inside_note(&["a".into()]).unwrap(), "a has access rules, and a function read it: it may have seen only the rows they allow.");
        assert!(inside_note(&["a".into(), "b".into()]).unwrap().starts_with("a and b have access rules, and a function read them"));
    }
}

#[cfg(test)]
#[path = "real_pg.rs"]
mod real_pg;

//! One plain connection to Postgres on loopback, as a role, for
//! `k2 db query`: PostgreSQL's wire protocol through `postgres-protocol`,
//! the crate `tokio-postgres` itself is built on.
//!
//! Why not `tokio-postgres`: it asks for every value in Postgres's binary
//! format, which only a decoder per type can read, and its text path takes
//! no parameters. A query someone types needs both: values bound as
//! parameters (never pasted into the SQL) and every type's own text back.
//!
//! Blocking, on the caller's (blocking) thread. A run that passes its
//! deadline, or whose client went away, is cancelled on the server, not only
//! left behind; its COMMIT, once sent, is not ([`Conn::commit`]).

use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::{Bytes, BytesMut};
use fallible_iterator::FallibleIterator as _;
use postgres_protocol::authentication::sasl::{ChannelBinding, ScramSha256, SCRAM_SHA_256};
use postgres_protocol::message::{backend::Message, frontend};
use postgres_protocol::{IsNull, Oid};

/// Past the statement's own limit (the server stops it there), how long the
/// connection waits for that answer before it cancels and gives up.
const GRACE: Duration = Duration::from_secs(5);
/// Most notices kept from one run, and of each this many characters.
const MAX_NOTICES: usize = 100;
const NOTICE_MAX: usize = 2_000;
/// The longest field kept of an error: the SQL can write one of any length.
const FIELD_MAX: usize = 10_000;
/// How often a wait for the server looks whether the client is still there.
const LOOK: Duration = Duration::from_millis(200);
/// The longest message read whole. One value can be a gigabyte, and this
/// process would hold all of it before it could cut anything.
const MAX_MESSAGE: usize = 32 << 20;

/// Who connects, and where.
#[derive(Clone)]
pub struct Login {
    pub port: u16,
    pub db: String,
    pub user: String,
    pub password: String,
}

/// Postgres's own error, field by field.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PgError {
    pub code: String,
    pub message: String,
    pub detail: Option<String>,
    pub hint: Option<String>,
    /// 1-based character in the SQL it was sent.
    pub position: Option<usize>,
    /// The function and line it happened in, when it was in one.
    pub context: Option<String>,
}

#[derive(Debug)]
pub enum Fail {
    /// Postgres refused it.
    Pg(Box<PgError>),
    /// The deadline passed with no answer.
    TimedOut,
    /// One row (or message) past [`MAX_MESSAGE`]: not read, and stopped.
    TooBig,
    /// The client went away: stopped, and nobody reads why.
    Gone,
    /// The SQL ended the transaction it ran in.
    Ended,
    /// The database came to be held while it ran (people are being removed
    /// from it): stopped, nothing saved.
    Held(String),
    /// The connection itself.
    Net(String),
}

impl From<std::io::Error> for Fail {
    fn from(e: std::io::Error) -> Self {
        match e.kind() {
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => Fail::TimedOut,
            _ => Fail::Net(e.to_string()),
        }
    }
}

/// One result column as Postgres describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Col {
    pub name: String,
    pub oid: Oid,
    pub typmod: i32,
}

/// A statement Postgres has read.
#[derive(Debug, Default)]
pub struct Prepared {
    pub params: Vec<Oid>,
    /// `None`: it gives no rows.
    pub cols: Option<Vec<Col>>,
}

pub type Row = Vec<Option<Bytes>>;

/// Why a result stops before its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    Rows,
    Bytes,
}

/// The rows kept of a result, up to a number of rows and bytes.
pub struct Sink {
    pub rows: Vec<Row>,
    /// Every row Postgres sent, kept or not.
    pub total: u64,
    pub cut: Option<Cut>,
    bytes: usize,
    max_rows: usize,
    max_bytes: usize,
    /// What printing a row takes beside its values (keys, padding).
    per_row: usize,
    /// How long a value is when printed (never less than it is).
    printed: fn(&[u8]) -> usize,
}

impl Sink {
    pub fn new(max_rows: usize, max_bytes: usize, per_row: usize, printed: fn(&[u8]) -> usize) -> Sink {
        Sink { rows: Vec::new(), total: 0, cut: None, bytes: 0, max_rows, max_bytes, per_row, printed }
    }

    /// About how big the kept rows are when printed.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    fn push(&mut self, row: Row) {
        self.total += 1;
        if self.cut.is_some() {
            return;
        }
        let size = row.iter().map(|v| v.as_ref().map_or(4, |b| (self.printed)(b) + 4)).sum::<usize>() + self.per_row;
        if self.rows.len() >= self.max_rows {
            self.cut = Some(Cut::Rows);
        } else if self.bytes + size > self.max_bytes {
            self.cut = Some(Cut::Bytes);
        } else {
            self.bytes += size;
            self.rows.push(row);
        }
    }

    /// How many rows to ask for next: one past the limit at most, and about
    /// what still fits by the size of the rows so far.
    fn next_batch(&self) -> i32 {
        let left = self.max_rows.saturating_add(1).saturating_sub(self.rows.len());
        let fits = match self.rows.len() {
            0 => 20,
            n => (self.max_bytes.saturating_sub(self.bytes) / (self.bytes / n).max(1)).saturating_add(1),
        };
        i32::try_from(left.min(fits).clamp(1, 5_000)).unwrap_or(5_000)
    }
}

pub struct Conn {
    stream: TcpStream,
    addr: SocketAddr,
    inbox: BytesMut,
    backend: Option<(i32, i32)>,
    until: Instant,
    /// Set when whoever asked went away.
    gone: Arc<AtomicBool>,
    /// The server's last word on the transaction: `T` in one, `E` in one
    /// that failed, `I` in none.
    state: u8,
    /// What the statements said on the way (`RAISE NOTICE`), as `NOTICE: …`.
    pub notices: Vec<String>,
    /// Why the database may not go on now, asked while a statement is slow.
    held: Option<Box<dyn Fn() -> Option<String> + Send>>,
    /// A COMMIT was sent and its answer is not in yet: nothing stops it now.
    committing: bool,
}

#[cfg(test)]
thread_local! {
    /// Run on this thread once its next COMMIT is sent, before its answer is read.
    static AFTER_COMMIT_SENT: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

/// `f` runs on this thread just after its next COMMIT is sent.
#[cfg(test)]
pub fn after_commit_sent(f: impl FnOnce() + 'static) {
    AFTER_COMMIT_SENT.with(|h| *h.borrow_mut() = Some(Box::new(f)));
}

#[cfg(test)]
fn commit_sent() {
    if let Some(f) = AFTER_COMMIT_SENT.with(|h| h.borrow_mut().take()) {
        f();
    }
}

#[cfg(not(test))]
fn commit_sent() {}

impl Conn {
    /// Connect as `who`. Every read stops `limit` (and a grace) from now, or
    /// once `gone` is set.
    pub fn open(who: &Login, limit: Duration, gone: Arc<AtomicBool>) -> Result<Conn, Fail> {
        let addr = SocketAddr::from(([127, 0, 0, 1], who.port));
        let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(10)).map_err(|e| Fail::Net(e.to_string()))?;
        stream.set_nodelay(true)?;
        let mut c = Conn { stream, addr, inbox: BytesMut::new(), backend: None, until: Instant::now() + limit + GRACE, gone, state: b'I', notices: Vec::new(), held: None, committing: false };
        let settings = [
            ("user", who.user.as_str()),
            ("database", who.db.as_str()),
            ("application_name", concat!(k2_core::cli_name!(), " db query")),
            ("client_encoding", "UTF8"),
            // However the database or role is set: strings read as written,
            // and dates, intervals and bytes print one way.
            ("standard_conforming_strings", "on"),
            ("DateStyle", "ISO, MDY"),
            ("IntervalStyle", "postgres"),
            ("bytea_output", "hex"),
            ("extra_float_digits", "1"),
        ];
        let mut out = BytesMut::new();
        frontend::startup_message(settings, &mut out)?;
        c.send(&out)?;
        c.sign_in(&who.password)?;
        Ok(c)
    }

    /// SCRAM only: each side shows the other that it knows the password. A
    /// server that lets anyone in, or doesn't show it, isn't asked anything.
    fn sign_in(&mut self, password: &str) -> Result<(), Fail> {
        let mut scram: Option<ScramSha256> = None;
        let (mut proved, mut let_in) = (false, false);
        let unproved = || Fail::Net("the server didn't prove that it knows the password".into());
        loop {
            let mut out = BytesMut::new();
            match self.next()? {
                Message::AuthenticationOk if proved => let_in = true,
                Message::AuthenticationOk => return Err(unproved()),
                Message::AuthenticationSasl(b) if scram.is_none() => {
                    let mut known = b.mechanisms();
                    let mut offered = false;
                    while let Some(m) = known.next()? {
                        offered |= m == SCRAM_SHA_256;
                    }
                    if !offered {
                        return Err(Fail::Net("the server offers no sign-in this program knows".into()));
                    }
                    let s = ScramSha256::new(password.as_bytes(), ChannelBinding::unsupported());
                    frontend::sasl_initial_response(SCRAM_SHA_256, s.message(), &mut out)?;
                    scram = Some(s);
                }
                Message::AuthenticationSaslContinue(b) => {
                    let s = scram.as_mut().ok_or_else(|| Fail::Net("sign-in out of order".into()))?;
                    s.update(b.data())?;
                    frontend::sasl_response(s.message(), &mut out)?;
                }
                Message::AuthenticationSaslFinal(b) => {
                    scram.as_mut().ok_or_else(|| Fail::Net("sign-in out of order".into()))?.finish(b.data())?;
                    proved = true;
                }
                Message::BackendKeyData(b) => self.backend = Some((b.process_id(), b.secret_key())),
                Message::ErrorResponse(b) => return Err(Fail::Pg(Box::new(error_of(b.fields())?))),
                Message::ReadyForQuery(_) if let_in => return Ok(()),
                Message::ReadyForQuery(_) => return Err(unproved()),
                Message::ParameterStatus(_) | Message::NoticeResponse(_) => {}
                _ => return Err(Fail::Net("the server asked for a sign-in this program doesn't know".into())),
            }
            if !out.is_empty() {
                self.send(&out)?;
            }
        }
    }

    /// While a statement waits for its answer, `why` is asked now and then:
    /// when it says the database is held, the statement is stopped. `None`:
    /// not asked ([`Conn::commit`] asks nothing).
    pub fn watch(&mut self, why: Option<Box<dyn Fn() -> Option<String> + Send>>) {
        self.held = why;
    }

    /// Whoever asked went away.
    fn is_gone(&self) -> bool {
        self.gone.load(Ordering::SeqCst)
    }

    /// The transaction begun here is still open, and can go on.
    pub fn in_transaction(&self) -> bool {
        self.state == b'T'
    }

    fn send(&mut self, b: &[u8]) -> Result<(), Fail> {
        let left = self.until.saturating_duration_since(Instant::now());
        self.stream.set_write_timeout(Some(left.clamp(Duration::from_secs(1), Duration::from_secs(30))))?;
        Ok(self.stream.write_all(b)?)
    }

    /// The next message; past the deadline, or with the client gone, the run
    /// is cancelled.
    fn next(&mut self) -> Result<Message, Fail> {
        loop {
            // A message says its length up front: type, then four bytes. It is
            // looked at first, for the parser takes that much memory at once.
            let length = self.inbox.get(1..5).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize);
            if length.is_some_and(|n| n > MAX_MESSAGE) {
                self.cancel();
                return Err(Fail::TooBig);
            }
            if let Some(m) = Message::parse(&mut self.inbox)? {
                return Ok(m);
            }
            // A COMMIT that is sent goes to its end in the server, whoever
            // left; past the deadline nobody waits for its answer any more.
            if self.is_gone() && !self.committing {
                self.cancel();
                return Err(Fail::Gone);
            }
            let left = self.until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                if !self.committing {
                    self.cancel();
                }
                return Err(Fail::TimedOut);
            }
            self.stream.set_read_timeout(Some(left.min(LOOK)))?;
            let mut buf = [0u8; 64 * 1024];
            match self.stream.read(&mut buf) {
                Ok(0) => return Err(Fail::Net("PostgreSQL closed the connection".into())),
                Ok(n) => self.inbox.extend_from_slice(&buf[..n]),
                // Nothing yet: look again at the client, the time and the
                // database.
                Err(e) if matches!(e.kind(), std::io::ErrorKind::Interrupted | std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                    if let Some(why) = self.held.as_ref().and_then(|f| f()) {
                        self.cancel();
                        return Err(Fail::Held(why));
                    }
                }
                Err(e) => return Err(Fail::Net(e.to_string())),
            }
        }
    }

    /// Ask the server to stop what this connection runs.
    fn cancel(&self) {
        let Some((pid, key)) = self.backend else { return };
        let mut out = BytesMut::new();
        frontend::cancel_request(pid, key, &mut out);
        if let Ok(mut s) = TcpStream::connect_timeout(&self.addr, Duration::from_secs(5)) {
            let _ = s.set_write_timeout(Some(Duration::from_secs(5)));
            let _ = s.write_all(&out);
            let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
            // The server closes it once the signal is sent.
            let _ = s.read(&mut [0u8; 1]);
        }
    }

    /// Read on to the server's "ready", with each message before it. The
    /// first error wins, returned once the server is ready again, or closes
    /// the connection (a session the server ends says why first).
    fn until_ready(&mut self, mut each: impl FnMut(Message) -> Result<(), Fail>) -> Result<(), Fail> {
        let mut failed = None;
        loop {
            let m = match self.next() {
                Ok(m) => m,
                Err(Fail::Net(why)) => return Err(failed.unwrap_or(Fail::Net(why))),
                Err(f) => return Err(f),
            };
            match m {
                Message::ReadyForQuery(b) => {
                    self.state = b.status();
                    return failed.map_or(Ok(()), Err);
                }
                Message::ErrorResponse(b) => {
                    let e = error_of(b.fields())?;
                    failed.get_or_insert(Fail::Pg(Box::new(e)));
                }
                Message::NoticeResponse(b) => {
                    if self.notices.len() < MAX_NOTICES {
                        let (severity, e) = fields_of(b.fields())?;
                        self.notices.push(format!("{severity}: {}", plain(&e.message, NOTICE_MAX)));
                    }
                }
                Message::ParameterStatus(_) | Message::NotificationResponse(_) => {}
                Message::CopyInResponse(_) | Message::CopyOutResponse(_) => return Err(Fail::Net("COPY from or to the client isn't possible here".into())),
                m => each(m)?,
            }
        }
    }

    /// Text with no parameters and no rows wanted: `BEGIN`, `ROLLBACK`.
    /// Returns the last command's tag.
    pub fn simple(&mut self, sql: &str) -> Result<String, Fail> {
        let mut out = BytesMut::new();
        frontend::query(sql, &mut out)?;
        self.send(&out)?;
        self.tag()
    }

    /// `COMMIT`, and its answer read to the end: once it is sent, a client
    /// that leaves stops nothing, and neither does the database being held.
    /// Its tag: `COMMIT`, or `ROLLBACK` for a transaction that had failed.
    /// No answer by the deadline is [`Fail::TimedOut`], and what was saved
    /// is not known.
    pub fn commit(&mut self) -> Result<String, Fail> {
        let mut out = BytesMut::new();
        frontend::query("COMMIT", &mut out)?;
        self.held = None;
        self.committing = true;
        let r = self.send(&out).and_then(|()| {
            commit_sent();
            self.tag()
        });
        self.committing = false;
        r
    }

    /// The tag of the last command, read on to the server's "ready".
    fn tag(&mut self) -> Result<String, Fail> {
        let mut tag = String::new();
        self.until_ready(|m| {
            if let Message::CommandComplete(b) = m {
                tag = b.tag()?.to_string();
            }
            Ok(())
        })?;
        Ok(tag)
    }

    /// Postgres reads one statement: its parameters and columns, or its
    /// error. Nothing runs.
    pub fn prepare(&mut self, sql: &str) -> Result<Prepared, Fail> {
        let mut out = BytesMut::new();
        frontend::parse("", sql, None, &mut out)?;
        frontend::describe(b'S', "", &mut out)?;
        frontend::sync(&mut out);
        self.send(&out)?;
        let mut p = Prepared::default();
        self.until_ready(|m| {
            match m {
                Message::ParameterDescription(b) => p.params = b.parameters().collect()?,
                Message::RowDescription(b) => {
                    let cols = b.fields().map(|f| Ok(Col { name: f.name().to_string(), oid: f.type_oid(), typmod: f.type_modifier() }));
                    p.cols = Some(cols.collect()?);
                }
                _ => {}
            }
            Ok(())
        })?;
        Ok(p)
    }

    /// Run the statement just prepared with `values` (each its type's text,
    /// `None` = NULL) into `sink`. `to_the_end`: it runs whole, however much
    /// of it is kept (a change, whose rows are only shown). Else it stops
    /// once the sink is full. Returns the command's tag (empty when it was
    /// stopped).
    pub fn execute(&mut self, values: &[Option<String>], sink: &mut Sink, to_the_end: bool) -> Result<String, Fail> {
        let mut out = BytesMut::new();
        frontend::bind(
            "",
            "",
            None,
            values,
            |v: &Option<String>, buf: &mut BytesMut| match v {
                Some(s) => {
                    buf.extend_from_slice(s.as_bytes());
                    Ok(IsNull::No)
                }
                None => Ok(IsNull::Yes),
            },
            None,
            &mut out,
        )
        .map_err(|e| match e {
            frontend::BindError::Conversion(e) => Fail::Net(e.to_string()),
            frontend::BindError::Serialization(e) => Fail::Net(e.to_string()),
        })?;
        loop {
            let rows = if to_the_end { 0 } else { sink.next_batch() };
            frontend::execute("", rows, &mut out)?;
            frontend::sync(&mut out);
            self.send(&out)?;
            out.clear();
            let (mut tag, mut paused) = (String::new(), false);
            self.until_ready(|m| {
                match m {
                    Message::DataRow(b) => {
                        let mut row: Row = Vec::new();
                        let mut ranges = b.ranges();
                        while let Some(r) = ranges.next()? {
                            row.push(r.map(|r| b.buffer_bytes().slice(r)));
                        }
                        sink.push(row);
                    }
                    Message::CommandComplete(b) => tag = b.tag()?.to_string(),
                    Message::PortalSuspended => paused = true,
                    _ => {}
                }
                Ok(())
            })?;
            if !paused {
                return Ok(tag);
            }
            if sink.cut.is_some() {
                return Ok(String::new());
            }
        }
    }

    /// K2's own question: every row, as text. An error in it is K2's, not
    /// the person's SQL's.
    pub fn ask(&mut self, sql: &str, values: &[Option<String>]) -> Result<Vec<Vec<Option<String>>>, Fail> {
        let ours = |f: Fail| match f {
            Fail::Pg(e) if e.code != "57014" => Fail::Net(format!("a question beside your SQL failed: {} ({})", e.message, e.code)),
            f => f,
        };
        self.prepare(sql).map_err(ours)?;
        let mut sink = Sink::new(10_000, 4 << 20, 0, <[u8]>::len);
        self.execute(values, &mut sink, false).map_err(ours)?;
        Ok(sink.rows.iter().map(|r| r.iter().map(|v| v.as_ref().map(|b| text(b))).collect()).collect())
    }

    /// Wait up to `d` from now: to look something up after a run's time ran
    /// out.
    pub fn more_time(&mut self, d: Duration) {
        self.until = Instant::now() + d;
    }

    pub fn close(mut self) {
        let mut out = BytesMut::new();
        frontend::terminate(&mut out);
        let _ = self.send(&out);
    }
}

/// The server's words for a terminal: no control characters (they can hold
/// anything the SQL put in them), cut past `max` characters.
pub fn plain(s: &str, max: usize) -> String {
    let mut out: String = s.chars().map(|c| if c == '\n' || c == '\t' { ' ' } else { c }).filter(|c| !(c.is_control() || super::render::reorders(*c))).take(max + 1).collect();
    if out.chars().count() > max {
        out.pop();
        out.push('…');
    }
    out
}

/// A value's text (UTF-8, as the connection asked for).
pub fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn error_of(fields: postgres_protocol::message::backend::ErrorFields<'_>) -> Result<PgError, Fail> {
    Ok(fields_of(fields)?.1)
}

/// The fields of an error or a notice: its severity, then the rest.
fn fields_of(mut fields: postgres_protocol::message::backend::ErrorFields<'_>) -> Result<(String, PgError), Fail> {
    let (mut severity, mut e) = (String::new(), PgError::default());
    while let Some(f) = fields.next()? {
        let mut v = text(f.value_bytes());
        if let Some((cut, _)) = v.char_indices().nth(FIELD_MAX) {
            v.truncate(cut);
            v.push('…');
        }
        match f.type_() {
            b'S' => severity = v,
            b'C' => e.code = v,
            b'M' => e.message = v,
            b'D' => e.detail = Some(v),
            b'H' => e.hint = Some(v),
            b'P' => e.position = v.parse().ok(),
            b'W' => e.context = Some(v),
            _ => {}
        }
    }
    Ok((severity, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(n: usize) -> Row {
        vec![Some(Bytes::from(vec![b'x'; n])), None]
    }

    /// A server that sends `says` on the first connection, then keeps it
    /// open (`stays`) or closes it. Hands back what comes in on the second:
    /// the request to cancel.
    fn server(says: Vec<u8>, stays: bool) -> (SocketAddr, std::sync::mpsc::Receiver<Vec<u8>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").expect("listen");
        let addr = l.local_addr().expect("addr");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut first, _) = l.accept().expect("the connection");
            // Closing on something unread would reset the connection.
            let _asked = first.read(&mut [0u8; 1024]).expect("the statement");
            first.write_all(&says).expect("say it");
            let kept = stays.then_some(first);
            let (mut second, _) = l.accept().expect("the request to cancel");
            let mut got = vec![0u8; 16];
            second.read_exact(&mut got).expect("sixteen bytes");
            drop((second, kept));
            // Nobody listens where no cancel was wanted.
            let _ = tx.send(got);
        });
        (addr, rx)
    }

    fn conn(addr: SocketAddr, limit: Duration) -> Conn {
        let stream = TcpStream::connect(addr).expect("connect");
        Conn { stream, addr, inbox: BytesMut::new(), backend: Some((7, 9)), until: Instant::now() + limit, gone: Default::default(), state: b'I', notices: Vec::new(), held: None, committing: false }
    }

    /// `CancelRequest` for process 7 with key 9.
    fn is_cancel(b: &[u8]) -> bool {
        b == [0, 0, 0, 16, 4, 210, 22, 46, 0, 0, 0, 7, 0, 0, 0, 9]
    }

    const WAIT: Duration = Duration::from_secs(20);

    #[test]
    fn a_silent_server_is_left_at_the_deadline_and_told_to_stop() {
        let (addr, told) = server(Vec::new(), true);
        let t = Instant::now();
        let r = conn(addr, Duration::from_millis(500)).simple("SELECT 1");
        assert!(matches!(r, Err(Fail::TimedOut)), "{r:?}");
        assert!(t.elapsed() >= Duration::from_millis(500) && t.elapsed() < WAIT, "{:?}", t.elapsed());
        assert!(is_cancel(&told.recv_timeout(WAIT).expect("told")));
    }

    #[test]
    fn a_client_that_left_ends_the_wait_and_the_server_is_told() {
        let (addr, told) = server(Vec::new(), true);
        let mut c = conn(addr, Duration::from_secs(60));
        let (gone, t) = (c.gone.clone(), Instant::now());
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            gone.store(true, Ordering::SeqCst);
        });
        let r = c.simple("SELECT 1");
        assert!(matches!(r, Err(Fail::Gone)) && t.elapsed() < WAIT, "{r:?} after {:?}", t.elapsed());
        assert!(is_cancel(&told.recv_timeout(WAIT).expect("told")));
    }

    #[test]
    fn a_commit_that_is_sent_is_read_to_its_answer_whoever_left() {
        let says = [&b"C"[..], &11u32.to_be_bytes(), b"COMMIT\0", b"Z", &5u32.to_be_bytes(), b"I"].concat();
        let (addr, _told) = server(says, true);
        let mut c = conn(addr, Duration::from_secs(20));
        c.gone.store(true, Ordering::SeqCst);
        let r = c.commit();
        assert!(matches!(r.as_deref(), Ok("COMMIT")), "{r:?}");
        assert!(!c.committing, "what comes after it is stopped as before");
    }

    #[test]
    fn a_message_too_long_is_known_by_its_length_alone() {
        for n in [MAX_MESSAGE as u32 + 1, i32::MAX as u32] {
            let (addr, told) = server([&b"D"[..], &n.to_be_bytes()].concat(), true);
            let mut c = conn(addr, Duration::from_secs(10));
            let r = c.simple("SELECT 1");
            assert!(matches!(r, Err(Fail::TooBig)), "{r:?}");
            assert!(c.inbox.capacity() <= MAX_MESSAGE, "no memory was taken for it: {}", c.inbox.capacity());
            assert!(is_cancel(&told.recv_timeout(WAIT).expect("told")));
        }
    }

    /// A server that doesn't prove it knows the password is not ours.
    #[test]
    fn a_sign_in_the_server_does_not_prove_is_refused() {
        let ok = [b'R', 0, 0, 0, 8, 0, 0, 0, 0];
        let ready = [b'Z', 0, 0, 0, 5, b'I'];
        for says in [[&ok[..], &ready].concat(), ready.to_vec()] {
            let (addr, _told) = server(says, true);
            let mut c = conn(addr, Duration::from_secs(5));
            c.send(b"hello").expect("send");
            let r = c.sign_in("a password");
            assert!(matches!(&r, Err(Fail::Net(why)) if why.contains("prove")), "{r:?}");
        }
    }

    /// `E` with a severity, a code and a message.
    fn error(code: &str, message: &str) -> Vec<u8> {
        let fields = format!("SFATAL\0C{code}\0M{message}\0\0");
        let mut b = vec![b'E'];
        b.extend(u32::try_from(fields.len() + 4).expect("a length").to_be_bytes());
        b.extend(fields.as_bytes());
        b
    }

    #[test]
    fn a_session_the_server_ends_says_why() {
        let (addr, _told) = server(error("57P01", "terminating connection"), false);
        let r = conn(addr, WAIT).simple("COMMIT");
        assert!(matches!(&r, Err(Fail::Pg(e)) if e.code == "57P01"), "{r:?}");
    }

    #[test]
    fn an_error_s_fields_have_a_length() {
        let (addr, _told) = server(error("P0001", &"é".repeat(50_000)), false);
        match conn(addr, WAIT).simple("SELECT 1") {
            Err(Fail::Pg(e)) => assert_eq!(e.message.chars().count(), FIELD_MAX + 1),
            r => panic!("{r:?}"),
        }
    }

    #[test]
    fn a_sink_keeps_up_to_its_rows_and_bytes_and_counts_them_all() {
        let mut s = Sink::new(2, 1000, 0, <[u8]>::len);
        assert_eq!(s.next_batch(), 3, "one past the limit tells whether there is more");
        for _ in 0..2 {
            s.push(row(10));
        }
        assert_eq!((s.rows.len(), s.cut), (2, None), "exactly the limit is not cut");
        s.push(row(10));
        assert_eq!((s.rows.len(), s.total, s.cut), (2, 3, Some(Cut::Rows)));

        let mut s = Sink::new(100, 100, 0, <[u8]>::len);
        s.push(row(50));
        s.push(row(50));
        assert_eq!((s.rows.len(), s.cut), (1, Some(Cut::Bytes)));
        s.push(row(1));
        assert_eq!((s.rows.len(), s.total), (1, 3), "nothing after a cut, even if it would fit");
    }

    #[test]
    fn what_a_row_takes_to_print_counts() {
        let mut s = Sink::new(100, 100, 60, <[u8]>::len);
        s.push(row(1));
        s.push(row(1));
        assert_eq!((s.rows.len(), s.cut), (1, Some(Cut::Bytes)));
    }

    #[test]
    fn the_servers_words_cannot_steer_a_terminal() {
        assert_eq!(plain("a\n\u{1b}[31mb\u{7}", 100), "a [31mb");
        assert_eq!(plain("ééééé", 3), "ééé…");
        assert_eq!(plain("ééé", 3), "ééé", "exactly as long is whole");
        assert_eq!(plain("a\u{202e}b\u{2066}c\u{061c}", 100), "abc", "marks that reorder the text are left out");
    }

    #[test]
    fn a_batch_follows_the_size_of_the_rows() {
        let mut s = Sink::new(100_000, 1 << 20, 0, <[u8]>::len);
        assert_eq!(s.next_batch(), 20);
        s.push(row(100 << 10));
        assert!(s.next_batch() <= 11, "big rows come a few at a time: {}", s.next_batch());
        let mut s = Sink::new(100_000, 16 << 20, 0, <[u8]>::len);
        s.push(row(1));
        assert_eq!(s.next_batch(), 5_000);
    }
}

//! A connection to an App's database whose replies have a most.
//!
//! Every message Postgres sends says its length first. [`ReplyLimit`] reads
//! that length as the bytes pass and hands on only messages within the most.
//! In place of a longer one its reader gets an error, as if the server had
//! sent it ([`is_over`]), and then the connection ends.
//!
//! [`connect`] opens every connection K2 itself makes to Postgres: the SQL
//! doors, migrations and the data doors. A test holds that.

use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::{ready, Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio_postgres::config::{Host, SslMode};
use tokio_postgres::tls::NoTlsStream;
use tokio_postgres::{CancelToken, Client, Config, Connection, Error, NoTls};

/// The most one message may hold where K2 or an agent runs the SQL.
pub const OWN_MOST: usize = 64 << 20;
/// The most one message may hold at the data doors by default: a page of
/// rows is one. An App may raise it up to [`DOOR_CEILING`].
pub const DOOR_MOST: usize = 32 << 20;
/// The most an App may set for the data doors.
pub const DOOR_CEILING: usize = 256 << 20;

/// `program_limit_exceeded`.
const CODE: &str = "54000";
/// The refusal's `routine`: a field no SQL can set.
const ROUTINE: &str = "k2_reply_limit";
/// A message's type and its length.
const HEAD: usize = 5;
const READ: usize = 32 << 10;

/// Is `e` a reply that was over its connection's most?
pub fn is_over(e: &Error) -> bool {
    e.as_db_error().is_some_and(|d| d.routine() == Some(ROUTINE))
}

/// One connection's most, which its user may change between requests (a
/// pool's connection serves Apps with other limits), and whether it
/// refused a reply: then the connection ends and is never used again.
#[derive(Debug)]
pub struct Limit {
    most: AtomicUsize,
    refused: AtomicBool,
}

impl Limit {
    pub fn new(most: usize) -> Arc<Limit> {
        Arc::new(Limit { most: AtomicUsize::new(most), refused: AtomicBool::new(false) })
    }

    /// The most from the next message on.
    pub fn set(&self, most: usize) {
        self.most.store(most, Ordering::SeqCst);
    }

    pub fn most(&self) -> usize {
        self.most.load(Ordering::SeqCst)
    }

    /// Did the connection refuse a reply? It is ending, or has ended.
    pub fn refused(&self) -> bool {
        self.refused.load(Ordering::SeqCst)
    }
}

/// The refusal, as Postgres writes an error.
fn refusal(most: usize) -> Vec<u8> {
    debug_assert!(most >= 1 << 20, "a most under 1 MiB reads as 0 MiB");
    let message = format!("the answer is over {} MiB", most >> 20);
    let mut m = vec![b'E', 0, 0, 0, 0];
    for (field, value) in [(b'S', "ERROR"), (b'V', "ERROR"), (b'C', CODE), (b'M', &message), (b'H', "ask for fewer rows or smaller values"), (b'R', ROUTINE)] {
        m.push(field);
        m.extend_from_slice(value.as_bytes());
        m.push(0);
    }
    m.push(0);
    let len = (m.len() - 1) as u32;
    m[1..HEAD].copy_from_slice(&len.to_be_bytes());
    m
}

/// See the module's words. Writes pass as they are.
pub struct ReplyLimit<S> {
    inner: S,
    limit: Arc<Limit>,
    /// Read from `inner` and not handed on yet: `buf[at..end]`.
    buf: Box<[u8]>,
    at: usize,
    end: usize,
    /// How much of the current message is still to hand on.
    left: usize,
    /// `buf` holds the refusal: the last thing handed on.
    over: bool,
}

impl<S> ReplyLimit<S> {
    fn new(inner: S, limit: Arc<Limit>) -> Self {
        ReplyLimit { inner, limit, buf: vec![0; READ].into(), at: 0, end: 0, left: 0, over: false }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for ReplyLimit<S> {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, out: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let me = self.get_mut();
        let before = out.filled().len();
        while out.remaining() > 0 {
            let have = me.end - me.at;
            let n = me.left.min(have).min(out.remaining());
            if n > 0 {
                out.put_slice(&me.buf[me.at..me.at + n]);
                me.at += n;
                me.left -= n;
                continue;
            }
            if me.over {
                // Handed on whole: the reader has the refusal before the end.
                if out.filled().len() > before {
                    break;
                }
                return Poll::Ready(Err(io::Error::other("a reply was over the most")));
            }
            if me.left == 0 && have >= HEAD {
                let len = u32::from_be_bytes([me.buf[me.at + 1], me.buf[me.at + 2], me.buf[me.at + 3], me.buf[me.at + 4]]) as usize;
                // A length counts itself: less than 4 is no message.
                if len < HEAD - 1 {
                    // What came before it is handed on first.
                    if out.filled().len() > before {
                        break;
                    }
                    return Poll::Ready(Err(io::Error::new(io::ErrorKind::InvalidData, "a message from the server is shorter than its length")));
                }
                let most = me.limit.most();
                if len > most {
                    me.limit.refused.store(true, Ordering::SeqCst);
                    me.buf = refusal(most).into();
                    (me.at, me.end, me.left, me.over) = (0, me.buf.len(), me.buf.len(), true);
                } else {
                    me.left = len + 1;
                }
                continue;
            }
            // What was read is handed on before more is waited for.
            if out.filled().len() > before {
                break;
            }
            me.buf.copy_within(me.at..me.end, 0);
            (me.at, me.end) = (0, have);
            let mut more = ReadBuf::new(&mut me.buf[have..]);
            ready!(Pin::new(&mut me.inner).poll_read(cx, &mut more))?;
            match more.filled().len() {
                // The server's end. A piece of a header goes on as it is.
                0 if have == 0 => break,
                0 => me.left = have,
                n => me.end += n,
            }
        }
        Poll::Ready(Ok(()))
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for ReplyLimit<S> {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, b: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write(cx, b)
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

/// A socket to Postgres, or why there is none: its first use says so, so
/// that it reaches the caller as tokio-postgres's own error.
pub struct Dialed(Result<TcpStream, Option<io::Error>>);

impl Dialed {
    fn on<T>(self: Pin<&mut Self>, f: impl FnOnce(Pin<&mut TcpStream>) -> Poll<io::Result<T>>) -> Poll<io::Result<T>> {
        match &mut self.get_mut().0 {
            Ok(s) => f(Pin::new(s)),
            Err(e) => Poll::Ready(Err(e.take().unwrap_or_else(|| io::ErrorKind::NotConnected.into()))),
        }
    }
}

impl AsyncRead for Dialed {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, out: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        self.on(|s| s.poll_read(cx, out))
    }
}

impl AsyncWrite for Dialed {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, b: &[u8]) -> Poll<io::Result<usize>> {
        self.on(|s| s.poll_write(cx, b))
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.on(|s| s.poll_flush(cx))
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.on(|s| s.poll_shutdown(cx))
    }
}

/// The host and port `cfg` names, within its connect timeout.
async fn dial(cfg: &Config) -> Dialed {
    // These connections have no TLS: one that asks for it ends here.
    if !matches!(cfg.get_ssl_mode(), SslMode::Disable | SslMode::Prefer) {
        return Dialed(Err(Some(io::Error::new(io::ErrorKind::Unsupported, concat!("TLS is asked for, and ", k2_core::product_name!(), "'s connections to Postgres have none")))));
    }
    let port = cfg.get_ports().first().copied().unwrap_or(5432);
    let host = match cfg.get_hosts().first() {
        Some(Host::Tcp(h)) => h.as_str(),
        _ => return Dialed(Err(Some(io::Error::new(io::ErrorKind::InvalidInput, "no host to connect to")))),
    };
    let limit = cfg.get_connect_timeout().copied().unwrap_or(Duration::from_secs(10));
    let dialed = match tokio::time::timeout(limit, TcpStream::connect((host, port))).await {
        Ok(r) => r.and_then(|s| s.set_nodelay(true).map(|()| s)),
        Err(_) => Err(io::Error::new(io::ErrorKind::TimedOut, "connection timed out")),
    };
    Dialed(dialed.map_err(Some))
}

/// The connection's own work, for a task: it ends with the client.
pub type Driver = Connection<ReplyLimit<Dialed>, NoTlsStream>;

/// Connect as `cfg` says; no message of a reply is over `most`.
pub async fn connect(cfg: &Config, most: usize) -> Result<(Client, Driver), Error> {
    connect_with(cfg, Limit::new(most)).await
}

/// [`connect`] with a most its caller may change later.
pub async fn connect_with(cfg: &Config, limit: Arc<Limit>) -> Result<(Client, Driver), Error> {
    cfg.connect_raw(ReplyLimit::new(dial(cfg).await, limit), NoTls).await
}

/// Ask Postgres to stop what the connection of `token` runs. `cfg`: where
/// it was made ([`connect`]).
pub async fn cancel(token: &CancelToken, cfg: &Config) -> Result<(), Error> {
    token.cancel_query_raw(dial(cfg).await, NoTls).await
}

#[cfg(test)]
#[path = "reply_limit_tests.rs"]
mod tests;

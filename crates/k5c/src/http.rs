//! A small blocking HTTP/1.1 client: one request, one connection, no
//! redirects. A failure says whether any of the request may have arrived.

use crate::config::{Config, Url};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

const CONNECT: Duration = Duration::from_secs(10);
/// The longest answer head, and the longest line of a body (the service's
/// output chunks are far smaller).
const HEAD_MAX: u64 = 64 << 10;
const LINE_MAX: u64 = 16 << 20;

pub enum Fail {
    /// A file here couldn't be read for the body.
    Local(String),
    /// No byte of the request went out.
    NotSent(String),
    /// The service may have had the request.
    Lost(String),
}

enum Sock {
    Tcp(TcpStream),
    #[cfg(unix)]
    Unix(std::os::unix::net::UnixStream),
}

impl Sock {
    fn timeouts(&self, d: Duration) -> io::Result<()> {
        match self {
            Sock::Tcp(s) => s.set_read_timeout(Some(d)).and_then(|()| s.set_write_timeout(Some(d))),
            #[cfg(unix)]
            Sock::Unix(s) => s.set_read_timeout(Some(d)).and_then(|()| s.set_write_timeout(Some(d))),
        }
    }
}

/// A signal (Ctrl-C has a handler) isn't a broken connection.
fn again<T>(mut f: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    loop {
        match f() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            r => return r,
        }
    }
}

impl Read for Sock {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        again(|| match self {
            Sock::Tcp(s) => s.read(b),
            #[cfg(unix)]
            Sock::Unix(s) => s.read(b),
        })
    }
}

impl Write for Sock {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        again(|| match self {
            Sock::Tcp(s) => s.write(b),
            #[cfg(unix)]
            Sock::Unix(s) => s.write(b),
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

enum Stream {
    Plain(Sock),
    Tls(Box<StreamOwned<ClientConnection, Sock>>),
}

impl Stream {
    fn timeouts(&self, d: Duration) -> io::Result<()> {
        match self {
            Stream::Plain(s) => s.timeouts(d),
            Stream::Tls(s) => s.sock.timeouts(d),
        }
    }
}

impl Read for Stream {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(s) => s.read(b),
            Stream::Tls(s) => s.read(b),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(s) => s.write(b),
            Stream::Tls(s) => s.write(b),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Stream::Plain(s) => s.flush(),
            Stream::Tls(s) => s.flush(),
        }
    }
}

/// A failure in words a person can act on.
fn words(e: &io::Error) -> String {
    use io::ErrorKind as K;
    if let Some(t) = e.get_ref().and_then(|i| i.downcast_ref::<rustls::Error>()) {
        use rustls::{CertificateError as C, Error as E};
        return match t {
            E::InvalidCertificate(C::UnknownIssuer) => {
                "its certificate isn't from an authority this computer trusts (SSL_CERT_FILE names a private one)".into()
            }
            E::InvalidCertificate(C::NotValidForName | C::NotValidForNameContext { .. }) => {
                "its certificate is for a different name".into()
            }
            E::InvalidCertificate(C::Expired | C::ExpiredContext { .. }) => "its certificate has expired".into(),
            E::InvalidCertificate(_) => "its certificate failed the check".into(),
            _ => "the secure connection couldn't be set up".into(),
        };
    }
    match e.kind() {
        K::TimedOut | K::WouldBlock => "no answer in time".into(),
        K::UnexpectedEof | K::ConnectionReset | K::ConnectionAborted | K::BrokenPipe => "the connection was cut".into(),
        K::ConnectionRefused => "nothing accepts connections there".into(),
        _ => e.to_string(),
    }
}

/// The OS's roots (`SSL_CERT_FILE` and `SSL_CERT_DIR` instead, when set).
fn tls() -> Result<Arc<ClientConfig>, String> {
    static TLS: OnceLock<Result<Arc<ClientConfig>, String>> = OnceLock::new();
    TLS.get_or_init(|| {
        let mut roots = RootCertStore::empty();
        if roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs).0 == 0 {
            return Err("this computer has no root certificates (Debian and Ubuntu: the ca-certificates package)".into());
        }
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut cfg = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .with_root_certificates(roots)
            .with_no_client_auth();
        cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Arc::new(cfg))
    })
    .clone()
}

fn tcp(host: &str, port: u16, loopback_only: bool) -> Result<TcpStream, String> {
    let all = (host, port).to_socket_addrs().map_err(|_| format!("the name {host} doesn't resolve"))?;
    let mut last = format!("{host} has no address k5c may use");
    for a in all.filter(|a| !loopback_only || a.ip().is_loopback()) {
        match TcpStream::connect_timeout(&a, CONNECT) {
            Ok(s) => {
                let _ = s.set_nodelay(true);
                return Ok(s);
            }
            Err(e) => last = words(&e),
        }
    }
    Err(last)
}

fn connect(url: &Url) -> Result<Stream, String> {
    match url {
        Url::Loopback { host, port } => Ok(Stream::Plain(Sock::Tcp(tcp(host, *port, true)?))),
        #[cfg(unix)]
        Url::Unix(p) => std::os::unix::net::UnixStream::connect(p)
            .map(|s| Stream::Plain(Sock::Unix(s)))
            .map_err(|e| words(&e)),
        #[cfg(not(unix))]
        Url::Unix(_) => Err("unix: sockets aren't for Windows".into()),
        Url::Https { host, port } => {
            let name = ServerName::try_from(host.clone()).map_err(|_| "the host isn't a name a certificate can have")?;
            let mut sock = Sock::Tcp(tcp(host, *port, false)?);
            sock.timeouts(CONNECT).map_err(|e| e.to_string())?;
            let mut conn = ClientConnection::new(tls()?, name).map_err(|e| e.to_string())?;
            while conn.is_handshaking() {
                conn.complete_io(&mut sock).map_err(|e| words(&e))?;
            }
            Ok(Stream::Tls(Box::new(StreamOwned::new(conn, sock))))
        }
    }
}

/// Writes a body of a length known before.
pub type BodyWriter<'a> = &'a mut dyn FnMut(&mut dyn Write) -> io::Result<()>;

pub enum Send<'a> {
    Nothing,
    Json(String),
    Tar(u64, BodyWriter<'a>),
}

pub struct Answer {
    pub status: u16,
    pub body: Body,
}

/// One request. `quiet` is how long the service may say nothing.
pub fn request(cfg: &Config, method: &str, path: &str, send: Send, quiet: Duration) -> Result<Answer, Fail> {
    let stream = connect(&cfg.url).map_err(Fail::NotSent)?;
    stream.timeouts(quiet).map_err(|e| Fail::NotSent(e.to_string()))?;
    let host = match &cfg.url {
        Url::Https { host, port: 443 } => bracketed(host),
        Url::Https { host, port } | Url::Loopback { host, port } => format!("{}:{port}", bracketed(host)),
        Url::Unix(_) => "localhost".into(),
    };
    // Room for it all from the start: a string that grows leaves copies.
    let mut head = String::with_capacity(1024 + path.len() + host.len());
    head.push_str(&format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: "));
    cfg.token.bearer_to(&mut head);
    head.push_str(&format!("\r\nUser-Agent: k5c/{}\r\nConnection: close\r\n", env!("CARGO_PKG_VERSION")));
    match &send {
        Send::Nothing if method == "GET" => {}
        Send::Nothing => head.push_str("Content-Length: 0\r\n"),
        Send::Json(s) => head.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", s.len())),
        Send::Tar(n, _) => head.push_str(&format!("Content-Type: application/x-tar\r\nContent-Length: {n}\r\n")),
    }
    head.push_str("\r\n");
    let mut w = BufWriter::with_capacity(64 << 10, stream);
    // The head goes straight out, so the buffer never holds the token; then
    // it's wiped.
    let sent = w.get_mut().write_all(head.as_bytes());
    crate::config::wipe(&mut head);
    let sent = sent.and_then(|()| match send {
        Send::Nothing => Ok(()),
        Send::Json(s) => w.write_all(s.as_bytes()),
        Send::Tar(_, f) => f(&mut w),
    });
    let sent = sent.and_then(|()| w.flush());
    if let Some(h) = sent.as_ref().err().and_then(|e| e.get_ref()).and_then(|i| i.downcast_ref::<crate::push::Here>()) {
        return Err(Fail::Local(h.0.clone()));
    }
    // Not flushed again: what's left unsent after a failure stays unsent.
    let stream = w.into_parts().0;
    if sent.is_err() {
        let _ = stream.timeouts(Duration::from_secs(5));
    }
    let mut r = BufReader::new(stream);
    // A service that refuses an upload may answer before the whole of it.
    match (read_head(&mut r), sent) {
        (Ok((status, framing)), _) => Ok(Answer { status, body: Body { r, framing } }),
        (Err(_), Err(e)) | (Err(e), Ok(())) => Err(Fail::Lost(words(&e))),
    }
}

fn bracketed(host: &str) -> String {
    if host.contains(':') { format!("[{host}]") } else { host.to_string() }
}

enum Framing {
    Length(u64),
    Chunked { left: u64, first: bool },
    Close,
    Done,
}

pub struct Body {
    r: BufReader<Stream>,
    framing: Framing,
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_string())
}

fn cut() -> io::Error {
    io::ErrorKind::UnexpectedEof.into()
}

/// A line of the protocol, without its end.
fn head_line(r: &mut impl BufRead, left: &mut u64) -> io::Result<String> {
    let mut b = Vec::new();
    *left -= r.by_ref().take(*left).read_until(b'\n', &mut b)? as u64;
    if b.pop() != Some(b'\n') {
        return Err(if *left == 0 { bad("an answer head that is too long") } else { cut() });
    }
    if b.last() == Some(&b'\r') {
        b.pop();
    }
    String::from_utf8(b).map_err(|_| bad("an answer head that isn't text"))
}

fn read_head(r: &mut impl BufRead) -> io::Result<(u16, Framing)> {
    let mut left = HEAD_MAX;
    loop {
        let line = head_line(r, &mut left)?;
        let status: u16 = line
            .strip_prefix("HTTP/1.")
            .and_then(|l| l.split(' ').nth(1))
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| bad("an answer that isn't HTTP"))?;
        let mut framing = Framing::Close;
        loop {
            let line = head_line(r, &mut left)?;
            let Some((k, v)) = line.split_once(':') else {
                if line.is_empty() {
                    break;
                }
                return Err(bad("an answer head that isn't HTTP"));
            };
            let v = v.trim();
            if k.eq_ignore_ascii_case("transfer-encoding") {
                if !v.eq_ignore_ascii_case("chunked") {
                    return Err(bad("an answer in a coding k5c doesn't read"));
                }
                framing = Framing::Chunked { left: 0, first: true };
            } else if k.eq_ignore_ascii_case("content-length") && !matches!(framing, Framing::Chunked { .. }) {
                framing = Framing::Length(v.parse().map_err(|_| bad("an answer length that isn't a number"))?);
            }
        }
        // 100 Continue and the like come before the answer.
        if !(100..200).contains(&status) {
            return Ok((status, if matches!(status, 204 | 304) { Framing::Done } else { framing }));
        }
    }
}

impl Read for Body {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        if b.is_empty() {
            return Ok(0);
        }
        loop {
            let want = match &mut self.framing {
                Framing::Done => return Ok(0),
                Framing::Close => return self.r.read(b),
                Framing::Length(0) => {
                    self.framing = Framing::Done;
                    continue;
                }
                Framing::Length(n) => *n,
                Framing::Chunked { left: 0, first } => {
                    let mut max = HEAD_MAX;
                    // The end of the chunk before.
                    if !std::mem::take(first) && !head_line(&mut self.r, &mut max)?.is_empty() {
                        return Err(bad("a broken chunk"));
                    }
                    let size = head_line(&mut self.r, &mut max)?;
                    let size = size.split(';').next().unwrap_or("").trim();
                    let n = u64::from_str_radix(size, 16).map_err(|_| bad("a broken chunk"))?;
                    if n == 0 {
                        while !head_line(&mut self.r, &mut max)?.is_empty() {}
                        self.framing = Framing::Done;
                    } else {
                        self.framing = Framing::Chunked { left: n, first: false };
                    }
                    continue;
                }
                Framing::Chunked { left, .. } => *left,
            };
            let max = b.len().min(usize::try_from(want).unwrap_or(usize::MAX));
            let n = self.r.read(&mut b[..max])?;
            if n == 0 {
                return Err(cut());
            }
            if let Framing::Length(left) | Framing::Chunked { left, .. } = &mut self.framing {
                *left -= n as u64;
            }
            return Ok(n);
        }
    }
}

/// A body read line by line (NDJSON).
pub struct Lines(BufReader<Body>);

impl Lines {
    pub fn new(b: Body) -> Lines {
        Lines(BufReader::new(b))
    }

    /// The next whole line, or `None` at the end. A line that was cut is an
    /// error, never half an answer: `Lost`, worth trying again. A line
    /// longer than any the service sends is `Local`: it would come again.
    pub fn next(&mut self) -> Result<Option<Vec<u8>>, Fail> {
        let mut b = Vec::new();
        self.0.by_ref().take(LINE_MAX).read_until(b'\n', &mut b).map_err(|e| Fail::Lost(words(&e)))?;
        match b.pop() {
            Some(b'\n') => Ok(Some(b)),
            None => Ok(None),
            Some(_) if b.len() as u64 + 1 >= LINE_MAX => {
                Err(Fail::Local(format!("the service sent a line longer than {} MiB (is this k5c too old?)", LINE_MAX >> 20)))
            }
            Some(_) => Err(Fail::Lost("the connection was cut".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(s: &str) -> io::Result<(u16, Framing)> {
        read_head(&mut BufReader::new(s.as_bytes()))
    }

    #[test]
    fn answer_heads() {
        assert!(matches!(head("HTTP/1.1 200 OK\r\ncontent-length: 5\r\n\r\n"), Ok((200, Framing::Length(5)))));
        assert!(matches!(head("HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 201 \r\n\r\n"), Ok((201, Framing::Close))));
        // Chunked wins over a length, whichever comes first (RFC 9112 §6.3).
        for h in ["Transfer-Encoding: chunked\r\nContent-Length: 5", "Content-Length: 5\r\nTransfer-Encoding: chunked"] {
            assert!(matches!(head(&format!("HTTP/1.1 200 OK\r\n{h}\r\n\r\n")), Ok((200, Framing::Chunked { .. }))));
        }
        for bad in ["", "SSH-2.0-x\r\n\r\n", "HTTP/1.1 200 OK\r\nContent-Le", "HTTP/1.1 200 OK\r\nno colon\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: -1\r\n\r\n", "HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip\r\n\r\n"] {
            assert!(head(bad).is_err(), "{bad:?} must be refused");
        }
        assert!(head(&format!("HTTP/1.1 200 OK\r\nx: {}\r\n\r\n", "y".repeat(HEAD_MAX as usize))).is_err());
    }
}

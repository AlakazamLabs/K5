//! HTTP/1.1 over the session's Unix socket, one request per connection,
//! written by hand (no HTTP crate).
//!
//! - `Content-Length` framing both ways.
//! - **The request is written and the socket stays fully open: never a
//!   half-close.** The daemon treats a caller that hung up as gone and may
//!   never answer it (`cell_server.rs` checks for a hang-up before it
//!   serves, and again while a poll is held).
//! - The reply is read up to its `Content-Length`, within one deadline.
//!
//! Errors never quote the request: its head carries the link secret.

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

/// The most bytes of a reply's head.
const MAX_HEAD: usize = 64 * 1024;
/// The most bytes of a reply's body (the socket's own cap is 4 MiB).
const MAX_BODY: usize = 8 * 1024 * 1024;

/// One reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Why no reply came.
#[derive(Debug)]
pub enum HttpError {
    /// The socket could not be reached (the daemon is down, or the socket
    /// is gone).
    Connect(io::Error),
    /// The deadline passed before the whole reply arrived.
    Timeout,
    /// The connection broke, or the reply was not HTTP.
    Broken(String),
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HttpError::Connect(e) => write!(f, "cannot reach the session socket ({})", e.kind()),
            HttpError::Timeout => f.write_str("no answer in time"),
            HttpError::Broken(why) => write!(f, "the connection broke ({why})"),
        }
    }
}

/// Send one request and read its reply within `timeout`.
pub fn request(
    sock: &Path,
    method: &str,
    target: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    timeout: Duration,
) -> Result<Response, HttpError> {
    let deadline = Instant::now() + timeout;
    let mut stream = UnixStream::connect(sock).map_err(HttpError::Connect)?;
    stream.set_write_timeout(Some(timeout)).map_err(|e| HttpError::Broken(e.kind().to_string()))?;
    let mut head = format!(
        "{method} {target} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        head.push_str(k);
        head.push_str(": ");
        head.push_str(v);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    let mut out = head.into_bytes();
    out.extend_from_slice(body);
    stream.write_all(&out).map_err(|e| io_error(&e))?;
    stream.flush().map_err(|e| io_error(&e))?;
    // No shutdown(Write) here, ever: see the module notes.
    read_reply(&mut stream, deadline)
}

fn io_error(e: &io::Error) -> HttpError {
    match e.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => HttpError::Timeout,
        k => HttpError::Broken(k.to_string()),
    }
}

fn read_reply(stream: &mut UnixStream, deadline: Instant) -> Result<Response, HttpError> {
    let mut buf: Vec<u8> = Vec::with_capacity(4096);
    let mut chunk = [0u8; 16 * 1024];
    let mut head_end: Option<usize> = None;
    let mut want: Option<usize> = None;
    let mut status = 0u16;
    loop {
        if let (Some(end), Some(len)) = (head_end, want) {
            if buf.len() >= end + len {
                buf.truncate(end + len);
                return Ok(Response { status, body: buf.split_off(end) });
            }
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(HttpError::Timeout);
        }
        stream.set_read_timeout(Some(left)).map_err(|e| HttpError::Broken(e.kind().to_string()))?;
        let n = match stream.read(&mut chunk) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(io_error(&e)),
        };
        if n == 0 {
            return Err(HttpError::Broken("closed before the whole reply".into()));
        }
        buf.extend_from_slice(&chunk[..n]);
        if head_end.is_none() {
            if let Some(pos) = find(&buf, b"\r\n\r\n") {
                let (s, len) = parse_head(&buf[..pos])?;
                if len > MAX_BODY {
                    return Err(HttpError::Broken("reply body over its limit".into()));
                }
                status = s;
                head_end = Some(pos + 4);
                want = Some(len);
            } else if buf.len() > MAX_HEAD {
                return Err(HttpError::Broken("reply head over its limit".into()));
            }
        }
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// The status and `Content-Length` of a reply head (no length: 0).
fn parse_head(head: &[u8]) -> Result<(u16, usize), HttpError> {
    let text = std::str::from_utf8(head).map_err(|_| HttpError::Broken("reply head is not text".into()))?;
    let mut lines = text.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let mut parts = status_line.split_whitespace();
    let proto = parts.next().unwrap_or("");
    if !proto.starts_with("HTTP/1.") {
        return Err(HttpError::Broken("not an HTTP reply".into()));
    }
    let status = parts
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| HttpError::Broken("no status".into()))?;
    let mut len = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                len = v.trim().parse().map_err(|_| HttpError::Broken("bad Content-Length".into()))?;
            }
        }
    }
    Ok((status, len))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    fn tmp_sock(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("k5a-http-{}-{name}.sock", std::process::id()));
        let _ = std::fs::remove_file(&p);
        p
    }

    /// The server reads the whole request while the client keeps its side
    /// open (a half-close would show as a read of 0 before the body ends),
    /// then answers in two pieces.
    #[test]
    fn a_request_never_half_closes_and_the_reply_is_read_to_its_length() {
        let p = tmp_sock("full");
        let l = UnixListener::bind(&p).unwrap();
        let server = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut got = Vec::new();
            let mut b = [0u8; 1024];
            while !got.windows(4).any(|w| w == b"\r\n\r\n") || !got.ends_with(b"{\"a\":1}") {
                let n = s.read(&mut b).unwrap();
                assert!(n > 0, "the client half-closed");
                got.extend_from_slice(&b[..n]);
            }
            // The client's side is still open: a short read times out, not 0.
            s.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
            let r = s.read(&mut b);
            assert!(r.is_err(), "expected no more bytes and no EOF, got {r:?}");
            let text = String::from_utf8(got).unwrap();
            assert!(text.contains("X-Test: yes\r\n"));
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\nhello").unwrap();
            std::thread::sleep(Duration::from_millis(50));
            s.write_all(b" world").unwrap();
            std::thread::sleep(Duration::from_millis(200));
        });
        let r = request(&p, "POST", "/x", &[("X-Test", "yes")], b"{\"a\":1}", Duration::from_secs(5)).unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.body, b"hello world");
        server.join().unwrap();
    }

    #[test]
    fn a_silent_server_times_out_and_a_missing_socket_is_a_connect_error() {
        let p = tmp_sock("silent");
        let l = UnixListener::bind(&p).unwrap();
        let hold = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            std::thread::sleep(Duration::from_millis(600));
            drop(s);
        });
        let t = Instant::now();
        let e = request(&p, "GET", "/x", &[], b"", Duration::from_millis(200)).unwrap_err();
        assert!(matches!(e, HttpError::Timeout), "{e:?}");
        assert!(t.elapsed() < Duration::from_millis(550));
        hold.join().unwrap();
        let gone = tmp_sock("gone");
        assert!(matches!(request(&gone, "GET", "/x", &[], b"", Duration::from_secs(1)), Err(HttpError::Connect(_))));
    }
}

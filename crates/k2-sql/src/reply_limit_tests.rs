use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;

/// Hands out `bytes` in pieces of at most `piece`, then ends.
struct Pieces {
    bytes: VecDeque<u8>,
    piece: usize,
    read: Arc<AtomicUsize>,
}

impl AsyncRead for Pieces {
    fn poll_read(mut self: Pin<&mut Self>, _: &mut Context<'_>, out: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let n = self.piece.min(out.remaining()).min(self.bytes.len());
        let b: Vec<u8> = self.bytes.drain(..n).collect();
        out.put_slice(&b);
        self.read.fetch_add(n, Ordering::SeqCst);
        Poll::Ready(Ok(()))
    }
}

/// A message whose length field says `len`, with all of its bytes.
fn message(kind: u8, len: usize) -> Vec<u8> {
    let mut m = vec![kind];
    m.extend_from_slice(&(len as u32).to_be_bytes());
    m.extend((0..len - 4).map(|i| i as u8));
    m
}

/// What comes through for `bytes`, how it ends, and how much was read.
async fn through(bytes: &[u8], most: usize, piece: usize, ask: usize) -> (Vec<u8>, Option<String>, usize) {
    let read = Arc::new(AtomicUsize::new(0));
    let mut r = ReplyLimit::new(Pieces { bytes: bytes.iter().copied().collect(), piece, read: read.clone() }, Limit::new(most));
    let (mut all, mut buf) = (Vec::new(), vec![0; ask]);
    let end = loop {
        match r.read(&mut buf).await {
            Ok(0) => break None,
            Ok(n) => all.extend_from_slice(&buf[..n]),
            Err(e) => break Some(e.to_string()),
        }
    };
    (all, end, read.load(Ordering::SeqCst))
}

#[tokio::test]
async fn messages_within_the_most_pass_as_they_are() {
    let most = 100_000;
    let mut all = Vec::new();
    for len in [4, 5, 9, 4, 4_000, READ - 6, READ - 5, READ - 4, READ, most, 4, 77] {
        all.extend(message(b'D', len));
    }
    for piece in [1, 2, 3, 4, 5, 7, 4096, READ, usize::MAX] {
        for ask in [1, 6, 8192, 1 << 20] {
            assert!(through(&all, most, piece, ask).await == (all.clone(), None, all.len()), "pieces of {piece}, asked for {ask}");
        }
    }
    // The server's end in the middle of a header or a message isn't changed.
    for cut in [1, 4, 5, 6, 20] {
        let part = &message(b'D', 30)[..cut];
        assert_eq!(through(part, most, 3, 64).await, (part.to_vec(), None, cut));
    }
}

#[tokio::test]
async fn a_reply_over_the_limit_is_refused_by_its_header() {
    let most = 2 << 20;
    for before in [vec![], message(b'T', 40), message(b'D', most)] {
        let all = [before.clone(), message(b'D', most + 1), message(b'Z', 5)].concat();
        for piece in [1, 3, 5, 1000, usize::MAX] {
            let (got, end, read) = through(&all, most, piece, 8192).await;
            assert!(got == [before.clone(), refusal(most)].concat(), "pieces of {piece}: what was before it is whole, then the refusal");
            assert_eq!(end.as_deref(), Some("a reply was over the most"));
            assert!(read <= before.len() + HEAD + READ, "pieces of {piece}: {read} read");
        }
    }
}

#[tokio::test]
async fn a_length_shorter_than_itself_ends_the_connection() {
    for len in [0, 3] {
        let bad = [message(b'D', 9), vec![b'D', 0, 0, 0, len]].concat();
        let (got, end, _) = through(&bad, 1 << 20, 4096, 8192).await;
        assert_eq!(got, message(b'D', 9), "what came before it passes");
        assert_eq!(end.as_deref(), Some("a message from the server is shorter than its length"), "{len}");
    }
}

#[tokio::test]
async fn a_changed_most_holds_from_the_next_message() {
    let read = Arc::new(AtomicUsize::new(0));
    let all = [message(b'D', 3 << 20), message(b'D', 3 << 20)].concat();
    let limit = Limit::new(4 << 20);
    let mut r = ReplyLimit::new(Pieces { bytes: all.iter().copied().collect(), piece: usize::MAX, read }, limit.clone());
    let mut first = vec![0; (3 << 20) + 1];
    r.read_exact(&mut first[..HEAD]).await.expect("the first header");
    limit.set(2 << 20);
    r.read_exact(&mut first[HEAD..]).await.expect("the first message, read under the old most");
    let mut rest = Vec::new();
    let e = r.read_to_end(&mut rest).await.expect_err("the second is over the new most");
    assert_eq!(e.to_string(), "a reply was over the most");
    assert_eq!(rest, refusal(2 << 20));
    assert!(limit.refused());
}

/// A server that takes any login and answers each query with the next of `replies`.
async fn server(replies: Vec<Vec<u8>>) -> Config {
    let l = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let mut cfg = Config::new();
    cfg.host("127.0.0.1").port(l.local_addr().expect("its address").port()).user("u");
    tokio::spawn(async move {
        let (mut s, _) = l.accept().await.expect("a connection");
        let len = s.read_u32().await.expect("the startup's length") as usize;
        s.read_exact(&mut vec![0; len - 4]).await.expect("the startup");
        s.write_all(b"R\0\0\0\x08\0\0\0\0K\0\0\0\x0c\0\0\0\x01\0\0\0\x02Z\0\0\0\x05I").await.expect("the login's answer");
        for r in replies {
            s.read_u8().await.expect("a query");
            let len = s.read_u32().await.expect("its length") as usize;
            s.read_exact(&mut vec![0; len - 4]).await.expect("its text");
            // The client may be gone before the last byte.
            let _ = s.write_all(&r).await;
        }
        let _ = s.read(&mut [0; 16]).await;
    });
    cfg
}

#[tokio::test]
async fn the_caller_reads_it_as_postgres_s_own_error_and_the_connection_ends() {
    let done = b"C\0\0\0\x0dSELECT 1\0Z\0\0\0\x05I".to_vec();
    let cfg = server(vec![done, message(b'D', (8 << 20) + 1)]).await;
    let (client, driver) = connect(&cfg, 8 << 20).await.expect("connects");
    let task = tokio::spawn(driver);
    client.simple_query("SELECT 1").await.expect("a reply within the most");
    let e = client.simple_query("SELECT 2").await.expect_err("one over it");
    let d = e.as_db_error().expect("a database error");
    assert!(is_over(&e));
    assert_eq!((d.code().code(), d.message(), d.hint()), ("54000", "the answer is over 8 MiB", Some("ask for fewer rows or smaller values")));
    assert!(task.await.expect("the driver").is_err());
    assert!(client.is_closed());
}

#[tokio::test]
async fn an_error_with_the_same_words_is_the_servers() {
    // As long as K2's own, so that its header stays right.
    let other = "exec_stmt_rais";
    assert_eq!(other.len(), ROUTINE.len());
    let own = refusal(8 << 20);
    let at = own.windows(ROUTINE.len()).position(|w| w == ROUTINE.as_bytes()).expect("its routine");
    let own = [&own[..at], other.as_bytes(), &own[at + other.len()..], b"Z\0\0\0\x05I"].concat();
    let cfg = server(vec![own]).await;
    let (client, driver) = connect(&cfg, 8 << 20).await.expect("connects");
    tokio::spawn(driver);
    let e = client.simple_query("SELECT 1").await.expect_err("an error");
    assert_eq!(e.as_db_error().map(|d| d.message()), Some("the answer is over 8 MiB"));
    assert!(!is_over(&e));
}

#[tokio::test]
async fn no_server_is_an_error_that_says_why() {
    let l = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let port = l.local_addr().expect("its address").port();
    drop(l);
    let mut cfg = Config::new();
    cfg.host("127.0.0.1").port(port).user("u");
    // tokio-postgres says why in the error's source.
    let why = |e: Error| std::error::Error::source(&e).map(ToString::to_string).unwrap_or_default();
    let e = why(connect(&cfg, OWN_MOST).await.err().expect("nobody listens"));
    assert!(e.contains("refused"), "{e}");
    let e = why(connect(&Config::new(), OWN_MOST).await.err().expect("nowhere to go"));
    assert!(e.contains("no host to connect to"), "{e}");
    // TLS asked for: refused before anything is dialed.
    let l = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    cfg.port(l.local_addr().expect("its address").port()).ssl_mode(tokio_postgres::config::SslMode::Require);
    let e = why(connect(&cfg, OWN_MOST).await.err().expect("TLS asked for"));
    assert!(e.contains("TLS is asked for"), "{e}");
    let nobody = tokio::time::timeout(std::time::Duration::from_millis(200), l.accept()).await;
    assert!(nobody.is_err(), "nothing dialed");
}

/// Outside tests, K2 opens its Postgres connections in this module alone.
#[test]
fn every_connection_has_a_most() {
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("crates");
    let mut dirs: Vec<_> = std::fs::read_dir(crates).expect("the crates").map(|e| e.expect("a crate").path().join("src")).filter(|p| p.is_dir()).collect();
    assert!(dirs.len() > 20, "{} crates", dirs.len());
    let (mut files, mut found) = (0, Vec::new());
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).unwrap_or_else(|e| panic!("{}: {e}", d.display())) {
            let p = e.expect("an entry").path();
            let name = p.file_name().expect("a name").to_string_lossy().into_owned();
            if p.is_dir() {
                dirs.push(p);
            } else if name.ends_with(".rs") && !name.contains("real_pg") && !name.contains("test") && !["storage_oracle.rs", "reply_limit.rs"].contains(&name.as_str()) {
                files += 1;
                let text = std::fs::read_to_string(&p).expect("a source file");
                for (i, l) in text.lines().enumerate() {
                    if ["connect(NoTls", "connect(tokio_postgres::NoTls", "tokio_postgres::connect(", "postgres::Client::connect(", "Manager::from_config(", "Manager::from_connect(", "deadpool_postgres::Manager", "cancel_query(", "connect_raw("].iter().any(|c| l.contains(c)) {
                        found.push(format!("{}:{}: {}", p.display(), i + 1, l.trim()));
                    }
                }
            }
        }
    }
    assert!(files > 1000, "{files} files read");
    assert!(found.is_empty(), "use reply_limit::connect:\n{}", found.join("\n"));
}

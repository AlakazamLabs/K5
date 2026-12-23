//! `POST /cli/db/sql`'s door (`k2 db query`): its body has a limit, and the
//! statement stops when whoever asked goes away.

use tokio::net::TcpStream;

use k2_sql::db_query::client::{self, Client};

/// The body, at most [`k2_sql::db_query::MAX_BODY`] bytes; a longer one is
/// answered 413, and the caller closes the connection.
pub(crate) async fn body_or_answer(stream: &mut TcpStream, buf: &mut [u8]) -> Option<Vec<u8>> {
    super::query_body::read_up_to(stream, buf, k2_sql::db_query::MAX_BODY).await
}

/// Run `work`, the route's handler, off the runtime while `stream` is
/// watched. A client that closes its connection stops the statement, and
/// nothing of it is saved, unless its COMMIT was sent: that goes to its end.
/// Only one that saved something is a change in the agent's activity list,
/// and one that may have: the list says so.
pub(crate) async fn run<R, F>(stream: &TcpStream, work: F) -> Result<R, tokio::task::JoinError>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    let who = Client::default();
    let theirs = who.clone();
    let mut job = crate::rt::spawn_blocking(move || client::with(&theirs, work));
    let done = tokio::select! {
        r = &mut job => r,
        () = closed(stream) => {
            who.leave();
            job.await
        }
    };
    if who.maybe_saved() {
        crate::agent_activity::answered_unknown(k2_sql::db_query::MAY_BE_SAVED);
    } else if !who.saved() {
        crate::agent_activity::reset();
    }
    done
}

/// Returns once the client has closed its connection. Its next request may
/// have come already; behind that a close isn't seen by reading, so the
/// socket is asked.
async fn closed(stream: &TcpStream) {
    if matches!(stream.peek(&mut [0u8; 1]).await, Ok(n) if n > 0) {
        #[cfg(unix)]
        while !peer_closed(stream) {
            tokio::time::sleep(LOOK).await;
        }
        #[cfg(not(unix))]
        std::future::pending::<()>().await;
    }
}

#[cfg(unix)]
const LOOK: std::time::Duration = std::time::Duration::from_millis(200);

/// Has the other end closed, whatever is still to be read from it?
#[cfg(unix)]
fn peer_closed(stream: &TcpStream) -> bool {
    #[cfg(target_os = "linux")]
    const CLOSED: libc::c_short = libc::POLLRDHUP | libc::POLLHUP;
    #[cfg(not(target_os = "linux"))]
    const CLOSED: libc::c_short = libc::POLLHUP;
    let fd = std::os::fd::AsRawFd::as_raw_fd(stream);
    let mut p = libc::pollfd { fd, events: libc::POLLIN | CLOSED, revents: 0 };
    // SAFETY: one valid pollfd for a socket the caller holds; no wait.
    unsafe { libc::poll(&mut p, 1, 0) > 0 && p.revents & CLOSED != 0 }
}

/// Is this request (its head) a query, for a session's own socket that hands
/// it on?
#[cfg(unix)]
pub(crate) fn is_query(head: &str) -> bool {
    let target = head.split_whitespace().nth(1).unwrap_or_default();
    target.split('?').next() == Some(k2_sql::db_query::ROUTE)
}

/// Returns once the other end of this socket has closed. A look at a time:
/// the socket is written to meanwhile.
#[cfg(unix)]
pub(crate) async fn hung_up(fd: std::os::fd::RawFd) {
    while !crate::cell_server::peer_hung_up(&fd) {
        tokio::time::sleep(LOOK).await;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use tokio::io::AsyncWriteExt;

    use super::*;

    async fn pair() -> (TcpStream, TcpStream) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("listen");
        let client = TcpStream::connect(l.local_addr().expect("addr")).await.expect("connect");
        (client, l.accept().await.expect("accept").0)
    }

    /// A handler: says that it runs, then waits up to `most` for its client
    /// to leave.
    fn waiting(most: Duration) -> (impl FnOnce() -> &'static str + Send + 'static, mpsc::Receiver<()>) {
        let (on, runs) = mpsc::channel();
        let work = move || {
            let (gone, until) = (client::gone(), Instant::now() + most);
            on.send(()).expect("the test is there");
            while Instant::now() < until {
                if gone.load(Ordering::SeqCst) {
                    return "its client left";
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            "its client stayed"
        };
        (work, runs)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_client_that_closes_is_noticed_and_one_that_waits_or_writes_is_not() {
        for (what, leaves) in [("closes", true), ("waits", false), ("writes", false), ("writes and closes", cfg!(unix))] {
            let (mut client, server) = pair().await;
            if what.starts_with("writes") {
                client.write_all(b"GET / HTTP/1.1\r\n").await.expect("write");
            }
            let stays = (!leaves).then_some(client);
            let seen = tokio::time::timeout(Duration::from_millis(1500), closed(&server)).await.is_ok();
            assert_eq!(seen, leaves, "a client that {what}");
            drop(stays);
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_handler_hears_that_its_client_left_and_its_answer_still_comes() {
        for (leaves, most, says) in [(true, Duration::from_secs(20), "its client left"), (false, Duration::from_millis(400), "its client stayed")] {
            let (client, server) = pair().await;
            let (work, runs) = waiting(most);
            let job = tokio::spawn(async move { run(&server, work).await });
            tokio::task::spawn_blocking(move || runs.recv_timeout(Duration::from_secs(20)).expect("it runs")).await.expect("join");
            let stays = (!leaves).then_some(client);
            assert_eq!(job.await.expect("join").expect("ran"), says);
            drop(stays);
        }
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_session_s_socket_sees_its_client_close() {
        use std::os::fd::AsRawFd;
        let (client, server) = tokio::net::UnixStream::pair().expect("a pair");
        let look = |ms| tokio::time::timeout(Duration::from_millis(ms), hung_up(server.as_raw_fd()));
        assert!(look(500).await.is_err(), "it waits for its answer");
        drop(client);
        assert!(look(5_000).await.is_ok(), "it closed");
    }

    #[cfg(unix)]
    #[test]
    fn a_query_is_known_by_its_path() {
        assert!(is_query("POST /cli/db/sql HTTP/1.1\r\nHost: x"));
        assert!(is_query("POST /cli/db/sql?x=1 HTTP/1.1"));
        assert!(!is_query("POST /cli/db/sqlx HTTP/1.1") && !is_query("GET /cli/db/query HTTP/1.1") && !is_query(""));
    }
}

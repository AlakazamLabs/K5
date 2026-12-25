//! Reads that end at their limit.
//!
//! A socket's own read limit (`SO_RCVTIMEO`, std's `set_read_timeout`) is
//! kept by the kernel's coarse timers: on Linux a read of 30 s ends up to
//! 2 s late. `poll` ends within milliseconds. So on Unix a read here
//! first waits with `poll` for the limit the socket has, then reads. The
//! limit stays where it was, on the socket, and stays a limit for one
//! read; a read that runs out of time fails as the socket's own does
//! (`EAGAIN`, [`io::ErrorKind::WouldBlock`]).
//!
//! Windows reads under the socket's own limit.

use std::io::{self, Read};
use std::net::TcpStream;
#[cfg(unix)]
use std::os::fd::{AsRawFd, RawFd};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(unix)]
use std::time::{Duration, Instant};

/// One read from `s`, within its read limit.
pub(super) fn read_tcp(mut s: &TcpStream, buf: &mut [u8]) -> io::Result<usize> {
    #[cfg(unix)]
    until_readable(s.as_raw_fd(), s.read_timeout())?;
    s.read(buf)
}

/// One read from `s`, within its read limit.
#[cfg(unix)]
pub(super) fn read_unix(mut s: &UnixStream, buf: &mut [u8]) -> io::Result<usize> {
    until_readable(s.as_raw_fd(), s.read_timeout())?;
    s.read(buf)
}

/// Waits until a read on `fd` has something to say: bytes, the end of the
/// stream or an error. `EAGAIN` once `limit` is over. With no limit, or
/// one that can't be read, it returns at once: the read itself waits.
#[cfg(unix)]
fn until_readable(fd: RawFd, limit: io::Result<Option<Duration>>) -> io::Result<()> {
    let Ok(Some(limit)) = limit else {
        return Ok(());
    };
    let Some(end) = Instant::now().checked_add(limit) else {
        return Ok(());
    };
    loop {
        let left = end.saturating_duration_since(Instant::now());
        let mut p = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one pollfd, valid for the whole call.
        let n = unsafe { libc::poll(&mut p, 1, millis(left)) };
        if n > 0 {
            return Ok(());
        }
        if n < 0 {
            // A signal: on with the time that is left. Anything else: the
            // read itself says what is wrong, under the socket's limit.
            if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return Ok(());
            }
        }
        if Instant::now() >= end {
            return Err(io::Error::from_raw_os_error(libc::EAGAIN));
        }
    }
}

/// `d` for `poll`: whole milliseconds, rounded up, so that a wait never
/// ends early and a tiny one isn't 0. Never negative (that is "no limit").
#[cfg(unix)]
fn millis(d: Duration) -> libc::c_int {
    libc::c_int::try_from(d.as_nanos().div_ceil(1_000_000)).unwrap_or(libc::c_int::MAX)
}

#[cfg(all(test, unix))]
pub(super) mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;

    /// Long enough that the socket's own limit is seen to be late: its
    /// timer has steps of 256 ms (a kernel at 250 Hz) or 512 ms (1000 Hz)
    /// there, so of many waits half end more than 100 ms late.
    const LIMIT: Duration = Duration::from_secs(5);

    /// How late the middle one of the waits may end. The middle one, so
    /// that a busy machine that holds up a few of them says nothing.
    const LATE: Duration = Duration::from_millis(50);

    /// Runs `wait` 16 times side by side, begun 32 ms apart (all over one
    /// step of the kernel's timer), each on what `open` gives, whose read
    /// limit is [`LIMIT`]. Every one fails as a socket's own limit does,
    /// none early, and the middle one at most [`LATE`] late.
    pub(in crate::transport) fn ends_at_its_limit<S: Send + 'static>(
        open: impl Fn(Duration) -> S,
        wait: fn(&mut S) -> io::Result<usize>,
    ) {
        let waits: Vec<_> = (0..16u32)
            .map(|i| {
                let mut s = open(LIMIT);
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(32) * i);
                    let start = Instant::now();
                    let r = wait(&mut s);
                    (r, start.elapsed())
                })
            })
            .collect();
        let mut late: Vec<Duration> = waits
            .into_iter()
            .map(|w| {
                let (r, took) = w.join().unwrap();
                let e = r.expect_err("a read from a silent peer");
                assert_eq!(e.kind(), io::ErrorKind::WouldBlock, "{e}");
                assert_eq!(e.raw_os_error(), Some(libc::EAGAIN), "{e}");
                assert!(took >= LIMIT, "ended early, after {took:?}");
                took - LIMIT
            })
            .collect();
        late.sort();
        assert!(late[8] <= LATE, "late by {late:?}");
    }

    fn pair() -> (TcpStream, TcpStream) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let a = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        (a, l.accept().unwrap().0)
    }

    #[test]
    fn a_silent_tcp_peer_is_given_up_at_the_limit() {
        ends_at_its_limit(
            |d| {
                let p = pair();
                p.0.set_read_timeout(Some(d)).unwrap();
                p
            },
            |p| read_tcp(&p.0, &mut [0; 8]),
        );
    }

    #[test]
    fn a_silent_socket_peer_is_given_up_at_the_limit() {
        ends_at_its_limit(
            |d| {
                let p = UnixStream::pair().unwrap();
                p.0.set_read_timeout(Some(d)).unwrap();
                p
            },
            |p| read_unix(&p.0, &mut [0; 8]),
        );
    }

    /// Bytes in pieces, each sooner than the limit and all together later:
    /// the limit is one read's.
    #[test]
    fn each_piece_has_the_whole_limit() {
        let (a, mut b) = pair();
        a.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let sender = std::thread::spawn(move || {
            for piece in [&b"one"[..], b"two", b"three", b"four"] {
                std::thread::sleep(Duration::from_millis(700));
                b.write_all(piece).unwrap();
            }
        });
        let start = Instant::now();
        let mut got = Vec::new();
        let mut buf = [0; 64];
        loop {
            match read_tcp(&a, &mut buf).unwrap() {
                0 => break,
                n => got.extend_from_slice(&buf[..n]),
            }
        }
        assert_eq!(got, b"onetwothreefour");
        assert!(start.elapsed() > Duration::from_secs(2));
        sender.join().unwrap();
    }

    /// A peer that goes away while a read waits ends it then, not at the
    /// limit: the end of the stream, or the error of a reset.
    #[test]
    fn a_connection_that_closes_ends_the_wait() {
        for reset in [false, true] {
            let (mut a, b) = pair();
            a.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            if reset {
                // Closing with bytes unread sends a reset.
                a.write_all(b"unread").unwrap();
            }
            let closer = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                drop(b);
            });
            let start = Instant::now();
            let r = read_tcp(&a, &mut [0; 8]);
            let took = start.elapsed();
            closer.join().unwrap();
            match r {
                Ok(n) => assert!(!reset && n == 0, "{n} bytes (reset: {reset})"),
                Err(e) => assert!(reset && e.kind() == io::ErrorKind::ConnectionReset, "{e}"),
            }
            assert!(took < Duration::from_secs(10), "{took:?}");
        }
    }

    /// No limit is no limit, and a tiny one is over soon.
    #[test]
    fn no_limit_waits_and_a_tiny_one_ends() {
        let (a, mut b) = pair();
        let sender = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            b.write_all(b"late").unwrap();
            b
        });
        let mut buf = [0; 8];
        assert_eq!(read_tcp(&a, &mut buf).unwrap(), 4);
        let _open = sender.join().unwrap();
        for tiny in [Duration::from_nanos(1), Duration::from_micros(1500)] {
            a.set_read_timeout(Some(tiny)).unwrap();
            let start = Instant::now();
            let e = read_tcp(&a, &mut buf).expect_err("nothing was sent");
            assert_eq!(e.kind(), io::ErrorKind::WouldBlock);
            assert!(start.elapsed() < Duration::from_secs(5));
        }
        assert_eq!(millis(Duration::ZERO), 0);
        assert_eq!(millis(Duration::from_nanos(1)), 1);
        assert_eq!(millis(Duration::from_micros(1001)), 2);
        assert_eq!(millis(Duration::from_secs(30)), 30_000);
        assert_eq!(millis(Duration::MAX), libc::c_int::MAX);
    }

    /// Signals that interrupt the wait again and again don't begin its
    /// limit anew.
    #[test]
    fn a_wait_that_is_interrupted_goes_on_with_the_time_left() {
        use std::os::unix::thread::JoinHandleExt;
        use std::sync::atomic::{AtomicU32, Ordering};
        static CAUGHT: AtomicU32 = AtomicU32::new(0);
        extern "C" fn count(_: libc::c_int) {
            CAUGHT.fetch_add(1, Ordering::SeqCst);
        }
        // SAFETY: a handler that only counts, for a signal nothing else in
        // this test program uses.
        unsafe {
            let mut act: libc::sigaction = std::mem::zeroed();
            act.sa_sigaction = count as extern "C" fn(libc::c_int) as libc::sighandler_t;
            libc::sigemptyset(&mut act.sa_mask);
            assert_eq!(
                libc::sigaction(libc::SIGUSR2, &act, std::ptr::null_mut()),
                0
            );
        }
        let limit = Duration::from_secs(2);
        let (a, _b) = pair();
        a.set_read_timeout(Some(limit)).unwrap();
        let waiter = std::thread::spawn(move || {
            let start = Instant::now();
            (read_tcp(&a, &mut [0; 8]), start.elapsed())
        });
        // Signals for far longer than the limit, unless the wait ends.
        let begun = Instant::now();
        while !waiter.is_finished() && begun.elapsed() < Duration::from_secs(8) {
            // SAFETY: the thread is not joined yet, so its id is valid.
            unsafe { libc::pthread_kill(waiter.as_pthread_t(), libc::SIGUSR2) };
            std::thread::sleep(Duration::from_millis(100));
        }
        let (r, took) = waiter.join().unwrap();
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::WouldBlock);
        assert!(CAUGHT.load(Ordering::SeqCst) >= 5, "too few signals came");
        assert!(took >= limit && took < limit * 2, "{took:?}");
    }
}

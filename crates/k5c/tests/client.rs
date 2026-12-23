//! k5c itself, as an agent runs it, against a service that answers as the
//! real one does (tests/fake).
//!
//! The service is on loopback TCP, so nearly all of it runs on Windows too.
//! A test that can't is marked `cfg(unix)`, with why.

mod fake;

use base64::Engine;
use fake::{exit, refusal, Fake, Trip, ID, TOKEN};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{symlink, PermissionsExt};
#[cfg(unix)]
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

fn k5c(url: &str, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_k5c"));
    c.args(args).env_clear().env("PATH", std::env::var_os("PATH").unwrap());
    // Without this one a Windows program can't open a socket.
    if let Some(r) = std::env::var_os("SystemRoot") {
        c.env("SystemRoot", r);
    }
    home(&mut c, Path::new("/nonexistent"));
    c.env("K5C_URL", url).env("K5C_TOKEN", TOKEN).stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP;
        // For `interrupt`: a group of its own, on a console it shares with us.
        console();
        c.creation_flags(CREATE_NEW_PROCESS_GROUP);
    }
    // SAFETY: signal(2) between fork and exec. A test runner started in the
    // background hands down an ignored SIGINT, which k5c rightly respects.
    #[cfg(unix)]
    unsafe {
        c.pre_exec(|| {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            Ok(())
        });
    }
    c
}

/// The home folder, by each system's name for it.
fn home<'a>(c: &'a mut Command, at: &Path) -> &'a mut Command {
    c.env("HOME", at).env("USERPROFILE", at)
}

/// Makes a file its owner's alone to read, as a token file has to be.
fn make_private(p: &Path) {
    #[cfg(unix)]
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600)).unwrap();
    #[cfg(windows)]
    k2_winsec::set_owner_only(p).unwrap();
}

/// Runs it to its end; whatever it printed has no token in it.
fn go(c: &mut Command) -> Output {
    let o = c.output().unwrap();
    for b in [&o.stdout, &o.stderr] {
        let s = String::from_utf8_lossy(b);
        assert!(!s.contains("s3cretS3CRET"), "the token is in: {s}");
    }
    o
}

fn run(f: &Fake, args: &[&str]) -> Output {
    go(&mut k5c(&f.url, args))
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// A test's stderr without k5c's own lines.
fn jobs_stderr(o: &Output) -> Vec<u8> {
    let lines = o.stderr.split_inclusive(|b| *b == b'\n').filter(|l| !l.starts_with(b"[k5c] "));
    lines.flatten().copied().collect()
}

const ECHO: &[&str] = &["run", "--no-push", "--", "echo"];

// ---- the output ----

#[test]
fn output_is_byte_exact_on_both_streams() {
    let every_byte: Vec<u8> = (0..=255u8).cycle().take(70_000).collect();
    let f = Fake::new(
        &[("out", &every_byte), ("err", b"warn\x1b[31m\xff\n"), ("out", b""), ("err", b"more\r\n"), ("out", b"no newline")],
        exit(0),
    );
    let o = run(&f, ECHO);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(o.stdout == [&every_byte[..], b"no newline"].concat());
    assert_eq!(jobs_stderr(&o), b"warn\x1b[31m\xff\nmore\r\n");
}

#[test]
fn the_last_line_and_our_lines_never_split_the_jobs() {
    let f = Fake::new(&[("err", b"half "), ("sys", b"booted \x1b[2Jin 1s\nunfini"), ("err", b"a line\n"), ("sys", b"shed"), ("err", b"tail")], exit(0));
    f.get().end = Some(json!({"outcome": "exit", "exit_code": 0, "cost_microusd": 2500}));
    let o = run(&f, ECHO);
    let want = format!("[k5c] {ID} · M\nhalf a line\n[k5c] booted [2Jin 1s\ntail\n[k5c] unfinished\n[k5c] exit 0 · 4m 12s · M · $0.0025 · {ID}\n");
    assert_eq!(err(&o), want);
    assert_eq!(out(&o), "");
}

#[test]
fn the_services_words_cant_fill_the_memory() {
    // A line of its own that never ends is shown in pieces.
    let endless = vec![b'a'; 200 << 10];
    let f = Fake::new(&[("sys", &endless), ("err", b"x\n")], exit(0));
    let o = run(&f, ECHO);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(o.stderr.split(|b| *b == b'\n').all(|l| l.len() <= 6 + (64 << 10)), "a line past 64 KiB");
    let ours = err(&o).lines().filter_map(|l| l.strip_prefix("[k5c] ")).filter(|l| !l.is_empty() && l.bytes().all(|b| b == b'a')).map(str::len).sum::<usize>();
    assert_eq!(ours, 200 << 10, "nothing of it is lost");
    // Lines of its own while the job's stderr is in the middle of one: they
    // wait, but not for ever.
    let many: Vec<u8> = (0..2000).flat_map(|i| format!("note {i:04} {}\n", "n".repeat(90)).into_bytes()).collect();
    let f = Fake::new(&[("err", b"half "), ("sys", &many), ("err", b"end\n")], exit(0));
    let o = run(&f, ECHO);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(jobs_stderr(&o), b"half \nend\n", "the job's line was ended for ours");
    assert_eq!(err(&o).matches("[k5c] note ").count(), 2000);
    assert!(err(&o).contains("[k5c] note 1999"), "{}", err(&o));
    // Empty ones take room too.
    let f = Fake::new(&[("err", b"half "), ("sys", &[b'\n'; 5000]), ("err", b"end\n")], exit(0));
    let o = run(&f, ECHO);
    assert_eq!(jobs_stderr(&o), b"half \nend\n", "the job's line was ended for ours");
    assert_eq!(err(&o).matches("[k5c] \n").count(), 5000);
}

#[cfg(unix)] // a pseudo-terminal
#[test]
fn on_a_terminal_our_lines_wait_for_the_end_of_a_line_of_either_stream() {
    use std::os::fd::{FromRawFd, OwnedFd};
    let f = Fake::new(&[("out", b"half"), ("sys", b"note\n"), ("out", b" rest\n"), ("out", b"more\n")], exit(0));
    let (mut m, mut s) = (0, 0);
    // SAFETY: openpty fills two descriptors we then own.
    let r = unsafe { libc::openpty(&mut m, &mut s, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) };
    assert_eq!(r, 0);
    // Not handed to what other tests start meanwhile: a copy of the slave
    // there would keep the master from its end.
    for fd in [m, s] {
        // SAFETY: fcntl on descriptors this test owns.
        assert_eq!(unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) }, 0);
    }
    // SAFETY: both are open and ours alone.
    let (mut master, slave) = unsafe { (std::fs::File::from_raw_fd(m), OwnedFd::from_raw_fd(s)) };
    let mut c = k5c(&f.url, ECHO);
    c.stdout(Stdio::from(slave.try_clone().unwrap())).stderr(Stdio::from(slave));
    let mut child = c.spawn().unwrap();
    drop(c);
    let reader = std::thread::spawn(move || {
        let (mut all, mut b) = (Vec::new(), [0u8; 4096]);
        while let Ok(n @ 1..) = master.read(&mut b) {
            all.extend_from_slice(&b[..n]);
        }
        String::from_utf8_lossy(&all).replace("\r\n", "\n")
    });
    assert_eq!(child.wait().unwrap().code(), Some(0));
    let screen = reader.join().unwrap();
    assert!(screen.contains("half rest\n[k5c] note\nmore\n"), "{screen}");
}

#[test]
fn a_connection_cut_at_any_byte_loses_and_repeats_nothing() {
    let parts: &[(&'static str, &[u8])] =
        &[("out", b"one\n"), ("err", b"e1\n"), ("out", b"two"), ("sys", b"note\n"), ("out", b"\0\xff\n"), ("err", b"e2\n"), ("out", b"end")];
    // The whole stream, so every place in it can be tried.
    let whole = {
        let f = Fake::new(parts, exit(7)).with_run();
        let mut c = std::net::TcpStream::connect(f.url.strip_prefix("http://").unwrap()).unwrap();
        write!(c, "GET /v1/runs/{ID}/logs?from=0&follow=1 HTTP/1.1\r\nAuthorization: Bearer {TOKEN}\r\n\r\n").unwrap();
        let mut s = Vec::new();
        c.read_to_end(&mut s).unwrap();
        s.len() - s.windows(4).position(|w| w == b"\r\n\r\n").unwrap() - 4
    };
    assert!(whole > 400, "{whole}");
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..24 {
            s.spawn(|| loop {
                let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if at >= whole {
                    return;
                }
                let f = Fake::new(parts, exit(7)).with_run().trip("GET", "/logs", Trip::Cut(at));
                let o = run(&f, &["logs", ID, "--follow"]);
                assert_eq!(o.stdout, b"one\ntwo\0\xff\nend", "cut at {at}");
                assert_eq!(jobs_stderr(&o), b"e1\ne2\n", "cut at {at}: {}", err(&o));
                assert_eq!(err(&o).matches("[k5c] note\n").count(), 1, "cut at {at}: {}", err(&o));
                assert_eq!(o.status.code(), Some(7), "cut at {at}");
                // Without --follow there's no last word: only the body's end tells
                // a whole answer from a cut one.
                let f = Fake::new(parts, exit(7)).with_run().trip("GET", "/logs", Trip::Cut(at));
                let o = run(&f, &["logs", ID]);
                assert_eq!((o.status.code(), &o.stdout[..]), (Some(0), &b"one\ntwo\0\xff\nend"[..]), "cut at {at}");
            });
        }
    });
}

#[test]
fn many_cuts_and_a_service_that_restarts() {
    let parts: Vec<(&'static str, Vec<u8>)> = (0..12).map(|i| ("out", format!("line {i}\n").into_bytes())).collect();
    let want: Vec<u8> = parts.iter().flat_map(|p| p.1.clone()).collect();
    let f = Fake::new(&parts.iter().map(|(s, b)| (*s, &b[..])).collect::<Vec<_>>(), exit(0)).with_run();
    let mut f = f.trip("GET", "/logs", Trip::Say(502, "<html>".into()));
    f = f.trip("GET", "/logs", Trip::Say(429, json!({"error": {"code": "rate", "message": "", "retry_after_secs": 1}}).to_string()));
    for _ in 0..10 {
        // A little over one event each time.
        f = f.trip("GET", "/logs", Trip::Cut(70));
    }
    let o = run(&f, &["logs", ID, "--follow"]);
    assert_eq!((o.status.code(), &o.stdout), (Some(0), &want), "{}", err(&o));
    assert_eq!(f.count("GET", "follow=1"), 13);
}

#[test]
fn output_from_before_what_was_shown_is_refused() {
    let line = |o: u64, d: &str| json!({"o": o, "s": "out", "d": base64::engine::general_purpose::STANDARD.encode(d)}).to_string();
    for second in [line(2, "two\n"), line(4, "one\n")] {
        let body = format!("{}\n{second}\n", line(4, "one\n"));
        let f = Fake::new(&[], exit(0)).with_run().trip("GET", "/logs", Trip::Say(200, body));
        let o = run(&f, &["logs", ID]);
        assert_eq!((o.status.code(), out(&o).as_str()), (Some(125), "one\n"), "{second}: {}", err(&o));
        assert!(err(&o).contains("output from before what k5c has shown"), "{}", err(&o));
    }
}

#[test]
fn a_line_too_long_isnt_asked_for_again() {
    let f = Fake::new(&[("out", b"fine\n")], exit(0)).with_run().trip("GET", "/logs", Trip::Say(200, "x".repeat((16 << 20) + 10)));
    let t = Instant::now();
    let o = run(&f, &["logs", ID, "--follow"]);
    assert_eq!(o.status.code(), Some(125), "{}", err(&o));
    assert!(err(&o).contains("a line longer than 16 MiB"), "{}", err(&o));
    assert_eq!(f.count("GET", "follow=1"), 1);
    assert!(t.elapsed() < Duration::from_secs(10));
}

#[test]
fn logs_without_follow_shows_what_there_is() {
    let f = Fake::new(&[("out", b"so far\n")], None).with_run().trip("GET", "/logs", Trip::Cut(20));
    let o = run(&f, &["logs", ID]);
    assert_eq!((o.status.code(), out(&o).as_str()), (Some(0), "so far\n"), "{}", err(&o));
}

// ---- exit codes ----

#[test]
fn every_outcome_has_its_exit_code() {
    for (end, code, words) in [
        (json!({"outcome": "exit", "exit_code": 0}), 0, "exit 0 · 4m 12s · M · "),
        (json!({"outcome": "exit", "exit_code": 42}), 42, "exit 42 · "),
        (json!({"outcome": "exit", "signal": 9}), 137, "signal 9 · "),
        (json!({"outcome": "timeout"}), 124, "timed out · "),
        (json!({"outcome": "oom"}), 137, "out of memory · "),
        (json!({"outcome": "cancelled"}), 130, "cancelled · "),
        (json!({"outcome": "failed", "reason": "no_boot", "message": "the VM\u{1b}[2J didn't start"}), 125, "failed on the service's side (no_boot: the VM[2J didn't start) · "),
    ] {
        let f = Fake::new(&[], Some(end.clone()));
        let o = run(&f, ECHO);
        let last = err(&o).lines().last().unwrap().to_string();
        assert_eq!(o.status.code(), Some(code), "{end}");
        assert!(last.starts_with(&format!("[k5c] {words}")) && last.ends_with(ID), "{last}");
        assert_eq!(o.stdout, b"");
        // `wait` gives the same code.
        assert_eq!(run(&f, &["wait", ID]).status.code(), Some(code), "{end}");
    }
}

#[test]
fn every_refusal_says_its_code_its_words_and_what_to_do() {
    for (status, code, hint) in [
        (400, "bad_request", ""),
        (401, "token_bad", "get a new one"),
        (402, "cap_reached", "spend cap"),
        (403, "token_scope", "k5c whoami"),
        (403, "size_too_big", "smaller --size"),
        (403, "account_held", "on hold"),
        (404, "not_found", "k5c list"),
        (409, "run_state", ""),
        (413, "source_too_big", "Push less"),
        (429, "queue_full", "queue is full"),
        (429, "rate", "Too many calls"),
        (429, "source_quota", "wait for some to start"),
        (503, "no_space", "short of disk space"),
        (503, "closed", "no runs right now"),
        (503, "not_ready", "a few minutes"),
    ] {
        let said = refusal(code, &format!("words for {code}\u{1b}]0;x\u{7} {TOKEN}"));
        let f = Fake::new(&[], exit(0)).trip("POST", "/v1/runs", Trip::Say(status, said));
        let o = run(&f, ECHO);
        let e = err(&o);
        assert_eq!(o.status.code(), Some(125), "{code}");
        assert!(e.starts_with(&format!("[k5c] refused ({code}): words for {code}]0;x ")), "{e}");
        assert!(e.contains(hint), "{code}: {e}");
        assert_eq!(f.count("POST", "/v1/runs"), 1, "{code}: asked once");
        assert!(e.lines().all(|l| l.starts_with("[k5c] ")), "{e}");
    }
    let wait = json!({"error": {"code": "queue_full", "message": "full", "retry_after_secs": 90}}).to_string();
    let f = Fake::new(&[], exit(0)).trip("POST", "/v1/runs", Trip::Say(429, wait));
    assert!(err(&run(&f, ECHO)).contains("Try again in 1m 30s."));
}

#[test]
fn our_own_failures_are_125() {
    let d = tempfile::tempdir().unwrap();
    // Where nobody listens: a port below those that are given out (a freed one
    // could be another test's).
    let o = go(&mut k5c("http://127.0.0.1:1", &["whoami"]));
    assert_eq!(o.status.code(), Some(125));
    assert!(err(&o).contains("can't reach the service: nothing accepts connections there"), "{}", err(&o));
    let f = Fake::new(&[], exit(0));
    for (args, says) in [
        (&["run", "npm", "test"][..], "after --"),
        (&["run", "--size", "xxl", "--", "x"], "--size is one of s, m, l, xl"),
        (&["run", "--timeout", "30", "--", "x"], "90s, 30m"),
        (&["run", "--no-push", "--timeout", "2h1s", "--", "x"], "--timeout 2h1s: at most 2h"),
        (&["run", "--no-push", "--timeout", "3h", "--", "x"], "(timeout_secs: 1-7200)"),
        (&["run", "--no-push", "--cwd", "a", "--", "x"], "--no-push"),
        (&["run", "--env", "NOT_SET_HERE", "--", "x"], "isn't set here"),
        (&["run", "--cwd", "../x", "--", "x"], "no .."),
        (&["run", "--push", "/nonexistent", "--", "x"], "nonexistent"),
        (&["get", "../me"], "isn't a run's id"),
        (&["get"], "name a run"),
        (&["usage", "--month", "12"], "--month"),
        (&["usage", "--month", "2026-00"], "--month"),
        (&["usage", "--month", "2026-13"], "--month"),
        (&["list", "--limit", "0"], "--limit is how many runs: 1-1000"),
        (&["list", "--limit", "1001"], "--limit"),
        (&["list", "--limit", "x"], "--limit"),
        (&["list", "x"], "what is x?"),
        (&["nope"], "no such command"),
        (&[], "k5c --help"),
        (&["get", TOKEN], "looks like a token"),
        (&["run", &format!("--token={TOKEN}"), "--", "x"], "unknown option --token"),
    ] {
        let o = go(k5c(&f.url, args).current_dir(&d));
        assert_eq!(o.status.code(), Some(125), "{args:?}");
        assert!(err(&o).contains(says), "{args:?}: {}", err(&o));
    }
    assert!(f.get().seen.is_empty(), "nothing was asked of the service");
}

#[test]
fn a_wrong_command_line_is_said_before_a_missing_address() {
    let d = tempfile::tempdir().unwrap();
    for (args, says) in [
        (&["run", "--size", "xxl", "--", "x"][..], "--size is one of s, m, l, xl"),
        (&["run", "--timeout", "30", "--", "x"], "90s, 30m"),
        (&["run", "npm", "test"], "after --"),
        (&["logs", "../me"], "isn't a run's id"),
        (&["wait"], "name a run"),
        (&["cancel", "a", "b"], "isn't a run's id"),
        (&["get", "../me"], "isn't a run's id"),
        (&["usage", "--month", "12"], "--month"),
        (&["version", "--", "junk"], "-- belongs to k5c run"),
    ] {
        let o = go(k5c("", args).env_remove("K5C_URL").env_remove("K5C_TOKEN").current_dir(&d));
        assert_eq!(o.status.code(), Some(125), "{args:?}");
        assert!(err(&o).contains(says) && !err(&o).contains("K5C_URL"), "{args:?}: {}", err(&o));
    }
    // With a good command line, the missing address is what's said.
    let o = go(k5c("", &["run", "--", "x"]).env_remove("K5C_URL").current_dir(&d));
    assert!(err(&o).contains("K5C_URL isn't set"), "{}", err(&o));
}

#[test]
fn a_push_refused_for_now_waits_as_long_as_its_asked() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("a"), b"a").unwrap();
    let rate = json!({"error": {"code": "rate", "message": "", "retry_after_secs": 2}}).to_string();
    let f = Fake::new(&[("out", b"ok\n")], exit(0)).trip("PUT", "/source", Trip::Say(429, rate));
    let t = Instant::now();
    let o = go(k5c(&f.url, &["run", "--", "x"]).current_dir(&d));
    assert_eq!((o.status.code(), out(&o).as_str()), (Some(0), "ok\n"), "{}", err(&o));
    assert_eq!(f.count("PUT", "/source"), 2);
    assert!(t.elapsed() >= Duration::from_millis(1900), "{:?}", t.elapsed());
}

/// After these refusals the run still waits for its source.
#[test]
fn a_push_refused_for_now_is_sent_again_and_one_refused_for_good_isnt() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("a"), b"a").unwrap();
    let now = |code: &str| json!({"error": {"code": code, "message": "full", "retry_after_secs": 1}}).to_string();
    for (status, code) in [(429, "source_quota"), (503, "no_space"), (503, "closed"), (429, "rate")] {
        let f = Fake::new(&[("out", b"ok\n")], exit(0)).trip("PUT", "/source", Trip::Say(status, now(code))).trip("PUT", "/source", Trip::Say(status, now(code)));
        let o = go(k5c(&f.url, &["run", "--", "x"]).current_dir(&d));
        assert_eq!((o.status.code(), out(&o).as_str()), (Some(0), "ok\n"), "{code}: {}", err(&o));
        assert_eq!((f.count("PUT", "/source"), f.count("POST", "/cancel"), f.count("POST", "/v1/runs")), (3, 0, 1), "{code}");
        assert_eq!(files(&f)["a"].1, b"a", "{code}: the whole folder again");
        assert_eq!(err(&o).matches(&format!("refused ({code}): full; trying again for up to 10m 0s")).count(), 1, "{code}: {}", err(&o));
    }
    for (status, code) in [(401, "token_bad"), (403, "account_held")] {
        let no = refusal(code, "no");
        let f = Fake::new(&[], exit(0)).trip("PUT", "/source", Trip::Say(status, no.clone())).trip("POST", "/cancel", Trip::Say(status, no));
        let o = go(k5c(&f.url, &["run", "--", "x"]).current_dir(&d));
        assert_eq!((o.status.code(), f.count("PUT", "/source"), f.count("POST", "/cancel")), (Some(125), 1, 1), "{code}: {}", err(&o));
        assert_eq!(err(&o).matches(&format!("refused ({code})")).count(), 1, "said once: {}", err(&o));
        assert!(err(&o).contains(&format!("{ID} never got its folder, so it won't start")) && !err(&o).contains("still be going"), "{}", err(&o));
    }
}

/// Too many streams at once: the log is asked for again, the run goes on.
#[test]
fn a_log_stream_refused_for_now_is_asked_for_again() {
    let rate = json!({"error": {"code": "rate", "message": "16 already", "retry_after_secs": 1}}).to_string();
    let f = Fake::new(&[("out", b"ok\n")], exit(4)).trip("GET", "/logs", Trip::Say(429, rate));
    let o = run(&f, ECHO);
    assert_eq!((o.status.code(), out(&o).as_str()), (Some(4), "ok\n"), "{}", err(&o));
    assert_eq!((f.count("GET", "follow=1"), f.count("POST", "/cancel")), (2, 0));
}

// ---- asking once ----

#[test]
fn a_request_for_a_run_that_may_have_arrived_isnt_sent_again() {
    for t in [Trip::Drop, Trip::DropAfter(3), Trip::Cut(10), Trip::Say(502, "bad gateway".into()), Trip::Say(201, "{}".into())] {
        let f = Fake::new(&[], exit(0)).trip("POST", "/v1/runs", t.clone());
        let o = run(&f, ECHO);
        assert_eq!(o.status.code(), Some(125), "{t:?}");
        assert!(err(&o).contains("may have started anyway"), "{t:?}: {}", err(&o));
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(f.count("POST", "/v1/runs"), 1, "{t:?}");
    }
}

#[cfg(unix)] // a socket nobody has yet: a TCP port can be taken by another test
#[test]
fn a_service_that_isnt_up_yet_is_asked_again() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("s");
    let child = k5c(&format!("unix:{}", p.display()), ECHO).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let l = std::os::unix::net::UnixListener::bind(&p).unwrap();
    let f = Fake::on(String::new(), &[("out", b"hi\n")], exit(0), move || Ok(Box::new(l.accept()?.0)));
    let o = child.wait_with_output().unwrap();
    assert_eq!((o.status.code(), out(&o).as_str()), (Some(0), "hi\n"), "{}", err(&o));
    assert_eq!(f.count("POST", "/v1/runs"), 1);
}

#[test]
fn a_broken_push_is_sent_again_only_while_its_wanted() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("big"), vec![1u8; 3 << 20]).unwrap();
    // Cut half way: the run still waits for its source.
    let f = Fake::new(&[("out", b"ok\n")], exit(0)).trip("PUT", "/source", Trip::DropAfter(1 << 20));
    let o = go(k5c(&f.url, &["run", "--", "x"]).current_dir(&d));
    assert_eq!((o.status.code(), out(&o).as_str()), (Some(0), "ok\n"), "{}", err(&o));
    assert_eq!(f.count("PUT", "/source"), 2);
    assert_eq!(files(&f)["big"], (0o644, vec![1u8; 3 << 20]));
    // It arrived, and only the answer was lost.
    let f = Fake::new(&[("out", b"ok\n")], exit(0)).trip("PUT", "/source", Trip::Drop);
    let o = go(k5c(&f.url, &["run", "--", "x"]).current_dir(&d));
    assert_eq!((o.status.code(), out(&o).as_str()), (Some(0), "ok\n"), "{}", err(&o));
    assert_eq!(f.count("PUT", "/source"), 1);
}

#[test]
fn a_push_that_cant_be_finished_cancels_the_run() {
    let d = tempfile::tempdir().unwrap();
    let big = d.path().join("big");
    std::fs::write(&big, vec![1u8; 3 << 20]).unwrap();
    let f = Fake::new(&[], exit(0));
    f.get().on_create = Some(Box::new(move || std::fs::File::options().write(true).open(big).unwrap().set_len(5).unwrap()));
    let o = go(k5c(&f.url, &["run", "--", "x"]).current_dir(&d));
    assert_eq!(o.status.code(), Some(125));
    assert!(err(&o).contains("big: it got shorter while it was being pushed"), "{}", err(&o));
    assert_eq!(f.count("POST", "/cancel"), 1);
    assert_eq!(f.get().run["state"], "awaiting_source", "what arrived can't pass for the whole");
    // Refused there.
    let f = Fake::new(&[], exit(0)).trip("PUT", "/source", Trip::Say(413, refusal("source_too_big", "no")));
    let o = go(k5c(&f.url, &["run", "--", "x"]).current_dir(&d));
    assert_eq!((o.status.code(), f.count("POST", "/cancel")), (Some(125), 1), "{}", err(&o));
    // Too big to ask at all (a file with a hole: no disk is used).
    std::fs::File::options().write(true).open(d.path().join("big")).unwrap().set_len((2 << 30) + 1).unwrap();
    let f = Fake::new(&[], exit(0));
    let o = go(k5c(&f.url, &["run", "--", "x"]).current_dir(&d));
    assert!(err(&o).contains("at most 2.1 GB") && f.get().seen.is_empty(), "{}", err(&o));
    assert_eq!(o.status.code(), Some(125));
}

#[test]
fn a_cancel_after_a_broken_push_that_fails_says_so() {
    let d = tempfile::tempdir().unwrap();
    let big = d.path().join("big");
    std::fs::write(&big, vec![1u8; 3 << 20]).unwrap();
    let f = Fake::new(&[], exit(0)).trip("POST", "/cancel", Trip::Say(403, refusal("token_scope", "no")));
    f.get().on_create = Some(Box::new(move || std::fs::File::options().write(true).open(big).unwrap().set_len(5).unwrap()));
    let o = go(k5c(&f.url, &["run", "--", "x"]).current_dir(&d));
    assert_eq!((o.status.code(), f.count("POST", "/cancel")), (Some(125), 1), "{}", err(&o));
    assert!(!err(&o).contains(&format!("cancelled {ID}")), "{}", err(&o));
    assert!(err(&o).contains("refused (token_scope)"), "{}", err(&o));
    assert!(err(&o).ends_with(&format!("{ID} may still be going. Cancel it with: k5c cancel {ID}\n")), "{}", err(&o));
}

// ---- Ctrl-C ----

#[cfg(unix)]
fn interrupt(c: &Child) {
    // SAFETY: a signal to the child this test started and hasn't waited for.
    unsafe { libc::kill(c.id() as i32, libc::SIGINT) };
}

/// Ctrl-Break, which k5c's console handler takes as it takes Ctrl-C. Windows
/// sends a real Ctrl-C to everyone on the console, this test too, and only
/// Ctrl-Break to one group.
#[cfg(windows)]
fn interrupt(c: &Child) {
    use windows_sys::Win32::System::Console::{GenerateConsoleCtrlEvent, CTRL_BREAK_EVENT};
    // SAFETY: a plain call; the group is the child's own.
    let ok = unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, c.id()) };
    assert!(ok != 0, "Ctrl-Break: {}", std::io::Error::last_os_error());
}

/// A console for this process if it has none (a service's hasn't), with its
/// output left where it was.
#[cfg(windows)]
fn console() {
    use windows_sys::Win32::System::Console::{AllocConsole, GetConsoleCP, GetStdHandle, SetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // SAFETY: plain calls; the handles put back are the ones just read.
        unsafe {
            if GetConsoleCP() != 0 {
                return;
            }
            let kept = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE].map(|h| (h, GetStdHandle(h)));
            assert!(AllocConsole() != 0, "no console: {}", std::io::Error::last_os_error());
            for (h, was) in kept {
                SetStdHandle(h, was);
            }
        }
    });
}

fn spawn(f: &Fake, args: &[&str]) -> Child {
    k5c(&f.url, args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()
}

#[test]
fn ctrl_c_cancels_shows_the_last_output_and_exits_130() {
    let f = Fake::new(&[("out", b"going\n")], None);
    let c = spawn(&f, ECHO);
    f.await_seen("GET", "/logs");
    interrupt(&c);
    let o = c.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(130), "{}", err(&o));
    assert_eq!(out(&o), "going\nlast words\n");
    assert_eq!(f.count("POST", "/cancel"), 1);
    let last = err(&o).lines().last().unwrap().to_string();
    assert!(last.starts_with("[k5c] cancelled · "), "{last}");
}

#[test]
fn ctrl_c_before_the_run_has_an_id_cancels_it_when_it_has() {
    let f = Fake::new(&[], None).trip("POST", "/v1/runs", Trip::Stall(Duration::from_secs(3)));
    let d = tempfile::tempdir().unwrap();
    let c = spawn(&f, &["run", "--push", d.path().to_str().unwrap(), "--", "x"]);
    f.await_seen("POST", "/v1/runs");
    interrupt(&c);
    let o = c.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(130), "{}", err(&o));
    assert_eq!((f.count("POST", "/cancel"), f.count("PUT", "/source")), (1, 0), "{}", err(&o));
}

#[test]
fn ctrl_c_during_the_push_cancels() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("a"), b"a").unwrap();
    let f = Fake::new(&[], None).trip("PUT", "/source", Trip::Stall(Duration::from_secs(20)));
    let t = Instant::now();
    let c = k5c(&f.url, &["run", "--", "x"]).current_dir(&d).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    f.await_seen("PUT", "/source");
    interrupt(&c);
    let o = c.wait_with_output().unwrap();
    assert_eq!((o.status.code(), f.count("POST", "/cancel")), (Some(130), 1), "{}", err(&o));
    assert!(t.elapsed() < Duration::from_secs(5), "a stuck push doesn't hold it");
}

#[test]
fn a_second_ctrl_c_leaves_at_once_and_says_how_to_cancel() {
    let f = Fake::new(&[], None).trip("POST", "/cancel", Trip::Stall(Duration::from_secs(30)));
    let c = spawn(&f, ECHO);
    f.await_seen("GET", "/logs");
    interrupt(&c);
    f.await_seen("POST", "/cancel");
    let t = Instant::now();
    interrupt(&c);
    let o = c.wait_with_output().unwrap();
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    assert_eq!(o.status.code(), Some(130));
    assert!(err(&o).ends_with(&format!("{ID} may still be going. Cancel it with: k5c cancel {ID}\n")), "{}", err(&o));
}

#[test]
fn json_stays_json_when_ctrl_c_cant_wait_for_the_last_output() {
    // The output never comes: after 10 s the cancel's answer ends it.
    let f = Fake::new(&[], None).trip("GET", "/logs", Trip::Stall(Duration::from_secs(40)));
    let c = spawn(&f, &["run", "--no-push", "--json", "--", "echo"]);
    f.await_seen("GET", "/logs");
    interrupt(&c);
    let o = c.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(130), "{}", err(&o));
    let last = err(&o).lines().last().unwrap().to_string();
    let v: Value = serde_json::from_str(last.strip_prefix("[k5c] ").unwrap()).unwrap_or_else(|_| panic!("not JSON: {last}"));
    assert_eq!(v["id"], ID);
}

#[test]
fn a_cancel_that_fails_says_so() {
    let f = Fake::new(&[], None).trip("POST", "/cancel", Trip::Say(403, refusal("token_scope", "no")));
    let c = spawn(&f, ECHO);
    f.await_seen("GET", "/logs");
    interrupt(&c);
    let o = c.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(130));
    assert!(err(&o).contains("token_scope") && err(&o).contains(&format!("k5c cancel {ID}")), "{}", err(&o));
}

#[test]
fn a_reader_that_goes_away_cancels_the_run() {
    let f = Fake::new(&[("out", b"a\n")], None);
    let mut c = spawn(&f, ECHO);
    let mut first = [0u8; 2];
    let mut pipe = c.stdout.take().unwrap();
    pipe.read_exact(&mut first).unwrap();
    drop(pipe);
    f.get().output.push(("out", b"b\n".to_vec()));
    let o = c.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(125), "{}", err(&o));
    #[cfg(unix)]
    assert_eq!(o.status.signal(), None);
    assert_eq!(f.count("POST", "/cancel"), 1, "{}", err(&o));
}

// ---- the token and the way there ----

#[test]
fn a_redirect_isnt_followed_and_the_token_goes_nowhere() {
    let other = Fake::new(&[], exit(0));
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let to = other.url.clone();
    std::thread::spawn(move || {
        for c in l.incoming() {
            let mut c = c.unwrap();
            // All of the request: hanging up with some of it unread can reset
            // the connection before the answer is read.
            c.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
            while matches!(c.read(&mut [0u8; 4096]), Ok(1..)) {}
            let _ = write!(c, "HTTP/1.1 307 X\r\nLocation: {to}/v1/me\r\nContent-Length: 0\r\n\r\n");
        }
    });
    for args in [&["whoami"][..], ECHO] {
        let o = go(&mut k5c(&url, args));
        assert_eq!(o.status.code(), Some(125));
        assert!(err(&o).contains("a redirect, which k5c never follows"), "{}", err(&o));
        assert!(!err(&o).contains("may have started"), "{}", err(&o));
    }
    assert!(other.get().seen.is_empty());
}

#[test]
fn the_token_is_in_nothing_k5c_says() {
    // The service repeats it everywhere it can.
    let f = Fake::new(&[("sys", format!("hello {TOKEN}\n").as_bytes())], exit(0));
    let o = run(&f, &["run", "--no-push", "--json", "--label", TOKEN, "--", "echo", TOKEN]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(err(&o).contains("[hidden]"));
    for args in [&["get", ID][..], &["get", ID, "--json"], &["list"], &["list", "--json"], &["whoami"], &["whoami", "--json"]] {
        // `go` looks for it.
        assert_eq!(run(&f, args).status.code(), Some(0), "{args:?}");
    }
    assert!(f.get().seen.iter().all(|s| !s.path.contains("s3cret")));
    let o = go(k5c(&f.url, &["whoami"]).env("K5C_TOKEN", format!("{TOKEN} x")));
    assert!(err(&o).contains("K5C_TOKEN doesn't hold a ") && err(&o).contains(" token (k5c_<id>_<secret>)"), "{}", err(&o));
    // The job's own output isn't touched, not even for this.
    let f = Fake::new(&[("out", TOKEN.as_bytes())], exit(0));
    assert_eq!(k5c(&f.url, ECHO).output().unwrap().stdout, TOKEN.as_bytes());
}

#[test]
fn a_token_that_isnt_the_configured_one_is_never_repeated() {
    let other = "k5c_other_0therS3cretx";
    let d = tempfile::tempdir().unwrap();
    let f = Fake::new(&[], exit(0));
    for args in [
        &["run", "--env", other, "--", "x"][..],
        &["run", other, "--", "x"],
        &["run", "--timeout", other, "--", "x"],
        &["run", "--cwd", other, "--", "x"],
        &["run", "--push", other, "--", "x"],
        &["logs", other],
    ] {
        let o = go(k5c(&f.url, args).current_dir(&d));
        assert_eq!(o.status.code(), Some(125), "{args:?}");
        assert!(!err(&o).contains("0therS3cret") && !out(&o).contains("0therS3cret"), "{args:?}: {}", err(&o));
    }
    // A secret too short to be told from a word by its shape: an argument
    // with k5c_ in it is never repeated at all.
    for args in [&["run", "--env", "k5c_o_sh0rt", "--", "x"][..], &["run", "k5c_o_sh0rt", "--", "x"], &["run", "--timeout", "k5c_o_sh0rt", "--", "x"]] {
        let o = go(k5c(&f.url, args).current_dir(&d));
        assert_eq!(o.status.code(), Some(125), "{args:?}");
        assert!(!err(&o).contains("sh0rt") && err(&o).contains("looks like a token"), "{args:?}: {}", err(&o));
    }
    assert!(f.get().seen.is_empty());
    // A service that sends a token back as a run's id.
    let back = json!({"id": TOKEN, "state": "queued"}).to_string();
    let f = Fake::new(&[], exit(0)).trip("POST", "/v1/runs", Trip::Say(201, back));
    let o = run(&f, &["run", "--no-push", "--detach", "--", "x"]);
    assert_eq!(o.status.code(), Some(125), "{}", err(&o));
    assert!(err(&o).contains("a run k5c can't read"), "{}", err(&o));
}

#[cfg(unix)] // modes and pipes; on Windows the two tests below
#[test]
fn the_token_file_must_be_private() {
    let f = Fake::new(&[], exit(0));
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join(".config/k5c/token");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, format!("{TOKEN}\n")).unwrap();
    let at_home = || {
        let mut c = k5c(&f.url, &["whoami"]);
        home(&mut c, d.path()).env_remove("K5C_TOKEN");
        c
    };
    let named = || {
        let mut c = k5c(&f.url, &["whoami"]);
        c.env_remove("K5C_TOKEN").env("K5C_TOKEN_FILE", &file);
        c
    };
    for mode in [0o644, 0o640, 0o604, 0o620] {
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
        for mut c in [at_home(), named()] {
            let o = go(&mut c);
            assert_eq!(o.status.code(), Some(125), "{mode:o}");
            assert!(err(&o).contains("chmod 600"), "{}", err(&o));
        }
    }
    assert!(f.get().seen.is_empty());
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    for mut c in [at_home(), named()] {
        assert_eq!(go(&mut c).status.code(), Some(0));
    }
    let o = go(k5c(&f.url, &["whoami"]).env_remove("K5C_TOKEN"));
    assert!(err(&o).contains("no token"), "{}", err(&o));
    // A private pipe or a folder in its place isn't waited on or read.
    std::fs::remove_file(&file).unwrap();
    let path = std::ffi::CString::new(file.to_str().unwrap()).unwrap();
    // SAFETY: mkfifo on a path this test owns.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    for mut c in [at_home(), named()] {
        let mut child = c.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let t = Instant::now();
        while child.try_wait().unwrap().is_none() {
            if t.elapsed() > Duration::from_secs(5) {
                let _ = child.kill();
                panic!("k5c waits on a pipe as its token file");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let o = child.wait_with_output().unwrap();
        assert_eq!(o.status.code(), Some(125));
        assert!(err(&o).contains("isn't a file"), "{}", err(&o));
    }
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700)).unwrap();
    let o = go(&mut named());
    assert!(o.status.code() == Some(125) && err(&o).contains("isn't a file"), "{}", err(&o));
    assert!(f.get().seen.len() == 2, "only the two good tries reached the service");
}

#[cfg(windows)]
#[test]
fn a_token_file_others_can_read_is_refused() {
    let f = Fake::new(&[], exit(0));
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join(".config/k5c/token");
    write(&file, &format!("{TOKEN}\r\n"));
    // The user's own, but its folder's entries let the system and the
    // administrators in too.
    assert!(!k2_winsec::is_owner_only(&file).unwrap(), "the folder for temporary files gives others no access here");
    let at_home = || {
        let mut c = k5c(&f.url, &["whoami"]);
        home(&mut c, d.path()).env_remove("K5C_TOKEN");
        c
    };
    let named = || {
        let mut c = k5c(&f.url, &["whoami"]);
        c.env_remove("K5C_TOKEN").env("K5C_TOKEN_FILE", &file);
        c
    };
    for mut c in [at_home(), named()] {
        let o = go(&mut c);
        assert_eq!(o.status.code(), Some(125), "{}", err(&o));
        assert!(err(&o).contains("can be read by others") && err(&o).contains("icacls"), "{}", err(&o));
    }
    assert!(f.get().seen.is_empty(), "nothing was asked of the service");
    make_private(&file);
    for mut c in [at_home(), named()] {
        let o = go(&mut c);
        assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    }
}

#[cfg(windows)]
#[test]
fn a_token_file_of_another_user_is_refused() {
    let f = Fake::new(&[], exit(0));
    // Windows' own: everyone may read it, and it's the system's installer's,
    // whoever runs this.
    let file = Path::new(&std::env::var_os("SystemRoot").unwrap()).join("System32").join("kernel32.dll");
    assert!(!k2_winsec::owned_by_current_user(&file).unwrap(), "{} is this user's", file.display());
    let o = go(k5c(&f.url, &["whoami"]).env_remove("K5C_TOKEN").env("K5C_TOKEN_FILE", &file));
    assert_eq!(o.status.code(), Some(125), "{}", err(&o));
    assert!(err(&o).contains("belongs to another user"), "{}", err(&o));
    assert!(f.get().seen.is_empty(), "nothing was asked of the service");
}

#[cfg(unix)] // Unix sockets
#[test]
fn a_unix_socket() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("s");
    let l = std::os::unix::net::UnixListener::bind(&p).unwrap();
    let f = Fake::on(format!("unix:{}", p.display()), &[("out", b"hi\n")], exit(0), move || Ok(Box::new(l.accept()?.0)));
    let o = run(&f, ECHO);
    assert_eq!((o.status.code(), out(&o).as_str()), (Some(0), "hi\n"), "{}", err(&o));
}

#[test]
fn https_is_checked_before_anything_is_sent() {
    use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};
    let ca_key = KeyPair::generate().unwrap();
    let mut ca = CertificateParams::new(vec![]).unwrap();
    ca.distinguished_name.push(rcgen::DnType::CommonName, "k5c test CA");
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let ca = ca.self_signed(&ca_key).unwrap();
    let d = tempfile::tempdir().unwrap();
    let pem = d.path().join("ca.pem");
    std::fs::write(&pem, ca.pem()).unwrap();
    let other = CertificateParams::new(vec![]).unwrap().self_signed(&KeyPair::generate().unwrap()).unwrap();
    let wrong = d.path().join("other.pem");
    std::fs::write(&wrong, other.pem()).unwrap();
    let serve = |name: &str| {
        let key = KeyPair::generate().unwrap();
        let cert = CertificateParams::new(vec![name.to_string()]).unwrap().signed_by(&key, &ca, &ca_key).unwrap();
        let der = rustls::pki_types::PrivatePkcs8KeyDer::from(key.serialize_der());
        let cfg = rustls::ServerConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], der.into())
            .unwrap();
        let cfg = std::sync::Arc::new(cfg);
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("https://localhost:{}", l.local_addr().unwrap().port());
        Fake::on(url, &[("out", b"over tls\n")], exit(0), move || {
            let mut s = l.accept()?.0;
            let mut c = rustls::ServerConnection::new(cfg.clone()).unwrap();
            while c.is_handshaking() {
                c.complete_io(&mut s)?;
            }
            Ok(Box::new(rustls::StreamOwned::new(c, s)))
        })
    };
    let f = serve("localhost");
    let o = go(k5c(&f.url, ECHO).env("SSL_CERT_FILE", &pem));
    assert_eq!((o.status.code(), out(&o).as_str()), (Some(0), "over tls\n"), "{}", err(&o));
    let f = serve("localhost");
    let o = go(k5c(&f.url, &["whoami"]).env("SSL_CERT_FILE", &wrong));
    assert_eq!(o.status.code(), Some(125));
    assert!(err(&o).contains("isn't from an authority"), "{}", err(&o));
    assert!(f.get().seen.is_empty());
    let f = serve("elsewhere.example");
    let o = go(k5c(&f.url, &["whoami"]).env("SSL_CERT_FILE", &pem));
    assert!(err(&o).contains("a different name") && f.get().seen.is_empty(), "{}", err(&o));
}

// ---- what is pushed ----

/// The pushed tar: name → (mode, contents), a link's target as its contents.
fn files(f: &Fake) -> BTreeMap<String, (u32, Vec<u8>)> {
    let body = f.body("PUT");
    let mut all = BTreeMap::new();
    for e in tar::Archive::new(&body[..]).entries().unwrap() {
        let mut e = e.unwrap();
        let h = e.header();
        assert_eq!((h.uid().unwrap(), h.gid().unwrap(), h.mtime().unwrap()), (0, 0, 1_577_836_800));
        let mode = h.mode().unwrap();
        let name = String::from_utf8(e.path_bytes().into_owned()).unwrap();
        let mut b = Vec::new();
        match e.link_name_bytes() {
            Some(l) => b = [b"-> ", &l[..]].concat(),
            None => {
                e.read_to_end(&mut b).unwrap();
            }
        }
        assert!(all.insert(name, (mode, b)).is_none(), "twice in the tar");
    }
    all
}

fn names(f: &Fake) -> Vec<String> {
    files(f).into_keys().collect()
}

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "init.defaultBranch=main", "-c", "protocol.file.allow=always", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" })
        .output()
        .unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

fn write(p: &Path, s: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, s).unwrap();
}

/// `k5c run` from `dir`: the spec it sent, its stderr.
fn push(f: &Fake, dir: &Path, args: &[&str]) -> (Value, String) {
    let args: Vec<&str> = [&["run"], args, &["--", "x"]].concat();
    let o = go(k5c(&f.url, &args).current_dir(dir));
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let spec = f.get().seen.iter().find(|s| s.method == "POST").unwrap().body.clone();
    (serde_json::from_slice(&spec).unwrap(), err(&o))
}

#[cfg(unix)] // links and modes; a_git_repository_is_pushed_from_its_top has the rest
#[test]
fn a_git_repository_is_pushed_by_gits_rules() {
    let d = tempfile::tempdir().unwrap();
    let outside = d.path().join("outside");
    write(&outside.join("private.txt"), "not yours");
    let lib = d.path().join("lib");
    write(&lib.join("lib.c"), "lib");
    git(&lib, &["init", "-q"]);
    git(&lib, &["add", "."]);
    git(&lib, &["commit", "-qm", "x"]);

    let r = d.path().join("repo");
    write(&r.join(".gitignore"), "target/\n*.log\n");
    write(&r.join("src/main.rs"), "old");
    write(&r.join("run.sh"), "#!/bin/sh");
    std::fs::set_permissions(r.join("run.sh"), std::fs::Permissions::from_mode(0o750)).unwrap();
    write(&r.join("gone.txt"), "x");
    write(&r.join("moved/a.txt"), "x");
    write(&r.join(".env.tracked"), "tracked");
    write(&r.join("forced.log"), "tracked though ignored");
    git(&r, &["init", "-q"]);
    git(&r, &["add", "-f", "."]);
    git(&r, &["submodule", "--quiet", "add", lib.to_str().unwrap(), "vendor/lib"]);
    git(&r, &["commit", "-qm", "x"]);
    // Now as a person would leave it.
    write(&r.join("src/main.rs"), "edited");
    std::fs::remove_file(r.join("gone.txt")).unwrap();
    std::fs::remove_dir_all(r.join("moved")).unwrap();
    symlink(&outside, r.join("moved")).unwrap();
    write(&r.join("moved/a.txt"), "outside too");
    write(&r.join("target/big.o"), "ignored");
    write(&r.join("new.log"), "ignored");
    write(&r.join("a file with spaces é 日本.txt"), "named");
    write(&r.join("nested/new.txt"), "untracked");
    write(&r.join(".env"), "TOKEN=1");
    write(&r.join("certs/dev.pem"), "key");
    symlink("src/main.rs", r.join("link")).unwrap();
    symlink("/etc/passwd", r.join("abs")).unwrap();
    symlink("nowhere", r.join("broken")).unwrap();
    write(&r.join("other/file"), "x");
    git(&r.join("other"), &["init", "-q"]);
    git(&r.join("other"), &["add", "."]);
    write(&r.join("vendor/lib/scratch.txt"), "in the submodule");

    let f = Fake::new(&[], exit(0));
    let (spec, said) = push(&f, &r.join("nested"), &[]);
    let all = files(&f);
    let mut want = vec![
        ".env.tracked", ".gitignore", ".gitmodules", "a file with spaces é 日本.txt", "abs", "broken", "forced.log", "link", "moved",
        "nested", "nested/new.txt", "run.sh", "src/main.rs", "vendor/lib", "vendor/lib/lib.c", "vendor/lib/scratch.txt",
    ];
    want.sort();
    assert_eq!(all.keys().map(|k| k.trim_end_matches('/')).collect::<Vec<_>>(), want);
    assert_eq!(spec["cwd"], "nested");
    assert_eq!(spec["source"], true);
    assert_eq!(all["src/main.rs"], (0o644, b"edited".to_vec()));
    assert_eq!(all["run.sh"].0, 0o755);
    assert_eq!(all["link"].1, b"-> src/main.rs");
    assert_eq!(all["abs"].1, b"-> /etc/passwd");
    assert_eq!(all["broken"].1, b"-> nowhere");
    assert_eq!(all["moved"].1, format!("-> {}", outside.display()).as_bytes());
    assert!(said.contains("left out 2 files that look like secrets and aren't in git: .env, certs/dev.pem (--push-secrets sends them)"), "{said}");
    assert!(said.contains("left out other/: a git repository of its own"), "{said}");

    // The same files, the same tar, wherever it's run from; --push is as if
    // you were there.
    let g = Fake::new(&[], exit(0));
    let (spec, _) = push(&g, d.path(), &["--push", "repo/nested"]);
    assert_eq!(spec["cwd"], "nested");
    assert!(f.body("PUT") == g.body("PUT"));

    let g = Fake::new(&[], exit(0));
    let (spec, said) = push(&g, &r, &["--push-secrets", "--cwd", "src"]);
    assert_eq!(spec["cwd"], "src");
    let all = files(&g);
    assert_eq!((&all[".env"].1[..], &all["certs/dev.pem"].1[..]), (&b"TOKEN=1"[..], &b"key"[..]));
    assert!(!said.contains("secrets"), "{said}");

    // A folder git ignores: said, and the command can still start there.
    let g = Fake::new(&[], exit(0));
    let (spec, said) = push(&g, &r.join("target"), &[]);
    assert_eq!(spec["cwd"], "target");
    assert!(said.contains("git ignores everything in target"), "{said}");
    assert!(names(&g).iter().any(|n| n.trim_end_matches('/') == "target"));
    // --cwd through a link that leads out.
    let o = go(k5c(&g.url, &["run", "--cwd", "moved", "--", "x"]).current_dir(&r));
    assert!(err(&o).contains("--cwd: moved isn't a folder"), "{}", err(&o));
}

/// What a push from git is on every system: from the top, what git ignores
/// left here, a mode from the file (or, on Windows, from git's index).
#[test]
fn a_git_repository_is_pushed_from_its_top() {
    let d = tempfile::tempdir().unwrap();
    let r = d.path().join("r");
    write(&r.join(".gitignore"), "target/\n");
    write(&r.join("src/a b.txt"), "old");
    write(&r.join("run.sh"), "#!/bin/sh");
    git(&r, &["init", "-q"]);
    git(&r, &["add", "."]);
    git(&r, &["update-index", "--chmod=+x", "run.sh"]);
    #[cfg(unix)]
    std::fs::set_permissions(r.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    write(&r.join("src/a b.txt"), "edited");
    write(&r.join("sub/new.txt"), "untracked");
    write(&r.join("sub/.env"), "TOKEN=1");
    write(&r.join("target/big.o"), "ignored");
    let f = Fake::new(&[], exit(0));
    let (spec, said) = push(&f, &r.join("sub"), &[]);
    let all = files(&f);
    assert_eq!(all.keys().map(|k| k.trim_end_matches('/')).collect::<Vec<_>>(), [".gitignore", "run.sh", "src/a b.txt", "sub", "sub/new.txt"]);
    assert_eq!((&all["src/a b.txt"], all["run.sh"].0), (&(0o644, b"edited".to_vec()), 0o755));
    assert_eq!(spec["cwd"], "sub");
    assert!(said.contains("left out 1 file that look like secrets and aren't in git: sub/.env"), "{said}");
}

/// And outside git.
#[test]
fn a_folder_goes_less_what_it_ignores() {
    let d = tempfile::tempdir().unwrap();
    for p in ["a.txt", "data/x", "deep/b.tmp", "deep/c", "deep/gone/x", "deep/top.txt", "keep.tmp", "top.txt", "x/.env"] {
        write(&d.path().join(p), p);
    }
    write(&d.path().join(".k5cignore"), "data/\n*.tmp\n!keep.tmp\n/top.txt\ndeep/gone/\n");
    let f = Fake::new(&[], exit(0));
    let (spec, said) = push(&f, d.path(), &["--cwd", "deep"]);
    let all = names(&f);
    assert_eq!(all.iter().map(|n| n.trim_end_matches('/')).collect::<Vec<_>>(), [".k5cignore", "a.txt", "deep", "deep/c", "deep/top.txt", "keep.tmp", "x"]);
    assert_eq!(spec["cwd"], "deep");
    assert!(said.contains("left out 1 file that look like secrets: x/.env"), "{said}");
}

/// A git (a shell script) to put first on PATH, that notes its environment and arguments in
/// `seen` and does as git does.
#[cfg(unix)]
fn noting_git(d: &Path, seen: &Path) -> String {
    let path = std::env::var("PATH").unwrap();
    let real = std::env::split_paths(&path).map(|p| p.join("git")).find(|p| p.is_file()).unwrap();
    let bin = d.join("bin/git");
    write(&bin, &format!("#!/bin/sh\nenv >> '{0}'\necho \"RAN $*\" >> '{0}'\nexec '{1}' \"$@\"\n", seen.display(), real.display()));
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    format!("{}:{path}", bin.parent().unwrap().display())
}

/// Two bytes of a repository's index changed, `xx` to `..`, as a crafted
/// archive could have it: git itself adds no such path.
fn lead_out(repo: &Path, from: &[u8]) {
    let index = repo.join(".git/index");
    let mut b = std::fs::read(&index).unwrap();
    let at = b.windows(from.len()).position(|w| w == from).unwrap();
    b[at..at + 2].copy_from_slice(b"..");
    std::fs::write(&index, b).unwrap();
}

#[test]
fn an_index_that_leads_out_of_the_repository_is_refused() {
    let d = tempfile::tempdir().unwrap();
    write(&d.path().join("out/private"), "not yours");
    git(&d.path().join("out"), &["init", "-q"]);
    #[cfg(unix)]
    let seen = d.path().join("seen");
    #[cfg(unix)]
    let path = noting_git(d.path(), &seen);
    #[cfg(windows)]
    let path = std::env::var("PATH").unwrap();
    let f = Fake::new(&[], exit(0));
    let says = |r: &Path, what: &str| {
        let o = go(k5c(&f.url, &["run", "--", "x"]).current_dir(r).env("PATH", &path));
        assert_eq!(o.status.code(), Some(125), "{}", err(&o));
        assert!(err(&o).contains(&format!("git lists {what}, which isn't in the folder")), "{}", err(&o));
        #[cfg(unix)]
        assert!(!std::fs::read_to_string(&seen).unwrap().lines().any(|l| l.starts_with("RAN ") && l.contains("../")), "git was started outside");
    };
    // A file out there.
    let r = d.path().join("r");
    write(&r.join("xx/out/private"), "x");
    git(&r, &["init", "-q"]);
    git(&r, &["add", "."]);
    std::fs::remove_dir_all(r.join("xx")).unwrap();
    lead_out(&r, b"xx/out");
    says(&r, "../out/private");
    // A submodule that is another repository, and a path with nothing there.
    for (name, at) in [("s", "xx/out"), ("n", "xx/none")] {
        let r = d.path().join(name);
        write(&r.join("a"), "a");
        git(&r, &["init", "-q"]);
        git(&r, &["update-index", "--add", "--cacheinfo", &format!("160000,{},{at}", "1".repeat(40))]);
        lead_out(&r, at.as_bytes());
        says(&r, &at.replace("xx", ".."));
    }
    assert!(f.get().seen.is_empty(), "nothing was asked of the service");
}

#[test]
fn a_repository_that_names_another_folder_as_its_top_is_refused() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().join("home");
    write(&home.join("private.txt"), "not yours");
    write(&home.join("other/code.txt"), "not yours");
    let evil = home.join("dl/evil");
    write(&evil.join("sub/e"), "e");
    for r in [&home, &home.join("other"), &evil] {
        git(r, &["init", "-q"]);
    }
    let f = Fake::new(&[], exit(0));
    // A repository beside it, and one that holds it.
    for top in ["../../../other", "../../.."] {
        git(&evil, &["config", "core.worktree", top]);
        let o = go(k5c(&f.url, &["run", "--", "x"]).current_dir(&evil));
        assert_eq!(o.status.code(), Some(125), "{top}: {}", err(&o));
        assert!(err(&o).contains("core.worktree"), "{top}: {}", err(&o));
    }
    assert!(f.get().seen.is_empty(), "nothing was asked of the service");
    // Its own folder named so is no other folder.
    git(&evil, &["config", "core.worktree", ".."]);
    let (spec, _) = push(&f, &evil.join("sub"), &[]);
    assert_eq!(names(&f).iter().map(|n| n.trim_end_matches('/')).collect::<Vec<_>>(), ["sub", "sub/e"]);
    assert_eq!(spec["cwd"], "sub");
    // A linked worktree and a submodule keep their git data elsewhere, and
    // are pushed as usual; so is a folder with a .git that git skips.
    let r = d.path().join("r");
    write(&r.join("a"), "a");
    git(&r, &["init", "-q"]);
    git(&r, &["add", "."]);
    git(&r, &["commit", "-qm", "x"]);
    git(&r, &["worktree", "add", "-q", "../wt"]);
    git(&r, &["submodule", "--quiet", "add", r.to_str().unwrap(), "sm"]);
    std::fs::create_dir_all(r.join("odd/.git")).unwrap();
    write(&r.join("odd/o"), "o");
    for (at, has) in [("wt", "a"), ("r/sm", "a"), ("r/odd", "odd/o")] {
        let f = Fake::new(&[], exit(0));
        push(&f, &d.path().join(at), &[]);
        assert!(names(&f).iter().any(|n| n == has), "{at}: {:?}", names(&f));
    }
}

#[test]
fn the_git_folder_goes_only_when_asked_for() {
    let d = tempfile::tempdir().unwrap();
    let r = d.path().join("r");
    write(&r.join("a"), "a");
    git(&r, &["init", "-q"]);
    git(&r, &["add", "."]);
    git(&r, &["commit", "-qm", "x"]);
    let f = Fake::new(&[], exit(0));
    push(&f, &r, &[]);
    assert_eq!(names(&f), ["a"]);
    let f = Fake::new(&[], exit(0));
    push(&f, &r, &["--with-git"]);
    assert!(names(&f).contains(&".git/HEAD".to_string()));
    // What arrives is a repository.
    let to = d.path().join("to");
    tar::Archive::new(&f.body("PUT")[..]).unpack(&to).unwrap();
    git(&to, &["log", "-1"]);
    git(&to, &["diff", "--exit-code"]);
    // A worktree's git data is elsewhere.
    git(&r, &["worktree", "add", "-q", "../w"]);
    let o = go(k5c(&f.url, &["run", "--with-git", "--", "x"]).current_dir(d.path().join("w")));
    assert_eq!(o.status.code(), Some(125));
    assert!(err(&o).contains("outside the folder"), "{}", err(&o));
    let f = Fake::new(&[], exit(0));
    push(&f, &d.path().join("w"), &[]);
    assert_eq!(names(&f), ["a"]);
    // A repository git can't read isn't pushed as a plain folder.
    std::fs::write(r.join(".git/HEAD"), "junk").unwrap();
    let f = Fake::new(&[], exit(0));
    let o = go(k5c(&f.url, &["run", "--", "x"]).current_dir(&r));
    assert!(o.status.code() == Some(125) && f.get().seen.is_empty(), "{}", err(&o));
}

#[cfg(unix)] // links and a socket; a_folder_goes_less_what_it_ignores has the rest
#[test]
fn a_folder_outside_git() {
    let d = tempfile::tempdir().unwrap();
    let r = d.path().join("r");
    write(&r.join(".k5cignore"), "# big things\ndata/\n*.tmp\n!keep.tmp\n/top.txt\n");
    for p in ["a.txt", "data/x", "deep/data/y", "deep/b.tmp", "keep.tmp", "top.txt", "deep/top.txt", ".env", "clone/.git/HEAD", "clone/c"] {
        write(&r.join(p), p);
    }
    std::fs::create_dir(r.join("empty")).unwrap();
    symlink("../..", r.join("up")).unwrap();
    std::os::unix::net::UnixListener::bind(r.join("sock")).unwrap();
    let f = Fake::new(&[], exit(0));
    let (spec, said) = push(&f, &r, &["--cwd", "deep"]);
    let all = names(&f);
    let all: Vec<&str> = all.iter().map(|n| n.trim_end_matches('/')).collect();
    assert_eq!(all, [".k5cignore", "a.txt", "clone", "clone/c", "deep", "deep/top.txt", "empty", "keep.tmp", "up"]);
    assert_eq!(spec["cwd"], "deep");
    assert!(said.contains("left out 1 file that look") && said.contains("left out sock: not a file"), "{said}");
    // The ignore file itself can't be a way out.
    std::fs::remove_file(r.join(".k5cignore")).unwrap();
    symlink("../x", r.join(".k5cignore")).unwrap();
    let o = go(k5c(&f.url, &["run", "--", "x"]).current_dir(&r));
    assert!(err(&o).contains(".k5cignore isn't a file"), "{}", err(&o));
}

#[test]
fn a_folder_of_secrets_stays_here_whole() {
    let d = tempfile::tempdir().unwrap();
    for p in ["a.txt", ".ssh/id_rsa", ".ssh/sockets/ctrl", "x/.gnupg/private-keys-v1.d/k", ".config/k5c/old/t", ".config/app/c"] {
        write(&d.path().join(p), p);
    }
    let all = |f: &Fake| names(f).iter().map(|n| n.trim_end_matches('/').to_string()).collect::<Vec<_>>();
    let f = Fake::new(&[], exit(0));
    let (_, said) = push(&f, d.path(), &[]);
    assert_eq!(all(&f), [".config", ".config/app", ".config/app/c", "a.txt", "x"]);
    assert!(said.contains("left out 3 paths that look like secrets: .config/k5c/, .ssh/, x/.gnupg/ (--push-secrets"), "{said}");
    let f = Fake::new(&[], exit(0));
    push(&f, d.path(), &["--push-secrets"]);
    assert!(all(&f).contains(&".ssh/sockets/ctrl".to_string()), "{:?}", all(&f));
}

#[test]
fn k5cs_own_token_is_never_pushed() {
    let d = tempfile::tempdir().unwrap();
    let other = "k5c_other_0therS3cretx";
    let holds = |f: &Fake, s: &str| f.body("PUT").windows(s.len()).any(|w| w == s.as_bytes());
    // The default file, from the home folder; other names for it and copies.
    let at = d.path().join("home");
    let token = at.join(".config/k5c/token");
    write(&token, &format!("{TOKEN}\n"));
    make_private(&token);
    std::fs::hard_link(&token, at.join("hard")).unwrap();
    #[cfg(unix)]
    symlink(&token, at.join("soft")).unwrap();
    write(&at.join("copy"), TOKEN);
    // As long as the token, and not it.
    write(&at.join("same-size"), &"x".repeat(TOKEN.len()));
    write(&at.join("empty"), "");
    for secrets in [false, true] {
        let f = Fake::new(&[], exit(0));
        let args: &[&str] = if secrets { &["run", "--push-secrets", "--", "x"] } else { &["run", "--", "x"] };
        let mut c = k5c(&f.url, args);
        let o = go(home(&mut c, &at).current_dir(&at).env_remove("K5C_TOKEN"));
        assert_eq!(o.status.code(), Some(0), "{}", err(&o));
        assert!(!holds(&f, "s3cretS3CRET"), "--push-secrets {secrets}: {:?}", names(&f));
        let left = |n: &str| !names(&f).iter().any(|x| x == n);
        assert!(left(".config/k5c/token") && left("hard") && left("soft") && left("copy"), "{:?}", names(&f));
        assert!(!left("same-size") && !left("empty"), "{:?}", names(&f));
        assert!(err(&o).contains("left out hard: it's k5c's own token, which is never pushed"), "{}", err(&o));
    }
    // It's one still while K5C_TOKEN is what is used, and when others can
    // read it.
    write(&token, other);
    #[cfg(unix)]
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o644)).unwrap();
    let f = Fake::new(&[], exit(0));
    let o = go(home(&mut k5c(&f.url, &["run", "--push-secrets", "--", "x"]), &at).current_dir(&at));
    assert!(o.status.success() && !holds(&f, "0therS3cret") && !holds(&f, "s3cretS3CRET"), "{}", err(&o));
    // K5C_TOKEN_FILE in the folder, in git and tracked there, named straight
    // or through a link from outside.
    let r = d.path().join("r");
    write(&r.join("sub/tok"), &format!("{TOKEN}\n"));
    write(&r.join("a"), "a");
    git(&r, &["init", "-q"]);
    git(&r, &["add", "."]);
    make_private(&r.join("sub/tok"));
    #[cfg(unix)]
    symlink(r.join("sub/tok"), d.path().join("way")).unwrap();
    for file in if cfg!(unix) { &["sub/tok", "../way"][..] } else { &["sub/tok"] } {
        let f = Fake::new(&[], exit(0));
        let o = go(k5c(&f.url, &["run", "--push-secrets", "--", "x"]).current_dir(&r).env_remove("K5C_TOKEN").env("K5C_TOKEN_FILE", file));
        assert_eq!(o.status.code(), Some(0), "{}", err(&o));
        assert!(!holds(&f, "s3cretS3CRET") && names(&f) == ["a"], "{file}: {:?}", names(&f));
        assert!(err(&o).contains("left out sub/tok: it's k5c's own token"), "{}", err(&o));
    }
}

// ---- the other verbs ----

#[cfg(unix)] // a shell script in place of git
#[test]
fn git_isnt_told_of_the_token() {
    let d = tempfile::tempdir().unwrap();
    let seen = d.path().join("seen");
    let path = noting_git(d.path(), &seen);
    let r = d.path().join("r");
    write(&r.join("a"), "a");
    git(&r, &["init", "-q"]);
    let f = Fake::new(&[], exit(0));
    let mut c = k5c(&f.url, &["run", "--", "x"]);
    c.current_dir(&r).env("PATH", path).env("K5C_TOKEN_FILE", "/some/where");
    let o = go(&mut c);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let seen = std::fs::read_to_string(seen).unwrap();
    assert!(seen.contains("LC_ALL=C") && !seen.contains("K5C_TOKEN"), "{seen}");
}

#[test]
fn what_run_asks_for() {
    let f = Fake::new(&[], exit(0));
    let o = go(k5c(&f.url, &["run", "--no-push", "--size", "l", "--env", "A=b=c", "--env=MINE", "--timeout", "30m", "--network", "none", "--label", "it's", "--", "sh", "-c", "--x"])
        .env("MINE", "here"));
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let spec: Value = serde_json::from_slice(&f.get().seen[0].body).unwrap();
    let want = json!({"argv": ["sh", "-c", "--x"], "env": {"A": "b=c", "MINE": "here"}, "size": "l", "timeout_secs": 1800,
        "network": "none", "label": "it's", "source": false});
    assert_eq!(spec, want);
    assert!(f.get().seen[0].head.contains("\r\nUser-Agent: k5c/"));
    let o = go(&mut k5c(&f.url, &["run", "--no-push", "--size", "xl", "--", "x"]));
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let posts: Vec<Value> = f.get().seen.iter().filter(|s| s.method == "POST" && s.path == "/v1/runs").map(|s| serde_json::from_slice(&s.body).unwrap()).collect();
    assert_eq!(posts.iter().map(|p| p["size"].as_str().unwrap()).collect::<Vec<_>>(), ["l", "xl"]);
}

#[test]
fn detach_prints_the_id_and_nothing_else() {
    let f = Fake::new(&[], None);
    let o = run(&f, &["run", "--no-push", "--detach", "--", "x"]);
    assert_eq!((o.status.code(), out(&o)), (Some(0), format!("{ID}\n")));
    assert!(err(&o).contains(&format!("k5c logs {ID} --follow")));
    assert_eq!(f.count("GET", "/logs"), 0);
    let o = run(&f, &["run", "--no-push", "--detach", "--json", "--", "x"]);
    assert_eq!(serde_json::from_slice::<Value>(&o.stdout).unwrap()["id"], ID);
}

#[test]
fn detach_from_a_run_that_is_dead_already_says_so() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("a"), b"a").unwrap();
    // The push breaks, and by then the run has ended.
    for (end, code) in [
        (json!({"outcome": "cancelled", "reason": "source_timeout"}), 130),
        (json!({"outcome": "failed", "reason": "service_restarted"}), 125),
        // This one did its work: detached and done.
        (json!({"outcome": "exit", "exit_code": 3}), 0),
    ] {
        let mut now = json!({"id": ID, "state": "ended", "size": "m"});
        now.as_object_mut().unwrap().extend(end.as_object().unwrap().clone());
        let f = Fake::new(&[], None).trip("PUT", "/source", Trip::Drop).trip("GET", ID, Trip::Say(200, now.to_string()));
        let o = go(k5c(&f.url, &["run", "--detach", "--", "x"]).current_dir(&d));
        assert_eq!(o.status.code(), Some(code), "{end}: {}", err(&o));
        assert_eq!(out(&o), if code == 0 { format!("{ID}\n") } else { String::new() }, "{end}");
        assert_eq!(err(&o).contains("follow it:"), code == 0, "{end}: {}", err(&o));
        assert!(code == 0 || err(&o).lines().last().unwrap().ends_with(ID), "{}", err(&o));
    }
}

#[test]
fn json_on_the_last_line() {
    let f = Fake::new(&[("out", b"hi\n")], exit(3));
    let o = run(&f, &["run", "--no-push", "--json", "--", "x"]);
    assert_eq!((o.status.code(), out(&o).as_str()), (Some(3), "hi\n"));
    let e = err(&o);
    let v: Value = serde_json::from_str(e.lines().last().unwrap().strip_prefix("[k5c] ").unwrap()).unwrap();
    assert_eq!((v["exit_code"].as_i64(), v["id"].as_str()), (Some(3), Some(ID)));
}

#[test]
fn get_list_cancel_usage_whoami() {
    let f = Fake::new(&[], None);
    run(&f, &["run", "--no-push", "--detach", "--label", "night\u{1b}[2Jly\u{9b}1m", "--", "echo", "it's"]);
    let o = run(&f, &["get", ID]);
    let want = format!("run       {ID}\nstate     queued\ncommand   echo 'it'\\''s'\nlabel     night[2Jly1m\nsize      M\nnetwork   public\ncreated   2026-12-17 20:15:03Z\n");
    assert_eq!(out(&o), want);
    let o = run(&f, &["list"]);
    assert_eq!(out(&o), format!("{ID}  2026-12-17 20:15:03Z  queued     M   night[2Jly1m\n"));
    let o = run(&f, &["list", "--json"]);
    let raw = out(&o);
    assert!(!raw.trim_end().chars().any(char::is_control), "{raw:?}");
    assert_eq!(serde_json::from_str::<Value>(&raw).unwrap()["runs"][0]["label"], "night\u{1b}[2Jly\u{9b}1m");
    let o = run(&f, &["cancel", ID]);
    assert_eq!((o.status.code(), err(&o)), (Some(0), format!("[k5c] cancelling · {ID}\n")));
    let o = run(&f, &["usage", "--month", "2026-11"]);
    assert_eq!(out(&o), "month     2026-11\nruns      3\nbilled    S 0s · M 1h 1m 40s · L 1m 0s\ncost      $0.037\n");
    let o = run(&f, &["usage", "--month", "2026-10"]);
    assert_eq!(out(&o), "month     2026-10\nruns      3\nbilled    S 0s · M 1h 1m 40s · L 1m 0s · XL 2m 0s\ncost      $0.037\n");
    let o = run(&f, &["whoami"]);
    assert_eq!(out(&o), "account   acct_1\ntoken     tok1\nmay       run, usage\nexpires   2026-12-17 20:15:03Z\nlargest   L\ncap       $5.00 a month\nat once   7 running, 50 queued\n");
    let o = run(&f, &["get", "r_ffffffffffffffff"]);
    assert_eq!(o.status.code(), Some(125));
    assert!(err(&o).contains("refused (not_found)"), "{}", err(&o));
}

/// A failure's message can be as long as a paragraph. A list cuts it to its
/// first line, at most 60 characters; get keeps it whole.
#[test]
fn a_list_cuts_a_failure_s_message_and_get_keeps_it() {
    let f = Fake::new(&[], None).with_run();
    let first = format!("the VM didn't start {}", "x".repeat(70));
    {
        let mut s = f.get();
        let r = s.run.as_object_mut().unwrap();
        r.insert("state".into(), json!("ended"));
        r.insert("outcome".into(), json!("failed"));
        r.insert("reason".into(), json!("vm_start_failed"));
        r.insert("message".into(), json!(format!("{first}\nsecond line")));
    }
    let o = run(&f, &["list"]);
    let short: String = first.chars().take(59).chain(['…']).collect();
    assert_eq!(out(&o), format!("{ID}  2026-12-17 20:15:03Z  failed on the service's side (vm_start_failed: {short})  M   true\n"));
    let o = run(&f, &["get", ID]);
    assert!(out(&o).contains(&format!("state     failed on the service's side (vm_start_failed: {first} second line)\n")), "{}", out(&o));
}

#[test]
fn a_list_goes_on_while_the_service_has_more() {
    let id = |n: u32| format!("r_{n:016x}");
    let page = |ns: &[u32], more: Option<bool>| {
        let runs: Vec<Value> = ns.iter().map(|n| json!({"id": id(*n), "state": "queued", "label": format!("run {n}")})).collect();
        let mut v = json!({ "runs": runs });
        if let Some(m) = more {
            v["more"] = json!(m);
        }
        Trip::Say(200, v.to_string())
    };
    let asked = |f: &Fake| f.get().seen.iter().map(|s| s.path.strip_prefix("/v1/runs?").unwrap().to_string()).collect::<Vec<_>>();
    let shown = |o: &Output| out(o).lines().map(|l| l.split("run ").last().unwrap().to_string()).collect::<Vec<_>>();

    // Pages shorter than asked for, to the end.
    let f = Fake::new(&[], None).trip("GET", "/v1/runs", page(&[9, 8], Some(true))).trip("GET", "/v1/runs", page(&[7], Some(true))).trip("GET", "/v1/runs", page(&[6], Some(false)));
    let o = run(&f, &["list"]);
    assert_eq!((o.status.code(), shown(&o)), (Some(0), vec!["9".into(), "8".into(), "7".into(), "6".into()]), "{}", err(&o));
    assert_eq!(asked(&f), ["limit=50".to_string(), format!("limit=48&before={}", id(8)), format!("limit=47&before={}", id(7))]);
    assert_eq!(err(&o), "", "nothing is left out");

    // As many as asked for, and the service has others.
    let f = Fake::new(&[], None).trip("GET", "/v1/runs", page(&[9, 8], Some(true))).trip("GET", "/v1/runs", page(&[7], Some(true)));
    let o = run(&f, &["list", "--limit", "3"]);
    assert_eq!((shown(&o).len(), asked(&f).len()), (3, 2));
    assert_eq!(err(&o), "[k5c] only the newest 3 runs; --limit 12 shows more\n");
    let f = Fake::new(&[], None).trip("GET", "/v1/runs", page(&[9, 8], Some(true)));
    let o = run(&f, &["list", "--limit=2", "--json"]);
    let v: Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!((v["runs"].as_array().unwrap().len(), &v["more"], err(&o).as_str()), (2, &json!(true), ""));

    // A service that doesn't say whether there are more has given them all;
    // one that gives more than asked for is cut.
    let f = Fake::new(&[], None).trip("GET", "/v1/runs", page(&[9, 8, 7], None));
    let o = run(&f, &["list", "--json"]);
    let v: Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!((v["runs"].as_array().unwrap().len(), v.get("more"), asked(&f).len()), (3, None, 1));
    let f = Fake::new(&[], None).trip("GET", "/v1/runs", page(&[9, 8, 7], None));
    let o = run(&f, &["list", "--limit", "2"]);
    assert!(shown(&o) == ["9", "8"] && err(&o).contains("only the newest 2 runs"), "{}", err(&o));

    // Never more at once than the service gives.
    let f = Fake::new(&[], None).trip("GET", "/v1/runs", page(&[9], Some(false)));
    run(&f, &["list", "--limit", "1000"]);
    assert_eq!(asked(&f), ["limit=200"]);

    // Answers that would never end, or that aren't a list.
    let round = Fake::new(&[], None).trip("GET", "/v1/runs", page(&[9, 8], Some(true))).trip("GET", "/v1/runs", page(&[9], Some(true)));
    let empty = Fake::new(&[], None).trip("GET", "/v1/runs", page(&[], Some(true)));
    let array = Fake::new(&[], None).trip("GET", "/v1/runs", Trip::Say(200, "[]".into()));
    let odd = Fake::new(&[], None).trip("GET", "/v1/runs", Trip::Say(200, json!({"runs": [{"id": "../me"}], "more": true}).to_string()));
    for (f, says) in [(round, "the same run twice"), (empty, "with no runs in it"), (array, "a list k5c can't read"), (odd, "a list k5c can't read")] {
        let o = run(&f, &["list"]);
        assert_eq!((o.status.code(), out(&o).as_str()), (Some(125), ""), "{says}");
        assert!(err(&o).contains(says), "{}", err(&o));
    }
}

#[test]
fn a_list_has_an_end_in_bytes_and_in_pages() {
    let page = |n: usize, label: usize| Trip::Say(200, json!({"runs": [{"id": format!("r_{n:016x}"), "state": "queued", "label": "x".repeat(label)}], "more": true}).to_string());
    // Three answers of 11 MiB, one run in each.
    let mut f = Fake::new(&[], None);
    for n in 0..4 {
        f = f.trip("GET", "/v1/runs", page(n, 11 << 20));
    }
    let o = run(&f, &["list", "--limit", "1000"]);
    assert_eq!((o.status.code(), out(&o).as_str(), f.get().seen.len()), (Some(125), "", 3), "{}", err(&o));
    assert!(err(&o).contains("more than 32 MiB to list: ask for fewer with --limit"), "{}", err(&o));
    // Two of them are fine.
    let f = Fake::new(&[], None).trip("GET", "/v1/runs", page(0, 11 << 20)).trip("GET", "/v1/runs", page(1, 11 << 20));
    assert_eq!(run(&f, &["list", "--limit", "2"]).status.code(), Some(0));
    // Small answers, one run in each.
    let mut f = Fake::new(&[], None);
    for n in 0..70 {
        f = f.trip("GET", "/v1/runs", page(n, 1));
    }
    let o = run(&f, &["list", "--limit", "1000"]);
    assert_eq!((o.status.code(), out(&o).as_str(), f.get().seen.len()), (Some(125), "", 64), "{}", err(&o));
    assert!(err(&o).contains("a list in too many pages"), "{}", err(&o));
}

#[test]
fn help_needs_no_setup() {
    for args in [&["--help"][..], &["help", "run"], &["run", "--help"], &["logs", "-h"], &["get", "--help"], &["list", "--help"], &["wait", "--help"],
        &["cancel", "--help"], &["usage", "--help"], &["whoami", "--help"], &["version", "--help"], &["version"], &["--version"]] {
        let o = go(k5c("", args).env_remove("K5C_TOKEN"));
        assert_eq!(o.status.code(), Some(0), "{args:?}");
        assert!(out(&o).starts_with("k5c") && o.stderr.is_empty(), "{args:?}");
    }
}

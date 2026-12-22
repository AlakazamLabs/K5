//! The whole session over a socketpair, with the host's side played by
//! `k5-guest-proto`'s own checks: whatever the guest sends must pass
//! [`check_guest_stream`], the host's full decode.

#![cfg(unix)]

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use k5_guest::session::{serve, Config, Ended};
use k5_guest_proto::{check_guest_stream, Caps, Event, Hello, HostFrame, Secrets, Start, PROTO, STDERR, STDOUT};

fn cfg(dir: &std::path::Path) -> Config {
    Config {
        version: "test".into(),
        src: dir.join("src"),
        env: vec![("PATH".into(), std::env::var("PATH").unwrap()), ("BASE".into(), "base".into())],
        cgroup: None,
        reap_all: false,
        stats_every: Duration::from_secs(60),
        grace: Duration::from_millis(300),
    }
}

fn start(sh: &str) -> Start {
    Start { argv: vec!["/bin/sh".into(), "-c".into(), sh.into()], env: vec![], cwd: String::new(), timeout_secs: 60, secrets: false }
}

fn tar(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut b = tar::Builder::new(Vec::new());
    for (n, body) in files {
        let mut h = tar::Header::new_gnu();
        h.set_size(body.len() as u64);
        h.set_mode(0o644);
        b.append_data(&mut h, n, *body).unwrap();
    }
    b.into_inner().unwrap()
}

fn job(s: Start, source: &[u8]) -> Vec<HostFrame> {
    let mut v = vec![HostFrame::Hello(Hello { proto: PROTO }), HostFrame::Start(s)];
    v.extend(source.chunks(1000).map(|c| HostFrame::SourceChunk(c.to_vec())));
    v.extend([HostFrame::SourceEnd, HostFrame::Run]);
    v
}

struct Got {
    ended: Ended,
    events: Vec<Event>,
    took: Duration,
}

impl Got {
    fn out(&self, want: u8) -> String {
        let mut b = Vec::new();
        for e in &self.events {
            if let Event::Out { stream, bytes } = e {
                if *stream == want {
                    b.extend_from_slice(bytes);
                }
            }
        }
        String::from_utf8(b).unwrap()
    }
    fn exit(&self) -> (Option<i32>, Option<i32>, bool) {
        match self.events.last() {
            Some(Event::Exit(x)) => (x.guest_claims().code, x.guest_claims().signal, x.guest_claims().timed_out),
            e => panic!("no Exit last: {e:?}"),
        }
    }
    fn fail(&self) -> &str {
        match self.events.last() {
            Some(Event::Fail(f)) => &f.code,
            e => panic!("no Fail last: {e:?}"),
        }
    }
}

/// Send `frames` (all of them before reading, as the node does), then
/// `later` after `wait`, and check everything that comes back.
fn play(frames: Vec<HostFrame>, later: Option<(Duration, HostFrame)>) -> Got {
    let d = tempfile::tempdir().unwrap();
    let c = cfg(d.path());
    let (mut host, guest) = UnixStream::pair().unwrap();
    let t = Instant::now();
    let g = std::thread::spawn(move || (serve(guest, &c), d));
    for f in frames {
        host.write_all(&f.encode().unwrap()).unwrap();
    }
    if let Some((wait, f)) = later {
        std::thread::sleep(wait);
        host.write_all(&f.encode().unwrap()).unwrap();
    }
    let mut b = Vec::new();
    host.read_to_end(&mut b).unwrap();
    let (ended, _d) = g.join().unwrap();
    Got { ended, events: check_guest_stream(&b, Caps::default()).expect("the host accepts every frame"), took: t.elapsed() }
}

#[test]
fn a_job_runs_in_its_source_and_reports_its_output_and_code() {
    let mut s = start("cat a/hello.txt; echo $BASE $MINE; echo oops >&2; exit 7");
    s.env = vec![("MINE".into(), "mine".into())];
    let g = play(job(s, &tar(&[("a/hello.txt", b"hello\n")])), None);
    assert_eq!(g.out(STDOUT), "hello\nbase mine\n");
    assert_eq!(g.out(STDERR), "oops\n");
    assert_eq!(g.exit(), (Some(7), None, false));
    assert!(matches!(g.events[0], Event::Ready { .. }));
    assert!(matches!(g.ended, Ended::Exit(_)));
}

#[test]
fn the_working_folder_is_inside_the_source() {
    let mut s = start("pwd; ls");
    s.cwd = "a/b".into();
    let g = play(job(s, &tar(&[("a/b/f", b"")])), None);
    let out = g.out(STDOUT);
    assert!(out.contains("/src/a/b\n") && out.ends_with("f\n"), "{out}");
}

#[test]
fn secrets_reach_only_the_environment() {
    let mut s = start("echo $TOKEN");
    s.secrets = true;
    let mut f = job(s, &tar(&[]));
    f.insert(2, HostFrame::Secrets(Secrets { env: vec![("TOKEN".into(), "planted".into())] }));
    assert_eq!(play(f, None).out(STDOUT), "planted\n");

    // Promised but never sent: no run.
    let mut s = start("echo ran");
    s.secrets = true;
    assert_eq!(play(job(s, &tar(&[])), None).fail(), "protocol");
}

/// All of it, in order, even when the job prints far more than a pipe or a
/// socket holds and exits at once.
#[test]
fn no_output_is_lost_at_the_end() {
    let g = play(job(start("i=0; while [ $i -lt 60000 ]; do echo \"line $i\"; i=$((i+1)); done"), &tar(&[])), None);
    let want: String = (0..60000).map(|i| format!("line {i}\n")).collect();
    assert!(g.out(STDOUT) == want, "{} bytes of {}", g.out(STDOUT).len(), want.len());
    assert_eq!(g.exit(), (Some(0), None, false));
}

#[test]
fn a_missing_program_exits_127_like_a_shell() {
    let mut s = start("");
    s.argv = vec!["no-such-program-here".into()];
    let g = play(job(s, &tar(&[])), None);
    assert_eq!(g.exit(), (Some(127), None, false));
    assert!(g.out(STDERR).contains("no-such-program-here"));
}

#[test]
fn a_bad_source_is_reported_after_everything_was_read() {
    // Garbage first, then more than any buffer on the way holds.
    let mut src = vec![0xffu8; 4096];
    src.resize(8 << 20, 1);
    assert_eq!(play(job(start("echo ran"), &src), None).fail(), "source_bad");
}

#[test]
fn a_timeout_stops_the_command_even_if_it_ignores_term() {
    let mut s = start("trap '' TERM; echo up; while :; do sleep 0.1; done");
    s.timeout_secs = 1;
    let g = play(job(s, &tar(&[])), None);
    let (code, sig, timed_out) = g.exit();
    assert_eq!((code, sig, timed_out), (None, Some(libc::SIGKILL), true));
    assert_eq!(g.out(STDOUT), "up\n");
    assert!(g.took >= Duration::from_millis(1200) && g.took < Duration::from_secs(10), "{:?}", g.took);
}

/// A host that reads nothing for a while: the output fills the stream and
/// an output thread waits on it. The timeout still stops the command on
/// time, with periodic stats due all along.
#[test]
fn a_full_stream_does_not_hold_up_the_timeout() {
    let d = tempfile::tempdir().unwrap();
    let mut c = cfg(d.path());
    c.stats_every = Duration::from_millis(20);
    let pidf = d.path().join("pid");
    let mut s = start("echo $$ > \"$PIDF\"; while :; do echo aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa; done");
    s.env = vec![("PIDF".into(), pidf.to_str().unwrap().into())];
    s.timeout_secs = 1;
    let (mut host, guest) = UnixStream::pair().unwrap();
    let g = std::thread::spawn(move || serve(guest, &c));
    for f in job(s, &tar(&[])) {
        host.write_all(&f.encode().unwrap()).unwrap();
    }
    std::thread::sleep(Duration::from_secs(4));
    let pid: i32 = std::fs::read_to_string(&pidf).unwrap().trim().parse().unwrap();
    // SAFETY: signal 0 only asks whether the process is there.
    let running = unsafe { libc::kill(pid, 0) } == 0;
    // Read now in any case, so nothing is left running.
    let mut b = Vec::new();
    host.read_to_end(&mut b).unwrap();
    assert!(matches!(g.join().unwrap(), Ended::Exit(_)));
    assert!(!running, "the command still ran 3 s after its timeout");
    match check_guest_stream(&b, Caps::default()).unwrap().last() {
        Some(Event::Exit(x)) => assert!(x.guest_claims().timed_out),
        e => panic!("no Exit last: {e:?}"),
    }
}

#[test]
fn a_cancel_stops_the_command_and_still_ends_with_exit() {
    let g = play(job(start("sleep 60"), &tar(&[])), Some((Duration::from_millis(300), HostFrame::Cancel)));
    assert_eq!(g.exit(), (None, Some(libc::SIGTERM), false));
    assert!(g.took < Duration::from_secs(10));
}

/// A leftover child that holds the output pipe can't hold the job open.
#[test]
fn what_the_command_left_running_ends_with_it() {
    let g = play(job(start("sleep 60 & echo $!"), &tar(&[])), None);
    assert_eq!(g.exit(), (Some(0), None, false));
    assert!(g.took < Duration::from_secs(5), "{:?}", g.took);
    let pid: i32 = g.out(STDOUT).trim().parse().unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    // SAFETY: signal 0 only asks whether the process is there.
    while unsafe { libc::kill(pid, 0) } == 0 {
        assert!(Instant::now() < until, "the leftover is still running");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_host_going_away_stops_the_command() {
    let d = tempfile::tempdir().unwrap();
    let c = cfg(d.path());
    let (mut host, guest) = UnixStream::pair().unwrap();
    let t = Instant::now();
    let g = std::thread::spawn(move || serve(guest, &c));
    for f in job(start("sleep 60"), &tar(&[])) {
        host.write_all(&f.encode().unwrap()).unwrap();
    }
    std::thread::sleep(Duration::from_millis(200));
    drop(host);
    assert!(matches!(g.join().unwrap(), Ended::HostGone(_)));
    assert!(t.elapsed() < Duration::from_secs(10));
}

/// A `Start` whose time limit would overflow the guest's clock, sent as
/// raw bytes: refused, nothing run, no panic.
#[test]
fn a_time_limit_past_the_bound_is_refused() {
    let d = tempfile::tempdir().unwrap();
    let c = cfg(d.path());
    let ran = d.path().join("ran");
    let (mut host, guest) = UnixStream::pair().unwrap();
    let g = std::thread::spawn(move || serve(guest, &c));
    let p = format!(r#"{{"argv":["/bin/sh","-c","touch {}"],"env":[],"cwd":"","timeout_secs":{},"secrets":false}}"#, ran.display(), u64::MAX);
    let mut b = HostFrame::Hello(Hello { proto: PROTO }).encode().unwrap();
    b.extend((p.len() as u32).to_be_bytes());
    b.push(0x02);
    b.extend(p.as_bytes());
    for f in [HostFrame::SourceChunk(tar(&[])), HostFrame::SourceEnd, HostFrame::Run] {
        b.extend(f.encode().unwrap());
    }
    host.write_all(&b).unwrap();
    let mut got = Vec::new();
    host.read_to_end(&mut got).unwrap();
    assert!(!matches!(g.join().expect("no panic"), Ended::Exit(_)));
    assert!(!ran.exists());
}

#[test]
fn frames_out_of_order_never_run_anything() {
    let hello = || HostFrame::Hello(Hello { proto: PROTO });
    let s = || HostFrame::Start(start("echo ran"));
    for (what, f) in [
        ("no Hello", vec![s()]),
        ("no Start", vec![hello(), HostFrame::Run]),
        ("no SourceEnd", vec![hello(), s(), HostFrame::Run]),
        ("secrets nobody asked for", vec![hello(), s(), HostFrame::Secrets(Secrets { env: vec![] })]),
        ("source after its end", vec![hello(), s(), HostFrame::SourceEnd, HostFrame::SourceChunk(vec![0; 10])]),
    ] {
        let g = play(f, None);
        assert_eq!(g.fail(), "protocol", "{what}");
        assert_eq!(g.out(STDOUT), "", "{what}");
    }
    assert_eq!(play(vec![hello(), s(), HostFrame::Cancel], None).fail(), "cancelled");
}

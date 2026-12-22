//! One job over the stream to the host.
//!
//! The host sends everything (`Hello`, `Start`, `Secrets` if `Start` said
//! so, the source, `SourceEnd`, `Run`) before it reads much, so this end
//! keeps reading to `Run` even when the source is already known to be bad,
//! and reports then. After `Run` the host sends only `Cancel`.
//!
//! The end is in a fixed order: the command's own exit, then everything
//! else it started is killed, then the rest of its output is sent, then
//! the stats, then `Exit`, always last.

use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, sync_channel, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use k5_guest_proto::{Caps, Decoder, Exit, Fail, GuestFrame, HostFrame, Ready, Start, Stats, MESSAGE_MAX, PROTO, STDERR, STDOUT, TIMEOUT_MAX};

use crate::cgroup::JobCgroup;
use crate::unpack::{unpack, Chunks};

/// Output bytes per frame.
const OUT_CHUNK: usize = 64 * 1024;
const READ_CHUNK: usize = 64 * 1024;
/// How long the command's output may take to drain once everything that
/// could write to it has been killed.
const DRAIN: Duration = Duration::from_secs(10);

pub struct Config {
    /// What `Ready` says.
    pub version: String,
    /// The source goes here; the command's working folder is inside it.
    pub src: PathBuf,
    /// The command's environment before the job's own.
    pub env: Vec<(String, String)>,
    pub cgroup: Option<JobCgroup>,
    /// PID 1: reap every orphan, not only the command.
    pub reap_all: bool,
    pub stats_every: Duration,
    /// From SIGTERM to SIGKILL at a timeout or a cancel.
    pub grace: Duration,
}

/// How a session ended, for this program's own log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    Exit(Exit),
    Fail(Fail),
    /// The host closed or broke the stream.
    HostGone(String),
}

// ── The stream ────────────────────────────────────────────────────────

struct Frames {
    s: UnixStream,
    dec: Decoder<HostFrame>,
    buf: Vec<u8>,
}

impl Frames {
    fn new(s: UnixStream) -> Self {
        Frames { s, dec: Decoder::new(), buf: vec![0; READ_CHUNK] }
    }

    fn next(&mut self) -> Result<HostFrame, String> {
        loop {
            if let Some(f) = self.dec.next().map_err(|e| e.to_string())? {
                return Ok(f);
            }
            match self.s.read(&mut self.buf) {
                Ok(0) => return Err("the host closed the stream".into()),
                Ok(n) => self.dec.push(&self.buf[..n]).map_err(|e| e.to_string())?,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(format!("read from the host: {e}")),
            }
        }
    }
}

/// Everything this end sends, one whole frame at a time. After the last
/// frame it is closed, so a late output thread can't write past `Exit`.
struct Wire {
    s: UnixStream,
    closed: bool,
    out_left: u64,
}

#[derive(Clone)]
struct Out(Arc<Mutex<Wire>>);

impl Out {
    fn new(s: UnixStream) -> Self {
        Out(Arc::new(Mutex::new(Wire { s, closed: false, out_left: Caps::default().out_bytes })))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Wire> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn send(&self, f: &GuestFrame) -> Result<(), String> {
        let b = f.encode().map_err(|e| e.to_string())?;
        let mut g = self.lock();
        if g.closed {
            return Err("closed".into());
        }
        g.s.write_all(&b).map_err(|e| format!("write to the host: {e}"))
    }

    /// The last frame. It is written, and the stream closed, under one
    /// hold of the lock: no output thread can write between the two.
    fn end(&self, f: &GuestFrame) -> Result<(), String> {
        let b = f.encode().map_err(|e| e.to_string());
        let mut g = self.lock();
        let r = match b {
            _ if g.closed => Err("closed".into()),
            Ok(b) => g.s.write_all(&b).map_err(|e| format!("write to the host: {e}")),
            Err(e) => Err(e),
        };
        g.closed = true;
        let _ = g.s.shutdown(std::net::Shutdown::Write);
        r
    }

    /// Output, up to the protocol's cap for one job; the rest is dropped
    /// (the host ends a session that goes past it).
    fn output(&self, stream: u8, b: &[u8]) -> Result<(), String> {
        let n = {
            let mut g = self.lock();
            let n = (b.len() as u64).min(g.out_left);
            g.out_left -= n;
            n as usize
        };
        if n == 0 {
            return Ok(());
        }
        self.send(&GuestFrame::Out(stream, b[..n].to_vec()))
    }
}

fn fail(code: &str, message: impl Into<String>) -> Fail {
    let mut message: String = message.into();
    while message.len() > MESSAGE_MAX {
        message.pop();
    }
    Fail { code: code.into(), message }
}

// ── Before the command ────────────────────────────────────────────────

struct Job {
    start: Start,
    secrets: SecretEnv,
}

/// The job's secrets, wiped when dropped, as k2-node's frame worker wipes
/// its buffer: the `Job` goes as soon as the
/// command is spawned. Not wiped: the copies the command's own environment
/// holds (the job's to keep), `std::process::Command`'s, and serde's and the
/// frame decoder's transient buffers.
#[derive(Default)]
struct SecretEnv(Vec<(String, String)>);

impl Drop for SecretEnv {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

/// Every name and value zeroed in place (their memory too, not only their
/// length).
fn wipe(env: &mut [(String, String)]) {
    use zeroize::Zeroize;
    for (k, v) in env {
        k.zeroize();
        v.zeroize();
    }
}

enum Setup {
    Run(Job),
    Fail(Fail),
    Gone(String),
}

fn setup(h: &mut Frames, out: &Out, cfg: &Config) -> Setup {
    let order = |what: &str| Setup::Fail(fail("protocol", format!("expected {what}")));
    match h.next() {
        Ok(HostFrame::Hello(_)) => {}
        Ok(_) => return order("Hello"),
        Err(e) => return Setup::Gone(e),
    }
    if let Err(e) = out.send(&GuestFrame::Ready(Ready { proto: PROTO, guest_version: cfg.version.clone() })) {
        return Setup::Gone(e);
    }
    let start = match h.next() {
        Ok(HostFrame::Start(s)) => s,
        Ok(_) => return order("Start"),
        Err(e) => return Setup::Gone(e),
    };
    let (tx, rx) = sync_channel::<Vec<u8>>(4);
    let dir = cfg.src.clone();
    let unpacker = std::thread::spawn(move || unpack(Chunks::new(rx), &dir));
    // `tx` is dropped by the time this returns, so the unpacker ends too:
    // it is waited for on every path, and nothing writes to the source
    // folder once the session goes on.
    let read = read_source(h, &start, tx);
    let unpacked = unpacker.join();
    let secrets = match read {
        Ok(s) => s,
        Err(Stop::Fail(f)) => return Setup::Fail(f),
        Err(Stop::Gone(e)) => return Setup::Gone(e),
    };
    match unpacked {
        Ok(Ok(_)) => Setup::Run(Job { start, secrets: secrets.unwrap_or_default() }),
        Ok(Err(e)) => Setup::Fail(fail("source_bad", e)),
        Err(_) => Setup::Fail(fail("internal", "the unpacker panicked")),
    }
}

/// Why the setup stopped before `Run`.
enum Stop {
    Fail(Fail),
    Gone(String),
}

/// The source, the secrets if `Start` said so, then `Run`.
fn read_source(h: &mut Frames, start: &Start, tx: SyncSender<Vec<u8>>) -> Result<Option<SecretEnv>, Stop> {
    let order = |what: &str| Stop::Fail(fail("protocol", format!("expected {what}")));
    let mut secrets = None;
    let mut tx = Some(tx);
    loop {
        match h.next() {
            // A failed unpack has dropped its end: keep reading to `Run`.
            Ok(HostFrame::SourceChunk(b)) => match &tx {
                Some(t) => drop(t.send(b)),
                None => return Err(order("Run")),
            },
            Ok(HostFrame::SourceEnd) => {
                if tx.take().is_none() {
                    return Err(order("Run"));
                }
            }
            Ok(HostFrame::Secrets(s)) if start.secrets && secrets.is_none() => secrets = Some(SecretEnv(s.env)),
            Ok(HostFrame::Run) => break,
            Ok(HostFrame::Cancel) => return Err(Stop::Fail(fail("cancelled", "cancelled before the command started"))),
            Ok(_) => return Err(order("the source, then Run")),
            Err(e) => return Err(Stop::Gone(e)),
        }
    }
    if tx.is_some() {
        return Err(order("SourceEnd before Run"));
    }
    if start.secrets && secrets.is_none() {
        return Err(order("Secrets before Run"));
    }
    Ok(secrets)
}

// ── The command ───────────────────────────────────────────────────────

enum Ev {
    /// The command's raw wait status.
    Ended(i32),
    /// Its status can't be had (something else reaped it).
    Lost,
    Cancel,
    HostGone(String),
}

fn spawn(job: &Job, cfg: &Config) -> std::io::Result<std::process::Child> {
    let cwd = if job.start.cwd.is_empty() { cfg.src.clone() } else { cfg.src.join(&job.start.cwd) };
    let mut c = Command::new(&job.start.argv[0]);
    c.args(&job.start.argv[1..]).env_clear();
    for (k, v) in cfg.env.iter().chain(&job.start.env).chain(&job.secrets.0) {
        c.env(k, v);
    }
    c.current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let procs = match &cfg.cgroup {
        Some(g) => Some(std::fs::OpenOptions::new().write(true).open(g.procs_file("cmd"))?),
        None => None,
    };
    // SAFETY: between fork and exec only setsid, write, open and close are
    // called (async-signal-safe), on an fd and static strings made before.
    unsafe {
        c.pre_exec(move || {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if let Some(f) = &procs {
                if libc::write(f.as_raw_fd(), c"0".as_ptr().cast(), 1) != 1 {
                    return Err(std::io::Error::last_os_error());
                }
                crate::oom_score_job();
            }
            Ok(())
        });
    }
    c.spawn()
}

/// Wait for the command on its own thread; as PID 1 also reap whatever
/// else ends, until the VM does.
fn wait_for(pid: i32, reap_all: bool, tx: Sender<Ev>) {
    std::thread::spawn(move || loop {
        let mut st = 0;
        // SAFETY: waitpid with a valid status pointer.
        let r = unsafe { libc::waitpid(if reap_all { -1 } else { pid }, &mut st, 0) };
        if r == pid {
            let _ = tx.send(Ev::Ended(st));
            if !reap_all {
                return;
            }
        } else if r < 0 {
            match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::EINTR) => {}
                _ if reap_all => std::thread::sleep(Duration::from_millis(50)),
                _ => {
                    let _ = tx.send(Ev::Lost);
                    return;
                }
            }
        }
    });
}

/// The command's process group, and the whole job cgroup when there is one.
fn signal(pid: i32, cg: Option<&JobCgroup>, sig: i32) {
    // SAFETY: plain kill calls; `pid` leads its own group (setsid).
    unsafe { libc::kill(-pid, sig) };
    if let Some(g) = cg {
        if sig == libc::SIGKILL && g.kill_all().is_ok() {
            return;
        }
        for p in g.pids() {
            // SAFETY: as above.
            unsafe { libc::kill(p, sig) };
        }
    }
}

fn pump(mut r: impl Read + Send + 'static, stream: u8, out: Out, done: Sender<()>) {
    std::thread::spawn(move || {
        let mut b = vec![0u8; OUT_CHUNK];
        loop {
            match r.read(&mut b) {
                Ok(0) => break,
                // Keep reading when the host is gone, so the command
                // doesn't block on a full pipe while it is being stopped.
                Ok(n) => drop(out.output(stream, &b[..n])),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        let _ = done.send(());
    });
}

fn stats(cfg: &Config) -> Stats {
    let cg = cfg.cgroup.as_ref();
    Stats { cpu_ms: cg.and_then(|g| g.cpu_ms()), peak_rss_bytes: cg.and_then(|g| g.peak_bytes()), disk_used_bytes: disk_used(&cfg.src) }
}

fn disk_used(p: &std::path::Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    // SAFETY: a zeroed statvfs is valid for the kernel to fill; the path is
    // NUL-terminated.
    let mut v: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut v) } != 0 {
        return None;
    }
    #[allow(clippy::unnecessary_cast)]
    Some((v.f_blocks as u64).saturating_sub(v.f_bfree as u64).saturating_mul(v.f_frsize as u64))
}

/// The raw wait status as `Exit`'s code and signal.
fn status(st: i32) -> (Option<i32>, Option<i32>) {
    if libc::WIFEXITED(st) {
        (Some(libc::WEXITSTATUS(st)), None)
    } else {
        (None, Some(libc::WTERMSIG(st)))
    }
}

fn run(h: Frames, out: &Out, job: Job, cfg: &Config) -> Ended {
    // `Start::check` bounds it; the clamp keeps the clock arithmetic below
    // from overflowing whatever arrives.
    let timeout = Duration::from_secs(job.start.timeout_secs.clamp(1, TIMEOUT_MAX));
    let mut child = match spawn(&job, cfg) {
        Ok(c) => c,
        Err(e) => {
            // What a shell says and returns for it.
            let code = if e.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 };
            let _ = out.output(STDERR, format!("k5-guest: can't run {}: {e}\n", job.start.argv[0]).as_bytes());
            return exit(out, Exit { code: Some(code), signal: None, oom_in_guest: false, timed_out: false });
        }
    };
    drop(job);
    let pid = child.id() as i32;
    let (tx, rx) = channel();
    let (done_tx, done_rx) = channel();
    pump(child.stdout.take().expect("piped"), STDOUT, out.clone(), done_tx.clone());
    pump(child.stderr.take().expect("piped"), STDERR, out.clone(), done_tx);
    wait_for(pid, cfg.reap_all, tx.clone());
    std::thread::spawn(move || {
        let mut h = h;
        loop {
            let ev = match h.next() {
                Ok(HostFrame::Cancel) => Ev::Cancel,
                Ok(_) => continue,
                Err(e) => Ev::HostGone(e),
            };
            let gone = matches!(ev, Ev::HostGone(_));
            if tx.send(ev).is_err() || gone {
                return;
            }
        }
    });

    // The periodic stats go out on a thread of their own: an output thread
    // that waits on a slow host holds the stream, and this loop must still
    // see the timeout, a cancel and the host going. A tick that finds the
    // last one still unsent is dropped.
    let (stats_tx, stats_rx) = sync_channel::<Stats>(1);
    {
        let out = out.clone();
        std::thread::spawn(move || {
            for s in stats_rx {
                let _ = out.send(&GuestFrame::Stats(s));
            }
        });
    }

    let cg = cfg.cgroup.as_ref();
    let deadline = Instant::now() + timeout;
    let mut next_stats = Instant::now() + cfg.stats_every;
    let mut kill_at: Option<Instant> = None;
    let (mut timed_out, mut gone) = (false, None);
    let st = loop {
        let now = Instant::now();
        if let Some(k) = kill_at {
            if now >= k {
                signal(pid, cg, libc::SIGKILL);
                // Until the wait thread reports it.
                kill_at = Some(now + Duration::from_secs(1));
            }
        } else if now >= deadline {
            timed_out = true;
            signal(pid, cg, libc::SIGTERM);
            kill_at = Some(now + cfg.grace);
        }
        if now >= next_stats {
            let _ = stats_tx.try_send(stats(cfg));
            next_stats = now + cfg.stats_every;
        }
        let wake = next_stats.min(kill_at.unwrap_or(deadline));
        match rx.recv_timeout(wake.saturating_duration_since(Instant::now())) {
            Ok(Ev::Ended(st)) => break Some(st),
            // No status will come: say so instead of an exit.
            Ok(Ev::Lost) | Err(RecvTimeoutError::Disconnected) => break None,
            Ok(Ev::Cancel) if kill_at.is_none() => {
                signal(pid, cg, libc::SIGTERM);
                kill_at = Some(Instant::now() + cfg.grace);
            }
            Ok(Ev::Cancel) => {}
            Ok(Ev::HostGone(e)) => {
                // Nobody is listening: stop at once.
                gone = Some(e);
                kill_at = Some(Instant::now());
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    };
    drop(stats_tx);
    // Whatever the command left running ends with it, as on any node; then
    // its pipes close and the rest of the output drains.
    signal(pid, cg, libc::SIGKILL);
    let until = Instant::now() + DRAIN;
    for _ in 0..2 {
        if done_rx.recv_timeout(until.saturating_duration_since(Instant::now())).is_err() {
            break;
        }
    }
    if let Some(e) = gone {
        return Ended::HostGone(e);
    }
    let Some(st) = st else {
        let f = fail("internal", "the command's exit status was lost");
        return match out.end(&GuestFrame::Fail(f.clone())) {
            Ok(()) => Ended::Fail(f),
            Err(e) => Ended::HostGone(e),
        };
    };
    let (code, sig) = status(st);
    let oom_in_guest = code != Some(0) && cg.is_some_and(|g| g.oom_kills() > 0);
    let _ = out.send(&GuestFrame::Stats(stats(cfg)));
    exit(out, Exit { code, signal: sig, oom_in_guest, timed_out })
}

fn exit(out: &Out, x: Exit) -> Ended {
    match out.end(&GuestFrame::Exit(x.clone())) {
        Ok(()) => Ended::Exit(x),
        Err(e) => Ended::HostGone(e),
    }
}

/// Run one job over `s`. Returns once the last frame is written and this
/// end's writes are shut down.
pub fn serve(s: UnixStream, cfg: &Config) -> Ended {
    let out = match s.try_clone() {
        Ok(w) => Out::new(w),
        Err(e) => return Ended::HostGone(format!("dup the stream: {e}")),
    };
    let mut h = Frames::new(s);
    match setup(&mut h, &out, cfg) {
        Setup::Run(job) => run(h, &out, job, cfg),
        Setup::Gone(e) => Ended::HostGone(e),
        Setup::Fail(f) => match out.end(&GuestFrame::Fail(f.clone())) {
            Ok(()) => Ended::Fail(f),
            Err(e) => Ended::HostGone(e),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A wiped secret's bytes are zero where they were, its whole
    /// allocation, before that memory is given back.
    #[test]
    fn a_wiped_secret_is_zero_in_memory() {
        let mut env = vec![("TOKEN".to_string(), "k5-secret-value-0123456789".to_string())];
        let mut v = std::mem::take(&mut env[0].1);
        v.reserve(64);
        let (p, cap) = (v.as_ptr(), v.capacity());
        env[0].1 = v;
        wipe(&mut env);
        assert!(env[0].0.is_empty() && env[0].1.is_empty());
        assert_eq!(env[0].1.as_ptr(), p, "the same allocation, still held");
        // SAFETY: the String still owns these `cap` bytes; all initialised
        // (zeroize writes every one).
        let mem = unsafe { std::slice::from_raw_parts(p, cap) };
        assert!(mem.iter().all(|b| *b == 0), "{:?}", String::from_utf8_lossy(mem));
    }

    /// Output threads still writing while the last frame goes: nothing
    /// reaches the host after it.
    #[test]
    fn nothing_is_sent_after_the_last_frame() {
        let x = Exit { code: Some(0), signal: None, oom_in_guest: false, timed_out: false };
        for _ in 0..300 {
            let (a, mut b) = UnixStream::pair().unwrap();
            let out = Out::new(a);
            let reader = std::thread::spawn(move || {
                let mut got = Vec::new();
                b.read_to_end(&mut got).unwrap();
                got
            });
            let go = Arc::new(std::sync::Barrier::new(5));
            let writers: Vec<_> = (0..4)
                .map(|_| {
                    let (out, go) = (out.clone(), go.clone());
                    std::thread::spawn(move || {
                        go.wait();
                        while out.send(&GuestFrame::Out(STDOUT, b"x".to_vec())).is_ok() {}
                    })
                })
                .collect();
            go.wait();
            std::thread::sleep(Duration::from_micros(200));
            out.end(&GuestFrame::Exit(x.clone())).unwrap();
            for w in writers {
                w.join().unwrap();
            }
            drop(out);
            let got = reader.join().unwrap();
            let mut all = GuestFrame::Ready(Ready { proto: PROTO, guest_version: "t".into() }).encode().unwrap();
            all.extend(got);
            let ev = k5_guest_proto::check_guest_stream(&all, Caps::default());
            assert!(matches!(ev.as_deref(), Ok([.., k5_guest_proto::Event::Exit(_)])), "{:?}", ev.map(|v| v.len()));
        }
    }

    /// The guest never sends an `Out` with no bytes (the host ends a
    /// session at one): nothing to say is nothing sent.
    #[test]
    fn empty_output_sends_no_frame() {
        let (a, mut b) = UnixStream::pair().unwrap();
        let out = Out::new(a);
        out.output(STDOUT, b"").unwrap();
        out.output(STDERR, b"x").unwrap();
        out.end(&GuestFrame::Exit(Exit { code: Some(0), signal: None, oom_in_guest: false, timed_out: false })).unwrap();
        let mut got = Vec::new();
        b.read_to_end(&mut got).unwrap();
        let want: Vec<u8> = [GuestFrame::Out(STDERR, b"x".to_vec()).encode().unwrap(), GuestFrame::Exit(Exit { code: Some(0), signal: None, oom_in_guest: false, timed_out: false }).encode().unwrap()].concat();
        assert_eq!(got, want);
    }
}

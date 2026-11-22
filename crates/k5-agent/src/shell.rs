//! `!cmd`: one shell command the person runs in the pane, its output shown
//! here only. **It is not an event**: it never goes to the daemon or the
//! trace, and the agent never sees it.
//!
//! Bounded: at most [`MAX_RUN`] (then TERM, a grace, KILL, to its whole
//! process group), the last [`KEEP_LINES`] lines kept (with a count of what
//! was cut), each line at most [`MAX_LINE`] bytes, and Esc ends it.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const MAX_RUN: Duration = Duration::from_secs(60);
pub const KEEP_LINES: usize = 2000;
pub const MAX_LINE: usize = 4096;
const GRACE: Duration = Duration::from_secs(2);

/// How a `!cmd` run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    pub command: String,
    /// The last lines of its output (stdout and stderr, as they came).
    pub lines: Vec<String>,
    /// Lines dropped from the front to keep the last [`KEEP_LINES`].
    pub cut: usize,
    pub code: Option<i32>,
    /// Why it was ended early, if it was.
    pub ended: Option<&'static str>,
}

/// A running `!cmd`: [`Shell::stop`] ends it (Esc).
pub struct Shell {
    stop: Arc<AtomicBool>,
}

impl Shell {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

#[derive(Default)]
struct Ring {
    lines: VecDeque<String>,
    cut: usize,
}

impl Ring {
    fn push(&mut self, mut line: String, keep: usize) {
        if line.len() > MAX_LINE {
            let mut end = MAX_LINE;
            while !line.is_char_boundary(end) {
                end -= 1;
            }
            line.truncate(end);
        }
        self.lines.push_back(line);
        while self.lines.len() > keep {
            self.lines.pop_front();
            self.cut += 1;
        }
    }
}

fn reader(src: impl Read + Send + 'static, ring: Arc<Mutex<Ring>>, keep: usize) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut r = BufReader::new(src);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match r.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => return,
                Ok(_) => {
                    let line = String::from_utf8_lossy(&buf).trim_end_matches(['\n', '\r']).to_owned();
                    ring.lock().unwrap_or_else(|e| e.into_inner()).push(line, keep);
                }
            }
        }
    })
}

fn signal_group(pgid: i32, sig: i32) {
    // SAFETY: signals the process group this module created
    // (process_group(0): the child leads it).
    unsafe {
        libc::killpg(pgid, sig);
    }
}

/// Run `command` with `sh -c`, then hand its result to `done`.
pub fn run(command: String, max_run: Duration, keep: usize, done: impl FnOnce(Done) + Send + 'static) -> Shell {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    std::thread::spawn(move || {
        let child = Command::new("sh")
            .args(["-c", &command])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                return done(Done { command, lines: vec![format!("could not run it: {}", e.kind())], cut: 0, code: None, ended: None });
            }
        };
        let pgid = child.id() as i32;
        let ring = Arc::new(Mutex::new(Ring::default()));
        let mut readers = Vec::new();
        if let Some(o) = child.stdout.take() {
            readers.push(reader(o, Arc::clone(&ring), keep));
        }
        if let Some(e) = child.stderr.take() {
            readers.push(reader(e, Arc::clone(&ring), keep));
        }
        let started = Instant::now();
        let mut ended = None;
        let status = loop {
            if let Ok(Some(s)) = child.try_wait() {
                break Some(s);
            }
            let why = if flag.load(Ordering::SeqCst) {
                Some("stopped")
            } else if started.elapsed() >= max_run {
                Some("timed out")
            } else {
                None
            };
            if let Some(w) = why {
                ended = Some(w);
                signal_group(pgid, libc::SIGTERM);
                let t = Instant::now();
                while t.elapsed() < GRACE {
                    if matches!(child.try_wait(), Ok(Some(_))) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                signal_group(pgid, libc::SIGKILL);
                break child.wait().ok();
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        for r in readers {
            let _ = r.join();
        }
        let Ring { lines, cut } = std::mem::take(&mut *ring.lock().unwrap_or_else(|e| e.into_inner()));
        done(Done { command, lines: lines.into(), cut, code: status.and_then(|s| s.code()), ended });
    });
    Shell { stop }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    fn wait(rx: &std::sync::mpsc::Receiver<Done>) -> Done {
        rx.recv_timeout(Duration::from_secs(20)).expect("the run ended")
    }

    #[test]
    fn output_keeps_the_last_lines_and_counts_what_was_cut() {
        let (tx, rx) = channel();
        run("seq 1 5000".into(), MAX_RUN, KEEP_LINES, move |d| tx.send(d).unwrap());
        let d = wait(&rx);
        assert_eq!(d.lines.len(), KEEP_LINES);
        assert_eq!(d.cut, 3000);
        assert_eq!(d.lines.first().map(String::as_str), Some("3001"));
        assert_eq!(d.lines.last().map(String::as_str), Some("5000"));
        assert_eq!((d.code, d.ended), (Some(0), None));
    }

    #[test]
    fn a_command_that_runs_too_long_is_ended_with_its_children() {
        let (tx, rx) = channel();
        let t = Instant::now();
        run("sleep 600 & sleep 600; echo never".into(), Duration::from_millis(300), KEEP_LINES, move |d| tx.send(d).unwrap());
        let d = wait(&rx);
        assert_eq!(d.ended, Some("timed out"));
        assert!(t.elapsed() < Duration::from_secs(5), "TERM ended it within the grace");
        assert!(!d.lines.iter().any(|l| l == "never"));
    }

    #[test]
    fn esc_ends_a_running_command() {
        let (tx, rx) = channel();
        let s = run("echo started; sleep 600".into(), MAX_RUN, KEEP_LINES, move |d| tx.send(d).unwrap());
        std::thread::sleep(Duration::from_millis(200));
        s.stop();
        let d = wait(&rx);
        assert_eq!(d.ended, Some("stopped"));
        assert_eq!(d.lines, vec!["started".to_owned()]);
    }
}

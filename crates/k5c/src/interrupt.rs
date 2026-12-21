//! Ctrl-C while a run is going. The first cancels the run and lets its last
//! output through; the second leaves at once. Both exit 130.

use crate::api::{Client, Run};
use crate::out;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

/// How long the end of a cancelled run's output may take.
const LAST_OUTPUT: Duration = Duration::from_secs(10);

#[derive(Default)]
struct State {
    /// The request for the run is on its way, or made.
    asked: bool,
    id: Option<String>,
    pressed: bool,
    /// The main thread is showing the output, so it may have more to show.
    showing: bool,
}

pub struct Watch {
    client: Arc<Client>,
    /// `--json`: the last line is the run, as JSON.
    json: bool,
    state: Mutex<State>,
    shown: Condvar,
}

impl Watch {
    pub fn start(client: Arc<Client>, json: bool) -> Arc<Watch> {
        let w = Arc::new(Watch { client, json, state: Mutex::default(), shown: Condvar::new() });
        if let Some(mut hit) = hits() {
            let w = w.clone();
            std::thread::spawn(move || {
                hit();
                w.first();
                hit();
                w.second();
            });
        }
        w
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Just before the run is asked for.
    pub fn asking(&self) {
        self.state().asked = true;
    }

    /// The run has its id. A Ctrl-C that came first cancels it now.
    pub fn made(self: &Arc<Self>, id: &str) {
        let pressed = {
            let mut s = self.state();
            s.id = Some(id.to_string());
            s.pressed
        };
        if pressed {
            self.cancel(id.to_string());
            self.park();
        }
    }

    /// The output comes from here on.
    pub fn showing(&self) {
        self.state().showing = true;
    }

    /// After a Ctrl-C the cancel decides the end: this never returns then.
    pub fn park_if_pressed(&self) {
        if self.state().pressed {
            self.park();
        }
    }

    pub fn pressed(&self) -> bool {
        self.state().pressed
    }

    fn park(&self) -> ! {
        self.state().showing = false;
        self.shown.notify_all();
        loop {
            std::thread::park();
        }
    }

    fn first(self: &Arc<Self>) {
        let id = {
            let mut s = self.state();
            s.pressed = true;
            if !s.asked {
                std::process::exit(130);
            }
            s.id.clone()
        };
        match id {
            Some(id) => self.cancel(id),
            // `made` cancels it. Said on a thread of its own, as `cancel` is.
            None => {
                std::thread::spawn(|| out::say("cancelling once the run has its id (Ctrl-C again leaves at once)"));
            }
        }
    }

    /// On its own thread: a second Ctrl-C must not wait for this one.
    fn cancel(self: &Arc<Self>, id: String) {
        let w = self.clone();
        std::thread::spawn(move || {
            out::say(&format!("cancelling {id} (Ctrl-C again leaves at once)"));
            match w.client.cancel(&id) {
                Ok(run) => w.ended(&run),
                Err(e) => {
                    for l in e.lines() {
                        out::say_last(&l);
                    }
                    out::say_last(&format!("{id} may still be going. Cancel it with: k5c cancel {id}"));
                }
            }
            std::process::exit(130);
        });
    }

    /// Cancelled. The main thread shows what is left of the output and ends
    /// the program itself; if it can't, this does.
    fn ended(&self, run: &Run) {
        let s = self.state();
        let _ = self.shown.wait_timeout_while(s, LAST_OUTPUT, |s| s.showing);
        let last = if self.json {
            out::json(&run.raw)
        } else if run.ended() {
            run.summary()
        } else {
            format!("cancelled · {}", run.id)
        };
        out::say_last(&last);
    }

    fn second(&self) -> ! {
        let id = self.state().id.clone();
        let (done, wait) = std::sync::mpsc::channel();
        // stderr may be what's stuck: leave without it then.
        std::thread::spawn(move || {
            out::say_last(&match id {
                Some(id) => format!("left. {id} may still be going. Cancel it with: k5c cancel {id}"),
                None => "left. The run may have started: k5c list shows it, k5c cancel ID stops it".to_string(),
            });
            let _ = done.send(());
        });
        let _ = wait.recv_timeout(Duration::from_millis(500));
        std::process::exit(130)
    }
}

/// Waits for the next Ctrl-C each time it's called. `None` when this program
/// was started to ignore it (a shell's `&`).
#[cfg(unix)]
fn hits() -> Option<impl FnMut() + Send> {
    use std::io::Read;
    use std::os::fd::{AsRawFd, IntoRawFd};
    use std::sync::atomic::{AtomicI32, Ordering};
    static PIPE: AtomicI32 = AtomicI32::new(-1);

    extern "C" fn on_signal(_: libc::c_int) {
        // SAFETY: write(2) is async-signal-safe, the descriptor stays open
        // for the life of the process, and errno is put back.
        unsafe {
            #[cfg(target_os = "macos")]
            let errno = libc::__error();
            #[cfg(not(target_os = "macos"))]
            let errno = libc::__errno_location();
            let kept = *errno;
            libc::write(PIPE.load(Ordering::Relaxed), b"x".as_ptr().cast(), 1);
            *errno = kept;
        }
    }

    let (mut r, w) = signal_pipe().ok()?;
    PIPE.store(w.as_raw_fd(), Ordering::Relaxed);
    // SAFETY: plain sigaction calls with zeroed structs, filled before use.
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        if libc::sigaction(libc::SIGINT, std::ptr::null(), &mut old) != 0 || old.sa_sigaction == libc::SIG_IGN {
            return None;
        }
        let mut new: libc::sigaction = std::mem::zeroed();
        new.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as usize;
        new.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut new.sa_mask);
        // Kept open from here on, for the handler.
        let _ = w.into_raw_fd();
        if libc::sigaction(libc::SIGINT, &new, std::ptr::null_mut()) != 0 {
            return None;
        }
    }
    Some(move || {
        let mut b = [0u8; 1];
        if r.read_exact(&mut b).is_err() {
            loop {
                std::thread::park();
            }
        }
    })
}

/// The pipe the handler writes to. Its write end never blocks: a handler
/// stuck on a full pipe would hang the program in a signal; a press that
/// doesn't fit is one of thousands nobody read anyway.
#[cfg(unix)]
fn signal_pipe() -> std::io::Result<(std::io::PipeReader, std::io::PipeWriter)> {
    use std::os::fd::AsRawFd;
    let (r, w) = std::io::pipe()?;
    // SAFETY: fcntl on a descriptor we own.
    let ok = unsafe {
        let flags = libc::fcntl(w.as_raw_fd(), libc::F_GETFL);
        flags >= 0 && libc::fcntl(w.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) == 0
    };
    if ok { Ok((r, w)) } else { Err(std::io::Error::last_os_error()) }
}

/// Where a press goes, once [`hits`] waits for one.
#[cfg(windows)]
static PRESS: Mutex<Option<std::sync::mpsc::Sender<()>>> = Mutex::new(None);

/// The console's handler: 1 when the event is taken (Ctrl-C, Ctrl-Break), 0
/// when it's left to the system (the window closed, a log-off). Windows calls
/// it on a thread of its own, so it may lock.
#[cfg(windows)]
unsafe extern "system" fn on_event(kind: u32) -> i32 {
    use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT};
    if kind != CTRL_C_EVENT && kind != CTRL_BREAK_EVENT {
        return 0;
    }
    if let Some(tx) = PRESS.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        let _ = tx.send(());
    }
    1
}

#[cfg(windows)]
fn hits() -> Option<impl FnMut() + Send> {
    let (tx, rx) = std::sync::mpsc::channel();
    *PRESS.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    // SAFETY: the handler is a function that lives as long as the process.
    if unsafe { windows_sys::Win32::System::Console::SetConsoleCtrlHandler(Some(on_event), 1) } == 0 {
        return None;
    }
    Some(move || {
        if rx.recv().is_err() {
            loop {
                std::thread::park();
            }
        }
    })
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::fd::AsRawFd;

    #[test]
    fn the_handlers_pipe_never_blocks_it() {
        let (r, w) = super::signal_pipe().unwrap();
        // SAFETY: fcntl reads of descriptors we own.
        let (rf, wf) = unsafe { (libc::fcntl(r.as_raw_fd(), libc::F_GETFL), libc::fcntl(w.as_raw_fd(), libc::F_GETFL)) };
        assert!(wf & libc::O_NONBLOCK != 0, "the write end");
        assert!(rf & libc::O_NONBLOCK == 0, "the read end waits, as its thread should");
        // A full pipe refuses at once.
        let mut n = 0usize;
        loop {
            // SAFETY: a one-byte write from a live buffer.
            let wrote = unsafe { libc::write(w.as_raw_fd(), b"x".as_ptr().cast(), 1) };
            if wrote != 1 {
                break;
            }
            n += 1;
            assert!(n < 1 << 24, "never full");
        }
        assert!(n > 0);
    }
}

#[cfg(all(test, windows))]
mod tests {
    use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_CLOSE_EVENT, CTRL_C_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT};

    /// The handler as the console would call it. That Windows calls it is
    /// shown by tests/client.rs with a real Ctrl-Break; a real Ctrl-C can't
    /// be sent to one process, so a key press isn't tested.
    #[test]
    fn the_console_handler_takes_ctrl_c_and_leaves_the_rest() {
        let (tx, rx) = std::sync::mpsc::channel();
        *super::PRESS.lock().unwrap() = Some(tx);
        for kind in [CTRL_C_EVENT, CTRL_BREAK_EVENT] {
            // SAFETY: the handler takes any number.
            assert_eq!(unsafe { super::on_event(kind) }, 1, "{kind}");
            assert!(rx.try_recv().is_ok(), "{kind}: one press");
        }
        for kind in [CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT] {
            // SAFETY: as above.
            assert_eq!(unsafe { super::on_event(kind) }, 0, "{kind}");
        }
        assert!(rx.try_recv().is_err(), "no other press");
    }
}

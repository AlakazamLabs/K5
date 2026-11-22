//! The terminal: raw mode in and out, the key reader, and the panic path.
//!
//! - **Restored on every exit path**: a normal quit, a stop, a signal, and
//!   a panic (the hook restores it, ends the children, prints only where
//!   the panic happened, never its message, which might quote an event,
//!   and exits).
//! - **The key reader pauses** while the raw CLI runs, so the vendor's own
//!   app gets every keystroke.

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event as TermEvent};

static RAW: AtomicBool = AtomicBool::new(false);

/// Raw mode and bracketed paste on.
pub fn enter() -> std::io::Result<()> {
    crossterm::terminal::enable_raw_mode()?;
    RAW.store(true, Ordering::SeqCst);
    let mut out = std::io::stdout();
    crossterm::execute!(out, event::EnableBracketedPaste)?;
    Ok(())
}

/// Back to how the terminal was: cooked mode, paste off, the cursor shown,
/// colours reset. Safe to call more than once, and from the panic hook.
pub fn leave() {
    if RAW.swap(false, Ordering::SeqCst) {
        let mut out = std::io::stdout();
        let _ = crossterm::execute!(out, event::DisableBracketedPaste);
        let _ = out.write_all(b"\x1b[0m\x1b[?25h");
        let _ = out.flush();
        let _ = crossterm::terminal::disable_raw_mode();
    }
}

/// The terminal's size, or 80×24 when it can't say.
pub fn size() -> (u16, u16) {
    crossterm::terminal::size().ok().filter(|(c, r)| *c > 0 && *r > 0).unwrap_or((80, 24))
}

/// Restore the terminal, end the children and exit on a panic. Prints the
/// panic's place only.
pub fn install_panic_hook(name: &'static str) {
    std::panic::set_hook(Box::new(move |info| {
        leave();
        crate::children::end_all(Duration::from_millis(500));
        let at = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_else(|| "unknown".into());
        eprintln!("\r\n{name}: internal error at {at}; the agent was stopped");
        std::process::exit(101);
    }));
}

/// The key reader thread.
pub struct Keys {
    paused: Arc<AtomicBool>,
    parked: Arc<AtomicBool>,
}

impl Keys {
    /// Read terminal events and hand each to `send`.
    pub fn start(send: impl Fn(TermEvent) + Send + 'static) -> Keys {
        let paused = Arc::new(AtomicBool::new(false));
        let parked = Arc::new(AtomicBool::new(false));
        let (p, k) = (Arc::clone(&paused), Arc::clone(&parked));
        std::thread::Builder::new()
            .name("pane-keys".into())
            .spawn(move || loop {
                if p.load(Ordering::SeqCst) {
                    k.store(true, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(20));
                    continue;
                }
                k.store(false, Ordering::SeqCst);
                match event::poll(Duration::from_millis(50)) {
                    Ok(true) => match event::read() {
                        Ok(ev) => send(ev),
                        Err(_) => std::thread::sleep(Duration::from_millis(50)),
                    },
                    Ok(false) => {}
                    Err(_) => std::thread::sleep(Duration::from_millis(50)),
                }
            })
            .expect("spawn the key reader");
        Keys { paused, parked }
    }

    /// Stop reading keys (before the raw CLI runs); returns once the reader
    /// is parked.
    pub fn pause(&self) {
        self.paused.store(true, Ordering::SeqCst);
        let t = Instant::now();
        while !self.parked.load(Ordering::SeqCst) && t.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn resume(&self) {
        self.paused.store(false, Ordering::SeqCst);
    }
}

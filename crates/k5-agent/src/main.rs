//! The agent pane (§3, §5). It runs in a K2 terminal, talks to one AI
//! coding agent's own CLI over that vendor's machine protocol (through a
//! [`driver`]), reports everything to the daemon over the pane link
//! ([`link`]), and draws the agent's live stream inline ([`view`]).
//!
//! Start-up order (in this order):
//! 1. first thing, before any thread: take the start-up claim out of the
//!    environment ([`startup::take_claim`]) and read the command line;
//! 2. make the link secret;
//! 3. say hello;
//! 4. act on the answer (retry, carry on, or exit with the reason);
//! 5. only then start the vendor CLI, through the driver.
//!
//! Unix only. On Windows this builds an empty program.

// The helper's name mark (`K5HELPER:v1:<name>`, NUL-ended), as k2-ptyd
// carries its own: the release checkers find this program by it inside the
// daemon that embeds it, without running it (crates/k2-daemon/build.rs
// writes the daemon's record from it). The name is the fixed word `pane`,
// never the brand's file name (PANE_BINARY_NAME): the checkers' lists are
// fixed text. Exactly one, here in the binary only: no library this binary
// links, and nothing in k2-core, k2-client or the daemon, may hold the
// prefix (the daemon's placement checks the pane by its hash alone).
#[used]
static K2_HELPER_MARK: &str = "K5HELPER:v1:pane\0";

#[cfg(unix)]
mod app;
#[cfg(unix)]
mod children;
#[cfg(unix)]
mod driver;
#[cfg(unix)]
mod link;
#[cfg(unix)]
mod names;
#[cfg(unix)]
mod raw;
#[cfg(unix)]
mod shell;
#[cfg(unix)]
mod signals;
#[cfg(unix)]
mod startup;
#[cfg(unix)]
mod term;
#[cfg(unix)]
mod view;

#[cfg(unix)]
fn main() {
    std::hint::black_box(K2_HELPER_MARK);
    // The brand's mark stays in the binary: the release's brand gate reads
    // it in every program nested in the app (scripts/brand/check-brand-mark.py).
    k2_brand::mark::keep();
    // Step 1, before anything starts a thread.
    let claim = startup::take_claim();
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(app::run(claim, &args));
}

#[cfg(not(unix))]
fn main() {
    std::hint::black_box(K2_HELPER_MARK);
    eprintln!("this program runs on macOS and Linux only");
    std::process::exit(2);
}

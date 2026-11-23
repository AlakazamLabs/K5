//! `k2-ptyd` binary: kessel-pty's host under K5's names ([`k2_ptyd::NAMES`]).
//!
//! - `k2-ptyd --launch`: double-fork + setsid, start the server detached,
//!   exit 0 once it listens (3 if one already owns this state home).
//! - `k2-ptyd --serve`: run the server in the foreground (tests, debugging).
//! - `k2-ptyd --version`.
//! - `k2-ptyd --selftest --state-format N`: print `ok <version> N` and exit
//!   0 when this build can take over a running ptyd's state.
//! - `k2-ptyd --resume-state-fd N --listen-fd M`: the new image after a
//!   self-upgrade exec (never run by hand).
//!
//! The state home comes from `K2_HOME` (the owner always sets it, see
//! `launch::spawn_detached`). The names are part of the launch contract
//! with running ptyds and stay as they are.

// The helper's name mark (`K5HELPER:v1:<name>`, NUL-ended): the release
// checkers find this program by it inside the daemon that embeds it,
// without running it (crates/k2-daemon/build.rs writes the daemon's record
// from it). Exactly one per helper, in the binary only (never the library
// the daemon links). A new embedded helper copies these two lines: the
// static here and the black_box at the top of main.
#[used]
static K2_HELPER_MARK: &str = "K5HELPER:v1:ptyd\0";

#[cfg(unix)]
fn main() {
    // The brand mark: static data a release reads (scripts/brand/check-brand-mark.py).
    k2_brand::mark::keep();
    std::hint::black_box(K2_HELPER_MARK);
    std::process::exit(k2_ptyd::cli::main(&k2_ptyd::NAMES));
}

#[cfg(not(unix))]
fn main() {
    std::hint::black_box(K2_HELPER_MARK);
    eprintln!("k2-ptyd: Windows support lands in S8");
    std::process::exit(1);
}

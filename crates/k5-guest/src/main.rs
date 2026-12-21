//! `/sbin/k5-guest-init`: see the crate's doc.

#[cfg(target_os = "linux")]
fn main() {
    if std::process::id() != 1 {
        eprintln!("k5-guest-init runs as PID 1 of a K5 microVM");
        std::process::exit(2);
    }
    k5_guest::init::run()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("k5-guest-init is Linux only");
    std::process::exit(2);
}

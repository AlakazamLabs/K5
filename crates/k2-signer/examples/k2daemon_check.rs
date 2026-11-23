//! k2-signer's Linux daemon byte checks ([`k2_signer::k2daemon`]) on a file,
//! for the release tests and the release dry run
//! (tests/release/embedded-helpers.sh, tests/release/own-daemon-checkers.sh):
//! the same verdict the signer reaches, without a session or evidence.
//!
//!   k2daemon_check [--require-records] <file> <x86_64|aarch64> <version>
//!
//! Prints `ok` and exits 0, or one problem per line and exits 1.
//! `--require-records` checks the file as a daemon at or above
//! `FIRST_RECORDED_VERSION` and every helper's own line
//! (`PANE_REQUIRED_FROM`), whatever the constants say (this tree's own
//! daemon must name every helper, the pane included). Never installed: an example, not a verb.

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let require = args.first().map(String::as_str) == Some("--require-records");
    if require {
        args.remove(0);
    }
    let [file, arch, version] = args.as_slice() else {
        eprintln!("usage: k2daemon_check [--require-records] <file> <x86_64|aarch64> <version>");
        std::process::exit(2);
    };
    let b = std::fs::read(file).unwrap_or_else(|e| {
        eprintln!("{file}: {e}");
        std::process::exit(2);
    });
    let p = if require {
        k2_signer::k2daemon::problems_at(&b, arch, version, k2_signer::k2daemon::NOTHING_OLDER, &[])
    } else {
        k2_signer::k2daemon::problems(&b, arch, version)
    };
    if p.is_empty() {
        println!("ok");
        return;
    }
    for x in &p {
        println!("{x}");
    }
    std::process::exit(1);
}

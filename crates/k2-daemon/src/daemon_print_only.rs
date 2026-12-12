//! What a k2-daemon start asks only to print (`--version`, `--help`,
//! `--third-party-notices`), and the early dispatch that prints it and exits
//! before anything boots. A file of its own keeps daemon_main.rs under its size
//! ratchet; daemon_main re-exports `print_only` and `PrintOnly` for its
//! other callers (the boot's move lock, the argument list's test), and
//! keeps its own early-dispatch tests (the zone gate stops counting at them).

/// What a start asks only to print (`--version` / `-V`, `--help` / `-h`,
/// `--third-party-notices`, as any token after the program name). The one reading of it: the early
/// dispatch below prints and exits on it, and the boot's move lock
/// (`boot_move_lock::only_prints`) takes no lock for it, so the two can't
/// drift apart. A token that isn't UTF-8 is never one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrintOnly {
    Version,
    Help,
    /// The embedded licence list, as built.
    ThirdPartyNotices,
}

/// See [`PrintOnly`]; `args[0]` is the program.
pub(crate) fn print_only<S: AsRef<std::ffi::OsStr>>(args: &[S]) -> Option<PrintOnly> {
    // Skip argv[0]. Any remaining token that is a version/help flag
    // short-circuits — we don't require it to be the only arg (so
    // `k2-daemon --version --garbage` still prints version, never boots).
    for a in args.iter().skip(1) {
        match a.as_ref().to_str() {
            Some("--version" | "-V") => return Some(PrintOnly::Version),
            Some("--help" | "-h") => return Some(PrintOnly::Help),
            Some("--third-party-notices") => return Some(PrintOnly::ThirdPartyNotices),
            _ => {}
        }
    }
    None
}

pub(crate) fn early_cli_dispatch(args: &[String]) -> Option<i32> {
    match print_only(args)? {
        PrintOnly::Version => {
            // Same string systemctl / release notes use.
            println!("k2-daemon {}", env!("CARGO_PKG_VERSION"));
            Some(0)
        }
        PrintOnly::Help => {
            crate::daemon_main::print_daemon_help();
            Some(0)
        }
        PrintOnly::ThirdPartyNotices => {
            // The embedded licence list, as built; no boot.
            print!("{}", crate::third_party_notices::TEXT.as_str());
            Some(0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::early_cli_dispatch;

    fn argv(args: &[&str]) -> Vec<String> {
        std::iter::once("k2-daemon".to_string())
            .chain(args.iter().map(|s| (*s).to_string()))
            .collect()
    }

    #[test]
    fn third_party_notices_exits_zero_without_booting() {
        assert_eq!(early_cli_dispatch(&argv(&["--third-party-notices"])), Some(0));
        assert_eq!(early_cli_dispatch(&argv(&["--third-party-notices", "extra"])), Some(0));
    }
}

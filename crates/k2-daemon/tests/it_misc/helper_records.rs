//! The embedded helpers' records and marks (crates/k2-daemon/build.rs,
//! scripts/lib/check-daemon-asset.py): a daemon built with nothing embedded
//! (this test build) carries no record, and the daemon's own code never
//! holds a helper's name mark: marks live only inside the helpers it
//! embeds, so a checker that finds one elsewhere refuses the daemon.

#[test]
fn the_daemon_itself_carries_no_helper_mark_and_no_record_when_nothing_is_embedded() {
    let path = env!("CARGO_BIN_EXE_k2-daemon");
    let b = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let count = |needle: &[u8]| b.windows(needle.len()).filter(|w| *w == needle).count();
    assert_eq!(count(b"K5HELPER:"), 0, "{path} holds a helper mark outside any helper");
    assert_eq!(count(b"K5_HELPER_REC "), 0, "{path} carries a helper record with nothing embedded");
}

/// The `__K2EMBED` scheme is macOS-only, and the Linux checkers refuse a
/// daemon carrying a K2_EMBED payload header (k2-signer's
/// linux_payload_problems: the magic, then its own version, flags 0, an
/// entry count in range and a total inside the file). The daemon links the
/// k2-embed reader, whose magic constants it holds: none of them may read
/// as such a header, or every real Linux daemon would be refused.
#[test]
fn the_daemon_itself_holds_no_k2embed_payload_header() {
    let path = env!("CARGO_BIN_EXE_k2-daemon");
    let b = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mut seen = 0;
    for ver in [1u32, 2] {
        let magic = format!("K2_EMBED_V{ver}\0");
        for at in (0..b.len().saturating_sub(magic.len())).filter(|&i| b[i..].starts_with(magic.as_bytes())) {
            seen += 1;
            let Some(h) = b.get(at + 12..at + 32) else { continue };
            let u = |o: usize| u32::from_le_bytes(h[o..o + 4].try_into().unwrap());
            let total = u64::from_le_bytes(h[12..20].try_into().unwrap());
            let count_ok = if ver == 1 { u(8) == 2 } else { (1..=16).contains(&u(8)) };
            assert!(
                !(u(0) == ver && u(4) == 0 && count_ok && total >= 32 && total <= (b.len() - at) as u64),
                "{path} holds a K2_EMBED_V{ver} payload header at offset {at}"
            );
        }
    }
    eprintln!("{path}: {seen} K2_EMBED magic(s), none a payload header");
}

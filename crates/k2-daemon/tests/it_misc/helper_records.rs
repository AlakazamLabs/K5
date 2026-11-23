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

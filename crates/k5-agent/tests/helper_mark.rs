//! The name mark the release checkers find this helper by inside the daemon
//! (crates/k2-daemon/build.rs, scripts/lib/check-daemon-asset.py): exactly
//! one `K5HELPER:v1:<name>` NUL-ended mark in the built binary, and it
//! names this helper (`pane`, a fixed word, not the brand's file name). A
//! release build is checked the same way by the daemon's build.rs before
//! it embeds the file. A copy of k2-ptyd's tests/helper_mark.rs.

/// Every `K5HELPER:` occurrence, with the name of each well-formed v1 mark
/// (None for one that isn't).
fn marks(b: &[u8]) -> Vec<Option<String>> {
    let pre = b"K5HELPER:";
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(at) = b[i..].windows(pre.len()).position(|w| w == pre).map(|p| p + i) {
        i = at + 1;
        let rest = &b[at + pre.len()..];
        let name = rest.strip_prefix(b"v1:").and_then(|r| {
            let n = r.iter().take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || **c == b'-').count();
            (n > 0 && n <= 32 && r.get(n) == Some(&0)).then(|| String::from_utf8_lossy(&r[..n]).into_owned())
        });
        out.push(name);
    }
    out
}

#[test]
fn the_binary_carries_exactly_one_pane_mark() {
    let path = env!("CARGO_BIN_EXE_k5-agent");
    let b = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    assert_eq!(marks(&b), vec![Some("pane".to_string())], "{path}");
}

#[test]
fn the_reader_refuses_what_is_not_one_mark() {
    assert_eq!(marks(b"..K5HELPER:v1:ptyd\0.."), vec![Some("ptyd".to_string())]);
    assert_eq!(marks(b"K5HELPER:v1:ptyd"), vec![None], "no NUL");
    assert_eq!(marks(b"K5HELPER:v2:ptyd\0"), vec![None], "another format");
    assert_eq!(marks(b"K5HELPER:v1:a\0K5HELPER:v1:b\0").len(), 2);
}

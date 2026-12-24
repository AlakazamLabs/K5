//! The engine switch as a start reads it, and the test-run names that put a
//! whole test suite on the new terminal engine (test builds only).

/// The environment a test run sets (`kessel-term`) to start every new
/// session on the new terminal engine, as if the switch were on: a whole
/// suite run on it. Test builds only: a release build has neither the name
/// nor any read of it.
#[cfg(any(test, feature = "test-util"))]
pub const TEST_ENGINE_ENV: &str = "K5_TEST_TERMINAL_ENGINE";

/// Whether new sessions start on kessel-term: the server's `kesselTerm`
/// switch. A test build also takes [`TEST_ENGINE_ENV`]; a release build
/// never reads it.
pub fn kessel_term_on() -> bool {
    #[cfg(any(test, feature = "test-util"))]
    if kessel_term_on_for_tests() {
        return true;
    }
    crate::app_settings::load().kessel_term
}

/// A test build's run with [`TEST_ENGINE_ENV`] set to `kessel-term`.
#[cfg(any(test, feature = "test-util"))]
pub fn kessel_term_on_for_tests() -> bool {
    std::env::var(TEST_ENGINE_ENV).as_deref() == Ok("kessel-term")
}

/// Neither test-run name is in a release build: each is written once in
/// the sources, as a constant only test builds have (so every read of it is
/// a test build's too). Bite: drop the cfg above either constant.
#[cfg(test)]
#[test]
fn the_test_run_names_exist_only_in_test_builds() {
    // Every crate, and the desktop app's own Rust.
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let roots = [repo.join("crates"), repo.join("src-tauri")];
    let gate = "#[cfg(any(test, feature = \"test-util\"))]";
    // Built here, so this test's own text holds neither name.
    for name in [["K5_TEST_", "TERMINAL_ENGINE"].concat(), ["K5_TEST_", "ENGINE_TRACE"].concat()] {
        let quoted = format!("\"{name}\"");
        let mut found = Vec::new();
        let mut stack = roots.to_vec();
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display())) {
                let p = e.unwrap_or_else(|e| panic!("read {}: {e}", dir.display())).path();
                if p.is_dir() {
                    if p.file_name().is_some_and(|n| n != "target") {
                        stack.push(p);
                    }
                    continue;
                }
                if p.extension().is_none_or(|x| x != "rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()));
                let lines: Vec<&str> = text.lines().collect();
                for (i, l) in lines.iter().enumerate().filter(|(_, l)| l.contains(&quoted)) {
                    let above = i.checked_sub(1).map(|j| lines[j].trim()).unwrap_or_default();
                    found.push(format!("{}:{}: {above} / {}", p.display(), i + 1, l.trim()));
                }
            }
        }
        assert_eq!(found.len(), 1, "{name}: written once: {found:?}");
        assert!(found[0].contains(&format!("{gate} / pub const ")), "{name}: a test build's constant: {found:?}");
    }
}

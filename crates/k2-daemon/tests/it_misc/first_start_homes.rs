//! The user homes the Windows first-start test gives a real server
//! (`windows_cli_home_integration`): plain, inside a folder with a space and
//! umlauts, and a junction. Each is no temp folder's, because Git Bash calls
//! `%TEMP%` `/tmp`, so each carries a stub home's name
//! (`k2-<tag>-home-<32 hex>`) for the guard on a test build's stores
//! (`k2_core::test_isolation`). That is checked here, on every system.

use std::path::{Path, PathBuf};

/// `(what, home)`, made under `top`. The junction (a link elsewhere) has a
/// name of its own; the guard sees the folder it leads to.
pub fn homes(top: &Path) -> Vec<(&'static str, PathBuf)> {
    let named = || format!("k2-first-home-{}", uuid::Uuid::new_v4().simple());
    let plain = top.join("plain").join(named());
    let spaced = top.join("Jörg Müller").join(named());
    let real = top.join("elsewhere").join(named());
    for home in [&plain, &spaced, &real] {
        std::fs::create_dir_all(home).unwrap();
    }
    let junction = top.join("ana");
    link_dir(&real, &junction);
    vec![("plain", plain), ("a space and umlauts above it", spaced), ("a junction", junction)]
}

#[cfg(windows)]
fn link_dir(to: &Path, at: &Path) {
    let made = std::process::Command::new("cmd").args(["/d", "/c", "mklink", "/J"]).args([at, to]).output().unwrap();
    assert!(made.status.success(), "{made:?}");
}

#[cfg(unix)]
fn link_dir(to: &Path, at: &Path) {
    std::os::unix::fs::symlink(to, at).unwrap();
}

/// Each passes with the server's own temp folder beside it, where a name of
/// another kind doesn't.
#[test]
fn a_test_build_takes_each_of_them_as_a_tests_own() {
    let top = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("first-homes-{}", uuid::Uuid::new_v4().simple()));
    let temp = [top.join("tmp")];
    std::fs::create_dir_all(&temp[0]).unwrap();
    let real = k2_core::test_isolation::real_home();
    let passes = |home: &Path| k2_core::test_isolation::home_is_isolated(home, real.as_deref(), &temp);
    let homes = homes(&top);
    assert_eq!(homes.len(), 3);
    for (what, home) in &homes {
        assert!(passes(home), "{what}: {}", home.display());
    }
    assert!(!passes(&top.join("bea")), "a name of another kind");
    std::fs::remove_dir_all(&top).unwrap();
}

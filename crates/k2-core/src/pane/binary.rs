//! Where the agent pane binary is (§3.2; S2a).
//!
//! - [`PANE_BINARY_NAME`]: the one name people and the system see for it
//!   (k2-client's, beside the daemon's own name).
//! - [`PANE_BIN_ENV`]: a dev and test path, the twin of ptyd's
//!   `K2_PTYD_BIN` (`terminal/ptyd/client.rs`): **debug builds only**. In a
//!   release build an environment variable must not pick the program that
//!   becomes the parent of an agent (as for ptyd).
//! - [`binary_path`]: the test path in debug builds; in a release build an
//!   error, since no shipped binary is placed.
//! - [`placement_root`]: the folder S2b places versioned copies under, in
//!   the daemon's own helper folder beside ptyd's (`<home>/bin/…`), never
//!   anywhere under a workspace, so a fenced agent cannot write a program
//!   there that the process walk would take for the pane.
//! - [`is_test_build`]: the stub-driver marker check S2b's embed step
//!   calls, in k2-export's style (`k2-daemon/build.rs`).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub use k2_client::daemon_lifecycle::PANE_BINARY_NAME;

/// Dev/test: the built pane to run (debug builds only; see the module
/// notes). A raw dev and test name, like `K2_PTYD_BIN`, not in the env
/// registry.
pub const PANE_BIN_ENV: &str = "K2_PANE_BIN";

/// The marker every stub-driver build of the pane carries
/// (`crates/k5-agent/src/driver/stub.rs`, `STUB_MARKER`). The pane's PTY
/// tests check the two agree by finding it in a stub build.
pub const STUB_MARKER: &[u8] = b"PANE_STUB_DRIVER_TEST_BUILD_7f3a91";

/// [`PANE_BIN_ENV`]'s path, when this build may use one: only when
/// `debug_build` (the caller passes `cfg!(debug_assertions)`), and only a
/// value that is set and not empty.
pub fn bin_env_path(debug_build: bool, value: Option<OsString>) -> Option<PathBuf> {
    if !debug_build {
        return None;
    }
    value.filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn pane_bin_env() -> Option<PathBuf> {
    bin_env_path(cfg!(debug_assertions), std::env::var_os(PANE_BIN_ENV))
}

/// The pane binary to start. Debug builds: [`PANE_BIN_ENV`]'s file.
/// Release builds: none yet (S2b places the shipped one).
pub fn binary_path() -> Result<PathBuf, String> {
    match pane_bin_env() {
        Some(p) if p.is_file() => Ok(p),
        Some(_) => Err("bin_env_missing".into()),
        None if cfg!(debug_assertions) => Err("no_binary: set K2_PANE_BIN in a dev or test build".into()),
        None => Err("no_binary: the pane binary is not shipped yet".into()),
    }
}

/// Where placed copies of the pane live: `<home>/bin/<PANE_BINARY_NAME>/`,
/// each version in its own folder below (`<version>-<hash>/`), as ptyd's.
/// Any version under it counts as the pane (a running pane outlives a
/// daemon update at its old path).
pub fn placement_root(k2_home: &Path) -> PathBuf {
    k2_home.join("bin").join(PANE_BINARY_NAME)
}

/// Is `bytes` (a pane binary) a stub-driver test build? S2b's embed step
/// refuses one.
pub fn is_test_build(bytes: &[u8]) -> bool {
    bytes.windows(STUB_MARKER.len()).any(|w| w == STUB_MARKER)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_build_ignores_the_path_variable() {
        let v = || Some(OsString::from("/tmp/some-pane"));
        assert_eq!(bin_env_path(true, v()), Some(PathBuf::from("/tmp/some-pane")));
        assert_eq!(bin_env_path(false, v()), None, "release: the variable never picks the program");
        assert_eq!(bin_env_path(true, Some(OsString::new())), None, "empty counts as unset");
        assert_eq!(bin_env_path(true, None), None);
    }

    #[test]
    fn the_marker_is_found_only_where_it_is() {
        let mut stub = b"\x7fELF....".to_vec();
        stub.extend_from_slice(b"0.0.0 (");
        stub.extend_from_slice(STUB_MARKER);
        stub.extend_from_slice(b")....");
        assert!(is_test_build(&stub));
        assert!(!is_test_build(b"\x7fELF plain build PANE_STUB_DRIVER_TEST_BUILD_7f3a9"), "a prefix is not the marker");
    }

    #[test]
    fn the_placement_root_is_in_the_daemons_helper_folder() {
        let home = Path::new("/home/u/.k2");
        assert_eq!(placement_root(home), Path::new("/home/u/.k2/bin").join(PANE_BINARY_NAME));
    }
}

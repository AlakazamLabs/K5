//! Where the agent pane binary is (§3.2; S2a).
//!
//! - [`PANE_BINARY_NAME`]: the one name people and the system see for it
//!   (k2-client's, beside the daemon's own name).
//! - [`PANE_BIN_ENV`]: a dev and test path, the twin of ptyd's
//!   `K2_PTYD_BIN` (`terminal/ptyd/client.rs`): **debug builds only**. In a
//!   release build an environment variable must not pick the program that
//!   becomes the parent of an agent (as for ptyd).
//! - [`binary_path`] for S8: the test path in debug builds; otherwise the
//!   placed copy ([`place`]), written from the bytes the daemon embeds
//!   ([`set_embedded`], Linux and the standalone macOS daemon) or from the
//!   file beside the daemon (the macOS app nests it in `K2 Daemon.app`).
//! - [`placement_root`]: the folder versioned copies are placed under, in
//!   the daemon's own helper folder beside ptyd's (`<home>/bin/…`), never
//!   anywhere under a workspace, so a fenced agent cannot write a program
//!   there that the process walk would take for the pane.
//! - [`is_test_build`]: the stub-driver marker check (the daemon's
//!   `build.rs` refuses to embed such a build by the same bytes).
//!
//! **Placement checks the pane by its sha256 only.** Nothing here, in
//! k2-client or in the daemon may read or write the helper name mark: its
//! prefix in any byte the daemon links would sit outside every embedded
//! helper, and the signer refuses such a daemon (`k2-signer`'s
//! `helper_problems`; `k2-daemon/tests/it_misc/helper_records.rs` fails
//! first). The mark lives in the pane's own `main.rs` and is read only by
//! `k2-daemon/build.rs` and the release checkers.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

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

/// The pane binary to start. A debug build with [`PANE_BIN_ENV`] set: that
/// file. Otherwise the placed copy under the daemon's helper folder
/// ([`place`]: the embedded bytes first; on macOS only, else the file
/// beside the daemon, where the app nests it).
///
/// The placed path is cached per process ([`place_cached`]): a pane start
/// doesn't hash several megabytes twice.
pub fn binary_path() -> Result<PathBuf, String> {
    match pane_bin_env() {
        Some(p) if p.is_file() => Ok(p),
        Some(_) => Err("bin_env_missing".into()),
        None => place_cached(&PLACED, &crate::paths::k2_home(), EMBEDDED.get().copied(), beside_daemon().as_deref()),
    }
}

/// The placed copy this process last placed, by what it was placed from.
static PLACED: std::sync::Mutex<Option<(String, PathBuf)>> = std::sync::Mutex::new(None);

/// [`place`], once per process for each source: keyed by `home` and the
/// embedded bytes' sha256 (or, with none embedded, the file beside the
/// daemon by its path, size and modification time). Taken from the cache
/// while the placed file is still there; placed (and hash-checked) again
/// when it's gone or the source changed. An error is never cached.
pub fn place_cached(
    cache: &std::sync::Mutex<Option<(String, PathBuf)>>,
    home: &Path,
    embedded: Option<(&[u8], &str)>,
    beside: Option<&Path>,
) -> Result<PathBuf, String> {
    let key = match (embedded, beside) {
        (Some((_, sha)), _) => format!("{}|embedded|{sha}", home.display()),
        (None, Some(src)) => match std::fs::metadata(src) {
            Ok(m) => format!("{}|beside|{}|{}|{:?}", home.display(), src.display(), m.len(), m.modified().ok()),
            Err(_) => return place(home, embedded, beside),
        },
        (None, None) => return place(home, embedded, beside),
    };
    if let Some((k, p)) = cache.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if *k == key && p.is_file() {
            return Ok(p.clone());
        }
    }
    let p = place(home, embedded, beside)?;
    *cache.lock().unwrap_or_else(|e| e.into_inner()) = Some((key, p.clone()));
    Ok(p)
}

/// Whether this build may take the pane from the file beside the daemon:
/// macOS only (the app nests its helpers in `K2 Daemon.app`). A Linux
/// daemon runs only the pane it carries; one built without it has none.
const BESIDE_ALLOWED: bool = cfg!(target_os = "macos");

static EMBEDDED: OnceLock<(&'static [u8], &'static str)> = OnceLock::new();

/// The daemon hands over the pane bytes its build embedded (Linux and the
/// standalone macOS daemon) and their sha256, once at boot.
pub fn set_embedded(bytes: &'static [u8], sha256: &'static str) {
    let _ = EMBEDDED.set((bytes, sha256));
}

/// The pane beside the running daemon (`K2 Daemon.app/Contents/MacOS/` in
/// the macOS app, which nests its helpers rather than embedding them).
/// Never looked for off macOS ([`BESIDE_ALLOWED`]).
fn beside_daemon() -> Option<PathBuf> {
    if !BESIDE_ALLOWED {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let p = exe.parent()?.join(PANE_BINARY_NAME);
    p.is_file().then_some(p)
}

/// The version folder's version: the daemon's own (the pane ships with it).
const PLACED_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Place the pane under `home`'s helper folder and return its path: the
/// `embedded` bytes when there are any (authoritative: hash-checked
/// first), else, on macOS, the file `beside` the daemon. Never the test path.
pub fn place(home: &Path, embedded: Option<(&[u8], &str)>, beside: Option<&Path>) -> Result<PathBuf, String> {
    place_with(home, embedded, beside, BESIDE_ALLOWED)
}

fn place_with(home: &Path, embedded: Option<(&[u8], &str)>, beside: Option<&Path>, beside_allowed: bool) -> Result<PathBuf, String> {
    if embedded.is_none() && !beside_allowed {
        return Err("no_binary: this daemon was built without the pane embedded (K2_PANE_EMBED); off macOS it runs only the pane it carries".into());
    }
    if let Some((bytes, sha)) = embedded {
        if sha256_hex(bytes) != sha {
            return Err("embed_hash_mismatch".into());
        }
        // The embed step already refuses one; checked here too, before
        // anything is written.
        if is_test_build(bytes) {
            return Err("no_binary: stub test build refused".into());
        }
        return versioned_copy(home, PLACED_VERSION, bytes, sha).map_err(|e| format!("copy_bin:{}", e.kind()));
    }
    let Some(src) = beside else { return Err("no_binary: the daemon embeds no pane and none is beside it".into()) };
    let bytes = std::fs::read(src).map_err(|e| format!("read_bin:{}", e.kind()))?;
    // The embed step refuses a stub-driver build; a file beside the daemon
    // never went through it, so it is checked here.
    if is_test_build(&bytes) {
        return Err("no_binary: stub test build refused".into());
    }
    let sha = sha256_hex(&bytes);
    versioned_copy(home, PLACED_VERSION, &bytes, &sha).map_err(|e| format!("copy_bin:{}", e.kind()))
}

/// `<placement root>/<version>-<sha256[..12]>/<PANE_BINARY_NAME>`, mode
/// 0700 (its folder too), reused when the file there has `sha256`, else
/// written whole beside it and renamed into place; never overwritten in
/// place, so a running pane's image is never changed under it. An older
/// version's folder is left as it is: a running pane outlives a daemon
/// update at its old path, and the process walk still knows it.
///
/// Safe when several pane starts place at once (the first starts after a
/// daemon update): each attempt writes its own temp file (the pid and a
/// random part), the rename is atomic, and an attempt whose rename fails
/// takes the file another attempt put there when that file has `sha256`.
pub fn versioned_copy(home: &Path, version: &str, bytes: &[u8], sha256: &str) -> std::io::Result<PathBuf> {
    if sha256.len() < 12 || !sha256.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a sha256"));
    }
    let dir = placement_root(home).join(format!("{version}-{}", &sha256[..12]));
    let target = dir.join(PANE_BINARY_NAME);
    if let Ok(existing) = std::fs::read(&target) {
        if sha256_hex(&existing) == sha256 {
            return Ok(target);
        }
    }
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(&dir)?;
    let tmp = dir.join(format!(".{PANE_BINARY_NAME}.{}.{}.tmp", std::process::id(), temp_suffix()?));
    {
        use std::io::Write;
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o700);
        }
        let mut f = o.open(&tmp)?;
        if let Err(e) = f.write_all(bytes).and_then(|()| f.sync_all()) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    }
    if let Err(e) = std::fs::rename(&tmp, &target) {
        let _ = std::fs::remove_file(&tmp);
        // Another start may have put the same file there first.
        return match std::fs::read(&target) {
            Ok(existing) if sha256_hex(&existing) == sha256 => Ok(target),
            _ => Err(e),
        };
    }
    Ok(target)
}

/// A random part for one placement attempt's temp file name.
fn temp_suffix() -> std::io::Result<String> {
    let mut b = [0u8; 8];
    getrandom::getrandom(&mut b).map_err(|e| std::io::Error::other(format!("getrandom: {e}")))?;
    Ok(super::hex(&b))
}

fn sha256_hex(b: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    super::hex(&Sha256::digest(b))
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

    /// The second start takes the cached path and hashes
    /// nothing (a copy changed in place is not looked at again); a copy
    /// that's gone, or a new embedded hash, is placed again.
    #[test]
    fn the_placed_path_is_cached_per_process_by_its_source() {
        let home = tmp_home("cache");
        let cache = std::sync::Mutex::new(None);
        let bytes: &[u8] = b"embedded-pane-image-cached";
        let sha = sha256_hex(bytes);
        let first = place_cached(&cache, &home, Some((bytes, &sha)), None).expect("placed");
        assert_eq!(std::fs::read(&first).unwrap(), bytes);
        std::fs::write(&first, b"changed in place").unwrap();
        let second = place_cached(&cache, &home, Some((bytes, &sha)), None).expect("cached");
        assert_eq!(second, first);
        assert_eq!(std::fs::read(&second).unwrap(), b"changed in place", "taken from the cache: nothing was hashed or written");
        std::fs::remove_file(&first).unwrap();
        let third = place_cached(&cache, &home, Some((bytes, &sha)), None).expect("placed again");
        assert_eq!(std::fs::read(&third).unwrap(), bytes, "gone: placed again");
        let other: &[u8] = b"a newer pane image";
        let other_sha = sha256_hex(other);
        let fourth = place_cached(&cache, &home, Some((other, &other_sha)), None).expect("a new source");
        assert_ne!(fourth, third);
        assert_eq!(std::fs::read(&fourth).unwrap(), other);
        let fresh = std::sync::Mutex::new(None);
        assert!(place_cached(&fresh, &home, Some((bytes, &other_sha)), None).is_err(), "a wrong hash is refused");
        assert!(fresh.lock().unwrap().is_none(), "and never cached");
        let _ = std::fs::remove_dir_all(&home);
    }

    fn tmp_home(tag: &str) -> PathBuf {
        let h = std::env::temp_dir().join(format!("k2-pane-place-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&h);
        h
    }

    /// The embedded copy is placed, hash-checked, at
    /// `<home>/bin/<pane>/<version>-<sha12>/<pane>`, mode 0700, and reused;
    /// a wrong hash is refused; a tampered copy is written again.
    #[test]
    fn the_embedded_pane_is_placed_verified_and_reused() {
        let home = tmp_home("embed");
        let bytes: &[u8] = b"embedded-pane-image";
        let sha = sha256_hex(bytes);
        let p = place(&home, Some((bytes, &sha)), None).unwrap();
        assert_eq!(
            p,
            placement_root(&home).join(format!("{PLACED_VERSION}-{}", &sha[..12])).join(PANE_BINARY_NAME),
            "under the daemon's helper folder, named by the brand"
        );
        assert_eq!(std::fs::read(&p).unwrap(), bytes);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o700);
            assert_eq!(std::fs::metadata(p.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        }
        let mtime = std::fs::metadata(&p).unwrap().modified().unwrap();
        assert_eq!(place(&home, Some((bytes, &sha)), None).unwrap(), p);
        assert_eq!(std::fs::metadata(&p).unwrap().modified().unwrap(), mtime, "reused, not rewritten");
        let zero = "0".repeat(64);
        assert_eq!(place(&home, Some((bytes, &zero)), None).unwrap_err(), "embed_hash_mismatch");
        std::fs::write(&p, b"tampered").unwrap();
        assert_eq!(std::fs::read(place(&home, Some((bytes, &sha)), None).unwrap()).unwrap(), bytes, "a hash mismatch is written again");
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// Many starts placing the same pane at once all get the one placed
    /// file, whole, and leave no temp file behind.
    #[test]
    fn concurrent_placements_all_get_the_one_whole_file() {
        let home = tmp_home("race");
        let bytes: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let sha = sha256_hex(&bytes);
        let gate = std::sync::Arc::new(std::sync::Barrier::new(8));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let (home, bytes, sha, gate) = (home.clone(), bytes.clone(), sha.clone(), gate.clone());
                std::thread::spawn(move || {
                    gate.wait();
                    place(&home, Some((&bytes, &sha)), None)
                })
            })
            .collect();
        let got: Vec<PathBuf> = handles.into_iter().map(|h| h.join().unwrap().expect("every placement succeeds")).collect();
        assert!(got.iter().all(|p| *p == got[0]), "one path: {got:?}");
        assert_eq!(sha256_hex(&std::fs::read(&got[0]).unwrap()), sha, "the file is whole");
        let left: Vec<_> = std::fs::read_dir(got[0].parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left.len(), 1, "no temp file is left: {left:?}");
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// No embedded copy (the macOS app): the file beside the daemon, by its
    /// own hash; the embedded copy wins when there is one; neither is an
    /// error, never a guess.
    #[test]
    fn the_pane_beside_the_daemon_is_placed_when_none_is_embedded() {
        let home = tmp_home("beside");
        std::fs::create_dir_all(&home).unwrap();
        let beside = home.join("beside-the-daemon");
        std::fs::write(&beside, b"nested-pane-image").unwrap();
        // Off macOS a file beside the daemon is never taken: no embedded pane is no pane.
        let e = place_with(&home, None, Some(&beside), false).unwrap_err();
        assert!(e.starts_with("no_binary: this daemon was built without the pane embedded"), "{e}");
        assert!(!placement_root(&home).exists(), "nothing was placed");
        let e: &[u8] = b"embedded-on-linux";
        assert_eq!(std::fs::read(place_with(&home, Some((e, &sha256_hex(e))), Some(&beside), false).unwrap()).unwrap(), e);
        let place = |home: &Path, emb: Option<(&[u8], &str)>, b: Option<&Path>| place_with(home, emb, b, true);
        let p = place(&home, None, Some(&beside)).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"nested-pane-image");
        assert!(p.starts_with(placement_root(&home)));
        let e: &[u8] = b"embedded-wins";
        let q = place(&home, Some((e, &sha256_hex(e))), Some(&beside)).unwrap();
        assert_eq!(std::fs::read(&q).unwrap(), e);
        assert!(place(&home, None, None).unwrap_err().starts_with("no_binary"));
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_stub_test_build_beside_the_daemon_is_refused_and_nothing_is_placed() {
        let home = tmp_home("beside-stub");
        std::fs::create_dir_all(&home).unwrap();
        let beside = home.join("beside-the-daemon");
        let mut stub = b"\x7fELF....0.0.0 (".to_vec();
        stub.extend_from_slice(STUB_MARKER);
        stub.extend_from_slice(b")....");
        std::fs::write(&beside, &stub).unwrap();
        assert_eq!(place_with(&home, None, Some(&beside), true).unwrap_err(), "no_binary: stub test build refused");
        assert!(!placement_root(&home).exists(), "nothing was placed");
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_stub_test_build_embedded_is_refused_and_nothing_is_placed() {
        let home = tmp_home("embedded-stub");
        std::fs::create_dir_all(&home).unwrap();
        let mut stub = b"\x7fELF....0.0.0 (".to_vec();
        stub.extend_from_slice(STUB_MARKER);
        stub.extend_from_slice(b")....");
        let sha = sha256_hex(&stub);
        assert_eq!(place_with(&home, Some((&stub, &sha)), None, false).unwrap_err(), "no_binary: stub test build refused");
        assert!(!placement_root(&home).exists(), "nothing was placed");
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn the_placement_root_is_in_the_daemons_helper_folder() {
        let home = Path::new("/home/u/.k2");
        assert_eq!(placement_root(home), Path::new("/home/u/.k2/bin").join(PANE_BINARY_NAME));
    }
}

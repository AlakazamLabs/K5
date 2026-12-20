//! Test builds: a link to a folder that any user can make, for the rows on links beneath a root.
//! On Unix a symlink. On Windows a junction, since a symlink there takes Developer Mode or an
//! administrator: both are reparse points, which is all the kit looks at.

use std::io;
use std::path::Path;

/// Make `at` a link to the folder `target` (absolute).
#[cfg(unix)]
pub(crate) fn make(target: &Path, at: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, at)
}

/// Remove the link `at`, never what it points to.
#[cfg(unix)]
pub(crate) fn remove(at: &Path) -> io::Result<()> {
    std::fs::remove_file(at)
}

/// Make `at` a link to the folder `target` (absolute; it needn't be there).
#[cfg(windows)]
pub(crate) fn make(target: &Path, at: &Path) -> io::Result<()> {
    // the command takes no `\\?\` path
    let plain = |p: &Path| {
        let s = p.to_str().expect("a UTF-8 path").replace('/', r"\");
        s.strip_prefix(r"\\?\").unwrap_or(&s).to_owned()
    };
    let out = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J", &plain(at), &plain(target)])
        .output()?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        return Err(io::Error::other(format!("mklink /J: {said}")));
    }
    Ok(())
}

/// Remove the link `at`, never what it points to.
#[cfg(windows)]
pub(crate) fn remove(at: &Path) -> io::Result<()> {
    std::fs::remove_dir(at)
}

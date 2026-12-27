//! The small script that opens the app again once it has quit
//! (`settings::relaunch_via_open`).
//!
//! It is always a new file under a random name. On macOS it sits in a new
//! folder of its own, both open to this account only (0700), and removes
//! itself and that folder when it is done. The folder is in the account's
//! temp folder and not in K5's home: a restart can come before the person has
//! chosen a home. On Windows it is a new file in the account's own temp folder.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Writes `script` as a new helper under `base` and gives its full path to
/// `spawn`. When either fails, nothing stays behind.
pub(crate) fn start<T>(base: &Path, script: &str, spawn: impl FnOnce(&Path) -> io::Result<T>) -> io::Result<T> {
    let path = write(base, script)?;
    spawn(&path).inspect_err(|_| {
        let _ = std::fs::remove_file(&path);
        #[cfg(unix)]
        if let Some(dir) = path.parent() {
            let _ = std::fs::remove_dir(dir);
        }
    })
}

fn write(base: &Path, script: &str) -> io::Result<PathBuf> {
    let name = format!("k5-relaunch-{}", uuid::Uuid::new_v4().simple());
    #[cfg(unix)]
    {
        let dir = base.join(name);
        new_folder(&dir)?;
        let path = dir.join("relaunch.sh");
        new_file(&path, script).inspect_err(|_| {
            let _ = std::fs::remove_dir(&dir);
        })?;
        Ok(path)
    }
    #[cfg(not(unix))]
    {
        let path = base.join(format!("{name}.cmd"));
        new_file(&path, script)?;
        Ok(path)
    }
}

/// A new folder for this account only; a name that is taken is an error.
#[cfg(unix)]
fn new_folder(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(dir)
}

/// A new file; a name that is taken, by a link too, is an error.
fn new_file(path: &Path, text: &str) -> io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o700);
    let mut file = options.open(path)?;
    file.write_all(text.as_bytes()).inspect_err(|_| {
        let _ = std::fs::remove_file(path);
    })
}

/// macOS: wait for `pid` to end, open the bundle (the script's one argument,
/// so its path may hold any character), then remove the script and its folder.
#[cfg(any(target_os = "macos", all(test, unix)))]
pub(crate) fn mac_script(pid: u32) -> String {
    format!(
        "#!/bin/bash\n\
         # Relaunch helper: waits for the old process to exit, then reopens the app\n\
         while kill -0 {pid} 2>/dev/null; do sleep 0.2; done\n\
         # 1.5s (was 0.5s): the old instance's WebKit helper\n\
         # processes can outlive the main PID briefly; launching\n\
         # into that window risks a webview that never commits\n\
         # its first navigation (black screen after self-update).\n\
         sleep 1.5\n\
         open -a \"$1\"\n\
         rm -f \"$0\"\n\
         rmdir \"$(dirname \"$0\")\"\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_helper_has_a_name_of_its_own() {
        let base = tempfile::tempdir().unwrap();
        let (a, b) = (write(base.path(), "one").unwrap(), write(base.path(), "two").unwrap());
        assert_ne!(a, b);
        assert!(a.is_absolute());
        assert_eq!(std::fs::read_to_string(a).unwrap(), "one");
        assert_eq!(std::fs::read_to_string(b).unwrap(), "two");
    }

    #[test]
    fn a_file_name_that_is_taken_is_left_alone() {
        let base = tempfile::tempdir().unwrap();
        let taken = base.path().join("taken");
        std::fs::write(&taken, "theirs").unwrap();
        assert_eq!(new_file(&taken, "ours").unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(&taken).unwrap(), "theirs");
    }

    #[test]
    fn without_the_temp_folder_there_is_an_error() {
        let base = tempfile::tempdir().unwrap();
        assert!(write(&base.path().join("not-there"), "x").is_err());
        assert_eq!(std::fs::read_dir(base.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_helper_that_does_not_start_leaves_nothing_behind() {
        let base = tempfile::tempdir().unwrap();
        let mut seen = PathBuf::new();
        let failed: io::Result<()> = start(base.path(), "x", |path| {
            assert_eq!(std::fs::read_to_string(path).unwrap(), "x");
            seen = path.to_path_buf();
            Err(io::Error::other("no"))
        });
        assert_eq!(failed.unwrap_err().to_string(), "no");
        assert!(seen.starts_with(base.path()));
        assert_eq!(std::fs::read_dir(base.path()).unwrap().count(), 0);
        // One that starts stays: it still has to run.
        let path = start(base.path(), "x", |path| Ok(path.to_path_buf())).unwrap();
        assert!(path.exists());
    }

    /// `RELAUNCH_MODE` decides how a quit ends (`app_exit`).
    #[test]
    fn a_restart_that_failed_leaves_a_later_quit_as_it_was() {
        use crate::commands::settings::restart_outcome;
        use std::sync::atomic::{AtomicBool, Ordering};
        for started in [true, false] {
            let mode = AtomicBool::new(true);
            assert_eq!(restart_outcome(started, &mode).is_ok(), started);
            assert_eq!(mode.load(Ordering::Relaxed), started);
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_folder_is_new_and_this_accounts_only() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o7777;
        let base = tempfile::tempdir().unwrap();
        let path = write(base.path(), "x").unwrap();
        let dir = path.parent().unwrap();
        assert_eq!(dir.parent().unwrap(), base.path(), "a folder of its own");
        assert_eq!(mode(dir), 0o700);
        assert_eq!(mode(&path), 0o700);
        assert_eq!(new_folder(dir).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    }

    /// The real script, with a stand-in for macOS's `open` that notes what it
    /// was given.
    #[cfg(unix)]
    #[test]
    fn the_script_opens_the_app_and_removes_itself_and_its_folder() {
        use std::os::unix::fs::PermissionsExt;
        let base = tempfile::tempdir().unwrap();
        let bin = base.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let opened = base.path().join("opened");
        std::fs::write(bin.join("open"), format!("#!/bin/sh\nprintf '%s|' \"$@\" > '{}'\n", opened.display())).unwrap();
        std::fs::set_permissions(bin.join("open"), std::fs::Permissions::from_mode(0o700)).unwrap();
        // A process that has already ended.
        let mut gone = std::process::Command::new("/bin/sh").args(["-c", "exit 0"]).spawn().unwrap();
        gone.wait().unwrap();

        let app = "/Applications/An $HOME `App` \"1\" 'x'.app";
        let script = write(base.path(), &mac_script(gone.id())).unwrap();
        let status = std::process::Command::new("/bin/bash")
            .args([script.as_os_str(), app.as_ref()])
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(std::fs::read_to_string(&opened).unwrap(), format!("-a|{app}|"));
        assert!(!script.exists());
        assert!(!script.parent().unwrap().exists());
    }

    /// The restart runs only on macOS and Windows, so this reads it: both
    /// take their helper from here.
    #[test]
    fn the_restart_takes_its_helper_from_here() {
        let settings = include_str!("settings.rs");
        let (_, rest) = settings.split_once("pub fn relaunch_via_open(").expect("the restart");
        let (body, _) = rest.split_once("\n}\n").expect("its end");
        assert_eq!(body.matches("relaunch_helper::start(&std::env::temp_dir(), &script, |path| {").count(), 2);
        assert!(!body.contains("fs::write("));
        assert!(body.contains("restart_outcome(started, &crate::RELAUNCH_MODE)?;"));
    }
}

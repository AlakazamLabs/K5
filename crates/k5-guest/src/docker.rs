//! Docker inside the VM, started by its first use: this program listens on
//! `/run/docker.sock`, and the first connection starts `dockerd` with that
//! socket (systemd's socket activation, which dockerd speaks). A job that
//! never talks to Docker never waits for it. Its data is on scratch, and it
//! and every container run in the job's cgroup, under the job's memory
//! limit, and end with the job.

use std::fs::File;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::cgroup::JobCgroup;
use crate::init::say;

const DOCKERD: &str = "/usr/bin/dockerd";
const SOCK: &str = "/run/docker.sock";
pub const LOG: &str = "/work/docker.log";

/// The shell sets `LISTEN_PID` to its own pid, then becomes dockerd.
const START: &str = "export LISTEN_PID=$$ LISTEN_FDS=1; exec /usr/bin/dockerd -H fd:// --data-root /work/docker --exec-opt native.cgroupdriver=cgroupfs --cgroup-parent /job/containers";

/// dockerd's log: a regular file, new or emptied. Opening it never waits:
/// a FIFO or anything else the job left at `p` is refused, and dockerd's
/// output then goes nowhere.
fn log_file(p: &Path) -> std::io::Result<File> {
    let f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o644).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(p)?;
    if !f.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    // dockerd writes to it as to any file.
    // SAFETY: plain fcntl calls on a descriptor this function owns.
    let fl = unsafe { libc::fcntl(f.as_raw_fd(), libc::F_GETFL) };
    if fl < 0 || unsafe { libc::fcntl(f.as_raw_fd(), libc::F_SETFL, fl & !libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(f)
}

pub fn on_first_use(cg: &JobCgroup) -> Result<(), String> {
    if !std::path::Path::new(DOCKERD).exists() {
        return Ok(());
    }
    let _ = std::fs::remove_file(SOCK);
    let l = UnixListener::bind(SOCK).map_err(|e| format!("{SOCK}: {e}"))?;
    let _ = std::fs::set_permissions(SOCK, std::fs::Permissions::from_mode(0o660));
    let procs = std::fs::OpenOptions::new().write(true).open(cg.procs_file("docker")).map_err(|e| format!("its cgroup: {e}"))?;
    std::thread::spawn(move || {
        let mut p = libc::pollfd { fd: l.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        loop {
            // SAFETY: one valid pollfd; the listener lives in this thread.
            if unsafe { libc::poll(&mut p, 1, -1) } > 0 {
                break;
            }
            let e = std::io::Error::last_os_error();
            if e.kind() != std::io::ErrorKind::Interrupted {
                say(&format!("docker: waiting for a first use: {e}"));
                return;
            }
        }
        let log = log_file(Path::new(LOG)).and_then(|f| Ok((f.try_clone()?, f)));
        let mut c = Command::new("/bin/sh");
        c.args(["-c", START]).env_clear().env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin").env("HOME", "/root").current_dir("/").stdin(Stdio::null());
        match log {
            Ok((a, b)) => c.stdout(a).stderr(b),
            Err(_) => c.stdout(Stdio::null()).stderr(Stdio::null()),
        };
        let (sock, cg) = (l.as_raw_fd(), procs.as_raw_fd());
        // SAFETY: setsid, open, write, close and dup2 are async-signal-safe; both fds
        // outlive the spawn. dup2 to 3 clears close-on-exec, unless the
        // socket already is fd 3.
        unsafe {
            c.pre_exec(move || {
                libc::setsid();
                if libc::write(cg, c"0".as_ptr().cast(), 1) != 1 {
                    return Err(std::io::Error::last_os_error());
                }
                // Not PID 1's -1000: a Docker build that runs the VM out of
                // memory is killed in the job's cgroup, the guest goes on.
                crate::oom_score_job();
                let r = if sock == 3 { libc::fcntl(3, libc::F_SETFD, 0) } else { libc::dup2(sock, 3) };
                if r < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        match c.spawn() {
            Ok(_) => say("docker started"),
            Err(e) => say(&format!("docker didn't start: {e}")),
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A FIFO, a symlink or a folder at the log's path: refused at once,
    /// never waited on. A plain file is emptied and written as usual.
    #[test]
    fn the_log_is_a_regular_file_and_never_waits() {
        let d = tempfile::tempdir().unwrap();
        let fifo = d.path().join("fifo");
        let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        // SAFETY: a NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o644) }, 0);
        let link = d.path().join("link");
        std::os::unix::fs::symlink(d.path().join("elsewhere"), &link).unwrap();
        let dir = d.path().join("dir");
        std::fs::create_dir(&dir).unwrap();
        for p in [fifo, link, dir] {
            let (tx, rx) = std::sync::mpsc::channel();
            let q = p.clone();
            std::thread::spawn(move || tx.send(log_file(&q).is_err()));
            assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(5)), Ok(true), "{p:?}");
        }
        assert!(!d.path().join("elsewhere").exists());
        let plain = d.path().join("plain");
        std::fs::write(&plain, "old").unwrap();
        let mut f = log_file(&plain).unwrap();
        std::io::Write::write_all(&mut f, b"new").unwrap();
        assert_eq!(std::fs::read_to_string(&plain).unwrap(), "new");
    }
}

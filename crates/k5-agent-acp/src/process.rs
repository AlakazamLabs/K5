//! The vendor CLI as a child process: started by the driver itself (the
//! crate's own launcher takes no working directory and cannot remove
//! variables), in a process group of its own, so the whole tree it starts
//! can be ended.

#![allow(unsafe_code)]

use std::process::Stdio;
use std::time::{Duration, Instant};

use k5_agent_proto::{DriverError, ErrorKind, OpenParams};

pub(crate) struct Spawned {
    pub(crate) child: async_process::Child,
    pub(crate) stdin: async_process::ChildStdin,
    pub(crate) stdout: async_process::ChildStdout,
    pub(crate) stderr: async_process::ChildStderr,
    pub(crate) pid: u32,
}

/// Start `argv` (the never-ask command, when that mode chose it) in `params.cwd`,
/// with `params.env_remove` removed and `params.env_set` set.
pub(crate) fn spawn(argv: &[String], params: &OpenParams) -> Result<Spawned, DriverError> {
    let (prog, args) = argv.split_first().ok_or_else(|| DriverError::new(ErrorKind::HandshakeFailed, "no protocol command"))?;
    let mut cmd = std::process::Command::new(prog);
    cmd.args(args).current_dir(&params.cwd);
    for name in &params.env_remove {
        cmd.env_remove(name);
    }
    for (k, v) in &params.env_set {
        cmd.env(k, v);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        cmd.process_group(0);
    }
    let mut cmd = async_process::Command::from(cmd);
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| DriverError::new(ErrorKind::HandshakeFailed, format!("could not start {prog}: {e}")))?;
    let pid = child.id();
    let missing = || DriverError::new(ErrorKind::HandshakeFailed, "the CLI's pipes did not open");
    let stdin = child.stdin.take().ok_or_else(missing)?;
    let stdout = child.stdout.take().ok_or_else(missing)?;
    let stderr = child.stderr.take().ok_or_else(missing)?;
    Ok(Spawned { child, stdin, stdout, stderr, pid })
}

/// Send `sig` to the child's whole process group.
#[cfg(unix)]
pub(crate) fn signal_group(pid: u32, sig: i32) {
    // SAFETY: killpg only sends a signal; the group is the child's own (it
    // was started with process_group(0), so its id is the child's pid).
    unsafe {
        libc::killpg(pid as libc::pid_t, sig);
    }
}

/// Kill the group at once (a driver dropped without `close`).
pub(crate) fn kill_now(pid: u32, child: Option<&mut async_process::Child>) {
    #[cfg(unix)]
    {
        let _ = child;
        signal_group(pid, libc::SIGKILL);
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        if let Some(c) = child {
            let _ = c.kill();
        }
    }
}

fn exited(child: &mut async_process::Child) -> bool {
    !matches!(child.try_status(), Ok(None))
}

fn wait_for(child: &mut async_process::Child, d: Duration) -> bool {
    let end = Instant::now() + d;
    while Instant::now() < end {
        if exited(child) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    exited(child)
}

/// The clean end, after stdin was closed: 1 s to exit by itself, then TERM
/// to the group, then KILL after 2 s more. Anything left in the group after
/// the leader exits is ended too.
pub(crate) fn finish(mut child: async_process::Child, pid: u32) {
    if !wait_for(&mut child, Duration::from_secs(1)) {
        #[cfg(unix)]
        signal_group(pid, libc::SIGTERM);
        if !wait_for(&mut child, Duration::from_secs(2)) {
            kill_now(pid, Some(&mut child));
            wait_for(&mut child, Duration::from_secs(1));
        }
    }
    // Stragglers that ignored the closed pipes.
    #[cfg(unix)]
    signal_group(pid, libc::SIGKILL);
    let _ = pid;
}

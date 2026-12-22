//! `k5-guest`: the program inside a compute pool microVM. The binary is
//! `/sbin/k5-guest-init`, the VM's PID 1 (root pins that path in the
//! kernel's command line).
//!
//! 1. [`init`] (Linux): mounts the kernel's filesystems and the VM's disks,
//!    makes the job's cgroup, sets up the network if the VM has any, and
//!    dials the host (vsock port [`JOB_PORT`]).
//! 2. [`session::serve`]: one job over that stream, in `k5-guest-proto`
//!    frames: `Hello`/`Ready`, `Start`, the source (a tar, [`unpack`]),
//!    `Run`; then the command's output and stats, and one `Exit`.
//! 3. The VM powers itself off. One VM runs one job.
//!
//! **Trust.** The job runs as the VM's root beside this program, so nothing
//! here is a wall: the wall is the VM, and the host checks every byte this
//! program sends as hostile. What this code owes is being correct for an
//! honest job: no lost output, the real exit, no hang.
//!
//! Unix only; elsewhere the library is empty, so a whole-workspace build
//! still compiles.

#![cfg(unix)]

/// The vsock port the guest dials on the host. Root listens for exactly
/// this one (`k2-node` `admin::vm::JOB_PORT`).
pub const JOB_PORT: u32 = 52;

/// PID 1 keeps itself from the OOM killer (`oom_score_adj` -1000), and every
/// child inherits that. What runs for the job (the command, `dockerd`) gets 0
/// back, so the guest kernel's OOM killer ends it, not the whole VM's
/// progress. Call it between fork and exec: only open, write and close
/// (async-signal-safe). Errors are ignored: outside a VM there's nothing to
/// undo.
pub fn oom_score_job() {
    oom_score_zero(c"/proc/self/oom_score_adj");
}

fn oom_score_zero(path: &std::ffi::CStr) {
    // SAFETY: a NUL-terminated path and a static one-byte buffer; the fd is
    // closed before return.
    unsafe {
        let a = libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
        if a >= 0 {
            libc::write(a, c"0".as_ptr().cast(), 1);
            libc::close(a);
        }
    }
}

pub mod cgroup;
#[cfg(target_os = "linux")]
pub mod docker;
#[cfg(target_os = "linux")]
pub mod init;
#[cfg(target_os = "linux")]
pub mod net;
pub mod session;
pub mod unpack;

#[cfg(test)]
mod tests {
    #[test]
    fn the_job_s_oom_score_is_written_as_0() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("oom_score_adj");
        std::fs::write(&p, "").unwrap();
        super::oom_score_zero(&std::ffi::CString::new(p.to_str().unwrap()).unwrap());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "0");
    }
}

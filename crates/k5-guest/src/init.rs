//! PID 1 of the VM: the disks, the kernel's filesystems, the job's cgroup,
//! the network, the dial, the job, the power-off.
//!
//! The disks, in the order root attaches them (`k2-node` `admin::vm::plan`):
//! `vda` the root filesystem (this VM's own copy), `vdb` the toolchain disk
//! (shared, read-only), `vdc` scratch (empty), then up to four caches.
//! Scratch holds the source, the job's home and its temp files, so a job
//! has the whole disk its size names.

use std::ffi::CString;
use std::fs;
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::cgroup::{mem_total, JobCgroup};
use crate::session::{serve, Config, Ended};
use crate::{net, JOB_PORT};

pub const TOOLCHAIN: &str = "/opt/toolchain";
pub const WORK: &str = "/work";
/// `KEY=VALUE` lines the toolchain disk adds to every job's environment.
const TOOLCHAIN_ENV: &str = "/opt/toolchain/k5-env";
/// How long the host may take to answer the dial.
const DIAL: Duration = Duration::from_secs(20);
/// How long the host may take to close after the last frame.
const CLOSE: Duration = Duration::from_secs(5);
/// How long the processes left at the end may take to go.
const QUIESCE: Duration = Duration::from_secs(3);

/// The kernel's log: nothing reads it on a pool host (there is no
/// console), but a build's own boot test does.
pub(crate) fn say(msg: &str) {
    let _ = fs::write("/dev/kmsg", format!("<5>k5-guest: {msg}\n"));
}

fn mount(src: &str, dst: &str, fstype: &str, flags: libc::c_ulong, data: &str) -> Result<(), String> {
    let _ = fs::create_dir_all(dst);
    let c = |s: &str| CString::new(s).expect("no NUL in a constant");
    let (s, d, t, o) = (c(src), c(dst), c(fstype), c(data));
    // SAFETY: four NUL-terminated strings that outlive the call.
    if unsafe { libc::mount(s.as_ptr(), d.as_ptr(), t.as_ptr(), flags, o.as_ptr().cast()) } != 0 {
        let e = std::io::Error::last_os_error();
        // Already there (the kernel mounts devtmpfs itself).
        if e.raw_os_error() != Some(libc::EBUSY) {
            return Err(format!("mount {src} on {dst}: {e}"));
        }
    }
    Ok(())
}

/// Descriptors 0, 1 and 2 are `/dev/null` and 3 holds a spare one (closed
/// at exec), whatever the kernel left open. Everything this program opens
/// then gets 4 or above: a child's stdio, set up before its `pre_exec`,
/// never lands on a descriptor that code still uses, and neither does the
/// pipe that reports a failed exec. No allocation (also safe after fork).
pub(crate) fn low_fds() -> std::io::Result<()> {
    let err = std::io::Error::last_os_error;
    // SAFETY: a NUL-terminated path; the descriptors are only numbers here.
    unsafe {
        let fd = libc::open(c"/dev/null".as_ptr(), libc::O_RDWR | libc::O_CLOEXEC);
        if fd < 0 {
            return Err(err());
        }
        for t in 0..4 {
            if t != fd && libc::dup2(fd, t) < 0 {
                return Err(err());
            }
            if libc::fcntl(t, libc::F_SETFD, if t == 3 { libc::FD_CLOEXEC } else { 0 }) < 0 {
                return Err(err());
            }
        }
        if fd > 3 {
            libc::close(fd);
        }
    }
    Ok(())
}

fn filesystems() -> Result<(), String> {
    use libc::{MS_BIND, MS_NOATIME, MS_NODEV, MS_NOEXEC, MS_NOSUID, MS_RDONLY, MS_REMOUNT};
    mount("proc", "/proc", "proc", MS_NOSUID | MS_NODEV | MS_NOEXEC, "")?;
    mount("devtmpfs", "/dev", "devtmpfs", MS_NOSUID, "mode=0755")?;
    low_fds().map_err(|e| format!("/dev/null on 0-3: {e}"))?;
    mount("/dev/vda", "/", "ext4", MS_REMOUNT | MS_NOATIME, "")?;
    mount("sysfs", "/sys", "sysfs", MS_NOSUID | MS_NODEV | MS_NOEXEC, "")?;
    mount("devpts", "/dev/pts", "devpts", MS_NOSUID | MS_NOEXEC, "mode=0620,gid=5,ptmxmode=0666")?;
    mount("tmpfs", "/dev/shm", "tmpfs", MS_NOSUID | MS_NODEV, "mode=1777")?;
    mount("tmpfs", "/run", "tmpfs", MS_NOSUID | MS_NODEV, "mode=0755")?;
    mount("cgroup2", "/sys/fs/cgroup", "cgroup2", MS_NOSUID | MS_NODEV | MS_NOEXEC, "")?;
    for (l, t) in [("/dev/fd", "/proc/self/fd"), ("/dev/stdin", "/proc/self/fd/0"), ("/dev/stdout", "/proc/self/fd/1"), ("/dev/stderr", "/proc/self/fd/2")] {
        let _ = std::os::unix::fs::symlink(t, l);
    }
    mount("/dev/vdb", TOOLCHAIN, "ext4", MS_RDONLY | MS_NODEV | MS_NOATIME, "")?;
    mount("/dev/vdc", WORK, "ext4", MS_NODEV | MS_NOATIME, "")?;
    for d in ["src", "home", "tmp"] {
        fs::create_dir_all(format!("{WORK}/{d}")).map_err(|e| format!("{WORK}/{d}: {e}"))?;
    }
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(format!("{WORK}/tmp"), fs::Permissions::from_mode(0o1777));
    for t in ["/tmp", "/var/tmp"] {
        mount(&format!("{WORK}/tmp"), t, "none", MS_BIND, "")?;
    }
    for (i, dev) in CACHE_DEVS.iter().enumerate() {
        if Path::new("/sys/block").join(dev).exists() {
            mount(&format!("/dev/{dev}"), &cache_dir(i), "ext4", MS_NODEV | MS_NOATIME, "")?;
        }
    }
    Ok(())
}

/// The cache disks, in order; the next job of the same account mounts
/// them again.
const CACHE_DEVS: [&str; 4] = ["vdd", "vde", "vdf", "vdg"];

fn cache_dir(i: usize) -> String {
    format!("/cache/{i}")
}

/// Before the power-off: every other process is killed and reaped, so its
/// files are closed, then each cache disk is unmounted, or made read-only
/// if it is still busy, so its filesystem is clean for the next job.
fn quiesce() {
    // SAFETY: a plain kill. From PID 1, -1 is every process but this one.
    unsafe { libc::kill(-1, libc::SIGKILL) };
    let until = Instant::now() + QUIESCE;
    loop {
        // SAFETY: a null status pointer is allowed.
        let r = unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) };
        if r > 0 {
            continue;
        }
        if r < 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            break; // none left
        }
        if Instant::now() >= until {
            say("some processes didn't end before the power-off");
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let dirs: Vec<String> = (0..CACHE_DEVS.len()).map(cache_dir).collect();
    for e in release(&dirs, umount, remount_ro) {
        say(&e);
    }
}

fn umount(dir: &str) -> std::io::Result<()> {
    let c = CString::new(dir).expect("no NUL in a cache path");
    // SAFETY: a NUL-terminated path that outlives the call.
    if unsafe { libc::umount2(c.as_ptr(), 0) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

fn remount_ro(dir: &str) -> std::io::Result<()> {
    let c = CString::new(dir).expect("no NUL in a cache path");
    let flags = libc::MS_REMOUNT | libc::MS_RDONLY | libc::MS_NODEV | libc::MS_NOATIME;
    // SAFETY: a NUL-terminated path; the other pointers may be null for a
    // remount.
    if unsafe { libc::mount(std::ptr::null(), c.as_ptr(), std::ptr::null(), flags, std::ptr::null()) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Unmount each of `dirs`; one that isn't mounted is skipped, one that is
/// busy is made read-only instead. Returns what couldn't be done.
fn release(dirs: &[String], umount: impl Fn(&str) -> std::io::Result<()>, remount_ro: impl Fn(&str) -> std::io::Result<()>) -> Vec<String> {
    let mut left = Vec::new();
    for d in dirs {
        match umount(d) {
            Ok(()) => {}
            Err(e) if matches!(e.raw_os_error(), Some(libc::EINVAL | libc::ENOENT)) => {}
            Err(e) => {
                if let Err(r) = remount_ro(d) {
                    left.push(format!("{d}: unmount: {e}; read-only: {r}"));
                }
            }
        }
    }
    left
}

fn network() -> Result<(), String> {
    net::up("lo")?;
    let Ok(mac) = fs::read_to_string("/sys/class/net/eth0/address") else { return Ok(()) };
    match net::from_mac(&mac) {
        Some((ip, gw)) => net::configure("eth0", ip, gw),
        None => {
            say("eth0's MAC carries no address: the network stays down");
            Ok(())
        }
    }
}

/// The stream to the host. A vsock stream reads, writes, shuts down and
/// dups like a Unix one, so the session uses that type for both.
fn dial() -> Result<UnixStream, String> {
    let until = Instant::now() + DIAL;
    loop {
        // SAFETY: socket() has no memory arguments; the fd it returns is
        // owned here and nowhere else.
        let fd = unsafe { libc::socket(libc::AF_VSOCK, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
        let e = if fd < 0 {
            std::io::Error::last_os_error()
        } else {
            let s = unsafe { OwnedFd::from_raw_fd(fd) };
            // SAFETY: a zeroed sockaddr_vm is valid; its size is passed.
            let mut a: libc::sockaddr_vm = unsafe { std::mem::zeroed() };
            a.svm_family = libc::AF_VSOCK as u16;
            a.svm_cid = libc::VMADDR_CID_HOST;
            a.svm_port = JOB_PORT;
            let len = std::mem::size_of::<libc::sockaddr_vm>() as u32;
            if unsafe { libc::connect(fd, (&raw const a).cast(), len) } == 0 {
                return Ok(UnixStream::from(s));
            }
            std::io::Error::last_os_error()
        };
        if Instant::now() >= until {
            return Err(format!("dial the host: {e}"));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The environment every job starts with; its own comes after.
fn base_env() -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = [
        ("PATH", "/opt/toolchain/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"),
        ("HOME", "/work/home"),
        ("TMPDIR", "/work/tmp"),
        ("USER", "root"),
        ("LOGNAME", "root"),
        ("SHELL", "/bin/bash"),
        ("LANG", "C.UTF-8"),
    ]
    .map(|(k, v)| (k.into(), v.into()))
    .into();
    if let Ok(t) = fs::read_to_string(TOOLCHAIN_ENV) {
        env.extend(env_lines(&t));
    }
    env
}

fn env_lines(t: &str) -> Vec<(String, String)> {
    t.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim().to_string(), v.to_string())).filter(|(k, _)| !k.is_empty()).collect()
}

fn version() -> String {
    let v = fs::read_to_string("/etc/k5-image").unwrap_or_default();
    cut(format!("{} image {}", option_env!("K5_GUEST_VERSION").unwrap_or("dev"), v.trim()), k5_guest_proto::VERSION_MAX)
}

/// At most `max` bytes, cut at a character's start.
fn cut(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut n = max;
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        s.truncate(n);
    }
    s
}

fn job() -> Result<Ended, String> {
    filesystems()?;
    let _ = fs::write("/proc/sys/kernel/hostname", "k5");
    // This program outlives a job that runs out of memory.
    let _ = fs::write("/proc/self/oom_score_adj", "-1000");
    network()?;
    let total = mem_total(&fs::read_to_string("/proc/meminfo").unwrap_or_default()).ok_or("no MemTotal")?;
    let cgroup = JobCgroup::make(Path::new("/sys/fs/cgroup"), total)?;
    if let Err(e) = crate::docker::on_first_use(&cgroup) {
        say(&format!("docker: {e}"));
    }
    let cfg = Config {
        version: version(),
        src: format!("{WORK}/src").into(),
        env: base_env(),
        cgroup: Some(cgroup),
        reap_all: true,
        stats_every: Duration::from_secs(10),
        grace: Duration::from_secs(5),
    };
    let s = dial()?;
    let tail = s.try_clone().map_err(|e| format!("dup the stream: {e}"))?;
    let end = serve(s, &cfg);
    // The last frames are still on their way through the VM's device: wait
    // for the host to close before the VM goes.
    wait_closed(tail);
    Ok(end)
}

fn wait_closed(mut s: UnixStream) {
    use std::io::Read;
    let until = Instant::now() + CLOSE;
    let mut b = [0u8; 4096];
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() || s.set_read_timeout(Some(left)).is_err() {
            return;
        }
        match s.read(&mut b) {
            Ok(n) if n > 0 => {}
            _ => return,
        }
    }
}

/// PID 1. Never returns: whatever happened, the VM ends.
pub fn run() -> ! {
    match job() {
        Ok(e) => say(&format!("ended: {e:?}")),
        Err(e) => say(&format!("failed: {e}")),
    }
    quiesce();
    // SAFETY: no memory arguments. With `reboot=k` Firecracker sees the
    // reset and exits.
    unsafe {
        libc::sync();
        libc::reboot(libc::RB_AUTOBOOT);
    }
    loop {
        std::thread::sleep(Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_is_cut_by_bytes() {
        assert_eq!(cut("abc".into(), 64), "abc");
        assert_eq!(cut("a".repeat(70), 64), "a".repeat(64));
        // Two bytes each: 32 of them fit, and a cut never splits one.
        assert_eq!(cut("é".repeat(40), 64), "é".repeat(32));
        assert_eq!(cut(format!("a{}", "é".repeat(40)), 64), format!("a{}", "é".repeat(31)));
    }

    #[test]
    fn toolchain_env_lines() {
        let v = env_lines("# c\nA=1\nB=x=y\n\nnope\n=z\n");
        assert_eq!(v, [("A".to_string(), "1".to_string()), ("B".to_string(), "x=y".to_string())]);
    }

    /// With 0-3 closed, as when the kernel finds no console: afterwards
    /// 0-2 are /dev/null and kept at exec, 3 is /dev/null and closed at
    /// exec, and the next descriptor opened is above them. In a child, so
    /// this test's own descriptors stay as they are.
    /// The forked child's checks; its exit code says which failed.
    /// SAFETY: only close, open, dup2, fcntl and fstat (safe after fork).
    unsafe fn low_fds_child(null: libc::dev_t) -> i32 {
        for fd in 0..4 {
            libc::close(fd);
        }
        if low_fds().is_err() {
            return 10;
        }
        for fd in 0..4 {
            let mut st: libc::stat = std::mem::zeroed();
            if libc::fstat(fd, &mut st) != 0 || st.st_rdev != null {
                return 20 + fd;
            }
            let cloexec = libc::fcntl(fd, libc::F_GETFD) & libc::FD_CLOEXEC != 0;
            if cloexec != (fd == 3) {
                return 30 + fd;
            }
        }
        let n = libc::open(c"/".as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC);
        if n < 4 {
            return 40 + n.max(0);
        }
        0
    }

    /// With 0-3 closed, as when the kernel finds no console: afterwards
    /// 0-2 are /dev/null and kept at exec, 3 is /dev/null and closed at
    /// exec, and the next descriptor opened is above them. In a child, so
    /// this test's own descriptors stay as they are.
    #[test]
    fn low_descriptors_are_null_and_never_reused() {
        // SAFETY: a zeroed stat buffer is valid; the child only runs
        // `low_fds_child`, then _exit.
        unsafe {
            let mut null: libc::stat = std::mem::zeroed();
            assert_eq!(libc::stat(c"/dev/null".as_ptr(), &mut null), 0);
            let pid = libc::fork();
            assert!(pid >= 0);
            if pid == 0 {
                libc::_exit(low_fds_child(null.st_rdev));
            }
            let mut st = 0;
            assert_eq!(libc::waitpid(pid, &mut st, 0), pid);
            assert!(libc::WIFEXITED(st), "{st}");
            assert_eq!(libc::WEXITSTATUS(st), 0);
        }
    }

    #[test]
    fn caches_are_unmounted_or_read_only() {
        use std::cell::RefCell;
        use std::io::Error;
        let dirs: Vec<String> = (0..4).map(cache_dir).collect();
        let ro = RefCell::new(Vec::new());
        let left = release(
            &dirs,
            |d| match d {
                "/cache/0" => Ok(()),
                "/cache/1" => Err(Error::from_raw_os_error(libc::EINVAL)),
                _ => Err(Error::from_raw_os_error(libc::EBUSY)),
            },
            |d| {
                ro.borrow_mut().push(d.to_string());
                if d == "/cache/3" {
                    Err(Error::from_raw_os_error(libc::EBUSY))
                } else {
                    Ok(())
                }
            },
        );
        assert_eq!(*ro.borrow(), ["/cache/2", "/cache/3"]);
        assert_eq!(left.len(), 1);
        assert!(left[0].starts_with("/cache/3: "), "{left:?}");
    }

    /// The power-off comes after the caches are released.
    #[test]
    fn the_power_off_comes_after_the_caches() {
        let src = include_str!("init.rs");
        let run = &src[src.find("pub fn run() -> !").unwrap()..src.find("#[cfg(test)]").unwrap()];
        let (q, s, r) = (run.find("quiesce();"), run.find("libc::sync();"), run.find("libc::reboot("));
        assert!(q.is_some() && q < s && s < r, "{q:?} {s:?} {r:?}");
    }

    #[test]
    fn the_port_is_roots() {
        // k2-node can't be a dependency here, so the number is read from it.
        let vm = include_str!("../../k2-node/src/admin/vm.rs");
        assert!(vm.contains(&format!("pub const JOB_PORT: u32 = {JOB_PORT};")));
        let image = include_str!("../../k2-node/src/admin/vmimage.rs");
        assert!(image.contains("init=/sbin/k5-guest-init"));
    }
}

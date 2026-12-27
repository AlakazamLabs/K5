//! Caller is the daemon (§6).
//!
//! `/etc/k2-root-helper/daemon.toml` (root:root 0644, written by the
//! installer) names each daemon: user, systemd unit, scope. A `daemon`
//! verb runs only when the process that ran `sudo` is that unit's main
//! process:
//!
//! 1. take the parent pid and hold it (pidfd) at once;
//! 2. while that process is a root-owned sudo (`/usr/bin/sudo`, sudo-rs),
//!    step to its parent, holding each, up to 3 hops (covers sudo as the
//!    parent with a PAM session or `use_pty` monitor, and sudo exec'ing);
//! 3. its real uid must be a configured daemon user's;
//! 4. it must equal the unit's `MainPID` (systemd, right scope);
//! 5. the process just below it (the outermost sudo, or the helper when
//!    sudo exec'd) must be in the daemon's session (sid == MainPID): a
//!    terminal the daemon spawned has its own session (setsid), so a shell
//!    tab that `exec sudo …` is refused;
//! 6. every held process must still be alive (no pid reuse).
//!
//! Any doubt is a refusal (exit 77), never an allow.

use k2_root_proto::caller::{match_main_pid, parse_daemon_toml, SystemdQuery, DAEMON_TOML_MAX};
use k2_root_proto::owner_reset::cgroup_outside_agents;
use k2_root_proto::paths::{DAEMON_TOML, SUDO_EXES};

pub use k2_root_proto::caller::DaemonEntry;

use crate::ctx::{Ctx, Fail, HResult, ProcHandle};

/// Read the config: a regular file, never through a link, and (in
/// production) root-owned and not writable by group or other.
pub fn load_daemons(ctx: &Ctx) -> Result<Vec<DaemonEntry>, &'static str> {
    let dir = ctx
        .dir("/etc/k2-root-helper")
        .map_err(|_| "daemon.toml missing")?;
    let name = std::ffi::OsStr::new("daemon.toml");
    let st = dir
        .lstat(name)
        .map_err(|_| "daemon.toml unreadable")?
        .ok_or("daemon.toml missing")?;
    if crate::fsx::kind_of(crate::fsx::mode(&st)) != crate::fsx::Kind::File {
        return Err("daemon.toml is not a regular file");
    }
    if crate::fsx::mode(&st) & 0o022 != 0 {
        return Err("daemon.toml is group/other-writable");
    }
    if ctx.real_owners && st.st_uid != 0 {
        return Err("daemon.toml is not root-owned");
    }
    let bytes = dir
        .read_file(name, DAEMON_TOML_MAX)
        .map_err(|_| "daemon.toml unreadable")?
        .ok_or("daemon.toml missing")?;
    let text = std::str::from_utf8(&bytes).map_err(|_| "daemon.toml unreadable")?;
    let _ = DAEMON_TOML;
    parse_daemon_toml(text)
}

/// Who called.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    /// The first non-sudo ancestor.
    pub pid: i32,
    pub uid: Option<u32>,
    /// The configured daemon user that uid belongs to, if any.
    pub user: Option<String>,
    /// Passed the full check (§6.2).
    pub is_daemon: bool,
    /// Why not, when it isn't (audit only).
    pub why_not: Option<&'static str>,
}

/// What steps 1–2 found.
struct Walk {
    /// The first non-sudo ancestor.
    pid: i32,
    /// Every sudo stepped over, the helper's own parent first; the last is
    /// the process just below `pid` (none: the helper's parent is `pid`).
    sudos: Vec<i32>,
    /// A handle for each process looked at that could be held.
    held: Vec<Box<dyn ProcHandle>>,
}

/// Steps 1–2.
fn walk(ctx: &Ctx) -> Walk {
    let mut held = Vec::new();
    let mut p = ctx.procs.parent_pid();
    let mut sudos = Vec::new();
    if let Some(h) = ctx.procs.hold(p) {
        held.push(h);
    }
    for _ in 0..3 {
        let is_sudo = match ctx.procs.exe(p) {
            Some((exe, owner)) => owner == 0 && SUDO_EXES.iter().any(|s| exe.as_os_str() == *s),
            None => false,
        };
        if !is_sudo {
            break;
        }
        let Some(pp) = ctx.procs.ppid_of(p) else {
            break;
        };
        sudos.push(p);
        p = pp;
        if let Some(h) = ctx.procs.hold(p) {
            held.push(h);
        }
    }
    Walk { pid: p, sudos, held }
}

/// The helper's view of systemd for the shared check: its `Exec`
/// (absolute programs, env cleared) and process table; runs as root, so
/// the `runuser` fallback for user-scope daemons is available.
struct HelperQuery<'a>(&'a Ctx);

impl SystemdQuery for HelperQuery<'_> {
    fn run(&self, prog: &str, args: &[String]) -> Option<(i32, Vec<u8>)> {
        let out = self.0.exec.run(prog, args, None).ok()?;
        Some((out.status, out.stdout))
    }
    fn uid_of_user(&self, user: &str) -> Option<u32> {
        self.0.procs.uid_of_user(user)
    }
    fn can_runuser(&self) -> bool {
        true
    }
}

/// The unit's main pid in its scope (`k2_root_proto::caller::main_pid`).
pub fn main_pid(ctx: &Ctx, d: &DaemonEntry) -> Option<i32> {
    k2_root_proto::caller::main_pid(&HelperQuery(ctx), d)
}

/// Identify the caller. `full` runs the MainPID check (only `daemon` verbs
/// need it; `open` verbs record pid/uid for the audit line).
pub fn identify(ctx: &Ctx, full: bool) -> Caller {
    let Walk { pid, sudos, held } = walk(ctx);
    let uid = ctx.procs.ruid_of(pid);
    let daemons = load_daemons(ctx);
    let mut c = Caller {
        pid,
        uid,
        user: None,
        is_daemon: false,
        why_not: None,
    };
    let daemons = match daemons {
        Ok(d) => d,
        Err(e) => {
            c.why_not = Some(e);
            return c;
        }
    };
    let Some(uid) = uid else {
        c.why_not = Some("caller uid unknown");
        return c;
    };
    let mine: Vec<&DaemonEntry> = daemons
        .iter()
        .filter(|d| ctx.procs.uid_of_user(&d.user) == Some(uid))
        .collect();
    let Some(first) = mine.first() else {
        c.why_not = Some("caller uid is not a daemon user");
        return c;
    };
    c.user = Some(first.user.clone());
    if !full {
        return c;
    }
    let d = match match_main_pid(&HelperQuery(ctx), &daemons, pid, uid) {
        Ok(d) => d,
        Err(why) => {
            c.why_not = Some(why);
            return c;
        }
    };
    // The process that the daemon spawned (the outermost sudo, or the
    // helper itself when sudo exec'd it) must still be in the daemon's
    // session. systemd makes every service's main process a session
    // leader; the daemon's own `sudo` calls inherit that session, while
    // terminals and published services `setsid()`. Without this, a K2
    // shell tab (a direct child of the daemon) that `exec sudo …` would be
    // "the daemon's child sudo".
    let sid = match sudos.last() {
        Some(s) => ctx.procs.sid_of(*s),
        None => ctx.procs.own_sid(),
    };
    if sid != Some(pid) {
        c.why_not = Some("caller is not in the daemon's session (setsid child of the daemon)");
        return c;
    }
    if held.is_empty() || !held.iter().all(|h| h.alive()) {
        c.why_not = Some("caller process changed during the check");
        return c;
    }
    c.user = Some(d.user.clone());
    c.is_daemon = true;
    c
}

/// [`root_shell`]'s answer: who called, and why it isn't accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootShell {
    pub pid: i32,
    pub uid: Option<u32>,
    /// `(key for the audit line, the reason in words)`.
    pub refused: Option<(&'static str, String)>,
}

/// The caller check of the two root-only entries (`badge-unload`,
/// `agents-record-off`): a process root itself runs, outside the agents'
/// slice. They are for emergencies, so nothing here asks for a running
/// daemon, its `daemon.toml` or systemd.
///
/// 1. the caller (the first process above any sudo) is a process of its
///    own, never pid 1, with real uid root;
/// 2. root started every sudo in between (its real uid is its starter's);
///    where sudo became the helper itself and is no longer to be seen, the
///    `SUDO_UID` it left (one the caller doesn't have too) is root's;
/// 3. the helper and every process above it run outside the agents' slice.
///    The daemon's own unit is no reason to refuse: a person's only way in
///    may be a terminal there, and a command they approved starts there;
/// 4. each process looked at is held, and still there at the end.
pub fn root_shell(ctx: &Ctx) -> RootShell {
    let w = walk(ctx);
    let uid = ctx.procs.ruid_of(w.pid);
    let refused = root_shell_check(ctx, &w, uid).err();
    RootShell { pid: w.pid, uid, refused }
}

fn root_shell_check(ctx: &Ctx, w: &Walk, uid: Option<u32>) -> Result<(), (&'static str, String)> {
    let not_root = |why: &str| Err(("not_a_root_shell", format!("run it from a root shell ({why})")));
    if ctx.euid != 0 {
        return not_root("it isn't running as root");
    }
    if w.pid <= 1 {
        return not_root("nothing but the system's first process started it; from a unit or with run0, start a shell that runs it, for example: systemd-run --pty bash");
    }
    if uid != Some(ctx.root_uid) {
        return not_root("open one first, for example with: sudo -i");
    }
    if !w.sudos.iter().all(|s| ctx.procs.ruid_of(*s) == Some(ctx.root_uid)) {
        return not_root("another user started its sudo");
    }
    if let Some(by) = ctx.procs.sudo_uid(None) {
        if by != ctx.root_uid.to_string() && ctx.procs.sudo_uid(Some(w.pid)).as_ref() != Some(&by) {
            return not_root("another user started its sudo");
        }
    }
    let mut pids = vec!["self".to_string()];
    pids.extend(crate::owner_reset::ancestors(ctx).iter().map(i32::to_string));
    for pid in &pids {
        let Some(cg) = crate::owner_reset::read_cgroup(ctx, pid) else {
            return Err(("cgroup_unreadable", "the cgroup of a calling process can't be read; run it again".into()));
        };
        if let Err(why) = cgroup_outside_agents(&cg, None) {
            return Err(("agents", format!("{why}. Open a root shell outside it (your own SSH login, the console, or as root: systemd-run --pty bash) and run it there")));
        }
    }
    if w.held.len() != w.sudos.len() + 1 || !w.held.iter().all(|h| h.alive()) {
        return Err(("caller_gone", "the calling process ended while it was checked; run it again".into()));
    }
    Ok(())
}

/// For `daemon` verbs: the daemon's user, or exit 77.
pub fn require_daemon(c: &Caller) -> HResult<String> {
    match (&c.user, c.is_daemon) {
        (Some(u), true) => Ok(u.clone()),
        _ => Err(Fail::not_daemon()),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn daemon_toml_rules_are_the_shared_ones() {
        let ok = "[[daemon]]\nuser = \"k2\"\nunit = \"k2-daemon.service\"\nscope = \"system\"\n";
        assert_eq!(super::parse_daemon_toml(ok).unwrap()[0].user, "k2");
        assert!(super::parse_daemon_toml("[[daemon]]\nuser = \"K2\"\nunit = \"x.service\"\nscope = \"system\"\n").is_err());
    }
}

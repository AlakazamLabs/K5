//! Who started the running k2-ptyd (0.47.6, the switch's Accessibility gap).
//!
//! macOS charges a process's privacy permissions (Accessibility, Screen
//! Recording) to its *responsible* process, fixed when the process starts.
//! Every agent runs under k2-ptyd, and ptyd's responsible process is the
//! daemon that launched it. A Mac switched from K2 to K5 keeps the ptyd the
//! K2 daemon launched (K5 adopts it, and may exec-upgrade it in place, same
//! pid), so its agents stay charged to `dev.k2.app.daemon`, whose program is
//! gone: macOS denies them whatever the person grants K5. Only a fresh ptyd,
//! launched by this daemon, fixes it.
//!
//! The facts, cheapest and recorded first (no private API):
//! 1. **The launch record** (`<home>/run/ptyd/launched-by.json`): written by
//!    a daemon from 0.47.6 on when IT launches ptyd: the ptyd's boot id, the
//!    daemon's app id (`brand::ids::DAEMON`) and program. When its boot id is
//!    the running ptyd's, it settles the question: same app, another app, or
//!    a launcher whose program no longer exists.
//! 2. **The home move's journal** (`<home>/run/k5-move/move.json`, K5's
//!    first boot): no daemon runs during the move, so a ptyd that started
//!    before the move started was launched by the K2 daemon.
//! 3. **The ptyd's start time**, from the OS (libproc on macOS, procfs on
//!    Linux): public, and survives an exec-upgrade (same process).
//!
//! [`classify`] is the rule, pure, over [`HostFacts`]; [`gather`] reads the
//! facts for a home. Whether it matters (macOS only: Linux has no TCC) is
//! the caller's call.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The launch record's file name, in ptyd's run dir (`Paths::dir`).
pub const LAUNCH_RECORD: &str = "launched-by.json";

/// What a daemon writes when it launches ptyd.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchRecord {
    /// The ptyd's boot id (its `hello`), kept across an exec-upgrade.
    pub boot_id: String,
    /// The launching daemon's app id (`brand::ids::DAEMON`).
    pub app_id: String,
    /// The launching daemon's program.
    pub exe: String,
    pub pid: i32,
    pub at_ms: u64,
}

/// The home move's two facts this needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MoveFact {
    /// When the move started (unix ms): no daemon ran from then on.
    pub started_ms: u64,
    /// A fresh install: nothing moved, so no K2 ptyd can be running.
    pub fresh: bool,
}

/// Everything [`classify`] looks at.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostFacts {
    /// The running ptyd's pid (its lock file), only when that process lives.
    pub ptyd_pid: Option<i32>,
    /// The running ptyd's boot id (this daemon's owner connection).
    pub ptyd_boot_id: Option<String>,
    /// When the running ptyd started (unix ms).
    pub ptyd_started_ms: Option<u64>,
    pub launch: Option<LaunchRecord>,
    /// Whether the launch record's program still exists.
    pub launcher_exe_exists: Option<bool>,
    pub moved: Option<MoveFact>,
    /// This daemon's app id.
    pub this_app: String,
}

/// Who started the running ptyd, as far as the facts say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostOrigin {
    /// No ptyd runs: the next agent starts one from this daemon.
    NoHost,
    /// This app launched it (its record, or it started after the switch).
    Same,
    /// Another app's daemon launched it (its record says so).
    OtherApp { app: String },
    /// This app launched it, from an app bundle that is no longer where it
    /// was (moved, or being replaced by an update). Not stale: macOS goes by
    /// the app's identity, which is this app's (review P1-5).
    LauncherGone { exe: String },
    /// It started before the K2 → K5 move: the K2 daemon launched it.
    BeforeSwitch,
    /// The facts don't say (why).
    Unknown(&'static str),
}

impl HostOrigin {
    /// The running ptyd is charged to another (or a vanished) app: macOS
    /// won't give its agents this app's Accessibility or Screen Recording.
    pub fn is_stale(&self) -> bool {
        matches!(self, HostOrigin::OtherApp { .. } | HostOrigin::BeforeSwitch)
    }

    /// A short code for the wire and the log.
    pub fn code(&self) -> &'static str {
        match self {
            HostOrigin::NoHost => "no_host",
            HostOrigin::Same => "same_app",
            HostOrigin::OtherApp { .. } => "other_app",
            HostOrigin::LauncherGone { .. } => "launcher_gone",
            HostOrigin::BeforeSwitch => "before_switch",
            HostOrigin::Unknown(_) => "unknown",
        }
    }
}

/// The rule. The launch record wins when it names the running ptyd; else
/// the move's journal against the ptyd's start time.
pub fn classify(f: &HostFacts) -> HostOrigin {
    if f.ptyd_pid.is_none() {
        return HostOrigin::NoHost;
    }
    if let (Some(rec), Some(boot)) = (&f.launch, &f.ptyd_boot_id) {
        if &rec.boot_id == boot {
            if rec.app_id != f.this_app {
                return HostOrigin::OtherApp { app: rec.app_id.clone() };
            }
            if f.launcher_exe_exists == Some(false) {
                return HostOrigin::LauncherGone { exe: rec.exe.clone() };
            }
            return HostOrigin::Same;
        }
    }
    // No record for this ptyd: a daemon older than 0.47.6 launched it.
    match f.moved {
        None => HostOrigin::Unknown("no_launch_record"),
        Some(m) if m.fresh => HostOrigin::Unknown("no_launch_record"),
        Some(m) => match f.ptyd_started_ms {
            None => HostOrigin::Unknown("start_time_unreadable"),
            Some(t) if t < m.started_ms => HostOrigin::BeforeSwitch,
            // Started after the move: only this app's daemon runs on a moved
            // home, so it launched it.
            Some(_) => HostOrigin::Same,
        },
    }
}

/// `<home>/run/ptyd/launched-by.json`.
pub fn launch_record_path(home: &Path) -> PathBuf {
    k2_ptyd::paths::Paths::from_home(home, &k2_ptyd::NAMES).dir.join(LAUNCH_RECORD)
}

/// Read the launch record (`None`: none, or unreadable).
pub fn read_launch_record(home: &Path) -> Option<LaunchRecord> {
    serde_json::from_slice(&std::fs::read(launch_record_path(home)).ok()?).ok()
}

/// Record that this daemon launched the ptyd with `boot_id` (a temp file,
/// then a rename). Called right after this daemon's own launch connects.
pub fn write_launch_record(home: &Path, boot_id: &str) -> std::io::Result<()> {
    let rec = LaunchRecord {
        boot_id: boot_id.to_string(),
        app_id: crate::brand::ids::DAEMON.to_string(),
        exe: std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
        pid: std::process::id() as i32,
        at_ms: now_ms(),
    };
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let path = launch_record_path(home);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    {
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&tmp)?;
        f.write_all(&serde_json::to_vec(&rec).map_err(std::io::Error::other)?)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, &path)
}

/// Whether the launcher a record names is still there: the app bundle that
/// holds it (the outermost `.app`), else the program itself. `None` when the
/// record names no program (it couldn't tell): unknown, never "gone".
pub fn launcher_present(exe: &str) -> Option<bool> {
    if exe.trim().is_empty() {
        return None;
    }
    let p = Path::new(exe);
    let bundle = p.ancestors().filter(|a| a.extension().is_some_and(|e| e == "app")).last();
    Some(bundle.unwrap_or(p).exists())
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Whether `pid` is a live process.
pub fn pid_alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    pid > 0 && (unsafe { libc::kill(pid, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
}

/// When process `pid` started (unix ms), from the OS. `None` for a pid
/// that isn't running or can't be read.
pub fn process_started_ms(pid: i32) -> Option<u64> {
    if pid <= 0 {
        return None;
    }
    #[cfg(target_os = "macos")]
    {
        let info = crate::mac_proc::bsd_info(pid).filter(|i| !i.zombie)?;
        Some(info.start_sec * 1000 + info.start_usec / 1000)
    }
    #[cfg(target_os = "linux")]
    {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // Fields after the `comm` field's closing paren; starttime is field 22.
        let rest = stat.get(stat.rfind(')')? + 2..)?;
        let ticks: u64 = rest.split_whitespace().nth(19)?.parse().ok()?;
        // SAFETY: sysconf with a constant name.
        let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        if hz <= 0 {
            return None;
        }
        let btime: u64 = std::fs::read_to_string("/proc/stat").ok()?.lines().find_map(|l| l.strip_prefix("btime ")?.trim().parse().ok())?;
        Some(btime * 1000 + ticks * 1000 / hz as u64)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        None
    }
}

/// Read the facts for `home` (this daemon's), with the running ptyd's boot
/// id when this daemon is connected to it.
pub fn gather(home: &Path, ptyd_pid: Option<i32>, ptyd_boot_id: Option<String>) -> HostFacts {
    let ptyd_pid = ptyd_pid.filter(|p| pid_alive(*p));
    let launch = read_launch_record(home);
    let launcher_exe_exists = launch.as_ref().and_then(|r| launcher_present(&r.exe));
    let moved = match crate::home_move::read_record(home) {
        Ok(Some(rec)) => Some(MoveFact { started_ms: rec.started_ms, fresh: rec.fresh }),
        _ => None,
    };
    HostFacts {
        ptyd_started_ms: ptyd_pid.and_then(process_started_ms),
        ptyd_pid,
        ptyd_boot_id,
        launch,
        launcher_exe_exists,
        moved,
        this_app: crate::brand::ids::DAEMON.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "dev.k5.app.daemon";

    fn facts() -> HostFacts {
        HostFacts { ptyd_pid: Some(4242), ptyd_boot_id: Some("boot-a".into()), ptyd_started_ms: Some(5_000), this_app: ME.into(), ..HostFacts::default() }
    }

    fn rec(boot: &str, app: &str) -> LaunchRecord {
        LaunchRecord { boot_id: boot.into(), app_id: app.into(), exe: "/Applications/K5.app/Contents/Helpers/K5 Daemon.app/Contents/MacOS/k2-daemon".into(), pid: 1, at_ms: 1 }
    }

    #[test]
    fn no_ptyd_is_no_host() {
        let f = HostFacts { ptyd_pid: None, ..facts() };
        assert_eq!(classify(&f), HostOrigin::NoHost);
        assert!(!classify(&f).is_stale());
    }

    #[test]
    fn the_launch_record_settles_same_other_and_gone() {
        let same = HostFacts { launch: Some(rec("boot-a", ME)), launcher_exe_exists: Some(true), ..facts() };
        assert_eq!(classify(&same), HostOrigin::Same);
        assert!(!classify(&same).is_stale());

        let other = HostFacts { launch: Some(rec("boot-a", "dev.k2.app.daemon")), launcher_exe_exists: Some(true), ..facts() };
        assert_eq!(classify(&other), HostOrigin::OtherApp { app: "dev.k2.app.daemon".into() });
        assert!(classify(&other).is_stale());

        // A moved bundle (or one an update is replacing) is this app's still:
        // macOS goes by the identity, so nothing to fix.
        let gone = HostFacts { launch: Some(rec("boot-a", ME)), launcher_exe_exists: Some(false), ..facts() };
        assert!(matches!(classify(&gone), HostOrigin::LauncherGone { .. }));
        assert!(!classify(&gone).is_stale());
        // A record that couldn't name its program is this app's, never "gone".
        let unnamed = HostFacts { launch: Some(rec("boot-a", ME)), launcher_exe_exists: None, ..facts() };
        assert_eq!(classify(&unnamed), HostOrigin::Same);
    }

    /// The record wins over the move: a K5-launched ptyd that somehow
    /// reports an early start time is still this app's.
    #[test]
    fn the_launcher_is_its_app_bundle_and_an_empty_name_is_unknown() {
        assert_eq!(launcher_present(""), None);
        assert_eq!(launcher_present("  "), None);
        let base = std::env::temp_dir().join(format!("k2-launcher-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let bin = base.join("K5.app/Contents/Helpers/K5 Daemon.app/Contents/MacOS");
        std::fs::create_dir_all(&bin).unwrap();
        // The program renamed inside a bundle that is still there: present.
        assert_eq!(launcher_present(&bin.join("k5-daemon").to_string_lossy()), Some(true));
        std::fs::remove_dir_all(base.join("K5.app")).unwrap();
        assert_eq!(launcher_present(&bin.join("k2-daemon").to_string_lossy()), Some(false), "the bundle is gone");
        assert_eq!(launcher_present("/nowhere/k2-daemon"), Some(false), "no bundle: the program itself");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_matching_record_beats_the_move_rule() {
        let f = HostFacts { launch: Some(rec("boot-a", ME)), launcher_exe_exists: Some(true), ptyd_started_ms: Some(1), moved: Some(MoveFact { started_ms: 10_000, fresh: false }), ..facts() };
        assert_eq!(classify(&f), HostOrigin::Same);
    }

    /// The field case: K2 launched ptyd (no record: older than 0.47.6), then
    /// the switch moved the home; K5 adopted the ptyd.
    #[test]
    fn a_ptyd_older_than_the_move_is_the_k2_daemons() {
        let f = HostFacts { moved: Some(MoveFact { started_ms: 10_000, fresh: false }), ..facts() };
        assert_eq!(classify(&f), HostOrigin::BeforeSwitch);
        assert!(classify(&f).is_stale());
        // A record for an older ptyd (another boot id) doesn't count.
        let f = HostFacts { launch: Some(rec("boot-old", ME)), launcher_exe_exists: Some(true), ..f };
        assert_eq!(classify(&f), HostOrigin::BeforeSwitch);
    }

    #[test]
    fn a_ptyd_started_after_the_move_is_this_apps() {
        let f = HostFacts { ptyd_started_ms: Some(20_000), moved: Some(MoveFact { started_ms: 10_000, fresh: false }), ..facts() };
        assert_eq!(classify(&f), HostOrigin::Same);
    }

    #[test]
    fn without_facts_it_is_unknown_and_never_stale() {
        let none = facts();
        assert_eq!(classify(&none), HostOrigin::Unknown("no_launch_record"), "no record, no move: a brand that never switched");
        let fresh = HostFacts { moved: Some(MoveFact { started_ms: 10_000, fresh: true }), ptyd_started_ms: Some(1), ..facts() };
        assert_eq!(classify(&fresh), HostOrigin::Unknown("no_launch_record"), "a fresh install moved nothing");
        let unreadable = HostFacts { ptyd_started_ms: None, moved: Some(MoveFact { started_ms: 10_000, fresh: false }), ..facts() };
        assert_eq!(classify(&unreadable), HostOrigin::Unknown("start_time_unreadable"));
        let no_boot = HostFacts { ptyd_boot_id: None, launch: Some(rec("boot-a", "dev.k2.app.daemon")), ..facts() };
        assert_eq!(classify(&no_boot), HostOrigin::Unknown("no_launch_record"), "a record can't be matched without the boot id");
        for f in [none, fresh, unreadable, no_boot] {
            assert!(!classify(&f).is_stale(), "{f:?}");
        }
    }

    #[test]
    fn the_launch_record_round_trips_with_this_apps_id() {
        let home = std::env::temp_dir().join(format!("k2-host-origin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(launch_record_path(&home).parent().unwrap()).unwrap();
        assert_eq!(read_launch_record(&home), None);
        write_launch_record(&home, "boot-z").unwrap();
        let r = read_launch_record(&home).expect("written");
        assert_eq!(r.boot_id, "boot-z");
        assert_eq!(r.app_id, crate::brand::ids::DAEMON);
        assert_eq!(r.pid, std::process::id() as i32);
        let f = gather(&home, Some(std::process::id() as i32), Some("boot-z".into()));
        assert_eq!(classify(&f), HostOrigin::Same, "{f:?}");
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// The OS facts: this process is alive and started a moment ago; a pid
    /// that can't exist reads nothing.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn process_facts_are_read_from_the_os() {
        let me = std::process::id() as i32;
        assert!(pid_alive(me));
        let started = process_started_ms(me).expect("own start time");
        let now = now_ms();
        assert!(started <= now + 2_000, "started {started} after now {now}");
        assert!(now - started < 6 * 3600 * 1000, "a test process started hours ago? {started} vs {now}");
        assert_eq!(process_started_ms(i32::MAX), None);
        assert!(!pid_alive(i32::MAX));
        // A child started after us has a later (or equal) start time.
        let mut child = std::process::Command::new("sleep").arg("5").spawn().unwrap();
        let c = process_started_ms(child.id() as i32).expect("child start time");
        assert!(c + 1_000 >= started, "child {c} before parent {started}");
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

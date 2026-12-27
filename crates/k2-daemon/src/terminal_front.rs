//! What reads a session's terminal now: a program, or a shell at its prompt?
//!
//! Asked only of a session that a shell started (`bash -c "claude; exec
//! bash"`, or no command at all), by [`crate::typing_rights`]. A shell started
//! with `-c` has no job control: it and the program it runs share one process
//! group, so every process of the terminal's foreground group is looked at.

use std::time::{Duration, Instant};

use k2_core::terminal::DaemonPtySession;

use crate::typing_rights::names_a_shell;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Front {
    /// Something else than a shell.
    Program,
    /// Only a shell, and it takes what is typed.
    Prompt,
    /// Only a shell that works through its command text (`-c`): between two
    /// of its programs, or before the first.
    Between,
    /// Windows, a terminal or another login inside this one, or no answer.
    CantTell,
}

/// What runs in these isn't on this terminal.
const INNER: [&str; 11] = ["tmux", "screen", "byobu", "zellij", "wsl", "su", "sudo", "doas", "ssh", "mosh", "script"];

/// How long a shell is given to go on to its next program.
const BETWEEN: Duration = Duration::from_millis(1_000);

pub(crate) fn look(session: &DaemonPtySession) -> Front {
    session.child_pid().and_then(foreground).map_or(Front::CantTell, |all| judge(&all))
}

/// [`look`], waiting out [`Front::Between`]; one that stays there can't be told.
pub(crate) fn settled(session: &DaemonPtySession) -> Front {
    let until = Instant::now() + BETWEEN;
    loop {
        match look(session) {
            Front::Between if Instant::now() < until => std::thread::sleep(Duration::from_millis(20)),
            Front::Between => return Front::CantTell,
            front => return front,
        }
    }
}

fn judge(all: &[Vec<String>]) -> Front {
    // One without a name has ended and is only not cleared away yet.
    let kinds: Vec<Front> = all.iter().filter(|argv| !argv.is_empty()).map(|argv| kind(argv)).collect();
    [Front::Program, Front::CantTell, Front::Prompt, Front::Between].into_iter().find(|k| kinds.contains(k)).unwrap_or(Front::CantTell)
}

fn kind(argv: &[String]) -> Front {
    // A login shell calls itself `-bash`, a tmux client `tmux: client`.
    let name = argv[0].trim_start_matches('-').split(':').next().unwrap_or("");
    let inner = |word: &str| INNER.contains(&word.rsplit('/').next().unwrap_or(""));
    if inner(name) {
        return Front::CantTell;
    }
    if !names_a_shell(name) {
        return Front::Program;
    }
    let mut args = argv[1..].iter().map(String::as_str);
    while let Some(arg) = args.next() {
        match arg.strip_prefix(['-', '+']) {
            // `busybox sh`; any other word is a script it runs.
            None if inner(arg) => return Front::CantTell,
            None => return if names_a_shell(arg) { Front::Prompt } else { Front::Program },
            Some("-rcfile" | "-init-file") => drop(args.next()),
            Some(long) if long.starts_with('-') => {}
            Some(short) if short.contains('c') => return Front::Between,
            Some(short) if short.contains('s') => return Front::Prompt,
            Some(short) if short.ends_with(['o', 'O']) => drop(args.next()),
            Some(_) => {}
        }
    }
    Front::Prompt
}

/// The process group that has the session's terminal: another program there is
/// another group, but for one that a shell without job control starts.
pub(crate) fn group(session: &DaemonPtySession) -> Option<i32> {
    session.child_pid().and_then(front_group)
}

/// (process group, its terminal's foreground group), after the name in
/// brackets, which may hold anything.
#[cfg(target_os = "linux")]
fn groups(pid: &str) -> Option<(i32, i32)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let mut f = stat[stat.rfind(')')? + 1..].split_whitespace();
    Some((f.nth(2)?.parse().ok()?, f.nth(2)?.parse().ok()?))
}

#[cfg(target_os = "linux")]
fn front_group(child: i32) -> Option<i32> {
    groups(&child.to_string()).map(|g| g.1).filter(|g| *g > 0)
}

/// The command lines of the foreground group of the terminal `child` is on.
#[cfg(target_os = "linux")]
fn foreground(child: i32) -> Option<Vec<Vec<String>>> {
    let front = front_group(child)?;
    let mut out = vec![];
    for e in std::fs::read_dir("/proc").ok()?.flatten() {
        let name = e.file_name();
        let Some(pid) = name.to_str().filter(|n| n.bytes().all(|b| b.is_ascii_digit())) else { continue };
        if groups(pid).is_some_and(|g| g.0 == front) {
            let raw = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            out.push(raw.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect());
        }
    }
    Some(out)
}

/// From the kernel's `kinfo_proc`, which `libc` doesn't have. A session
/// without a command starts as `/usr/bin/login`, a process of root's:
/// `proc_pidinfo` says nothing about one, this does.
#[cfg(target_os = "macos")]
fn front_group(child: i32) -> Option<i32> {
    // Its size, and where `p_stat`, `p_pid` and `e_tpgid` are in it.
    const SIZE: usize = 648;
    const STATE: usize = 36;
    const PID: usize = 40;
    const GROUP: usize = 576;
    static SAID: std::sync::Once = std::sync::Once::new();
    let mut raw = [0u8; SIZE];
    let mut len = SIZE;
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, child];
    // SAFETY: `raw` is `len` writable bytes; the kernel writes at most that
    // and sets `len` to what it wrote.
    let rc = unsafe { libc::sysctl(mib.as_mut_ptr(), mib.len() as libc::c_uint, raw.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) };
    let error = std::io::Error::last_os_error();
    let int = |at: usize| i32::from_ne_bytes([raw[at], raw[at + 1], raw[at + 2], raw[at + 3]]);
    let known = rc == 0 && len == SIZE && int(PID) == child;
    if known && int(GROUP) > 0 {
        return Some(int(GROUP));
    }
    // SAFETY: signal 0 is never sent; it only asks whether the process is there.
    let there = unsafe { libc::kill(child, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
    if there && !(known && u32::from(raw[STATE]) == libc::SZOMB) {
        SAID.call_once(|| k2_core::log_debug!("[terminal] pid {child}: macOS doesn't say what has its terminal (sysctl {rc}, {len} bytes, {error}); said once"));
    }
    None
}

#[cfg(target_os = "macos")]
fn foreground(child: i32) -> Option<Vec<Vec<String>>> {
    let front = front_group(child)?;
    let mut pids = vec![0i32; 512];
    // SAFETY: the buffer is as long as said. The answer is a number of pids.
    let n = unsafe { libc::proc_listpgrppids(front, pids.as_mut_ptr().cast(), std::mem::size_of_val(pids.as_slice()) as libc::c_int) };
    pids.truncate(usize::try_from(n).ok()?);
    // Another user's process (`login`) can't be read: an empty one, which `judge` leaves out.
    Some(pids.into_iter().filter(|p| *p > 0).map(|p| k2_core::mac_proc::argv(p).unwrap_or_default()).collect())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn front_group(_child: i32) -> Option<i32> {
    None
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn foreground(_child: i32) -> Option<Vec<Vec<String>>> {
    None
}

#[cfg(test)]
#[path = "terminal_front_tests.rs"]
mod tests;

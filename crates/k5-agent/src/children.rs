//! Ending the pane's children on every exit path: each direct child, and
//! when it leads a process group of its own (a vendor CLI a driver started,
//! `process_group(0)`), that whole group. TERM first, then KILL for what is
//! left after a short wait. Driver-independent: it asks the OS for the
//! pane's children rather than trusting a driver to report them.

use std::time::{Duration, Instant};

/// The pane's direct children, from the OS.
pub fn direct_children() -> Vec<i32> {
    // SAFETY: getpid has no preconditions.
    let me = unsafe { libc::getpid() };
    list_children(me)
}

#[cfg(target_os = "linux")]
fn list_children(parent: i32) -> Vec<i32> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir("/proc") else { return out };
    for e in rd.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<i32>().ok()) else { continue };
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else { continue };
        // The fields after the last ')' are "state ppid ...".
        let Some(rest) = stat.rfind(')').map(|i| &stat[i + 1..]) else { continue };
        if rest.split_whitespace().nth(1).and_then(|p| p.parse::<i32>().ok()) == Some(parent) {
            out.push(pid);
        }
    }
    out
}

#[cfg(target_os = "macos")]
fn list_children(parent: i32) -> Vec<i32> {
    let mut buf = vec![0i32; 4096];
    // SAFETY: proc_listchildpids writes at most the buffer's size in bytes.
    let n = unsafe {
        libc::proc_listchildpids(parent, buf.as_mut_ptr() as *mut libc::c_void, (buf.len() * std::mem::size_of::<i32>()) as libc::c_int)
    };
    if n <= 0 {
        return Vec::new();
    }
    // Older systems answer in bytes, newer in pids: read the whole buffer
    // (it was zeroed) and keep the pids.
    buf.into_iter().filter(|&p| p > 0).collect()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn list_children(_parent: i32) -> Vec<i32> {
    Vec::new()
}

fn signal(pid: i32, own_group: i32, sig: i32) {
    // SAFETY: getpgid/kill/killpg on a pid this process started.
    unsafe {
        let pgid = libc::getpgid(pid);
        if pgid > 0 && pgid != own_group {
            libc::killpg(pgid, sig);
        } else {
            libc::kill(pid, sig);
        }
    }
}

fn alive(pid: i32) -> bool {
    // SAFETY: reaps the child if it has exited (WNOHANG never blocks), then
    // probes with signal 0.
    unsafe {
        let mut status = 0;
        if libc::waitpid(pid, &mut status, libc::WNOHANG) == pid {
            return false;
        }
        libc::kill(pid, 0) == 0
    }
}

/// End every child and its group: TERM, up to `grace`, then KILL.
pub fn end_all(grace: Duration) {
    // SAFETY: getpgrp has no preconditions.
    let own_group = unsafe { libc::getpgrp() };
    let kids = direct_children();
    if kids.is_empty() {
        return;
    }
    for &k in &kids {
        signal(k, own_group, libc::SIGTERM);
    }
    let until = Instant::now() + grace;
    while Instant::now() < until && kids.iter().any(|&k| alive(k)) {
        std::thread::sleep(Duration::from_millis(20));
    }
    for &k in &kids {
        signal(k, own_group, libc::SIGKILL);
        let _ = alive(k);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;

    /// A child in its own group with a grandchild: both end. (Runs in its
    /// own process under nextest, so the only children are this test's.)
    #[test]
    // end_all reaps the child (waitpid in `alive`), which this lint can't see.
    #[allow(clippy::zombie_processes)]
    fn a_child_and_its_whole_group_are_ended() {
        let mut child = std::process::Command::new("sh")
            .args(["-c", "sleep 600 & echo $! ; wait"])
            .stdout(std::process::Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let pid = child.id() as i32;
        let mut out = child.stdout.take().unwrap();
        let mut line = String::new();
        use std::io::Read;
        let mut b = [0u8; 1];
        while !line.ends_with('\n') {
            out.read_exact(&mut b).unwrap();
            line.push(b[0] as char);
        }
        let grandchild: i32 = line.trim().parse().unwrap();
        assert!(direct_children().contains(&pid), "the OS lists the child");
        end_all(Duration::from_secs(2));
        let t = Instant::now();
        // A zombie waiting for its new parent to reap it counts as ended.
        let running = |pid: i32| {
            if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                return !stat.rfind(')').is_some_and(|i| stat[i + 1..].trim_start().starts_with('Z'));
            }
            // SAFETY: a probe only.
            unsafe { libc::kill(pid, 0) == 0 }
        };
        while running(grandchild) {
            assert!(t.elapsed() < Duration::from_secs(5), "the grandchild outlived end_all");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!direct_children().contains(&pid));
    }
}

//! Who may run the two root-only entries, `badge-unload` and
//! `agents-record-off`: made-up process chains over the temp root. Each row
//! runs both entries; one that isn't accepted leaves the checks and the
//! owner's record as they are, and the audit line names the caller.

use super::*;
use k2_root_proto::agent_badge::{ROOT_RECORD_OFF_ARG, ROOT_UNLOAD_ARG};

const INIT: i32 = 1;
const SSHD: i32 = 900;
const PERSON_SHELL: i32 = 7000;
const PERSON_SUDO: i32 = 7001;
const ROOT_SHELL: i32 = 9000;
const ROOT_SUDO: i32 = 9001;
const PERSON: u32 = 1000;
const LOGIN_CG: &str = "/user.slice/user-1000.slice/session-3.scope";
const AGENT_CG: &str = "/k2agents.slice/k2agents-open.slice/k2-agent-ws1:0123456789abcdef.scope";

/// The user root's rows belong to (the test runner's, which the box's
/// `root_uid` names).
fn root_uid() -> u32 {
    // SAFETY: getuid has no preconditions.
    unsafe { libc::getuid() }
}

fn cgroup(t: &T, pid: &str, cg: &str) {
    std::fs::create_dir_all(t.p(&format!("/proc/{pid}"))).unwrap();
    std::fs::write(t.p(&format!("/proc/{pid}/cgroup")), format!("0::{cg}\n")).unwrap();
}

fn proc(t: &T, pid: i32, exe: &str, ppid: i32, ruid: u32) {
    t.procs.0.borrow_mut().procs.insert(pid, P { exe: exe.into(), exe_owner: 0, ppid, ruid, sid: pid });
}

/// The loaded box and a login over SSH in a cgroup of its own, with the
/// processes most rows need: sshd, the person's shell and its sudo, a root
/// shell, and that shell's sudo, which is the helper's parent.
fn login_box() -> T {
    let t = loaded_box();
    let root = root_uid();
    proc(&t, INIT, "/usr/lib/systemd/systemd", 0, root);
    proc(&t, SSHD, "/usr/sbin/sshd", INIT, root);
    // Another user than the runner.
    proc(&t, PERSON_SHELL, "/usr/bin/bash", SSHD, root.wrapping_add(PERSON));
    proc(&t, PERSON_SUDO, "/usr/bin/sudo", PERSON_SHELL, root.wrapping_add(PERSON));
    proc(&t, ROOT_SHELL, "/usr/bin/bash", SSHD, root);
    proc(&t, ROOT_SUDO, "/usr/bin/sudo", ROOT_SHELL, root);
    t.procs.0.borrow_mut().parent = ROOT_SUDO;
    cgroup(&t, &SSHD.to_string(), "/system.slice/ssh.service");
    for pid in ["self".to_string(), PERSON_SHELL.to_string(), PERSON_SUDO.to_string(), ROOT_SHELL.to_string(), ROOT_SUDO.to_string()] {
        cgroup(&t, &pid, LOGIN_CG);
    }
    t
}

fn sudo_uid(t: &T, pid: Option<i32>, uid: u32) {
    t.procs.0.borrow_mut().sudo_uids.insert(pid, uid.to_string());
}

/// The daemon's user, never the runner.
fn daemon_user() -> u32 {
    root_uid().wrapping_add(PERSON)
}

type Change = Box<dyn Fn(&T)>;

fn set(t: &T, pid: i32, change: impl Fn(&mut P)) {
    change(t.procs.0.borrow_mut().procs.get_mut(&pid).unwrap());
}

fn last_audit(t: &T) -> serde_json::Value {
    serde_json::from_str(t.audit.0.borrow().last().expect("an audit line")).unwrap()
}

/// Every way a person, or our own move back, runs them, with a daemon that
/// runs, one that is stopped and none configured.
#[test]
fn the_root_entries_run_from_a_root_shell_with_or_without_a_daemon() {
    let rows: Vec<(&str, Change)> = vec![
        ("a root shell, with sudo", Box::new(|t| sudo_uid(t, None, root_uid()))),
        ("a root shell, no sudo", Box::new(|t| t.procs.0.borrow_mut().parent = ROOT_SHELL)),
        (
            "a root shell a person opened with sudo",
            Box::new(|t| {
                set(t, ROOT_SHELL, |p| p.ppid = PERSON_SUDO);
                t.procs.0.borrow_mut().parent = ROOT_SHELL;
                sudo_uid(t, None, root_uid().wrapping_add(PERSON));
                sudo_uid(t, Some(ROOT_SHELL), root_uid().wrapping_add(PERSON));
            }),
        ),
        (
            "sudo again in a root shell a person opened with sudo",
            Box::new(|t| {
                set(t, ROOT_SHELL, |p| p.ppid = PERSON_SUDO);
                sudo_uid(t, None, root_uid());
                sudo_uid(t, Some(ROOT_SHELL), root_uid().wrapping_add(PERSON));
            }),
        ),
        (
            "the k5 command a person runs with sudo (it empties the environment)",
            Box::new(|t| {
                proc(t, 7002, "/usr/local/bin/k5", PERSON_SUDO, root_uid());
                cgroup(t, "7002", LOGIN_CG);
                t.procs.0.borrow_mut().parent = 7002;
                sudo_uid(t, Some(7002), root_uid().wrapping_add(PERSON));
            }),
        ),
    ];
    let mut rows = rows;
    rows.push((
        "a root shell in a terminal the server opened",
        Box::new(|t| {
            proc(t, 7003, "/usr/bin/bash", DAEMON_PID, K2_UID);
            proc(t, 7004, "/usr/bin/sudo", 7003, K2_UID);
            set(t, ROOT_SHELL, |p| p.ppid = 7004);
            for pid in ["self", "7003", "7004", "9000", "9001"] {
                cgroup(t, pid, &format!("{UNIT}/agents/a-ws1"));
            }
            sudo_uid(t, None, root_uid());
            sudo_uid(t, Some(ROOT_SHELL), K2_UID);
        }),
    ));
    rows.push((
        "a command a person approved, started by the helper",
        Box::new(|t| {
            proc(t, 7005, "/usr/bin/sudo", DAEMON_PID, K2_UID);
            proc(t, 7006, "/usr/local/libexec/k2-root-helper", 7005, root_uid());
            cgroup(t, "7005", &format!("{UNIT}/daemon"));
            cgroup(t, "7006", &format!("{UNIT}/daemon"));
            cgroup(t, "self", "/system.slice/k2-root-run-rr_00000000000000aa.scope");
            t.procs.0.borrow_mut().parent = 7006;
            sudo_uid(t, Some(7006), K2_UID);
        }),
    ));
    let daemons: Vec<(&str, Change)> = vec![
        ("running", Box::new(|_| {})),
        ("stopped", Box::new(|t| t.exec.0.borrow_mut().main_pids.clear())),
        ("none configured", Box::new(|t| std::fs::remove_file(t.p("/etc/k2-root-helper/daemon.toml")).unwrap())),
    ];
    for (chain, make) in &rows {
        for (daemon, with) in &daemons {
            for verb in [ROOT_UNLOAD_ARG, ROOT_RECORD_OFF_ARG] {
                let t = login_box();
                make(&t);
                with(&t);
                let o = t.call(&[verb]);
                assert_eq!(o.code, 0, "{verb}, {chain}, daemon {daemon}: {}", o.stderr);
                let s = read_state(&t.ctx);
                if verb == ROOT_UNLOAD_ARG {
                    assert!(s.loaded.is_none() && s.owner_off, "{chain}, daemon {daemon}");
                } else {
                    assert!(s.owner_record_off, "{chain}, daemon {daemon}");
                }
                let a = last_audit(&t);
                assert_eq!((a["verb"].as_str(), a["code"].as_i64(), a["callerUid"].as_u64()), (Some(verb), Some(0), Some(root_uid().into())), "{a}");
                assert!(a.get("refused").is_none(), "{a}");
            }
        }
    }
}

/// The chains that aren't a root shell outside the agents' slice.
#[test]
fn the_root_entries_answer_only_a_root_shell_outside_the_agents_slice() {
    let daemon_uid = daemon_user();
    let rows: Vec<(&str, &str, Change)> = vec![
        ("a person's sudo without a root shell", "not_a_root_shell", Box::new(|t| t.procs.0.borrow_mut().parent = PERSON_SUDO)),
        ("a person's own shell is the helper's parent", "not_a_root_shell", Box::new(|t| t.procs.0.borrow_mut().parent = PERSON_SHELL)),
        (
            "the same, and the shell has a SUDO_UID of its own",
            "not_a_root_shell",
            Box::new(move |t| {
                t.procs.0.borrow_mut().parent = PERSON_SHELL;
                sudo_uid(t, None, daemon_uid);
                sudo_uid(t, Some(PERSON_SHELL), daemon_uid);
            }),
        ),
        ("the first process is the helper's parent", "not_a_root_shell", Box::new(|t| t.procs.0.borrow_mut().parent = INIT)),
        ("no parent to be seen", "not_a_root_shell", Box::new(|t| t.procs.0.borrow_mut().parent = 0)),
        ("the first process is above sudo", "not_a_root_shell", Box::new(|t| set(t, ROOT_SUDO, |p| p.ppid = INIT))),
        ("another user's sudo under a root process", "not_a_root_shell", Box::new(move |t| set(t, ROOT_SUDO, |p| p.ruid = daemon_uid))),
        (
            "another user's sudo between two of root's",
            "not_a_root_shell",
            Box::new(move |t| {
                proc(t, 9002, "/usr/bin/sudo", ROOT_SHELL, daemon_uid);
                cgroup(t, "9002", LOGIN_CG);
                set(t, ROOT_SUDO, |p| p.ppid = 9002);
            }),
        ),
        (
            "sudo became the helper, started by another user",
            "not_a_root_shell",
            Box::new(move |t| {
                t.procs.0.borrow_mut().parent = ROOT_SHELL;
                sudo_uid(t, None, daemon_uid);
            }),
        ),
        (
            "the same, under a root shell a third user opened",
            "not_a_root_shell",
            Box::new(move |t| {
                t.procs.0.borrow_mut().parent = ROOT_SHELL;
                sudo_uid(t, None, daemon_uid);
                sudo_uid(t, Some(ROOT_SHELL), daemon_uid.wrapping_add(1));
            }),
        ),
        ("the helper runs in the agents' slice", "agents", Box::new(|t| cgroup(t, "self", AGENT_CG))),
        ("its sudo runs in the agents' slice", "agents", Box::new(|t| cgroup(t, "9001", AGENT_CG))),
        ("the root shell runs in the agents' slice", "agents", Box::new(|t| cgroup(t, "9000", AGENT_CG))),
        ("a process further up runs in the agents' slice", "agents", Box::new(|t| cgroup(t, "900", AGENT_CG))),
        (
            "the agents' slice, no daemon configured",
            "agents",
            Box::new(|t| {
                cgroup(t, "900", AGENT_CG);
                std::fs::remove_file(t.p("/etc/k2-root-helper/daemon.toml")).unwrap();
            }),
        ),
        (
            "the server's own sudo, in the daemon's unit",
            "not_a_root_shell",
            Box::new(|t| {
                set(t, SUDO_PID, |p| (p.ppid, p.ruid) = (DAEMON_PID, daemon_user()));
                t.procs.0.borrow_mut().parent = SUDO_PID;
                set(t, DAEMON_PID, |p| p.ruid = daemon_user());
            }),
        ),
        ("a cgroup that can't be read", "cgroup_unreadable", Box::new(|t| std::fs::remove_file(t.p("/proc/900/cgroup")).unwrap())),
        ("the caller ended", "caller_gone", Box::new(|t| assert!(t.procs.0.borrow_mut().dead.insert(ROOT_SHELL)))),
        ("its sudo ended", "caller_gone", Box::new(|t| assert!(t.procs.0.borrow_mut().dead.insert(ROOT_SUDO)))),
    ];
    let mut wrong = Vec::new();
    for (chain, key, make) in &rows {
        for verb in [ROOT_UNLOAD_ARG, ROOT_RECORD_OFF_ARG] {
            let t = login_box();
            make(&t);
            let o = t.call(&[verb]);
            let s = read_state(&t.ctx);
            let a = last_audit(&t);
            let kept = s.loaded.is_some() && !s.owner_off && !s.owner_record_off && badge(&t).pinned;
            let said = o.stdout.is_empty() && o.stderr.starts_with(verb);
            let written = (a["verb"].as_str(), a["code"].as_i64(), a["refused"].as_str()) == (Some(verb), Some(exit::STATE.into()), Some(*key)) && a["callerPid"].is_i64();
            if o.code != exit::STATE || !kept || !said || !written {
                wrong.push(format!("{verb}, {chain}: exit {}, kept {kept}, {} | {a}", o.code, o.stderr));
            }
        }
    }
    assert!(wrong.is_empty(), "{} of {} rows:\n{}", wrong.len(), rows.len() * 2, wrong.join("\n"));
}

/// The helper has to run as root itself.
#[test]
fn the_root_entries_need_root() {
    for verb in [ROOT_UNLOAD_ARG, ROOT_RECORD_OFF_ARG] {
        let mut t = login_box();
        t.ctx.euid = 1000;
        assert_eq!(t.call(&[verb]).code, exit::STATE);
        assert!(read_state(&t.ctx).loaded.is_some());
    }
}

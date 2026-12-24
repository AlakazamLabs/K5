use super::*;
use serde_json::json;
use std::io::Write;

fn user() -> ShellUser {
    ShellUser { user: "someone".into(), home: "/home/someone".into(), shell: "/bin/sh".into() }
}

#[test]
fn the_label_and_pin_are_copied_where_the_old_path_reads_them() {
    let meta = json!({
        "key": "ws-1",
        "workspace_uuid": "ws-1",
        "cwd": "/tmp",
        "program": "/bin/sh",
        "label": "old",
        "label_source": "Pty",
        "pin": null,
        "kessel_term": {"label": "new name", "label_source": "locked", "pin": {"cols": 100, "rows": 30, "set_by": "phone"}},
    });
    let out = with_classic_keys(&meta);
    assert_eq!(out["label"], "new name");
    assert_eq!(out["label_source"], "Locked");
    assert_eq!(out["pin"], json!({"cols": 100, "rows": 30, "set_by": "phone"}));
    // Everything else as it was, kessel-term's own object included.
    for k in ["key", "workspace_uuid", "cwd", "program", "kessel_term"] {
        assert_eq!(out[k], meta[k], "{k}");
    }
    assert_eq!(out.as_object().unwrap().len(), meta.as_object().unwrap().len());
}

#[test]
fn each_label_source_has_the_old_paths_word_and_a_cleared_pin_clears_it() {
    for (word, classic) in [("pty", "Pty"), ("seed", "Seed"), ("locked", "Locked"), ("something else", "Pty")] {
        let meta = json!({"label_source": "Locked", "pin": {"cols": 1, "rows": 1, "set_by": null}, "kessel_term": {"label": "x", "label_source": word, "pin": null}});
        let out = with_classic_keys(&meta);
        assert_eq!(out["label_source"], classic, "{word}");
        assert_eq!(out["pin"], Value::Null, "{word}");
    }
}

#[test]
fn a_meta_without_kessel_terms_object_is_left_alone() {
    for meta in [json!({"label": "a", "label_source": "Seed", "pin": null}), json!(null), json!("text"), json!({"kessel_term": "not an object"})] {
        assert_eq!(with_classic_keys(&meta), meta);
    }
}

#[test]
fn no_program_is_the_login_shell_and_a_folder_that_isnt_one_is_ignored() {
    let u = user();
    let env = HashMap::from([("K5_TEST_ONLY".to_string(), "1".to_string())]);
    let c = host_child(&u, Vec::new(), &env, false, Some(Path::new("/this/folder/is/not/there")));
    assert_eq!(c.argv, penv::default_shell_argv(&u));
    assert_eq!(c.cwd, None);
    assert!(c.env.iter().any(|(k, v)| k == "K5_TEST_ONLY" && v == "1"));
    assert!(c.env.iter().any(|(k, v)| k == "HOME" && v == "/home/someone"), "the user's own HOME: {:?}", c.env);
    assert_eq!(c.env, penv::start_env(std::env::vars_os(), &u, &env, false), "the old path's environment");

    let dir = std::env::temp_dir();
    let c = host_child(&u, vec!["/bin/echo".into(), "hi".into()], &env, false, Some(&dir));
    assert_eq!(c.argv, vec!["/bin/echo".to_string(), "hi".to_string()]);
    assert_eq!(c.cwd.as_deref(), Some(dir.to_string_lossy().as_ref()));
}

#[test]
fn an_isolated_starts_environment_is_exactly_its_own() {
    let env = HashMap::from([("A".to_string(), "1".to_string()), ("B".to_string(), "2".to_string())]);
    let c = host_child(&user(), vec!["/bin/true".into()], &env, true, None);
    assert_eq!(c.env, vec![("A".to_string(), "1".to_string()), ("B".to_string(), "2".to_string())]);
}

#[test]
fn the_spawn_request_carries_the_child_size_meta_and_hold() {
    let child = HostChild { argv: vec!["/bin/sh".into()], env: vec![("A".into(), "1".into())], cwd: Some("/tmp".into()) };
    let meta = json!({"key": "k"});
    match spawn_request("sid-1", child.clone(), 120, 40, meta.clone(), true) {
        Request::Spawn { sid, argv, env, cwd, cols, rows, meta: m, hold_pty, .. } => {
            assert_eq!(sid, "sid-1");
            assert_eq!(argv, child.argv);
            assert_eq!(env, child.env);
            assert_eq!(cwd, child.cwd);
            assert_eq!((cols, rows), (120, 40));
            assert_eq!(m, meta);
            assert!(hold_pty);
        }
        other => panic!("{other:?}"),
    }
}

/// What a cursor says, in order, as bytes up to `upto` are read in chunks
/// of at most `chunk`: (offset, len) for data, and the markers.
fn drive(c: &mut Cursor, upto: u64, chunk: usize) -> Vec<String> {
    let mut out = Vec::new();
    loop {
        if let Some(ev) = c.marker() {
            out.push(format!("{ev:?}"));
            continue;
        }
        if c.pos >= upto {
            return out;
        }
        let n = c.cap().min(chunk).min((upto - c.pos) as usize);
        let at = c.advance(n);
        out.push(format!("data {at}+{n}"));
    }
}

#[test]
fn the_one_live_comes_where_the_first_attachs_backlog_ends() {
    let mut c = Cursor::new(0, 0, 10);
    assert_eq!(drive(&mut c, 14, 6), vec!["data 0+6", "data 6+4", "Live { next: 10 }", "data 10+4"]);
    // Asked from an offset the host no longer has: the gap first.
    let mut c = Cursor::new(3, 8, 8);
    assert_eq!(drive(&mut c, 8, 6), vec!["Gap { wanted: 3, first: 8 }", "Live { next: 8 }"]);
}

/// Attached again before `Live` (an overrun or the host's in-place
/// upgrade) at or past the first attach's end: the new stream's backlog is
/// replayed before `Live`, never after it (a replayed query must not be
/// answered as live).
#[test]
fn an_attach_again_before_live_keeps_its_backlog_before_the_live() {
    let mut c = Cursor::new(0, 0, 10);
    assert_eq!(drive(&mut c, 4, 4), vec!["data 0+4"]);
    c.reattached(12, 30);
    assert_eq!(drive(&mut c, 34, 64), vec!["Gap { wanted: 4, first: 12 }", "data 12+18", "Live { next: 30 }", "data 30+4"]);
    // After `Live` an attach again moves nothing but the gap.
    c.reattached(40, 50);
    assert_eq!(drive(&mut c, 41, 64), vec!["Gap { wanted: 34, first: 40 }", "data 40+1"]);
}

/// The other end of a socket pair reads end-of-stream: `sock` was shut down.
fn shut(peer: &UnixStream) -> bool {
    peer.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
    let mut b = [0u8; 1];
    matches!((&*peer).read(&mut b), Ok(0))
}

#[test]
fn a_stream_attached_after_a_release_is_shut_and_never_takes_input() {
    let slot = InputSlot::default();
    let (a, a_peer) = UnixStream::pair().unwrap();
    assert!(slot.install(&a).unwrap());
    assert!(slot.current().is_some());
    assert!(slot.release(), "the first release");
    assert!(!slot.release(), "only once");
    assert!(slot.current().is_none());
    assert!(shut(&a_peer), "the stream in use is shut down");
    // Attached again while the release ran: refused and shut down.
    let (b, b_peer) = UnixStream::pair().unwrap();
    assert!(!slot.install(&b).unwrap());
    assert!(slot.current().is_none(), "no input after a release");
    assert!(shut(&b_peer), "the late stream is shut down");
}

/// A stream whose other end already closed (an exited session's backlog,
/// sent and closed at once): it is still taken for reading, with no input
/// on macOS, where the socket option is refused on it.
#[test]
fn a_stream_closed_at_the_other_end_is_still_taken() {
    let slot = InputSlot::default();
    let (a, peer) = UnixStream::pair().unwrap();
    (&peer).write_all(b"backlog").unwrap();
    drop(peer);
    assert!(slot.install(&a).expect("taken, not an error"), "not released");
    let mut got = Vec::new();
    (&a).read_to_end(&mut got).unwrap();
    assert_eq!(got, b"backlog");
}

/// A child without its agent's own identity joins the agents' shared leaf;
/// one with it never does (that would take it out of its own cgroup). Bite:
/// join every child.
#[test]
fn only_a_child_without_its_own_identity_joins_the_shared_leaf() {
    let iso = |identity| SessionIsolation {
        ws: "ws-1".into(),
        identity,
        root_placed: false,
        fence: false,
        workspace: None,
        start: None,
        scope: None,
        secrets_dir: None,
        profile_reads: Vec::new(),
        given: Default::default(),
        record: false,
    };
    assert!(joins_shared_leaf(None));
    assert!(joins_shared_leaf(Some(&iso(false))));
    assert!(!joins_shared_leaf(Some(&iso(true))));
}

/// The wiring, by source: k2-ptyd's own reading of the child's start time
/// reaches the placement on both engines (a pid reused meanwhile is then
/// refused; read late it would be the new process's). Bite: pass `None`.
#[test]
fn the_hosts_start_time_reaches_the_placement() {
    let host = include_str!("kessel_host.rs");
    assert_eq!(host.matches("Ok(Reply::Spawned { pid, start, .. }) => (pid, start),").count(), 1);
    assert_eq!(host.matches("place_started(self.isolation.as_deref(), pid, ptyd_start)").count(), 1);
    assert_eq!(host.matches("crate::agent_cgroup::place_spawned(iso, p, ptyd_start)").count(), 1);
    let classic = include_str!("../daemon_pty.rs");
    assert_eq!(classic.matches("kessel_host::place_started(cfg.isolation.as_ref(), pid, ptyd_start)").count(), 1);
}

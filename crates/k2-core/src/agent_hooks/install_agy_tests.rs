//! Antigravity's (`agy`) `hooks.json`: this build's named entry in and
//! out, everybody else's left as it is, only from 1.5.30 on.

use super::*;

struct TempHome(PathBuf);
impl TempHome {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let p = std::env::temp_dir().join(format!("k2-agy-hooks-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&p).expect("temp home");
        Self(p)
    }
}
impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn req(home: &Path, agy: Option<&str>, remove: bool) -> InstallRequest<'static> {
    InstallRequest {
        home: Box::leak(home.to_path_buf().into_boxed_path()),
        daemon_version: "0.47.7",
        claude_version: None,
        agy_version: agy.map(str::to_string),
        remove,
    }
}

fn agy_report(r: &InstallReport) -> &CliReport {
    r.clis.iter().find(|c| c.cli == "agy").expect("an agy report")
}

#[cfg(not(windows))]
fn read(home: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(agy::hooks_path(home)).expect("hooks.json")).expect("valid json")
}

fn write(home: &Path, v: &Value) {
    let p = agy::hooks_path(home);
    std::fs::create_dir_all(p.parent().expect("dir")).expect("mkdir");
    std::fs::write(&p, serde_json::to_string_pretty(v).expect("json")).expect("write");
}

fn name(home: &Path) -> String {
    agy::entry_name(&Owner::this_build(home))
}

/// Somebody's own hooks, the shapes agy documents.
fn theirs() -> Value {
    json!({
        "my-linter": { "PostToolUse": [ { "matcher": "run_command", "hooks": [ { "type": "command", "command": "./lint.sh", "timeout": 10 } ] } ] },
        "safety-gate": { "enabled": false, "PreToolUse": [ { "matcher": "run_command", "hooks": [ { "command": "./safety.sh" } ] } ] },
        "init": { "SessionStart": [ { "type": "command", "command": "./init.sh" } ] }
    })
}

/// A fresh home with agy 1.6.1: one named entry, the four events, each
/// running `notify.sh` with source `agy` and printing `{}`, in 5 s.
#[cfg(not(windows))]
#[test]
fn installs_one_named_entry_with_the_four_events() {
    let home = TempHome::new("fresh");
    let h = &home.0;
    let r = run(&req(h, Some("1.6.1"), false));
    let rep = agy_report(&r);
    assert_eq!(rep.state, ConfigState::Written);
    assert_eq!(rep.events, vec!["PostToolUse", "PreInvocation", "PreToolUse", "Stop"]);
    assert_eq!(r.agy_version.as_deref(), Some("1.6.1"));
    let v = read(h);
    let spec = &v[name(h).as_str()];
    assert_eq!(spec.as_object().map(|m| m.len()), Some(4), "{spec}");
    for event in ["PreInvocation", "Stop"] {
        let handler = &spec[event][0];
        assert_eq!(handler["type"], "command");
        assert_eq!(handler["timeout"], 5);
        let cmd = handler["command"].as_str().expect("command");
        assert!(is_k2_command(h, cmd), "{cmd}");
        assert!(cmd.contains("K2_HOOK_SOURCE=agy") && cmd.ends_with("; printf '{}'"), "{cmd}");
    }
    for event in ["PreToolUse", "PostToolUse"] {
        assert_eq!(spec[event][0]["matcher"], "*", "{event}");
        assert!(is_k2_command(h, spec[event][0]["hooks"][0]["command"].as_str().expect("command")), "{event}");
    }
    let again = run(&req(h, Some("1.6.1"), false));
    assert_eq!(agy_report(&again).state, ConfigState::Unchanged, "a second pass writes nothing");
}

/// Other hooks stay as they are, and so does somebody else's handler in a
/// mixed entry; an uninstall takes out this build's entry only.
#[cfg(not(windows))]
#[test]
fn keeps_every_other_hook_and_uninstalls_only_its_own() {
    let home = TempHome::new("keep");
    let h = &home.0;
    write(h, &theirs());
    run(&req(h, Some("1.6.1"), false));
    let v = read(h);
    for key in ["my-linter", "safety-gate", "init"] {
        assert_eq!(v[key], theirs()[key], "{key}");
    }
    assert!(v.get(name(h)).is_some());
    let r = run(&req(h, None, true));
    assert_eq!(agy_report(&r).state, ConfigState::Written);
    assert!(agy_report(&r).events.is_empty());
    assert_eq!(read(h), theirs(), "after the uninstall the file is theirs alone, as it was");
}

/// A file agy can't have written (or that isn't JSON) is left byte-identical;
/// so is one where somebody else's hook has this build's name.
#[cfg(not(windows))]
#[test]
fn an_unreadable_file_or_a_taken_name_is_left_byte_identical() {
    let home = TempHome::new("unreadable");
    let h = &home.0;
    let p = agy::hooks_path(h);
    std::fs::create_dir_all(p.parent().expect("dir")).expect("mkdir");
    for broken in [&b"{ \"x\": { oops "[..], b"[1, 2]", b"\"text\""] {
        std::fs::write(&p, broken).expect("write");
        let r = run(&req(h, Some("1.6.1"), false));
        assert_eq!(agy_report(&r).state, ConfigState::ConfigUnreadable, "{}", String::from_utf8_lossy(broken));
        assert_eq!(std::fs::read(&p).expect("read"), broken);
    }
    let taken = json!({ name(h): { "Stop": [ { "type": "command", "command": "./mine.sh" } ] } });
    let text = serde_json::to_string_pretty(&taken).expect("json");
    std::fs::write(&p, &text).expect("write");
    let r = run(&req(h, Some("1.6.1"), false));
    assert_eq!(agy_report(&r).state, ConfigState::ConfigUnreadable);
    assert_eq!(std::fs::read_to_string(&p).expect("read"), text);
}

/// Below 1.5.30 nothing goes in (agy would read the `{}` as a refusal), and
/// an entry an earlier pass made comes out; with no version known nothing
/// is touched.
#[cfg(not(windows))]
#[test]
fn installs_from_1_5_30_on_and_takes_out_below_it() {
    let home = TempHome::new("floor");
    let h = &home.0;
    for old in ["1.5.29", "1.4.3"] {
        let r = run(&req(h, Some(old), false));
        assert_eq!(agy_report(&r).state, ConfigState::Absent, "{old}");
        assert!(!agy::hooks_path(h).exists(), "{old}: no file made");
    }
    run(&req(h, Some("1.5.30"), false));
    assert!(read(h).get(name(h)).is_some(), "1.5.30 is the floor");
    let before = std::fs::read(agy::hooks_path(h)).expect("read");
    let r = run(&req(h, None, false));
    assert_eq!(agy_report(&r).state, ConfigState::Absent);
    assert_eq!(std::fs::read(agy::hooks_path(h)).expect("read"), before, "an unknown version leaves the file");
    let r = run(&req(h, Some("1.5.29"), false));
    assert_eq!(agy_report(&r).state, ConfigState::Written);
    assert!(read(h).get(name(h)).is_none(), "a downgraded agy loses the entry");
}

/// This build's handler found under somebody else's name (copied there) is
/// taken out of it, once, after a backup of the file.
#[cfg(not(windows))]
#[test]
fn its_own_handler_elsewhere_is_taken_out_after_a_backup() {
    let home = TempHome::new("dupes");
    let h = &home.0;
    run(&req(h, Some("1.6.1"), false));
    let mut v = read(h);
    let mine = v[name(h).as_str()]["Stop"][0].clone();
    v["copied"] = json!({ "Stop": [ mine, { "type": "command", "command": "./theirs.sh" } ] });
    write(h, &v);
    let r = run(&req(h, Some("1.6.1"), false));
    let rep = agy_report(&r);
    assert_eq!(rep.duplicates_removed, 1);
    let backup = rep.backup.as_deref().expect("a backup");
    assert!(std::fs::read_to_string(backup).expect("backup").contains("./theirs.sh"));
    let v = read(h);
    assert_eq!(v["copied"], json!({ "Stop": [ { "type": "command", "command": "./theirs.sh" } ] }));
}

/// `k5 hooks status` reads the same file the installer writes.
#[cfg(not(windows))]
#[test]
fn status_reads_the_file_the_installer_writes() {
    let home = TempHome::new("status");
    let h = &home.0;
    assert_eq!(check_hook_injections(h)["agy"]["exists"], false);
    run(&req(h, Some("1.6.1"), false));
    let s = check_hook_injections(h);
    assert_eq!(s["agy"]["path"], agy::hooks_path(h).to_string_lossy().as_ref());
    assert_eq!(s["agy"]["injected"], true);
    assert_eq!(s["agy"]["events"], json!(["PostToolUse", "PreInvocation", "PreToolUse", "Stop"]));
}

/// The command agy runs prints `{}` and exits 0, whether `notify.sh` is
/// there or not: agy goes on as if no hook were there.
#[cfg(unix)]
#[test]
fn the_command_prints_an_empty_object_and_never_fails() {
    let home = TempHome::new("cmd");
    let h = &home.0;
    let script = h.join(".k5").join("hooks").join("notify.sh");
    let run_cmd = |cmd: &str| {
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(cmd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .and_then(|mut c| {
                use std::io::Write;
                // With no notify.sh nothing reads it, and the shell may be done first. The pipe
                // is closed at the end of this line: a notify.sh that reads waits for that.
                let wrote = c.stdin.take().expect("stdin").write_all(br#"{"hookEventName":"Stop"}"#);
                match wrote {
                    Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => return Err(e),
                    _ => c.wait_with_output(),
                }
            })
            .expect("sh runs");
        (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned())
    };
    assert_eq!(run_cmd(&agy::command(&script)), (true, "{}".to_string()), "no notify.sh yet");
    std::fs::create_dir_all(script.parent().expect("dir")).expect("mkdir");
    std::fs::write(&script, "#!/bin/sh\ncat >/dev/null\nexit 3\n").expect("write");
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    assert_eq!(run_cmd(&agy::command(&script)), (true, "{}".to_string()), "a notify.sh that fails");
}

/// A person who switched this build's hook off in agy (`/hooks` writes
/// `"enabled": false`) keeps it off through every later pass.
#[cfg(not(windows))]
#[test]
fn a_switched_off_entry_stays_off() {
    let home = TempHome::new("off");
    let h = &home.0;
    run(&req(h, Some("1.6.1"), false));
    let mut v = read(h);
    v[name(h).as_str()]["enabled"] = json!(false);
    write(h, &v);
    let r = run(&req(h, Some("1.6.1"), false));
    assert_eq!(agy_report(&r).state, ConfigState::Unchanged, "nothing to fix");
    assert_eq!(read(h)[name(h).as_str()]["enabled"], false);
    // Its handlers renewed (a newer command) keep the switch as it was.
    let mut v = read(h);
    v[name(h).as_str()]["Stop"][0]["timeout"] = json!(99);
    write(h, &v);
    run(&req(h, Some("1.6.1"), false));
    let v = read(h);
    assert_eq!((v[name(h).as_str()]["enabled"].clone(), v[name(h).as_str()]["Stop"][0]["timeout"].clone()), (json!(false), json!(5)));
}

/// On Windows agy runs hooks with `cmd.exe`, where the `{}` wrapper's
/// shell words don't run: nothing is installed there. A fresh home gets no
/// file, a `hooks.json` already there (somebody's hooks and an entry under
/// this build's name) stays byte for byte as it was, an uninstall too, and
/// the status says why.
#[cfg(windows)]
#[test]
fn windows_writes_nothing_and_says_why() {
    let home = TempHome::new("win");
    let h = &home.0;
    let r = run(&req(h, Some("1.6.1"), false));
    assert_eq!((agy_report(&r).state.clone(), agy_report(&r).error.as_deref()), (ConfigState::Absent, Some("not installed on Windows yet")));
    assert!(!agy::hooks_path(h).exists(), "a fresh home gets no file");
    let mut there = theirs();
    there[name(h).as_str()] = json!({ "Stop": [ { "type": "command", "command": "an earlier entry" } ] });
    write(h, &there);
    let before = std::fs::read(agy::hooks_path(h)).expect("read");
    for remove in [false, true] {
        let r = run(&req(h, Some("1.6.1"), remove));
        assert_eq!(agy_report(&r).state, ConfigState::Absent, "remove={remove}");
        assert_eq!(std::fs::read(agy::hooks_path(h)).expect("read"), before, "remove={remove}: byte for byte");
    }
    let s = check_hook_injections(h);
    assert_eq!(s["agy"]["note"], "not installed on Windows yet");
    assert_eq!((s["agy"]["exists"].clone(), s["agy"]["injected"].clone()), (json!(true), json!(false)));
}

/// Elsewhere agy's hook goes in and its status carries no such note.
#[cfg(not(windows))]
#[test]
fn elsewhere_there_is_no_windows_note() {
    let home = TempHome::new("not-win");
    let h = &home.0;
    let r = run(&req(h, Some("1.6.1"), false));
    assert_eq!(agy_report(&r).state, ConfigState::Written);
    assert!(check_hook_injections(h)["agy"].get("note").is_none());
}

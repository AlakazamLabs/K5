//! Windows: a command the binary hands to the shell CLI runs in Git Bash
//! (our own brands keep the bash fallback; `src/fallthrough.rs`), from
//! the cache copy under the K2 home, and the front exits with bash's code.
//!
//! The built binary runs `hostchat open`, which the binary hands over on
//! Windows (its page is made with Unix modes), with a scratch home and
//! `BASH_ENV` naming a file that writes a marker: bash reads `BASH_ENV`
//! before the script, so the marker says Git Bash ran, whatever the shell
//! CLI then does without a daemon. Another runs the shell CLI itself, handed
//! over and through `k5.cmd`, up to its request to a stand-in server. Needs
//! Git for Windows and Python 3 on the machine
//! (the Windows builder has it); without it the test fails, saying so.

#![cfg(windows)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn scratch(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("k5-gitbash-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `path` as bash spells it: forward slashes (Git Bash reads `C:/x`).
fn for_bash(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

/// A folder for a home, not under `%TEMP%`: Git Bash calls that one `/tmp`,
/// so a home there has two names. A real one never is.
fn home_scratch(tag: &str, name: &str) -> PathBuf {
    let top = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("gitbash-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&top);
    let home = top.join(name);
    std::fs::create_dir_all(home.join(".k2")).unwrap();
    home
}

/// A stand-in server: answers every request `{"success":true}` and keeps
/// its first line.
fn server() -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            let (mut head, mut byte) = (Vec::new(), [0u8; 1]);
            while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).is_ok_and(|n| n == 1) {
                head.push(byte[0]);
            }
            let head = String::from_utf8_lossy(&head).into_owned();
            kept.lock().unwrap().push(head.lines().next().unwrap_or_default().to_string());
            let body = r#"{"success":true}"#;
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    (port, seen)
}

/// Runs `cmd` with the user home `home` in `USERPROFILE` alone and no
/// setting of ours: its exit code, stdout and stderr.
fn run_at_home(mut cmd: Command, home: &Path, more: &[(&str, &str)]) -> (Option<i32>, String, String) {
    for (name, _) in std::env::vars_os() {
        let n = name.to_string_lossy().to_ascii_uppercase();
        if n.starts_with("K2_") || n.starts_with("K5_") || n.starts_with("K2SO_") {
            cmd.env_remove(&name);
        }
    }
    for n in ["HOME", "HOMEDRIVE", "HOMEPATH", "BASH_ENV"] {
        cmd.env_remove(n);
    }
    let out = cmd
        .env("USERPROFILE", home)
        .envs(more.iter().copied())
        .stdin(Stdio::null())
        .output()
        .expect("it starts");
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code(), text(&out.stdout), text(&out.stderr))
}

/// `terminal write bee hi --why y` is the shell CLI's. It finds the home the
/// binary hands it, and by itself (`k5.cmd`), in each kind of home; and it
/// says so when Git Bash's home is another folder.
#[test]
fn the_shell_cli_finds_the_home_handed_over_and_by_itself() {
    let (port, seen) = server();
    let words = ["terminal", "write", "bee", "hi", "--why", "y"];
    let settle = |home: &Path| {
        std::fs::write(home.join(".k2").join("heartbeat.port"), port.to_string()).unwrap();
        std::fs::write(home.join(".k2").join("heartbeat.token"), "stand-in").unwrap();
    };
    let binary = || {
        let mut c = Command::new(env!("CARGO_BIN_EXE_k5-cli"));
        c.args(words);
        c
    };
    let wrote = |what: &str, got: (Option<i32>, String, String)| {
        let asked = std::mem::take(&mut *seen.lock().unwrap());
        assert_eq!(got.0, Some(0), "{what}: {got:?}, asked {asked:?}");
        assert!(
            asked.iter().any(|l| l.starts_with("POST /cli/terminal/write?") && l.contains("workspace=bee") && l.contains("why=y")),
            "{what}: {got:?}, asked {asked:?}"
        );
    };

    let plain = home_scratch("plain", "ana");
    let spaced = home_scratch("spaced", "Jörg Müller");
    // A home that is a junction to a folder elsewhere.
    let real = home_scratch("real", "people");
    let junction = real.with_file_name("ana");
    let made = Command::new("cmd").args(["/d", "/c", "mklink", "/J"]).args([&junction, &real]).output().unwrap();
    assert!(made.status.success(), "{made:?}");

    // `k5.cmd` runs the script as an install keeps it: the binary's own copy.
    let folder = scratch("cmd");
    let (script, launcher) = (folder.join("k2"), folder.join("k5.cmd"));
    for (what, home) in [("plain", &plain), ("spaces and umlauts", &spaced), ("a junction", &junction)] {
        settle(home);
        wrote(&format!("{what}, handed over"), run_at_home(binary(), home, &[]));
        if !script.exists() {
            let cache = home.join(".k2").join("run").join("cli");
            let copy = std::fs::read_dir(&cache).unwrap().next().expect("the copy").unwrap().path();
            std::fs::copy(copy, &script).unwrap();
            std::fs::write(&launcher, k2_client::win_cli::cmd_body(&script.display().to_string())).unwrap();
        }
        // The smallest case: it asks the home rule and nothing else.
        let mut c = Command::new(&launcher);
        c.arg("--version");
        let got = run_at_home(c, home, &[]);
        assert!(got.0 == Some(0) && got.1.starts_with(&format!("{} ", k2_client::brand::CLI_NAME)), "{what}, k5.cmd --version: {got:?}");
        let mut c = Command::new(&launcher);
        c.args(words);
        wrote(&format!("{what}, k5.cmd"), run_at_home(c, home, &[]));
    }

    // HOME set: the same folder for both, and it stays.
    let home = plain.display().to_string();
    wrote("HOME set", run_at_home(binary(), &spaced, &[("HOME", &home)]));

    // Git Bash's home on another drive (or folder): one line, nothing sent.
    #[cfg(not(k2_bridge_serve))]
    {
        let (drive, path) = home.split_at(2);
        let got = run_at_home(binary(), &spaced, &[("HOMEDRIVE", drive), ("HOMEPATH", path)]);
        assert_eq!(got.0, Some(1), "{got:?}");
        assert!(got.2.contains("Git Bash's home folder is ") && got.2.contains("Set HOME to "), "{got:?}");
        assert!(seen.lock().unwrap().is_empty());
    }
}

#[test]
fn a_handed_over_command_runs_in_git_bash_and_exits_with_its_code() {
    let bash = k2_client::win_cli::find_git_bash(|v| std::env::var_os(v), |p| p.is_file());
    assert!(
        bash.is_some(),
        "this test needs Git for Windows (Git Bash) on the machine, where k2.cmd looks for it"
    );
    let home = scratch("run");
    let marker = home.join("bash-ran");
    let env_file = home.join("bash-env.sh");
    // The marker, then exit 42 before the script itself runs: the front's
    // exit must be bash's.
    std::fs::write(
        &env_file,
        format!("printf '%s\\n' \"$1\" > '{}'\nexit 42\n", for_bash(&marker)),
    )
    .unwrap();

    let mut cmd = Command::new(env!("CARGO_BIN_EXE_k5-cli"));
    cmd.args(["hostchat", "open"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (name, _) in std::env::vars_os() {
        let n = name.to_string_lossy().to_ascii_uppercase();
        if n.starts_with("K2_") || n.starts_with("K5_") || n.starts_with("K2SO_") {
            cmd.env_remove(&name);
        }
    }
    cmd.env("HOME", &home).env("USERPROFILE", &home).env("BASH_ENV", &env_file);
    let mut child = cmd.spawn().expect("the k5 binary starts");
    let deadline = Instant::now() + Duration::from_secs(90);
    let status = loop {
        if let Some(st) = child.try_wait().unwrap() {
            break st;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("k5 hostchat open still running after 90 s");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let out = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);

    assert!(
        !stderr.contains("not built into k5 for Windows yet"),
        "the front refused instead of handing over: {stderr}"
    );
    assert!(marker.is_file(), "Git Bash never ran (no marker); stderr: {stderr}");
    assert_eq!(status.code(), Some(42), "the front exits with bash's code; stderr: {stderr}");

    // It ran the cache copy under the K2 home, the one file there.
    let cache = home.join(".k2").join("run").join("cli");
    let names: Vec<String> = std::fs::read_dir(&cache)
        .unwrap_or_else(|e| panic!("no cache folder at {}: {e}", cache.display()))
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
    assert!(names[0].starts_with("k2-") && names[0].ends_with(".sh"), "{names:?}");
    let ran = std::fs::read_to_string(&marker).unwrap();
    assert_eq!(ran.trim_end(), "hostchat", "bash got the arguments as they came: {ran:?}");

    std::fs::remove_dir_all(&home).unwrap();
}

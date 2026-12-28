//! Windows: the shell CLI in a home as a server really makes it. A real
//! server's first start fills a throwaway user home; then `k5-cli.exe`
//! handing a command over and the launcher (`k5.cmd`, which runs the script
//! by itself) must both find that home and reach the server.
//! Homes of other kinds: `k5-cli`'s `windows_git_bash`.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Ends the server and everything under it on every exit path.
struct KillTree(Child);

impl Drop for KillTree {
    fn drop(&mut self) {
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &self.0.id().to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = self.0.wait();
    }
}

/// The server's answer to `/boot-status`, or why there is none.
fn boot_status(port: u16) -> String {
    let mut s = match TcpStream::connect(("127.0.0.1", port)) {
        Ok(s) => s,
        Err(e) => return format!("no connection to 127.0.0.1:{port}: {e}"),
    };
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let _ = write!(s, "GET /boot-status HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    let mut out = String::new();
    match s.read_to_string(&mut out) {
        Err(e) if out.is_empty() => format!("connected, no answer: {e}"),
        _ => out,
    }
}

/// The end of a log, for a failed run's message.
fn tail(path: &Path) -> String {
    let text = String::from_utf8_lossy(&std::fs::read(path).unwrap_or_default()).into_owned();
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(80)..].join("\n")
}

/// `cmd` as this user would run it: the home in `USERPROFILE` alone, no
/// setting of ours, and none of the machine's own application folders.
fn at_home(mut cmd: Command, home: &Path) -> Command {
    for (name, _) in std::env::vars_os() {
        let n = name.to_string_lossy().to_ascii_uppercase();
        if ["K2_", "K5_", "K2SO_"].iter().any(|p| n.starts_with(p)) || ["HOME", "HOMEDRIVE", "HOMEPATH"].contains(&n.as_str()) {
            cmd.env_remove(&name);
        }
    }
    cmd.env("USERPROFILE", home)
        .env("LOCALAPPDATA", home.join("AppData").join("Local"))
        .env("APPDATA", home.join("AppData").join("Roaming"))
        .stdin(Stdio::null());
    cmd
}

#[test]
fn both_ways_find_the_home_a_first_start_makes() {
    let cli = k2_core::test_env::workspace_bin("K2_TEST_K5_CLI", "k5-cli", "k5-cli");
    let id = uuid::Uuid::new_v4().simple().to_string();
    let top = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("first-start-{}", &id[..8]));
    std::fs::create_dir_all(&top).unwrap();
    for (n, (what, home)) in crate::first_start_homes::homes(&top).into_iter().enumerate() {
        let own = top.join(n.to_string());
        std::fs::create_dir_all(&own).unwrap();
        eprintln!("== {what}: {}", home.display());
        first_start(&cli, &home, &own);
    }
    let _ = std::fs::remove_dir_all(&top);
}

/// A server's first start in `home`, then both ways to it. `top` holds what
/// isn't the home's: its temp folder, its log, the launcher.
fn first_start(cli: &Path, home: &Path, top: &Path) {
    let k2 = k2_core::paths::home_in_use(home);
    let shim = top.join("agent-shim-empty");
    std::fs::create_dir_all(home.join("AppData").join("Local")).unwrap();
    std::fs::create_dir_all(home.join("AppData").join("Roaming")).unwrap();
    std::fs::create_dir_all(&shim).unwrap();
    let rt = k2_core::test_env::DaemonRuntime::new(top);

    let log = top.join("server.log");
    let said = std::fs::File::create(&log).unwrap();
    let mut server = at_home(Command::new(env!("CARGO_BIN_EXE_k2-daemon")), home);
    server
        .envs(rt.envs())
        .env("K2_TEST_AGENT_SHIM_DIR", &shim)
        .env("K2SO_WATCHDOG_DISABLED", "1")
        .stdout(said.try_clone().unwrap())
        .stderr(said);
    let mut server = KillTree(server.spawn().expect("start the server"));
    let start = Instant::now();
    let mut answer = "no heartbeat.port".to_string();
    while !answer.contains("\"phase\":\"ready\"") {
        if let Some(port) = std::fs::read_to_string(k2.join("heartbeat.port")).ok().and_then(|p| p.trim().parse().ok()) {
            answer = boot_status(port);
        }
        // A server that ended says so by its exit code (0xc00000fd: its stack ran out).
        let ended = server.0.try_wait().unwrap();
        assert!(
            ended.is_none() && start.elapsed() < Duration::from_secs(180),
            "not ready after {:?} in {}; ended: {ended:?}; /boot-status: {answer}\nthe end of its log:\n{}",
            start.elapsed(),
            k2.display(),
            tail(&log)
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    eprintln!("ready after {:?}", start.elapsed());
    let mut made: Vec<String> = std::fs::read_dir(&k2).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    made.sort();
    eprintln!("a first start made in {}: {made:?}", k2.display());

    let run = |program: &Path, words: &[&str]| {
        let mut c = Command::new(program);
        c.args(words);
        let out = at_home(c, home).output().expect("it starts");
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        (out.status.code(), text(&out.stdout), text(&out.stderr))
    };
    // Nobody is there to write to, and the server is what says so.
    let write = ["terminal", "write", "nobody-here", "hi", "--why", "y"];
    let the_server_said_no = |what: &str, got: (Option<i32>, String, String)| {
        eprintln!("{what}: {got:?}");
        assert_eq!(got.0, Some(1), "{what}: {got:?}");
        assert!(got.2.starts_with("Error: "), "{what}: {got:?}");
        for not in ["refused", "Cannot connect", "isn't set up yet"] {
            assert!(!format!("{}{}", got.1, got.2).contains(not), "{what}: {got:?}");
        }
    };
    the_server_said_no("k5-cli.exe", run(cli, &write));

    // The launcher as an install writes it, for the copy the binary carries.
    let kept = k2.join("run").join("cli");
    let copy = std::fs::read_dir(&kept).unwrap().next().expect("the script's copy").unwrap().path();
    let (script, launcher) = (top.join("k2"), top.join("k5.cmd"));
    std::fs::copy(copy, &script).unwrap();
    std::fs::write(&launcher, k2_core::win_cli::cmd_body(&script.display().to_string())).unwrap();
    let version = run(&launcher, &["--version"]);
    assert!(version.0 == Some(0) && version.1.contains(env!("CARGO_PKG_VERSION")), "k5.cmd --version: {version:?}");
    the_server_said_no("k5.cmd", run(&launcher, &write));

    drop(server);
    drop(rt);
}

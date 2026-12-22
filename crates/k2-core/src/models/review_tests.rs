use super::super::{profile::parse, settings};
use super::*;

fn profile(program: &str) -> Profile {
    parse(&settings::new_file("x", "X", program, &[]).to_string()).expect("a profile").profile
}

#[cfg(unix)]
fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("folder");
    std::fs::write(path, text).expect("write");
}

/// A scratch folder for one test, by its real path.
#[cfg(unix)]
fn scratch() -> PathBuf {
    let root = crate::test_env::short_tmp(format!("rev-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&root).expect("a folder");
    dunce::canonicalize(&root).expect("its real path")
}

#[cfg(unix)]
fn link(target: &Path, at: &Path) {
    std::fs::create_dir_all(at.parent().expect("a folder")).expect("folder");
    std::os::unix::fs::symlink(target, at).expect("link");
}

/// A program the system installed, on every Unix: root's, in root's folders.
#[cfg(unix)]
const SYSTEMS: &str = "/usr/bin/true";

/// The rule: only what nobody but the system can change is installed. A
/// file the server's user can change, alone or in a package, is the
/// Owner's and pinned; a small script is shown; a package's long launcher
/// isn't, and starts where it is.
#[cfg(unix)]
#[test]
fn only_what_the_system_alone_can_change_is_installed() {
    let root = scratch();
    let home = root.join("home");
    let (pkg, own, long_own) = (root.join("lib/node_modules/@qwen/code/cli.js"), root.join("bin/mine"), root.join("bin/long"));
    write(&pkg, &format!("#!/usr/bin/env node\n{}", "// chunk\n".repeat(3000)));
    write(&own, "#!/bin/sh\nexec real-tool \"$@\"\n");
    write(&long_own, &format!("#!/bin/sh\n{}", "# long\n".repeat(4000)));
    let look = |p: &Path| program_in(p, &[root.join("ws")], Some(&home));

    let sys = look(Path::new(SYSTEMS)).expect("an installed program");
    assert!(!sys.loose && sys.package.is_none(), "{sys:?}");
    let got = look(&pkg).expect("a package's launcher");
    assert!(got.loose && got.script.is_none() && got.package.as_deref() == Some(root.join("lib/node_modules/@qwen/code").as_path()), "a node_modules folder is nobody's promise: {got:?}");
    let got = look(&own).expect("a script");
    assert!(got.loose && got.package.is_none() && got.script.as_deref().is_some_and(|t| t.contains("exec real-tool")), "{got:?}");
    assert_eq!(got.sha256.len(), 64);
    assert!(look(&long_own).expect_err("too long to read").contains("16 KB"));
    write(&own, "#!/bin/sh\necho \u{202e}hidden\n");
    assert!(look(&own).expect_err("hidden letters").contains("plain ASCII"));
    // In a package too: only a launcher too long to read goes without its text.
    write(&root.join("lib/node_modules/x/run"), "#!/bin/sh\necho \u{202e}hidden\n");
    assert!(look(&root.join("lib/node_modules/x/run")).expect_err("hidden letters in a package").contains("plain ASCII"));
    std::fs::remove_dir_all(&root).expect("clean up");
}

/// A link counts by where it stands: one in the home folder (on the PATH,
/// say ~/.local/bin) to an installed program makes it the Owner's and
/// pinned; one in an agent's folder to a package runs a copy, never the
/// package in place; and a launcher is refused at any link on the way.
#[cfg(unix)]
#[test]
fn a_link_counts_by_the_folder_it_stands_in() {
    let root = scratch();
    let home = root.join("home");
    let look = |p: &Path| program_in(p, &[root.join("ws")], Some(&home));
    link(Path::new(SYSTEMS), &home.join(".local/bin/mytool"));
    let got = look(&home.join(".local/bin/mytool")).expect("a link to an installed program");
    assert_eq!(got.path, Path::new(SYSTEMS), "the real file is what is kept");
    assert!(got.loose && got.pinned() && got.links == [home.join(".local/bin/mytool")], "a link the user can swap: {got:?}");

    let pkg = root.join("lib/node_modules/qwen/cli.js");
    write(&pkg, "#!/usr/bin/env node\n");
    link(&pkg, &root.join("ws/runner"));
    let got = look(&root.join("ws/runner")).expect("a link in an agent's folder");
    assert!(got.loose && got.package.is_none(), "an agent's link runs as a copy: {got:?}");

    // A launcher's name on a link on the way is refused too, whatever the
    // file at the end is called.
    write(&root.join("lib/tool"), "#!/bin/sh\necho one\n");
    link(&root.join("lib/tool"), &root.join("bin/env"));
    link(&root.join("bin/env"), &home.join(".local/bin/helper"));
    let why = look(&home.join(".local/bin/helper")).expect_err("env on the way");
    assert!(why.contains("runs whatever it is handed"), "{why}");

    for launcher in ["/usr/bin/find", "/usr/bin/env", "/bin/sh"] {
        if !Path::new(launcher).exists() {
            continue;
        }
        let at = root.join(format!("ws/helper-{}", launcher.len()));
        link(Path::new(launcher), &at);
        let why = look(&at).expect_err("a launcher behind a link");
        assert!(why.contains("runs whatever it is handed"), "{launcher}: {why}");
        assert!(look(Path::new(launcher)).is_err(), "{launcher} itself");
    }
    std::fs::remove_dir_all(&root).expect("clean up");
}

/// Only a program a system loads, or a script with its #! line: no other
/// magic lets a shell run a file nobody was shown (a Windows program's
/// "MZ" isn't one on Unix). Every Mach-O kind is a program.
#[cfg(unix)]
#[test]
fn a_file_with_no_hash_bang_is_a_program_or_nothing() {
    let root = scratch();
    let look = |p: &Path| program_in(p, &[], None);
    for (name, head) in [("mz", "MZ=1; rm -rf ~\n"), ("bare", "rm -rf ~\n")] {
        write(&root.join(name), head);
        let why = look(&root.join(name)).expect_err("no #!");
        assert!(why.contains("#!/bin/sh"), "{name}: {why}");
    }
    for (name, magic) in [("elf", &b"\x7fELF...."[..]), ("fat64", b"\xca\xfe\xba\xbf...."), ("fat-swapped", b"\xbe\xba\xfe\xca...."), ("fat64-swapped", b"\xbf\xba\xfe\xca....")] {
        std::fs::write(root.join(name), magic).expect("write");
        let got = look(&root.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(got.loose && got.script.is_none(), "{name}: {got:?}");
    }
    std::fs::remove_dir_all(&root).expect("clean up");
}

/// A path leads where its links lead, with `..` read as it comes, whether
/// its file is there or not: a link to nothing still leads to its target.
#[cfg(unix)]
#[test]
fn a_path_leads_where_its_links_lead_there_or_not() {
    let root = scratch();
    link(&root.join("secret/missing"), &root.join("ws/probe"));
    link(&root.join("secret/there"), &root.join("ws/probe2"));
    write(&root.join("secret/there"), "x");
    let (a, b) = (resolve(&root.join("ws/probe")), resolve(&root.join("ws/probe2")));
    assert_eq!((a.real, a.exists), (root.join("secret/missing"), false));
    assert_eq!((b.real, b.exists), (root.join("secret/there"), true));
    let up = resolve(&root.join("ws/missing/../../secret/x"));
    assert_eq!(up.real, root.join("secret/x"), "`..` after a part that isn't there");
    let up = resolve(&root.join("ws/missing/sub/../../.."));
    assert_eq!(up.real, root, "a trailing `..`");
    link(&root.join("loop"), &root.join("loop"));
    assert!(!resolve(&root.join("loop")).exists, "a loop ends");
    std::fs::remove_dir_all(&root).expect("clean up");
}

/// The text a card shows is the pinned bytes, or nothing.
#[cfg(unix)]
#[test]
fn a_card_reads_only_the_pinned_bytes() {
    let root = scratch();
    let f = root.join("s.sh");
    write(&f, "#!/bin/sh\necho one\n");
    let sha = program_in(&f, &[], None).expect("a script").sha256;
    assert!(pinned_text(&f, &sha).is_some_and(|t| t.contains("echo one")));
    write(&f, "#!/bin/sh\necho two\n");
    assert_eq!(pinned_text(&f, &sha), None, "other bytes show nothing");
    std::fs::remove_file(&f).expect("rm");
    write(&root.join("other"), "#!/bin/sh\necho one\n");
    link(&root.join("other"), &f);
    assert_eq!(pinned_text(&f, &sha), None, "a link put in its place isn't followed");
    std::fs::remove_dir_all(&root).expect("clean up");
}

#[test]
fn a_shell_as_the_program_is_refused_with_what_to_do() {
    for p in [
        "bash", "/bin/sh", "python3", "python3.12", "node", "env", "node20", "ruby3.2", "perl5.38", "pypy3", "uvx", "npx", "bunx", "tsx", "awk", "gawk", "expect", "timeout",
        "busybox", "nu", "xonsh", "setsid", "stdbuf", "find", "arch", "sandbox-exec", "npm", "pnpm", "yarn", "cargo", "make", "git", "ssh", "rlwrap", "tmux", "screen",
        "bwrap", "parallel", "sed", "mise", "nix", "rbash", "rksh", "rzsh", "pythonw", "php-cgi", "open", "xdg-open", "docker", "podman", "kubectl",
        // Windows, by every name it runs under.
        "npx.cmd", "npm.cmd", "pnpm.cmd", "C:/x/cmd.exe", "powershell.exe", "pwsh", "wscript.exe", "cscript", "mshta.exe", "rundll32", "regsvr32",
        "msiexec", "start", "wsl.exe", "bash.exe", "command.com",
        // More that run what they are handed.
        "tar", "zip", "sqlite3", "sort", "m4", "dc", "xcrun", "pip", "pip3", "socat", "ncat", "psql", "mysql", "gh", "hg", "svn", "fzf", "nano", "toybox",
        "runhaskell", "jshell", "bazel", "composer", "mono", "octave", "gnuplot",
    ] {
        let why = hides_what_runs(&profile(p)).unwrap_or_else(|| panic!("{p}"));
        assert!(why.contains("program=/full/path"), "{why}");
    }
    for p in ["qwen", "pythonic-agent", "/opt/x/helper", "goose", "opencode", "crush"] {
        assert_eq!(hides_what_runs(&profile(p)), None, "{p}");
    }
    // Every name it is looked up by, not the first alone.
    let mut p = profile("missing");
    p.find.push("sh".into());
    assert!(hides_what_runs(&p).is_some(), "a second name that is a shell");
}

#[test]
fn the_owner_is_asked_for_a_script_and_for_any_settings_folder() {
    let tool = Program { path: "/usr/bin/x".into(), script: None, loose: false, sha256: String::new(), package: None, links: Vec::new() };
    let mut p = profile("x");
    let others = [("y".to_string(), "~/.y".to_string()), ("x".to_string(), "~/.x".to_string())];
    assert!(owners(&p, &tool, &others).is_empty(), "no folder of its own, an installed program: an Admin may");
    // A fenced agent on it reads its own folder: that is the Owner's yes too.
    p.reads = vec!["~/.x".into()];
    assert_eq!(owners(&p, &tool, &others), ["agents on it whose folder fence is on can read ~/.x"]);
    p.reads = vec!["~/.y".into()];
    assert_eq!(owners(&p, &tool, &others), ["it reads ~/.y, which is y's", "agents on it whose folder fence is on can read ~/.y"]);
    p.reads.clear();
    let script = Program { script: Some("#!/bin/sh\n".into()), loose: true, ..tool.clone() };
    assert_eq!(owners(&p, &script, &[]).len(), 1);
    let package = Program { loose: true, package: Some("/opt/x".into()), ..tool };
    assert_eq!(owners(&p, &package, &[]), ["its program can be changed by somebody other than the system"]);
}

/// A program's file is read one way only: the file itself, never a link in
/// its place, a FIFO, or more than the largest program.
#[cfg(unix)]
#[test]
fn a_program_file_is_read_only_as_itself() {
    let root = scratch();
    write(&root.join("s.sh"), "#!/bin/sh\necho one\n");
    assert!(open_plain(&root.join("s.sh")).is_ok());
    link(&root.join("s.sh"), &root.join("l.sh"));
    assert!(open_plain(&root.join("l.sh")).is_err(), "a link in its place");
    let fifo = root.join("fifo");
    let c = std::ffi::CString::new(fifo.to_string_lossy().as_bytes()).expect("path");
    // SAFETY: a NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    let at = std::time::Instant::now();
    assert!(open_plain(&fifo).is_err() && at.elapsed() < std::time::Duration::from_secs(2), "a FIFO, at once");
    let big = std::fs::File::create(root.join("big")).expect("big");
    big.set_len(MAX_PROGRAM + 1).expect("sparse");
    assert!(open_plain(&root.join("big")).is_err(), "too large");
    std::fs::remove_dir_all(&root).expect("clean up");
}

/// At a start, an installed program is checked again: it is started by its
/// full path only while nobody but the system can change it.
#[cfg(unix)]
#[test]
fn an_installed_program_is_checked_again_at_every_start() {
    assert_eq!(still_installed(Path::new(SYSTEMS)), Ok(()));
    let root = scratch();
    write(&root.join("tool"), "\u{7f}ELF");
    assert!(still_installed(&root.join("tool")).is_err_and(|w| w.contains("somebody other than the system")));
    link(Path::new(SYSTEMS), &root.join("bin/tool"));
    assert!(still_installed(&root.join("bin/tool")).is_err(), "through a link anybody could swap");
    assert!(still_installed(&root.join("gone")).is_err());
    std::fs::remove_dir_all(&root).expect("clean up");
}

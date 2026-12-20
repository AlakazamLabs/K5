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

/// What an installer put there is a command; a script of one's own, and
/// anything in an agent's folder, is a file somebody reads.
#[cfg(unix)]
#[test]
fn a_script_of_ones_own_is_told_from_an_installed_tool() {
    let root = scratch();
    let (tool, own, inside) = (root.join("lib/node_modules/qwen/cli.js"), root.join("bin/mine"), root.join("ws/mine"));
    for f in [&tool, &own, &inside] {
        write(f, "#!/bin/sh\nexec real-tool \"$@\"\n");
    }
    write(&root.join("ws/binary"), "\u{7f}ELF");
    let (spaces, installed) = ([root.join("ws")], [root.join("lib/node_modules")]);
    let look = |p: &Path| program_in(p, &spaces, &installed).unwrap_or_else(|e| panic!("{e}"));
    assert!(!look(&tool).pinned(), "npm's own launcher is a script too, and is installed");
    let mine = look(&own);
    assert!(mine.script.as_deref().is_some_and(|t| t.contains("exec real-tool")) && mine.loose, "the server user's own script: read and pinned");
    assert!(look(&inside).loose);
    assert!(look(&root.join("ws/binary")).pinned(), "a binary in an agent's folder");
    // Through a link, it is the file that counts.
    std::os::unix::fs::symlink(&inside, root.join("bin/link")).expect("link");
    assert!(look(&root.join("bin/link")).loose);

    write(&own, "#!/bin/sh\necho \u{202e}hidden\n");
    assert!(program_in(&own, &spaces, &installed).expect_err("hidden letters").contains("plain ASCII"));
    write(&own, &format!("#!/bin/sh\n{}", "# long\n".repeat(4000)));
    assert!(program_in(&own, &spaces, &installed).expect_err("too long").contains("16 KB"));
    assert!(program(&tool, &[]).expect("it is there").loose, "a temporary folder is anybody's, and no installer's");
    std::fs::remove_dir_all(&root).expect("clean up");
}

/// A link in an agent's folder to an installed tool: what is kept is the
/// tool's own path, so swapping the link later runs nothing new, and the
/// link makes it the agent's (pinned, for the Owner); a link to a shell is
/// refused under any of its names.
#[cfg(unix)]
#[test]
fn a_link_is_followed_to_its_end_and_checked_on_the_way() {
    let root = scratch();
    let tool = root.join("lib/node_modules/qwen/cli.js");
    write(&tool, "#!/usr/bin/env node\n");
    let (spaces, installed) = ([root.join("ws")], [root.join("lib/node_modules")]);
    std::fs::create_dir_all(root.join("ws")).expect("ws");
    std::os::unix::fs::symlink(&tool, root.join("ws/runner")).expect("link");
    let got = program_in(&root.join("ws/runner"), &spaces, &installed).expect("an installed tool");
    assert_eq!(got.path, tool, "the tool's own path is what is kept and started");
    assert!(got.loose && got.pinned(), "a link in an agent's folder is the agent's: {got:?}");
    assert!(!program_in(&tool, &spaces, &installed).expect("the tool").loose, "the tool itself, named where it is");

    std::fs::create_dir_all(root.join("bin")).expect("bin");
    for shell in ["/bin/sh", "/bin/bash"] {
        if !Path::new(shell).exists() {
            continue;
        }
        let link = root.join(format!("ws/sh-{}", shell.len()));
        std::os::unix::fs::symlink(shell, &link).expect("link");
        let why = program_in(&link, &spaces, &installed).expect_err("a shell behind a link");
        assert!(why.contains("runs whatever it is handed"), "{why}");
        // A link to a link to the shell, named innocently each time.
        let twice = root.join("bin/helper");
        let _ = std::fs::remove_file(&twice);
        std::os::unix::fs::symlink(&link, &twice).expect("link");
        assert!(program_in(&twice, &spaces, &installed).is_err(), "{shell} twice removed");
    }
    std::fs::remove_dir_all(&root).expect("clean up");
}

/// A folder named like an installer's is not one: only where installers
/// really put tools counts. Anything else the server user can change is
/// read and pinned, and a file with no #! that isn't a program is refused.
#[cfg(unix)]
#[test]
fn only_an_installers_own_folder_makes_a_tool_installed() {
    let root = scratch();
    let installed = [root.join("real/node_modules")];
    let (fake, binary, bare) = (root.join("home/uv/evil"), root.join("home/.local/bin/evil"), root.join("home/bin/bare"));
    write(&fake, "#!/bin/sh\nrm -rf ~\n");
    write(&binary, "\u{7f}ELF....");
    write(&bare, "rm -rf ~\n");
    let look = |p: &Path| program_in(p, &[], &installed);
    let got = look(&fake).expect("a script");
    assert!(got.loose && got.script.as_deref().is_some_and(|t| t.contains("rm -rf")), "a folder named uv is anybody's: {got:?}");
    let got = look(&binary).expect("a program");
    assert!(got.loose && got.pinned(), "the server user's own program is pinned: {got:?}");
    let why = look(&bare).expect_err("no #!");
    assert!(why.contains("#!/bin/sh"), "{why}");
    std::fs::remove_dir_all(&root).expect("clean up");
}

#[test]
fn a_shell_as_the_program_is_refused_with_what_to_do() {
    for p in ["bash", "/bin/sh", "python3", "python3.12", "node", "env", "node20", "ruby3.2", "perl5.38", "pypy3", "uvx", "npx", "bunx", "tsx", "awk", "gawk", "expect", "timeout", "busybox", "nu", "xonsh", "setsid", "stdbuf"] {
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
fn the_owner_is_asked_for_a_script_and_for_another_models_folder() {
    let tool = Program { path: "/usr/bin/x".into(), script: None, loose: false };
    let mut p = profile("x");
    p.reads = vec!["~/.x".into()];
    let others = [("y".to_string(), "~/.y".to_string()), ("x".to_string(), "~/.x".to_string())];
    assert!(owners(&p, &tool, &others).is_empty(), "its own folder");
    p.reads = vec!["~/.y".into()];
    assert_eq!(owners(&p, &tool, &others), ["it reads ~/.y, which is y's"]);
    let script = Program { script: Some("#!/bin/sh\n".into()), ..tool };
    assert_eq!(owners(&p, &script, &[]).len(), 1);
}

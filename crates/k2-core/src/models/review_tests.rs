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

/// What installers put there is a command; a script of one's own, and
/// anything in an agent's folder, is a file somebody reads.
#[cfg(unix)]
#[test]
fn a_script_of_ones_own_is_told_from_an_installed_tool() {
    let root = crate::test_env::short_tmp(format!("rev-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&root).expect("a folder");
    let root = dunce::canonicalize(&root).expect("its real path");
    let (tool, own, inside) = (root.join("lib/node_modules/qwen/cli.js"), root.join("bin/mine"), root.join("ws/mine"));
    for f in [&tool, &own, &inside] {
        write(f, "#!/bin/sh\nexec real-tool \"$@\"\n");
    }
    write(&root.join("ws/binary"), "\u{7f}ELF");
    let spaces = [root.join("ws")];
    let look = |p: &Path| program_in(p, &spaces).unwrap_or_else(|e| panic!("{e}"));
    assert!(!look(&tool).pinned(), "npm's own launcher is a script too, and is installed");
    let mine = look(&own);
    assert!(mine.script.as_deref().is_some_and(|t| t.contains("exec real-tool")) && !mine.loose);
    assert!(look(&inside).loose);
    assert!(look(&root.join("ws/binary")).pinned(), "a binary in an agent's folder");
    // Through a link, it is the file that counts.
    std::os::unix::fs::symlink(&inside, root.join("bin/link")).expect("link");
    assert!(look(&root.join("bin/link")).loose);

    write(&own, "#!/bin/sh\necho \u{202e}hidden\n");
    assert!(program_in(&own, &spaces).expect_err("hidden letters").contains("plain ASCII"));
    write(&own, &format!("#!/bin/sh\n{}", "# long\n".repeat(4000)));
    assert!(program_in(&own, &spaces).expect_err("too long").contains("16 KB"));
    assert!(program(&own, &[]).is_err() && program(&tool, &[]).expect("it is there").loose, "a temporary folder is anybody's");
    std::fs::remove_dir_all(&root).expect("clean up");
}

#[test]
fn a_shell_as_the_program_is_refused_with_what_to_do() {
    for p in ["bash", "/bin/sh", "python3", "python3.12", "node", "env"] {
        let why = hides_what_runs(&profile(p)).unwrap_or_else(|| panic!("{p}"));
        assert!(why.contains("program=/full/path"), "{why}");
    }
    for p in ["qwen", "pythonic-agent", "/opt/x/helper", "goose"] {
        assert_eq!(hides_what_runs(&profile(p)), None, "{p}");
    }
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

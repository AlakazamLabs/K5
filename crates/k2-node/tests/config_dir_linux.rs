//! The config folder's access for the person named, with real POSIX ACLs and
//! a second uid. Unit tests in admin::confdir cover the rest without root.
//!
//! Needs root and the acl tools, so the test is `#[ignore]`; run on
//! purpose in a throwaway Linux box:
//!
//!   cargo test -p k2-node --test config_dir_linux -- --ignored
//!
//! It makes no users: bare ids stand for the person and the group.
//! Everything lies in one folder of its own under /var/lib, removed at the
//! end.
#![cfg(target_os = "linux")]

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use k2_node::admin::confdir::{prepare, setfacl, Owners};

/// Nobody has these.
const PERSON: u32 = 64993;
const GROUP: u32 = 64994;

struct Rig {
    base: PathBuf,
    dir: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn rig(tag: &str) -> Rig {
    // SAFETY: always succeeds.
    assert_eq!(unsafe { libc::geteuid() }, 0, "this test needs root");
    let base = PathBuf::from(format!("/var/lib/k2-confdir-test-{tag}-{}", std::process::id()));
    std::fs::create_dir(&base).unwrap();
    std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o755)).unwrap();
    Rig { dir: base.join("k2-node"), base }
}

fn step(r: &Rig, human: Option<u32>) -> Result<bool, String> {
    prepare(&r.dir, Owners { root: 0, group: GROUP }, &|n| format!("# {n}\n"), human, &setfacl)
}

/// A shell line as the person, in the group.
fn as_person(line: &str) -> bool {
    Command::new("/bin/sh").args(["-c", line]).uid(PERSON).gid(GROUP).current_dir("/").stderr(Stdio::null()).status().unwrap().success()
}

#[test]
#[ignore = "root only: tests/config_dir_linux.rs"]
fn the_person_named_gets_real_access() {
    let r = rig("usual");
    assert_eq!(step(&r, None), Ok(false));
    let d = r.dir.display();
    let alone = |line: &str| Command::new("/bin/sh").args(["-c", line]).uid(PERSON).gid(PERSON).current_dir("/").stderr(Stdio::null()).status().unwrap().success();
    let write = format!("echo '# mine' > {d}/.t && mv {d}/.t {d}/control.toml && echo '# too' >> {d}/policy.toml");
    assert!(!alone(&write), "not before");
    assert_eq!(step(&r, Some(PERSON)), Ok(true));
    assert!(alone(&write), "by the ACL, without the group");
    assert_eq!(step(&r, Some(PERSON)), Ok(true), "a second run, with a file the person replaced");
    assert_eq!(std::fs::read_to_string(r.dir.join("control.toml")).unwrap(), "# mine\n");
    assert!(as_person(&format!("echo x > {d}/control.toml")), "and by the group");
}

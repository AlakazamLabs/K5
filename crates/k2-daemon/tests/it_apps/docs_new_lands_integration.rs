//! `doc new` (`POST /cli/docs/new`): a new document is named by the folder
//! it lands in. Headless: the real dispatcher and the real docs runtime (the
//! vendored kit, a temp store), the owner token and a Member login.
//!
//! What it pins:
//!   1. A path through a link in the workspace is the file where the link
//!      leads: its rights, its name walls and its answer are that folder's.
//!      A Member login makes nothing in the agent's own folder that way
//!      (`403 edit_forbidden`), and nobody makes a file in the vault, git's
//!      folder or under a secret's name (`422`, before any write: those
//!      folders are made read-only here, so a write would answer 500).
//!   2. A link to an ordinary folder works, and answers the folder's name.
//!   3. On a disk that ignores case, a folder spelled in another case is
//!      that folder, by its own spelling.
//!
//! The docs runtime is process-wide: one process per test (nextest).

#[cfg(unix)]
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;

use serde_json::{json, Value};

use crate::support::app_fixture::*;

struct Rig {
    port: u16,
    ws: Ws,
    member: String,
    _env: Env,
    _daemon: k2_daemon::test_harness::TestDaemon,
}

impl Rig {
    async fn new() -> Rig {
        let env = setup(&[]);
        let daemon = k2_daemon::test_harness::start(OWNER).await;
        tokio::task::spawn_blocking(k2_daemon::docs::start).await.expect("docs start");
        assert!(k2_daemon::docs::live_ready(), "the docs runtime is up: {}", k2_daemon::docs::pool_json());
        let after: std::collections::BTreeMap<String, bool> =
            [("markdown", true), ("text", true), ("any-file", true)].iter().map(|(c, on)| (c.to_string(), *on)).collect();
        tokio::task::spawn_blocking(move || k2_daemon::docs::cores::sync_multiplayer_cores(&after, "owner-token")).await.expect("cores");
        let ws = seed_ws(&env, "lands");
        let dot = k2_core::workspace_dot_dir(&ws.path);
        for d in [dot.join("agent"), dot.join("vault"), ws.path.join(".git/hooks"), ws.path.join("notes"), ws.path.join("keys")] {
            std::fs::create_dir_all(&d).expect("folder");
        }
        std::fs::write(dot.join("agent/ROLE.md"), "# role\n").expect("role");
        use k2_core::connect_users::{self, Role};
        connect_users::add_user("mira", "password123").expect("add mira");
        connect_users::set_role("mira", Role::Member).expect("member");
        let member = connect_users::create_session("mira");
        Rig { port: daemon.port, ws, member, _env: env, _daemon: daemon }
    }

    async fn new_doc(&self, token: &str, path: &str) -> Resp {
        post(self.port, "/cli/docs/new", token, json!({ "workspace": self.ws.handle, "path": path })).await
    }
}

fn code(r: &Resp) -> String {
    r.code()
}

fn absent(p: &Path, what: &str) {
    assert!(std::fs::symlink_metadata(p).is_err(), "{what}: {} must not exist", p.display());
}

/// `dir` read-only for the test's own user: a write into it fails, so an
/// answer other than a disk error proves nothing was written.
#[cfg(unix)]
fn read_only(dir: &Path) {
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o500)).expect("read-only");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_document_is_named_by_the_folder_it_lands_in() {
    let rig = Rig::new().await;
    let root = rig.ws.path.clone();
    let dot = k2_core::workspace_dot_dir(&root);
    let dot_name = dot.file_name().expect("the private folder's name").to_string_lossy().into_owned();
    symlink(dot.join("agent"), root.join("agent-link")).expect("a link to the agent folder");
    symlink(dot.join("vault"), root.join("vault-link")).expect("a link to the vault");
    symlink(root.join(".git/hooks"), root.join("hooks-link")).expect("a link to git's hooks");
    symlink(root.join("notes"), root.join("notes-link")).expect("a link to an ordinary folder");
    for d in [dot.join("vault"), root.join(".git/hooks"), root.join("keys")] {
        read_only(&d);
    }

    // The agent's own folder, through a link: a Member login may not write there.
    let r = rig.new_doc(&rig.member, "agent-link/extra.md").await;
    assert_eq!((r.status, code(&r)), (403, "edit_forbidden".to_string()), "{}", r.body);
    absent(&dot.join("agent/extra.md"), "the Member's file in the agent folder");
    // The owner may, and the answer names the folder it is in.
    let r = rig.new_doc(OWNER, "agent-link/owner.md").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["path"], json!(format!("{dot_name}/agent/owner.md")), "{}", r.body);
    assert!(dot.join("agent/owner.md").is_file());

    // The vault, git's folder, a secret's name: refused before any write,
    // for the owner too, through a link or not.
    for (token, path) in [
        (OWNER, "vault-link/x.md"),
        (rig.member.as_str(), "vault-link/x.md"),
        (OWNER, &*format!("{dot_name}/vault/y.md")),
        (OWNER, "hooks-link/post-commit"),
        (OWNER, ".git/hooks/pre-push"),
        (OWNER, "keys/id_ed25519"),
        (OWNER, "notes-link/./../keys/id_rsa"),
    ] {
        let r = rig.new_doc(token, path).await;
        assert!(matches!(r.status, 400 | 403 | 422), "{path}: refused, never a disk error: {} {}", r.status, r.body);
        assert_ne!(r.status, 500, "{path}: {}", r.body);
    }
    for p in [dot.join("vault/x.md"), dot.join("vault/y.md"), root.join(".git/hooks/post-commit"), root.join(".git/hooks/pre-push"), root.join("keys/id_ed25519"), root.join("keys/id_rsa")] {
        absent(&p, "a refused new file");
    }

    // An ordinary folder through a link: made, and named by the folder.
    let r = rig.new_doc(&rig.member, "notes-link/a.md").await;
    assert_eq!(r.status, 200, "a Member makes a doc in an ordinary folder: {}", r.body);
    let v: Value = r.json();
    assert_eq!(v["path"], json!("notes/a.md"), "{v}");
    assert!(root.join("notes/a.md").is_file());
    let r = rig.new_doc(&rig.member, "notes/b.md").await;
    assert_eq!((r.status, &r.json()["path"]), (200, &json!("notes/b.md")), "{}", r.body);
}

/// On a disk that ignores case, a folder named in another case is that
/// folder, and the new document is named by its own spelling.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_folder_spelled_in_another_case_is_that_folder() {
    let rig = Rig::new().await;
    let r = rig.new_doc(&rig.member, "NOTES/c.md").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["path"], json!("notes/c.md"), "named as the disk spells the folder: {}", r.body);
    let names: Vec<String> = std::fs::read_dir(rig.ws.path.join("notes")).expect("notes").flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert!(names.contains(&"c.md".to_string()), "{names:?}");
    let dot = k2_core::workspace_dot_dir(&rig.ws.path);
    let upper = format!("{}/AGENT/d.md", dot.file_name().expect("name").to_string_lossy().to_ascii_uppercase());
    let r = rig.new_doc(&rig.member, &upper).await;
    assert_eq!((r.status, code(&r)), (403, "edit_forbidden".to_string()), "the agent folder in any case: {}", r.body);
    absent(&dot.join("agent/d.md"), "the Member's file in the agent folder");
}

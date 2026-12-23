//! `doc mv` (`POST /cli/docs/mv`): the new name's rights come before the
//! disk. Headless: the real dispatcher and the real docs runtime (a temp
//! store), the owner token and an agent's passport.
//!
//! `alpha` shares `specs/` with `beta`, with write. What it pins:
//!   1. Beta moving its shared file to a name it has no right to make gets
//!      one answer, byte for byte, whether that name is there or not: a
//!      file outside the share, a folder outside it, a secret's name, a
//!      host folder by absolute path, a path through a link in the share,
//!      a `..` after such a link, a link that leads out of the workspace.
//!   2. Moves that are allowed stay allowed: beta inside the shared folder
//!      (a rename, into a folder there); the owner across folders, by an
//!      absolute path, and through a link to the workspace's root.
//!
//! The docs runtime is process-wide: one process per test (nextest).

#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::Path;

use serde_json::json;

use crate::support::app_fixture::*;

struct Rig {
    port: u16,
    a: Ws,
    pb: String,
    env: Env,
    _daemon: k2_daemon::test_harness::TestDaemon,
}

fn write(root: &Path, rel: &str, body: &[u8]) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("a folder")).expect("folder");
    std::fs::write(p, body).expect("write");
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
        let (a, b) = (seed_ws(&env, "alpha"), seed_ws(&env, "beta"));
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::db::schema::WorkspaceRelation::create(&conn, &uuid::Uuid::new_v4().to_string(), &a.id, &b.id, "connection").expect("connect");
        }
        write(&a.path, "specs/a.md", b"# a\n");
        write(&a.path, "specs/sub/keep.md", b"# keep\n");
        write(&a.path, "notes/keep.md", b"# keep\n");
        write(&a.path, "private/keep.md", b"# keep\n");
        let r = post(daemon.port, "/cli/docs/share", OWNER, json!({ "workspace": a.handle, "path": "specs", "with": b.handle, "write": true, "history": true })).await;
        assert_eq!(r.status, 200, "share: {}", r.body);
        Rig { port: daemon.port, pb: passport(&b), a, env, _daemon: daemon }
    }

    async fn mv(&self, token: &str, path: &str, to: &str) -> Resp {
        post(self.port, "/cli/docs/mv", token, json!({ "workspace": self.a.handle, "path": path, "to": to })).await
    }
}

/// The same request with what it names absent, then there: byte for byte
/// the same answer, a refusal, and the doc where it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_name_without_the_right_answers_alike_whether_it_is_there() {
    let rig = Rig::new().await;
    let root = rig.a.path.clone();
    let host = rig.env.path().join("host-folder");
    let abs = |rel: &str| root.join(rel).to_string_lossy().into_owned();
    #[cfg(unix)]
    symlink(root.join("private"), root.join("specs/priv")).expect("a link in the share");
    let mut cases: Vec<(String, Box<dyn Fn()>)> = vec![
        ("private/new.md".into(), Box::new({ let r = root.clone(); move || write(&r, "private/new.md", b"x") })),
        ("private/dir/new.md".into(), Box::new({ let r = root.clone(); move || std::fs::create_dir_all(r.join("private/dir")).expect("dir") })),
        (".env".into(), Box::new({ let r = root.clone(); move || write(&r, ".env", b"TOKEN=x\n") })),
        (abs("private/abs.md"), Box::new({ let r = root.clone(); move || write(&r, "private/abs.md", b"x") })),
        (host.join("x.md").to_string_lossy().into_owned(), Box::new({ let h = host.clone(); move || std::fs::create_dir_all(&h).expect("host folder") })),
    ];
    #[cfg(unix)]
    {
        cases.push(("specs/priv/linked.md".into(), Box::new({ let r = root.clone(); move || write(&r, "private/linked.md", b"x") })));
        // A `..` after a link: the text names one place, the disk another.
        cases.push((abs("specs/priv/../private/secret.md"), Box::new({ let r = root.clone(); move || write(&r, "private/secret.md", b"x") })));
        cases.push(("specs/priv/../private/secret2.md".into(), Box::new({ let r = root.clone(); move || write(&r, "private/secret2.md", b"x") })));
        // A link that leads out of the workspace.
        let away = rig.env.path().join("away");
        std::fs::create_dir_all(&away).expect("away");
        symlink(&away, root.join("specs/out")).expect("a link out");
        cases.push(("specs/out/x.md".into(), Box::new({ let a = away.clone(); move || write(&a, "x.md", b"x") })));
        // A `..` between backslashes: a name's parts on this system, a climb
        // by its text. A link two folders up appears in between.
        let up = rig.env.path().to_path_buf();
        cases.push((r"specs\..\..\hostlink\x.md".into(), Box::new({ let (u, a) = (up.clone(), away.clone()); move || symlink(&a, u.join("hostlink")).expect("a link up there") })));
        cases.push((abs(r"specs\..\..\hostlink2\x.md"), Box::new({ let (u, a) = (up.clone(), away.clone()); move || symlink(&a, u.join("hostlink2")).expect("a link up there") })));
    }
    let mut wrong = Vec::new();
    for (to, make) in &cases {
        let before = rig.mv(&rig.pb, "specs/a.md", to).await;
        make();
        let after = rig.mv(&rig.pb, "specs/a.md", to).await;
        if (before.status, &before.body) != (after.status, &after.body) {
            wrong.push(format!("{to}: not there {} {} / there {} {}", before.status, before.body, after.status, after.body));
        } else if !(400..500).contains(&before.status) {
            wrong.push(format!("{to}: {} {}, a refusal expected", before.status, before.body));
        }
    }
    assert!(wrong.is_empty(), "answers that tell the disk apart:\n{}", wrong.join("\n"));
    assert!(root.join("specs/a.md").is_file(), "nothing moved");
}

/// What may move today still moves.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn moves_that_are_allowed_stay_allowed() {
    let rig = Rig::new().await;
    let root = rig.a.path.clone();
    // Beta, inside the folder shared with it: a rename, then into a folder there.
    let r = rig.mv(&rig.pb, "specs/a.md", "specs/b.md").await;
    assert_eq!(r.status, 200, "a rename in the share: {}", r.body);
    let r = rig.mv(&rig.pb, "specs/b.md", "specs/sub/c.md").await;
    assert_eq!(r.status, 200, "into a folder in the share: {}", r.body);
    assert!(root.join("specs/sub/c.md").is_file());
    // The owner: across folders, by an absolute path.
    let r = rig.mv(OWNER, "specs/sub/c.md", "notes/d.md").await;
    assert_eq!(r.status, 200, "across folders: {}", r.body);
    let to = root.join("notes/e.md").to_string_lossy().into_owned();
    let r = rig.mv(OWNER, "notes/d.md", &to).await;
    assert_eq!(r.status, 200, "by an absolute path: {}", r.body);
    assert!(root.join("notes/e.md").is_file());
    // Through a link to the workspace's root (a root by another spelling).
    #[cfg(unix)]
    {
        let link = rig.env.path().join("root-link");
        symlink(&root, &link).expect("a link to the root");
        let to = link.join("notes/f.md").to_string_lossy().into_owned();
        let r = rig.mv(OWNER, "notes/e.md", &to).await;
        assert_eq!(r.status, 200, "through a link to the root: {}", r.body);
        assert!(root.join("notes/f.md").is_file());
        // A link followed by `..`: the text names notes/g.md, where the
        // system would have gone up from the link's target instead. The
        // move goes where the text says, and the answer names that place.
        symlink(root.join("private"), root.join("notes/lnk")).expect("a link in notes");
        let to = root.join("notes/lnk/../g.md").to_string_lossy().into_owned();
        let r = rig.mv(OWNER, "notes/f.md", &to).await;
        assert_eq!(r.status, 200, "a link followed by ..: {}", r.body);
        assert_eq!(r.json()["doc"]["path"], json!("notes/g.md"), "the answer names where it went: {}", r.body);
        assert!(root.join("notes/g.md").is_file(), "where the text says");
        assert!(!root.join("g.md").exists(), "not where the system would have gone");
        // A backslash in a name is part of the name here: the file keeps it.
        let r = rig.mv(OWNER, "notes/g.md", r"a\b.md").await;
        assert_eq!((r.status, &r.json()["doc"]["path"]), (200, &json!(r"a\b.md")), "a name with a backslash: {}", r.body);
        assert!(root.join(r"a\b.md").is_file() && !root.join("a").exists(), "one file named a\\b.md, no folder a");
        // A `..` between backslashes climbs by its text, so it is refused
        // even for the owner, whose right would let a plain name through.
        for to in [r"specs\..\x.md".to_string(), root.join(r"specs\..\y.md").to_string_lossy().into_owned()] {
            let r = rig.mv(OWNER, r"a\b.md", &to).await;
            assert_eq!((r.status, r.code()), (400, "path_escapes".to_string()), "{to}: {}", r.body);
        }
        assert!(root.join(r"a\b.md").is_file(), "nothing moved");
        assert!(!root.join(r"specs\..\x.md").exists() && !root.join(r"specs\..\y.md").exists(), "no file by that name");
    }
}

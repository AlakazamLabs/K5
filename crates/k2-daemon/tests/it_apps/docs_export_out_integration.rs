//! `doc export --out` (`POST /cli/docs/export`): the output's name, its
//! walls and the right to make it come before the disk. Headless: the real
//! dispatcher and the real docs runtime (a temp store), the owner token and
//! agents' passports.
//!
//! `alpha` shares `specs/` with `beta` (write) and `gamma` (read). What it
//! pins:
//!   1. The same export answered once with what `out` names absent and once
//!      with it there, byte for byte alike, for a caller with no right
//!      there: a file and a folder outside the share, by a relative and an
//!      absolute path, a path through a link in the share. An absolute
//!      `out` that no workspace holds is the CLI's to write, there or not.
//!   2. What works stays: the owner exports to an absolute path inside the
//!      workspace and through a link to its root; a name that is there
//!      is refused (409), for someone with the right there.
//!
//! The docs runtime is process-wide: one process per test (nextest).

#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::Path;

use serde_json::{json, Value};

use crate::support::app_fixture::*;

struct Rig {
    port: u16,
    a: Ws,
    pb: String,
    pc: String,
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
        let (a, b, c) = (seed_ws(&env, "alpha"), seed_ws(&env, "beta"), seed_ws(&env, "gamma"));
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            for w in [&b, &c] {
                k2_core::db::schema::WorkspaceRelation::create(&conn, &uuid::Uuid::new_v4().to_string(), &a.id, &w.id, "connection").expect("connect");
            }
        }
        write(&a.path, "specs/a.md", b"# a\n");
        write(&a.path, "private/keep.md", b"# keep\n");
        write(&a.path, "notes/keep.md", b"# keep\n");
        for (w, write_too) in [(&b, true), (&c, false)] {
            let r = post(daemon.port, "/cli/docs/share", OWNER, json!({ "workspace": a.handle, "path": "specs", "with": w.handle, "write": write_too, "history": true })).await;
            assert_eq!(r.status, 200, "share: {}", r.body);
        }
        Rig { port: daemon.port, pb: passport(&b), pc: passport(&c), a, env, _daemon: daemon }
    }

    async fn export(&self, token: &str, out: &str) -> Resp {
        post(self.port, "/cli/docs/export", token, json!({ "workspace": self.a.handle, "path": "specs/a.md", "target": "as-is", "out": out })).await
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_output_without_the_right_answers_alike_whether_it_is_there() {
    let rig = Rig::new().await;
    let root = rig.a.path.clone();
    let abs = |rel: &str| root.join(rel).to_string_lossy().into_owned();
    #[cfg(unix)]
    symlink(root.join("private"), root.join("specs/link")).expect("a link in the share");
    type Toggle = Box<dyn Fn()>;
    let file = |rel: &'static str| -> Toggle {
        let r = root.clone();
        Box::new(move || write(&r, rel, b"x"))
    };
    let dir = |rel: &'static str| -> Toggle {
        let r = root.clone();
        Box::new(move || std::fs::create_dir_all(r.join(rel)).expect("a folder"))
    };
    let mut rows: Vec<(String, String, Toggle)> = vec![
        ("a read share: a file outside it".into(), "private/e1.md".into(), file("private/e1.md")),
        ("a read share: a folder outside it".into(), "private/d1/e.md".into(), dir("private/d1")),
        ("a read share: an absolute file outside it".into(), abs("private/e2.md"), file("private/e2.md")),
        ("a read share: a file in it".into(), "specs/e3.md".into(), file("specs/e3.md")),
    ];
    #[cfg(unix)]
    {
        rows.push(("a write share: through a link in it".into(), "specs/link/e4.md".into(), file("private/e4.md")));
        // A `..` after a link: the text names one place, the disk another.
        rows.push(("a write share: a .. after a link".into(), abs("specs/link/../private/e5.md"), file("private/e5.md")));
        // A link that leads out of the workspace.
        let away = rig.env.path().join("away");
        std::fs::create_dir_all(&away).expect("away");
        symlink(&away, root.join("specs/away")).expect("a link out");
        let a = away.clone();
        rows.push(("a write share: a link out of the workspace".into(), "specs/away/e6.md".into(), Box::new(move || write(&a, "e6.md", b"x"))));
        // A `..` between backslashes: a name's parts on this system, a climb
        // by its text. A link two folders up appears in between.
        let (up, away2) = (rig.env.path().to_path_buf(), away.clone());
        rows.push(("a write share: a .. between backslashes".into(), r"specs\..\..\hostlink\e7.md".into(), Box::new(move || symlink(&away2, up.join("hostlink")).expect("a link up there"))));
    }
    let mut wrong = Vec::new();
    for (i, (what, out, make)) in rows.iter().enumerate() {
        let token = if what.starts_with("a write share") { &rig.pb } else { &rig.pc };
        let before = rig.export(token, out).await;
        make();
        let after = rig.export(token, out).await;
        if (before.status, &before.body) != (after.status, &after.body) {
            wrong.push(format!("{i} {what}: absent {} {} / there {} {}", before.status, before.body, after.status, after.body));
        } else if !(400..500).contains(&before.status) {
            wrong.push(format!("{i} {what}: {} {}, a refusal expected", before.status, before.body));
        } else if before.body.contains("private/e4") {
            wrong.push(format!("{i} {what}: names where the link leads: {}", before.body));
        }
    }
    assert!(wrong.is_empty(), "outputs that tell the disk apart:\n{}", wrong.join("\n"));
    // Outside every workspace: the CLI's to write, there or not.
    let host = rig.env.path().join("host-out");
    let out = host.join("x.md").to_string_lossy().into_owned();
    let before = rig.export(&rig.pc, &out).await;
    std::fs::create_dir_all(&host).expect("the host folder");
    let after = rig.export(&rig.pc, &out).await;
    let word = |r: &Resp| -> (u16, Value) { (r.status, r.json()["place"].clone()) };
    assert_eq!(word(&before), word(&after), "a host folder, absent / there: {} / {}", before.body, after.body);
    assert!(!host.join("x.md").exists(), "the server writes nothing there");
}

/// What works today still works.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn exports_that_are_allowed_stay_allowed() {
    let rig = Rig::new().await;
    let root = rig.a.path.clone();
    let out = root.join("notes/out1.md").to_string_lossy().into_owned();
    let r = rig.export(OWNER, &out).await;
    assert_eq!(r.status, 200, "an absolute path inside the workspace: {}", r.body);
    wait_until("the export lands", 30, || root.join("notes/out1.md").is_file()).await;
    #[cfg(unix)]
    {
        let link = rig.env.path().join("root-link");
        symlink(&root, &link).expect("a link to the root");
        let out = link.join("notes/out2.md").to_string_lossy().into_owned();
        let r = rig.export(OWNER, &out).await;
        assert_eq!(r.status, 200, "through a link to the root: {}", r.body);
        wait_until("the export lands", 30, || root.join("notes/out2.md").is_file()).await;
    }
    let r = rig.export(OWNER, "notes/keep.md").await;
    assert_eq!((r.status, r.code()), (409, "exists".to_string()), "never over a file: {}", r.body);
    // A backslash in a name is part of the name here: the output keeps it.
    #[cfg(unix)]
    {
        let r = rig.export(OWNER, r"ex\ported.md").await;
        assert_eq!(r.status, 200, "a name with a backslash: {}", r.body);
        wait_until("the export lands", 30, || root.join(r"ex\ported.md").is_file()).await;
        assert!(!root.join("ex").exists(), "one file, no folder ex");
        // A `..` between backslashes climbs by its text: refused, owner too.
        for out in [r"ex\..\x.md".to_string(), root.join(r"ex\..\y.md").to_string_lossy().into_owned()] {
            let r = rig.export(OWNER, &out).await;
            assert_eq!((r.status, r.code()), (400, "path_escapes".to_string()), "{out}: {}", r.body);
        }
    }
    let r = rig.export(&rig.pb, "specs/a.md").await;
    assert_eq!((r.status, r.code()), (409, "exists".to_string()), "a writer in the share, a name that is there: {}", r.body);
}

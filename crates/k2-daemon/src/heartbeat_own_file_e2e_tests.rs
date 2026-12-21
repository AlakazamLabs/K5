//! A heartbeat's WAKEUP.md is the workspace's own file (`own_file`), end to
//! end through the real dispatcher (`show` with a Member login; `edit` and
//! `add` with an Admin login, the lowest role that may change them): `show`
//! gives no text of a file that isn't the workspace's own and says why,
//! `edit` and `add` write nothing outside the workspace, and none of them
//! waits on a pipe. A plain WAKEUP.md works.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::symlink;
use std::os::unix::fs::FileTypeExt;
use std::path::PathBuf;
use std::time::Duration;

use crate::test_harness;
use crate::test_support::{at_once, mkfifo};

const OWNER: &str = "owner-token-heartbeat-own-file-e2e";
/// The text of the file a WAKEUP.md is made to lead to.
const ELSEWHERE: &str = "text-of-a-file-elsewhere";
const PLAIN: &str = "---\ndescription:\n---\n\nPlain wake words.\n";
const NEW: &str = "New wake words.";

struct Resp {
    status: u16,
    body: String,
}

fn http(port: u16, method: &str, path_and_query: &str) -> Resp {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect to test daemon");
    stream.set_read_timeout(Some(Duration::from_secs(30))).expect("read timeout");
    let req = format!("{method} {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
    stream.write_all(req.as_bytes()).expect("write request");
    let mut raw = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::UnexpectedEof) => break,
            Err(e) => panic!("{method} {path_and_query}: {e:?}; got {:?}", String::from_utf8_lossy(&raw)),
        }
    }
    let text = String::from_utf8_lossy(&raw).to_string();
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("{method} {path_and_query}: no status line in {text:?}"));
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
    Resp { status, body }
}

fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn block<R>(f: impl FnOnce() -> R) -> R {
    tokio::task::block_in_place(f)
}

/// What a WAKEUP.md is made to be.
#[derive(Debug, Clone, Copy)]
enum Shape {
    /// A link to a file outside the workspace that isn't a `.md`.
    LinkOut,
    /// A link to a `.md` in the product's own folder.
    LinkHome,
    /// A second name for a file outside the workspace.
    HardLink,
    /// The heartbeat's folder is a link to a folder in the product's own folder.
    FolderLink,
}

const SHAPES: [Shape; 4] = [Shape::LinkOut, Shape::LinkHome, Shape::HardLink, Shape::FolderLink];

struct Fx {
    home: k2_core::test_env::TempHome,
    d: test_harness::TestDaemon,
    /// A Member login (reads) and an Admin login (heartbeat changes).
    member: String,
    admin: String,
    ws: PathBuf,
    pid: String,
}

impl Fx {
    async fn start() -> Fx {
        let home = k2_core::test_env::TempHome::new();
        let _ = k2_core::db::init_for_tests();
        let d = test_harness::start(OWNER).await;
        let short = uuid::Uuid::new_v4().simple().to_string()[..10].to_string();
        let (member_name, admin_name) = (format!("mo{short}"), format!("ada{short}"));
        let (member, admin) = block(|| {
            use k2_core::connect_users::{self as cu, Role};
            for (name, role) in [(&member_name, Role::Member), (&admin_name, Role::Admin)] {
                cu::add_user(name, "a-long-password-1").expect("add");
                cu::set_role(name, role).expect("role");
            }
            (cu::create_session(&member_name), cu::create_session(&admin_name))
        });
        let ws = home.path().join(format!("ws-hb-{short}"));
        std::fs::create_dir_all(&ws).expect("workspace dir");
        let ws = dunce::canonicalize(&ws).expect("canonical");
        let pid = format!("p-hb-{short}");
        let f = Fx { home, d, member, admin, ws, pid };
        block(|| {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(
                "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
                rusqlite::params![f.pid, format!("ws-hb-{short}"), f.ws.to_string_lossy()],
            )
            .expect("register the workspace");
        });
        f.heartbeat("wake");
        f
    }

    /// A heartbeat row with a plain WAKEUP.md.
    fn heartbeat(&self, name: &str) {
        let rel = format!(".k2/heartbeats/{name}/WAKEUP.md");
        std::fs::create_dir_all(self.ws.join(format!(".k2/heartbeats/{name}"))).expect("heartbeat folder");
        std::fs::write(self.ws.join(&rel), PLAIN).expect("WAKEUP.md");
        block(|| {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::db::schema::AgentHeartbeat::insert(&conn, &uuid::Uuid::new_v4().to_string(), &self.pid, name, "hourly", "{}", &rel, true)
                .expect("insert heartbeat");
        });
    }

    fn wakeup(&self) -> PathBuf {
        self.ws.join(".k2/heartbeats/wake/WAKEUP.md")
    }

    /// The product's own folder (inside the test's HOME).
    fn product_home(&self) -> PathBuf {
        let h = k2_core::paths::k2_home();
        assert!(h.starts_with(self.home.path()), "the product folder is the test's: {}", h.display());
        std::fs::create_dir_all(&h).expect("product folder");
        h
    }

    /// A file outside the workspace holding [`ELSEWHERE`].
    fn elsewhere(&self, name: &str) -> PathBuf {
        let p = self.home.path().join("elsewhere").join(name);
        std::fs::create_dir_all(p.parent().expect("a folder")).expect("elsewhere");
        std::fs::write(&p, ELSEWHERE).expect("the file elsewhere");
        p
    }

    /// Make the heartbeat's WAKEUP.md `shape`; the file it leads to.
    fn make(&self, shape: Shape) -> PathBuf {
        let w = self.wakeup();
        let dir = w.parent().expect("its folder").to_path_buf();
        match shape {
            Shape::LinkOut => {
                let to = self.elsewhere("notes.txt");
                std::fs::remove_file(&w).expect("remove WAKEUP.md");
                symlink(&to, &w).expect("link");
                to
            }
            Shape::LinkHome => {
                let to = self.product_home().join("kept-by-the-product.md");
                std::fs::write(&to, ELSEWHERE).expect("product file");
                std::fs::remove_file(&w).expect("remove WAKEUP.md");
                symlink(&to, &w).expect("link");
                to
            }
            Shape::HardLink => {
                let to = self.elsewhere("second-name.txt");
                std::fs::remove_file(&w).expect("remove WAKEUP.md");
                std::fs::hard_link(&to, &w).expect("hard link");
                to
            }
            Shape::FolderLink => {
                let there = self.product_home().join("heartbeat-folder");
                std::fs::create_dir_all(&there).expect("folder there");
                std::fs::write(there.join("WAKEUP.md"), ELSEWHERE).expect("file there");
                std::fs::remove_dir_all(&dir).expect("remove the heartbeat folder");
                symlink(&there, &dir).expect("folder link");
                there.join("WAKEUP.md")
            }
        }
    }

    /// Back to a plain WAKEUP.md.
    fn plain(&self) {
        let w = self.wakeup();
        let dir = w.parent().expect("its folder");
        if std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) {
            std::fs::remove_file(dir).expect("remove the folder link");
        }
        std::fs::create_dir_all(dir).expect("heartbeat folder");
        if std::fs::symlink_metadata(&w).is_ok() {
            std::fs::remove_file(&w).expect("remove WAKEUP.md");
        }
        std::fs::write(&w, PLAIN).expect("WAKEUP.md");
    }

    fn call(&self, token: &str, method: &str, route: &str, q: &[(&str, &str)]) -> Resp {
        let mut path = format!("{route}?token={}&project={}", enc(token), enc(&self.ws.to_string_lossy()));
        for (k, v) in q {
            path.push_str(&format!("&{k}={}", enc(v)));
        }
        block(|| http(self.d.port, method, &path))
    }

    fn show(&self) -> Resp {
        self.call(&self.member, "GET", "/cli/heartbeat/show", &[("name", "wake")])
    }

    fn edit(&self) -> Resp {
        self.call(&self.admin, "POST", "/cli/heartbeat/edit", &[("name", "wake"), ("instructions", NEW)])
    }

    fn rows_named(&self, name: &str) -> i64 {
        block(|| {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.query_row(
                "SELECT COUNT(*) FROM workspace_heartbeats WHERE project_id = ?1 AND name = ?2",
                rusqlite::params![self.pid, name],
                |r| r.get(0),
            )
            .expect("count")
        })
    }
}

/// The answer names the file and the reason.
fn says_why(what: &str, r: &Resp) {
    assert!(r.body.contains("didn't read") || r.body.contains("didn't write"), "{what}: the answer says why: {} {}", r.status, r.body);
    assert!(r.body.contains("WAKEUP.md"), "{what}: the answer names the file: {}", r.body);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn show_gives_the_text_of_the_workspaces_own_wakeup_only() {
    let f = Fx::start().await;
    let r = f.show();
    assert_eq!(r.status, 200, "a plain WAKEUP.md: {}", r.body);
    assert!(r.body.contains("Plain wake words."), "{}", r.body);

    // A wake file anywhere in the workspace, not in its dot folder, is read.
    std::fs::write(f.ws.join("ROOT-WAKE.md"), "---\ndescription:\n---\n\nWords at the root.\n").expect("root wake file");
    block(|| {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::AgentHeartbeat::insert(&conn, &uuid::Uuid::new_v4().to_string(), &f.pid, "atroot", "hourly", "{}", "ROOT-WAKE.md", true)
            .expect("insert heartbeat");
    });
    let r = f.call(&f.member, "GET", "/cli/heartbeat/show", &[("name", "atroot")]);
    assert_eq!(r.status, 200, "a wake file at the root: {}", r.body);
    assert!(r.body.contains("Words at the root."), "{}", r.body);

    for shape in SHAPES {
        f.make(shape);
        let r = f.show();
        let what = format!("show, {shape:?}");
        assert!(!r.body.contains(ELSEWHERE), "{what}: no text of the file: {}", r.body);
        says_why(&what, &r);
        f.plain();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn edit_writes_only_the_workspaces_own_wakeup() {
    let f = Fx::start().await;
    let r = f.edit();
    assert_eq!(r.status, 200, "a plain WAKEUP.md: {}", r.body);
    let now = std::fs::read_to_string(f.wakeup()).expect("WAKEUP.md");
    assert!(now.contains(NEW) && now.starts_with("---\ndescription:"), "the body changes, the frontmatter stays: {now}");

    for shape in SHAPES {
        let there = f.make(shape);
        let r = f.edit();
        let what = format!("edit, {shape:?}");
        assert_eq!(std::fs::read_to_string(&there).expect("the file there"), ELSEWHERE, "{what}: the file there is as it was");
        assert!(!r.body.contains(ELSEWHERE), "{what}: no text of the file: {}", r.body);
        says_why(&what, &r);
        f.plain();
    }
}

/// An edit of the schedule and the instructions together, where the
/// WAKEUP.md isn't the workspace's own: nothing of it is stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_wakeup_leaves_the_whole_edit_undone() {
    let f = Fx::start().await;
    let frequency = || {
        block(|| {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.query_row(
                "SELECT frequency FROM workspace_heartbeats WHERE project_id = ?1 AND name = 'wake'",
                rusqlite::params![f.pid],
                |r| r.get::<_, String>(0),
            )
            .expect("the row")
        })
    };
    assert_eq!(frequency(), "hourly");
    let there = f.make(Shape::LinkOut);
    let r = f.call(
        &f.admin,
        "POST",
        "/cli/heartbeat/edit",
        &[("name", "wake"), ("frequency", "daily"), ("spec", r#"{"time":"09:00"}"#), ("instructions", NEW)],
    );
    says_why("edit, schedule and instructions", &r);
    assert_eq!(frequency(), "hourly", "the schedule is as it was");
    assert_eq!(std::fs::read_to_string(&there).expect("the file there"), ELSEWHERE);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn show_and_edit_answer_at_once_for_a_pipe() {
    let f = Fx::start().await;
    let w = f.wakeup();
    std::fs::remove_file(&w).expect("remove WAKEUP.md");
    mkfifo(&w);
    let r = at_once(&w, || f.show());
    says_why("show, a pipe", &r);
    let r = at_once(&w, || f.edit());
    says_why("edit, a pipe", &r);
    assert!(std::fs::symlink_metadata(&w).expect("still there").file_type().is_fifo(), "the pipe is left as it is");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn add_makes_nothing_outside_the_workspace() {
    let f = Fx::start().await;
    let spec = r#"{"time":"09:00"}"#;
    let mode = |m: &str| {
        block(|| {
            k2_core::db::shared().lock().execute("UPDATE projects SET isolation_mode = ?1 WHERE id = ?2", rusqlite::params![m, f.pid]).expect("mode");
        });
    };
    let add_as = |who: &str, name: &str, instructions: Option<&str>| {
        let mut q = vec![("name", name), ("frequency", "daily"), ("spec", spec)];
        if let Some(i) = instructions {
            q.push(("instructions", i));
        }
        f.call(who, "POST", "/cli/heartbeat/add", &q)
    };
    let add = |name: &str, instructions: Option<&str>| add_as(&f.admin, name, instructions);
    let r = add("plain", Some(NEW));
    assert_eq!(r.status, 200, "a plain workspace: {}", r.body);
    assert!(std::fs::read_to_string(f.ws.join(".k2/heartbeats/plain/WAKEUP.md")).expect("made").contains(NEW));

    // The heartbeats folder leads to the product's own folder, then to an
    // ordinary folder outside the workspace: that one with the fence on. A
    // login below Admin adds no heartbeat anywhere.
    let heartbeats = f.ws.join(".k2/heartbeats");
    for (i, there) in [f.product_home().join("heartbeats-there"), f.home.path().join("elsewhere/heartbeats-there")].into_iter().enumerate() {
        std::fs::create_dir_all(&there).expect("folder there");
        let moved = f.home.path().join(format!("heartbeats-moved-{i}"));
        std::fs::rename(&heartbeats, &moved).expect("move the heartbeats folder away");
        symlink(&there, &heartbeats).expect("folder link");
        for (who, instructions) in [(&f.admin, None), (&f.admin, Some(NEW)), (&f.member, None)] {
            mode(if i == 0 || *who == f.member { "off" } else { "fence" });
            let name = format!("new{i}{}{}", instructions.is_some() as u8, (*who == f.member) as u8);
            let r = add_as(who, &name, instructions);
            let what = format!("add {name} into {}", there.display());
            assert!(!there.join(&name).exists(), "{what}: nothing made there");
            if *who == f.member {
                assert!(r.status == 403 && r.body.contains("admin_only"), "{what}: {} {}", r.status, r.body);
            } else {
                says_why(&what, &r);
            }
            assert_eq!(f.rows_named(&name), 0, "{what}: no row for a heartbeat whose file isn't made");
        }
        // Not held to its folder, the one kept elsewhere is its own.
        if i == 1 {
            mode("off");
            let r = add("kept", Some(NEW));
            assert_eq!(r.status, 200, "a heartbeats folder kept elsewhere: {}", r.body);
            assert!(std::fs::read_to_string(there.join("kept/WAKEUP.md")).expect("made there").contains(NEW));
            assert_eq!(f.rows_named("kept"), 1);
        }
        std::fs::remove_file(&heartbeats).expect("remove the folder link");
        std::fs::rename(&moved, &heartbeats).expect("put the heartbeats folder back");
    }
}

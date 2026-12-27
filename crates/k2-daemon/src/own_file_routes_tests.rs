//! What each route gives for a workspace's own files (ROLE.md, PROJECT.md,
//! the context layers) when the name leads somewhere else. The text of a
//! file the daemon doesn't read for this workspace is in no answer and in no
//! file it writes; the answer says why; nothing waits. A `.md` shared by
//! several workspaces is read.

use std::collections::HashMap;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::test_support::TempHome;

/// In the file that is linked to, as frontmatter and as text.
const TEXT: &str = "text-of-the-linked-file";

struct Place {
    _db: k2_core::db::TestDbGuard,
    home: TempHome,
    ws: PathBuf,
}

impl Place {
    fn new(fence: &str) -> Place {
        let db = k2_core::db::scoped_for_test();
        let home = TempHome::new();
        let ws = home.path().join("agents/billing");
        for d in [".k2/agent", ".k2/skills/helper", ".k2/agents/other", "docs"] {
            std::fs::create_dir_all(ws.join(d)).unwrap();
        }
        k2_core::db::shared()
            .lock()
            .execute(
                "INSERT INTO projects (id, path, name, handle, agent_mode, isolation_mode) VALUES ('billing', ?1, 'billing', 'billing', 'custom', ?2)",
                rusqlite::params![ws.to_string_lossy(), fence],
            )
            .unwrap();
        std::fs::write(ws.join("docs/layer.md"), "# Layer\n\nPlain.\n").unwrap();
        k2_core::workspace::context_layers::add_layer(&ws.to_string_lossy(), Some("docs/layer.md"), None, None).unwrap();
        Place { _db: db, home, ws }
    }

    fn file(&self, rel: &str) -> PathBuf {
        let p = self.home.path().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, format!("---\nname: billing\ndisplay_name: {TEXT}\nrole: {TEXT}\ntype: custom\n---\n\n{TEXT}\n")).unwrap();
        p
    }

    fn params(&self, more: &[(&str, &str)]) -> HashMap<String, String> {
        let mut m: HashMap<String, String> = more.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        m.insert("project".into(), self.ws.to_string_lossy().into_owned());
        m
    }

    fn agents(&self, route: &str, more: &[(&str, &str)]) -> String {
        let r = super::dispatch(route, &self.params(more)).expect("handled");
        format!("{} {}", r.status, r.body)
    }

    fn context(&self, route: &str) -> String {
        let r = crate::context_routes::dispatch(route, &self.params(&[])).expect("handled");
        format!("{} {}", r.status, r.body)
    }

    /// Every plain file in the workspace, as one text (links not followed).
    fn written(&self) -> String {
        fn walk(d: &Path, out: &mut String) {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let t = e.file_type().unwrap();
                if t.is_dir() {
                    walk(&e.path(), out);
                } else if t.is_file() {
                    out.push_str(&String::from_utf8_lossy(&std::fs::read(e.path()).unwrap()));
                }
            }
        }
        let mut out = String::new();
        walk(&self.ws, &mut out);
        out
    }
}

/// Run `f`; a read that waits on the pipe at `pipe` is let go after 4 s, so
/// a wait fails the test instead of hanging it.
fn at_once<R>(pipe: &Path, f: impl FnOnce() -> R) -> R {
    let done = Arc::new(AtomicBool::new(false));
    let t = std::thread::spawn({
        let (done, pipe) = (done.clone(), pipe.to_path_buf());
        move || {
            use std::os::unix::fs::OpenOptionsExt;
            let start = Instant::now();
            while !done.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(50));
                if start.elapsed() > Duration::from_secs(4) {
                    let _ = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&pipe);
                }
            }
        }
    });
    let start = Instant::now();
    let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    let took = start.elapsed();
    done.store(true, Ordering::SeqCst);
    t.join().unwrap();
    let out = out.unwrap_or_else(|p| std::panic::resume_unwind(p));
    assert!(took < Duration::from_secs(4), "it waited {took:?}");
    out
}

/// One way out of the daemon: the file it reads, and what it gives.
struct Route {
    name: &'static str,
    file: &'static str,
    /// Its answer names the reason (the rest only leave the value out).
    says: bool,
    run: fn(&Place) -> String,
}

fn role_routes() -> Vec<Route> {
    const ROLE: &str = ".k2/agent/ROLE.md";
    vec![
        Route { name: "agents/profile", file: ROLE, says: true, run: |p| p.agents("/cli/agents/profile", &[("agent", "billing")]) },
        Route {
            name: "agents/generate-claude-md",
            file: ROLE,
            says: true,
            run: |p| {
                let a = p.agents("/cli/agents/generate-claude-md", &[("agent", "billing")]);
                // Where the agent's folder is linked away, nothing is written.
                let made = std::fs::read_to_string(p.ws.join(".k2/agent/CLAUDE.md")).unwrap_or_default();
                format!("{a}\n{made}")
            },
        },
        Route { name: "the wake prompt", file: ROLE, says: true, run: |p| k2_core::skills::content::compose_agent_wake_context(&p.ws.to_string_lossy(), "billing", None).unwrap() },
        Route { name: "agent/update", file: ROLE, says: true, run: |p| p.agents("/cli/agent/update", &[("agent", "billing"), ("field", "role"), ("value", "Books")]) },
        Route {
            name: "agents/editor-context",
            file: ROLE,
            says: true,
            run: |p| {
                let b = serde_json::json!({ "project_path": p.ws, "agent_name": "billing" }).to_string();
                super::handle_editor_context(b.as_bytes()).body
            },
        },
        Route { name: "agents/delete", file: ".k2/skills/helper/AGENT.md", says: true, run: |p| {
            // The helper, not the workspace's own agent.
            let _ = std::fs::remove_dir_all(p.ws.join(".k2/agent"));
            p.agents("/cli/agents/delete", &[("name", "helper")])
        } },
        Route { name: "agents/list", file: ".k2/skills/helper/SKILL.md", says: true, run: |p| p.agents("/cli/agents/list", &[]) },
        Route {
            name: "projects/list",
            file: ROLE,
            says: false,
            run: |_| serde_json::to_string(&k2_core::projects_ops::projects_list_with_workspaces_read().unwrap()).unwrap(),
        },
        Route { name: "context/show, the role", file: ROLE, says: true, run: |p| p.context("/cli/context/show") },
        Route { name: "context/show, PROJECT.md", file: ".k2/PROJECT.md", says: true, run: |p| p.context("/cli/context/show") },
        Route { name: "context/show, a layer", file: "docs/layer.md", says: true, run: |p| p.context("/cli/context/show") },
        Route {
            name: "AGENTS.md",
            file: ROLE,
            says: true,
            run: |p| {
                k2_core::workspace::skill_regen::write_workspace_skill_file(&p.ws.to_string_lossy());
                std::fs::read_to_string(p.ws.join(".k2/AGENTS.md")).unwrap()
            },
        },
    ]
}

/// Every route with its file led away by `lead`: none of the text, anywhere,
/// and a reason (the routes in `quiet` don't see the file at all).
fn none_of_it(fence: &str, quiet: &[&str], lead: fn(&Place, &Path)) {
    let mut wrong = Vec::new();
    for r in role_routes() {
        let p = Place::new(fence);
        let file = p.ws.join(r.file);
        let _ = std::fs::remove_file(&file);
        lead(&p, &file);
        let out = at_once(&file, || (r.run)(&p));
        if out.contains(TEXT) || p.written().contains(TEXT) {
            wrong.push(format!("{}: the text came out", r.name));
        }
        if r.says && !quiet.contains(&r.name) && !(out.contains("didn't read") || out.contains("didn't write")) {
            wrong.push(format!("{}: no reason given: {}", r.name, out.chars().take(200).collect::<String>()));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_link_into_k2s_own_folder_gives_no_text() {
    for fence in ["off", "fence"] {
        none_of_it(fence, &[], |p, file| symlink(p.file(".k2/private.md"), file).unwrap());
        none_of_it(fence, &[], |p, file| symlink(p.file(".k5/private.md"), file).unwrap());
    }
}

#[test]
fn a_folder_linked_into_k2s_own_gives_no_text() {
    // A linked folder is no skill to the list.
    none_of_it("off", &["agents/list"], |p, file| {
        let name = file.file_name().unwrap().to_string_lossy();
        p.file(&format!(".k2/elsewhere/{name}"));
        let dir = file.parent().unwrap();
        if dir.file_name() == Some(std::ffi::OsStr::new(".k2")) {
            // PROJECT.md: the file itself, its folder holds the rest.
            symlink(p.home.path().join(".k2/elsewhere").join(&*name), file).unwrap();
            return;
        }
        std::fs::remove_dir_all(dir).unwrap();
        symlink(p.home.path().join(".k2/elsewhere"), dir).unwrap();
    });
}

#[test]
fn a_shared_md_gives_no_text_to_an_agent_behind_its_fence() {
    none_of_it("fence", &[], |p, file| symlink(p.file("notes/shared.md"), file).unwrap());
}

#[test]
fn a_pipe_gives_no_text_and_holds_nothing_up() {
    none_of_it("off", &[], |_, file| {
        let c = std::ffi::CString::new(file.to_string_lossy().as_bytes()).unwrap();
        // SAFETY: a NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    });
}

#[test]
fn an_endless_file_gives_no_text() {
    none_of_it("off", &[], |_, file| symlink("/dev/zero", file).unwrap());
}

#[test]
fn a_shared_md_is_read_for_an_agent_without_a_fence() {
    for r in role_routes() {
        if r.name == "agents/delete" {
            continue; // gives no text at all
        }
        let p = Place::new("off");
        let file = p.ws.join(r.file);
        let _ = std::fs::remove_file(&file);
        let shared = p.file("notes/shared.md");
        symlink(&shared, &file).unwrap();
        let before = std::fs::read_to_string(&shared).unwrap();
        let out = at_once(&file, || (r.run)(&p));
        assert!(out.contains(TEXT), "{}: {out}", r.name);
        assert_eq!(std::fs::read_to_string(&shared).unwrap(), before, "{}: the shared file is as it was", r.name);
    }
}

#[test]
fn a_refused_update_writes_nothing() {
    let p = Place::new("off");
    let role = p.ws.join(".k2/agent/ROLE.md");
    let private = p.file(".k2/private.md");
    symlink(&private, &role).unwrap();
    let before = std::fs::read_to_string(&private).unwrap();
    let out = p.agents("/cli/agent/update", &[("agent", "billing"), ("field", "role"), ("value", "Books")]);
    assert!(out.starts_with("400"), "{out}");
    assert!(std::fs::symlink_metadata(&role).unwrap().file_type().is_symlink(), "no empty persona in its place");
    assert_eq!(std::fs::read_to_string(&private).unwrap(), before);
    assert_eq!(std::fs::read_dir(role.parent().unwrap()).unwrap().count(), 1, "and no backup of it");
}

#[test]
fn a_persona_saved_into_a_folder_linked_to_k2s_own_changes_nothing_there() {
    let p = Place::new("off");
    let there = p.file(".k2/elsewhere/ROLE.md");
    std::fs::remove_dir_all(p.ws.join(".k2/agent")).unwrap();
    symlink(there.parent().unwrap(), p.ws.join(".k2/agent")).unwrap();
    let before = std::fs::read_to_string(&there).unwrap();
    let b = serde_json::json!({ "project_path": p.ws, "agent_name": "billing", "content": "# Mine\n" }).to_string();
    let r = super::handle_save_agent_md(b.as_bytes());
    assert!(!r.status.starts_with("200"), "{} {}", r.status, r.body);
    assert_eq!(std::fs::read_to_string(&there).unwrap(), before);
    assert_eq!(std::fs::read_dir(there.parent().unwrap()).unwrap().count(), 1, "nothing new there");
}

/// With `expect`, a role file the daemon doesn't read says nothing about
/// what it leads to: no hash, no "it exists", no waiting, no huge read.
#[test]
fn a_save_that_expects_a_role_tells_nothing_of_a_file_it_does_not_read() {
    let p = Place::new("off");
    let role = p.ws.join(".k2/agent/ROLE.md");
    let private = p.file(".k2/private.md");
    let big = p.ws.join("big.md");
    std::fs::File::create(&big).unwrap().set_len(3 * 1024 * 1024 * 1024).unwrap();
    let before = std::fs::read(&private).unwrap();
    let there = crate::fs_routes::content_sha256(&before);

    type Put = Box<dyn Fn()>;
    let link = |to: PathBuf| -> Put {
        let role = role.clone();
        Box::new(move || symlink(&to, &role).unwrap())
    };
    let pipe: Put = {
        let role = role.clone();
        Box::new(move || crate::test_support::mkfifo(&role))
    };
    let cases = [
        ("a private file", link(private.clone())),
        ("nothing there", link(p.home.path().join(".k2/none.md"))),
        ("a device without an end", link(PathBuf::from("/dev/zero"))),
        ("a pipe", pipe),
        ("a file over the limit", link(big)),
    ];
    for (what, put) in cases {
        let _ = std::fs::remove_file(&role);
        put();
        for expect in ["absent".to_string(), there.clone(), "0".repeat(64)] {
            let b = serde_json::json!({ "project_path": p.ws, "agent_name": "billing", "content": "# Mine\n", "expect": expect }).to_string();
            let t = Instant::now();
            let r = super::handle_save_agent_md(b.as_bytes());
            assert!(t.elapsed() < Duration::from_secs(5), "{what}: it waited");
            assert_eq!(r.status, "400 Bad Request", "{what} {expect}: {}", r.body);
            assert!(!r.body.contains(&there) && !r.body.contains("sha256") && !r.body.contains(TEXT), "{what}: {}", r.body);
            assert!(std::fs::symlink_metadata(&role).is_ok_and(|m| !m.is_file()), "{what}: still as it was");
        }
    }
    assert_eq!(std::fs::read(&private).unwrap(), before);
}

#[test]
fn a_schedule_goes_on_for_an_agent_whose_role_is_not_read() {
    let p = Place::new("off");
    symlink(p.file(".k2/private.md"), p.ws.join(".k2/agent/ROLE.md")).unwrap();
    assert_eq!(k2_core::workspace::agent_identity::find_primary_agent(&p.ws.to_string_lossy()).as_deref(), Some("billing"));
}

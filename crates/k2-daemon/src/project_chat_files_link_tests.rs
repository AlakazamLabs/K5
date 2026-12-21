//! A member's file, copied for the point of contact: only into that
//! workspace, wherever a link in the folder's path leads.

use std::os::unix::fs::symlink;
use std::path::PathBuf;

use rusqlite::params;
use serde_json::{json, Value as J};

use super::*;

struct Fx {
    _db: k2_core::db::TestDbGuard,
    _home: crate::test_support::TempHome,
    top: PathBuf,
    poc: PathBuf,
    out: PathBuf,
    group: ProjectGroup,
}

fn fx() -> Fx {
    fx_in("off")
}

fn fx_in(mode: &str) -> Fx {
    let home = crate::test_support::TempHome::new();
    let db = k2_core::db::scoped_for_test();
    let top = std::env::temp_dir().join(format!("k2-project-files-{}", uuid::Uuid::new_v4()));
    for d in ["poc/.k2", "poc/media", "member", "out"] {
        std::fs::create_dir_all(top.join(d)).unwrap();
    }
    let top = dunce::canonicalize(top).unwrap();
    std::fs::write(top.join("member/notes.md"), "mine\n").unwrap();
    for ws in ["poc", "member"] {
        k2_core::db::shared().lock().execute("INSERT INTO projects (id, name, path, handle, isolation_mode) VALUES (?1, ?1, ?2, ?1, ?3)", params![ws, top.join(ws).to_str().unwrap(), mode]).unwrap();
    }
    let id = k2_core::project_groups::create_group("Files").expect("the project").id;
    k2_core::project_groups::add_member(&id, "poc").expect("its point of contact");
    k2_core::project_groups::add_member(&id, "member").expect("its member");
    let group = k2_core::project_groups::get_group_by_id(&id).expect("there");
    assert_eq!(group.poc_workspace_id.as_deref(), Some("poc"));
    Fx { _db: db, _home: home, poc: top.join("poc"), out: top.join("out"), top, group }
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.top);
    }
}

fn send(fx: &Fx) -> Result<Vec<String>, (String, J)> {
    let raw = json!([{ "path": "notes.md" }]);
    match check_and_snapshot(&fx.group, Some(&raw), Some("member"), "member") {
        Ok(f) => Ok(f.attachments.into_iter().map(|a| a.path).collect()),
        Err(r) => Err((r.status.to_string(), serde_json::from_str(&r.body).expect("JSON"))),
    }
}

fn nothing_in(dir: &Path) {
    let there: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    assert!(there.is_empty(), "{there:?}");
}

#[test]
fn a_members_file_is_a_new_file_in_the_project_folder() {
    let fx = fx();
    let rel = |n: &str| format!("{}/{n}", downloads_rel(&fx.group.id));
    assert_eq!(send(&fx), Ok(vec![rel("notes.md")]));
    assert_eq!(send(&fx), Ok(vec![rel("notes (1).md")]), "never over one that is there");
    for n in ["notes.md", "notes (1).md"] {
        assert_eq!(std::fs::read_to_string(fx.poc.join(rel(n))).unwrap(), "mine\n", "{n}");
    }
}

#[test]
fn a_folder_that_leads_outside_takes_no_file_and_the_sender_is_told() {
    for (at, mode) in [(".k2/downloads", "off"), (".k2/downloads", "fence"), (".k2/downloads/projects", "fence"), (".k2/downloads/projects/<id>", "off")] {
        let fx = fx_in(mode);
        let link = fx.poc.join(at.replace("<id>", &fx.group.id));
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        for target in [fx.out.clone(), fx.out.join("gone")] {
            symlink(&target, &link).unwrap();
            let (status, v) = send(&fx).expect_err(at);
            assert_eq!((status.as_str(), v["error"]["code"].as_str()), ("409 Conflict", Some("files_folder_unusable")), "{at}: {v}");
            let hint = v["error"]["hint"].as_str().unwrap();
            assert!(hint.contains(&downloads_rel(&fx.group.id)) && hint.contains("Nothing was sent"), "{at}: {hint}");
            nothing_in(&fx.out);
            std::fs::remove_file(&link).unwrap();
        }
    }
}

/// A link at the file's own name is a taken name, wherever it leads.
#[test]
fn a_link_at_the_files_name_is_left_alone() {
    let fx = fx();
    let dir = fx.poc.join(downloads_rel(&fx.group.id));
    std::fs::create_dir_all(&dir).unwrap();
    symlink(fx.out.join("gone.md"), dir.join("notes.md")).unwrap();
    assert_eq!(send(&fx), Ok(vec![format!("{}/notes (1).md", downloads_rel(&fx.group.id))]));
    nothing_in(&fx.out);
}

#[test]
fn a_folder_linked_inside_the_workspace_works() {
    let fx = fx();
    symlink("../media", fx.poc.join(".k2/downloads")).unwrap();
    let paths = send(&fx).expect("sent");
    let kept = fx.poc.join("media/projects").join(&fx.group.id).join("notes.md");
    assert_eq!(std::fs::read_to_string(kept).unwrap(), "mine\n");
    assert_eq!(std::fs::read_to_string(fx.poc.join(&paths[0])).unwrap(), "mine\n");
}

/// What stands at the file's name when it is copied is checked again: a link
/// out, a pipe, a second name, or more than it held when it was checked. Of
/// each nothing is kept.
#[test]
fn a_file_changed_after_it_was_checked_is_not_copied() {
    let fx = fx();
    let member = fx.top.join("member");
    let file = member.join("notes.md");
    std::fs::write(fx.out.join("theirs.md"), "theirs\n").unwrap();
    let folder = files_folder(&fx.poc, &fx.group.id).map_err(|(why, _)| why).expect("the folder");
    let kept = fx.poc.join(downloads_rel(&fx.group.id));
    let changes: [(&str, &dyn Fn()); 4] = [
        ("a link out", &|| symlink(fx.out.join("theirs.md"), &file).unwrap()),
        ("a pipe", &|| crate::test_support::mkfifo(&file)),
        ("a second name", &|| std::fs::hard_link(fx.out.join("theirs.md"), &file).unwrap()),
        ("more text", &|| std::fs::write(&file, "mine and much more\n").unwrap()),
    ];
    for (what, change) in changes {
        let _ = std::fs::remove_file(&file);
        std::fs::write(&file, "mine\n").unwrap();
        let reqs = [AttachmentRequest { path: "notes.md".into(), line: None, line_end: None }];
        let a = att::snapshot_all(&member, None, &reqs).unwrap_or_else(|e| panic!("{what}: {}", e.hint())).remove(0);
        std::fs::remove_file(&file).unwrap();
        change();
        let r = crate::test_support::at_once(&file, || copy_over(&member, &a, &folder)).expect_err(what);
        assert!(!r.body.contains("theirs"), "{what}: {}", r.body);
        nothing_in(&kept);
    }
}

/// All or nothing: a line whose second file can't be sent leaves no copy of
/// the first.
#[test]
fn a_line_that_isnt_sent_leaves_no_copy() {
    let fx = fx();
    let member = fx.top.join("member");
    std::fs::write(member.join("b.md"), "b\n").unwrap();
    std::fs::hard_link(member.join("b.md"), member.join("second.md")).unwrap();
    let raw = json!([{ "path": "notes.md" }, { "path": "second.md" }]);
    let r = check_and_snapshot(&fx.group, Some(&raw), Some("member"), "member").expect_err("a second name");
    assert!(r.status.starts_with("400") && r.body.contains("attachment_not_read") && r.body.contains("Nothing was sent"), "{} {}", r.status, r.body);
    nothing_in(&fx.poc.join(downloads_rel(&fx.group.id)));
}

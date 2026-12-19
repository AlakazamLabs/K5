use super::*;
use crate::test_env::TempHome;
use std::os::unix::fs::symlink;

/// A registered workspace in a temp home, with or without its folder fence.
struct Place {
    _db: crate::db::TestDbGuard,
    home: TempHome,
    ws: PathBuf,
    role: PathBuf,
}

impl Place {
    fn new(fence: &str) -> Place {
        let db = crate::db::scoped_for_test();
        let home = TempHome::new();
        let ws = home.path().join("agents/billing");
        fs::create_dir_all(ws.join(".k2/agent")).unwrap();
        crate::db::shared()
            .lock()
            .execute(
                "INSERT INTO projects (id, path, name, handle, isolation_mode) VALUES ('billing', ?1, 'billing', 'billing', ?2)",
                rusqlite::params![ws.to_string_lossy(), fence],
            )
            .unwrap();
        let role = ws.join(".k2/agent/ROLE.md");
        Place { _db: db, home, ws, role }
    }
    fn at(&self, rel: &str, text: &str) -> PathBuf {
        let p = self.home.path().join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, text).unwrap();
        p
    }
    fn path(&self) -> String {
        self.ws.to_string_lossy().into_owned()
    }
    fn body(&self) -> Result<Option<String>, Refused> {
        body(&self.path(), &self.role)
    }
    fn why(&self) -> String {
        let a = self.body().expect_err("not read").why;
        assert_eq!(head(&self.path(), &self.role).expect_err("nor its start").why, a);
        a
    }
    fn link(&self, to: &Path) {
        let _ = fs::remove_file(&self.role);
        symlink(to, &self.role).unwrap();
    }
}

#[test]
fn a_file_of_its_own_is_read_and_a_missing_one_is_none() {
    for fence in ["off", "fence"] {
        let p = Place::new(fence);
        assert_eq!(p.body(), Ok(None));
        fs::write(&p.role, "Invoices\n").unwrap();
        assert_eq!(p.body(), Ok(Some("Invoices\n".into())));
        // A link that stays in the workspace.
        let shared = p.at("agents/billing/docs/role.txt", "Refunds\n");
        p.link(&shared);
        assert_eq!(p.body(), Ok(Some("Refunds\n".into())), "{fence}");
    }
}

#[test]
fn a_shared_md_outside_is_read_without_a_fence_and_not_with_one() {
    for (fence, read) in [("off", true), ("fence", false)] {
        let p = Place::new(fence);
        let shared = p.at("notes/shared-role.md", "Shared\n");
        p.link(&shared);
        if read {
            assert_eq!(p.body(), Ok(Some("Shared\n".into())));
        } else {
            assert!(p.why().contains("its folder fence is on"), "{}", p.why());
        }
        // The folder linked instead of the file.
        fs::remove_dir_all(p.ws.join(".k2/agent")).unwrap();
        fs::rename(&shared, shared.with_file_name("ROLE.md")).unwrap();
        symlink(shared.parent().unwrap(), p.ws.join(".k2/agent")).unwrap();
        assert_eq!(p.body().is_ok(), read, "{fence}: {:?}", p.body());
    }
}

#[test]
fn k2s_folder_a_credential_folder_and_other_kinds_of_file_are_never_read() {
    for fence in ["off", "fence"] {
        let p = Place::new(fence);
        // The product's folder under each name it has had, in either brand.
        for rel in [".k2/daemon.token", ".k2/notes.md", ".k5/daemon.token", ".k5/notes.md", ".ssh/id_ed25519", ".ssh/notes.md", ".claude/CLAUDE.md"] {
            p.link(&p.at(rel, "x\n"));
            assert!(p.why().contains("never reads for an agent"), "{rel}: {}", p.why());
        }
        // Its folder linked into K2's.
        fs::remove_dir_all(p.ws.join(".k2/agent")).unwrap();
        p.at(".k2/elsewhere/ROLE.md", "x\n");
        symlink(p.home.path().join(".k2/elsewhere"), p.ws.join(".k2/agent")).unwrap();
        assert!(p.why().contains("never reads for an agent"), "{}", p.why());
    }
    let p = Place::new("off");
    p.link(&p.at("notes/list.txt", "x\n"));
    assert_eq!(p.why(), "the file it leads to is outside the workspace and isn't a .md file");
}

#[test]
fn a_second_name_for_a_file_is_not_read_behind_a_fence() {
    for (fence, read) in [("off", true), ("fence", false)] {
        let p = Place::new(fence);
        fs::hard_link(p.at("notes/private.md", "x\n"), &p.role).unwrap();
        assert_eq!(p.body().is_ok(), read, "{fence}");
    }
}

#[test]
fn fences_that_cannot_be_read_count_as_on() {
    let p = Place::new("off");
    p.link(&p.at("notes/shared-role.md", "Shared\n"));
    let empty = Connection::open_in_memory().unwrap();
    assert!(body_on(&empty, &p.path(), &p.role).expect_err("no table to read").why.contains("fence is on"));
    let db = crate::db::shared();
    assert_eq!(body_on(&db.lock(), &p.path(), &p.role), Ok(Some("Shared\n".into())), "the boot read, on its own connection");
}

#[test]
fn a_pipe_a_device_and_a_folder_are_refused_at_once() {
    let p = Place::new("off");
    let c = std::ffi::CString::new(p.role.to_string_lossy().as_bytes()).unwrap();
    // SAFETY: a NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    assert_eq!(p.why(), "it isn't a regular file");
    p.link(Path::new("/dev/zero"));
    assert_eq!(p.why(), "it isn't a regular file");
    fs::remove_file(&p.role).unwrap();
    fs::create_dir(&p.role).unwrap();
    assert_eq!(p.why(), "it isn't a regular file");
}

#[test]
fn a_value_comes_from_the_start_and_a_whole_text_has_a_limit() {
    let p = Place::new("off");
    let head_of = |t: &str| {
        fs::write(&p.role, t).unwrap();
        head(&p.path(), &p.role).unwrap().unwrap()
    };
    // The cut falls inside a two-byte letter.
    let long = format!("---\nname: billing\n---\na{}", "é".repeat(HEAD_BYTES as usize));
    let got = head_of(&long);
    assert!(long.starts_with(&got) && got.len() as u64 >= HEAD_BYTES - 1, "{}", got.len());
    fs::write(&p.role, "a".repeat(BODY_BYTES as usize)).unwrap();
    assert_eq!(p.body().unwrap().unwrap().len() as u64, BODY_BYTES);
    fs::File::create(&p.role).unwrap().set_len(1 << 40).unwrap();
    assert_eq!(p.body().expect_err("huge").why, "it is bigger than 1 MB");
    fs::write(&p.role, [0xff, 0xfe, 0x00]).unwrap();
    assert_eq!(p.why(), "it isn't UTF-8 text");
}

#[test]
fn a_write_replaces_a_link_and_never_what_it_leads_to() {
    let p = Place::new("off");
    let shared = p.at("notes/shared-role.md", "Shared\n");
    p.link(&shared);
    write(&p.path(), &p.role, "Mine\n").unwrap();
    assert_eq!(fs::read_to_string(&shared).unwrap(), "Shared\n");
    assert_eq!(fs::read_to_string(&p.role).unwrap(), "Mine\n");
    assert!(!fs::symlink_metadata(&p.role).unwrap().file_type().is_symlink());
    // Missing folders are made.
    write(&p.path(), &p.ws.join(".k2/agent/agent-backups/agent-1.md"), "Old\n").unwrap();
    assert_eq!(fs::read_to_string(p.ws.join(".k2/agent/agent-backups/agent-1.md")).unwrap(), "Old\n");
    assert_eq!(fs::read_dir(p.ws.join(".k2/agent")).unwrap().count(), 2, "no temp file stays");
}

#[test]
fn a_linked_folder_is_written_by_the_same_rule() {
    // (fence, the folder it leads to, written?)
    for (fence, to, ok) in [("off", "notes", true), ("fence", "notes", false), ("off", ".k2/elsewhere", false), ("off", ".k5/elsewhere", false), ("off", ".claude", false)] {
        let p = Place::new(fence);
        let there = p.home.path().join(to);
        fs::create_dir_all(&there).unwrap();
        fs::remove_dir_all(p.ws.join(".k2/agent")).unwrap();
        symlink(&there, p.ws.join(".k2/agent")).unwrap();
        for file in ["ROLE.md", "agent-backups/agent-1.md"] {
            let r = write(&p.path(), &p.ws.join(".k2/agent").join(file), "Mine\n");
            assert_eq!(r.is_ok(), ok, "{fence} {to} {file}: {r:?}");
            assert_eq!(there.join(file).exists(), ok, "{fence} {to} {file}");
        }
        assert_eq!(there.join("agent-backups").exists(), ok, "{fence} {to}: no folder made there either");
        // The same for a file known only by its path.
        assert_eq!(write_in_dot_dir(&p.ws.join(".k2/agent/SKILL.md"), "x").is_ok(), ok, "{fence} {to}");
    }
}

#[test]
fn composing_never_writes_through_a_linked_layer_file() {
    let p = Place::new("off");
    let outside = p.at("notes/mine.md", "My own notes\n");
    let roster = p.ws.join(crate::workspace::context_layers::CONNECTIONS_ROSTER_PATH);
    fs::create_dir_all(roster.parent().unwrap()).unwrap();
    symlink(&outside, &roster).unwrap();
    crate::workspace::context_layers::sync_connections_roster_file(&p.path()).unwrap();
    assert_eq!(fs::read_to_string(&outside).unwrap(), "My own notes\n");
}

#[test]
fn a_linked_skill_file_is_replaced_and_its_text_is_nowhere() {
    use crate::skills::version::{ensure_skill_up_to_date, refresh_skill_body};
    let p = Place::new("off");
    let private = p.at("notes/private.txt", "text-of-the-linked-file\n");
    for refresh in [false, true] {
        let skill = p.ws.join(".k2/skills/k2-cli/SKILL.md");
        fs::create_dir_all(skill.parent().unwrap()).unwrap();
        let _ = fs::remove_file(&skill);
        symlink(&private, &skill).unwrap();
        if refresh {
            refresh_skill_body(&skill, "k2-cli", 1, "# The skill", None);
        } else {
            ensure_skill_up_to_date(&skill, "k2-cli", 1, "# The skill", None);
        }
        let now = fs::read_to_string(&skill).unwrap();
        assert!(now.contains("# The skill") && !now.contains("text-of"), "{now}");
        assert_eq!(fs::read_to_string(&private).unwrap(), "text-of-the-linked-file\n");
    }
}

#[test]
fn a_new_skill_is_never_made_from_a_file_that_is_not_read() {
    let p = Place::new("off");
    fs::create_dir_all(p.ws.join(".k2/skills/seed")).unwrap();
    symlink(p.at("notes/private.txt", "x\n"), p.ws.join(".k2/skills/seed/SKILL.md")).unwrap();
    let e = crate::skills::crud::create(&p.path(), "copy", Some("seed")).expect_err("the seed isn't read");
    assert!(e.contains("didn't read `.k2/skills/seed/SKILL.md`"), "{e}");
    assert!(!p.ws.join(".k2/skills/copy/SKILL.md").exists());
}

/// A home folder that is itself a workspace: its `.k2` is the product's own
/// folder, maybe by an older name that links to it.
#[test]
fn a_home_that_is_a_workspace_keeps_its_own_files() {
    let home = TempHome::new();
    let used = crate::paths::k2_home();
    fs::create_dir_all(used.join("agent")).unwrap();
    fs::write(used.join("agent/ROLE.md"), "Mine\n").unwrap();
    fs::write(used.join("notes.md"), "x\n").unwrap();
    let at = home.path().to_string_lossy().into_owned();
    for name in crate::paths::WORKSPACE_DOT_DIR_NAMES {
        let dot = home.path().join(name);
        if !dot.exists() {
            symlink(&used, &dot).unwrap();
        }
        let role = dot.join("agent/ROLE.md");
        assert_eq!(body(&at, &role), Ok(Some("Mine\n".into())), "{name}");
        write(&at, &role, "Mine\n").unwrap();
        assert_eq!(body_in_dot_dir(&role).as_deref(), Some("Mine\n"), "{name}: by its path");
        write_in_dot_dir(&dot.join("global.json"), "{}").unwrap();
    }
    // Another name in the home that leads into it isn't one of its files.
    symlink(used.join("notes.md"), home.path().join("link.md")).unwrap();
    assert!(body(&at, &home.path().join("link.md")).is_err());
}

#[test]
fn a_wakeup_file_that_is_not_read_waits_and_says_why() {
    use crate::heartbeats::wakeup_wait::{read_wakeup, WakeupRead};
    let p = Place::new("off");
    let rel = ".k2/heartbeats/morning/WAKEUP.md";
    let file = p.ws.join(rel);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    symlink(p.at(".k2/private.md", "text-of-the-linked-file\n"), &file).unwrap();
    let WakeupRead::Unreadable(why) = read_wakeup(&p.ws, rel) else { panic!("it was read") };
    assert!(why.contains("own folder") && !why.contains("text-of"), "{why}");
    assert_eq!(crate::workspace::wake_prompts::compose_wake_prompt_from_path(&file), None);
    // A shared one is read.
    fs::remove_file(&file).unwrap();
    symlink(p.at("notes/wake.md", "Look at the mail.\n"), &file).unwrap();
    assert_eq!(read_wakeup(&p.ws, rel), WakeupRead::Readable("Look at the mail.\n".into()));
    assert!(crate::workspace::wake_prompts::compose_wake_prompt_from_path(&file).unwrap().contains("Look at the mail."));
}

#[test]
fn a_work_item_that_is_not_read_is_no_item_and_its_text_is_nowhere() {
    use crate::workspace::work_item::{atomic_write, read_work_item, safe_read_to_string};
    let p = Place::new("off");
    let dir = p.ws.join(".k2/inbox");
    fs::create_dir_all(&dir).unwrap();
    let item = dir.join("task.md");
    let private = p.at(".k2/private.md", "---\ntitle: text-of-the-linked-file\n---\n");
    symlink(&private, &item).unwrap();
    assert!(read_work_item(&item, "inbox").is_none());
    let e = safe_read_to_string(&item).unwrap_err();
    assert!(e.contains("didn't read `.k2/inbox/task.md`") && !e.contains("text-of"), "{e}");
    // A write replaces the link, never what it leads to.
    atomic_write(&item, "---\ntitle: Mine\n---\n").unwrap();
    assert!(fs::read_to_string(&private).unwrap().contains("text-of"));
    assert_eq!(read_work_item(&item, "inbox").unwrap().title, "Mine");
    fs::remove_file(&item).unwrap();
    symlink(p.at("notes/task.md", "---\ntitle: Shared\n---\n"), &item).unwrap();
    assert_eq!(read_work_item(&item, "inbox").unwrap().title, "Shared");
}

#[test]
fn a_file_for_another_tool_that_is_not_read_is_left_as_it_is() {
    let p = Place::new("off");
    let private = p.at("notes/private.txt", "text-of-the-linked-file\n");
    let copilot = p.ws.join(".github/copilot-instructions.md");
    fs::create_dir_all(copilot.parent().unwrap()).unwrap();
    symlink(&private, &copilot).unwrap();
    crate::skills::writer::upsert_k2_section(&p.path(), &copilot, "The section");
    assert!(fs::symlink_metadata(&copilot).unwrap().file_type().is_symlink(), "still the link");
    assert_eq!(fs::read_to_string(&private).unwrap(), "text-of-the-linked-file\n");
    let aider = p.ws.join(".aider.conf.yml");
    symlink(&private, &aider).unwrap();
    crate::workspace::harness::scaffold_aider_conf(&p.path());
    assert!(fs::symlink_metadata(&aider).unwrap().file_type().is_symlink(), "still the link");
    // A plain one gets its section, as ever.
    fs::remove_file(&copilot).unwrap();
    fs::write(&copilot, "Mine\n").unwrap();
    crate::skills::writer::upsert_k2_section(&p.path(), &copilot, "The section");
    let now = fs::read_to_string(&copilot).unwrap();
    assert!(now.contains("Mine") && now.contains("The section"), "{now}");
}

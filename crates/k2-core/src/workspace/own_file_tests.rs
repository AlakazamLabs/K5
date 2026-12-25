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
                rusqlite::params![ws.to_string_lossy(), if fence == "sandboxed" { "off" } else { fence }],
            )
            .unwrap();
        // No fence, but a sandboxed session has run there.
        if fence == "sandboxed" {
            crate::db::shared()
                .lock()
                .execute(
                    "INSERT INTO sandbox_sessions (session_id, workspace_slug, workspace_path, sandbox_home_path, jsonl_path, layer_path, slug) \
                     VALUES ('s1', 'billing', ?1, '', '', '', '')",
                    rusqlite::params![ws.to_string_lossy()],
                )
                .unwrap();
        }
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
fn a_second_name_for_a_file_is_never_read() {
    for (fence, read) in [("off", false), ("fence", false)] {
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
    // One byte over is refused, and so is a file far over the limit. Both are
    // sparse files, kept well under a file size cap (`ulimit -f`, 8 GB in
    // the soak): growing a file past the cap kills the test process.
    for len in [BODY_BYTES + 1, 1 << 30] {
        fs::File::create(&p.role).unwrap().set_len(len).unwrap();
        assert_eq!(p.body().expect_err("too big").why, "it is bigger than 1 MB", "{len}");
    }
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
    for (fence, to, ok) in [("off", "notes", true), ("sandboxed", "notes", false), ("fence", "notes", false), ("off", ".k2/elsewhere", false), ("off", ".k5/elsewhere", false), ("off", ".claude", false)] {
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
        assert_eq!(there.join("agent-backups").exists(), ok, "{fence} {to}: a folder made there");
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
        write_in_dot_dir(&dot.join("skills/notes/SKILL.md"), "x").unwrap();
        write(&at, &dot.join("backups/t1/ROLE.md"), "Old\n").unwrap();
        assert!(write(&at, &dot.join("agents/x/tmp/a.md"), "x").is_err(), "{name}: K2's agents folder");
        // The host catalog every workspace is offered: read, never changed.
        let pack = crate::workspace::context_layers::host_catalog_packs_dir().join("shared/layer.md");
        fs::create_dir_all(pack.parent().unwrap()).unwrap();
        fs::write(&pack, "Offered\n").unwrap();
        let mine = dot.join("context/catalog/packs/shared/layer.md");
        assert_eq!(body(&at, &mine), Ok(Some("Offered\n".into())), "{name}");
        assert!(write(&at, &mine, "Changed\n").is_err(), "{name}");
        assert_eq!(fs::read_to_string(&pack).unwrap(), "Offered\n");
        write(&at, &dot.join("context/catalog/connections-roster.md"), "Roster\n").unwrap();
        // K2's own files there aren't the workspace's.
        assert!(write_in_dot_dir(&dot.join("global.json"), "{}").is_err(), "{name}");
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

fn other_workspace(p: &Place, id: &str, fence: &str) -> PathBuf {
    let ws = p.home.path().join("agents").join(id);
    fs::create_dir_all(ws.join(".k2/agent")).unwrap();
    fs::create_dir_all(ws.join("docs")).unwrap();
    fs::write(ws.join(".k2/agent/ROLE.md"), "Theirs\n").unwrap();
    fs::write(ws.join("docs/notes.md"), "Their notes\n").unwrap();
    crate::db::shared()
        .lock()
        .execute(
            "INSERT INTO projects (id, path, name, handle, isolation_mode) VALUES (?1, ?2, ?1, ?1, ?3)",
            rusqlite::params![id, ws.to_string_lossy(), fence],
        )
        .unwrap();
    ws
}

#[test]
fn a_hard_link_to_k2s_folder_is_not_read_without_a_fence() {
    let p = Place::new("off");
    let token = crate::paths::k2_home().join("daemon.token");
    fs::create_dir_all(token.parent().unwrap()).unwrap();
    fs::write(&token, "secret\n").unwrap();
    fs::hard_link(&token, &p.role).unwrap();
    assert!(p.why().contains("a second name (a hard link)"), "{}", p.why());
}

#[test]
fn a_dot_folder_further_down_that_leads_home_is_neither_read_nor_written() {
    let p = Place::new("fence");
    let token = crate::paths::k2_home().join("daemon.token");
    fs::create_dir_all(token.parent().unwrap()).unwrap();
    fs::write(&token, "secret\n").unwrap();
    fs::create_dir_all(p.ws.join(".k2/heartbeats")).unwrap();
    symlink(p.home.path(), p.ws.join(".k2/heartbeats/h")).unwrap();
    let dot = crate::paths::k2_home().file_name().unwrap().to_os_string();
    let via = p.ws.join(".k2/heartbeats/h").join(&dot);
    assert_eq!(body_in_dot_dir(&via.join("daemon.token")), None);
    assert!(write_in_dot_dir(&via.join("agent/x.md"), "x").is_err());
    assert!(!crate::paths::k2_home().join("agent/x.md").exists());
    // A path in no dot folder at all isn't read or written either.
    assert_eq!(body_in_dot_dir(&p.home.path().join("notes.md")), None);
    assert!(write_in_dot_dir(&p.home.path().join("notes.md"), "x").is_err());
}

#[test]
fn a_home_that_is_a_workspace_keeps_its_secrets() {
    let home = TempHome::new();
    let used = crate::paths::k2_home();
    fs::create_dir_all(used.join("agent")).unwrap();
    fs::create_dir_all(home.path().join(".ssh")).unwrap();
    fs::write(used.join("daemon.token"), "secret\n").unwrap();
    fs::write(used.join("agent/ROLE.md"), "Mine\n").unwrap();
    fs::write(home.path().join(".ssh/id_ed25519"), "key\n").unwrap();
    let at = home.path().to_string_lossy().into_owned();
    symlink(&used, home.path().join("evil")).unwrap();
    let dot = used.file_name().unwrap();
    for f in [home.path().join(dot).join("daemon.token"), home.path().join("evil/daemon.token"), home.path().join("evil/agent/ROLE.md"), home.path().join(".ssh/id_ed25519")] {
        assert!(body(&at, &f).is_err(), "{}", f.display());
        assert!(write(&at, &f, "x").is_err(), "{}", f.display());
    }
    assert_eq!(fs::read_to_string(used.join("daemon.token")).unwrap(), "secret\n");
    assert_eq!(body(&at, &home.path().join(dot).join("agent/ROLE.md")), Ok(Some("Mine\n".into())));
}

#[test]
fn nothing_goes_into_or_comes_from_another_workspaces_own_folder() {
    let p = Place::new("sandboxed");
    let other = other_workspace(&p, "other", "off");
    fs::remove_dir_all(p.ws.join(".k2/agent")).unwrap();
    symlink(other.join(".k2/agent"), p.ws.join(".k2/agent")).unwrap();
    assert!(write(&p.path(), &p.role, "Overwritten\n").is_err());
    assert_eq!(fs::read_to_string(other.join(".k2/agent/ROLE.md")).unwrap(), "Theirs\n");
    // Held to its folder, it gets nothing outside, whoever's it is.
    assert!(p.why().contains("outside this agent's workspace"), "{}", p.why());
    // Not held, a file of its own that is a link there isn't read either.
    crate::db::shared().lock().execute("DELETE FROM sandbox_sessions", []).unwrap();
    fs::remove_file(p.ws.join(".k2/agent")).unwrap();
    fs::create_dir_all(p.ws.join(".k2/agent")).unwrap();
    symlink(other.join(".k2/agent/ROLE.md"), &p.role).unwrap();
    assert!(p.why().contains("another workspace's own folder"), "{}", p.why());
    // Its ordinary .md files are shared, while neither is held.
    fs::remove_file(&p.role).unwrap();
    symlink(other.join("docs/notes.md"), &p.role).unwrap();
    assert_eq!(p.body(), Ok(Some("Their notes\n".into())));
    // Not those of a fenced one.
    let fenced = other_workspace(&p, "walled", "fence");
    fs::remove_file(&p.role).unwrap();
    symlink(fenced.join("docs/notes.md"), &p.role).unwrap();
    assert!(p.why().contains("another workspace's fenced folder"), "{}", p.why());
}

#[test]
fn a_worktree_of_a_fenced_workspace_is_fenced_too() {
    let p = Place::new("fence");
    let tree = p.home.path().join("trees/billing-fix");
    fs::create_dir_all(tree.join(".k2/agent")).unwrap();
    crate::db::shared()
        .lock()
        .execute("INSERT INTO workspaces (id, project_id, name, worktree_path) VALUES ('wt1', 'billing', 'wt', ?1)", rusqlite::params![tree.to_string_lossy()])
        .unwrap();
    let role = tree.join(".k2/agent/ROLE.md");
    symlink(p.at("notes/shared-role.md", "Shared\n"), &role).unwrap();
    let e = body(&tree.to_string_lossy(), &role).expect_err("fenced");
    assert!(e.why.contains("fence is on"), "{}", e.why);
}

#[test]
fn a_wiki_note_is_read_only_from_the_workspace() {
    let p = Place::new("off");
    let k2 = crate::paths::k2_home();
    fs::create_dir_all(&k2).unwrap();
    fs::write(k2.join("daemon.token"), "secret\n").unwrap();
    fs::write(k2.join("notes.md"), "private\n").unwrap();
    symlink(&k2, p.ws.join(".k2/wiki")).unwrap();
    for id in ["daemon.token", "notes.md"] {
        let e = crate::wiki::read_note(&p.ws, id).expect_err(id);
        assert!(!e.contains("secret") && !e.contains("private"), "{e}");
    }
    fs::remove_file(p.ws.join(".k2/wiki")).unwrap();
    fs::create_dir_all(p.ws.join(".k2/wiki")).unwrap();
    fs::write(p.ws.join(".k2/wiki/Home.md"), "# Home\n\nHello.\n").unwrap();
    assert!(crate::wiki::read_note(&p.ws, "Home.md").unwrap().body.contains("Hello."));
    symlink(p.at("notes/shared.md", "Shared\n"), p.ws.join(".k2/wiki/Shared.md")).unwrap();
    assert!(crate::wiki::read_note(&p.ws, "Shared.md").is_err(), "a note is the workspace's own");
}

#[test]
fn the_review_checklist_never_reads_or_writes_through_a_link() {
    use crate::review_checklist::{init, read, toggle, write as write_list, ChecklistItem};
    let p = Place::new("fence");
    let owner = p.at("notes/owner.txt", "- [ ] keep me\n");
    let list = p.ws.join(".k2/review-checklist.md");
    symlink(&owner, &list).unwrap();
    let items = vec![ChecklistItem { text: "x".into(), checked: false, section: "verify".into() }];
    assert!(read(&p.path()).is_err());
    assert!(toggle(&p.path(), 0, "a", "b").is_err());
    assert!(init(&p.path(), &items, "a", "b").is_ok());
    assert_eq!(fs::read_to_string(&owner).unwrap(), "- [ ] keep me\n");
    // A write replaces the link itself, never the file it leads to.
    write_list(&p.path(), &items, "a", "b").unwrap();
    assert_eq!(fs::read_to_string(&owner).unwrap(), "- [ ] keep me\n");
    assert!(!fs::symlink_metadata(&list).unwrap().file_type().is_symlink());
    assert_eq!(read(&p.path()).unwrap().len(), 1);
}

#[test]
fn an_agent_whose_role_is_not_read_can_still_be_deleted() {
    let p = Place::new("off");
    fs::write(p.ws.join(".k2/agent/ROLE.md"), "---\nname: billing\ntype: manager\n---\n").unwrap();
    fs::remove_file(&p.role).unwrap();
    symlink("/dev/zero", &p.role).unwrap();
    let note = crate::workspace::agent::delete_inner(&p.path(), "billing", false).expect("deleted");
    assert!(note.is_some_and(|n| n.contains("didn't read") && n.contains("removed anyway")));
}

// ── The other readers and writers. Workspace-file readers and writers never
// read or write through a link out of the workspace.

impl Place {
    /// A folder outside the workspace, and `rel` in the workspace a link to it.
    fn linked_dir(&self, rel: &str, outside: &str) -> PathBuf {
        let o = self.home.path().join(outside);
        fs::create_dir_all(&o).unwrap();
        let at = self.ws.join(rel);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        let _ = fs::remove_dir_all(&at);
        symlink(&o, &at).unwrap();
        o
    }
    /// `rel` in the workspace a link to a new file outside it.
    fn linked_file(&self, rel: &str, outside: &str, text: &str) -> PathBuf {
        let o = self.at(outside, text);
        let at = self.ws.join(rel);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        let _ = fs::remove_file(&at);
        symlink(&o, &at).unwrap();
        o
    }
    fn holds(&self, needle: &str) -> Vec<PathBuf> {
        fn walk(d: &Path, needle: &str, out: &mut Vec<PathBuf>) {
            for e in fs::read_dir(d).into_iter().flatten().flatten() {
                let ft = e.file_type().unwrap();
                if ft.is_dir() {
                    walk(&e.path(), needle, out);
                } else if ft.is_file() && fs::read_to_string(e.path()).is_ok_and(|t| t.contains(needle)) {
                    out.push(e.path());
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.ws, needle, &mut out);
        out
    }
    fn role_here(&self) {
        fs::write(&self.role, "---\nname: billing\ntype: custom\n---\n\nInvoices\n").unwrap();
    }
}

#[test]
fn an_inbox_item_that_leads_out_gives_no_priority() {
    let p = Place::new("off");
    p.role_here();
    let inbox = crate::workspace::scheduler::agent_work_dir(&p.path(), "billing", "inbox");
    fs::create_dir_all(&inbox).unwrap();
    p.linked_file(&inbox.join("x.md").strip_prefix(&p.ws).unwrap().to_string_lossy(), "notes/item.txt", "---\npriority: critical\n---\n");
    assert_eq!(crate::workspace::scheduler::get_highest_inbox_priority(&p.path(), "billing"), 3);
}

#[test]
fn an_old_skill_that_leads_out_brings_no_notes_into_the_role() {
    let p = Place::new("off");
    p.role_here();
    let dot = crate::workspace_dot_dir(p.path());
    let rel = dot.join("skills/k2so/SKILL.md").strip_prefix(&p.ws).unwrap().to_string_lossy().into_owned();
    p.linked_file(&rel, "notes/old-skill.txt", &format!("# old\n\n{}\nsecret-notes\n", crate::workspace::skill_regen::SKILL_USER_NOTES_SENTINEL));
    crate::workspace::skill_regen::reap_old_workspace_skill_shape(&p.path());
    assert!(p.holds("secret-notes").is_empty(), "{:?}", p.holds("secret-notes"));
}

#[test]
fn a_skill_folder_that_leads_out_is_not_written() {
    let p = Place::new("sandboxed");
    let dot = crate::workspace_dot_dir(p.path());
    let rel = dot.join("skills/notes").strip_prefix(&p.ws).unwrap().to_string_lossy().into_owned();
    let out = p.linked_dir(&rel, "notes/skill");
    assert!(crate::skills::crud::write_skill_md(&p.path(), "notes", "# Notes\n").is_err());
    assert!(!out.join("SKILL.md").exists());
}

#[test]
fn a_wakeup_is_not_scaffolded_through_a_linked_agent_folder() {
    let p = Place::new("sandboxed");
    let out = p.linked_dir(".k2/agent", "notes/agent");
    fs::write(out.join("ROLE.md"), "---\nname: billing\ntype: custom\n---\n").unwrap();
    crate::heartbeats::control::ensure_agent_wakeup(&p.path(), "billing", "custom");
    assert!(!out.join("WAKEUP.md").exists());
}

#[test]
fn the_oversight_layer_is_not_written_through_a_linked_folder() {
    let p = Place::new("sandboxed");
    let out = p.linked_dir(".k2/context", "notes/context");
    let r = crate::admin_agent::ensure_oversight_layer("billing", &p.path(), "Admin", "admin::here", 1);
    assert!(r.is_err(), "{r:?}");
    assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
}

#[test]
fn a_legacy_persona_is_not_moved_through_a_linked_backup_folder() {
    let p = Place::new("sandboxed");
    p.role_here();
    fs::write(p.ws.join(".k2/agent/AGENT.md"), "legacy-persona\n").unwrap();
    let out = p.linked_dir(".k2/agent/agent-backups", "notes/backups");
    crate::workspace::agent_identity::backup_sibling_legacy_persona(p.ws.join(".k2/agent"));
    assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
    assert_eq!(fs::read_to_string(p.ws.join(".k2/agent/AGENT.md")).unwrap(), "legacy-persona\n");
}

#[test]
fn reservations_that_lead_out_are_neither_read_nor_written() {
    let p = Place::new("off");
    let rel = crate::workspace_dot_dir(p.path()).join("reservations.json").strip_prefix(&p.ws).unwrap().to_string_lossy().into_owned();
    let out = p.linked_file(&rel, "notes/res.json", "keep");
    let r = crate::workspace::agent_channel::reserve(p.path(), "billing".into(), "src/x.rs".into());
    assert!(r.is_err(), "{r:?}");
    assert_eq!(fs::read_to_string(&out).unwrap(), "keep");
}

#[test]
fn a_harness_file_outside_is_neither_shown_nor_adopted() {
    let p = Place::new("sandboxed");
    p.linked_dir(".cursor/rules", "notes/rules");
    p.at("notes/rules/k2so.mdc", "secret-cursor rule\n");
    let found = crate::workspace::onboarding::scan_harness_files(&p.path());
    assert!(found.iter().all(|f| !f.preview.contains("secret-cursor")), "{found:?}");
    let src = p.at("notes/CLAUDE.md", "# Elsewhere\n\nsecret-adopt\n");
    assert!(crate::workspace::onboarding::adopt_harness_as_project_md(&p.path(), &src).is_err());
    assert!(src.exists());
    assert!(p.holds("secret-adopt").is_empty());
}

#[test]
fn teardown_freezes_nothing_from_an_agents_file_that_leads_out() {
    let p = Place::new("off");
    let dot = crate::workspace_dot_dir(p.path());
    let rel = dot.join("AGENTS.md").strip_prefix(&p.ws).unwrap().to_string_lossy().into_owned();
    p.linked_file(&rel, "notes/secret.txt", "secret-freeze\n");
    symlink(dot.join("AGENTS.md"), p.ws.join("CLAUDE.md")).unwrap();
    let r = crate::workspace::teardown::teardown_workspace_harness_files(&p.path(), crate::workspace::teardown::TeardownMode::KeepCurrent);
    let claude = r.iter().find(|r| r.path == "CLAUDE.md").expect("CLAUDE.md");
    assert_eq!(claude.action, "failed", "{r:?}");
    assert!(fs::symlink_metadata(p.ws.join("CLAUDE.md")).unwrap().file_type().is_symlink());
}

#[test]
fn an_unwind_restores_no_backup_from_outside() {
    use crate::workspace::canonical::{unwind_canonical, ManifestEntry, PersistOpts, SetupManifest};
    let p = Place::new("off");
    let secret = p.at("notes/secret.txt", "secret-unwind\n");
    let manifest = SetupManifest {
        timestamp: "t".into(),
        entries: vec![ManifestEntry {
            relative_path: "CLAUDE.md".into(),
            harness: "Claude Code".into(),
            action: "backed_up_then_wrote".into(),
            backup_relative_path: Some(secret.to_string_lossy().into_owned()),
            pre_content_hash: None,
        }],
    };
    let r = unwind_canonical(&p.path(), &manifest, PersistOpts { dry_run: false, confirm: true, force: true });
    assert!(r.is_err(), "{r:?}");
    assert!(p.holds("secret-unwind").is_empty());
}

#[test]
fn a_legacy_wakeup_that_leads_out_is_not_promoted() {
    let p = Place::new("off");
    p.role_here();
    crate::db::shared().lock().execute("UPDATE projects SET heartbeat_schedule = '{\"frequency\":\"daily\"}' WHERE id = 'billing'", []).unwrap();
    p.linked_file(".k2/agent/WAKEUP.md", "notes/wake.txt", "secret-wake\n");
    crate::workspace::migrations::promote_legacy_heartbeat(&p.path());
    assert!(p.holds("secret-wake").is_empty(), "{:?}", p.holds("secret-wake"));
}

#[test]
fn an_icon_that_leads_out_is_no_icon() {
    let p = Place::new("off");
    p.linked_file("favicon.svg", "notes/secret.txt", "secret-icon");
    assert_eq!(crate::projects_ops::detect_project_icon(&p.path()), Ok(None));
    fs::remove_file(p.ws.join("favicon.svg")).unwrap();
    p.at("notes/logo.svg", "secret-svg");
    fs::write(p.ws.join("package.json"), r#"{"icon": "../../notes/logo.svg"}"#).unwrap();
    assert_eq!(crate::projects_ops::detect_project_icon(&p.path()), Ok(None));
}

/// A file the daemon staged in its own folder for a delivery (an agent's
/// file copied out after its fence check, a Postal message) is delivered:
/// it is handed in, not one of a workspace's own files.
#[test]
fn a_file_staged_in_the_products_folder_is_delivered() {
    let p = Place::new("off");
    let staged = crate::paths::k2_home().join("run/agent-reads/x/0/todo.md");
    fs::create_dir_all(staged.parent().unwrap()).unwrap();
    fs::write(&staged, "# Todo\n\nShip it.\n").unwrap();
    let r = crate::inbox::deliver_files(&p.ws, &[staged], None, Some("agent"), Some("test"), None);
    assert!(r.is_ok(), "{r:?}");
    assert!(!p.holds("Ship it.").is_empty());
}

/// Read as given only in the daemon's staging folders: any other path, the
/// owner token's file for one, goes by the workspace-file rule and is
/// refused; nor is a link inside a staging folder followed.
#[test]
fn only_a_file_in_the_staging_folders_is_read_as_given() {
    let p = Place::new("off");
    let k2 = crate::paths::k2_home();
    fs::create_dir_all(&k2).unwrap();
    fs::write(k2.join("daemon.token"), "secret-token\n").unwrap();
    let r = crate::inbox::deliver_files(&p.ws, &[k2.join("daemon.token")], Some("t"), Some("agent"), Some("test"), None);
    assert!(r.is_err(), "{r:?}");
    let staged = k2.join("run/agent-reads/y/0/todo.md");
    fs::create_dir_all(staged.parent().unwrap()).unwrap();
    symlink(k2.join("daemon.token"), &staged).unwrap();
    let r = crate::inbox::deliver_files(&p.ws, &[staged], None, Some("agent"), Some("test"), None);
    assert!(r.is_err(), "{r:?}");
    // A staging folder that is itself a link.
    let other = p.home.path().join("elsewhere");
    fs::create_dir_all(other.join("0")).unwrap();
    fs::write(other.join("0/todo.md"), "secret-token\n").unwrap();
    symlink(&other, k2.join("run/agent-reads/z")).unwrap();
    let r = crate::inbox::deliver_files(&p.ws, &[k2.join("run/agent-reads/z/0/todo.md")], None, Some("agent"), Some("test"), None);
    assert!(r.is_err(), "{r:?}");
    assert!(p.holds("secret-token").is_empty());
}

// ── Windows, deliveries, staging, skills and onboarding ───────────────

/// Where the opened file can't say where it is (Windows), the name
/// is resolved first: a file of the workspace is still read, and a link
/// out of it is still refused.
#[test]
fn the_name_resolving_opener_reads_inside_and_refuses_a_link_out() {
    let p = Place::new("off");
    fs::write(&p.role, "Invoices\n").unwrap();
    assert_eq!(bytes_inside_by(&p.path(), &p.role, BODY_BYTES, open_by_name), Ok(Some(b"Invoices\n".to_vec())));
    let out = p.at("notes/outside.txt", "secret\n");
    p.link(&out);
    assert!(bytes_inside_by(&p.path(), &p.role, BODY_BYTES, open_by_name).is_err());
}

/// An attachment is never written through a linked inbox folder: a package's
/// own folder is one nothing else has the name of, in the workspace.
#[test]
fn a_delivery_never_writes_through_a_linked_inbox_folder() {
    let p = Place::new("sandboxed");
    let src = p.ws.join("report.bin");
    fs::write(&src, "attachment-bytes").unwrap();
    let dot = crate::workspace_dot_dir(p.path());
    let files = dot.join("inbox/evil.files").strip_prefix(&p.ws).unwrap().to_string_lossy().into_owned();
    let out = p.linked_dir(&files, "notes/keys");
    for (sources, id) in [(vec![src.clone()], "evil-2"), (vec![src.clone(), src.clone()], "evil-3")] {
        let made = crate::inbox::deliver_files(&p.ws, &sources, Some("evil"), Some("agent"), Some("test"), None).expect("under another name");
        assert_eq!((made.id.as_str(), made.sidecar_paths.len()), (id, sources.len()));
        for f in &made.sidecar_paths {
            assert_eq!(dunce::canonicalize(f).unwrap().parent().unwrap(), dunce::canonicalize(dot.join("inbox")).unwrap().join(format!("{id}.files")));
        }
    }
    assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
    // The inbox folder itself linked out.
    let _ = fs::remove_file(dot.join("inbox/evil.files"));
    let inbox = dot.join("inbox").strip_prefix(&p.ws).unwrap().to_string_lossy().into_owned();
    let _ = fs::remove_dir_all(dot.join("inbox"));
    let out2 = p.linked_dir(&inbox, "notes/inbox");
    let r = crate::inbox::deliver_files(&p.ws, std::slice::from_ref(&src), Some("plain"), Some("agent"), Some("test"), None);
    assert!(r.is_err(), "{r:?}");
    assert_eq!(fs::read_dir(&out2).unwrap().count(), 0);
}

/// The host's packs are read-only for a home that is a workspace,
/// whatever the letter case where names are one folder in any case.
#[test]
fn the_read_only_packs_hold_in_any_letter_case_where_the_system_folds_it() {
    fn names(v: &[&'static str]) -> Vec<&'static std::ffi::OsStr> {
        v.iter().map(|s| std::ffi::OsStr::new(*s)).collect()
    }
    assert!(read_only_part(&names(&["context", "catalog", "Packs", "x.md"]), true));
    assert!(read_only_part(&names(&["Context", "CATALOG", "packs. ", "x.md"]), true));
    assert!(read_only_part(&names(&["context", "catalog", "packs", "x.md"]), false));
    // Case-sensitive systems: another folder.
    assert!(!read_only_part(&names(&["context", "catalog", "Packs", "x.md"]), false));
    assert_eq!(FOLDS_CASE, cfg!(any(target_os = "macos", windows)));
}

/// In the staging folders, a hard link and a Postal envelope are not
/// read; a Postal message's file is.
#[test]
fn staging_refuses_a_hard_link_and_a_postal_envelope() {
    let p = Place::new("off");
    let k2 = crate::paths::k2_home();
    fs::create_dir_all(&k2).unwrap();
    fs::write(k2.join("daemon.token"), "secret-token\n").unwrap();
    let staged = k2.join("run/agent-reads/h/0/todo.md");
    fs::create_dir_all(staged.parent().unwrap()).unwrap();
    fs::hard_link(k2.join("daemon.token"), &staged).unwrap();
    let r = crate::inbox::deliver_files(&p.ws, &[staged], None, Some("agent"), Some("test"), None);
    assert!(r.is_err(), "{r:?}");
    let postal = crate::postal::files::inbound_root();
    fs::create_dir_all(postal.join("d1.files")).unwrap();
    fs::write(postal.join("d1.json"), "{\"secret\":\"secret-token\"}").unwrap();
    let r = crate::inbox::deliver_files(&p.ws, &[postal.join("d1.json")], Some("t"), Some("agent"), Some("test"), None);
    assert!(r.is_err(), "{r:?}");
    fs::write(postal.join("d1.files/message.md"), "# Hello\n\nfrom postal\n").unwrap();
    let r = crate::inbox::deliver_files(&p.ws, &[postal.join("d1.files/message.md")], None, Some("agent"), Some("test"), None);
    assert!(r.is_ok(), "{r:?}");
    assert!(p.holds("secret-token").is_empty());
}

/// A daemon folder set without a dot-folder name is still closed to
/// a delivery and to the work-item reader.
#[test]
fn a_daemon_folder_without_a_dot_name_is_still_closed() {
    let p = Place::new("off");
    let bare = p.home.path().join("k2-daemon-home");
    fs::create_dir_all(&bare).unwrap();
    fs::write(bare.join("daemon.token"), "secret-token\n").unwrap();
    let _k5 = crate::test_env::EnvVar::set("K5_HOME_OVERRIDE", &bare);
    let _k2 = crate::test_env::EnvVar::set("K2_HOME_OVERRIDE", &bare);
    assert_eq!(crate::paths::k2_home(), bare);
    let r = crate::inbox::deliver_files(&p.ws, &[bare.join("daemon.token")], Some("t"), Some("agent"), Some("test"), None);
    assert!(r.is_err(), "{r:?}");
    assert!(crate::workspace::work_item::safe_read_to_string(&bare.join("daemon.token")).is_err());
    assert!(p.holds("secret-token").is_empty());
}

/// A skill is neither made nor trashed through a linked skills folder.
#[test]
fn a_skill_is_neither_made_nor_trashed_through_a_linked_folder() {
    let p = Place::new("sandboxed");
    let dot = crate::workspace_dot_dir(p.path());
    let rel = dot.join("skills").strip_prefix(&p.ws).unwrap().to_string_lossy().into_owned();
    let out = p.linked_dir(&rel, "notes/skills");
    fs::create_dir_all(out.join("keep")).unwrap();
    fs::write(out.join("keep/SKILL.md"), "# Keep\n").unwrap();
    assert!(crate::skills::crud::create(&p.path(), "made", None).is_err());
    assert!(!out.join("made").exists());
    assert!(crate::skills::crud::remove(&p.path(), "keep").is_err());
    assert!(out.join("keep/SKILL.md").exists());
}

/// No folder is made outside through a linked context folder.
#[test]
fn a_roster_makes_no_folder_through_a_linked_context_folder() {
    let p = Place::new("sandboxed");
    let out = p.linked_dir(".k2/context", "notes/context");
    let _ = crate::workspace::context_layers::sync_connections_roster_file(&p.path());
    assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
}

/// A harness's copy of a skill is never put through a linked folder.
#[test]
fn a_harness_skill_link_is_never_put_through_a_linked_folder() {
    let p = Place::new("sandboxed");
    crate::workspace::onboarding::set_harness_fanout_enabled(&p.path(), true).expect("fan-out on");
    let out = p.linked_dir(".claude/skills", "notes/claude-skills");
    crate::skills::writer::write_skill_to_all_harnesses(&p.path(), "notes", "custom", 1, "Notes", "# Notes\n", false);
    assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
}

/// Onboarding's flags and a disabled CLAUDE.md never go through a
/// linked dot folder.
#[test]
fn onboarding_flags_and_a_disabled_claude_md_stay_in_the_workspace() {
    let p = Place::new("sandboxed");
    let dot = crate::workspace_dot_dir(p.path());
    let rel = dot.strip_prefix(&p.ws).unwrap().to_string_lossy().into_owned();
    let out = p.linked_dir(&rel, "notes/dot");
    assert!(crate::workspace::onboarding::skip_harness_management(&p.path()).is_err());
    assert!(crate::workspace::onboarding::set_harness_fanout_enabled(&p.path(), true).is_err());
    fs::write(p.ws.join("CLAUDE.md"), "mine\n").unwrap();
    assert!(crate::workspace::harness::disable_workspace_claude_md(p.path()).is_err());
    assert!(p.ws.join("CLAUDE.md").exists());
    assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
}

/// The filename migration renames nothing through a linked folder.
#[test]
fn the_filename_migration_renames_nothing_through_a_linked_folder() {
    let p = Place::new("sandboxed");
    let agents = crate::workspace::agent_identity::agents_dir(&p.path());
    let rel = agents.strip_prefix(&p.ws).unwrap().to_string_lossy().into_owned();
    let out = p.linked_dir(&rel, "notes/agents");
    fs::create_dir_all(out.join("x")).unwrap();
    fs::write(out.join("x/agent.md"), "outside\n").unwrap();
    crate::workspace::migrations::migrate_filenames_to_uppercase(&p.path());
    let names: Vec<String> = fs::read_dir(out.join("x")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names, vec!["agent.md".to_string()]);
}

/// A tray bundle is opened by the rule for its folder: one in the
/// daemon's own folder is refused.
#[test]
fn a_tray_bundle_in_the_daemons_folder_is_refused() {
    let p = Place::new("off");
    let k2 = crate::paths::k2_home();
    fs::create_dir_all(&k2).unwrap();
    let bundle = k2.join("b.tar.gz");
    {
        let gz = flate2::write::GzEncoder::new(fs::File::create(&bundle).unwrap(), flate2::Compression::default());
        let mut tb = tar::Builder::new(gz);
        let data = b"secret-bundle\n";
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        tb.append_data(&mut h, "files/x.md", &data[..]).unwrap();
        tb.into_inner().unwrap().finish().unwrap();
    }
    let r = crate::inbox::unpack_tray_bundle(&p.ws, &bundle, Some("t"), Some("agent"), Some("test"), None);
    assert!(r.is_err(), "{r:?}");
    assert!(p.holds("secret-bundle").is_empty());
}

/// An item moved in the inbox, or to `done` by its agent, stays in the
/// workspace: a folder that is a link out of it takes nothing, and a file
/// there stays as it is. A plain folder is made and takes it.
#[test]
fn a_moved_item_stays_in_the_workspace() {
    for fence in ["sandboxed", "fence"] {
        let p = Place::new(fence);
        p.role_here();
        let dot = crate::workspace_dot_dir(p.path());
        let in_ws = |d: &Path| d.strip_prefix(&p.ws).unwrap().to_string_lossy().into_owned();
        fs::create_dir_all(dot.join("inbox")).unwrap();
        fs::write(dot.join("inbox/NOTES.md"), "# Mine\n").unwrap();
        let out = p.linked_dir(&in_ws(&dot.join("inbox/away")), "notes/inbox");
        fs::write(out.join("NOTES.md"), "theirs").unwrap();
        assert!(crate::inbox::move_item(&p.ws, "NOTES", "away").is_err(), "{fence}");
        assert_eq!(fs::read_to_string(out.join("NOTES.md")).unwrap(), "theirs");
        let at = crate::inbox::move_item(&p.ws, "NOTES", "projects").expect("a plain folder");
        assert_eq!(fs::read_to_string(at).unwrap(), "# Mine\n");

        let work = |f: &str| crate::workspace::scheduler::agent_work_dir(&p.path(), "billing", f);
        fs::create_dir_all(work("active")).unwrap();
        fs::write(work("active").join("task"), "mine\n").unwrap();
        let out = p.linked_dir(&in_ws(&work("done")), "notes/done");
        fs::write(out.join("task"), "theirs").unwrap();
        let done = || crate::workspace::reviews::agent_complete(p.path(), "billing".into(), "task".into());
        assert!(done().is_err(), "{fence}");
        assert_eq!(fs::read_to_string(out.join("task")).unwrap(), "theirs");
        fs::remove_file(work("done")).unwrap();
        done().expect("a plain folder");
        assert_eq!(fs::read_to_string(work("done").join("task")).unwrap(), "mine\n");
    }
}

/// The lock of a running agent is a file in the workspace's own folder: a
/// link at its name is replaced by it, and a work folder that is a link out
/// of the workspace gets none.
#[test]
fn an_agents_lock_stays_in_the_workspace() {
    for fence in ["sandboxed", "fence"] {
        let p = Place::new(fence);
        p.role_here();
        let work = crate::workspace::scheduler::agent_work_dir(&p.path(), "billing", "");
        let rel = work.strip_prefix(&p.ws).unwrap().to_string_lossy().into_owned();
        let lock = || crate::workspace::session::k2_agents_lock(p.path(), "billing".into(), None, None);
        let unlock = || crate::workspace::session::k2_agents_unlock(p.path(), "billing".into());
        let other = p.linked_file(&format!("{rel}/.lock"), "notes/other.txt", "theirs");
        lock().expect("locked");
        assert_eq!(fs::read_to_string(&other).unwrap(), "theirs", "{fence}");
        assert!(fs::symlink_metadata(work.join(".lock")).unwrap().is_file());
        unlock().expect("unlocked");
        assert!(fs::symlink_metadata(work.join(".lock")).is_err());

        let out = p.linked_dir(&rel, "notes/work");
        assert!(lock().is_err(), "{fence}");
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
        fs::write(out.join(".lock"), "theirs").unwrap();
        assert!(unlock().is_err(), "{fence}");
        assert_eq!(fs::read_to_string(out.join(".lock")).unwrap(), "theirs");
    }
}

/// Rejecting a review, deleting an inbox item and deleting an agent take
/// away only what is in the workspace: nothing goes from a folder that is a
/// link out of it.
#[test]
fn a_delete_takes_nothing_through_a_linked_folder() {
    for fence in ["sandboxed", "fence"] {
        let p = Place::new(fence);
        let dot = crate::workspace_dot_dir(p.path());
        let in_ws = |d: &Path| d.strip_prefix(&p.ws).unwrap().to_string_lossy().into_owned();

        let skills = p.linked_dir(&in_ws(&dot.join("skills")), "notes/skills");
        fs::create_dir_all(skills.join("helper")).unwrap();
        fs::write(skills.join("helper/AGENT.md"), "theirs").unwrap();
        assert!(crate::workspace::agent::delete_inner(&p.path(), "helper", true).is_err(), "{fence}");
        assert_eq!(fs::read_to_string(skills.join("helper/AGENT.md")).unwrap(), "theirs");

        let inbox = p.linked_dir(&in_ws(&dot.join("inbox/away")), "notes/inbox");
        fs::write(inbox.join("NOTES.md"), "theirs").unwrap();
        assert!(crate::inbox::delete(&p.ws, "NOTES").is_err(), "{fence}");
        assert_eq!(fs::read_to_string(inbox.join("NOTES.md")).unwrap(), "theirs");

        p.role_here();
        let work = |f: &str| crate::workspace::scheduler::agent_work_dir(&p.path(), "billing", f);
        let reject = || crate::workspace::reviews::review_reject(p.path(), "billing".into(), None, "ada");
        let done = p.linked_dir(&in_ws(&work("done")), "notes/done");
        fs::write(done.join("plan.md"), "theirs").unwrap();
        reject().expect("nothing of its own to take back");
        assert_eq!(fs::read_to_string(done.join("plan.md")).unwrap(), "theirs", "{fence}");
        assert!(p.holds("theirs").is_empty(), "nor read into the workspace");
        // Its own finished item goes back to the inbox.
        fs::remove_file(work("done")).unwrap();
        fs::create_dir_all(work("done")).unwrap();
        fs::write(work("done").join("task.md"), "---\ntitle: Task\n---\n\nmine\n").unwrap();
        reject().expect("rejected");
        assert!(!work("done").join("task.md").exists() && work("inbox").join("task.md").exists());
    }
}

/// Approving a review takes finished items from the workspace only.
#[test]
fn an_approved_review_takes_nothing_through_a_linked_folder() {
    use crate::git_fixture::git;
    let p = Place::new("fence");
    p.role_here();
    let work = |f: &str| crate::workspace::scheduler::agent_work_dir(&p.path(), "billing", f);
    git(&p.ws, &["init", "-q"]);
    fs::write(p.ws.join("a.txt"), "one\n").unwrap();
    git(&p.ws, &["add", "a.txt"]);
    git(&p.ws, &["commit", "-q", "-m", "init"]);
    let approve = |task: &str| {
        let branch = format!("agent/helper/{task}");
        git(&p.ws, &["checkout", "-q", "-b", &branch]);
        fs::write(p.ws.join(task), "work\n").unwrap();
        git(&p.ws, &["add", task]);
        git(&p.ws, &["commit", "-q", "-m", task]);
        git(&p.ws, &["checkout", "-q", "main"]);
        crate::workspace::reviews::review_approve(p.path(), branch, "billing".into()).expect("approved");
        assert!(p.ws.join(task).is_file(), "{task} is merged");
    };
    let done = work("done").strip_prefix(&p.ws).unwrap().to_string_lossy().into_owned();
    let out = p.linked_dir(&done, "notes/done");
    fs::write(out.join("plan.md"), "theirs").unwrap();
    approve("first");
    assert_eq!(fs::read_to_string(out.join("plan.md")).unwrap(), "theirs");
    fs::remove_file(work("done")).unwrap();
    fs::create_dir_all(work("done")).unwrap();
    fs::write(work("done").join("task.md"), "mine\n").unwrap();
    approve("second");
    assert!(!work("done").join("task.md").exists(), "its own finished item is taken");
}


/// Old role backups are pruned from the workspace's own folder only.
#[test]
fn old_backups_are_pruned_only_in_the_workspace() {
    use crate::workspace::agent::cleanup_agent_backups;
    let p = Place::new("sandboxed");
    let out = p.linked_dir(".k2/backups/agent", "notes/backups");
    let own = p.ws.join(".k2/backups/own");
    fs::create_dir_all(&own).unwrap();
    for d in [&out, &own] {
        for n in ["agent-1.md", "agent-2.md", "agent-3.md"] {
            fs::write(d.join(n), "x").unwrap();
        }
    }
    cleanup_agent_backups(&p.path(), &p.ws.join(".k2/backups/agent"), 1);
    cleanup_agent_backups(&p.path(), &own, 1);
    assert_eq!(fs::read_dir(&out).unwrap().count(), 3);
    assert_eq!(fs::read_dir(&own).unwrap().count(), 1);
}






/// A folder still to be made is checked by its name however it is written:
/// one that would be, or hold, a credential folder isn't made.
#[test]
fn no_folder_is_made_where_a_credential_folder_goes() {
    let home = TempHome::new();
    let at = fs::canonicalize(home.path()).unwrap();
    let path = at.to_string_lossy().into_owned();
    let mut names = vec![".config", ".config/gh", ".ssh"];
    if cfg!(target_os = "macos") {
        names.extend([".CONFIG", ".Config/GH", ".SSH"]);
    }
    for n in names {
        assert!(make_dir(&path, &at.join(n)).is_err(), "{n}");
        assert!(!at.join(n).exists(), "{n}");
    }
    make_dir(&path, &at.join("docs/new")).expect("an ordinary folder");
}

// ── a folder kept elsewhere ───────────────────────────────────────────

/// A workspace is held once a sandboxed session has started in it, also
/// after the session is gone.
#[test]
fn a_sandboxed_session_is_remembered() {
    let p = Place::new("off");
    assert!(!held(&p.path()));
    note_sandboxed(Path::new("/somewhere/else")).expect("no workspace there");
    assert!(!held(&p.path()));
    // A folder that is there, as a session's is.
    fs::create_dir_all(p.ws.join("sub")).unwrap();
    note_sandboxed(&p.ws.join("sub")).expect("noted");
    assert!(held(&p.path()));
    assert!(held(&p.ws.join("sub").to_string_lossy()), "and so is a folder in it");
    let set: Option<String> =
        crate::db::shared().lock().query_row("SELECT sandbox_fs_mode FROM projects WHERE id = 'billing'", [], |r| r.get(0)).unwrap();
    assert_eq!(set, None, "no setting of a person's changes");
    drop(p);
    for mode in ["sandboxed", "fence"] {
        assert!(held(&Place::new(mode).path()), "{mode}");
    }
}

/// A rejected review puts its items in the workspace's own inbox: the text
/// of a file outside isn't copied into it, no folder is made through a link,
/// and an item leaves `done` only once it is in the inbox.
#[test]
fn a_rejected_review_moves_only_the_workspaces_own_items() {
    for fence in ["sandboxed", "fence"] {
        let p = Place::new(fence);
        p.role_here();
        let work = |f: &str| crate::workspace::scheduler::agent_work_dir(&p.path(), "billing", f);
        let reject = || crate::workspace::reviews::review_reject(p.path(), "billing".into(), Some("why".into()), "ada");
        fs::create_dir_all(work("done")).unwrap();
        symlink(p.at("notes/theirs.md", "theirs\n"), work("done").join("shared.md")).unwrap();
        fs::write(work("done").join("task.md"), "---\ntitle: Task\n---\n\nmine\n").unwrap();
        // An inbox that leads out: refused before anything is taken.
        let out = p.home.path().join("notes/inbox");
        fs::create_dir_all(&out).unwrap();
        symlink(&out, work("inbox")).unwrap();
        assert!(reject().is_err(), "{fence}");
        let ask = || crate::workspace::reviews::review_request_changes(p.path(), "billing".into(), "more".into(), "ada");
        assert!(ask().is_err(), "{fence}");
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0, "{fence}");
        assert!(work("done").join("task.md").exists());

        fs::remove_file(work("inbox")).unwrap();
        // A folder in the way of the item: it stays where it was.
        fs::create_dir_all(work("inbox").join("task.md")).unwrap();
        reject().expect("rejected");
        assert!(work("done").join("task.md").exists(), "{fence}: not taken away before it is written");
        fs::remove_dir(work("inbox").join("task.md")).unwrap();
        reject().expect("rejected");
        assert!(!work("done").join("task.md").exists() && work("inbox").join("task.md").exists());
        assert!(p.holds("theirs").is_empty(), "{fence}: {:?}", p.holds("theirs"));
        assert_eq!(fs::read_to_string(p.home.path().join("notes/theirs.md")).unwrap(), "theirs\n");
        ask().expect("a feedback file");
    }
}

/// A sidecar's brief goes in the workspace's own folder, and a link at the
/// brief's or the ignore file's name is never written through.
#[test]
fn a_brief_is_written_only_in_the_workspace() {
    use std::os::unix::fs::PermissionsExt;
    let p = Place::new("sandboxed");
    let dir = p.ws.join(".k2/sidecars");
    let out = p.home.path().join("notes/sidecars");
    fs::create_dir_all(&out).unwrap();
    symlink(&out, &dir).unwrap();
    assert!(crate::sidecar::write_brief(&p.ws, "a", "mine").is_err(), "a folder that leads out");
    fs::remove_file(&dir).unwrap();
    fs::create_dir_all(&dir).unwrap();
    symlink(&out, dir.join("a")).unwrap();
    assert!(crate::sidecar::write_brief(&p.ws, "a", "mine").is_err(), "its own folder leads out");
    symlink(out.join("ignore"), dir.join(".gitignore")).unwrap();
    fs::create_dir_all(dir.join("b")).unwrap();
    symlink(out.join("brief"), dir.join("b/BRIEF.md")).unwrap();
    let _ = crate::sidecar::write_brief(&p.ws, "b", "mine");
    assert_eq!(fs::read_dir(&out).unwrap().count(), 0, "nothing written outside");
    crate::sidecar::write_brief(&p.ws, "c", "mine").expect("written");
    let made = dir.join("c/BRIEF.md");
    assert_eq!(fs::read_to_string(&made).unwrap(), "mine");
    assert_eq!(fs::metadata(&made).unwrap().permissions().mode() & 0o777, 0o600);
}

/// A home folder that is the workspace: its own files in the product's
/// folder are written and moved as in any workspace, and what the product
/// keeps there (`agents`) isn't an agent of it to delete, under the name of
/// the folder in use and under the one the workspace keeps its files in.
#[test]
fn a_home_workspace_never_deletes_the_products_own_folders() {
    let home = TempHome::new();
    let used = crate::paths::k2_home();
    let at = fs::canonicalize(home.path()).unwrap();
    let path = at.to_string_lossy().into_owned();
    let dot = crate::workspace_dot_dir(&at);
    let folders = [at.join(used.file_name().unwrap()), dot.clone()];
    for f in &folders {
        fs::create_dir_all(f.join("agents/billing/tmp")).unwrap();
        fs::write(f.join("agents/billing/AGENT.md"), "theirs\n").unwrap();
    }
    for f in &folders {
        let no = own_dir(&path, &f.join("agents/billing")).expect_err("the product's");
        assert!(no.contains("own folder"), "{no}");
    }
    let no = crate::workspace::agent::delete_inner(&path, "billing", true).expect_err("no agent of it");
    assert!(no.contains("own folder"), "{no}");
    for f in &folders {
        assert_eq!(fs::read_to_string(f.join("agents/billing/AGENT.md")).unwrap(), "theirs\n");
        assert!(f.join("agents/billing/tmp").is_dir());
    }

    fs::create_dir_all(dot.join("skills/helper")).unwrap();
    own_dir(&path, &dot.join("skills/helper")).expect("a skill of its own");
    crate::sidecar::write_brief(&at, "gardens", "Do it.\n").expect("a brief");
    assert_eq!(fs::read_to_string(dot.join("sidecars/gardens/BRIEF.md")).unwrap(), "Do it.\n");
    fs::write(at.join("CLAUDE.md"), "mine\n").unwrap();
    crate::workspace::harness::disable_workspace_claude_md(path.clone()).expect("moved");
    assert!(!at.join("CLAUDE.md").exists());
    assert_eq!(fs::read_to_string(dot.join("CLAUDE.md.disabled")).unwrap(), "mine\n");
}

/// Everything K2 does in a workspace's dot folder and its inbox, for the
/// layouts below: which of it worked.
fn a_day_in(p: &Place) -> Vec<(&'static str, bool)> {
    let path = p.path();
    let dot = crate::workspace_dot_dir(p.path());
    let work = |f: &str| crate::workspace::scheduler::agent_work_dir(&path, "billing", f);
    let said = |r: Result<PathBuf, String>| r.map(|at| fs::read_to_string(at).is_ok_and(|t| t.contains("mine"))).unwrap_or(false);
    let inbox = |id: &str| -> bool {
        let _ = make_dir(&path, &dot.join("inbox"));
        write(&path, &dot.join("inbox").join(format!("{id}.md")), "# Item\n\nmine\n").is_ok()
    };
    let mut did = vec![
        ("role written", write(&path, &p.role, "---\nname: billing\ntype: custom\n---\n\nmine\n").is_ok()),
        ("role read", p.body().is_ok_and(|t| t.is_some_and(|t| t.contains("mine")))),
        ("skill made", crate::skills::crud::create(&path, "helper", None).is_ok()),
        ("skill read", crate::skills::crud::profile(&path, "helper").is_ok()),
        ("skill deleted", crate::skills::crud::remove(&path, "helper").is_ok()),
        ("item made", inbox("ONE")),
        ("item moved", said(crate::inbox::move_item(&p.ws, "ONE", "later"))),
        ("item deleted", crate::inbox::delete(&p.ws, "ONE").is_ok()),
        ("brief", crate::sidecar::write_brief(&p.ws, "side", "mine").is_ok()),
    ];
    let task = write(&path, &work("active").join("task.md"), "---\ntitle: Task\n---\n\nmine\n").is_ok();
    did.push(("item completed", task && crate::workspace::reviews::agent_complete(path.clone(), "billing".into(), "task.md".into()).is_ok()));
    let back = crate::workspace::reviews::review_reject(path.clone(), "billing".into(), Some("why".into()), "ada").is_ok();
    did.push(("review rejected", back && work("inbox").join("task.md").exists() && !work("done").join("task.md").exists()));
    // Every skill and AGENTS.md written again, as at a start.
    let _ = fs::remove_file(dot.join("AGENTS.md"));
    let _ = crate::workspace::skill_regen::regenerate_workspace_skill(path.clone());
    did.push(("skills regenerated", dot.join("AGENTS.md").is_file()));
    let locked = crate::workspace::session::k2_agents_lock(path.clone(), "billing".into(), None, None).is_ok();
    did.push(("locked", locked));
    did.push(("unlocked", locked && crate::workspace::session::k2_agents_unlock(path, "billing".into()).is_ok()));
    did
}

/// A person keeps `.k2` in a synced folder or on another disk, and links it
/// into the workspace: K2 works there as in any other, unless the workspace
/// is held to its folder. Then nothing is read or written there.
#[test]
fn a_workspace_with_its_dot_folder_elsewhere_works_unless_it_is_held() {
    let plain = a_day_in(&Place::new("off"));
    assert!(plain.iter().all(|(_, ok)| *ok), "{plain:?}");
    for (mode, works) in [("off", true), ("sandboxed", false), ("fence", false)] {
        let p = Place::new(mode);
        fs::remove_dir_all(p.ws.join(".k2")).unwrap();
        let out = p.linked_dir(".k2", "sync/billing");
        fs::create_dir_all(out.join("agent")).unwrap();
        let did = a_day_in(&p);
        assert!(did.iter().all(|(_, ok)| *ok == works), "{mode}: {did:?}");
        assert!(fs::symlink_metadata(p.ws.join(".k2")).unwrap().file_type().is_symlink(), "{mode}: the link stays");
        if works {
            assert!(fs::read_to_string(out.join("agent/ROLE.md")).unwrap().contains("mine"));
            assert!(out.join("sidecars/side/BRIEF.md").is_file());
        } else {
            assert_eq!(fs::read_dir(out.join("agent")).unwrap().count(), 0, "{mode}");
            assert_eq!(fs::read_dir(&out).unwrap().count(), 1, "{mode}: nothing made there");
        }
    }
}

/// The same with `.k2/inbox` alone elsewhere.
#[test]
fn a_workspace_with_its_inbox_elsewhere_works_unless_it_is_held() {
    let items = ["item made", "item moved", "item deleted"];
    for (mode, works) in [("off", true), ("sandboxed", false), ("fence", false)] {
        let p = Place::new(mode);
        let out = p.linked_dir(".k2/inbox", "sync/inbox");
        let did = a_day_in(&p);
        assert!(did.iter().all(|(what, ok)| *ok == (works || !items.contains(what))), "{mode}: {did:?}");
        assert!(out.is_dir() && fs::symlink_metadata(p.ws.join(".k2/inbox")).unwrap().file_type().is_symlink(), "{mode}");
        if !works {
            assert_eq!(fs::read_dir(&out).unwrap().count(), 0, "{mode}");
        }
    }
}

/// Elsewhere is never the product's own folder, a credential folder or a
/// workspace that is held; a link to nothing is said.
#[test]
fn a_dot_folder_elsewhere_is_in_no_closed_place() {
    for to in [".k2/x", ".k5/x", ".ssh/x", ".config/gh/x", "fenced/.k2", "boxed/sub"] {
        let p = Place::new("off");
        for (id, mode, boxed) in [("fenced", "fence", None), ("boxed", "off", Some("overlay"))] {
            fs::create_dir_all(p.home.path().join(id)).unwrap();
            crate::db::shared()
                .lock()
                .execute(
                    "INSERT INTO projects (id, path, name, handle, isolation_mode, sandbox_fs_mode) VALUES (?1, ?2, ?1, ?1, ?3, ?4)",
                    rusqlite::params![id, p.home.path().join(id).to_string_lossy(), mode, boxed],
                )
                .unwrap();
        }
        fs::remove_dir_all(p.ws.join(".k2")).unwrap();
        let out = p.linked_dir(".k2", to);
        fs::create_dir_all(out.join("agent")).unwrap();
        assert!(a_day_in(&p).iter().all(|(_, ok)| !*ok), "{to}: {:?}", a_day_in(&p));
        assert_eq!(fs::read_dir(out.join("agent")).unwrap().count(), 0, "{to}");
    }
    let p = Place::new("off");
    fs::remove_dir_all(p.ws.join(".k2")).unwrap();
    symlink(p.home.path().join("unplugged/billing"), p.ws.join(".k2")).unwrap();
    let e = write(&p.path(), &p.role, "mine").expect_err("a link to nothing");
    assert!(e.contains("is a link or not a folder"), "{e}");
    assert!(!p.home.path().join("unplugged").exists());
}

/// The wiki's index lists every note, with the title and tags of one behind a
/// link: in the workspace always, outside it (a vault kept elsewhere) only
/// where the workspace has no fence. Behind a fence a note outside has its
/// file name and nothing else, and a folder outside isn't gone into. A folder
/// with two names is listed once, under its own; a note that isn't text has
/// its file name.
#[test]
fn the_wiki_index_takes_a_notes_text_only_from_where_it_may() {
    for fence in ["off", "fence"] {
        let p = Place::new(fence);
        let wiki = p.ws.join(".k2/wiki");
        fs::create_dir_all(wiki.join("real")).unwrap();
        fs::create_dir_all(p.ws.join("docs/more")).unwrap();
        let note = |t: &str| format!("---\ntitle: {t}\ntags: [tag-{t}]\naliases: [also-{t}]\n---\nSee [[to-{t}]].\n");
        fs::write(wiki.join("Home.md"), note("mine")).unwrap();
        fs::write(p.ws.join("docs/in.md"), note("inside")).unwrap();
        fs::write(p.ws.join("docs/more/deep.md"), note("deep")).unwrap();
        symlink(p.ws.join("docs/in.md"), wiki.join("In.md")).unwrap();
        symlink(p.ws.join("docs/more"), wiki.join("more")).unwrap();
        symlink(&wiki, p.ws.join("docs/more/back")).unwrap();
        fs::write(wiki.join("real/R.md"), note("real")).unwrap();
        symlink(wiki.join("real"), wiki.join("again")).unwrap();
        fs::write(wiki.join("Bytes.md"), [0xffu8, 0xfe, 0]).unwrap();
        symlink(p.at("notes/out.md", &note("outside")), wiki.join("Out.md")).unwrap();
        p.at("vault/theirs.md", &note("shared"));
        symlink(p.home.path().join("vault"), wiki.join("vault")).unwrap();
        // Never K2's own folder, fence or not.
        fs::create_dir_all(crate::paths::k2_home().join("x")).unwrap();
        fs::write(crate::paths::k2_home().join("x/Secret.md"), note("closed")).unwrap();
        symlink(crate::paths::k2_home().join("x"), wiki.join("own")).unwrap();
        symlink(crate::paths::k2_home().join("x/Secret.md"), wiki.join("Linked.md")).unwrap();

        let idx = crate::wiki::build_index(&p.ws).expect("the index");
        let title = |id: &str| idx.nodes.iter().find(|n| n.id == id).map(|n| n.title.clone());
        let (out, vault) = if fence == "off" { ("outside", Some("shared")) } else { ("Out", None) };
        for (id, want) in [
            ("Home.md", Some("mine")), ("In.md", Some("inside")), ("more/deep.md", Some("deep")), ("real/R.md", Some("real")),
            ("Bytes.md", Some("Bytes")), ("Linked.md", Some("Linked")), ("Out.md", Some(out)), ("vault/theirs.md", vault),
        ] {
            assert_eq!(title(id).as_deref(), want, "{fence} {id}");
        }
        assert_eq!(idx.note_count, if fence == "off" { 8 } else { 7 }, "{fence}: {:?}", idx.nodes.iter().map(|n| &n.id).collect::<Vec<_>>());
        let all = format!("{idx:?}");
        assert!(!all.contains("closed") && !all.contains("Secret"), "{fence}: {all}");
        assert!(all.contains("tag-inside") && all.contains("to-deep"), "{fence}: {all}");
        for text in ["outside", "tag-shared", "also-shared", "to-shared"] {
            assert_eq!(all.contains(text), fence == "off", "{fence} {text}: {all}");
        }
    }
}

/// Folders that link to each other over and over are each walked once, and a
/// home workspace's wiki doesn't list the product's own folder.
#[test]
fn a_wiki_of_links_to_folders_is_walked_once() {
    let home = TempHome::new();
    let used = crate::paths::k2_home();
    let ws = fs::canonicalize(home.path()).unwrap();
    let wiki = ws.join(".k2/wiki");
    fs::create_dir_all(&wiki).unwrap();
    for n in 0..24 {
        let d = ws.join(format!("docs/{n}"));
        fs::create_dir_all(&d).unwrap();
        for name in ["a", "b"] {
            symlink(ws.join(format!("docs/{}", n + 1)), d.join(name)).unwrap();
        }
    }
    fs::create_dir_all(ws.join("docs/24")).unwrap();
    fs::write(ws.join("docs/24/End.md"), "# End\n").unwrap();
    symlink(ws.join("docs/0"), wiki.join("chain")).unwrap();
    fs::create_dir_all(used.join("agents/other")).unwrap();
    fs::write(used.join("agents/other/Theirs.md"), "x").unwrap();
    symlink(&used, wiki.join("up")).unwrap();
    let idx = crate::wiki::build_index(&ws).expect("the index");
    assert_eq!(idx.nodes.iter().filter(|n| n.exists).count(), 1, "{:?}", idx.nodes.iter().map(|n| &n.id).collect::<Vec<_>>());
    assert!(idx.nodes[0].id.ends_with("End.md"));
}

/// Where the home folder is the workspace, the files of the product's own
/// folder and the credential folders can't be attached, and one attached
/// under a name that leads there since is gone; the workspace's own files
/// there can.
#[test]
fn a_home_workspace_attaches_only_its_own_files() {
    use crate::overlay::attachments::{resolve_now, snapshot_all, AttachmentRequest};
    let home = TempHome::new();
    let ws = fs::canonicalize(home.path()).unwrap();
    let used = crate::paths::k2_home();
    // The product's folder in use, and the one the workspace's files go in.
    let name = |d: PathBuf| d.file_name().unwrap().to_string_lossy().into_owned();
    let dots = [name(used.clone()), name(crate::workspace_dot_dir(&ws))];
    let (own, theirs) = (["wiki/Home.md", "downloads/plan.pdf", "downloads/projects/g1/b.png"], ["state.db", "k2.db", "vault/items", "daemon.token", "exports/jobs/x/out", "agents/a/notes.md"]);
    let put = |f: PathBuf, text: &str| {
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, text).unwrap();
    };
    for dot in &dots {
        own.iter().for_each(|n| put(ws.join(dot).join(n), "Mine\n"));
        theirs.iter().for_each(|n| put(ws.join(dot).join(n), "theirs"));
    }
    put(ws.join(".config/gh/config.yml"), "theirs");
    put(ws.join("notes.md"), "Mine\n");
    symlink(used.join("state.db"), ws.join("linked.db")).unwrap();
    let ask = |rel: &str| snapshot_all(&ws, Some(&ws), &[AttachmentRequest { path: rel.into(), line: None, line_end: None }]);
    for rel in dots.iter().flat_map(|dot| theirs.map(|n| format!("{dot}/{n}"))) {
        assert!(ask(&rel).is_err(), "{rel}");
    }
    for rel in ["linked.db", ".config/gh/config.yml"] {
        assert!(ask(rel).is_err(), "{rel}");
    }
    for rel in dots.iter().flat_map(|dot| own.map(|n| format!("{dot}/{n}"))).chain(["notes.md".into()]) {
        let att = ask(&rel).unwrap_or_else(|e| panic!("{rel}: {e:?}")).remove(0);
        assert!(resolve_now(&ws, &att).is_some(), "{rel}: opened from the message");
    }
    let att = ask("notes.md").unwrap().remove(0);
    assert!(resolve_now(&ws, &att).is_some());
    fs::remove_file(ws.join("notes.md")).unwrap();
    symlink(used.join("state.db"), ws.join("notes.md")).unwrap();
    assert_eq!(resolve_now(&ws, &att), None);
}

/// Where a link may lead has four limits, each on its own, for a file (by
/// [`open_linked`], to read and to edit) and for a folder on the way.
#[test]
fn a_link_leads_only_within_the_four_limits() {
    let p = Place::new("off");
    for (id, mode, boxed) in [("fenced", "fence", None), ("boxed", "off", Some("overlay")), ("open", "off", None)] {
        p.at(&format!("{id}/sub/x.env"), "theirs");
        crate::db::shared()
            .lock()
            .execute(
                "INSERT INTO projects (id, path, name, handle, isolation_mode, sandbox_fs_mode) VALUES (?1, ?2, ?1, ?1, ?3, ?4)",
                rusqlite::params![id, p.home.path().join(id).to_string_lossy(), mode, boxed],
            )
            .unwrap();
    }
    p.at("shared/x.env", "shared");
    let token = p.at(".ssh/x.env", "key");
    let own = p.at(".k2/x.env", "token");
    let used = crate::paths::k2_home().join("x.env");
    fs::write(&used, "token").unwrap();
    let (file, folder) = (p.ws.join("x.env"), p.ws.join("sub"));
    let said = |to: &Path| -> [bool; 4] {
        for l in [&file, &folder] {
            let _ = fs::remove_file(l);
        }
        symlink(to, &file).unwrap();
        symlink(to.parent().unwrap(), &folder).unwrap();
        let real = fs::canonicalize(to).unwrap();
        [
            open_linked(&p.path(), &file).is_ok_and(|f| f.is_some()),
            open_linked_to_edit(&p.path(), &real).is_ok_and(|f| f.is_some()),
            may_follow(&p.path(), &real, true).is_ok(),
            write(&p.path(), &folder.join("made"), "x").is_ok(),
        ]
    };
    let at = |rel: &str| p.home.path().join(rel);
    let (yes, no) = ([true; 4], [false; 4]);
    assert_eq!(said(&at("shared/x.env")), yes, "a file kept elsewhere");
    assert_eq!(said(&at("open/sub/x.env")), yes, "in a workspace that isn't held");
    assert_eq!(said(&token), no, "a credential folder");
    assert_eq!(said(&own), no, "the product's own folder");
    assert_eq!(said(&used), no, "the one in use");
    assert_eq!(said(&at("fenced/sub/x.env")), no, "a fenced workspace");
    assert_eq!(said(&at("boxed/sub/x.env")), no, "one with sandboxed sessions");
    // One nested in this workspace is another's too.
    let inner = p.at("agents/billing/inner/x.env", "theirs");
    crate::db::shared()
        .lock()
        .execute(
            "INSERT INTO projects (id, path, name, handle, isolation_mode) VALUES ('inner', ?1, 'inner', 'inner', 'fence')",
            [inner.parent().unwrap().to_string_lossy()],
        )
        .unwrap();
    assert_eq!(said(&inner), no, "a held workspace inside this one");
    // Somebody who gets no more than the workspaces.
    crate::terminal::write_floor::with_acting(Some("mo".into()), || {
        assert!(held(&p.path()));
        assert_eq!(said(&at("shared/x.env")), no, "a login below Admin");
    });
    let guest = crate::terminal::write_floor::Credential::of(&format!("{}x", crate::skin::SKIN_KEY_PREFIX));
    crate::terminal::write_floor::with_credential(Some(guest), || {
        assert!(held(&p.path()));
        assert_eq!(said(&at("shared/x.env")), no, "an App's guest");
    });
    // A second name, whatever it is a name for.
    fs::remove_file(&file).unwrap();
    for f in [&token, &at("shared/x.env")] {
        fs::hard_link(f, &file).unwrap();
        assert!(open_linked(&p.path(), &file).is_err() && open_linked_to_edit(&p.path(), &fs::canonicalize(&file).unwrap()).is_err(), "{}", f.display());
        fs::remove_file(&file).unwrap();
    }
    // Nothing there; a pipe is never waited on; an edit doesn't cut.
    assert!(open_linked(&p.path(), &file).unwrap().is_none() && open_linked_to_edit(&p.path(), &file).unwrap().is_none());
    let c = std::ffi::CString::new(file.to_string_lossy().as_bytes()).unwrap();
    // SAFETY: a NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    assert!(open_linked(&p.path(), &file).is_err() && open_linked_to_edit(&p.path(), &file).is_err());
    assert_eq!(fs::read_to_string(at("shared/x.env")).unwrap(), "shared");
}

/// A workspace that has had sandboxed sessions counts as fenced on both
/// sides of a shared .md file: it reads none outside, and none of its own is
/// read elsewhere.
#[test]
fn a_shared_md_stays_in_a_workspace_with_sandboxed_sessions() {
    let p = Place::new("sandboxed");
    p.link(&p.at("notes/shared-role.md", "Shared\n"));
    assert!(p.body().is_err());
    drop(p);
    let p = Place::new("off");
    let boxed = other_workspace(&p, "boxed", "off");
    crate::db::shared().lock().execute("UPDATE projects SET sandbox_fs_mode = 'overlay' WHERE id = 'boxed'", []).unwrap();
    p.link(&boxed.join("docs/notes.md"));
    assert!(p.body().is_err());
    crate::db::shared().lock().execute("UPDATE projects SET sandbox_fs_mode = NULL WHERE id = 'boxed'", []).unwrap();
    assert_eq!(p.body(), Ok(Some("Their notes\n".into())));
}

/// The wiki's index goes into no held workspace and no other workspace's own
/// folder, and an App's guest or a login below Admin gets only what is in the
/// workspace.
#[test]
fn the_wiki_index_goes_into_no_other_workspace_that_keeps_to_itself() {
    let p = Place::new("off");
    let wiki = p.ws.join(".k2/wiki");
    fs::create_dir_all(&wiki).unwrap();
    for (id, mode) in [("fenced", "fence"), ("open", "off")] {
        let ws = other_workspace(&p, id, mode);
        fs::create_dir_all(ws.join(".k2/wiki")).unwrap();
        for (f, name) in [("docs/D.md", "docs"), (".k2/wiki/W.md", "own")] {
            fs::write(ws.join(f), format!("---\ntitle: {id}-{name}\n---\n")).unwrap();
        }
        symlink(ws.join("docs"), wiki.join(format!("{id}-docs"))).unwrap();
        symlink(ws.join(".k2/wiki"), wiki.join(format!("{id}-wiki"))).unwrap();
        symlink(ws.join(".k2/wiki/W.md"), wiki.join(format!("{id}.md"))).unwrap();
    }
    p.at("vault/V.md", "---\ntitle: vault\n---\n");
    symlink(p.home.path().join("vault"), wiki.join("vault")).unwrap();
    let titles = || {
        let mut t: Vec<String> = crate::wiki::build_index(&p.ws).expect("the index").nodes.into_iter().map(|n| n.title).collect();
        t.sort();
        t
    };
    assert_eq!(titles(), ["fenced", "notes", "open", "open-docs", "vault"]);
    crate::terminal::write_floor::with_acting(Some("mo".into()), || assert_eq!(titles(), ["fenced", "open"]));
}

/// A login below Admin starts the agent of a workspace whose `.k2` is kept
/// elsewhere: the agent gets its role and the project's text like when its
/// owner starts it, whether AGENTS.md is there already or not.
#[test]
fn an_agent_started_by_a_login_below_admin_has_its_role() {
    let started = |owner_first: bool| {
        let p = Place::new("off");
        fs::remove_dir_all(p.ws.join(".k2")).unwrap();
        let out = p.linked_dir(".k2", "sync/billing");
        fs::create_dir_all(out.join("agent")).unwrap();
        fs::write(out.join("agent/ROLE.md"), "---\nname: billing\ntype: custom\n---\n\ntext-of-the-role\n").unwrap();
        fs::write(out.join("PROJECT.md"), "# Project\n\ntext-of-the-project\n").unwrap();
        if owner_first {
            crate::workspace::skill_regen::ensure_agents_md_if_missing(&p.path());
        }
        crate::terminal::write_floor::with_acting(Some("mo".into()), || {
            assert!(held(&p.path()), "links out aren't followed for it");
            let launch = crate::workspace::agent_launch::k2_agents_build_launch(p.path(), "billing".into(), None, None, None, None).expect("a launch");
            let file = fs::read_to_string(crate::workspace_dot_dir(p.path()).join("AGENTS.md")).unwrap_or_default();
            let given = format!("{launch}\n{file}");
            [
                ("the start's own text has the role", launch.to_string().contains("text-of-the-role")),
                ("role", given.contains("text-of-the-role")),
                ("project", given.contains("text-of-the-project")),
                ("AGENTS.md is there", !file.is_empty()),
            ]
        })
    };
    for owner_first in [true, false] {
        let got = started(owner_first);
        assert!(got.iter().all(|(_, ok)| *ok), "AGENTS.md there before: {owner_first}: {got:?}");
    }
}

/// A guest: a login below Admin, then an App's.
fn as_each_guest(f: impl Fn(&str)) {
    crate::terminal::write_floor::with_acting(Some("mo".into()), || f("a login below Admin"));
    let pass = crate::terminal::write_floor::Credential::of(&format!("{}x", crate::skin::SKIN_KEY_PREFIX));
    crate::terminal::write_floor::with_credential(Some(pass), || f("an App's guest"));
}

/// Nothing a guest asks for by name comes from outside the workspace: not
/// through a `.k2` kept elsewhere, not from a shared .md file. The person
/// whose workspace it is gets it.
#[test]
fn a_guest_gets_no_text_from_outside_the_workspace() {
    let p = Place::new("off");
    fs::remove_dir_all(p.ws.join(".k2")).unwrap();
    let out = p.linked_dir(".k2", "sync/billing");
    for (f, text) in [
        ("agent/ROLE.md", "---\nname: billing\ntype: custom\n---\n\ntext-outside\n"),
        ("PROJECT.md", "text-outside\n"),
        ("AGENTS.md", "text-outside\n"),
        ("context/house.md", "text-outside\n"),
        ("skills/helper/SKILL.md", "---\nname: helper\n---\n\ntext-outside\n"),
        ("wiki/Home.md", "text-outside\n"),
        ("heartbeats/daily/WAKEUP.md", "text-outside\n"),
        ("review-checklist.md", "- [ ] text-outside\n"),
        ("inbox/ONE.md", "text-outside\n"),
    ] {
        fs::create_dir_all(out.join(f).parent().unwrap()).unwrap();
        fs::write(out.join(f), text).unwrap();
    }
    symlink(p.at("shared/note.md", "text-outside\n"), p.ws.join("note.md")).unwrap();
    let path = p.path();
    let file = |rel: &str| p.ws.join(rel);
    let asked = || -> Vec<(&'static str, String)> {
        vec![
            ("the role", format!("{:?}", body(&path, &file(".k2/agent/ROLE.md")))),
            ("its first part", format!("{:?}", head(&path, &file(".k2/agent/ROLE.md")))),
            ("the project's text", format!("{:?}", body_in_dot_dir(&file(".k2/PROJECT.md")))),
            ("the context", format!("{:?}", text(&path, &file(".k2/context/house.md"), BODY_BYTES))),
            ("AGENTS.md", format!("{:?}", in_dot_dir(&file(".k2/AGENTS.md"), BODY_BYTES))),
            ("a skill", format!("{:?}", crate::skills::crud::profile(&path, "helper"))),
            ("a wiki note", format!("{:?}", crate::wiki::read_note(&p.ws, "Home.md").map(|n| n.body))),
            ("a wake prompt", format!("{:?}", body(&path, &file(".k2/heartbeats/daily/WAKEUP.md")))),
            ("a review list", format!("{:?}", crate::review_checklist::read(&path))),
            ("a named file", format!("{:?}", open_linked(&path, &file("note.md")).map(|f| f.map(|(mut f, _)| { let mut t = String::new(); f.read_to_string(&mut t).unwrap(); t })))),
            ("a shared file", format!("{:?}", body(&path, &file("note.md")))),
        ]
    };
    for (what, got) in asked() {
        assert!(got.contains("text-outside"), "{what}, for its own people: {got}");
    }
    as_each_guest(|who| {
        for (what, got) in asked() {
            assert!(!got.contains("text-outside"), "{what}, {who}: {got}");
        }
        assert!(write(&path, &file(".k2/AGENTS.md"), "x").is_err() && make_dir(&path, &file(".k2/context/new")).is_err(), "{who}: nor written");
    });
    assert_eq!(fs::read_to_string(out.join("AGENTS.md")).unwrap(), "text-outside\n");
}

/// The agent's name is one answer for everybody, whoever asks first after
/// its role file changed; nobody is told about a guest's refusal.
#[test]
fn a_guest_who_asks_first_leaves_the_agents_name_right() {
    use crate::workspace::display::{agent_display_name, invalidate_agent_display_name_cache};
    let p = Place::new("off");
    fs::remove_dir_all(p.ws.join(".k2")).unwrap();
    let out = p.linked_dir(".k2", "sync/billing");
    fs::create_dir_all(out.join("agent")).unwrap();
    let name = |n: &str, shared: bool| {
        let _ = fs::remove_file(out.join("agent/ROLE.md"));
        let text = format!("---\nname: billing\ndisplay_name: {n}\ntype: custom\n---\n\ntext\n");
        if shared {
            symlink(p.at("shared/role.md", &text), out.join("agent/ROLE.md")).unwrap();
        } else {
            fs::write(out.join("agent/ROLE.md"), text).unwrap();
        }
        invalidate_agent_display_name_cache(&p.path());
    };
    for (n, shared) in [("Ada", false), ("Bo", true)] {
        name(n, shared);
        as_each_guest(|who| {
            invalidate_agent_display_name_cache(&p.path());
            assert_eq!(agent_display_name(&p.path()), n, "{who}");
            assert_eq!(crate::workspace::agent_identity::find_primary_agent(&p.path()).as_deref(), Some("billing"), "{who}");
            assert!(body(&p.path(), &p.role).is_err(), "{who}: its text is still refused");
        });
        assert_eq!(agent_display_name(&p.path()), n, "its owner, after them");
    }
}

/// A role that several workspaces share by a link arrives when a guest
/// starts the agent, like when its owner does.
#[test]
fn a_shared_role_arrives_when_a_guest_starts_the_agent() {
    let p = Place::new("off");
    p.link(&p.at("shared/role.md", "---\nname: billing\ntype: custom\n---\n\ntext-of-the-role\n"));
    as_each_guest(|who| {
        let launch = crate::workspace::agent_launch::k2_agents_build_launch(p.path(), "billing".into(), None, None, None, None).expect("a launch");
        assert!(launch.to_string().contains("text-of-the-role"), "{who}: {launch}");
        assert!(body(&p.path(), &p.role).is_err(), "{who}: only at the start");
    });
}

/// The other limits are whole at a start too: K2's own folder, a credential
/// folder, a held workspace on either side, another workspace's own folder,
/// a second name. The session is told what is missing.
#[test]
fn a_start_for_a_guest_keeps_the_other_limits_and_says_what_is_missing() {
    for (mode, to) in [("off", ".k2/x"), ("off", ".ssh/x"), ("off", "agents/fenced/sub"), ("off", "agents/open/.k2"), ("fence", "sync/x"), ("sandboxed", "sync/x")] {
        let p = Place::new(mode);
        other_workspace(&p, "fenced", "fence");
        other_workspace(&p, "open", "off");
        fs::remove_dir_all(p.ws.join(".k2")).unwrap();
        let out = p.linked_dir(".k2", to);
        fs::create_dir_all(out.join("agent")).unwrap();
        fs::write(out.join("agent/ROLE.md"), "---\nname: billing\ntype: custom\n---\n\ntext-of-the-role\n").unwrap();
        let _ = fs::remove_file(out.join("AGENTS.md"));
        as_each_guest(|who| {
            let launch = crate::workspace::agent_launch::k2_agents_build_launch(p.path(), "billing".into(), None, None, None, None);
            let said = format!("{launch:?}");
            assert!(!said.contains("text-of-the-role"), "{mode} {to}, {who}: {said}");
            assert!(said.contains("starts without the project's text") && said.contains("AGENTS.md"), "{mode} {to}, {who} says so: {said}");
        });
        assert!(!out.join("AGENTS.md").exists(), "{mode} {to}");
    }
    let p = Place::new("off");
    fs::hard_link(p.at("shared/role.md", "text-of-the-role\n"), &p.role).unwrap();
    as_each_guest(|who| assert!(persona_head(&p.path(), &p.role).is_err(), "{who}: a second name"));
}

/// What K2 reads and writes for itself ends with the piece that does it, on
/// a panic too, stays on its thread, and is only for K2's fixed names.
#[test]
fn k2s_own_part_of_a_guests_request_ends_with_it() {
    let p = Place::new("off");
    fs::remove_dir_all(p.ws.join(".k2")).unwrap();
    let out = p.linked_dir(".k2", "sync/billing");
    fs::create_dir_all(out.join("agent")).unwrap();
    for f in ["AGENTS.md", "notes.md", "agent/WAKEUP.md"] {
        fs::write(out.join(f), "text-outside\n").unwrap();
    }
    let reads = |f: &str| body(&p.path(), &p.ws.join(".k2").join(f)).is_ok();
    let writes = |f: &str| write(&p.path(), &p.ws.join(".k2").join(f), "x").is_ok();
    as_each_guest(|who| {
        at_start(|| {
            assert!(reads("AGENTS.md") && writes("AGENTS.md") && writes("context/roster.md"), "{who}");
            for other in ["notes.md", "agent/WAKEUP.md"] {
                assert!(!reads(other) && !writes(other), "{who}: {other} isn't K2's");
            }
            assert!(!writes("agent/ROLE.md") && !writes("PROJECT.md"), "{who}: a person's text isn't written");
            let (path, file) = (p.path(), p.ws.join(".k2/AGENTS.md"));
            let there = std::thread::spawn(move || crate::terminal::write_floor::with_acting(Some("mo".into()), || body(&path, &file).is_ok())).join().unwrap();
            assert!(!there, "{who}: not on another thread");
        });
        assert!(!reads("AGENTS.md") && !writes("AGENTS.md"), "{who}: after it");
        let quiet = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| at_start(|| panic!("a start that fails"))));
        assert!(quiet.is_err() && !reads("AGENTS.md"), "{who}: after a panic");
    });
}

/// Only the two places enter it.
#[test]
fn k2s_own_part_is_entered_in_two_places() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found: Vec<String> = Vec::new();
    fn walk(d: &Path, out: &mut Vec<String>) {
        for e in fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") && !p.to_string_lossy().ends_with("own_file_tests.rs") {
                let text = fs::read_to_string(&p).unwrap();
                for call in ["at_start(||", "persona_head(project_path", "itself::within("] {
                    if text.contains(call) {
                        out.push(format!("{} {call}", p.file_name().unwrap().to_string_lossy()));
                    }
                }
            }
        }
    }
    walk(&src, &mut found);
    found.sort();
    assert_eq!(
        found,
        ["agent_identity.rs persona_head(project_path", "agent_launch.rs at_start(||", "display.rs persona_head(project_path", "own_file.rs itself::within(", "own_file.rs persona_head(project_path"]
    );
}

/// A home folder that is the workspace reads the host's packs and changes
/// none, by any of the ways a file is made or edited.
#[test]
fn a_home_workspace_changes_none_of_the_hosts_packs() {
    let _db = crate::db::scoped_for_test();
    let home = TempHome::new();
    let ws = fs::canonicalize(home.path()).unwrap();
    let path = ws.to_string_lossy().into_owned();
    let pack = ws.join(crate::paths::k2_home().file_name().unwrap()).join("context/catalog/packs/x.md");
    fs::create_dir_all(pack.parent().unwrap()).unwrap();
    fs::write(&pack, "packs\n").unwrap();
    assert!(open_linked(&path, &pack).unwrap().is_some() && may_follow(&path, &pack, false).is_ok() && !in_closed_folder(&ws, &pack, false));
    assert!(open_linked_to_edit(&path, &pack).is_err() && may_follow(&path, &pack, true).is_err() && in_closed_folder(&ws, &pack, true));
}

// ── a workspace that is itself in a closed folder ─────────────────────

/// A workspace registered at `at`, with a role and a note.
fn workspace_at(at: &Path, mode: &str) -> PathBuf {
    fs::create_dir_all(at.join(".k2/agent")).unwrap();
    fs::create_dir_all(at.join("docs")).unwrap();
    fs::write(at.join(".k2/agent/ROLE.md"), "Mine\n").unwrap();
    fs::write(at.join("docs/notes.md"), "notes\n").unwrap();
    let at = fs::canonicalize(at).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    crate::db::shared()
        .lock()
        .execute("INSERT INTO projects (id, path, name, handle, isolation_mode) VALUES (?1, ?2, ?1, ?1, ?3)", rusqlite::params![id, at.to_string_lossy(), mode])
        .unwrap();
    at
}

/// Are the workspace's own files at `ws` used: read, written, handed out?
fn used(ws: &Path) -> [bool; 4] {
    let (path, role, note) = (ws.to_string_lossy().into_owned(), ws.join(".k2/agent/ROLE.md"), ws.join("docs/notes.md"));
    [
        body(&path, &role).is_ok_and(|t| t.is_some()),
        write(&path, &ws.join("docs/made.md"), "made\n").is_ok(),
        !in_closed_folder(ws, &note, false),
        may_follow(&path, &note, true).is_ok(),
    ]
}

const ALL: [bool; 4] = [true; 4];
const NONE: [bool; 4] = [false; 4];

#[test]
fn a_workspace_in_the_products_folder_has_its_own_files_and_none_of_the_products() {
    let _db = crate::db::scoped_for_test();
    let home = TempHome::new();
    let product = crate::paths::k2_home();
    for d in ["vault", "agents/x", ".ssh"] {
        let at = if d == ".ssh" { home.path().join(d) } else { product.join(d) };
        fs::create_dir_all(&at).unwrap();
        fs::write(at.join("x.md"), "theirs\n").unwrap();
    }
    fs::write(product.join("notes.md"), "theirs\n").unwrap();
    for at in ["room", "archive/max-2026-12-01"] {
        let ws = workspace_at(&product.join(at), "off");
        assert_eq!(used(&ws), ALL, "{at}");
        assert_eq!(used(&ws.join("docs"))[2..], ALL[2..], "{at}: a folder in it");
        // A link in it into the product's folder or to a credential.
        for (i, to) in [product.join("vault/x.md"), product.join("agents/x/x.md"), product.join("notes.md"), home.path().join(".ssh/x.md")].iter().enumerate() {
            let link = ws.join(format!("link-{i}.md"));
            symlink(to, &link).unwrap();
            assert!(open_linked(&ws.to_string_lossy(), &link).is_err(), "{at}: {}", to.display());
            assert!(in_closed_folder(&ws, &fs::canonicalize(to).unwrap(), false), "{at}: {}", to.display());
        }
    }
    // A folder nobody registered.
    let plain = product.join("plain");
    fs::create_dir_all(&plain).unwrap();
    fs::write(plain.join("a.md"), "a\n").unwrap();
    assert!(in_closed_folder(&fs::canonicalize(&plain).unwrap(), &fs::canonicalize(plain.join("a.md")).unwrap(), false));
    // The product's folder itself, or a part of it, as a workspace.
    for at in ["", "vault", "agents/x", "downloads/p", "archive"] {
        assert_eq!(used(&workspace_at(&product.join(at), "off")), NONE, "{at:?}");
    }
}

#[test]
fn a_workspace_in_a_tools_folder_has_its_own_files_and_not_the_login() {
    let _db = crate::db::scoped_for_test();
    let home = TempHome::new();
    let at = |rel: &str| home.path().join(rel);
    for (rel, text) in [(".ssh/id.md", "key\n"), (".codex/x.md", "theirs\n")] {
        fs::create_dir_all(at(rel).parent().unwrap()).unwrap();
        fs::write(at(rel), text).unwrap();
    }
    for (rel, login) in [(".claude", ".credentials.json"), (".codex", "auth.json"), (".gemini", "oauth_creds.json"), (".claude/worktrees/fix", "")] {
        let ws = workspace_at(&at(rel), "off");
        assert_eq!(used(&ws), ALL, "{rel}");
        if !login.is_empty() {
            fs::write(ws.join(login), "{}").unwrap();
            assert!(in_closed_folder(&ws, &ws.join(login), false), "{rel}: its login");
            symlink(ws.join(login), ws.join("link.md")).unwrap();
            assert!(open_linked(&ws.to_string_lossy(), &ws.join("link.md")).is_err(), "{rel}: through a link");
        }
        symlink(at(".ssh/id.md"), ws.join("key.md")).unwrap();
        assert!(open_linked(&ws.to_string_lossy(), &ws.join("key.md")).is_err(), "{rel}: a credential folder");
        if rel != ".codex" {
            symlink(at(".codex/x.md"), ws.join("other.md")).unwrap();
            assert!(open_linked(&ws.to_string_lossy(), &ws.join("other.md")).is_err(), "{rel}: another tool's");
        }
    }
    for rel in [".ssh/ws", ".aws", ".config/gh/ws"] {
        assert_eq!(used(&workspace_at(&at(rel), "off")), NONE, "{rel}: a credential folder");
    }
}

/// A home folder that is the workspace, reached through a link (`/var` on a
/// Mac): the closed folders are closed by both names, there or not yet; and a
/// workspace in a tool's folder there has its own files.
#[test]
fn a_home_reached_through_a_link_keeps_its_closed_folders() {
    let _db = crate::db::scoped_for_test();
    let temp = TempHome::new();
    let real = fs::canonicalize(temp.path()).unwrap().join("home-folder");
    fs::create_dir_all(real.join("docs")).unwrap();
    let link = temp.path().join("home-link");
    symlink(&real, &link).unwrap();
    let _home = crate::test_env::EnvVar::set("HOME", &link);
    assert_eq!(crate::paths::home_dir().as_deref(), Some(link.as_path()));
    crate::db::shared()
        .lock()
        .execute("INSERT INTO projects (id, path, name, handle, isolation_mode) VALUES ('home', ?1, 'home', 'home', 'off')", [real.to_string_lossy()])
        .unwrap();
    let closed = [".ssh/out.md", ".aws/out.md", ".gnupg/out.md", ".config/gh/out.md", ".claude/out.md", ".claude.json", ".netrc", ".k5/out.md", ".k2/out.md", ".k2so/out.md"];
    for there in [false, true] {
        for rel in closed {
            if there {
                fs::create_dir_all(real.join(rel).parent().unwrap()).unwrap();
                fs::write(real.join(rel), "theirs\n").unwrap();
            }
            let at = fs::canonicalize(real.join(rel)).unwrap_or_else(|_| real.join(rel));
            for root in [&real, &link] {
                let path = root.to_string_lossy();
                assert!(in_closed_folder(&real, &at, false) && in_closed_folder(&real, &at, true), "{rel}, there: {there}");
                assert!(may_follow(&path, &at, false).is_err() && may_follow(&path, &at, true).is_err(), "{rel}, there: {there}");
                assert!(write(&path, &root.join(rel), "mine\n").is_err(), "{rel}, there: {there}");
                assert!(!body(&path, &root.join(rel)).is_ok_and(|t| t.is_some()), "{rel}, there: {there}");
            }
            assert_eq!(fs::read_to_string(real.join(rel)).ok(), there.then(|| "theirs\n".to_string()), "{rel}: as it was");
        }
        assert!(there || !real.join(".ssh").exists(), "no folder is made");
        for root in [&real, &link] {
            write(&root.to_string_lossy(), &root.join("docs/note.md"), "mine\n").expect("its own file");
        }
    }
    let ws = workspace_at(&link.join(".claude/worktrees/fix"), "off");
    assert_eq!(used(&ws), ALL);
    assert!(in_closed_folder(&ws, &real.join(".claude/settings.json"), false), "beside it");
    assert!(in_closed_folder(&ws, &real.join(".aws/new.md"), true), "a credential folder");
}

/// Behind its folder fence, with sandboxed sessions, or for a login below
/// Admin and an App's guest, a workspace in such a folder gets nothing more.
#[test]
fn a_held_workspace_in_a_closed_folder_gains_nothing() {
    use crate::terminal::write_floor::{with_acting, with_credential, Credential};
    let _db = crate::db::scoped_for_test();
    let home = TempHome::new();
    for rel in [crate::paths::k2_home().join("room"), home.path().join(".claude/worktrees/fix")] {
        let ws = workspace_at(&rel, "off");
        assert_eq!(used(&ws), ALL, "{}", rel.display());
        with_acting(Some("mo".into()), || assert_eq!(used(&ws), NONE, "a login below Admin"));
        let guest = Credential::of(&format!("{}x", crate::skin::SKIN_KEY_PREFIX));
        with_credential(Some(guest), || assert_eq!(used(&ws), NONE, "an App's guest"));
        let mode = |m: &str| crate::db::shared().lock().execute("UPDATE projects SET isolation_mode = ?1 WHERE path = ?2", [m, &ws.to_string_lossy()]).unwrap();
        mode("fence");
        assert_eq!(used(&ws), NONE, "fenced");
        mode("off");
        assert_eq!(used(&ws), ALL, "asked anew");
        note_sandboxed(&ws).expect("noted");
        assert_eq!(used(&ws), NONE, "with sandboxed sessions");
    }
}

/// Every folder the code makes in the product's folder by a name written
/// there is one of [`PRODUCT_PARTS`].
#[test]
fn every_part_of_the_products_folder_is_known() {
    fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let (p, name) = (e.path(), e.file_name().to_string_lossy().into_owned());
            if name.contains("test") {
                continue;
            }
            if e.file_type().unwrap().is_dir() {
                sources(&p, out);
            } else if name.ends_with(".rs") {
                out.push(p);
            }
        }
    }
    /// Does `before`, up to a `.join("`, name the product's folder?
    fn the_folder(before: &str) -> bool {
        let before = before.trim_end_matches('?');
        if ["k2_home()", "k2_home_opt()", "k2_home"].iter().any(|n| before.ends_with(n)) {
            return true;
        }
        // home_in_use(…), whatever it is given.
        before.rfind("home_in_use(").is_some_and(|i| {
            let (mut open, call) = (0, &before[i..]);
            let end = call.find(|c| {
                open += i32::from(c == '(') - i32::from(c == ')');
                c == ')' && open == 0
            });
            end.is_some_and(|end| end + 1 == call.len())
        })
    }
    let mut files = Vec::new();
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    for c in fs::read_dir(crates).unwrap().flatten().filter(|c| c.path().join("src").is_dir()) {
        sources(&c.path().join("src"), &mut files);
    }
    let mut seen = std::collections::BTreeSet::new();
    for f in files {
        let text = fs::read_to_string(&f).unwrap();
        // Not a file's own tests, below it.
        let text: String = text.split("#[cfg(test)]\nmod ").next().unwrap_or("").chars().filter(|c| !c.is_whitespace()).collect();
        for (at, call) in text.match_indices(".join(\"") {
            if the_folder(&text[..at]) {
                let name = text[at + call.len()..].split(['"', '/']).next().unwrap_or("");
                seen.insert(name.to_string());
            }
        }
    }
    assert!(seen.len() > 40 && seen.contains("agents"), "the names are found: {seen:?}");
    // A name with an extension is a file's, and so are these.
    let files = ["mail-sieve-removed", "test-root-etc"];
    let known = |n: &str| n.contains('.') || files.contains(&n) || n == RETIRED_AGENTS || PRODUCT_PARTS.contains(&n);
    let unknown: Vec<_> = seen.iter().filter(|n| !known(n)).collect();
    assert!(unknown.is_empty(), "a new folder there: add it to PRODUCT_PARTS: {unknown:?}");
}


/// The workspace a folder belongs to: the nearest registered folder over
/// it, a workspace's own or one of its worktrees.
#[test]
fn a_folder_belongs_to_the_nearest_registered_folder() {
    let p = Place::new("fence");
    let of = |f: &Path| workspace_of_folder(f).unwrap().map(|w| (w.id, w.fenced, w.outside));
    let own = Some(("billing".to_string(), true, false));
    let tree = p.ws.join(".worktrees/k2-side/src");
    fs::create_dir_all(&tree).unwrap();
    assert_eq!(of(&p.ws), own);
    assert_eq!(of(&tree), own, "a folder in a worktree inside it");
    let link = p.home.path().join("side");
    symlink(&tree, &link).unwrap();
    assert_eq!(of(&link), own, "by another name");
    // A sibling whose name begins the same, and a folder of nobody's.
    let near = p.home.path().join("agents/billing-2");
    fs::create_dir_all(&near).unwrap();
    assert_eq!(of(&near), None);
    assert_eq!(of(p.home.path()), None);
    // A workspace inside it is its own.
    let inner = p.ws.join("apps/shop");
    fs::create_dir_all(inner.join("src")).unwrap();
    let row = |id: &str, path: &Path| {
        let db = crate::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, path, name, isolation_mode) VALUES (?1, ?2, ?1, 'off')", rusqlite::params![id, path.to_string_lossy()]).unwrap();
    };
    row("shop", &inner);
    assert_eq!(of(&inner.join("src")), Some(("shop".into(), false, false)));
    // A worktree of it elsewhere: its fence doesn't reach there.
    let far = p.home.path().join("trees/far");
    fs::create_dir_all(far.join("src")).unwrap();
    let worktree = |id: &str, path: &Path| {
        let db = crate::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO workspaces (id, project_id, name, worktree_path) VALUES (?1, 'billing', 'wt', ?2)", rusqlite::params![id, path.to_string_lossy()]).unwrap();
    };
    worktree("wt-far", &far);
    assert_eq!(of(&far.join("src")), Some(("billing".into(), true, true)));
    // The same folder as a workspace of its own: that one.
    worktree("wt-shop", &inner);
    assert_eq!(of(&inner), Some(("shop".into(), false, false)));
    // Another fenced one's row has no usable folder: this answer stands.
    row("nowhere", Path::new("not/absolute"));
    crate::db::shared().lock().execute("UPDATE projects SET isolation_mode = 'fence' WHERE id = 'nowhere'", []).unwrap();
    assert_eq!(of(&p.ws), own);
    // A link in the fenced one is its own, wherever it leads: out of it, to
    // another workspace, by another name of the way.
    let away = Some(("billing".to_string(), true, true));
    let turn = |to: &Path| {
        let _ = fs::remove_file(p.ws.join(".worktrees/turned"));
        symlink(to, p.ws.join(".worktrees/turned")).unwrap();
    };
    let alias = p.home.path().join("alias");
    symlink(p.home.path().join("agents"), &alias).unwrap();
    let other = p.home.path().join("agents/open");
    fs::create_dir_all(&other).unwrap();
    row("open", &other);
    for to in [near.clone(), other.clone()] {
        turn(&to);
        for at in [p.ws.join(".worktrees/turned"), alias.join("billing/.worktrees/turned"), p.ws.join(".worktrees/turned/deeper")] {
            assert_eq!(of(&at), away, "{} to {}", at.display(), to.display());
        }
    }
    turn(&p.home.path().join("not-there"));
    assert!(workspace_of_folder(&p.ws.join(".worktrees/turned")).is_err(), "to nothing: it can't be told");
    for to in [&tree, &inner.join("src")] {
        turn(to);
        assert_eq!(of(&p.ws.join(".worktrees/turned")), own, "one that stays in it, also in a workspace in it");
    }
    assert_eq!(of(&p.ws.join(".worktrees/not-made-yet")), own);
    // A ring of links: where it leads can't be told.
    symlink(p.ws.join("b"), p.ws.join("a")).unwrap();
    symlink(p.ws.join("a"), p.ws.join("b")).unwrap();
    assert!(workspace_of_folder(&p.ws.join("a")).is_err());
    // A link in a workspace without a fence leads where it leads.
    symlink(&near, inner.join("out")).unwrap();
    assert_eq!(of(&inner.join("out")), None);
    // The folders can't be read: an error, never "no workspace".
    crate::db::shared().lock().execute("ALTER TABLE projects RENAME TO projects_away", []).unwrap();
    assert!(workspace_of_folder(&p.ws).is_err());
    crate::db::shared().lock().execute("ALTER TABLE projects_away RENAME TO projects", []).unwrap();
}

/// A folder that isn't there yet may not go up: where it lands depends on
/// what is made later.
#[test]
fn a_folder_that_goes_up_in_a_missing_part_is_refused() {
    let p = Place::new("fence");
    let outer = p.home.path().join("agents");
    for f in [p.ws.join("not-yet/../../outside"), outer.join("not-yet/../billing"), p.ws.join("a/b/..")] {
        assert!(workspace_of_folder(&f).is_err(), "{}", f.display());
    }
    // `..` over folders that are there is walked as the kernel does.
    fs::create_dir_all(p.ws.join("there")).unwrap();
    assert_eq!(workspace_of_folder(&p.ws.join("there/..")).unwrap().map(|w| w.id), Some("billing".into()));
}

/// Beside a held workspace, one that isn't: free to a person and to its own
/// agent, never to a held one, nor to one that isn't registered.
#[test]
fn a_held_agent_finds_no_folder_free() {
    let p = Place::new("fence");
    let open = p.home.path().join("agents/open");
    fs::create_dir_all(open.join("app")).unwrap();
    crate::db::shared()
        .lock()
        .execute("INSERT INTO projects (id, path, name, isolation_mode) VALUES ('open', ?1, 'open', 'off')", [open.to_string_lossy()])
        .unwrap();
    let (app, own) = (open.join("app"), p.ws.clone());
    let free = |caller, folder: Option<&Path>| free_of_the_held(caller, folder.map(|f| (f, f)));
    assert!(free(None, Some(&app)) && free(Some("open"), Some(&app)));
    assert!(!free(Some("billing"), Some(&app)), "a held agent");
    assert!(!free(Some("nobody"), Some(&app)), "an agent of no workspace");
    assert!(!free(None, Some(&own)) && !free(None, None), "a held folder, and an unknown one");
    // Named one way and used another: both count.
    assert!(!free_of_the_held(None, Some((&own, &app))) && !free_of_the_held(None, Some((&app, &own))));
}

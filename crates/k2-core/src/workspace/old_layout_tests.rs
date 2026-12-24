//! Each start-up move with a link where it would work: nothing behind the
//! link changes and nothing counts as done. Without links, the moves do what
//! they did.

use super::*;
use std::cell::Cell;

thread_local! {
    /// The moves as if nobody asked.
    pub(super) static GATE_OFF: Cell<bool> = const { Cell::new(false) };
}

/// The start-up moves that ask, each with the source it is in.
const ASK: [(&str, &str); 8] = [
    ("run_unification", include_str!("../migrations/unification_0_37_0.rs")),
    ("migrate_orphaned_agent_heartbeats", ORPHANS),
    ("repoint_stray_legacy_agent", include_str!("agent.rs")),
    ("harvest_per_agent_claude_md_files", include_str!("migrations.rs")),
    ("repair_mismigrated_heartbeats", include_str!("migrations.rs")),
    ("archive_orphan_top_tier_agents", include_str!("migrations.rs")),
    ("migrate_work_to_inbox", include_str!("../inbox.rs")),
    ("consolidate_skills_v1", include_str!("../skills/consolidation.rs")),
];
/// The rest of what the start calls for a workspace. None of these is about
/// the old folders as a whole; those that move or delete a file do it with
/// `own_file::moves`.
const DO_NOT_ASK: [&str; 14] = [
    "run",
    "migrate_workspace_dot_dir",
    "ensure_dot_dir_hygiene",
    "ensure_all_skills_up_to_date",
    "new",
    "may_move",
    "migrate_filenames_to_uppercase",
    "detect_interrupted_regen",
    "heal_persona_role_md",
    "migrate_or_scaffold_lead_heartbeat",
    "ensure_workspace_wakeups",
    "promote_legacy_heartbeat",
    "upgrade_at_start",
    "root_charter_problems",
];
const DAEMON: &str = include_str!("../../../k2-daemon/src/daemon_main.rs");
const ORPHANS: &str = include_str!("../../../k2-daemon/src/daemon_main_orphans.rs");

fn body<'a>(source: &'a str, name: &str) -> &'a str {
    let at = source.find(&format!("fn {name}(")).unwrap_or_else(|| panic!("no fn {name}"));
    let rest = &source[at..];
    &rest[..rest.find("\n}\n").or_else(|| rest.find("\n}\r\n")).unwrap_or_else(|| panic!("no end of fn {name}"))]
}

/// `code` without its comments.
fn said(code: &str) -> String {
    code.lines().filter(|l| !l.trim_start().starts_with("//")).flat_map(|l| [l, "\n"]).collect()
}

/// No start-up move changes a file or folder in a way of its own: every step
/// is one of `own_file`'s.
#[test]
fn the_moves_take_no_step_of_their_own() {
    let before_tests = |s: &'static str| &s[..s.find("\n#[cfg(test)]").expect("tests at the end")];
    let regen = include_str!("skill_regen.rs");
    let inbox = include_str!("../inbox.rs");
    let agent = include_str!("agent.rs");
    let parts = [
        ("unification", before_tests(include_str!("../migrations/unification_0_37_0.rs"))),
        ("agent types", before_tests(include_str!("../migrations/legacy_agent_types_v1.rs"))),
        ("skills", before_tests(include_str!("../skills/consolidation.rs"))),
        ("dot folder", before_tests(include_str!("dot_dir_migration.rs"))),
        ("migrations", before_tests(include_str!("migrations.rs"))),
        ("inbox", body(inbox, "migrate_work_to_inbox")),
        ("inbox files", body(inbox, "move_md_files")),
        ("old skill", body(regen, "reap_old_workspace_skill_shape")),
        ("old notes", body(regen, "carry_notes_into_agent_md")),
        ("stray agent", body(agent, "repoint_stray_legacy_agent")),
        ("role file", body(agent, "heal_persona_role_md")),
        ("role backup", body(include_str!("agent_identity.rs"), "backup_sibling_legacy_persona")),
        ("heartbeats", body(ORPHANS, "migrate_orphaned_agent_heartbeats")),
    ];
    let own_ways = ["fs::rename", "fs::write", "fs::remove", "fs::copy", "fs::create", "fs::symlink(", "fs::symlink_file", "fs::symlink_dir", "safe_trash", "safe_delete", "atomic_write", "File::create", "OpenOptions", "trash::", "fs::hard_link", "fs::soft_link", "use std::fs::", "unix::fs::symlink", "windows::fs::symlink"];
    for (what, code) in parts {
        for way in own_ways {
            assert!(!said(code).contains(way), "{what}: {way}: use own_file or own_file::moves");
        }
    }
}

/// A new move in a sweep has to be put on one of the two lists above.
#[test]
fn every_start_up_move_asks_first() {
    for (name, source) in ASK {
        let code = said(body(source, name));
        assert!(code.contains("old_layout::may_move(") || code.contains("old_layout::heartbeats("), "{name} doesn't ask");
    }
    let mut seen = Vec::new();
    let sweeps = [
        "run_workspace_unification_sweep",
        "run_workspace_legacy_migrations_sweep",
        "run_migrate_k2so_dot_dirs",
        "run_legacy_agent_types_v1_migration",
        "after_ready_workspace_pass",
    ];
    for sweep in sweeps {
        let code: String = said(body(DAEMON, sweep)).chars().filter(|c| !c.is_whitespace()).collect();
        for arg in ["(&project.path", "(project_path", "(projects)", "(root)", "(path)"] {
            for (at, _) in code.match_indices(arg) {
                let name: String = code[..at].chars().rev().take_while(|c| c.is_alphanumeric() || *c == '_').collect::<Vec<_>>().into_iter().rev().collect();
                assert!(
                    ASK.iter().any(|(n, _)| *n == name) || DO_NOT_ASK.contains(&name.as_str()),
                    "{sweep} calls {name}: does it move or delete files? Then it asks old_layout::may_move first and is in ASK"
                );
                seen.push(name);
            }
        }
    }
    for (name, _) in ASK {
        assert!(seen.iter().any(|n| n == name), "{name} isn't called by a sweep any more, or this test doesn't see it: {seen:?}");
    }
}

#[cfg(unix)]
#[path = "old_layout_links_tests.rs"]
mod links;

#[cfg(unix)]
mod moves {
    use super::*;
    use std::os::unix::fs::symlink;

    pub(super) struct Ws {
        pub(super) top: PathBuf,
        pub(super) ws: PathBuf,
        _db: crate::db::TestDbGuard,
    }

    impl Drop for Ws {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.top);
        }
    }

    impl Ws {
        pub(super) fn new() -> Ws {
            let db = crate::db::scoped_for_test();
            let top = std::env::temp_dir().join(format!("k2-old-layout-{}", uuid::Uuid::new_v4()));
            let ws = top.join("ws");
            fs::create_dir_all(&ws).unwrap();
            let conn = crate::db::shared();
            let conn = conn.lock();
            conn.execute(
                "INSERT INTO projects (id, name, path, agent_mode, isolation_mode) VALUES ('w', 'w', ?1, 'manager', 'off')",
                [ws.to_string_lossy()],
            )
            .unwrap();
            crate::db::schema::AgentHeartbeat::insert(&conn, "h", "w", "daily", "daily", "{}", ".k2/agent/heartbeats/daily/WAKEUP.md", true).unwrap();
            drop(conn);
            Ws { top, ws, _db: db }
        }
        pub(super) fn path(&self) -> String {
            self.ws.to_string_lossy().into_owned()
        }
        pub(super) fn fence(&self) {
            crate::db::shared().lock().execute("UPDATE projects SET isolation_mode = 'fence'", []).unwrap();
        }
        pub(super) fn put(&self, rel: &str, text: &str) {
            let p = self.top.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        }
        pub(super) fn link(&self, at: &str, to: &str) {
            let p = self.top.join(at);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            symlink(self.top.join(to), p).unwrap();
        }
    }

    /// Every name below `dir` with what it holds; digits as `#` (dates), and
    /// the test's own folder, which some texts name, as `TOP`.
    pub(super) fn all(dir: &Path) -> Vec<String> {
        fn walk(top: &Path, dir: &Path, out: &mut Vec<String>) {
            for e in fs::read_dir(dir).unwrap().flatten() {
                let (p, t) = (e.path(), e.file_type().unwrap());
                let what = if t.is_symlink() {
                    format!("-> {}", fs::read_link(&p).unwrap().display())
                } else if t.is_dir() {
                    "/".into()
                } else {
                    fs::read_to_string(&p).unwrap()
                };
                out.push(format!("{} {what}", p.strip_prefix(top).unwrap().display()));
                if t.is_dir() {
                    walk(top, &p, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(dir, dir, &mut out);
        let own = dir.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).find(|c| c.starts_with("k2-old-layout-")).unwrap();
        let mut out: Vec<String> = out.into_iter().map(|l| l.replace(&own, "TOP").chars().map(|c| if c.is_ascii_digit() { '#' } else { c }).collect()).collect();
        out.sort();
        out
    }

    type Move = fn(&str);
    fn unify(p: &str) {
        let r = crate::migrations::unification_0_37_0::run_unification(p, "off");
        assert!(GATE_OFF.with(|g| g.get()) || r.is_err(), "not said to be done");
    }
    fn unify_manager(p: &str) {
        let r = crate::migrations::unification_0_37_0::run_unification(p, "manager");
        assert!(GATE_OFF.with(|g| g.get()) || r.is_err(), "not said to be done");
    }
    fn skills(p: &str) {
        let r = crate::skills::consolidation::consolidate_skills_v1(Path::new(p));
        assert!(!r.already_migrated);
    }
    fn inbox(p: &str) {
        let r = crate::inbox::migrate_work_to_inbox(Path::new(p));
        assert!(!r.already_migrated);
    }
    fn repoint(p: &str) {
        crate::workspace::agent::repoint_stray_legacy_agent(p);
    }
    fn harvest(p: &str) {
        let done = crate::workspace::migrations::harvest_per_agent_claude_md_files(p);
        assert!(!done);
    }
    fn archive(p: &str) {
        crate::workspace::migrations::archive_orphan_top_tier_agents(p);
    }

    /// What each move would take from behind a link: the workspace and what
    /// is beside it stay exactly as they were.
    #[test]
    fn nothing_is_taken_from_behind_a_link() {
        let role = "---\nname: x\ntype: custom\n---\nrole\n";
        type Row = (&'static str, Move, fn(&Ws, &str));
        let rows: [Row; 12] = [
            ("skills: an agent folder, a skill of its name there", skills, |w, r| {
                w.put("out/letter.txt", "l");
                w.put("out/AGENT.md", r);
                w.put("ws/.k2/skills/x/SKILL.md", "s");
                w.link("ws/.k2/agents/x", "out");
            }),
            ("skills: an agent folder, no such skill", skills, |w, r| {
                w.put("out/AGENT.md", r);
                w.link("ws/.k2/agents/x", "out");
            }),
            ("skills: a template folder", skills, |w, r| {
                w.put("out/AGENT.md", r);
                w.link("ws/.k2/agent-templates/x", "out");
            }),
            ("skills: the skills folder", skills, |w, _| {
                w.put("out/note.md", "n");
                w.link("ws/.k2/skills", "out");
            }),
            ("skills: a folder in the skill merged into", skills, |w, r| {
                w.put("out/a.md", "theirs");
                w.put("ws/.k2/agents/x/AGENT.md", r);
                w.put("ws/.k2/agents/x/docs/a.md", "mine");
                w.put("ws/.k2/skills/x/SKILL.md", "s");
                w.link("ws/.k2/skills/x/docs", "out");
            }),
            ("unification: the agents folder", unify, |w, r| {
                w.put("out/team/AGENT.md", r);
                w.put("out/team/letter.txt", "l");
                w.put("out/team/work/plan.txt", "p");
                w.link("ws/.k2/agents", "out");
            }),
            ("unification: the main agent's work", unify_manager, |w, _| {
                w.put("out/inbox/letter.md", "l");
                w.put("ws/.k2so/agents/lead/AGENT.md", "---\nname: lead\ntype: manager\n---\n");
                w.link("ws/.k2so/agents/lead/work", "out");
            }),
            ("inbox: work/inbox", inbox, |w, _| {
                w.put("out/note.md", "n");
                w.link("ws/.k2/work/inbox", "out");
            }),
            ("inbox: work", inbox, |w, _| {
                w.put("out/done/note.md", "n");
                w.link("ws/.k2/work", "out");
            }),
            ("archive: the agents folder", archive, |w, r| {
                w.put("ws/.k2/agent/ROLE.md", "---\nname: lead\ntype: custom\n---\n");
                w.put("out/team/AGENT.md", r);
                w.link("ws/.k2/agents", "out");
            }),
            ("heartbeats: the agent's heartbeats folder", crate::workspace::migrations::repair_mismigrated_heartbeats, |w, _| {
                w.put("out/daily/WAKEUP.md", "wake");
                w.link("ws/.k2/agent/heartbeats", "out");
                w.fence();
            }),
            ("harvest: an agent folder that is the workspace", harvest, |w, _| {
                w.put("ws/CLAUDE.md", "mine");
                w.link("ws/.k2/agents/x", "ws");
            }),
        ];
        let mut wrong = Vec::new();
        for (what, run, lay) in rows {
            let w = Ws::new();
            lay(&w, role);
            let before = all(&w.top);
            run(&w.path());
            let after = all(&w.top);
            if before != after {
                let gone: Vec<_> = before.iter().filter(|l| !after.contains(l)).collect();
                wrong.push(format!("{what}: gone or changed: {gone:?}"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// The one exception, and what it leaves alone. `daily` is in K2's list.
    #[test]
    fn listed_heartbeats_are_taken_from_a_linked_folder() {
        let repair = crate::workspace::migrations::repair_mismigrated_heartbeats;
        let lay = || {
            let w = Ws::new();
            w.put("out/daily/WAKEUP.md", "wake");
            w.put("out/photos/WAKEUP.md", "not a heartbeat");
            w
        };
        let w = lay();
        w.put("ws/.k2/agent/ROLE.md", "r");
        w.link("ws/.k2/agent/heartbeats", "out");
        repair(&w.path());
        assert_eq!(all(&w.top.join("out")), ["photos /", "photos/WAKEUP.md not a heartbeat"]);
        assert_eq!(fs::read_to_string(w.ws.join(".k2/heartbeats/daily/WAKEUP.md")).unwrap(), "wake");
        assert!(w.ws.join(".k2/agent/heartbeats").is_symlink());

        // Not with a fence, not with a link above it, not a link in it.
        type Lay<'a> = &'a dyn Fn(&Ws);
        let stays: [(&str, Lay); 4] = [
            ("fence", &|w| {
                w.put("ws/.k2/agent/ROLE.md", "r");
                w.link("ws/.k2/agent/heartbeats", "out");
                w.fence();
            }),
            ("agent", &|w| {
                w.link("synced/heartbeats", "out");
                w.put("ws/.k2/x", "x");
                w.link("ws/.k2/agent", "synced");
            }),
            (".k2", &|w| {
                w.link("synced/agent/heartbeats", "out");
                w.link("ws/.k2", "synced");
            }),
            ("the heartbeat itself", &|w| {
                fs::rename(w.top.join("out/daily"), w.top.join("daily")).unwrap();
                w.link("out/daily", "daily");
                w.put("ws/.k2/agent/ROLE.md", "r");
                w.link("ws/.k2/agent/heartbeats", "out");
            }),
        ];
        for (what, more) in stays {
            let w = lay();
            more(&w);
            let before = all(&w.top);
            repair(&w.path());
            assert_eq!(all(&w.top), before, "{what}");
        }
    }

    /// Another old folder is the link: the listed heartbeat in the
    /// workspace's own `agent/heartbeats` still gets to its place and keeps
    /// its schedule. Everything else stays.
    #[test]
    fn listed_heartbeats_are_taken_from_a_plain_folder_beside_a_link() {
        for fence in [false, true] {
            let w = Ws::new();
            w.put("ws/.k2/agent/ROLE.md", "r");
            w.put("ws/.k2/agent/heartbeats/daily/WAKEUP.md", "wake");
            w.put("ws/.k2/agent/heartbeats/photos/WAKEUP.md", "not a heartbeat");
            w.put("ws/.k2/work/inbox/a.md", "a");
            w.put("out/AGENT.md", "role");
            w.put("out/letter.txt", "l");
            w.link("ws/.k2/agents/x", "out");
            if fence {
                w.fence();
            }
            let mut want = all(&w.top);
            want.retain(|l| !l.contains("/agent/heartbeats/daily"));
            want.extend(["ws/.k#/heartbeats /", "ws/.k#/heartbeats/daily /", "ws/.k#/heartbeats/daily/WAKEUP.md wake"].map(String::from));
            want.sort();
            let row = || {
                let db = crate::db::shared();
                let conn = db.lock();
                crate::db::schema::AgentHeartbeat::list_by_project(&conn, "w").unwrap().remove(0)
            };
            let before = row();
            crate::workspace::migrations::repair_mismigrated_heartbeats(&w.path());
            archive(&w.path());
            repoint(&w.path());
            inbox(&w.path());
            skills(&w.path());
            assert_eq!(all(&w.top), want, "fence: {fence}");
            let after = row();
            assert_eq!(after.wakeup_path, ".k2/heartbeats/daily/WAKEUP.md");
            assert_eq!((after.frequency, after.spec_json, after.enabled), (before.frequency, before.spec_json, before.enabled));
        }
    }

    /// The dot folder itself, a link that leads nowhere, and a name that
    /// can't be listed count too. What isn't there doesn't.
    #[test]
    fn what_counts_as_a_link_on_the_way() {
        let says = |lay: &dyn Fn(&Ws)| {
            let w = Ws::new();
            lay(&w);
            check(&w.ws).err()
        };
        assert_eq!(says(&|_| {}), None);
        assert_eq!(says(&|w| w.put("ws/.k2/agent/ROLE.md", "r")), None);
        // Links that no move works on: K5 makes one like the first itself.
        assert_eq!(says(&|w| w.link("ws/.k2/skills/k2", "ws/.k2/skills/k2-cli")), None);
        assert_eq!(says(&|w| w.link("ws/.k2/agent/ROLE.md", "out/role.md")), None);
        assert_eq!(says(&|w| w.link("ws/.k2/inbox", "out")), None);
        assert_eq!(says(&|w| w.link("ws/.k2", "none")).unwrap(), ".k2 is a link");
        assert_eq!(says(&|w| w.link("ws/.k2so", "out")).unwrap(), ".k2so is a link");
        assert_eq!(says(&|w| w.link("ws/.k2/agents/x/work/done", "none")).unwrap(), ".k2/agents/x/work/done is a link");
        assert_eq!(says(&|w| w.link("ws/.k2/agent/heartbeats/daily", "out")).unwrap(), ".k2/agent/heartbeats/daily is a link");
        use std::os::unix::fs::PermissionsExt;
        let w = Ws::new();
        w.put("ws/.k2/agents/x/AGENT.md", "r");
        let agents = w.ws.join(".k2/agents");
        fs::set_permissions(&agents, fs::Permissions::from_mode(0o300)).unwrap();
        let said = check(&w.ws);
        fs::set_permissions(&agents, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(said.unwrap_err().contains(".k2/agents can't be listed"));
    }

    /// A workspace of the old layout without links: all the moves, in the
    /// order of the start, with the question asked and as if nobody asked.
    #[test]
    fn without_links_the_moves_do_what_they_did() {
        let run = |dot: &str, off: bool| {
            let w = Ws::new();
            for (rel, text) in [
                ("agents/lead/AGENT.md", "---\nname: lead\ntype: manager\n---\nlead\n"),
                ("agents/lead/CLAUDE.md", "made\n"),
                ("agents/lead/notes/n.md", "n"),
                ("agents/lead/work/inbox/task.md", "t"),
                ("agents/lead/heartbeats/daily/WAKEUP.md", "wake"),
                ("agents/eng/AGENT.md", "---\nname: eng\ntype: agent-template\n---\neng\n"),
                ("agents/old/AGENT.md", "---\nname: old\ntype: custom\n---\nold\n"),
                ("agents/.archive/gone/AGENT.md", "gone"),
                ("agent-templates/qa/AGENT.md", "qa"),
                ("agent/heartbeats/weekly/WAKEUP.md", "weekly"),
                ("skills/writing.md", "writing"),
                ("skills/eng/SKILL.md", "eng skill"),
                ("work/inbox/a.md", "a"),
                ("work/active/b.md", "b"),
                ("work/done/c.md", "c"),
            ] {
                w.put(&format!("ws/{dot}/{rel}"), text);
            }
            let before = all(&w.ws);
            GATE_OFF.with(|g| g.set(off));
            let p = w.path();
            let unified = crate::migrations::unification_0_37_0::run_unification(&p, "manager").is_ok();
            repoint(&p);
            crate::workspace::agent::heal_persona_role_md(&p);
            crate::workspace::migrations::harvest_per_agent_claude_md_files(&p);
            crate::workspace::migrations::repair_mismigrated_heartbeats(&p);
            archive(&p);
            inbox(&p);
            skills(&p);
            GATE_OFF.with(|g| g.set(false));
            let after = all(&w.ws);
            assert_ne!(before, after, "the moves ran");
            (unified, after)
        };
        for dot in [".k2", ".k2so"] {
            let (asked, not_asked) = (run(dot, false), run(dot, true));
            assert_eq!(asked, not_asked, "{dot}");
            // `all` gives digits as `#`.
            assert!(asked.1.contains(&format!("{}/inbox/a.md a", dot.replace('2', "#"))), "{:#?}", asked.1);
        }
    }
}

/// A junction needs no rights on Windows and counts like any link.
#[cfg(windows)]
#[test]
fn a_junction_stops_the_moves() {
    let top = std::env::temp_dir().join(format!("k2-old-layout-{}", uuid::Uuid::new_v4()));
    let (ws, notes) = (top.join("ws"), top.join("notes"));
    fs::create_dir_all(ws.join(".k2/work")).unwrap();
    fs::create_dir_all(&notes).unwrap();
    fs::write(notes.join("a.md"), "mine").unwrap();
    assert!(check(&ws).is_ok());
    crate::workspace::agent::old_folder_windows_tests::junction(&ws.join(".k2/work/inbox"), &notes);
    assert!(check(&ws).unwrap_err().ends_with("is a link"));
    let r = crate::inbox::migrate_work_to_inbox(&ws);
    assert!(!r.already_migrated && r.unfinished);
    assert!(notes.join("a.md").is_file());
    let _ = fs::remove_dir_all(&top);
}

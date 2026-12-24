//! The start-up moves in a workspace that is held to its folder, with a link
//! at every name they work on, one at a time, whether `may_move` is asked
//! first or not: what is outside stays as it is, and nothing of it gets in.
//! And what a move does when it can't do all of it.

use super::moves::{all, Ws};
use super::*;
use crate::workspace::own_file::moves;
use std::os::unix::fs::symlink;

const THEIRS: &str = "THEIRS";

/// Everything the daemon does at its start to a workspace's own folders that
/// is in this crate, in its order.
fn start(p: &str) {
    let ws = Path::new(p);
    crate::migrations::legacy_agent_types_v1::rewrite_workspace(ws);
    let _ = crate::migrations::unification_0_37_0::run_unification(p, "manager");
    crate::workspace::dot_dir_migration::migrate_workspace_dot_dir(ws);
    crate::workspace::agent::repoint_stray_legacy_agent(p);
    crate::workspace::agent::heal_persona_role_md(p);
    crate::workspace::migrations::migrate_filenames_to_uppercase(p);
    crate::workspace::migrations::detect_interrupted_regen(p);
    crate::workspace::migrations::harvest_per_agent_claude_md_files(p);
    crate::workspace::migrations::migrate_or_scaffold_lead_heartbeat(p);
    crate::workspace::migrations::promote_legacy_heartbeat(p);
    crate::workspace::migrations::repair_mismigrated_heartbeats(p);
    archive(p);
    inbox(p);
    skills(p);
    crate::workspace::skill_regen::reap_old_workspace_skill_shape(p);
    crate::workspace::dot_dir_migration::ensure_dot_dir_hygiene(ws);
}

fn archive(p: &str) {
    crate::workspace::migrations::archive_orphan_top_tier_agents(p);
}
fn inbox(p: &str) -> crate::inbox::MigrationReport {
    crate::inbox::migrate_work_to_inbox(Path::new(p))
}
fn skills(p: &str) -> crate::skills::consolidation::ConsolidationOutcome {
    crate::skills::consolidation::consolidate_skills_v1(Path::new(p))
}

/// A workspace of the old layout, with something for every move.
fn lay(w: &Ws, dot: &str) {
    for (rel, text) in [
        ("agents/lead/AGENT.md", "---\nname: lead\ntype: pod-leader\n---\nlead\n"),
        ("agents/lead/CLAUDE.md", "made"),
        ("agents/lead/SKILL.md", "made"),
        ("agents/lead/notes/n.md", "n"),
        ("agents/lead/work/inbox/task.md", "t"),
        ("agents/lead/work/done/old.md", "t"),
        ("agents/lead/heartbeats/daily/WAKEUP.md", "wake"),
        ("agents/eng/AGENT.md", "---\nname: eng\ntype: pod-member\n---\neng\n"),
        ("agents/eng/loot/x.md", "x"),
        ("agents/eng/wakeup.md", "w"),
        ("agents/eng/heartbeats/nightly/WAKEUP.md", "w"),
        ("agents/__lead__/AGENT.md", "l"),
        ("agents/.archive/gone/AGENT.md", "gone"),
        ("agent-templates/qa/AGENT.md", "qa"),
        ("agent-templates/qa/docs/a.md", "a"),
        ("agent/heartbeats/daily/WAKEUP.md", "daily"),
        ("agent/heartbeats/weekly/WAKEUP.md", "weekly"),
        ("agent/agent-backups/b.md", "b"),
        ("heartbeats/other/WAKEUP.md", "o"),
        ("inbox/active/i.md", "i"),
        ("inbox/done/i.md", "i"),
        ("logs/a.log", "a"),
        ("migration/legacy/wakeup.md/x", "x"),
        ("migration/legacy/template-eng-residue/loot/y.md", "y"),
        ("migration/agents/x.md", "x"),
        ("skills/writing.md", "writing"),
        ("skills/eng/SKILL.md", "eng skill"),
        ("skills/eng/loot/x.md", "x"),
        ("skills/qa/SKILL.md", "qa skill"),
        ("skills/k2so/SKILL.md", "old"),
        ("wakeup.md", "do this"),
        (".regen-in-flight", ""),
        ("notes/a.k2-tmp.1", "t"),
        ("work/inbox/a.md", "a"),
        ("work/active/b.md", "b"),
        ("work/done/c.md", "c"),
    ] {
        w.put(&format!("ws/{dot}/{rel}"), text);
    }
    for n in 1..=99 {
        w.put(&format!("ws/{dot}/skills/qa-template{n:02}/SKILL.md"), "s");
    }
    for rel in [".claude/skills/k2so/SKILL.md", ".pi/skills/k2so/SKILL.md", ".opencode/agent/k2so.md"] {
        w.put(&format!("ws/{rel}"), "old");
    }
}

/// The names that are a link in turn. A folder leads to a copy of itself
/// outside, a file to a copy of the file; what isn't in [`lay`] leads to a
/// name that isn't there.
const NAMES: [&str; 48] = [
    "",
    "agents",
    "agents/lead",
    "agents/lead/AGENT.md",
    "agents/lead/CLAUDE.md",
    "agents/lead/notes",
    "agents/lead/work",
    "agents/lead/work/inbox",
    "agents/lead/heartbeats",
    "agents/lead/heartbeats/daily",
    "agents/eng",
    "agents/eng/AGENT.md",
    "agents/eng/loot",
    "agents/eng/heartbeats",
    "agents/__lead__",
    "agents/.archive",
    "agent-templates",
    "agent-templates/qa",
    "agent-templates/qa/docs",
    "agent",
    "agent/heartbeats",
    "agent/heartbeats/daily",
    "agent/agent-backups",
    "heartbeats",
    "inbox",
    "inbox/active",
    "inbox/done",
    "logs",
    "migration",
    "migration/legacy",
    "migration/legacy/template-eng-residue",
    "migration/agents",
    "skills",
    "skills/eng",
    "skills/eng/loot",
    "skills/k2so",
    "skills/qa-template01",
    "skills/qa-template99-overflow",
    "wakeup.md",
    "notes",
    "work",
    "work/inbox",
    "work/done",
    ".regen-in-flight",
    ".unification-0.37.0-done",
    ".harvest-0.32.7-done",
    ".work-to-inbox-migration-v1-done",
    ".skills-consolidation-v1-done",
];
/// The same, from the workspace's folder.
const BESIDE: [&str; 6] = [".claude", ".claude/skills", ".pi/skills", ".opencode", ".opencode/agent", ".opencode/agent/k2so.md"];

/// Names that lead to a folder of somebody's, whatever [`lay`] has there.
const TO_A_FOLDER: [&str; 2] = ["wakeup.md", "skills/qa-template99-overflow"];

/// Every file below `dir` says [`THEIRS`].
fn sign(dir: &Path) {
    if dir.is_file() {
        let text = fs::read_to_string(dir).unwrap();
        fs::write(dir, format!("{text}{THEIRS}")).unwrap();
        return;
    }
    for e in fs::read_dir(dir).unwrap().flatten() {
        sign(&e.path());
    }
}

#[test]
fn nothing_outside_changes_whichever_name_is_a_link() {
    let mut wrong = Vec::new();
    for asked in [true, false] {
        for dot in [".k2", ".k2so"] {
            let names = NAMES.iter().map(|n| Path::new(dot).join(n)).chain(BESIDE.iter().map(PathBuf::from));
            let to_a_folder = TO_A_FOLDER.iter().map(|n| (Path::new(dot).join(n), true));
            for (name, to_a_folder) in names.map(|n| (n, false)).chain(to_a_folder) {
                let w = Ws::new();
                lay(&w, dot);
                let (at, out) = (w.ws.join(&name), w.top.join("out/it"));
                fs::create_dir_all(w.top.join("out")).unwrap();
                if at.exists() {
                    fs::rename(&at, &out).unwrap();
                    sign(&out);
                    if out.is_dir() {
                        fs::create_dir_all(out.join(THEIRS).join("deep")).unwrap();
                    }
                }
                if to_a_folder {
                    let _ = fs::remove_file(&out);
                    w.put("out/it/SKILL.md", THEIRS);
                    w.put("out/it/letter.txt", THEIRS);
                    fs::create_dir_all(w.top.join("out/it").join(THEIRS)).unwrap();
                }
                symlink(&out, at.components().collect::<PathBuf>()).unwrap();
                w.fence();
                let before = all(&w.top.join("out"));
                GATE_OFF.with(|g| g.set(!asked));
                start(&w.path());
                start(&w.path());
                GATE_OFF.with(|g| g.set(false));
                let after = all(&w.top.join("out"));
                let case = format!("{}{} (asked: {asked})", name.display(), if to_a_folder { " to a folder" } else { "" });
                if before != after {
                    wrong.push(format!("{case}: changed outside"));
                }
                if all(&w.ws).iter().any(|l| l.contains(THEIRS)) {
                    wrong.push(format!("{case}: text from outside is in the workspace"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} {wrong:#?}", wrong.len());
}

/// The same workspace without a link: everything gets to its place, and each
/// move is done.
#[test]
fn a_workspace_held_to_its_folder_is_moved_when_nothing_is_a_link() {
    let w = Ws::new();
    lay(&w, ".k2");
    // One name left for the template.
    fs::remove_dir_all(w.ws.join(".k2/skills/qa-template07")).unwrap();
    w.fence();
    start(&w.path());
    let now = all(&w.ws.join(".k2"));
    for there in ["inbox/a.md a", "inbox/active/b.md b", "inbox/done/c.md c", "inbox/task.md t", "skills/writing/SKILL.md writing", "heartbeats/daily/WAKEUP.md wake"] {
        assert!(now.contains(&there.to_string()), "{there}: {now:#?}");
    }
    assert!(w.ws.join(".k2/skills/qa-template07/SKILL.md").is_file());
    for gone in ["agents", "agent-templates", "work", "skills/k2so", ".regen-in-flight", "wakeup.md", "notes/a.k2-tmp.1"] {
        assert!(!w.ws.join(".k2").join(gone).exists(), "{gone}");
    }
    assert!(!w.ws.join(".claude/skills/k2so").exists() && !w.ws.join(".pi/skills/k2so").exists() && !w.ws.join(".opencode/agent/k2so.md").exists());
    for mark in [".unification-0.37.0-done", ".work-to-inbox-migration-v1-done", ".skills-consolidation-v1-done"] {
        assert!(w.ws.join(".k2").join(mark).is_file(), "{mark}");
    }
}

/// An item that can't be moved: it and the rest of `work` stay, nothing is
/// marked, and the next start finishes it.
#[test]
fn work_that_cant_be_moved_stays_and_isnt_marked() {
    let w = Ws::new();
    w.put("ws/.k2/work/inbox/a.md", "a");
    w.put("ws/.k2/work/done/c.md", "c");
    w.put("ws/.k2/work/plan.txt", "p");
    w.put("ws/.k2/inbox/done", "a file where the folder goes");
    let r = inbox(&w.path());
    assert!(!r.errors.is_empty() && !r.trashed_work_root, "{r:?}");
    assert_eq!(fs::read_to_string(w.ws.join(".k2/work/done/c.md")).unwrap(), "c");
    assert!(w.ws.join(".k2/work/plan.txt").is_file());
    assert!(!moves_taken(&w, ".work-to-inbox-migration-v1-done"));
    fs::remove_file(w.ws.join(".k2/inbox/done")).unwrap();
    let r = inbox(&w.path());
    assert!(r.errors.is_empty() && r.trashed_work_root, "{r:?}");
    assert_eq!(fs::read_to_string(w.ws.join(".k2/inbox/done/c.md")).unwrap(), "c");
    assert!(moves_taken(&w, ".work-to-inbox-migration-v1-done"));
}

fn moves_taken(w: &Ws, mark: &str) -> bool {
    fs::symlink_metadata(w.ws.join(".k2").join(mark)).is_ok()
}

/// The same for a file of an agent whose skill has a folder of that name.
#[test]
fn an_agent_that_cant_be_merged_stays_and_isnt_marked() {
    let w = Ws::new();
    w.put("ws/.k2/agents/x/AGENT.md", "role");
    w.put("ws/.k2/agents/x/docs", "a file");
    w.put("ws/.k2/skills/x/docs/a.md", "a folder");
    let r = skills(&w.path());
    assert!(!r.errors.is_empty() && !r.trashed_agents, "{r:?}");
    assert_eq!(fs::read_to_string(w.ws.join(".k2/agents/x/docs")).unwrap(), "a file");
    assert!(!moves_taken(&w, ".skills-consolidation-v1-done"));
    fs::rename(w.ws.join(".k2/skills/x/docs"), w.ws.join(".k2/skills/x/docs-before")).unwrap();
    let r = skills(&w.path());
    assert!(r.errors.is_empty() && r.trashed_agents, "{r:?}");
    assert_eq!(fs::read_to_string(w.ws.join(".k2/skills/x/docs")).unwrap(), "a file");
    assert!(moves_taken(&w, ".skills-consolidation-v1-done"));
}

/// Not held to its folder: the links a person made keep working.
#[test]
fn a_persons_own_links_keep_working() {
    // The inbox and the heartbeats are kept elsewhere.
    let w = Ws::new();
    w.put("ws/.k2/work/done/c.md", "c");
    w.put("ws/.k2/agents/x/AGENT.md", "role");
    w.put("ws/.k2/agents/x/heartbeats/nightly/WAKEUP.md", "wake");
    w.put("tray/note.md", "n");
    w.put("beats/other/WAKEUP.md", "o");
    w.link("ws/.k2/inbox", "tray");
    w.link("ws/.k2/heartbeats", "beats");
    let r = inbox(&w.path());
    assert!(r.errors.is_empty() && r.trashed_work_root, "{r:?}");
    let r = skills(&w.path());
    assert!(r.errors.is_empty(), "{r:?}");
    assert_eq!(fs::read_to_string(w.top.join("tray/done/c.md")).unwrap(), "c");
    assert_eq!(fs::read_to_string(w.top.join("beats/x-nightly/WAKEUP.md")).unwrap(), "wake");
    assert!(w.ws.join(".k2/inbox").is_symlink() && w.ws.join(".k2/heartbeats").is_symlink());

    // K5's old skill goes from a skills folder that is shared.
    let w = Ws::new();
    w.put("shared/k2so/SKILL.md", "old");
    w.put("shared/mine/SKILL.md", "mine");
    w.link("ws/.claude/skills", "shared");
    crate::workspace::skill_regen::reap_old_workspace_skill_shape(&w.path());
    assert_eq!(all(&w.top.join("shared")), ["mine /", "mine/SKILL.md mine"]);

    // The dot folder keeps its link under its new name.
    let w = Ws::new();
    w.put("synced/PROJECT.md", "p");
    w.link("ws/.k2so", "synced");
    assert!(crate::workspace::dot_dir_migration::migrate_workspace_dot_dir(&w.ws).renamed);
    assert!(w.ws.join(".k2").is_symlink());
    assert_eq!(all(&w.top.join("synced")), ["PROJECT.md p"]);

    // A shared role gets the new word where it is.
    let w = Ws::new();
    w.put("roles/eng.md", "---\ntype: pod-member\n---\neng and more\n");
    w.link("ws/.k2/agents/eng/AGENT.md", "roles/eng.md");
    assert_eq!(crate::migrations::legacy_agent_types_v1::rewrite_workspace(&w.ws), 1);
    assert_eq!(fs::read_to_string(w.top.join("roles/eng.md")).unwrap(), "---\ntype: agent-template\n---\neng and more\n");
    assert!(w.ws.join(".k2/agents/eng/AGENT.md").is_symlink());
}

/// A `.k2so` that is a link stays, and isn't counted as moved.
#[test]
fn a_held_workspace_keeps_a_linked_dot_folder_as_it_is() {
    let w = Ws::new();
    w.put("synced/PROJECT.md", "p");
    w.link("ws/.k2so", "synced");
    w.fence();
    let r = crate::workspace::dot_dir_migration::migrate_workspace_dot_dir(&w.ws);
    assert!(!r.renamed && r.left(), "{r:?}");
    assert!(w.ws.join(".k2so").is_symlink());
}

/// A name in the list of heartbeats that is more than a name.
#[test]
fn a_heartbeat_is_taken_only_by_a_plain_name() {
    let w = Ws::new();
    w.put("ws/.k2/agent/ROLE.md", "r");
    w.put("ws/.k2/agent/WAKEUP.md", "w");
    w.put("ws/.k2/agent/heartbeats/daily/WAKEUP.md", "wake");
    let names = ["..", "../..", ".", "", "a/b", "daily/", "/daily"];
    {
        let db = crate::db::shared();
        let conn = db.lock();
        for n in names {
            crate::db::schema::AgentHeartbeat::insert(&conn, &format!("odd {n}"), "w", n, "daily", "{}", ".k2/x/WAKEUP.md", true).unwrap();
        }
    }
    let may = heartbeats(&w.path());
    assert!(may.is_all() && may.take("daily".as_ref()));
    for n in names {
        assert!(!may.take(n.as_ref()), "{n:?}");
    }
    crate::workspace::migrations::repair_mismigrated_heartbeats(&w.path());
    assert!(w.ws.join(".k2/agent/ROLE.md").is_file());
    assert!(w.ws.join(".k2/heartbeats/daily/WAKEUP.md").is_file());
    // The same where only listed ones are taken.
    w.link("ws/.k2/agents", "out");
    let may = heartbeats(&w.path());
    assert!(!may.is_all() && !may.is_nothing() && may.take("daily".as_ref()));
    for n in names {
        assert!(!may.take(n.as_ref()), "{n:?}");
    }
}

/// A case change behind a link isn't made, with or without a fence.
#[test]
fn old_file_names_change_only_in_the_workspaces_own_folders() {
    let w = Ws::new();
    w.put("ws/.k2/agents/x/wakeup.md", "w");
    crate::workspace::migrations::migrate_filenames_to_uppercase(&w.path());
    assert_eq!(all(&w.ws.join(".k2/agents/x")), ["WAKEUP.md w"]);
    let w = Ws::new();
    w.put("out/x/wakeup.md", "w");
    w.link("ws/.k2/agents", "out");
    crate::workspace::migrations::migrate_filenames_to_uppercase(&w.path());
    assert_eq!(all(&w.top.join("out")), ["x /", "x/wakeup.md w"]);
}

/// In a home folder that is a workspace, `agents` and `agent-templates` are
/// K5's own: nothing of them, not even a name, gets into the skills.
#[test]
fn a_home_workspace_leaves_the_products_folders_alone() {
    let home = crate::test_env::TempHome::new();
    let _db = crate::db::scoped_for_test();
    let dot = crate::workspace_dot_dir(home.path());
    let p = home.path().to_string_lossy().into_owned();
    crate::db::shared().lock().execute("INSERT INTO projects (id, name, path, isolation_mode) VALUES ('h', 'h', ?1, 'off')", [&p]).unwrap();
    for d in ["agents/one/tmp", "agent-templates/qa/docs"] {
        fs::create_dir_all(dot.join(d)).unwrap();
    }
    fs::create_dir_all(dot.join("skills")).unwrap();
    fs::write(dot.join("skills/writing.md"), "w").unwrap();
    let r = skills(&p);
    assert!(r.errors.is_empty() && !r.unfinished, "{r:?}");
    assert_eq!(all_plain(&dot.join("skills")), ["writing"]);
    assert!(dot.join("agents/one/tmp").is_dir() && dot.join("agent-templates/qa/docs").is_dir());
    assert!(moves::is_file(&dot.join(".skills-consolidation-v1-done")));
    assert!(crate::migrations::unification_0_37_0::run_unification(&p, "manager").unwrap().already_done);
}

fn all_plain(dir: &Path) -> Vec<String> {
    fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()
}

/// A folder that can't be listed, and a heartbeat whose place is taken: the
/// agents stay, and nothing is marked.
#[test]
fn what_cant_be_read_or_placed_stays() {
    use std::os::unix::fs::PermissionsExt;
    let w = Ws::new();
    w.put("ws/.k2/agents/x/notes.md", "n");
    w.put("ws/.k2/skills/x/SKILL.md", "s");
    let closed = w.ws.join(".k2/agents/x");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o300)).unwrap();
    GATE_OFF.with(|g| g.set(true));
    let r = skills(&w.path());
    GATE_OFF.with(|g| g.set(false));
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(r.unfinished && !r.trashed_agents, "{r:?}");
    assert!(w.ws.join(".k2/agents/x/notes.md").is_file() && !moves_taken(&w, ".skills-consolidation-v1-done"));

    let w = Ws::new();
    w.put("ws/.k2/agents/x/AGENT.md", "role");
    w.put("ws/.k2/agents/x/heartbeats/nightly/WAKEUP.md", "mine");
    w.put("ws/.k2/heartbeats/x-nightly/WAKEUP.md", "there");
    let r = skills(&w.path());
    assert!(r.unfinished && !r.trashed_agents && !moves_taken(&w, ".skills-consolidation-v1-done"), "{r:?}");
    assert!(all(&w.ws.join(".k2")).iter().any(|l| l.ends_with("nightly/WAKEUP.md mine")));
}

/// An agent merged into a skill that is there: its heartbeats go to the
/// workspace, not into the skill.
#[test]
fn heartbeats_of_a_merged_agent_get_to_their_place() {
    let w = Ws::new();
    w.put("ws/.k2/agents/x/AGENT.md", "role");
    w.put("ws/.k2/agents/x/heartbeats/nightly/WAKEUP.md", "wake");
    w.put("ws/.k2/skills/x/SKILL.md", "s");
    let r = skills(&w.path());
    assert!(!r.unfinished && r.heartbeats_migrated == 1, "{r:?}");
    assert_eq!(fs::read_to_string(w.ws.join(".k2/heartbeats/x-nightly/WAKEUP.md")).unwrap(), "wake");
}

/// K5's own folder put into a workspace that isn't the home folder: the same.
#[test]
fn a_workspace_that_holds_the_products_folder_leaves_it_alone() {
    let _home = crate::test_env::TempHome::new();
    let w = Ws::new();
    w.put("ws/.k2/agents/one/tmp/x", "x");
    w.put("ws/.k2/agents/one/AGENT.md", "---\nname: one\ntype: custom\n---\n");
    w.put("ws/.k2/agent-templates/qa/AGENT.md", "qa");
    assert!(!in_products_folder(&w.path()));
    let _own = crate::test_env::EnvVar::set("K5_HOME_OVERRIDE", w.ws.join(".k2"));
    assert!(in_products_folder(&w.path()));
    let before = all(&w.ws.join(".k2/agents"));
    let r = crate::migrations::unification_0_37_0::run_unification(&w.path(), "off");
    assert!(r.is_ok_and(|r| r.already_done));
    let r = skills(&w.path());
    assert!(!r.trashed_agents && !r.trashed_agent_templates && r.instances_moved == 0 && r.templates_moved == 0, "{r:?}");
    assert_eq!(all(&w.ws.join(".k2/agents")), before);
    assert!(w.ws.join(".k2/agent-templates/qa/AGENT.md").is_file());
}

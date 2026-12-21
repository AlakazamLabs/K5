//! Agent delegation — DEPRECATED in Phase 2.1 (0.39.0g).
//!
//! Pre-Phase-2.1, K2SO owned the spawn lifecycle for delegated sub-agents:
//! the daemon (or the UI Delegate button) called
//! [`k2_agents_delegate`] which created a worktree, registered it,
//! moved the work item into the agent's `active/`, generated CLAUDE.md,
//! and returned a launch JSON the caller used to spawn `claude` in the
//! new worktree.
//!
//! Phase 2.1 (PRD A23) reframed delegation as a harness responsibility:
//! K2 no longer spawns sub-agent processes; the parent harness owns
//! the spawn and K2 just tracks the workspace state. The four public
//! frontmatter helpers ([`add_worktree_to_frontmatter`],
//! [`strip_worktree_from_frontmatter`], [`update_assigned_by`],
//! [`shorten_slug`]) are still used by the review queue (`reviews.rs`)
//! and the legacy `agent_launch` path; they're preserved with
//! `#[deprecated]` annotations so callers see compiler warnings at
//! every use site. The top-level [`k2_agents_delegate`] is kept
//! for the daemon's `agents_routes.rs` delegate route + the
//! `agent_launch` inbox-delegate branch — both will be retired in
//! Phase 2.5d.
//!
//! Relocated to `deprecated/` in Phase 2.5c (0.39.0h) so the module
//! tree advertises this surface as retired.

use std::path::PathBuf;

use crate::skills::content::generate_agent_claude_md_content;
use crate::workspace::agent_identity::agent_dir;
use crate::workspace::scheduler::agent_work_dir;
use crate::workspace::own_file;
use crate::workspace::work_item::read_work_item;
use crate::brand::CLI_NAME;

/// Shorten a slug to a maximum length, breaking at word boundaries.
/// Strips common filler prefixes (`bug-`, `feature-`, `task-`).
#[deprecated(
    since = "0.39.0",
    note = "Harness owns spawn lifecycle post-Phase-2.1; see Phase 2.1 PRD A23"
)]
pub fn shorten_slug(slug: &str, max_len: usize) -> String {
    let stripped = slug
        .strip_prefix("bug-")
        .or_else(|| slug.strip_prefix("feature-"))
        .or_else(|| slug.strip_prefix("task-"))
        .unwrap_or(slug);

    if stripped.len() <= max_len {
        return stripped.to_string();
    }

    let truncated = &stripped[..max_len];
    match truncated.rfind('-') {
        Some(pos) if pos > max_len / 2 => truncated[..pos].to_string(),
        _ => truncated.to_string(),
    }
}

/// Overwrite the `assigned_by:` frontmatter field (creating the field
/// is not this fn's job — caller ensures it exists).
#[deprecated(
    since = "0.39.0",
    note = "Harness owns spawn lifecycle post-Phase-2.1; see Phase 2.1 PRD A23"
)]
pub fn update_assigned_by(content: &str, new_value: &str) -> String {
    if content.starts_with("---") {
        if let Some(end) = content[3..].find("---") {
            let frontmatter = &content[3..3 + end];
            let rest = &content[3 + end..];
            let updated_fm: String = frontmatter
                .lines()
                .map(|line| {
                    if line.starts_with("assigned_by:") {
                        format!("assigned_by: {}", new_value)
                    } else {
                        line.to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            return format!("---{}{}", updated_fm, rest);
        }
    }
    content.to_string()
}

/// Stamp `worktree_path:` and `branch:` onto a work item's frontmatter.
/// Called when moving an item from `inbox/` to `active/` during
/// delegate.
#[deprecated(
    since = "0.39.0",
    note = "Harness owns spawn lifecycle post-Phase-2.1; see Phase 2.1 PRD A23"
)]
pub fn add_worktree_to_frontmatter(
    content: &str,
    worktree_path: &str,
    branch: &str,
) -> String {
    if content.starts_with("---") {
        if let Some(end_idx) = content[3..].find("---") {
            let frontmatter = &content[3..3 + end_idx];
            let body = &content[3 + end_idx + 3..];
            return format!(
                "---\n{}worktree_path: {}\nbranch: {}\n---{}",
                frontmatter, worktree_path, branch, body
            );
        }
    }
    content.to_string()
}

/// Strip `worktree_path:` and `branch:` from frontmatter. Called on
/// rejection/retry so the re-queued work item doesn't reference a
/// worktree that was cleaned up.
#[deprecated(
    since = "0.39.0",
    note = "Harness owns spawn lifecycle post-Phase-2.1; see Phase 2.1 PRD A23"
)]
pub fn strip_worktree_from_frontmatter(content: &str) -> String {
    if content.starts_with("---") {
        if let Some(end_idx) = content[3..].find("---") {
            let frontmatter = &content[3..3 + end_idx];
            let body = &content[3 + end_idx + 3..];
            let cleaned: String = frontmatter
                .lines()
                .filter(|line| {
                    !line.starts_with("worktree_path:") && !line.starts_with("branch:")
                })
                .collect::<Vec<_>>()
                .join("\n");
            return format!("---\n{}\n---{}", cleaned.trim(), body);
        }
    }
    content.to_string()
}

/// Write the worktree's `CLAUDE.md` and the active work item, then take the
/// `source` out of the inbox. Each file is written as the workspace's own
/// ([`own_file::write`]): only inside it, and a link at the file's name (a
/// repository's `CLAUDE.md` that leads to its `AGENTS.md`) is replaced,
/// never followed. On an error the active folder is as it was.
fn place_task(
    project_path: &str,
    source: &std::path::Path,
    (claude_md_path, claude_md): (&std::path::Path, &str),
    (active_file, item): (&std::path::Path, &str),
) -> Result<(), String> {
    own_file::write(project_path, claude_md_path, claude_md)?;
    let before = own_file::body(project_path, active_file)?;
    own_file::write(project_path, active_file, item)?;
    // **0.37.6:** route to recycle bin. The work item content is
    // already preserved in `active_file` via the write above, but
    // the SOURCE was a user-authored task description — sending to
    // Trash gives the user a recovery path if they want to undelegate.
    crate::safe_delete::trash(source).map_err(|e| {
        let undone = match &before {
            Some(text) => own_file::write(project_path, active_file, text),
            None => own_file::remove(project_path, active_file),
        };
        if let Err(e) = undone {
            log_debug!("[delegate] the active copy stays: {e}");
        }
        format!("The work item couldn't be taken out of the inbox ({e}).")
    })
}

/// Take a worktree made for a task that wasn't handed over away again, and
/// its branch, so the same task can be handed over later.
fn undo_worktree(project_path: &str, made: &crate::git::WorktreeCreateResult) -> Result<(), String> {
    crate::git::remove_worktree(project_path, &made.path, true)?;
    crate::git::delete_branch(project_path, &made.branch)
}

/// Delegate a work item from the workspace inbox to a specific agent.
///
/// Creates the worktree, writes `CLAUDE.md` into its root, moves the work
/// file into the agent's `active/` folder, registers the worktree in the
/// DB, and returns the launch JSON (same shape as the manual "Launch"
/// path: `command`, `args`, `cwd`, `claudeMdPath`, `agentName`,
/// `worktreePath`, `branch`, `taskFile`). When a step fails, the work item
/// is still where it was and the new worktree is removed again.
///
/// Intended callers:
/// - Manager's UI "Delegate" button (via `#[tauri::command]` wrapper
///   still in `src-tauri/src/commands/k2so_agents.rs`).
/// - `k2_agents_build_launch` when an agent's inbox has work but
///   no active worktree yet.
#[deprecated(
    since = "0.39.0",
    note = "Harness owns spawn lifecycle post-Phase-2.1; see Phase 2.1 PRD A23"
)]
pub fn k2_agents_delegate(
    project_path: String,
    target_agent: String,
    source_file: String,
) -> Result<serde_json::Value, String> {
    let source = PathBuf::from(&source_file);
    if !source.exists() {
        return Err(format!("Source file does not exist: {}", source_file));
    }

    let agent_d = agent_dir(&project_path, &target_agent);
    if !agent_d.exists() {
        return Err(format!("Target agent '{}' does not exist", target_agent));
    }

    let content = crate::workspace::work_item::safe_read_to_string(&source)?;
    let item = read_work_item(&source, "inbox")
        .ok_or_else(|| "Could not parse work item".to_string())?;

    // The task's CLAUDE.md, composed before anything is made.
    let claude_md =
        generate_agent_claude_md_content(&project_path, &target_agent, Some(&item))?;

    // 1. Create a worktree for this task
    let full_slug = item.filename.trim_end_matches(".md");
    let task_slug = shorten_slug(full_slug, 40);
    let branch_name = format!("agent/{}/{}", target_agent, task_slug);
    // A typed refusal (`git_config_runs_programs`: trust the workspace
    // first) keeps its code at the front, so the route can answer it.
    let worktree = crate::git::create_worktree(&project_path, &branch_name).map_err(|e| {
        if crate::git::refusal::code_of(&e).is_some() {
            e
        } else {
            format!("Failed to create worktree: {}", e)
        }
    })?;

    // 2. The worktree's CLAUDE.md, then the work item with the worktree in
    //    it: nothing is moved until the worktree is ready.
    let claude_md_path = PathBuf::from(&worktree.path).join("CLAUDE.md");
    let updated = update_assigned_by(&content, "delegated");
    let updated = add_worktree_to_frontmatter(&updated, &worktree.path, &worktree.branch);
    let active_file = agent_work_dir(&project_path, &target_agent, "active").join(&item.filename);
    if let Err(why) = place_task(&project_path, &source, (&claude_md_path, &claude_md), (&active_file, &updated)) {
        let left = undo_worktree(&project_path, &worktree).err().map(|e| format!(" The new worktree at {} stays: {e}", worktree.path));
        return Err(format!("{why} The work item is still where it was.{}", left.unwrap_or_default()));
    }

    // 3. Register the worktree as a workspace in the DB so it appears
    // in the sidebar. Matches the git_create_worktree schema used by
    // the Tauri sidebar: (id, project_id, name, type, branch,
    // tab_order, worktree_path).
    {
        let db = crate::db::shared();
        let conn = db.lock();
        if let Ok(project_id) = conn.query_row(
            "SELECT id FROM projects WHERE path = ?1",
            rusqlite::params![project_path],
            |row| row.get::<_, String>(0),
        ) {
            let ws_id = uuid::Uuid::new_v4().to_string();
            let max_order: i32 = conn
                .query_row(
                    "SELECT COALESCE(MAX(tab_order), -1) + 1 FROM workspaces WHERE project_id = ?1",
                    rusqlite::params![project_id],
                    |row| row.get(0),
                )
                .unwrap_or(0);
            if let Err(e) = conn.execute(
                "INSERT INTO workspaces (id, project_id, name, type, branch, tab_order, worktree_path) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![
                    ws_id,
                    project_id,
                    worktree.branch,
                    "worktree",
                    worktree.branch,
                    max_order,
                    worktree.path
                ],
            ) {
                log_debug!("[delegate] Failed to register worktree in DB: {}", e);
            }
        }
    }

    // 4. Build the launch command for the frontend.
    // Workspace States retired — completion always goes to human review
    // (formerly gated default when no state was set).
    let completion_protocol = format!(
        "When done:\n\
        1. Commit all your changes to branch `{branch}`\n\
        2. Run: `{CLI_NAME} agent complete --agent {agent} --file {filename}`\n\
        This will move your work to done and flag it for human review.\n\
        3. Notify the workspace manager that your work is ready for review:\n\
        Run `{CLI_NAME} connections list` to find the manager's workspace,\n\
        then run: `{CLI_NAME} msg <manager-workspace> \"Ready for review: {title}. Branch: {branch}\"`",
        agent = target_agent, branch = worktree.branch, filename = item.filename, title = item.title,
    );

    let task_instructions = format!(
        "\n\n## Your Current Assignment\n\n\
        You are working in a dedicated worktree at `{wt_path}` on branch `{branch}`.\n\n\
        **{title}** (priority: {priority})\n\n\
        Read the full task file at `.k2so/agents/{agent}/work/active/{filename}` for details and acceptance criteria.\n\n\
        ## Completion Protocol\n\n\
        {completion_protocol}",
        agent = target_agent,
        wt_path = worktree.path,
        branch = worktree.branch,
        title = item.title,
        priority = item.priority,
        filename = item.filename,
        completion_protocol = completion_protocol,
    );

    let full_system_prompt = format!("{}\n{}", claude_md, task_instructions);

    let kickoff = format!(
        "Read your task file at `{}` and begin implementing the fix. \
        Commit your work as you go.",
        agent_work_dir(&project_path, &target_agent, "active")
            .join(&item.filename)
            .to_string_lossy()
    );

    Ok(serde_json::json!({
        "command": "claude",
        "args": ["--dangerously-skip-permissions", "--append-system-prompt", full_system_prompt, kickoff],
        "cwd": worktree.path,
        "claudeMdPath": claude_md_path.to_string_lossy(),
        "agentName": target_agent,
        "worktreePath": worktree.path,
        "branch": worktree.branch,
        "taskFile": item.filename,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shorten_slug_strips_common_prefixes() {
        assert_eq!(shorten_slug("bug-fix-auth", 40), "fix-auth");
        assert_eq!(shorten_slug("feature-new-ui", 40), "new-ui");
        assert_eq!(shorten_slug("task-do-x", 40), "do-x");
    }

    #[test]
    fn shorten_slug_truncates_on_word_boundary() {
        let slug = "the-quick-brown-fox-jumps-over-the-lazy-dog";
        let short = shorten_slug(slug, 20);
        // Should not chop a word in half.
        assert!(!short.contains("fo") || short.ends_with("fox"));
        assert!(short.len() <= 20);
    }

    #[test]
    fn update_assigned_by_rewrites_field() {
        let content = "---\ntitle: t\nassigned_by: user\n---\nbody";
        let updated = update_assigned_by(content, "delegated");
        assert!(updated.contains("assigned_by: delegated"));
        assert!(!updated.contains("assigned_by: user"));
    }

    #[test]
    fn add_worktree_to_frontmatter_appends_fields() {
        let content = "---\ntitle: t\n---\nbody";
        let stamped = add_worktree_to_frontmatter(content, "/tmp/wt", "agent/foo/x");
        assert!(stamped.contains("worktree_path: /tmp/wt"));
        assert!(stamped.contains("branch: agent/foo/x"));
    }

    #[test]
    fn strip_worktree_removes_fields() {
        let content = "---\ntitle: t\nworktree_path: /tmp/wt\nbranch: x\n---\nbody";
        let stripped = strip_worktree_from_frontmatter(content);
        assert!(!stripped.contains("worktree_path"));
        assert!(!stripped.contains("branch:"));
        assert!(stripped.contains("title: t"));
    }

    /// A repository with one commit holding `files`, its agent, and a work
    /// item in its inbox; registered with this isolation and sandbox mode.
    #[cfg(unix)]
    struct Ws {
        _home: crate::test_env::TempHome,
        _db: crate::db::TestDbGuard,
        root: PathBuf,
        item: PathBuf,
    }

    #[cfg(unix)]
    const ITEM: &str = "---\ntitle: Fix the widget\npriority: high\n---\nPlease fix it.\n";

    #[cfg(unix)]
    impl Ws {
        fn new(isolation: &str, sandbox: Option<&str>, files: impl Fn(&std::path::Path)) -> Ws {
            let home = crate::test_env::TempHome::new();
            let db = crate::db::scoped_for_test();
            let root = dunce::canonicalize(home.path()).unwrap().join("ws");
            std::fs::create_dir_all(root.join(".k2so/agent")).unwrap();
            std::fs::create_dir_all(root.join(".k2so/inbox")).unwrap();
            std::fs::write(root.join(".k2so/agent/AGENT.md"), "---\nname: helper\ntype: custom\nrole: test\n---\n\n# helper\n").unwrap();
            std::fs::write(root.join("AGENTS.md"), "the repository's own\n").unwrap();
            files(&root);
            let ws = Ws { item: root.join(".k2so/inbox/fix-widget.md"), root, _home: home, _db: db };
            std::fs::write(&ws.item, ITEM).unwrap();
            ws.git(&["init", "-q"]);
            ws.commit();
            crate::db::shared()
                .lock()
                .execute(
                    "INSERT INTO projects (id, name, path, isolation_mode, sandbox_fs_mode) VALUES ('p1', 'ws', ?1, ?2, ?3)",
                    rusqlite::params![ws.root.to_string_lossy(), isolation, sandbox],
                )
                .unwrap();
            ws
        }

        fn git(&self, args: &[&str]) {
            let st = std::process::Command::new("git").args(args).current_dir(&self.root).status().expect("git");
            assert!(st.success(), "git {args:?}");
        }

        fn commit(&self) {
            self.git(&["add", "-A", "--", ":!.k2so"]);
            self.git(&["-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "files"]);
        }

        fn delegate(&self) -> Result<serde_json::Value, String> {
            k2_agents_delegate(self.root.to_string_lossy().into(), "helper".into(), self.item.to_string_lossy().into())
        }

        fn active(&self) -> PathBuf {
            agent_work_dir(&self.root.to_string_lossy(), "helper", "active").join("fix-widget.md")
        }

        fn worktree_rows(&self) -> i64 {
            crate::db::shared().lock().query_row("SELECT COUNT(*) FROM workspaces WHERE worktree_path IS NOT NULL", [], |r| r.get(0)).unwrap()
        }
    }

    /// The worktree has the task's CLAUDE.md, and the item is active: behind
    /// a folder fence, where sandboxed sessions are set up, and without
    /// either. A `CLAUDE.md` the repository keeps as a link is replaced by
    /// the task's; what it led to is as it was.
    #[cfg(unix)]
    #[test]
    fn a_task_is_handed_over_whatever_the_isolation_and_a_linked_claude_md_is_replaced() {
        for (isolation, sandbox) in [("off", None), ("fence", None), ("off", Some("overlay"))] {
            for linked in [false, true] {
                let ws = Ws::new(isolation, sandbox, |root| {
                    if linked {
                        std::os::unix::fs::symlink("AGENTS.md", root.join("CLAUDE.md")).unwrap();
                    }
                });
                let v = ws.delegate().unwrap_or_else(|e| panic!("{isolation} {sandbox:?} linked={linked}: {e}"));
                let wt = PathBuf::from(v["worktreePath"].as_str().expect("a worktree"));
                let md = wt.join("CLAUDE.md");
                assert!(std::fs::symlink_metadata(&md).unwrap().is_file(), "a file of its own");
                assert!(std::fs::read_to_string(&md).unwrap().contains("helper"), "the task's");
                assert_eq!(std::fs::read_to_string(wt.join("AGENTS.md")).unwrap(), "the repository's own\n");
                assert!(!ws.item.exists() && std::fs::read_to_string(ws.active()).unwrap().contains("worktree_path: "), "moved");
                assert_eq!(ws.worktree_rows(), 1);
            }
        }
    }

    /// The worktree's file can't be written (the repository has a folder at
    /// that name): the item stays in the inbox, nothing of the worktree is
    /// left, and the same task can be handed over once that is put right.
    #[cfg(unix)]
    #[test]
    fn when_the_worktrees_file_cant_be_written_the_item_stays_in_the_inbox() {
        let ws = Ws::new("off", None, |root| {
            std::fs::create_dir_all(root.join("CLAUDE.md")).unwrap();
            std::fs::write(root.join("CLAUDE.md/part.md"), "x").unwrap();
        });
        let e = ws.delegate().expect_err("a folder at that name");
        assert!(e.contains("CLAUDE.md") && e.contains("The work item is still where it was."), "{e}");
        assert!(!e.contains("stays:"), "the worktree went too: {e}");
        assert_eq!(std::fs::read_to_string(&ws.item).unwrap(), ITEM, "the item, unchanged");
        assert!(!ws.active().exists() && ws.worktree_rows() == 0);
        assert_eq!(crate::git::list_worktrees(&ws.root.to_string_lossy()).len(), 1, "only the main one");

        std::fs::remove_dir_all(ws.root.join("CLAUDE.md")).unwrap();
        ws.commit();
        ws.delegate().expect("the same task, handed over");
        assert!(!ws.item.exists() && ws.active().exists());
    }

    /// A branch and a worktree of the task's name, somebody's: the task isn't
    /// handed over, and they are as they were.
    #[cfg(unix)]
    #[test]
    fn an_existing_branch_or_worktree_stops_it_and_is_left() {
        let ws = Ws::new("off", None, |_| {});
        let wt = ws.root.join(".worktrees/agent-helper-fix-widget");
        ws.git(&["worktree", "add", "-q", "-b", "agent/helper/fix-widget", wt.to_str().unwrap()]);
        std::fs::write(wt.join("theirs.txt"), "theirs").unwrap();
        let there = || {
            assert_eq!(std::fs::read_to_string(&ws.item).unwrap(), ITEM, "the item, unchanged");
            assert!(!ws.active().exists());
            assert!(crate::git::list_worktrees(&ws.root.to_string_lossy()).iter().any(|w| w.branch == "agent/helper/fix-widget") && wt.join("theirs.txt").exists());
        };
        ws.delegate().expect_err("the branch is somebody's");
        there();
        // The folder alone, under another branch.
        ws.git(&["-C", wt.to_str().unwrap(), "branch", "-m", "theirs"]);
        ws.delegate().expect_err("the folder is somebody's");
        assert_eq!(std::fs::read_to_string(wt.join("theirs.txt")).unwrap(), "theirs");
        assert!(ws.item.exists() && !ws.active().exists());
    }

    /// The same task twice at once: one hands it over, and the other takes
    /// nothing of it away.
    #[cfg(unix)]
    #[test]
    fn two_at_once_one_wins_and_keeps_its_worktree() {
        let ws = Ws::new("off", None, |_| {});
        let start = std::sync::Arc::new(std::sync::Barrier::new(2));
        let runs: Vec<_> = (0..2)
            .map(|_| {
                let (start, db) = (start.clone(), crate::db::scoped_handle_for_test().expect("this test's"));
                let (root, item) = (ws.root.to_string_lossy().into_owned(), ws.item.to_string_lossy().into_owned());
                std::thread::spawn(move || {
                    crate::db::with_scoped_handle(db, || {
                        start.wait();
                        k2_agents_delegate(root, "helper".into(), item)
                    })
                })
            })
            .collect();
        let got: Vec<_> = runs.into_iter().map(|r| r.join().expect("no panic")).collect();
        let won: Vec<_> = got.iter().filter_map(|r| r.as_ref().ok()).collect();
        assert_eq!(won.len(), 1, "{got:?}");
        let wt = PathBuf::from(won[0]["worktreePath"].as_str().expect("a worktree"));
        assert!(std::fs::read_to_string(wt.join("CLAUDE.md")).unwrap().contains("helper"));
        assert!(!ws.item.exists() && ws.active().exists());
        assert_eq!((ws.worktree_rows(), crate::git::list_worktrees(&ws.root.to_string_lossy()).len()), (1, 2));
    }
}

//! Which of Claude Code's folders hold a workspace's chats: the one place
//! that decides it.
//!
//! Claude Code keeps the chats of a folder under `projects/<name>`, the name
//! made of the folder's path ([`claude_project_hash`]: every character but a
//! letter, a digit or `-` is `-`). Two folders can have one name, and a
//! name that merely begins like another is another folder's.
//!
//! So a workspace's are its own name and `<own name>--worktrees-…`, and in
//! them a chat is the workspace's by the folder it names itself
//! ([`ClaudeFolders::has`]).

use super::*;

/// How many folder entries are looked at for another folder of the same
/// name, at most.
const ENTRIES_MAX: usize = 20_000;

thread_local! {
    static AS_FILED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// While it lives, on this thread: a chat that names no folder counts where
/// it is filed when nobody can tell whose it is ([`ClaudeFolders::has`]). For
/// a door where an owner, an Admin or the workspace's agent looks at chats;
/// never where one is chosen, saved, resumed or started.
pub struct AsFiled(bool);

impl AsFiled {
    pub fn when(yes: bool) -> Self {
        Self(AS_FILED.replace(yes))
    }
}

impl Drop for AsFiled {
    fn drop(&mut self) {
        AS_FILED.set(self.0);
    }
}

/// The folder at `root` and its worktrees, as Claude Code files them.
pub struct ClaudeFolders {
    root: String,
    family: Family,
    own: String,
    /// The names already looked for on the disk: is each this workspace's
    /// alone? `None`: it can't be told.
    alone: std::cell::RefCell<HashMap<String, Option<bool>>>,
}

impl ClaudeFolders {
    pub fn of(root: &str) -> Self {
        Self { root: root.to_string(), family: Family::of(root), own: claude_project_hash(root), alone: Default::default() }
    }

    /// The name of the root's own folder.
    pub fn own_name(&self) -> &str {
        &self.own
    }

    /// Could the folder `name` under `projects` be this workspace's?
    pub fn fits(&self, name: &str) -> bool {
        self.worktree_of(name).is_some() || same_name(name, &self.own)
    }

    /// The worktree `name` stands for, as Claude Code writes it.
    pub fn worktree_of<'a>(&self, name: &'a str) -> Option<&'a str> {
        let (own, rest) = name.split_at_checked(self.own.len())?;
        rest.strip_prefix("--worktrees-").filter(|w| same_name(own, &self.own) && !w.is_empty())
    }

    /// This workspace's folders under `projects` (their chats: [`Self::has`]).
    pub fn dirs(&self, projects: &Path) -> Vec<PathBuf> {
        let fits = |p: &PathBuf| p.file_name().is_some_and(|n| self.fits(&n.to_string_lossy()));
        fs::read_dir(projects).into_iter().flatten().flatten().map(|e| e.path()).filter(fits).collect()
    }

    /// Is `file` in any folder whose name is this workspace's or begins with
    /// it? Never says whose it is ([`claude_session_file_exists`]).
    pub(super) fn begins_with_a_folder_of(&self, file: &str) -> bool {
        let begins = |p: &Path| p.file_name().is_some_and(|n| n.to_string_lossy().strip_prefix(self.own.as_str()).is_some_and(|r| r.is_empty() || r.starts_with('-')));
        crate::session_homes::roots(Tool::Claude, "projects")
            .iter()
            .flat_map(|projects| fs::read_dir(projects).into_iter().flatten().flatten().map(|e| e.path()))
            .any(|dir| begins(&dir) && dir.join(file).is_file())
    }

    /// Is the chat in `file` this workspace's? One in a folder of its name
    /// that names another folder of that name isn't. A chat that names no
    /// folder is, when no other folder on this computer has the name; where
    /// that can't be told, it isn't, except [`AsFiled`].
    pub fn has(&self, file: &Path) -> bool {
        let Some(name) = file.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()) else { return false };
        if !self.fits(&name) {
            return false;
        }
        match claude_transcript_cwd(file) {
            Some(cwd) if self.holds(&cwd) => true,
            // Not written from here (a cloned workspace's chats keep the
            // folder of the computer they came from): it counts where it is.
            Some(cwd) if !same_name(&claude_project_hash(&cwd), &name) => true,
            // Another folder of the same name, unless it is this one under
            // the name it had before.
            Some(cwd) => same_name(&name, &self.own) && !Path::new(resolve_root_project_path(&cwd)).exists(),
            None => self
                .alone
                .borrow_mut()
                .entry(name)
                .or_insert_with_key(|name| folders_named(name).map(|found| found.iter().all(|f| self.holds(&f.to_string_lossy()))))
                .unwrap_or(AS_FILED.get()),
        }
    }

    /// Is `folder` the root, a worktree of it, or in one of them?
    fn holds(&self, folder: &str) -> bool {
        let real = |p: &str| dunce::canonicalize(p).ok();
        self.family.has(folder) || matches!((real(folder), real(&self.root)), (Some(f), Some(r)) if f.starts_with(&r))
    }
}

/// One name for two spellings of a folder where the file system makes no
/// difference between them.
fn same_name(a: &str, b: &str) -> bool {
    if cfg!(any(windows, target_os = "macos")) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

/// The folders on this computer that Claude Code would call `name`. Only
/// those whose names still fit are looked in; a link is no folder. `None`:
/// too many to look at, or one can't be read.
fn folders_named(name: &str) -> Option<Vec<PathBuf>> {
    let encoded = |s: &str| s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' }).collect::<String>();
    let mut open: Vec<(PathBuf, &str)> = if cfg!(windows) {
        // `C:\work` is `C--work`.
        let drive = name.get(..1).filter(|d| d.chars().all(|c| c.is_ascii_alphabetic()))?;
        vec![(PathBuf::from(format!("{drive}:\\")), name.get(1..)?.strip_prefix("--")?)]
    } else {
        vec![(PathBuf::from("/"), name.strip_prefix('-')?)]
    };
    let (mut found, mut seen) = (Vec::new(), 0);
    while let Some((dir, rest)) = open.pop() {
        for entry in fs::read_dir(&dir).ok()?.flatten() {
            seen += 1;
            if seen > ENTRIES_MAX {
                return None;
            }
            let part = encoded(&entry.file_name().to_string_lossy());
            let Some((head, tail)) = rest.split_at_checked(part.len()) else { continue };
            if part.is_empty() || !same_name(head, &part) || !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            match tail.strip_prefix('-') {
                _ if tail.is_empty() => found.push(entry.path()),
                Some(more) => open.push((entry.path(), more)),
                None => {}
            }
        }
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_env::TempHome;

    struct Rig {
        home: TempHome,
        base: PathBuf,
    }

    impl Rig {
        fn new() -> Rig {
            let home = TempHome::new();
            let _ = crate::db::init_for_tests();
            let base = dunce::canonicalize(home.path()).unwrap().join("w");
            fs::create_dir_all(&base).unwrap();
            Rig { home, base }
        }

        fn folder(&self, name: &str) -> String {
            let at = self.base.join(name);
            fs::create_dir_all(&at).unwrap();
            at.to_string_lossy().into_owned()
        }

        /// A chat filed under `folder`'s name; `at`: seconds, the newest wins.
        fn chat(&self, folder: &str, cwd: Option<&str>, id: &str, at: u64) -> PathBuf {
            let file = self.home.path().join(".claude/projects").join(claude_project_hash(folder)).join(format!("{id}.jsonl"));
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            let mut line = serde_json::json!({ "type": "user", "message": { "role": "user", "content": id } });
            if let Some(cwd) = cwd {
                line["cwd"] = serde_json::json!(cwd);
            }
            fs::write(&file, format!("{line}\n")).unwrap();
            let when = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000 + at);
            File::options().write(true).open(&file).unwrap().set_modified(when).unwrap();
            file
        }

        /// What the four askers say of `folder`: the list, by id, the newest.
        fn asked(&self, folder: &str, ids: &[&str]) -> (Vec<String>, Vec<String>, Option<String>) {
            let mut listed: Vec<String> = parse_claude_sessions(Some(folder)).unwrap().into_iter().map(|s| s.session_id).collect();
            listed.sort();
            let by_id = ids.iter().filter(|id| resolve_claude_session_file(id, folder).is_some()).map(|id| id.to_string()).collect();
            (listed, by_id, newest_claude_session_on_disk(folder))
        }
    }

    fn all(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    /// A folder keeps its chats under a new name that Claude Code writes the
    /// same, and a cloned workspace those that name the place they came from.
    #[test]
    fn a_renamed_folder_and_a_cloned_one_keep_their_chats() {
        let rig = Rig::new();
        let now = rig.folder("new-name");
        rig.chat(&now, Some(&rig.base.join("new.name").to_string_lossy()), "before", 1);
        rig.chat(&now, Some("/another/computer/app"), "cloned", 2);
        let ids = ["before", "cloned"];
        assert_eq!(rig.asked(&now, &ids), (all(&ids), all(&ids), Some("cloned".into())));
    }

    /// The conversation K2 has on record stays one that can be resumed, also
    /// where it was begun in a folder inside the workspace.
    #[test]
    fn a_recorded_chat_stays() {
        let rig = Rig::new();
        let (app, sub) = (rig.folder("app"), rig.folder("app/sub"));
        rig.chat(&sub, Some(&sub), "in-sub", 1);
        assert!(claude_session_file_exists("in-sub", &app) && !claude_session_file_exists("nowhere", &app));
        assert_eq!(rig.asked(&app, &["in-sub"]), (vec![], vec![], None));
        assert_eq!(rig.asked(&sub, &["in-sub"]).1, all(&["in-sub"]));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_leads_to_the_folders_chats() {
        let rig = Rig::new();
        let app = rig.folder("app");
        let link = rig.base.join("via").to_string_lossy().into_owned();
        std::os::unix::fs::symlink(&app, &link).unwrap();
        rig.chat(&app, Some(&app), "own", 1);
        rig.chat(&app, Some(&link), "by-link", 2);
        rig.chat(&app, None, "quiet", 3);
        let ids = ["by-link", "own", "quiet"];
        for at in [&app, &link] {
            assert_eq!(rig.asked(at, &ids), (all(&ids), all(&ids), Some("quiet".into())), "{at}");
        }
    }

    /// Where the file system makes no difference between upper and lower
    /// case, neither does the name of a folder; elsewhere they are two.
    #[test]
    fn case_counts_where_the_file_system_counts_it() {
        let f = ClaudeFolders::of("/no/such/App");
        assert!(f.fits("-no-such-App") && f.fits("-no-such-App--worktrees-x"));
        let same = cfg!(any(windows, target_os = "macos"));
        assert_eq!((f.fits("-no-such-app"), f.fits("-NO-such-app--worktrees-x")), (same, same));
        assert!(!f.fits("-no-such-App--worktrees-") && !f.fits("-no-such-App-") && !f.fits("-no-such-Ap") && !f.fits("-no-such-Appé"));
    }
}

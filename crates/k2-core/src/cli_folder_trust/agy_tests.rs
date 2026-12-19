//! Antigravity's list of trusted folders: K2 adds the folders it opens, one
//! entry each, and changes nothing else in the file.

use super::*;

/// As agy 1.6.1 writes it, with a setting K2 doesn't know.
const SETTINGS: &str = r#"{
  "model": "Gemini Neon (High)",
  "zz": {"b": 1, "a": [2,  3]},
  "trustedWorkspaces": [
    "/home/alice/theirs"
  ]
}
"#;

struct Home(PathBuf);

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Home {
    fn new(settings: Option<&str>) -> Self {
        let h = Self(std::env::temp_dir().join(format!("k2-agy-trust-{}", uuid::Uuid::new_v4().simple())));
        fs::create_dir_all(h.file().parent().expect("parent")).expect("agy's folder");
        if let Some(s) = settings {
            fs::write(h.file(), s).expect("settings");
        }
        h
    }
    fn path(&self) -> PathBuf {
        dunce::canonicalize(&self.0).expect("home")
    }
    fn file(&self) -> PathBuf {
        self.0.join(".gemini/antigravity-cli/settings.json")
    }
    fn text(&self) -> String {
        fs::read_to_string(self.file()).expect("settings")
    }
    fn list(&self) -> Vec<String> {
        let v: serde_json::Value = serde_json::from_str(&self.text()).expect("json");
        serde_json::from_value(v["trustedWorkspaces"].clone()).expect("a list")
    }
    /// A folder under the home with `files` in it.
    fn folder(&self, name: &str, files: &[&str]) -> String {
        let d = self.path().join(name);
        fs::create_dir_all(&d).expect("folder");
        for f in files {
            let p = d.join(f);
            fs::create_dir_all(p.parent().expect("parent")).expect("dir");
            fs::write(p, "{}").expect("file");
        }
        d.to_string_lossy().into_owned()
    }
}

#[test]
fn one_entry_is_added_and_every_other_byte_stays() {
    let h = Home::new(Some(SETTINGS));
    let ws = h.folder("my work", &[]);
    assert_eq!(write_grants(&h.path(), std::slice::from_ref(&ws)).agy, std::slice::from_ref(&ws));
    assert_eq!(h.list(), ["/home/alice/theirs".to_string(), ws.clone()]);
    let (head, _) = SETTINGS.split_once("\"trustedWorkspaces\"").expect("key");
    assert!(h.text().starts_with(head), "{}", h.text());
    assert!(agy_trusted(&h.path(), &ws));
    // Again: nothing to add, nothing written.
    let before = h.text();
    assert_eq!(write_grants(&h.path(), &[ws]).agy, Vec::<String>::new());
    assert_eq!(h.text(), before);
}

#[test]
fn a_file_without_the_list_gets_one() {
    let h = Home::new(Some("{\"model\": \"m\"}"));
    let ws = h.folder("demo", &[]);
    assert_eq!(grant_agy(&h.path(), std::slice::from_ref(&ws)), std::slice::from_ref(&ws));
    assert_eq!(h.list(), [ws]);
    assert!(h.text().starts_with("{\"model\": \"m\""));
}

/// agy stops on a settings file it can't read, so K2 never makes one, and
/// never touches one it doesn't understand.
#[test]
fn a_missing_or_odd_file_is_left_alone() {
    let h = Home::new(None);
    let ws = h.folder("demo", &[]);
    assert_eq!(grant_agy(&h.path(), std::slice::from_ref(&ws)), Vec::<String>::new());
    assert!(!h.file().exists());
    for odd in ["", "{\"model\":", "[]", "{\"trustedWorkspaces\": \"x\"}", "{\"trustedWorkspaces\": [1]}", "// note\n{}"] {
        let h = Home::new(Some(odd));
        assert_eq!(grant_agy(&h.path(), std::slice::from_ref(&ws)), Vec::<String>::new(), "{odd:?}");
        assert_eq!(h.text(), odd);
        assert!(!bak_path(&h.file()).exists(), "{odd:?}");
    }
}

/// "Don't trust" takes out K2's entries and leaves the person's.
#[test]
fn only_k2s_entry_comes_out() {
    let h = Home::new(Some(SETTINGS));
    let ws = h.folder("demo", &[]);
    let granted = write_grants(&h.path(), &[ws.clone(), "/home/alice/theirs".into()]);
    assert_eq!(granted.agy, std::slice::from_ref(&ws), "theirs was there before");
    assert_eq!(revoke_grants(&h.path(), &granted), Vec::<String>::new());
    assert_eq!(h.list(), ["/home/alice/theirs"]);
    let left = leftover_grants(&h.path(), &["/home/alice/theirs".to_string()], false);
    assert!(left.iter().any(|l| l.starts_with("Antigravity: /home/alice/theirs ")), "{left:?}");
}

/// Once trusted, agy runs a project's own hooks, MCP servers and plugins: it
/// keeps asking there itself.
#[test]
fn a_folder_agy_would_run_something_from_stays_agys_question() {
    for f in [".agents/hooks.json", ".agent/mcp_config.json", "_agents/plugins.json", "_agent/plugins/p/hooks.json"] {
        let h = Home::new(Some(SETTINGS));
        let ws = h.folder("demo", &[f]);
        assert_eq!(grant_agy(&h.path(), &[ws]), Vec::<String>::new(), "{f}");
        assert_eq!(h.text(), SETTINGS);
    }
    // Words only: rules and skills.
    let h = Home::new(Some(SETTINGS));
    let ws = h.folder("demo", &[".agents/rules/style.md", ".agents/skills/s/SKILL.md", "AGENTS.md"]);
    assert_eq!(grant_agy(&h.path(), std::slice::from_ref(&ws)), [ws]);
}

/// It looks up to the repo's top, as agy does, and no further.
#[test]
fn hooks_above_the_folder_count_up_to_the_repos_top() {
    let h = Home::new(Some(SETTINGS));
    h.folder("repo", &[".agents/hooks.json", ".git/HEAD"]);
    let sub = h.folder("repo/a/b", &[]);
    assert_eq!(grant_agy(&h.path(), &[sub]), Vec::<String>::new());
    h.folder("outer", &[".agents/hooks.json"]);
    let inner = h.folder("outer/repo", &[".git/HEAD"]);
    let plain = h.folder("outer/plain", &[]);
    assert_eq!(grant_agy(&h.path(), &[inner.clone(), plain.clone()]), [inner, plain]);
}

/// A link is what it points at tomorrow: one to nowhere counts, agy's folder
/// itself being one too.
#[cfg(unix)]
#[test]
fn links_to_nowhere_stay_agys_question() {
    for link in [".agents", "_agent", ".agents/hooks.json", ".agent/plugins"] {
        let h = Home::new(Some(SETTINGS));
        let ws = h.folder("demo", &[]);
        let p = Path::new(&ws).join(link);
        fs::create_dir_all(p.parent().expect("parent")).expect("dir");
        std::os::unix::fs::symlink("/nowhere/yet", &p).expect("link");
        assert_eq!(grant_agy(&h.path(), &[ws]), Vec::<String>::new(), "{link}");
    }
}

/// A folder that isn't there yet could become anything.
#[test]
fn a_folder_that_isnt_there_gets_no_entry() {
    let h = Home::new(Some(SETTINGS));
    let later = h.path().join("later").to_string_lossy().into_owned();
    assert_eq!(grant_agy(&h.path(), &[later]), Vec::<String>::new());
    assert_eq!(h.text(), SETTINGS);
}

/// "Don't trust" for one folder while K2 opens others: the denied one never
/// comes back with them, and none of theirs is lost.
#[test]
fn a_revoked_folder_stays_out_while_others_are_added() {
    let h = Home::new(Some(SETTINGS));
    let home = h.path();
    for round in 0..8 {
        let denied = h.folder(&format!("denied-{round}"), &[]);
        assert_eq!(grant_agy(&home, std::slice::from_ref(&denied)), std::slice::from_ref(&denied));
        let others: Vec<String> = (0..6).map(|n| h.folder(&format!("ws-{round}-{n}"), &[])).collect();
        let together = std::sync::Barrier::new(others.len() + 1);
        std::thread::scope(|s| {
            for o in &others {
                s.spawn(|| {
                    together.wait();
                    assert_eq!(grant_agy(&home, std::slice::from_ref(o)), std::slice::from_ref(o));
                });
            }
            s.spawn(|| {
                together.wait();
                revoke_agy(&home, std::slice::from_ref(&denied)).expect("revoked");
            });
        });
        let list = h.list();
        assert!(!list.contains(&denied), "round {round}: {list:?}");
        assert!(others.iter().all(|o| list.contains(o)), "round {round}: {list:?}");
    }
}

/// agy writes the file in the last moment before K2's is in place: its
/// bytes win, and K2's change is made on them.
#[test]
fn what_agy_wrote_just_before_the_rename_is_kept() {
    let h = Home::new(Some(SETTINGS));
    let ws = h.folder("demo", &[]);
    let theirs = SETTINGS.replace("Neon", "Helium");
    let once = std::sync::atomic::AtomicBool::new(false);
    let added = change_agy_list_while(
        &h.file(),
        |list| {
            list.push(ws.clone());
            vec![ws.clone()]
        },
        || {
            if !once.swap(true, std::sync::atomic::Ordering::SeqCst) {
                fs::write(h.file(), &theirs).expect("agy writes");
            }
        },
    );
    assert_eq!(added, Ok(vec![ws.clone()]));
    assert!(h.text().contains("Gemini Helium (High)"), "{}", h.text());
    assert_eq!(h.list(), ["/home/alice/theirs".to_string(), ws]);
    let stray: Vec<_> = fs::read_dir(h.file().parent().expect("parent")).expect("dir").filter_map(Result::ok).map(|e| e.file_name()).collect();
    assert!(stray.iter().all(|n| !n.to_string_lossy().contains("tmp")), "{stray:?}");
}

/// A file agy is in the middle of writing is read again: a revoke never
/// gives up on it and leaves the folder trusted.
#[test]
fn a_half_written_file_is_read_again() {
    let h = Home::new(Some(SETTINGS));
    let ws = h.folder("demo", &[]);
    assert_eq!(grant_agy(&h.path(), std::slice::from_ref(&ws)).len(), 1);
    let whole = h.text();
    fs::write(h.file(), &whole[..whole.len() / 2]).expect("half");
    std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(60));
            fs::write(h.file(), &whole).expect("whole");
        });
        revoke_agy(&h.path(), std::slice::from_ref(&ws)).expect("revoked");
    });
    assert_eq!(h.list(), ["/home/alice/theirs"]);
}

#[cfg(unix)]
#[test]
fn it_stays_private_and_a_linked_file_stays_a_link() {
    use std::os::unix::fs::PermissionsExt;
    let h = Home::new(None);
    let real = h.path().join("dotfiles.json");
    fs::write(&real, SETTINGS).expect("real");
    fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).expect("chmod");
    std::os::unix::fs::symlink(&real, h.file()).expect("link");
    let ws = h.folder("demo", &[]);
    assert_eq!(grant_agy(&h.path(), std::slice::from_ref(&ws)), [ws]);
    assert!(fs::symlink_metadata(h.file()).expect("link").file_type().is_symlink());
    assert_eq!(fs::metadata(&real).expect("real").permissions().mode() & 0o777, 0o600);
    assert_eq!(h.list().len(), 2);
}

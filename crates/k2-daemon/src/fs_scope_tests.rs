//! `fs_scope`: the rules, the path checks and the audit limiter. The
//! end-to-end requests are in `tests/fs_member_scope_integration.rs`.

use super::*;
use std::path::{Path, PathBuf};

/// A temp home with `~/.k2/token`, `~/.zshrc`, `~/.ssh/id`, a workspace
/// `~/ws` (with `inside.txt` and `sub/`) and a folder `~/other` outside it.
struct Rig {
    _home: k2_core::test_env::TempHome,
    home: PathBuf,
    ws: PathBuf,
}

impl Rig {
    fn new() -> Rig {
        let th = k2_core::test_env::TempHome::new();
        let home = dunce::canonicalize(th.path()).expect("canonical home");
        for d in [".k2", ".ssh", "ws/sub", "other"] {
            std::fs::create_dir_all(home.join(d)).expect("mkdir");
        }
        std::fs::write(home.join(".k2").join("token"), "secret").expect("token");
        std::fs::write(home.join(".zshrc"), "rc").expect("zshrc");
        std::fs::write(home.join(".ssh").join("id"), "key").expect("ssh key");
        std::fs::write(home.join("ws").join("inside.txt"), "in").expect("inside");
        std::fs::write(home.join("other").join("x.txt"), "out").expect("outside");
        let ws = home.join("ws");
        Rig { _home: th, home, ws }
    }

    fn reach(&self) -> Reach {
        Reach::with_roots(vec![self.ws.clone()])
    }

    fn s(&self, p: &Path) -> String {
        p.to_string_lossy().into_owned()
    }
}

/// `git init` with no user or system config.
fn git_init(dir: &Path) {
    let out = std::process::Command::new("git")
        .args(["-c", "init.defaultBranch=main", "init", "-q"])
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("spawn git");
    assert!(out.status.success(), "git init: {}", String::from_utf8_lossy(&out.stderr));
}

#[cfg(unix)]
fn link(target: &Path, at: &Path) {
    std::os::unix::fs::symlink(target, at).expect("symlink");
}

// ── rules ─────────────────────────────────────────────────────────────

#[test]
fn every_fs_route_in_the_policy_table_has_a_rule() {
    let fs_rows: Vec<&str> = crate::routes::route_policy::ROUTES
        .iter()
        .map(|r| r.path)
        .filter(|p| p.starts_with(PREFIX))
        .collect();
    assert!(fs_rows.len() >= 35,"the table lists the fs routes: {fs_rows:?}");
    for p in fs_rows {
        assert!(rule(p).is_some(), "{p} has no fs_scope rule: a Member would be refused, review it");
    }
    let git_rows: Vec<&str> = crate::routes::route_policy::ROUTES
        .iter()
        .map(|r| r.path)
        .filter(|p| p.starts_with(GIT_PREFIX))
        .collect();
    assert!(git_rows.len() >= 25, "the table lists the git routes: {git_rows:?}");
    for p in git_rows {
        assert!(rule(p).is_some(), "{p} has no fs_scope rule: a Member would be refused, review it");
    }
    assert!(!covers("/cli/git-tools"), "git-tools names no folder");
    for p in OTHER_ROUTES {
        assert!(covers(p) && rule(p).is_some(), "{p}");
        assert!(crate::routes::route_policy::lookup(p).is_some(), "{p} is a real route");
    }
}

#[test]
fn adding_a_workspace_needs_a_registered_folder_and_open_in_needs_an_admin() {
    let rig = Rig::new();
    let r = rig.reach();
    let w = [Want::Registered("path")];
    let q = |v: &Path| HashMap::from([("path".to_string(), rig.s(v))]);
    check_wants(&r, &w, &q(&rig.ws), None).expect("the registered workspace itself");
    assert_eq!(check_wants(&r, &w, &q(&rig.ws.join("sub")), None), Err(Category::RegisterWorkspace), "a folder inside it is a new workspace");
    assert_eq!(check_wants(&r, &w, &q(&rig.home.join("other")), None), Err(Category::RegisterWorkspace));
    assert_eq!(check_wants(&r, &w, &HashMap::new(), None), Err(Category::RegisterWorkspace), "no folder named");
    let m = Scoped { username: "mia".into(), role: Role::Member };
    for p in ["/cli/projects/open-in-editor", "/cli/projects/open-in-finder", "/cli/projects/open-in-terminal"] {
        assert_eq!(head(p, Some(&m)), Head::Refuse(Category::OpenExternal), "{p}");
    }
    assert_eq!(head("/cli/projects/create", Some(&m)), Head::Check(&[Want::Registered("path")]));
    assert_eq!(head("/cli/projects/create", None), Head::Pass, "Admin, Owner, the owner token");
}

#[test]
fn a_git_route_needs_its_folder_and_the_repo_root_in_reach() {
    let rig = Rig::new();
    let r = rig.reach();
    let w = [Want::Repo("path")];
    let q = |v: &Path| HashMap::from([("path".to_string(), rig.s(v))]);
    // Not a repository: the folder alone decides.
    check_wants(&r, &w, &q(&rig.ws), None).expect("the workspace");
    assert_eq!(check_wants(&r, &w, &q(&rig.home.join("other")), None), Err(Category::OutsideWorkspace));
    assert_eq!(check_wants(&r, &w, &HashMap::new(), None), Err(Category::OutsideWorkspace), "a missing folder is refused");
    assert_eq!(check_wants(&r, &w, &HashMap::from([("path".to_string(), " ".to_string())]), None), Err(Category::OutsideWorkspace), "an empty one too");
    // A repository holding the workspace (the home is one): its root is
    // outside, so even the workspace folder is refused.
    git_init(&rig.home);
    assert_eq!(check_wants(&r, &w, &q(&rig.ws), None), Err(Category::K2Home), "the repo root is the home folder");
    // A repository of its own inside the workspace is fine.
    let inner = rig.ws.join("proj");
    std::fs::create_dir_all(&inner).expect("proj");
    git_init(&inner);
    check_wants(&r, &w, &q(&inner), None).expect("a repo inside the workspace");
}

#[test]
fn unknown_fs_route_is_refused_for_a_member_and_passes_for_others() {
    let m = Scoped { username: "mia".into(), role: Role::Member };
    assert_eq!(head("/cli/fs/not-a-route", Some(&m)), Head::Refuse(Category::UnreviewedRoute));
    assert_eq!(head("/cli/fs/not-a-route", None), Head::Pass, "owner, Admin, passports: the arm decides");
    assert_eq!(head("/cli/projects/list", Some(&m)), Head::Pass, "not a files route");
}

#[test]
fn open_routes_need_an_admin_login() {
    let m = Scoped { username: "mia".into(), role: Role::Member };
    assert_eq!(head("/cli/fs/open-external", Some(&m)), Head::Refuse(Category::OpenExternal));
    assert_eq!(head("/cli/fs/open-finder", Some(&m)), Head::Refuse(Category::OpenExternal));
    assert_eq!(head("/cli/fs/clipboard-paths", Some(&m)), Head::Refuse(Category::NeedsAdmin));
    assert_eq!(head("/cli/fs/open-external", None), Head::Pass);
    let r = refusal(Category::OpenExternal);
    assert_eq!(r.status, "403 Forbidden");
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["error"], "fs_needs_admin", "{v}");
    assert!(v["hint"].as_str().is_some_and(|h| h.contains("It can't be requested.")), "{v}");
}

#[test]
fn refusal_names_no_path() {
    for c in [Category::K2Home, Category::Credentials, Category::OutsideWorkspace, Category::UnreviewedRoute] {
        let v: serde_json::Value = serde_json::from_str(&refusal(c).body).expect("json");
        assert_eq!(v["error"], "fs_outside_workspace", "{v}");
        assert_eq!(v["category"], c.as_str(), "{v}");
        assert!(!v.to_string().contains('/'), "no path in the refusal: {v}");
    }
}

// ── where a path really is ───────────────────────────────────────────

#[test]
fn resolve_follows_what_exists_and_appends_the_rest() {
    let rig = Rig::new();
    assert_eq!(resolve(&rig.s(&rig.ws.join("inside.txt"))), Some(rig.ws.join("inside.txt")));
    assert_eq!(resolve(&rig.s(&rig.ws.join("new").join("f.txt"))), Some(rig.ws.join("new").join("f.txt")));
    // `..` inside what exists is resolved by the OS.
    let up = rig.ws.join("sub").join("..").join("..").join(".zshrc");
    assert_eq!(resolve(&rig.s(&up)), Some(rig.home.join(".zshrc")));
    // `..` past what exists can't be resolved.
    let past = rig.ws.join("nope").join("..").join("..").join(".zshrc");
    assert_eq!(resolve(&rig.s(&past)), None);
    assert_eq!(resolve(""), None);
}

#[cfg(unix)]
#[test]
fn resolve_refuses_a_dangling_link() {
    let rig = Rig::new();
    link(&rig.home.join("not-there"), &rig.ws.join("dangling"));
    assert_eq!(resolve(&rig.s(&rig.ws.join("dangling"))), None);
}

// ── what a Member reaches ─────────────────────────────────────────────

#[test]
fn inside_a_workspace_is_in_reach() {
    let rig = Rig::new();
    let r = rig.reach();
    r.check(&rig.s(&rig.ws)).expect("the workspace folder itself");
    r.check(&rig.s(&rig.ws.join("inside.txt"))).expect("a file in it");
    r.check(&rig.s(&rig.ws.join("brand-new.txt"))).expect("a new file in it");
    r.check(&rig.s(&rig.ws.join("sub").join("deeper").join("new.txt"))).expect("a new file in a new folder");
}

#[test]
fn outside_every_workspace_is_refused() {
    let rig = Rig::new();
    let r = rig.reach();
    assert_eq!(r.check(&rig.s(&rig.home.join(".zshrc"))), Err(Category::OutsideWorkspace));
    assert_eq!(r.check(&rig.s(&rig.home.join("other").join("x.txt"))), Err(Category::OutsideWorkspace));
    assert_eq!(r.check(&rig.s(&rig.home)), Err(Category::K2Home), "the home holds K2's folder");
    assert_eq!(r.check(&rig.s(&rig.ws.join("..").join(".zshrc"))), Err(Category::OutsideWorkspace), "via ..");
    assert_eq!(Reach::with_roots(Vec::new()).check(&rig.s(&rig.ws.join("inside.txt"))), Err(Category::OutsideWorkspace), "no workspaces: nothing");
}

#[test]
fn k2_home_and_credentials_are_refused_even_inside_a_workspace() {
    let rig = Rig::new();
    // A workspace at the home folder still never reaches ~/.k2 or ~/.ssh.
    let r = Reach::with_roots(vec![rig.home.clone()]);
    assert_eq!(r.check(&rig.s(&rig.home.join(".k2").join("token"))), Err(Category::K2Home));
    assert_eq!(r.check(&rig.s(&rig.home.join(".k2").join("new"))), Err(Category::K2Home));
    assert_eq!(r.check(&rig.s(&rig.home.join(".ssh").join("id"))), Err(Category::Credentials));
    assert_eq!(r.check(&rig.s(&rig.home.join(".k5").join("x"))), Err(Category::K2Home), "the coming name too");
    r.check(&rig.s(&rig.home.join("other").join("x.txt"))).expect("the rest of that workspace");
}

#[cfg(unix)]
#[test]
fn a_link_inside_a_workspace_that_leads_out_is_refused() {
    let rig = Rig::new();
    let r = rig.reach();
    link(&rig.home.join(".k2").join("token"), &rig.ws.join("tok"));
    link(&rig.home.join(".zshrc"), &rig.ws.join("rc"));
    link(&rig.home.join("other"), &rig.ws.join("otherdir"));
    link(&rig.ws.join("inside.txt"), &rig.ws.join("fine"));
    assert_eq!(r.check(&rig.s(&rig.ws.join("tok"))), Err(Category::K2Home));
    assert_eq!(r.check(&rig.s(&rig.ws.join("rc"))), Err(Category::OutsideWorkspace));
    assert_eq!(r.check(&rig.s(&rig.ws.join("otherdir").join("new.txt"))), Err(Category::OutsideWorkspace), "a new file through a linked folder");
    r.check(&rig.s(&rig.ws.join("fine"))).expect("a link that stays inside");
}

#[cfg(unix)]
#[test]
fn a_copied_folder_with_a_link_out_is_refused() {
    let rig = Rig::new();
    let r = rig.reach();
    let tree = rig.ws.join("tree");
    std::fs::create_dir_all(tree.join("a").join("b")).expect("tree");
    r.check_tree(&tree).expect("no links");
    link(&rig.ws.join("inside.txt"), &tree.join("a").join("in"));
    r.check_tree(&tree).expect("a link that stays inside");
    // A linked folder inside the workspace is walked too.
    let hop = rig.ws.join("hop");
    std::fs::create_dir_all(&hop).expect("hop");
    link(&hop, &tree.join("a").join("b").join("to-hop"));
    r.check_tree(&tree).expect("hop is clean");
    link(&rig.home.join(".k2").join("token"), &hop.join("tok"));
    assert_eq!(r.check_tree(&tree), Err(Category::K2Home), "the link out is under a linked folder");
}

/// A link in a workspace's own K2 folder to another place in that folder is
/// part of a copy; any other link into such a folder, or out, is refused.
#[cfg(unix)]
#[test]
fn a_copied_folder_with_a_link_inside_its_own_k2_folder_is_taken() {
    let rig = Rig::new();
    let next = rig.home.join("next");
    for d in [rig.ws.join(".k2/skills/k5-cli"), rig.ws.join(".k2/agent"), next.join(".k2/skills/k5-cli")] {
        std::fs::create_dir_all(&d).expect("folder");
        std::fs::write(d.join("SKILL.md"), "text").expect("file");
    }
    let r = Reach::with_roots(vec![rig.ws.clone(), next.clone()]);
    // As the product makes it, and one to a file.
    let old = rig.ws.join(".k2/skills/k2-cli");
    link(Path::new("k5-cli"), &old);
    link(&rig.ws.join(".k2/agent/SKILL.md"), &rig.ws.join(".k2/skills/ROLE.md"));
    for write in [false, true] {
        Reach::with_roots(vec![rig.ws.clone(), next.clone()]).writing(write).check_tree(&rig.ws).expect("its own");
    }
    let refused = |at: &Path, to: &Path, why: Category| {
        link(to, at);
        assert_eq!(r.check_tree(&rig.ws), Err(why), "{} to {}", at.display(), to.display());
        std::fs::remove_file(at).expect("the link");
    };
    let (inside, outside) = (rig.ws.join(".k2/skills/x"), rig.ws.join("sub/x"));
    refused(&outside, &rig.ws.join(".k2/skills/k5-cli"), Category::WorkspaceConfig);
    refused(&inside, &next.join(".k2/skills/k5-cli"), Category::WorkspaceConfig);
    refused(&inside, &rig.home.join(".ssh"), Category::Credentials);
    refused(&inside, &rig.home.join(".k2/token"), Category::K2Home);
    refused(&inside, &rig.home.join("other"), Category::OutsideWorkspace);
    // A second name in it, and a K2 folder further down.
    std::fs::hard_link(rig.home.join("other/x.txt"), rig.ws.join(".k2/agent/second")).expect("second name");
    refused(&inside, &rig.ws.join(".k2/agent/second"), Category::HardLink);
    std::fs::create_dir_all(rig.ws.join(".k2/agent/.k2")).expect("folder");
    refused(&inside, &rig.ws.join(".k2/agent/.k2"), Category::WorkspaceConfig);
    r.check_tree(&rig.ws).expect("and its own again");
    // Asked for by name, it stays an Admin's.
    assert_eq!(r.check(&rig.s(&old)), Err(Category::WorkspaceConfig));
}

/// Bundling a workspace and packing it for a pull have one rule: the links
/// the clone follows, and no others, must be in reach.
#[cfg(unix)]
#[test]
fn a_clones_pack_follows_the_same_links_as_its_bundle() {
    let m = Scoped { username: "mia".into(), role: Role::Member };
    for p in ["/cli/clone/bundle", "/cli/clone/pack"] {
        assert_eq!(head(p, Some(&m)), Head::Check(&[Want::Packed("project_path")]), "{p}");
        assert_eq!(head(p, None), Head::Pass, "{p}: the owner token, an Owner and an Admin");
    }
    let rig = Rig::new();
    let next = rig.home.join("next");
    for d in [rig.ws.join(".k2/agent"), rig.ws.join("node_modules/x"), next.join(".k2/agent"), rig.home.join("sync/.claude")] {
        std::fs::create_dir_all(&d).expect("folder");
        std::fs::write(d.join("ROLE.md"), "text").expect("file");
    }
    std::fs::write(next.join("shared.md"), "text").expect("file");
    std::fs::write(rig.ws.join(".gitignore"), "ignored\n").expect("ignore");
    std::fs::write(rig.home.join("other/.env"), "A=1").expect("env");
    let r = Reach::with_roots(vec![rig.ws.clone(), next.clone()]);
    let ask = |secrets: Option<bool>| {
        let mut body = serde_json::json!({ "project_path": rig.s(&rig.ws) });
        if let Some(on) = secrets {
            body["carry_secrets"] = serde_json::json!(on);
        }
        check_wants(&r, &[Want::Packed("project_path")], &HashMap::new(), Some(&body))
    };
    let (key, out) = (rig.home.join(".ssh/id"), rig.home.join("other"));
    // (the link, what it leads to, the answer)
    for (at, to, want) in [
        ("AGENTS.md", rig.ws.join(".k2/agent/ROLE.md"), Ok(())),
        (".k2/agent/AGENTS.md", rig.ws.join("inside.txt"), Ok(())),
        ("shared.md", next.join("shared.md"), Ok(())),
        ("folder", out.clone(), Ok(())),
        ("keys", rig.home.join(".ssh"), Ok(())),
        ("gone", out.join("no-such"), Ok(())),
        ("ignored", key.clone(), Ok(())),
        ("node_modules/x/key", key.clone(), Ok(())),
        (".env", out.join(".env"), Ok(())),
        ("x.txt", out.join("x.txt"), Err(Category::OutsideWorkspace)),
        ("sub/id", key.clone(), Err(Category::Credentials)),
        (".k2/agent/id", key, Err(Category::Credentials)),
        ("token", rig.home.join(".k2/token"), Err(Category::K2Home)),
        ("theirs.md", next.join(".k2/agent/ROLE.md"), Err(Category::WorkspaceConfig)),
        (".claude", rig.home.join("sync/.claude"), Err(Category::OutsideWorkspace)),
    ] {
        link(&to, &rig.ws.join(at));
        assert_eq!(ask(None), want, "{at} to {}", to.display());
        if at == ".env" {
            assert_eq!(ask(Some(false)), Ok(()), "held back");
            assert_eq!(ask(Some(true)), Err(Category::OutsideWorkspace), "taken with the secrets");
        }
        std::fs::remove_file(rig.ws.join(at)).expect("the link");
    }
    // Only a workspace in reach is packed.
    let body = serde_json::json!({ "project_path": rig.s(&out) });
    assert_eq!(check_wants(&r, &[Want::Packed("project_path")], &HashMap::new(), Some(&body)), Err(Category::OutsideWorkspace));
}

#[test]
fn fields_are_read_from_the_query_and_the_body() {
    let rig = Rig::new();
    let r = rig.reach();
    let q = |k: &str, v: &Path| HashMap::from([(k.to_string(), rig.s(v))]);
    let inside = rig.ws.join("inside.txt");
    let out = rig.home.join(".zshrc");
    check_wants(&r, &[Want::Path("path")], &q("path", &inside), None).expect("query inside");
    assert_eq!(check_wants(&r, &[Want::Path("path")], &q("path", &out), None), Err(Category::OutsideWorkspace));
    let body = serde_json::json!({ "paths": [rig.s(&inside), rig.s(&out)] });
    assert_eq!(check_wants(&r, &[Want::Path("paths")], &HashMap::new(), Some(&body)), Err(Category::OutsideWorkspace), "every element");
    let body = serde_json::json!({ "sources": [rig.s(&inside)], "destination": rig.s(&rig.home.join("other")) });
    assert_eq!(check_wants(&r, &[Want::Tree("sources"), Want::Path("destination")], &HashMap::new(), Some(&body)), Err(Category::OutsideWorkspace), "copy out");
    let body = serde_json::json!({ "sources": [rig.s(&out)], "destination": rig.s(&rig.ws) });
    assert_eq!(check_wants(&r, &[Want::Tree("sources"), Want::Path("destination")], &HashMap::new(), Some(&body)), Err(Category::OutsideWorkspace), "copy in from outside");
    // Missing fields name nothing (the handler refuses them).
    check_wants(&r, &[Want::Path("path")], &HashMap::new(), Some(&serde_json::json!({}))).expect("nothing named");
}

#[test]
fn outputs_next_to_the_workspace_folder_are_refused() {
    let rig = Rig::new();
    let r = rig.reach();
    let w = [Want::Path("path"), Want::FolderOf("path")];
    let body = |p: &Path| serde_json::json!({ "path": rig.s(p) });
    check_wants(&r, &w, &HashMap::new(), Some(&body(&rig.ws.join("sub")))).expect("a folder in the workspace zips beside itself");
    assert_eq!(check_wants(&r, &w, &HashMap::new(), Some(&body(&rig.ws))), Err(Category::K2Home), "the workspace folder's own folder is the home");
    assert_eq!(check_wants(&r, &w, &HashMap::new(), Some(&body(&rig.ws.join("sub").join("..")))), Err(Category::K2Home), "lexically inside, really the workspace");
    // A rename's new name is checked where it lands.
    let rn = [Want::Path("old_path"), Want::Sibling("old_path", "new_name")];
    let b = serde_json::json!({ "old_path": rig.s(&rig.ws.join("inside.txt")), "new_name": "renamed.txt" });
    check_wants(&r, &rn, &HashMap::new(), Some(&b)).expect("rename in place");
    let b = serde_json::json!({ "old_path": rig.s(&rig.ws.join("inside.txt")), "new_name": ".." });
    assert_eq!(check_wants(&r, &rn, &HashMap::new(), Some(&b)), Err(Category::K2Home), "rename onto the folder above");
    // An upload's name joins its folder.
    let up = [Want::Path("dir"), Want::Joined("dir", "filename")];
    let b = serde_json::json!({ "dir": rig.s(&rig.ws), "filename": "a.bin" });
    check_wants(&r, &up, &HashMap::new(), Some(&b)).expect("upload in");
    let b = serde_json::json!({ "dir": rig.s(&rig.ws), "filename": rig.s(&rig.home.join(".zshrc")) });
    assert_eq!(check_wants(&r, &up, &HashMap::new(), Some(&b)), Err(Category::OutsideWorkspace), "an absolute name");
}

/// An upload goes into the folder it names, by both routes; a name that is
/// taken is fine, the upload gets a number.
#[test]
fn an_upload_takes_a_name_in_its_folder() {
    let rig = Rig::new();
    let r = rig.reach().writing(true);
    let sub = rig.ws.join("sub");
    std::fs::write(sub.join("taken.txt"), "there").expect("a file");
    #[cfg(unix)]
    std::fs::hard_link(sub.join("taken.txt"), sub.join("second.txt")).expect("a second name");
    for route in ["/cli/fs/upload-binary", "/cli/fs/upload-chunk"] {
        let Some(Rule::Names(wants)) = rule(route) else { panic!("{route} names no path") };
        let ask = |name: &str| check_wants(&r, wants, &HashMap::new(), Some(&serde_json::json!({ "dir": rig.s(&sub), "filename": name })));
        for name in ["a.png", " a.png", ".gitignore", ".github", "taken.txt", "second.txt"] {
            assert_eq!(ask(name), Ok(()), "{route}: {name:?}");
        }
        assert_eq!(ask(" .k2"), Err(Category::WorkspaceConfig), "{route}: the workspace's own folder");
        assert!(ask("/etc/x").is_err(), "{route}: a path elsewhere");
    }
}

/// A copy and a move take files and folders of the workspace along.
#[test]
fn copies_and_moves_take_named_sources() {
    let rig = Rig::new();
    let r = rig.reach().writing(true);
    let sub = rig.ws.join("sub");
    std::fs::create_dir_all(sub.join("a")).expect("folders");
    for route in ["/cli/fs/copy", "/cli/fs/move"] {
        let Some(Rule::Names(wants)) = rule(route) else { panic!("{route} names no path") };
        let go = |from: &str| check_wants(&r, wants, &HashMap::new(), Some(&serde_json::json!({ "sources": [from], "destination": rig.s(&rig.ws) })));
        for from in [rig.s(&rig.ws.join("inside.txt")), rig.s(&sub.join("a")), format!("{}/.", rig.s(&sub))] {
            assert_eq!(go(&from), Ok(()), "{route} {from}");
        }
    }
}

/// An archive's name names the folder it is unpacked into.
#[test]
fn an_archive_has_a_name() {
    let rig = Rig::new();
    let r = rig.reach().writing(true);
    let Some(Rule::Names(wants)) = rule("/cli/fs/extract") else { panic!("it names a path") };
    let ask = |at: &Path| check_wants(&r, wants, &HashMap::new(), Some(&serde_json::json!({ "path": rig.s(at) })));
    // A folder of that name already: the unpacked one gets a number.
    std::fs::create_dir_all(rig.ws.join("photos")).expect("folder");
    for name in ["photos.zip", ".github.zip", "a..zip"] {
        std::fs::write(rig.ws.join(name), "x").expect("an archive");
        assert_eq!(ask(&rig.ws.join(name)), Ok(()), "{name}");
    }
    assert_eq!(ask(&rig.ws.join(".zip")), Err(Category::OutsideWorkspace), "no name");
    assert_eq!(ask(&rig.ws.join(".k2.zip")), Err(Category::WorkspaceConfig), "the workspace's own folder");
}

/// Through a folder that is a link, for an archive that is there and one that
/// isn't: the workspace is the same.
#[cfg(unix)]
#[test]
fn an_archive_in_a_linked_folder_is_in_the_workspace() {
    let rig = Rig::new();
    let r = rig.reach().writing(true);
    let way = rig.home.join("way");
    link(&rig.ws, &way);
    std::fs::write(rig.ws.join("there.zip"), "x").expect("an archive");
    let Some(Rule::Names(wants)) = rule("/cli/fs/extract") else { panic!("it names a path") };
    for (name, want) in [("there.zip", Ok(())), ("gone.zip", Ok(())), (".k2.zip", Err(Category::WorkspaceConfig))] {
        let body = serde_json::json!({ "path": rig.s(&way.join(name)) });
        assert_eq!(check_wants(&r, wants, &HashMap::new(), Some(&body)), want, "{name}");
    }
}

// ── the audit limiter ─────────────────────────────────────────────────

#[test]
fn audit_limiter_writes_one_line_a_minute_per_login_and_route_and_counts_the_rest() {
    let mut l = Limiter::default();
    let t0 = Instant::now();
    assert_eq!(l.note("mia", "/cli/fs/read-file", t0), Some(0));
    assert_eq!(l.note("mia", "/cli/fs/read-file", t0 + Duration::from_secs(1)), None);
    assert_eq!(l.note("mia", "/cli/fs/read-file", t0 + Duration::from_secs(30)), None);
    assert_eq!(l.note("mia", "/cli/fs/write-file", t0), Some(0), "another route");
    assert_eq!(l.note("ben", "/cli/fs/read-file", t0), Some(0), "another login");
    assert_eq!(l.note("mia", "/cli/fs/read-file", t0 + AUDIT_WINDOW), Some(2), "next window: the two held back");
    assert_eq!(l.note("mia", "/cli/fs/read-file", t0 + AUDIT_WINDOW + Duration::from_secs(1)), None);
}

#[test]
fn audit_limiter_never_grows_past_its_cap() {
    let mut l = Limiter::default();
    let t0 = Instant::now();
    for i in 0..(AUDIT_KEYS_MAX + 50) {
        let _ = l.note(&format!("u{i}"), "/cli/fs/read-file", t0);
    }
    assert!(l.slots.len() <= AUDIT_KEYS_MAX, "{}", l.slots.len());
}

// ── what a body names, workspace config, hard links ──────────────────

/// A body nested `depth` levels deep in a field the routes ignore.
fn deep_body(path: &str, depth: usize) -> Vec<u8> {
    let pad = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    format!(r#"{{"path":{},"content":"x","pad":{pad}}}"#, serde_json::Value::String(path.to_string())).into_bytes()
}

#[test]
fn a_body_the_gate_can_t_read_whole_is_refused() {
    assert_eq!(body_fields(b""), Ok(None));
    assert_eq!(body_fields(b"  \n"), Ok(None));
    assert!(matches!(body_fields(br#"{"path":"/a"}"#), Ok(Some(_))));
    assert_eq!(body_fields(&deep_body("/a", 10)).map(|v| v.is_some()), Ok(true), "a shallow body reads");
    for depth in [127, 200, 5000] {
        assert_eq!(body_fields(&deep_body("/a", depth)), Err(Category::UnreadableBody), "depth {depth}");
    }
    assert_eq!(body_fields(br#"["/a"]"#), Err(Category::UnreadableBody), "not an object");
    assert_eq!(body_fields(br#"{"path":"/a""#), Err(Category::UnreadableBody), "cut short");
    assert_eq!(body_fields(b"{\"path\":\"/a\"}\xff"), Err(Category::UnreadableBody), "not UTF-8");
    let form = body_fields(b"path=%2Fa%2Fb&x=1").expect("form").expect("fields");
    assert_eq!(form["path"], "/a/b", "form fields are read like the catch-all routes read them");
}

#[test]
fn a_workspace_s_own_folder_and_its_git_settings_need_an_admin() {
    let rig = Rig::new();
    std::fs::create_dir_all(rig.ws.join(".k2").join("agent")).expect(".k2");
    std::fs::write(rig.ws.join(".k2").join("agent").join("ROLE.md"), "role").expect("role");
    std::fs::create_dir_all(rig.ws.join(".git")).expect(".git");
    std::fs::write(rig.ws.join(".git").join("config"), "[core]").expect("config");
    let read = rig.reach();
    assert_eq!(read.check(&rig.s(&rig.ws.join(".k2").join("agent").join("ROLE.md"))), Err(Category::WorkspaceConfig));
    assert_eq!(read.check(&rig.s(&rig.ws.join(".K5").join("x"))), Err(Category::WorkspaceConfig), "any of its names");
    read.check(&rig.s(&rig.ws.join(".git").join("config"))).expect("reading .git is fine");
    let write = rig.reach().writing(true);
    assert_eq!(write.check(&rig.s(&rig.ws.join(".git").join("config"))), Err(Category::WorkspaceConfig));
    assert_eq!(write.check(&rig.s(&rig.ws.join(".git").join("hooks").join("pre-commit"))), Err(Category::WorkspaceConfig));
    write.check(&rig.s(&rig.ws.join(".github").join("ci.yml"))).expect(".github is not .git");
    assert!(is_write("/cli/fs/write-file", true) && !is_write("/cli/fs/search-tree", true) && !is_write("/cli/fs/read-file", false));
}

#[test]
fn relative_folders_lists_in_strings_and_command_lines() {
    let rig = Rig::new();
    let r = rig.reach();
    let q = |k: &str, v: &str| HashMap::from([(k.to_string(), v.to_string())]);
    check_wants(&r, &[Want::WsRel("dir")], &q("dir", "migrations"), None).expect("relative, inside");
    assert_eq!(check_wants(&r, &[Want::WsRel("dir")], &q("dir", "../../x"), None), Err(Category::OutsideWorkspace));
    assert_eq!(check_wants(&r, &[Want::WsRel("dir")], &q("dir", &rig.s(&rig.home.join("other"))), None), Err(Category::OutsideWorkspace));
    let list = serde_json::to_string(&[rig.s(&rig.ws.join("inside.txt")), rig.s(&rig.home.join(".zshrc"))]).expect("json");
    assert_eq!(check_wants(&r, &[Want::Path("paths")], &q("paths", &list), None), Err(Category::OutsideWorkspace), "each element of a JSON list in a string");
    let inside = serde_json::to_string(&[rig.s(&rig.ws.join("inside.txt")), rig.s(&rig.ws.join("sub"))]).expect("json");
    check_wants(&r, &[Want::Path("paths")], &q("paths", &inside), None).expect("a list of workspace paths is its elements, not one path");
    assert_eq!(check_wants(&r, &[Want::Absent("command")], &q("command", "sh -c id"), None), Err(Category::RunCommand));
    check_wants(&r, &[Want::Absent("command")], &q("command", " "), None).expect("an empty command is no command");
    let m = Scoped { username: "mia".into(), role: Role::Member };
    assert_eq!(head("/cli/clone/unpack", Some(&m)), Head::Refuse(Category::RegisterWorkspace));
}

#[test]
fn numbers_are_read_as_text_and_admin_routes_are_refused() {
    let rig = Rig::new();
    let r = rig.reach();
    let body = serde_json::json!({ "cwd": 123 });
    assert_eq!(check_wants(&r, &[Want::Path("cwd")], &HashMap::new(), Some(&body)), Err(Category::OutsideWorkspace), "a number is the relative path it becomes");
    let body = serde_json::json!({ "paths": [rig.s(&rig.ws.join("inside.txt")), 7] });
    assert_eq!(check_wants(&r, &[Want::Path("paths")], &HashMap::new(), Some(&body)), Err(Category::OutsideWorkspace), "a number in a list too");
    let m = Scoped { username: "mia".into(), role: Role::Member };
    for p in ["/cli/workspaces/create", "/cli/workspace/remove", "/cli/projects/delete", "/cli/vault/doctor"] {
        assert_eq!(head(p, Some(&m)), Head::Refuse(Category::AdminOnly), "{p}");
        assert_eq!(head(p, None), Head::Pass, "{p}: Admin and Owner as before");
    }
    assert_eq!(head("/cli/onboarding/adopt", Some(&m)), Head::Check(&[Want::Path("source")]));
}

#[cfg(unix)]
#[test]
fn a_file_with_a_second_name_is_refused() {
    let rig = Rig::new();
    std::fs::hard_link(rig.home.join(".k2").join("token"), rig.ws.join("token-copy")).expect("hard link");
    assert_eq!(rig.reach().check(&rig.s(&rig.ws.join("token-copy"))), Err(Category::HardLink));
    rig.reach().check(&rig.s(&rig.ws.join("inside.txt"))).expect("one name");
}

// ── who the gate holds ────────────────────────────────────────────────

const OWNER: &str = "the-owner-token";

/// A login and its session.
fn signed_in(name: &str, role: Role) -> String {
    use k2_core::connect_users as cu;
    cu::add_user(name, "password123").expect("add");
    cu::set_role(name, role).expect("role");
    cu::create_session(name)
}

/// Does the gate answer (refuse) a GET of `file` itself, for the request that
/// carries `token`?
async fn refuses(token: &str, file: &Path) -> bool {
    use tokio::io::AsyncWriteExt;
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let mut client = tokio::net::TcpStream::connect(l.local_addr().expect("addr")).await.expect("connect");
    let (mut stream, _) = l.accept().await.expect("accept");
    client.write_all(b"GET / HTTP/1.1\r\n\r\n").await.expect("a request");
    let query = format!("path={}&token={token}", file.display());
    gate_tcp(&mut stream, &mut [0u8; 1024], "/cli/fs/read-file", &query, OWNER, false).await
}

/// A request is one person's from its start to its end: the gate holds whom
/// the first check let in, also when the logins can't be read a moment later,
/// the session ended or the role changed; and an Admin goes on. Where nobody
/// can tell whose session it is, the lowest role.
#[test]
fn the_gate_holds_whom_the_first_check_let_in() {
    use k2_core::connect_users as cu;
    use k2_core::terminal::write_floor;
    let rig = Rig::new();
    let db = k2_core::db::init_for_tests();
    let id = uuid::Uuid::new_v4().to_string();
    db.lock().execute("INSERT INTO projects (id, name, path) VALUES (?1, ?1, ?2)", [&id, &rig.s(&rig.ws)]).expect("the workspace");
    let (inside, outside) = (rig.ws.join("inside.txt"), rig.home.join("other/x.txt"));
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");

    type Then = fn(&str);
    let nothing: Then = |_| {};
    let unreadable: Then = |_| std::fs::write(cu::store_path(), "{").expect("the logins");
    let signs_out: Then = |t| assert!(cu::logout_session(t).is_some(), "signed out");
    for (what, then) in [("nothing", nothing), ("the logins can't be read", unreadable), ("the session ends", signs_out)] {
        let good = || std::fs::read(cu::store_path()).expect("the logins");
        for (role, held) in [(Role::VoiceChat, true), (Role::Member, true), (Role::Admin, false), (Role::Owner, false)] {
            let name = format!("g{}", uuid::Uuid::new_v4().simple());
            let token = signed_in(&name, role);
            let logins = good();
            rt.block_on(write_floor::scope(async {
                crate::session_origin::name_request_pass(Some(&token), &cu::session_pass(&token));
                then(&token);
                let who = held.then(|| Scoped { username: name.clone(), role });
                let params = HashMap::from([("token".to_string(), token.clone())]);
                assert_eq!(scoped_login(&format!("token={token}"), OWNER), who, "{what}: {role:?}");
                assert_eq!(scoped_login_in(&params), who, "{what}: {role:?}, a route's params");
                assert_eq!(crate::session_origin::below_admin_login(Some(&token)), who.clone().map(|w| w.username), "{what}: {role:?}, sessions");
                assert_eq!(crate::member_chats::MemberChats::of(&params).is_some(), held, "{what}: {role:?}, chats");
                let on_a_thread = crate::rt::spawn_blocking(move || scoped_login_in(&params)).await.expect("join");
                assert_eq!(on_a_thread, who, "{what}: {role:?}, on a thread of the request's");
                assert_eq!(refuses(&token, &outside).await, held, "{what}: {role:?}, a file outside");
                assert!(!refuses(&token, &inside).await, "{what}: {role:?}, a file of the workspace");
            }));
            std::fs::write(cu::store_path(), logins).expect("mended");
        }
    }

    // No first answer for this token: the lowest role, not nobody.
    let admin = signed_in("nobodyknows", Role::Admin);
    assert_eq!(held(&admin), None, "readable: an Admin");
    unreadable("");
    assert_eq!(held(&admin), Some(Scoped { username: String::new(), role: Role::VoiceChat }));
    rt.block_on(async {
        assert!(refuses(&admin, &outside).await, "refused");
        // Not a person's session: each route decides.
        for token in [OWNER, "sid-1.secret", "k2skn_a-pass", ""] {
            assert!(!refuses(token, &outside).await, "{token:?} isn't this gate's");
        }
    });
    db.lock().execute("DELETE FROM projects WHERE id = ?1", [&id]).expect("gone");
}

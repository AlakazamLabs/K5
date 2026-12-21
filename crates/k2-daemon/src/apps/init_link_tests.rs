//! `/cli/app/init` with links in the App's folder, in a dry run and in a
//! real one. In a workspace held to its folder (a fence, or a sandboxed
//! session): a link that stays in the workspace works, a file outside it is
//! neither shown nor written. In any other, a link may lead to another disk;
//! never to the product's own folder.

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use rusqlite::params;
use serde_json::{json, Value as J};

use super::super::routes::Who;

const CONF: &str = "{\n  \"productName\": \"My App\",\n  \"identifier\": \"com.you.app\",\n  \"bundle\": {\n    \"active\": true\n  }\n}\n";
const TOLD: &str = "only-for-its-owner";

struct Fx {
    _db: k2_core::db::TestDbGuard,
    _home: crate::test_support::TempHome,
    top: PathBuf,
    ws: PathBuf,
    app: PathBuf,
    out: PathBuf,
}

/// A workspace in this isolation mode with a Tauri repo in `app/`, a folder
/// `shared/` beside it, and a folder outside the workspace.
fn fx(mode: &str) -> Fx {
    let home = crate::test_support::TempHome::new();
    let db = k2_core::db::scoped_for_test();
    k2_core::deploy::set_enabled(true);
    let top = std::env::temp_dir().join(format!("k2-init-links-{}", uuid::Uuid::new_v4()));
    for d in ["ws/app/src-tauri", "ws/shared", "out"] {
        std::fs::create_dir_all(top.join(d)).unwrap();
    }
    let top = dunce::canonicalize(top).unwrap();
    let ws = top.join("ws");
    std::fs::write(ws.join("app/src-tauri/tauri.conf.json"), CONF).unwrap();
    k2_core::db::shared()
        .lock()
        .execute("INSERT INTO projects (id, name, path, handle, agents_can_manage_skin, isolation_mode) VALUES ('ws-l', 'ws-l', ?1, 'ws-l', 1, ?2)", params![ws.to_str().unwrap(), mode])
        .unwrap();
    Fx { _db: db, _home: home, app: ws.join("app"), out: top.join("out"), ws, top }
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.top);
    }
}

fn init(fx: &Fx, template: &str, dry: bool) -> J {
    let who = Who::Agent { project_id: "ws-l".into(), session_id: "sess-l".into() };
    let body = json!({ "folder": fx.app, "template": template, "name": "jobs", "dryRun": dry });
    super::route(&who, body.to_string().as_bytes()).unwrap_or_else(|e| panic!("{template} dry={dry}: {} {}", e.code, e.hint))
}

/// What the plan says about `path`: its action and note.
fn said(v: &J, path: &str) -> (String, String) {
    let f = v["files"].as_array().unwrap().iter().find(|f| f["path"] == path).unwrap_or_else(|| panic!("{path} isn't in {v}"));
    (f["action"].as_str().unwrap().into(), f["note"].as_str().unwrap().into())
}

fn refused(v: &J, path: &str, why: &str) {
    let (action, note) = said(v, path);
    assert!(action == "refused" && note.contains(why), "{path}: {action}: {note}");
}

/// Every file below `dir`, with its text.
fn all(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        match p.is_dir() {
            true => out.extend(all(&p)),
            false => out.push((p.clone(), std::fs::read_to_string(&p).unwrap())),
        }
    }
    out.sort();
    out
}

#[test]
fn a_config_outside_the_workspace_is_neither_shown_nor_changed() {
    let fx = fx("fence");
    let theirs = format!("{{\n  \"token\": \"{TOLD}\"\n}}\n");
    std::fs::write(fx.out.join("settings.json"), &theirs).unwrap();
    let conf = fx.app.join("src-tauri/tauri.conf.json");
    std::fs::remove_file(&conf).unwrap();
    symlink(fx.out.join("settings.json"), &conf).unwrap();
    for dry in [true, false] {
        let v = init(&fx, "tauri", dry);
        refused(&v, "src-tauri/tauri.conf.json", "it leads outside");
        assert!(!v.to_string().contains(TOLD), "dry={dry}: {v}");
        assert_eq!(all(&fx.out), [(fx.out.join("settings.json"), theirs.clone())], "dry={dry}");
        // The App's other files are planned and written as ever.
        assert_eq!(said(&v, "k2/README.md").0, "write", "dry={dry}");
        assert_eq!(fx.app.join("k2/README.md").exists(), !dry);
    }
}

#[test]
fn a_folder_that_leads_outside_the_workspace_gets_no_files() {
    let fx = fx("fence");
    std::fs::write(fx.out.join("compute.toml"), format!("[presets.x]\nnote = \"{TOLD}\"\n")).unwrap();
    symlink(&fx.out, fx.app.join("k2")).unwrap();
    symlink(&fx.out, fx.app.join(".k2")).unwrap();
    let before = all(&fx.out);
    for dry in [true, false] {
        let v = init(&fx, "tauri", dry);
        for path in ["k2/README.md", "k2/web.manifest.json", "k2/ci/build-linux.sh", ".k2/compute.toml", ".k2/ci.toml", ".k2/signer.toml"] {
            refused(&v, path, "it leads outside");
        }
        assert!(!v.to_string().contains(TOLD), "dry={dry}: {v}");
        assert_eq!(all(&fx.out), before, "dry={dry}");
        assert!(!fx.out.join("ci").exists(), "no folder made there either");
        if !dry {
            let list = v["applied"]["refused"].as_array().unwrap();
            assert!(list.contains(&json!("k2/README.md")), "{v}");
        }
    }
}

#[test]
fn a_link_that_leads_nowhere_makes_no_file_at_its_end() {
    let fx = fx("fence");
    std::fs::create_dir_all(fx.app.join("k2")).unwrap();
    symlink(fx.out.join("gone.json"), fx.app.join("k2/web.manifest.json")).unwrap();
    symlink(fx.out.join("gone"), fx.app.join(".k2")).unwrap();
    for dry in [true, false] {
        let v = init(&fx, "tauri", dry);
        refused(&v, "k2/web.manifest.json", "leads nowhere");
        refused(&v, ".k2/ci.toml", "leads nowhere");
        assert_eq!(all(&fx.out), [], "dry={dry}");
    }
}

/// Links that stay in the workspace: a linked folder, a linked file.
#[test]
fn a_link_inside_the_workspace_works() {
    let fx = fx("fence");
    std::fs::rename(fx.app.join("src-tauri/tauri.conf.json"), fx.ws.join("shared/conf.json")).unwrap();
    symlink("../../shared/conf.json", fx.app.join("src-tauri/tauri.conf.json")).unwrap();
    symlink(fx.ws.join("shared"), fx.app.join("k2")).unwrap();
    let dry = init(&fx, "tauri", true);
    assert_eq!(said(&dry, "src-tauri/tauri.conf.json").0, "edit");
    assert_eq!(said(&dry, "k2/README.md").0, "write");
    let v = init(&fx, "tauri", false);
    assert_eq!(v["applied"]["edited"], json!(["src-tauri/tauri.conf.json"]), "{v}");
    let conf = std::fs::read_to_string(fx.ws.join("shared/conf.json")).unwrap();
    assert!(conf.starts_with("{\n  \"productName\": \"My App\"") && conf.contains("createUpdaterArtifacts"), "{conf}");
    assert!(std::fs::symlink_metadata(fx.app.join("src-tauri/tauri.conf.json")).unwrap().is_symlink(), "the link stays");
    assert!(fx.ws.join("shared/README.md").is_file() && fx.ws.join("shared/ci/build-linux.sh").is_file());
    assert_eq!(v["applied"]["refused"], json!([]), "{v}");
}

/// Once a sandboxed session has worked there, a link that leads out counts
/// as behind the fence, whatever the mode says.
#[test]
fn a_sandboxed_session_holds_the_workspace_to_its_folder() {
    let fx = fx("off");
    symlink(&fx.out, fx.app.join("k2")).unwrap();
    k2_core::workspace::own_file::note_sandboxed(&fx.ws).expect("noted");
    let v = init(&fx, "tauri", false);
    refused(&v, "k2/README.md", "it leads outside");
    assert_eq!(all(&fx.out), []);
}

/// Without a fence: `src-tauri` on another disk and the whole `.k2` kept
/// elsewhere.
#[test]
fn without_a_fence_a_link_may_lead_to_another_disk() {
    let fx = fx("off");
    std::fs::rename(fx.app.join("src-tauri"), fx.out.join("tauri")).unwrap();
    symlink(fx.out.join("tauri"), fx.app.join("src-tauri")).unwrap();
    std::fs::create_dir_all(fx.out.join("dot")).unwrap();
    std::fs::write(fx.out.join("dot/compute.toml"), "[presets.x]\nmem = \"7G\"\n").unwrap();
    symlink(fx.out.join("dot"), fx.app.join(".k2")).unwrap();
    let v = init(&fx, "tauri", true);
    assert_eq!((said(&v, "src-tauri/tauri.conf.json").0.as_str(), said(&v, ".k2/compute.toml").0.as_str()), ("edit", "edit"));
    let v = init(&fx, "tauri", false);
    assert_eq!(v["applied"]["edited"], json!(["src-tauri/tauri.conf.json", ".k2/compute.toml"]), "{v}");
    let conf = std::fs::read_to_string(fx.out.join("tauri/tauri.conf.json")).unwrap();
    assert!(conf.contains("createUpdaterArtifacts"), "{conf}");
    for f in ["tauri/src/k2_http.rs", "tauri/PrivacyInfo.xcprivacy", "dot/ci.toml", "dot/signer.toml"] {
        assert!(fx.out.join(f).is_file(), "{f}");
    }
}

/// A person's folder in no workspace: as it is.
#[test]
fn a_persons_folder_in_no_workspace_follows_its_links() {
    let fx = fx("fence");
    let app = fx.out.join("site");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::create_dir_all(fx.out.join("disk")).unwrap();
    symlink(fx.out.join("disk"), app.join("k2")).unwrap();
    let body = json!({ "folder": app, "template": "static", "name": "site" }).to_string();
    let v = super::route(&Who::Owner, body.as_bytes()).unwrap_or_else(|e| panic!("{}: {}", e.code, e.hint));
    assert_eq!(v["applied"]["written"], json!(["k2/web.manifest.json"]), "{v}");
    assert!(fx.out.join("disk/web.manifest.json").is_file());
}

/// The product's own folder, fence or not.
#[test]
fn nothing_is_shown_from_or_written_to_the_products_own_folder() {
    for mode in ["off", "fence"] {
        let fx = fx(mode);
        let own = k2_core::paths::k2_home();
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("compute.toml"), format!("[presets.x]\nnote = \"{TOLD}\"\n")).unwrap();
        symlink(&own, fx.app.join(".k2")).unwrap();
        for dry in [true, false] {
            let v = init(&fx, "tauri", dry);
            for path in [".k2/compute.toml", ".k2/ci.toml", ".k2/signer.toml"] {
                let (action, note) = said(&v, path);
                assert_eq!(action, "refused", "{mode} {path}: {note}");
            }
            assert!(!v.to_string().contains(TOLD), "{mode} dry={dry}: {v}");
            assert!(!own.join("ci.toml").exists() && !own.join("signer.toml").exists(), "{mode}");
        }
    }
}

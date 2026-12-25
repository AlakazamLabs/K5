//! `types: true` on validate or build: for a workspace held to its folder, K5 starts no TypeScript checker, whoever asks.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Value as J};

use super::routes::Who;

const MANIFEST: &str = r#"{"schema":1,"kind":"app","id":"typed","name":"Typed","version":"1.0.0","caps":["thread:read"],
  "bindings":{"room":{"type":"room","max":1,"caps":["thread:read"]}},"roles":{"client":{"room":["thread:read"]}},
  "host":{"mode":"cmd","start":["node","server.js"]}}"#;

struct Fx {
    ws: PathBuf,
    /// Made by the folder's checker when it runs.
    ran: PathBuf,
    home: crate::test_support::TempHome,
    _db: k2_core::db::TestDbGuard,
}

impl Fx {
    fn new(mode: &str) -> Fx {
        let db = k2_core::db::scoped_for_test();
        let home = crate::test_support::TempHome::new();
        k2_core::deploy::set_enabled(true);
        let ws = home.path().join("ws");
        let ran = ws.join("tsc-ran");
        let app = ws.join("app");
        std::fs::create_dir_all(app.join("node_modules/.bin")).expect("folders");
        std::fs::write(app.join("manifest.json"), MANIFEST).expect("manifest");
        std::fs::write(app.join("server.js"), "export default {};\n").expect("server");
        std::fs::write(app.join("tsconfig.json"), "{}").expect("tsconfig");
        program(&app.join("node_modules/.bin/tsc"), &ran);
        add_ws("t-ws", &ws, mode);
        Fx { ws, ran, home, _db: db }
    }

    fn app(&self) -> String {
        self.ws.join("app").to_string_lossy().into_owned()
    }
}

fn program(at: &Path, mark: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(at, format!("#!/bin/sh\n: > '{}'\nexit 0\n", mark.display())).expect("a program");
    std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o755)).expect("runnable");
}

fn add_ws(id: &str, path: &Path, mode: &str) {
    std::fs::create_dir_all(path).expect("a workspace");
    k2_core::db::shared()
        .lock()
        .execute("INSERT INTO projects (id, name, path, isolation_mode) VALUES (?1, ?1, ?2, ?3)", rusqlite::params![id, path.to_string_lossy(), mode])
        .expect("registered");
}

fn ask(path: &str, who: Who, body: J) -> (String, J) {
    let r = super::routes::handle(path, who, body.to_string().as_bytes(), &HashMap::new());
    (r.status.to_string(), serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", r.body)))
}

fn agent() -> Who {
    Who::Agent { project_id: "t-ws".into(), session_id: "s-1".into() }
}

/// Asked for the types, answered without them, and the checker wasn't started.
fn not_started(f: &Fx, what: &str, path: &str, who: Who, body: J) {
    let (st, v) = ask(path, who, body);
    assert!(!f.ran.exists(), "{what}: the checker was started: {st} {v}");
    assert!(v.to_string().contains("types_not_here"), "{what}: {st} {v}");
}

#[test]
fn a_workspace_held_to_its_folder_gets_no_checker_whoever_asks() {
    let f = Fx::new("fence");
    std::fs::write(f.ws.join("other.json"), MANIFEST).expect("a manifest beside it");
    let through = f.home.path().join("through");
    std::os::unix::fs::symlink(&f.ws, &through).expect("a link into the workspace");
    for who in [agent(), Who::Owner] {
        not_started(&f, "validate", "/cli/app/validate", who.clone(), json!({ "folder": f.app(), "types": true }));
        // Checked as a copy that is staged outside the workspace.
        not_started(&f, "with a manifest", "/cli/app/validate", who.clone(), json!({ "folder": f.app(), "types": true, "manifest": f.ws.join("other.json") }));
        // Without types it validates normally.
        let (st, v) = ask("/cli/app/validate", who, json!({ "folder": f.app() }));
        assert!(st.starts_with("200") && v["ok"] == true, "{st} {v}");
    }
    not_started(&f, "build", "/cli/app/build", Who::Owner, json!({ "folder": f.app(), "types": true }));
    not_started(&f, "through a link", "/cli/app/validate", Who::Owner, json!({ "folder": through.join("app"), "types": true }));
}

#[test]
fn a_sandboxed_workspace_gets_none_either() {
    let f = Fx::new("off");
    k2_core::db::shared().lock().execute("UPDATE projects SET sandbox_fs_mode = 'workspace' WHERE id = 't-ws'", []).expect("sandboxed");
    not_started(&f, "sandboxed", "/cli/app/validate", agent(), json!({ "folder": f.app(), "types": true }));
}

/// The folder's own app, put somewhere else.
fn app_at(f: &Fx, at: PathBuf) -> PathBuf {
    std::fs::create_dir_all(at.join("node_modules/.bin")).expect("folders");
    std::fs::write(at.join("manifest.json"), MANIFEST).expect("manifest");
    std::fs::write(at.join("server.js"), "export default {};\n").expect("server");
    std::fs::write(at.join("tsconfig.json"), "{}").expect("tsconfig");
    program(&at.join("node_modules/.bin/tsc"), &f.ran);
    at
}

fn started(f: &Fx, what: &str, who: Who, folder: &Path) {
    let (st, v) = ask("/cli/app/validate", who, json!({ "folder": folder, "types": true }));
    assert!(st.starts_with("200") && v["report"]["checks"].to_string().contains("types:tsc"), "{what}: {st} {v}");
    std::fs::remove_file(&f.ran).unwrap_or_else(|e| panic!("{what}: its own checker didn't run: {e}"));
}

fn link(to: &Path, at: &Path) {
    std::os::unix::fs::symlink(to, at).expect("a link");
}

fn refused(f: &Fx, what: &str, folder: &Path) {
    not_started(f, what, "/cli/app/validate", Who::Owner, json!({ "folder": folder, "types": true }));
}

/// `t-ws` held, `t-open` beside it not.
fn beside() -> (Fx, PathBuf) {
    let f = Fx::new("fence");
    let open = f.home.path().join("open");
    add_ws("t-open", &open, "off");
    app_at(&f, open.join("app"));
    (f, open)
}

#[test]
fn a_link_in_a_held_workspace_leads_to_no_checker() {
    let (f, open) = beside();
    let out = app_at(&f, f.home.path().join("outside/app"));
    link(&out, &f.ws.join("out-link"));
    refused(&f, "to a folder outside", &f.ws.join("out-link"));
    link(&open.join("app"), &f.ws.join("open-link"));
    refused(&f, "to a workspace that isn't held", &f.ws.join("open-link"));
}

#[test]
fn a_folder_in_no_workspace_gets_one_only_while_none_is_held() {
    let f = Fx::new("off");
    let loose = app_at(&f, f.home.path().join("loose/app"));
    let own_tmp = app_at(&f, k2_core::paths::k2_home().join("agents/t-ws/tmp/app"));
    started(&f, "none held", Who::Owner, &loose);
    add_ws("t-other", &f.home.path().join("other"), "fence");
    refused(&f, "in no workspace", &loose);
    refused(&f, "an agent's temp folder", &own_tmp);
    // Also when the home is a workspace of its own.
    add_ws("t-home", f.home.path(), "off");
    refused(&f, "an agent's temp folder in the home's workspace", &own_tmp);
    refused(&f, "a tool's folder", &app_at(&f, f.home.path().join(".tool/app")));
    started(&f, "in the home's workspace", Who::Owner, &loose);
}

#[test]
fn a_link_on_the_way_stays_in_workspaces_that_arent_held() {
    let (f, open) = beside();
    let home = f.home.path();
    link(&open.join("app"), &open.join("again"));
    started(&f, "a link in it", Who::Owner, &open.join("again"));
    // Out through a folder nobody knows, and back.
    std::fs::create_dir_all(home.join("foreign")).expect("a folder");
    link(&open.join("app"), &home.join("foreign/back"));
    link(&home.join("foreign/back"), &open.join("round"));
    refused(&f, "through a foreign folder and back", &open.join("round"));
    refused(&f, "a link in a foreign folder", &home.join("foreign/back"));
    refused(&f, "a way with ..", &open.join("app/../app"));
    // The folder above a workspace is a link, and it is registered so.
    std::fs::create_dir_all(home.join("disk/proj")).expect("a folder");
    link(&home.join("disk"), &home.join("work"));
    add_ws("t-linked", &home.join("work/proj"), "off");
    app_at(&f, home.join("disk/proj/app"));
    started(&f, "below a link", Who::Owner, &home.join("work/proj/app"));
}

#[test]
fn a_held_workspace_and_one_that_isnt_inside_each_other() {
    let (f, open) = beside();
    // Not held, inside a held one: the outer one's too.
    add_ws("t-inner", &f.ws.join("app"), "off");
    refused(&f, "inside a held one", &f.ws.join("app"));
    // Held, inside one that isn't.
    add_ws("t-inner-held", &open.join("held"), "fence");
    refused(&f, "a held one inside", &app_at(&f, open.join("held/app")));
    started(&f, "beside the held one inside", Who::Owner, &open.join("app"));
}

/// A held workspace whose folder isn't a full path: which folders are held
/// can't be told then.
#[test]
fn nobody_gets_one_when_it_cant_be_told() {
    let f = Fx::new("off");
    k2_core::db::shared()
        .lock()
        .execute("INSERT INTO projects (id, name, path, isolation_mode) VALUES ('t-odd', 't-odd', 'not/a/full/path', 'fence')", [])
        .expect("registered");
    refused(&f, "can't be told", &f.ws.join("app"));
}

/// Whose a Seed's folder was isn't known for sure.
#[test]
fn a_seed_gets_none_while_a_workspace_is_held() {
    let f = Fx::new("off");
    let (st, v) = ask("/cli/app/build", Who::Owner, json!({ "folder": f.app() }));
    assert!(st.starts_with("200"), "{st} {v}");
    let seed = v["seed"]["hash"].as_str().expect("a hash").to_string();
    add_ws("t-other", &f.home.path().join("other"), "fence");
    not_started(&f, "a Seed", "/cli/app/validate", Who::Owner, json!({ "seed": seed, "types": true }));
    let (st, v) = ask("/cli/app/validate", Who::Owner, json!({ "seed": seed }));
    assert!(st.starts_with("200") && v["ok"] == true, "{st} {v}");
}

#[test]
fn a_workspace_that_isnt_held_keeps_its_checker() {
    let f = Fx::new("off");
    add_ws("t-other", &f.home.path().join("other"), "fence");
    let admin = Who::Login { username: "ada".into(), role: k2_core::connect_users::Role::Admin };
    for who in [agent(), Who::Owner, admin] {
        started(&f, "beside a held one", who, &f.ws.join("app"));
    }
}

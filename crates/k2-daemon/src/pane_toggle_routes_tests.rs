//! The toggle's routes: who may switch (the Admin floor, the owner token,
//! a shell tab on each switch, an agent's passport by its session), the
//! refusal of a provider the pane can't run yet, the saved-on paths with
//! the gates open, the workspace override's reads (by the per-workspace
//! read rule) and sets, the audit line and the change events, and the two
//! generic writers that must refuse the toggle.

use std::cell::RefCell;

use super::*;
use crate::sidecar_routes::{AgentCaller, Caller};
use k2_core::db::schema::WorkspaceSession;
use k2_core::pane::toggle::Gates;
use serde_json::{json, Value};

const BUILT: Gates = Gates { rewrite_built: true, resume_taken: false };

/// The tests' [`Pane`]: any gates, and the change events it was told.
struct Open {
    gates: Gates,
    events: RefCell<Vec<&'static str>>,
}

impl Open {
    fn new(gates: Gates) -> Open {
        Open { gates, events: RefCell::new(Vec::new()) }
    }
    fn events(&self) -> Vec<&'static str> {
        std::mem::take(&mut *self.events.borrow_mut())
    }
}

impl Pane for Open {
    fn states(&self) -> Vec<toggle::ProviderState> {
        toggle::provider_states_with(self.gates)
    }
    fn set_provider(&self, provider: &str, on: bool) -> Result<Change<bool>, SetError> {
        toggle::set_provider_with(provider, on, self.gates)
    }
    fn workspace_state(&self, project_id: &str) -> Result<toggle::WorkspaceState, SetError> {
        toggle::workspace_state_with(project_id, self.gates)
    }
    fn set_workspace(&self, project_id: &str, value: Option<bool>) -> Result<Change<Option<bool>>, SetError> {
        toggle::set_workspace_with(project_id, value, self.gates)
    }
    fn emit(&self, event: HookEvent) {
        self.events.borrow_mut().push(event.event_name());
    }
}

fn agent_of(project_id: &str) -> Caller {
    Caller::Agent(AgentCaller { project_id: project_id.to_string(), map_key: None, args: Vec::new(), sandboxed: false })
}

fn params(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn call_on(pane: &Open, path: &str, post: bool, pairs: &[(&str, &str)], caller: &Caller) -> (String, Value) {
    let r = route(path, post, &params(pairs), caller, "test", pane);
    (r.status.to_string(), serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)))
}

fn call(path: &str, post: bool, pairs: &[(&str, &str)], caller: &Caller, gates: Gates) -> (String, Value) {
    call_on(&Open::new(gates), path, post, pairs, caller)
}

fn login(role: Option<k2_core::connect_users::Role>) -> Caller {
    let name = format!("pl{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
    k2_core::connect_users::add_user(&name, "password123").expect("add user");
    if let Some(role) = role {
        k2_core::connect_users::set_role(&name, role).expect("role");
    }
    Caller::Login { username: name }
}

/// A registered workspace under the temp HOME, pinned to `harness`: (id, handle).
fn workspace(home: &crate::test_support::TempHome, tag: &str, harness: &str) -> (String, String) {
    let handle = format!("{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let dir = home.path().join(&handle);
    std::fs::create_dir_all(&dir).expect("workspace dir");
    let path = dir.to_string_lossy().to_string();
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle, agent_mode, agent_enabled) VALUES (?1, ?2, ?3, ?2, 'manager', 1)",
        rusqlite::params![id, handle, path],
    )
    .expect("insert project");
    WorkspaceSession::upsert(&conn, &format!("ws-{}", uuid::Uuid::new_v4()), &id, None, None, harness, "user", "running")
        .expect("pin");
    (id, handle)
}

fn stored_on(provider: &str) -> bool {
    k2_core::pane::toggle::provider_on(provider)
}

/// The audit lines this module wrote, oldest first.
fn audit_lines() -> Vec<Value> {
    k2_core::auth_audit::tail(200)
        .expect("read the audit log")
        .into_iter()
        .filter(|l| l["event"] == "pane-switch")
        .collect()
}

#[test]
fn the_routes_have_their_floors_and_passports_reach_them() {
    use crate::routes::route_policy::{lookup, Floor};
    let p = lookup(PROVIDER).expect("provider row");
    assert_eq!((p.get, p.post), (None, Some(Floor::Admin)), "the provider switch is POST only, Admin");
    let s = lookup(SUPPORT).expect("support row");
    assert_eq!((s.get, s.post), (Some(Floor::Member), None));
    let w = lookup(WORKSPACE).expect("workspace row");
    assert_eq!((w.get, w.post), (Some(Floor::Member), Some(Floor::Admin)));
    for path in [SUPPORT, PROVIDER, WORKSPACE] {
        assert!(crate::session_token::is_agent_verb(path), "{path}: a passport must reach the handler");
    }
}

#[test]
fn a_get_on_the_provider_switch_is_405() {
    let pane = Open::new(Gates::CURRENT);
    let r = route(PROVIDER, false, &params(&[("provider", "grok"), ("pane", "off")]), &Caller::Owner, "test", &pane);
    assert_eq!(r.status, "405 Method Not Allowed");
    let r = route(SUPPORT, true, &HashMap::new(), &Caller::Owner, "test", &pane);
    assert_eq!(r.status, "405 Method Not Allowed");
}

#[test]
fn support_lists_four_providers_in_order_all_off_and_unsupported() {
    let _home = crate::test_support::TempHome::new();
    let (s, v) = call(SUPPORT, false, &[], &Caller::Owner, Gates::CURRENT);
    assert_eq!(s, "200 OK", "{v}");
    let rows = v["providers"].as_array().expect("providers");
    let ids: Vec<_> = rows.iter().map(|r| r["provider"].as_str().expect("id")).collect();
    assert_eq!(ids, ["grok", "agy", "claude", "codex"]);
    for r in rows {
        assert_eq!((&r["pane"], &r["supported"], &r["note"]), (&json!(false), &json!(false), &Value::Null), "{r}");
    }
    let (grok, aider) = (format!("pg-{}", uuid::Uuid::new_v4()), format!("pa-{}", uuid::Uuid::new_v4()));
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        for (id, cmd) in [(&grok, "grok --always-approve"), (&aider, "aider")] {
            conn.execute(
                "INSERT INTO agent_presets (id, label, command, icon, enabled, sort_order, is_built_in) VALUES (?1, ?1, ?2, '', 1, 99, 0)",
                rusqlite::params![id, cmd],
            )
            .expect("insert preset");
        }
    }
    let (_, v) = call(SUPPORT, false, &[], &Caller::Owner, Gates::CURRENT);
    assert_eq!(v["presets"][&grok], json!("grok"), "the page's preset → provider map: {v}");
    assert_eq!(v["presets"][&aider], Value::Null, "none of the four: {v}");
    assert!(v["presets"].as_object().expect("an object").contains_key(&aider), "{v}");
    let (s, v) = call(SUPPORT, false, &[("provider", "codex")], &agent_of("any"), Gates::CURRENT);
    assert_eq!((s.as_str(), &v["provider"], &v["supported"]), ("200 OK", &json!("codex"), &json!(false)), "an agent reads");
    let (s, _) = call(SUPPORT, false, &[], &login(None), Gates::CURRENT);
    assert_eq!(s, "200 OK", "a Member reads the provider list");
}

#[test]
fn an_unknown_provider_is_not_found_with_the_list() {
    let _home = crate::test_support::TempHome::new();
    let hint = k2_core::pane::toggle::unknown_provider_hint();
    let (s, v) = call(SUPPORT, false, &[("provider", "cursor")], &Caller::Owner, Gates::CURRENT);
    assert_eq!((s.as_str(), &v["error"]["code"], &v["error"]["hint"]), ("404 Not Found", &json!("not_found"), &json!(hint)), "{v}");
    let (s, v) = call(PROVIDER, true, &[("provider", "cursor"), ("pane", "on")], &Caller::Owner, Gates::ALL_OPEN);
    assert_eq!((s.as_str(), &v["error"]["code"]), ("404 Not Found", &json!("not_found")), "{v}");
}

/// Every provider is unsupported, and an on is refused with the named error
/// and the plain sentence; nothing is saved.
#[test]
fn turning_an_unsupported_provider_on_is_refused_and_not_saved() {
    let _home = crate::test_support::TempHome::new();
    let (s, v) = call(PROVIDER, true, &[("provider", "grok"), ("pane", "on")], &Caller::Owner, Gates::CURRENT);
    assert_eq!((s.as_str(), &v["error"]["code"]), ("409 Conflict", &json!("pane_unsupported")), "{v}");
    assert_eq!(v["error"]["hint"], json!(k2_core::pane::toggle::unsupported_sentence("grok")));
    assert!(!stored_on("grok"));
    let (s, v) = call(PROVIDER, true, &[("provider", "grok"), ("pane", "off")], &Caller::Owner, Gates::CURRENT);
    assert_eq!((s.as_str(), &v["changed"], &v["pane"]), ("200 OK", &json!(false), &json!(false)), "off is a no-op: {v}");
}

#[test]
fn with_the_gates_open_the_owner_turns_a_provider_on_and_off() {
    let _home = crate::test_support::TempHome::new();
    let (s, v) = call(PROVIDER, true, &[("provider", "grok"), ("pane", "on")], &Caller::Owner, BUILT);
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!(v, json!({ "provider": "grok", "pane": true, "supported": true, "note": null, "changed": true }));
    assert!(stored_on("grok"));
    let (_, v) = call(PROVIDER, true, &[("provider", "grok"), ("pane", "true")], &Caller::Owner, BUILT);
    assert_eq!(v["changed"], json!(false), "already on: {v}");
    let (_, v) = call(SUPPORT, false, &[], &Caller::Owner, BUILT);
    assert_eq!(v["providers"][0]["pane"], json!(true), "{v}");
    let (_, v) = call(PROVIDER, true, &[("provider", "grok"), ("pane", "off")], &Caller::Owner, BUILT);
    assert_eq!((&v["pane"], &v["changed"]), (&json!(false), &json!(true)), "{v}");
}

/// The provider switch is server-wide, so only the owner token
/// and Owner or Admin logins set it. An agent, a shell tab and a
/// Member login are refused, each with its own code, and nothing is written.
#[test]
fn only_the_owner_or_an_admin_flips_the_provider_switch() {
    use k2_core::connect_users::Role;
    let _home = crate::test_support::TempHome::new();
    let set = [("provider", "grok"), ("pane", "on")];
    let (s, v) = call(PROVIDER, true, &set, &agent_of("ws-a"), BUILT);
    assert_eq!((s.as_str(), &v["error"]["code"]), ("403 Forbidden", &json!(NEEDS_PERSON)), "{v}");
    let hint = v["error"]["hint"].as_str().expect("hint");
    assert!(hint.contains("the owner") && hint.contains("Owner or Admin login") && !hint.contains("shell tab"), "{hint}");
    let (s, v) = call(PROVIDER, true, &set, &Caller::Shell { project_id: "ws-a".into() }, BUILT);
    assert_eq!((s.as_str(), &v["error"]["code"]), ("403 Forbidden", &json!(NEEDS_OWNER_OR_ADMIN)), "{v}");
    let hint = v["error"]["hint"].as_str().expect("hint");
    assert!(hint.contains("server-wide") && hint.contains("Owner or Admin login") && hint.contains("agent pane <workspace>"), "{hint}");
    let (s, v) = call(PROVIDER, true, &set, &login(None), BUILT);
    assert_eq!((s.as_str(), &v["error"]["code"]), ("403 Forbidden", &json!("admin_only")), "{v}");
    let (s, v) = call(PROVIDER, true, &set, &Caller::WrongCredential, BUILT);
    assert_eq!((s.as_str(), &v["error"]["code"]), ("403 Forbidden", &json!("wrong_credential")), "{v}");
    let (s, v) = call(PROVIDER, true, &set, &Caller::Invalid, BUILT);
    assert_eq!((s.as_str(), &v["error"]["code"]), ("403 Forbidden", &json!("invalid_token")), "{v}");
    assert!(!stored_on("grok"), "nothing written");

    for (caller, pane) in [(Caller::Owner, "on"), (login(Some(Role::Admin)), "off"), (login(Some(Role::Owner)), "on")] {
        let (s, v) = call(PROVIDER, true, &[("provider", "grok"), ("pane", pane)], &caller, BUILT);
        assert_eq!((s.as_str(), &v["changed"]), ("200 OK", &json!(true)), "{caller:?}: {v}");
    }
}

#[test]
fn a_provider_set_needs_a_provider_and_on_or_off() {
    let _home = crate::test_support::TempHome::new();
    for pairs in [&[("pane", "on")][..], &[("provider", "grok")][..], &[("provider", "grok"), ("pane", "inherit")][..]] {
        let (s, v) = call(PROVIDER, true, pairs, &Caller::Owner, BUILT);
        assert_eq!((s.as_str(), &v["error"]["code"]), ("400 Bad Request", &json!("usage")), "{pairs:?}: {v}");
    }
}

#[test]
fn a_workspace_shows_its_override_source_and_provider() {
    let home = crate::test_support::TempHome::new();
    let (id, handle) = workspace(&home, "pw", "grok");
    let (s, v) = call(WORKSPACE, false, &[("workspace", &handle)], &agent_of(&id), Gates::CURRENT);
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!(
        v,
        json!({ "workspace": handle, "override": null, "effective": false, "source": "unsupported", "provider": "grok", "provider_supported": false })
    );
    let (_, v) = call(WORKSPACE, false, &[("workspace", &handle)], &Caller::Owner, BUILT);
    assert_eq!((&v["source"], &v["effective"], &v["provider_supported"]), (&json!("provider"), &json!(false), &json!(true)), "{v}");
}

/// A workspace's state is read by whoever may open that
/// workspace's terminals (the terminal access check, as `/cli/terminal/read`
/// gets it). An agent reads its own; one that may not open another's is
/// refused with that check's code; once it may, it reads.
#[test]
fn a_workspace_s_state_is_read_by_who_may_open_its_terminals() {
    let home = crate::test_support::TempHome::new();
    let (id, handle) = workspace(&home, "pr", "grok");
    let (other, _) = workspace(&home, "po", "grok");
    let ws = [("workspace", handle.as_str())];
    for caller in [Caller::Owner, login(None), agent_of(&id), Caller::Shell { project_id: id.clone() }] {
        let (s, v) = call(WORKSPACE, false, &ws, &caller, Gates::CURRENT);
        assert_eq!(s, "200 OK", "{caller:?}: {v}");
    }
    for caller in [agent_of(&other), Caller::Shell { project_id: other.clone() }] {
        let (s, v) = call(WORKSPACE, false, &ws, &caller, Gates::CURRENT);
        assert_eq!((s.as_str(), &v["error"]["code"]), ("403 Forbidden", &json!(crate::comms::NOT_CONNECTED)), "{caller:?}: {v}");
        assert!(v.get("override").is_none() && v.get("provider").is_none(), "nothing of the state: {v}");
    }
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::WorkspaceRelation::create(&conn, &uuid::Uuid::new_v4().to_string(), &other, &id, "collaborator")
            .expect("connect the two workspaces");
    }
    let (s, v) = call(WORKSPACE, false, &ws, &agent_of(&other), Gates::CURRENT);
    assert_eq!(s, "200 OK", "a caller that may open its terminals reads it: {v}");
}

#[test]
fn a_workspace_set_inherit_and_its_refusals() {
    let home = crate::test_support::TempHome::new();
    let (id, handle) = workspace(&home, "px", "grok");
    let ws = handle.as_str();
    let (s, v) = call(WORKSPACE, true, &[("workspace", ws), ("pane", "on")], &Caller::Owner, Gates::CURRENT);
    assert_eq!((s.as_str(), &v["error"]["code"]), ("409 Conflict", &json!("pane_unsupported")), "{v}");
    assert_eq!(v["error"]["hint"], json!(k2_core::pane::toggle::unsupported_sentence("grok")));
    assert_eq!(k2_core::pane::toggle::workspace_override(&id), Ok(None));

    let (s, v) = call(WORKSPACE, true, &[("workspace", ws), ("pane", "on")], &Caller::Owner, BUILT);
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!((&v["override"], &v["effective"], &v["source"], &v["changed"]), (&json!(true), &json!(true), &json!("workspace"), &json!(true)));
    let (_, v) = call(WORKSPACE, true, &[("workspace", ws), ("pane", "on")], &Caller::Owner, BUILT);
    assert_eq!(v["changed"], json!(false), "already so: {v}");
    let (_, v) = call(WORKSPACE, true, &[("workspace", ws), ("pane", "off")], &Caller::Shell { project_id: id.clone() }, BUILT);
    assert_eq!((&v["override"], &v["changed"]), (&json!(false), &json!(true)), "a person's shell tab sets a workspace: {v}");
    let (_, v) = call(WORKSPACE, true, &[("workspace", ws), ("pane", "inherit")], &Caller::Owner, Gates::CURRENT);
    assert_eq!((&v["override"], &v["source"], &v["changed"]), (&Value::Null, &json!("unsupported"), &json!(true)), "{v}");

    // Another workspace's shell tab.
    let (other, _) = workspace(&home, "py", "grok");
    let (s, v) = call(WORKSPACE, true, &[("workspace", ws), ("pane", "off")], &Caller::Shell { project_id: other }, BUILT);
    assert_eq!((s.as_str(), &v["error"]["code"]), ("403 Forbidden", &json!("own_workspace_only")), "{v}");
    assert_eq!(k2_core::pane::toggle::workspace_override(&id), Ok(None), "nothing was changed");

    // Fail-first: an agent's passport, its own workspace or another's.
    for caller in [agent_of(&id), agent_of("someone-else")] {
        let (s, v) = call(WORKSPACE, true, &[("workspace", ws), ("pane", "off")], &caller, BUILT);
        assert_eq!((s.as_str(), &v["error"]["code"]), ("403 Forbidden", &json!(NEEDS_PERSON)), "{v}");
        assert!(v["error"]["hint"].as_str().expect("hint").contains("shell tab"), "the workspace switch's hint names the shell tab: {v}");
    }
    assert_eq!(k2_core::pane::toggle::workspace_override(&id), Ok(None), "the agents changed nothing");

    let (s, v) = call(WORKSPACE, true, &[("workspace", ws), ("pane", "off")], &login(None), BUILT);
    assert_eq!((s.as_str(), &v["error"]["code"]), ("403 Forbidden", &json!("admin_only")), "{v}");

    let (s, v) = call(WORKSPACE, true, &[("workspace", "no-such-workspace-xyz"), ("pane", "off")], &Caller::Owner, BUILT);
    assert_eq!((s.as_str(), &v["error"]["code"]), ("404 Not Found", &json!("not_found")), "{v}");
    let (s, v) = call(WORKSPACE, false, &[], &Caller::Owner, BUILT);
    assert_eq!((s.as_str(), &v["error"]["code"]), ("400 Bad Request", &json!("usage")), "{v}");
    let (s, v) = call(WORKSPACE, true, &[("workspace", ws), ("pane", "maybe")], &Caller::Owner, BUILT);
    assert_eq!((s.as_str(), &v["error"]["code"]), ("400 Bad Request", &json!("usage")), "{v}");
}

/// Each set and each refused set leaves one audit line: these fields
/// exactly, the owner's name as the actor, no token, and no caller text but
/// known ids and handles (other text is its length, capped).
#[test]
fn every_set_leaves_one_bounded_audit_line_with_no_token() {
    use k2_core::connect_users::Role;
    let home = crate::test_support::TempHome::new();
    let (id, handle) = workspace(&home, "pa", "grok");
    let before = audit_lines().len();
    call(PROVIDER, true, &[("provider", "grok"), ("pane", "on")], &Caller::Owner, BUILT);
    let admin = login(Some(Role::Admin));
    let Caller::Login { username } = &admin else { unreachable!() };
    call(PROVIDER, true, &[("provider", "grok"), ("pane", "off")], &admin, BUILT);
    call(PROVIDER, true, &[("provider", "grok"), ("pane", "off")], &admin, BUILT);
    call(PROVIDER, true, &[("provider", "grok"), ("pane", "on")], &Caller::Owner, Gates::CURRENT);
    let long = "x/".repeat(3000);
    call(PROVIDER, true, &[("provider", &long), ("pane", "on")], &agent_of("ws-a"), BUILT);
    call(WORKSPACE, true, &[("workspace", &handle), ("pane", "on")], &Caller::Shell { project_id: id }, BUILT);
    call(WORKSPACE, true, &[("workspace", &handle), ("pane", "off")], &Caller::Shell { project_id: "w".into() }, BUILT);
    call(WORKSPACE, true, &[("workspace", "/home/alice/secret plans"), ("pane", "off")], &Caller::Owner, BUILT);
    call(WORKSPACE, true, &[("workspace", &long), ("pane", "off")], &Caller::Invalid, BUILT);
    call(WORKSPACE, true, &[("workspace", &handle), ("pane", "maybe")], &Caller::Owner, BUILT);
    call(WORKSPACE, false, &[("workspace", &handle)], &Caller::Owner, BUILT);
    call(SUPPORT, false, &[], &Caller::Owner, BUILT);

    let lines = audit_lines();
    let lines = &lines[before..];
    let outcomes: Vec<&str> = lines.iter().map(|l| l["outcome"].as_str().expect("outcome")).collect();
    assert_eq!(
        outcomes,
        [
            "provider:grok:off->on".to_string(),
            "provider:grok:on->off".to_string(),
            "provider:grok:off->off".to_string(),
            "refused:pane_unsupported:provider:grok:on".to_string(),
            "refused:pane_needs_person:provider:<unknown, over 1000 chars>".to_string(),
            format!("workspace:{handle}:inherit->on"),
            format!("refused:own_workspace_only:workspace:{handle}"),
            "refused:not_found:workspace:<unknown, 24 chars>".to_string(),
            "refused:invalid_token:workspace:<unknown, over 1000 chars>".to_string(),
            format!("refused:usage:workspace:{handle}"),
        ],
        "one line per set, none for the reads"
    );
    for l in lines {
        let keys: Vec<&str> = l.as_object().expect("an object").keys().map(String::as_str).collect();
        for k in ["ts", "event", "user", "outcome", "ingress", "ip", "client"] {
            assert!(keys.contains(&k), "{k} in {l}");
        }
        assert!(keys.iter().all(|k| ["ts", "event", "user", "outcome", "ingress", "ip", "client", "actor"].contains(k)), "{l}");
        assert_eq!((&l["event"], &l["ingress"], &l["ip"], &l["client"]), (&json!("pane-switch"), &json!("test"), &json!("-"), &json!("cli")), "{l}");
        let text = l.to_string();
        assert!(text.len() < 600, "bounded: {text}");
        assert!(!text.contains("secret plans") && !text.contains("x/x/") && !text.contains("password"), "{text}");
    }
    assert_eq!(lines[0]["user"], json!("owner"));
    assert!(lines[0]["actor"].is_string(), "the owner token names the owner: {}", lines[0]);
    assert_eq!(lines[1]["user"], json!(format!("login:{username}")));
    assert_eq!(lines[4]["user"], json!("agent:ws-a"));
}

/// One change event per set that changed something, none for a no-op or a
/// refusal: `sync:settings` for the provider, `sync:projects` for a workspace.
#[test]
fn a_change_tells_the_clients_and_a_no_op_tells_nobody() {
    let home = crate::test_support::TempHome::new();
    let (_, handle) = workspace(&home, "pe", "grok");
    let pane = Open::new(BUILT);
    let ws = handle.as_str();
    call_on(&pane, PROVIDER, true, &[("provider", "grok"), ("pane", "on")], &Caller::Owner);
    assert_eq!(pane.events(), ["sync:settings"]);
    call_on(&pane, PROVIDER, true, &[("provider", "grok"), ("pane", "on")], &Caller::Owner);
    assert_eq!(pane.events(), Vec::<&str>::new(), "already on");
    call_on(&pane, PROVIDER, true, &[("provider", "grok"), ("pane", "on")], &agent_of("w"));
    call_on(&pane, PROVIDER, true, &[("provider", "agy"), ("pane", "on")], &Caller::Owner);
    assert_eq!(pane.events(), Vec::<&str>::new(), "refusals");
    call_on(&pane, WORKSPACE, true, &[("workspace", ws), ("pane", "off")], &Caller::Owner);
    assert_eq!(pane.events(), ["sync:projects"]);
    call_on(&pane, WORKSPACE, true, &[("workspace", ws), ("pane", "off")], &Caller::Owner);
    call_on(&pane, WORKSPACE, false, &[("workspace", ws)], &Caller::Owner);
    assert_eq!(pane.events(), Vec::<&str>::new(), "a no-op and a read");
    call_on(&pane, WORKSPACE, true, &[("workspace", ws), ("pane", "inherit")], &Caller::Owner);
    assert_eq!(pane.events(), ["sync:projects"]);
}


/// An agent is known by its session, never by its CLI.
/// `caller_from_session` reads how K2 started the session
/// (`session_origin`), never the program: agy, a CLI nobody knows and a
/// plain shell, opened through the agent door, are agents there and here,
/// and each is refused on both switches. A tab a person's client opened
/// through the person's spawn door (no command: the login shell) is a
/// person's shell tab by both ([`classify`] keeps a live Shell one).
#[cfg(unix)]
#[test]
fn an_agent_on_an_unknown_cli_or_agy_is_an_agent_by_its_session() {
    use crate::spawn::{spawn_agent_session_v2_blocking, SpawnWorkspaceSessionRequest};
    let home = crate::test_support::TempHome::new();
    let (id, handle) = workspace(&home, "pc", "grok");
    let path = home.path().join(&handle).to_string_lossy().to_string();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio");
    let _enter = rt.enter();
    // Every program the agent door starts is a shim (under a temp HOME the
    // spawn guard resolves a bare name only in the shim dirs and never
    // starts a real agent CLI): what is read is the session's origin.
    let shim = k2_core::test_env::AgentShim::install();
    for program in ["agy", "mystery-cli", "sh"] {
        k2_core::test_env::write_executable(&shim.dir().join(program), "#!/bin/sh\nexec cat\n");
    }
    let mut seen = Vec::new();
    // (program, a person: opened through the person's spawn door with no command)
    for (program, person) in [("agy", false), ("mystery-cli", false), ("sh", false), ("login-shell", true)] {
        let key = format!("tab-{}-{}", program, uuid::Uuid::new_v4().simple());
        let sid = if person {
            let spawned =
                crate::v2_spawn::handle_v2_spawn_person(json!({ "agent_name": key, "cwd": path }).to_string().as_bytes(), true, true);
            assert_eq!(spawned.status, "200 OK", "{}", spawned.body);
            serde_json::from_str::<Value>(&spawned.body).expect("json")["sessionId"].as_str().expect("its session id").to_owned()
        } else {
            spawn_agent_session_v2_blocking(SpawnWorkspaceSessionRequest {
                agent_name: handle.clone(),
                project_id: Some(id.clone()),
                cwd: path.clone(),
                command: Some(program.into()),
                args: Some(Vec::new()),
                cols: 80,
                rows: 24,
                canonical_key: Some(key.clone()),
                ..Default::default()
            })
            .expect("an agent session")
            .session_id
            .to_string()
        };
        let session = crate::v2_session_map::lookup_by_agent_name(&key).expect("live under its key");
        assert_eq!(session.session_id.to_string(), sid, "{program}: the session under its key");
        let principal = crate::session_token::HookPrincipal { workspace_uuid: id.clone(), agent_address: program.into() };
        let old = crate::sidecar_routes::caller_from_session(&sid, &principal);
        let caller = classify(old.clone(), true);
        let (ps, pv) = call(PROVIDER, true, &[("provider", "grok"), ("pane", "off")], &caller, BUILT);
        let (ws, wv) = call(WORKSPACE, true, &[("workspace", &handle), ("pane", "off")], &caller, BUILT);
        crate::v2_session_map::unregister(&key);
        session.kill();
        seen.push((program, old, caller, ps, pv, ws, wv, person));
    }
    for (program, old, caller, ps, pv, ws, wv, person) in seen {
        if person {
            assert!(matches!(old, Caller::Shell { .. }), "{program}: a person's shell tab: {old:?}");
            assert!(matches!(caller, Caller::Shell { .. }), "{program}: a person on these routes: {caller:?}");
            assert_eq!((ps.as_str(), &pv["error"]["code"]), ("403 Forbidden", &json!(NEEDS_OWNER_OR_ADMIN)), "{pv}");
            assert_eq!(ws, "200 OK", "a person's shell tab sets a workspace: {wv}");
        } else {
            assert!(matches!(old, Caller::Agent(_)), "{program} through the agent door: an agent's: {old:?}");
            assert!(matches!(caller, Caller::Agent(_)), "{program}: {caller:?}");
            assert_eq!((ps.as_str(), &pv["error"]["code"]), ("403 Forbidden", &json!(NEEDS_PERSON)), "{program}: {pv}");
            assert_eq!((ws.as_str(), &wv["error"]["code"]), ("403 Forbidden", &json!(NEEDS_PERSON)), "{program}: {wv}");
        }
    }
    let gone = classify(Caller::Shell { project_id: id.clone() }, false);
    assert!(matches!(gone, Caller::Agent(_)), "no live session: fail closed");
    let owner = classify(Caller::Owner, false);
    assert_eq!(owner, Caller::Owner, "only a shell is looked at again");
}

/// The generic settings write refuses the key outright and names the route.
#[test]
fn the_generic_settings_write_refuses_the_toggle() {
    let _home = crate::test_support::TempHome::new();
    for body in [json!({ "useAgentPane": { "grok": true } }), json!({ "useAgentPane": { "grok": false } })] {
        let r = crate::settings_routes::handle_settings_update(body.to_string().as_bytes(), crate::settings_routes::SettingsActor::Owner);
        assert_eq!(r.status, "403 Forbidden", "{}", r.body);
        assert!(r.body.contains(PROVIDER), "{}", r.body);
    }
    assert!(!stored_on("grok"));
}

/// The generic workspace write refuses the column (it is never on the
/// allow-list), so the Member-floor `POST /cli/workspace/set` can't flip it.
#[test]
fn the_generic_workspace_write_refuses_the_override() {
    let home = crate::test_support::TempHome::new();
    let (id, handle) = workspace(&home, "py", "grok");
    let body = json!({ "project": handle, "fields": { "use_agent_pane": "on" } });
    let r = crate::workspace_routes::handle_workspace_set(body.to_string().as_bytes());
    assert_eq!(r.status, "400 Bad Request", "{}", r.body);
    assert!(r.body.contains("unknown setting field 'use_agent_pane'"), "{}", r.body);
    assert_eq!(k2_core::pane::toggle::workspace_override(&id), Ok(None));
}

/// The cell socket's reads take the caller from the session's passport: a
/// session that isn't live fails closed, as an agent.
#[cfg(unix)]
#[test]
fn a_cell_read_without_a_live_session_is_an_agent() {
    let principal = crate::session_token::HookPrincipal { workspace_uuid: "ws-cell".into(), agent_address: "a".into() };
    assert!(matches!(cell_caller("no-such-session", &principal), Caller::Agent(_)));
}

//! Retire / unretire (prd-retire-agent-v1 S1). Each test names its bite:
//! the guard whose removal turns it red. Never the real home, keychain or
//! daemon (a temp HOME, a per-test database).

use serde_json::{json, Value};

use super::*;
use crate::sidecar_routes::AgentCaller;
use k2_core::connect_users::Role;

struct Env {
    _home: crate::test_support::TempHome,
    _db: k2_core::db::TestDbGuard,
}

fn env() -> Env {
    let home = crate::test_support::TempHome::new();
    let db = k2_core::db::scoped_for_test();
    Env { _home: home, _db: db }
}

/// A workspace with a real folder: `(id, path)`.
fn workspace(handle: &str, name: &str) -> (String, String) {
    let dir = std::env::temp_dir().join(format!("k2-retire-{handle}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).expect("folder");
    let path = dir.to_string_lossy().into_owned();
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle, agents_can_create_connections) VALUES (?1, ?2, ?3, ?4, 1)",
        rusqlite::params![id, name, path, handle],
    )
    .expect("a workspace");
    (id, path)
}

fn login(name: &str, role: Role) -> Caller {
    k2_core::connect_users::add_user(name, "a password 12345").expect("add the login");
    k2_core::connect_users::set_role(name, role).expect("its role");
    Caller::Login { username: name.to_string() }
}

fn parse(r: &CliResponse) -> (u16, Value) {
    let code: u16 = r.status.split(' ').next().and_then(|c| c.parse().ok()).unwrap_or_else(|| panic!("status line {}", r.status));
    let v: Value = serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body));
    (code, v)
}

fn set(caller: Caller, body: Value) -> (u16, Value) {
    parse(&handle_set(caller, true, body.to_string().as_bytes(), "test"))
}

fn clear(caller: Caller, q: &str) -> (u16, Value) {
    parse(&handle_clear(caller, true, json!({ "q": q }).to_string().as_bytes(), "test"))
}

fn code_of(v: &Value) -> String {
    v.pointer("/error/code").and_then(Value::as_str).unwrap_or_else(|| panic!("no error code: {v}")).to_string()
}

fn retired(id: &str) -> bool {
    let db = k2_core::db::shared();
    let conn = db.lock();
    ar::get(&conn, id).is_some()
}

fn retire_as_owner(q: &str, note: &str, successor: &str) -> Value {
    let (s, v) = set(Caller::Owner, json!({ "q": q, "note": note, "successor": successor }));
    assert_eq!(s, 200, "{v}");
    v
}

/// `(user, outcome)` of every line of `event`.
fn audit_lines(event: &str) -> Vec<(String, String)> {
    k2_core::auth_audit::read_all()
        .expect("the audit log")
        .into_iter()
        .filter(|l| l["event"] == event)
        .map(|l| (l["user"].as_str().expect("user").to_string(), l["outcome"].as_str().expect("outcome").to_string()))
        .collect()
}

fn refusal_rows(id: &str) -> Vec<ar::Refusal> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    ar::refusals(&conn, id)
}

/// T1: an agent passport, a shell-tab passport (the coordinator's too) and
/// an App pass or API key are each refused on set and clear, and nothing is
/// retired. A Member can't retire or bring one back; an Admin login and the
/// owner do both, with no further question. Bite: drop the person gate
/// (`person_of`).
#[test]
fn t1_only_a_person_retires_and_whoever_may_retire_brings_back() {
    let _e = env();
    let (id, _) = workspace("ops", "Ops");
    let agent = Caller::Agent(AgentCaller { project_id: id.clone(), map_key: Some("tab-1".into()), args: Vec::new(), sandboxed: false });
    for (what, caller) in [
        ("an agent's passport", agent),
        ("a shell tab (or an agent started in it)", Caller::Shell { project_id: id.clone() }),
        ("an App pass or API key", Caller::WrongCredential),
    ] {
        let (s, v) = set(caller.clone(), json!({ "q": "ops" }));
        assert_eq!((s, code_of(&v).as_str()), (403, "person_only"), "{what} set: {v}");
        let (s, v) = clear(caller, "ops");
        assert_eq!((s, code_of(&v).as_str()), (403, "person_only"), "{what} clear: {v}");
        assert!(!retired(&id), "{what}: nothing retired");
    }
    let member = login("mo", Role::Member);
    let (s, v) = set(member, json!({ "q": "ops" }));
    assert_eq!((s, code_of(&v).as_str()), (403, "forbidden"), "{v}");

    let admin = login("ada", Role::Admin);
    let (s, v) = set(admin.clone(), json!({ "q": "ops", "note": "moved on" }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["door"], "login");
    assert!(retired(&id));
    let (s, v) = clear(login("mia", Role::Member), "ops");
    assert_eq!((s, code_of(&v).as_str()), (403, "forbidden"), "{v}");
    assert!(retired(&id), "a Member can't bring it back");

    let (s, v) = clear(admin, "ops");
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["unretired"], true);
    assert!(!retired(&id));

    let (s, v) = set(Caller::Owner, json!({ "q": "ops" }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["door"], DOOR_OWNER);
    // An Owner login unretires too.
    let owner = login("olive", Role::Owner);
    let (s, v) = clear(owner, "ops");
    assert_eq!(s, 200, "{v}");

    // Each refusal with a credential and each change is on the audit log,
    // with the door.
    let lines = audit_lines(AUDIT_RETIRE);
    assert!(lines.iter().any(|(u, o)| u.starts_with("login:") && o.contains("\"door\":\"login\"")), "{lines:?}");
    assert!(lines.iter().any(|(_, o)| o.contains("\"door\":\"owner-token\"")), "{lines:?}");
    assert!(lines.iter().filter(|(_, o)| o.starts_with("refused: person_only")).count() >= 3, "{lines:?}");
    let un = audit_lines(AUDIT_UNRETIRE);
    assert_eq!(un.iter().filter(|(_, o)| o.starts_with("ok ")).count(), 2, "{un:?}");
}

/// T16: `--dry-run` changes nothing (no row, the
/// schedules on) and prints the credential checklist and the PoC warning.
/// Bite: perform the run on a dry run.
#[test]
fn t16_a_dry_run_changes_nothing_and_shows_the_checklist() {
    let _e = env();
    let (id, path) = workspace("poc-agent", "PoC Agent");
    std::fs::write(std::path::Path::new(&path).join(".env"), "X=1").expect("a secret-looking file");
    let group = k2_core::project_groups::create_group("Launch").expect("group");
    k2_core::project_groups::add_member(&group.id, &id).expect("member");
    k2_core::project_groups::set_poc(&group.id, &id).expect("poc");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO workspace_heartbeats (id, project_id, name, frequency, spec_json, wakeup_path, enabled) VALUES ('hb-1', ?1, 'triage', 'daily', '{}', 'WAKEUP.md', 1)",
            [&id],
        )
        .expect("a heartbeat");
    }
    let admin = login("ada", Role::Admin);
    let (s, v) = set(admin, json!({ "q": "poc-agent", "note": "bye", "dryRun": true }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["dryRun"], true);
    assert!(!retired(&id), "a dry run retires nothing");
    let c = &v["credentials"];
    assert_eq!(c["heading"], CHECKLIST_HEAD);
    assert_eq!(c["folderSecrets"], json!([".env"]), "{c}");
    let warnings = v["warnings"].as_array().expect("warnings");
    assert!(warnings.iter().any(|w| w.as_str().is_some_and(|w| w.contains("Point of Contact for: Launch"))), "{warnings:?}");
    assert_eq!(v["shownToAnyone"], SHOWN_TO_ANYONE);
    let db = k2_core::db::shared();
    let conn = db.lock();
    let on: i64 = conn.query_row("SELECT enabled FROM workspace_heartbeats WHERE id = 'hb-1'", [], |r| r.get(0)).expect("row");
    assert_eq!(on, 1, "the heartbeat is still on");
    assert!(audit_lines(AUDIT_RETIRE).iter().all(|(_, o)| !o.starts_with("ok ")), "a dry run writes no audit row of a change");
}

/// T6 : heartbeats, reminders and jobs are disabled in the
/// DATABASE, and stay off after unretire. Bites: skip step 4; or restore
/// on unretire.
#[test]
fn t6_schedules_are_off_in_the_database_and_stay_off() {
    let _e = env();
    let (id, _) = workspace("sched", "Sched");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        for (hid, name, kind) in [("hb-a", "triage", "heartbeat"), ("hb-b", "call-back", "reminder")] {
            conn.execute(
                "INSERT INTO workspace_heartbeats (id, project_id, name, frequency, spec_json, wakeup_path, enabled, kind) VALUES (?1, ?2, ?3, 'daily', '{}', 'WAKEUP.md', 1, ?4)",
                rusqlite::params![hid, id, name, kind],
            )
            .expect("a schedule");
        }
        k2_core::jobs::insert(
            &conn,
            k2_core::jobs::NewJob {
                workspace_id: id.clone(),
                name: "collect".into(),
                schedule: k2_core::jobs::Schedule::Every(900),
                argv: vec!["true".into()],
                cwd: String::new(),
                timeout_secs: 60,
                created_by: "owner".into(),
            },
            chrono::Utc::now(),
        )
        .expect("a job");
    }
    let v = retire_as_owner("sched", "", "");
    let step = v["steps"].as_array().expect("steps").iter().find(|s| s["step"] == "disable-schedules").cloned().expect("the step");
    assert_eq!((step["heartbeats"].as_u64(), step["jobs"].as_u64()), (Some(2), Some(1)), "{step}");
    let enabled = || {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let hb: i64 = conn.query_row("SELECT COUNT(*) FROM workspace_heartbeats WHERE project_id = ?1 AND enabled != 0", [&id], |r| r.get(0)).expect("hb");
        let jobs = k2_core::jobs::list(&conn, Some(&id)).expect("jobs").into_iter().filter(|j| j.enabled).count();
        (hb, jobs)
    };
    assert_eq!(enabled(), (0, 0), "every schedule is off in the database");
    let (s, v) = clear(Caller::Owner, "sched");
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["nothingRestored"], NOTHING_RESTORED);
    assert_eq!(enabled(), (0, 0), "unretire restores nothing");
}

/// T13 : one `agent-retire` audit row with who, the door, the
/// note, the successor and the counts, never a message's text; the status
/// shows refusal counts (sender addresses) only to people at Admin and up.
/// Bite: drop the audit row, or show counts to everyone.
#[test]
fn t13_one_audit_row_and_counts_only_for_admins() {
    let _e = env();
    let (id, _) = workspace("aud", "Aud");
    let (succ, _) = workspace("aud-next", "Aud Next");
    let _ = succ;
    retire_as_owner("aud", "ask aud-next", "aud-next");
    let ok: Vec<(String, String)> = audit_lines(AUDIT_RETIRE).into_iter().filter(|(_, o)| o.starts_with("ok ")).collect();
    assert_eq!(ok.len(), 1, "{ok:?}");
    let row: Value = serde_json::from_str(ok[0].1.trim_start_matches("ok ")).expect("the row is JSON");
    assert_eq!(row["note"], "ask aud-next");
    assert_eq!(row["successor"], "aud-next");
    assert_eq!(row["door"], "owner-token");
    assert!(row["passports"].is_number() && row["heartbeatsOff"].is_number(), "{row}");
    // A message to it: refused and counted, its text never stored.
    let mut p = std::collections::HashMap::new();
    p.insert("workspace".to_string(), "aud".to_string());
    p.insert("text".to_string(), "the secret plan".to_string());
    p.insert("from".to_string(), "tester".to_string());
    let _ = crate::workspace_routes::dispatch("/cli/workspace/msg", &p).expect("the msg route");
    let rows = refusal_rows(&id);
    assert_eq!(rows.len(), 1, "{rows:?}");
    let all = serde_json::to_string(&rows).expect("json") + &serde_json::to_string(&audit_lines(AUDIT_RETIRE)).expect("json");
    assert!(!all.contains("the secret plan"), "content is never recorded");
    let status = |caller: Caller| {
        let mut q = std::collections::HashMap::new();
        q.insert("q".to_string(), "aud".to_string());
        parse(&handle_status(caller, &q)).1
    };
    let admin = status(login("ada", Role::Admin));
    assert_eq!(admin["refusals"][0]["sender"], "owner", "{admin}");
    let agent = status(Caller::Agent(AgentCaller { project_id: id.clone(), map_key: None, args: Vec::new(), sandboxed: false }));
    assert_eq!(agent["retired"], true);
    assert_eq!(agent["note"], "ask aud-next");
    assert!(agent.get("refusals").is_none() && agent.get("retiredBy").is_none(), "an agent sees no sender addresses: {agent}");
    let member = status(login("mo", Role::Member));
    assert!(member.get("refusals").is_none(), "{member}");
}

/// T5, `k2 msg` (live): `agent_retired` with `retired{}` and one counted
/// row (sender `owner`, path `msg`, from the route's own check). Bite:
/// remove the route's retired check (the deliver funnel's count names the
/// free-text `from`, not `owner`).
#[test]
fn t5_msg_live_is_refused_with_the_answer() {
    let _e = env();
    let (id, _) = workspace("pb", "Support Desk");
    retire_as_owner("pb", "ask support-desk::office.k2.dev", "support-desk::office.k2.dev");
    let mut p = std::collections::HashMap::new();
    p.insert("workspace".to_string(), "pb".to_string());
    p.insert("text".to_string(), "hello".to_string());
    p.insert("from".to_string(), "tester".to_string());
    let r = crate::workspace_routes::dispatch("/cli/workspace/msg", &p).expect("the msg route");
    let (_, v) = parse(&r);
    assert_eq!(v["success"], false, "{v}");
    assert_eq!(v["reason"], "agent_retired", "{v}");
    assert_eq!(v["retired"]["agent"], "pb");
    assert_eq!(v["retired"]["note"], "ask support-desk::office.k2.dev");
    assert_eq!(v["retired"]["successor"], "support-desk::office.k2.dev");
    assert_eq!(v["retired"]["successorConnected"], false, "the owner has no connection to it");
    assert!(v["hint"].as_str().is_some_and(|h| h.contains("no longer works here")), "{v}");
    let rows = refusal_rows(&id);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!((rows[0].sender.as_str(), rows[0].path.as_str(), rows[0].count), ("owner", "msg", 1));
}

/// T5, the deliver funnel (a compute notice; every `deliver_live*`
/// caller): refused and counted on the job path as `compute`. Bite:
/// remove the funnel's check in `deliver_live_inner`.
#[test]
fn t5_the_deliver_funnel_refuses_a_compute_notice() {
    let _e = env();
    let (id, _) = workspace("cn", "Compute Notice");
    retire_as_owner("cn", "", "");
    let r = crate::workspace_msg::deliver_live_tagged(
        "cn",
        "[compute] job done",
        crate::workspace_msg::Sender::Named("compute"),
        "",
        true,
        std::time::Duration::from_secs(2),
        "compute",
        crate::pane_deliveries::Tag::new(k2_core::pane::origin::Origin::Compute, k5_agent_link::DeliverySource::Msg),
    );
    assert!(!r.success);
    assert_eq!(r.reason.as_deref(), Some("agent_retired"));
    assert!(r.retired.is_some());
    let rows = refusal_rows(&id);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!((rows[0].sender.as_str(), rows[0].path.as_str()), ("compute", "job"));
}

/// T5, the tray (`--inbox-wake` / `--inbox-silent`): 409 `agent_retired`,
/// nothing lands in its inbox, counted on `tray`. Bite: remove
/// `tray_refusal`.
#[test]
fn t5_a_tray_package_is_refused() {
    let _e = env();
    let (id, path) = workspace("tray", "Tray");
    retire_as_owner("tray", "", "");
    let mut p = std::collections::HashMap::new();
    p.insert("workspace".to_string(), "tray".to_string());
    p.insert("title".to_string(), "a package".to_string());
    p.insert("body".to_string(), "for you".to_string());
    let (s, v) = parse(&crate::inbox_routes::handle_compose_post(&p));
    assert_eq!(s, 409, "{v}");
    assert_eq!(v["reason"], "agent_retired");
    assert_eq!(v["retired"]["agent"], "tray");
    assert!(
        !k2_core::inbox::list_root(std::path::Path::new(&path)).iter().any(|i| i.title == "a package"),
        "nothing was delivered"
    );
    let rows = refusal_rows(&id);
    assert_eq!((rows.len(), rows[0].path.as_str()), (1, "tray"), "{rows:?}");
}

/// T5, a Thread post: 409 at post time (nothing stored or queued),
/// counted on `thread`. Bite: remove the post-time check in `handle_post`.
#[test]
fn t5_a_thread_post_is_refused_at_post_time() {
    let _e = env();
    let (id, _) = workspace("thr", "Thr");
    retire_as_owner("thr", "", "");
    let mut p = std::collections::HashMap::new();
    p.insert("addr".to_string(), "thr".to_string());
    p.insert("text".to_string(), "are you there?".to_string());
    let (s, v) = parse(&crate::overlay_routes::dispatch_post("/cli/thread/post", &p, b""));
    assert_eq!(s, 409, "{v}");
    assert_eq!(v["reason"], "agent_retired");
    assert_eq!(v["retired"]["agent"], "thr");
    let rows = refusal_rows(&id);
    assert_eq!((rows.len(), rows[0].path.as_str()), (1, "thread"), "{rows:?}");
    let db = k2_core::db::shared();
    let conn = db.lock();
    assert!(k2_core::delivery_journal::pending(&conn).expect("journal").is_empty(), "nothing queued");
}

/// T5, project chat: the post lands in the group, its retired point of
/// contact is not woken, and the poster gets the `agent_retired` line.
/// Bite: remove the retired-PoC arm.
#[test]
fn t5_a_project_line_to_a_retired_poc_is_posted_not_delivered() {
    let _e = env();
    let (id, _) = workspace("poc", "PoC");
    let group = k2_core::project_groups::create_group("Launch").expect("group");
    k2_core::project_groups::add_member(&group.id, &id).expect("member");
    k2_core::project_groups::set_poc(&group.id, &id).expect("poc");
    retire_as_owner("poc", "", "");
    let r = crate::project_group_routes::handle_msg_as(json!({ "group": "Launch", "body": "status?" }).to_string().as_bytes(), "owner", None);
    let (s, v) = parse(&r);
    assert_eq!(s, 200, "posted: {v}");
    assert_eq!(v["delivered"], false);
    assert_eq!(v["deliveryReason"], "agent_retired");
    assert_eq!(v["retired"]["agent"], "poc", "{v}");
    let rows = refusal_rows(&id);
    assert_eq!((rows.len(), rows[0].path.as_str()), (1, "project"), "{rows:?}");
}

/// T5, heartbeat and reminder fires (and every spawn route A caller):
/// refused at the spawn chokepoint before any process starts, counted as
/// `heartbeat:<name>` / `reminder:<name>`. Bite: remove the route-A check.
#[test]
fn t5_heartbeat_and_reminder_fires_are_refused_at_spawn() {
    let _e = env();
    let (id, path) = workspace("hb", "Hb");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO workspace_heartbeats (id, project_id, name, frequency, spec_json, wakeup_path, enabled, kind) VALUES ('r-1', ?1, 'call-back', 'daily', '{}', 'WAKEUP.md', 1, 'reminder')",
            [&id],
        )
        .expect("a reminder");
    }
    retire_as_owner("hb", "", "");
    for (name, sender, p) in [("triage", "heartbeat:triage", "heartbeat"), ("call-back", "reminder:call-back", "reminder")] {
        let req = crate::spawn::SpawnWorkspaceSessionRequest {
            agent_name: "hb".into(),
            project_id: Some(id.clone()),
            cwd: path.clone(),
            command: Some("sh".into()),
            args: Some(vec!["-c".into(), "exit 0".into()]),
            canonical_key: Some(format!("{id}:hb:{name}")),
            cols: 80,
            rows: 24,
            ..Default::default()
        };
        let e = crate::spawn::spawn_agent_session_v2_blocking(req).expect_err("refused");
        assert!(e.starts_with("agent_retired"), "{e}");
        let rows = refusal_rows(&id);
        let row = rows.iter().find(|r| r.sender == sender).unwrap_or_else(|| panic!("{sender}: {rows:?}"));
        assert_eq!((row.path.as_str(), row.count), (p, 1));
    }
    // A sidecar spawn (route B, the pane open) is refused too: 409.
    let r = crate::retire_guard::spawn_refusal(None, &path, "tab-x").expect("refused");
    assert!(r.starts_with("agent_retired"), "{r}");
}

/// T5, `k2 connections add` to a retired agent: 409 (no new connection).
/// Bite: remove the connections-add check.
#[test]
fn t5_no_new_connection_to_a_retired_agent() {
    let _e = env();
    let (id, _) = workspace("old", "Old");
    let (_me, me_path) = workspace("me", "Me");
    retire_as_owner("old", "", "");
    let mut p = std::collections::HashMap::new();
    p.insert("project".to_string(), me_path);
    p.insert("action".to_string(), "add".to_string());
    p.insert("target".to_string(), "old".to_string());
    p.insert("actor_privileged".to_string(), "1".to_string());
    let (s, v) = parse(&crate::misc_routes::dispatch("/cli/connections", &p).expect("the route"));
    assert_eq!(s, 409, "{v}");
    assert_eq!(v["reason"], "agent_retired");
    let rows = refusal_rows(&id);
    assert_eq!((rows.len(), rows[0].path.as_str()), (1, "connect"), "{rows:?}");
}

/// T7: a passport of a retired workspace is dead even when the retire's
/// revoke missed it (the `validate_hook` belt). Bite: remove the belt.
#[test]
fn t7_an_old_passport_is_dead_after_retire() {
    let _e = env();
    let (id, _) = workspace("pp", "Pp");
    let sid = k2_core::session::SessionId::new();
    let token = crate::session_token::mint_session_token(
        &sid,
        &sid.to_string(),
        crate::session_token::HookPrincipal { workspace_uuid: id.clone(), agent_address: "pp".into() },
        crate::session_token::CredMode::ApiKey,
        crate::session_token::Provider::Anthropic,
    );
    assert!(crate::session_token::validate_hook(&token).is_some(), "live before");
    // The row only (no revoke): the belt alone must refuse it.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        ar::set(
            &conn,
            &ar::Retirement { project_id: id.clone(), retired_at: 1, retired_by: "t".into(), door: "login".into(), note: String::new(), successor: String::new() },
            &[],
        )
        .expect("row");
    }
    assert!(crate::session_token::validate_hook(&token).is_none(), "the belt refuses it");
    assert!(crate::session_token::require_hook(&token, "/cli/workspace/msg").is_none());
}

/// T8 : queued items are answered, never delivered: two
/// pending wake signals from two local senders and one unread tray
/// package each get exactly one notice in the sender's inbox; the queue is
/// drained; the retired agent's own queued outgoing federation item is
/// dead-lettered `sender_retired`. Bite: drop the notices.
#[test]
fn t8_queued_items_are_answered_not_delivered() {
    let _e = env();
    let (id, path) = workspace("q", "Queue");
    let (a_id, a_path) = workspace("sender-a", "Sender A");
    let (b_id, b_path) = workspace("sender-b", "Sender B");
    use k2_core::awareness::{AgentAddress, AgentSignal, SignalKind, WorkspaceId};
    let key = crate::canonical_session::canonical_key_for(&id);
    for (from_id, from_name) in [(&a_id, "sender-a"), (&b_id, "sender-b")] {
        let sig = AgentSignal::new(
            AgentAddress::Agent { workspace: WorkspaceId(from_id.clone()), name: from_name.into() },
            AgentAddress::Agent { workspace: WorkspaceId(id.clone()), name: "q".into() },
            SignalKind::Msg { text: "wake up".into() },
        );
        crate::pending_live::enqueue(&sig, &key).expect("queued");
    }
    k2_core::inbox::compose(std::path::Path::new(&path), "A package", "for q", None, Some("msg-inbox"), Some("sender-a")).expect("tray");
    // A message held for a prompt, whose session is gone meanwhile.
    let held = crate::held_messages::hold(crate::held_messages::Hold {
        session: &uuid::Uuid::new_v4().to_string(),
        payload: "held words",
        untrusted: false,
        typed: false,
        submit_only: false,
        submit_from: 0,
        address: Some("q"),
        wake: false,
        from: "owner",
        via: "msg",
        delivery_id: None,
        attempts: None,
        asks: false,
        why: None,
        known: false,
    });
    assert!(held.is_some(), "held");
    // Its own queued outgoing federation item.
    let own = AgentSignal::new(
        AgentAddress::Agent { workspace: WorkspaceId(id.clone()), name: "q".into() },
        AgentAddress::Agent { workspace: WorkspaceId("far".into()), name: "far".into() },
        SignalKind::Msg { text: "late".into() },
    );
    let fed_key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("key");
    let sealed = k2_core::federation::seal(&own, &fed_key, "peer", 8).expect("seal");
    k2_core::federation::outbox::enqueue("peer-fp", &sealed).expect("queued out");

    let v = retire_as_owner("q", "", "");
    let step = v["steps"].as_array().expect("steps").iter().find(|s| s["step"] == "answer-queued").cloned().expect("step");
    let kinds: Vec<&str> = step["items"].as_array().expect("items").iter().map(|i| i["kind"].as_str().expect("kind")).collect();
    assert_eq!(kinds, ["signal", "signal", "tray", "held"], "{step}");
    assert_eq!(step["outboxDeadLettered"].as_array().map(Vec::len), Some(1), "{step}");
    let notices = |p: &str| {
        k2_core::inbox::list_root(std::path::Path::new(p)).into_iter().filter(|i| i.source == "agent-retired").count()
    };
    assert_eq!(notices(&a_path), 2, "sender A: one for its signal, one for its package");
    assert_eq!(notices(&b_path), 1, "sender B: one for its signal");
    assert!(crate::pending_live::drain_for_agent(&key).is_empty(), "the queue is drained, not delivered");
    assert!(k2_core::federation::outbox::list_all().is_empty(), "its own outgoing item is not sent");
    let dead = k2_core::federation::outbox::list_dead_for_peer("peer-fp");
    assert_eq!(dead.len(), 1);
    assert!(dead[0].reason.contains("sender_retired"), "{:?}", dead[0]);
    // The package stays in the archive (its inbox).
    assert!(k2_core::inbox::list_root(std::path::Path::new(&path)).iter().any(|i| i.title == "A package"));
}

/// T4: a ptyd-held session of a retired workspace is not adopted (B1 ends
/// it instead), by the workspace its spawn recorded or its key. Bite:
/// remove the B1 check (`retired_workspace_of`).
#[test]
fn t4_b1_never_adopts_a_retired_workspaces_session() {
    let _e = env();
    let (id, _) = workspace("adopt", "Adopt");
    assert_eq!(crate::ptyd_adopt::retired_workspace_of(&json!({ "workspace_uuid": id }), "tab-1"), None, "live: adopted");
    retire_as_owner("adopt", "", "");
    assert_eq!(crate::ptyd_adopt::retired_workspace_of(&json!({ "workspace_uuid": id }), "tab-1").as_deref(), Some(id.as_str()));
    assert_eq!(crate::ptyd_adopt::retired_workspace_of(&json!({}), &format!("{id}:hb:triage")).as_deref(), Some(id.as_str()));
    assert_eq!(crate::ptyd_adopt::retired_workspace_of(&json!({}), "tab-1"), None);
}

/// T2: once the row is in, no key's spawn starts anything: the canonical
/// key, a heartbeat key and a sidecar key are all refused (the
/// check-after-register catches one that passed the first check before
/// the row; it is the same call). Bite: move the row insert after the
/// session stop.
#[test]
fn t2_after_the_row_no_key_spawns() {
    let _e = env();
    let (id, path) = workspace("race", "Race");
    retire_as_owner("race", "", "");
    for key in [id.clone(), format!("{id}:hb:triage"), "tab-sidecar-1".to_string()] {
        assert!(
            crate::retire_guard::spawn_refusal(Some(&id), &path, &key).is_some_and(|e| e.starts_with("agent_retired")),
            "{key}"
        );
        assert!(crate::retire_guard::spawn_refusal(None, &format!("{path}/sub"), &key).is_some(), "{key} by folder");
    }
}

/// The note is capped at set time (T12, the route's half).
#[test]
fn t12_a_long_note_is_refused_by_the_route() {
    let _e = env();
    let (id, _) = workspace("long", "Long");
    let (s, v) = set(Caller::Owner, json!({ "q": "long", "note": "x".repeat(201) }));
    assert_eq!((s, code_of(&v).as_str()), (400, "note_too_long"), "{v}");
    assert!(!retired(&id));
    let (s, v) = set(Caller::Owner, json!({ "q": "long", "successor": "/etc/passwd" }));
    assert_eq!((s, code_of(&v).as_str()), (400, "bad_successor"), "{v}");
    let (s, v) = set(Caller::Owner, json!({ "q": "long", "successor": "long" }));
    assert_eq!((s, code_of(&v).as_str()), (400, "bad_successor"), "its own successor: {v}");
}

// ── Every tie to a workspace, the removal doors, the races ───────────

/// The retirement row only (no stop): what a retire that
/// lands in the middle of something looks like.
fn row(id: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    ar::set(
        &conn,
        &ar::Retirement { project_id: id.into(), retired_at: 1, retired_by: "t".into(), door: "login".into(), note: String::new(), successor: String::new() },
        &[],
    )
    .expect("row");
}

/// A login's session token.
fn login_token(name: &str, role: Role) -> String {
    k2_core::connect_users::add_user(name, "a password 12345").expect("add the login");
    k2_core::connect_users::set_role(name, role).expect("its role");
    k2_core::connect_users::create_session(name)
}

/// A runtime for the tests that register a session (its activity
/// observer is a task).
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio")
}

/// The session a spawn hook saw start.
type Started = std::sync::Arc<std::sync::Mutex<Option<std::sync::Arc<k2_core::terminal::DaemonPtySession>>>>;

/// Wait until `session`'s child is gone (the kill is asynchronous).
fn wait_dead(session: &k2_core::terminal::DaemonPtySession) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while session.is_child_alive() {
        assert!(std::time::Instant::now() < deadline, "the child is still running");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// S1: every tie is checked, not the first one found: a
/// `project_id` naming a live workspace doesn't hide a retired folder, a
/// key naming the retired id refuses from any folder, and any spelling of
/// the folder (`/./`, `..`, a link) is the folder. Bite: return early on
/// `project_id` in `retired_of` (the old `workspace_of`), or drop the key.
#[test]
fn s1_every_tie_to_a_retired_workspace_is_checked() {
    let _e = env();
    let (gone, gone_path) = workspace("tie-gone", "Tie Gone");
    let (live, live_path) = workspace("tie-live", "Tie Live");
    row(&gone);
    let elsewhere = std::env::temp_dir().join(format!("k2-retire-elsewhere-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&elsewhere).expect("a folder no workspace owns");
    let elsewhere = elsewhere.to_string_lossy().into_owned();
    std::fs::create_dir_all(format!("{gone_path}/sub")).expect("a subfolder");

    let refused = |pid: Option<&str>, cwd: &str, key: &str| crate::retire_guard::spawn_refused(pid, cwd, key).and_then(crate::retire_guard::Blocked::retired);
    assert_eq!(refused(Some(live.as_str()), &gone_path, "tab-1").as_deref(), Some(gone.as_str()), "a live id doesn't hide a retired folder");
    assert_eq!(refused(None, &elsewhere, &gone).as_deref(), Some(gone.as_str()), "the key is the retired id");
    assert_eq!(refused(Some(live.as_str()), &elsewhere, &format!("{gone}:hb:triage")).as_deref(), Some(gone.as_str()), "the key's id prefix");
    for spelling in [format!("{gone_path}/./sub"), format!("{gone_path}/sub/.."), format!("{gone_path}//sub/")] {
        assert_eq!(refused(None, &spelling, "tab-2").as_deref(), Some(gone.as_str()), "{spelling}");
    }
    #[cfg(unix)]
    {
        let link = format!("{elsewhere}/link");
        std::os::unix::fs::symlink(&gone_path, &link).expect("a link");
        assert_eq!(refused(None, &format!("{link}/sub"), "tab-3").as_deref(), Some(gone.as_str()), "through a link");
    }
    // The passport's workspace.
    let sid = k2_core::session::SessionId::new();
    let _token = crate::session_token::mint_session_token(
        &sid,
        &sid.to_string(),
        crate::session_token::HookPrincipal { workspace_uuid: gone.clone(), agent_address: "tie-gone".into() },
        crate::session_token::CredMode::ApiKey,
        crate::session_token::Provider::Anthropic,
    );
    let by_passport = crate::retire_guard::retired_of(crate::retire_guard::Subject { session_id: Some(sid.to_string().as_str()), cwd: Some(elsewhere.as_str()), ..Default::default() });
    assert_eq!(by_passport.as_deref(), Some(gone.as_str()), "the passport's workspace");
    // A live workspace, in its own folder, under a tab key: goes ahead.
    assert_eq!(refused(Some(live.as_str()), &live_path, "tab-4"), None);
    assert_eq!(refused(None, &elsewhere, "tab-5"), None);
}

/// S1: route B with the retired id as `agent_name` and a folder
/// no workspace owns is refused (409), and nothing is registered. Bite:
/// drop the key from `retired_of`.
#[test]
fn s1_route_b_refuses_a_retired_id_from_any_folder() {
    let _e = env();
    let (id, _) = workspace("rb", "Rb");
    row(&id);
    let elsewhere = std::env::temp_dir().join(format!("k2-retire-rb-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&elsewhere).expect("folder");
    for key in [id.clone(), format!("{id}:side")] {
        let r = crate::v2_spawn::handle_v2_spawn(
            json!({ "agent_name": key, "cwd": elsewhere.to_string_lossy(), "command": "sh", "args": ["-c", "sleep 30"] }).to_string().as_bytes(),
        );
        assert!(r.status.starts_with("409"), "{key}: {} {}", r.status, r.body);
        assert!(r.body.contains("agent_retired"), "{}", r.body);
        assert!(crate::v2_session_map::lookup_by_agent_name(&key).is_none(), "{key}: nothing registered");
    }
}

/// S5, route A: the workspace is retired after the
/// process started and before it registered (a heartbeat key: retire
/// holds only the canonical key's lock). The spawn returns
/// `agent_retired`, the key isn't in the map, the child is dead and the
/// refusal is counted. Bite: remove the check after register in `spawn.rs`.
#[test]
fn s5_a_spawn_retired_before_it_registers_is_stopped_route_a() {
    let _e = env();
    let rt = runtime();
    let _in = rt.enter();
    let (id, path) = workspace("race-a", "Race A");
    let key = format!("{id}:hb:race");
    let started: Started = Default::default();
    {
        let started = started.clone();
        let id = id.clone();
        crate::retire_guard::test_hook::on(&key, move |s| {
            *started.lock().unwrap() = Some(s.clone());
            row(&id);
        });
    }
    let req = crate::spawn::SpawnWorkspaceSessionRequest {
        agent_name: "race-a".into(),
        project_id: Some(id.clone()),
        cwd: path.clone(),
        command: Some("sh".into()),
        args: Some(vec!["-c".into(), "sleep 30".into()]),
        canonical_key: Some(key.clone()),
        cols: 80,
        rows: 24,
        ..Default::default()
    };
    let e = crate::spawn::spawn_agent_session_v2_blocking(req).expect_err("refused after register");
    assert!(e.starts_with("agent_retired"), "{e}");
    assert!(crate::v2_session_map::lookup_by_agent_name(&key).is_none(), "the key is gone");
    let s = started.lock().unwrap().clone().expect("the hook ran: the process had started");
    wait_dead(&s);
    let rows = refusal_rows(&id);
    assert!(rows.iter().any(|r| r.sender == "heartbeat:race" && r.path == "heartbeat" && r.count == 1), "{rows:?}");
}

/// S5, route B (a tab key): the same. Bite: remove the check after
/// register in `v2_spawn.rs`.
#[test]
fn s5_a_spawn_retired_before_it_registers_is_stopped_route_b() {
    let _e = env();
    let rt = runtime();
    let _in = rt.enter();
    let (id, path) = workspace("race-b", "Race B");
    let key = format!("tab-race-{}", uuid::Uuid::new_v4().simple());
    let started: Started = Default::default();
    {
        let started = started.clone();
        let id = id.clone();
        crate::retire_guard::test_hook::on(&key, move |s| {
            *started.lock().unwrap() = Some(s.clone());
            row(&id);
        });
    }
    let r = crate::v2_spawn::handle_v2_spawn(
        json!({ "agent_name": key, "cwd": path, "command": "sh", "args": ["-c", "sleep 30"] }).to_string().as_bytes(),
    );
    assert!(r.status.starts_with("409"), "{} {}", r.status, r.body);
    assert!(r.body.contains("agent_retired"), "{}", r.body);
    assert!(crate::v2_session_map::lookup_by_agent_name(&key).is_none(), "the key is gone");
    let s = started.lock().unwrap().clone().expect("the hook ran: the process had started");
    wait_dead(&s);
    let rows = refusal_rows(&id);
    assert!(rows.iter().any(|r| r.sender == "spawn" && r.path == "spawn" && r.count == 1), "{rows:?}");
}

/// Gap 1: the vault refuses a retired agent's callers itself
/// (the belt refuses first through the routes, so this is its own test):
/// a session passport, a shell tab and a job run each get
/// `agent_retired`; the owner passes. Bite: delete the retired check in
/// `vault::actor::from_caller`.
#[test]
fn gap_the_vault_refuses_every_caller_of_a_retired_agent() {
    let _e = env();
    let (id, _) = workspace("vlt", "Vlt");
    row(&id);
    let agent = || Caller::Agent(AgentCaller { project_id: id.clone(), map_key: Some("tab-1".into()), args: Vec::new(), sandboxed: false });
    for (what, caller, sid) in [
        ("session", agent(), Some("0199aaaa-5555-7000-8000-000000000001".to_string())),
        ("shell tab", Caller::Shell { project_id: id.clone() }, None),
        ("job run", agent(), Some(format!("{}vlt-run", crate::session_token::JOB_SID_PREFIX))),
    ] {
        let e = crate::vault::actor::from_caller(caller, sid).err().unwrap_or_else(|| panic!("{what}: refused"));
        assert_eq!((e.code, e.status), (ar::REASON, 403), "{what}");
    }
    assert!(retired(&id), "the row is there");
    assert!(crate::vault::actor::from_caller(Caller::Owner, None).is_ok(), "the owner passes");
}

/// A `cat` terminal (echoes what it gets), in `cwd` or with none.
#[cfg(unix)]
fn cat_session(cwd: Option<std::path::PathBuf>) -> std::sync::Arc<k2_core::terminal::DaemonPtySession> {
    use k2_core::terminal::{DaemonPtyConfig, LabelSource};
    let cfg = DaemonPtyConfig {
        session_id: k2_core::session::SessionId::new(),
        cols: 80,
        rows: 24,
        cwd,
        program: Some("cat".to_string()),
        args: Vec::new(),
        durable_args: None,
        env: Default::default(),
        drain_on_exit: true,
        label: String::new(),
        label_source: LabelSource::Pty,
        sandbox: k2_core::terminal::SandboxSpec::Passthrough,
        cell_uid: None,
        overlay: None,
        survive: false,
        ptyd_meta: None,
        isolation: None,
        pane: None,
    };
    k2_core::test_env::spawn_plain_pty(cfg).expect("spawn cat")
}

/// Gap 2: the inject funnel is the only guard for a heartbeat
/// wake, a CLI command and the send after a spawn. A `cat` session under
/// `<id>:hb:…` of a retired workspace, in its folder and with no cwd at
/// all: the wake and the command each answer `agent_retired`, the terminal
/// gets no bytes, and each refusal is counted. Bites: delete the funnel's
/// check (`inject_and_submit_with_timeout_as`); for the no-cwd case, match
/// on the folder only (the old `session_blocked`).
#[cfg(unix)]
#[test]
fn gap_the_inject_funnel_refuses_a_retired_agents_session() {
    let _e = env();
    let rt = runtime();
    let _in = rt.enter();
    let (id, path) = workspace("inj", "Inj");
    row(&id);
    let probe = format!("k2probe{}", uuid::Uuid::new_v4().simple());
    let mut started = Vec::new();
    for (case, cwd) in [("cwd", Some(std::path::PathBuf::from(&path))), ("nocwd", None)] {
        let s = cat_session(cwd);
        let key = format!("{id}:hb:{case}");
        crate::v2_session_map::register(key.clone(), s.clone());
        let live = crate::session_lookup::LiveSession(s.clone());
        assert_eq!(crate::workspace_msg::deliver_heartbeat_wake(&live, &probe, None, &crate::pane_deliveries::Tag::new(k2_core::pane::origin::Origin::Wake, k5_agent_link::DeliverySource::Wake)), Err(ar::REASON), "{case}: the wake");
        assert_eq!(crate::workspace_msg::inject_cli_command(&live.session_id(), &format!("/{probe}")), Err(ar::REASON), "{case}: the command");
        started.push((key, s));
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
    for (key, s) in &started {
        let screen = s.visible_text_rows().join("\n");
        assert!(!screen.contains(&probe), "{key}: nothing was typed:\n{screen}");
        crate::v2_session_map::unregister(key);
        s.kill();
    }
    let rows = refusal_rows(&id);
    assert!(rows.iter().any(|r| r.sender == "inject" && r.path == "inject" && r.count == 4), "{rows:?}");
}

/// S2: removing a retired workspace's registration would drop
/// its retirement (0348 cascades), so an Admin can't, by any of the three
/// doors (`/cli/workspace/remove`, `/cli/projects/delete`, `k2 agent
/// remove`), and the core floor refuses too; the Owner can. Bites: remove
/// `removal_refusal` from a door; remove `removal_floor`.
#[test]
fn s2_only_the_owner_removes_a_retired_workspace() {
    let _e = env();
    let (id, path) = workspace("rmv", "Rmv");
    row(&id);
    let admin = login_token("s2admin", Role::Admin);
    let member = login_token("s2member", Role::Member);
    let owner = login_token("s2owner", Role::Owner);
    assert!(!crate::retire_guard::is_owner(Some(&admin)));
    assert!(!crate::retire_guard::is_owner(Some(&member)));
    assert!(!crate::retire_guard::is_owner(None));
    assert!(crate::retire_guard::is_owner(Some(&owner)));

    let mut p = std::collections::HashMap::new();
    p.insert("path".to_string(), path.clone());
    p.insert("token".to_string(), admin.clone());
    let (s, v) = parse(&crate::workspace_routes::dispatch("/cli/workspace/remove", &p).expect("the remove route"));
    assert_eq!((s, code_of(&v).as_str()), (403, ar::REASON), "workspace remove as Admin: {v}");
    let (s, v) = parse(&crate::db_routes::handle_projects_delete_as(json!({ "id": id }).to_string().as_bytes(), false));
    assert_eq!((s, code_of(&v).as_str()), (403, ar::REASON), "projects delete, not the Owner: {v}");
    let (s, v) = parse(&crate::agent_retire::handle_agent_retire_as(json!({ "q": "rmv", "force": true }).to_string().as_bytes(), false));
    assert_eq!((s, code_of(&v).as_str()), (403, ar::REASON), "agent remove, not the Owner: {v}");
    let floor = k2_core::workspace::lifecycle::remove_workspace_db_only(&path).expect_err("the floor");
    assert!(floor.starts_with(ar::REASON), "{floor}");
    let floor = k2_core::projects_ops::projects_delete(&id).expect_err("the floor");
    assert!(floor.starts_with(ar::REASON), "{floor}");
    assert!(retired(&id), "still retired, still registered");

    // The Owner removes it; the retirement goes with it.
    p.insert("token".to_string(), owner);
    let r = crate::workspace_routes::dispatch("/cli/workspace/remove", &p).expect("the remove route");
    assert!(r.status.starts_with("200"), "{} {}", r.status, r.body);
    assert!(!retired(&id));
    assert!(!ar::is_retired(&id));
}

/// S4: a Member login's `from=` reads no workspace's federated
/// connections (a name is looked up among local workspaces only); the
/// owner's shell and an Admin still read that workspace's. Bite: treat a
/// Member like an Admin in `Reach::of`.
#[test]
fn s4_a_member_login_reads_no_workspaces_federated_connections() {
    let _e = env();
    let (me, _) = workspace("s4me", "S4 Me");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO workspace_remote_connections (id, source_project_id, remote_addr, host, agent, remote_display_name) \
             VALUES ('rc-s4', ?1, 'faraway::office.k2.dev', 'office.k2.dev', 'faraway', 'Far Away')",
            [&me],
        )
        .expect("a federated connection");
    }
    let member = login_token("s4member", Role::Member);
    let admin = login_token("s4admin", Role::Admin);
    let ask = |token: Option<&str>| -> Value {
        let mut p = std::collections::HashMap::new();
        p.insert("q".to_string(), "Far Away".to_string());
        p.insert("from".to_string(), "s4me".to_string());
        if let Some(t) = token {
            p.insert("token".to_string(), t.to_string());
        }
        parse(&crate::address_resolve::handle_resolve(&p, None)).1
    };
    assert_eq!(ask(Some(&member))["kind"], "miss", "a Member");
    assert_eq!(ask(Some(&admin))["addr"], "faraway::office.k2.dev", "an Admin");
    assert_eq!(ask(None)["addr"], "faraway::office.k2.dev", "the owner's shell");
}

/// NIT: B1 also reads the folder the session was started in
/// (the ptyd meta's `cwd`), when neither its meta workspace nor its key
/// names the retired one. Bite: ignore the meta's `cwd`.
#[test]
fn nit_b1_reads_the_folder_the_session_started_in() {
    let _e = env();
    let (id, path) = workspace("adopt-cwd", "Adopt Cwd");
    let (live, _) = workspace("adopt-live", "Adopt Live");
    row(&id);
    let meta = json!({ "workspace_uuid": live, "cwd": format!("{path}/sub") });
    assert_eq!(crate::ptyd_adopt::retired_workspace_of(&meta, "tab-9").as_deref(), Some(id.as_str()));
    assert_eq!(crate::ptyd_adopt::retired_workspace_of(&json!({ "workspace_uuid": live }), "tab-9"), None);
}

/// NIT: a retired agent's chat delivery is missed for good, not
/// retried. Bite: drop `agent_retired` from `hub::failure`'s Gone list.
#[test]
fn nit_a_chat_delivery_to_a_retired_agent_is_gone() {
    assert_eq!(crate::sew_chat::hub::failure(Some(ar::REASON)), crate::sew_chat::hub::Failure::Gone);
}

/// What was running and waiting when an agent is retired, and what it finds
/// when it comes back. The stopped run's claim is gone, so a heartbeat turned
/// on again can run, in the conversation it had. A reminder says `off` until
/// it gets a new time, then waits again. Bites: leave the claim in step 4;
/// drop the `off` state.
#[test]
fn a_returning_agents_heartbeat_can_run_and_its_reminder_says_it_is_off() {
    let _e = env();
    let (id, path) = workspace("back", "Back");
    let soon = (chrono::Utc::now() + chrono::Duration::hours(3)).format("%Y-%m-%dT%H:%M:%SZ").to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO workspace_heartbeats (id, project_id, name, frequency, spec_json, wakeup_path, enabled, kind, last_session_id, in_flight_started_at) \
             VALUES ('hb-back', ?1, 'triage', 'daily', '{}', 'WAKEUP.md', 1, 'heartbeat', 'its-conversation', ?2)",
            rusqlite::params![id, chrono::Utc::now().to_rfc3339()],
        )
        .expect("a heartbeat in the middle of a run");
        conn.execute(
            "INSERT INTO workspace_heartbeats (id, project_id, name, frequency, spec_json, wakeup_path, enabled, kind, body, fire_at, next_fire_at) \
             VALUES ('rm-back', ?1, 'call-back', 'once', '{}', '', 1, 'reminder', 'call', ?2, ?2)",
            rusqlite::params![id, soon],
        )
        .expect("a reminder");
    }
    let reminder = || {
        k2_core::heartbeats::reminders::list(&path, false)
            .expect("reminders")
            .into_iter()
            .find(|r| r["name"] == "call-back")
            .expect("it is listed")
    };
    let heartbeat = || {
        k2_core::db::read(|c| {
            c.query_row(
                "SELECT enabled, last_session_id, in_flight_started_at FROM workspace_heartbeats WHERE id = 'hb-back'",
                [],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?)),
            )
            .expect("the heartbeat")
        })
    };
    let kept = || Some("its-conversation".to_string());
    assert_eq!(reminder()["state"], "pending");
    retire_as_owner("back", "", "");
    assert_eq!(reminder()["state"], "off", "it is kept, and doesn't say it will fire");
    assert_eq!(heartbeat(), (0, kept(), None), "off, its conversation kept, no claim left from the stopped run");
    let (s, v) = clear(Caller::Owner, "back");
    assert_eq!(s, 200, "{v}");
    assert_eq!((&v["off"]["heartbeats"], &v["off"]["reminders"]), (&json!(["triage"]), &json!(["call-back"])), "what is off, by name: {v}");
    assert!(v["off"]["where"]["permissions"].as_str().is_some_and(|w| w.contains("back")), "and where to turn it on: {v}");
    assert_eq!(heartbeat().0, 0, "bringing the agent back turns nothing on");
    assert_eq!(reminder()["state"], "off", "bringing the agent back turns nothing on");
    let r = crate::heartbeat_other::handle(None, Some("back"), "triage", true, &Caller::Owner, "test");
    assert!(r.status.starts_with("200"), "{} {}", r.status, r.body);
    assert_eq!(heartbeat(), (1, kept(), None), "a person turned it on again");
    let p: HashMap<String, String> = [("name", "call-back"), ("in", "20m")].iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    crate::heartbeat_routes::dispatch_get("/cli/heartbeat/reminder/snooze", &path, &p).expect("a new time");
    assert_eq!(reminder()["state"], "pending", "it waits again");
}

/// The agent's open permission card closes when it is retired: nobody can
/// allow something for an agent that stopped working here, and bringing it
/// back doesn't open the card again. Bite: take `permission_cards` out of
/// `SWITCHES_OFF`.
#[test]
fn an_open_permission_card_closes_with_the_retire_and_stays_closed() {
    let _e = env();
    let (id, _) = workspace("asker", "Asker");
    let params = serde_json::Map::new();
    let now = k2_core::overlay::now_secs();
    crate::permission::store::insert(&k2_core::permission::request::PermissionRequest {
        id: k2_core::permission::request::RequestId::new(),
        workspace_id: id.clone(),
        session_id: Some("sess-asker".into()),
        conversation_id: None,
        addr: Some("asker".into()),
        card_id: None,
        action: "garden.keep-mine".into(),
        params_hash: k2_core::permission::request::params_hash(&params),
        params: Value::Object(params),
        text_hash: "x".into(),
        why: "keep it".into(),
        state: k2_core::permission::request::RequestState::Pending,
        floor: "garden-owner".into(),
        held_ref: None,
        batch_id: None,
        ask_number: 1,
        asked_for: None,
        created_at: now,
        expires_at: now + 3600,
        answered_at: None,
        answered_by: None,
        answered_via: None,
        reason: None,
        result_message: None,
        updated_why: None,
        updated_at: None,
    })
    .expect("a request");
    let open = || crate::permission::store::open(Some(&id)).expect("open requests").len();
    assert_eq!(open(), 1);
    retire_as_owner("asker", "", "");
    assert_eq!(open(), 0, "closed with the retire");
    assert_eq!(clear(Caller::Owner, "asker").0, 200);
    assert_eq!(open(), 0, "and it stays closed");
}

/// Open windows hear of a retire and of a return (`projects changed`, on
/// which each reads its agent list again), and of nothing on a dry run.
/// Bite: leave `lists_changed` out of `handle_clear`.
#[test]
fn open_windows_are_told_of_a_retire_and_of_a_return() {
    let _e = env();
    workspace("heard", "Heard");
    crate::test_support::install_capture_sink();
    let told = || crate::test_support::emitted_here(k2_core::agent_hooks::HookEvent::SyncProjects.event_name());
    let before = told();
    let (s, v) = set(Caller::Owner, json!({ "q": "heard", "dryRun": true }));
    assert_eq!((s, told()), (200, before), "a dry run changes nothing: {v}");
    retire_as_owner("heard", "", "");
    let after_retire = told();
    assert!(after_retire > before, "told of the retire");
    assert_eq!(clear(Caller::Owner, "heard").0, 200);
    assert!(told() > after_retire, "told of the return");
}

/// Every standing switch goes off: the list is every toggle
/// `/cli/agent-access/set` writes (and the route toggles) but the three that
/// grant nothing, and a real retire turns each off with none failing; the
/// approvals it may ask for go too. A toggle added there is covered with no
/// change here. Bite: a hand-kept list without `voice_transcripts`.
#[test]
fn every_standing_switch_goes_off_with_the_retire() {
    let _e = env();
    let (id, _) = workspace("switchy", "Switchy");
    let names: Vec<String> = switches_off().iter().map(|(t, c)| c.map_or_else(|| t.to_string(), |c| format!("{t}:{c}"))).collect();
    for t in crate::sidecar_routes::AGENT_ACCESS_TOGGLES.iter().chain(crate::agent_access::ROUTE_TOGGLES.iter()) {
        let covered = names.iter().any(|n| n == t || n.starts_with(&format!("{t}:")));
        assert!(covered != NOT_PERMISSIONS.contains(t), "{t}: covered {covered}");
    }
    for t in ["voice_transcripts", "db_upgrade", "sim", "chat_refresh", "apps_open", "desktop"] {
        assert!(names.iter().any(|n| n == t), "{t} goes off: {names:?}");
    }
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::approve_requests::set_agent(&conn, &id, true, "owner", 1).expect("may ask for approvals");
    }
    let v = retire_as_owner("switchy", "", "");
    let step = v["steps"].as_array().expect("steps").iter().find(|s| s["step"] == "switches-off").cloned().expect("the step");
    assert_eq!(step["status"], "done", "{step}");
    assert_eq!(step["failed"], json!([]), "{step}");
    for n in &names {
        assert!(step["off"].as_array().expect("off").iter().any(|o| o == n.as_str()), "{n} off: {step}");
    }
    let asks: i64 = k2_core::db::read(|c| c.query_row("SELECT COUNT(*) FROM approval_agents WHERE workspace_id = ?1", [&id], |r| r.get(0)).expect("count"));
    assert_eq!(asks, 0, "no approvals asked for a retired agent");
}

/// An Admin Agent that is retired stops being one, and bringing it back
/// doesn't make it one again: the answer says so and who turns it on.
/// Bite: leave `admin_agents` alone in step 3.
#[test]
fn a_retired_admin_agent_is_no_longer_one_and_coming_back_says_so() {
    let _e = env();
    let (id, _) = workspace("boss", "Boss");
    let flag = || k2_core::admin_agent::agent_flag(&k2_core::db::shared().lock(), &id).unwrap_or(false);
    let _ready = k2_core::admin_agent::questions::forced::set(true);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::admin_agent::set_server(&conn, true, "owner", 1).expect("the server switch");
        k2_core::admin_agent::set_agent(&conn, &id, true, "owner", 1, &[]).expect("an admin agent");
        k2_core::admin_agent::set_answers_questions(&conn, &id, true).expect("its second switch");
    }
    assert!(flag() && k2_core::admin_agent::answers_questions(&id));
    let v = retire_as_owner("boss", "", "");
    assert!(!flag(), "not an admin agent while retired");
    let step = v["steps"].as_array().expect("steps").iter().find(|s| s["step"] == "switches-off").cloned().expect("the step");
    assert!(step["off"].as_array().expect("off").iter().any(|o| o == "admin_agent"), "{step}");
    let (s, v) = clear(Caller::Owner, "boss");
    assert_eq!(s, 200, "{v}");
    assert!(!flag(), "nor once it is back");
    k2_core::admin_agent::set_agent(&k2_core::db::shared().lock(), &id, true, "owner", 2, &[]).expect("chosen again");
    assert!(k2_core::admin_agent::actor_is_admin(&id) && !k2_core::admin_agent::answers_questions(&id), "chosen again, it starts without its second switch");
    assert_eq!(v["off"]["adminAgent"], true, "{v}");
    assert!(v["off"]["where"]["adminAgent"].as_str().is_some_and(|w| w.contains("admin-agent on")), "{v}");
    // An agent that wasn't one isn't told it was.
    let (_, _) = workspace("plain", "Plain");
    retire_as_owner("plain", "", "");
    let (_, v) = clear(Caller::Owner, "plain");
    assert!(v["off"].get("adminAgent").is_none(), "{v}");
}

/// A heartbeat of a retired agent that is on anyway (from before, or set
/// by hand) is never fired: refused before its in-flight claim, so it holds
/// none. Bite: check after `acquire_lease`.
#[test]
fn a_retired_agents_heartbeat_fire_holds_no_claim() {
    let _e = env();
    let (id, path) = workspace("tick", "Tick");
    std::fs::create_dir_all(std::path::Path::new(&path).join(".k2/heartbeats/triage")).expect("dir");
    std::fs::write(std::path::Path::new(&path).join(".k2/heartbeats/triage/WAKEUP.md"), "look").expect("wakeup");
    // Its agent, so the fire gets as far as the claim.
    let agent_dir = k2_core::workspace::agent_identity::workspace_agent_path(&path);
    std::fs::create_dir_all(&agent_dir).expect("agent dir");
    std::fs::write(agent_dir.join("ROLE.md"), "---\nname: tick\ntype: custom\n---\nwork\n").expect("role");
    retire_as_owner("tick", "", "");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO workspace_heartbeats (id, project_id, name, frequency, spec_json, wakeup_path, enabled, kind) VALUES ('hb-tick', ?1, 'triage', 'daily', '{}', '.k2/heartbeats/triage/WAKEUP.md', 1, 'heartbeat')",
            [&id],
        )
        .expect("a heartbeat on anyway");
    }
    let out = crate::heartbeat_launch::smart_launch_app(&path, "triage");
    assert_eq!(out["decision"], "held_retired", "{out}");
    let claim: Option<String> = k2_core::db::read(|c| c.query_row("SELECT in_flight_started_at FROM workspace_heartbeats WHERE id = 'hb-tick'", [], |r| r.get(0)).expect("row"));
    assert_eq!(claim, None, "no claim held");
}

/// A compute note for a retired agent (a request of its denied as it was
/// retired among them) reaches nobody. Bite: drop the retired check in
/// `compute_admin::deliver`.
#[test]
fn a_retired_agent_gets_no_compute_note() {
    let _e = env();
    let (id, _) = workspace("quietc", "Quiet C");
    crate::compute_admin::deliver_note(Some(&id), None, "before", "a note");
    assert_eq!(crate::compute_admin::test_seams::take_messages(&id).len(), 1, "a working agent gets it");
    retire_as_owner("quietc", "", "");
    crate::compute_admin::deliver_note(Some(&id), None, "after", "a note");
    assert!(crate::compute_admin::test_seams::take_messages(&id).is_empty(), "a retired one doesn't");
}

/// Every Agent-tab switch's writer is covered: the agent-access toggles by
/// the list, and the others (sending email, its databases, its email
/// notices) by retire itself, explicitly off. Bite: leave
/// `mail_agent_send` out of step 3.
#[test]
fn every_agent_tab_switch_is_off_after_a_retire() {
    use crate::permission::actions::switches::{Writer, SWITCHES};
    let _e = env();
    let (id, _) = workspace("mailer", "Mailer");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE projects SET mail_agent_send = 'on', db_agent_access = 'write' WHERE id = ?1", [&id]).expect("sending on");
        conn.execute(
            "INSERT INTO email_agent_senders (project_id, sender_id, enabled, granted_by, granted_at, updated_at) VALUES (?1, 'snd-mailer', 1, 'owner', 1, 1)",
            [&id],
        )
        .expect("notices on");
    }
    let names: Vec<String> = switches_off().iter().map(|(t, c)| c.map_or_else(|| t.to_string(), |c| format!("{t}:{c}"))).collect();
    let v = retire_as_owner("mailer", "", "");
    let off: Vec<String> = v["steps"].as_array().expect("steps").iter().find(|s| s["step"] == "switches-off").expect("step")["off"]
        .as_array()
        .expect("off")
        .iter()
        .map(|o| o.as_str().expect("name").to_string())
        .collect();
    for sw in SWITCHES.iter() {
        let covered = match sw.writer {
            Writer::Access(t) => names.iter().any(|n| n == t) || NOT_PERMISSIONS.contains(&t),
            Writer::AppCore => names.iter().any(|n| n.starts_with("app_core:")),
            Writer::Dns => names.iter().any(|n| n == "dns_manage"),
            Writer::MailManage => names.iter().any(|n| n == "mail_manage"),
            Writer::MailSendMode => off.iter().any(|n| n == "mail_agent_send"),
            Writer::DbAccess => off.iter().any(|n| n == "db_agent_access"),
        };
        assert!(covered, "{}: not turned off by a retire", sw.on.id);
    }
    let (send, dbs, notices): (Option<String>, Option<String>, i64) = k2_core::db::read(|c| {
        c.query_row(
            "SELECT p.mail_agent_send, p.db_agent_access, (SELECT enabled FROM email_agent_senders WHERE project_id = p.id) FROM projects p WHERE p.id = ?1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .expect("row")
    });
    assert_eq!((send.as_deref(), dbs.as_deref(), notices), (Some("off"), Some("off"), 0));
}

/// A session kept over a restart and not adopted yet (its standing couldn't
/// be read) ends with the retire, and isn't tried again. Bite: drop
/// `end_waiting_for` from step 2.
#[cfg(unix)]
#[test]
fn a_session_not_adopted_yet_ends_with_the_retire() {
    let _e = env();
    let (id, path) = workspace("waiter", "Waiter");
    let (other, other_path) = workspace("bystander", "Bystander");
    let mine = uuid::Uuid::new_v4().to_string();
    let theirs = uuid::Uuid::new_v4().to_string();
    crate::ptyd_adopt::wait_for_tests(&mine, None, Some(&format!("{path}/sub")), "tab-w");
    crate::ptyd_adopt::wait_for_tests(&theirs, Some(&other), Some(&other_path), "tab-b");
    let v = retire_as_owner("waiter", "", "");
    let step = v["steps"].as_array().expect("steps").iter().find(|s| s["step"] == "close-sessions").cloned().expect("step");
    assert_eq!(step["notAdopted"], json!([mine]), "{step}");
    assert!(crate::ptyd_adopt::end_waiting_for(&other, &other_path) == vec![theirs], "another agent's stays waiting until its own retire");
    let _ = id;
}

#[path = "retire_doors_tests.rs"]
mod doors;

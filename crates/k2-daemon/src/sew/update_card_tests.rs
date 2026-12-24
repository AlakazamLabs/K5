//! The chat update card over a fake box, a scoped DB, a temp HOME and real
//! Thread cards, posted, answered and put away through the real routes. The
//! pinned release is the test fixture's 0.0.2; the server runs 0.0.1.

use std::cell::RefCell;
use std::sync::atomic::AtomicBool;

use k2_core::db::schema::WorkspaceSession;
use k2_core::overlay::doc::{ChoiceBody, OverlayDoc};

use super::*;
use crate::sew::fetch::test_server::{Reply, Scratch, Server};
use crate::sew::ops::fake::{helper_ok, FakeOps};
use crate::sew::secrets::MemSecrets;

const DAY: i64 = 86_400;
const CORE_PATH: &str = "/v0.0.2/sew-0.0.2-x86_64-unknown-linux-gnu.tar.gz";
const OWNER: &str = crate::session_author::OWNER_TOKEN;

thread_local! {
    static ANSWER_ENV: RefCell<Option<Env<'static>>> = const { RefCell::new(None) };
}

/// The environment [`run_card`] uses in a test.
pub(super) fn answer_env() -> Option<Env<'static>> {
    ANSWER_ENV.with(|e| *e.borrow())
}

/// Where a test steps in while a tap runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Moment {
    /// Everything is checked, the card isn't taken yet.
    BeforeClaim,
    /// The card is taken, the update isn't asked for yet.
    BeforeStart,
}

type Step = Box<dyn FnOnce()>;

thread_local! {
    static STEP: RefCell<Option<(Moment, Step)>> = const { RefCell::new(None) };
}

pub(super) fn at(now: Moment) {
    let step = STEP.with(|s| {
        let mut s = s.borrow_mut();
        if s.as_ref().is_some_and(|(m, _)| *m == now) { s.take() } else { None }
    });
    if let Some((_, f)) = step {
        f();
    }
}

fn step_in(at: Moment, f: impl FnOnce() + 'static) {
    STEP.with(|s| *s.borrow_mut() = Some((at, Box::new(f))));
}

struct Ws {
    id: String,
    handle: String,
    conv: String,
}

struct T {
    ops: &'static FakeOps,
    env: Env<'static>,
    ws: Ws,
    server: Server,
    _dir: Scratch,
    _db: k2_core::db::TestDbGuard,
    _home: crate::test_support::TempHome,
}

impl Drop for T {
    fn drop(&mut self) {
        ANSWER_ENV.with(|e| *e.borrow_mut() = None);
    }
}

fn fixture() -> Vec<u8> {
    std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../k2-root-proto/testdata/sew/sew-0.0.2-x86_64-unknown-linux-gnu.tar.gz")).expect("fixture")
}

fn env_of(ops: &'static FakeOps) -> Env<'static> {
    Env {
        ops,
        secrets: Box::leak(Box::new(MemSecrets::default())),
        latch: Box::leak(Box::new(AtomicBool::new(false))),
        token: Box::leak(Box::new(Mutex::new(None))),
    }
}

/// A workspace, with a Thread or without one.
fn workspace(tag: &str, thread: bool) -> Ws {
    let handle = format!("{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
    let (id, conv) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", rusqlite::params![id, handle, format!("/tmp/chat-update-test/{handle}")])
        .expect("workspace");
    if thread {
        WorkspaceSession::upsert(&conn, &format!("ws-{conv}"), &id, None, Some(&conv), "claude", "system", "running").expect("pinned chat");
    }
    Ws { id, handle, conv }
}

/// The fixture's release runs; `old`: then the row and the disk go back to
/// 0.0.1. No card was looked for yet.
fn server(old: bool, thread: bool) -> T {
    let home = crate::test_support::TempHome::new();
    crate::vault::ensure_test_vault();
    let db = k2_core::db::scoped_for_test();
    // The Thread store outlives a test home: a card of the server before.
    only("");
    let ops: &'static FakeOps = Box::leak(Box::new(FakeOps::new()));
    let (server, dir) = (Server::start(), Scratch::new("chat-update"));
    server.serve(CORE_PATH, Reply::Bytes(fixture()));
    *ops.release_source.lock().unwrap() = crate::sew::fetch::Source { origin: server.origin(), cache_root: Some(dir.0.join("cache").join("sew")) };
    *ops.clock.lock().unwrap() = overlay::now_secs();
    let env = env_of(ops);
    ANSWER_ENV.with(|e| *e.borrow_mut() = Some(env));
    let ws = workspace("first", thread);
    let r = handle_env(env, "/cli/sew/server/enable", &Who::Owner, b"{}", &HashMap::new(), false);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    if old {
        go_back(ops);
    }
    T { ops, env, ws, server, _dir: dir, _db: db, _home: home }
}

fn go_back(ops: &FakeOps) {
    *ops.on_disk.lock().unwrap() = Some("0.0.1".into());
    store::update(1, |r| {
        r.installed_version = Some("0.0.1".into());
        r.previous_version = None;
        r.upgrade_progress = None;
    })
    .expect("row");
}

fn t() -> T {
    server(true, true)
}

fn login(name: &str, role: k2_core::connect_users::Role) {
    k2_core::connect_users::add_user(name, "correct-horse-battery-staple-1").expect("login");
    k2_core::connect_users::set_role(name, role).expect("role");
}

impl T {
    fn tick(&self) {
        tick(&self.env);
    }
    fn later(&self, secs: i64) {
        *self.ops.clock.lock().unwrap() += secs;
    }
    fn mgmt(&self, key: &str, v: Value) {
        self.ops.mgmt_status.lock().unwrap()[key] = v;
    }
    fn docs(&self) -> Vec<OverlayDoc> {
        overlay::waiting_cards(None, overlay::now_secs())
            .expect("cards")
            .into_iter()
            .map(|(_, id)| overlay::get_doc(&id).expect("doc").expect("card"))
            .filter(|d| d.choice.as_ref().and_then(|c| c.action.as_ref()).is_some_and(|a| a.id == CARD_ACTION))
            .collect()
    }
    /// The one waiting card.
    #[track_caller]
    fn card(&self) -> (String, ChoiceBody) {
        let mut d = self.docs();
        assert_eq!(d.len(), 1, "one card: {d:?}");
        let d = d.remove(0);
        (d.id, d.choice.expect("choice"))
    }
    #[track_caller]
    fn none(&self, why: &str) {
        let d = self.docs();
        assert!(d.is_empty(), "{why}: {d:?}");
    }
    fn choice(&self, id: &str) -> ChoiceBody {
        overlay::get_thread_doc(&self.ws.conv, id).expect("read").expect("card").choice.expect("choice")
    }
    fn message(&self, id: &str) -> String {
        self.choice(id).action.and_then(|a| a.result).map(|r| r["message"].as_str().unwrap_or_default().to_string()).unwrap_or_default()
    }
    fn post(&self, path: &str, body: Value, who: &str) -> (String, Value) {
        let r = crate::overlay_routes::dispatch_post_as(path, &HashMap::new(), body.to_string().as_bytes(), who);
        (r.status.to_string(), serde_json::from_str(&r.body).unwrap_or(Value::Null))
    }
    fn tap(&self, id: &str, label: &str, who: &str) -> (String, Value) {
        self.post("/cli/thread/answer", json!({"addr": self.ws.handle, "id": id, "answer": label}), who)
    }
    fn put_away(&self, id: &str, who: &str) -> (String, Value) {
        self.post("/cli/thread/void", json!({"addr": self.ws.handle, "id": id}), who)
    }
    fn updates(&self) -> usize {
        self.ops.effects().iter().filter(|e| *e == "engine sew upgrade").count()
    }
    /// From the first card to a tap on "Update now".
    fn update(&self, who: &str) -> (String, (String, Value)) {
        let (id, _) = self.card();
        let (st, v) = self.tap(&id, UPDATE, who);
        assert_eq!(st, "200 OK", "{v}");
        let (id, c) = self.card();
        assert_eq!(c.prompt, confirm_words());
        let r = self.tap(&id, UPDATE_NOW, who);
        (id, r)
    }
}

#[test]
fn a_ready_update_is_one_card_with_one_button_and_stays_one() {
    let t = t();
    let other = workspace("second", true);
    t.tick();
    let (id, c) = t.card();
    assert_eq!(c.prompt, "An update for chat and calls is ready. Chat and calls pause for about 11 seconds while it installs.");
    assert_eq!(c.options.iter().map(|o| o.label.as_str()).collect::<Vec<_>>(), [UPDATE]);
    assert!(!c.allow_custom);
    for minute in 0..5 {
        t.later(60);
        t.tick();
        assert_eq!(t.card().0, id, "minute {minute}: the same card, not another");
    }
    assert!(overlay::waiting_cards(Some(&other.conv), overlay::now_secs()).unwrap().is_empty(), "one per server, not per workspace");
    assert_eq!(t.updates(), 0, "nothing starts by itself");
}

/// Clients from before this card draw it as they draw every card with an
/// action: nothing in it is new to them.
#[test]
fn the_card_is_an_ordinary_action_card_on_the_wire() {
    let t = t();
    t.tick();
    let doc = serde_json::to_value(&t.docs()[0]).unwrap();
    assert_eq!(doc["kind"], "choice");
    let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!(keys(&doc["choice"]), ["action", "allow_custom", "expiresAt", "options", "prompt", "status"]);
    assert_eq!(keys(&doc["choice"]["action"]), ["dedupe", "id", "params"]);
    assert!(doc.get("systemNotice").is_none());
    assert_eq!(doc["from"], k2_core::brand::PRODUCT_NAME, "from the product, not from the Thread's agent");
}

#[test]
fn no_card_text_names_the_program() {
    let written = [ready_words(), confirm_words(), updating_words(), helper_words()];
    for words in written.iter().map(String::as_str).chain([DONE, NOT_FINISHED, IN_USE, ALREADY_RUNNING, OUT_OF_DATE, NOT_STARTED]) {
        assert!(!words.contains("Sew"), "{words}");
    }
    let mut row = Row::new("0.0.2", 1);
    for (status, pending) in [("running", true), ("error", false), ("running", false)] {
        row.status = status.into();
        assert!(!failed_words(&row, pending).0.contains("Sew"));
    }
}

#[test]
fn it_waits_for_calls_and_recordings_to_end() {
    for (what, key, busy, idle) in [
        ("a call", "voice", json!({"enabled": true, "calls": 1, "participants": 2}), json!({"enabled": true, "calls": 0, "participants": 0})),
        ("a direct call", "voice", json!({"enabled": true, "calls": 0, "media": {"calls_active": 1}}), json!({"enabled": true, "calls": 0, "media": {"calls_active": 0}})),
        ("a recording", "recording", json!({"active": 1}), json!({"active": 0})),
        ("an unknown number of calls", "voice", json!({"enabled": true}), json!({"enabled": true, "calls": 0})),
    ] {
        let t = t();
        t.mgmt(key, busy);
        t.tick();
        t.none(what);
        t.mgmt(key, idle);
        t.tick();
        assert_eq!(t.card().1.prompt, ready_words(), "after {what}");
    }
}

#[test]
fn a_call_that_began_since_stops_the_tap_with_a_plain_sentence() {
    let t = t();
    t.tick();
    let (first, _) = t.card();
    t.mgmt("voice", json!({"enabled": true, "calls": 1}));
    let (st, v) = t.tap(&first, UPDATE, OWNER);
    assert_eq!((st.as_str(), v["error"]["hint"].as_str()), ("409 Conflict", Some(IN_USE)), "{v}");
    assert_eq!(t.card().0, first, "the card stays for later");

    t.mgmt("voice", json!({"enabled": true, "calls": 0}));
    assert_eq!(t.tap(&first, UPDATE, OWNER).0, "200 OK");
    let (second, _) = t.card();
    t.mgmt("recording", json!({"active": 1}));
    let (st, v) = t.tap(&second, UPDATE_NOW, OWNER);
    assert_eq!((st.as_str(), v["error"]["hint"].as_str()), ("409 Conflict", Some(IN_USE)), "asked again right before the update: {v}");
    assert_eq!(t.updates(), 0);
    t.mgmt("recording", json!({"active": 0}));
    assert_eq!(t.tap(&second, UPDATE_NOW, OWNER).0, "200 OK");
    assert_eq!(t.updates(), 1);
}

#[test]
fn it_waits_for_the_root_helper_then_says_what_to_do() {
    let t = t();
    *t.ops.helper.lock().unwrap() = helper_ok(7, true, "0.0.1");
    t.tick();
    t.later(HELPER_WAIT - 60);
    t.tick();
    t.none("the helper follows by itself");
    // It came in time: the card, at once.
    *t.ops.helper.lock().unwrap() = helper_ok(7, true, "0.0.2");
    t.tick();
    let (id, c) = t.card();
    assert_eq!(c.prompt, ready_words());

    // Behind again when the person taps: said, nothing started.
    *t.ops.helper.lock().unwrap() = helper_ok(7, true, "0.0.1");
    let (st, v) = t.tap(&id, UPDATE, OWNER);
    assert_eq!((st.as_str(), v["error"]["hint"].as_str()), ("409 Conflict", Some(helper_words().as_str())), "{v}");
    assert_eq!(t.updates(), 0);
}

#[test]
fn a_helper_that_stays_behind_gets_a_card_without_an_update_button() {
    let t = t();
    *t.ops.helper.lock().unwrap() = helper_ok(7, true, "0.0.1");
    t.tick();
    t.later(HELPER_WAIT);
    t.tick();
    let (id, c) = t.card();
    assert_eq!(c.prompt, helper_words());
    assert!(c.prompt.contains(&format!("{CLI_NAME} root-helper update")));
    assert_eq!(c.options.iter().map(|o| o.label.as_str()).collect::<Vec<_>>(), [GOT_IT]);
    // Put away, it's quiet; the helper's arrival brings the real card.
    assert_eq!(t.tap(&id, GOT_IT, OWNER).0, "200 OK");
    t.later(60);
    t.tick();
    t.none("put away");
    *t.ops.helper.lock().unwrap() = helper_ok(7, true, "0.0.2");
    t.tick();
    assert_eq!(t.card().1.prompt, ready_words());
}

#[test]
fn the_helper_card_gives_way_when_the_helper_arrives() {
    let t = t();
    *t.ops.helper.lock().unwrap() = helper_ok(7, true, "0.0.1");
    t.tick();
    t.later(HELPER_WAIT);
    t.tick();
    *t.ops.helper.lock().unwrap() = helper_ok(7, true, "0.0.2");
    t.tick();
    assert_eq!(t.card().1.prompt, ready_words(), "one card, the real one");
}

#[test]
fn put_away_or_ignored_it_comes_back_after_three_days() {
    let t = t();
    t.tick();
    let (first, _) = t.card();
    assert_eq!(t.put_away(&first, OWNER).0, "200 OK");
    t.later(3 * DAY - 60);
    t.tick();
    t.none("put away: not sooner");
    t.later(120);
    t.tick();
    let (second, c) = t.card();
    assert_eq!((c.prompt.as_str(), second != first), (ready_words().as_str(), true));

    t.later(3 * DAY - 60);
    t.tick();
    assert_eq!(t.card().0, second, "ignored: the same card, not a new one");
    t.later(60);
    t.tick();
    assert_ne!(t.card().0, second, "a fresh one after three days");
}

#[test]
fn the_tap_asks_once_more_then_updates_and_the_card_tells_how_it_went() {
    let t = t();
    login("ana", k2_core::connect_users::Role::Admin);
    t.tick();
    let (first, _) = t.card();
    assert_eq!(t.tap(&first, UPDATE, OWNER).0, "200 OK");
    assert_eq!(t.updates(), 0, "the first tap only asks");
    let (confirm, c) = t.card();
    assert_eq!((c.prompt.as_str(), c.options[0].label.as_str()), (confirm_words().as_str(), UPDATE_NOW));

    // Another admin sees the same card and settles it for everybody.
    let (st, v) = t.tap(&confirm, UPDATE_NOW, "ana");
    assert_eq!(st, "200 OK", "{v}");
    // It was over before the answer was: the card says how it ended.
    assert_eq!(t.message(&confirm), DONE);
    assert_eq!(store::load().unwrap().installed_version.as_deref(), Some("0.0.2"));
    let (st, _) = t.tap(&confirm, UPDATE_NOW, OWNER);
    assert_eq!((st.as_str(), t.updates()), ("409 Conflict", 1), "a second tap does nothing twice");

    t.later(DONE_FOR);
    t.tick();
    for id in [&first, &confirm] {
        let c = t.choice(id);
        assert_eq!((c.status.as_str(), c.closed_as), ("voided", None), "gone from the Thread");
    }
    t.later(30 * DAY);
    t.tick();
    t.none("done is done");
}

#[test]
fn a_tap_while_it_updates_starts_nothing() {
    let t = t();
    t.tick();
    let (id, _) = t.card();
    store::update(1, |r| r.status = "upgrading".into()).unwrap();
    let (st, v) = t.tap(&id, UPDATE, OWNER);
    assert_eq!((st.as_str(), v["error"]["hint"].as_str()), ("409 Conflict", Some(ALREADY_RUNNING)), "{v}");
    t.tick();
    t.none("an update is running");
    assert_eq!(t.updates(), 0);
}

#[test]
fn an_update_done_another_way_takes_the_card_down() {
    let t = t();
    t.tick();
    t.card();
    let r = handle_env(t.env, ROUTE, &Who::Owner, b"{}", &HashMap::new(), false);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    t.none("the command line did it");

    // By hand, past the route: the next look sees it.
    go_back(t.ops);
    t.later(4 * DAY);
    t.tick();
    t.later(4 * DAY);
    t.tick();
    t.card();
    store::update(1, |r| r.installed_version = Some("0.0.2".into())).unwrap();
    t.tick();
    t.none("up to date");
}

#[test]
fn going_back_is_not_answered_with_the_card_at_once() {
    let t = server(false, true);
    t.tick();
    t.none("up to date");
    go_back(t.ops);
    t.tick();
    t.none("a person just went back");
    t.later(3 * DAY);
    t.tick();
    assert_eq!(t.card().1.prompt, ready_words());
}

#[test]
fn a_failed_update_says_so_with_the_next_step() {
    let t = t();
    t.tick();
    // The release can't be fetched: nothing changes on the server.
    *t.ops.release_source.lock().unwrap() = crate::sew::fetch::Source::offline();
    let (card, (st, v)) = t.update(OWNER);
    assert_eq!(st, "200 OK", "{v}");
    t.later(60);
    t.tick();
    assert_eq!(t.message(&card), NOT_FINISHED);
    let (failed, c) = t.card();
    assert!(c.prompt.contains("still on the previous version and works as before") && c.prompt.contains(WHERE), "{}", c.prompt);
    t.later(60);
    t.tick();
    assert_eq!(t.card().0, failed, "told once");
    // The next step works from the card.
    *t.ops.release_source.lock().unwrap() = crate::sew::fetch::Source { origin: t.server.origin(), cache_root: Some(t._dir.0.join("again").join("sew")) };
    let (_, (st, v)) = t.update(OWNER);
    assert_eq!((st.as_str(), t.updates()), ("200 OK", 1), "{v}");
}

#[test]
fn a_failure_that_needs_a_person_names_the_command_and_an_old_one_is_not_news() {
    let t = t();
    t.tick();
    let end = |status: &str, installed: &str, result: &str, at: i64| {
        store::update(1, |r| {
            r.status = status.into();
            r.installed_version = Some(installed.into());
            r.upgrade_progress = Some(json!({"from": "0.0.1", "to": "0.0.2", "result": result, "finishedAt": at}));
        })
        .unwrap();
    };
    let now = t.env.ops.now();
    end("error", "0.0.1", "rollback_failed", now);
    t.tick();
    let c = t.card().1;
    assert!(c.prompt.contains(&format!("{CLI_NAME} hostchat doctor")), "{}", c.prompt);
    assert_eq!(c.options[0].label, GOT_IT);

    end("running", "0.0.2", "media_failed", now + 5);
    t.tick();
    let c = t.card().1;
    assert!(c.prompt.starts_with("Chat is up to date, but the update for calls didn’t finish."), "{}", c.prompt);

    // One server at a time: each holds the test home.
    drop(t);
    let old = server(true, true);
    let before = old.env.ops.now() - DAY;
    store::update(1, |r| r.upgrade_progress = Some(json!({"to": "0.0.2", "result": "aborted", "finishedAt": before}))).unwrap();
    old.tick();
    assert_eq!(old.card().1.prompt, ready_words(), "an update that failed before is not news");
}

#[test]
fn a_restart_keeps_the_card_and_what_was_put_away() {
    let t = t();
    t.tick();
    let (id, _) = t.card();
    // A new daemon: nothing in memory, the same records, Threads and server.
    let again = env_of(t.ops);
    ANSWER_ENV.with(|e| *e.borrow_mut() = Some(again));
    tick(&again);
    assert_eq!(t.card().0, id);
    assert_eq!(t.put_away(&id, OWNER).0, "200 OK");
    tick(&env_of(t.ops));
    t.none("put away stays put away");
    t.later(3 * DAY + 60);
    tick(&env_of(t.ops));
    let (_, (st, v)) = t.update(OWNER);
    assert_eq!((st.as_str(), t.updates()), ("200 OK", 1), "{v}");
}

#[test]
fn only_who_may_update_in_settings_answers_or_puts_it_away() {
    let t = t();
    login("mia", k2_core::connect_users::Role::Member);
    login("ana", k2_core::connect_users::Role::Admin);
    t.tick();
    let (id, _) = t.card();
    for (st, v) in [t.tap(&id, UPDATE, "mia"), t.put_away(&id, "mia"), t.tap(&id, UPDATE, "nobody")] {
        assert_eq!((st.as_str(), v["error"]["code"].as_str()), ("403 Forbidden", Some("action_card_person_only")), "{v}");
    }
    let agent = json!({"addr": t.ws.handle, "id": id, "answer": UPDATE});
    let cell = HashMap::from([("cell_session_id".to_string(), "s1".to_string())]);
    let r = crate::overlay_routes::dispatch_post_as("/cli/thread/answer", &cell, agent.to_string().as_bytes(), OWNER);
    assert_eq!(r.status, "403 Forbidden", "an agent never: {}", r.body);
    assert_eq!(t.card().0, id);
    // A Member's client gets the stub that names nothing.
    let doc = t.docs().remove(0);
    let member = crate::permission::view::viewer_of_login("mia");
    assert!(crate::card_view::stubbed(&doc, crate::card_view::Looker::Person(&member)));
    let admin = crate::permission::view::viewer_of_login("ana");
    assert!(!crate::card_view::stubbed(&doc, crate::card_view::Looker::Person(&admin)));
    assert_eq!(t.tap(&id, UPDATE, "ana").0, "200 OK");
}

#[test]
fn the_agent_of_the_thread_is_not_told() {
    let t = t();
    t.tick();
    let (id, _) = t.card();
    assert_eq!(t.put_away(&id, OWNER).0, "200 OK");
    t.later(3 * DAY + 60);
    t.tick();
    let (_, (st, _)) = t.update(OWNER);
    assert_eq!(st, "200 OK");
    let told = crate::overlay_routes::recorded_injects();
    assert!(!told.iter().any(|l| l.contains(&t.ws.handle)), "neither put away nor answered: {told:?}");
}

#[test]
fn nothing_where_there_is_nothing_to_update() {
    let t = server(false, true);
    t.tick();
    t.none("up to date");
    *t.ops.on_disk.lock().unwrap() = Some("9.0.0".into());
    store::update(1, |r| r.installed_version = Some("9.0.0".into())).unwrap();
    t.tick();
    t.none("newer than this build's");
    drop(t);

    for (what, on_disk, installed) in [("a program this build doesn't know", "unknown", "0.0.1"), ("a version it can't read", "0.0.1", "custom")] {
        let t = server(true, true);
        *t.ops.on_disk.lock().unwrap() = Some(on_disk.into());
        store::update(1, |r| r.installed_version = Some(installed.into())).unwrap();
        t.tick();
        t.none(what);
    }

    let t = server(true, true);
    t.tick();
    t.card();
    *t.ops.released.lock().unwrap() = false;
    t.tick();
    t.none("this build brings no chat server");
    *t.ops.released.lock().unwrap() = true;
    t.tick();
    t.card();
    store::update(1, |r| r.status = "removed".into()).unwrap();
    t.tick();
    t.none("chat was removed");
}

#[test]
fn a_server_without_chat_gets_nothing() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let ws = workspace("only", true);
    let ops: &'static FakeOps = Box::leak(Box::new(FakeOps::new()));
    tick(&env_of(ops));
    assert!(overlay::waiting_cards(Some(&ws.conv), overlay::now_secs()).unwrap().is_empty());
    assert!(ops.records.lock().unwrap().is_empty());
}

/// No Thread anywhere: Settings says an update is available, as before; the
/// card comes with the first Thread.
#[test]
fn without_a_thread_settings_still_says_it_and_the_card_comes_later() {
    let t = server(true, false);
    t.tick();
    t.none("nowhere to post");
    assert_eq!(sup::status(&t.env, false)["upgradeAvailable"], true);
    let with = workspace("later", true);
    t.tick();
    let (id, _) = t.card();
    assert!(overlay::get_thread_doc(&with.conv, &id).unwrap().is_some(), "on {}", with.id);
    assert_ne!(with.id, t.ws.id);
}

/// Thread cards have no quiet hours, so this one never rings a phone: it
/// waits in the Thread (and in the unread count).
#[test]
fn it_never_pushes() {
    let t = t();
    k2_core::push_devices::upsert_device("chat-update-dev", "apns", "chat-update-tok", "owner").expect("phone");
    let mark = crate::push_routes::test_push_capture::mark();
    t.tick();
    let (_, (st, _)) = t.update(OWNER);
    assert_eq!(st, "200 OK");
    let rang: Vec<_> = crate::push_routes::test_push_capture::since(mark)
        .into_iter()
        .filter(|e| matches!(e, k2_core::push::PushEvent::ThreadPost(p) if p.conversation_id == t.ws.conv))
        .collect();
    assert!(rang.is_empty(), "{rang:?}");
}

// ── one tap, one update ──────────────────────────────────────────────

/// Settings and the command line, and an agent that manages chat, may update
/// there; on the card only the owner and admins count.
#[test]
fn nobody_else_answers_whatever_they_may_do_elsewhere() {
    let t = t();
    login("vic", k2_core::connect_users::Role::VoiceChat);
    k2_core::db::shared().lock().execute("UPDATE projects SET agents_can_manage_chat = 1", []).expect("switch");
    t.tick();
    let (id, _) = t.card();
    let mut agent = HashMap::new();
    agent.insert("cell_session_id".to_string(), "s1".to_string());
    let mut widget = HashMap::new();
    widget.insert("origin".to_string(), "garden".to_string());
    let body = json!({"addr": t.ws.handle, "id": id, "answer": UPDATE}).to_string();
    for (params, who) in [(agent, OWNER), (widget, OWNER), (HashMap::new(), "vic"), (HashMap::new(), "agent")] {
        let r = crate::overlay_routes::dispatch_post_as("/cli/thread/answer", &params, body.as_bytes(), who);
        assert_eq!(r.status, "403 Forbidden", "{who} {params:?}: {}", r.body);
    }
    // An App user, even one who may post in that room.
    let guest = k2_core::skin::SkinPass {
        id: "guest-pass".into(),
        principal_id: Some("p1".into()),
        username: "guest".into(),
        caps: vec!["thread:read".into(), "thread:post".into(), "chat:respond".into()],
        rooms: vec![t.ws.id.clone()],
        session: false,
        room_policy: k2_core::skin::RoomPolicy::new(),
        app: String::new(),
        room_paths: Default::default(),
        expires_at: None,
        chat: false,
    };
    let r = crate::overlay_routes::with_request_skin(Some(guest), || crate::overlay_routes::dispatch_post_as("/cli/thread/answer", &HashMap::new(), body.as_bytes(), "guest"));
    assert_eq!(r.status, "403 Forbidden", "a guest: {}", r.body);
    // Past the route's own gate the tap asks again who it is.
    for who in ["vic", "agent", "nobody"] {
        assert!(matches!(answer(&t.ws.conv, &id, UPDATE, who, None), Err(Not::Now(_))), "{who}");
    }
    assert_eq!((t.card().0, t.updates()), (id, 0));
}

/// Two people at the same moment: one puts the card away while the other's
/// tap is being checked. The card is closed, so nothing starts.
#[test]
fn a_card_put_away_during_the_tap_starts_nothing() {
    for (first_step, label) in [(true, UPDATE), (false, UPDATE_NOW)] {
        let t = t();
        t.tick();
        let (mut id, _) = t.card();
        if !first_step {
            assert_eq!(t.tap(&id, UPDATE, OWNER).0, "200 OK");
            id = t.card().0;
        }
        let (addr, card) = (t.ws.handle.clone(), id.clone());
        step_in(Moment::BeforeClaim, move || {
            let b = json!({"addr": addr, "id": card}).to_string();
            let r = crate::overlay_routes::dispatch_post_as("/cli/thread/void", &HashMap::new(), b.as_bytes(), OWNER);
            assert_eq!(r.status, "200 OK", "{}", r.body);
        });
        let (st, v) = t.tap(&id, label, OWNER);
        assert_eq!((st.as_str(), v["error"]["code"].as_str()), ("409 Conflict", Some("card_not_pending")), "{label}: {v}");
        assert_eq!(t.updates(), 0, "{label}: nothing starts");
        assert_eq!(t.choice(&id).closed_as.as_deref(), Some("dismissed"));
        t.tick();
        t.none("put away counts");
        t.later(3 * DAY + 60);
        t.tick();
        assert_eq!(t.card().1.prompt, ready_words(), "and comes back as usual");
    }
}

/// The other way round: once a tap has the card, it can't be put away.
#[test]
fn a_taken_card_cant_be_put_away() {
    let t = t();
    t.tick();
    let (first, _) = t.card();
    assert_eq!(t.tap(&first, UPDATE, OWNER).0, "200 OK");
    let (id, _) = t.card();
    let (addr, card, conv) = (t.ws.handle.clone(), id.clone(), t.ws.conv.clone());
    step_in(Moment::BeforeStart, move || {
        let c = overlay::get_thread_doc(&conv, &card).unwrap().unwrap().choice.unwrap();
        assert_eq!(c.action.unwrap().result.unwrap()["message"], updating_words().as_str());
        let b = json!({"addr": addr, "id": card}).to_string();
        let r = crate::overlay_routes::dispatch_post_as("/cli/thread/void", &HashMap::new(), b.as_bytes(), OWNER);
        assert_eq!(r.status, "409 Conflict", "{}", r.body);
    });
    assert_eq!(t.tap(&id, UPDATE_NOW, OWNER).0, "200 OK");
    assert_eq!((t.updates(), t.message(&id).as_str()), (1, DONE));
}

/// Another update has the server when this one asks: only this tap's own
/// claim is undone.
#[test]
fn a_refused_start_gives_the_card_back() {
    let t = t();
    t.tick();
    let (first, _) = t.card();
    assert_eq!(t.tap(&first, UPDATE, OWNER).0, "200 OK");
    let (id, _) = t.card();
    let latch = t.env.latch;
    step_in(Moment::BeforeStart, move || latch.store(true, std::sync::atomic::Ordering::SeqCst));
    let (st, v) = t.tap(&id, UPDATE_NOW, OWNER);
    assert_eq!((st.as_str(), v["error"]["hint"].as_str()), ("409 Conflict", Some(NOT_STARTED)), "{v}");
    let (again, c) = t.card();
    assert_eq!((again.as_str(), c.answer, t.message(&id).as_str()), (id.as_str(), None, ""), "it waits as before");
    latch.store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(t.tap(&id, UPDATE_NOW, OWNER).0, "200 OK");
    assert_eq!(t.updates(), 1);
}

#[test]
fn a_refused_start_never_undoes_newer_news() {
    let t = t();
    t.tick();
    let (first, _) = t.card();
    assert_eq!(t.tap(&first, UPDATE, OWNER).0, "200 OK");
    let (id, _) = t.card();
    let env = t.env;
    step_in(Moment::BeforeStart, move || {
        // Settings did it meanwhile, and the look after it wrote it down.
        let r = handle_env(env, ROUTE, &Who::Owner, b"{}", &HashMap::new(), false);
        assert_eq!(r.status, "200 OK", "{}", r.body);
        env.latch.store(true, std::sync::atomic::Ordering::SeqCst);
        store::update(1, |r| r.status = "upgrading".into()).unwrap();
    });
    let (st, _) = t.tap(&id, UPDATE_NOW, OWNER);
    assert_eq!((st.as_str(), t.updates()), ("409 Conflict", 1), "once");
    assert_eq!(t.message(&id), DONE, "the newer line stays");
    assert_eq!(load(&t.env).unwrap().card.unwrap().kind, Kind::Done);
}

/// The two halves of that, each alone. The card's line is newer: giving back
/// leaves the card.
#[test]
fn giving_back_leaves_a_newer_line() {
    let t = t();
    t.tick();
    let c = load(&t.env).unwrap().card.unwrap();
    assert!(claim(&c, UPDATE, None, "first").is_ok());
    say(&c, "newer");
    assert!(!release(&c, "first"));
    assert_eq!((t.choice(&c.id).status.as_str(), t.message(&c.id).as_str()), ("answered", "newer"));
}

/// The record is newer: a refused start leaves the record and the card.
#[test]
fn a_refused_start_leaves_a_newer_record() {
    let t = t();
    t.tick();
    let (first, _) = t.card();
    assert_eq!(t.tap(&first, UPDATE, OWNER).0, "200 OK");
    let (id, _) = t.card();
    let env = t.env;
    step_in(Moment::BeforeStart, move || {
        let mut st = load(&env).unwrap();
        st.card = None;
        st.not_before = Some(7);
        save(&env, Some(&st)).unwrap();
        env.latch.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    assert_eq!(t.tap(&id, UPDATE_NOW, OWNER).0, "409 Conflict");
    let st = load(&t.env).unwrap();
    assert_eq!((st.card, st.not_before), (None, Some(7)));
    assert_eq!(t.choice(&id).status, "answered");
}

#[test]
fn already_up_to_date_when_asked_says_so() {
    let t = t();
    t.tick();
    let (first, _) = t.card();
    assert_eq!(t.tap(&first, UPDATE, OWNER).0, "200 OK");
    let (id, _) = t.card();
    let ops = t.ops;
    step_in(Moment::BeforeStart, move || *ops.on_disk.lock().unwrap() = Some("0.0.2".into()));
    let (st, v) = t.tap(&id, UPDATE_NOW, OWNER);
    assert_eq!((st.as_str(), t.updates()), ("200 OK", 0), "{v}");
    assert_eq!(t.message(&id), DONE, "never left at updating");
    t.later(DONE_FOR);
    t.tick();
    assert_eq!(t.choice(&id).status, "voided");
}

/// The daemon stops between noting the update and taking the card, or right
/// after taking it: never two cards, never a card stuck at updating.
#[test]
fn a_stop_in_between_leaves_one_card() {
    let t = t();
    t.tick();
    let (first, _) = t.card();
    assert_eq!(t.tap(&first, UPDATE, OWNER).0, "200 OK");
    let (id, _) = t.card();
    let mut st = load(&t.env).unwrap();
    let noted = Card { kind: Kind::Updating, at: t.env.ops.now(), ..st.card.clone().unwrap() };
    st.card = Some(noted.clone());
    save(&t.env, Some(&st)).unwrap();
    t.tick();
    assert_eq!(t.card().0, id, "not taken: it still waits");
    assert_eq!(load(&t.env).unwrap().card.unwrap().kind, Kind::Confirm, "and can be tapped");

    save(&t.env, Some(&st)).unwrap();
    assert!(claim(&noted, UPDATE_NOW, None, &updating_words()).is_ok());
    t.later(LOST_AFTER);
    t.tick();
    assert_eq!(t.message(&id), NOT_FINISHED);
    let (new, c) = t.card();
    assert_eq!((new != id, c.prompt), (true, ready_words()), "one fresh card");

    // A card that was posted and never noted goes when the next one comes.
    let stray = post(Some((&t.ws.id, &t.ws.conv)), Kind::Confirm, "stray", UPDATE_NOW, "0.0.2", t.env.ops.now()).unwrap();
    let mut st = load(&t.env).unwrap();
    st.card = None;
    save(&t.env, Some(&st)).unwrap();
    t.tick();
    assert_ne!(t.card().0, stray.id);
}

#[test]
fn a_seen_failure_leaves_with_the_cards_before_it() {
    for how in ["answered", "put away"] {
        let t = t();
        t.tick();
        let (first, _) = t.card();
        assert_eq!(t.tap(&first, UPDATE, OWNER).0, "200 OK");
        let now = t.env.ops.now();
        store::update(1, |r| {
            r.status = "error".into();
            r.upgrade_progress = Some(json!({"to": "0.0.2", "result": "rollback_failed", "finishedAt": now}));
        })
        .unwrap();
        t.tick();
        let (failed, _) = t.card();
        t.later(60);
        t.tick();
        assert_eq!(t.card().0, failed, "it stays until somebody has seen it");
        assert_eq!(t.choice(&first).status, "answered");
        let (st, v) = if how == "answered" { t.tap(&failed, GOT_IT, OWNER) } else { t.put_away(&failed, OWNER) };
        assert_eq!(st, "200 OK", "{v}");
        t.tick();
        t.none(how);
        assert_eq!(t.choice(&first).status, "voided", "{how}: the earlier card left too");
        let left = load(&t.env).unwrap();
        assert_eq!((left.card, left.answered.len()), (None, 0), "{how}");
    }
}

// ── where it goes ────────────────────────────────────────────────────

#[test]
fn it_leaves_a_retired_agent_and_app_rooms_come_last() {
    let t = t();
    let second = workspace("second", true);
    let mut policy = k2_core::skin::RoomPolicy::new();
    policy.insert(t.ws.id.clone(), vec!["thread:read".into()]);
    k2_core::skin::create_role_for_app("guests", &policy, None).expect("role");
    t.tick();
    let on = |id: &str| overlay::get_thread_doc(&second.conv, id).unwrap().is_some();
    let (id, _) = t.card();
    assert!(on(&id), "not in the room App users are let into");

    // Its agent is retired: the card moves, in time not days.
    let third = workspace("third", true);
    let gone = k2_core::agent_retirement::Retirement {
        project_id: second.id.clone(),
        retired_at: 1_764_115_200_000,
        retired_by: "owner-token".into(),
        door: "owner-token".into(),
        note: String::new(),
        successor: String::new(),
    };
    k2_core::agent_retirement::set(&k2_core::db::shared().lock(), &gone, &[]).expect("retire");
    t.later(60);
    t.tick();
    let (id, _) = t.card();
    let on = |id: &str| overlay::get_thread_doc(&third.conv, id).unwrap().is_some();
    assert!(on(&id), "never a retired agent's Thread");

    // Its workspace is gone: a new one, at once, not after three days.
    k2_core::db::shared().lock().execute("DELETE FROM projects WHERE id = ?1", [&third.id]).expect("delete");
    t.later(60);
    t.tick();
    let (moved, _) = t.card();
    assert!(moved != id && !on(&moved), "in the only Thread left");
    assert_eq!(t.tap(&moved, UPDATE, OWNER).0, "200 OK");
}

#[test]
fn a_member_reads_nothing_untrue_once_it_left() {
    use crate::card_view::{view, Looker, STUB_KIND};
    let t = t();
    login("mia", k2_core::connect_users::Role::Member);
    let member = crate::permission::view::viewer_of_login("mia");
    let seen = |id: &str| {
        let d = overlay::get_thread_doc(&t.ws.conv, id).unwrap().unwrap();
        view(serde_json::to_value(&d).unwrap(), &d, Looker::Person(&member))
    };
    t.tick();
    let (id, _) = t.card();
    assert_eq!(seen(&id)["kind"], STUB_KIND);
    let r = handle_env(t.env, ROUTE, &Who::Owner, b"{}", &HashMap::new(), false);
    assert_eq!(r.status, "200 OK");
    let gone = seen(&id);
    assert_eq!((gone["kind"].as_str(), gone["choice"]["status"].as_str(), gone["choice"]["prompt"].as_str()), (Some("choice"), Some("voided"), Some("")), "{gone}");
    assert!(!gone.to_string().contains("administrator") && !gone.to_string().contains(CARD_ACTION), "{gone}");

    // Any other card the daemon takes down is drawn as before.
    let other = overlay::CardAction { id: "tunnel.names-released".into(), params: json!({}), dedupe: "x".into(), result: None, view: None };
    let posted = crate::overlay_routes::present_action_card(Some(&t.ws.conv), &t.ws.id, "q", &["ok"], other, false, overlay::now_secs() + 60, crate::overlay_routes::CardAudience::Logins(vec![])).unwrap();
    let crate::overlay_routes::Presented::Card { id, .. } = posted else { panic!("{posted:?}") };
    overlay::void_card(&t.ws.conv, &t.ws.id, &id, None).unwrap();
    assert_eq!(seen(&id)["text"], crate::card_view::STUB_DONE);
}

/// An admin's paired watch acts as a Member; the phone it is paired through
/// answers.
#[test]
fn a_paired_watch_never_answers() {
    use k2_core::connect_users as cu;
    use k2_core::terminal::write_floor::with_credential;
    let t = t();
    login("ana", cu::Role::Admin);
    let epoch = cu::live_user_epoch("ana").expect("epoch");
    let phone = cu::create_device_session("ana", epoch, "ios-c", "Phone", "user:ana", true).expect("phone");
    let sid = cu::validate_device_session(&phone).expect("live").1;
    let watch = cu::create_child_session("ana", epoch, &sid, "watch-c", "Watch", true).expect("watch").token;
    t.tick();
    let (id, _) = t.card();
    let (st, v) = with_credential(Some(watch.as_str().into()), || t.tap(&id, UPDATE, "ana"));
    assert_eq!(st, "403 Forbidden", "{v}");
    assert_eq!(t.card().0, id);
    assert_eq!(with_credential(Some(phone.as_str().into()), || t.tap(&id, UPDATE, "ana")).0, "200 OK");
}

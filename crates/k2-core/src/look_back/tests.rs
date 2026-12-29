//! A made-up server: agents, Threads, cards, tickets, deliveries, Apps and a
//! usage file, and what each person's look back says about it.

use chrono::NaiveDate;
use chrono_tz::Tz;
use rusqlite::params;
use serde_json::Value;

use super::*;
use crate::connect_users::{self, Role};
use crate::overlay::{store, OverlayDoc, PostAuthor};

struct Server {
    _db: crate::db::TestDbGuard,
    _threads: store::ScopedStoreGuard,
    _home: crate::test_env::TempHome,
    seq: std::cell::Cell<i64>,
}

const LA: Tz = chrono_tz::America::Los_Angeles;

/// `2026-…T…` in UTC, as unix seconds.
fn at(day: &str, time: &str) -> i64 {
    chrono::NaiveDateTime::parse_from_str(&format!("{day} {time}"), "%Y-%m-%d %H:%M").expect("time").and_utc().timestamp()
}

fn now() -> i64 {
    at("2026-12-29", "12:00")
}

impl Server {
    fn new() -> Server {
        let home = crate::test_env::TempHome::new();
        let s = Server {
            _db: crate::db::scoped_for_test(),
            _threads: store::scoped_for_test(),
            _home: home,
            seq: std::cell::Cell::new(0),
        };
        // Its first start.
        link::note_start();
        s
    }

    fn lose_the_record(&self) {
        std::fs::remove_file(choice::path().with_file_name("link.json")).expect("link.json was there");
    }

    fn sql(&self, sql: &str, p: impl rusqlite::Params) {
        crate::db::shared().lock().execute(sql, p).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }

    fn next(&self) -> i64 {
        self.seq.set(self.seq.get() + 1);
        self.seq.get()
    }

    /// A login made on `day`, and the person it is.
    fn login(&self, name: &str, role: Role, day: &str) -> Person {
        connect_users::add_user(name, "password-1").expect("login");
        connect_users::set_role(name, role).expect("role");
        // The day it was made is the store's own; move it back.
        let path = connect_users::store_path();
        let mut raw: Value = serde_json::from_slice(&std::fs::read(&path).expect("store")).expect("json");
        for u in raw["users"].as_array_mut().expect("users") {
            if u["username"] == name {
                u["created_at"] = Value::String(format!("{day}T00:00:00Z"));
            }
        }
        std::fs::write(&path, raw.to_string()).expect("store");
        self.person(name)
    }

    fn person(&self, name: &str) -> Person {
        who::person(&Asker::Login(name.into())).expect("logins").expect("a login")
    }

    /// An agent with a Thread of its own (conversation `conv-<id>`).
    fn agent(&self, id: &str) {
        let made = at("2026-01-05", "00:00");
        self.sql(
            "INSERT INTO projects (id, name, path, handle, created_at) VALUES (?1, ?2, ?3, ?1, ?4)",
            params![id, format!("Agent {id}"), format!("/w/{id}"), made],
        );
        self.sql(
            "INSERT INTO overlay_conversations (conversation_id, project_id, kind) VALUES (?1, ?2, 'thread')",
            params![format!("conv-{id}"), id],
        );
    }

    fn line(&self, conv: &str, doc: OverlayDoc) {
        store::doc_meta_test::write_lines(conv, self.next(), &[doc], true).expect("line");
    }

    fn doc(&self, by: Option<PostAuthor>, at: i64) -> OverlayDoc {
        let mut d = OverlayDoc::text(format!("d{}", self.next()), "x".into(), "y".into(), "hello".into(), "compose");
        if by.as_ref().is_some_and(|a| a.kind == "owner") {
            d.from = "owner".into();
        }
        d.author = by;
        d.created_at = at;
        d
    }

    /// Link exactly these logins to the owner's connection at `now`.
    fn link(&self, names: &[&str], now: i64) {
        self.at(now, || {
            crate::app_settings::update(serde_json::json!({ "ownerAccounts": names })).expect("settings");
        });
    }

    /// Run `f` as if it were `now`.
    fn at(&self, now: i64, f: impl FnOnce()) {
        link::NOW.set(Some(now));
        f();
        link::NOW.set(None);
    }

    /// The server's note of who the owner's connection is.
    fn noted(&self) -> (Option<String>, i64) {
        let raw = std::fs::read(choice::path().with_file_name("link.json")).expect("link.json");
        let l: link::Link = serde_json::from_slice(&raw).expect("a link");
        (l.login, l.from)
    }

    fn token(&self) -> Person {
        who::person(&Asker::OwnerToken).expect("logins").expect("token")
    }

    fn wrote(&self, by: PostAuthor, agent: &str, at: i64) {
        let d = self.doc(Some(by), at);
        self.line(&format!("conv-{agent}"), d);
    }

    fn card(&self, agent: &str, by: PostAuthor, asked: i64, at: i64, status: &str) -> String {
        let mut d = self.doc(None, asked);
        d.kind = "choice".into();
        d.choice = serde_json::from_value(serde_json::json!({
            "prompt": "Go?", "options": [{"label": "Yes"}], "allow_custom": false,
            "status": status, "answer": "Yes", "answeredBy": by, "answeredAt": at,
        }))
        .expect("choice");
        let id = d.id.clone();
        self.line(&format!("conv-{agent}"), d);
        id
    }

    fn sent(&self, via: &str, actor: &str, from: Option<&str>, to: &str, at: i64) {
        self.sql(
            "INSERT INTO msg_deliveries (id, sender_workspace_id, via, actor, target_workspace_id, target, delivered, at, state, owner) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?5, 1, ?6, 'typed_in', 'typed')",
            params![format!("m_{:010}", self.next()), from, via, actor, to, at],
        );
    }

    fn turn(&self, agent: &str, at: i64) {
        let conn = crate::token_usage::open_reader(&crate::token_usage::ledger_path()).expect("ledger");
        conn.execute(
            "INSERT INTO turns (turn_key, workspace_path, harness, recorded_ms) VALUES (?1, ?2, 'claude', ?3)",
            params![format!("t{}", self.next()), format!("/w/{agent}"), at * 1000],
        )
        .expect("turn");
    }
}

fn counted(p: &Person, admin: bool) -> Result<Value, String> {
    count(p, Span::of(2026, LA, now()), admin, now())
}

fn year(p: &Person, tz: Tz, admin: bool) -> Value {
    count(p, Span::of(2026, tz, now()), admin, now()).expect("every source reads")
}

/// How many messages `p` wrote, None without the scene.
fn wrote(p: &Person) -> Option<i64> {
    year(p, LA, true)["scenes"]["you"]["messages"].as_i64()
}

fn user(name: &str) -> PostAuthor {
    PostAuthor::user(name)
}

#[test]
fn two_logins_get_their_own_and_nothing_of_each_other() {
    let s = Server::new();
    let ada = s.login("ada", Role::Owner, "2026-02-01");
    let bo = s.login("bo", Role::Admin, "2026-02-01");
    for a in ["a", "b", "c"] {
        s.agent(a);
    }
    for i in 0..6 {
        s.wrote(user("ada"), "a", at("2026-10-20", "10:00") + i);
        s.wrote(user("bo"), "c", at("2026-11-20", "10:00") + i);
    }
    s.wrote(user("ada"), "b", at("2026-11-02", "10:00"));
    // The owner's token, an agent and a guest wrote too: nobody's.
    s.wrote(PostAuthor::owner(), "c", at("2026-10-21", "10:00"));
    s.wrote(PostAuthor::agent("a"), "c", at("2026-10-21", "10:00"));
    s.wrote(PostAuthor::guest("ada"), "c", at("2026-10-21", "10:00"));
    for _ in 0..30 {
        s.sent("passport", "agent:a", Some("a"), "b", at("2026-11-03", "09:00"));
        s.sent("passport", "agent:a", Some("a"), "c", at("2026-11-03", "09:00"));
    }

    let v = year(&ada, LA, true);
    let you = &v["scenes"]["you"];
    assert_eq!((&you["state"], &you["messages"], &you["days"]), (&"ok".into(), &7.into(), &2.into()), "{v:#}");
    assert_eq!(you["top"], serde_json::json!({ "id": "a", "messages": 6 }));
    assert_eq!(v["agentCount"], 2, "the Owner's cast is two agents, not the server's three");
    assert_eq!(v["scenes"]["talk"]["total"], 30, "only messages between ada's agents");
    let text = v.to_string();
    assert!(!text.contains("\"c\"") && !text.contains("Agent c"), "{text}");

    let v = year(&bo, LA, true);
    assert_eq!((&v["scenes"]["you"]["messages"], &v["agentCount"]), (&6.into(), &1.into()));
    assert_eq!(v["scenes"]["talk"]["state"], "none");
    for other in ["ada", "bo", "hello", "/w/"] {
        assert!(!v.to_string().contains(other), "{other} in {v}");
    }

    // The Owner's token without a linked login names no person.
    let v = year(&s.token(), LA, true);
    assert_eq!((&v["who"], &v["scenes"]), (&"not_linked".into(), &serde_json::json!({})), "{v:#}");
}

#[test]
fn a_login_made_again_gets_nothing_of_the_one_before() {
    let s = Server::new();
    s.agent("a");
    s.login("other", Role::Owner, "2026-01-01");
    for i in 0..9 {
        s.wrote(user("ada"), "a", at("2026-10-20", "10:00") + i);
        s.sent("owner", "user:ada", None, "a", at("2026-10-20", "11:00") + i);
    }
    let ada = s.login("ada", Role::Member, "2026-11-01");
    assert_eq!(year(&ada, LA, false)["empty"], true);
    for i in 0..3 {
        s.wrote(user("ada"), "a", at("2026-11-20", "10:00") + i);
        s.sent("owner", "user:ada", None, "a", at("2026-11-20", "11:00") + i);
    }
    let v = year(&ada, LA, false);
    assert_eq!((&v["scenes"]["you"]["messages"], &v["scenes"]["you"]["since"]), (&6.into(), &"2026-11-20".into()), "{v:#}");
}

#[test]
fn the_only_person_a_server_ever_had_needs_no_login() {
    let s = Server::new();
    s.agent("a");
    let t = at("2026-10-20", "10:00");
    for i in 0..6 {
        s.wrote(PostAuthor::owner(), "a", t + i);
        s.card("a", PostAuthor::owner(), t, t + 60, "answered");
    }
    let v = year(&s.token(), LA, true);
    assert_eq!((&v["who"], &v["scenes"]["you"]["messages"], &v["scenes"]["asked"]["total"]), (&"you".into(), &6.into(), &6.into()), "{v:#}");
}

/// Every trace of somebody else takes it back, a dismissed card's too.
#[test]
fn any_row_that_names_somebody_ends_the_only_person() {
    type Trace = fn(&Server, i64);
    let traces: [(&str, Trace); 6] = [
        ("a post", |s, t| s.wrote(user("zed"), "a", t)),
        ("a dismissed card", |s, t| drop(s.card("a", user("zed"), t, t, "voided"))),
        ("an undelivered message", |s, t| {
            s.sent("owner", "user:zed", None, "a", t);
            s.sql("UPDATE msg_deliveries SET delivered = 0", []);
        }),
        ("the card record", |s, _| {
            let row = crate::card_answers::NewRow {
                event: "closed".into(),
                approver_kind: "login".into(),
                approver_id: "id-zed".into(),
                ..Default::default()
            };
            crate::card_answers::append(&crate::db::shared().lock(), &row).expect("row");
            let _ = s;
        }),
        ("a secret somebody took over", |s, t| {
            let mut d = s.doc(None, t);
            d.kind = "handoff".into();
            d.handoff = Some(
                serde_json::from_value(serde_json::json!({
                    "deliveryId": "hd_1", "name": "KEY", "from": "a", "kind": "api_key", "status": "landed", "answeredBy": user("zed"),
                }))
                .expect("a handoff"),
            );
            s.line("conv-a", d);
        }),
        ("a signed approval", |s, t| {
            let mut d = s.doc(None, t);
            d.kind = "approval".into();
            d.approval = Some(crate::overlay::ApprovalCardBody { person: "zed".into(), status: "expired".into(), ..Default::default() });
            s.line("conv-a", d);
        }),
    ];
    for (name, trace) in traces {
        let s = Server::new();
        s.agent("a");
        let t = at("2026-10-20", "10:00");
        for i in 0..6 {
            s.wrote(PostAuthor::owner(), "a", t + i);
        }
        assert_eq!(wrote(&s.token()), Some(6), "{name}");
        trace(&s, t);
        let v = year(&s.token(), LA, true);
        assert_eq!((&v["who"], &v["scenes"]), (&"not_linked".into(), &serde_json::json!({})), "{name}");
    }
}

/// Ada sits at the computer without a login; Bo has the server's only one, an
/// Owner's. Neither gets the other's year.
#[test]
fn two_people_where_only_one_has_a_login_stay_apart() {
    let s = Server::new();
    s.agent("a");
    s.agent("b");
    for i in 0..6 {
        s.wrote(PostAuthor::owner(), "a", at("2026-10-20", "10:00") + i);
    }
    let bo = s.login("bo", Role::Owner, "2026-01-01");
    for i in 0..7 {
        s.wrote(user("bo"), "b", at("2026-11-20", "10:00") + i);
    }
    let v = year(&bo, LA, true);
    assert_eq!((&v["scenes"]["you"]["messages"], &v["agentCount"], &v["computer"]), (&7.into(), &1.into(), &false.into()), "{v:#}");
    assert!(!v.to_string().contains("Agent a"));
    let ada = s.token();
    assert_ne!(ada.key, bo.key, "nor one choice for both");
    assert_eq!(year(&ada, LA, true)["who"], "not_linked");
}

#[test]
fn a_removed_login_leaves_no_only_person() {
    let s = Server::new();
    s.agent("a");
    for i in 0..6 {
        s.wrote(PostAuthor::owner(), "a", at("2026-10-20", "10:00") + i);
    }
    s.login("bo", Role::Member, "2026-01-01");
    connect_users::remove_user("bo").expect("remove");
    assert_eq!(year(&s.token(), LA, true)["who"], "not_linked");
}

/// The link moves from Alice to Bob: Bob gets what is written from then on,
/// and nothing of Alice's year.
#[test]
fn whoever_is_linked_later_inherits_nothing() {
    let s = Server::new();
    s.agent("a");
    s.agent("b");
    for name in ["alice", "bob"] {
        s.login(name, Role::Admin, "2026-01-01");
    }
    s.link(&["alice"], at("2026-10-15", "00:00"));
    for i in 0..6 {
        s.wrote(PostAuthor::owner(), "a", at("2026-10-14", "10:00") + i);
    }
    assert_eq!(wrote(&s.person("alice")), Some(6), "the first link counts back to her own beginning");
    let moved = at("2026-11-01", "12:00");
    s.link(&["bob"], moved);
    assert_eq!((wrote(&s.person("bob")), wrote(&s.person("alice"))), (None, None));
    for i in 0..5 {
        s.wrote(PostAuthor::owner(), "b", moved + 60 + i);
    }
    // One stamped with her name counts for nobody.
    let mut d = s.doc(Some(PostAuthor::owner()), moved + 90);
    d.from = "alice".into();
    s.line("conv-b", d);
    let v = year(&s.person("bob"), LA, true);
    assert_eq!((&v["scenes"]["you"]["messages"], &v["agentCount"]), (&5.into(), &1.into()), "{v:#}");
    s.link(&["alice"], at("2026-12-01", "12:00"));
    assert_eq!(wrote(&s.person("alice")), None, "back again: from now on");
}

#[test]
fn nobody_inherits_when_one_of_two_linked_logins_goes() {
    for lowered in [false, true] {
        let s = Server::new();
        s.agent("a");
        for name in ["alice", "bob"] {
            s.login(name, Role::Admin, "2026-01-01");
        }
        s.link(&["alice", "bob"], at("2026-10-01", "00:00"));
        for i in 0..6 {
            s.wrote(PostAuthor::owner(), "a", at("2026-10-20", "10:00") + i);
        }
        if lowered {
            connect_users::set_role("alice", Role::Member).expect("role");
        } else {
            connect_users::remove_user("alice").expect("remove");
        }
        assert_eq!(wrote(&s.person("bob")), None, "lowered: {lowered}");
        assert_eq!(wrote(&s.token()), None, "lowered: {lowered}");
    }
}

/// The first start with this version, on a server that has been running with
/// a linked login: that one is the first, and counts back to its beginning.
#[test]
fn the_first_start_takes_whoever_is_linked_for_the_first() {
    let s = Server::new();
    s.agent("a");
    s.login("ada", Role::Admin, "2026-01-01");
    s.link(&["ada"], at("2026-10-01", "00:00"));
    for i in 0..6 {
        s.wrote(PostAuthor::owner(), "a", at("2026-10-20", "10:00") + i);
    }
    // As an older version leaves it: neither the record nor the mark.
    s.lose_the_record();
    s.sql("DELETE FROM code_migrations WHERE id = 'look_back_link_noted'", []);
    assert_eq!(wrote(&s.person("ada")), None, "nothing before that start");
    s.at(at("2026-12-01", "00:00"), link::note_start);
    assert_eq!((s.noted(), wrote(&s.person("ada"))), ((Some(s.person("ada").key), 0), Some(6)));
    // Every later start says the same.
    s.at(at("2026-12-02", "00:00"), link::note_start);
    assert_eq!(wrote(&s.person("ada")), Some(6));
}

/// A record that was there once and is gone (a backup without it, a damaged
/// disk) must not make whoever comes next the first.
#[test]
fn a_lost_record_makes_nobody_the_first() {
    let first = |s: &Server| {
        s.agent("a");
        for name in ["alice", "bob"] {
            s.login(name, Role::Admin, "2026-01-01");
        }
        for i in 0..6 {
            s.wrote(PostAuthor::owner(), "a", at("2026-10-20", "10:00") + i);
        }
        s.link(&["alice"], at("2026-10-12", "00:00"));
        assert_eq!(wrote(&s.person("alice")), Some(6));
    };
    let start = at("2026-12-01", "00:00");
    // Lost while Alice is linked, then Bob instead, with and without a start
    // in between.
    for started in [true, false] {
        let s = Server::new();
        first(&s);
        s.lose_the_record();
        if started {
            s.at(start, link::note_start);
            assert_eq!((s.noted().1, wrote(&s.person("alice"))), (start, None), "nor Alice herself");
        }
        s.link(&[], start + 60);
        s.link(&["bob"], start + 120);
        assert_eq!((s.noted(), wrote(&s.person("bob"))), ((Some(s.person("bob").key), start + 120), None), "started: {started}");
        s.at(start + 180, link::note_start);
        assert_eq!(wrote(&s.person("bob")), None, "started: {started}, and at the next start");
        assert!(s.noted().1 >= start, "{:?}", s.noted());
    }
    // Lost while nobody is linked.
    let s = Server::new();
    first(&s);
    s.link(&[], start);
    s.lose_the_record();
    s.at(start + 60, link::note_start);
    assert_eq!(s.noted(), (None, start + 60), "written at once, with nobody linked");
    s.link(&["bob"], start + 120);
    assert_eq!((s.noted().1, wrote(&s.person("bob"))), (start + 120, None));
    // The database came from an older backup, but somebody's choice is there.
    let s = Server::new();
    first(&s);
    choice::set("x", 2026, "seen", &["x".into()]).expect("a choice");
    s.lose_the_record();
    s.sql("DELETE FROM code_migrations WHERE id = 'look_back_link_noted'", []);
    s.at(start, link::note_start);
    assert_eq!((s.noted().1, wrote(&s.person("alice"))), (start, None));
    // Damaged instead of gone: it says that there was one, with or without the
    // mark.
    for marked in [true, false] {
        let s = Server::new();
        first(&s);
        std::fs::write(choice::path().with_file_name("link.json"), "{").expect("damage");
        if !marked {
            s.sql("DELETE FROM code_migrations WHERE id = 'look_back_link_noted'", []);
        }
        assert_eq!(wrote(&s.person("alice")), None);
        s.at(start, link::note_start);
        assert_eq!((s.noted().1, wrote(&s.person("alice"))), (start, None), "marked: {marked}; mended, it counts from then on only");
    }
}

/// Everything that can take the owner's connection away from a login, and what
/// gives it back. Lost once, it counts only from the moment it is back: nobody
/// knows who sat there meanwhile. A new way belongs into this list.
#[test]
fn a_connection_lost_and_given_back_counts_from_then_on() {
    type Step = fn();
    fn update(names: &[&str]) {
        crate::app_settings::update(serde_json::json!({ "ownerAccounts": names })).expect("settings");
    }
    fn role(r: Role) {
        connect_users::set_role("alice", r).expect("role");
    }
    fn role_by_owner(r: Role) {
        connect_users::set_role_checked(Role::Owner, "alice", r).expect("role");
    }
    let ways: [(&str, Step, Step); 8] = [
        ("the list", || update(&[]), || update(&["alice"])),
        ("a second login on the list", || update(&["alice", "bo"]), || update(&["alice"])),
        ("the whole settings", || crate::app_settings::save(&Default::default()).expect("save"), || update(&["alice"])),
        ("a reset", || drop(crate::app_settings::reset().expect("reset")), || update(&["alice"])),
        ("a reset that keeps", || drop(crate::app_settings::reset_keeping().expect("reset")), || update(&["alice"])),
        ("the role", || role(Role::Member), || role(Role::Admin)),
        (
            "the role, by an Owner",
            || role_by_owner(Role::Member),
            || role_by_owner(Role::Admin),
        ),
        (
            "turned off",
            || connect_users::set_disabled("alice", true).expect("off"),
            || connect_users::set_disabled("alice", false).expect("on"),
        ),
    ];
    for (name, away, back) in ways {
        let s = Server::new();
        s.agent("a");
        s.login("alice", Role::Admin, "2026-01-01");
        s.login("bo", Role::Admin, "2026-01-01");
        s.link(&["alice"], at("2026-10-12", "00:00"));
        let (gone, again) = (at("2026-11-01", "00:00"), at("2026-12-01", "00:00"));
        // Before, meanwhile, and after.
        for (day, n) in [("2026-10-20", 5), ("2026-11-10", 6), ("2026-12-10", 7)] {
            for i in 0..n {
                s.wrote(PostAuthor::owner(), "a", at(day, "10:00") + i);
            }
        }
        let alice = s.person("alice");
        assert_eq!((s.noted(), wrote(&alice)), ((Some(alice.key.clone()), 0), Some(18)), "{name}: the first link");
        s.at(gone, away);
        assert_eq!(s.noted().0, None, "{name}: away");
        assert_eq!(s.token().word(), who::NOT_LINKED, "{name}: whose it is now, nobody knows");
        s.at(again, back);
        assert_eq!(s.noted(), (Some(alice.key), again), "{name}: back");
        assert_eq!(wrote(&s.person("alice")), Some(7), "{name}: only what came after");
    }
}

/// The two files behind it have one writer each, and that writer notes the link.
/// Another writer of either would have to do the same.
#[test]
fn whoever_writes_the_logins_or_the_settings_notes_the_link() {
    let body = |src: &str, name: &str| {
        let at = src.find(&format!("fn {name}(")).unwrap_or_else(|| panic!("no fn {name}"));
        src[at..].split("\n}\n").next().expect("a body").to_string()
    };
    let logins = include_str!("../connect_users.rs");
    let settings = include_str!("../app_settings.rs");
    assert!(body(logins, "save_store_with").contains("look_back::link::note()"));
    assert!(body(settings, "write_settings_file").contains("look_back::link::note()"));
    assert_eq!(logins.matches("connect-users.json.tmp").count(), 1, "one writer of the login store");
    // The settings file is written over by `write_settings_file` alone; what a
    // test puts there itself stands below `mod tests`.
    let code = settings.split("\n#[cfg(test)]\nmod tests {").next().expect("the code");
    assert_eq!(code.matches("atomic_write").count(), 1, "one writer of the settings");
}

#[test]
fn a_linked_login_turned_off_is_nobodys_connection() {
    let s = Server::new();
    s.agent("a");
    s.login("alice", Role::Admin, "2026-01-01");
    s.link(&["alice"], at("2026-10-12", "00:00"));
    for i in 0..6 {
        s.wrote(user("alice"), "a", at("2026-10-20", "10:00") + i);
        s.wrote(PostAuthor::owner(), "a", at("2026-10-21", "10:00") + i);
    }
    assert_eq!(wrote(&s.token()), Some(12));
    connect_users::set_disabled("alice", true).expect("off");
    let token = s.token();
    assert_eq!((token.key.as_str(), token.only), (who::OWNER_KEY, false), "neither her year nor her choice, nor the only person");
    assert_eq!(year(&token, LA, true)["who"], "not_linked");
}

/// The message came with the login's first second, the answer the one before.
#[test]
fn a_ticket_answered_before_the_login_was_made_is_somebody_elses() {
    let s = Server::new();
    s.agent("a");
    s.login("bo", Role::Owner, "2026-01-01");
    let ada = s.login("ada", Role::Member, "2026-11-01");
    let made = at("2026-11-01", "00:00");
    for (n, answered) in [made - 1, made, made + 1].into_iter().enumerate() {
        for i in 0..5 {
            let id = format!("tk-{n}-{i}");
            s.sql(
                "INSERT INTO feedback (id, project_id, agent_name, title, status, created_at, updated_at, answered_at) VALUES (?1, 'a', 'a', 't', 'answered', ?2, ?2, ?2)",
                params![id, answered],
            );
            let d = s.doc(Some(user("ada")), made);
            s.line(&format!("ticket:{id}"), d);
        }
    }
    assert_eq!(year(&ada, LA, false)["scenes"]["asked"]["total"], 10);
}

/// "Can't be read" is not "nobody is linked".
#[test]
fn unreadable_settings_say_so() {
    let s = Server::new();
    s.login("ada", Role::Admin, "2026-01-01");
    s.link(&["ada"], at("2026-10-12", "00:00"));
    let before = s.noted();
    std::fs::write(crate::paths::k2_home().join("settings.json"), "{").expect("damage");
    for asker in [Asker::OwnerToken, Asker::Login("ada".into())] {
        assert!(who::person(&asker).is_err(), "{asker:?}");
    }
    link::note();
    assert_eq!(s.noted(), before, "nor does the note take it for a change");
}

/// Damage ends the count, for everybody: half a year would look like a whole
/// one. What a server does every day is no damage.
#[test]
fn damaged_lines_end_the_count_and_deleted_ones_dont() {
    let s = Server::new();
    s.agent("a");
    s.login("bo", Role::Owner, "2026-01-01");
    let ada = s.login("ada", Role::Member, "2026-01-01");
    let t = at("2026-11-20", "10:00");
    for i in 0..6 {
        s.wrote(user("ada"), "a", t + i);
    }
    // A post its writer deleted: a line without its text.
    let mut d = s.doc(Some(user("ada")), t);
    d.deleted = true;
    d.body = None;
    s.line("conv-a", d);
    // A ticket's whole discussion taken away, as the daily sweep does.
    let d = s.doc(Some(user("ada")), t);
    s.line("ticket:old", d);
    store::purge_thread("ticket:old").expect("purge");
    // An agent that was removed: its Thread's lines stay behind.
    let d = s.doc(Some(PostAuthor::agent("gone")), t);
    s.line("conv-gone", d);
    assert_eq!(counted(&ada, false).expect("an ordinary server")["scenes"]["you"]["messages"], 6);

    let whole = serde_json::to_vec(&s.doc(Some(user("ada")), t)).expect("json");
    let damage: [(&str, Option<&[u8]>); 4] = [
        ("no document", None),
        ("no UTF-8", Some(b"{\"id\":\"\xff\xfe\"}")),
        ("broken off", Some(&whole[..whole.len() / 2])),
        ("broken off before the writer's name", Some(&whole[..20])),
    ];
    for (n, (name, body)) in damage.into_iter().enumerate() {
        let conv = format!("damaged-{n}");
        store::doc_meta_test::write_raw_line(&conv, 1, &conv, body).expect("damage");
        let e = counted(&ada, false).expect_err(name);
        assert!(e.ends_with(": 1") && !e.contains(&conv), "the number and nothing else: {e}");
        store::purge_thread(&conv).expect("mended");
        assert!(counted(&ada, false).is_ok(), "{name}, mended");
    }
}

/// Hired on 20 December: what the agents did before is nobody's news to her.
#[test]
fn nothing_from_before_a_login_was_made_counts() {
    let s = Server::new();
    s.login("bo", Role::Owner, "2026-01-01");
    let ada = s.login("ada", Role::Admin, "2026-12-20");
    for a in ["a", "b", "c"] {
        s.agent(a);
    }
    let app = |id: &str, made: i64| {
        s.sql(
            "INSERT INTO apps (app_id, service_id, owner_workspace, state, created_by, created_at, updated_at) VALUES (?1, ?1, 'a', 'running', 'owner', ?2, ?2)",
            params![id, made],
        );
        s.sql(
            "INSERT INTO deployments (id, app_id, kind, actor, result, started_at, live_at) VALUES (?1, ?1, 'deploy', 'owner', 'live', ?2, ?2)",
            params![id, made],
        );
    };
    for (day, n) in [("2026-10-20", 100), ("2026-12-22", 25)] {
        for _ in 0..n {
            s.sent("passport", "agent:a", Some("a"), "b", at(day, "10:00"));
        }
        for d in 0..6 {
            for a in ["a", "b", "c"] {
                for _ in 0..n / 5 {
                    s.turn(a, at(day, "10:00") + d * 86_400);
                }
            }
        }
        app(day, at(day, "10:00"));
    }
    for a in ["a", "b", "c"] {
        s.wrote(user("ada"), a, at("2026-12-23", "10:00"));
    }
    let v = year(&ada, LA, true);
    let of = |scene: &str| &v["scenes"][scene];
    assert_eq!((&of("talk")["total"], &of("talk")["since"]), (&25.into(), &"2026-12-22".into()), "{v:#}");
    assert_eq!((&of("shipped")["apps"], &of("shipped")["releases"]), (&1.into(), &1.into()));
    let hours: i64 = of("night")["hours"].as_array().expect("hours").iter().filter_map(Value::as_i64).sum();
    assert_eq!((hours, &of("night")["since"]), (90, &"2026-12-22".into()));
    assert_eq!(of("together")["since"], "2026-12-22");
    assert!(!v.to_string().contains("2026-10"), "nor a day from before: {v}");
}

/// What can't be read is never taken for empty.
#[test]
fn a_source_that_cant_be_read_is_no_empty_one() {
    let s = Server::new();
    s.agent("a");
    let t = at("2026-10-20", "10:00");
    for i in 0..6 {
        s.wrote(PostAuthor::owner(), "a", t + i);
        s.card("a", PostAuthor::owner(), t, t + 60, "answered");
    }
    let rename = |from: &str, to: &str| s.sql(&format!("ALTER TABLE {from} RENAME TO {to}"), []);
    for table in ["card_answers", "msg_deliveries", "projects", "feedback"] {
        rename(table, "gone");
        assert!(counted(&s.token(), true).is_err(), "{table}");
        rename("gone", table);
    }
    assert_eq!(wrote(&s.token()), Some(6));

    // A login: the card record takes only its own scene along.
    s.login("bo", Role::Owner, "2026-01-01");
    let ada = s.login("ada", Role::Admin, "2026-01-01");
    for i in 0..6 {
        s.wrote(user("ada"), "a", t + i);
        s.card("a", user("ada"), t, t + 60, "answered");
    }
    assert_eq!(year(&ada, LA, true)["scenes"]["asked"]["total"], 6);
    rename("card_answers", "gone");
    let ledger = crate::token_usage::ledger_path();
    std::fs::create_dir_all(ledger.parent().expect("folder")).expect("folder");
    std::fs::write(&ledger, "no database at all, but long enough to be looked at as one").expect("ledger");
    let v = year(&ada, LA, true);
    let none = serde_json::json!({ "state": "none" });
    for scene in ["asked", "night", "together"] {
        assert_eq!(v["scenes"][scene], none, "{scene}");
    }
    assert_eq!(v["scenes"]["you"]["messages"], 6, "{v:#}");
}

/// A Member can't read the message log or usage, so no scene is built on them.
#[test]
fn a_member_gets_no_scene_from_what_they_cant_open() {
    let s = Server::new();
    s.login("bo", Role::Owner, "2026-01-01");
    let ada = s.login("ada", Role::Member, "2026-01-01");
    for a in ["a", "b"] {
        s.agent(a);
        s.wrote(user("ada"), a, at("2026-11-20", "10:00"));
    }
    for _ in 0..30 {
        s.sent("passport", "agent:a", Some("a"), "b", at("2026-11-20", "10:00"));
    }
    let v = year(&ada, LA, false);
    for scene in ["talk", "night", "together"] {
        assert_eq!(v["scenes"][scene], serde_json::json!({ "state": "withheld" }), "{scene}");
    }
    assert_eq!(year(&ada, LA, true)["scenes"]["talk"]["total"], 30);
}

#[test]
fn a_person_has_two_answers_kept_and_a_pause_between_counts() {
    let s = Server::new();
    s.agent("a");
    // Names of its own: what is kept is the process's.
    let people = ["keep-ada", "keep-bo"].map(|n| s.login(n, Role::Admin, "2026-01-01"));
    let ask = |p: &Person, tz: Tz| answer(p, 2026, tz, true, now());
    let utc = chrono_tz::UTC;
    let first = ask(&people[0], LA).expect("counted");
    assert_eq!(ask(&people[0], LA), Ok(first.clone()), "the same question: at once");
    assert!(matches!(ask(&people[0], utc), Err(No::Busy(1..=4))), "another one: not yet");
    assert!(ask(&people[1], LA).is_ok(), "somebody else isn't held up");
    for tz in [utc, chrono_tz::Asia::Kathmandu] {
        kept().lock().unwrap().get_mut(&people[0].key).expect("kept").counted = None;
        assert!(ask(&people[0], tz).is_ok());
    }
    let all = kept().lock().unwrap();
    let zones: Vec<Tz> = all[&people[0].key].answers.iter().map(|(f, _, _)| f.tz).collect();
    assert_eq!(zones, [utc, chrono_tz::Asia::Kathmandu], "the two newest");
    assert_eq!(all[&people[1].key].answers.len(), 1, "and nobody else's went");
}

#[test]
fn answers_are_the_persons_and_dismissed_cards_are_none() {
    let s = Server::new();
    let ada = s.login("ada", Role::Member, "2026-01-01");
    s.login("bo", Role::Owner, "2026-01-01");
    s.agent("a");
    let t = at("2026-12-01", "10:00");
    let mut cards = Vec::new();
    for i in 0..4 {
        cards.push(s.card("a", user("ada"), t, t + 60 * (i + 1), "answered"));
    }
    s.card("a", user("ada"), t, t + 9, "voided");
    s.card("a", user("bo"), t, t + 9, "answered");
    for (id, decision, who) in [(&cards[0], "approved", &ada.key), (&cards[1], "denied", &ada.key), (&cards[2], "approved", &"else".to_string())] {
        let row = crate::card_answers::NewRow {
            event: "answered".into(),
            card_id: Some(id.clone()),
            approver_kind: "login".into(),
            approver_id: who.clone(),
            decision: decision.into(),
            ..Default::default()
        };
        crate::card_answers::append(&crate::db::shared().lock(), &row).expect("row");
    }
    // A ticket: the answer's own message, and a later remark that is none.
    s.sql(
        "INSERT INTO feedback (id, project_id, agent_name, title, status, created_at, updated_at, answered_at) VALUES ('tk', 'a', 'a', 't', 'answered', ?1, ?1, ?2)",
        params![t, t + 600],
    );
    for when in [t + 600, t + 700] {
        let d = s.doc(Some(user("ada")), when);
        s.line("ticket:tk", d);
    }
    // A deleted answer is none.
    s.sql(
        "INSERT INTO feedback (id, project_id, agent_name, title, status, created_at, updated_at, answered_at) VALUES ('del', 'a', 'a', 't', 'answered', ?1, ?1, ?1)",
        params![t],
    );
    let mut d = s.doc(Some(user("ada")), t);
    d.deleted = true;
    s.line("ticket:del", d);
    let v = year(&ada, LA, false);
    let asked = &v["scenes"]["asked"];
    assert_eq!(asked["total"], 5, "{v:#}");
    assert_eq!((&asked["approved"], &asked["declined"], &asked["answered"]), (&1.into(), &1.into(), &3.into()));
    assert_eq!(asked["medianSeconds"], 180);
    assert_eq!(asked["agents"], serde_json::json!(["a"]));
    assert!(asked.get("withoutComputer").is_none());
    assert_eq!(v["scenes"]["you"]["state"], "none", "a ticket's messages aren't messages to an agent");
    assert_eq!(v["agentCount"], 1, "answering is working with them");
}

#[test]
fn work_scenes_need_the_right_to_see_usage() {
    let s = Server::new();
    let ada = s.login("ada", Role::Admin, "2026-01-01");
    s.login("bo", Role::Owner, "2026-01-01");
    for a in ["a", "b", "c", "d", "x"] {
        s.agent(a);
        if a != "x" {
            s.wrote(user("ada"), a, at("2026-10-20", "10:00"));
        }
    }
    // Ten days: at 04:00 UTC, the evening before in Los Angeles.
    for day in 1..=10 {
        for a in ["a", "b", "c", "x"] {
            for n in 0..2 {
                s.turn(a, at(&format!("2026-12-{day:02}"), "04:01") + n);
            }
        }
        s.turn("a", at(&format!("2026-12-{day:02}"), "20:00"));
    }
    let v = year(&ada, LA, false);
    for scene in ["night", "together"] {
        assert_eq!(v["scenes"][scene], serde_json::json!({ "state": "withheld" }));
    }
    let v = year(&ada, LA, true);
    let night = &v["scenes"]["night"];
    assert_eq!((&night["hours"][20], &night["hours"][12]), (&60.into(), &10.into()), "{v:#}");
    assert_eq!((&night["percent"], &night["busiest"]), (&86.into(), &Value::Null), "a tie names nobody");
    let together = &v["scenes"]["together"];
    assert_eq!((&together["peak"], &together["day"], &together["time"]), (&3.into(), &"2026-12-09".into(), &"20:00".into()));
    assert_eq!((&together["working"], &together["resting"]), (&serde_json::json!(["a", "b", "c"]), &serde_json::json!(["d"])));
}

#[test]
fn the_year_ends_where_the_person_lives() {
    // 31 December 2025, 23:30 in Los Angeles is 2026 in Auckland and in UTC.
    let edge = at("2026-01-01", "07:30");
    let la = Span::of(2026, LA, now());
    let auckland = Span::of(2026, chrono_tz::Pacific::Auckland, now());
    assert!(!la.has(edge) && la.has(edge + 1800) && auckland.has(edge));
    assert!(!auckland.has(at("2025-12-31", "10:59")) && auckland.has(at("2025-12-31", "11:00")));
    // The year's last second, asked for in January.
    let done = Span::of(2026, LA, at("2027-01-20", "00:00"));
    assert!(done.has(at("2027-01-01", "07:59")) && !done.has(at("2027-01-01", "08:00")));
    // Half and quarter hours, and a zone's own day.
    let nepal = Span::of(2026, chrono_tz::Asia::Kathmandu, now());
    assert_eq!(nepal.from, at("2025-12-31", "18:15"));
    assert_eq!(nepal.day(at("2026-05-01", "18:15")), NaiveDate::from_ymd_opt(2026, 5, 2).unwrap());
    // Clocks change: 1:30 comes twice in Los Angeles on 1 November.
    assert_eq!(la.local(at("2026-11-01", "08:30")).format("%H").to_string(), "01");
    assert_eq!(la.local(at("2026-11-01", "09:30")).format("%H").to_string(), "01");

    let new_year = at("2026-12-31", "12:00");
    assert_eq!(parse_year(Some("2026"), LA, new_year), Some(2026));
    assert_eq!(parse_year(Some("2027"), LA, new_year), None);
    assert_eq!(parse_year(Some("2027"), chrono_tz::Pacific::Auckland, new_year), Some(2027));
    for bad in [None, Some(""), Some("2025"), Some("+2026"), Some("26"), Some("2026x")] {
        assert_eq!(parse_year(bad, LA, new_year), None, "{bad:?}");
    }
    assert_eq!(parse_zone(Some("America/Los_Angeles")), Some(LA));
    for bad in [None, Some(""), Some("Mars/Olympus"), Some("../etc/localtime")] {
        assert_eq!(parse_zone(bad), None, "{bad:?}");
    }
}

/// The hours a person writes in: their messages and nothing else, by the clock
/// of the zone that was asked for.
#[test]
fn the_hours_of_a_persons_messages_go_by_the_zone_asked_for() {
    let s = Server::new();
    let ada = s.login("ada", Role::Member, "2026-01-01");
    s.login("bo", Role::Owner, "2026-01-01");
    s.agent("a");
    // Three at 06:30 and three at 20:10 UTC, one of those by command line.
    let (early, late) = (at("2026-11-20", "06:30"), at("2026-11-20", "20:10"));
    for i in 0..3 {
        s.wrote(user("ada"), "a", early + i);
    }
    for i in 0..2 {
        s.wrote(user("ada"), "a", late + i);
    }
    s.sent("owner", "user:ada", None, "a", late);
    // Not hers, or no message: other writers at 03:00, her answers at 09:00.
    let (others, answers) = (at("2026-11-20", "03:00"), at("2026-11-20", "09:00"));
    for by in [user("bo"), PostAuthor::owner(), PostAuthor::agent("a"), PostAuthor::guest("ada")] {
        s.wrote(by, "a", others);
    }
    s.sent("owner", "user:bo", None, "a", others);
    s.card("a", user("ada"), others, answers, "answered");
    s.sql(
        "INSERT INTO feedback (id, project_id, agent_name, title, status, created_at, updated_at, answered_at) VALUES ('tk', 'a', 'a', 't', 'answered', ?1, ?1, ?2)",
        params![others, answers],
    );
    let d = s.doc(Some(user("ada")), answers);
    s.line("ticket:tk", d);

    for (tz, early, late, first) in [
        (chrono_tz::UTC, 6, 20, "2026-11-20"),
        // West: 22:30 the evening before, and 12:10.
        (LA, 22, 12, "2026-11-19"),
        // East: 15:30, and 05:10 the next morning.
        (chrono_tz::Asia::Tokyo, 15, 5, "2026-11-20"),
        // East by a quarter hour: 12:15, and 01:55 the next morning.
        (chrono_tz::Asia::Kathmandu, 12, 1, "2026-11-20"),
    ] {
        let v = year(&ada, tz, false);
        let you = &v["scenes"]["you"];
        let mut hours = [0; 24];
        hours[early] = 3;
        hours[late] = 3;
        assert_eq!(you["hours"], serde_json::json!(hours), "{tz}: {v:#}");
        assert_eq!((&you["messages"], &you["first"]), (&6.into(), &first.into()), "{tz}");
        let sum: i64 = you["hours"].as_array().expect("hours").iter().filter_map(Value::as_i64).sum();
        assert_eq!(you["messages"], sum, "{tz}: every message has its hour");
    }
}

#[test]
fn growth_counts_the_first_contact_and_says_when_records_begin() {
    let s = Server::new();
    let ada = s.login("ada", Role::Member, "2026-01-01");
    s.login("bo", Role::Owner, "2026-01-01");
    for a in ["a", "b", "c"] {
        s.agent(a);
    }
    s.wrote(user("bo"), "c", at("2026-10-12", "10:00"));
    for (a, day) in [("a", "2026-10-20"), ("b", "2026-12-01"), ("a", "2026-12-02"), ("c", "2026-12-03")] {
        s.wrote(user("ada"), a, at(day, "10:00"));
    }
    let v = year(&ada, LA, false);
    let g = &v["scenes"]["growth"];
    assert_eq!((&g["added"], &g["before"], &g["partial"], &g["since"]), (&3.into(), &0.into(), &true.into(), &"2026-10-20".into()), "{v:#}");
    assert_eq!(g["months"].as_array().map(Vec::len), Some(12));
    assert_eq!(g["months"][9], serde_json::json!({ "month": 10, "added": 1, "total": 1, "ids": ["a"] }));
    assert_eq!(g["months"][10], serde_json::json!({ "month": 11, "added": 0, "total": 1, "ids": [] }));
    assert_eq!(g["months"][11], serde_json::json!({ "month": 12, "added": 2, "total": 3, "ids": ["b", "c"] }));
    // A login younger than the records knows its whole story.
    let cy = s.login("cy", Role::Member, "2026-11-05");
    for (a, day) in [("a", "2026-11-20"), ("b", "2026-12-01")] {
        s.wrote(user("cy"), a, at(day, "10:00"));
    }
    assert_eq!(year(&cy, LA, false)["scenes"]["growth"]["partial"], false);
}

#[test]
fn retired_and_removed_agents_lose_their_names() {
    let s = Server::new();
    let ada = s.login("ada", Role::Member, "2026-01-01");
    s.login("bo", Role::Owner, "2026-01-01");
    for a in ["a", "b", "gone"] {
        s.agent(a);
        for i in 0..3 {
            s.wrote(user("ada"), a, at("2026-11-20", "10:00") + i);
        }
    }
    s.sql("INSERT INTO agent_retirements (project_id, retired_at, retired_by) VALUES ('b', 1, 'owner')", []);
    s.sql("DELETE FROM overlay_conversations WHERE project_id = 'gone'", []);
    s.sql("DELETE FROM projects WHERE id = 'gone'", []);
    let v = year(&ada, LA, false);
    assert_eq!((&v["scenes"]["you"]["messages"], &v["agentCount"]), (&9.into(), &2.into()), "{v:#}");
    let agents = v["agents"].as_array().expect("agents");
    let of = |id: &str| agents.iter().find(|a| a["id"] == id).unwrap_or_else(|| panic!("{id} in {v:#}"));
    assert_eq!((&of("a")["name"], &of("a")["retired"]), (&"Agent a".into(), &false.into()));
    assert_eq!((&of("b")["name"], &of("b")["retired"]), (&Value::Null, &true.into()));
    assert!(!v.to_string().contains("gone") && !v.to_string().contains("Agent b"));
}

#[test]
fn shipped_counts_their_agents_apps_that_are_online() {
    let s = Server::new();
    let ada = s.login("ada", Role::Member, "2026-01-01");
    s.login("bo", Role::Owner, "2026-01-01");
    for a in ["a", "x"] {
        s.agent(a);
    }
    s.wrote(user("ada"), "a", at("2026-11-20", "10:00"));
    let app = |id: &str, owner: &str, state: &str, made: i64| {
        s.sql(
            "INSERT INTO apps (app_id, service_id, owner_workspace, state, created_by, created_at, updated_at) VALUES (?1, ?1, ?2, ?3, 'owner', ?4, ?4)",
            params![id, owner, state, made],
        );
        for (n, kind) in ["deploy", "deploy", "restart"].iter().enumerate() {
            s.sql(
                "INSERT INTO deployments (id, app_id, kind, actor, result, started_at, live_at) VALUES (?1, ?2, ?3, 'owner', 'live', ?4, ?4)",
                params![format!("{id}-{n}"), id, kind, made],
            );
        }
    };
    let t = at("2026-11-21", "10:00");
    app("one", "a", "running", t);
    app("asleep", "a", "parked", t);
    app("off", "a", "stopped", t);
    app("last-year", "a", "running", at("2025-11-21", "10:00"));
    app("not-theirs", "x", "running", t);
    let v = year(&ada, LA, false);
    let got = &v["scenes"]["shipped"];
    assert_eq!((&got["apps"], &got["releases"]), (&2.into(), &6.into()), "{v:#}");
}

/// What an agent published with `publish` counts beside the Apps: only what is
/// theirs, from this year, running and open to the web, and no App twice.
#[test]
fn shipped_counts_the_pages_their_agents_published() {
    let s = Server::new();
    let ada = s.login("ada", Role::Member, "2026-01-01");
    s.login("bo", Role::Owner, "2026-01-01");
    for a in ["a", "x"] {
        s.agent(a);
    }
    s.wrote(user("ada"), "a", at("2026-11-20", "10:00"));
    let t = at("2026-11-21", "10:00");
    let publish = |id: &str, made: i64| {
        s.sql(
            "INSERT INTO published_services (id, project_id, name, cmd, cwd, port, expose, desired, pid, created_at) \
             VALUES (?1, 'a', ?1, 'node s.js', '/w/a', 4700, 'tunnel', 'running', 77, ?2)",
            params![id, made],
        );
    };
    let but = |id: &str, set: &str| {
        publish(id, t);
        s.sql(&format!("UPDATE published_services SET {set} WHERE id = ?1"), params![id]);
    };
    let shipped = || year(&ada, LA, false)["scenes"]["shipped"].clone();

    // None of these: each would count but for one thing.
    but("somebody-elses", "project_id = 'x'");
    but("stopped", "desired = 'stopped'");
    but("not-up", "pid = NULL");
    but("local", "expose = 'local'");
    but("no-address-yet", "hostname_pending = 1");
    but("dev-server", "dev_mem_mb = 4096");
    but("app-without-its-row", "cmd = '(app)'");
    publish("last-year", at("2025-11-21", "10:00"));
    assert_eq!(shipped(), serde_json::json!({ "state": "none" }));

    // Only pages.
    publish("site", t);
    publish("docs", t + 86_400);
    let pages = |apps: i64, releases: i64, since: &str| {
        serde_json::json!({ "state": "ok", "since": since, "apps": apps, "releases": releases, "pages": 2 })
    };
    assert_eq!(shipped(), pages(0, 0, "2026-11-21"));

    // An App beside them, whose own service is in the same table.
    publish("shop-service", t);
    s.sql(
        "INSERT INTO apps (app_id, service_id, owner_workspace, state, created_by, created_at, updated_at) VALUES ('shop', 'shop-service', 'a', 'running', 'owner', ?1, ?1)",
        params![t - 86_400],
    );
    s.sql(
        "INSERT INTO deployments (id, app_id, kind, actor, result, started_at, live_at) VALUES ('d', 'shop', 'deploy', 'owner', 'live', ?1, ?1)",
        params![t],
    );
    assert_eq!(shipped(), pages(1, 1, "2026-11-20"), "the first of all is the App's");

    // Only the App: the field stays, at 0.
    s.sql("UPDATE published_services SET desired = 'stopped' WHERE id IN ('site', 'docs')", []);
    assert_eq!(shipped(), serde_json::json!({ "state": "ok", "since": "2026-11-20", "apps": 1, "releases": 1, "pages": 0 }));
}

#[test]
fn an_empty_and_a_thin_server_say_so_without_numbers() {
    let s = Server::new();
    let ada = s.login("ada", Role::Owner, "2026-12-20");
    let v = year(&ada, LA, true);
    assert_eq!((&v["empty"], &v["agentCount"], &v["agents"]), (&true.into(), &0.into(), &serde_json::json!([])));
    for (name, scene) in v["scenes"].as_object().expect("scenes") {
        assert_eq!(*scene, serde_json::json!({ "state": "none" }), "{name}");
    }
    s.agent("a");
    s.wrote(user("ada"), "a", at("2026-12-21", "10:00"));
    s.turn("a", at("2026-12-21", "10:00"));
    let v = year(&ada, LA, true);
    for name in ["you", "growth", "night", "together"] {
        assert_eq!(v["scenes"][name], serde_json::json!({ "state": "thin" }), "{name}");
    }
    assert_eq!((&v["empty"], &v["who"]), (&true.into(), &"you".into()));
}

#[test]
fn linking_a_login_answers_for_it_at_once() {
    let s = Server::new();
    s.agent("a");
    s.login("link-ada", Role::Admin, "2026-01-01");
    s.login("bo", Role::Owner, "2026-01-01");
    for i in 0..6 {
        s.wrote(user("link-ada"), "a", at("2026-11-20", "10:00") + i);
        s.wrote(PostAuthor::owner(), "a", at("2026-11-21", "10:00") + i);
    }
    let ask = || answer(&s.token(), 2026, LA, true, now()).expect("counted");
    assert_eq!(ask()["who"], "not_linked");
    s.link(&["link-ada"], at("2026-12-01", "00:00"));
    let v = ask();
    assert_eq!((&v["who"], &v["scenes"]["you"]["messages"]), (&"you".into(), &12.into()), "{v:#}");
    assert_eq!(Ok(v), answer(&s.person("link-ada"), 2026, LA, true, now()), "the same as ada's own");
}

#[test]
fn a_linked_logins_computer_counts_only_what_was_written_by_hand() {
    let s = Server::new();
    s.agent("a");
    s.agent("b");
    s.login("ada", Role::Admin, "2026-10-18");
    s.login("bo", Role::Admin, "2026-01-01");
    for i in 0..6 {
        s.wrote(PostAuthor::owner(), "a", at("2026-10-20", "10:00") + i);
    }
    // Before her login was made: nobody said whose that was.
    s.wrote(PostAuthor::owner(), "b", at("2026-10-17", "10:00"));
    // The command line, a widget, a browser note, `k5 msg`, answers to a card
    // and to a ticket: a script or an agent may have been any of them.
    let t = at("2026-11-20", "10:00");
    for n in 0..3 {
        let mut d = s.doc(Some(PostAuthor::owner()), t);
        match n {
            0 => d.via = Some("thread".into()),
            1 => d.widget = Some(serde_json::from_value(serde_json::json!({ "widget": "w", "garden": "g" })).expect("widget")),
            _ => d.design = Some(serde_json::from_value(serde_json::json!({ "url": "https://example.com", "notes": 1 })).expect("design")),
        }
        s.line("conv-b", d);
    }
    s.sent("owner", "owner-token", None, "b", t);
    s.card("b", PostAuthor::owner(), t, t + 60, "answered");
    s.sql(
        "INSERT INTO feedback (id, project_id, agent_name, title, status, created_at, updated_at, answered_at) VALUES ('tk', 'b', 'b', 't', 'answered', ?1, ?1, ?1)",
        params![t],
    );
    let d = s.doc(Some(PostAuthor::owner()), t);
    s.line("ticket:tk", d);

    s.link(&["ada"], at("2026-12-01", "00:00"));
    let v = year(&s.person("ada"), LA, true);
    assert_eq!((&v["scenes"]["you"]["messages"], &v["agentCount"], &v["computer"]), (&6.into(), &1.into(), &true.into()), "{v:#}");
    assert_eq!((&v["scenes"]["you"]["since"], &v["scenes"]["asked"]["state"]), (&"2026-10-20".into(), &"none".into()));
    // Her own answers count, and the page hears that others were left out.
    for _ in 0..5 {
        s.card("a", user("ada"), t, t + 60, "answered");
    }
    let v = year(&s.person("ada"), LA, true);
    assert_eq!((&v["scenes"]["asked"]["total"], &v["scenes"]["asked"]["withoutComputer"]), (&5.into(), &true.into()), "{v:#}");
    // The other login gets nothing of it, and with two linked nobody does.
    assert_eq!(wrote(&s.person("bo")), None);
    s.link(&["ada", "bo"], at("2026-12-02", "00:00"));
    for name in ["ada", "bo"] {
        assert_eq!(wrote(&s.person(name)), None, "{name}");
    }
}

#[test]
fn a_choice_is_kept_per_person_and_opens_no_history() {
    let _s = Server::new();
    let people = vec!["id-a".to_string(), "id-b".to_string()];
    let _ = store::read_counts::take();
    let database = crate::db::read_pool::read_counts_for_test();
    assert_eq!(choice::get("id-a", 2026), Ok(None));
    choice::set("id-a", 2026, "declined", &people).expect("set");
    choice::set("id-b", 2026, "seen", &people).expect("set");
    choice::set("owner", 2026, "seen", &people).expect("set");
    assert_eq!(choice::get("id-a", 2026), Ok(Some("declined".into())));
    assert_eq!((choice::get("id-b", 2026), choice::get("id-b", 2027)), (Ok(Some("seen".into())), Ok(None)));
    choice::set("id-a", 2026, "seen", &people).expect("back through the palette");
    assert_eq!(choice::get("id-a", 2026), Ok(Some("seen".into())));
    assert!(choice::set("id-a", 2026, "maybe", &people).is_err());
    // A file that can't be read takes no choice, and loses none.
    let file = choice::path();
    let good = std::fs::read(&file).expect("file");
    std::fs::remove_file(&file).expect("remove");
    std::fs::create_dir(&file).expect("a folder in its place");
    assert!(choice::get("id-a", 2026).is_err() && choice::set("id-a", 2026, "seen", &people).is_err());
    std::fs::remove_dir(&file).expect("remove");
    // One that could be written over without being read: a link to itself.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&file, &file).expect("a link");
        assert!(choice::set("id-a", 2026, "seen", &people).is_err());
        assert!(std::fs::symlink_metadata(&file).expect("there").is_symlink(), "left as it is");
        std::fs::remove_file(&file).expect("remove");
    }
    std::fs::write(&file, &good).expect("back");
    assert_eq!(choice::get("id-b", 2026), Ok(Some("seen".into())));
    // A removed login's choice goes with the next write; the owner's stays.
    choice::set("id-a", 2026, "seen", &people[..1]).expect("set");
    assert_eq!((choice::get("id-b", 2026), choice::get("owner", 2026)), (Ok(None), Ok(Some("seen".into()))));
    assert_eq!(store::read_counts::take(), Default::default(), "no Thread line was read");
    assert_eq!(crate::db::read_pool::read_counts_for_test(), database, "nor the database");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(choice::path()).expect("file").permissions().mode() & 0o777, 0o600);
    }

    // The invitation's days.
    for (day, time, shown) in [("2026-12-25", "23:59", false), ("2026-12-26", "00:00", true), ("2027-01-31", "23:59", true), ("2027-02-01", "00:00", false)] {
        assert_eq!(choice::offered(2026, at(day, time)), shown, "{day} {time}");
    }
}

/// How long a big server takes: 500 agents, a million deliveries, 200,000
/// Thread lines and a million requests. Run by hand:
/// `cargo test --release -p k2-core look_back -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement on a big made-up server"]
fn measure_a_big_server() {
    let s = Server::new();
    let ada = s.login("ada", Role::Owner, "2026-01-01");
    s.login("bo", Role::Admin, "2026-01-01");
    let ids: Vec<String> = (0..500).map(|i| format!("p{i:03}")).collect();
    ids.iter().for_each(|id| s.agent(id));
    let start = at("2026-01-01", "09:00");
    let step = (now() - start) / 1_000_000;
    {
        let db = crate::db::shared();
        let conn = db.lock();
        conn.execute_batch("BEGIN").expect("begin");
        let mut st = conn
            .prepare(
                "INSERT INTO msg_deliveries (id, sender_workspace_id, via, actor, target_workspace_id, target, delivered, at, state, owner) \
                 VALUES (?1, ?2, 'passport', 'agent', ?3, ?3, 1, ?4, 'typed_in', 'typed')",
            )
            .expect("insert");
        for i in 0..1_000_000usize {
            st.execute(params![format!("m_{i:010}"), ids[i % 500], ids[(i * 7 + i / 500) % 500], start + i as i64 * step]).expect("row");
        }
        drop(st);
        conn.execute_batch("COMMIT").expect("commit");
    }
    for (n, id) in ids.iter().enumerate() {
        let docs: Vec<OverlayDoc> = (0..400)
            .map(|i| {
                let by = if i % 4 == 0 { user(if n % 3 == 0 { "bo" } else { "ada" }) } else { PostAuthor::agent(id) };
                let mut d = OverlayDoc::text(format!("{id}-{i}"), "x".into(), "y".into(), "word ".repeat(200), "compose");
                d.author = Some(by);
                d.created_at = start + (i as i64) * 70_000;
                d
            })
            .collect();
        store::doc_meta_test::write_lines(&format!("conv-{id}"), 1, &docs, true).expect("lines");
    }
    {
        let mut conn = crate::token_usage::open_reader(&crate::token_usage::ledger_path()).expect("ledger");
        let tx = conn.transaction().expect("tx");
        for i in 0..1_000_000usize {
            tx.execute(
                "INSERT INTO turns (turn_key, workspace_path, harness, recorded_ms) VALUES (?1, ?2, 'claude', ?3)",
                params![format!("t{i}"), format!("/w/{}", ids[(i * 13) % 500]), (start + i as i64 * step) * 1000],
            )
            .expect("turn");
        }
        tx.commit().expect("commit");
    }
    let mut longest = std::time::Duration::ZERO;
    for after in (0..1_000_000).step_by(50_000) {
        let t = Instant::now();
        gather::one_piece_for_test(&Span::of(2026, LA, now()), after);
        longest = longest.max(t.elapsed());
    }
    let t = Instant::now();
    let mut lines = 0;
    store::walk_stamped(|_, _| lines += 1).expect("walk");
    println!("MEASURED longest delivery piece {longest:?}; Threads {:?} ({lines} lines name a person)", t.elapsed());
    for usage in [false, true] {
        let t = Instant::now();
        let v = year(&ada, LA, usage);
        println!("MEASURED whole answer usage={usage} {:?}, {} bytes", t.elapsed(), v.to_string().len());
    }
    let t = Instant::now();
    let first = answer(&ada, 2026, LA, true, now()).expect("counted");
    let whole = t.elapsed();
    let t = Instant::now();
    assert_eq!(answer(&ada, 2026, LA, true, now()), Ok(first));
    println!("MEASURED kept answer {:?} (counted {whole:?})", t.elapsed());
}

//! What people read of an admin agent's steps: words for every kind and
//! writer, who may read them, that they stay readable with the switch off,
//! and the daily summary in the same words.

use k2_core::connect_users::Role as R;

use super::super::fixture_tests::*;
use super::super::{notice, routes};
use super::*;
use crate::sidecar_routes::Caller;

fn steps(caller: Caller, query: &str) -> Vec<Value> {
    let (s, v) = read(routes::HISTORY, caller, query);
    assert_eq!(s, 200, "{v}");
    v["steps"].as_array().expect("steps").clone()
}

fn act(writer: &str, k: &str, value: Option<bool>, detail: Option<&str>, outcome: &str) -> Action {
    Action {
        target: "gone".into(),
        kind: k.into(),
        writer: writer.into(),
        value,
        detail: detail.map(str::to_string),
        outcome: outcome.into(),
        facts: core::Facts { target_name: Some("bee".into()), other_name: Some("cee".into()), ..Default::default() },
        ..blank()
    }
}

fn blank() -> Action {
    Action {
        id: 1,
        admin: "a".into(),
        target: String::new(),
        kind: String::new(),
        writer: String::new(),
        value: None,
        outcome: String::new(),
        why: String::new(),
        source: None,
        card: None,
        at: 1,
        undone_by: None,
        undone_at: None,
        detail: None,
        self_reported: true,
        facts: core::Facts::default(),
    }
}

/// Every writer of the table and every switch has words of its own; one a
/// newer version wrote is shown as such, never left out. Bite: drop the
/// `heartbeat.resume-other` arm of `phrases`.
#[test]
fn every_kind_and_writer_has_words() {
    let _e = env();
    let w = |writer, k, v, d, o| words(&act(writer, k, v, d, o));
    assert_eq!(w(core::PAUSE, "tighten", None, None, "applied"), "Paused bee's heartbeats and its chat");
    assert_eq!(w(core::RESUME, "loosen", None, None, "applied"), "Turned bee's heartbeats on again");
    assert_eq!(w("agent.hire", "hire", None, None, "applied"), "Hired bee, with no permissions");
    assert_eq!(w("agent.retire", "retire", None, Some(undo::BROUGHT_BACK), "applied"), "Brought bee back");
    assert_eq!(w("agent.retire", "retire", None, None, "applied"), "Retired bee");
    assert_eq!(w(core::CONNECTION, "loosen", Some(true), Some("gone-too"), "applied"), "Connected bee and cee");
    assert_eq!(w("card.deny", "answer", None, None, "note"), "Recommended Deny on a card from bee");
    assert_eq!(w("access:compute", "recommend", Some(true), None, "card"), "Filed a card for a person: turn on \u{201c}Use compute nodes\u{201d} for bee");
    assert_eq!(w("access:compute", "loosen", Some(true), None, core::ALREADY), "Asked to turn on \u{201c}Use compute nodes\u{201d} for bee: it was so already");
    assert_eq!(w("access:compute", "recommend", Some(true), None, core::ASKED_ALREADY), "Asked again to turn on \u{201c}Use compute nodes\u{201d} for bee: a card for it was open already");
    assert_eq!(w(core::PAUSE, "tighten", None, None, "refused:admin_agent_cap"), "Asked to pause bee's heartbeats and its chat, but may not: it had reached its limit for now");
    assert!(w("later.writer", "loosen", None, None, "applied").contains("can't name"));
    for (switch, writer) in core::SET_SWITCHES {
        let said = w(writer, "loosen", Some(true), Some("public"), "applied");
        assert!(said.starts_with("Turned on \u{201c}") && said.ends_with(" for bee"), "{switch}: {said}");
        assert!(!said.contains('_'), "{switch} is named by its key, not its label: {said}");
    }
    for t in crate::sidecar_routes::AGENT_ACCESS_TOGGLES.iter().chain(crate::agent_access::ROUTE_TOGGLES.iter()) {
        assert!(!switch_words(t, None).contains('_'), "{t} has no label");
    }
}

/// The owner reads every admin agent's steps, newest first and in pages,
/// also with the server switch off; an Admin reads them; a Member and an
/// agent don't. The agent's reason is its own field, without control
/// characters. Bites: drop `more`; ask `gate(true)` in `handle`.
#[test]
fn people_read_the_history_also_with_the_switch_off() {
    let t = team();
    for n in 0..3 {
        t.logs(core::NewAction { target: &t.b, kind: kind::TIGHTEN, writer: "access:sim", value: Some(false), outcome: "applied", why: "a\u{1b}[2Jreason", at: 100 + n, ..Default::default() });
    }
    t.logs(core::NewAction { target: &t.c, kind: kind::LOOSEN, writer: "access:sim", value: Some(true), outcome: "refused:person_only", source: Some("policy:7"), at: 200, ..Default::default() });
    t.logs(core::NewAction { target: t.me.workspace_id(), kind: "digest", writer: "digest", outcome: "sent", at: 201, ..Default::default() });
    server(false);
    let all = steps(Caller::Owner, "");
    assert_eq!(all.len(), 4, "the summary's own row isn't a step: {all:?}");
    assert_eq!((all[0]["outcome"].as_str(), all[0]["from"].as_str()), (Some("refused"), Some("its rule 7")));
    assert!(all[0]["words"].as_str().expect("words").starts_with("Asked to turn on"), "{}", all[0]);
    assert_eq!(all[1]["why"], "a[2Jreason");
    assert!(!all[1]["words"].as_str().expect("words").contains("reason"), "its text is never in the server's words");
    let (_, page) = read(routes::HISTORY, Caller::Owner, &format!("agent={}&limit=2", t.b));
    assert_eq!((page["steps"].as_array().map(Vec::len), page["more"].as_bool()), (Some(2), Some(true)));
    let before = page["steps"][1]["id"].as_i64().expect("id");
    let (_, rest) = read(routes::HISTORY, Caller::Owner, &format!("agent={}&limit=2&before={before}", t.b));
    assert_eq!((rest["steps"].as_array().map(Vec::len), rest["more"].as_bool()), (Some(1), Some(false)));
    assert_eq!(steps(login("adm", R::Admin), "").len(), 4);
    for who in [login("mem", R::Member), agent(&t.b), Caller::AdminAgent(t.me.clone())] {
        let (s, v) = read(routes::HISTORY, who, "");
        assert_eq!((s, code(&v)), (403, codes::OWNER_ONLY), "{v}");
    }
    let (s, v) = read(routes::HISTORY, Caller::Owner, "limit=many");
    assert_eq!((s, code(&v)), (400, "bad_request"), "{v}");
}

/// A card it filed says how it stands: waiting, then who answered, without an
/// Owner's login; a step whose card isn't known says nothing. Bite: leave
/// `card` out of `row`.
#[test]
fn a_filed_card_says_how_it_stands() {
    use crate::permission::store;
    use k2_core::permission::request::RequestState as S;
    let t = team();
    login("own", R::Owner);
    login("adm", R::Admin);
    let adm = || Caller::Login { username: "adm".to_string() };
    let (s, v) = t.does(super::super::act::set, json!({ "workspace": t.b, "switch": "compute", "value": true, "why": "builds", "source": "person" }));
    assert_eq!(s, 200, "{v}");
    let id = v["card"].as_str().expect("its number").to_string();
    let card = |who: Caller| steps(who, "")[0]["card"].clone();
    assert_eq!(card(Caller::Owner), "Waits for an answer");
    let req = store::get_by_display_id(&id).expect("read").expect("the card");
    let decide = |state: S, by: Option<&str>| store::decide(req.id.as_str(), &store::Decided { state, by, via: Some("test"), reason: None, message: None, at: 5 }).expect("decided");
    decide(S::Denied, Some("owner"));
    assert_eq!(card(Caller::Owner), "Denied by you");
    assert_eq!(card(adm()), "Denied by an Owner");
    decide(S::Approved, Some("own"));
    assert_eq!(card(adm()), "Allowed by an Owner", "never an Owner's login");
    decide(S::Approved, Some("adm"));
    assert_eq!(card(adm()), "Allowed by you");
    decide(S::Expired, None);
    assert_eq!(card(Caller::Owner), "Nobody answered it in time");
    t.logs(core::NewAction { target: &t.b, kind: kind::RECOMMEND, writer: "access:compute", value: Some(true), outcome: "card", card: Some("pr_gone"), at: routes::now() + 5, ..Default::default() });
    assert_eq!(card(Caller::Owner), Value::Null);
}

/// An agent that is gone keeps the name its steps wrote down; one nothing
/// names is "a removed agent". Bite: leave `targetName` out of what is
/// stored.
#[test]
fn a_removed_agent_is_still_named() {
    let t = team();
    let name = super::super::name_of(&t.b);
    t.logs(core::NewAction { target: &t.b, kind: kind::TIGHTEN, writer: "access:sim", value: Some(false), outcome: "applied", at: 1, ..Default::default() });
    t.logs(core::NewAction { target: "never-here", kind: kind::TIGHTEN, writer: "access:sim", value: Some(false), outcome: "applied", at: 2, ..Default::default() });
    k2_core::db::shared().lock().execute("DELETE FROM projects WHERE id = ?1", [&t.b]).expect("gone");
    let got = steps(Caller::Owner, "");
    assert_eq!(got[0]["agent"]["name"], "a removed agent");
    assert_eq!(got[1]["agent"]["name"], json!(name));
    assert!(got[1].get("undo").is_none(), "no undo marks in the history: {}", got[1]);
}

/// A rule in plain words: what it covers and no more. Bite: list `hire` for
/// a rule that names one agent.
#[test]
fn a_rules_words_say_what_it_allows() {
    let t = team();
    let name = super::super::name_of(&t.b);
    let scope = |effect: &str, switches: &[&str], agents: &[&str], direction: &str| Scope {
        effect: effect.into(),
        switches: switches.iter().map(|s| s.to_string()).collect(),
        agents: agents.iter().map(|s| s.to_string()).collect(),
        direction: direction.into(),
    };
    assert_eq!(scope_words(&scope("allow", &["compute"], &[&t.b], "on")), format!("May turn on \u{201c}Use compute nodes\u{201d} for {name} without asking"));
    assert_eq!(scope_words(&scope("ask", &["pause"], &["*"], "both")), "Asks you before it pauses any agent it manages");
    assert_eq!(scope_words(&scope("ask", &["compute", "hire"], &["*"], "on")), "Asks you before it turns on \u{201c}Use compute nodes\u{201d} for any agent it manages; hires agents");
    let all = scope_words(&scope("ask", &["*"], &["*"], "both"));
    assert_eq!(all, "Asks you before it turns on or off any permission for any agent it manages; pauses, resumes, connects, refreshes and retires any agent it manages; hires agents");
    assert_eq!(scope_words(&scope("allow", &["hire"], &[&t.b], "on")), "Allows nothing as it is written");
    assert_eq!(scope_words(&scope("allow", &["pause"], &["*"], "off")), "Allows nothing as it is written");
    {
        let db = k2_core::db::shared();
        core::propose_rule(&db.lock(), t.me.workspace_id(), "mine", &scope("allow", &["compute"], &[&t.b], "on"), 1).expect("propose");
    }
    let (s, v) = read(routes::RULES, Caller::Owner, &format!("workspace={}", t.me.workspace_id()));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["rules"][0]["words"], json!(format!("May turn on \u{201c}Use compute nodes\u{201d} for {name} without asking")));
}

/// The daily summary: ten changes in the history's words and how many more,
/// counted whole on a day of more than 500; the next one starts after it.
/// Bite: count the steps of one page.
#[test]
fn the_summary_lists_ten_changes_and_counts_every_one() {
    let t = team();
    for n in 0..620 {
        t.logs(core::NewAction { target: &t.b, kind: kind::TIGHTEN, writer: "access:sim", value: Some(false), outcome: "applied", at: n, ..Default::default() });
    }
    let day = notice::DIGEST_EVERY_SECS;
    assert_eq!(notice::digest_once(day), 1);
    let (title, body) = told(t.me.workspace_id()).pop().expect("the summary");
    assert!(title.ends_with(": 620"), "{title}");
    let name = super::super::name_of(&t.b);
    assert_eq!(body.matches(&format!("- Turned off \u{201c}Allow mobile devices\u{201d} for {name}")).count(), 10, "{body}");
    assert!(body.contains("\nand 610 more\n"), "{body}");
    assert!(body.contains(&place()) && !body.contains("admin-agent records"), "{body}");
    assert_eq!(notice::digest_once(day + 10), 0, "once a day");
    assert_eq!(notice::digest_once(3 * day), 0, "nothing since");
    t.logs(core::NewAction { target: &t.b, kind: kind::TIGHTEN, writer: core::PAUSE, outcome: "applied", at: 3 * day, ..Default::default() });
    assert_eq!(notice::digest_once(3 * day + 1), 1);
    let (title, body) = told(t.me.workspace_id()).pop().expect("the next one");
    assert!(title.ends_with(": 1") && body.contains(&format!("- Paused {name}'s heartbeats and its chat\n")) && !body.contains("more"), "{title}: {body}");
}

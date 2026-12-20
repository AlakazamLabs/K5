//! The wire's `doing` and `ended` (the agents-working contract r1, 6.1 item 5 and 6.3), pinned:
//! a person's roster subscription while an agent sets, replaces and clears its doing line on two
//! connections, and then is ended everywhere. Its `joined`, `doing` and `left` events and the
//! last snapshot's members are encoded as `client/WIRE.md` ("The roster", "JSON encodings")
//! says a host encodes them, into `client/test/golden/roster_events_doing.json`
//! (`MPC_BLESS=1` writes it; otherwise it must match), which `client/test/doing.test.ts`
//! reads with the client's wire types and folds with its presence channel.
//!
//! The other roster goldens hold no doing line and no `ended`: their files are byte for byte
//! what they were, so a client of 0.27 reads them as before (the old-client golden), and this
//! file is new to it.

use std::collections::HashMap;
use std::path::PathBuf;

use super::holds_test_kit::*;
use super::*;
use crate::errors::Value;

fn golden() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../client/test/golden/roster_events_doing.json")
}

/// Client IDs are random per run: each becomes 1001, 1002... in the order it appears.
struct Ids(HashMap<u64, u64>);

impl Ids {
    fn of(&mut self, c: u64) -> u64 {
        let n = 1001 + self.0.len() as u64;
        *self.0.entry(c).or_insert(n)
    }
}

fn kind(k: ParticipantKind) -> &'static str {
    match k {
        ParticipantKind::Person => "person",
        ParticipantKind::Agent => "agent",
        ParticipantKind::App => "app",
        ParticipantKind::External => "external",
        ParticipantKind::Restore => "restore",
        ParticipantKind::Import => "import",
    }
}

fn rights(r: Rights) -> &'static str {
    match (r.read, r.edit) {
        (true, true) => "edit",
        (true, false) => "read",
        _ => "none",
    }
}

fn event(e: &RosterEvent, ids: &mut Ids) -> Option<Value> {
    Some(match e {
        RosterEvent::Joined {
            who,
            participant,
            rights: r,
        } => Value::obj([
            ("kind", Value::from("joined")),
            ("who", Value::from(who.to_string())),
            (
                "participant",
                Value::obj([
                    ("name", Value::from(&participant.name)),
                    ("colour", Value::from(&participant.colour)),
                    ("kind", Value::from(kind(participant.kind))),
                    ("via", Value::from(&participant.via)),
                ]),
            ),
            ("rights", Value::from(rights(*r))),
        ]),
        RosterEvent::Left { who, reason } => Value::obj([
            ("kind", Value::from("left")),
            ("who", Value::from(who.to_string())),
            ("reason", Value::from(reason.as_str())),
        ]),
        RosterEvent::Doing { who, doing, client } => {
            let mut o = vec![
                ("kind", Value::from("doing")),
                ("who", Value::from(who.to_string())),
                ("doing", Value::from(doing.clone())),
            ];
            if let Some(c) = client {
                o.push(("client", Value::from(ids.of(*c))));
            }
            Value::obj(o)
        }
        _ => return None,
    })
}

/// A snapshot's members with what this file pins: who, and the doing lines (the entry's and each
/// device's), left out when there is none.
fn members(e: &RosterEvent, ids: &mut Ids) -> Option<Value> {
    let RosterEvent::Snapshot { members, .. } = e else {
        return None;
    };
    Some(Value::List(
        members
            .iter()
            .map(|m| {
                let mut o = vec![
                    ("handle", Value::from(m.who.to_string())),
                    ("name", Value::from(&m.entry.participant.name)),
                ];
                if let Some(d) = &m.entry.doing {
                    o.push(("doing", Value::from(d)));
                }
                let devices: Vec<Value> = m
                    .entry
                    .devices
                    .iter()
                    .map(|d| {
                        let mut o = vec![("client", Value::from(ids.of(d.client)))];
                        if let Some(x) = &d.doing {
                            o.push(("doing", Value::from(x)));
                        }
                        Value::obj(o)
                    })
                    .collect();
                o.push(("devices", Value::List(devices)));
                Value::obj(o)
            })
            .collect(),
    ))
}

#[test]
fn the_wire_doing_and_ended_are_pinned() {
    let f = fx("doing-wire");
    let d = f.text("ws", "plan.md");
    let Doc::Text(s) = &d else {
        unreachable!("a text doc")
    };
    let p = d.join(person("ada"), Stay::Held);
    let rx = s.subscribe_roster(p).unwrap();
    let mut got = Vec::new();
    let mut tick = |f: &Fx| {
        f.advance(f.mgr.config().roster_interval_ms);
        f.flush();
        got.extend(std::iter::from_fn(|| rx.try_recv().ok()));
    };
    tick(&f);
    let a = d.join(agent("quill"), Stay::Held);
    d.set_doing(a, Some("drafting the intro")).unwrap();
    tick(&f);
    let b = d.join(agent("quill"), Stay::Held);
    d.set_doing(b, Some("checking the links")).unwrap();
    tick(&f);
    d.set_doing(a, None).unwrap();
    tick(&f);
    // a late subscriber's snapshot carries the lines
    let late = s.subscribe_roster(p).unwrap();
    let snapshot = late.try_recv().expect("a snapshot first");
    f.mgr.end_participant("quill", LeaveReason::Ended);
    tick(&f);
    let mut ids = Ids(HashMap::new());
    let events: Vec<Value> = got.iter().filter_map(|e| event(e, &mut ids)).collect();
    let doc = Value::obj([
        ("events", Value::List(events)),
        (
            "members",
            members(&snapshot, &mut ids).expect("the late subscriber's snapshot"),
        ),
    ]);
    let text = format!("{}\n", doc.to_json_pretty());
    assert!(
        text.contains("\"reason\": \"ended\""),
        "no ended leave: {text}"
    );
    assert!(
        text.contains("\"kind\": \"doing\""),
        "no doing event: {text}"
    );
    let path = golden();
    if std::env::var_os("MPC_BLESS").is_some() {
        std::fs::write(&path, &text).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(
        want,
        text,
        "{} differs from what the kit encodes now (MPC_BLESS=1 writes it)",
        path.display()
    );
    println!("HOLDS-DOING-WIRE events={}", got.len());
}

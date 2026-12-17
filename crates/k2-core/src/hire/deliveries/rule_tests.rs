//! The walk: every writer, every target state, every row a writer could meet
//! (15 state values × reason × delivered × owner × newest command or not):
//! the SQL [`update`] runs must do exactly what the table says, and the
//! invariants hold for every move.

use super::*;
use rusqlite::params;

const ID: &str = "m_walk000001";

fn conn() -> Connection {
    let c = Connection::open_in_memory().expect("memory");
    crate::db::run_migrations(&c).expect("migrate");
    c
}

/// Every value a row's state can hold: NULL and the 14 states.
fn states() -> Vec<Option<State>> {
    let mut v = vec![None];
    v.extend(
        [
            Pending, TypedIn, TypedInBusy, Failed, FailedUnsent, SentRemote, QueuedRemote, DeclinedRemote, HeldInPane, WaitingInTurn, Accepted, Refused,
            HeldAtPrompt, Landed,
        ]
        .into_iter()
        .map(Some),
    );
    v
}

#[derive(Debug, Clone)]
struct Seed {
    facts: Facts,
    /// The call speaks for the newest command (else for an older one).
    newest: bool,
}

fn seeds() -> Vec<Seed> {
    let mut out = Vec::new();
    for state in states() {
        for reason in [None, Some(raw_open().to_owned()), Some("other".to_owned())] {
            for delivered in [false, true] {
                for owner in [None, Some("typed".to_owned()), Some("pane".to_owned())] {
                    for newest in [true, false] {
                        out.push(Seed { facts: Facts { state, owner: owner.clone(), reason: reason.clone(), delivered }, newest });
                    }
                }
            }
        }
    }
    out
}

fn put(c: &Connection, s: &Seed) {
    c.execute("DELETE FROM msg_deliveries", []).unwrap();
    c.execute("DELETE FROM pane_commands", []).unwrap();
    c.execute(
        "INSERT INTO msg_deliveries (id, via, target, delivered, state, owner, reason) VALUES (?1, 'owner', 't', ?2, ?3, ?4, ?5)",
        params![ID, s.facts.delivered as i64, s.facts.state.map(State::as_str), s.facts.owner, s.facts.reason],
    )
    .unwrap();
    // Two commands for the delivery: (s-old, 1) older, (s-new, 2) newest.
    c.execute(
        "INSERT INTO pane_commands (session_id, seq, kind, delivery_id, state, queued_at) VALUES ('s-old', 1, 'deliver', ?1, 'queued', 10), ('s-new', 2, 'deliver', ?1, 'queued', 20)",
        [ID],
    )
    .unwrap();
}

fn cmd(s: &Seed) -> Ref<'static> {
    if s.newest {
        Ref { session_id: "s-new", seq: 2 }
    } else {
        Ref { session_id: "s-old", seq: 1 }
    }
}

fn model(writer: Writer, to: State, s: &Seed) -> bool {
    rules(writer, to).any(|r| r.matches(&s.facts, to, s.newest))
}

/// The writers that may move a row the pane owns.
fn may_touch_pane_rows(writer: Writer) -> bool {
    matches!(writer, Writer::PaneSettle | Writer::PaneTurnFailed | Writer::PaneQueue | Writer::HandBack | Writer::RawUntyped | Writer::TypedFinish)
}

#[test]
fn the_walk_every_writer_does_exactly_what_the_table_says() {
    let c = conn();
    let seeds = seeds();
    let mut moves = 0usize;
    let mut refusals = 0usize;
    for writer in Writer::ALL.into_iter().filter(|w| *w != Writer::Record) {
        let targets = targets(writer);
        assert!(!targets.is_empty(), "{writer:?} has rows in the table");
        for to in targets {
            let mut allowed_here = 0usize;
            for s in &seeds {
                put(&c, s);
                let got = update(&c, ID, writer, to, Some(cmd(s)), "", &[]);
                let after = facts(&c, ID).unwrap().expect("row");
                let want = model(writer, to, s);
                let case = format!("{writer:?} -> {} from {s:?}", to.as_str());
                if want {
                    allowed_here += 1;
                    moves += 1;
                    assert!(got.is_ok(), "{case}: allowed, got {got:?}");
                    assert_eq!(after.state, Some(to), "{case}");
                    assert_eq!(Owner::of(after.owner.as_deref()), owner_after(writer, to).unwrap(), "{case}");
                    assert_eq!(after.delivered, s.facts.delivered || delivers(to), "{case}");
                    assert_eq!(after.reason, s.facts.reason, "{case}: update writes no reason of its own");
                } else {
                    refusals += 1;
                    match got {
                        Err(WriteError::NotAllowed { current, .. }) => assert_eq!(current, s.facts, "{case}"),
                        other => panic!("{case}: refused, got {other:?}"),
                    }
                    assert_eq!(after, s.facts, "{case}: unchanged");
                }
                // Never 1 -> 0; 0 -> 1 only into a delivering state.
                assert!(!(s.facts.delivered && !after.delivered), "{case}: delivered went back");
                if !s.facts.delivered && after.delivered {
                    assert!(delivers(to), "{case}: delivered without a delivering state");
                }
                // The owner moves only in PaneQueue, HandBack and
                // TypedFinish from failed_unsent.
                let (before_o, after_o) = (Owner::of(s.facts.owner.as_deref()), Owner::of(after.owner.as_deref()));
                if before_o != after_o {
                    assert!(
                        matches!(writer, Writer::PaneQueue | Writer::HandBack)
                            || (writer == Writer::TypedFinish && s.facts.state == Some(FailedUnsent)),
                        "{case}: the owner moved"
                    );
                }
                // No writer touches a row the other owner holds.
                if before_o == Owner::Pane && after != s.facts {
                    assert!(may_touch_pane_rows(writer), "{case}: the other owner's row");
                    if writer == Writer::TypedFinish {
                        assert_eq!(s.facts.state, Some(FailedUnsent), "{case}: the other owner's row");
                    }
                }
                if before_o == Owner::Typed && after != s.facts {
                    assert!(
                        !matches!(writer, Writer::PaneSettle | Writer::PaneTurnFailed | Writer::HandBack | Writer::RawUntyped),
                        "{case}: the other owner's row"
                    );
                }
            }
            assert!(allowed_here > 0, "{writer:?} -> {}: some row allows it", to.as_str());
        }
    }
    assert!(moves > 0 && refusals > moves, "walked {moves} moves and {refusals} refusals");
}

/// A few rows of the table by hand, so the walk's model and the SQL can't
/// agree on a wrong table.
#[test]
fn rows_of_the_table_by_hand() {
    let c = conn();
    let row = |state: Option<State>, owner: Option<&str>, reason: Option<&str>, delivered: bool| Seed {
        facts: Facts { state, owner: owner.map(str::to_owned), reason: reason.map(str::to_owned), delivered },
        newest: true,
    };
    let go = |s: &Seed, w: Writer, to: State, r: Ref<'_>| {
        put(&c, s);
        update(&c, ID, w, to, Some(r), "", &[])
    };
    let new = Ref { session_id: "s-new", seq: 2 };
    let old = Ref { session_id: "s-old", seq: 1 };
    // The typed call's outcome on its own pending row.
    assert!(go(&row(Some(Pending), None, None, false), Writer::TypedFinish, TypedIn, new).is_ok());
    // ... never on a row the pane holds.
    assert!(go(&row(Some(HeldInPane), Some("pane"), None, false), Writer::TypedFinish, TypedIn, new).is_err());
    // ... nor on a held row (the release writes that one).
    assert!(go(&row(Some(HeldAtPrompt), None, None, false), Writer::TypedFinish, Failed, new).is_err());
    // A failed-unsent pane row may be finished typed: the owner comes back.
    assert!(go(&row(Some(FailedUnsent), Some("pane"), None, false), Writer::TypedFinish, TypedIn, new).is_ok());
    assert_eq!(facts(&c, ID).unwrap().unwrap().owner.as_deref(), Some("typed"));
    // A sent-then-failed row is terminal (K2-1).
    assert!(go(&row(Some(Failed), Some("pane"), None, false), Writer::PaneQueue, HeldInPane, new).is_err());
    assert!(go(&row(Some(Failed), None, None, false), Writer::PaneQueue, HeldInPane, new).is_err());
    // Accepted is terminal but for a failed turn, which keeps delivered.
    assert!(go(&row(Some(Accepted), Some("pane"), None, true), Writer::PaneSettle, Failed, new).is_err());
    assert!(go(&row(Some(Accepted), Some("pane"), None, true), Writer::PaneTurnFailed, Failed, new).is_ok());
    assert!(facts(&c, ID).unwrap().unwrap().delivered, "never back to 0");
    // Only the newest command speaks for a pane row.
    assert!(go(&row(Some(HeldInPane), Some("pane"), None, false), Writer::PaneSettle, Accepted, old).is_err());
    assert!(go(&row(Some(Refused), Some("pane"), Some(raw_open()), false), Writer::HandBack, HeldAtPrompt, old).is_err());
    assert!(go(&row(Some(Refused), Some("pane"), Some(raw_open()), false), Writer::HandBack, HeldAtPrompt, new).is_ok());
    // Hand-back only from a raw refusal whose text is kept.
    assert!(go(&row(Some(Refused), Some("pane"), Some("other"), false), Writer::HandBack, TypedIn, new).is_err());
    // FinishFill never changes the state.
    assert!(go(&row(Some(TypedIn), Some("typed"), None, true), Writer::FinishFill, TypedIn, new).is_ok());
    assert!(go(&row(Some(TypedIn), Some("typed"), None, true), Writer::FinishFill, Failed, new).is_err());
    // A Postal landing settles a pending row once; landed never delivers.
    assert!(go(&row(Some(Pending), None, None, false), Writer::PostalLanded, Landed, new).is_ok());
    assert!(!facts(&c, ID).unwrap().unwrap().delivered);
    assert!(go(&row(Some(Landed), None, None, false), Writer::PostalLanded, TypedIn, new).is_err());
}

#[test]
fn each_writer_and_target_has_one_owner_after_and_no_new_row_is_null() {
    for writer in Writer::ALL {
        for to in targets(writer) {
            let owners: std::collections::HashSet<Owner> = rules(writer, to).map(|r| r.owner_after).collect();
            assert_eq!(owners.len(), 1, "{writer:?} -> {}", to.as_str());
        }
    }
    // Record has no NULL; it isn't a move.
    assert!(targets(Writer::Record).is_empty());
    assert!(!RECORD_STATES.is_empty());
    // The only self-loops: FinishFill (any), and HoldWhy and GiveUpMoving (held, a new reason).
    for r in RULE {
        if let To::States(ts) = r.to {
            for t in ts {
                if r.from.contains(&Some(*t)) {
                    assert!(matches!(r.writer, Writer::HoldWhy | Writer::GiveUpMoving), "{r:?}");
                }
            }
        }
    }
}

#[test]
fn before_0359_the_rule_refuses_with_msg_log_upgrading() {
    let c = Connection::open_in_memory().unwrap();
    crate::db::run_migrations_through(&c, Some("0340_agent_pane")).unwrap();
    assert!(!ready(&c));
    c.execute("INSERT INTO msg_deliveries (id, via, target, state) VALUES (?1, 'owner', 't', 'pending')", [ID]).unwrap();
    let e = update(&c, ID, Writer::TypedFinish, TypedIn, None, "", &[]).unwrap_err();
    assert!(matches!(e, WriteError::NotReady), "{e:?}");
    assert!(e.to_string().starts_with("Messages can't be sent or received right now"), "{e}");
    assert!(ready(&conn()));
}

#[test]
fn update_binds_its_extra_assignments() {
    let c = conn();
    c.execute("INSERT INTO msg_deliveries (id, via, target, state) VALUES (?1, 'owner', 't', 'pending')", [ID]).unwrap();
    update(&c, ID, Writer::TypedFinish, TypedInBusy, None, "attempts = ?4, branch = ?5", &[&3i64, &"argv_scan"]).unwrap();
    let (a, b, d): (i64, String, i64) =
        c.query_row("SELECT attempts, branch, delivered FROM msg_deliveries WHERE id = ?1", [ID], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    assert_eq!((a, b.as_str(), d), (3, "argv_scan", 1));
    assert!(matches!(update(&c, "m_nosuchrow1", Writer::TypedFinish, TypedIn, None, "", &[]), Err(WriteError::NoRow)));
}

/// Test B: no writer outside the table. Every `INSERT INTO msg_deliveries`
/// and `UPDATE msg_deliveries` in the daemon's and the core's code (tests
/// and migrations aside) sits in a function the table names, or in one of
/// the metadata writers. A new writer fails here until it is listed.
#[test]
fn no_writer_of_msg_deliveries_is_outside_the_table() {
    // (file suffix, function): the rule's own update, Record, and metadata.
    const LISTED: &[(&str, &str)] = &[
        ("hire/deliveries/rule.rs", "update"),
        ("hire/deliveries.rs", "record"),
        ("postal/seen.rs", "insert_new"),
        // Metadata, outside the table (never state, owner or delivered).
        ("hire/deliveries.rs", "set_chatter_doc"),
        ("hire/deliveries.rs", "release_postal_msg_id"),
        ("hire/deliveries.rs", "set_turn"),
        ("postal/seen.rs", "complete"),
        ("postal/seen.rs", "set_landed_json"),
    ];
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut found = Vec::new();
    for krate in ["k2-core/src", "k2-daemon/src"] {
        let mut stack = vec![root.join(krate)];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let p = entry.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                let name = p.file_name().unwrap().to_string_lossy().to_string();
                if !name.ends_with(".rs") || name.ends_with("tests.rs") || name.ends_with("_tests.rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&p).unwrap();
                // The file's own test module is a test.
                let code = text.split("\n#[cfg(test)]\nmod ").next().unwrap_or("");
                let lines: Vec<&str> = code.lines().collect();
                for (i, l) in lines.iter().enumerate() {
                    let upper = l.to_ascii_uppercase();
                    if !(upper.contains("UPDATE MSG_DELIVERIES") || upper.contains("INSERT INTO MSG_DELIVERIES")) || l.trim_start().starts_with("//") {
                        continue;
                    }
                    let func = lines[..=i]
                        .iter()
                        .rev()
                        .find_map(|x| x.split("fn ").nth(1).filter(|_| x.contains("fn ") && !x.trim_start().starts_with("//")).map(|r| r.split(['(', '<']).next().unwrap_or("").trim().to_owned()))
                        .unwrap_or_default();
                    let rel = p.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
                    found.push((rel, func, i + 1));
                }
            }
        }
    }
    assert!(found.len() >= LISTED.len(), "the scan sees the writers: {found:?}");
    let outside: Vec<_> = found.iter().filter(|(file, func, _)| !LISTED.iter().any(|(suffix, f)| file.ends_with(suffix) && func == f)).collect();
    assert!(outside.is_empty(), "msg_deliveries writers outside the table (list them or move them onto rule::update): {outside:?}");
    for (suffix, f) in LISTED {
        assert!(found.iter().any(|(file, func, _)| file.ends_with(suffix) && func == f), "{suffix} {f} is listed but writes nothing");
    }
}

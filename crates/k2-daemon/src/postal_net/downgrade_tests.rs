//! The downgrade test: Postal messages that 0.47.7 holds, with their stored
//! files, survive a trip back to 0.47.6 (its guard commit leaves held and
//! unknown-state Postal rows alone) and are settled once when 0.47.7 comes
//! back.
//!
//! Three phases over one K2 home (`k2.db` and the stored files):
//! 1. [`fixture_0477`] (this build): the database migrated through 0359,
//!    with three received Postal messages, each mid-landing with its
//!    terminal try started and its stored file kept: **P1** held typed at a
//!    prompt (owner typed, no journal row), **P2** held by a pane
//!    (`held_in_pane`, owner pane), **P3** failed before it reached the
//!    pane (`failed_unsent`, owner pane).
//! 2. 0.47.6's boot over that home (its guard commit, with
//!    `downgrade_0477_tests.rs` added): nothing typed, no inbox item, every
//!    row and stored file left as it was.
//! 3. [`back_on_0477`] (this build): the next boot types nothing and puts
//!    each message in the inbox once; every row settled, every file gone.
//!
//! One test job runs the three in order over `K2_DOWNGRADE_HOME`. Run
//! on their own (no variable), each makes its own home: phase 3 then
//! checks 0.47.7 coming back from itself.

use std::path::{Path, PathBuf};
use std::time::Duration;

use k2_core::hire::deliveries::{self, rule::Writer};
use k2_core::msg_hold;
use k2_core::pane::commands;
use k2_core::postal::sdk::replay::{SeenEntry, SeenStore};
use k2_core::test_env::{EnvVar, TempHome};
use serde::{Deserialize, Serialize};

use super::*;
use crate::held_messages_tests::rig::Rig;

/// The K2 home the job's three phases share (the user home: K2's folder is
/// under it).
const HOME_VAR: &str = "K2_DOWNGRADE_HOME";
const FROM: &str = "alice::example.postal.bot";
const PANE: &str = "s-downgrade-pane";

/// What phase 1 made, for the later phases (`<home>/downgrade.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fixture {
    pub ws_id: String,
    pub ws_dir: String,
    /// `(delivery id, its text)`: P1, P2, P3.
    pub messages: Vec<(String, String)>,
}

/// The home: the job's, or a fresh temp one.
enum Home {
    Shared(PathBuf, #[allow(dead_code)] EnvVar),
    Temp(TempHome),
}

impl Home {
    fn get() -> Home {
        match std::env::var_os(HOME_VAR) {
            Some(p) => {
                let p = PathBuf::from(p);
                std::fs::create_dir_all(&p).expect("the shared home");
                let set = EnvVar::set("HOME", &p);
                std::fs::create_dir_all(k2_core::paths::k2_home()).expect("its K2 folder");
                Home::Shared(p, set)
            }
            None => Home::Temp(TempHome::new()),
        }
    }

    fn path(&self) -> &Path {
        match self {
            Home::Shared(p, _) => p,
            Home::Temp(t) => t.path(),
        }
    }
}

fn fixture_file(home: &Path) -> PathBuf {
    home.join("downgrade.json")
}

fn plan() -> Plan {
    Plan { targets: vec![Target::Terminal], wake: false, adjusted: Vec::new() }
}

/// A received message mid-landing: its row `pending` with its terminal try
/// started, and its stored file.
fn received(ws_id: &str, id: &str, msg_id: &str, text: &str) {
    db(|c| {
        let tx = c.unchecked_transaction().unwrap();
        let mut s = TxSeen::new(&tx, Pending { delivery_id: id.into(), target_workspace_id: ws_id.into(), target: "ops".into() });
        assert!(s.insert_new(&SeenEntry::new(FROM, msg_id, 1_800_000_000)).unwrap());
        tx.commit().unwrap();
        let l = Landed { plan: Some(plan()), terminal_started: true, ..Default::default() };
        seen::set_landed_json(c, id, &serde_json::to_string(&l).unwrap()).unwrap();
    });
    let i = Inbound {
        delivery_id: id.into(),
        message_id: msg_id.into(),
        workspace_id: ws_id.into(),
        to: "ops".into(),
        from: FROM.into(),
        badge: "badge-1".into(),
        content_type: "text/plain".into(),
        body_b64: Inbound::encode_body(text.as_bytes()),
        files: Vec::new(),
        held: false,
        plan: plan(),
        tries: 0,
        next_at: 0,
    };
    files::save_inbound(&i).unwrap();
}

/// `(state, owner, delivered)`, read raw.
fn row(id: &str) -> (Option<String>, Option<String>, bool) {
    db(|c| c.query_row("SELECT state, owner, delivered FROM msg_deliveries WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0))).unwrap())
}

/// Phase 1 into the current home (its database open on this thread).
fn make_fixture(home: &Path) -> Fixture {
    let ws_dir = home.join("ws");
    std::fs::create_dir_all(&ws_dir).unwrap();
    let ws_id = uuid::Uuid::new_v4().to_string();
    db(|c| {
        c.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)", rusqlite::params![ws_id, format!("held-{ws_id}"), ws_dir.to_string_lossy()])
            .unwrap();
        k2_core::pane::sessions::mint_claim_in(c, PANE, 1).unwrap();
        c.execute("UPDATE pane_sessions SET state = 'live', contract_version = 3, agent_ready_at = 1 WHERE session_id = ?1", [PANE]).unwrap();
    });
    let msgs = [
        ("m_dgrade0001", "01ARZ3NDEKTSV4RRFFQ69G5JC1", "P1 held at a prompt, text 7d1e"),
        ("m_dgrade0002", "01ARZ3NDEKTSV4RRFFQ69G5JC2", "P2 held by the pane, text 8e2f"),
        ("m_dgrade0003", "01ARZ3NDEKTSV4RRFFQ69G5JC3", "P3 failed before the pane, text 9f30"),
    ];
    for (id, msg_id, text) in msgs {
        received(&ws_id, id, msg_id, text);
    }
    let deliver = |id: &str, text: &str| k5_agent_link::Command::Deliver { delivery_id: id.into(), text: text.into(), source: k5_agent_link::DeliverySource::Msg };
    db(|c| {
        // P1: typed at a prompt, its Enter held; one text, one home: no journal row.
        deliveries::hold_at_prompt(c, msgs[0].0, Writer::Hold, Some("sess-typed"), msg_hold::HELD_AT_PROMPT, Some(1)).unwrap();
        // P2: queued to the pane.
        commands::queue_in(c, PANE, &deliver(msgs[1].0, msgs[1].2), 2).unwrap();
        // P3: queued, then failed before it was sent.
        let q = commands::queue_in(c, PANE, &deliver(msgs[2].0, msgs[2].2), 3).unwrap();
        commands::settle(c, commands::Target::Seq { session_id: PANE, seq: q.seq }, &commands::Move::to(k5_agent_link::DeliveryState::Failed).reason("the pane ended"), 4).unwrap();
    });
    assert_eq!(row(msgs[0].0), (Some("held_at_prompt".into()), Some("typed".into()), false));
    assert_eq!(row(msgs[1].0), (Some("held_in_pane".into()), Some("pane".into()), false));
    assert_eq!(row(msgs[2].0), (Some("failed_unsent".into()), Some("pane".into()), false));
    assert_eq!(files::inbound().len(), 3);
    let f = Fixture { ws_id, ws_dir: ws_dir.to_string_lossy().into_owned(), messages: msgs.iter().map(|(id, _, t)| (id.to_string(), t.to_string())).collect() };
    std::fs::write(fixture_file(home), serde_json::to_vec_pretty(&f).unwrap()).unwrap();
    f
}

/// Phase 1.
#[test]
fn fixture_0477() {
    let home = Home::get();
    let home_db = k2_core::db::open_home_database_for_test().expect("the home database");
    k2_core::db::with_scoped_handle(home_db, || {
        assert!(deliveries::rule::ready(&k2_core::db::shared().lock()), "0359 applied");
        make_fixture(home.path());
    });
}

/// Phase 3: 0.47.7's boot after 0.47.6 ran on the home.
#[test]
fn back_on_0477() {
    let home = Home::get();
    let home_db = k2_core::db::open_home_database_for_test().expect("the home database");
    k2_core::db::with_scoped_handle(home_db.clone(), || {
        let f: Fixture = match std::fs::read(fixture_file(home.path())) {
            Ok(bytes) => serde_json::from_slice(&bytes).expect("the fixture"),
            // Run on its own: 0.47.7 coming back from itself.
            Err(_) if matches!(home, Home::Temp(_)) => make_fixture(home.path()),
            Err(e) => panic!("{HOME_VAR} is set but has no fixture: {e}"),
        };
        let mut rig = Rig::start_in("claude", &format!("held-{}", f.ws_id), Some(PathBuf::from(&f.ws_dir)));
        rig.scene("idle");
        // The boot: the held messages restored (no journal rows), the pane
        // sessions dead, every stored file landed (on this thread).
        let rows = db(|c| k2_core::delivery_journal::pending(c).unwrap());
        crate::held_messages::restore(&home_db, rows);
        db(|c| commands::fail_open(c, PANE, commands::OpenRows::All).unwrap());
        for i in files::inbound() {
            notify(&i);
        }
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(rig.events(), Vec::new(), "nothing typed (each terminal try had started); the screen:\n{}", rig.screen());
        let items = k2_core::inbox::list_all(Path::new(&f.ws_dir));
        assert_eq!(items.len(), 3, "each message in the inbox once: {items:?}");
        for (id, text) in &f.messages {
            let l = landed_of(id).0;
            let item = l.inbox_id.as_deref().unwrap_or_else(|| panic!("{id}: no inbox item")).split('\u{1f}').next().unwrap().to_owned();
            let body = k2_core::inbox::read_by_id(Path::new(&f.ws_dir), &item).expect("the item");
            assert!(body.contains(text.as_str()), "{id}: {body}");
            let (state, _, delivered) = row(id);
            assert!(!delivered, "{id}: the inbox is never delivered");
            assert!(matches!(state.as_deref(), Some("failed" | "failed_unsent" | "landed")), "{id}: settled, got {state:?}");
        }
        let (p1, _, _) = row(&f.messages[0].0);
        assert_eq!(p1.as_deref(), Some("failed"));
        assert_eq!(db(|c| deliveries::get(c, &f.messages[0].0)).unwrap().reason.as_deref(), Some(msg_hold::MAY_ALREADY_BE_TYPED));
        assert!(files::inbound().is_empty(), "every stored file gone");
    });
}

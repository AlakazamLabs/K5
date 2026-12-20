//! N−1 of a doc's shared writer (tools/n1/n1.sh `layout-shared`), built against an earlier release,
//! which doesn't know one.
//!
//! - `read <dir>`: `<dir>/shared.redb` is a store this repo's `n1_shared_producer` wrote: `a.md`, at
//!   its writers cap, with the text of two people (`cy` and the one who is erased later) under one
//!   writer nobody owns (its id in `shared.writer`). The earlier release opens it and gives that
//!   writer to none of the people, guests and agents who come; blame names each of the two, and so does
//!   every change made under it (`shared.ids`), with its connection; they
//!   type, also inside a word under the shared writer; and the store is rewritten. Then on a copy,
//!   `erased.redb`, it erases one of the two. This repo's `n1_shared_after` reads both back.
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use k2_mpc_base::session::{
    AuditEvent, Config, ConnId, Host, JoinOptions, Participant, ParticipantKind, PurgeRequest,
    PurgeScope, Rights, Session, SessionManager, Stay, TextFilePack,
};
use k2_mpc_base::store::{DocKey, DocStore};

const MD: TextFilePack = TextFilePack::new("markdown", 1 << 20);
const ROOT: &str = TextFilePack::ROOT;
/// As the producer's.
const GONE: &str = "gone-5d2e8a";
const PSEUDONYM: &str = "anon-71";

struct H {
    now: AtomicU64,
}

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.now.fetch_add(1, Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

fn key() -> DocKey {
    DocKey {
        space: "ws".into(),
        path: "a.md".into(),
    }
}

fn open(dir: &Path, name: &str) -> (Arc<DocStore>, SessionManager, Arc<Session>) {
    let store = DocStore::open(dir.join(name))
        .unwrap_or_else(|e| panic!("row: {name} opens here: {e}"));
    let store = Arc::new(store);
    let host = Arc::new(H {
        now: AtomicU64::new(1_900_000_000_000),
    });
    let mut c = Config::default();
    c.reuse_person_writers = true;
    c.edit_rate_per_s = 1 << 30;
    c.edit_burst = 1 << 30;
    let m = SessionManager::new(store.clone(), host, c);
    let s = m
        .open(Arc::new(MD), &key(), None)
        .unwrap_or_else(|e| panic!("row: {name}: the doc opens here: {e}"));
    (store, m, s)
}

fn text(s: &Session, c: ConnId) -> String {
    s.read(c).unwrap().text_by_root[0].1.clone()
}

/// Who blame says wrote the line that holds `what`.
fn author(s: &Session, c: ConnId, what: &str) -> String {
    let b = s.blame(c, ROOT, None).unwrap();
    let l = b.lines.iter().find(|l| l.text.contains(what));
    l.unwrap_or_else(|| panic!("control: a line with {what:?}")).author.clone()
}

fn read(dir: &Path) {
    let shared = fs::read_to_string(dir.join("shared.writer")).unwrap();
    let shared: u64 = shared.trim().parse().unwrap();
    let (store, m, s) = open(dir, "shared.redb");
    let id = store.find(&key()).unwrap().expect("control: a.md is stored");
    assert!(
        store.clients_of(id).unwrap().iter().all(|(c, _)| *c != shared),
        "control: nobody owns it"
    );
    // everybody who may come, some with a device, on it at once and one after another
    let mut given = 0;
    for round in 0..3 {
        let mut here = Vec::new();
        for who in ["cy", GONE, "eve", "ada", "bob", "bot", "bot2", "guest"] {
            let kind = match who {
                "bot" | "bot2" => ParticipantKind::Agent,
                "guest" => ParticipantKind::App,
                _ => ParticipantKind::Person,
            };
            for dev in [false, true] {
                let p = Participant::new(who, who, "#123456", kind, "tab");
                let o = match dev {
                    true => JoinOptions::new().device(b"laptop"),
                    false => JoinOptions::new(),
                };
                let j = s.join_with(p, Stay::Held, &o).unwrap();
                assert_ne!(
                    j.client, shared,
                    "row: the shared writer is given to nobody ({who}, round {round})"
                );
                given += 1;
                let t = text(&s, j.conn);
                // a line that doesn't name the one to be erased
                let line = if who == GONE { "him" } else { who };
                s.replace_text(j.conn, ROOT, &format!("{line} prev\n{t}"))
                    .unwrap_or_else(|e| panic!("row: {who}'s edit lands: {e}"));
                here.push(j.conn);
            }
        }
        for c in here {
            s.leave(c).unwrap();
        }
    }
    let cy = Participant::new("cy", "cy", "#123456", ParticipantKind::Person, "tab");
    let c = s.join(cy, Stay::Held).unwrap().conn;
    // the changes made under it, as a tab that comes back asks for them: each with its author and the
    // id of the connection that made it, though this release knows no shared writer
    let ids = fs::read_to_string(dir.join("shared.ids")).unwrap();
    let mut ids = ids.lines();
    let from: u64 = ids.next().unwrap().parse().unwrap();
    let want: Vec<String> = ids.map(str::to_owned).collect();
    let evs = s.events_since(c, from).expect("row: what was made since");
    let got: Vec<String> = evs
        .iter()
        .take(want.len())
        .map(|e| format!("{} {} {}", e.version, e.client, e.pid))
        .collect();
    assert_eq!(want.len(), 3, "control: three changes under the shared writer");
    assert_eq!(got, want, "row: who made each change under the shared writer");
    assert_eq!(author(&s, c, "cy one"), "cy", "row: blame names cy");
    assert_eq!(author(&s, c, "apple pear"), GONE, "row: and the other");
    // inside her own word, typed under the shared writer
    let t = text(&s, c).replace("cy one", "cy ones");
    s.replace_text(c, ROOT, &t).unwrap();
    assert_eq!(author(&s, c, "cy ones"), "cy", "row: her word");
    let owners = store.clients_of(id).unwrap();
    assert!(
        owners.iter().all(|(c, _)| *c != shared),
        "row: nobody owns the shared writer after it all"
    );
    drop(s);
    m.release().unwrap();
    drop(m);
    store.rewrite_file().expect("row: the store is rewritten here");
    drop(store);

    fs::copy(dir.join("shared.redb"), dir.join("erased.redb")).unwrap();
    let (store, m, s) = open(dir, "erased.redb");
    let own = Participant::new("own", "own", "#123456", ParticipantKind::Person, "tab");
    let c = s.join(own, Stay::Held).unwrap().conn;
    let who = PurgeScope::Participant {
        pid: GONE.into(),
        pseudonym: PSEUDONYM.into(),
    };
    s.purge(c, PurgeRequest::new(who)).expect("row: he is erased here");
    assert_eq!(author(&s, c, "apple pear"), PSEUDONYM, "row: his text under the shared writer");
    assert_eq!(author(&s, c, "cy ones"), "cy", "row: hers is untouched");
    drop(s);
    m.release().unwrap();
    drop(store);
    println!("N1-SHARED the earlier release gave {given} connections a writer, never {shared}; blame and an erasure name the right people");
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = Path::new(args.get(2).expect("usage: read <dir>"));
    match args.get(1).map(String::as_str) {
        Some("read") => read(dir),
        _ => panic!("usage: read <dir>"),
    }
}

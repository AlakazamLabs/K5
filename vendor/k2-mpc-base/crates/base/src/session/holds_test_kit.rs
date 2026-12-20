//! The holds index rows' shared fixture (`holds.rs`, v0.29.1): a manager over a store and a
//! blob store, a host with a settable clock and rights, docs of each tier, participants, and a
//! fold of the index's events (what a subscriber holds), the Rust twin of the client's
//! `applyHolds` (`client/src/holds.ts`). Test builds only.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

use super::*;
use crate::blob::{BlobConfig, BlobStore};
use crate::store::{DocKey, DocStore};

pub(crate) struct H {
    pub now: AtomicU64,
    pub rights: Mutex<HashMap<String, Rights>>,
}

impl Host for H {
    fn rights(&self, who: &Participant, _: &DocKey) -> Rights {
        self.rights
            .lock()
            .unwrap()
            .get(&who.pid)
            .copied()
            .unwrap_or(Rights::full())
    }
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

pub(crate) const MD: TextFilePack = TextFilePack::new("markdown", 1 << 20);

pub(crate) struct Fx {
    pub dir: std::path::PathBuf,
    pub host: Arc<H>,
    pub mgr: SessionManager,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// A manager with `edit` applied to its config (fast edits, the defaults otherwise).
pub(crate) fn fx_with(tag: &str, edit: impl FnOnce(&mut Config)) -> Fx {
    let dir = std::env::temp_dir().join(format!("k2mb-holds-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let host = Arc::new(H {
        now: AtomicU64::new(1_000_000),
        rights: Mutex::new(HashMap::new()),
    });
    let h = host.clone();
    let blobs = BlobStore::open(
        store.clone(),
        dir.join("blobs"),
        BlobConfig::default(),
        Arc::new(move || h.now.load(Ordering::SeqCst)),
    )
    .unwrap();
    let mut c = Config {
        edit_burst: 100_000,
        edit_rate_per_s: 100_000,
        history_tick_ms: 0,
        ..Config::default()
    };
    edit(&mut c);
    let mgr = SessionManager::new(store, host.clone(), c).with_blob_store(Arc::new(blobs));
    Fx { dir, host, mgr }
}

pub(crate) fn fx(tag: &str) -> Fx {
    fx_with(tag, |_| {})
}

pub(crate) fn key(space: &str, path: &str) -> DocKey {
    DocKey {
        space: space.into(),
        path: path.into(),
    }
}

pub(crate) fn agent(pid: &str) -> Participant {
    Participant::new(
        pid,
        pid.to_uppercase(),
        "#7c3aed",
        ParticipantKind::Agent,
        "cli",
    )
}

/// A helper of agent `of` (a sidecar or a subagent).
pub(crate) fn helper(pid: &str, of: &str) -> Participant {
    agent(pid).part_of(of)
}

pub(crate) fn person(pid: &str) -> Participant {
    Participant::new(
        pid,
        pid.to_uppercase(),
        "#0ea5e9",
        ParticipantKind::Person,
        "tab",
    )
}

/// One loaded doc of any tier.
#[derive(Clone)]
pub(crate) enum Doc {
    Text(Arc<Session>),
    Grid(Arc<Session>),
    Blob(Arc<BlobSession>),
}

impl Doc {
    pub fn join(&self, p: Participant, stay: Stay) -> ConnId {
        match self {
            Doc::Text(s) | Doc::Grid(s) => s.join(p, stay).unwrap().conn,
            Doc::Blob(b) => b.join(p, stay).unwrap().conn,
        }
    }

    pub fn join_shared(&self, p: Participant, stay: Stay) -> ConnId {
        match self {
            Doc::Text(s) | Doc::Grid(s) => s.join_shared(p, stay).unwrap().conn,
            Doc::Blob(b) => b.join_shared(p, stay).unwrap().conn,
        }
    }

    pub fn leave(&self, c: ConnId) {
        match self {
            Doc::Text(s) | Doc::Grid(s) => {
                s.leave(c).unwrap();
            }
            Doc::Blob(b) => {
                b.leave(c).unwrap();
            }
        }
    }

    pub fn touch(&self, c: ConnId) {
        match self {
            Doc::Text(s) | Doc::Grid(s) => s.touch(c).unwrap(),
            Doc::Blob(b) => b.touch(c).unwrap(),
        }
    }

    /// An edit: a text line appended; a grid cell set through the grid's own verb at a base
    /// (`cell set --base`: a text verb such as `insert --line` is refused on a grid, and an agent
    /// writes a grid only at a base); a tier-0 lease taken. Whether it went in (a watcher, or a
    /// lease someone else holds, is refused).
    pub fn edit(&self, c: ConnId, n: usize) -> bool {
        match self {
            Doc::Text(s) => s
                .edit_with(c, TextFilePack::ROOT, |t| {
                    Ok::<_, ()>(format!("{t}line {n}\n"))
                })
                .is_ok(),
            Doc::Grid(s) => {
                // an agent writes a grid at a base (`MPC-E801` needs_base otherwise): read, then set
                let Ok(read) = s.read(c) else {
                    return false;
                };
                let (v, base) = (format!("v{n}"), read.version.to_string());
                let argv = [
                    "cell",
                    "set",
                    "--row",
                    "#1",
                    "--col",
                    "c1",
                    "--value",
                    v.as_str(),
                    "--base",
                    base.as_str(),
                ];
                let argv: Vec<String> = argv.iter().map(|a| (*a).to_owned()).collect();
                let out = s.run_tool(c, crate::table::ROWS, &argv, b"");
                matches!(out, Ok(o) if o.exit == 0)
            }
            Doc::Blob(b) => b.acquire_lease(c, None).is_ok(),
        }
    }

    /// A grid doc: a `cell set` with no base, as an agent mustn't write. Its refusal's id and
    /// exit (`None`: it wasn't refused, or this isn't a grid).
    pub fn cell_set_without_base(&self, c: ConnId) -> Option<(&'static str, u8)> {
        let Doc::Grid(s) = self else {
            return None;
        };
        let argv = [
            "cell", "set", "--row", "#1", "--col", "c1", "--value", "nobase",
        ];
        let argv: Vec<String> = argv.iter().map(|a| (*a).to_owned()).collect();
        match s.run_tool(c, crate::table::ROWS, &argv, b"") {
            Ok(o) => o.refusal.map(|r| (r.id(), r.exit())),
            Err(e) => {
                let r = e.report();
                Some((r.id(), r.exit()))
            }
        }
    }

    /// A claim: on line 1 of a text doc; nothing on the other tiers (they claim otherwise).
    pub fn claim(&self, c: ConnId) -> bool {
        match self {
            Doc::Text(s) => s
                .claim(
                    c,
                    LineRange {
                        root: TextFilePack::ROOT.into(),
                        first: 1,
                        last: 1,
                    },
                    None,
                    None,
                    false,
                )
                .is_ok(),
            _ => false,
        }
    }

    pub fn set_doing(&self, c: ConnId, d: Option<&str>) -> Result<Option<String>, SessionError> {
        match self {
            Doc::Text(s) | Doc::Grid(s) => s.set_doing(c, d),
            Doc::Blob(b) => b.set_doing(c, d),
        }
    }

    pub fn roster(&self, c: ConnId) -> Vec<RosterEntry> {
        match self {
            Doc::Text(s) | Doc::Grid(s) => s.roster(c).unwrap(),
            Doc::Blob(b) => b.roster(c).unwrap(),
        }
    }

    pub fn key(&self) -> DocKey {
        match self {
            Doc::Text(s) | Doc::Grid(s) => s.key().unwrap(),
            Doc::Blob(b) => b.key().unwrap(),
        }
    }

    pub fn tier(&self) -> HoldTier {
        match self {
            Doc::Text(_) => HoldTier::Text,
            Doc::Grid(_) => HoldTier::Keyed,
            Doc::Blob(_) => HoldTier::Blob,
        }
    }
}

impl Fx {
    pub fn advance(&self, ms: u64) {
        self.host.now.fetch_add(ms, Ordering::SeqCst);
    }

    pub fn now(&self) -> u64 {
        self.host.now.load(Ordering::SeqCst)
    }

    pub fn text(&self, space: &str, path: &str) -> Doc {
        let k = key(space, path);
        Doc::Text(
            self.mgr
                .open(Arc::new(MD), &k, Some(b"# Plan\n\none\ntwo\n"))
                .unwrap(),
        )
    }

    pub fn grid(&self, space: &str, path: &str) -> Doc {
        let k = key(space, path);
        Doc::Grid(
            self.mgr
                .open(
                    Arc::new(super::grid_pack::GridLite),
                    &k,
                    Some(b"a,b\n1,2\n"),
                )
                .unwrap(),
        )
    }

    pub fn blob(&self, space: &str, path: &str) -> Doc {
        let k = key(space, path);
        let mut src: &[u8] = b"%PDF-1.4 any bytes";
        Doc::Blob(
            self.mgr
                .open_blob(Arc::new(AnyFile), &k, Some(&mut src))
                .unwrap(),
        )
    }

    /// Doc `i` of a mixed set: text, keyed and tier 0 in turn.
    pub fn mixed(&self, space: &str, i: usize) -> Doc {
        match i % 3 {
            0 => self.text(space, &format!("t{i}.md")),
            1 => self.grid(space, &format!("g{i}.csv")),
            _ => self.blob(space, &format!("b{i}.pdf")),
        }
    }

    /// The index now (every row).
    pub fn rows(&self) -> Vec<HoldRow> {
        self.mgr.holds(&HoldsFilter::all()).rows
    }

    /// Every row of `pid`, in the index now.
    pub fn rows_of(&self, pid: &str) -> Vec<HoldRow> {
        self.rows().into_iter().filter(|r| r.pid == pid).collect()
    }

    /// The host's flush (rosters and the holds index).
    pub fn flush(&self) {
        self.mgr.flush_rosters();
    }
}

/// What a receiver holds now, without waiting.
pub(crate) fn drain(rx: &Receiver<HoldsEvent>) -> Vec<HoldsEvent> {
    let mut v = Vec::new();
    while let Ok(e) = rx.try_recv() {
        v.push(e);
    }
    v
}

/// A subscriber's table: the rows by (space, path, pid), and the last number it saw.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Table {
    pub seq: u64,
    pub rows: BTreeMap<(String, String, String), HoldRow>,
}

fn id(k: &DocKey, pid: &str) -> (String, String, String) {
    (k.space.clone(), k.path.clone(), pid.to_owned())
}

impl Table {
    /// Apply one event, as `applyHolds` does (`client/src/holds.ts`).
    pub fn apply(&mut self, e: &HoldsEvent) {
        match e {
            HoldsEvent::Snapshot { seq, rows } => {
                self.rows = rows
                    .iter()
                    .map(|r| (id(&r.key, &r.pid), r.clone()))
                    .collect();
                self.seq = *seq;
            }
            HoldsEvent::Opened { row, .. } => {
                self.rows.insert(id(&row.key, &row.pid), row.clone());
            }
            HoldsEvent::Changed {
                key, pid, patch, ..
            } => {
                if let Some(r) = self.rows.get_mut(&id(key, pid)) {
                    patch.apply(r);
                }
            }
            HoldsEvent::Left { key, pid, .. } => {
                self.rows.remove(&id(key, pid));
            }
            HoldsEvent::Ended { ended, .. } => {
                for e in ended {
                    for k in &e.keys {
                        self.rows.remove(&id(k, &e.pid));
                    }
                }
            }
            HoldsEvent::Moved { from, to, .. } => {
                let moved: Vec<_> = self
                    .rows
                    .iter()
                    .filter(|((s, p, _), _)| *s == from.space && *p == from.path)
                    .map(|(k, _)| k.clone())
                    .collect();
                for k in moved {
                    let mut r = self.rows.remove(&k).expect("listed");
                    r.key = to.clone();
                    self.rows.insert(id(to, &r.pid), r);
                }
            }
            HoldsEvent::Closed { key, .. } => {
                self.rows
                    .retain(|(s, p, _), _| !(*s == key.space && *p == key.path));
            }
        }
        self.seq = e.seq();
    }

    /// The rows, sorted by space, path and pid (as a snapshot sorts them).
    pub fn sorted(&self) -> Vec<HoldRow> {
        self.rows.values().cloned().collect()
    }
}

/// A deterministic generator for the random rows (no dependency): xorshift64*.
pub(crate) struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// `r` without its times of activity: what the index and a fold read at once agree on (the
/// index sends the latest call to [`Config::activity_step_ms`], and the latest edit with it).
pub(crate) fn sans_times(r: &HoldRow) -> HoldRow {
    let mut r = r.clone();
    r.last_active_ms = 0;
    r.last_edit_ms = None;
    r
}

/// The rows without their times of activity.
pub(crate) fn sans_all(rows: &[HoldRow]) -> Vec<HoldRow> {
    rows.iter().map(sans_times).collect()
}

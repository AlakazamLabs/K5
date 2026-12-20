//! Memory of a large structure index, counted with a global allocator: 100,000 generated nodes
//! (the kit's default cap) through a pack's draft, the index job that records it, a worker's
//! result taken off the wire, and a read of the stored index. Prints one `MEASURE` line per
//! figure.
//!
//! - `index_memory_per_node`: the bound, on the drawing shape. It counts bytes, so it doesn't
//!   depend on the machine or its load.
//! - `measure_index_memory` (ignored; `--ignored --nocapture`): every shape, with the allocation
//!   sizes that hold the most at each peak.

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Read;
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use k2_mpc_base::blob::{BlobConfig, BlobStore};
use k2_mpc_base::differential::under_env_index_mutant;
use k2_mpc_base::index::{
    Digest, DraftNode, IndexDraft, IndexLimits, IndexOutcome, IndexRefused, IndexSpec, IndexStatus,
    IndexVerbs, NodeRect,
};
use k2_mpc_base::session::{
    AuditEvent, BlobPack, Config, Host, Participant, Rights, SessionManager,
};
use k2_mpc_base::store::{DocKey, DocStore};

/// Allocations by exact size up to this; larger ones count together.
const SIZES: usize = 1024;
#[allow(clippy::declare_interior_mutable_const)]
const ZERO: AtomicIsize = AtomicIsize::new(0);
static LIVE: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicIsize = AtomicIsize::new(0);
static ROUNDED: AtomicIsize = AtomicIsize::new(0);
static BY_SIZE: [AtomicIsize; SIZES + 1] = [ZERO; SIZES + 1];
static AT_PEAK: [AtomicIsize; SIZES + 1] = [ZERO; SIZES + 1];
static ROUNDED_AT_PEAK: AtomicIsize = AtomicIsize::new(0);
static SNAPPED: AtomicIsize = AtomicIsize::new(0);

struct Counting;

/// What glibc takes for `n` bytes: 8 of header, rounded up to 16, at least 32.
fn rounded(n: usize) -> isize {
    ((n + 8 + 15) & !15).max(32) as isize
}

fn count(n: usize, by: isize) {
    BY_SIZE[n.min(SIZES)].fetch_add(by * n as isize, Ordering::SeqCst);
    ROUNDED.fetch_add(by * rounded(n), Ordering::SeqCst);
    let now = LIVE.fetch_add(by * n as isize, Ordering::SeqCst) + by * n as isize;
    if now > PEAK.fetch_max(now, Ordering::SeqCst)
        && now > SNAPPED.load(Ordering::SeqCst) + (1 << 20)
    {
        SNAPPED.store(now, Ordering::SeqCst);
        ROUNDED_AT_PEAK.store(ROUNDED.load(Ordering::SeqCst), Ordering::SeqCst);
        for (to, from) in AT_PEAK.iter().zip(&BY_SIZE) {
            to.store(from.load(Ordering::SeqCst), Ordering::SeqCst);
        }
    }
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = System.alloc(l);
        if !p.is_null() {
            count(l.size(), 1);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        System.dealloc(p, l);
        count(l.size(), -1);
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        let q = System.realloc(p, l, n);
        if !q.is_null() {
            count(l.size(), -1);
            count(n, 1);
        }
        q
    }
}

#[global_allocator]
static A: Counting = Counting;

/// The allocator counts the whole process.
static LOCK: Mutex<()> = Mutex::new(());

struct Phase {
    live: isize,
    rounded: isize,
    by: Vec<isize>,
}

fn begin() -> Phase {
    let live = LIVE.load(Ordering::SeqCst);
    PEAK.store(live, Ordering::SeqCst);
    SNAPPED.store(live, Ordering::SeqCst);
    Phase {
        live,
        rounded: ROUNDED.load(Ordering::SeqCst),
        by: BY_SIZE.iter().map(|a| a.load(Ordering::SeqCst)).collect(),
    }
}

impl Phase {
    /// The peak and what is held now, per node, and the sizes that hold the most at the peak.
    fn end(&self, shape: &str, what: &str) -> f64 {
        let n = NODES as f64;
        let peak = (PEAK.load(Ordering::SeqCst) - self.live) as f64 / n;
        let held = (LIVE.load(Ordering::SeqCst) - self.live) as f64 / n;
        let real = (ROUNDED_AT_PEAK.load(Ordering::SeqCst) - self.rounded) as f64 / n;
        let mut top: Vec<(usize, isize)> = AT_PEAK
            .iter()
            .zip(&self.by)
            .map(|(a, b)| a.load(Ordering::SeqCst) - b)
            .enumerate()
            .collect();
        top.sort_by_key(|(_, b)| -b);
        let top: Vec<String> = top[..9]
            .iter()
            .map(|(s, b)| {
                let s = if *s == SIZES {
                    ">=1024".into()
                } else {
                    s.to_string()
                };
                format!("{s}:{:.0}", *b as f64 / n)
            })
            .collect();
        println!(
            "MEASURE {shape:8} {what:22} peak {peak:6.0} B/node (with malloc's rounding {real:6.0}), \
             held {held:6.0}; at the peak, by allocation size: {}",
            top.join(" ")
        );
        peak
    }
}

const NODES: usize = 100_000;
static VERBS: IndexVerbs =
    IndexVerbs::new("part list", "part show", "part diff", "part blame", None);

/// `NODES` nodes of a drawing's shape: `bare` (no attribute), `drawing` (what a drawing
/// reader keeps per entity: four or five attributes and a weak ID), `wide` (twelve).
fn draft(shape: &str) -> IndexDraft {
    let mut d = IndexDraft::new("mem-1");
    d.nodes.reserve_exact(NODES);
    d.nodes
        .push(DraftNode::new("drawing", "root", Digest::of(b"root")));
    for i in 1..NODES {
        let mut n = DraftNode::new("line", "LINE", Digest::of(&i.to_le_bytes()));
        n.key = Some(format!("@h:{:X}", 0x1000 + i));
        n.parent = Some(0);
        n.content = Some(Digest::of(&(i * 7).to_le_bytes()));
        let x = i as i64 * 1000;
        n.bounds = Some(NodeRect {
            left: x,
            top: x,
            right: x + 500,
            bottom: x + 250,
        });
        if shape != "bare" {
            let a = &mut n.attrs;
            a.insert("layer".into(), format!("A-WALL-{:02}", i % 40));
            a.insert("layer_key".into(), format!("@h:{:X}", 0x20 + i % 40));
            a.insert("geom".into(), format!("{:016x}", i * 0x9E37_79B9));
            a.insert(
                "bbox".into(),
                format!("{i}.125,{i}.25,{}.5,{}.75", i + 1, i + 2),
            );
            if i % 2 == 0 {
                a.insert("color".into(), (i % 255).to_string());
            }
            n.weak
                .insert("rec".into(), format!("{:016x}", i * 0x5851_F42D));
        }
        if shape == "wide" {
            for k in 0..7 {
                n.attrs.insert(format!("field_{k}"), format!("{}", i + k));
            }
        }
        d.nodes.push(n);
    }
    d
}

struct MemPack(&'static str);

impl BlobPack for MemPack {
    fn index_spec(&self) -> Option<IndexSpec> {
        Some(IndexSpec::new("mem", 1, &VERBS))
    }
    fn index(
        &self,
        _src: &mut dyn Read,
        _size: u64,
        _limits: &IndexLimits,
    ) -> Result<IndexDraft, IndexRefused> {
        Ok(draft(self.0))
    }
}

struct AnyHost;
impl Host for AnyHost {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full()
    }
    fn now_ms(&self) -> u64 {
        1_000
    }
    fn on_event(&self, _: &AuditEvent) {}
}

/// Bytes per node at the peak of each step.
struct Peaks {
    draft: f64,
    job: f64,
    wire_job: f64,
    read: f64,
}

fn measure(shape: &'static str) -> Peaks {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2mb-ixmem-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(dir.join("ws")).unwrap();
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let blobs = BlobStore::open(
        store.clone(),
        dir.join("blobs"),
        BlobConfig::default(),
        Arc::new(|| 1_000),
    )
    .unwrap();
    let mgr = SessionManager::new(store, Arc::new(AnyHost), Config::default())
        .with_blob_store(Arc::new(blobs));
    let open = |name: &str| {
        let key = DocKey {
            space: "ws".into(),
            path: name.into(),
        };
        mgr.open_blob(Arc::new(MemPack(shape)), &key, Some(&mut name.as_bytes()))
            .unwrap()
    };

    let p = begin();
    let d = draft(shape);
    let draft_peak = p.end(shape, "the draft alone");
    let limits = IndexLimits::new(NODES as u32, 64, 256 << 20, 64 << 10);
    let out = IndexOutcome::Draft(d);
    let p = begin();
    let wire = out.to_wire(&limits).unwrap();
    p.end(shape, "a worker's to_wire");
    drop(out);
    println!(
        "MEASURE {shape:8} wire bytes per node {}",
        wire.len() / NODES
    );

    let s = open("a.mem");
    let job = s.index_job(None).unwrap().unwrap();
    let p = begin();
    let status = under_env_index_mutant(|| job.run()).unwrap();
    assert!(
        matches!(status, IndexStatus::Ready { nodes, .. } if nodes as usize == NODES),
        "setup: every node is indexed: {status:?}"
    );
    let job_peak = p.end(shape, "the job, in process");
    let p = begin();
    let v = s.index_view(None).unwrap();
    let read = p.end(shape, "a read of the index");
    assert_eq!(v.nodes.len(), NODES);
    drop(v);

    let s = open("b.mem");
    let mut job = s.index_job(None).unwrap().unwrap();
    let (input, _) = job.open().unwrap();
    let p = begin();
    job.commit_wire(input, &wire).unwrap();
    let wire_job = p.end(shape, "the job, off the wire");
    drop(mgr);
    let _ = std::fs::remove_dir_all(&dir);
    Peaks {
        draft: draft_peak,
        job: job_peak,
        wire_job,
        read,
    }
}

/// The most bytes per node each step may hold at once, on the drawing shape: what it takes
/// today and a tenth over. A step over its bound holds something it didn't before (a second copy
/// of the draft, a wider node): find it, or raise the bound with the reason.
const BOUND: Peaks = Peaks {
    draft: 670.0,
    job: 1_200.0,
    wire_job: 1_200.0,
    read: 3_200.0,
};

/// index_memory_per_node: 100,000 nodes of a drawing take no more memory per node than
/// [`BOUND`], in a pack's draft, in the job that records it (in process and off the wire) and
/// in a read.
/// Plant: `draft-copied` (`MPC_INDEX_MUTANT`).
#[test]
fn index_memory_per_node() {
    let _l = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let p = measure("drawing");
    let over: Vec<String> = [
        ("the draft", p.draft, BOUND.draft),
        ("the job", p.job, BOUND.job),
        ("the job off the wire", p.wire_job, BOUND.wire_job),
        ("a read", p.read, BOUND.read),
    ]
    .iter()
    .filter(|(_, got, most)| got > most || *got < most / 4.0)
    .map(|(what, got, most)| format!("{what}: {got:.0} B/node, the bound is {most:.0}"))
    .collect();
    assert!(
        over.is_empty(),
        "index_memory_per_node: within the bound (and over a quarter of it: the count ran): {over:?}"
    );
}

#[test]
#[ignore = "a measurement: run by tools/tests/grid.sh (release, --nocapture)"]
fn measure_index_memory() {
    let _l = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    println!(
        "MEASURE sizes: DraftNode {}, IndexNode {}",
        std::mem::size_of::<DraftNode>(),
        std::mem::size_of::<k2_mpc_base::index::IndexNode>()
    );
    for shape in ["bare", "drawing", "wide"] {
        measure(shape);
    }
}

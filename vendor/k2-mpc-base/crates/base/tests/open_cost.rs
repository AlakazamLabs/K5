//! What opening a small file costs, with one doc open and with a thousand. An open looks whether
//! another doc has the file (`session/open_files.rs`): a few looks at the disk, the same number
//! however many docs are open. Run it on a commit before that and on this one, release, alone on
//! its machine; public API only, so the file builds on both:
//!
//! ```sh
//! cargo test --release -p k2-mpc-base --test open_cost -- --ignored --nocapture
//! ```
//!
//! `MPC_OPEN_COST_DIR` puts the files in another folder (a network one, say); the store stays in
//! the temp folder. The store doesn't wait for the disk, so what is left is the open's own work.
//! One `OPEN-COST` line for each number of docs open: a file's first open (its doc is made) and
//! the open of one whose doc is stored, each the 50th and 95th percentile in microseconds, and
//! beside them one look at the file alone (`file_identity`), the unit the open's looks come in.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use k2_mpc_base::session::{
    file_identity, AuditEvent, Config, Host, Participant, Rights, SessionManager, TextFilePack,
};
use k2_mpc_base::store::{DocKey, DocStore};

struct H(AtomicU64);

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full()
    }
    fn now_ms(&self) -> u64 {
        self.0.fetch_add(1, Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

const ROUNDS: usize = 300;

fn key(name: &str) -> DocKey {
    DocKey {
        space: "ws".into(),
        path: name.into(),
    }
}

/// The 50th and 95th percentile of `t`, in microseconds.
fn p50_p95(mut t: Vec<f64>) -> String {
    t.sort_by(f64::total_cmp);
    format!("{:.1}/{:.1}", t[t.len() / 2], t[t.len() * 95 / 100])
}

fn timed<T>(f: impl FnOnce() -> T) -> (f64, T) {
    let t = Instant::now();
    let out = f();
    (t.elapsed().as_secs_f64() * 1e6, out)
}

fn measure(dir: &Path, ws: &Path, open: usize) {
    let store = Arc::new(DocStore::open(dir.join(format!("docs-{open}.redb"))).unwrap());
    store.unsynced_for_tests();
    let host = Arc::new(H(AtomicU64::new(1_000_000)));
    let mgr = SessionManager::new(store, host, Config::default());
    let pack = Arc::new(TextFilePack::new("markdown", 1 << 20));
    let file = |name: &str| -> PathBuf {
        let p = ws.join(name);
        std::fs::write(&p, "a small file\nof two lines\n").unwrap();
        p
    };
    let get = |name: &str, p: &Path| mgr.open_file(pack.clone(), &key(name), p, ws).unwrap();
    let held: Vec<_> = (0..open)
        .map(|n| {
            let name = format!("held-{open}-{n}.md");
            get(&name, &file(&name))
        })
        .collect();
    let (mut first, mut again, mut look) = (Vec::new(), Vec::new(), Vec::new());
    for n in 0..ROUNDS {
        let name = format!("timed-{open}-{n}.md");
        let p = file(&name);
        let (t, id) = timed(|| file_identity(&p).unwrap());
        look.push(t);
        assert!(id.is_some(), "control: the file system gives identities");
        let (t, s) = timed(|| get(&name, &p));
        first.push(t);
        drop(s);
        mgr.close(&key(&name), "measured").unwrap();
        let (t, s) = timed(|| get(&name, &p));
        again.push(t);
        drop(s);
        mgr.close(&key(&name), "measured").unwrap();
    }
    assert_eq!(mgr.loaded_keys().len(), open, "control: the docs held open");
    println!(
        "OPEN-COST open={open} rounds={ROUNDS} first_open_us={} stored_open_us={} one_look_us={}",
        p50_p95(first),
        p50_p95(again),
        p50_p95(look)
    );
    drop(held);
    mgr.release().unwrap();
}

#[test]
#[ignore = "a measurement: tools/perf/measure.sh runs it (release, on a node); the measures part once, small: tools/tests/full.sh"]
fn an_open_with_one_and_with_a_thousand_docs_open() {
    let id = std::process::id();
    let dir = std::env::temp_dir().join(format!("k2mb-open-cost-{id}"));
    let files = match std::env::var_os("MPC_OPEN_COST_DIR") {
        Some(d) => PathBuf::from(d).join(format!("k2mb-open-cost-{id}")),
        None => dir.join("ws"),
    };
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(&files).unwrap();
    let ws = std::fs::canonicalize(&files).unwrap();
    for open in [
        1,
        if k2_mpc_base::differential::small() {
            20
        } else {
            1_000
        },
    ] {
        measure(&dir, &ws, open);
    }
    let _ = std::fs::remove_dir_all(&files);
    let _ = std::fs::remove_dir_all(&dir);
}

//! The pack under the kit's disk sync, on a real temp folder: an app's save of a sidecar while an
//! agent writes through the kit. The kit elects each save's base from the doc's stored versions
//! (k2-mpc-base, `docs/SESSIONS.md`, "A save over the kit's write"); the host hands the pack no
//! facts, and a restart changes nothing. Run by `tests/kit_disk.rs` and, under the planted bugs,
//! by `tests/mutants.rs`. A row returns `Err` naming what it found.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use k2_mpc_base::blob::{BlobConfig, BlobStore};
use k2_mpc_base::session::{
    AuditEvent, BlobSession, Config, ConnId, DiskCheck, Host, Participant, ParticipantKind, Rights,
    SessionManager, Stay,
};
use k2_mpc_base::store::{DocKey, DocStore};
use k2_mpc_xmp::model::Model;
use k2_mpc_xmp::pack::XmpPack;
use k2_mpc_xmp::xmp::{Change, Limits, NewValue, Packet, NS_CRS};

use super::{sidecar, Opts, P};

struct TestHost {
    rights: Mutex<HashMap<String, Rights>>,
}

impl Host for TestHost {
    fn rights(&self, who: &Participant, _key: &DocKey) -> Rights {
        self.rights
            .lock()
            .unwrap()
            .get(&who.pid)
            .copied()
            .unwrap_or(Rights::none())
    }
    fn now_ms(&self) -> u64 {
        1_000_000
    }
    fn on_event(&self, _ev: &AuditEvent) {}
}

/// A temp folder (removed when dropped) and the kit on it: its store, its blobs and the session
/// manager, opened again by [`Fx::restart`].
pub struct Fx {
    dir: PathBuf,
    pub ws: PathBuf,
    host: Arc<TestHost>,
    mgr: Option<SessionManager>,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn manager(dir: &Path, host: &Arc<TestHost>) -> SessionManager {
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let blobs = Arc::new(
        BlobStore::open(
            store.clone(),
            dir.join("blobs"),
            BlobConfig::default(),
            Arc::new(|| 1_000_000),
        )
        .unwrap(),
    );
    SessionManager::new(store, host.clone(), Config::default()).with_blob_store(blobs)
}

pub fn fx(tag: &str) -> Fx {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2xmp-disk-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&dir);
    let ws = dir.join("ws");
    fs::create_dir_all(&ws).unwrap();
    let ws = fs::canonicalize(ws).unwrap();
    let host = Arc::new(TestHost {
        rights: Mutex::new(HashMap::new()),
    });
    host.rights
        .lock()
        .unwrap()
        .insert("bot".into(), Rights::editor());
    let mgr = Some(manager(&dir, &host));
    Fx { dir, ws, host, mgr }
}

pub const NAME: &str = "IMG_0001.xmp";

impl Fx {
    pub fn path(&self) -> PathBuf {
        self.ws.join(NAME)
    }

    /// The host restarts: every session goes, and the store and the blobs open again. Nothing
    /// of the pack's survives (a new [`XmpPack`] each time a doc is opened).
    pub fn restart(&mut self) {
        let old = self.mgr.take().expect("a kit");
        old.release().unwrap();
        drop(old);
        self.mgr = Some(manager(&self.dir, &self.host));
    }

    /// The sidecar as the kit finds it on disk, opened under a new pack, with an agent joined.
    pub fn open(&self) -> (Arc<BlobSession>, ConnId) {
        let key = DocKey {
            space: "ws".into(),
            path: NAME.into(),
        };
        let s = self
            .mgr
            .as_ref()
            .expect("a kit")
            .open_blob_file(Arc::new(XmpPack::default()), &key, &self.path(), &self.ws)
            .unwrap();
        let bot = Participant::new("bot", "bot", "#000000", ParticipantKind::Agent, "cli");
        let conn = s.join(bot, Stay::Held).unwrap().conn;
        (s, conn)
    }

    /// The sidecar `found` on disk, then [`Fx::open`].
    pub fn found(&self, found: &[u8]) -> (Arc<BlobSession>, ConnId) {
        fs::write(self.path(), found).unwrap();
        self.open()
    }

    /// Every file in the folder but the sidecar: the kit's conflict copies.
    pub fn copies(&self) -> Vec<Vec<u8>> {
        fs::read_dir(&self.ws)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.file_name().and_then(|n| n.to_str()) != Some(NAME))
            .map(|p| fs::read(p).unwrap())
            .collect()
    }

    /// What the sidecar holds now.
    pub fn file(&self) -> Model {
        model(&fs::read(self.path()).unwrap())
    }
}

fn l() -> Limits {
    Limits::default()
}

pub fn model(b: &[u8]) -> Model {
    Model::of(&Packet::parse(b, &l()).expect("reads"))
}

fn props() -> Vec<P> {
    vec![
        P::S("xmp", "Rating", "3".into()),
        P::S("xmpMM", "DocumentID", "xmp.did:0001".into()),
        P::S("crs", "ProcessVersion", "11.0".into()),
        P::S("crs", "Exposure2012", "+0.30".into()),
    ]
}

/// The whole sidecar as an app writes it from its catalog: `props` with `sets` applied.
pub fn spelled(sets: &[(&'static str, &'static str, &str)]) -> Vec<u8> {
    let mut p = props();
    for &(ns, name, v) in sets {
        let at = p
            .iter()
            .position(|q| matches!(q, P::S(_, n, _) if *n == name));
        match at {
            Some(i) => p[i] = P::S(ns, name, v.to_owned()),
            None => p.push(P::S(ns, name, v.to_owned())),
        }
    }
    sidecar(
        &Opts {
            elem: true,
            meta: true,
            ..Opts::default()
        },
        &p,
    )
}

/// The file as the kit first finds it.
pub fn found() -> Vec<u8> {
    spelled(&[])
}

/// The person's save from their app, which never read the agent's write: a new rating and
/// label, and the catalog's exposure.
pub fn stale() -> Vec<u8> {
    spelled(&[("xmp", "Rating", "4"), ("xmp", "Label", "Blue")])
}

/// The person's save from their app after it read the agent's exposure in.
pub fn read_in() -> Vec<u8> {
    spelled(&[
        ("xmp", "Rating", "4"),
        ("xmp", "Label", "Blue"),
        ("crs", "Exposure2012", "+0.70"),
    ])
}

/// A desktop app's save: a temp file beside the sidecar, renamed over it.
pub fn app_save(path: &Path, bytes: &[u8]) {
    let tmp = path.with_file_name(".app-save.tmp");
    fs::write(&tmp, bytes).unwrap();
    fs::rename(&tmp, path).unwrap();
}

/// The agent's `name` = `v` (a develop or an `xmp:` property), patched onto `bytes`.
pub fn agent(bytes: &[u8], ns: &str, name: &str, v: &str) -> Vec<u8> {
    let c = Change::Set {
        ns: ns.into(),
        name: name.into(),
        value: NewValue::Text(v.into()),
    };
    Packet::parse(bytes, &l())
        .unwrap()
        .patch(&[c], &l())
        .unwrap()
}

/// The agent's exposure, patched onto `bytes`.
pub fn exposure(bytes: &[u8], v: &str) -> Vec<u8> {
    agent(bytes, NS_CRS, "Exposure2012", v)
}

fn need(ok: bool, row: &str, what: impl FnOnce() -> String) -> Result<(), String> {
    if ok {
        Ok(())
    } else {
        Err(format!("{row}: {}", what()))
    }
}

/// The agent writes `bytes` over head: the kit writes the file at once (no lease, no pin).
fn bot_writes(s: &BlobSession, bot: ConnId, bytes: &[u8]) -> Result<(), String> {
    let head = s.status().map_err(|e| e.to_string())?.version;
    let w = s.write_bytes(bot, bytes, head).map_err(|e| e.to_string())?;
    if w.written {
        Ok(())
    } else {
        Err("control: the kit's write is not on the file".into())
    }
}

/// The race the kit asks the pack about: the app saved (the kit hasn't looked yet) and an agent
/// writes. The kit takes the save in first (the file as found was the file's own), then merges
/// the agent's write from it: both changes land in the file, with no host fact handed over.
pub fn row_a_save_racing_an_agent_s_write_merges() -> Result<(), String> {
    const ROW: &str = "row_a_save_racing_an_agent_s_write_merges";
    let f = fx("race");
    let save0 = found();
    let (s, bot) = f.found(&save0);
    let v = s.status().unwrap().version;
    app_save(&f.path(), &stale());
    s.write_bytes(bot, &exposure(&save0, "+0.70"), v)
        .map_err(|e| format!("{ROW}: the write is a version: {e}"))?;
    let m = f.file();
    need(m.rating() == Some(4), ROW, || "the person's rating".into())?;
    need(m.label() == Some("Blue"), ROW, || {
        "the person's label".into()
    })?;
    need(m.text(NS_CRS, "Exposure2012") == Some("+0.70"), ROW, || {
        format!("the agent's exposure: {:?}", m.text(NS_CRS, "Exposure2012"))
    })?;
    need(f.copies().is_empty(), ROW, || "no conflict copy".into())
}

/// After the agent's write is on the file, the person's app reads it in and saves its rating and
/// label: the kit asks the pack from the file as found and from the agent's write, both give the
/// same merge, and the save merges, no copy.
pub fn row_a_save_that_read_the_agent_s_write_merges() -> Result<(), String> {
    const ROW: &str = "row_a_save_that_read_the_agent_s_write_merges";
    let f = fx("read-in");
    let save0 = found();
    let (s, bot) = f.found(&save0);
    bot_writes(&s, bot, &exposure(&save0, "+0.70")).map_err(|e| format!("{ROW}: {e}"))?;
    app_save(&f.path(), &read_in());
    let out = s.file_changed().unwrap();
    need(matches!(out, DiskCheck::Merged { .. }), ROW, || {
        format!("expected a merge, got {out:?}")
    })?;
    let m = f.file();
    need(
        m.rating() == Some(4) && m.text(NS_CRS, "Exposure2012") == Some("+0.70"),
        ROW,
        || "the file holds both".into(),
    )?;
    need(f.copies().is_empty(), ROW, || "no conflict copy".into())
}

/// Once the kit has written the agent's version back, a stale save from the app (made before our
/// write) never replaces the agent's change in the file with no conflict: the candidates give
/// different merges, and the kit keeps both (the file holds the person's save, the agent's
/// version is the conflict copy).
pub fn row_a_stale_save_after_a_write_back_keeps_the_agent_s_change() -> Result<(), String> {
    const ROW: &str = "row_a_stale_save_after_a_write_back_keeps_the_agent_s_change";
    let f = fx("gap");
    let save0 = found();
    let (s, bot) = f.found(&save0);
    let agents = exposure(&save0, "+0.70");
    bot_writes(&s, bot, &agents).map_err(|e| format!("{ROW}: {e}"))?;
    app_save(&f.path(), &stale());
    let out = s.file_changed().unwrap();
    need(matches!(out, DiskCheck::Conflict { .. }), ROW, || {
        format!("expected a conflict, got {out:?}")
    })?;
    need(f.copies() == vec![agents], ROW, || {
        "the agent's version is the conflict copy".into()
    })?;
    need(fs::read(f.path()).unwrap() == stale(), ROW, || {
        "the file holds the person's save".into()
    })
}

/// Under a lease, after the agent's exposure (V1) is on the file and its contrast (V2) waits
/// for the lease to end, the person's app (which never read V1) saves its catalog. Merged from
/// V1 alone the save reads as reverting the agent's exposure; from the file as found it keeps it.
/// The two differ, so the kit keeps both: never a silent loss (G3).
pub fn row_g3_a_stale_save_under_a_lease_never_drops_the_kit_s_write() -> Result<(), String> {
    const ROW: &str = "row_g3_a_stale_save_under_a_lease_never_drops_the_kit_s_write";
    let f = fx("lease");
    let save0 = found();
    let (s, bot) = f.found(&save0);
    let v1 = exposure(&save0, "+0.70");
    bot_writes(&s, bot, &v1).map_err(|e| format!("{ROW}: {e}"))?;
    s.acquire_lease(bot, None).unwrap();
    let v2 = agent(&v1, NS_CRS, "Contrast2012", "+20");
    let head = s.status().unwrap().version;
    s.write_bytes(bot, &v2, head).unwrap();
    app_save(&f.path(), &stale());
    let out = s.file_changed().unwrap();
    let in_file = f.file().text(NS_CRS, "Exposure2012").map(str::to_owned);
    need(
        in_file.as_deref() == Some("+0.70") || f.copies().contains(&v2),
        ROW,
        || format!("the agent's exposure dropped with no conflict ({out:?})"),
    )?;
    need(matches!(out, DiskCheck::Conflict { .. }), ROW, || {
        format!("expected a conflict, got {out:?}")
    })
}

/// A restart between the agent's write and the person's saves changes nothing: the kit reads the
/// base from the doc's stored versions, and the new pack holds nothing. A save that read the
/// agent's write in merges; then, after another agent write and another restart, a stale save
/// keeps both.
pub fn row_the_base_survives_a_restart() -> Result<(), String> {
    const ROW: &str = "row_the_base_survives_a_restart";
    let mut f = fx("restart");
    let save0 = found();
    {
        let (s, bot) = f.found(&save0);
        bot_writes(&s, bot, &exposure(&save0, "+0.70")).map_err(|e| format!("{ROW}: {e}"))?;
    }
    f.restart();
    let (s, bot) = f.open();
    app_save(&f.path(), &read_in());
    let out = s.file_changed().unwrap();
    need(matches!(out, DiskCheck::Merged { .. }), ROW, || {
        format!("read in, after a restart: expected a merge, got {out:?}")
    })?;
    let agents = exposure(&fs::read(f.path()).unwrap(), "+0.90");
    bot_writes(&s, bot, &agents).map_err(|e| format!("{ROW}: {e}"))?;
    drop(s);
    f.restart();
    let (s, _) = f.open();
    app_save(&f.path(), &stale());
    let out = s.file_changed().unwrap();
    need(matches!(out, DiskCheck::Conflict { .. }), ROW, || {
        format!("stale, after a restart: expected a conflict, got {out:?}")
    })?;
    need(f.copies() == vec![agents], ROW, || {
        "stale, after a restart: the agent's version is the conflict copy".into()
    })
}

/// A clash: the person's app and the agent set the exposure differently. The whole save is a
/// conflict (the pack holds no agent value in memory): the file holds the person's save, the
/// agent's version is the conflict copy.
pub fn row_a_clash_keeps_both() -> Result<(), String> {
    const ROW: &str = "row_a_clash_keeps_both";
    let f = fx("clash");
    let save0 = found();
    let (s, bot) = f.found(&save0);
    let v = s.status().unwrap().version;
    let person = spelled(&[("crs", "Exposure2012", "+1.00")]);
    app_save(&f.path(), &person);
    let agents = exposure(&save0, "+0.70");
    s.write_bytes(bot, &agents, v)
        .map_err(|e| format!("{ROW}: the write is a version: {e}"))?;
    need(f.copies() == vec![agents], ROW, || {
        "the agent's version is the conflict copy".into()
    })?;
    need(fs::read(f.path()).unwrap() == person, ROW, || {
        format!(
            "the file holds the person's save: exposure {:?}",
            f.file().text(NS_CRS, "Exposure2012")
        )
    })
}

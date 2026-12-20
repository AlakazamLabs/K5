//! The pool of loaded sessions: open, find, rename, unload within a memory budget.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, MutexGuard};

mod moves;

#[cfg(test)]
pub(crate) use moves::passed;
#[cfg(test)]
pub(crate) use moves::BUSY_AFTER;
pub use moves::{MoveAnswer, MoveOptions, MovePlan};

use super::awareness::Note;
use super::config::Config;
use super::disk::{self, shown_path, DiskCheck, Probe, ReadFile};
use super::error::{Result, SessionError};
use super::host::{AuditEvent, Host};
use super::live::{
    planted_merges_by_line, probe_error, DemoteFile, Demotion, RightsChange, Session,
};
use super::open_files::{FileClaim, OpenFiles, Opening, Taken};
use super::pack::{Declined, Pack};
use super::participant::ConnId;
use super::roster::RosterEvent;
use super::tier0::{AnyFile, BlobPack, BlobSession, PackHints, Promotion};
use crate::blob::{BlobError, BlobStore, CheapSet, LockWait, VersionPut};
use crate::store::{
    DocKey, DocStore, Seq, SetAside, UnsavedChanges, Unwritten, VersionId, WriteAs, BLOB_DOC_PACK,
};

/// The type of [`BETWEEN_REOPEN_AND_RELOAD`]'s call.
#[cfg(test)]
type BetweenHook = std::cell::RefCell<Option<Box<dyn FnOnce()>>>;

#[cfg(test)]
thread_local! {
    /// Test builds only: a call the next rollback on this thread makes once its store is
    /// reopened and before it reloads the live docs ([`SessionManager::tick`]'s `roll_back`).
    pub(crate) static BETWEEN_REOPEN_AND_RELOAD: BetweenHook = const { std::cell::RefCell::new(None) };
}

/// The engine a new doc is made on ([`OpenOptions::engine`]). A doc's engine is chosen once,
/// when it is made: opening a stored doc loads it on the engine its stamp names, whatever the
/// options say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum DocEngine {
    /// The standard engine (Yrs). The default.
    #[default]
    Standard,
    /// The native engine, a Beta (feature `native`): text file types only, one replica (the
    /// host's), made only while [`super::Config::native_beta`] is on (`MPC-E167` otherwise).
    /// Its keys come from the manager's [`super::NativeKeysFor`]
    /// ([`SessionManager::with_native_keys`]).
    #[cfg(feature = "native")]
    Native,
}

/// How [`SessionManager::open_with`] and [`SessionManager::open_file_with`] open a doc. Start
/// from [`OpenOptions::new`] (the same as [`SessionManager::open`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct OpenOptions {
    /// The engine a doc made by this open runs on; ignored when the doc exists.
    pub engine: DocEngine,
    /// A file another program has is refused at once ([`OpenOptions::no_wait`]).
    pub no_wait: bool,
}

impl OpenOptions {
    pub fn new() -> Self {
        Self::default()
    }

    /// The engine a doc made by this open runs on ([`DocEngine`]).
    pub fn engine(mut self, engine: DocEngine) -> Self {
        self.engine = engine;
        self
    }

    /// Don't wait for a file another program has (Windows): it is refused
    /// [`SessionError::FileInUse`] at once, where an open waits for it up to 200 ms. For each open
    /// of a call that opens many files, which then goes on and says which are in use.
    pub fn no_wait(mut self) -> Self {
        self.no_wait = true;
        self
    }
}

/// Returned by [`SessionManager::stats`] (for the host's doctor/status).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct PoolStats {
    pub loaded: usize,
    /// Sum of the loaded sessions' estimates.
    pub estimated_bytes: u64,
    pub budget_bytes: u64,
    /// Sessions unloaded since the manager started (idle or over budget).
    pub unloaded_total: u64,
    /// Tier 0: loaded blob docs (not in `loaded`; a few KiB each, outside the budget).
    pub blob_sessions: usize,
    /// Tier 0: blobs and their bytes in the blob store (0 without one), and the bytes no
    /// version references (collectable after the grace period).
    pub blob_count: u64,
    pub blob_bytes: u64,
    pub blob_unreferenced_bytes: u64,
}

/// Returned by [`SessionManager::tick`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct TickReport {
    /// Connections closed for being idle (as [`SessionManager::expire_idle`]).
    pub left: Vec<(DocKey, ConnId, String)>,
    /// Docs whose file was written back.
    pub written: Vec<DocKey>,
    /// Docs that merged an outside edit found by the stat backup, at that version (for a
    /// tier-0 blob doc: the version the save, or its merge, became).
    pub ingested: Vec<(DocKey, Seq)>,
    /// Sessions unloaded (as [`SessionManager::unload_idle`]).
    pub unloaded: usize,
    /// Per-doc failures (a disk error: write-back retries on the next tick).
    pub errors: Vec<(DocKey, SessionError)>,
    /// Tier 0: leases that ran out, with their holder.
    pub leases_expired: Vec<(DocKey, String)>,
    /// Tier 0, and a live keyed doc that isn't a table: outside saves that conflicted (doc,
    /// the new current version, the conflict copy written, if any).
    pub conflicts: Vec<(DocKey, Seq, Option<PathBuf>)>,
    /// Versions cut after quiet following edits.
    pub versions_cut: Vec<(DocKey, VersionId)>,
    /// Versions removed by retention, over every doc.
    pub versions_thinned: usize,
    /// Revert records that left the revert window, over every doc.
    pub reverts_dropped: u64,
    /// Tier 0, and a live keyed doc that isn't a table: conflict copies deleted after
    /// [`super::Config::conflict_copy_keep_ms`]: only copies the kit recorded,
    /// still holding exactly their version's bytes, whose version isn't named.
    pub conflict_copies_removed: Vec<(DocKey, PathBuf)>,
    /// Native docs (feature `native`): the engine's cuts this tick ran, at most one from the
    /// cut queue and any a clean unload made ([`Config::native_cut_queue`]). Not the history's
    /// versions ([`TickReport::versions_cut`]).
    pub native_cuts: Vec<NativeCut>,
    /// Native docs due a cut that waits: not idle yet, inside the duty gap after the last cut,
    /// or behind the one cut a tick runs.
    pub native_cuts_deferred: usize,
    /// What returning freed memory to the OS did, right after this tick's queued cut (`None`:
    /// no cut was made): the host's release ([`Config::release`]) when it set one, else the
    /// kit's own. An unload's cut reports its own ([`NativeCut::released`]).
    pub memory_released: Option<super::MemoryRelease>,
    /// What returning freed memory to the OS did after this tick wrote a doc back (v0.24,
    /// [`Config::release_after_write_ms`]): `None` when it wrote nothing, when this tick's
    /// cut already released, or inside the interval since the last such release.
    pub memory_released_after_write: Option<super::MemoryRelease>,
}

/// Why a native doc's cut ran ([`NativeCut`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NativeCutWhy {
    /// Its changes since its last cut reached its cadence ([`super::CutCadence::due`]), or it
    /// is a large uncut doc: run when the host was idle.
    Cadence,
    /// A clean unload, or a host's close ([`SessionManager::close`]): the doc was leaving
    /// memory.
    Unload,
    /// Forced (twice its cadence, or its bytes past the engine's budget): run while editing
    /// went on, within the duty.
    Forced,
}

/// How a native doc's cut ended ([`NativeCut`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NativeCutOutcome {
    /// Cut: the store holds its new generation.
    Done,
    /// Refused for now (changes not yet committed, `MPC-E524`, or another live instance of the
    /// doc, `MPC-E525`): it stays queued and is tried again after the duty gap.
    Refused,
}

#[cfg(feature = "native")]
impl NativeCutWhy {
    fn of(w: super::cut_queue::CutWhy) -> Self {
        use super::cut_queue::CutWhy;
        match w {
            CutWhy::Cadence => NativeCutWhy::Cadence,
            CutWhy::Unload => NativeCutWhy::Unload,
            CutWhy::Forced => NativeCutWhy::Forced,
        }
    }
}

#[cfg(feature = "native")]
impl NativeCutOutcome {
    fn of(o: super::cut_queue::CutOutcome) -> Self {
        use super::cut_queue::CutOutcome;
        match o {
            CutOutcome::Done => NativeCutOutcome::Done,
            CutOutcome::Refused => NativeCutOutcome::Refused,
        }
    }
}

/// A native doc's cut, as a tick reports it ([`TickReport::native_cuts`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct NativeCut {
    /// The doc.
    pub key: DocKey,
    /// Its measured wall time, ms.
    pub ms: u64,
    /// Its changes since its last cut when it ran.
    pub tail: u64,
    /// Why it ran.
    pub why: NativeCutWhy,
    /// How it ended.
    pub outcome: NativeCutOutcome,
    /// Over [`super::CutQueueSettings::slow_ms`] (also an [`AuditEvent::NativeCutSlow`]).
    pub slow: bool,
    /// What returning freed memory to the OS did after the cut ([`Config::release`], else the
    /// kit's own): a queued cut's right after it, an unload's once the unloaded doc was
    /// dropped. `None` for a cut that wasn't made.
    pub released: Option<super::MemoryRelease>,
}

struct Pool {
    store: Option<Arc<DocStore>>,
    sessions: HashMap<DocKey, Arc<Session>>,
    blob_sessions: HashMap<DocKey, Arc<BlobSession>>,
    unloaded_total: u64,
    /// Notes waiting when a session unloaded, text included, for its next session
    /// ([`Session::adopt_notes`]: a purge goes through a session, which adopts them first, so it
    /// reaches them; delivery checks read access and the hold). Bounded: per doc as any waiting
    /// notes, [`PARKED_TEXT_MAX`] of text in all, [`PARKED_DOCS_MAX`] docs. Gone at a restart.
    parked: HashMap<DocKey, HashMap<String, Vec<Note>>>,
    /// The host-wide cut queue ([`super::cut_queue`], [`Config::native_cut_queue`]): one per
    /// manager, and a host runs one manager per process, so one native cut runs at a time on
    /// the host. Keyed by the doc's store id, which a rename keeps.
    cut_queue: super::cut_queue::CutQueue<crate::store::DocId>,
    /// Cuts clean unloads made since the last tick, and the unloads' cut errors, for its
    /// report.
    unload_cuts: Vec<NativeCut>,
    unload_cut_errors: Vec<(DocKey, SessionError)>,
    /// Docs taken out while a call held them for longer than the manager waits under this lock
    /// (a move or a rollback the disk refused: `Session::retire`). Each leaves at the first tick
    /// after its call ended, closed as it is (`SessionManager::sweep_retired`).
    retired: Vec<Retired>,
}

/// A doc in `Pool::retired`.
enum Retired {
    Text(Arc<Session>),
    Blob(Arc<BlobSession>),
}

/// The most docs [`Pool::parked`] keeps notes for; past it the doc whose latest note is oldest
/// goes, with an [`AuditEvent::OutsideOverride`] (`notes_dropped`).
const PARKED_DOCS_MAX: usize = 1024;
/// The most note text [`Pool::parked`] holds, all docs together: a quarter of the default memory
/// budget, for sessions that are otherwise gone. Past it the oldest notes lose their text (the
/// fact stays, and says so).
const PARKED_TEXT_MAX: usize = 64 << 20;

/// Why the session of a doc set aside closed ([`SessionError::Closed`]).
const ASIDE_REASON: &str = "set_aside";

/// One saved version of a doc set aside ([`SessionManager::aside_versions`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AsideVersion {
    pub id: VersionId,
    /// When it was made; 0 when that can't be read.
    pub at_ms: u64,
    pub name: Option<String>,
    pub authors: Vec<String>,
    /// Its record can't be read: nothing gives its content.
    pub unreadable: bool,
    /// An any-file doc's: read with [`SessionManager::aside_blob_version`], a text or structured
    /// doc's with [`SessionManager::aside_version`].
    pub any_file: bool,
}

/// Owns the loaded sessions of one store. One per process; thread-safe. A host runs one
/// manager per process: the native engine's cut queue ([`Config::native_cut_queue`]) is per
/// manager, so its one-cut-at-a-time rule holds for the host only then.
///
/// A session is **unloadable** when it has no connections and nobody else holds its
/// `Arc` (only the pool does). Unloading never loses anything: every change is already
/// durable (with grouped commits, [`crate::store::CommitDurability::Grouped`], an unload is a
/// barrier: it makes the group durable first). Unloadable sessions go when idle for [`Config::idle_unload_ms`]
/// ([`SessionManager::unload_idle`]) and, least recently used first, whenever the pool's
/// estimate is over [`Config::memory_budget_bytes`] (checked on every open).
///
/// Lock order: the pool, then a session. Opening holds the pool lock while it loads.
pub struct SessionManager {
    host: Arc<dyn Host>,
    config: Arc<Config>,
    pool: Mutex<Pool>,
    blobs: Option<Arc<BlobStore>>,
    /// Where native docs' keys come from (feature `native`; none: a native doc is refused,
    /// `MPCE-E566`).
    keys: super::live::KeysSource,
    /// The files the loaded sessions sync with: one file, one session.
    files: Arc<OpenFiles>,
    /// What the sessions tell the cut queue: native commits and the docs they found due.
    cut_inbox: Arc<super::cut_queue::NativeCutInbox>,
    /// The host's clock, which the store holds weakly to bound a group's wait (grouped
    /// commits, [`crate::store::CommitDurability::Grouped`]).
    _clock: Arc<crate::store::StoreClock>,
    /// When the last release after a write-back ran (host clock; `None`: not yet), for
    /// [`Config::release_after_write_ms`].
    write_release_ms: Mutex<Option<u64>>,
    /// The holds index (`holds.rs`, v0.29.1): who holds what across the loaded docs. Memory
    /// only.
    holds: Arc<super::holds::HoldsIndex>,
}

impl SessionManager {
    /// A manager over `store`, with `config`. Its [`Config::store`] becomes `store`'s own
    /// settings ([`DocStore::settings`]): the store was opened with them, so that is what
    /// [`SessionManager::config`] (and `capabilities` from it) reports.
    pub fn new(store: Arc<DocStore>, host: Arc<dyn Host>, mut config: Config) -> Self {
        // what the store was opened with, whatever the config said (`Config::store`)
        config.store = store.settings();
        let cut_queue = super::cut_queue::CutQueue::new(config.native_cut_queue);
        let clock: Arc<crate::store::StoreClock> = {
            let host = host.clone();
            Arc::new(move || host.now_ms())
        };
        store.set_clock(Arc::downgrade(&clock));
        // the rows the store's open passed over, each told once
        Self::tell_passed_rows(&store, host.as_ref());
        let config = Arc::new(config);
        let holds = Arc::new(super::holds::HoldsIndex::new(config.clone()));
        Self {
            host,
            config,
            pool: Mutex::new(Pool {
                cut_queue,
                unload_cuts: Vec::new(),
                unload_cut_errors: Vec::new(),
                parked: HashMap::new(),
                store: Some(store),
                sessions: HashMap::new(),
                blob_sessions: HashMap::new(),
                unloaded_total: 0,
                retired: Vec::new(),
            }),
            blobs: None,
            keys: super::live::KeysSource::default(),
            files: Arc::default(),
            cut_inbox: Arc::default(),
            _clock: clock,
            write_release_ms: Mutex::new(None),
            holds,
        }
    }

    /// Tells `host` of each row `store` passed over and hasn't told yet
    /// ([`AuditEvent::DamagedRowPassed`]): once each.
    fn tell_passed_rows(store: &DocStore, host: &dyn Host) {
        if crate::beta_plant::planted("passed-row-not-told") {
            return;
        }
        for r in store.take_passed_rows() {
            let key = r.doc.and_then(|id| store.meta(id).ok()).map(|m| m.key);
            host.on_event(&AuditEvent::DamagedRowPassed {
                table: r.table,
                doc: r.doc,
                key,
                blob: r.blob.map(|b| b.to_hex()),
                at: r.at,
                done: r.done,
                counts_kept: r.counts_kept,
            });
        }
    }

    /// Native docs' keys come from `keys` (feature `native`): asked when a native doc is made
    /// or loaded, per doc. Without it, every native doc is refused (`MPCE-E566`
    /// `store_secret_missing`) and nothing is written.
    #[cfg(feature = "native")]
    pub fn with_native_keys(mut self, keys: Arc<dyn super::NativeKeysFor>) -> Self {
        self.keys = super::live::KeysSource::new(keys);
        self
    }

    /// Tier 0: serve blob docs from `blobs` (whose index must be in this manager's store).
    pub fn with_blob_store(mut self, blobs: Arc<BlobStore>) -> Self {
        self.blobs = Some(blobs);
        self
    }

    /// The blob store, if one was given.
    pub fn blob_store(&self) -> Option<&Arc<BlobStore>> {
        self.blobs.as_ref()
    }

    /// The config the manager was made with, its store's settings as they were then
    /// ([`SessionManager::new`]). [`SessionManager::config_now`] has them as they are now.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// [`SessionManager::config`] with the store's settings as they are now
    /// ([`DocStore::settings`]: its commit durability after
    /// [`SessionManager::set_commit_durability`]), so `capabilities` from it lists the store as
    /// it runs. On a released manager, [`SessionManager::config`].
    pub fn config_now(&self) -> Config {
        let mut c = (*self.config).clone();
        if let Ok(pool) = self.pool() {
            if let Some(store) = &pool.store {
                c.store = store.settings();
            }
        }
        c
    }

    fn pool(&self) -> Result<MutexGuard<'_, Pool>> {
        self.pool
            .lock()
            .map_err(|_| SessionError::Broken("session pool lock poisoned by a panic".into()))
    }

    /// The session for `key`: already loaded, loaded from the store, or (when the store has
    /// no doc there) created from `initial_bytes`, decoded by `pack` and imported as
    /// [`super::IMPORT_PID`] with an import version. Errors: [`SessionError::Declined`] for
    /// a file the pack declines (with the reason), [`SessionError::NotFound`] when there is
    /// neither a stored doc nor bytes, [`SessionError::PackMismatch`] when the stored doc
    /// belongs to another pack.
    pub fn open(
        &self,
        pack: Arc<dyn Pack>,
        key: &DocKey,
        initial_bytes: Option<&[u8]>,
    ) -> Result<Arc<Session>> {
        self.open_with(pack, key, initial_bytes, &OpenOptions::default())
    }

    /// [`SessionManager::open`] with options: a doc it makes (from `initial_bytes`) is made on
    /// `opts.engine`. A stored doc opens on the engine its stamp names, whatever `opts` says.
    /// `DocEngine::Native` (feature `native`) with [`Config::native_beta`] off is refused before anything is
    /// read or made ([`SessionError::NativeBetaOff`], `MPC-E167`).
    pub fn open_with(
        &self,
        pack: Arc<dyn Pack>,
        key: &DocKey,
        initial_bytes: Option<&[u8]>,
        opts: &OpenOptions,
    ) -> Result<Arc<Session>> {
        Self::not_aside(key)?;
        let mut pool = self.pool()?;
        let store = pool.store.clone().ok_or(SessionError::Released)?;
        if pool.blob_sessions.contains_key(key) {
            return Err(SessionError::PackMismatch {
                stored: BLOB_DOC_PACK.to_owned(),
                pack: pack.schema().name.to_owned(),
            });
        }
        if let Some(s) = pool.sessions.get(key) {
            let name = pack.schema().name;
            if s.schema_name() != name {
                return Err(SessionError::PackMismatch {
                    stored: s.schema_name().to_owned(),
                    pack: name.to_owned(),
                });
            }
            return Ok(s.clone());
        }
        let session = match store.find(key)? {
            Some(id) => Session::load(
                self.host.clone(),
                self.config.clone(),
                pack,
                store,
                id,
                &self.keys,
            )?,
            None => match initial_bytes {
                Some(b) => {
                    self.check_engine_choice(opts)?;
                    Session::import(
                        self.host.clone(),
                        self.config.clone(),
                        pack,
                        store,
                        key.clone(),
                        b,
                        &self.keys,
                        opts.engine,
                    )?
                }
                None => return Err(SessionError::NotFound(key.clone())),
            },
        };
        if let Some(b) = &self.blobs {
            session.set_blob_store(b.clone());
        }
        session.set_cut_inbox(self.cut_inbox.clone());
        let s = Arc::new(session);
        if let Some(notes) = pool.parked.remove(key) {
            s.adopt_notes(notes);
        }
        let weak = Arc::downgrade(&s);
        let me: std::sync::Weak<dyn super::holds::HoldSource> = weak;
        s.attach_holds(&self.holds, me);
        pool.sessions.insert(key.clone(), s.clone());
        self.enforce_budget(&mut pool, Some(key));
        Ok(s)
    }

    /// Like [`SessionManager::open`], for a doc that lives in a file, which the session then
    /// keeps in sync (see `docs/SESSIONS.md`, "Disk sync"). The host resolves and jails
    /// `path`; the kit checks again that it is a regular file (not a folder or a device)
    /// inside `root` with no link at any component below the root (links under the root are
    /// never followed, wherever they point; `docs/SESSIONS.md`, "Paths under the root"), and
    /// refuses it otherwise ([`SessionError::BadPath`]), with nothing read.
    ///
    /// - A doc not stored yet is imported from the file (it must exist).
    /// - A stored doc is loaded and reconciled: an edit made to the file while the doc
    ///   wasn't loaded is merged in as an outside edit, and changes the file never got (a
    ///   crash before write-back) are written soon. A file that is gone opens `Missing`.
    /// - Opening and closing an untouched file never writes it.
    pub fn open_file(
        &self,
        pack: Arc<dyn Pack>,
        key: &DocKey,
        path: &Path,
        root: &Path,
    ) -> Result<Arc<Session>> {
        self.open_file_with(pack, key, path, root, &OpenOptions::default())
    }

    /// [`SessionManager::open_file`] with options: a doc it imports from the file is made on
    /// `opts.engine` ([`SessionManager::open_with`]'s rules).
    pub fn open_file_with(
        &self,
        pack: Arc<dyn Pack>,
        key: &DocKey,
        path: &Path,
        root: &Path,
        opts: &OpenOptions,
    ) -> Result<Arc<Session>> {
        // An error's paths, as the host may show them (inside the root, relative)
        let mut patience = disk::Patience::new(!opts.no_wait);
        self.open_file_in(pack, key, path, root, opts, &mut patience)
            .map_err(|e| e.redacted(root))
    }

    /// The file at `path` for the doc at `key`, before anything of it is read or made, or a
    /// refusal naming who has it ([`SessionError::AlreadyOpen`], [`SessionError::FileBusy`]).
    /// The second value is the open's to keep until it returns. No session and no pool is asked, so
    /// this never waits for the doc that has the file.
    fn claim_file(&self, key: &DocKey, path: &Path, root: &Path) -> Result<(FileClaim, Opening)> {
        // (the plant: no file is anybody's)
        let files = match crate::beta_plant::planted("one-file-many-sessions") {
            true => Arc::default(),
            false => self.files.clone(),
        };
        files.claim(key, path, root).map_err(|taken| match taken {
            Taken::Open(doc) => SessionError::AlreadyOpen { doc },
            Taken::Busy(doc) => SessionError::FileBusy { doc },
        })
    }

    /// Test builds: how many files the loaded sessions have (`open_files.rs`).
    #[cfg(test)]
    pub(crate) fn files_open_for_tests(&self) -> usize {
        self.files.len_for_tests()
    }

    /// The engine a create asks for, against the Beta switch: the native engine only while
    /// [`Config::native_beta`] is on ([`SessionError::NativeBetaOff`], `MPC-E167`, before
    /// anything is read or made).
    fn check_engine_choice(&self, opts: &OpenOptions) -> Result<()> {
        #[cfg(feature = "native")]
        if opts.engine == DocEngine::Native
            && !self.config.native_beta
            && !crate::beta_plant::planted("beta-gate-open")
        {
            return Err(SessionError::NativeBetaOff);
        }
        let _ = opts;
        Ok(())
    }

    fn open_file_in(
        &self,
        pack: Arc<dyn Pack>,
        key: &DocKey,
        path: &Path,
        root: &Path,
        opts: &OpenOptions,
        patience: &mut disk::Patience,
    ) -> Result<Arc<Session>> {
        let root = std::fs::canonicalize(root)
            .ok()
            .filter(|r| r.is_dir())
            .ok_or_else(|| SessionError::BadPath("the root is not a folder".into()))?;
        // opened beneath the root, no link followed at any component: the hard-link check and
        // the read go through this handle
        let opened = patience.on(|| open_beneath(path, &root))?;
        // one file, one session: this doc's now, or refused with nothing read or made
        let claimed = self.claim_file(key, path, &root);
        // (the plant: refused once the doc is made)
        let claimed = match crate::beta_plant::planted("one-file-refused-late") {
            true => claimed,
            false => Ok(claimed?),
        };
        let s = {
            let pool = self.pool()?;
            let store = pool.store.clone().ok_or(SessionError::Released)?;
            let loaded = pool.sessions.contains_key(key) || store.find(key)?.is_some();
            drop(pool);
            if loaded {
                drop(opened);
                self.open_with(pack, key, None, opts)?
            } else {
                // refused before the file is read
                self.check_engine_choice(opts)?;
                let Some(f) = opened.as_ref() else {
                    return Err(SessionError::NotFound(key.clone()));
                };
                let read = patience.on(|| {
                    f.start_over()
                        .and_then(|()| disk::read(f, self.config.disk_read_max_bytes))
                        .map_err(|e| disk::failed(&shown_path(&f.real, &root), &e))
                })?;
                let bytes = match read {
                    ReadFile::Bytes(b, _) => b,
                    ReadFile::TooLarge(n) => {
                        return Err(SessionError::Declined(Declined {
                            code: "too_large",
                            message: format!(
                                "file is {n} bytes; live editing reads up to {}",
                                self.config.disk_read_max_bytes
                            ),
                        }))
                    }
                };
                self.open_with(pack, key, Some(&bytes), opts)?
            }
        };
        let (claim, _opening) = claimed?;
        // outside the pool lock (file I/O); our handle keeps the session from unloading
        s.attach_file(path, &root, claim)?;
        Ok(s)
    }

    /// The host's clock tick (every second or so): closes idle connections, runs the disk
    /// stat backup and due write-backs, and unloads idle sessions (writing back first).
    /// Time is [`super::Host::now_ms`], like every other timer in the kit.
    ///
    /// The tick's calls wait in the prompt lane: the docs' locks and the store's writer turn
    /// are handed to it ahead of agents (`fair.rs`).
    pub fn tick(&self) -> Result<TickReport> {
        crate::fair::in_prompt_lane(|| self.tick_steps())
    }

    fn tick_steps(&self) -> Result<TickReport> {
        timed!(Tick);
        // a store a commit failed at the disk in (either durability) is reopened, and every live
        // doc reloaded, before anything else runs
        self.roll_back()?;
        // the rows a removal of blobs passed over since the last tick (a GC, a purge), each once
        let store = self.pool().ok().and_then(|p| p.store.clone());
        if let Some(store) = store {
            Self::tell_passed_rows(&store, self.host.as_ref());
        }
        // the docs a failed move or rollback took out, once their calls have ended
        if let Ok(mut pool) = self.pool() {
            Self::sweep_retired(&mut pool);
        }
        let mut rep = TickReport {
            left: self.expire_idle()?,
            ..TickReport::default()
        };
        self.flush_rosters();
        for (k, s) in self.loaded()? {
            let history = {
                timed!(TickHistory);
                s.history_tick()
            };
            match history {
                Ok(h) => {
                    if let Some(v) = h.cut {
                        rep.versions_cut.push((k.clone(), v));
                    }
                    rep.versions_thinned += h.thinned;
                    rep.reverts_dropped += h.reverts_dropped;
                }
                Err(SessionError::Unloaded | SessionError::Released) => {}
                Err(e) => rep.errors.push((k.clone(), e)),
            }
            let disk = {
                timed!(TickDisk);
                s.disk_tick()
            };
            match disk {
                Ok((check, written)) => {
                    match check {
                        Some(DiskCheck::Ingested { version }) => {
                            rep.ingested.push((k.clone(), version))
                        }
                        // a keyed doc's outside save over the kit's write: kept both
                        Some(DiskCheck::Conflict { version, copy, .. }) => {
                            rep.ingested.push((k.clone(), version));
                            rep.conflicts.push((k.clone(), version, copy));
                        }
                        _ => {}
                    }
                    if written {
                        rep.written.push(k.clone());
                    }
                }
                Err(SessionError::Unloaded | SessionError::Released) => {}
                Err(e) => rep.errors.push((k.clone(), e)),
            }
            // a keyed doc's conflict copies past their keep (as tier 0's below)
            match s.copies_tick() {
                Ok(removed) => {
                    for p in removed {
                        rep.conflict_copies_removed.push((k.clone(), p));
                    }
                }
                Err(SessionError::Unloaded | SessionError::Released) => {}
                Err(e) => rep.errors.push((k, e)),
            }
        }
        for (k, s) in self.loaded_blobs()? {
            match s.tick() {
                Ok(t) => {
                    match t.check {
                        Some(DiskCheck::Ingested { version } | DiskCheck::Merged { version }) => {
                            rep.ingested.push((k.clone(), version))
                        }
                        Some(DiskCheck::Conflict { version, copy, .. }) => {
                            rep.ingested.push((k.clone(), version));
                            rep.conflicts.push((k.clone(), version, copy));
                        }
                        _ => {}
                    }
                    if t.written {
                        rep.written.push(k.clone());
                    }
                    for p in t.copies_removed {
                        rep.conflict_copies_removed.push((k.clone(), p));
                    }
                    if let Some(pid) = t.expired {
                        rep.leases_expired.push((k, pid));
                    }
                }
                Err(SessionError::Unloaded | SessionError::Released) => {}
                Err(e) => rep.errors.push((k, e)),
            }
        }
        // the native cut queue: after everything else, before the idle unloads (whose clean
        // unload cuts a doc on its way out)
        #[cfg(feature = "native")]
        self.run_cut_queue(&mut rep)?;
        self.release_after_write(&mut rep);
        rep.unloaded = self.unload_idle()?;
        let mut pool = self.pool()?;
        rep.native_cuts.append(&mut pool.unload_cuts);
        rep.errors.append(&mut pool.unload_cut_errors);
        rep.native_cuts_deferred = pool.cut_queue.queued();
        // grouped commits: a group that has waited its time is made durable (`group.rs`)
        if let Some(store) = pool.store.clone() {
            drop(pool);
            store.tick_group()?;
        }
        Ok(rep)
    }

    /// The native cut queue's step in a tick ([`Config::native_cut_queue`]): the docs the
    /// sessions found due since the last tick join the queue, and at most one cut runs, when the
    /// queue hands one out (idle, or forced; outside the duty gap). The cut runs under its
    /// session's lock, not the pool's; its wall time is measured and reported, and after a cut
    /// the allocator is asked to return freed memory to the OS.
    #[cfg(feature = "native")]
    fn run_cut_queue(&self, rep: &mut TickReport) -> Result<()> {
        use super::cut_queue::CutOutcome;
        use super::live::CutRun;
        // the plant: the tick never runs the queue
        if crate::beta_plant::planted("tick-skips-queue") {
            return Ok(());
        }
        let now = self.host.now_ms();
        let (id, session) = {
            let mut pool = self.pool()?;
            for d in self.cut_inbox.take() {
                pool.cut_queue.enqueue(d.doc, d.why, d.tail, d.at_ms);
            }
            let Some(id) = pool.cut_queue.next(now, self.cut_inbox.last_commit_ms()) else {
                return Ok(());
            };
            let session = pool
                .sessions
                .iter()
                .find(|(_, s)| s.store_doc_id() == id)
                .map(|(k, s)| (k.clone(), s.clone()));
            (id, session)
        };
        let Some((key, s)) = session else {
            // not loaded: its unload cut it, or the doc is gone
            let mut pool = self.pool()?;
            pool.cut_queue.ran(id, 0, CutOutcome::Done);
            pool.cut_queue.forget(&id);
            return Ok(());
        };
        let started = std::time::Instant::now();
        let run = s.cut_now();
        let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let outcome = match run {
            CutRun::Refused { .. } => CutOutcome::Refused,
            _ => CutOutcome::Done,
        };
        let ran = self.pool()?.cut_queue.ran(id, ms, outcome);
        let tail = match run {
            CutRun::NothingSince => return Ok(()),
            CutRun::Failed { error } => {
                rep.errors.push((key, error));
                return Ok(());
            }
            CutRun::Cut { tail } | CutRun::Refused { tail } => tail,
        };
        let Some(ran) = ran else {
            return Ok(());
        };
        let released = (outcome == CutOutcome::Done)
            .then(|| crate::memory::release_with(self.config.release.as_ref()));
        rep.memory_released = released;
        let cut = NativeCut {
            key,
            ms,
            tail,
            why: NativeCutWhy::of(ran.why),
            outcome: NativeCutOutcome::of(ran.outcome),
            slow: ran.slow,
            released,
        };
        self.report_cut(rep, cut);
        Ok(())
    }

    /// A native cut in `rep`, and a slow one also as an audit event.
    #[cfg(feature = "native")]
    fn report_cut(&self, rep: &mut TickReport, cut: NativeCut) {
        if cut.slow {
            self.host.on_event(&AuditEvent::NativeCutSlow {
                key: cut.key.clone(),
                ms: cut.ms,
                tail: cut.tail,
            });
        }
        rep.native_cuts.push(cut);
    }

    /// A host's close of a native doc (`close`, `close_where`): its cut, as a clean unload's
    /// ([`SessionManager::unload_cut`]). Returns whether the cut was made.
    #[cfg(feature = "native")]
    fn close_cut(&self, pool: &mut Pool, key: &DocKey, s: &Session) -> bool {
        // the plant: a host's close doesn't cut
        if crate::beta_plant::planted("close-skips-cut") {
            return false;
        }
        self.unload_cut(pool, key, s)
    }

    /// After a doc left memory with its cut made (an unload, a host's close), once its session
    /// is out of the pool: the release of the memory it freed ([`Config::release`], else the
    /// kit's own), recorded on that cut ([`NativeCut::released`]).
    #[cfg(feature = "native")]
    fn release_after_leaving(&self, pool: &mut Pool) {
        // the plant: a cut on the way out releases nothing
        if crate::beta_plant::planted("unload-release-skipped") {
            return;
        }
        let r = crate::memory::release_with(self.config.release.as_ref());
        if let Some(c) = pool.unload_cuts.last_mut() {
            c.released = Some(r);
        }
    }

    /// A clean unload's cut of a native doc (`unload`): before its session closes, counted
    /// against the cut queue's duty, its entry dropped from the queue; reported at the next
    /// tick. Returns whether the cut was made (the caller releases the freed memory once the
    /// session is dropped).
    #[cfg(feature = "native")]
    fn unload_cut(&self, pool: &mut Pool, key: &DocKey, s: &Session) -> bool {
        use super::live::CutRun;
        // the plant: an unload doesn't cut
        if crate::beta_plant::planted("unload-skips-cut") {
            return false;
        }
        let started = std::time::Instant::now();
        let run = s.unload_cut();
        let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let (tail, outcome) = match run {
            CutRun::NothingSince => return false,
            CutRun::Failed { error } => {
                pool.unload_cut_errors.push((key.clone(), error));
                return false;
            }
            CutRun::Cut { tail } => (tail, NativeCutOutcome::Done),
            CutRun::Refused { tail } => (tail, NativeCutOutcome::Refused),
        };
        pool.cut_queue.forget(&s.store_doc_id());
        pool.cut_queue.ran_outside(self.host.now_ms(), ms);
        let slow = ms > self.config.native_cut_queue.slow_ms();
        if slow {
            self.host.on_event(&AuditEvent::NativeCutSlow {
                key: key.clone(),
                ms,
                tail,
            });
        }
        pool.unload_cuts.push(NativeCut {
            key: key.clone(),
            ms,
            tail,
            why: NativeCutWhy::Unload,
            outcome,
            slow,
            released: None,
        });
        outcome == NativeCutOutcome::Done
    }

    fn loaded_blobs(&self) -> Result<Vec<(DocKey, Arc<BlobSession>)>> {
        Ok(self
            .pool()?
            .blob_sessions
            .iter()
            .map(|(k, s)| (k.clone(), s.clone()))
            .collect())
    }

    // ----- tier 0: blob docs -----

    fn blobs(&self) -> Result<Arc<BlobStore>> {
        self.blobs.clone().ok_or(SessionError::NoBlobStore)
    }

    /// Tier 0: the blob doc at `key`, already loaded, loaded from the store, or (when the
    /// store has none) created from the bytes `initial` yields, streamed into the blob store
    /// (outside the pool lock) and imported as [`super::IMPORT_PID`]. Errors as
    /// [`SessionManager::open`]; a text doc at `key` is [`SessionError::PackMismatch`];
    /// [`SessionError::NoBlobStore`] without [`SessionManager::with_blob_store`].
    pub fn open_blob(
        &self,
        pack: Arc<dyn BlobPack>,
        key: &DocKey,
        initial: Option<&mut dyn Read>,
    ) -> Result<Arc<BlobSession>> {
        let blobs = self.blobs()?;
        if let Some(s) = self.loaded_or_stored_blob(&pack, key)? {
            return Ok(s);
        }
        let src = initial.ok_or_else(|| SessionError::NotFound(key.clone()))?;
        // the new doc's writes, its first version's bytes too, at the epoch read before them
        let epoch = blobs.doc_store().rollback_epoch();
        let put = blobs.put_version(
            &key.space,
            None,
            src,
            LockWait::Wait,
            &CheapSet::none(),
            &PackHints(&*pack),
            WriteAs::Doc(epoch),
        )?;
        let out = self.import_blob(pack, key, &put, None, epoch);
        // the put no longer waits: referenced by the doc's first version, or given up
        blobs.finish(&key.space, put);
        out
    }

    fn loaded_or_stored_blob(
        &self,
        pack: &Arc<dyn BlobPack>,
        key: &DocKey,
    ) -> Result<Option<Arc<BlobSession>>> {
        Self::not_aside(key)?;
        let blobs = self.blobs()?;
        let mut pool = self.pool()?;
        let store = pool.store.clone().ok_or(SessionError::Released)?;
        if let Some(s) = pool.blob_sessions.get(key) {
            return Ok(Some(s.clone()));
        }
        if let Some(s) = pool.sessions.get(key) {
            return Err(SessionError::PackMismatch {
                stored: s.schema_name().to_owned(),
                pack: BLOB_DOC_PACK.to_owned(),
            });
        }
        let Some(id) = store.find(key)? else {
            return Ok(None);
        };
        let s = Arc::new(BlobSession::load(
            self.host.clone(),
            self.config.clone(),
            blobs,
            pack.clone(),
            store,
            id,
        )?);
        self.attach_blob(&s);
        pool.blob_sessions.insert(key.clone(), s.clone());
        Ok(Some(s))
    }

    fn import_blob(
        &self,
        pack: Arc<dyn BlobPack>,
        key: &DocKey,
        put: &VersionPut,
        from_file: Option<super::disk::FileStat>,
        epoch: u64,
    ) -> Result<Arc<BlobSession>> {
        // someone may have created it while we uploaded: theirs wins, ours is collected
        if let Some(s) = self.loaded_or_stored_blob(&pack, key)? {
            return Ok(s);
        }
        let mut pool = self.pool()?;
        let store = pool.store.clone().ok_or(SessionError::Released)?;
        let s = Arc::new(BlobSession::import(
            self.host.clone(),
            self.config.clone(),
            self.blobs()?,
            pack,
            store,
            key.clone(),
            put,
            from_file,
            epoch,
        )?);
        self.attach_blob(&s);
        pool.blob_sessions.insert(key.clone(), s.clone());
        Ok(s)
    }

    /// Tier 0: like [`SessionManager::open_blob`] for a file the session then keeps in sync
    /// (`docs/SESSIONS.md`, "Tier 0"). Path rules as [`SessionManager::open_file`]. A new
    /// doc is imported from the file (streamed; a file over the blob limit is
    /// `Declined { code: "too_large" }`); a stored doc is reconciled with the file.
    pub fn open_blob_file(
        &self,
        pack: Arc<dyn BlobPack>,
        key: &DocKey,
        path: &Path,
        root: &Path,
    ) -> Result<Arc<BlobSession>> {
        self.open_blob_file_with(pack, key, path, root, &OpenOptions::default())
    }

    /// [`SessionManager::open_blob_file`] with options: [`OpenOptions::no_wait`] (a blob doc has
    /// no engine to choose).
    pub fn open_blob_file_with(
        &self,
        pack: Arc<dyn BlobPack>,
        key: &DocKey,
        path: &Path,
        root: &Path,
        opts: &OpenOptions,
    ) -> Result<Arc<BlobSession>> {
        let mut patience = disk::Patience::new(!opts.no_wait);
        // An error's paths, as the host may show them (inside the root, relative)
        self.open_blob_file_in(pack, key, path, root, &mut patience)
            .map_err(|e| e.redacted(root))
    }

    fn open_blob_file_in(
        &self,
        pack: Arc<dyn BlobPack>,
        key: &DocKey,
        path: &Path,
        root: &Path,
        patience: &mut disk::Patience,
    ) -> Result<Arc<BlobSession>> {
        let blobs = self.blobs()?;
        let root = std::fs::canonicalize(root)
            .ok()
            .filter(|r| r.is_dir())
            .ok_or_else(|| SessionError::BadPath("the root is not a folder".into()))?;
        // opened beneath the root, no link followed at any component: the hard-link check and
        // the import read go through this handle
        let opened = patience.on(|| open_beneath(path, &root))?;
        // one file, one session: this doc's now, or refused with nothing read or made
        let (claim, _opening) = self.claim_file(key, path, &root)?;
        let s = match self.loaded_or_stored_blob(&pack, key)? {
            Some(s) => s,
            None => {
                let Some(f) = opened else {
                    return Err(SessionError::NotFound(key.clone()));
                };
                let stat = f.stat;
                // the new doc's writes, its first version's bytes too, at the epoch read before them
                let epoch = blobs.doc_store().rollback_epoch();
                let put = patience.on(|| {
                    f.start_over()
                        .map_err(|e| disk::failed(&shown_path(&f.real, &root), &e))?;
                    let put = blobs.put_version(
                        &key.space,
                        None,
                        &mut &f,
                        LockWait::Wait,
                        &CheapSet::none(),
                        &PackHints(&*pack),
                        WriteAs::Doc(epoch),
                    );
                    put.map_err(|e| match e {
                        BlobError::TooLarge { limit } => SessionError::Declined(Declined {
                            code: "too_large",
                            message: format!("file is over the {limit}-byte blob limit"),
                        }),
                        e if f.is_held() => disk::failed(&shown_path(&f.real, &root), &f.why(e)),
                        e => e.into(),
                    })
                })?;
                let out = self.import_blob(pack, key, &put, Some(stat), epoch);
                // the put no longer waits: referenced by the doc's first version, or given up
                blobs.finish(&key.space, put);
                out?
            }
        };
        s.attach_file(path, &root, claim)?;
        Ok(s)
    }

    /// **Tier 0 → text** (v0.9.2): the blob doc at `key`, whose file now reads as text,
    /// becomes a text doc of `pack` with the **same key and doc id**, keeping its history
    /// (`docs/SESSIONS.md`, "Tier 0 → text"). The host calls it when `open_file` with a
    /// text pack says [`SessionError::PackMismatch`] with `stored: "kit:blob"` and the file
    /// now decodes; rights are the host's to check first (as for
    /// [`SessionManager::delete_doc`]).
    ///
    /// The blob doc is loaded and reconciled with the file (path rules as
    /// [`SessionManager::open_blob_file`]: a save made since is a version first) and written
    /// back; then, under its lock, every version is decoded by `pack`, oldest first. Each
    /// one that decodes becomes a text version (an import chain: one change per version
    /// whose text differs from the one before, by its author at its time, `via` and
    /// `on_behalf_of` as recorded, the approval carried); one that doesn't, or that was
    /// purged, stays in the doc's **tier-0 history** ([`Session::tier0_log`]). One store
    /// transaction switches the doc: a crash before it leaves the blob doc as it was. Then
    /// the blob session closes ([`AuditEvent::Promoted`] names its connections) and the
    /// text session opens on the file. Returns it and what each version became.
    ///
    /// Errors (nothing changed): [`SessionError::NotFound`]; [`SessionError::NativeNoTier0`]
    /// when the doc at `key` is on the native engine (a Beta; exit 4, as `PackMismatch`);
    /// [`SessionError::PackMismatch`] when the doc at `key` isn't a blob doc; [`SessionError::Leased`] while anyone holds
    /// the lease; [`SessionError::Declined`] when the current version doesn't decode (the
    /// pack's reason); [`SessionError::Disk`] when the file can't be written back first;
    /// [`SessionError::NoBlobStore`].
    pub fn promote_blob_file(
        &self,
        pack: Arc<dyn super::Pack>,
        key: &DocKey,
        path: &Path,
        root: &Path,
    ) -> Result<(Arc<Session>, Promotion)> {
        self.stored_blob_doc(key)?;
        // the waits of this whole call for a file another program has
        let mut patience = disk::Patience::new(true);
        let blob = self
            .open_blob_file_in(Arc::new(AnyFile), key, path, root, &mut patience)
            .map_err(|e| e.redacted(root))?;
        // the file stays this doc's while one session closes and the other opens
        let root_c = std::fs::canonicalize(root)
            .map_err(|_| SessionError::BadPath("the root is not a folder".into()))?;
        let (_claim, _opening) = self.claim_file(key, path, &root_c)?;
        let done = self.promote_loaded(&pack, key, &blob)?;
        let opts = OpenOptions::default();
        let text = self
            .open_file_in(pack, key, path, root, &opts, &mut patience)
            .map_err(|e| e.redacted(root))?;
        Ok((text, done))
    }

    /// [`SessionManager::promote_blob_file`] for a blob doc without a file.
    pub fn promote_blob(
        &self,
        pack: Arc<dyn super::Pack>,
        key: &DocKey,
    ) -> Result<(Arc<Session>, Promotion)> {
        self.stored_blob_doc(key)?;
        let blob = self.open_blob(Arc::new(AnyFile), key, None)?;
        let done = self.promote_loaded(&pack, key, &blob)?;
        Ok((self.open(pack, key, None)?, done))
    }

    /// `NotFound` / `PackMismatch` unless the store holds a blob doc at `key`.
    fn stored_blob_doc(&self, key: &DocKey) -> Result<()> {
        self.blobs()?;
        let store = self.pool()?.store.clone().ok_or(SessionError::Released)?;
        let id = store
            .find(key)?
            .ok_or_else(|| SessionError::NotFound(key.clone()))?;
        let meta = store.meta(id)?;
        // a native doc's key: in the Beta it doesn't move to or from tier 0
        if crate::engine::native_stamp(&meta.engine)
            && !crate::beta_plant::planted("native-promotes")
        {
            return Err(SessionError::NativeNoTier0 { verb: "promote" });
        }
        if meta.pack != BLOB_DOC_PACK {
            return Err(SessionError::PackMismatch {
                stored: meta.pack,
                pack: BLOB_DOC_PACK.to_owned(),
            });
        }
        Ok(())
    }

    /// Promote the loaded blob session `blob` and take it out of the pool. Holds the pool
    /// lock throughout (pool, then session: the lock order), so no `open_blob` hands out
    /// the closing session meanwhile.
    fn promote_loaded(
        &self,
        pack: &Arc<dyn super::Pack>,
        key: &DocKey,
        blob: &Arc<BlobSession>,
    ) -> Result<Promotion> {
        let mut pool = self.pool()?;
        let done = blob.promote(pack)?;
        if pool
            .blob_sessions
            .get(key)
            .is_some_and(|s| Arc::ptr_eq(s, blob))
        {
            pool.blob_sessions.remove(key);
        }
        Ok(done)
    }

    /// **Text → tier 0**: the live text doc at `key`, whose file the host now opens at tier 0
    /// (its pack moved the name to not-text, say), becomes a blob doc with the **same key and
    /// doc id**, keeping its history (`docs/SESSIONS.md`, "Text → tier 0"). The mirror of
    /// [`SessionManager::promote_blob_file`]. The host calls it when `open_blob_file` says
    /// [`SessionError::PackMismatch`] with `stored` a text pack; rights are the host's to check
    /// first (as for [`SessionManager::delete_doc`]). `pack` is the text doc's pack (to load it
    /// when it isn't loaded), `to` the blob pack the tier-0 doc opens with.
    ///
    /// Path rules as [`SessionManager::open_blob_file`]. The text doc is never taken through
    /// its own disk path, so an outside save is never merged by lines on the way out:
    ///
    /// - every text version becomes a tier-0 version holding exactly what its `file_at` gave,
    ///   and the live doc's final state becomes the current version (a change the file never
    ///   got, unwritten or left by a process that stopped before its write-back, included),
    ///   written to the file by the tier-0 session (`Demotion::written`; retried on `tick` when
    ///   the file can't be written);
    /// - when the file was saved from outside since the last sync, tier 0's keep-both rule:
    ///   its bytes are current, the live state a version and a conflict copy;
    /// - the change log is kept as the live log ([`BlobSession::live_log`]); the text doc's
    ///   other rows go, in the same store transaction (if the process stops before it, the text
    ///   doc is left as it was);
    /// - the text session closes ([`AuditEvent::Demoted`] names its connections, reason
    ///   [`super::DEMOTED`]), and the blob session opens on the file. Later opens are tier 0.
    ///
    /// A doc already tier 0 is a no-op (the returned `Demotion`'s `already`). Errors (nothing
    /// changed):
    /// [`SessionError::NotFound`]; [`SessionError::PackMismatch`] when the doc's pack isn't
    /// `pack`; [`SessionError::Declined`] `not_text` for a structured doc or a pack with a
    /// carrier, `too_large` for a file over the blob limit; [`SessionError::NoBlobStore`]; a
    /// disk or store error.
    pub fn demote_text_file(
        &self,
        pack: Arc<dyn Pack>,
        to: Arc<dyn BlobPack>,
        key: &DocKey,
        path: &Path,
        root: &Path,
    ) -> Result<(Arc<BlobSession>, Demotion)> {
        // An error's paths, as the host may show them (inside the root, relative)
        self.demote_text_file_in(pack, to, key, path, root)
            .map_err(|e| e.redacted(root))
    }

    fn demote_text_file_in(
        &self,
        pack: Arc<dyn Pack>,
        to: Arc<dyn BlobPack>,
        key: &DocKey,
        path: &Path,
        root: &Path,
    ) -> Result<(Arc<BlobSession>, Demotion)> {
        let blobs = self.blobs()?;
        // the waits of this whole call for a file another program has
        let mut patience = disk::Patience::new(true);
        if self.tier0_already(key)? {
            let s = self.open_blob_file_in(to, key, path, root, &mut patience)?;
            return Ok((s, Demotion::already(key.clone())));
        }
        let root_c = std::fs::canonicalize(root)
            .ok()
            .filter(|r| r.is_dir())
            .ok_or_else(|| SessionError::BadPath("the root is not a folder".into()))?;
        // refused before anything is opened, as `open_file` refuses it
        patience.on(|| probe_beneath(path, &root_c))?;
        // nor while another doc has the file: the demoted doc couldn't open on it
        let (_claim, _opening) = self.claim_file(key, path, &root_c)?;
        // the planted fault "demote merges by line": the file is taken in through the text
        // doc's own disk path first (an outside save merged by lines), then demoted
        let text = if planted_merges_by_line() {
            let s = self.open_file(pack, key, path, root)?;
            let _ = s.file_changed();
            s
        } else {
            self.open(pack, key, None)?
        };
        // the file as it is now, opened beneath the root: the demotion reads it through this
        // handle
        let file = DemoteFile {
            root: root_c.clone(),
            file: patience.on(|| open_beneath(path, &root_c))?,
        };
        let mut done = self.demote_loaded(key, &text, &blobs, &*to, Some(&file))?;
        drop(file);
        drop(text);
        let blob = self.open_blob_file_in(to, key, path, root, &mut patience)?;
        // the live state, when the file doesn't hold it yet (a failure is the session's disk
        // error; its tick retries)
        done.written = blob.write_back_now().unwrap_or(false);
        Ok((blob, done))
    }

    /// [`SessionManager::demote_text_file`] for a text doc without a file (one that lives in
    /// a file is refused, [`SessionError::BadPath`]: demote it with its file).
    pub fn demote_text(
        &self,
        pack: Arc<dyn Pack>,
        to: Arc<dyn BlobPack>,
        key: &DocKey,
    ) -> Result<(Arc<BlobSession>, Demotion)> {
        let blobs = self.blobs()?;
        if self.tier0_already(key)? {
            return Ok((
                self.open_blob(to, key, None)?,
                Demotion::already(key.clone()),
            ));
        }
        let text = self.open(pack, key, None)?;
        let done = self.demote_loaded(key, &text, &blobs, &*to, None)?;
        drop(text);
        Ok((self.open_blob(to, key, None)?, done))
    }

    /// Whether the doc at `key` is tier 0 already (loaded or stored); `NotFound` without one.
    fn tier0_already(&self, key: &DocKey) -> Result<bool> {
        let pool = self.pool()?;
        if pool.blob_sessions.contains_key(key) {
            return Ok(true);
        }
        if pool.sessions.contains_key(key) {
            return Ok(false);
        }
        let store = pool.store.clone().ok_or(SessionError::Released)?;
        drop(pool);
        let id = store
            .find(key)?
            .ok_or_else(|| SessionError::NotFound(key.clone()))?;
        Ok(store.meta(id)?.pack == BLOB_DOC_PACK)
    }

    /// Demote the loaded text session `text` and take it out of the pool. Holds the pool lock
    /// throughout (pool, then session: the lock order), so no `open` hands out the closing
    /// session meanwhile.
    fn demote_loaded(
        &self,
        key: &DocKey,
        text: &Arc<Session>,
        blobs: &BlobStore,
        to: &dyn BlobPack,
        file: Option<&DemoteFile>,
    ) -> Result<Demotion> {
        let mut pool = self.pool()?;
        let done = text.demote(blobs, to, file)?;
        if pool.sessions.get(key).is_some_and(|s| Arc::ptr_eq(s, text)) {
            pool.sessions.remove(key);
        }
        // a text doc's waiting outside-save notes mean nothing at tier 0
        pool.parked.remove(key);
        Ok(done)
    }

    /// **Switch** the text doc at `key` to the native engine (a Beta), by `by` (the acting
    /// pid, for attribution and audit). The kit doesn't check who asks: the host checks the
    /// owner first. The switch goes one way: there is no call back to the standard engine, and
    /// no revert. The contract is in `docs/SESSIONS.md`, "Switching a doc's engine": under the
    /// doc's session lock (calls on the doc wait), the doc is rebuilt on the native engine with
    /// its history and blame kept, written in one store transaction with the old engine's copy
    /// kept, read back and checked through the ordinary load, then its session closes
    /// ([`super::ENGINE_SWITCHED`]; [`AuditEvent::EngineSwitched`]) and the next open loads the
    /// native engine. The old copy stays until [`SessionManager::confirm_switch`], so that an
    /// open can restore a switch an abrupt stop left unverified. A doc on the native engine
    /// already: a no-op ([`super::Switched`]'s `already`), whether its switch is pending or not.
    ///
    /// Only while [`Config::native_beta`] is on (`MPC-E196` otherwise; a build without the
    /// native engine has the Beta off); text roots only (`MPC-E162`); its live text within the
    /// native engine's cap (`MPC-E909`). The doc keeps its id, so its keys are the ones the host
    /// gives for it. Errors (nothing changed, the session open): [`SessionError::NotFound`];
    /// [`SessionError::PackMismatch`]; [`SessionError::Declined`] `not_text` for a tier-0 doc,
    /// a structured doc or a pack with a carrier; `MPC-E193` while an older kit's switch to the
    /// standard engine is pending; `MPCE-E566` without the doc's keys; `MPC-E191` when its file
    /// can't be written at its head; `MPC-E192` when the check found a difference (the doc
    /// restored, on its old engine).
    pub fn switch_to_native(
        &self,
        pack: Arc<dyn Pack>,
        key: &DocKey,
        by: &str,
        opts: &super::SwitchOptions,
    ) -> Result<super::Switched> {
        self.switch_engine(pack, key, by, opts, true)
    }

    /// Test builds only: a switch to the standard engine, as an earlier kit (v0.25.0 to
    /// v0.28.x, which had the call) could make one. Nothing in the kit calls it: it makes the
    /// states such a kit could leave in a store (a pending switch whose old copy is on the
    /// native engine), for the rows that need one: an open's restore of it, and the refusals
    /// while it is pending (`MPC-E193`).
    #[cfg(test)]
    pub(crate) fn switch_to_standard_as_an_earlier_kit(
        &self,
        pack: Arc<dyn Pack>,
        key: &DocKey,
        by: &str,
    ) -> Result<super::Switched> {
        self.switch_engine(pack, key, by, &super::SwitchOptions::new(), false)
    }

    fn switch_engine(
        &self,
        pack: Arc<dyn Pack>,
        key: &DocKey,
        by: &str,
        opts: &super::SwitchOptions,
        to_native: bool,
    ) -> Result<super::Switched> {
        self.text_only(key)?;
        let s = self.open(pack, key, None)?;
        let done = s.switch_engine(to_native, by, opts)?;
        if !done.already {
            self.drop_switched(key, &s)?;
        }
        Ok(done)
    }

    /// **Confirm** the pending engine switch of the doc at `key`, by `by` (the host checks the
    /// owner): its old copy is dropped, in one store transaction. Needs no load and no keys,
    /// and works on a doc edited since the switch. A loaded doc's is done under its lock.
    /// Nothing pending: a no-op ([`super::Confirmed::already`]).
    /// [`SessionError::NotFound`] without a doc at `key`.
    pub fn confirm_switch(&self, key: &DocKey, by: &str) -> Result<super::Confirmed> {
        let pool = self.pool()?;
        let store = pool.store.clone().ok_or(SessionError::Released)?;
        let id = store
            .find(key)?
            .ok_or_else(|| SessionError::NotFound(key.clone()))?;
        // the pool's lock is held while the doc isn't loaded: no open loads it meanwhile
        let c = match pool.sessions.get(key).cloned() {
            Some(s) => {
                drop(pool);
                s.confirm_engine_switch()?
            }
            None => store.switch_confirm(id, WriteAs::Kit)?,
        };
        if !c.already {
            self.host.on_event(&AuditEvent::EngineSwitchConfirmed {
                key: key.clone(),
                by: by.to_owned(),
                dropped_bytes: c.dropped_bytes,
            });
        }
        Ok(super::Confirmed {
            key: key.clone(),
            already: c.already,
            dropped_rows: c.dropped_rows,
            dropped_bytes: c.dropped_bytes,
        })
    }

    /// The engine of the doc at `key`, and its pending switch if any. No load: its meta and its
    /// switch's marker. [`SessionError::NotFound`] without a doc at `key`.
    pub fn engine_info(&self, key: &DocKey) -> Result<super::EngineInfo> {
        let store = self.pool()?.store.clone().ok_or(SessionError::Released)?;
        let id = store
            .find(key)?
            .ok_or_else(|| SessionError::NotFound(key.clone()))?;
        let meta = store.meta(id)?;
        let pending = match store.switch_marker(id)? {
            None => None,
            Some(m) => {
                let mut changes_since = 0u64;
                store.scan_changes(id, |c| {
                    if c.seq > m.head {
                        changes_since += 1;
                    }
                    c.seq > m.head
                })?;
                Some(super::PendingSwitch {
                    from: super::live::engine_of(&m.from.engine, m.from.format),
                    at_ms: m.at_ms,
                    by: m.by,
                    head_at_switch: m.head,
                    changes_since,
                    parked_bytes: m.parked_bytes,
                    verified: m.verified,
                })
            }
        };
        Ok(super::EngineInfo {
            engine: super::live::engine_of(&meta.engine, meta.engine_format),
            pending,
        })
    }

    /// The keys of every doc with a pending engine switch (Settings; the rollback runbook:
    /// confirm each before going back to an older release).
    pub fn pending_switches(&self) -> Result<Vec<DocKey>> {
        let store = self.pool()?.store.clone().ok_or(SessionError::Released)?;
        Ok(store.pending_switches()?)
    }

    /// The doc at `key` is a text doc (a tier-0 doc is declined `not_text`, as a demotion of
    /// one is); [`SessionError::NotFound`] without one.
    fn text_only(&self, key: &DocKey) -> Result<()> {
        if self.tier0_already(key)? {
            return Err(SessionError::Declined(Declined {
                code: "not_text",
                message: "a tier-0 doc isn't live text: its engine isn't switched".into(),
            }));
        }
        Ok(())
    }

    /// After a switch or a revert closed `s`: out of the pool (the next open loads the doc
    /// again, on its engine now), and out of the cut queue.
    fn drop_switched(&self, key: &DocKey, s: &Arc<Session>) -> Result<()> {
        let mut pool = self.pool()?;
        if pool.sessions.get(key).is_some_and(|x| Arc::ptr_eq(x, s)) {
            pool.sessions.remove(key);
        }
        #[cfg(feature = "native")]
        pool.cut_queue.forget(&s.store_doc_id());
        Ok(())
    }

    /// The loaded blob doc for `key`, if any (never loads).
    pub fn get_blob(&self, key: &DocKey) -> Option<Arc<BlobSession>> {
        self.pool().ok()?.blob_sessions.get(key).cloned()
    }

    /// Run the stat check ([`Session::check_disk`]) on every loaded session with a file now,
    /// whatever the poll interval. Returns what each found.
    pub fn poll_disk(&self) -> Result<Vec<(DocKey, Result<DiskCheck>)>> {
        let mut out = Vec::new();
        for (k, s) in self.loaded()? {
            if matches!(s.file_path(), Ok(Some(_))) {
                out.push((k, s.check_disk()));
            }
        }
        Ok(out)
    }

    fn loaded(&self) -> Result<Vec<(DocKey, Arc<Session>)>> {
        Ok(self
            .pool()?
            .sessions
            .iter()
            .map(|(k, s)| (k.clone(), s.clone()))
            .collect())
    }

    /// Push the roster of the doc `conn` is in to it ([`Session::subscribe_roster`]): a full
    /// snapshot first, then deltas. [`SessionError::NotJoined`] when no loaded doc has it.
    pub fn subscribe_roster(&self, conn: ConnId) -> Result<Receiver<RosterEvent>> {
        let s = self
            .loaded()?
            .into_iter()
            .map(|(_, s)| s)
            .find(|s| s.has_conn(conn))
            .ok_or(SessionError::NotJoined { conn })?;
        s.subscribe_roster(conn)
    }

    /// Deliver every loaded doc's roster events that are due
    /// ([`super::Config::roster_interval_ms`]). Cheap when nobody subscribes: call it on a
    /// timer at least that often (`tick` calls it too). Returns how many docs it looked at.
    /// After a tick that wrote a doc back ([`TickReport::written`]): the release of freed
    /// memory ([`Config::release`], else the kit's own), once per
    /// [`Config::release_after_write_ms`] at most, and not when this tick's cut already ran it
    /// (v0.24). A write-back encodes and renders the whole doc; a Yrs doc makes no cut, so
    /// without this nothing returns what it freed.
    fn release_after_write(&self, rep: &mut TickReport) {
        let every = self.config.release_after_write_ms;
        if every == 0 || rep.written.is_empty() || rep.memory_released.is_some() {
            return;
        }
        // the plant: a write-back's tick releases nothing
        if crate::beta_plant::planted("write-release-skipped") {
            return;
        }
        let now = self.host.now_ms();
        let mut last = self
            .write_release_ms
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if last.is_some_and(|t| now.saturating_sub(t) < every) {
            return;
        }
        *last = Some(now);
        drop(last);
        rep.memory_released_after_write =
            Some(crate::memory::release_with(self.config.release.as_ref()));
    }

    pub fn flush_rosters(&self) -> usize {
        let Ok(sessions) = self.loaded() else {
            return 0;
        };
        let n = sessions.len();
        for (_, s) in sessions {
            // an unloaded or closed session has no subscribers left
            let _ = s.flush_roster();
        }
        // the holds index's deltas too: the rows marked since, and the expiries due
        self.holds.flush(self.host.now_ms());
        n
    }

    /// Link a tier-0 doc to the holds index (the plant `holds-skip-blob-docs`: it never is).
    fn attach_blob(&self, s: &Arc<BlobSession>) {
        if crate::beta_plant::planted("holds-skip-blob-docs") {
            return;
        }
        let weak = Arc::downgrade(s);
        let me: std::sync::Weak<dyn super::holds::HoldSource> = weak;
        s.attach_holds(&self.holds, me);
    }

    /// **The holds index now** (v0.29.1, `docs/SESSIONS.md`, "The holds index"): one row per
    /// (doc, participant) across every loaded doc, text, keyed and tier 0, watchers included,
    /// that `filter` takes, sorted by space, path and pid, at the index's last number. What
    /// is marked is read first. Memory only: a restart empties it.
    pub fn holds(&self, filter: &super::HoldsFilter) -> super::HoldsSnapshot {
        self.holds.snapshot(self.host.now_ms(), filter)
    }

    /// **Subscribe to the holds index** (v0.29.1): a [`super::HoldsEvent::Snapshot`] of the rows
    /// `filter` takes first, then the deltas, numbered in one order. Deliveries happen when the
    /// host drives them ([`SessionManager::flush_rosters`] or `tick`); a receiver that falls
    /// [`Config::roster_queue`] events behind gets a fresh `Snapshot` once it has room, instead
    /// of what it missed. Drop the receiver to unsubscribe. A host subscribes once, for its
    /// agents (`HoldsFilter::all().kind(ParticipantKind::Agent)`), and filters per viewer
    /// itself: a row goes only to someone who may read its doc (`docs/HOST.md`).
    pub fn subscribe_holds(&self, filter: super::HoldsFilter) -> Receiver<super::HoldsEvent> {
        self.holds.subscribe(self.host.now_ms(), filter)
    }

    /// The holds index counted (v0.29.1): rows by mode, held and watching, the docs with rows,
    /// and the loaded docs a hold pins (a doc with a held connection never unloads).
    pub fn holds_counts(&self, filter: &super::HoldsFilter) -> super::HoldsCounts {
        self.holds.counts(self.host.now_ms(), filter)
    }

    /// **End a participant everywhere** (v0.29.1): every connection of `pid`, and of every
    /// participant whose [`super::Participant::part_of`] is `pid` (its helpers), leaves every
    /// loaded doc, watchers included, with `reason` (a host's session end:
    /// [`super::LeaveReason::Ended`]; its removal: [`super::LeaveReason::Kicked`]). Each doc's
    /// roster gets its own `Left`; the holds index gets **one** [`super::HoldsEvent::Ended`]
    /// for all of them, after every earlier event about them. When it returns the index holds
    /// no row for `pid` or any of its helpers, in any doc. A host calls it when an agent's
    /// session ends, and refuses that session's calls from then on (a call already in flight
    /// could join again). Returns what ended (nothing held: no event).
    pub fn end_participant(&self, pid: &str, reason: super::LeaveReason) -> super::HoldsEnded {
        self.holds.end(pid, reason, self.host.now_ms())
    }

    /// Test builds: rows the holds index's flushes read so far.
    #[cfg(test)]
    pub(crate) fn holds_looked_for_tests(&self) -> u64 {
        self.holds.looked()
    }

    /// Test builds: every loaded doc's rows from its presence now, watchers included, never the
    /// index (what the index must equal), sorted by space, path and pid.
    #[cfg(test)]
    pub(crate) fn holds_fold_for_tests(&self) -> Vec<super::HoldRow> {
        let now = self.host.now_ms();
        let mut rows: Vec<super::HoldRow> = Vec::new();
        for (_, s) in self.loaded().unwrap_or_default() {
            rows.extend(s.hold_fold_for_tests(now));
        }
        for (_, s) in self.loaded_blobs().unwrap_or_default() {
            rows.extend(s.hold_fold_for_tests(now));
        }
        rows.sort_by(|a, b| {
            (&a.key.space, &a.key.path, &a.pid).cmp(&(&b.key.space, &b.key.path, &b.pid))
        });
        rows
    }

    /// Test builds: the holds index's own sizes (rows, expiry entries, linked docs).
    #[cfg(test)]
    pub(crate) fn holds_sizes_for_tests(&self) -> (usize, usize, usize) {
        self.holds.sizes()
    }

    /// The loaded session for `key`, if any (never loads).
    pub fn get(&self, key: &DocKey) -> Option<Arc<Session>> {
        self.pool().ok()?.sessions.get(key).cloned()
    }

    /// Rename a doc (`mv`): moves its store record, and the loaded session if there is one.
    pub fn rekey(&self, old: &DocKey, new: DocKey) -> Result<()> {
        Self::not_aside(old)?;
        Self::not_aside(&new)?;
        let mut pool = self.pool()?;
        let store = pool.store.clone().ok_or(SessionError::Released)?;
        if let Some(s) = pool.blob_sessions.get(old).cloned() {
            s.rekey(new.clone())?;
            pool.blob_sessions.remove(old);
            pool.blob_sessions.insert(new, s);
            return Ok(());
        }
        if let Some(s) = pool.sessions.get(old).cloned() {
            s.rekey(new.clone())?;
            pool.sessions.remove(old);
            pool.sessions.insert(new, s);
            return Ok(());
        }
        if let Some(notes) = pool.parked.remove(old) {
            pool.parked.insert(new.clone(), notes);
        }
        let id = store
            .find(old)?
            .ok_or_else(|| SessionError::NotFound(old.clone()))?;
        store.rekey(id, new)?;
        Ok(())
    }

    /// **Set a damaged text or structured doc aside** (`docs/SESSIONS.md`, "Setting a damaged
    /// document aside"): for one whose open, or a call on it, was refused `MPC-E503`. It leaves
    /// `key` with everything it has, so the next open of its file makes a fresh doc from what the
    /// file holds, and stays in the store under a key of the kit's own, listed by
    /// [`SessionManager::docs_aside`] until [`SessionManager::delete_doc`] lets it go.
    ///
    /// `pack` is the one its open is given: the call tries the load itself, and looks through the
    /// doc's records, so a healthy doc is refused (exit 2) and nothing happens to it. If the doc is
    /// open, what it has beyond its file is written to the file before its session closes
    /// ([`SessionError::Closed`]); what couldn't be is in the answer ([`SetAside::unwritten`]).
    /// On disk when it returns, all or nothing.
    pub fn set_aside(&self, pack: Arc<dyn Pack>, key: &DocKey) -> Result<SetAside> {
        let mut pool = self.pool()?;
        let store = pool.store.clone().ok_or(SessionError::Released)?;
        if pool.blob_sessions.contains_key(key) {
            return Err(SessionError::PackMismatch {
                stored: BLOB_DOC_PACK.to_owned(),
                pack: pack.schema().name.to_owned(),
            });
        }
        let id = Self::aside_id(&store, key)?;
        let loaded = pool.sessions.get(key).cloned();
        let refusal = match &loaded {
            Some(_) => None,
            None => {
                let (host, config) = (self.host.clone(), self.config.clone());
                let load = Session::load(host, config, pack, store.clone(), id, &self.keys);
                Self::damage(load.map(drop))?
            }
        };
        let what = Self::what_is_damaged(&store, id, refusal, key)?;
        let unwritten = match &loaded {
            Some(s) => s.close_aside(ASIDE_REASON)?.map(Unwritten::File),
            None => None,
        };
        pool.sessions.remove(key);
        // once the last words are written
        let unsaved = store.unsaved_changes(id);
        self.aside(&mut pool, &store, id, key, what, unsaved, unwritten)
    }

    /// [`SessionManager::set_aside`] for an any-file doc, with the pack its
    /// [`SessionManager::open_blob`] is given.
    pub fn set_aside_blob(&self, pack: Arc<dyn BlobPack>, key: &DocKey) -> Result<SetAside> {
        let blobs = self.blobs()?;
        let mut pool = self.pool()?;
        let store = pool.store.clone().ok_or(SessionError::Released)?;
        if let Some(s) = pool.sessions.get(key) {
            return Err(SessionError::PackMismatch {
                stored: s.schema_name().to_owned(),
                pack: BLOB_DOC_PACK.to_owned(),
            });
        }
        let id = Self::aside_id(&store, key)?;
        let loaded = pool.blob_sessions.get(key).cloned();
        let refusal = match &loaded {
            Some(_) => None,
            None => {
                let (host, config) = (self.host.clone(), self.config.clone());
                let load = BlobSession::load(host, config, blobs, pack, store.clone(), id);
                Self::damage(load.map(drop))?
            }
        };
        let what = Self::what_is_damaged(&store, id, refusal, key)?;
        let unwritten = match &loaded {
            Some(s) => s.close_aside(ASIDE_REASON)?.map(Unwritten::Version),
            None => None,
        };
        pool.blob_sessions.remove(key);
        // once the last words are written
        let unsaved = store.unsaved_changes(id);
        self.aside(&mut pool, &store, id, key, what, unsaved, unwritten)
    }

    fn aside_id(store: &DocStore, key: &DocKey) -> Result<crate::store::DocId> {
        Self::not_aside(key)?;
        let id = store.find(key)?;
        id.ok_or_else(|| SessionError::NotFound(key.clone()))
    }

    /// What a load that failed says is damaged; any other failure is the caller's. `None`: it
    /// loaded.
    fn damage(load: Result<()>) -> Result<Option<String>> {
        let Err(e) = load else {
            return Ok(None);
        };
        let rep = e.report();
        if rep.id() != "MPC-E503" {
            return Err(e);
        }
        let what = rep.detail("what").and_then(|w| w.as_str());
        Ok(Some(what.unwrap_or_default().to_owned()))
    }

    /// What is damaged in doc `id`: its load's word, or, for one that loads, its records'. A healthy
    /// one is refused.
    fn what_is_damaged(
        store: &DocStore,
        id: crate::store::DocId,
        refusal: Option<String>,
        key: &DocKey,
    ) -> Result<String> {
        if let Some(what) = refusal {
            return Ok(what);
        }
        let found = store.damaged_row(id)?;
        // the plant: a healthy doc goes too
        if found.is_none() && crate::beta_plant::planted("healthy-doc-set-aside") {
            return Ok(String::new());
        }
        found.ok_or_else(|| {
            SessionError::BadEdit(format!(
                "{} isn't damaged: only a document that refuses with MPC-E503 is set aside",
                key.path
            ))
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn aside(
        &self,
        pool: &mut Pool,
        store: &DocStore,
        id: crate::store::DocId,
        key: &DocKey,
        what: String,
        unsaved: UnsavedChanges,
        unwritten: Option<Unwritten>,
    ) -> Result<SetAside> {
        // its waiting notes are about a text the fresh doc doesn't have
        pool.parked.remove(key);
        let row = crate::store::AsideRow {
            was: key.clone(),
            at_ms: self.host.now_ms(),
            what,
            unsaved,
        };
        let mut out = store.move_aside(id, row)?;
        self.told_aside(key, &out);
        out.unwritten = unwritten;
        Ok(out)
    }

    fn told_aside(&self, key: &DocKey, out: &SetAside) {
        self.host.on_event(&AuditEvent::SetAside {
            key: key.clone(),
            aside: out.aside.clone(),
            what: out.what.clone(),
        });
    }

    /// Every doc set aside in the store, oldest first. The kit removes none by itself.
    pub fn docs_aside(&self) -> Result<Vec<SetAside>> {
        let store = self.pool()?.store.clone().ok_or(SessionError::Released)?;
        Ok(store.docs_aside()?)
    }

    /// The docs set aside whose file is at `path` of `space` or below it, by whole parts
    /// ([`SessionManager::keys_under`]); an empty path: the whole space, with those that can't say
    /// which file they were. **Whether a doc stands at that file now or not**, so this is what an
    /// erasure asks last, for one file or after a person's removal over a whole space: no purge
    /// searches these copies, and the owner has to hear how many there are.
    pub fn docs_aside_under(&self, space: &str, path: &str) -> Result<Vec<SetAside>> {
        let path = path.strip_suffix('/').unwrap_or(path);
        let below = format!("{path}/");
        let mut all = self.docs_aside()?;
        all.retain(|a| match &a.was {
            Some(w) => {
                w.space == space
                    && (path.is_empty() || w.path == path || w.path.starts_with(&below))
            }
            None => path.is_empty() && a.aside.space == space,
        });
        Ok(all)
    }

    /// Delete every copy of the file at `key` that was set aside, at once, all or none, on disk when
    /// it returns: what "erase its older copies too" does. The doc at `key` now, if there is one, is
    /// untouched. What went. (One that can't say which file it was is deleted by its own key,
    /// [`SessionManager::delete_doc`].)
    pub fn delete_aside_of(&self, key: &DocKey) -> Result<Vec<SetAside>> {
        let pool = self.pool()?;
        let store = pool.store.clone().ok_or(SessionError::Released)?;
        let gone = store
            .delete_aside_of(key, self.host.now_ms())
            .map_err(engine_refusal)?;
        // their chunked versions' segments, once their rows are gone, as a delete does
        if let Ok(blobs) = self.blobs() {
            for (id, a) in &gone {
                let _ = blobs.remove_doc_segments(&a.aside.space, *id);
            }
        }
        Ok(gone.into_iter().map(|(_, a)| a).collect())
    }

    /// The saved versions of the doc set aside at `aside`, oldest first: a text or structured
    /// doc's, or an any-file doc's. One that can't be read is in the list and says so.
    pub fn aside_versions(&self, aside: &DocKey) -> Result<Vec<AsideVersion>> {
        let (store, id) = self.aside_doc(aside)?;
        let mut out: Vec<AsideVersion> = store
            .version_infos(id)?
            .into_iter()
            .map(|v| AsideVersion {
                id: v.id,
                at_ms: v.at_ms,
                name: v.name,
                authors: v.authors,
                unreadable: v.unreadable,
                any_file: false,
            })
            .collect();
        out.extend(store.aside_blob_versions(id)?);
        Ok(out)
    }

    /// Version `vid` of the text or structured doc set aside at `aside`, as a file: `pack`'s
    /// encoding of it (without what a pack keeps of a file it doesn't model).
    pub fn aside_version(
        &self,
        pack: &dyn Pack,
        aside: &DocKey,
        vid: VersionId,
    ) -> Result<Vec<u8>> {
        let (store, id) = self.aside_doc(aside)?;
        let v = store.version(id, vid)?;
        // the file's settings: the version's own, else the doc's, else those of an empty file
        let codec = v.codec.or_else(|| store.meta(id).ok().map(|m| m.codec));
        let codec = codec.or_else(|| pack.decode(b"").ok().map(|c| c.codec));
        Ok(pack.encode(&v.content, &codec.unwrap_or_default())?)
    }

    /// Version `vid` of the any-file doc set aside at `aside`, copied to `out`, as
    /// [`BlobSession::file_at_to`] copies one: only `Ok` means the copy is good. Returns its bytes.
    pub fn aside_blob_version(
        &self,
        aside: &DocKey,
        vid: VersionId,
        out: &mut dyn std::io::Write,
    ) -> Result<u64> {
        let blobs = self.blobs()?;
        let (store, id) = self.aside_doc(aside)?;
        let v = store.blob_version(id, vid)?;
        let mut r = blobs.reader_of(&aside.space, id, &v.blob)?;
        std::io::copy(&mut r, out).map_err(|e| SessionError::Disk(e.to_string()))
    }

    fn aside_doc(&self, aside: &DocKey) -> Result<(Arc<DocStore>, crate::store::DocId)> {
        let store = self.pool()?.store.clone().ok_or(SessionError::Released)?;
        let id = store.find(aside)?.filter(|_| crate::store::is_aside(aside));
        let id = id.ok_or_else(|| SessionError::NotFound(aside.clone()))?;
        Ok((store, id))
    }

    /// No host's doc is at a key of the kit's own, and nothing opens the doc that is.
    fn not_aside(key: &DocKey) -> Result<()> {
        match crate::store::is_aside(key) {
            true => Err(SessionError::BadPath(
                "the path is the kit's own, of a document set aside".into(),
            )),
            false => Ok(()),
        }
    }

    /// The keys of every doc the store has at `path` or below it, loaded or not, in pages
    /// ([`DocStore::keys_under`]). Never loads anything.
    pub fn keys_under(
        &self,
        space: &str,
        path: &str,
        after: Option<&str>,
        limit: usize,
    ) -> Result<crate::store::KeysPage> {
        let store = self.pool()?.store.clone().ok_or(SessionError::Released)?;
        Ok(store.keys_under(space, path, after, limit)?)
    }

    /// The keys of every loaded doc, text and tier 0, sorted by space then path. Never
    /// loads anything. (Empty if the pool is broken, as after a panic inside it.)
    pub fn loaded_keys(&self) -> Vec<DocKey> {
        let Ok(pool) = self.pool() else {
            return Vec::new();
        };
        let mut keys: Vec<DocKey> = pool
            .sessions
            .keys()
            .chain(pool.blob_sessions.keys())
            .cloned()
            .collect();
        keys.sort_by(|a, b| (&a.space, &a.path).cmp(&(&b.space, &b.path)));
        keys
    }

    /// The host's periodic rights re-check over every loaded doc, text and tier
    /// 0: each session's `recheck_rights` ([`Session::recheck_rights`],
    /// [`BlobSession::recheck_rights`]), so participants who lost read leave. Returns each
    /// pid whose rights changed, with its doc, sorted by doc. A session that fails is
    /// skipped and reported as [`AuditEvent::RecheckFailed`]; one that closed meanwhile
    /// (unloaded, released, deleted) is simply skipped. Never loads anything.
    pub fn recheck_rights(&self) -> Vec<(DocKey, RightsChange)> {
        let (text, blobs) = match (self.loaded(), self.loaded_blobs()) {
            (Ok(t), Ok(b)) => (t, b),
            _ => return Vec::new(),
        };
        let mut done: Vec<(DocKey, Result<Vec<RightsChange>>)> = text
            .into_iter()
            .map(|(k, s)| (k, s.recheck_rights()))
            .chain(blobs.into_iter().map(|(k, s)| (k, s.recheck_rights())))
            .collect();
        done.sort_by(|a, b| (&a.0.space, &a.0.path).cmp(&(&b.0.space, &b.0.path)));
        let mut out = Vec::new();
        for (key, r) in done {
            match r {
                Ok(changes) => out.extend(changes.into_iter().map(|c| (key.clone(), c))),
                Err(
                    SessionError::Unloaded
                    | SessionError::Released
                    | SessionError::Deleted
                    | SessionError::Closed { .. },
                ) => {}
                Err(e) => self.host.on_event(&AuditEvent::RecheckFailed {
                    key,
                    error: e.to_string(),
                }),
            }
        }
        out
    }

    /// Close the live session of the doc at `key` (text or tier 0) now, **even with members**:
    /// the host switched its file type off, for instance. Nothing acknowledged is lost: a pending
    /// write-back is written first. Every roster subscription gets [`RosterEvent::Closed`] as its
    /// last event, the host gets [`AuditEvent::SessionClosed`] naming the connections, and every
    /// later call on the closed session, `file_changed` included, fails with
    /// [`SessionError::Closed`] (`reason`, the host's code). Outside saves are no longer merged:
    /// the session is out of the pool, so `tick` no longer reaches it; the next open takes a
    /// save made meanwhile in as an ordinary outside save. Waiting outside-save notes are kept
    /// for that open, as on an unload. A native doc with changes since its last cut is cut first,
    /// as on a clean unload (counted against the cut queue's duty, reported at the next tick).
    /// The kit doesn't remember the close: opening again is the host's decision. Returns whether
    /// a session was loaded.
    pub fn close(&self, key: &DocKey, reason: &'static str) -> Result<bool> {
        let mut pool = self.pool()?;
        if let Some(s) = pool.sessions.remove(key) {
            // a native doc leaving memory is cut first, as on a clean unload
            #[cfg(feature = "native")]
            let cut = self.close_cut(&mut pool, key, &s);
            let waiting = s.close_by_host(reason);
            self.park_notes(&mut pool, key, waiting);
            // then the release, as on a clean unload
            drop(s);
            #[cfg(feature = "native")]
            if cut {
                self.release_after_leaving(&mut pool);
            }
            Self::barrier(&pool, "close")?;
            return Ok(true);
        }
        if let Some(s) = pool.blob_sessions.remove(key) {
            s.close_by_host(reason);
            Self::barrier(&pool, "close")?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Make every change so far durable now ([`crate::store::CommitDurability::Grouped`]): one
    /// commit that waits for the disk when a group is waiting; nothing to do at
    /// [`crate::store::CommitDurability::Immediate`] (the default), where every change is
    /// durable when its call returns. What an agent that must know its change survived asks
    /// for. At either durability a store a commit failed at the disk in is reopened first, as
    /// the tick does.
    pub fn flush(&self) -> Result<()> {
        self.roll_back()?;
        let pool = self.pool()?;
        if pool.store.is_none() {
            return Err(SessionError::Released);
        }
        Self::barrier(&pool, "flush")
    }

    /// Change when the store's commits reach the disk, now, with no restart
    /// ([`crate::store::CommitDurability`]: a host's "every change on disk" or "grouped
    /// saves"). Every change before the call is made durable first, as by
    /// [`SessionManager::flush`], so [`SessionManager::durable_through`] is at least the
    /// store's commits before the call when it returns; every change after it is made under
    /// `commit`: at `Immediate` each is durable when its call returns
    /// ([`crate::session::EditResult::durable`]); grouped, they group under the new bounds from
    /// the next change. A change in flight on another thread commits wholly under the setting
    /// it began with; none commits under a half-made one. The same setting again is a flush.
    /// [`SessionManager::config_now`] (and `capabilities` from it) then lists the new setting.
    /// Refused [`SessionError::Released`] on a released manager, and `MPC-E526`
    /// `store_recovering` (exit 1: retry after the next [`SessionManager::tick`]) while a
    /// commit that failed at the disk waits for the store's reopen; on any refusal the setting
    /// is as it was.
    pub fn set_commit_durability(&self, commit: crate::store::CommitDurability) -> Result<()> {
        let pool = self.pool()?;
        let store = pool.store.as_ref().ok_or(SessionError::Released)?;
        store.set_commit_durability(commit)?;
        Ok(())
    }

    /// How many of the store's commits since its open don't wait for the disk
    /// ([`DocStore::durable_through`]). Equal to [`DocStore::commits`] at
    /// [`crate::store::CommitDurability::Immediate`]. After a commit failed at the disk and the
    /// store was reopened ([`AuditEvent::StoreRolledBack`]) the commits that failure lost are
    /// counted too: to know whether one change is on disk, ask [`SessionManager::commit_state`].
    pub fn durable_through(&self) -> Result<u64> {
        let pool = self.pool()?;
        let store = pool.store.as_ref().ok_or(SessionError::Released)?;
        Ok(store.durable_through())
    }

    /// `change` run, its result, and the mark of the commit it made ([`DocStore::marked`]): keep
    /// the mark with the change, and ask [`SessionManager::commit_state`] whether it is on disk.
    /// `change` is any call on this manager's docs that writes
    /// (`manager.marked(|| session.edit(conn, edits, None))`). Refused
    /// [`SessionError::Released`] on a released manager, and `change` isn't run then. When
    /// `change` itself is refused, its mark says nothing.
    pub fn marked<T>(&self, change: impl FnOnce() -> T) -> Result<(T, crate::store::CommitMark)> {
        // not under the pool lock: the change takes it
        let store = self.pool()?.store.clone().ok_or(SessionError::Released)?;
        Ok(store.marked(change))
    }

    /// Where the change at `mark` ([`SessionManager::marked`]) stands
    /// ([`DocStore::commit_state`]): on disk; waiting for it (grouped commits: its group's
    /// commit, at the latest a [`SessionManager::flush`]); or lost with a commit that failed at
    /// the disk. A lost change is gone from the doc too, once the next
    /// [`SessionManager::tick`] or flush reloads it.
    pub fn commit_state(
        &self,
        mark: crate::store::CommitMark,
    ) -> Result<crate::store::CommitState> {
        let pool = self.pool()?;
        let store = pool.store.as_ref().ok_or(SessionError::Released)?;
        Ok(store.commit_state(mark))
    }

    /// After a commit failed at the disk ([`DocStore::rollback_pending`]), at either durability:
    /// the store reopened at its durable prefix, [`AuditEvent::StoreRolledBack`], and every
    /// live doc reloaded from it ([`AuditEvent::RolledBack`] each; a tier-0 doc is closed
    /// before the reopen and reloads at its next open). Until then the store refuses every
    /// transaction. One reopen a call: a reopen the disk refuses too is this call's error, and
    /// the next tick or flush tries again. Nothing to do otherwise. The plant
    /// `failed-commit-not-reopened` leaves the store as the failure left it.
    fn roll_back(&self) -> Result<()> {
        let mut pool = self.pool()?;
        let Some(store) = pool.store.clone() else {
            return Ok(());
        };
        if !store.rollback_pending() || crate::beta_plant::planted("failed-commit-not-reopened") {
            return Ok(());
        }
        // the tier-0 sessions close first, while the store still refuses every transaction:
        // closed after the reopen, a call between the reopen and their close would read or
        // write a doc that holds what the store lost (a close's write-back is refused then too,
        // so no file is written from a lost version). The plant `rollback-closes-blobs-late`
        // closes them after the reloads
        let late = crate::beta_plant::planted("rollback-closes-blobs-late");
        if !late {
            Self::close_rolled_back_blobs(&mut pool);
        }
        store.reopen_in_place()?;
        self.host.on_event(&AuditEvent::StoreRolledBack {
            error: "a commit failed at the disk".into(),
        });
        // test builds: a call made between the reopen and the reloads (as another thread's
        // can be: the docs' calls don't take the pool lock), refused by each doc's rollback
        // epoch until its reload (`store/group.rs`)
        #[cfg(test)]
        if let Some(f) = BETWEEN_REOPEN_AND_RELOAD.with(|h| h.borrow_mut().take()) {
            f();
        }
        // the plant: the live docs keep what the store lost
        if !crate::beta_plant::planted("rollback-keeps-live-docs") {
            Self::reload_rolled_back(&mut pool);
        }
        if late {
            Self::close_rolled_back_blobs(&mut pool);
        }
        Ok(())
    }

    /// [`SessionManager::roll_back`]: every live text doc reloaded from the reopened store. Each
    /// is asked for at once and waited for, under the pool's lock, as long as a move waits at most
    /// for a doc: one whose call holds it longer (a slow or hung disk) is taken out instead
    /// ([`Session::retire`]) and loads afresh at its next open, so nobody else waits for it. The
    /// plant `rollback-waits-for-each-doc` waits for each however long its call takes.
    fn reload_rolled_back(pool: &mut Pool) {
        if crate::beta_plant::planted("rollback-waits-for-each-doc") {
            for s in pool.sessions.values() {
                s.reload_rolled_back();
            }
            return;
        }
        let docs: Vec<(DocKey, Arc<Session>)> = pool
            .sessions
            .iter()
            .map(|(k, s)| (k.clone(), s.clone()))
            .collect();
        let asked: Vec<_> = docs.iter().map(|(_, s)| s.ask_hold()).collect();
        let end = std::time::Instant::now() + moves::BUSY_AFTER;
        for (a, (key, s)) in asked.into_iter().zip(&docs) {
            match a.until_any(end) {
                Some(held) => s.reload_rolled_back_held(held),
                None => {
                    s.retire();
                    pool.sessions.remove(key);
                    pool.retired.push(Retired::Text(s.clone()));
                }
            }
        }
    }

    /// The docs taken out while a call held them (`Pool::retired`): each whose call has
    /// ended is closed as it is and leaves the list; the others stay for the next tick.
    fn sweep_retired(pool: &mut Pool) {
        let now = std::time::Instant::now();
        pool.retired.retain(|r| match r {
            Retired::Text(s) => match s.ask_hold().until_any(now) {
                Some(held) => {
                    s.close_held_as_is(held);
                    false
                }
                None => true,
            },
            Retired::Blob(s) => match s.ask_hold().until_any(now) {
                Some(held) => {
                    s.close_held_as_is(held);
                    false
                }
                None => true,
            },
        });
    }

    /// Test builds: how many docs `Pool::retired` holds.
    #[cfg(test)]
    pub(crate) fn retired_for_tests(&self) -> usize {
        self.pool().map(|p| p.retired.len()).unwrap_or(0)
    }

    /// Grouped commits, a commit failed at the disk ([`SessionManager::roll_back`]): every
    /// tier-0 session closes; its doc reloads at its next open.
    fn close_rolled_back_blobs(pool: &mut Pool) {
        for (_, s) in pool.blob_sessions.drain() {
            s.close(SessionError::Broken(
                "a commit failed at the disk; the doc reloads at its next open".into(),
            ));
        }
    }

    /// A barrier (grouped commits, [`crate::store::CommitDurability::Grouped`]): every commit
    /// so far made durable, before a doc leaves memory or the store is let go.
    fn barrier(pool: &Pool, name: &str) -> Result<()> {
        if let Some(store) = &pool.store {
            store.flush_barrier(name)?;
        }
        Ok(())
    }

    /// [`SessionManager::close`] for every loaded doc `pick` names, given its key and its pack
    /// (the text pack's schema name, or [`BLOB_DOC_PACK`] for a tier-0 doc). Returns the keys
    /// closed, sorted by space then path.
    pub fn close_where(
        &self,
        reason: &'static str,
        pick: impl Fn(&DocKey, &str) -> bool,
    ) -> Result<Vec<DocKey>> {
        let mut pool = self.pool()?;
        let mut keys: Vec<DocKey> = pool
            .sessions
            .iter()
            .filter(|(k, s)| pick(k, s.schema_name()))
            .map(|(k, _)| k.clone())
            .chain(
                pool.blob_sessions
                    .keys()
                    .filter(|k| pick(k, BLOB_DOC_PACK))
                    .cloned(),
            )
            .collect();
        keys.sort_by(|a, b| (&a.space, &a.path).cmp(&(&b.space, &b.path)));
        for k in &keys {
            if let Some(s) = pool.sessions.remove(k) {
                #[cfg(feature = "native")]
                let cut = self.close_cut(&mut pool, k, &s);
                let waiting = s.close_by_host(reason);
                self.park_notes(&mut pool, k, waiting);
                drop(s);
                #[cfg(feature = "native")]
                if cut {
                    self.release_after_leaving(&mut pool);
                }
            } else if let Some(s) = pool.blob_sessions.remove(k) {
                s.close_by_host(reason);
            }
        }
        if !keys.is_empty() {
            Self::barrier(&pool, "close")?;
        }
        Ok(keys)
    }

    /// Delete the doc at `key` (text or tier 0) for good: a loaded session is closed first
    /// (its participants get [`AuditEvent::DocDeleted`]; later calls on it fail with
    /// [`SessionError::Deleted`]), then every kit row of the doc is erased in one store
    /// transaction ([`DocStore::delete_doc`]: a blob doc's blob references are released,
    /// so blob GC removes unreferenced blobs after its grace). The file on disk, if any,
    /// and the host's table are the host's: the kit neither writes nor removes them.
    /// [`SessionError::NotFound`] when there is no doc at `key`. On a store error nothing is
    /// erased (the closed session reopens on the next `open`).
    pub fn delete_doc(&self, key: &DocKey) -> Result<()> {
        let mut pool = self.pool()?;
        let store = pool.store.clone().ok_or(SessionError::Released)?;
        let id = store
            .find(key)?
            .ok_or_else(|| SessionError::NotFound(key.clone()))?;
        // a doc another engine wrote is refused, as on open (MPC-E520), before anything
        // closes; the store checks again in its transaction (v0.10.1)
        // (a doc whose own row doesn't decode, set aside or not: it goes as it is)
        match store.meta(id) {
            Ok(meta) => DocStore::check_owned(&meta).map_err(engine_refusal)?,
            Err(crate::store::StoreError::Corrupt(_)) => {}
            Err(e) => return Err(e.into()),
        }
        pool.parked.remove(key);
        if let Some(s) = pool.sessions.remove(key) {
            s.close_deleted();
        }
        if let Some(s) = pool.blob_sessions.remove(key) {
            s.close_deleted();
        }
        store
            .delete_doc_at(id, Some(key), self.host.now_ms())
            .map_err(engine_refusal)?;
        // the doc's chunked versions' segments, once their rows are gone (a failure leaves
        // files no row names, which `gc` removes)
        if let Ok(blobs) = self.blobs() {
            let _ = blobs.remove_doc_segments(&key.space, id);
        }
        Ok(())
    }

    /// Remove every row the store holds under id `id` when **no doc has that id**: what is left of
    /// a doc whose own row was lost to damage ([`DocStore::ownerless_rows`] names them), where
    /// there is no doc to delete. Also the way out of a block [`DocStore::rewrite_blockers`] names
    /// with no key. The kit never removes them on its own: they may be the last copy of the doc, so
    /// a host asks only once a person gave them up (a copy of the store file keeps them).
    ///
    /// Erases what [`SessionManager::delete_doc`] erases, in one transaction that waits for the
    /// disk: the id's rows in every per-doc table, with its path entry if that survived and its
    /// nonces; its blobs' references are released, so a blob another doc uses stays and one
    /// nothing uses goes after the usual grace. Raises one [`AuditEvent::OwnerlessRowsRemoved`].
    /// Refused ([`SessionError::BadEdit`], nothing written) when a doc has the id (delete the doc
    /// instead), when `ownerless_rows` doesn't name it, and, in a build without the native engine,
    /// when there are engine records under it; refused as newer (`MPC-E502`) when a newer version
    /// wrote them. The bytes leave the file at its next rewrite: a purge's, or
    /// [`DocStore::rewrite_file`].
    pub fn remove_ownerless_rows(
        &self,
        id: crate::store::DocId,
    ) -> Result<crate::store::OwnerlessRowsRemoved> {
        use crate::store::OwnerlessRemoval;
        let store = self.pool()?.store.clone().ok_or(SessionError::Released)?;
        let refused = |why: String| SessionError::BadEdit(format!("{why}; nothing was removed"));
        match store.remove_ownerless_rows(id, self.host.now_ms())? {
            OwnerlessRemoval::Removed(gone) => {
                // its chunked versions' segments, as `delete_doc` removes a doc's
                if let Ok(blobs) = self.blobs() {
                    let _ = blobs.remove_ownerless_segments(id);
                }
                self.host.on_event(&AuditEvent::OwnerlessRowsRemoved {
                    id,
                    key: gone.key.clone(),
                    rows: gone.rows,
                    bytes: gone.bytes,
                });
                Ok(gone)
            }
            OwnerlessRemoval::HasDoc(key) => Err(refused(format!(
                "id {id} is the doc at {}/{}: delete the doc instead",
                key.space, key.path
            ))),
            OwnerlessRemoval::NotListed => Err(refused(format!("no rows are under id {id}"))),
            OwnerlessRemoval::NeedsEngine => Err(refused(format!(
                "id {id} holds engine records, which this build has no engine to read: use a \
                 build with the native engine"
            ))),
        }
    }

    /// Delete every doc in `space`, as [`SessionManager::delete_doc`] does: loaded sessions
    /// close first, then one store transaction erases them all
    /// ([`DocStore::delete_space`]). The space's blob key stays
    /// ([`BlobStore::purge_space_key`] destroys it and every blob in the space at once).
    /// Returns the keys deleted.
    pub fn delete_space(&self, space: &str) -> Result<Vec<DocKey>> {
        let mut pool = self.pool()?;
        let store = pool.store.clone().ok_or(SessionError::Released)?;
        // a space holding a doc another engine wrote is refused whole (MPC-E520), before
        // anything closes; the store checks again in its transaction (v0.10.1)
        store.check_space_owned(space).map_err(engine_refusal)?;
        let in_space = |k: &DocKey| k.space == space;
        pool.parked.retain(|k, _| !in_space(k));
        let text: Vec<DocKey> = pool
            .sessions
            .keys()
            .filter(|k| in_space(k))
            .cloned()
            .collect();
        for k in text {
            if let Some(s) = pool.sessions.remove(&k) {
                s.close_deleted();
            }
        }
        let blobs: Vec<DocKey> = pool
            .blob_sessions
            .keys()
            .filter(|k| in_space(k))
            .cloned()
            .collect();
        for k in blobs {
            if let Some(s) = pool.blob_sessions.remove(&k) {
                s.close_deleted();
            }
        }
        let gone = store
            .delete_space_ids(space, self.host.now_ms())
            .map_err(engine_refusal)?;
        // the docs' chunked versions' segments, once their rows are gone, in the same step (a
        // failure leaves files no row names, which `gc` removes)
        if let Ok(blobs) = self.blobs() {
            if !planted_leaves_segments() {
                for (id, _) in &gone {
                    let _ = blobs.remove_doc_segments(space, *id);
                }
            }
        }
        Ok(gone.into_iter().map(|(_, k)| k).collect())
    }

    /// Close idle connections in every loaded session ([`Session::expire_idle`]).
    /// Returns the connections that left, with doc and pid. Driven by the host's clock.
    pub fn expire_idle(&self) -> Result<Vec<(DocKey, ConnId, String)>> {
        let sessions: Vec<(DocKey, Arc<Session>)> = self
            .pool()?
            .sessions
            .iter()
            .map(|(k, s)| (k.clone(), s.clone()))
            .collect();
        let mut out = Vec::new();
        for (k, s) in sessions {
            match s.expire_idle() {
                Ok(gone) => out.extend(gone.into_iter().map(|(c, p)| (k.clone(), c, p))),
                Err(SessionError::Unloaded | SessionError::Released) => {}
                // a session that closed on damage is that doc's: it stops no other doc's tick,
                // whose report names it (`TickReport::errors`)
                Err(SessionError::Broken(_)) => {}
                Err(e) => return Err(e),
            }
        }
        for (k, s) in self.loaded_blobs()? {
            match s.expire_idle() {
                Ok(gone) => out.extend(gone.into_iter().map(|(c, p)| (k.clone(), c, p))),
                Err(SessionError::Unloaded | SessionError::Released) => {}
                Err(SessionError::Broken(_)) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(out)
    }

    /// Unload sessions unused for [`Config::idle_unload_ms`] that are unloadable (no
    /// participants, no outside handle). Compacts a long log first. Returns how many went.
    pub fn unload_idle(&self) -> Result<usize> {
        let now = self.host.now_ms();
        let mut pool = self.pool()?;
        self.sweep_parked(&mut pool);
        let idle: Vec<DocKey> = pool
            .sessions
            .iter()
            .filter(|(_, s)| {
                Self::unloadable(s)
                    && now.saturating_sub(s.last_used_ms()) >= self.config.idle_unload_ms
            })
            .map(|(k, _)| k.clone())
            .collect();
        for k in &idle {
            self.unload(&mut pool, k);
        }
        let idle_blobs: Vec<DocKey> = pool
            .blob_sessions
            .iter()
            .filter(|(_, s)| {
                Arc::strong_count(s) == 1
                    && s.pool_info() == Some(0)
                    && now.saturating_sub(s.last_used_ms()) >= self.config.idle_unload_ms
            })
            .map(|(k, _)| k.clone())
            .collect();
        for k in &idle_blobs {
            if let Some(s) = pool.blob_sessions.remove(k) {
                s.close(SessionError::Unloaded);
                pool.unloaded_total += 1;
            }
        }
        Ok(idle.len() + idle_blobs.len())
    }

    /// The kit's production timers (process-wide, [`crate::timers`]): every path's count,
    /// times and p50/p95/p99. Off by default: [`crate::timers::set_enabled`].
    pub fn timers(&self) -> crate::timers::Snapshot {
        crate::timers::snapshot()
    }

    /// Pool totals, for the host's doctor/status.
    pub fn stats(&self) -> Result<PoolStats> {
        let blob = match &self.blobs {
            Some(b) => b.stats()?,
            None => Default::default(),
        };
        let pool = self.pool()?;
        Ok(PoolStats {
            blob_sessions: pool.blob_sessions.len(),
            blob_count: blob.blobs,
            blob_bytes: blob.bytes,
            blob_unreferenced_bytes: blob.unreferenced_bytes,
            loaded: pool.sessions.len(),
            estimated_bytes: pool
                .sessions
                .values()
                .filter_map(|s| s.pool_info())
                .map(|(_, b)| b)
                .sum(),
            budget_bytes: self.config.memory_budget_bytes,
            unloaded_total: pool.unloaded_total,
        })
    }

    /// Process hand-off: write back every file, close every session (handles the host
    /// still holds fail with [`SessionError::Released`]) and drop the kit's store handles. Once the host drops its
    /// own `Arc<DocStore>`, the store file is unlocked for the next process.
    pub fn release(&self) -> Result<()> {
        let mut pool = self.pool()?;
        for (_, s) in pool.sessions.drain() {
            s.close(SessionError::Released, false);
        }
        pool.parked.clear();
        for (_, s) in pool.blob_sessions.drain() {
            s.close(SessionError::Released);
        }
        // the store let go durable (grouped commits)
        let flushed = Self::barrier(&pool, "release");
        pool.store = None;
        flushed
    }

    fn unloadable(s: &Arc<Session>) -> bool {
        // only the pool holds it, and nobody is in it
        Arc::strong_count(s) == 1 && s.pool_info().is_some_and(|(n, _)| n == 0)
    }

    fn unload(&self, pool: &mut Pool, key: &DocKey) {
        if let Some(s) = pool.sessions.remove(key) {
            // a native doc's clean unload cuts it first (pool, then session: the lock order)
            #[cfg(feature = "native")]
            let cut = self.unload_cut(pool, key, &s);
            let waiting = s.close(SessionError::Unloaded, true);
            pool.unloaded_total += 1;
            self.park_notes(pool, key, waiting);
            // the doc's memory is freed once its session goes: then the release, as after a
            // queued cut
            drop(s);
            #[cfg(feature = "native")]
            if cut {
                self.release_after_leaving(pool);
            }
            // the doc leaves memory durable (grouped commits)
            if let Err(e) = Self::barrier(pool, "unload") {
                pool.unload_cut_errors.push((key.clone(), e));
            }
        }
    }

    /// The hold and the total: text past [`Config::outside_note_text_keep_ms`] goes, and the
    /// oldest text past [`PARKED_TEXT_MAX`]; a fact past the revert window goes too.
    fn sweep_parked(&self, pool: &mut Pool) {
        let now = self.host.now_ms();
        let (keep, facts) = (
            self.config.outside_note_text_keep_ms,
            self.config.revert_keep_ms,
        );
        let mut held: Vec<(u64, usize)> = Vec::new();
        let mut total = 0usize;
        for m in pool.parked.values_mut() {
            for q in m.values_mut() {
                q.retain(|n| {
                    n.overwrite
                        .as_ref()
                        .map_or(true, |o| now.saturating_sub(o.at_ms) <= facts)
                });
                for o in q.iter_mut().filter_map(|n| n.overwrite.as_mut()) {
                    if !o.withheld && now.saturating_sub(o.at_ms) > keep {
                        o.strip();
                    }
                    let b = o.text_bytes();
                    if b > 0 {
                        total += b;
                        held.push((o.at_ms, b));
                    }
                }
            }
            m.retain(|_, q| !q.is_empty());
        }
        pool.parked.retain(|_, m| !m.is_empty());
        if total <= PARKED_TEXT_MAX {
            return;
        }
        held.sort_unstable();
        let mut cutoff = 0;
        for (at, b) in held {
            if total <= PARKED_TEXT_MAX {
                break;
            }
            total -= b;
            cutoff = at;
        }
        for o in pool
            .parked
            .values_mut()
            .flat_map(HashMap::values_mut)
            .flatten()
            .filter_map(|n| n.overwrite.as_mut())
            .filter(|o| o.at_ms <= cutoff)
        {
            o.strip();
        }
    }

    /// Keep `waiting` for this doc's next session. Bounded; a drop is audited, never silent.
    fn park_notes(&self, pool: &mut Pool, key: &DocKey, mut waiting: HashMap<String, Vec<Note>>) {
        waiting.retain(|_, q| !q.is_empty());
        if waiting.is_empty() {
            return;
        }
        pool.parked.insert(key.clone(), waiting);
        self.sweep_parked(pool);
        while pool.parked.len() > PARKED_DOCS_MAX {
            let latest = |m: &HashMap<String, Vec<Note>>| {
                m.values()
                    .flatten()
                    .filter_map(|n| n.overwrite.as_ref())
                    .map(|o| o.at_ms)
                    .max()
                    .unwrap_or(0)
            };
            let Some(old) = pool
                .parked
                .iter()
                .min_by_key(|(_, m)| latest(m))
                .map(|(k, _)| k.clone())
            else {
                return;
            };
            let gone = pool
                .parked
                .remove(&old)
                .map_or(0, |m| m.values().map(Vec::len).sum::<usize>());
            self.host.on_event(&AuditEvent::OutsideOverride {
                key: old,
                change: 0,
                rule: "notes_dropped",
                region: format!("{gone} notes"),
                by: None,
                version: None,
            });
        }
    }

    /// While over budget, unload the least recently used unloadable session (never `keep`).
    fn enforce_budget(&self, pool: &mut Pool, keep: Option<&DocKey>) {
        loop {
            let total: u64 = pool
                .sessions
                .values()
                .filter_map(|s| s.pool_info())
                .map(|(_, b)| b)
                .sum();
            if total <= self.config.memory_budget_bytes {
                return;
            }
            let victim = pool
                .sessions
                .iter()
                .filter(|(k, s)| Some(*k) != keep && Self::unloadable(s))
                .min_by_key(|(_, s)| s.last_used_ms())
                .map(|(k, _)| k.clone());
            match victim {
                Some(k) => self.unload(pool, &k),
                None => return, // over budget, but everything loaded is in use
            }
        }
    }
}

/// A file with more than one name (a hard link) isn't opened live: edits
/// through one name would change the others unseen. [`Declined`] `hard_linked`
/// (`MPC-E412`).
fn hard_linked(links: u64) -> Result<()> {
    if links > 1 {
        return Err(SessionError::Declined(Declined {
            code: "hard_linked",
            message: format!(
                "the file has {links} names (hard links); live edits through one would change \
                 the others unseen"
            ),
        }));
    }
    Ok(())
}

/// The file at `path` opened for reading beneath `root` (`disk::open`: no link followed at any
/// component), checked as `open_file` checks it, on the handle: `None` when it is missing;
/// [`SessionError::BadPath`] (`MPC-E411`) for a link anywhere below the root, something that
/// isn't a regular file, or a path outside the root; `Declined` `hard_linked` (`MPC-E412`) when
/// the handle's own stat counts more than one name.
fn open_beneath(path: &Path, root: &Path) -> Result<Option<disk::Opened>> {
    let opened = disk::open(path, root).map_err(|e| disk::failed(&shown_path(path, root), &e))?;
    match opened {
        Ok(f) => {
            hard_linked(f.links)?;
            Ok(Some(f))
        }
        Err(Probe::Missing) => Ok(None),
        Err(p) => Err(probe_error(path, root, &p)),
    }
}

/// [`open_beneath`]'s checks without opening the file (`disk::probe`).
fn probe_beneath(path: &Path, root: &Path) -> Result<()> {
    let probed = disk::probe(path, root).map_err(|e| disk::failed(&shown_path(path, root), &e))?;
    match probed {
        Probe::File { links, .. } => hard_linked(links),
        Probe::Missing => Ok(()),
        p => Err(probe_error(path, root, &p)),
    }
}

/// Whether the planted fault [`crate::differential::ChunkPlant::DeleteSpaceLeavesSegments`] is
/// on (test builds only).
fn planted_leaves_segments() -> bool {
    plant_on!(
        crate::differential::chunk_plant()
            == Some(crate::differential::ChunkPlant::DeleteSpaceLeavesSegments)
    )
}

/// A store's refusal of another engine's doc ([`StoreError::ForeignEngine`]) as the
/// session's, the error opening it gives ([`SessionError::EngineMismatch`], `MPC-E520`); a
/// native doc's on a build without the native engine as its own variant
/// ([`SessionError::NativeEngineMissing`], `MPC-E169`).
fn engine_refusal(e: crate::store::StoreError) -> SessionError {
    match e {
        crate::store::StoreError::ForeignEngine {
            stored,
            stored_format,
        } => SessionError::EngineMismatch {
            stored,
            stored_format,
            engine: crate::engine::ENGINE_NAME.to_owned(),
            engine_format: crate::engine::ENGINE_FORMAT,
        },
        e => e.into(),
    }
}

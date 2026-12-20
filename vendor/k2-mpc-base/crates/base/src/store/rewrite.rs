//! Rewriting the store into a fresh file: what makes a purge leave no bytes behind
//! ("pages rewritten, not marked free").
//!
//! **Why not redb's compaction.** `Database::compact` relocates live pages towards the
//! start of the file and truncates the tail. It does not zero freed pages: a page freed by
//! a delete, or left behind by copy-on-write (redb never updates a page in place), keeps its
//! old bytes until a later write happens to reuse it, and compaction only moves *live*
//! pages, so stale copies below the new end of the file survive it. The tests show a deleted
//! row's bytes are still in the file after it is deleted.
//!
//! **What this does instead.** [`DocStore::rewrite_file`] copies every row of every kit
//! table into a new redb file beside the store (`<file>.rewrite`), commits it (durable),
//! renames it over the store file (atomic: the path names the old store or the new one,
//! never a partial one) and syncs the folder; then the old file's handle is closed. The new
//! file is written only from rows that exist at that moment, so no byte of a row deleted or
//! redacted before it can be in it. A crash before the rename leaves the old store whole
//! and a stray temp file, which [`DocStore::open`] removes.
//!
//! **What it doesn't reach.** The old file's disk blocks are released to the file system,
//! not overwritten: they stay readable to raw-device forensics until reused, and in APFS
//! snapshots, Time Machine and other backups taken before (the "not reached" list). The
//! kit's process memory is not scrubbed.
//!
//! It holds the store's write guard for its whole length: every other store call waits.
//! Its cost is a full copy of the store, so it is for purges (rare), not routine use.

use std::path::{Path, PathBuf};

use redb::{Database, MultimapTableHandle, ReadTransaction, TableDefinition, TableHandle};

use super::blob::{BLOBS, BLOB_SPACES};
use super::{DocRows, DocStore, StoreError, DOC_TABLES, HOST, META, PATHS, SHARED_TABLES};

/// Returned by [`DocStore::rewrite_file`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct RewriteReport {
    /// The store file's size before and after.
    pub bytes_before: u64,
    pub bytes_after: u64,
    /// Rows copied.
    pub rows: u64,
}

#[cfg(all(test, feature = "native"))]
thread_local! {
    /// Test builds only: this thread's next rewrite stops right after its swap, before the
    /// writer incarnation records the new file (`incarnation.rs`), as an abrupt stop there would.
    pub(crate) static REWRITE_INTERRUPT: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

/// Where a rewrite builds the new file.
pub(super) fn temp_path(path: &Path) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(".rewrite");
    PathBuf::from(p)
}

/// Whether the kit knows table `name`: [`SHARED_TABLES`] and [`DOC_TABLES`] (v0.9.7: the
/// same list a doc delete erases). A table found in the file but in neither stops a
/// rewrite: it would otherwise be dropped silently.
fn known(name: &str) -> bool {
    SHARED_TABLES.contains(&name) || DOC_TABLES.iter().any(|(t, _)| t.name() == name)
}

fn copy<K: redb::Key + 'static, V: redb::Value + 'static>(
    r: &ReadTransaction,
    w: &redb::WriteTransaction,
    def: TableDefinition<K, V>,
) -> Result<u64, StoreError> {
    let src = match r.open_table(def) {
        Ok(t) => t,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok(0),
        Err(e) => return Err(e.into()),
    };
    let mut dst = w.open_table(def)?;
    let mut n = 0;
    for kv in redb::ReadableTable::iter(&src)? {
        let (k, v) = kv?;
        dst.insert(k.value(), v.value())?;
        n += 1;
    }
    Ok(n)
}

/// [`copy`] less the table's first row: the plant `rewrite-drops-blob-verbs-row` (test builds
/// only) on `blob_verbs`, a rewrite that loses a row of a table it knows.
fn copy_but_first<K: redb::Key + 'static, V: redb::Value + 'static>(
    r: &ReadTransaction,
    w: &redb::WriteTransaction,
    def: TableDefinition<K, V>,
) -> Result<u64, StoreError> {
    let src = match r.open_table(def) {
        Ok(t) => t,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok(0),
        Err(e) => return Err(e.into()),
    };
    let mut dst = w.open_table(def)?;
    let mut n = 0;
    for kv in redb::ReadableTable::iter(&src)?.skip(1) {
        let (k, v) = kv?;
        dst.insert(k.value(), v.value())?;
        n += 1;
    }
    Ok(n)
}

/// Test builds only: the plant `rewrite-drops-blob-verbs-row` (`MPC_STORE_PLANT`): a rewrite
/// leaves the first row of `blob_verbs` out.
#[cfg(test)]
fn blob_verbs_row_dropped() -> bool {
    std::env::var("MPC_STORE_PLANT").as_deref() == Ok("rewrite-drops-blob-verbs-row")
}

/// Outside test builds: nothing is planted.
#[cfg(not(test))]
fn blob_verbs_row_dropped() -> bool {
    false
}

/// Test builds only: the plant `rewrite-leaves-erased-bytes` (`MPC_STORE_PLANT`): a rewrite
/// says it is done and leaves the old file in place.
#[cfg(test)]
fn old_file_left() -> bool {
    std::env::var("MPC_STORE_PLANT").as_deref() == Ok("rewrite-leaves-erased-bytes")
}

/// Outside test builds: nothing is planted.
#[cfg(not(test))]
fn old_file_left() -> bool {
    false
}

/// The first table this kit doesn't know (a multimap table, or a table in neither
/// [`SHARED_TABLES`] nor [`DOC_TABLES`]), if any: data a newer kit wrote without a format
/// bump.
fn unknown_table(r: &ReadTransaction) -> Result<Option<String>, StoreError> {
    if let Some(t) = r.list_multimap_tables()?.next() {
        return Ok(Some(t.name().to_owned()));
    }
    for t in r.list_tables()? {
        if !known(t.name()) {
            return Ok(Some(t.name().to_owned()));
        }
    }
    Ok(None)
}

fn copy_all(old: &Database, new: &Database) -> Result<u64, StoreError> {
    let r = old.begin_read()?;
    // a table this kit doesn't know can't be copied: refused as a newer kit's store (v0.9.5)
    if let Some(table) = unknown_table(&r)? {
        return Err(StoreError::NewerData { table });
    }
    // whatever ran before the copy: no leftover generation's rows go into the new file
    super::native_sweep::check_none_left(&r)?;
    let w = new.begin_write()?;
    let mut n = 0;
    // the plant `native-tables-dropped`: the engine store's tables left out (test builds only)
    let drop_native = super::features::native_tables_dropped();
    let dropped = |name: &str| drop_native && name.starts_with("native_");
    // the shared tables (SHARED_TABLES), then every per-doc one
    n += copy(&r, &w, META)?;
    n += copy(&r, &w, PATHS)?;
    n += copy(&r, &w, HOST)?;
    n += copy(&r, &w, BLOB_SPACES)?;
    n += copy(&r, &w, BLOBS)?;
    if !drop_native {
        n += copy(&r, &w, super::native::NATIVE_NONCES)?;
    }
    n += super::blob_struct::copy_live_rows(&r, &w)?;
    for (t, _) in DOC_TABLES {
        if dropped(t.name()) {
            continue;
        }
        n += match *t {
            DocRows::One(d) => copy(&r, &w, d)?,
            DocRows::Pair(d) if d.name() == "blob_verbs" && blob_verbs_row_dropped() => {
                copy_but_first(&r, &w, d)?
            }
            DocRows::Pair(d) => copy(&r, &w, d)?,
            DocRows::Owner(d) => copy(&r, &w, d)?,
            DocRows::Slot(d) => copy(&r, &w, d)?,
            DocRows::Clock(d) => copy(&r, &w, d)?,
            DocRows::Elem(d) => copy(&r, &w, d)?,
            DocRows::Named(d) => copy(&r, &w, d)?,
            DocRows::Bytes(d) => copy(&r, &w, d)?,
        };
    }
    // a known table this didn't copy (a name in SHARED_TABLES without its copy above)
    // stops the rewrite instead of dropping its rows
    let copied: Vec<String> = w.list_tables()?.map(|t| t.name().to_owned()).collect();
    for t in r.list_tables()? {
        if !copied.iter().any(|c| c == t.name()) && !dropped(t.name()) {
            return Err(StoreError::Db(format!(
                "rewrite: table {:?} not copied",
                t.name()
            )));
        }
    }
    w.commit()?;
    Ok(n)
}

fn io(what: &str, e: std::io::Error) -> StoreError {
    StoreError::Db(format!("rewrite: {what}: {e}"))
}

impl DocStore {
    /// Whether [`DocStore::rewrite_file`] can copy this store: [`StoreError::NewerData`]
    /// when it holds a table this kit doesn't know (a newer kit's data). Read-only. A purge
    /// checks it before changing anything (v0.9.5), so it refuses cleanly instead of purging
    /// rows and then failing to rewrite the file.
    pub fn check_rewritable(&self) -> Result<(), StoreError> {
        self.check_rewritable_format()?;
        let g = self.db.read().unwrap_or_else(|p| p.into_inner());
        let r = g.begin_read()?;
        if let Some(table) = unknown_table(&r)? {
            return Err(StoreError::NewerData { table });
        }
        super::native_sweep::check_rewritable(&r)
    }

    /// [`StoreError::RewriteNewer`] for a store of a format this build reads but doesn't
    /// write (above [`super::STORE_FORMAT_WRITTEN`]). Read-only.
    fn check_rewritable_format(&self) -> Result<(), StoreError> {
        let found = self.format()?;
        if found > super::STORE_FORMAT_WRITTEN {
            return Err(StoreError::RewriteNewer { found });
        }
        Ok(())
    }

    /// Test-only: add a table this kit doesn't know (as a newer kit would), with one row, through redb's normal API; a multimap table when
    /// `multimap`.
    #[cfg(any(test, feature = "differential"))]
    #[doc(hidden)]
    pub fn add_table_for_tests(&self, name: &str, multimap: bool) -> Result<(), StoreError> {
        let g = self.db.write().unwrap_or_else(|p| p.into_inner());
        let w = g.begin_write()?;
        if multimap {
            let mut t =
                w.open_multimap_table(redb::MultimapTableDefinition::<u64, u64>::new(name))?;
            t.insert(1, 2)?;
        } else {
            let mut t = w.open_table(TableDefinition::<u64, &[u8]>::new(name))?;
            t.insert(1, b"a newer kit's row".as_slice())?;
        }
        w.commit()?;
        Ok(())
    }

    /// Rewrite the store into a fresh file and atomically put it in place of the old one
    /// (module docs): after it, the file holds no byte of anything deleted or redacted
    /// before it. Every other store call waits while it runs (a full copy). A purge calls
    /// it; a host may too (it also returns free space to the file system).
    pub fn rewrite_file(&self) -> Result<RewriteReport, StoreError> {
        // a store of a format this build doesn't write (the native engine's): refused before
        // anything changes (v0.10.1)
        self.check_rewritable_format()?;
        // a barrier: the group made durable in this file before it is copied (grouped
        // commits, `group.rs`)
        self.flush_barrier("rewrite")?;
        let mut g = self.db.write().unwrap_or_else(|p| p.into_inner());
        let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        let bytes_before = size(&self.path);
        if old_file_left() {
            return Ok(RewriteReport {
                bytes_before,
                bytes_after: bytes_before,
                rows: 0,
            });
        }
        // the rows of any generation a native doc isn't on, removed first: a purge may have
        // erased what they hold (`native_sweep.rs`)
        #[cfg(feature = "native")]
        {
            // the next generations under way among them: their writers are told (`native_stage.rs`)
            self.native_stages_swept();
            super::native_sweep::sweep_before_rewrite(&g)?;
        }
        let tmp = temp_path(&self.path);
        match std::fs::remove_file(&tmp) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io("removing an old temp file", e)),
        }
        let fresh = super::file::open(&self.settings, &tmp)?;
        let rows = match copy_all(&g, &fresh) {
            Ok(n) => n,
            Err(e) => {
                drop(fresh);
                let _ = std::fs::remove_file(&tmp);
                return Err(e);
            }
        };
        if let Err(e) = std::fs::rename(&tmp, &self.path) {
            drop(fresh);
            let _ = std::fs::remove_file(&tmp);
            return Err(io("replacing the store file", e));
        }
        if let Some(dir) = self.path.parent() {
            // the rename is in place; a failed folder sync only weakens its durability
            let _ = crate::hash::sync_dir(dir);
        }
        // the old file is unlinked; closing it releases its blocks
        let old = std::mem::replace(&mut *g, fresh);
        drop(old);
        drop(g);
        // the writer incarnation follows the kit's own new file (a rewrite must not rotate);
        // a stop before this lands as an unclean close at the next open, which rotates
        #[cfg(feature = "native")]
        if self.incarnation().is_some() {
            #[cfg(test)]
            if REWRITE_INTERRUPT.with(|c| c.replace(false)) {
                return Err(StoreError::Corrupt(
                    "test: a rewrite stopped after its swap",
                ));
            }
            let w = self.begin_barrier("rewrite", super::WriteAs::Kit)?;
            super::incarnation::record_file(&w, &self.path)?;
            w.commit()?;
        }
        Ok(RewriteReport {
            bytes_before,
            bytes_after: size(&self.path),
            rows,
        })
    }

    /// Scan the store file's raw bytes for `needles`, whole or by any 8-byte window
    /// ([`super::scan_bytes`]'s rule), with the write guard held so no commit lands
    /// mid-scan. After a purge (which rewrites the file) a scan for the purged content
    /// should find only what is still live. The bytes are the open file's own on every
    /// platform, never a copy of the rows (`file.rs`).
    pub fn scan_for(&self, needles: &[&[u8]]) -> Result<Vec<super::Finding>, StoreError> {
        let g = self.db.write().unwrap_or_else(|p| p.into_inner());
        g.raw(&self.path)
            .and_then(|f| super::scan::scan_read(f, needles))
            .map_err(|e| StoreError::Db(format!("scan: {e}")))
    }

    /// Test builds only: the store file's bytes as they are now, with the store open: read as
    /// [`DocStore::scan_for`] reads them, since on Windows no other open of the file can.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn file_bytes_for_tests(&self) -> std::io::Result<Vec<u8>> {
        let g = self.db.read().unwrap_or_else(|p| p.into_inner());
        let mut out = Vec::new();
        std::io::Read::read_to_end(&mut g.raw(&self.path)?, &mut out)?;
        Ok(out)
    }
}

/// One table's rows folded into `(rows, hash)` (FNV-1a over each key's and value's bytes and
/// their lengths); a table that isn't there is `(0, 0)`.
#[cfg(any(test, feature = "differential"))]
fn rows_digest<K: redb::Key + 'static, V: redb::Value + 'static>(
    r: &ReadTransaction,
    def: TableDefinition<K, V>,
) -> Result<(u64, u64), StoreError> {
    let t = match r.open_table(def) {
        Ok(t) => t,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok((0, 0)),
        Err(e) => return Err(e.into()),
    };
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut add = |b: &[u8]| {
        for x in (b.len() as u64).to_le_bytes().iter().chain(b) {
            h = (h ^ u64::from(*x)).wrapping_mul(0x0100_0000_01b3);
        }
    };
    let mut n = 0;
    for kv in redb::ReadableTable::iter(&t)? {
        let (k, v) = kv?;
        add(K::as_bytes(&k.value()).as_ref());
        add(V::as_bytes(&v.value()).as_ref());
        n += 1;
    }
    Ok((n, h))
}

/// Test builds (and the `differential` feature): every table of the store file at `path`, read
/// through the database straight (no kit open, so nothing is written), as `(name, rows, hash of
/// their bytes)` in name order: two stores holding the same rows give the same list whatever
/// pages hold them. A table this kit can't read (a multimap one, or one it doesn't know) is
/// listed with `u64::MAX` rows. The N-1 rows compare a store before and after an older release
/// opened it.
#[cfg(any(test, feature = "differential"))]
#[doc(hidden)]
pub fn table_rows_for_tests(path: &Path) -> Result<Vec<(String, u64, u64)>, StoreError> {
    let db = Database::open(path)?;
    let r = db.begin_read()?;
    let mut out: Vec<(String, u64, u64)> = Vec::new();
    let mut put = |name: &str, d: (u64, u64)| out.push((name.to_owned(), d.0, d.1));
    put(META.name(), rows_digest(&r, META)?);
    put(PATHS.name(), rows_digest(&r, PATHS)?);
    put(HOST.name(), rows_digest(&r, HOST)?);
    put(BLOB_SPACES.name(), rows_digest(&r, BLOB_SPACES)?);
    put(BLOBS.name(), rows_digest(&r, BLOBS)?);
    let nonces = super::native::NATIVE_NONCES;
    put(nonces.name(), rows_digest(&r, nonces)?);
    let blob_struct = super::blob_struct::BLOB_STRUCT;
    put(blob_struct.name(), rows_digest(&r, blob_struct)?);
    for (t, _) in DOC_TABLES {
        let d = match *t {
            DocRows::One(d) => rows_digest(&r, d)?,
            DocRows::Pair(d) => rows_digest(&r, d)?,
            DocRows::Owner(d) => rows_digest(&r, d)?,
            DocRows::Slot(d) => rows_digest(&r, d)?,
            DocRows::Clock(d) => rows_digest(&r, d)?,
            DocRows::Elem(d) => rows_digest(&r, d)?,
            DocRows::Named(d) => rows_digest(&r, d)?,
            DocRows::Bytes(d) => rows_digest(&r, d)?,
        };
        put(t.name(), d);
    }
    let read: Vec<String> = out.iter().map(|(n, _, _)| n.clone()).collect();
    for t in r.list_tables()? {
        if !read.iter().any(|n| n == t.name()) {
            out.push((t.name().to_owned(), u64::MAX, 0));
        }
    }
    for t in r.list_multimap_tables()? {
        out.push((t.name().to_owned(), u64::MAX, 0));
    }
    out.retain(|(_, n, _)| *n > 0);
    out.sort();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::{DocStore, DOC_TABLES, SHARED_TABLES};
    use super::known;

    /// What a delete erases stays in the store file, in pages no row is in any more, until the
    /// file is rewritten: the scan finds it there with the store open, where no row gives it
    /// back, and finds none of it after the rewrite. `MPC_STORE_PLANT=rewrite-leaves-erased-bytes`
    /// (a rewrite that leaves the old file in place) fails at the last assert.
    #[test]
    fn the_scan_finds_erased_bytes_while_the_store_is_open() {
        let dir = std::env::temp_dir().join(format!("k2mb-erased-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let s = DocStore::open(dir.join("docs.redb")).unwrap();
        let erased = b"7c1f90d2ab34e8565be04d19c2f7a683";
        s.host_put("t", "k", erased).unwrap();
        assert!(s.host_delete("t", "k").unwrap());
        assert_eq!(s.host_get("t", "k").unwrap(), None);
        assert!(
            !s.scan_for(&[erased]).unwrap().is_empty(),
            "row: the erased bytes are found in the open store's file"
        );
        let file = s.file_bytes_for_tests().unwrap();
        assert!(
            file.windows(erased.len()).any(|w| w == erased),
            "row: the file's bytes hold them whole"
        );
        s.rewrite_file().unwrap();
        assert!(
            s.scan_for(&[erased]).unwrap().is_empty(),
            "row: no erased byte is left in the file after the rewrite"
        );
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Whether nothing has the file at `p` open: on Windows an open that shares it with nobody
    /// works only then (tried for a while: a scanner there may look at a new file). Elsewhere an
    /// open file can always be replaced.
    fn let_go(p: &std::path::Path) -> bool {
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            for _ in 0..50 {
                if std::fs::File::options()
                    .read(true)
                    .share_mode(0)
                    .open(p)
                    .is_ok()
                {
                    return true;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            false
        }
        #[cfg(not(windows))]
        {
            p.exists()
        }
    }

    /// A store lets go of its file: of the old one at a rewrite, with the store still open, and
    /// of its own at the close. Each is then opened again, replaced and opened at its place.
    #[test]
    fn a_rewrite_and_a_close_let_go_of_the_store_file() {
        let dir = std::env::temp_dir().join(format!("k2mb-let-go-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (path, old) = (dir.join("docs.redb"), dir.join("old.redb"));
        let s = DocStore::open(&path).unwrap();
        s.host_put("t", "k", b"before").unwrap();
        // a second name for the file the rewrite replaces, to look at it afterwards
        std::fs::hard_link(&path, &old).unwrap();
        s.rewrite_file().unwrap();
        s.host_put("t", "k", b"after").unwrap();
        assert!(
            let_go(&old),
            "row: nothing holds the old file after a rewrite"
        );
        let o = DocStore::open(&old).expect("row: the old file opens beside the open store");
        assert_eq!(
            o.host_get("t", "k").unwrap().as_deref(),
            Some(&b"before"[..])
        );
        drop(o);
        assert!(let_go(&old), "row: nothing holds a closed store's file");
        drop(s);
        assert!(let_go(&path), "row: nor the rewritten one's once closed");
        // the closed store's file replaced, and opened again at its place
        std::fs::rename(&old, &path).expect("row: the file is replaced");
        let s = DocStore::open(&path).expect("row: it opens again");
        assert_eq!(
            s.host_get("t", "k").unwrap().as_deref(),
            Some(&b"before"[..])
        );
        drop(s);
        std::fs::remove_file(&path).expect("row: the file is removed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every table the store defines (`TableDefinition::new("…")` in `src/store/`) is known
    /// to the rewrite ([`DOC_TABLES`] or [`SHARED_TABLES`], v0.9.7's one list), and every
    /// known table is one the store defines: a table left out would make every purge refuse
    /// (`MPC-E502 store_newer`) once a doc wrote to it (format 6's `elem_writes`).
    #[test]
    fn every_store_table_is_in_the_rewrite_list() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/store");
        let mut defined = Vec::new();
        for e in std::fs::read_dir(&dir).unwrap() {
            let p = e.unwrap().path();
            if p.extension().map_or(true, |x| x != "rs") {
                continue;
            }
            // the code only: a comment naming the constructor (this test's own) isn't a table
            let src: String = std::fs::read_to_string(&p)
                .unwrap()
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            for part in src.split("TableDefinition::new(\"").skip(1) {
                let name = &part[..part.find('"').unwrap()];
                defined.push(name.to_owned());
            }
        }
        defined.sort();
        defined.dedup();
        assert!(defined.contains(&"elem_writes".to_owned()), "{defined:?}");
        // a table every open drops (`annot.rs`): in no list, and no definition of it is kept
        for old in super::super::annot::OLD_TABLES {
            assert!(!known(old), "{old}: an open drops it, yet a list has it");
            assert!(
                !defined.iter().any(|n| n.as_str() == *old),
                "{old}: an open drops it, yet it is defined"
            );
        }
        for name in &defined {
            assert!(
                known(name),
                "{name} is in neither DOC_TABLES nor SHARED_TABLES"
            );
        }
        assert_eq!(
            defined.len(),
            DOC_TABLES.len() + SHARED_TABLES.len(),
            "a listed table nobody defines"
        );
        // the table the versions' index was kept in before it moved to memory: every open
        // drops it, and no list names it (`version_index.rs`)
        let retired = super::super::version_index::RETIRED_NAME;
        assert!(
            !known(retired) && !defined.iter().any(|n| n == retired),
            "{retired} is retired: dropped at the open, in no table list"
        );
    }
}

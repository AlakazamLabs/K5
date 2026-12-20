//! The files the loaded sessions sync with, so one file is never open as two docs.
//!
//! A host opens a file under a key it made from a path, and one file can be reached by more than
//! one: `report.md` for `Report.md` where the file system folds case (also once the file was
//! renamed so), a short 8.3 name on Windows, the other Unicode form of an accent, a folder mounted
//! twice. Under two keys two people would type into one file, neither seeing the other, each
//! one's save an outside save to the other's doc. So an open ([`OpenFiles::claim`]) finds whether
//! another key has the file, and is refused when one does.
//!
//! **Finding it.** Each entry is here under the file's identity (device and inode, volume and id on
//! Windows) and under its folder's identity with its name, lower-case, as the file system has it.
//! An open asks for both: two lookups, however many files are open. The identity finds a file by
//! any path. It changes when a save replaces the file, by the kit (the entry follows) or by an app
//! (the entry is behind until the session next looks): the name finds it then.
//!
//! **Deciding.** What is written here is only where to look. A candidate counts when its path and
//! the opener's show one file **now** ([`same_file`]): an inode number taken over by a new file, or
//! two files whose names differ in case where that is allowed, refuses nobody.
//!
//! **Two opens at once.** The lookup and the new entry are one step under this index's lock, which
//! is never held for a look at the disk, nor while another lock is taken: the first in has the
//! file. Until its open returns, and while a session writes its file a last time on its way out,
//! the second is told to try again ([`Taken::Busy`]), not to go to a doc that may fail to open or
//! is about to close.
//!
//! **It answers alone.** No session and no pool is asked, so an open under another name never waits
//! for the doc that has the file: a purge rewrites the store under that session's lock, and a
//! write-back waits for the disk under it.
//!
//! **An entry is no owner.** It names a key and a path, never holding a session. The session says
//! when it starts to close and lets go when it has, whoever still holds it; before it has a file
//! the open's own guard does, on every way out; and dropping either drops the entry. An entry lost
//! can let a second session in. One is never left for a file nobody has open, with one exception
//! that ends with the host: a session whose own lock a failed thread left unusable counts as open
//! until the host closes it ([`super::SessionManager::close`]).
//!
//! **What it doesn't find.** A file given another name or folder while its doc is open: the doc's
//! path shows nothing any more, as for a file that was deleted and whose inode a new one has, so
//! the new name opens as a new doc unless the host pairs the rename first. An app replaces the
//! file, and before the session looks again the file is opened under a name that isn't the same
//! with its case folded, where the file system doesn't give its own spelling of it. Two docs opened
//! while neither's file is there, which then turns out to be one. Each is as it was before this
//! index. A closed or unloaded doc isn't here: a file renamed while nobody has it open is a new
//! doc unless the host renames its doc.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use super::beneath::{self, Beneath};
use super::disk::{self, FileIdentity, FileStat, Probe};
use crate::store::DocKey;

/// The index ([module docs](self)); one per manager, its entries made by [`OpenFiles::claim`].
#[derive(Default)]
pub(crate) struct OpenFiles(Mutex<Inner>);

#[derive(Default)]
struct Inner {
    last: u64,
    entries: HashMap<u64, Entry>,
    by_id: HashMap<FileIdentity, Vec<u64>>,
    by_name: HashMap<Name, Vec<u64>>,
}

struct Entry {
    key: DocKey,
    path: PathBuf,
    root: PathBuf,
    id: Option<FileIdentity>,
    name: Option<Name>,
    /// Alive while the open that made the entry runs.
    opening: Weak<()>,
    /// Its session writes its file a last time, then lets go.
    closing: bool,
}

/// A file by its folder and its name, case folded.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Name {
    folder: Folder,
    name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Folder {
    Is(FileIdentity),
    /// Where the file system gives no identity.
    At(PathBuf),
}

/// Who has the file ([`OpenFiles::claim`]).
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Taken {
    /// The doc at this key has it open.
    Open(DocKey),
    /// An open under this key is still running, or its session is closing.
    Busy(DocKey),
}

/// A loaded session's entry: its file is this session's, until this is dropped.
pub(crate) struct FileClaim {
    files: Arc<OpenFiles>,
    token: u64,
    /// The identity the entry has now, so a look that finds the same one takes no lock.
    id: Option<FileIdentity>,
}

/// Held by an open until it returns, on every way out: while it is, its entry is one being
/// opened.
pub(crate) struct Opening(#[allow(dead_code)] Arc<()>);

/// What is at a path now.
struct Look {
    id: Option<FileIdentity>,
    real: PathBuf,
}

/// The regular file at `path` beneath `root`; `None` for anything else, or an error.
fn look(path: &Path, root: &Path) -> Option<Look> {
    #[cfg(test)]
    looks::note();
    match disk::probe(path, root) {
        Ok(Probe::File { real, stat, .. }) => Some(Look {
            id: stat.identity(),
            real,
        }),
        _ => None,
    }
}

/// The name an entry is found by: the file system's own spelling where the file is there (a short
/// name's long one, the Unicode form on the disk), else the path's.
fn name_of(path: &Path, root: &Path) -> Option<Name> {
    #[cfg(test)]
    looks::note();
    let at = Beneath::new(root, path).ok()?;
    let given = at.name()?;
    let real = fs::canonicalize(at.path()).ok();
    let name = real.as_deref().and_then(Path::file_name).unwrap_or(given);
    let folder = match beneath::stat(&at.parent()) {
        Ok(Ok(s)) => FileStat::of_stat(&s).identity(),
        _ => None,
    };
    Some(Name {
        folder: folder.map_or_else(|| Folder::At(at.parent().path()), Folder::Is),
        name: name.to_string_lossy().to_lowercase(),
    })
}

/// The looks [`same_file`] takes at most while what it looks at changes under it.
const SAME_TRIES: u32 = 8;

/// Whether the paths `a` and `b` (each under its root) show one file now, and what `a` shows. `b`
/// is looked at before and after `a`, and again while it changes or `a` shows nothing
/// ([`SAME_TRIES`] at most), so a save that replaces the file between the looks isn't two files.
fn same_file(a: (&Path, &Path), b: (&Path, &Path)) -> (bool, Option<Look>) {
    let id = |l: &Option<Look>| l.as_ref().and_then(|l| l.id);
    let mut before = look(b.0, b.1);
    let mut tries = 0;
    loop {
        let theirs = look(a.0, a.1);
        let after = look(b.0, b.1);
        tries += 1;
        let settled = id(&before) == id(&after) && theirs.is_some();
        if settled || tries == SAME_TRIES {
            let same = match (&theirs, &after) {
                (Some(x), Some(y)) if x.id.is_some() || y.id.is_some() => x.id == y.id,
                // no identities there: the file system's own path for each
                (Some(x), Some(y)) => {
                    let real = |l: &Look| fs::canonicalize(&l.real).ok();
                    real(x).is_some_and(|p| Some(p) == real(y))
                }
                _ => false,
            };
            return (same, theirs);
        }
        before = after;
    }
}

impl Inner {
    fn put(&mut self, token: u64, e: Entry) {
        if let Some(id) = e.id {
            self.by_id.entry(id).or_default().push(token);
        }
        if let Some(n) = &e.name {
            self.by_name.entry(n.clone()).or_default().push(token);
        }
        self.entries.insert(token, e);
    }

    fn take(&mut self, token: u64) -> Option<Entry> {
        let e = self.entries.remove(&token)?;
        if let Some(id) = &e.id {
            drop_token(&mut self.by_id, id, token);
        }
        if let Some(n) = &e.name {
            drop_token(&mut self.by_name, n, token);
        }
        Some(e)
    }

    /// The entry `token` changed by `f`, found under what it then says.
    fn change(&mut self, token: u64, f: impl FnOnce(&mut Entry)) {
        if let Some(mut e) = self.take(token) {
            f(&mut e);
            self.put(token, e);
        }
    }

    /// An entry of another key than `key` that may be the file `id` and `name` say, not among
    /// `cleared`.
    fn candidate(
        &self,
        key: &DocKey,
        id: Option<FileIdentity>,
        name: Option<&Name>,
        cleared: &HashSet<u64>,
    ) -> Option<u64> {
        let by_id = id.and_then(|id| self.by_id.get(&id));
        // (the plant: found by its identity alone)
        let by_name = match crate::beta_plant::planted("open-files-by-identity-alone") {
            true => None,
            false => name.and_then(|n| self.by_name.get(n)),
        };
        let tokens = by_id.into_iter().chain(by_name).flatten();
        tokens
            .copied()
            .find(|t| !cleared.contains(t) && self.entries.get(t).is_some_and(|e| e.key != *key))
    }
}

fn drop_token<K: std::hash::Hash + Eq>(map: &mut HashMap<K, Vec<u64>>, k: &K, token: u64) {
    if let Some(v) = map.get_mut(k) {
        v.retain(|t| *t != token);
        if v.is_empty() {
            map.remove(k);
        }
    }
}

impl OpenFiles {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The file at `path` (beneath `root`) for the doc at `key`, or who has it.
    pub(crate) fn claim(
        self: &Arc<Self>,
        key: &DocKey,
        path: &Path,
        root: &Path,
    ) -> Result<(FileClaim, Opening), Taken> {
        let mut cleared = HashSet::new();
        loop {
            let id = look(path, root).and_then(|l| l.id);
            let name = name_of(path, root);
            let found = {
                let mut g = self.lock();
                let Some(token) = g.candidate(key, id, name.as_ref(), &cleared) else {
                    // nobody has it: this open's, in the same step
                    let running = Arc::new(());
                    g.last += 1;
                    let token = g.last;
                    let entry = Entry {
                        key: key.clone(),
                        path: path.to_owned(),
                        root: root.to_owned(),
                        id,
                        name,
                        opening: Arc::downgrade(&running),
                        closing: false,
                    };
                    g.put(token, entry);
                    let files = self.clone();
                    return Ok((FileClaim { files, token, id }, Opening(running)));
                };
                let e = &g.entries[&token];
                (token, e.path.clone(), e.root.clone(), e.id)
            };
            let (token, their_path, their_root, recorded) = found;
            #[cfg(test)]
            hook::fire();
            let (same, shown) = same_file((&their_path, &their_root), (path, root));
            // (the plant: an identity as written down is taken for the file's)
            let same = same
                || (crate::beta_plant::planted("open-files-trusts-the-identity")
                    && id.is_some()
                    && id == recorded);
            if same {
                // as it is now: let go since, it is nobody's
                if let Some(e) = self.lock().entries.get(&token) {
                    let busy = e.closing || e.opening.strong_count() > 0;
                    return Err(match busy {
                        true => Taken::Busy(e.key.clone()),
                        false => Taken::Open(e.key.clone()),
                    });
                }
            } else if let Some(now) = shown.map(|l| l.id).filter(|now| *now != recorded) {
                // theirs is another file by now: found under what it is
                self.lock().change(token, |e| e.id = now);
            }
            cleared.insert(token);
        }
    }

    /// Test builds: how many entries there are.
    #[cfg(test)]
    pub(crate) fn len_for_tests(&self) -> usize {
        self.lock().entries.len()
    }
}

impl FileClaim {
    /// What lets the file go without the session's lock ([`FileToken::let_go`]).
    pub(crate) fn token(&self) -> FileToken {
        FileToken {
            files: self.files.clone(),
            token: self.token,
        }
    }

    /// The session closes: whoever asks for the file is told to try again until what this gives
    /// is dropped, and then it is nobody's, whoever still holds the session. A close ends so on
    /// every way out of it, its last write-back refused by a full disk or its thread failed.
    pub(crate) fn closing(&self) -> Closing {
        self.files.lock().change(self.token, |e| e.closing = true);
        Closing(self.token())
    }

    /// The session saw its file as `stat`: found by that identity from now on.
    pub(crate) fn saw(&mut self, stat: &FileStat) {
        let id = stat.identity();
        if id != self.id {
            self.id = id;
            self.files.lock().change(self.token, |e| e.id = id);
        }
    }

    /// The session's file is at `path` now (the host paired a rename).
    pub(crate) fn moved(&mut self, path: &Path, root: &Path) {
        let id = look(path, root).and_then(|l| l.id);
        let name = name_of(path, root);
        self.id = id;
        self.files.lock().change(self.token, |e| {
            e.path = path.to_owned();
            e.id = id;
            e.name = name;
        });
    }

    /// The session's doc is at `key` now.
    pub(crate) fn rekeyed(&self, key: &DocKey) {
        let mut g = self.files.lock();
        if let Some(e) = g.entries.get_mut(&self.token) {
            e.key = key.clone();
        }
    }
}

/// A session's entry by its number, kept outside the session's lock for when that is unusable (a
/// thread failed while holding it).
pub(crate) struct FileToken {
    files: Arc<OpenFiles>,
    token: u64,
}

impl FileToken {
    /// The file is nobody's.
    pub(crate) fn let_go(&self) {
        // (the plant: the entry of a closed session stays while somebody holds it)
        if !crate::beta_plant::planted("open-files-keeps-a-closed-entry") {
            self.files.lock().take(self.token);
        }
    }
}

/// A close under way ([`FileClaim::closing`]).
pub(crate) struct Closing(FileToken);

impl Drop for Closing {
    fn drop(&mut self) {
        self.0.let_go();
    }
}

impl Drop for FileClaim {
    fn drop(&mut self) {
        self.files.lock().take(self.token);
    }
}

/// Test builds: how many looks at the disk this thread's claims took.
#[cfg(test)]
pub(crate) mod looks {
    use std::cell::Cell;

    thread_local! {
        static N: Cell<u64> = const { Cell::new(0) };
    }

    pub(super) fn note() {
        N.with(|n| n.set(n.get() + 1));
    }

    /// The looks since the last call.
    pub(crate) fn taken() -> u64 {
        N.with(|n| n.replace(0))
    }
}

/// Test builds: a hook that runs once, on this thread, between finding a candidate and looking at
/// its file.
#[cfg(test)]
pub(crate) mod hook {
    use std::cell::RefCell;

    thread_local! {
        static NEXT: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    }

    pub(crate) fn before_the_look(f: impl FnOnce() + 'static) {
        NEXT.with(|n| *n.borrow_mut() = Some(Box::new(f)));
    }

    pub(super) fn fire() {
        if let Some(f) = NEXT.with(|n| n.borrow_mut().take()) {
            f();
        }
    }
}

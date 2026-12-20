//! Moving docs' keys with their files: a folder renamed ([`SessionManager::move_under`]) or one file
//! ([`SessionManager::rekey_with`]), loaded or not, all or none, with the host's own writes in the
//! same transaction (`docs/SESSIONS.md`, "Moving documents").
//!
//! **Order.** The pool's lock, so nothing opens; then each loaded doc's of those that move, all
//! asked for at once (`fair.rs`, "Asked for ahead"): the calls in them finish, and whoever comes
//! later waits behind the move. So it gets its turn after the calls it found there, however many
//! people and agents write without a pause. A doc busy with something long (an outside save being
//! merged) makes the whole answer [`MoveAnswer::Busy`] after [`BUSY_AFTER`], everything let go and
//! nothing moved. Then one transaction (`store/by_path.rs`), and each loaded doc takes its new key
//! and its file's new path before anybody gets in. An edit that arrives meanwhile lands under the
//! new key.
//!
//! **On disk, without a disk wait of its own.** The transaction is made in the store's group, as
//! any change is, and every doc is let go at once; the move then waits until a commit that waits for
//! the disk covers it (the group's own when it falls due), and makes one itself only if none comes
//! within the group's `max_ms` ([`crate::store::DocStore::on_disk`]). Its answer means "on disk",
//! as before. A change made in a moved doc after the release comes after the move in the store's one
//! order, so a stop keeps both or neither, never the change alone.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::*;
use crate::store::{DocId, HostOp, MoveLook, MoveScope, MovedDocs};

/// How long a move waits for the docs it needs.
pub(crate) const BUSY_AFTER: Duration = Duration::from_millis(250);

/// How a move is made ([`SessionManager::move_under`], [`SessionManager::rekey_with`]).
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct MoveOptions<'a> {
    /// The host's own writes, in the move's transaction: the intent it wrote down before it renamed
    /// the folder, deleted.
    pub host_ops: &'a [HostOp<'a>],
    /// The folder (or the file) on disk, before and after its rename, so each open doc takes its
    /// file's new path with its key and [`Session::file_moved`] isn't called for each. Both inside
    /// the root the docs were opened with.
    pub files: Option<(&'a Path, &'a Path)>,
    /// Docs at the new place to set aside first, in the same transaction (healthy ones too: it is
    /// the caller's word). Any other doc there refuses the move.
    pub aside_first: &'a [DocKey],
}

impl<'a> MoveOptions<'a> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn host_ops(mut self, ops: &'a [HostOp<'a>]) -> Self {
        self.host_ops = ops;
        self
    }

    pub fn files(mut self, from: &'a Path, to: &'a Path) -> Self {
        self.files = Some((from, to));
        self
    }

    pub fn aside_first(mut self, keys: &'a [DocKey]) -> Self {
        self.aside_first = keys;
        self
    }
}

/// What a move would do now ([`SessionManager::plan_move`]). Nothing is reserved: what changes
/// before the move is answered by it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MovePlan {
    /// How many docs move, and how many of them are loaded.
    pub docs: u64,
    pub loaded: u64,
    /// The keys there that another doc has (the first 100), and how many there are.
    pub taken: Vec<DocKey>,
    pub taken_count: u64,
    /// Docs that would move whose own record can't be read, by their key now: they move like the
    /// others.
    pub unreadable: Vec<DocKey>,
}

/// What a move answered.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MoveAnswer {
    /// Every doc is at its new key and the host's writes are done, on disk.
    Moved {
        docs: u64,
        /// Those whose own record can't be read, by their new key: the next open of each refuses
        /// as it did.
        unreadable: Vec<DocKey>,
        /// The docs set aside first ([`MoveOptions::aside_first`]).
        aside: Vec<SetAside>,
    },
    /// Other docs are at these keys (the first 100 of `count`): nothing moved, no host write done.
    Taken { keys: Vec<DocKey>, count: u64 },
    /// The doc at `key` is busy with something long: nothing moved, no host write done. Try again.
    Busy { key: DocKey },
}

/// A path as a host gives its keys', without a `/` at its end.
fn plain(p: &str) -> &str {
    p.strip_suffix('/').unwrap_or(p)
}

/// `path` of a doc's file once `from` is `to`.
fn file_after(path: &Path, files: Option<(&Path, &Path)>) -> Option<PathBuf> {
    let (from, to) = files?;
    let rest = path.strip_prefix(from).ok()?;
    Some(match rest.as_os_str().is_empty() {
        true => to.to_owned(),
        false => to.join(rest),
    })
}

impl SessionManager {
    /// What [`SessionManager::move_under`] of `from` to `to` in `space` would do now. Reads only.
    pub fn plan_move(&self, space: &str, from: &str, to: &str) -> Result<MovePlan> {
        let (from, to) = Self::check_move(space, from, to, MoveScope::Under)?;
        let pool = self.pool()?;
        let store = pool.store.clone().ok_or(SessionError::Released)?;
        let look = store.move_look(space, (from, to), MoveScope::Under)?;
        let loaded = look.docs.iter().filter(|(_, old, _)| {
            pool.sessions.contains_key(old) || pool.blob_sessions.contains_key(old)
        });
        Ok(MovePlan {
            docs: look.docs.len() as u64,
            loaded: loaded.count() as u64,
            taken: look.taken,
            taken_count: look.taken_count,
            unreadable: look.unreadable,
        })
    }

    /// **Move every doc at `from` or below it to the same place under `to`** (`docs/SESSIONS.md`,
    /// "Moving documents"): a folder the host renamed. By whole parts, loaded docs and stored ones
    /// alike, in one transaction with [`MoveOptions::host_ops`], on disk when it returns: all or
    /// none. An open doc goes on under its new key, its connections with it, and nothing typed
    /// meanwhile is lost. A doc whose own record can't be read moves too, and is named. Copies set
    /// aside follow their file.
    ///
    /// The host renames the folder itself, before the call. `to` at or below `from` is refused
    /// (exit 2).
    pub fn move_under(
        &self,
        space: &str,
        from: &str,
        to: &str,
        opts: &MoveOptions<'_>,
    ) -> Result<MoveAnswer> {
        self.move_docs(space, from, to, MoveScope::Under, opts)
    }

    /// [`SessionManager::rekey`] with [`MoveOptions`], on disk when it returns: one file renamed,
    /// as safely as a folder. Within one space.
    pub fn rekey_with(
        &self,
        old: &DocKey,
        new: &DocKey,
        opts: &MoveOptions<'_>,
    ) -> Result<MoveAnswer> {
        if old.space != new.space {
            return Err(SessionError::BadPath(
                "a document is renamed within its space".into(),
            ));
        }
        let out = self.move_docs(&old.space, &old.path, &new.path, MoveScope::One, opts)?;
        match out {
            MoveAnswer::Moved { docs: 0, .. } => Err(SessionError::NotFound(old.clone())),
            out => Ok(out),
        }
    }

    fn check_move<'p>(
        space: &str,
        from: &'p str,
        to: &'p str,
        scope: MoveScope,
    ) -> Result<(&'p str, &'p str)> {
        let (from, to) = match scope {
            MoveScope::Under => (plain(from), plain(to)),
            MoveScope::One => (from, to),
        };
        let bad = |m: &str| Err(SessionError::BadPath(m.into()));
        if from.is_empty() || to.is_empty() {
            return bad("a move needs both paths");
        }
        if from == to {
            return bad("the two paths are the same");
        }
        let below = to.strip_prefix(from).is_some_and(|r| r.starts_with('/'));
        if scope == MoveScope::Under && below {
            return bad("a folder can't move into itself");
        }
        for path in [from, to] {
            Self::not_aside(&DocKey {
                space: space.to_owned(),
                path: path.to_owned(),
            })?;
        }
        Ok((from, to))
    }

    fn move_docs(
        &self,
        space: &str,
        from: &str,
        to: &str,
        scope: MoveScope,
        opts: &MoveOptions<'_>,
    ) -> Result<MoveAnswer> {
        let (from, to) = Self::check_move(space, from, to, scope)?;
        // the store's turn too is asked for ahead of the agents': every doc waits for this
        crate::fair::in_prompt_lane(|| self.move_docs_in(space, from, to, scope, opts))
    }

    fn move_docs_in(
        &self,
        space: &str,
        from: &str,
        to: &str,
        scope: MoveScope,
        opts: &MoveOptions<'_>,
    ) -> Result<MoveAnswer> {
        let mut pool = self.pool()?;
        let store = pool.store.clone().ok_or(SessionError::Released)?;
        // (nothing opens while the pool is held: what the look names loaded stays so)
        let look = store.move_look(space, (from, to), scope)?;
        if scope == MoveScope::One && look.docs.is_empty() {
            return Err(SessionError::NotFound(DocKey {
                space: space.to_owned(),
                path: from.to_owned(),
            }));
        }
        let named = |k: &DocKey| opts.aside_first.contains(k);
        if look.taken_count > look.taken.iter().filter(|k| named(k)).count() as u64 {
            let keys: Vec<DocKey> = look.taken.iter().filter(|k| !named(k)).cloned().collect();
            let count = look.taken_count - (look.taken.len() - keys.len()) as u64;
            return Ok(MoveAnswer::Taken { keys, count });
        }
        let (text, blobs) = Self::loaded_of(&pool, &look);
        let (mut held_text, mut held_blobs) = {
            let end = Instant::now() + BUSY_AFTER;
            let mut t = Vec::with_capacity(text.len());
            let mut b = Vec::with_capacity(blobs.len());
            // all of them asked before any is waited for (test builds, MPC_MOVE_TRACE: the order)
            #[cfg(test)]
            if std::env::var_os("MPC_MOVE_TRACE").is_some() {
                let ids = |k: &DocKey| store.find(k).ok().flatten();
                let t: Vec<_> = text
                    .iter()
                    .map(|(_, k, _)| (ids(k), k.path.clone()))
                    .collect();
                let b: Vec<_> = blobs
                    .iter()
                    .map(|(_, k, _)| (ids(k), k.path.clone()))
                    .collect();
                eprintln!(
                    "MOVE-ORDER | {from} -> {to} | the pool's lock, then asked at once: text {t:?}, \
                     any-file {b:?}; taken in that order; then the store's turn (the barrier)"
                );
            }
            let asked: Vec<_> = text.iter().map(|(s, ..)| s.ask_hold()).collect();
            let asked_blobs: Vec<_> = blobs.iter().map(|(s, ..)| s.ask_hold()).collect();
            for (a, (_, old, new)) in asked.into_iter().zip(&text) {
                match a.until(end)? {
                    Some(g) => t.push((g, old, new)),
                    None => return Ok(MoveAnswer::Busy { key: old.clone() }),
                }
                #[cfg(test)]
                passed::note(old, crate::fair::last_wait_for_tests());
            }
            for (a, (_, old, new)) in asked_blobs.into_iter().zip(&blobs) {
                match a.until(end)? {
                    Some(g) => b.push((g, old, new)),
                    None => return Ok(MoveAnswer::Busy { key: old.clone() }),
                }
                #[cfg(test)]
                passed::note(old, crate::fair::last_wait_for_tests());
            }
            (t, b)
        };
        // the ones that make room, if they are open: their last words first
        let mut unwritten = HashMap::new();
        for key in look.taken.iter().filter(|k| named(k)) {
            let left = match (pool.sessions.get(key), pool.blob_sessions.get(key)) {
                (Some(s), _) => s.close_aside(ASIDE_REASON)?.map(Unwritten::File),
                (_, Some(s)) => s.close_aside(ASIDE_REASON)?.map(Unwritten::Version),
                _ => None,
            };
            pool.sessions.remove(key);
            pool.blob_sessions.remove(key);
            pool.parked.remove(key);
            unwritten.insert(key.clone(), left);
        }
        let first: Vec<DocKey> = look.taken.iter().filter(|k| named(k)).cloned().collect();
        let now = self.host.now_ms();
        // the plant: every doc let go before the move's commit (a change made then can come
        // before it in the store's order)
        if crate::beta_plant::planted("move-releases-before-its-commit") {
            for (g, _, new) in std::mem::take(&mut held_text) {
                g.moved((*new).clone(), |p| file_after(p, opts.files));
            }
            for (g, _, new) in std::mem::take(&mut held_blobs) {
                g.moved((*new).clone(), |p| file_after(p, opts.files));
            }
            #[cfg(test)]
            passed::released();
        }
        // in the group like any change: on disk before the answer, below
        let (done, mark) =
            store.marked(|| store.move_docs(space, (from, to), scope, opts.host_ops, &first, now));
        let done = done?;
        let (look, mut aside) = match done {
            MovedDocs::Moved { look, aside } => (look, aside),
            MovedDocs::Taken { keys, count } => return Ok(MoveAnswer::Taken { keys, count }),
        };
        // on disk: every doc that is open goes by its new key before anybody gets in
        // (the plant: one of them keeps its old one)
        let skip = usize::from(crate::beta_plant::planted("move-leaves-a-session-behind"));
        for (g, _, new) in held_text.into_iter().skip(skip) {
            g.moved((*new).clone(), |p| file_after(p, opts.files));
        }
        for (g, _, new) in held_blobs {
            g.moved((*new).clone(), |p| file_after(p, opts.files));
        }
        Self::rename_in(&mut pool.sessions, &look);
        Self::rename_in(&mut pool.blob_sessions, &look);
        Self::rename_in(&mut pool.parked, &look);
        drop(pool);
        for a in &mut aside {
            if let Some(was) = a.was.clone() {
                self.told_aside(&was, a);
                a.unwritten = unwritten.remove(&was).flatten();
            }
        }
        // every doc let go: whoever writes in them goes on, after the move in the store's one
        // order, so no change of theirs is on disk without it. Then on disk before the answer: a
        // commit that waits for the disk covers the move, the group's own or one made here
        #[cfg(test)]
        passed::released();
        if let Err(e) = store.on_disk(mark, "move") {
            // the disk refused it: the store goes back to before the move, and so do the docs
            self.unmove(&look, opts.files);
            return Err(e.into());
        }
        let docs = look.docs.len() as u64;
        self.host.on_event(&AuditEvent::DocsMoved {
            space: space.to_owned(),
            from: from.to_owned(),
            to: to.to_owned(),
            docs,
        });
        let unreadable = look
            .docs
            .iter()
            .filter(|(_, o, _)| look.unreadable.contains(o));
        Ok(MoveAnswer::Moved {
            docs,
            unreadable: unreadable.map(|(_, _, new)| new.clone()).collect(),
            aside,
        })
    }

    /// A move the disk refused, undone in memory: each loaded doc back at its old key and its
    /// file's old path, and its entry in the pool with it (the store goes back to before the move
    /// at its reopen). Every doc is asked for at once and waited for, under the pool's lock, for
    /// at most as long as the move waits for one ([`BUSY_AFTER`]): one whose call holds it
    /// longer (a slow or hung disk) is taken out of the pool instead (`Session::retire`) and loads
    /// afresh at its next open, at the old key. A pool entry and its doc never disagree on the
    /// key, and nobody waits for the one call. The plant `unmove-puts-back-only` puts the pool
    /// back alone.
    fn unmove(&self, look: &MoveLook, files: Option<(&Path, &Path)>) {
        let Ok(mut pool) = self.pool() else {
            return;
        };
        let back = MoveLook {
            docs: look
                .docs
                .iter()
                .map(|(id, o, n)| (*id, n.clone(), o.clone()))
                .collect(),
            taken: Vec::new(),
            taken_count: 0,
            unreadable: Vec::new(),
        };
        let files = files.map(|(from, to)| (to, from));
        let (text, blobs) = Self::loaded_of(&pool, &back);
        let put_back_only = crate::beta_plant::planted("unmove-puts-back-only");
        let end = Instant::now() + BUSY_AFTER;
        let asked: Vec<_> = text.iter().map(|(s, ..)| s.ask_hold()).collect();
        let asked_blobs: Vec<_> = blobs.iter().map(|(s, ..)| s.ask_hold()).collect();
        for (a, (s, now, old)) in asked.into_iter().zip(&text) {
            match a.until_any(end) {
                Some(g) => g.moved(old.clone(), |p| file_after(p, files)),
                None if put_back_only => {}
                None => {
                    s.retire();
                    pool.sessions.remove(now);
                    pool.retired.push(Retired::Text(s.clone()));
                }
            }
        }
        for (a, (s, now, old)) in asked_blobs.into_iter().zip(&blobs) {
            match a.until_any(end) {
                Some(g) => g.moved(old.clone(), |p| file_after(p, files)),
                None if put_back_only => {}
                None => {
                    s.retire();
                    pool.blob_sessions.remove(now);
                    pool.retired.push(Retired::Blob(s.clone()));
                }
            }
        }
        Self::rename_in(&mut pool.sessions, &back);
        Self::rename_in(&mut pool.blob_sessions, &back);
        Self::rename_in(&mut pool.parked, &back);
    }

    /// The loaded docs of `look`, by id: each with its key and its key after.
    #[allow(clippy::type_complexity)]
    fn loaded_of(
        pool: &Pool,
        look: &MoveLook,
    ) -> (
        Vec<(Arc<Session>, DocKey, DocKey)>,
        Vec<(Arc<BlobSession>, DocKey, DocKey)>,
    ) {
        let mut all: Vec<&(DocId, DocKey, DocKey)> = look.docs.iter().collect();
        all.sort_unstable_by_key(|(id, ..)| *id);
        let (mut text, mut blobs) = (Vec::new(), Vec::new());
        for (_, old, new) in all {
            if let Some(s) = pool.sessions.get(old) {
                text.push((s.clone(), old.clone(), new.clone()));
            }
            if let Some(s) = pool.blob_sessions.get(old) {
                blobs.push((s.clone(), old.clone(), new.clone()));
            }
        }
        (text, blobs)
    }

    /// What `map` keeps by key, under the new ones: out first, then in, as a new key may be another
    /// moving doc's old one.
    fn rename_in<T>(map: &mut HashMap<DocKey, T>, look: &MoveLook) {
        let out: Vec<(DocKey, T)> = look
            .docs
            .iter()
            .filter_map(|(_, old, new)| Some((new.clone(), map.remove(old)?)))
            .collect();
        map.extend(out);
    }
}

/// Test builds: how many calls went into each doc between a move's asking for it and its turn there
/// (`crate::fair::last_wait_for_tests`: counted in the lock's queue, no clock).
#[cfg(test)]
pub(crate) mod passed {
    use std::cell::RefCell;

    use super::DocKey;

    thread_local! {
        static PASSED: RefCell<Vec<(DocKey, u64)>> = const { RefCell::new(Vec::new()) };
    }

    pub(super) fn note(key: &DocKey, calls: u64) {
        PASSED.with(|p| p.borrow_mut().push((key.clone(), calls)));
    }

    /// What this thread's moves noted since the last take.
    pub(crate) fn take() -> Vec<(DocKey, u64)> {
        PASSED.with(|p| p.take())
    }

    thread_local! {
        static RELEASED: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    }

    /// Test builds: `f` runs once, on this thread, when its next move has let every doc go and
    /// before it waits for the disk.
    pub(crate) fn on_release(f: impl FnOnce() + 'static) {
        RELEASED.with(|r| *r.borrow_mut() = Some(Box::new(f)));
    }

    pub(super) fn released() {
        if let Some(f) = RELEASED.with(|r| r.borrow_mut().take()) {
            f();
        }
    }
}

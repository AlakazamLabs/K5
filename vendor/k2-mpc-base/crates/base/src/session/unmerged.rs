//! An outside save the kit couldn't take in: what it remembers of one, when it stops trying by
//! itself, and what a host is told ([`UnmergedSave`], `docs/SESSIONS.md`, "A merge that fails").
//!
//! Each failed try costs something (a live doc is reloaded, its carets, views and undo history
//! gone), so the looks the kit makes by itself stop
//! after [`MERGE_TRIES`] each. A forced look always tries. While the record is there nothing is
//! written to the file.

use super::disk::FileStat;

/// Failed tries at one outside save before the kit leaves it alone by itself: the stat backup
/// after two looks, the tick's write-back after two of its own.
const MERGE_TRIES: u32 = 2;

/// An outside save a doc's file holds and the doc doesn't, because the kit couldn't take it in
/// ([`super::Status::unmerged_save`]; a stored file's [`super::BlobStatus::unmerged_save`]). Nothing
/// is written to the file meanwhile. Metadata only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct UnmergedSave {
    /// Since when (the host's clock): the first failed try of this session with no later look
    /// that found the file and the doc in step.
    pub since_ms: u64,
    /// The kit has stopped trying by itself. It tries again when the file changes, on a file
    /// event, at a `flush`, when the doc leaves memory and at its next load; and, when the doc gets
    /// its first change to write, at its next write-backs. Always `false` for a stored file (a blob
    /// doc): a try costs its members nothing, so the kit goes on, ever less often, up to a minute
    /// apart.
    pub left_alone: bool,
}

impl UnmergedSave {
    /// A stored file's (`tier0.rs`): the kit tries on, ever less often, so it is never left alone.
    pub(super) fn tried_on(since_ms: u64) -> UnmergedSave {
        UnmergedSave {
            since_ms,
            left_alone: false,
        }
    }
}

/// Why the kit looks at the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Look {
    /// The stat backup: the file is read when its stat says it changed.
    Backup,
    /// A write-back the tick started: it looks before it writes.
    TickWrite,
    /// A file event, a flush, an open, an unload: the file is read, and a save in it merged.
    Forced,
}

/// An outside save the file holds and the doc doesn't: its merge failed.
#[derive(Debug, Clone)]
pub(super) struct Unmerged {
    /// The file as the failed look read it: its stat, and its bytes' keyed hash (an equal stat
    /// within the file's mtime tick says nothing about its content).
    stat: FileStat,
    hash: Vec<u8>,
    /// Its failed merges so far. A store reopened after a failed commit starts them again.
    tries: u32,
    /// Those of them in a write-back the tick started.
    ticked: u32,
    /// [`UnmergedSave::since_ms`]: kept when the file changes to another save that fails too.
    since_ms: u64,
    /// The host was told the kit stopped trying this save.
    told: bool,
}

impl Unmerged {
    /// The record after `look`, made at `now`, failed to take in the save in a file read as `stat`
    /// and `hash`; `before` is the one there was.
    pub(super) fn after(
        before: Option<Unmerged>,
        stat: FileStat,
        hash: Vec<u8>,
        look: Look,
        now: u64,
    ) -> Unmerged {
        let since_ms = before.as_ref().map_or(now, |u| u.since_ms);
        let same = before.filter(|u| u.is(stat, &hash));
        let (tries, ticked, told) = same.map_or((0, 0, false), |u| (u.tries, u.ticked, u.told));
        Unmerged {
            stat,
            hash,
            tries: tries.saturating_add(1),
            ticked: ticked.saturating_add(u32::from(look == Look::TickWrite)),
            since_ms,
            told,
        }
    }

    /// Whether this is the save in a file read as `stat` and `hash`.
    pub(super) fn is(&self, stat: FileStat, hash: &[u8]) -> bool {
        self.stat == stat && self.hash == hash
    }

    /// Whether a look the kit makes by itself leaves it alone (module docs). A forced look always
    /// tries.
    pub(super) fn left_alone(&self, look: Look) -> bool {
        // (the plants: no limit)
        match look {
            Look::Backup => {
                self.tries >= MERGE_TRIES
                    && !crate::beta_plant::planted("merge-retries-without-limit")
            }
            Look::TickWrite => {
                self.ticked >= MERGE_TRIES
                    && !crate::beta_plant::planted("write-back-retries-without-limit")
            }
            Look::Forced => false,
        }
    }

    /// Whether every look the kit makes by itself now leaves it alone; the tick's write-back is
    /// one of them while the doc has changes to write (`dirty`).
    fn stopped(&self, dirty: bool) -> bool {
        self.left_alone(Look::Backup) && (!dirty || self.left_alone(Look::TickWrite))
    }

    /// What the host is told of it.
    pub(super) fn report(&self, dirty: bool) -> UnmergedSave {
        UnmergedSave {
            since_ms: self.since_ms,
            left_alone: self.stopped(dirty),
        }
    }

    /// The failed tries so far, the one time the kit stops trying this save; `None` otherwise.
    pub(super) fn stops_now(&mut self, dirty: bool) -> Option<u32> {
        // (the plant: told at every failed try after it stopped)
        let again = crate::beta_plant::planted("left-alone-told-every-time");
        if !self.stopped(dirty) || (self.told && !again) {
            return None;
        }
        self.told = true;
        Some(self.tries)
    }

    /// The store that failed it is back: tried as if for the first time.
    pub(super) fn start_again(&mut self) {
        self.tries = 0;
        self.ticked = 0;
    }
}

/// Why a doc that leaves memory left its last version out of its file, for the host: the last
/// write-back's error, or nothing failed and the file was in use.
pub(super) fn unwritten(e: Option<super::SessionError>) -> String {
    match e {
        Some(e) => e.to_string(),
        None => "the doc's last version isn't in the file, which an app or the host is using: the \
                 store has it, and it is written once the doc is open again"
            .into(),
    }
}

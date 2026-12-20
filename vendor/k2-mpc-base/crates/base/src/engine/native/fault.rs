//! A native doc whose engine failed: which refusals say the doc in memory is done with, and the
//! one door to the engine's doc, which nothing goes through after an engine fault.
//!
//! - **The reload codes** ([`RELOAD_CODES`]): the refusals whose documented next step is to drop
//!   the document and load it again from its store. The session does that when one reaches it
//!   (`Session::recover`); any other refusal leaves the doc as it was.
//! - **An engine fault** (`codes::INVARIANT`) also leaves the engine's memory part-written: the
//!   engine's contract is that the host reads nothing more from the document, drops it and
//!   loads it again. [`Live`] holds the engine's doc with that mark: the adapter's calls are
//!   refused before they reach the engine ([`DocError::Pending`](crate::doc::DocError::Pending)),
//!   those that can't fail answer without it, and a read that got past both stops a debug
//!   build, as the engine's own does.

use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicBool, Ordering};

use kessel_crdt::engine::Doc as NDoc;
use kessel_crdt::refusal::{codes, Code, Refusal};

/// The refusals after which the doc is loaded again from its store, each by the engine's own
/// text for it:
/// - `codes::INVARIANT`: an invariant broke, or a walk passed its proven bound ("the host reloads the
///   document from its store"; nothing more is read from it);
/// - `MPCE-E580`: the store lacks a stable-point record the engine returned. The kit writes each
///   in its change's transaction, so one that is missing is lost ("if the S record's bytes are
///   lost before they are written, reload the document from the host's store");
/// - `MPCE-E1018`: another writer changed the store ("reload the document from the store, then
///   make the change again");
/// - `MPCE-E584`, `MPCE-E585`: a purge's or a cut's store switch is still open, or was released
///   with another token. The kit holds one only inside the call that opened it, so a call that
///   meets either met a switch nothing will release ("drop this document and load it again
///   from the store").
pub(crate) const RELOAD_CODES: [Code; 5] = [
    codes::INVARIANT,
    codes::S_RECORD_MISSING,
    codes::STORE_MOVED,
    codes::PURGE_SWITCH_PENDING,
    codes::SWITCH_TOKEN_MISMATCH,
];

/// Whether `code` is one of [`RELOAD_CODES`].
pub(crate) fn reloads(code: &str) -> bool {
    RELOAD_CODES.iter().any(|c| c.0 == code)
}

/// The engine's doc, and whether the engine faulted in it (module docs). Every use of the
/// engine's doc goes through here.
pub(super) struct Live {
    doc: NDoc,
    faulted: AtomicBool,
}

impl Live {
    pub(super) fn new(doc: NDoc) -> Self {
        Live {
            doc,
            faulted: AtomicBool::new(false),
        }
    }

    /// The engine faulted in this doc: nothing reads it any more.
    pub(super) fn fault(&self) {
        self.faulted.store(true, Ordering::Relaxed);
    }

    /// Whether the engine faulted in this doc.
    pub(super) fn faulted(&self) -> bool {
        self.faulted.load(Ordering::Relaxed)
    }

    /// Debug builds: a faulted doc is never read (a bug of the adapter's, not of its caller).
    fn unfaulted(&self) {
        debug_assert!(
            !self.faulted(),
            "the engine's doc is read after an engine fault: it is dropped and loaded again first"
        );
    }
}

impl Deref for Live {
    type Target = NDoc;

    fn deref(&self) -> &NDoc {
        self.unfaulted();
        &self.doc
    }
}

impl DerefMut for Live {
    fn deref_mut(&mut self) -> &mut NDoc {
        self.unfaulted();
        &mut self.doc
    }
}

/// The engine calls a row can make fail ([`engine_call`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EngineCall {
    /// A change (`Engine::edit_as`, `Engine::edit_without_hunks`).
    Edit,
    /// A purge (`Engine::purge`).
    Purge,
    /// A cut's adoption (`Engine::adopt_cut`).
    Cut,
    /// A read of a root's blame runs.
    Blame,
    /// A read of a root's whole text (`ReadText::text`).
    Text,
}

/// `f`, an engine call of kind `call` on a live doc. In test builds a row may have armed the
/// next one to fail ([`NEXT_FAULT`]): with an engine fault the engine's memory takes the call and
/// only its answer is lost, as a commit that fails after the engine's append leaves it; any
/// other refusal comes back before the call, with nothing taken.
pub(super) fn engine_call<T>(
    call: EngineCall,
    f: impl FnOnce() -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    #[cfg(test)]
    if let Some((_, r)) = NEXT_FAULT.with(|n| n.borrow_mut().take_if(|(at, _)| *at == call)) {
        if r.code() == codes::INVARIANT {
            drop(f());
        }
        return Err(r);
    }
    #[cfg(not(test))]
    let _ = call;
    f()
}

#[cfg(test)]
thread_local! {
    /// Test builds only: the next engine call of that kind on this thread ends in this refusal
    /// ([`engine_call`]).
    pub(crate) static NEXT_FAULT: std::cell::RefCell<Option<(EngineCall, Refusal)>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The engine's codes that reload the doc are the five above and no other, of every code the
    /// engine declares; and the kit's error for a refusal says the same by its code.
    #[test]
    fn the_reload_codes_are_the_engines_own() {
        let mut reloading: Vec<&str> = codes::ALL
            .iter()
            .filter(|c| reloads(c.0))
            .map(|c| c.0)
            .collect();
        reloading.sort_unstable();
        assert_eq!(
            reloading,
            [
                "MPCE-E1018",
                "MPCE-E580",
                "MPCE-E584",
                "MPCE-E585",
                codes::INVARIANT.0
            ],
            "row: the codes that reload a doc"
        );
        assert!(
            codes::ALL.len() > 60,
            "control: {} codes were asked",
            codes::ALL.len()
        );
    }
}

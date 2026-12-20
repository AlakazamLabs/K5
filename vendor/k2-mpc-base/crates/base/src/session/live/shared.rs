//! **The shared writer**: the one everybody writes under who comes to a doc at its writers cap
//! ([`Config::writers_max`]), so a full doc is never read-only for anybody.
//!
//! **Two things a connection has.** Its **handle** ([`Member::client`], with its lease, its wire id
//! and the tag of the keys it mints) is its own, always. What its edits go into the engine as is its
//! **engine writer** ([`Session::engine_writer`]): the handle, or past the cap the doc's shared
//! writer. One engine writer can take several people's edits, because every edit is made by the
//! session's own doc, in order, at that writer's next clock.
//!
//! **Nobody owns it.** It has no owner row and no kind row, so no kit hands it to a person or an
//! agent, and it isn't counted against the cap. **A writer with no owner row is nobody's: who wrote
//! is read from the change** (`changes`, through `change_clocks`), never from the writer.
//!
//! **Which connection made a change** is in its log entry: under the shared writer the entry names the
//! connection, not the writer ([`logged`]). So two people who type in turns leave no row but their
//! changes', and a kit before this one, which reads the entry, names the same connection.

use super::*;
use crate::store::SharedPlace;

/// Past this many of its clocks a load draws another shared writer: a revert record holds 32-bit
/// clocks, and the writer of everybody who comes after must never run into the end of them.
const CLOCKS_MAX: u64 = 1 << 31;

/// The doc's shared writer, as this session has it.
#[derive(Debug, Default)]
pub(super) struct Shared {
    /// The store's, or one drawn at the first edit that needs it (a join alone draws none).
    writer: Option<ClientId>,
    /// The store remembers it: a change under it landed.
    stored: bool,
    /// [`AuditEvent::WriterShared`] was given in this load.
    told: bool,
}

impl Shared {
    /// The one the store remembers for `doc`, unless it is near the end of its clocks.
    pub(super) fn load(store: &DocStore, id: DocId, doc: &Doc) -> Result<Self> {
        let known = match place(store, doc) {
            Some(p) => store.shared_writer(id, p)?,
            None => None,
        };
        let writer = known.filter(|c| doc.clock_of(*c) < clocks_max());
        Ok(Self {
            stored: writer.is_some(),
            writer,
            told: false,
        })
    }

    pub(super) fn is(&self, c: ClientId) -> bool {
        self.writer == Some(c)
    }

    /// Test builds only: the writer, drawn or stored.
    #[cfg(test)]
    pub(super) fn writer_for_tests(&self) -> Option<ClientId> {
        self.writer
    }
}

/// Whom the log entry of a change names ([`crate::store::LogEntry::client`]): the writer, or for one who
/// shares it their connection's own id, `wire`. Nothing applies a change by its entry's id.
pub(super) fn logged(shares: bool, writer: ClientId, wire: ClientId) -> ClientId {
    // the plant: the log names the writer they all share
    match shares && !crate::beta_plant::planted("log-names-the-shared-writer") {
        true => wire,
        false => writer,
    }
}

/// Where the store remembers `doc`'s shared writer. `None`: nowhere (a native doc in a store with no
/// incarnation), so each load draws its own.
fn place(store: &DocStore, doc: &Doc) -> Option<SharedPlace> {
    if !doc.is_native() {
        return Some(SharedPlace::Standard);
    }
    // the plant: a copied or restored store goes on with the writer it was copied with
    if crate::beta_plant::planted("shared-writer-ignores-the-incarnation") {
        return Some(SharedPlace::Standard);
    }
    #[cfg(feature = "native")]
    return store.incarnation().map(|i| SharedPlace::Native(i.epoch));
    #[cfg(not(feature = "native"))]
    {
        let _ = store;
        None
    }
}

/// [`CLOCKS_MAX`]; a row sets a small one, which no test could type its way to otherwise.
fn clocks_max() -> u64 {
    #[cfg(test)]
    if let Some(n) = CLOCKS_MAX_FOR_TESTS.with(std::cell::Cell::get) {
        return n;
    }
    CLOCKS_MAX
}

#[cfg(test)]
thread_local! {
    /// Test builds only: [`CLOCKS_MAX`] of this thread's loads.
    pub(crate) static CLOCKS_MAX_FOR_TESTS: std::cell::Cell<Option<u64>> =
        const { std::cell::Cell::new(None) };
}

impl Session {
    /// Test builds only: the doc's shared writer as this session has it (drawn or stored), `None`
    /// before a change needed one. The same on every engine: it reads the session's record, never
    /// the engine's state.
    #[cfg(test)]
    pub(crate) fn shared_writer_for_tests(&self) -> Result<Option<ClientId>> {
        let st = self.lock()?;
        Ok(st.shared.writer_for_tests())
    }

    /// The writer member `i`'s edits go into the engine as: its own, or the doc's shared one
    /// ([`Member::shares`]).
    pub(super) fn engine_writer(&self, st: &mut State, i: usize) -> Result<ClientId> {
        let m = &st.members[i];
        if !m.shares {
            return Ok(m.client);
        }
        if let Some(c) = st.shared.writer {
            return Ok(c);
        }
        let c = fresh_client(self.store(st)?, self.doc_id, |c| Self::id_taken(st, c))?;
        st.shared.writer = Some(c);
        Ok(c)
    }

    /// Where a change under the shared writer (`shares`) is to write it down: at the first one since
    /// it was drawn.
    pub(super) fn shared_draws(
        &self,
        st: &State,
        shares: bool,
        writer: ClientId,
    ) -> Option<(SharedPlace, ClientId)> {
        if !shares || st.shared.stored {
            return None;
        }
        Some((place(st.store.as_ref()?, &st.doc)?, writer))
    }

    /// A change under the shared writer by `pid` landed. Told once a load
    /// ([`AuditEvent::WriterShared`]): nobody is shut out any more, so nobody would report a doc that
    /// fills up with writers.
    pub(super) fn shared_landed(&self, st: &mut State, pid: &str) {
        let first = !std::mem::replace(&mut st.shared.stored, true);
        if std::mem::replace(&mut st.shared.told, true)
            || crate::beta_plant::planted("sharing-untold")
        {
            return;
        }
        // sharing is by design there, from the first person on: nothing to tell
        if self.config.writers_max == 1 && !crate::beta_plant::planted("sharing-told-at-one") {
            return;
        }
        // best effort: the change landed
        if self.owners(st).is_err() {
            return;
        }
        self.emit(AuditEvent::WriterShared {
            key: st.key.clone(),
            pid: pid.to_owned(),
            first,
            writers: writers::count_writers(st) as u64,
            max: self.config.writers_max as u64,
        });
    }
}

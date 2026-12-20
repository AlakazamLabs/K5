//! Whose a live character is, for D1 (undo spec, D1a): a fresh change reuses only what its own
//! author wrote.
//!
//! A character's provenance root names a **writer**, and the writer's owner row a person. A writer
//! with no owner row is nobody's (the doc's shared writer, `shared.rs`): several people's characters
//! stand side by side under it, joined in one run, and each is **its change's author's**. The change
//! is found by the character's own clock, so two people who took turns inside one word are told apart
//! character by character. Every change before this one has landed, so the store has it
//! (`change_clocks`), one still waiting for the disk in a group of commits too.
//!
//! **What it costs.** Nothing where every writer is owned: no read of the store. Else one read for
//! the edit, opened at the first character asked about, and two lookups for each change that wrote in
//! the words the edit touches (never in the rest of the line).

use std::cell::{Cell, OnceCell};

use super::*;
use crate::engine::Units;
use crate::store::AuthorsAt;

/// Who asks, and where the answers are.
pub(super) struct Who<'a> {
    pub(super) store: &'a DocStore,
    pub(super) doc: DocId,
    pub(super) owners: &'a HashMap<ClientId, String>,
    pub(super) pid: &'a str,
}

enum Whose {
    Own,
    Others,
    /// Nobody owns the writer: the root of the run's first character.
    Ask(ElemId),
}

/// The last change asked about: from byte `byte` (clock `clock`) of the run at `run`, up to its
/// clock `end`.
#[derive(Clone, Copy)]
struct Last {
    run: usize,
    byte: usize,
    clock: u64,
    end: u64,
    own: bool,
}

/// Whose the characters of one stretch of `text` are.
pub(super) struct Owned<'a> {
    who: &'a Who<'a>,
    text: &'a str,
    units: Units,
    /// In order, without a gap: start, end, whose.
    runs: Vec<(usize, usize, Whose)>,
    read: OnceCell<Option<AuthorsAt<'a>>>,
    last: Cell<Option<Last>>,
}

impl<'a> Owned<'a> {
    /// Of `text[lo..hi]`, text root `root`'s live text.
    pub(super) fn of(
        who: &'a Who<'a>,
        prov: &Prov,
        root: &str,
        text: &'a str,
        (lo, hi): (usize, usize),
    ) -> Self {
        let mut at = lo;
        let mut runs = Vec::new();
        for r in prov.query(root, text, lo, hi) {
            let from = r.root.unwrap_or(r.id);
            let whose = match who.owners.get(&from.client) {
                Some(o) if o == who.pid => Whose::Own,
                Some(_) => Whose::Others,
                None => Whose::Ask(from),
            };
            let end = at + r.bytes as usize;
            runs.push((at, end, whose));
            at = end;
        }
        Self {
            who,
            text,
            units: prov.units(),
            runs,
            read: OnceCell::new(),
            last: Cell::new(None),
        }
    }

    /// Whether the character at byte `b` is the asker's own. One past the stretch is nobody's.
    pub(super) fn at(&self, b: usize) -> bool {
        let k = self.runs.partition_point(|r| r.1 <= b);
        match self.runs.get(k) {
            Some((start, _, whose)) if *start <= b => match whose {
                Whose::Own => true,
                Whose::Others => false,
                Whose::Ask(from) => self.ask(*start, *from, b),
            },
            _ => false,
        }
    }

    fn ask(&self, run: usize, from: ElemId, b: usize) -> bool {
        // the plant: the shared writer's text is the asker's, whoever typed it
        if crate::beta_plant::planted("shared-text-is-ones-own") {
            return true;
        }
        // the plant: a joined run is all its first author's
        let whole = crate::beta_plant::planted("shared-run-is-its-first-authors");
        let last = self.last.get().filter(|l| l.run == run && l.byte <= b);
        let (byte, clock) = last.map_or((run, from.clock), |l| (l.byte, l.clock));
        let clock = match whole {
            true => from.clock,
            false => clock + self.units.of(&self.text[byte..b]),
        };
        let (end, own) = match last.filter(|l| clock < l.end) {
            Some(l) => (l.end, l.own),
            None => self.read(from.client, clock),
        };
        self.last.set(Some(Last {
            run,
            byte: b,
            clock,
            end,
            own,
        }));
        own
    }

    /// Whether the change that inserted `client`'s clock `clock` is the asker's, and where its
    /// clocks end. Not told: somebody else's, that one character.
    fn read(&self, client: ClientId, clock: u64) -> (u64, bool) {
        let read = || self.who.store.authors_at(self.who.doc).ok();
        let told = self.read.get_or_init(read).as_ref();
        match told.and_then(|r| r.at(client, clock)) {
            Some((end, author)) => (end, author == self.who.pid),
            None => (clock + 1, false),
        }
    }
}

//! A file type's check of every new version of a blob doc the kit commits
//! ([`BlobPack::check_change`]; `docs/SESSIONS.md`, "A pack's check of every new version"), the
//! blob tier's [`super::super::Pack::check_edit`]: asked before the commit, with the current
//! version's bytes and the new one's, so a refusal leaves nothing written.

use super::struct_index::Target;
use super::verbs::{Applied, Span};
use super::*;

/// Whether the verb path's fault `$m` ([`crate::differential::Tier0VerbMutant`]) is planted on
/// this thread (test-only; always false in a host's build).
macro_rules! planted {
    ($m:ident) => {
        plant_on!(
            crate::differential::tier0_verb_mutant()
                == Some(crate::differential::Tier0VerbMutant::$m)
        )
    };
}

/// What makes a new version ([`BlobChange::how`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum BlobChangeHow<'a> {
    /// A verb of the file type's, by its name (`page add`).
    Verb(&'a str),
    /// A batch of them, as one change.
    Batch,
    /// A whole-file write ([`BlobSession::write`], [`BlobSession::write_bytes`]).
    Write,
    /// A save the host is about to make itself ([`BlobSession::expect_save`]), asked before the
    /// ticket is given.
    Save,
    /// A version made current again ([`BlobSession::restore`]).
    Restore(VersionId),
    /// A version's change taken away ([`BlobSession::run_revert`]: a revert, an undo, a redo).
    Revert(VersionId),
    /// The file type's own merge of an outside save ([`BlobPack::merge3_bytes`]).
    Merge,
}

/// A new version about to be committed ([`BlobPack::check_change`]).
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct BlobChange<'a> {
    /// The version it would replace: the doc's current one, whose bytes are `before`.
    pub from: VersionId,
    /// `before`'s size, in bytes.
    pub size_before: u64,
    /// `after`'s size, in bytes.
    pub size_after: u64,
    pub how: BlobChangeHow<'a>,
    /// Who makes it; `None` for the kit's merge of an outside save ([`BlobChangeHow::Merge`]).
    pub participant: Option<&'a Participant>,
}

impl<'a> BlobChange<'a> {
    /// A change from version `from` (the kit makes them; a pack's own tests may).
    pub fn new(
        from: VersionId,
        size_before: u64,
        size_after: u64,
        how: BlobChangeHow<'a>,
        participant: Option<&'a Participant>,
    ) -> Self {
        BlobChange {
            from,
            size_before,
            size_after,
            how,
            participant,
        }
    }
}

/// A reader that keeps its first failure: a pack's verdict on bytes it couldn't read isn't one.
struct Noted<'a> {
    src: &'a mut dyn Read,
    failed: Option<String>,
}

impl Read for Noted<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let r = self.src.read(buf);
        if let Err(e) = &r {
            if e.kind() != io::ErrorKind::Interrupted && self.failed.is_none() {
                self.failed = Some(e.to_string());
            }
        }
        r
    }
}

impl BlobSession {
    /// Whether the file type checks every new version ([`BlobPack::checks_changes`]): nothing
    /// is read, spooled or asked for one that doesn't.
    pub(super) fn asks_change(&self) -> bool {
        self.pack.checks_changes() && !planted!(ChangeCheckDropped)
    }

    /// The file type's verdict on `after` (`size_after` bytes) as the version after `t`: a
    /// refusal is [`SessionError::PackRefused`] (`MPC-E823`). Nothing is asked of a file type
    /// that doesn't opt in.
    pub(super) fn check_change(
        &self,
        t: &Target,
        how: BlobChangeHow<'_>,
        participant: Option<&Participant>,
        after: &mut dyn Read,
        size_after: u64,
    ) -> Result<()> {
        if !self.asks_change() {
            return Ok(());
        }
        let change = BlobChange::new(t.version, t.ver.size, size_after, how, participant);
        let src = self.blobs.reader_of(&t.space, self.doc_id, &t.ver.blob)?;
        let mut before = Applied::new(src, Vec::new(), false);
        let mut after = Noted {
            src: after,
            failed: None,
        };
        let verdict = self.pack.check_change(&change, &mut before, &mut after);
        // only a clean end proves the bytes the verdict was made on
        before.settle()?;
        if let Some(e) = after.failed {
            return Err(BlobError::Io(format!("reading the new version: {e}")).into());
        }
        verdict.map_err(SessionError::PackRefused)
    }

    /// [`BlobSession::check_change`] of the stored version `blob` (`size` bytes) with the ranges
    /// `spans` applied: a verb's or a batch's output on its head, a restored version (no ranges).
    pub(super) fn check_stored_change(
        &self,
        t: &Target,
        how: BlobChangeHow<'_>,
        participant: &Participant,
        blob: &BlobId,
        spans: &[Span],
        size_after: u64,
    ) -> Result<()> {
        if !self.asks_change() {
            return Ok(());
        }
        let src = self.blobs.reader_of(&t.space, self.doc_id, blob)?;
        let mut after = Applied::new(src, spans.to_vec(), false);
        let checked = self.check_change(t, how, Some(participant), &mut after, size_after);
        after.settle()?;
        checked
    }
}

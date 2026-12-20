//! The windows of the undo steps an undo or a redo made (`docs/SESSIONS.md`, "Undo steps held
//! by their change"; undo spec U6, U17).
//!
//! A step an undo or a redo puts on a person's opposite stack is rebuilt when it is used: its
//! window's text and roots at the change that made it, read back from the live text through
//! the revert records of the changes since, then carried through those changes' shapes. What
//! the store can't give back is where each window was, so this table keeps it, per step:
//!
//! - `undo_step_windows`: `(doc, change, step)` → per region, its root and its window's bounds
//!   in the text before the change and after it (record version 1). Positions and root names
//!   only: no content.
//!
//! **Only with the history details on** ([`super::StoreSettings::with_history_details`], off by
//! default; or in a store that already has their bit, [`DocStore::keeps_history_details`]). Off,
//! a step an undo or a redo made keeps its regions in memory for good (`Status::undo_held_bytes`)
//! and no row is written. On, the table is created lazily by its first row, in the transaction of
//! the change that made the step, so a row never disagrees with its change; that transaction
//! stamps the required feature [`super::FEATURE_HISTORY_DETAILS`] (never cleared). Its rows leave
//! with their change's revert record (the window's cleanup, a doc delete); a rewrite copies them;
//! every open removes the rows of docs an older kit deleted (`sweep_orphans`). A purge leaves them:
//! a purge clears every undo stack, and the rows hold no text.
//!
//! **An older kit** (v0.28.3 and before) doesn't know the bit and refuses the store at open
//! (`StoreError::UnknownFeatures`, `MPC-E502`, "bit 4"), its bytes unchanged.

use redb::{TableDefinition, WriteTransaction};

use super::enc::{R, W};
use super::{DocId, DocStore, Seq, StoreError};

/// `(doc, change, step)` → the windows of step `step` of change `change` (record version 1).
pub(super) const STEP_WINDOWS: TableDefinition<(u64, u64, u64), &[u8]> =
    TableDefinition::new("undo_step_windows");

/// The rows' layout version.
const RECORD_VERSION: u8 = 1;

/// One region's window: its root, and its bounds (bytes) in the root's text before the change
/// that made the step and after it. The root is shared: the windows of one root (a step of
/// 400,000 places has as many) hold one name, not a copy each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StepWindow {
    pub root: std::sync::Arc<str>,
    pub before: (u64, u64),
    pub after: (u64, u64),
}

/// A zigzag LEB128 number: the rows hold many small differences.
fn put_var(w: &mut W, v: i64) {
    let mut z = ((v << 1) ^ (v >> 63)) as u64;
    loop {
        let b = (z & 0x7f) as u8;
        z >>= 7;
        if z == 0 {
            w.u8(b);
            return;
        }
        w.u8(b | 0x80);
    }
}

fn get_var(r: &mut R<'_>) -> Result<i64, StoreError> {
    let (mut z, mut shift) = (0u64, 0u32);
    loop {
        let b = r.u8()?;
        if shift > 63 {
            return Err(StoreError::Corrupt("undo step windows"));
        }
        z |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Ok(((z >> 1) as i64) ^ -((z & 1) as i64));
        }
        shift += 7;
    }
}

/// A step's windows as stored: the version, the number of runs of one root, and per run its
/// root and its windows, each as differences from the one before (its start from the last
/// end, its end from its start), before then after.
pub(super) fn enc_windows(ws: &[StepWindow]) -> Vec<u8> {
    let mut w = W::default();
    let mut runs: Vec<(&str, &[StepWindow])> = Vec::new();
    let mut from = 0;
    for k in 1..=ws.len() {
        if k == ws.len() || ws[k].root != ws[from].root {
            runs.push((&*ws[from].root, &ws[from..k]));
            from = k;
        }
    }
    w.u8(RECORD_VERSION).u32(runs.len() as u32);
    for (root, run) in runs {
        w.str(root).u32(run.len() as u32);
        let (mut b, mut a) = (0i64, 0i64);
        for x in run {
            let d = |v: u64, from: i64| (v as i64).wrapping_sub(from);
            put_var(&mut w, d(x.before.0, b));
            put_var(&mut w, d(x.before.1, x.before.0 as i64));
            put_var(&mut w, d(x.after.0, a));
            put_var(&mut w, d(x.after.1, x.after.0 as i64));
            (b, a) = (x.before.1 as i64, x.after.1 as i64);
        }
    }
    w.0
}

pub(super) fn dec_windows(b: &[u8]) -> Result<Vec<StepWindow>, StoreError> {
    let mut r = R::new(b, "undo step windows");
    if r.u8()? != RECORD_VERSION {
        return Err(StoreError::Corrupt("undo step windows version"));
    }
    let n = r.u32()? as usize;
    if n > b.len() {
        return Err(StoreError::Corrupt("undo step windows"));
    }
    let mut out = Vec::new();
    for _ in 0..n {
        let root: std::sync::Arc<str> = r.str()?.into();
        let k = r.u32()? as usize;
        if k > b.len() {
            return Err(StoreError::Corrupt("undo step windows"));
        }
        let (mut bp, mut ap) = (0i64, 0i64);
        let pos = |v: i64| u64::try_from(v).map_err(|_| StoreError::Corrupt("undo step windows"));
        for _ in 0..k {
            let bs = bp.wrapping_add(get_var(&mut r)?);
            let be = bs.wrapping_add(get_var(&mut r)?);
            let as_ = ap.wrapping_add(get_var(&mut r)?);
            let ae = as_.wrapping_add(get_var(&mut r)?);
            if be < bs || ae < as_ {
                return Err(StoreError::Corrupt("undo step windows"));
            }
            out.push(StepWindow {
                root: root.clone(),
                before: (pos(bs)?, pos(be)?),
                after: (pos(as_)?, pos(ae)?),
            });
            (bp, ap) = (be, ae);
        }
    }
    r.end()?;
    Ok(out)
}

/// Write change `seq`'s steps' windows (`(step, windows)`), creating the table with its first
/// row, when the store keeps the history details (`keep`: [`DocStore::keeps_history_details`]; the
/// first row stamps [`super::FEATURE_HISTORY_DETAILS`]). Nothing to write leaves a missing table
/// missing.
pub(super) fn put_in(
    w: &WriteTransaction,
    id: DocId,
    seq: Seq,
    steps: &[(u32, Vec<StepWindow>)],
    keep: bool,
) -> Result<(), StoreError> {
    if steps.is_empty() || !keep {
        return Ok(());
    }
    super::version_authors::stamp(w)?;
    let mut t = w.open_table(STEP_WINDOWS)?;
    for (step, ws) in steps {
        t.insert((id, seq, u64::from(*step)), enc_windows(ws).as_slice())?;
    }
    Ok(())
}

/// Remove the rows of each of `seqs` (their records left the window). A missing table stays
/// missing.
pub(super) fn remove_in(w: &WriteTransaction, id: DocId, seqs: &[Seq]) -> Result<(), StoreError> {
    use redb::TableHandle;
    if seqs.is_empty() || !super::history::has_table(w, STEP_WINDOWS.name())? {
        return Ok(());
    }
    let mut t = w.open_table(STEP_WINDOWS)?;
    for &seq in seqs {
        t.retain_in((id, seq, 0)..=(id, seq, u64::MAX), |_, _| false)?;
    }
    Ok(())
}

impl DocStore {
    /// The windows of step `step` of change `seq`, when the store holds them.
    pub(crate) fn step_windows(
        &self,
        id: DocId,
        seq: Seq,
        step: u32,
    ) -> Result<Option<Vec<StepWindow>>, StoreError> {
        let r = self.begin_read()?;
        let t = match r.open_table(STEP_WINDOWS) {
            Ok(t) => t,
            Err(redb::TableError::TableDoesNotExist(_)) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let v = t.get((id, seq, u64::from(step)))?;
        v.map(|v| dec_windows(v.value())).transpose()
    }

    /// How many rows of doc `id` the table holds (tests: a delete leaves none).
    #[cfg(any(test, feature = "differential"))]
    #[doc(hidden)]
    pub fn step_window_rows_for_tests(&self, id: DocId) -> Result<usize, StoreError> {
        let r = self.begin_read()?;
        let t = match r.open_table(STEP_WINDOWS) {
            Ok(t) => t,
            Err(redb::TableError::TableDoesNotExist(_)) => return Ok(0),
            Err(e) => return Err(e.into()),
        };
        let mut n = 0;
        for kv in t.range((id, 0, 0)..=(id, u64::MAX, u64::MAX))? {
            kv?;
            n += 1;
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(root: &str, b: (u64, u64), a: (u64, u64)) -> StepWindow {
        StepWindow {
            root: root.into(),
            before: b,
            after: a,
        }
    }

    #[test]
    fn windows_round_trip() {
        let ws = vec![
            w("body", (3, 7), (3, 3)),
            w("body", (7, 7), (3, 9)),
            w("body", (1 << 40, (1 << 40) + 2), (5, 6)),
            w("title", (0, 0), (0, 1)),
        ];
        assert_eq!(dec_windows(&enc_windows(&ws)).unwrap(), ws);
        assert_eq!(dec_windows(&enc_windows(&[])).unwrap(), Vec::new());
    }

    /// The layout of version 1, byte for byte: a later kit reads these rows.
    #[test]
    fn step_windows_v1_layout_is_frozen() {
        let b = enc_windows(&[w("t", (2, 5), (2, 3)), w("t", (5, 6), (3, 4))]);
        let want: Vec<u8> = vec![
            1, 1, 0, 0, 0, // version, one run
            1, 0, 0, 0, b't', // its root
            2, 0, 0, 0, // two windows
            4, 6, 4, 2, // 2, 5 / 2, 3
            0, 2, 0, 2, // 5, 6 / 3, 4
        ];
        // `W::str` writes a u32 length then the bytes; numbers are little endian
        assert_eq!(b, want, "{b:?}");
        assert!(dec_windows(&[2, 0, 0, 0, 0]).is_err(), "another version");
        assert!(dec_windows(&b[..b.len() - 1]).is_err(), "cut short");
    }
}

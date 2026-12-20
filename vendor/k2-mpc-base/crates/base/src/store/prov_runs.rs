//! A large change's restored runs, packed (`docs/SESSIONS.md`, "Provenance").
//!
//! A change that puts text back (an undo, a redo, a revert, a restore) has a provenance row per
//! run of elements it put back (`provenance`: the run's client and clocks and the root it
//! restores, undo spec U23). An undo of 400,000 places puts back 400,000 runs, and a row each
//! is 400,000 inserts in the change's own transaction, under the session's lock. So a change
//! that puts back more than [`PACK_RUNS_OVER`] runs of one client writes that client's runs
//! here instead, [`PACK_ROW_RUNS`] to a row:
//!
//! - `provenance_runs`: `(doc, client, first clock)` → the runs, in clock order (record version
//!   1: the client and first clock again, then per run its start, its length and its root, each
//!   as a difference from the run before).
//!   Element IDs only: no content.
//!
//! Every read reads both tables, and a run is in one of them: the runs of one client in one
//! change never meet another change's, so the rows of either table never overlap. Smaller
//! changes keep writing `provenance` as before.
//!
//! **A required feature**, [`super::FEATURE_PACKED_PROVENANCE`]: an older kit reads only
//! `provenance`, so it would take every packed run for its own root, and undo, revert and blame
//! would read other roots with no error. The transaction that writes the first packed row stamps
//! the bit (never lowered), and an older kit refuses the store at open, naming the bit
//! (`MPC-E502`). A store that never sees a change that large has no bit and no table.
//!
//! Written in the change's own transaction (created by its first row), erased with the doc,
//! copied by a rewrite, swept by every open for the docs an older kit deleted (none can: it
//! refuses the store), parked and rebuilt by an engine switch, erased by a demotion, and left
//! as they are by a purge, as `provenance` is (element IDs only).

use redb::{ReadableTable, TableDefinition, WriteTransaction};

use super::enc::{R, W};
use super::{DocId, ProvRow, StoreError};

/// `(doc, client, first clock)` → runs of one change's restored elements of `client`
/// ([`enc_runs`]).
pub(super) const PROVENANCE_RUNS: TableDefinition<(u64, u64, u64), &[u8]> =
    TableDefinition::new("provenance_runs");

/// A change packs a client's restored runs when it has more than this many (the default of
/// `Config::undo_plan_locked_max`: a request that large is planned off the lock, and its write
/// is the next cost there).
pub(crate) const PACK_RUNS_OVER: usize = 512;

/// The most runs a packed row holds: a lookup decodes the rows it meets, so a row stays small.
pub(crate) const PACK_ROW_RUNS: usize = 256;

/// The rows' layout version.
const RECORD_VERSION: u8 = 1;

/// A zigzag LEB128 number: the runs are many small differences.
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
            return Err(StoreError::Corrupt("packed provenance"));
        }
        z |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Ok(((z >> 1) as i64) ^ -((z & 1) as i64));
        }
        shift += 7;
    }
}

/// The difference `a - b` of two u64s, exact through the round trip ([`add`]).
fn diff(a: u64, b: u64) -> i64 {
    (a as i64).wrapping_sub(b as i64)
}

fn add(b: u64, d: i64) -> u64 {
    (b as i64).wrapping_add(d) as u64
}

/// One row's runs (one client's, in clock order, the first starting at the row's key) as stored:
/// the version, the client and the first run's start (the row's key again, so a damaged key is
/// refused, never read as other clocks), the count, and per run its start (from the last run's
/// end), its length, and its root's client and first clock (from the last run's).
pub(super) fn enc_runs(runs: &[ProvRow]) -> Vec<u8> {
    let mut w = W::default();
    let (client, first) = runs.first().map_or((0, 0), |r| (r.client, r.start));
    debug_assert!(runs.iter().all(|r| r.client == client), "one client's runs");
    w.u8(RECORD_VERSION)
        .u64(client)
        .u64(first)
        .u32(runs.len() as u32);
    let (mut end, mut root) = (first, (0u64, 0u64));
    for r in runs {
        put_var(&mut w, diff(r.start, end));
        put_var(&mut w, diff(r.end, r.start));
        put_var(&mut w, diff(r.root.0, root.0));
        put_var(&mut w, diff(r.root.1, root.1));
        (end, root) = (r.end, r.root);
    }
    w.0
}

/// A row's runs back, for `client` from the row's key `first`. Refused as damage: a value whose
/// client or first clock isn't its key's, a run that is empty or starts before the one before it
/// ends, or clocks past `max_clock` (the doc's engine's, as `provenance`'s reads refuse a row).
pub(super) fn dec_runs(
    client: u64,
    first: u64,
    b: &[u8],
    max_clock: u64,
) -> Result<Vec<ProvRow>, StoreError> {
    let bad = || StoreError::Corrupt("packed provenance");
    let mut r = R::new(b, "packed provenance");
    if r.u8()? != RECORD_VERSION {
        return Err(StoreError::Corrupt("packed provenance version"));
    }
    // the key again: a row read under another key is damage, never runs at other clocks
    // (the plant `packed-row-key-unchecked`: a row read whatever key it is under)
    let key = (r.u64()?, r.u64()?);
    if key != (client, first) && !crate::beta_plant::planted("packed-row-key-unchecked") {
        return Err(StoreError::Corrupt("packed provenance key"));
    }
    let n = r.u32()? as usize;
    // each run is at least four bytes
    if n == 0 || n > r.left() / 4 {
        return Err(bad());
    }
    let mut out = Vec::with_capacity(n);
    let (mut end, mut root) = (first, (0u64, 0u64));
    for k in 0..n {
        let d = get_var(&mut r)?;
        let len = get_var(&mut r)?;
        if d < 0 || len <= 0 || (k == 0 && d != 0) {
            return Err(bad());
        }
        let start = end.checked_add(d as u64).ok_or_else(bad)?;
        let stop = start.checked_add(len as u64).ok_or_else(bad)?;
        root = (add(root.0, get_var(&mut r)?), add(root.1, get_var(&mut r)?));
        if stop > max_clock || root.1 > max_clock {
            return Err(StoreError::Corrupt("provenance row"));
        }
        out.push(ProvRow {
            client,
            start,
            end: stop,
            root,
        });
        end = stop;
    }
    r.end()?;
    Ok(out)
}

#[cfg(any(test, feature = "differential"))]
thread_local! {
    /// Test builds (and the `differential` feature): while on, every change on this thread
    /// writes `provenance` rows, never packed ones (the packed table's oracle writes a twin store
    /// this way; the perf harness reads before packing).
    pub(crate) static NEVER_PACK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Write a change's restored runs: each client's, when it has more than [`PACK_RUNS_OVER`],
/// packed (stamping [`super::FEATURE_PACKED_PROVENANCE`] with the first); returns the runs left
/// for `provenance`, in their order.
pub(super) fn put_in(
    w: &WriteTransaction,
    id: DocId,
    runs: &[ProvRow],
) -> Result<Vec<ProvRow>, StoreError> {
    let runs = runs.iter().filter(|p| p.end > p.start);
    let mut by: std::collections::BTreeMap<u64, Vec<ProvRow>> = Default::default();
    for p in runs.clone() {
        by.entry(p.client).or_default().push(*p);
    }
    #[cfg(any(test, feature = "differential"))]
    if NEVER_PACK.with(std::cell::Cell::get) {
        by.clear();
    }
    by.retain(|_, v| v.len() > PACK_RUNS_OVER);
    if by.is_empty() {
        return Ok(runs.copied().collect());
    }
    super::features::stamp_feature(w, super::FEATURE_PACKED_PROVENANCE)?;
    let mut t = w.open_table(PROVENANCE_RUNS)?;
    for (&client, v) in by.iter_mut() {
        v.sort_by_key(|p| p.start);
        for row in v.chunks(PACK_ROW_RUNS) {
            t.insert((id, client, row[0].start), enc_runs(row).as_slice())?;
        }
    }
    Ok(runs
        .filter(|p| !by.contains_key(&p.client))
        .copied()
        .collect())
}

/// Every packed run of `id`'s `client`, in clock order: one range read, each row decoded once.
/// A read of many ranges ([`DocStore::provenance_rows`](super::DocStore::provenance_rows), a
/// session's provenance map built from the store) takes a client's runs once and answers each
/// range from them ([`meeting`]): a row read and decoded per range was a third more than the
/// rows a run each, on the first blame of a 400,000-place undo. With how many rows didn't decode:
/// passed over, as a `provenance` row that doesn't decode is, so their elements are their own
/// roots; a run past the engine's clocks is refused, as such a `provenance` row is.
pub(super) fn client_runs(
    t: &impl ReadableTable<(u64, u64, u64), &'static [u8]>,
    id: DocId,
    client: u64,
    max_clock: u64,
) -> Result<(Vec<ProvRow>, u64), StoreError> {
    let (mut out, mut unread) = (Vec::new(), 0);
    for kv in t.range((id, client, 0)..=(id, client, u64::MAX))? {
        let (k, v) = kv?;
        match dec_runs(client, k.value().2, v.value(), max_clock) {
            Ok(runs) => out.extend(runs),
            Err(e @ StoreError::Corrupt("provenance row")) => return Err(e),
            // the plant: the change that meets it is refused
            Err(e) if crate::beta_plant::planted("damaged-provenance-refuses") => return Err(e),
            Err(_) => unread += 1,
        }
    }
    Ok((out, unread))
}

/// Whether one of doc `id`'s packed rows doesn't decode ([`super::DocStore::provenance_lost`]).
pub(super) fn any_unread(
    t: &impl ReadableTable<(u64, u64, u64), &'static [u8]>,
    id: DocId,
) -> Result<bool, StoreError> {
    for kv in t.range((id, 0, 0)..=(id, u64::MAX, u64::MAX))? {
        let (k, v) = kv?;
        let (_, client, first) = k.value();
        if dec_runs(client, first, v.value(), u64::MAX).is_err() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The runs of `runs` (one client's, in clock order, none overlapping) meeting clocks
/// `from..to`, onto `out`, as `provenance`'s read takes its rows (each ending past `from` and
/// starting before `to`).
pub(super) fn meeting(runs: &[ProvRow], from: u64, to: u64, out: &mut Vec<ProvRow>) {
    let first = runs.partition_point(|r| r.end <= from);
    out.extend(runs[first..].iter().take_while(|r| r.start < to).copied());
}

/// Every packed run of `id`, in key order.
pub(super) fn all_of(
    t: &impl ReadableTable<(u64, u64, u64), &'static [u8]>,
    id: DocId,
    max_clock: u64,
) -> Result<Vec<ProvRow>, StoreError> {
    let mut out = Vec::new();
    for kv in t.range((id, 0, 0)..=(id, u64::MAX, u64::MAX))? {
        let (k, v) = kv?;
        let (_, client, first) = k.value();
        out.extend(dec_runs(client, first, v.value(), max_clock)?);
    }
    Ok(out)
}

impl super::DocStore {
    /// How many packed rows doc `id` has (tests: which changes pack, a delete leaves none).
    #[cfg(any(test, feature = "differential"))]
    #[doc(hidden)]
    pub fn packed_provenance_rows_for_tests(&self, id: DocId) -> Result<usize, StoreError> {
        let r = self.begin_read()?;
        let t = match r.open_table(PROVENANCE_RUNS) {
            Ok(t) => t,
            Err(redb::TableError::TableDoesNotExist(_)) => return Ok(0),
            Err(e) => return Err(e.into()),
        };
        let n = t.range((id, 0, 0)..=(id, u64::MAX, u64::MAX))?.count();
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(client: u64, start: u64, end: u64, root: (u64, u64)) -> ProvRow {
        ProvRow {
            client,
            start,
            end,
            root,
        }
    }

    #[test]
    fn runs_round_trip() {
        let runs = vec![
            run(7, 10, 13, (5, 0)),
            run(7, 13, 14, (u64::MAX >> 11, 900)),
            run(7, 20, 400, (5, 3)),
        ];
        let b = enc_runs(&runs);
        assert_eq!(dec_runs(7, 10, &b, u64::MAX).unwrap(), runs);
    }

    /// Damage is refused: an empty run, one before the last one's end, a clock past the
    /// engine's, a cut row, and a row under another key than its own (another first clock, another
    /// client): read from that key, its runs would be at other clocks.
    #[test]
    fn damaged_runs_are_refused() {
        let ok = vec![run(1, 4, 6, (2, 0)), run(1, 6, 9, (2, 2))];
        let b = enc_runs(&ok);
        assert!(dec_runs(1, 4, &b, 8).is_err(), "a clock past the engine's");
        for (client, first) in [(1, 3), (1, 5), (2, 4)] {
            assert!(
                matches!(
                    dec_runs(client, first, &b, u64::MAX),
                    Err(StoreError::Corrupt("packed provenance key"))
                ),
                "row: under the key ({client}, {first}), refused"
            );
        }
        assert_eq!(
            dec_runs(1, 4, &b, u64::MAX).unwrap(),
            ok,
            "control: under its own key"
        );
        assert!(dec_runs(1, 4, &b[..b.len() - 1], u64::MAX).is_err(), "cut");
        for bad in [
            vec![run(1, 4, 4, (2, 0))],
            vec![run(1, 4, 6, (2, 0)), run(1, 5, 9, (2, 2))],
        ] {
            assert!(
                dec_runs(1, 4, &enc_runs(&bad), u64::MAX).is_err(),
                "{bad:?}"
            );
        }
    }
}

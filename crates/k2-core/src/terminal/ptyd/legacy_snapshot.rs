//! The 0.47.7 saved screens, read into kessel-term's (for one release).
//!
//! A 0.47.7 daemon saves a ptyd session's screen as `K2TSNAP\0` (bincode,
//! then gzip: [`super::snapshot`]). kessel-term saves `KTSNAP01` (postcard,
//! then gzip: `kessel_term::snapshot`), and refuses any other magic. So
//! that the first restart into a daemon that runs kessel-term still brings
//! the exact screen back, this reads an old file (the old format: magic,
//! version, gzip, bincode; the old cursor checks) and copies it field for
//! field into kessel-term's [`KesselSnapshot`], which then encodes as
//! `KTSNAP01`.
//!
//! **The grid is built, not taken**: the file's grid
//! is read into a plain copy of its fields ([`GridWire`]) and never becomes
//! a grid as it is. Its storage fields (the ring's start and length, the
//! visible line count, each row's occupied count) must describe the screen
//! ([`build_grid`]); the grid is then built from its lines alone, in order,
//! in a fresh ring (start 0, exactly its lines, every row the screen's width
//! and fully occupied, the scroll limit the scrollback cap, the view at the
//! bottom). A file whose storage fields say anything else reads as none.
//!
//! **Bounded**: [`decode`] hands on only a screen kessel-term's own
//! [`KesselSnapshot::is_sane`] takes (1 to [`kessel_term::MAX_COLS`] by 1
//! to [`kessel_term::MAX_ROWS`], the size the grid really has, at most
//! [`kessel_term::SCROLLBACK_CAP`] scrollback lines, every row as wide as
//! the screen, both cursors on it, a view no further back than the
//! scrollback, a palette of settable entries): the same bounds, not a
//! copy. Anything else decodes as nothing (the session
//! replays from the ring). The inflate is kessel-term's own cap
//! ([`kessel_term::snapshot::MAX_RAW`]) and the file the store's
//! ([`super::snapshot::MAX_FILE`]).
//!
//! Read-only: nothing here writes a `K2TSNAP` file. The copy is a struct
//! literal with no `..` on both sides (the old one destructured, the new
//! one built), so a field either format gains breaks the build here until
//! it is copied. The old decoder (and with it bincode) goes with the old
//! terminal path, in 0.47.9.

use std::io::Read;

use alacritty_terminal::grid::Grid;
use alacritty_terminal::term::cell::Cell;
use kessel_term::snapshot::{SnapCursor as KesselCursor, Snapshot as KesselSnapshot};
use kessel_term::SCROLLBACK_CAP;
use serde::{Deserialize, Serialize};

use super::snapshot::{SnapCursor, Snapshot, FORMAT};

/// A grid row's fields as the old format writes them (alacritty_terminal
/// 0.26's `Row`).
#[derive(Serialize, Deserialize)]
struct RowWire {
    inner: Vec<Cell>,
    occ: usize,
}

/// A grid's storage fields as written (`Storage`).
#[derive(Serialize, Deserialize)]
struct StorageWire {
    inner: Vec<RowWire>,
    zero: usize,
    visible_lines: usize,
    len: usize,
}

/// A grid's fields as written (`Grid`, its two cursors skipped).
#[derive(Serialize, Deserialize)]
pub(crate) struct GridWire {
    raw: StorageWire,
    columns: usize,
    lines: usize,
    display_offset: usize,
    max_scroll_limit: usize,
}

/// A 0.47.7 screen's fields as written ([`Snapshot`]'s, in order), its
/// grid a [`GridWire`].
#[derive(Deserialize)]
struct SnapshotWire {
    ring_offset: u64,
    cols: usize,
    rows: usize,
    grid: GridWire,
    cursor: SnapCursor,
    saved_cursor: SnapCursor,
    mode_bits: u32,
    cursor_shape: u8,
    cursor_blinking: bool,
    palette: Vec<(u16, u8, u8, u8)>,
}

/// The grid a file's [`GridWire`] describes, built from its lines; `None`
/// when its storage fields don't describe a `cols`×`rows` screen (both at
/// least 1) with at
/// most [`SCROLLBACK_CAP`] lines of scrollback and a view inside it, or a
/// line isn't `cols` wide or says more of it is occupied than it is wide.
pub(crate) fn build_grid(w: GridWire, cols: usize, rows: usize) -> Option<Grid<Cell>> {
    let raw = w.raw;
    let n = raw.inner.len();
    let fits = cols > 0
        && rows > 0
        && n > 0
        && raw.zero < n
        && raw.len <= n
        && raw.len >= rows
        && raw.len - rows <= SCROLLBACK_CAP
        && raw.visible_lines == rows
        && w.lines == rows
        && w.columns == cols
        && w.display_offset <= raw.len - rows;
    if !fits {
        return None;
    }
    // The lines in order from the ring's start, then only `len` of them.
    let mut inner = raw.inner;
    inner.rotate_left(raw.zero);
    inner.truncate(raw.len);
    for row in &mut inner {
        if row.inner.len() != cols || row.occ > cols {
            return None;
        }
        row.occ = cols;
    }
    let clean = GridWire {
        raw: StorageWire { len: inner.len(), inner, zero: 0, visible_lines: rows },
        columns: cols,
        lines: rows,
        display_offset: 0,
        max_scroll_limit: SCROLLBACK_CAP,
    };
    bincode::deserialize(&bincode::serialize(&clean).ok()?).ok()
}

/// A `K2TSNAP` file read as the old format, its grid built by
/// [`build_grid`]; `None` for another magic or version, corrupt data, more
/// than [`kessel_term::snapshot::MAX_RAW`] inflated, a grid its fields
/// don't describe, or a cursor off it.
fn decode_old(bytes: &[u8]) -> Option<Snapshot> {
    let w = read_wire(bytes)?;
    let s = Snapshot {
        grid: build_grid(w.grid, w.cols, w.rows)?,
        ring_offset: w.ring_offset,
        cols: w.cols,
        rows: w.rows,
        cursor: w.cursor,
        saved_cursor: w.saved_cursor,
        mode_bits: w.mode_bits,
        cursor_shape: w.cursor_shape,
        cursor_blinking: w.cursor_blinking,
        palette: w.palette,
    };
    let on = |c: &SnapCursor| c.column < s.cols && c.line >= 0 && (c.line as usize) < s.rows;
    (on(&s.cursor) && on(&s.saved_cursor)).then_some(s)
}

/// A `K2TSNAP` file's fields as written, nothing checked or built yet;
/// `None` for another magic or version, corrupt data, or more than
/// [`kessel_term::snapshot::MAX_RAW`] inflated.
fn read_wire(bytes: &[u8]) -> Option<SnapshotWire> {
    use bincode::Options;
    let rest = bytes.strip_prefix(LEGACY_MAGIC.as_slice())?;
    let (ver, body) = rest.split_at_checked(4)?;
    if u32::from_be_bytes(ver.try_into().ok()?) != FORMAT {
        return None;
    }
    let max = kessel_term::snapshot::MAX_RAW;
    let mut raw = Vec::new();
    flate2::read::GzDecoder::new(body).take(max + 1).read_to_end(&mut raw).ok()?;
    if raw.len() as u64 > max {
        return None;
    }
    // The encoding the old encoder writes (`bincode::serialize`), with a limit.
    bincode::DefaultOptions::new().with_fixint_encoding().allow_trailing_bytes().with_limit(max).deserialize(&raw).ok()
}

/// The 0.47.7 file magic.
pub const LEGACY_MAGIC: &[u8; 8] = b"K2TSNAP\0";

/// The bytes start with the 0.47.7 magic.
pub fn is_legacy(bytes: &[u8]) -> bool {
    bytes.starts_with(LEGACY_MAGIC)
}

/// A 0.47.7 cursor as kessel-term's.
fn cursor(old: SnapCursor) -> KesselCursor {
    let SnapCursor { line, column, template, input_needs_wrap } = old;
    KesselCursor { line, column, template, input_needs_wrap }
}

/// A 0.47.7 screen as kessel-term's: every field, copied.
pub fn to_kessel(old: Snapshot) -> KesselSnapshot {
    let Snapshot { ring_offset, cols, rows, grid, cursor: c, saved_cursor, mode_bits, cursor_shape, cursor_blinking, palette } = old;
    KesselSnapshot {
        ring_offset,
        cols,
        rows,
        grid,
        cursor: cursor(c),
        saved_cursor: cursor(saved_cursor),
        mode_bits,
        cursor_shape,
        cursor_blinking,
        palette,
    }
}

/// A `K2TSNAP` file's screen as kessel-term's. `None`: not one, another
/// format version, corrupt, a grid its fields don't describe
/// ([`build_grid`]), a cursor off it, or not [`KesselSnapshot::is_sane`].
pub fn decode(bytes: &[u8]) -> Option<KesselSnapshot> {
    Some(to_kessel(decode_old(bytes)?)).filter(KesselSnapshot::is_sane)
}

/// A `K2TSNAP` file's bytes as `KTSNAP01` bytes. `Ok(None)`: not a usable
/// `K2TSNAP` file.
pub fn upgrade(bytes: &[u8]) -> std::io::Result<Option<Vec<u8>>> {
    decode(bytes).map(|s| s.encode()).transpose()
}

#[cfg(test)]
#[path = "legacy_snapshot_tests.rs"]
mod tests;

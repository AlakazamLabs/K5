//! k2-ptyd S4: full screen restore (PRD prd-k2-ptyd-v1 §7.7, P41, P42,
//! P78; S0 amendments A–C in `ptyd-s0-results.md` §5).
//!
//! When a daemon lets go of a ptyd session (a restart that keeps agents),
//! it writes the session's Term to `<K2 home>/run/term/<sid>.snap`
//! together with the stream offset of the first byte the grid has NOT
//! seen (`IoEnd::safe_offset`, exact after `stop_sync`). The IO loop also
//! checkpoints the same way every 30 s while output changed, so a crash
//! restores too. The next daemon rebuilds the Term from the snapshot and
//! replays only the ring tail after it, instead of the whole ring: the
//! full scrollback (5,000 lines) comes back even when the 4 MiB ring has
//! wrapped past it, and a TUI's screen is exact. When the ring has wrapped
//! past the saved offset too (more output than it holds came while no
//! daemon read it), the saved text and scrollback still come back
//! ([`Snapshot::past_a_gap`]) and the whole ring replays on top.
//!
//! Content: the ACTIVE grid with its scrollback (serde), both cursors with
//! their pen and `input_needs_wrap` (the grid serializes without them),
//! the private-mode bits (with the kitty keyboard flags), the cursor
//! style, the palette, the size and the offset. Restore order (amendment
//! A): `Term::new(snapshot size)` → prelude (DECSET 1049 first, origin
//! before cursors, then the other modes, kitty flags, DECSCUSR, palette)
//! → `*grid_mut() = grid` → both cursors → resize to the live size → tail.
//! Not restored (N5): the inactive screen, DECSTBM, tab stops, the title
//! stack, the charsets, the parser's mid-sequence state.
//!
//! Codec (amendment C): bincode, then gzip. File: 0600 in a 0700 dir,
//! temp + fsync + rename, a magic + version header. Screen contents only:
//! never env values, tokens or keys (P72).

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::{Dimensions, Grid};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Cell;
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{CursorShape, Processor};
use serde::{Deserialize, Serialize};
use crate::product_name;

/// F7: a saved-screen file larger than this is refused (and removed). A
/// full 5,000-line scrollback is well under 8 MiB.
pub const MAX_FILE: u64 = 64 << 20;
/// F7: the most a saved screen may inflate to.
pub const MAX_RAW: u64 = 256 << 20;

/// File magic + format version (a change in layout bumps the version; an
/// unknown version is ignored and the session replays from the ring).
const MAGIC: &[u8; 8] = b"K2TSNAP\0";
pub const FORMAT: u32 = 1;

/// Palette entries a terminal program can set with OSC 4/10/11/12: the 256
/// indexed colours plus foreground (256), background (257), cursor (258).
const PALETTE_SETTABLE: usize = 259;

/// The widest saved screen read ([`Snapshot::within_bounds`]).
pub const MAX_COLS: usize = 4096;
/// The tallest saved screen read.
pub const MAX_ROWS: usize = 2048;
/// The most visible cells a saved screen may have (columns × rows).
pub const MAX_SCREEN_CELLS: usize = 1 << 21;
/// The most cells a saved screen may have with its scrollback.
pub const MAX_TOTAL_CELLS: usize = 1 << 23;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapCursor {
    pub line: i32,
    pub column: usize,
    pub template: Cell,
    pub input_needs_wrap: bool,
}

/// One session's Term at a known stream offset.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    /// The first stream byte NOT on this grid: replay starts here.
    pub ring_offset: u64,
    pub cols: usize,
    pub rows: usize,
    pub grid: Grid<Cell>,
    pub cursor: SnapCursor,
    pub saved_cursor: SnapCursor,
    pub mode_bits: u32,
    /// DECSCUSR shape (0 block, 1 underline, 2 beam, 3 hollow, 4 hidden) and blink.
    pub cursor_shape: u8,
    pub cursor_blinking: bool,
    /// Palette entries that differ from unset: (index, r, g, b).
    pub palette: Vec<(u16, u8, u8, u8)>,
}

fn snap_cursor(c: &alacritty_terminal::grid::Cursor<Cell>) -> SnapCursor {
    SnapCursor { line: c.point.line.0, column: c.point.column.0, template: c.template.clone(), input_needs_wrap: c.input_needs_wrap }
}

fn shape_code(s: CursorShape) -> u8 {
    match s {
        CursorShape::Block => 0,
        CursorShape::Underline => 1,
        CursorShape::Beam => 2,
        CursorShape::HollowBlock => 3,
        CursorShape::Hidden => 4,
    }
}

impl Snapshot {
    /// Capture `term` with `ring_offset` = the first byte it has not seen.
    /// The caller holds the Term lock (or owns the Term) and has already
    /// flushed any synchronized update (`stop_sync`).
    pub fn capture<L: EventListener>(term: &Term<L>, ring_offset: u64) -> Snapshot {
        let grid = term.grid();
        let style = term.cursor_style();
        let colors = term.colors();
        let palette = (0..PALETTE_SETTABLE)
            .filter_map(|i| colors[i].map(|c| (i as u16, c.r, c.g, c.b)))
            .collect();
        Snapshot {
            ring_offset,
            cols: grid.columns(),
            rows: grid.screen_lines(),
            grid: grid.clone(),
            cursor: snap_cursor(&grid.cursor),
            saved_cursor: snap_cursor(&grid.saved_cursor),
            mode_bits: term.mode().bits(),
            cursor_shape: shape_code(style.shape),
            cursor_blinking: style.blinking,
            palette,
        }
    }

    /// The escape sequences that put a fresh Term (same config) into this
    /// snapshot's modes, cursor style and palette (amendment A order:
    /// alt screen first, origin mode before the cursors are set).
    pub fn prelude(&self, defaults: TermMode) -> Vec<u8> {
        let mode = TermMode::from_bits_truncate(self.mode_bits);
        let mut out = Vec::new();
        if mode.contains(TermMode::ALT_SCREEN) {
            out.extend_from_slice(b"\x1b[?1049h");
        }
        // (mode, DEC private number) — private modes K2 can set by DECSET.
        const PRIVATE: &[(TermMode, u16)] = &[
            (TermMode::ORIGIN, 6),
            (TermMode::APP_CURSOR, 1),
            (TermMode::SHOW_CURSOR, 25),
            (TermMode::LINE_WRAP, 7),
            (TermMode::MOUSE_REPORT_CLICK, 1000),
            (TermMode::MOUSE_DRAG, 1002),
            (TermMode::MOUSE_MOTION, 1003),
            (TermMode::FOCUS_IN_OUT, 1004),
            (TermMode::UTF8_MOUSE, 1005),
            (TermMode::SGR_MOUSE, 1006),
            (TermMode::ALTERNATE_SCROLL, 1007),
            (TermMode::URGENCY_HINTS, 1042),
            (TermMode::BRACKETED_PASTE, 2004),
        ];
        for &(m, n) in PRIVATE {
            if mode.contains(m) != defaults.contains(m) {
                let c = if mode.contains(m) { 'h' } else { 'l' };
                out.extend_from_slice(format!("\x1b[?{n}{c}").as_bytes());
            }
        }
        // ANSI (non-private) modes: IRM (4), LNM (20).
        for (m, n) in [(TermMode::INSERT, 4u16), (TermMode::LINE_FEED_NEW_LINE, 20)] {
            if mode.contains(m) != defaults.contains(m) {
                let c = if mode.contains(m) { 'h' } else { 'l' };
                out.extend_from_slice(format!("\x1b[{n}{c}").as_bytes());
            }
        }
        if mode.contains(TermMode::APP_KEYPAD) != defaults.contains(TermMode::APP_KEYPAD) {
            out.extend_from_slice(if mode.contains(TermMode::APP_KEYPAD) { b"\x1b=" } else { b"\x1b>" });
        }
        // Kitty keyboard flags (TermMode bits 18..=22, in protocol order):
        // push them as the current set.
        let kitty = (self.mode_bits >> 18) & 0x1f;
        if kitty != 0 {
            out.extend_from_slice(format!("\x1b[>{kitty}u").as_bytes());
        }
        // DECSCUSR: 1/2 block, 3/4 underline, 5/6 beam (odd = blinking).
        let base = match self.cursor_shape {
            0 => Some(1),
            1 => Some(3),
            2 => Some(5),
            _ => None, // hollow/hidden are not settable by DECSCUSR
        };
        if let Some(b) = base {
            let n = if self.cursor_blinking { b } else { b + 1 };
            out.extend_from_slice(format!("\x1b[{n} q").as_bytes());
        }
        for &(i, r, g, b) in &self.palette {
            let rgb = format!("rgb:{r:02x}/{g:02x}/{b:02x}");
            let osc = match i {
                0..=255 => format!("\x1b]4;{i};{rgb}\x07"),
                256 => format!("\x1b]10;{rgb}\x07"),
                257 => format!("\x1b]11;{rgb}\x07"),
                258 => format!("\x1b]12;{rgb}\x07"),
                _ => continue,
            };
            out.extend_from_slice(osc.as_bytes());
        }
        out
    }

    /// Apply this snapshot to a FRESH Term built at the snapshot's size
    /// (amendment A order), then resize it to `cols`×`rows`. The caller
    /// has muted the listener's query replies (P75): the prelude must not
    /// answer anything into the agent.
    pub fn restore_into<L: EventListener>(&self, term: &mut Term<L>, cols: usize, rows: usize) {
        let defaults = *term.mode();
        let mut parser: Processor = Processor::new();
        parser.advance(term, &self.prelude(defaults));
        *term.grid_mut() = self.grid.clone();
        let g = term.grid_mut();
        for (dst, src) in [(&mut g.cursor, &self.cursor), (&mut g.saved_cursor, &self.saved_cursor)] {
            dst.point = Point::new(Line(src.line), Column(src.column));
            dst.template = src.template.clone();
            dst.input_needs_wrap = src.input_needs_wrap;
            // Not saved (N5): a fresh Term's, whether this snapshot came
            // from a file or straight from a capture.
            dst.charsets = Default::default();
        }
        if cols != self.cols || rows != self.rows {
            term.resize(crate::terminal::daemon_pty::TermSize { cols: cols.max(1), rows: rows.max(1) });
        }
    }

    /// For a ring that has moved past this snapshot's offset: the output
    /// between the two is gone, so the snapshot can't be continued
    /// exactly. Keep what the screen showed, its text and scrollback (and
    /// the cursor style and palette), and reset what the lost output may
    /// have changed: every mode (mouse and keyboard reporting, bracketed
    /// paste, origin, insert, …), the pen, the charsets and the saved
    /// cursor. `None` on the alternate screen: its grid has no scrollback to
    /// keep, and putting it back could leave the Term on a screen the
    /// program has since left.
    ///
    /// The seam: the ring starts at an arbitrary byte and is fed exactly as
    /// it is, so nothing it writes may land on the saved text. The visible
    /// rows go up into the scrollback (as a clear screen would push them)
    /// and the ring starts on a blank screen at its top-left corner, so
    /// every pre-gap line stays whole above the replay, wherever the cursor
    /// stood (mid-screen, mid-line, at the right margin). The ring's first,
    /// partial line is alone on its row; a UTF-8 character cut at the ring's
    /// start shows as one U+FFFD, and the tail of a cut escape sequence (its
    /// ESC lost) prints as plain text and never applies. Every later line is
    /// whole. Nothing else is inserted (no marker). Pinned by
    /// `past_a_gap_seam_*` below.
    pub fn past_a_gap(&self) -> Option<Snapshot> {
        if TermMode::from_bits_truncate(self.mode_bits).contains(TermMode::ALT_SCREEN) {
            return None;
        }
        let plain = || SnapCursor { line: 0, column: 0, template: Cell::default(), input_needs_wrap: false };
        let mut grid = self.grid.clone();
        // Rows cleared by the push take the plain pen, not a stale colour.
        grid.cursor.template = Cell::default();
        grid.clear_viewport();
        Some(Snapshot {
            mode_bits: TermMode::default().bits(),
            grid,
            cursor: plain(),
            saved_cursor: plain(),
            ..self.clone()
        })
    }

    pub fn encode(&self) -> io::Result<Vec<u8>> {
        let raw = bincode::serialize(self).map_err(io::Error::other)?;
        let mut out = Vec::with_capacity(raw.len() / 8 + 16);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&FORMAT.to_be_bytes());
        let mut gz = flate2::write::GzEncoder::new(out, flate2::Compression::fast());
        gz.write_all(&raw)?;
        gz.finish()
    }

    /// `None` for a foreign file, another format version, or corrupt data.
    /// Bounded (security review F7): the gzip stream inflates to at most
    /// [`MAX_RAW`] bytes and bincode reads within that limit, so a hostile
    /// file can't exhaust memory.
    pub fn decode(bytes: &[u8]) -> Option<Snapshot> {
        use bincode::Options;
        let rest = bytes.strip_prefix(MAGIC.as_slice())?;
        let (ver, body) = rest.split_at_checked(4)?;
        if u32::from_be_bytes(ver.try_into().ok()?) != FORMAT {
            return None;
        }
        let mut raw = Vec::new();
        flate2::read::GzDecoder::new(body).take(MAX_RAW + 1).read_to_end(&mut raw).ok()?;
        if raw.len() as u64 > MAX_RAW {
            return None;
        }
        // The same encoding `bincode::serialize` writes, with a limit.
        // Into a plain copy first: the file's grid storage never becomes a
        // grid until it is checked and rebuilt ([`rebuild_grid`]).
        let w: SnapshotWire = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .allow_trailing_bytes()
            .with_limit(MAX_RAW)
            .deserialize(&raw)
            .ok()?;
        let s = Snapshot {
            grid: rebuild_grid(w.grid, w.cols, w.rows)?,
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
        // Sanity: the cursors must sit on the grid it carries.
        let ok = |c: &SnapCursor| c.column < s.cols.max(1) && c.line >= 0 && (c.line as usize) < s.rows.max(1);
        (s.cols == s.grid.columns() && s.rows == s.grid.screen_lines() && ok(&s.cursor) && ok(&s.saved_cursor)).then_some(s)
    }
}

/// A grid's storage as serde writes it (alacritty_terminal 0.26: `Grid`'s
/// fields in order, its cursors skipped; `Storage`'s; `Row`'s). Private
/// to this file: only [`rebuild_grid`] reads and writes it.
#[derive(Serialize, Deserialize)]
struct RowWire {
    inner: Vec<Cell>,
    occ: usize,
}

#[derive(Serialize, Deserialize)]
struct StorageWire {
    inner: Vec<RowWire>,
    zero: usize,
    visible_lines: usize,
    len: usize,
}

#[derive(Serialize, Deserialize)]
struct GridWire {
    raw: StorageWire,
    columns: usize,
    lines: usize,
    display_offset: usize,
    max_scroll_limit: usize,
}

/// [`Snapshot`] as the file holds it, field for field, its grid a
/// [`GridWire`].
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

/// A file's grid, built so that none of its storage's own bookkeeping
/// (the ring's start and length, the visible line count, each row's
/// occupied count, the scroll limit) is taken from the file: the grid's
/// lines are read through a plain copy of its fields, checked, and put back
/// in order in a fresh ring (start 0, exactly its lines, no spare rows,
/// every row `cols` wide and fully occupied, the scroll limit the scrollback
/// cap). `None` when they don't make a grid of `cols`×`rows` (both at
/// least 1) with at most
/// [`crate::terminal::daemon_pty::SCROLLBACK_CAP`] lines of scrollback, a
/// view inside it, and every line `cols` wide.
fn rebuild_grid(w: GridWire, cols: usize, rows: usize) -> Option<Grid<Cell>> {
    let raw = w.raw;
    let n = raw.inner.len();
    let fits = cols > 0
        && rows > 0
        && n > 0
        && raw.zero < n
        && raw.len <= n
        && raw.len >= rows
        && raw.len - rows <= crate::terminal::daemon_pty::SCROLLBACK_CAP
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
        display_offset: w.display_offset,
        max_scroll_limit: crate::terminal::daemon_pty::SCROLLBACK_CAP,
    };
    bincode::deserialize(&bincode::serialize(&clean).ok()?).ok()
}

/// `<K2 home>/run/term` (P88: from the K2 home).
pub fn dir() -> PathBuf {
    crate::paths::k2_home().join("run").join("term")
}

/// The snapshot path of `sid` (a session UUID; anything else is refused).
pub fn path_for(sid: &str) -> Option<PathBuf> {
    let ok = !sid.is_empty() && sid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    ok.then(|| dir().join(format!("{sid}.snap")))
}

/// Write atomically: 0700 dir, 0600 temp file, fsync, rename.
pub fn write(sid: &str, snap: &Snapshot) -> io::Result<()> {
    let path = path_for(sid).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a session id"))?;
    write_to(&path, snap)
}

pub fn write_to(path: &Path, snap: &Snapshot) -> io::Result<()> {
    write_private_atomic(path, &snap.encode()?)
}

/// Security review F8: make `dir` a private directory WITHOUT following a
/// planted symlink: create it 0700 if missing, then `lstat` it — it must be
/// a real directory owned by our euid — and only then tighten its mode.
pub fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    match std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let md = std::fs::symlink_metadata(dir)?;
    // SAFETY: geteuid has no preconditions.
    let me = unsafe { libc::geteuid() };
    if md.file_type().is_symlink() || !md.is_dir() || md.uid() != me {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{} is not a private directory of ours", dir.display())));
    }
    if md.mode() & 0o777 != 0o700 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Security review F8: write `bytes` to `path` atomically and privately —
/// a private parent dir ([`ensure_private_dir`]), a temp file with an
/// unpredictable name opened `create_new` + `O_NOFOLLOW` at 0600 (a
/// planted file or symlink makes it fail rather than be followed or
/// truncated), fsync, rename. The temp file is removed on any failure.
pub fn write_private_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(d) = path.parent() {
        ensure_private_dir(d)?;
    }
    let rand = k2_ptyd::auth::hex(&k2_ptyd::auth::random_bytes::<8>()?);
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{rand}.tmp"));
    let res = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// Read `sid`'s snapshot (`None` when absent or unusable). Security review
/// F7: only a regular file (not a symlink) of at most [`MAX_FILE`] bytes
/// that decodes within bounds, is inside the size limits
/// ([`Snapshot::within_bounds`], checked before any restore) AND restores cleanly at `cols`×`rows` (a
/// trial restore under `catch_unwind`: a malformed grid must never panic
/// adoption into a crash loop) is used; anything else is removed and logged.
pub fn read(sid: &str, cols: usize, rows: usize) -> Option<Snapshot> {
    read_path(&path_for(sid)?, cols, rows)
}

/// [`read`] for an explicit path.
pub fn read_path(path: &Path, cols: usize, rows: usize) -> Option<Snapshot> {
    use std::os::unix::fs::OpenOptionsExt;
    let path = path.to_path_buf();
    let bad = |why: &str| {
        crate::log_debug!("[ptyd] saved screen {} refused ({why}); removed", path.display());
        let _ = std::fs::remove_file(&path);
        None
    };
    let md = match std::fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(_) => return None, // none saved
    };
    if !md.is_file() {
        return bad("not a regular file");
    }
    if md.len() > MAX_FILE {
        return bad("too large");
    }
    let mut bytes = Vec::new();
    let opened = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&path);
    match opened.and_then(|f| f.take(MAX_FILE + 1).read_to_end(&mut bytes)) {
        Ok(_) if bytes.len() as u64 <= MAX_FILE => {}
        _ => return bad("unreadable"),
    }
    let Some(snap) = Snapshot::decode(&bytes) else { return bad("undecodable") };
    if !snap.within_bounds() {
        return bad("outside the size limits");
    }
    if !snap.restores_cleanly(cols, rows) {
        return bad("does not restore");
    }
    Some(snap)
}

impl Snapshot {
    /// The screen's sizes are inside the limits, and its grid holds what
    /// they say: 1 to [`MAX_COLS`] columns, 1 to [`MAX_ROWS`] rows, at most
    /// [`MAX_SCREEN_CELLS`] visible and [`MAX_TOTAL_CELLS`] total cells, at
    /// most [`crate::terminal::daemon_pty::SCROLLBACK_CAP`] scrollback
    /// lines, a view no further back than the scrollback, every row as wide
    /// as the screen, at most 259 palette entries in range. Read without trusting the grid's own counts: a grid whose
    /// rows can't be read panics inside, which counts as outside.
    pub fn within_bounds(&self) -> bool {
        let (cols, rows) = (self.cols, self.rows);
        let sizes = (1..=MAX_COLS).contains(&cols)
            && (1..=MAX_ROWS).contains(&rows)
            && cols * rows <= MAX_SCREEN_CELLS
            && self.grid.columns() == cols
            && self.grid.screen_lines() == rows
            && self.palette.len() <= PALETTE_SETTABLE
            && self.palette.iter().all(|&(i, ..)| usize::from(i) < PALETTE_SETTABLE);
        if !sizes {
            return false;
        }
        let grid = &self.grid;
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let history = grid.history_size();
            let total = grid.total_lines();
            history <= crate::terminal::daemon_pty::SCROLLBACK_CAP
                && total == rows + history
                && grid.display_offset() <= history
                && total.checked_mul(cols).is_some_and(|n| n <= MAX_TOTAL_CELLS)
                && (-(history as i32)..rows as i32).all(|l| grid[Line(l)].len() == cols)
        }))
        .unwrap_or(false)
    }

    /// Restore into a scratch Term and catch any panic (a grid whose
    /// internals don't hold together).
    pub fn restores_cleanly(&self, cols: usize, rows: usize) -> bool {
        use alacritty_terminal::event::VoidListener;
        use alacritty_terminal::term::Config;
        let snap = self.clone();
        std::panic::catch_unwind(move || {
            let size = crate::terminal::daemon_pty::TermSize { cols: snap.cols.max(1), rows: snap.rows.max(1) };
            let mut t = Term::new(Config::default(), &size, VoidListener);
            snap.restore_into(&mut t, cols.max(1), rows.max(1));
        })
        .is_ok()
    }
}

/// The session ended: its screen contents go (S-5), in both formats: this
/// path's `<sid>.snap` and kessel-term's `<sid>.ktsnap` beside it (a session
/// on kessel-term on the host; [`sweep`] takes both by their sid too).
pub fn remove(sid: &str) {
    if let Some(p) = path_for(sid) {
        let _ = std::fs::remove_file(p);
    }
    remove_kessel(sid);
}

/// Only kessel-term's saved screen of `sid` goes (`<sid>.ktsnap`): the
/// session is taken back on this path, which saves its own.
pub fn remove_kessel(sid: &str) {
    if let Some(p) = path_for(sid) {
        let _ = std::fs::remove_file(p.with_extension("ktsnap"));
    }
}

/// The standard cache-directory tag (bford.info/cachedir): borg, restic
/// (`--exclude-caches`), GNU tar (`--exclude-caches`) and others skip a
/// directory holding it.
pub const CACHEDIR_TAG: &str = concat!("Signature: 8a477f597d28d172789f06886806bc55\n\
# This file is a cache directory tag created by ", product_name!(), ": runtime state (saved agent\n\
# screens, sockets, keys) that must not be backed up.\n");

/// Security review F2: keep `<K2 home>/run` — saved screens, carried
/// activity rows, sockets, ptyd's key — out of backups.
/// - macOS: Time Machine's sticky exclusion (`tmutil addexclusion`, an
///   xattr on the directory; no root), set when not already excluded.
/// - Everywhere: a `CACHEDIR.TAG`, which the common Linux backup tools
///   honour (there is no OS-wide exclusion on Linux).
///
/// Best effort (logged); once per process.
pub fn keep_out_of_backups(run: &Path) {
    static DONE: std::sync::Once = std::sync::Once::new();
    DONE.call_once(|| exclude_from_backups(run));
}

/// [`keep_out_of_backups`]'s work, every time it is called: the
/// `CACHEDIR.TAG` and, on macOS, Time Machine's exclusion. Best effort
/// (logged). `term_store::TermSnapshotStore` calls it once per store.
pub fn exclude_from_backups(run: &Path) {
    if let Err(e) = std::fs::create_dir_all(run) {
        crate::log_debug!("[ptyd] backups: {}: {e}", run.display());
        return;
    }
    let tag = run.join("CACHEDIR.TAG");
    if !tag.exists() {
        if let Err(e) = std::fs::write(&tag, CACHEDIR_TAG) {
            crate::log_debug!("[ptyd] backups: CACHEDIR.TAG: {e}");
        }
    }
    #[cfg(target_os = "macos")]
    {
        let excluded = crate::bg_proc::command("/usr/bin/tmutil")
            .arg("isexcluded")
            .arg(run)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).contains("[Excluded]"))
            .unwrap_or(false);
        if !excluded {
            match crate::bg_proc::command("/usr/bin/tmutil").arg("addexclusion").arg(run).status() {
                Ok(s) if s.success() => crate::log_debug!("[ptyd] backups: Time Machine excludes {}", run.display()),
                Ok(s) => crate::log_debug!("[ptyd] backups: tmutil addexclusion {}: {s}", run.display()),
                Err(e) => crate::log_debug!("[ptyd] backups: tmutil: {e}"),
            }
        }
    }
}

/// Boot (B1): drop snapshots of sessions no longer running in ptyd.
pub fn sweep(keep: &std::collections::HashSet<String>) -> usize {
    let Ok(rd) = std::fs::read_dir(dir()) else { return 0 };
    let mut n = 0;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let sid = name.split('.').next().unwrap_or("");
        if !keep.contains(sid) && std::fs::remove_file(e.path()).is_ok() {
            n += 1;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;

    fn term(cols: usize, rows: usize) -> Term<VoidListener> {
        let size = crate::terminal::daemon_pty::TermSize { cols, rows };
        Term::new(Config { scrolling_history: 5000, ..Config::default() }, &size, VoidListener)
    }

    fn feed(t: &mut Term<VoidListener>, bytes: &[u8]) {
        let mut p: Processor = Processor::new();
        p.advance(t, bytes);
    }

    fn screen(t: &Term<VoidListener>) -> Vec<String> {
        let g = t.grid();
        let top = -(g.history_size() as i32);
        (top..g.screen_lines() as i32)
            .map(|l| (0..g.columns()).map(|c| g[Line(l)][Column(c)].c).collect::<String>().trim_end().to_string())
            .collect()
    }

    /// A rich stream: coloured scrollback, UTF-8/CJK, modes, kitty flags,
    /// DECSCUSR, palette, DECSC, a pen left on.
    fn stream() -> Vec<u8> {
        let mut s = Vec::new();
        for i in 0..300 {
            s.extend_from_slice(format!("\x1b[3{}mline {i} ünï 漢字\x1b[0m\r\n", i % 8).as_bytes());
        }
        s.extend_from_slice(b"\x1b[?2004h\x1b[?1h\x1b=\x1b[?1004h\x1b[4 q\x1b]4;1;rgb:12/34/56\x07\x1b]11;rgb:01/02/03\x07");
        s.extend_from_slice(b"\x1b[5;10H\x1b7\x1b[2;3H\x1b[1;31mpen-on");
        s
    }

    /// Snapshot at an offset, restore, feed the same tail to both: the
    /// restored Term equals the uninterrupted one (cells, history, cursor,
    /// pen, modes, cursor style, palette).
    #[test]
    fn restore_then_tail_equals_the_uninterrupted_term() {
        let all = stream();
        let tail = b"\x1b[0m and more\r\nnext \x1b8saved".to_vec();
        let mut whole = term(80, 24);
        feed(&mut whole, &all);
        feed(&mut whole, &tail);

        let mut before = term(80, 24);
        feed(&mut before, &all);
        let snap = Snapshot::capture(&before, all.len() as u64);
        let snap = Snapshot::decode(&snap.encode().expect("encode")).expect("decode");
        assert_eq!(snap.ring_offset, all.len() as u64);

        let mut restored = term(snap.cols, snap.rows);
        snap.restore_into(&mut restored, 80, 24);
        feed(&mut restored, &tail);

        assert_eq!(screen(&restored), screen(&whole), "cells and scrollback");
        assert_eq!(restored.grid().history_size(), whole.grid().history_size());
        assert_eq!(restored.grid().cursor.point, whole.grid().cursor.point, "cursor");
        assert_eq!(restored.grid().cursor.template, whole.grid().cursor.template, "pen");
        assert_eq!(restored.grid().saved_cursor.point, whole.grid().saved_cursor.point, "saved cursor");
        assert_eq!(restored.mode(), whole.mode(), "modes");
        assert_eq!(restored.cursor_style(), whole.cursor_style(), "cursor style");
        for i in 0..PALETTE_SETTABLE {
            assert_eq!(restored.colors()[i], whole.colors()[i], "palette {i}");
        }
    }

    /// Amendment A: a snapshot taken on the alt screen restores ON the alt
    /// screen (the prelude's 1049 runs before the grid is put back).
    #[test]
    fn alt_screen_snapshot_restores_on_the_alt_screen() {
        let mut t = term(40, 10);
        feed(&mut t, b"primary\r\n\x1b[?1049h\x1b[Halt-screen-ui");
        let snap = Snapshot::capture(&t, 0);
        let mut r = term(40, 10);
        snap.restore_into(&mut r, 40, 10);
        assert!(r.mode().contains(TermMode::ALT_SCREEN));
        assert_eq!(screen(&r)[r.grid().history_size()], "alt-screen-ui");
        assert_eq!(screen(&r), screen(&t));
    }

    /// `screen` without its trailing blank rows.
    fn text_rows(t: &Term<VoidListener>) -> Vec<String> {
        let mut v = screen(t);
        while v.last().is_some_and(|l| l.is_empty()) {
            v.pop();
        }
        v
    }

    /// Past a gap: every line the saved screen held (scrollback and
    /// screen, in order) comes back whole above a blank screen; the modes,
    /// pen, charsets and saved cursor are a fresh Term's; the ring's output
    /// lands below all of it. `stream()` leaves the cursor mid-screen (row
    /// 1), the case that would overwrite saved rows if replay started there.
    #[test]
    fn past_a_gap_keeps_every_line_and_replays_below_them() {
        let mut t = term(80, 24);
        feed(&mut t, &stream());
        feed(&mut t, b"\x1b(0"); // DEC line drawing on: must not carry over
        assert!(t.grid().cursor.point.line.0 < 23, "the cursor is mid-screen");
        let before = text_rows(&t);
        let snap = Snapshot::capture(&t, 100);
        let gap = snap.past_a_gap().expect("main screen keeps its scrollback");
        assert_eq!(gap.ring_offset, 100);
        let mut r = term(gap.cols, gap.rows);
        gap.restore_into(&mut r, 80, 24);
        let fresh = term(80, 24);
        assert_eq!(text_rows(&r), before, "every saved line, in order");
        assert_eq!(r.grid().history_size(), before.len(), "all of it in the scrollback");
        assert_eq!(r.grid().cursor.point, Point::new(Line(0), Column(0)), "replay starts top-left");
        assert_eq!(r.mode(), fresh.mode(), "modes are a fresh Term's (no bracketed paste, app cursor, focus…)");
        assert!(!r.mode().contains(TermMode::BRACKETED_PASTE));
        assert_eq!(r.grid().cursor.template, Cell::default(), "pen reset");
        assert_eq!(r.grid().saved_cursor.point, fresh.grid().saved_cursor.point, "saved cursor reset");
        // The ring replays on top: below every old line, none touched.
        feed(&mut r, b"qq");
        let after = text_rows(&r);
        assert_eq!(&after[..before.len()], &before[..], "no saved line was overwritten");
        assert_eq!(after[before.len()], "qq", "line drawing didn't carry over (q would be a line)");
    }

    /// Feed the ring's first bytes after a gap restore of a Term that
    /// printed `before`: the rows with text, in order.
    fn seam(before: &[u8], ring: &[u8]) -> Vec<String> {
        let mut t = term(20, 5);
        feed(&mut t, before);
        let gap = Snapshot::capture(&t, 1).past_a_gap().expect("main screen");
        let mut r = term(20, 5);
        gap.restore_into(&mut r, 20, 5);
        feed(&mut r, ring);
        text_rows(&r)
    }

    /// A partial first line with no leading line break starts its own row
    /// below the saved text; the saved line (cursor mid-line) is whole.
    #[test]
    fn past_a_gap_seam_starts_the_first_partial_line_on_its_own_row() {
        let rows = seam(b"one\r\nprompt$ ", b"tail-of-a-line\r\nnext line\r\n");
        assert_eq!(rows, vec!["one", "prompt$", "tail-of-a-line", "next line"]);
    }

    /// A cursor left at the right margin (wrap pending): the full saved
    /// line stays whole, the ring's text starts below it.
    #[test]
    fn past_a_gap_seam_keeps_a_full_width_line_whole() {
        let rows = seam(b"abcdefghijklmnopqrst", b"XY\r\n");
        assert_eq!(rows, vec!["abcdefghijklmnopqrst", "XY"]);
    }

    /// A UTF-8 character cut by the ring's start shows as U+FFFD; the tail
    /// of a cut escape sequence prints as text and never applies.
    #[test]
    fn past_a_gap_seam_shows_a_cut_utf8_char_and_escape_as_text() {
        // "\xbc" is the tail of 'ü' (C3 BC); "[1;31m" the tail of an SGR.
        let rows = seam(b"x\r\n", b"\xbcok [1;31mred\r\n");
        assert_eq!(rows, vec!["x", "\u{FFFD}ok [1;31mred"]);
    }

    /// Past a gap on the alt screen: nothing to keep (no scrollback there).
    #[test]
    fn past_a_gap_on_the_alt_screen_keeps_nothing() {
        let mut t = term(40, 10);
        feed(&mut t, b"primary\r\n\x1b[?1049h\x1b[Halt-screen-ui");
        assert!(Snapshot::capture(&t, 0).past_a_gap().is_none());
    }

    /// The snapshot size is restored first, then resized to the live size.
    #[test]
    fn restores_at_snapshot_size_then_resizes() {
        let mut t = term(100, 30);
        feed(&mut t, &stream());
        let snap = Snapshot::capture(&t, 7);
        let mut r = term(snap.cols, snap.rows);
        snap.restore_into(&mut r, 120, 40);
        assert_eq!((r.grid().columns(), r.grid().screen_lines()), (120, 40));
        let mut want = term(100, 30);
        feed(&mut want, &stream());
        want.resize(crate::terminal::daemon_pty::TermSize { cols: 120, rows: 40 });
        assert_eq!(screen(&r), screen(&want));
    }

    #[test]
    fn decode_refuses_foreign_and_other_versions() {
        let snap = Snapshot::capture(&term(10, 4), 0);
        let mut bytes = snap.encode().unwrap();
        assert!(Snapshot::decode(&bytes).is_some());
        assert!(Snapshot::decode(b"not a snapshot").is_none());
        bytes[MAGIC.len() + 3] ^= 0xff; // the version
        assert!(Snapshot::decode(&bytes).is_none());
        let mut bytes = snap.encode().unwrap();
        let n = bytes.len();
        bytes.truncate(n - 8);
        assert!(Snapshot::decode(&bytes).is_none(), "truncated gzip");
    }

    #[test]
    fn a_full_scrollback_snapshot_is_small_and_fast() {
        let mut t = term(200, 50);
        let mut s = Vec::new();
        for i in 0..6000 {
            s.extend_from_slice(format!("\x1b[3{}m{i:05} the quick brown fox jumps over the lazy dog {}\x1b[0m\r\n", i % 8, "x".repeat(i % 120)).as_bytes());
        }
        feed(&mut t, &s);
        let t0 = std::time::Instant::now();
        let bytes = Snapshot::capture(&t, 0).encode().unwrap();
        let took = t0.elapsed();
        assert!(bytes.len() < 8 << 20, "snapshot is {} bytes", bytes.len());
        // Generous (debug builds, busy CI); S0 measured ~110 ms release.
        assert!(took < std::time::Duration::from_secs(5), "capture + encode took {took:?}");
    }

    /// F7: a gzip bomb (a valid header over a stream inflating past
    /// MAX_RAW) is refused without inflating it all.
    #[test]
    fn a_gzip_bomb_is_refused() {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let zeros = vec![0u8; 1 << 20];
        for _ in 0..(MAX_RAW / (1 << 20) + 2) {
            gz.write_all(&zeros).unwrap();
        }
        let body = gz.finish().unwrap();
        let mut bytes = MAGIC.to_vec();
        bytes.extend_from_slice(&FORMAT.to_be_bytes());
        bytes.extend_from_slice(&body);
        // How small depends on the deflate backend flate2 was built with:
        // under 2 MiB with miniz_oxide, 2.6 MiB with zlib-rs (which the
        // build has once k2-deckrender's zip reader is in it). Either way
        // it is a tiny part of what it inflates to.
        assert!(bytes.len() < 8 << 20, "the bomb itself is small ({} bytes)", bytes.len());
        assert!(Snapshot::decode(&bytes).is_none());
    }

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("k2snap-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// F7: a saved screen that isn't usable is removed (never retried at
    /// every boot) and reads as "none": too large, garbage, a symlink. A
    /// good one reads back.
    #[test]
    fn unusable_saved_screens_are_removed() {
        let d = scratch("read");
        let good = d.join("good.snap");
        let mut t = term(20, 5);
        feed(&mut t, b"hello\r\nworld");
        write_to(&good, &Snapshot::capture(&t, 3)).unwrap();
        assert_eq!(read_path(&good, 20, 5).expect("good").ring_offset, 3);
        let garbage = d.join("garbage.snap");
        std::fs::write(&garbage, b"K2TSNAP\0\0\0\0\x01not gzip").unwrap();
        assert!(read_path(&garbage, 20, 5).is_none());
        assert!(!garbage.exists(), "a garbage file is removed");
        let big = d.join("big.snap");
        let f = std::fs::File::create(&big).unwrap();
        f.set_len(MAX_FILE + 1).unwrap();
        assert!(read_path(&big, 20, 5).is_none());
        assert!(!big.exists(), "an oversized file is removed");
        let link = d.join("link.snap");
        std::os::unix::fs::symlink(&good, &link).unwrap();
        assert!(read_path(&link, 20, 5).is_none());
        assert!(good.exists(), "the symlink's target is untouched");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// F8: writes never follow a planted symlink: a symlinked directory is
    /// refused (its target's mode untouched), and a symlink at the final
    /// path is replaced by the new file while its target stays intact.
    #[test]
    fn private_writes_do_not_follow_symlinks() {
        use std::os::unix::fs::PermissionsExt;
        let d = scratch("f8");
        // A symlinked directory.
        let elsewhere = d.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::set_permissions(&elsewhere, std::fs::Permissions::from_mode(0o755)).unwrap();
        let term_dir = d.join("term");
        std::os::unix::fs::symlink(&elsewhere, &term_dir).unwrap();
        let err = write_private_atomic(&term_dir.join("x.snap"), b"data").expect_err("a symlinked dir must be refused");
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied, "{err}");
        let mode = std::fs::metadata(&elsewhere).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755, "the symlink's target was chmodded");
        assert!(std::fs::read_dir(&elsewhere).unwrap().next().is_none(), "nothing was written through the symlink");
        // A symlink planted at the final path.
        let real = d.join("real");
        let victim = d.join("victim.txt");
        std::fs::write(&victim, b"victim").unwrap();
        let target = real.join("s.snap");
        std::fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&victim, &target).unwrap();
        write_private_atomic(&target, b"new").unwrap();
        assert_eq!(std::fs::read(&victim).unwrap(), b"victim", "the victim file was overwritten");
        assert!(std::fs::symlink_metadata(&target).unwrap().is_file(), "the symlink was replaced by a real file");
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o700);
        // No temp files are left behind.
        let names: Vec<String> = std::fs::read_dir(&real).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["s.snap".to_string()], "{names:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A saved screen outside the size limits reads as none and is removed,
    /// before any restore: a real, small file of a screen one column wider
    /// than the limit (it would restore without the check).
    #[test]
    fn a_screen_outside_the_size_limits_is_refused_and_removed() {
        let d = scratch("limits");
        let wide = d.join("wide.snap");
        let mut t = term(MAX_COLS + 1, 3);
        feed(&mut t, b"wide");
        write_to(&wide, &Snapshot::capture(&t, 4)).unwrap();
        assert!(std::fs::metadata(&wide).unwrap().len() < 64 << 10, "a small file");
        let snap = Snapshot::decode(&std::fs::read(&wide).unwrap()).expect("it decodes");
        assert!(!snap.within_bounds());
        assert!(read_path(&wide, 80, 24).is_none());
        assert!(!wide.exists(), "it is removed");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Each limit on its own, on the grid's own word (a file says what it
    /// likes; nothing here builds a screen at those sizes). A real screen
    /// is inside them.
    #[test]
    fn each_size_limit_on_its_own() {
        let mut t = term(40, 10);
        for i in 0..30 {
            feed(&mut t, format!("line {i}\r\n").as_bytes());
        }
        let real = Snapshot::capture(&t, 1);
        assert!(real.within_bounds());
        let history = real.grid.history_size();
        assert!(history > 0);
        let edited = |edit: &dyn Fn(&mut serde_json::Value)| -> Snapshot {
            let mut v = serde_json::to_value(&real).unwrap();
            edit(&mut v);
            serde_json::from_value(v).unwrap()
        };
        let size = |cols: usize, rows: usize| {
            move |v: &mut serde_json::Value| {
                v["cols"] = cols.into();
                v["rows"] = rows.into();
                v["grid"]["columns"] = cols.into();
                v["grid"]["lines"] = rows.into();
                v["grid"]["raw"]["visible_lines"] = rows.into();
            }
        };
        let huge = 1usize << 20;
        let cases: Vec<(&str, Snapshot)> = vec![
            ("a huge screen", edited(&size(huge, huge))),
            ("no columns or rows", edited(&size(0, 0))),
            ("too wide", edited(&size(MAX_COLS + 1, 10))),
            ("too tall", edited(&size(40, MAX_ROWS + 1))),
            ("too many visible cells", edited(&size(MAX_COLS, MAX_ROWS))),
            ("scrollback past the cap", edited(&|v| v["grid"]["raw"]["len"] = (1usize << 30).into())),
            ("a view further back than the scrollback", edited(&|v| v["grid"]["display_offset"] = (history + 1).into())),
            (
                "rows narrower than the screen",
                edited(&|v| {
                    for row in v["grid"]["raw"]["inner"].as_array_mut().unwrap() {
                        let first = row["inner"][0].clone();
                        row["inner"] = serde_json::json!([first]);
                    }
                }),
            ),
            ("a palette too long", edited(&|v| v["palette"] = serde_json::json!(vec![[1, 2, 3, 4]; 300]))),
            ("a palette entry out of range", edited(&|v| v["palette"] = serde_json::json!([[9999, 1, 2, 3]]))),
        ];
        for (what, s) in cases {
            assert!(!s.within_bounds(), "{what}: inside the limits");
        }
        // The view at the far end of the scrollback is inside them.
        assert!(edited(&|v| v["grid"]["display_offset"] = history.into()).within_bounds());
    }

    /// A file whose view is further back than its scrollback, at the size
    /// it is read at (so no resize puts it right), reads as none and is
    /// removed (without the check it restores).
    #[test]
    fn a_view_further_back_than_the_scrollback_is_refused() {
        let d = scratch("offset");
        let mut t = term(40, 10);
        for i in 0..30 {
            feed(&mut t, format!("line {i}\r\n").as_bytes());
        }
        let mut v = serde_json::to_value(Snapshot::capture(&t, 1)).unwrap();
        assert_eq!(v["grid"]["display_offset"], 0);
        v["grid"]["display_offset"] = 1000.into();
        let s: Snapshot = serde_json::from_value(v).unwrap();
        assert_eq!(s.grid.display_offset(), 1000);
        assert!(s.restores_cleanly(40, 10), "it would restore");
        let path = d.join("offset.snap");
        write_to(&path, &s).unwrap();
        assert!(read_path(&path, 40, 10).is_none());
        assert!(!path.exists(), "it is removed");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The total-cells limit on its own: a real screen 4096 wide and one
    /// row tall with 2049 lines of scrollback (inside every other limit;
    /// 2050 × 4096 cells is just over 2^23).
    #[test]
    fn the_total_cells_limit_on_its_own() {
        let at = |newlines: usize| {
            let mut t = term(MAX_COLS, 1);
            feed(&mut t, "\n".repeat(newlines).as_bytes());
            Snapshot::capture(&t, 1)
        };
        {
            let s = at(2049);
            assert_eq!((s.cols, s.rows, s.grid.history_size()), (MAX_COLS, 1, 2049));
            assert!(s.cols * s.rows <= MAX_SCREEN_CELLS && s.grid.history_size() <= crate::terminal::daemon_pty::SCROLLBACK_CAP);
            assert!(s.grid.total_lines() * s.cols > MAX_TOTAL_CELLS);
            assert!(!s.within_bounds());
        }
        assert!(at(2047).within_bounds(), "2048 × 4096 is exactly 2^23: inside");
    }

    /// A real screen's file with `edit` applied to its grid's storage
    /// fields first (a file says what it likes about them), as the encoder
    /// writes it.
    fn crafted_file(edit: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
        let mut t = term(40, 10);
        for i in 0..30 {
            feed(&mut t, format!("line {i}\r\n").as_bytes());
        }
        let mut v = serde_json::to_value(Snapshot::capture(&t, 1)).unwrap();
        edit(&mut v["grid"]["raw"]);
        serde_json::from_value::<Snapshot>(v).unwrap().encode().unwrap()
    }

    fn wire(grid: &Grid<Cell>) -> GridWire {
        bincode::deserialize(&bincode::serialize(grid).unwrap()).unwrap()
    }

    /// A ring start past the ring, or a length past it: refused.
    #[test]
    fn a_ring_start_or_length_past_the_ring_is_refused() {
        for (what, bytes) in [
            ("start past the ring", crafted_file(|raw| raw["zero"] = (raw["inner"].as_array().unwrap().len() + 5).into())),
            ("length past the ring", crafted_file(|raw| raw["len"] = (raw["inner"].as_array().unwrap().len() + 1).into())),
        ] {
            assert!(Snapshot::decode(&bytes).is_none(), "{what}");
        }
    }

    /// A visible line count other than the screen's: refused.
    #[test]
    fn a_visible_line_count_other_than_the_screen_s_is_refused() {
        let bytes = crafted_file(|raw| raw["visible_lines"] = 15.into());
        assert!(Snapshot::decode(&bytes).is_none());
    }

    /// Spare rows beyond the ring's length: dropped, so the grid holds
    /// exactly its lines.
    #[test]
    fn spare_rows_beyond_the_ring_s_length_are_dropped() {
        // A ring laid out from its start (padding a turned ring would move
        // its real rows): a screen that never scrolled.
        let mut t = term(40, 10);
        feed(&mut t, b"one\r\ntwo\r\nthree");
        assert_eq!(wire(t.grid()).raw.zero, 0, "a ring laid out from its start");
        let mut v = serde_json::to_value(Snapshot::capture(&t, 3)).unwrap();
        for _ in 0..50 {
            v["grid"]["raw"]["inner"].as_array_mut().unwrap().push(serde_json::json!({"inner": [], "occ": 0}));
        }
        let bytes = serde_json::from_value::<Snapshot>(v).unwrap().encode().unwrap();
        let s = Snapshot::decode(&bytes).expect("the lines themselves are fine");
        let w = wire(&s.grid);
        assert_eq!(w.raw.inner.len(), w.raw.len, "no spare rows");
        assert!(w.raw.inner.iter().all(|r| r.inner.len() == 40), "every row the screen's width");
    }

    /// A screen of no columns and no rows, its storage fields agreeing (no
    /// lines kept, the cursors at the corner): refused by the decode itself.
    #[test]
    fn a_screen_of_no_columns_or_rows_is_refused() {
        let mut t = term(40, 10);
        feed(&mut t, b"x");
        let mut v = serde_json::to_value(Snapshot::capture(&t, 1)).unwrap();
        for k in ["cols", "rows"] {
            v[k] = 0.into();
        }
        for k in ["columns", "lines", "display_offset"] {
            v["grid"][k] = 0.into();
        }
        v["grid"]["raw"]["visible_lines"] = 0.into();
        v["grid"]["raw"]["len"] = 0.into();
        v["grid"]["raw"]["zero"] = 0.into();
        for c in ["cursor", "saved_cursor"] {
            v[c]["line"] = 0.into();
            v[c]["column"] = 0.into();
        }
        let bytes = serde_json::from_value::<Snapshot>(v).unwrap().encode().unwrap();
        assert!(Snapshot::decode(&bytes).is_none());
    }

    /// A row that says more of it is occupied than it is wide: refused.
    #[test]
    fn a_row_occupied_past_its_width_is_refused() {
        let bytes = crafted_file(|raw| raw["inner"][0]["occ"] = 1000.into());
        assert!(Snapshot::decode(&bytes).is_none());
    }

    /// A real grid whose ring has turned (its start isn't 0) comes back
    /// with the same lines in the same order, rebuilt from start 0, the
    /// scroll limit the cap, every row fully occupied.
    #[test]
    fn a_turned_ring_is_rebuilt_with_the_same_lines() {
        let mut t = term(80, 24);
        feed(&mut t, &stream());
        let before = wire(t.grid());
        assert_ne!(before.raw.zero, 0, "the ring has turned");
        let s = Snapshot::decode(&Snapshot::capture(&t, 5).encode().unwrap()).expect("decodes");
        let after = wire(&s.grid);
        assert_eq!((after.raw.zero, after.raw.len, after.raw.inner.len()), (0, before.raw.len, before.raw.len));
        assert_eq!(after.max_scroll_limit, crate::terminal::daemon_pty::SCROLLBACK_CAP);
        assert!(after.raw.inner.iter().all(|r| r.occ == 80));
        let mut r = term(s.cols, s.rows);
        s.restore_into(&mut r, 80, 24);
        assert_eq!(screen(&r), screen(&t));
    }

    /// An ended session's saved screens go in both formats, and the boot
    /// sweep takes both for a session that isn't running: nothing of its
    /// screen outlives it, whichever engine saved it.
    #[test]
    fn an_ended_sessions_screens_go_in_both_formats() {
        let _home = crate::test_env::StubHome::new("snap-both");
        let (ended, swept, kept) = ("1ade4322-dfe4-47d9-af31-de9b03a6baf7", "2bde4322-dfe4-47d9-af31-de9b03a6baf7", "3cde4322-dfe4-47d9-af31-de9b03a6baf7");
        std::fs::create_dir_all(dir()).unwrap();
        for sid in [ended, swept, kept] {
            for ext in ["snap", "ktsnap"] {
                std::fs::write(dir().join(format!("{sid}.{ext}")), b"screen").unwrap();
            }
        }
        remove(ended);
        for ext in ["snap", "ktsnap"] {
            assert!(!dir().join(format!("{ended}.{ext}")).exists(), "{ended}.{ext} outlived its session");
        }
        // Taken back on this path: only kessel-term's file goes.
        remove_kessel(kept);
        assert!(!dir().join(format!("{kept}.ktsnap")).exists(), "kessel-term's screen of a session this path took back");
        assert!(dir().join(format!("{kept}.snap")).exists(), "this path's own screen stays");
        std::fs::write(dir().join(format!("{kept}.ktsnap")), b"screen").unwrap();
        let keep: std::collections::HashSet<String> = [kept.to_string()].into();
        assert_eq!(sweep(&keep), 2, "the swept session's two files");
        for ext in ["snap", "ktsnap"] {
            assert!(!dir().join(format!("{swept}.{ext}")).exists(), "{swept}.{ext} outlived its session");
            assert!(dir().join(format!("{kept}.{ext}")).exists(), "a running session keeps its {ext}");
        }
    }

    #[test]
    fn paths_stay_in_their_dir() {
        assert!(path_for("1ade4322-dfe4-47d9-af31-de9b03a6baf7").is_some());
        for bad in ["", "../x", "a/b", "x.snap"] {
            assert!(path_for(bad).is_none(), "{bad:?}");
        }
    }
}

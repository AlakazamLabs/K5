//! The 0.47.7 screens read into kessel-term's: the real file a 0.47.7
//! daemon wrote (`tests/data/k2tsnap-0.47.7.snap`, from [`fixture_term`]'s
//! stream) and fresh ones from the old encoder, each restored through
//! kessel-term to the same screen as the uninterrupted terminal.

use super::*;
use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::Processor;

/// The file a 0.47.7 daemon wrote for [`fixture_term`] at offset
/// [`fixture_stream`]`.len()`, unchanged. Made by [`print_the_fixture`] on
/// the 0.47.7 code (the old encoder, its bincode and flate2), at
/// 3e5e534079.
const FIXTURE: &[u8] = include_bytes!("../../../tests/data/k2tsnap-0.47.7.snap");

fn term(cols: usize, rows: usize) -> Term<VoidListener> {
    let size = crate::terminal::daemon_pty::TermSize { cols, rows };
    Term::new(Config { scrolling_history: 5000, ..Config::default() }, &size, VoidListener)
}

fn feed(t: &mut Term<VoidListener>, bytes: &[u8]) {
    let mut p: Processor = Processor::new();
    p.advance(t, bytes);
}

/// The fixture's stream: coloured scrollback with UTF-8, CJK and an emoji,
/// SGR bold, underline, inverse, 256-colour and truecolour, a line that
/// wraps, the private modes, a blinking beam cursor, palette colours, DECSC,
/// and a pen left on at a cursor mid-screen.
fn fixture_stream() -> Vec<u8> {
    let mut s = Vec::new();
    for i in 0..30 {
        s.extend_from_slice(format!("\x1b[3{}m{i:02} ünï 漢字 🙂\x1b[0m\r\n", i % 8).as_bytes());
    }
    s.extend_from_slice(b"\x1b[1;4;48;5;220mbold-under\x1b[0m \x1b[38;2;10;200;30mtrue\x1b[0m \x1b[7minv\x1b[0m ");
    s.extend_from_slice("x".repeat(50).as_bytes());
    s.extend_from_slice(b"\r\n");
    s.extend_from_slice(b"\x1b[?2004h\x1b[?1h\x1b=\x1b[?1004h\x1b[?1000h\x1b[?1006h\x1b[5 q");
    s.extend_from_slice(b"\x1b]4;1;rgb:12/34/56\x07\x1b]10;rgb:aa/bb/cc\x07\x1b]11;rgb:01/02/03\x07");
    s.extend_from_slice(b"\x1b[5;10H\x1b7\x1b[2;3H\x1b[1;31mpen-on");
    s
}

/// 40×10 after [`fixture_stream`].
fn fixture_term() -> Term<VoidListener> {
    let mut t = term(40, 10);
    feed(&mut t, &fixture_stream());
    t
}

/// What a 0.47.7 daemon saves for `t`: its own capture and encoder.
fn old_file(t: &Term<VoidListener>, offset: u64) -> Vec<u8> {
    Snapshot::capture(t, offset).encode().expect("the 0.47.7 encoder")
}

/// Writes the fixture's bytes, as hex, to stdout. Run on the 0.47.7 code:
/// `cargo test -p k2-core --lib legacy_snapshot::tests::print_the_fixture
/// -- --ignored --nocapture`, then decode the hex into
/// `tests/data/k2tsnap-0.47.7.snap`.
#[test]
#[ignore = "makes the fixture: run by hand with --ignored --nocapture"]
fn print_the_fixture() {
    let bytes = old_file(&fixture_term(), fixture_stream().len() as u64);
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    println!("K2TSNAP-FIXTURE {} {hex}", bytes.len());
}

/// Every cell of the scrollback and the screen (character, colours,
/// flags), the cursors with their pen and pending wrap, the modes, the
/// cursor style and the palette: two terminals show the same thing.
fn assert_same_screen(got: &Term<VoidListener>, want: &Term<VoidListener>, what: &str) {
    let (g, w) = (got.grid(), want.grid());
    assert_eq!((g.columns(), g.screen_lines()), (w.columns(), w.screen_lines()), "{what}: size");
    assert_eq!(g.history_size(), w.history_size(), "{what}: scrollback lines");
    let top = -(w.history_size() as i32);
    for l in top..w.screen_lines() as i32 {
        for c in 0..w.columns() {
            let (a, b) = (&g[Line(l)][Column(c)], &w[Line(l)][Column(c)]);
            assert_eq!((a.c, a.fg, a.bg, a.flags), (b.c, b.fg, b.bg, b.flags), "{what}: cell {l},{c}");
        }
    }
    assert_eq!(g.cursor.point, w.cursor.point, "{what}: cursor");
    assert_eq!(g.cursor.template, w.cursor.template, "{what}: pen");
    assert_eq!(g.cursor.input_needs_wrap, w.cursor.input_needs_wrap, "{what}: pending wrap");
    assert_eq!(g.saved_cursor.point, w.saved_cursor.point, "{what}: saved cursor");
    assert_eq!(g.saved_cursor.template, w.saved_cursor.template, "{what}: saved pen");
    assert_eq!(got.mode(), want.mode(), "{what}: modes");
    assert_eq!(got.cursor_style(), want.cursor_style(), "{what}: cursor style");
    for i in 0..259 {
        assert_eq!(got.colors()[i], want.colors()[i], "{what}: palette {i}");
    }
}

/// `KTSNAP01` bytes restored by kessel-term into a fresh terminal at the
/// saved size, then resized to `cols`×`rows`.
fn restored_by_kessel(ktsnap: &[u8], cols: usize, rows: usize) -> Term<VoidListener> {
    let snap = KesselSnapshot::decode_checked(ktsnap, cols, rows).expect("kessel-term takes the upgraded screen");
    let mut t = term(snap.cols, snap.rows);
    snap.restore_into(&mut t, cols, rows);
    t
}

/// The real 0.47.7 file: read into kessel-term's, saved as `KTSNAP01`,
/// restored by kessel-term, it is the screen the stream drew.
#[test]
fn the_0477_file_restores_through_kessel_term_to_the_same_screen() {
    assert!(is_legacy(FIXTURE), "the fixture is a K2TSNAP file");
    let want = fixture_term();
    let snap = decode(FIXTURE).expect("the 0.47.7 file decodes");
    assert_eq!(snap.ring_offset, fixture_stream().len() as u64);
    assert_eq!((snap.cols, snap.rows), (40, 10));
    let ktsnap = upgrade(FIXTURE).expect("encode").expect("a K2TSNAP file");
    assert!(ktsnap.starts_with(kessel_term::snapshot::MAGIC), "KTSNAP01 out");
    assert!(!is_legacy(&ktsnap));
    assert_same_screen(&restored_by_kessel(&ktsnap, 40, 10), &want, "the 0.47.7 file");
}

/// The same file through the old path (what 0.47.7 itself restores) and
/// through kessel-term: the same screen, so the upgrade loses nothing the
/// old restore kept.
#[test]
fn the_old_restore_and_kessel_term_s_agree() {
    let old = Snapshot::decode(FIXTURE).expect("the 0.47.7 file decodes");
    let mut by_old = term(old.cols, old.rows);
    old.restore_into(&mut by_old, 40, 10);
    let ktsnap = upgrade(FIXTURE).expect("encode").expect("a K2TSNAP file");
    assert_same_screen(&restored_by_kessel(&ktsnap, 40, 10), &by_old, "old vs kessel-term");
}

/// The tail after the saved offset, fed to the restored terminal, gives
/// the uninterrupted terminal's screen (the replay a restart does).
#[test]
fn the_tail_replays_on_top_as_it_would_have() {
    let tail = b"\x1b[0m and more\r\nnext \x1b8saved\x1b[?2004l";
    let mut whole = fixture_term();
    feed(&mut whole, tail);
    let ktsnap = upgrade(FIXTURE).expect("encode").expect("a K2TSNAP file");
    let mut r = restored_by_kessel(&ktsnap, 40, 10);
    feed(&mut r, tail);
    assert_same_screen(&r, &whole, "after the tail");
}

/// A fresh file from the 0.47.7 encoder, at another size and restored at a
/// third: field for field, nothing is lost or changed.
#[test]
fn a_fresh_old_file_copies_every_field() {
    let mut t = term(80, 24);
    for i in 0..300 {
        feed(&mut t, format!("\x1b[3{}mline {i} ünï 漢字\x1b[0m\r\n", i % 8).as_bytes());
    }
    feed(&mut t, b"\x1b[?2004h\x1b[4 q\x1b]4;1;rgb:12/34/56\x07\x1b[5;10H\x1b7\x1b[2;3H\x1b[1;31mpen-on");
    let bytes = old_file(&t, 4242);
    let old = Snapshot::decode(&bytes).expect("decodes");
    let new = decode(&bytes).expect("reads into kessel-term's");
    assert_eq!(new.ring_offset, old.ring_offset);
    assert_eq!((new.cols, new.rows), (old.cols, old.rows));
    // The grid is built afresh (start 0, the cap): the same lines, cell for cell.
    let (g, o) = (&new.grid, &old.grid);
    assert_eq!((g.columns(), g.screen_lines(), g.history_size()), (o.columns(), o.screen_lines(), o.history_size()));
    for l in -(o.history_size() as i32)..o.screen_lines() as i32 {
        for c in 0..o.columns() {
            let (a, b) = (&g[Line(l)][Column(c)], &o[Line(l)][Column(c)]);
            assert_eq!((a.c, a.fg, a.bg, a.flags), (b.c, b.fg, b.bg, b.flags), "cell {l},{c}");
        }
    }
    for (n, o) in [(&new.cursor, &old.cursor), (&new.saved_cursor, &old.saved_cursor)] {
        assert_eq!((n.line, n.column, &n.template, n.input_needs_wrap), (o.line, o.column, &o.template, o.input_needs_wrap));
    }
    assert_eq!(new.mode_bits, old.mode_bits);
    assert_eq!((new.cursor_shape, new.cursor_blinking), (old.cursor_shape, old.cursor_blinking));
    assert_eq!(new.palette, old.palette);
    let mut want = term(80, 24);
    old.restore_into(&mut want, 100, 30);
    let ktsnap = upgrade(&bytes).expect("encode").expect("a K2TSNAP file");
    assert_same_screen(&restored_by_kessel(&ktsnap, 100, 30), &want, "resized on restore");
}

/// Past a gap, kessel-term keeps the upgraded screen's text as the old
/// path kept the old one's.
#[test]
fn past_a_gap_keeps_the_same_lines() {
    let old = Snapshot::decode(FIXTURE).expect("decodes").past_a_gap().expect("the main screen");
    let new = decode(FIXTURE).expect("decodes").past_a_gap().expect("the main screen");
    let (mut a, mut b) = (term(40, 10), term(40, 10));
    old.restore_into(&mut a, 40, 10);
    new.restore_into(&mut b, 40, 10);
    assert_same_screen(&b, &a, "past a gap");
}

/// Anything that isn't a usable 0.47.7 file is none: KTSNAP01, another
/// version, garbage, a cut file. Nothing is written.
#[test]
fn only_a_usable_k2tsnap_file_reads() {
    let ktsnap = upgrade(FIXTURE).expect("encode").expect("a K2TSNAP file");
    assert!(decode(&ktsnap).is_none(), "a KTSNAP01 file is not a 0.47.7 one");
    assert!(upgrade(&ktsnap).expect("no encode").is_none());
    assert!(decode(b"").is_none() && decode(b"K2TSNAP\0").is_none() && decode(b"not a snapshot").is_none());
    let mut other = FIXTURE.to_vec();
    other[LEGACY_MAGIC.len() + 3] ^= 0xff;
    assert!(decode(&other).is_none(), "another format version");
    let cut = &FIXTURE[..FIXTURE.len() - 8];
    assert!(decode(cut).is_none(), "a cut gzip stream");
}

/// A 0.47.7 file the old encoder writes, from the fixture's screen with
/// `edit` applied to its fields first (through serde: the grid's own
/// bookkeeping is the file's word, so a hostile file can say anything).
fn crafted(edit: impl FnOnce(&mut serde_json::Value)) -> Vec<u8> {
    let old = Snapshot::capture(&fixture_term(), 7);
    let mut v = serde_json::to_value(&old).expect("the snapshot as JSON");
    edit(&mut v);
    let s: Snapshot = serde_json::from_value(v).expect("still a snapshot");
    s.encode().expect("the 0.47.7 encoder")
}

/// A small file that says a screen of 2^20 × 2^20 (its fields read, the
/// cursors sit on the grid it claims): this decoder reads it as nothing on
/// its own checks (and the 0.47.7 reader refuses it too), and the store
/// hands nothing on.
#[test]
fn a_tiny_file_that_claims_a_huge_screen_is_refused() {
    let huge = 1usize << 20;
    let bytes = crafted(|v| {
        v["cols"] = huge.into();
        v["rows"] = huge.into();
        v["grid"]["columns"] = huge.into();
        v["grid"]["lines"] = huge.into();
        v["grid"]["raw"]["visible_lines"] = huge.into();
    });
    assert!(bytes.len() < 64 << 10, "a tiny file: {} bytes", bytes.len());
    let w = read_wire(&bytes).expect("a 0.47.7 file whose fields read");
    assert_eq!((w.cols, w.rows), (huge, huge));
    assert!(Snapshot::decode(&bytes).is_none(), "the 0.47.7 reader refuses it too");
    assert!(decode(&bytes).is_none(), "refused before anything is built at that size");
    assert!(upgrade(&bytes).expect("no encode").is_none());
}

/// Each bound on its own: no columns or rows, too wide, too tall,
/// scrollback past the cap, rows narrower than the screen, a palette too
/// long or out of range. The fixture itself is inside them.
#[test]
fn every_bound_refuses_on_its_own() {
    assert!(to_kessel(Snapshot::decode(FIXTURE).expect("decodes")).is_sane());
    let size = |cols: usize, rows: usize| {
        move |v: &mut serde_json::Value| {
            v["cols"] = cols.into();
            v["rows"] = rows.into();
            v["grid"]["columns"] = cols.into();
            v["grid"]["lines"] = rows.into();
            v["grid"]["raw"]["visible_lines"] = rows.into();
        }
    };
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("no columns or rows", crafted(size(0, 0))),
        ("too wide", crafted(size(kessel_term::MAX_COLS + 1, 10))),
        ("too tall", crafted(size(40, kessel_term::MAX_ROWS + 1))),
        ("scrollback past the cap", crafted(|v| v["grid"]["raw"]["len"] = (1usize << 30).into())),
        (
            "rows narrower than the screen",
            crafted(|v| {
                for row in v["grid"]["raw"]["inner"].as_array_mut().expect("the rows") {
                    let first = row["inner"][0].clone();
                    row["inner"] = serde_json::json!([first]);
                }
            }),
        ),
        ("a view further back than the scrollback", {
            let history = Snapshot::decode(FIXTURE).expect("decodes").grid.history_size();
            crafted(move |v| v["grid"]["display_offset"] = (history + 1).into())
        }),
        ("a palette too long", crafted(|v| v["palette"] = serde_json::json!(vec![[1, 2, 3, 4]; 300]))),
        ("a palette entry out of range", crafted(|v| v["palette"] = serde_json::json!([[9999, 1, 2, 3]]))),
    ];
    for (what, bytes) in cases {
        if let Some(old) = Snapshot::decode(&bytes) {
            assert!(!to_kessel(old).is_sane(), "{what}: inside the bounds");
        }
        assert!(decode(&bytes).is_none(), "{what}: decoded");
    }
}

/// The scroll limit and view offset a file says are not kept: a fresh
/// terminal's, so the restored screen's scrollback stays under the cap.
#[test]
fn the_files_scroll_limit_and_view_are_reset() {
    let bytes = crafted(|v| {
        v["grid"]["max_scroll_limit"] = (1usize << 40).into();
        v["grid"]["display_offset"] = 3.into();
    });
    let new = decode(&bytes).expect("inside the bounds otherwise");
    let mut t = term(new.cols, new.rows);
    new.restore_into(&mut t, 40, 10);
    for i in 0..(SCROLLBACK_CAP + 50) {
        feed(&mut t, format!("more {i}\r\n").as_bytes());
    }
    assert_eq!(t.grid().history_size(), SCROLLBACK_CAP, "the scrollback stops at the cap");
    assert_eq!(t.grid().display_offset(), 0, "the view is the bottom");
}

/// A grid's fields as [`build_grid`] reads them.
fn wire(grid: &alacritty_terminal::grid::Grid<alacritty_terminal::term::cell::Cell>) -> GridWire {
    bincode::deserialize(&bincode::serialize(grid).expect("serialize")).expect("a grid's fields")
}

/// A ring start past the ring, or a length past it (the file's fields
/// read): this decoder reads them as none on its own checks, and the
/// 0.47.7 reader refuses them too.
#[test]
fn a_ring_start_or_length_past_the_ring_is_refused() {
    let n = |v: &serde_json::Value| v["grid"]["raw"]["inner"].as_array().expect("rows").len();
    for (what, bytes) in [
        ("start past the ring", crafted(|v| v["grid"]["raw"]["zero"] = (n(v) + 5).into())),
        ("length past the ring", crafted(|v| v["grid"]["raw"]["len"] = (n(v) + 1).into())),
    ] {
        assert!(read_wire(&bytes).is_some(), "{what}: a 0.47.7 file whose fields read");
        assert!(Snapshot::decode(&bytes).is_none(), "{what}: the 0.47.7 reader refuses it too");
        assert!(decode(&bytes).is_none(), "{what}");
    }
}

/// A visible line count other than the screen's: refused.
#[test]
fn a_visible_line_count_other_than_the_screen_s_is_refused() {
    let bytes = crafted(|v| v["grid"]["raw"]["visible_lines"] = 15.into());
    assert!(read_wire(&bytes).is_some(), "a 0.47.7 file whose fields read");
    assert!(Snapshot::decode(&bytes).is_none(), "the 0.47.7 reader refuses it too");
    assert!(decode(&bytes).is_none());
}

/// Spare rows past the ring's length are dropped: the grid holds exactly
/// its lines, and more output than the cap then scrolls as usual.
#[test]
fn spare_rows_past_the_ring_s_length_are_dropped() {
    // A ring laid out from its start (padding a turned ring would move its
    // real rows): a screen that never scrolled.
    let mut t = term(40, 10);
    feed(&mut t, b"one\r\ntwo\r\nthree");
    assert_eq!(wire(t.grid()).raw.zero, 0, "a ring laid out from its start");
    let mut v = serde_json::to_value(Snapshot::capture(&t, 3)).expect("json");
    let rows = v["grid"]["raw"]["inner"].as_array_mut().expect("rows");
    for _ in 0..50 {
        rows.push(serde_json::json!({"inner": [], "occ": 0}));
    }
    let bytes = serde_json::from_value::<Snapshot>(v).expect("a snapshot").encode().expect("encode");
    let w = read_wire(&bytes).expect("a 0.47.7 file whose fields read");
    assert!(w.grid.raw.inner.len() > w.grid.raw.len, "the file has the spare rows");
    let old = Snapshot::decode(&bytes).expect("the 0.47.7 reader takes its lines");
    assert_eq!(wire(&old.grid).raw.inner.len(), wire(&old.grid).raw.len, "the 0.47.7 reader drops them too");
    let new = decode(&bytes).expect("its lines are fine");
    let w = wire(&new.grid);
    assert_eq!(w.raw.inner.len(), w.raw.len, "no spare rows");
    assert!(w.raw.inner.iter().all(|r| r.inner.len() == 40 && r.occ == 40));
    let mut t = term(new.cols, new.rows);
    new.restore_into(&mut t, 40, 10);
    for i in 0..(SCROLLBACK_CAP + 200) {
        feed(&mut t, format!("more {i}\r\n").as_bytes());
    }
    assert_eq!(t.grid().history_size(), SCROLLBACK_CAP);
}

/// A screen of no columns and no rows, its storage fields agreeing (no
/// lines kept, the cursors at the corner): the grid build refuses it.
#[test]
fn a_screen_of_no_columns_or_rows_is_refused() {
    let bytes = crafted(|v| {
        for k in ["cols", "rows"] {
            v[k] = 0.into();
        }
        for k in ["columns", "lines", "display_offset"] {
            v["grid"][k] = 0.into();
        }
        for k in ["visible_lines", "len", "zero"] {
            v["grid"]["raw"][k] = 0.into();
        }
        for c in ["cursor", "saved_cursor"] {
            v[c]["line"] = 0.into();
            v[c]["column"] = 0.into();
        }
    });
    assert!(read_wire(&bytes).is_some(), "a 0.47.7 file whose fields read");
    assert!(Snapshot::decode(&bytes).is_none(), "the 0.47.7 reader refuses it too");
    assert!(decode(&bytes).is_none());
}

/// A row that says more of it is occupied than it is wide: refused.
#[test]
fn a_row_occupied_past_its_width_is_refused() {
    let bytes = crafted(|v| v["grid"]["raw"]["inner"][0]["occ"] = 1000.into());
    assert!(read_wire(&bytes).is_some(), "a 0.47.7 file whose fields read");
    assert!(Snapshot::decode(&bytes).is_none(), "the 0.47.7 reader refuses it too");
    assert!(decode(&bytes).is_none());
}

/// A real grid whose ring has turned (its start isn't 0) comes back with
/// the same lines in the same order, built from start 0: the fields are
/// alacritty's, in its order.
#[test]
fn a_turned_ring_is_built_with_the_same_lines() {
    let mut t = term(80, 24);
    for i in 0..300 {
        feed(&mut t, format!("\x1b[3{}mline {i} ünï 漢字\x1b[0m\r\n", i % 8).as_bytes());
    }
    let before = wire(t.grid());
    assert_ne!(before.raw.zero, 0, "the ring has turned");
    let new = decode(&old_file(&t, 9)).expect("decodes");
    let after = wire(&new.grid);
    assert_eq!((after.raw.zero, after.raw.len, after.raw.inner.len()), (0, before.raw.len, before.raw.len));
    assert_eq!(after.max_scroll_limit, SCROLLBACK_CAP);
    let mut r = term(new.cols, new.rows);
    new.restore_into(&mut r, 80, 24);
    assert_same_screen(&r, &t, "a turned ring");
}

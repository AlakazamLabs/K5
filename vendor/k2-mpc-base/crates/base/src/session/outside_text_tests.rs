//! What an outside save reuses instead of reading or counting it again, on every engine: the doc's
//! texts, read back from the engine once; their index, brought along by the save's change; the
//! version's content, rendered once more to settle the save. Each reuse is compared with the doc
//! read afresh by the session itself in a test build (`Session::assert_texts_now`,
//! `Session::settle_dirty`); the row here makes the saves.

use super::line_work_tests::{boundary, hunks, text, Rng};
use super::text_index_tests::{edit, engines, Fx};
use super::*;
use crate::doc::Neutral;
use crate::text::diff;
use crate::text::live::LiveText;

const ROOT: &str = TextFilePack::ROOT;

/// What a file of these bytes holds as a doc's text.
fn decoded(bytes: &[u8]) -> String {
    let pack = TextFilePack::new("markdown", 16 << 20);
    let mut roots = pack.decode(bytes).expect("a text").roots;
    match roots.remove(0).1 {
        Neutral::Text(t) => t,
        other => panic!("a text root: {other:?}"),
    }
}

/// Every answer `held`'s index gives is the one an index built afresh from its text gives: its
/// lines, where each starts, the line of any byte, the line breaks and UTF-16 units before every
/// character. (Its blocks are cut elsewhere than a fresh index cuts them: each counts exactly its
/// own bytes, which `index_holds` says.)
fn same_index(held: &LiveText, row: &str) {
    assert_eq!(held.index_holds(), Some(true), "{row}: the index is there");
    let fresh = LiveText::from(held.as_str().to_owned());
    assert_eq!(held.line_count(), fresh.line_count(), "{row}: the lines");
    for line in 0..=held.line_count() + 1 {
        let (was, want) = (held.line_start(line), fresh.line_start(line));
        assert_eq!(was, want, "{row}: where line {line} starts");
    }
    let (mut a, mut b) = (held.counts(), fresh.counts());
    let ends = held.char_indices().map(|(at, _)| at).chain([held.len()]);
    for at in ends {
        let (was, want) = ((a.breaks(at), a.utf16(at)), (b.breaks(at), b.utf16(at)));
        assert_eq!(was, want, "{row}: the breaks and units before byte {at}");
    }
}

/// `text` as a file's bytes, its line breaks "\r\n" or "\n".
fn file_of(text: &str, crlf: bool) -> String {
    match crlf {
        true => text.replace('\n', "\r\n"),
        false => text.to_owned(),
    }
}

/// Random saves by another program, onto a doc in step with its file and onto one with a change of
/// its own not written yet: files of both kinds of line ending, saves that change the kind (and
/// some that change nothing else), characters of two to four bytes, and texts of many blocks.
/// After each, the session's text is the engine's, its index answers as one built afresh, a doc in
/// step holds the file's text, and the synced state is the doc's.
///
/// Plants, each failing here: `held-asks-the-text-before` (the text from before the save compared
/// with the file's), `synced-state-of-the-text-before` (that text stored as a native doc's synced
/// state), `settle-renders-the-text-before` (that text rendered to settle the save),
/// `outside-save-counts-anew` (the engine's text taken with no index).
#[test]
fn what_an_outside_save_reuses_is_the_docs() {
    for &native in engines() {
        let mut r = Rng(11);
        // saves taken in step, taken beside an unwritten change, of line endings only; texts of
        // many blocks; files with "\r\n"
        let (mut held, mut beside, mut endings, mut blocks, mut crlfs) = (0, 0, 0, 0, 0);
        for doc in 0..24 {
            let most = if doc % 4 == 0 { 9_000 } else { 60 };
            let first = format!("start\n{}", text(&mut r, most)).replace('\r', "");
            let mut crlf = doc % 2 == 0;
            let f = Fx::new(&format!("outside-{doc}"), native, &file_of(&first, crlf), 0);
            let (s, c) = f.open();
            for k in 0..10 {
                let row = format!("row: native={native}, doc {doc}, save {k}");
                s.flush(c).unwrap();
                let unwritten = r.below(3) == 0;
                if unwritten {
                    let now = s.live_and_engine_text_for_tests(ROOT).unwrap().0;
                    let at = boundary(&now, r.below(now.len() + 1));
                    edit(&s, c, at, at, "é");
                }
                let disk = decoded(&std::fs::read(f.file()).unwrap());
                crlf ^= r.below(5) == 0;
                let saved = match r.below(6) {
                    0 => disk,
                    _ => diff::apply(&disk, &hunks(&mut r, &disk)).replace('\r', ""),
                };
                std::fs::write(f.file(), file_of(&saved, crlf)).unwrap();
                let got = s.file_changed().unwrap();
                let (live, engine) = s.live_and_engine_text_for_tests(ROOT).unwrap();
                assert!(live.as_str() == engine, "{row}: the session's text");
                match got {
                    DiskCheck::Ingested { .. } if unwritten => beside += 1,
                    DiskCheck::Ingested { .. } => held += 1,
                    DiskCheck::Unchanged => endings += 1,
                    // the kit's last write, saved again as it was
                    DiskCheck::OwnWrite => {}
                    other => panic!("{row}: control: the save is taken: {other:?}"),
                }
                if matches!(got, DiskCheck::Ingested { .. }) {
                    same_index(&live, &row);
                }
                assert!(unwritten || engine == saved, "{row}: the file's text");
                let drift = s.audit_disk_sync().unwrap();
                assert!(drift.is_empty(), "{row}: the synced state: {drift:?}");
                blocks = blocks.max(live.index_bytes() / 12);
                crlfs += usize::from(crlf && saved.contains('\n'));
            }
            // what the store has is the same
            let was = s.live_and_engine_text_for_tests(ROOT).unwrap().1;
            s.reload_for_tests().unwrap();
            let now = s.live_and_engine_text_for_tests(ROOT).unwrap().1;
            assert!(was == now, "row: native={native}, doc {doc}: reloaded");
        }
        println!(
            "OUTSIDE-TEXT native={native} in_step={held} beside={beside} endings={endings} \
             most_blocks={blocks} crlf={crlfs}"
        );
        assert!(
            held >= 60 && beside >= 30 && endings >= 10 && blocks >= 4 && crlfs >= 40,
            "control: every kind met: {held} {beside} {endings} {blocks} {crlfs}"
        );
    }
}

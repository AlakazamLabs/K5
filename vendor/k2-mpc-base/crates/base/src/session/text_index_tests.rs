//! The live text's index through a session, on every engine: after each way a doc's text comes to
//! be another one, the next edit's line numbers are the text's own; and a typed character reads
//! as much of a large text as of a small one.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::*;
use crate::doc::Edit;
use crate::store::{DocKey, DocStore, VersionReason};
use crate::text::diff::Hunk;

const MD: TextFilePack = TextFilePack::new("markdown", 16 << 20);
const ROOT: &str = TextFilePack::ROOT;

struct H(AtomicU64);

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

#[cfg(feature = "native")]
struct Keys;

#[cfg(feature = "native")]
impl NativeKeysFor for Keys {
    fn keys(&self, _: &DocKey, id: &crate::NativeDocId) -> Option<crate::NativeKeys> {
        let at = |label: &[u8]| crate::hash::sha256(&[label, &id.bytes()[..]].concat());
        Some(crate::NativeKeys::new(at(b"digest"), at(b"secret")))
    }
}

/// Every engine this build has: whether it is the native one.
pub(super) fn engines() -> &'static [bool] {
    match cfg!(feature = "native") {
        true => &[false, true],
        false => &[false],
    }
}

pub(super) struct Fx {
    dir: PathBuf,
    mgr: SessionManager,
    #[cfg_attr(not(feature = "native"), allow(dead_code))]
    native: bool,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = self.mgr.release();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Fx {
    /// A doc of `file` on one engine, its runtime checks every `check` edits (0: never).
    pub(super) fn new(tag: &str, native: bool, file: &str, check: u32) -> Self {
        let name = format!("k2mb-textindex-{tag}-{native}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("ws")).unwrap();
        let dir = std::fs::canonicalize(dir).unwrap();
        std::fs::write(dir.join("ws").join("d.md"), file).unwrap();
        let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
        let host = Arc::new(H(AtomicU64::new(1_000_000)));
        let config = Config {
            edit_rate_per_s: 1_000_000,
            edit_burst: 1_000_000,
            idle_leave_ms: u64::MAX / 4,
            edit_check_every: check,
            native_beta: cfg!(feature = "native"),
            ..Config::default()
        };
        let mgr = SessionManager::new(store, host, config);
        #[cfg(feature = "native")]
        let mgr = mgr.with_native_keys(Arc::new(Keys));
        Fx { dir, mgr, native }
    }
    fn key(&self) -> DocKey {
        DocKey {
            space: "ws".into(),
            path: "d.md".into(),
        }
    }
    pub(super) fn file(&self) -> PathBuf {
        self.dir.join("ws").join("d.md")
    }
    pub(super) fn open(&self) -> (Arc<Session>, ConnId) {
        #[allow(unused_mut)]
        let mut opts = OpenOptions::new();
        #[cfg(feature = "native")]
        if self.native {
            opts = opts.engine(DocEngine::Native);
        }
        let (file, root) = (self.file(), self.dir.join("ws"));
        let s = self
            .mgr
            .open_file_with(Arc::new(MD), &self.key(), &file, &root, &opts)
            .unwrap();
        let who = Participant::new("own", "own", "#123456", ParticipantKind::Person, "tab");
        let c = s.join(who, Stay::Held).unwrap().conn;
        (s, c)
    }
}

pub(super) fn edit(s: &Session, c: ConnId, start: usize, end: usize, insert: &str) -> EditResult {
    let hunks = vec![Hunk {
        start,
        end,
        insert: insert.into(),
    }];
    let root = ROOT.to_owned();
    s.edit(c, vec![Edit::Text { root, hunks }], None).unwrap()
}

/// After `how`: a character typed on the last line is on that line as counted from the top, and
/// the index the session now holds is its text's.
fn probe(s: &Session, c: ConnId, how: &str, seen: &mut Vec<String>) {
    let (text, holds) = s.text_index_for_tests(ROOT).unwrap();
    assert_ne!(holds, Some(false), "row {how}: the index it left");
    let at = text.trim_end_matches('\n').len();
    let line = text[..at].matches('\n').count() + 1;
    let got = edit(s, c, at, at, "é");
    let lines: Vec<_> = got.changed.iter().map(|l| (l.first, l.last)).collect();
    assert_eq!(lines, [(line, line)], "row {how}: the typed line's number");
    let (after, holds) = s.text_index_for_tests(ROOT).unwrap();
    assert_eq!(holds, Some(true), "row {how}: the index after the edit");
    assert_eq!(after.len(), text.len() + 2, "control {how}: it landed");
    seen.push(format!("{how}: line {line} of {} bytes", text.len()));
}

/// Every way a session's text becomes another one: edits, a verb, undo and redo (one step and
/// several), a revert, a write on an older base, a whole-text write, a restored version, an
/// outside save, a purge, a reload from the store, the canary taking the doc's text back, a
/// reopen and both engine switches. None carries an index from one text to another, so the
/// next edit's line is right after each.
/// `MPC_BETA_PLANT=block-keeps-deleted` fails at the debug check (`text/live.rs`).
#[test]
fn the_index_is_the_texts_after_every_path() {
    for &native in engines() {
        let first: String = (0..900).map(|i| format!("line {i} 😀 of it\r\n")).collect();
        let f = Fx::new("paths", native, &first, 0);
        let (s, c) = f.open();
        let mut seen = Vec::new();
        let mut p = |s: &Session, c, how: &str| probe(s, c, how, &mut seen);
        p(&s, c, "open");
        let vid = s.name_version(c, "kept", None).unwrap();
        let now = s.read(c).unwrap().text_by_root[0].1.clone();
        let at = |line: &str| now.find(line).expect("a line");
        let cut = edit(&s, c, at("line 2 "), at("line 400 "), "one\ntwo\n").version;
        p(&s, c, "edit");
        s.run_tool(c, ROOT, &["append".to_owned()], b"more\nlines\n")
            .unwrap();
        p(&s, c, "verb");
        s.undo(c, 1).unwrap();
        p(&s, c, "undo");
        edit(&s, c, 0, 0, "top\n");
        edit(&s, c, 4, 4, "next\n");
        s.undo(c, 2).unwrap();
        s.redo(c, 2).unwrap();
        p(&s, c, "undo and redo of two steps");
        s.revert(c, cut, true).unwrap();
        p(&s, c, "revert");
        let base = s.read(c).unwrap();
        edit(&s, c, 0, 4, "");
        let mine = format!("{}tail\n", base.text_by_root[0].1);
        s.write_base(c, ROOT, base.version, &mine).unwrap();
        p(&s, c, "write on an older base");
        s.replace_text(c, ROOT, "a\nb\nc\n").unwrap();
        p(&s, c, "whole-text write");
        s.restore(c, vid).unwrap();
        p(&s, c, "restore");
        s.flush(c).unwrap();
        let disk = std::fs::read_to_string(f.file()).unwrap();
        let kept = disk.split_once("line 3 ").expect("a line").1;
        std::fs::write(f.file(), format!("outside\r\n{kept}")).unwrap();
        let got = s.file_changed().unwrap();
        assert!(
            matches!(got, DiskCheck::Ingested { .. }),
            "control: the save is taken: {got:?}"
        );
        p(&s, c, "outside save");
        s.purge(c, PurgeRequest::new(PurgeScope::History)).unwrap();
        p(&s, c, "purge");
        s.reload_for_tests().unwrap();
        p(&s, c, "reload");
        s.leave(c).unwrap();
        drop(s);
        assert!(f.mgr.close(&f.key(), "reopen").unwrap(), "control: closed");
        let (s, c) = f.open();
        p(&s, c, "reopen");
        // the switch goes one way: a doc on the standard engine switches to the native engine
        #[cfg(feature = "native")]
        if !native {
            let opts = SwitchOptions::new();
            drop(s);
            f.mgr
                .switch_to_native(Arc::new(MD), &f.key(), "own", &opts)
                .unwrap();
            let (s, c) = f.open();
            assert!(s.is_native_for_tests().unwrap(), "control");
            p(&s, c, "engine switch");
        }
        println!("TEXT-INDEX native={native} {seen:?}");
        let want = 13 + usize::from(cfg!(feature = "native") && !native);
        assert_eq!(seen.len(), want, "control: every path probed");
    }
    // the canary (a Yrs doc's): a session text that isn't the doc's is replaced by the doc's
    let f = Fx::new("canary", false, "one\ntwo\nthree\n", 1);
    let (s, c) = f.open();
    edit(&s, c, 0, 0, "x");
    // as long as the doc's, its lines elsewhere
    s.corrupt_session_text_for_tests(ROOT, "xone two three\n")
        .unwrap();
    let root = ROOT.to_owned();
    let hunks = vec![Hunk {
        start: 0,
        end: 0,
        insert: "y".into(),
    }];
    let refused = s.edit(c, vec![Edit::Text { root, hunks }], None);
    assert!(refused.is_err(), "control: the canary refused the edit");
    probe(&s, c, "the canary's text", &mut Vec::new());
}

fn agent(s: &Session) -> ConnId {
    let who = Participant::new("bot", "bot", "#654321", ParticipantKind::Agent, "cli");
    s.join(who, Stay::Held).unwrap().conn
}

/// An agent's edit saves a version first when it changes more than a share of the text's lines:
/// the same edits do as counting every line of the text says, on both sides of the limit, with a
/// final line break and without. `MPC_BETA_PLANT=line-count-drops-the-last` (the line after the
/// last break left out) fails at the version.
#[test]
fn an_agents_edit_saves_a_version_first_at_the_same_size() {
    let percent = Config::default().agent_version_percent;
    for &native in engines() {
        let mut cuts = [0, 0];
        for (lines, end) in (14..34).flat_map(|n| [(n, "\n"), (n, "")]) {
            let file = vec!["a line"; lines].join("\n") + end;
            let f = Fx::new("version", native, &file, 0);
            let (s, person) = f.open();
            let bot = agent(&s);
            let saved = |s: &Session| {
                let all = s.versions(bot).unwrap();
                let first = |v: &&VersionInfo| v.reason == VersionReason::BeforeAgent;
                all.iter().filter(first).count()
            };
            // a change no version holds yet
            edit(&s, person, 0, 0, "x");
            let before = saved(&s);
            // two lines changed
            edit(&s, bot, 0, "xa line\na line".len(), "b\nb");
            let counted = position::line_count(&file);
            let want = usize::from(2 * 100 > counted * percent);
            assert_eq!(
                saved(&s) - before,
                want,
                "row: native={native}: two of {counted} lines, {percent}% the limit"
            );
            cuts[want] += 1;
        }
        assert!(
            cuts.iter().all(|n| *n >= 10),
            "control: both sides: {cuts:?}"
        );
    }
}

/// The versions saved before an agent's edit.
fn saved_first(s: &Session, c: ConnId) -> Vec<VersionInfo> {
    let all = s.versions(c).unwrap();
    let first = |v: &VersionInfo| v.reason == VersionReason::BeforeAgent;
    all.into_iter().filter(first).collect()
}

/// A character is no big change of a file that is one huge line: 100 edits of one character by an
/// agent save no version, and one that replaces a fifth of the line saves exactly one, of the text
/// before it. `MPC_BETA_PLANT=agent-version-by-lines-only` (one line of one is all of it) fails at
/// the first.
#[test]
fn an_agents_small_edits_of_one_huge_line_save_no_version() {
    for &native in engines() {
        let file = "{\"k\":1},".repeat(1_000_000 / 8);
        let f = Fx::new("one-line-version", native, &file, 0);
        let (s, person) = f.open();
        let bot = agent(&s);
        edit(&s, person, 9, 9, "x");
        for k in 0..100 {
            edit(&s, bot, 20 + k * 9_000, 20 + k * 9_000, "a");
        }
        let saved = saved_first(&s, bot);
        assert!(
            saved.is_empty(),
            "row: native={native}: {} versions, {} bytes, for 100 characters",
            saved.len(),
            saved.iter().map(|v| v.bytes).sum::<u64>()
        );
        let before = s.read(bot).unwrap().text_by_root[0].1.clone();
        let fifth = before.len() / 5;
        edit(&s, bot, fifth, 2 * fifth, &"y".repeat(fifth));
        let saved = saved_first(&s, bot);
        assert_eq!(saved.len(), 1, "row: native={native}: a fifth replaced");
        let kept = s.show(person, saved[0].id).unwrap();
        assert!(kept[0].1 == before, "row: native={native}: the text before");
    }
}

/// A few short lines changed by an agent in a page of 12 lines, one of them an embedded picture of
/// 500 KB, are over a tenth of the lines and next to nothing of the text: no version. The picture
/// line and a short one replaced are both: exactly one.
/// `MPC_BETA_PLANT=agent-version-by-lines-only` fails at the first.
#[test]
fn an_agents_small_edit_beside_one_huge_line_saves_no_version() {
    for &native in engines() {
        let picture = format!("<img src=\"{}\">\n", "A".repeat(500_000));
        let file = "<p>short</p>\n".repeat(6) + &picture + &"<p>short</p>\n".repeat(5);
        let f = Fx::new("picture-version", native, &file, 0);
        let (s, person) = f.open();
        let bot = agent(&s);
        edit(&s, person, 0, 0, "x");
        for k in 0..20 {
            // three lines, each edit another text
            let new = format!("<p>{k}</p>\n").repeat(3);
            let text = s.read(bot).unwrap().text_by_root[0].1.clone();
            let third = text.match_indices('\n').nth(2).expect("a line").0 + 1;
            edit(&s, bot, 0, third, &new);
        }
        let saved = saved_first(&s, bot).len();
        assert_eq!(
            saved, 0,
            "row: native={native}: three short lines, 20 times"
        );
        let text = s.read(bot).unwrap().text_by_root[0].1.clone();
        let at = text.find("<img").expect("the picture");
        edit(&s, bot, at, text.len() - 13 * 4, "<p>no picture</p>\n");
        let saved = saved_first(&s, bot).len();
        assert_eq!(saved, 1, "row: native={native}: the picture taken out");
    }
}

/// When an agent's edit saves a version first, on both sides of each limit, whether it writes,
/// takes out or replaces: over 20 lines; over 10% of the lines and of the bytes both; over half
/// of the bytes whatever the lines say.
/// `MPC_BETA_PLANT=agent-version-by-lines-only` (the bytes not asked) and
/// `agent-version-misses-most-of-it` (the half not asked) each fail at a text.
#[test]
fn an_agents_edit_saves_a_version_first_at_each_limit() {
    for &native in engines() {
        // lines of 100 bytes; what the edit takes out and writes, from the second byte on; the
        // lines it changes; whether a version is saved
        let mut seen = [0, 0];
        let mut row = |lines: usize, out: usize, write: &str, want: bool| {
            let file = format!("{}\n", "z".repeat(99)).repeat(lines);
            let f = Fx::new("version-limits", native, &file, 0);
            let (s, person) = f.open();
            let bot = agent(&s);
            // a change no version holds yet, of no length
            edit(&s, person, 0, 1, "x");
            edit(&s, bot, 1, 1 + out, write);
            assert_eq!(
                saved_first(&s, bot).len(),
                usize::from(want),
                "row: native={native}: {out} bytes out, {} in, of {lines} lines",
                write.len()
            );
            seen[usize::from(want)] += 1;
        };
        let w = |n: usize| "w".repeat(n);
        // 20 lines and 21, of 300: under a tenth
        for (n, want) in [(20, false), (21, true)] {
            row(300, n * 100 - 2, &vec!["w"; n].join("\n"), want);
        }
        // a tenth of the bytes, one line of few: over a tenth of the lines
        for lines in [1, 4, 8] {
            let tenth = lines * 10;
            row(lines, 0, &w(tenth), false);
            row(lines, 0, &w(tenth + 1), true);
            if tenth < 98 {
                row(lines, tenth, "", false);
                row(lines, tenth + 1, "", true);
                row(lines, tenth, &w(tenth), false);
                row(lines, tenth + 1, &w(1), true);
            }
        }
        // a tenth of the lines, each time over a tenth of the bytes: 2 lines of 21 as the kit
        // counts them (the empty one after the last break), and of 19
        row(20, 198, &format!("{}\n{}", w(120), w(120)), false);
        row(18, 198, &format!("{}\n{}", w(120), w(120)), true);
        // half of the bytes, in one line of many
        for lines in [12, 40] {
            let half = lines * 50;
            row(lines, 0, &w(half), false);
            row(lines, 0, &w(half + 1), true);
            row(lines, 50, &w(half + 1), true);
        }
        assert!(
            seen.iter().all(|n| *n >= 10),
            "control: both sides: {seen:?}"
        );
    }
}

/// A person's typed character, an agent's, and an agent's `replace --lines` of one line each read
/// as much of a 1M-character text as of a 10k one, one line of 1M characters too, on every engine,
/// and copy the text once: the
/// work of the call, counted in bytes by every walk of a text it can reach (`text_work!`), never
/// timed. The verb makes a whole new text, looks through it for carriage returns and compares it with
/// the live one: those two reads are apart.
/// `MPC_BETA_PLANT=counts-from-the-top` (every count read from the text's start, the index left
/// out) fails at the read.
#[test]
fn a_one_line_edit_reads_as_much_of_any_text() {
    use crate::differential::take_text_work;
    // what an index costs at most: a few places, each two blocks' reads
    const READ_MOST: u64 = 64 << 10;
    for &native in engines() {
        for how in [
            "a person types",
            "an agent types",
            "an agent replaces a line",
        ] {
            let mut at_size = Vec::new();
            for (one_line, chars) in [(false, 10_000usize), (false, 1_000_000), (true, 1_000_000)] {
                if one_line && how == "an agent replaces a line" {
                    continue; // the line is the whole text
                }
                let file: String = match one_line {
                    true => "{\"k\":1},".repeat(chars / 8),
                    false => (0..chars / 64)
                        .map(|i| format!("{i:08} {}\n", "x".repeat(54)))
                        .collect(),
                };
                let f = Fx::new(&format!("walk-{chars}-{one_line}"), native, &file, 0);
                let (s, person) = f.open();
                let bot = agent(&s);
                // the first edit after an open builds what later ones keep
                edit(&s, person, 9, 9, "a");
                let (mut most, mut copied, mut lines) = (0, 0, Vec::new());
                for k in 0..48u64 {
                    // all over the text, its first and last line among them
                    let line = (file.len() as u64 / 64 - 1) * k / 47;
                    let at = (line * 64 + 20) as usize;
                    let len = |s: &Session| s.text_index_for_tests(ROOT).unwrap().0.len() as u64;
                    let before = len(&s);
                    take_text_work();
                    match how {
                        "an agent replaces a line" => {
                            let nth = format!("{0},{0}", line + 1);
                            let argv = ["replace", "--lines", &nth].map(str::to_owned);
                            let new = format!("{}\n", "y".repeat(63));
                            s.run_tool(bot, ROOT, &argv, new.as_bytes()).unwrap();
                            lines.push(line as usize + 1);
                        }
                        _ => {
                            let who = if how == "an agent types" { bot } else { person };
                            lines.push(edit(&s, who, at, at, "a").changed[0].first);
                        }
                    }
                    let work = take_text_work();
                    let compared = match how {
                        "an agent replaces a line" => before + 2 * len(&s),
                        _ => 0,
                    };
                    assert!(
                        work.walked >= compared,
                        "control: the verb's own reads are counted"
                    );
                    most = most.max(work.walked - compared);
                    copied = copied.max(work.copied.saturating_sub(before));
                }
                assert!(
                    lines.len() == 48 && (one_line || lines.windows(2).all(|w| w[0] < w[1])),
                    "control: edited all over the text: {lines:?}"
                );
                let index = s.status().unwrap().text_index_bytes;
                println!(
                    "TEXT-WORK native={native} {how}: chars={} one_line={one_line} read_most={most} copied_past_one_text={copied} index_bytes={index}",
                    file.len()
                );
                assert!(most > 0, "control: the reads are counted");
                assert!(
                    index > 0 && index * 100 <= file.len() as u64,
                    "row: the index is counted, at most 1% of the text: {index} bytes"
                );
                assert!(
                    most <= READ_MOST,
                    "row: native={native}, {how}, {chars} characters: read {most} bytes of text"
                );
                assert!(
                    copied <= 4_096,
                    "row: native={native}, {how}, {chars} characters: {copied} bytes copied past \
                     one text"
                );
                at_size.push(most);
            }
            for most in &at_size {
                assert!(
                    *most <= at_size[0] + (16 << 10),
                    "row: native={native}, {how}: an edit of a large text read {most} bytes, of the \
                     small one {}",
                    at_size[0]
                );
            }
        }
    }
}

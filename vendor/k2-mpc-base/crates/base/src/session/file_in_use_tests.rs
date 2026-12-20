//! A file another program has open and shares with nobody, as Windows allows (a virus scanner, a
//! backup): an open and its first read wait for it a moment and try again, and past that the
//! refusal is [`SessionError::FileInUse`], in plain words. What runs under a session's lock never
//! waits; a write-back stays due and the next tick writes it. The rows make the system's own errors
//! at the kit's reads and writes (`disk::hook::fail`), so they run everywhere; the `on_windows`
//! rows hold the file for real. Plants (`MPC_BETA_PLANT`), each caught at its row's assert:
//! `open-never-waits`, `read-goes-on-after-a-wait` (from where the last read stood),
//! `in-use-said-raw` (the system's error, as it was).

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::disk::hook::{self, Use};
use super::*;
use crate::blob::{BlobConfig, BlobStore};
use crate::store::{DocKey, DocStore};

/// The clock, and what each `DiskError` event said.
struct H(AtomicU64, Mutex<Vec<String>>);

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
    fn on_event(&self, e: &AuditEvent) {
        if let AuditEvent::DiskError { error, .. } = e {
            self.1.lock().unwrap().push(error.clone());
        }
    }
}

const MD: TextFilePack = TextFilePack::new("markdown", 1 << 20);
const CONTENT: &[u8] = b"one\ntwo\n";
/// What people are shown, word for word.
const WORDS: &str = "Another program is using this file right now. Try again in a moment.";
/// What Windows says: the file shared with nobody, and the part read locked.
const SHARING: i32 = 32;
const LOCKED: i32 = 33;

struct Fx {
    dir: PathBuf,
    ws: PathBuf,
    path: PathBuf,
    host: Arc<H>,
    store: Arc<DocStore>,
    mgr: SessionManager,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = self.mgr.release();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn key() -> DocKey {
    DocKey {
        space: "ws".into(),
        path: "a.md".into(),
    }
}

fn fx(tag: &str) -> Fx {
    let name = format!("k2mb-file-in-use-{tag}-{}", std::process::id());
    let dir = std::env::temp_dir().join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ws")).unwrap();
    let ws = fs::canonicalize(dir.join("ws")).unwrap();
    let path = ws.join("a.md");
    fs::write(&path, CONTENT).unwrap();
    let host = Arc::new(H(AtomicU64::new(1_000_000), Mutex::default()));
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let h = host.clone();
    let blobs = BlobStore::open(
        store.clone(),
        dir.join("blobs"),
        BlobConfig::default(),
        Arc::new(move || h.now_ms()),
    )
    .unwrap();
    let mgr = SessionManager::new(store.clone(), host.clone(), Config::default());
    let _ = hook::waited();
    Fx {
        dir,
        ws,
        path,
        host,
        store,
        mgr: mgr.with_blob_store(Arc::new(blobs)),
    }
}

/// An open doc, text or any file.
enum Doc {
    Text(Arc<Session>, ConnId),
    Any(Arc<BlobSession>, ConnId),
}

/// Text, then any file.
const WAYS: [bool; 2] = [true, false];

impl Fx {
    fn open(&self, text: bool) -> super::error::Result<Doc> {
        self.open_with(text, &OpenOptions::new())
    }

    fn open_with(&self, text: bool, opts: &OpenOptions) -> super::error::Result<Doc> {
        let p = Participant::new("ann", "Ann", "#123456", ParticipantKind::Person, "tab");
        Ok(match text {
            true => {
                let s =
                    self.mgr
                        .open_file_with(Arc::new(MD), &key(), &self.path, &self.ws, opts)?;
                let c = s.join(p, Stay::Held)?.conn;
                Doc::Text(s, c)
            }
            false => {
                let s = self.mgr.open_blob_file_with(
                    Arc::new(AnyFile),
                    &key(),
                    &self.path,
                    &self.ws,
                    opts,
                )?;
                let c = s.join(p, Stay::Held)?.conn;
                Doc::Any(s, c)
            }
        })
    }

    /// The tick's errors and whether it wrote the file, a minute on.
    fn tick(&self) -> (Vec<SessionError>, bool) {
        self.host.0.fetch_add(60_000, Ordering::SeqCst);
        let rep = self.mgr.tick().unwrap();
        let errors = rep.errors.into_iter().map(|(_, e)| e).collect();
        (errors, rep.written.contains(&key()))
    }
}

impl Doc {
    fn bytes(&self) -> Vec<u8> {
        match self {
            Doc::Text(s, c) => s.read(*c).unwrap().bytes,
            Doc::Any(s, c) => {
                let mut b = Vec::new();
                let mut r = s.read(*c).unwrap().reader;
                std::io::Read::read_to_end(&mut r, &mut b).unwrap();
                b
            }
        }
    }

    fn versions(&self) -> usize {
        match self {
            Doc::Text(s, c) => s.versions(*c).unwrap().len(),
            Doc::Any(s, c) => s.versions(*c).unwrap().len(),
        }
    }

    fn edit(&self) {
        match self {
            Doc::Text(s, c) => {
                s.replace_text(*c, TextFilePack::ROOT, "mine\n").unwrap();
            }
            Doc::Any(s, c) => {
                let v = s.status().unwrap().version;
                s.write_bytes(*c, b"mine\n", v).unwrap();
            }
        }
    }

    fn flush(&self) -> super::error::Result<()> {
        match self {
            Doc::Text(s, c) => s.flush(*c).map(|_| ()),
            Doc::Any(s, c) => s.flush(*c).map(|_| ()),
        }
    }

    fn look(&self) -> super::error::Result<DiskCheck> {
        match self {
            Doc::Text(s, _) => s.file_changed(),
            Doc::Any(s, _) => s.file_changed(),
        }
    }

    fn dirty(&self) -> bool {
        let disk = match self {
            Doc::Text(s, _) => s.status().unwrap().disk,
            Doc::Any(s, _) => s.status().unwrap().disk,
        };
        matches!(disk, Some(DiskState::Dirty { .. }))
    }
}

/// The refusal for a file in use: its variant, its sentence, its id and its exit.
fn assert_in_use(e: &SessionError, what: &str) {
    let r = e.report();
    assert_eq!(
        (e.to_string().as_str(), r.id(), r.exit()),
        (WORDS, "MPC-E419", 1),
        "row: {what}: in plain words"
    );
}

/// A file that is free after a moment opens, and its first read gets every byte of it: one refused
/// part of the way starts again.
#[test]
fn an_open_waits_a_moment_for_a_file_in_use() {
    for text in WAYS {
        for (what, at, after, code) in [
            ("the open", Use::Read, 0, SHARING),
            ("its first read", Use::Bytes, 0, LOCKED),
            ("its read's end", Use::Bytes, 1, LOCKED),
        ] {
            let f = fx("wait");
            hook::fail(at, after, 2, code);
            let d = f.open(text);
            let (left, waited) = (hook::failures_left(), hook::waited());
            eprintln!("in use at {what} (text {text}): waited {waited:?} ms");
            let d = d.unwrap_or_else(|e| panic!("row: {what}: it opens: {e}"));
            assert_eq!(left, 0, "control: {what} was refused twice");
            assert_eq!(waited, [10, 30], "row: {what}: a wait for each");
            assert_eq!(d.bytes(), CONTENT, "row: {what}: the whole file is read");
            // (a part of it would be put right by the open's own look, as somebody's save)
            assert_eq!(
                d.versions(),
                1,
                "row: {what}: at once, with no save besides"
            );
        }
    }
}

/// Let go while an open waits, the file opens at the next try: no wait is left to sit out.
#[test]
fn a_file_let_go_during_a_wait_opens_at_the_next_try() {
    for text in WAYS {
        let f = fx("let-go");
        hook::fail(Use::Read, 0, u32::MAX, SHARING);
        hook::at_a_wait(|| {
            let _ = hook::failures_left();
        });
        let d = f.open(text).map_err(|e| format!("row: it opens: {e}"));
        assert_eq!(hook::waited(), [10], "row: one wait");
        assert_eq!(d.unwrap().bytes(), CONTENT);
    }
}

/// A file that stays in use is refused after 200 ms, in plain words; nothing was made, and it opens
/// once it is free.
#[test]
fn a_file_that_stays_in_use_is_refused_in_plain_words() {
    for text in WAYS {
        for (what, at, code) in [
            ("the open", Use::Read, SHARING),
            ("its first read", Use::Bytes, LOCKED),
        ] {
            let f = fx("stays");
            hook::fail(at, 0, u32::MAX, code);
            let e = f.open(text).map(|_| ()).unwrap_err();
            let _ = hook::failures_left();
            let waited = hook::waited();
            eprintln!("in use for good at {what} (text {text}): {e} (waited {waited:?} ms)");
            assert_in_use(&e, what);
            assert_eq!(waited, [10, 30, 60, 100], "row: {what}: 200 ms, no more");
            assert!(f.store.find(&key()).unwrap().is_none(), "nothing was made");
            assert_eq!(f.open(text).unwrap().bytes(), CONTENT, "row: free again");
        }
    }
}

/// A call that opens many files doesn't wait for each: the ones in use are refused at once.
#[test]
fn a_call_over_many_files_waits_for_none() {
    for text in WAYS {
        let f = fx("many");
        hook::fail(Use::Read, 0, 1, SHARING);
        let opts = OpenOptions::new().no_wait();
        let e = f.open_with(text, &opts).map(|_| ()).unwrap_err();
        assert_eq!(hook::failures_left(), 0, "control: the open was refused");
        assert_in_use(&e, "among many");
        assert_eq!(hook::waited(), [0u64; 0], "row: no wait");
        // and only there
        hook::fail(Use::Read, 0, 1, SHARING);
        f.open(text).unwrap();
        assert_eq!(hook::waited(), [10], "row: an open by itself waits");
    }
}

/// Any other failure is said at once, as the system says it.
#[test]
fn another_error_waits_for_nothing() {
    for text in WAYS {
        let f = fx("other");
        hook::fail(Use::Read, 0, 1, 5);
        let e = f.open(text).map(|_| ()).unwrap_err();
        assert_eq!(hook::failures_left(), 0, "control: the open failed");
        assert!(
            matches!(&e, SessionError::Disk(m) if m.contains("(os error 5)")),
            "row: the system's own error: {e:?}"
        );
        assert_eq!(hook::waited(), [0u64; 0], "row: no wait");
    }
}

/// A save refused for a file in use: the file is as it was, the doc keeps the change and says it is
/// unwritten, and the next tick writes it. No call waits, the session's lock is held.
#[test]
fn a_write_back_of_a_file_in_use_is_made_at_the_next_tick() {
    for text in WAYS {
        let f = fx("write");
        let d = f.open(text).unwrap();
        hook::fail(Use::Write, 0, u32::MAX, SHARING);
        // (an any-file write tries the file at once, and keeps the version when that is refused)
        d.edit();
        assert_in_use(&d.flush().unwrap_err(), "the save");
        let (errors, wrote) = f.tick();
        assert!(!errors.is_empty() && !wrote, "control: the tick tried too");
        for e in &errors {
            assert_in_use(e, "the tick");
        }
        let _ = hook::failures_left();
        let said = std::mem::take(&mut *f.host.1.lock().unwrap());
        eprintln!("a save refused (text {text}): {said:?}");
        assert!(
            said.iter().all(|s| *s == format!("a.md: {WORDS}")),
            "row: the host is told the file and the sentence: {said:?}"
        );
        assert_eq!(fs::read(&f.path).unwrap(), CONTENT, "the file is as it was");
        assert!(d.dirty(), "row: the change is still to be written");
        let (errors, wrote) = f.tick();
        assert!(errors.is_empty() && wrote, "row: the next tick: {errors:?}");
        assert_eq!(fs::read(&f.path).unwrap(), b"mine\n", "row: it is written");
        assert!(!d.dirty(), "row: nothing is left to write");
        assert_eq!(hook::waited(), [0u64; 0], "row: no wait under the lock");
    }
}

/// A look at an open doc's file in use: refused at once, and the next look takes the save in.
#[test]
fn a_look_at_a_file_in_use_takes_the_save_in_next_time() {
    for text in WAYS {
        for at in [Use::Read, Use::Bytes] {
            let f = fx("look");
            let d = f.open(text).unwrap();
            fs::write(&f.path, b"one\ntwo\nsaved outside\n").unwrap();
            hook::fail(at, 0, 1, SHARING);
            let e = d.look().unwrap_err();
            assert_eq!(hook::failures_left(), 0, "control: the look was refused");
            assert_in_use(&e, "the look");
            assert_eq!(hook::waited(), [0u64; 0], "row: no wait under the lock");
            assert_eq!(d.bytes(), CONTENT, "control: not taken in yet");
            let next = d.look().unwrap();
            assert!(
                matches!(next, DiskCheck::Ingested { .. }),
                "row: the next look: {next:?}"
            );
            assert_eq!(d.bytes(), b"one\ntwo\nsaved outside\n");
        }
    }
}

/// The same with the file held by a handle, as another program holds it.
#[cfg(windows)]
mod on_windows {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    /// The file at `p`, open and shared as `share` says (1: others may read, 0: nobody).
    fn hold(p: &std::path::Path, share: u32) -> fs::File {
        fs::File::options()
            .read(true)
            .share_mode(share)
            .open(p)
            .unwrap()
    }

    #[test]
    fn a_held_file_opens_once_it_is_let_go() {
        for text in WAYS {
            let f = fx("held");
            let held = hold(&f.path, 0);
            let e = f.open(text).map(|_| ()).unwrap_err();
            assert_in_use(&e, "held");
            assert_eq!(hook::waited(), [10, 30, 60, 100]);
            hook::at_a_wait(move || drop(held));
            assert_eq!(f.open(text).unwrap().bytes(), CONTENT);
            assert_eq!(hook::waited(), [10], "row: one wait, then it is free");
        }
    }

    /// Others may read the file, not replace it: the save's rename is refused with the error that
    /// also says "no permission".
    #[test]
    fn a_save_over_a_held_file_is_made_once_it_is_let_go() {
        for text in WAYS {
            let f = fx("held-save");
            let d = f.open(text).unwrap();
            let held = hold(&f.path, 1);
            d.edit();
            let refused = d.flush();
            let said = std::mem::take(&mut *f.host.1.lock().unwrap());
            eprintln!("a save over a held file (text {text}): {refused:?}, {said:?}");
            assert!(!said.is_empty(), "control: the save was refused");
            assert!(
                said.iter().all(|s| *s == format!("a.md: {WORDS}")),
                "row: the file is in use, not forbidden: {said:?}"
            );
            assert!(d.dirty(), "row: the change is still to be written");
            drop(held);
            let (errors, _) = f.tick();
            assert!(errors.is_empty(), "row: the next tick: {errors:?}");
            assert_eq!(fs::read(&f.path).unwrap(), b"mine\n", "row: it is written");
        }
    }

    /// A read-only file nobody has open is no file in use.
    #[test]
    fn a_save_without_permission_keeps_the_systems_error() {
        let f = fx("read-only");
        let d = f.open(true).unwrap();
        let mut p = fs::metadata(&f.path).unwrap().permissions();
        p.set_readonly(true);
        fs::set_permissions(&f.path, p.clone()).unwrap();
        d.edit();
        let r = d.flush();
        let said = std::mem::take(&mut *f.host.1.lock().unwrap());
        eprintln!("a save over a read-only file: {r:?}, {said:?}");
        assert!(
            said.iter().all(|s| !s.contains(WORDS)),
            "row: never \"in use\" on a guess: {said:?}"
        );
        #[allow(clippy::permissions_set_readonly_false)]
        p.set_readonly(false);
        let _ = fs::set_permissions(&f.path, p);
    }
}

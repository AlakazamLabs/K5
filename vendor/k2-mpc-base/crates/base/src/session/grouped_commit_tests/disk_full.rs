//! A write that fails at the disk, at either durability (v0.29.1). Before it, only a grouped
//! store recorded a commit that failed at the disk and reopened itself at the next tick; at
//! `Immediate` (the default, a host's "save every change immediately") the store library refused
//! every later write on that open of the file, and nothing reopened it until the process
//! restarted.
//!
//! - `an_immediate_store_reopens_after_its_file_could_not_grow` and the same at grouped,
//!   `a_grouped_store_reopens_after_its_file_could_not_grow` (Unix): a child process (this test
//!   binary run again) whose file size limit is the store file's length (`RLIMIT_FSIZE`, with
//!   `SIGXFSZ` ignored, so no root is needed: a disk that is full for this file) appends to a doc
//!   until an edit is refused. That edit is refused by name with the disk's error (`MPC-E501`);
//!   the failure is recorded, so every read and write is refused `MPC-E526` and nothing of the
//!   refused edit is read back; once the limit is lifted, the tick reopens the store once and
//!   reloads every doc, each holding what the store holds (at `Immediate`, every acknowledged
//!   edit), and the next write is stored. The parent then opens the store file afresh and finds
//!   exactly that. The store library grows its file at a page it can't place, in the write's body
//!   or at its commit, whichever comes first; the child says which (`WHERE`, as the store noted
//!   it). Kits before v0.29.1 recorded neither at `Immediate`, and grouped only the commit.
//! - `an_immediate_sync_failure_reloads_every_live_doc` (every OS): the same at its commit, where
//!   a full disk meets it, on the test storage layer (`store/power_loss.rs`) whose next sync
//!   fails.
//!
//! Plants (`MPC_BETA_PLANT`), one per run: `immediate-failure-not-recorded` (the failure recorded
//! for a grouped store alone, as before v0.29.1) caught at the `Immediate` rows' "the failure is
//! recorded" assert; `failed-commit-not-reopened` (the tick leaves the store as the failure left
//! it) caught at every row's "one background reopen" assert.
//!
//! On Windows there is no file size limit a process can set itself: the same row there needs a
//! volume that fills (a small virtual disk mounted for the run, or a disk quota for the user, each
//! of which takes an administrator), so these two rows are Unix-only. The store's path past the
//! error is the same on every OS (the store library turns any failed write into the same error),
//! and the sync row runs everywhere.

use super::*;
use crate::store::power_loss::PowerLoss;

/// The child's folder, when this run is the child.
#[cfg(unix)]
const CHILD: &str = "K2MB_DISK_FULL_CHILD";

/// The rows' pack: a doc may grow past the store file's free pages.
#[cfg(unix)]
const BIG: TextFilePack = TextFilePack::new("markdown", 64 << 20);

/// The length of a big line, its line break included.
#[cfg(unix)]
const LINE: usize = 16 << 10;

/// Big line `i`, without its line break (appended by [`try_append`]).
#[cfg(unix)]
fn big(i: usize) -> String {
    format!("b{i:05}{}", "x".repeat(LINE - 7))
}

#[cfg(unix)]
fn settings(arm: &str) -> StoreSettings {
    match arm {
        "immediate" => StoreSettings::DEFAULT,
        _ => grouped_as(1024, 100),
    }
}

/// Doc `j`'s text after the changes every row makes before the limit: `start`, then changes
/// `j` and `j + n` ([`change`]).
#[cfg(unix)]
fn before_limit(j: usize, n: usize) -> String {
    format!("start\nc{j}\nc{}\n", j + n)
}

/// The process's file size limit: `Some(bytes)`, or back to the hard limit (`None`). `SIGXFSZ`
/// is ignored, so a write or a growth past the limit fails with `EFBIG` instead of ending the
/// process. Only the soft limit moves, so no privilege is needed either way.
#[cfg(unix)]
#[allow(unsafe_code)] // signal, getrlimit and setrlimit; see their SAFETY notes
fn file_size_limit(bytes: Option<u64>) {
    // SAFETY: SIG_IGN is a valid disposition for SIGXFSZ, and nothing in this process handles it.
    let was = unsafe { libc::signal(libc::SIGXFSZ, libc::SIG_IGN) };
    assert_ne!(was, libc::SIG_ERR, "control: SIGXFSZ ignored");
    let mut lim = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `lim` is a valid rlimit for the call to fill.
    let got = unsafe { libc::getrlimit(libc::RLIMIT_FSIZE, &mut lim) };
    let os = std::io::Error::last_os_error();
    assert_eq!(got, 0, "control: getrlimit: {os}");
    lim.rlim_cur = match bytes {
        Some(b) => b.min(lim.rlim_max),
        None => lim.rlim_max,
    };
    // SAFETY: `lim` is a valid rlimit, its soft limit at most its hard one.
    let set = unsafe { libc::setrlimit(libc::RLIMIT_FSIZE, &lim) };
    let os = std::io::Error::last_os_error();
    assert_eq!(set, 0, "control: setrlimit to {bytes:?}: {os}");
}

/// Each doc of [`docs`], holding `start\n`, made with [`BIG`] and joined by Ann.
#[cfg(unix)]
fn make_big_docs(m: &SessionManager, store: &DocStore) -> Vec<(Arc<Session>, ConnId)> {
    let out = docs()
        .into_iter()
        .map(|(k, opts)| {
            let s = m
                .open_with(Arc::new(BIG), &k, Some(b"start\n"), &opts)
                .unwrap();
            (s.clone(), ann(&s))
        })
        .collect();
    store.flush().unwrap();
    out
}

fn ann(s: &Session) -> ConnId {
    s.join(
        Participant::new("ann", "Ann", "#123456", ParticipantKind::Person, "tab"),
        Stay::Held,
    )
    .unwrap()
    .conn
}

fn id(r: &std::result::Result<impl std::fmt::Debug, SessionError>) -> Option<&'static str> {
    r.as_ref().err().map(|e| e.report().id())
}

/// Where the refused write met the failure at the disk, as the store noted it on this thread:
/// `begin`, `body` or `commit` (a store that notes only its begin and its commit: the body when
/// neither is noted).
fn failed_where() -> &'static str {
    crate::store::disk_failed_at_for_tests()
        .first()
        .copied()
        .unwrap_or("body (neither its begin nor its commit)")
}

fn count(h: &H, f: impl Fn(&AuditEvent) -> bool) -> usize {
    h.events.lock().unwrap().iter().filter(|e| f(e)).count()
}

/// The child: the store at `arm`'s durability in folder `d`, its file's growth refused, then
/// allowed again (module docs). Says on stdout how many big lines doc 0 keeps.
#[cfg(unix)]
fn child(arm: &str, d: &Path) {
    let h = host(1_000_000);
    let path = d.join("docs.redb");
    let store = Arc::new(DocStore::open_with(&path, settings(arm)).unwrap());
    let m = manager(&store, &h);
    let sessions = make_big_docs(&m, &store);
    let n = sessions.len();
    for i in 0..2 * n as u64 {
        change(&sessions, i);
    }
    m.flush().unwrap();
    // the store file can't grow from here: a disk full for it
    let len = std::fs::metadata(&path).unwrap().len();
    file_size_limit(Some(len));
    let (s0, c0) = &sessions[0];
    let tries = 64 + 4 * (len as usize / LINE);
    let (mut acked, mut durable) = (0, 0);
    let mut refused = None;
    for i in 0..tries {
        match try_append(s0, *c0, &big(i)) {
            Ok(r) => {
                acked += 1;
                if r.durable {
                    durable = acked;
                }
            }
            Err(e) => {
                refused = Some(e);
                break;
            }
        }
    }
    let Some(refused) = refused else {
        panic!("control ({arm}): an edit met the limit of {len} bytes within {tries} edits");
    };
    let at = failed_where();
    println!("DISK-FULL-CHILD ACKED {acked} DURABLE {durable} AT {len} WHERE {at}: {refused}");
    if arm == "immediate" {
        assert_eq!(
            durable, acked,
            "control (immediate): every acknowledged edit was durable"
        );
    }
    assert_eq!(
        (refused.report().id(), refused.report().exit()),
        ("MPC-E501", 6),
        "row ({arm}): the edit the disk refused is refused by name, with the disk's error: \
         {refused}"
    );
    // nothing reads the doc while it may hold the refused edit: every read waits for the reopen
    let read = s0.read(*c0).map(|r| r.text_by_root[0].1.len());
    assert!(
        store.rollback_pending() && id(&read) == Some("MPC-E526"),
        "row ({arm}): the failure is recorded: the store waits to be reopened ({}), and a read of \
         the doc is refused MPC-E526 (exit 1, retry), never its text with the refused edit: \
         {read:?}",
        store.rollback_pending()
    );
    for (j, (s, c)) in sessions.iter().enumerate() {
        let again = try_append(s, *c, "typed meanwhile");
        assert_eq!(
            id(&again),
            Some("MPC-E526"),
            "row ({arm}): doc {j}: a later edit is refused by name until the reopen, never \
             written on the store the disk refused: {again:?}"
        );
    }
    // the disk has room again
    file_size_limit(None);
    h.events.lock().unwrap().clear();
    let ticked = m.tick();
    let reopened = count(&h, |e| matches!(e, AuditEvent::StoreRolledBack { .. }));
    assert_eq!(
        reopened, 1,
        "row ({arm}): one background reopen at the tick ({ticked:?})"
    );
    assert!(
        ticked.is_ok(),
        "row ({arm}): the tick reloads every doc: {ticked:?}"
    );
    m.tick().unwrap();
    assert_eq!(
        count(&h, |e| matches!(e, AuditEvent::StoreRolledBack { .. })),
        1,
        "row ({arm}): one background reopen, not one a tick"
    );
    let mut kept = 0;
    for (j, (s, c)) in sessions.iter().enumerate() {
        let key = s.key().unwrap();
        assert_eq!(
            count(
                &h,
                |e| matches!(e, AuditEvent::RolledBack { key: k, .. } if *k == key)
            ),
            1,
            "row ({arm}): doc {j} reloaded once"
        );
        assert!(
            s.read(*c).is_err(),
            "row ({arm}): doc {j}'s connection left with the reload"
        );
        let c = ann(s);
        let text = s.read(c).unwrap().text_by_root[0].1.clone();
        let base = before_limit(j, n);
        let Some(rest) = text.strip_prefix(&base) else {
            let head = &text[..text.len().min(80)];
            panic!("row ({arm}): doc {j} keeps its durable changes: {head:?}");
        };
        if j == 0 {
            kept = rest.len() / LINE;
            let whole: String = (0..kept).map(|i| format!("{}\n", big(i))).collect();
            assert!(
                rest == whole && kept <= acked && kept >= durable,
                "row ({arm}): doc 0 holds whole big lines only, {kept} of {acked} acknowledged \
                 ({durable} durable), and not the refused one ({} bytes past its durable text)",
                rest.len()
            );
            if arm == "immediate" {
                assert_eq!(
                    kept, acked,
                    "row (immediate): every acknowledged edit is kept"
                );
            }
        } else {
            assert!(
                rest.is_empty(),
                "row ({arm}): doc {j} holds its durable changes only"
            );
        }
        let after = try_append(s, c, &format!("after{j}"));
        assert!(
            matches!(&after, Ok(r) if r.durable || arm != "immediate"),
            "row ({arm}): doc {j}: the first write after the reopen is stored: {after:?}"
        );
    }
    m.flush().unwrap();
    m.release().unwrap();
    drop(sessions);
    drop(m);
    drop(store);
    println!("DISK-FULL-CHILD KEPT {kept}");
    println!("DISK-FULL-CHILD RAN");
}

/// Row `row` at `arm`'s durability (module docs): the child runs the store; the parent then opens
/// the store file afresh.
#[cfg(unix)]
fn disk_full_row(arm: &str, row: &str) {
    if let Ok(d) = std::env::var(CHILD) {
        child(arm, Path::new(&d));
        return;
    }
    let d = dir("disk-full");
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            format!("session::grouped_commit_tests::disk_full::{row}").as_str(),
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, &d)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    let err = String::from_utf8_lossy(&out.stderr);
    println!("{said}");
    // the child's own failure first, its message as it said it (a row's or a control's)
    let failure = err
        .lines()
        .find(|l| l.starts_with("row (") || l.starts_with("control"));
    let failure = failure.unwrap_or("row: the child's run failed");
    let status = out.status;
    assert!(
        status.success(),
        "{failure} (in the child, {status}); its stderr:\n{err}"
    );
    assert!(
        said.contains("DISK-FULL-CHILD RAN"),
        "control ({arm}): the child ran the row to its end: {said}"
    );
    let kept: usize = said
        .lines()
        .find_map(|l| l.strip_prefix("DISK-FULL-CHILD KEPT "))
        .and_then(|k| k.trim().parse().ok())
        .expect("control: the child says what doc 0 kept");
    let store = Arc::new(DocStore::open_with(d.join("docs.redb"), settings(arm)).unwrap());
    let h = host(1_000_000);
    let m = manager(&store, &h);
    let n = docs().len();
    for (j, (k, _)) in docs().into_iter().enumerate() {
        let s = m
            .open(Arc::new(BIG), &k, None)
            .unwrap_or_else(|e| panic!("row ({arm}): doc {j} opens afresh: {e}"));
        let c = ann(&s);
        let mut want = before_limit(j, n);
        if j == 0 {
            want.extend((0..kept).map(|i| format!("{}\n", big(i))));
        }
        want.push_str(&format!("after{j}\n"));
        let text = s.read(c).unwrap().text_by_root[0].1.clone();
        let (got, wanted) = (text.len(), want.len());
        assert!(
            text == want,
            "row ({arm}): doc {j} opened afresh holds every durable change and the write after \
             the reopen, nothing half-written ({got} bytes, {wanted} wanted)"
        );
    }
    m.release().unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

/// `Immediate`: a growth of the store file refused (module docs).
#[cfg(unix)]
#[test]
fn an_immediate_store_reopens_after_its_file_could_not_grow() {
    disk_full_row(
        "immediate",
        "an_immediate_store_reopens_after_its_file_could_not_grow",
    );
}

/// Grouped, the control: a growth of the store file refused (module docs).
#[cfg(unix)]
#[test]
fn a_grouped_store_reopens_after_its_file_could_not_grow() {
    disk_full_row(
        "grouped",
        "a_grouped_store_reopens_after_its_file_could_not_grow",
    );
}

/// `Immediate`, a sync that fails at an edit's commit (module docs): the edit is refused by name
/// with the disk's error; every read and write is refused `MPC-E526` until the tick, which
/// reopens the store once and reloads every doc with every acknowledged change and not the
/// refused one; the next edit is stored, and the store reopened from the disk's image holds it.
#[test]
fn an_immediate_sync_failure_reloads_every_live_doc() {
    let d = dir("immediate-sync");
    let layer = PowerLoss::default();
    let h = host(1_000_000);
    let settings = StoreSettings::DEFAULT;
    let store = Arc::new(
        DocStore::open_on_backend_for_tests(layer.clone(), d.join("docs.redb"), settings).unwrap(),
    );
    let m = manager(&store, &h);
    let sessions = make_docs(&m, &store);
    let n = sessions.len() as u64;
    for i in 0..2 * n {
        assert!(
            change(&sessions, i).durable,
            "control: change {i} is durable when it returns"
        );
    }
    layer.fail_next_sync();
    let failed = change_r(&sessions, 2 * n);
    println!("DISK-FULL-SYNC WHERE {}: {failed:?}", failed_where());
    let by_name = id(&failed) == Some("MPC-E501");
    let the_disks = matches!(&failed, Err(e) if e.to_string().contains("planted sync failure"));
    assert!(
        by_name && the_disks,
        "row: the edit whose commit failed at the disk is refused by name, with the disk's \
         error: {failed:?}"
    );
    for (j, (s, c)) in sessions.iter().enumerate() {
        let read = s.read(*c).map(|r| r.version);
        assert!(
            store.rollback_pending() && id(&read) == Some("MPC-E526"),
            "row: doc {j}: the failure is recorded: the store waits to be reopened ({}), and a \
             read is refused MPC-E526: {read:?}",
            store.rollback_pending()
        );
    }
    let again = change_r(&sessions, 2 * n + 1);
    assert_eq!(
        id(&again),
        Some("MPC-E526"),
        "row: a later edit is refused by name until the reopen: {again:?}"
    );
    h.events.lock().unwrap().clear();
    let ticked = m.tick();
    assert_eq!(
        count(&h, |e| matches!(e, AuditEvent::StoreRolledBack { .. })),
        1,
        "row: one background reopen at the tick ({ticked:?})"
    );
    assert!(
        ticked.is_ok(),
        "row: the tick reloads every doc: {ticked:?}"
    );
    for (j, (s, c)) in sessions.iter().enumerate() {
        assert!(s.read(*c).is_err(), "row: doc {j}'s connection left");
        let c = ann(s);
        let j = j as u64;
        assert_eq!(
            s.read(c).unwrap().text_by_root[0].1,
            format!("start\nc{j}\nc{}\n", j + n),
            "row: doc {j} holds every acknowledged change, not the refused one"
        );
        let r = try_append(s, c, &format!("after{j}"));
        assert!(
            r.as_ref().is_ok_and(|r| r.durable),
            "row: doc {j}: the first write after the reopen is stored: {r:?}"
        );
    }
    m.release().unwrap();
    drop(sessions);
    drop(m);
    let image = layer.lose_power(0, true);
    drop(store);
    let store = Arc::new(
        DocStore::open_on_backend_for_tests(
            PowerLoss::from_image(image),
            d.join("docs.redb"),
            settings,
        )
        .unwrap(),
    );
    let m = manager(&store, &h);
    for (j, (k, _)) in docs().into_iter().enumerate() {
        let s = m.open(Arc::new(MD), &k, None).unwrap();
        let c = ann(&s);
        let j = j as u64;
        assert_eq!(
            s.read(c).unwrap().text_by_root[0].1,
            format!("start\nc{j}\nc{}\nafter{j}\n", j + n),
            "row: doc {j} reopened from the disk holds what was stored"
        );
    }
    m.release().unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

use std::sync::Arc;

use super::*;
use crate::confirm::KdfCost;
use crate::fsutil::TestDir;
use crate::keystore::fake::FakeKeyStore;
use crate::keystore::KeyStore;
use crate::*;

/// A vault in `t/<name>`.
fn vault(t: &TestDir, name: &str) -> LocalVault {
    let ks: Arc<dyn KeyStore> = Arc::new(FakeKeyStore::new());
    LocalVault::open(t.path().join(name), ks, OpenOptions { kdf: KdfCost::Floor }).expect("open")
}

fn put(v: &LocalVault, name: &str) {
    let r = PutRequest::new(Namespace::User, Scope::server(), name, Kind::Password);
    v.put(r, SecretBytes::from_slice(b"k2test-restore-copy"), &Actor::Owner).expect("put");
}

fn backup(t: &TestDir, name: &str, db: &LocalVault, log: Option<&[u8]>) -> PathBuf {
    let d = t.path().join(name);
    std::fs::create_dir_all(&d).expect("dir");
    std::fs::copy(db.dir().join(DB), d.join(DB)).expect("vault.db");
    if let Some(l) = log {
        std::fs::write(d.join(LOG), l).expect("log");
    }
    d
}

fn log_of(v: &LocalVault) -> Vec<u8> {
    std::fs::read(v.dir().join(LOG)).expect("the log")
}

/// The secrets [`gather`] finds in `from` and whether an end was left out,
/// or the code it refuses with.
fn count(t: &TestDir, from: &Path) -> std::result::Result<(i64, bool), &'static str> {
    let g = gather(from, &t.path().join("box")).map_err(|e| e.code)?;
    assert_eq!(std::fs::read_dir(g.dir()).expect("ls").count(), 1, "one file, nothing beside it");
    let n = Connection::open(g.file()).expect("open").query_row("SELECT COUNT(*) FROM secret WHERE namespace = 'user'", [], |r| r.get(0)).expect("count");
    Ok((n, g.left_out().is_some()))
}

fn sqlite(v: &LocalVault) -> Connection {
    Connection::open(v.dir().join(DB)).expect("open")
}

fn checkpoint(v: &LocalVault, kind: &str) {
    sqlite(v).query_row(&format!("PRAGMA wal_checkpoint({kind})"), [], |_| Ok(())).expect("checkpoint");
}

fn nothing_left(t: &TestDir) {
    assert_eq!(std::fs::read_dir(t.path().join("box")).expect("ls").count(), 0, "every copy is gone");
}

/// No log, an empty one, only its beginning, one with a change, and one
/// whose changes are all in vault.db already.
#[test]
fn a_backup_is_gathered_with_what_its_log_holds() {
    let t = TestDir::new("gather");
    let v = vault(&t, "a");
    put(&v, "ONE");
    put(&v, "TWO");
    v.checkpoint();
    assert_eq!(count(&t, &backup(&t, "none", &v, None)), Ok((2, false)));
    assert_eq!(count(&t, &backup(&t, "empty", &v, Some(b""))), Ok((2, false)));
    put(&v, "THREE");
    assert_eq!(count(&t, &backup(&t, "log", &v, Some(&log_of(&v)))), Ok((3, false)));
    assert_eq!(count(&t, &backup(&t, "beginning", &v, Some(&log_of(&v)[..32]))), Ok((2, false)), "a beginning and nothing behind it");
    checkpoint(&v, "PASSIVE");
    let log = log_of(&v);
    assert!(log.len() > 32, "the changes still stand in the log");
    assert_eq!(count(&t, &backup(&t, "bare", &v, None)), Ok((3, false)), "and in vault.db");
    assert_eq!(count(&t, &backup(&t, "both", &v, Some(&log))), Ok((3, false)));
    nothing_left(&t);
}

/// SQLite starts a log again from its beginning and leaves the earlier
/// round's frames behind the new ones.
#[test]
fn a_log_with_an_earlier_rounds_frames_behind_is_whole() {
    let t = TestDir::new("gather-rounds");
    let v = vault(&t, "a");
    for n in 0..6 {
        put(&v, &format!("MORE_{n}"));
    }
    let round = log_of(&v)[16..24].to_vec();
    checkpoint(&v, "RESTART");
    put(&v, "LAST");
    let log = log_of(&v);
    let page = page_size(&v.dir().join(DB)).expect("page");
    let last = &log[log.len() - page - 24..];
    assert!(log[16..24] != round[..] && last[8..16] == round[..], "its end is the earlier round's");
    assert_eq!(count(&t, &backup(&t, "rounds", &v, Some(&log))), Ok((7, false)));
}

/// A copy made in the middle of a change, also cut inside a frame, and one
/// with a change behind that was taken back: up to the last whole change,
/// and it says that an end was left out.
#[test]
fn a_log_that_ends_in_the_middle_of_a_change_counts_up_to_the_last_whole_one() {
    let t = TestDir::new("gather-middle");
    let v = vault(&t, "a");
    put(&v, "ONE");
    v.checkpoint();
    put(&v, "TWO");
    let whole = log_of(&v).len();
    let other = sqlite(&v);
    other.execute_batch("PRAGMA cache_size = 1; BEGIN IMMEDIATE; CREATE TABLE big (b BLOB); WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 200) INSERT INTO big SELECT randomblob(3000) FROM n;").expect("a long change");
    let log = log_of(&v);
    let page = page_size(&v.dir().join(DB)).expect("page");
    assert!(log.len() > whole + 20 * (page + 24), "frames of the open change are in the log: {whole} then {}", log.len());
    assert_eq!(count(&t, &backup(&t, "open", &v, Some(&log))), Ok((2, true)));
    for (n, cut) in [whole + 8, whole + 20, whole + page + 24 + 500].into_iter().enumerate() {
        assert_eq!(count(&t, &backup(&t, &format!("cut-{n}"), &v, Some(&log[..cut]))), Ok((2, true)), "cut {cut} bytes in");
    }
    other.execute_batch("ROLLBACK").expect("taken back");
    drop(other);
    put(&v, "THREE");
    assert_eq!(count(&t, &backup(&t, "taken-back", &v, Some(&log_of(&v)))), Ok((3, true)));
    nothing_left(&t);
}

/// What can't be read, and what isn't this vault.db's.
#[test]
fn a_log_that_is_damaged_or_another_vaults_is_refused() {
    let t = TestDir::new("gather-bad");
    let (v, other) = (vault(&t, "a"), vault(&t, "b"));
    for x in [&v, &other] {
        put(x, "ONE");
        x.checkpoint();
        put(x, "TWO");
        put(x, "THREE");
    }
    let log = log_of(&v);
    let turned = |at: usize| {
        let mut l = log.clone();
        l[at] ^= 1;
        l
    };
    let cases: [(&str, Vec<u8>, &str); 5] = [
        ("a finished change behind a damaged one", turned(100), "backup_log_damaged"),
        ("its beginning", turned(17), "backup_log_damaged"),
        ("cut in its beginning", log[..20].to_vec(), "backup_log_damaged"),
        ("no log at all", vec![7; 4096], "backup_log_damaged"),
        ("another vault's", log_of(&other), "backup_log_foreign"),
    ];
    for (n, (what, log, code)) in cases.into_iter().enumerate() {
        let from = backup(&t, &format!("bad-{n}"), &v, Some(&log));
        assert_eq!(count(&t, &from), Err(code), "{what}");
        let hint = gather(&from, &t.path().join("box")).err().expect("refused").hint;
        assert!(hint.contains("restore from another backup") && hint.contains("lose what is only in there"), "{what}: both ways are named: {hint}");
        assert_eq!(std::fs::read(from.join(LOG)).expect("log"), log, "{what}: the backup is as it was");
    }
    // A frame whose salts are damaged is this round's all the same: in the
    // middle, and as the last one. SQLite would stop there without a word.
    let page = page_size(&v.dir().join(DB)).expect("page");
    let last = log.len() - page - 24;
    for (what, at) in [("the first frame's salts", 32 + 9), ("the last one's", last + 13)] {
        assert_eq!(count(&t, &backup(&t, what, &v, Some(&turned(at)))), Err("backup_log_damaged"), "{what}");
    }
    // Only the last change is damaged: nothing finished stands behind it.
    assert_eq!(count(&t, &backup(&t, "last", &v, Some(&turned(log.len() - 100)))), Ok((2, true)));
    // An older state of the same vault doesn't go over a newer one.
    put(&v, "FOUR");
    v.checkpoint();
    assert_eq!(count(&t, &backup(&t, "older", &v, Some(&log))), Err("backup_log_foreign"), "an older log beside a newer vault.db");
    nothing_left(&t);
}

/// Salts damaged where an earlier round's frames follow: those stay out of
/// it, this round's don't.
#[test]
fn damaged_salts_before_an_earlier_rounds_frames_are_seen() {
    let t = TestDir::new("gather-salts");
    let v = vault(&t, "a");
    for n in 0..6 {
        put(&v, &format!("MORE_{n}"));
    }
    checkpoint(&v, "RESTART");
    put(&v, "LAST");
    let log = log_of(&v);
    let page = page_size(&v.dir().join(DB)).expect("page");
    let ours = log[32..].chunks(24 + page).take_while(|f| f[8..16] == log[16..24]).count();
    assert!(ours > 1 && 32 + (ours + 1) * (24 + page) < log.len(), "an earlier round stands behind {ours} frames");
    for i in 0..ours {
        let mut l = log.clone();
        l[32 + i * (24 + page) + 10] ^= 4;
        assert_eq!(count(&t, &backup(&t, &format!("salt-{i}"), &v, Some(&l))), Err("backup_log_damaged"), "frame {i} of {ours}");
    }
}

/// Newer by its audit rows, older by its number: not one vault's history.
#[test]
fn a_log_with_a_lower_number_isnt_this_vaults() {
    let t = TestDir::new("gather-gen");
    let v = vault(&t, "a");
    put(&v, "ONE");
    sqlite(&v).execute("UPDATE header SET gen = gen + 50", []).expect("higher");
    v.checkpoint();
    sqlite(&v).execute("UPDATE header SET gen = gen - 50", []).expect("lower");
    put(&v, "TWO");
    assert_eq!(count(&t, &backup(&t, "lower", &v, Some(&log_of(&v)))), Err("backup_log_foreign"));
}

/// Anything but a file, a log no vault has, and a vault.db that names no
/// page size: refused before it is read.
#[cfg(unix)]
#[test]
fn what_isnt_a_backups_file_is_refused() {
    let t = TestDir::new("gather-files");
    let v = vault(&t, "a");
    put(&v, "ONE");
    let log = log_of(&v);
    let from = backup(&t, "pipe", &v, None);
    let pipe = std::process::Command::new("mkfifo").arg(from.join(LOG)).status().expect("mkfifo");
    assert!(pipe.success());
    assert_eq!(count(&t, &from), Err("bad_backup"), "a pipe never ends");
    let from = backup(&t, "huge", &v, None);
    std::fs::File::create(from.join(LOG)).expect("log").set_len(LOG_MAX + 1).expect("a file with nothing in it");
    assert_eq!(count(&t, &from), Err("backup_log_damaged"), "over 1 GB");
    let from = backup(&t, "page", &v, Some(&log));
    let mut db = std::fs::read(from.join(DB)).expect("db");
    db[16..18].copy_from_slice(&[0x03, 0xe8]);
    std::fs::write(from.join(DB), db).expect("db");
    assert_eq!(count(&t, &from), Err("vault_tamper"), "pages of 1000 bytes");
    nothing_left(&t);
}

/// The vault's folder can have a name that is no UTF-8.
#[cfg(target_os = "linux")]
#[test]
fn a_folder_with_any_name_holds_the_copy() {
    use std::os::unix::ffi::OsStrExt;
    let t = TestDir::new("gather-name");
    let v = vault(&t, "a");
    put(&v, "ONE");
    let beside = t.path().join(std::ffi::OsStr::from_bytes(b"box-\xff"));
    let g = gather(&backup(&t, "named", &v, Some(&log_of(&v))), &beside).expect("gathered");
    assert!(g.file().is_file(), "the copy stands where it belongs");
    drop(g);
    assert_eq!(std::fs::read_dir(&beside).expect("ls").count(), 0);
    let made: Vec<_> = std::fs::read_dir(t.path()).expect("ls").flatten().map(|e| e.file_name()).filter(|n| n.as_bytes().starts_with(b"box")).collect();
    assert_eq!(made, [beside.file_name().expect("name")], "and nowhere else");
}

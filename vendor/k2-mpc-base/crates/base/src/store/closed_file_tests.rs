//! The rows of `closed_file.rs`: a store file is read or copied by its path only while no store
//! holds it open, on every platform as on Windows, and every row's source goes through that.
//! Plant (`MPC_BETA_PLANT`): `closed-file-unchecked`, caught at the first row's "refused" assert.

use std::path::{Path, PathBuf};

use super::closed_file::{copy_closed, read_closed};
use super::DocStore;

struct TmpDir(PathBuf);
impl TmpDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "k2mb-closed-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TmpDir(p)
    }
}
impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What `f` stopped with, or `None` when it returned.
fn refusal_of(f: impl FnOnce() + std::panic::UnwindSafe) -> Option<String> {
    let e = std::panic::catch_unwind(f).err()?;
    Some(
        e.downcast_ref::<String>()
            .cloned()
            .or_else(|| e.downcast_ref::<&str>().map(|s| (*s).to_owned()))
            .unwrap_or_default(),
    )
}

/// While a store holds its file, a read and a copy of it by its path are refused (the row
/// stopped, naming the store's own read); once it is closed both go through, and the copy is the
/// file's bytes.
#[test]
fn an_open_store_file_is_never_read_by_its_path() {
    let t = TmpDir::new("open");
    let path = t.0.join("docs.redb");
    let to = t.0.join("copy.redb");
    let s = DocStore::open(&path).unwrap();
    let open_bytes = s.file_bytes_for_tests().unwrap();
    assert!(!open_bytes.is_empty(), "control: the store has a file");
    let read = refusal_of(|| {
        let _ = read_closed(&path);
    });
    let copy = refusal_of(|| {
        let _ = copy_closed(&path, &to);
    });
    for (what, p) in [("a read", read), ("a copy", copy)] {
        let p = p.unwrap_or_else(|| panic!("row: {what} of the open store's file is refused"));
        assert!(
            p.contains("is open") && p.contains("file_bytes_for_tests"),
            "row: {what}: the refusal says why and what to use: {p}"
        );
    }
    drop(s);
    let closed = read_closed(&path).expect("row: the closed store's file is read");
    copy_closed(&path, &to).expect("row: and copied");
    assert_eq!(
        std::fs::read(&to).unwrap(),
        closed,
        "row: the copy is the file"
    );
    let s = DocStore::open(&to).expect("row: the copy opens as a store");
    drop(s);
}

/// The rows' sources (this crate's `src` and `tests`): no `fs::copy` or `fs::read` of a store file
/// (a `.db()` path or a `.redb` name; a `.rle` fixture is no store file) other than through
/// `closed_file.rs`. A new row that copied an open store by its path would be green on Linux and
/// red on Windows. What it can't see: a store file named only by a variable (`fs::copy(&path,
/// ..)`), which reads as any other file's copy; a row that goes through the helpers is still
/// held by their own check, whatever names its path.
#[test]
fn rows_read_store_files_through_the_closed_file_helpers() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = 0;
    let mut bad = Vec::new();
    let mut stack = vec![root.join("src"), root.join("tests")];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            let rs = p.extension().and_then(|x| x.to_str()) == Some("rs");
            if !rs || p.ends_with("closed_file.rs") {
                continue;
            }
            files += 1;
            let text = std::fs::read_to_string(&p).unwrap();
            for (n, l) in text.lines().enumerate() {
                let raw = l.contains("fs::copy(") || l.contains("fs::read(");
                let store = l.contains(".db()") || l.contains(".redb\"") || l.contains(".redb\")");
                if raw && store && !l.contains(".rle") && !l.trim_start().starts_with("//") {
                    let at = p.strip_prefix(root).unwrap_or(&p).display().to_string();
                    bad.push(format!("{at}:{}: {}", n + 1, l.trim()));
                }
            }
        }
    }
    println!("CLOSED-FILE sources={files} raw={}", bad.len());
    assert!(files > 100, "control: the sources were read: {files}");
    assert!(
        bad.is_empty(),
        "row: a store file read or copied by its path, not through store::closed_file:\n{}",
        bad.join("\n")
    );
}

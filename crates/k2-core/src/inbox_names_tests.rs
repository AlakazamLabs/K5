//! Every new inbox item has a name of its own ([`file_new`]): an item that
//! is there is never written over, however many are filed at once.

use super::*;
use std::sync::Barrier;

/// A scratch workspace under the temp dir, removed on drop.
struct Ws(PathBuf);
impl Ws {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("k2-inbox-names-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(dir.join(".k2")).expect("create the scratch workspace");
        Ws(dir)
    }
    fn put(&self, name: &str, text: &str) -> PathBuf {
        let p = self.0.join(name);
        fs::create_dir_all(p.parent().expect("a folder")).expect("its folder");
        fs::write(&p, text).expect("a file to deliver");
        p
    }
}
impl Drop for Ws {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The root's items, by id, with their text. Nothing else is there but
/// packages' folders: no temp file stays.
fn filed(ws: &Path) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    for e in fs::read_dir(inbox_root(ws)).expect("the inbox") {
        let e = e.expect("an entry");
        let name = e.file_name().to_string_lossy().into_owned();
        if e.file_type().expect("its type").is_dir() {
            assert!(name.ends_with(".files"), "an unknown folder: {name}");
            continue;
        }
        let id = name.strip_suffix(".md").unwrap_or_else(|| panic!("a leftover file: {name}"));
        out.insert(id.to_string(), fs::read_to_string(e.path()).expect("its text"));
    }
    out
}

const AT_ONCE: usize = 40;

/// Forty at once with the same title, by every way an item is filed: forty
/// items, each with its own text and its own files, under the name its
/// sender was told.
#[test]
fn forty_filed_at_once_are_forty_items() {
    let ws = Ws::new();
    let from = Ws::new();
    let start = Barrier::new(AT_ONCE);
    let told: Vec<(usize, String, Vec<String>)> = std::thread::scope(|s| {
        let all: Vec<_> = (0..AT_ONCE)
            .map(|i| {
                let (ws, from, start) = (&ws, &from, &start);
                s.spawn(move || {
                    let text = format!("text-{i}-end");
                    let md = from.put(&format!("{i}/note.md"), &text);
                    let bin = from.put(&format!("{i}/data.csv"), &text);
                    let title = Some("Message from sales");
                    start.wait();
                    let package = |p: DeliveredPackage| (i, p.id, p.sidecar_paths);
                    match i % 5 {
                        0 => compose(&ws.0, "Message from sales", &text, None, Some("msg"), Some("sales")).map(|it| (i, it.id, Vec::new())),
                        1 => deliver_file(&ws.0, &md, title, Some("sales"), None, None).map(package),
                        2 => deliver_file(&ws.0, &bin, title, Some("sales"), None, Some(&text)).map(package),
                        3 => deliver_files(&ws.0, &[md, bin], title, Some("sales"), None, Some(&text)).map(package),
                        _ => {
                            let files = [NamedBytes { name: "data.csv".into(), bytes: text.clone().into_bytes() }];
                            deliver_named_bytes(&ws.0, &files, title, Some("sales"), None, Some(&text)).map(package)
                        }
                    }
                    .expect("filed")
                })
            })
            .collect();
        all.into_iter().map(|t| t.join().expect("a writer")).collect()
    });
    let items = filed(&ws.0);
    assert_eq!(items.len(), AT_ONCE, "{:?}", items.keys());
    for (i, id, files) in told {
        let text = format!("text-{i}-end");
        assert!(items[&id].contains(&text), "{id} isn't what {i} filed: {}", items[&id]);
        for f in &files {
            assert!(f.contains(&format!("/{id}.files/")), "{f} isn't in {id}'s folder");
            assert_eq!(fs::read_to_string(f).expect("a file of the package"), text, "{f}");
        }
        assert_eq!(files.len(), [0, 0, 1, 2, 1][i % 5], "{id}");
    }
}

/// A name whose cover is gone still belongs to its files: the next package
/// takes the next name, and those files stay as they are.
#[test]
fn an_earlier_packages_files_stay_as_they_are() {
    let ws = Ws::new();
    let from = Ws::new();
    let first = deliver_file(&ws.0, &from.put("a/data.csv", "first"), Some("Report"), None, None, None).expect("first");
    delete(&ws.0, &first.id).expect("its cover deleted");
    assert!(inbox_root(&ws.0).join("report.files").is_dir(), "its files stay");
    let second = deliver_file(&ws.0, &from.put("b/data.csv", "second"), Some("Report"), None, None, None).expect("second");
    assert_eq!((first.id.as_str(), second.id.as_str()), ("report", "report-2"));
    assert_eq!(fs::read_to_string(&first.sidecar_paths[0]).expect("the first file"), "first");
    assert_eq!(fs::read_to_string(&second.sidecar_paths[0]).expect("the second file"), "second");
}

/// A link that leads nowhere has its name too, and what it leads to is not
/// made.
#[cfg(unix)]
#[test]
fn a_link_keeps_its_name() {
    let ws = Ws::new();
    let away = ws.0.join("nothing-here.md");
    fs::create_dir_all(inbox_root(&ws.0)).expect("the inbox");
    std::os::unix::fs::symlink(&away, inbox_root(&ws.0).join("note.md")).expect("a link");
    let item = compose(&ws.0, "Note", "text", None, None, None).expect("filed");
    assert_eq!(item.id, "note-2");
    assert!(!away.exists(), "nothing written through the link");
}

/// A package whose files can't be copied leaves no item that says it is there.
#[cfg(unix)]
#[test]
fn a_package_that_fails_leaves_no_item() {
    let ws = Ws::new();
    let from = Ws::new();
    // Not a file the server copies: it has a second name.
    let file = from.put(".k2/data.csv", "text");
    fs::hard_link(&file, from.0.join("second-name")).expect("a second name");
    let e = deliver_file(&ws.0, &file, Some("Report"), None, None, None).expect_err("not copied");
    assert!(e.contains("second name"), "{e}");
    assert_eq!(filed(&ws.0).len(), 0);
    let other = from.put("other.csv", "other");
    let e = deliver_files(&ws.0, &[other, file], Some("Report"), None, None, None).expect_err("not copied");
    assert!(e.contains("second name"), "{e}");
    assert_eq!(filed(&ws.0).len(), 0);
}

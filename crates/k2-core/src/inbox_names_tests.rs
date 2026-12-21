//! Every inbox item has a name of its own ([`file_new`], [`move_item`]): an
//! item that is there is never written over, however many are filed or moved
//! at once.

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

/// The text of the item `id` leads to.
fn read(ws: &Ws, id: &str) -> String {
    read_by_id(&ws.0, id).expect("an item with that id")
}

/// Archived one after the other, items of one title are all there, and each
/// id still leads to its own item, as in the line that announced it.
#[test]
fn an_id_leads_to_its_own_item_after_it_is_archived() {
    let ws = Ws::new();
    let ids: Vec<String> = (0..4)
        .map(|i| {
            let item = compose(&ws.0, "Message from sales", &format!("text-{i}-end"), None, None, None).expect("filed");
            let at = archive(&ws.0, &item.id).expect("archived");
            assert_eq!(id_at(&at), item.id, "it keeps its id");
            item.id
        })
        .collect();
    assert_eq!(ids, ["message-from-sales", "message-from-sales-2", "message-from-sales-3", "message-from-sales-4"]);
    for (i, id) in ids.iter().enumerate() {
        assert!(read(&ws, id).contains(&format!("text-{i}-end")), "{id}");
    }
    let back = move_item(&ws.0, &ids[1], "").expect("put back");
    assert_eq!(id_at(&back), ids[1]);
    assert_eq!((list_root(&ws.0).len(), list_folder(&ws.0, "done").len()), (1, 3));
}

/// Two items that share a name already: filing the one away leaves both, and
/// the answer names the one that was moved.
#[test]
fn a_move_leaves_what_has_the_name() {
    let ws = Ws::new();
    ws.put(".k2/inbox/plan.md", "new");
    ws.put(".k2/inbox/done/plan.md", "old");
    ws.put(".k2/inbox/later/plan-2.md", "other");
    let at = archive(&ws.0, "plan").expect("archived");
    assert_eq!((id_at(&at).as_str(), fs::read_to_string(&at).expect("it").as_str()), ("plan-3", "new"));
    assert_eq!((read(&ws, "plan").as_str(), read(&ws, "plan-2").as_str(), read(&ws, "plan-3").as_str()), ("old", "other", "new"));

    // Put back where another has its name: the inbox's own is the one meant.
    ws.put(".k2/inbox/plan.md", "newest");
    let at = move_item(&ws.0, "plan", "").expect("there already");
    assert_eq!((id_at(&at).as_str(), read(&ws, "plan").as_str()), ("plan", "newest"));
    let done = fs::read_to_string(inbox_root(&ws.0).join("done/plan.md")).expect("the archived one");
    assert_eq!(done, "old");
}

/// One item archived by several at once is there once, with its id, and each
/// is told so.
#[test]
fn an_item_archived_by_several_at_once_is_there_once() {
    for _ in 0..20 {
        let ws = Ws::new();
        ws.put(".k2/inbox/plan.md", "text");
        let start = Barrier::new(8);
        let done: Vec<Result<PathBuf, String>> = std::thread::scope(|s| {
            let all: Vec<_> = (0..8)
                .map(|_| {
                    s.spawn(|| {
                        start.wait();
                        archive(&ws.0, "plan")
                    })
                })
                .collect();
            all.into_iter().map(|t| t.join().expect("a mover")).collect()
        });
        assert!(done.iter().all(|r| r.as_ref().is_ok_and(|at| id_at(at) == "plan")), "{done:?}");
        assert_eq!((list_root(&ws.0).len(), list_folder(&ws.0, "done").len()), (0, 1), "{done:?}");
        assert_eq!(read(&ws, "plan"), "text");
    }
}

/// A move that can't be made leaves nothing under the name it had taken.
#[cfg(unix)]
#[test]
fn a_move_that_fails_leaves_nothing_behind() {
    use std::os::unix::fs::PermissionsExt;
    let ws = Ws::new();
    ws.put(".k2/inbox/a/plan.md", "text");
    let from = inbox_root(&ws.0).join("a");
    let mode = |m: u32| fs::set_permissions(&from, fs::Permissions::from_mode(m)).expect("its mode");
    mode(0o555);
    let moved = move_item(&ws.0, "plan", "done");
    mode(0o755);
    assert!(moved.is_err(), "{moved:?}: this test needs a user who can't write there");
    assert_eq!(list_folder(&ws.0, "done").len(), 0);
    assert_eq!(read(&ws, "plan"), "text");
}

/// A name in other letters is taken, in the inbox and in its folders, and so
/// is one this disk takes for the same.
#[test]
fn a_name_in_other_letters_is_taken() {
    let ws = Ws::new();
    ws.put(".k2/inbox/Plan.md", "a");
    ws.put(".k2/inbox/done/PLAN-2.md", "b");
    ws.put(".k2/inbox/done/plan-3.md", "c");
    assert_eq!(compose(&ws.0, "Plan", "text", None, None, None).expect("filed").id, "plan-4");
    // A Kelvin sign: for a Mac's disk the letter K.
    ws.put(".k2/inbox/done/\u{212a}ey.md", "d");
    assert_eq!(compose(&ws.0, "Key", "text", None, None, None).expect("filed").id, "key-2");
    // Letters only the disk itself joins (a Mac's: a long s is an s).
    ws.put(".k2/inbox/done/\u{17f}ale.md", "e");
    let same = inbox_root(&ws.0).join("done/sale.md").exists();
    assert_eq!(compose(&ws.0, "Sale", "text", None, None, None).expect("filed").id, if same { "sale-2" } else { "sale" });
}

/// No item gets one of the names Windows keeps for itself.
#[test]
fn a_name_windows_keeps_is_not_used() {
    let ws = Ws::new();
    let id = |t: &str| compose(&ws.0, t, "text", None, None, None).expect("filed").id;
    let got: Vec<String> = ["Con", "NUL", "aux", "prn", "COM1", "lpt9", "con", "Console", "com10", "comx"].iter().map(|t| id(t)).collect();
    assert_eq!(got, ["con-item", "nul-item", "aux-item", "prn-item", "com1-item", "lpt9-item", "con-item-2", "console", "com10", "comx"]);
}

/// A package's own file with an item's name doesn't stand in for the item.
#[test]
fn a_packages_file_does_not_stand_in_for_an_item() {
    let ws = Ws::new();
    ws.put(".k2/inbox/a.files/note.md", "a file");
    ws.put(".k2/inbox/done/note.md", "the item");
    assert_eq!(read(&ws, "note"), "the item");
    assert_eq!(locate_item(&ws.0, "note").expect("there").0, "done");
}

/// The next name in an inbox of five thousand, most of them of one title.
#[test]
fn the_next_name_in_an_inbox_of_five_thousand() {
    let ws = Ws::new();
    for (dir, from, to) in [("", 1, 1500), ("done", 1500, 4500), ("projects", 4500, 5001)] {
        fs::create_dir_all(inbox_root(&ws.0).join(dir)).expect("a folder");
        for n in from..to {
            let name = if n == 1 { "message-from-sales.md".into() } else { format!("message-from-sales-{n}.md") };
            fs::write(inbox_root(&ws.0).join(dir).join(name), "text").expect("an item");
        }
    }
    let took = |what: &str, f: &dyn Fn() -> String| {
        let t = std::time::Instant::now();
        let id = f();
        println!("NAMES {what} in an inbox of 5000: {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
        id
    };
    let filed = took("one filed", &|| compose(&ws.0, "Message from sales", "text", None, None, None).expect("filed").id);
    assert_eq!(filed, "message-from-sales-5001");
    let moved = took("one archived", &|| id_at(&archive(&ws.0, "message-from-sales-2").expect("archived")));
    assert_eq!(moved, "message-from-sales-2");
    ws.put(".k2/inbox/done/message-from-sales-3.md", "there before");
    let moved = took("one archived, its name taken", &|| id_at(&archive(&ws.0, "message-from-sales-3").expect("archived")));
    assert_eq!(moved, "message-from-sales-3-2");
}

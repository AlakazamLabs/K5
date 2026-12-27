use super::*;
use crate::docs::target::Target;
use crate::docs::caller::owner;
use crate::docs::cores::tests::{all_off, mirror_lock};
use crate::docs::cores::{core_of_path, cores_route, cores_route_for, gate, set_for_test};
use std::collections::BTreeMap;

fn off(v: Value) -> TypesOff {
    serde_json::from_value(v).expect("types off")
}

fn rows_of(core: &str) -> Vec<Value> {
    let page: Value = serde_json::from_str(&cores_route(&owner()).body).expect("json");
    let row = page["cores"].as_array().expect("cores").iter().find(|r| r["id"] == core).unwrap_or_else(|| panic!("{core}")).clone();
    row["types"].as_array().unwrap_or_else(|| panic!("types: {row}")).clone()
}

fn exts(row: &Value) -> Vec<String> {
    row["extensions"].as_array().expect("extensions").iter().map(|e| e.as_str().expect("ext").to_string()).collect()
}

/// Every extension the packs' own tables name is in exactly one type, in the
/// row of the core that opens it, and a file with it has that type.
#[test]
fn every_extension_a_core_opens_is_in_exactly_one_type() {
    let mut seen: BTreeMap<String, (String, String)> = BTreeMap::new();
    for c in docs_cores::CORES {
        let ids: Vec<String> = rows_of(c.id).iter().map(|t| t["id"].as_str().expect("id").to_string()).collect();
        assert_eq!(ids, types_of(c.id).iter().map(|t| t.id).collect::<Vec<_>>(), "{}", c.id);
        for t in rows_of(c.id) {
            for e in exts(&t) {
                let id = t["id"].as_str().expect("id").to_string();
                assert_eq!(e, e.to_lowercase());
                for name in [format!("a/b.{e}"), format!("B.{}", e.to_uppercase())] {
                    assert_eq!(type_of(c.id, &name), id, "{name}");
                    assert_eq!(core_of_path(&name), c.id, "{name}");
                }
                let was = seen.insert(e.clone(), (c.id.to_string(), id));
                assert!(was.is_none(), ".{e} is in two types: {was:?} and {:?}", seen[&e]);
            }
        }
    }
    let tables = [
        k2_mpc_markdown::EXTENSIONS,
        NOT_TEXT,
        target::DESIGN_EXTENSIONS,
        blob_packs::PSD_EXTENSIONS,
        blob_packs::TIMELINE_EXTENSIONS,
        blob_packs::PHOTOPLOT_EXTENSIONS,
        blob_packs::DRILL_EXTENSIONS,
        blob_packs::BLEND_EXTENSIONS,
        blob_packs::DXF_EXTENSIONS,
        blob_packs::DWG_EXTENSIONS,
    ];
    // (A board file's switch is its core's own.)
    for e in tables.into_iter().flatten().copied().chain(k2_mpc_text::types::extensions()).filter(|e| *e != "k5board") {
        assert!(seen.contains_key(e), ".{e} is in no type");
    }
    // The groupings here name only files the cores know, each once.
    for (id, list) in ANY_FILE_GROUPS.iter().copied().chain([("web", WEB), ("data", XML_DATA)]) {
        for e in list {
            let (core, ty) = seen.get(*e).unwrap_or_else(|| panic!("{id}: .{e} is in no table"));
            if *e == "pptx" {
                assert_eq!((core.as_str(), ty.as_str()), ("slides", "pptx"));
            } else {
                assert_eq!(ty, id, ".{e} of {core}");
            }
        }
    }
    // Only a type for "the rest" may have nothing to list.
    for c in docs_cores::CORES {
        for t in rows_of(c.id) {
            assert!(!exts(&t).is_empty(), "{}/{}", c.id, t["id"]);
        }
    }
}

#[test]
fn a_file_has_its_type_by_its_name() {
    for (core, p, ty) in [
        ("text", "notes.txt", "plain"),
        ("text", "README", "plain"),
        ("text", "run.log", "plain"),
        ("text", "a/Data.CSV", "tables"),
        ("text", "index.html", "web"),
        ("text", "site.css", "web"),
        ("text", "logo.svg", "web"),
        ("text", "feed.xml", "data"),
        ("text", "package.json", "data"),
        ("text", ".gitignore", "data"),
        ("text", ".env.local", "data"),
        ("text", "main.rs", "code"),
        ("text", "run.bat", "code"),
        ("text", "Dockerfile.css", "code"),
        ("text", "paper.tex", "other"),
        ("text", "flow.mmd", "other"),
        ("text", "what.zzz", "other"),
        ("text", "nameless", "other"),
        ("any-file", "a.HEIC", "images"),
        ("any-file", "a.pdf", "pdf"),
        ("any-file", "a.docx", "documents"),
        ("any-file", "a.xlsx", "spreadsheets"),
        ("any-file", "a.key", "presentations"),
        ("any-file", "a.pptx", "presentations"),
        ("any-file", "a.psd", "artwork"),
        ("any-file", "a.mp4", "media"),
        ("any-file", "a.zip", "other"),
        ("any-file", "a.dxf", "other"),
        ("any-file", "a.step", "other"),
        ("fab", "a.drl", "drill"),
        ("cad", "a.DWG", "dwg"),
    ] {
        assert_eq!(type_of(core, p), ty, "{core}: {p}");
    }
}

/// Whatever a file is called, it has one type its core lists: the names the
/// text pack knows without an extension, their prefixes, and names nobody
/// knows.
#[test]
fn every_name_has_a_type_its_core_lists() {
    let mut names: Vec<String> = Vec::new();
    for g in k2_mpc_text::types::TABLE {
        names.extend(g.names.iter().map(|n| n.to_string()));
        names.extend(g.prefixes.iter().map(|p| format!("{p}local")));
    }
    assert!(names.iter().any(|n| n == "Makefile") && names.iter().any(|n| n == "Dockerfile"));
    names.extend(["nameless", "a.zzz", ".hidden", ".pptx", "a.", "a.b.c", "Ünï.çø", "a.mdx", "a.pptm", "tar.gz", ""].map(String::from));
    names.extend(extensions().iter().map(|(e, _, _)| format!("x.{e}")));
    for n in &names {
        let core = core_of_path(n);
        for core in [core, docs_cores::ANY_FILE] {
            let ty = type_of(core, n);
            assert_eq!(types_of(core).iter().filter(|t| t.id == ty).count(), 1, "{core}: {n:?} is {ty}");
        }
    }
}

/// The gate and `?path=` say the same of a file whose type is off, in the
/// core that serves it now: refused with the type's own words, while the core
/// and its other types stay on (off in one core is not off in another).
#[test]
fn a_type_that_is_off_is_refused_and_nothing_else_is() {
    let _m = mirror_lock();
    crate::test_support::with_temp_home(|| {
        all_off();
        sync(&TypesOff::default(), "owner-token");
        let file = |p: &str| -> Value {
            serde_json::from_str::<Value>(&cores_route_for(&owner(), Some(p)).body).expect("json")["file"].clone()
        };
        let says = |p: &str| {
            let f = file(p);
            (f["core"].as_str().expect("core").to_string(), f["on"] == true, f["typeOff"].as_bool().expect("typeOff"), f["opensMultiplayer"].as_bool().expect("opens"))
        };
        assert_eq!(says("a.csv"), ("text".into(), false, false, false), "the core is off");
        set_for_test("text", true);
        set_for_test("any-file", true);
        assert_eq!(says("a.csv"), ("text".into(), true, false, true));
        assert!(file("a.csv")["live"].is_null());

        sync(&off(json!({"text": ["tables", "other"], "any-file": ["presentations"]})), "owner-token");
        assert_eq!(says("a.csv"), ("text".into(), true, true, false), "the core stays on");
        assert_eq!(says("main.rs"), ("text".into(), true, false, true));
        assert_eq!(says("a.zip"), ("any-file".into(), true, false, true), "`other` is off in text only");
        let at = |rel: &str| Target { project_id: "p1".into(), root: "/w".into(), rel: rel.into(), abs: format!("/w/{rel}").into(), tier: target::tier_now(rel) };
        let r = gate(&at("sub/A.CSV")).expect_err("its type is off");
        assert_eq!(r.status, "403 Forbidden");
        let v: Value = serde_json::from_str(&r.body).expect("json");
        assert_eq!(
            v["error"],
            json!({"code": "type_off", "hint": "Multiplayer is off for Tables on this server. Edit the file the ordinary way.", "core": "text", "type": "tables", "path": "sub/A.CSV", "exit": 3})
        );
        for ok in ["main.rs", "a.zip", "notes.txt"] {
            assert!(gate(&at(ok)).is_ok(), "{ok}");
        }
        // A tab an agent asked to open for a person, allowed after the switch.
        let r = crate::docs::agent_live::open_tab_for(&owner(), &at("a.csv"), "owner");
        assert!(r.status == "403 Forbidden" && r.body.contains("type_off"), "{} {}", r.status, r.body);
        // Who switched, as a move names them too.
        assert_eq!(crate::docs::cores::display_name("person:owner"), crate::docs::cores::display_name("owner-token"));
        assert!(gate(&at("talk.pptx")).expect_err("any-file's presentations").body.contains("\"presentations\""));
        assert!(gate(&at("notes.md")).expect_err("its core is off").body.contains("core_off"), "the core's refusal comes first");
        let tables = rows_of("text").into_iter().find(|t| t["id"] == "tables").expect("tables");
        assert_eq!(tables["lastChange"]["by"], "owner-token");
        let mut shape = tables;
        shape.as_object_mut().expect("row").remove("lastChange");
        assert_eq!(
            shape,
            json!({"id": "tables", "name": "Tables", "extensions": ["csv", "tsv"], "on": false, "open": {"files": 0, "participants": 0, "paths": []}})
        );

        // A core of its own that is on refuses its file, it never hands it to
        // the any-file core, which is on too.
        for (core, ty, name) in [("slides", "pptx", "x.pptx"), ("cad", "dxf", "x.dxf"), ("cad", "dwg", "x.dwg"), ("blend", "blend", "x.blend"), ("timeline", "otio", "x.otio"), ("fab", "drill", "x.drl")] {
            set_for_test(core, true);
            sync(&off(json!({ core: [ty] })), "owner-token");
            let v: Value = serde_json::from_str(&gate(&at(name)).expect_err(name).body).expect("json");
            assert_eq!((&v["error"]["code"], &v["error"]["core"], &v["error"]["type"]), (&json!("type_off"), &json!(core), &json!(ty)), "{name}");
            set_for_test(core, false);
        }
        sync(&off(json!({"text": ["tables", "other"], "any-file": ["presentations"]})), "owner-token");

        // A deck: any-file's `presentations` while Slides is off, its own after.
        assert_eq!(says("talk.pptx"), ("any-file".into(), true, true, false));
        set_for_test("slides", true);
        assert_eq!(says("talk.pptx"), ("slides".into(), true, false, true));
        // The other way round: only the core that serves it now is asked.
        sync(&off(json!({"slides": ["pptx"]})), "owner-token");
        assert_eq!(says("talk.pptx"), ("slides".into(), true, true, false));
        set_for_test("slides", false);
        assert_eq!(says("talk.pptx"), ("any-file".into(), true, false, true));
        sync(&off(json!({"board": ["board"]})), "owner-token");
        set_for_test("board", true);
        assert_eq!(says("plan.k5board"), ("board".into(), true, false, true), "the Board has its core's switch alone");
        // Such an entry in a settings file (an earlier build took it) is no
        // hindrance at a start.
        boot(&off(json!({"board": ["board"], "text": ["tables"]})));
        assert_eq!((says("plan.k5board").3, says("a.csv").3), (true, false));
        sync(&off(json!({"board": ["board"]})), "owner-token");
        assert!(rows_of("board").is_empty());
        assert_eq!(says("a.csv"), ("text".into(), true, false, true), "on again");

        sync(&TypesOff::default(), "owner-token");
        all_off();
    });
}

/// One audit line and one `doc_cores_changed` for each core whose types
/// changed, with the core's own state; none for a write that changes
/// nothing this version knows.
#[test]
fn a_change_is_announced_once_per_core_and_an_unknown_entry_is_none() {
    let _m = mirror_lock();
    crate::test_support::with_temp_home(|| {
        all_off();
        sync(&TypesOff::default(), "owner-token");
        set_for_test("text", true);
        let mut rx = crate::events::subscribe();
        let mut said = || {
            let mut out = Vec::new();
            while let Ok(ev) = rx.try_recv() {
                let v = serde_json::to_value(&ev).expect("json");
                if v["kind"] == "doc_cores_changed" {
                    out.push((v["core"].as_str().expect("core").to_string(), v["on"].as_bool().expect("on"), v["cores"]["text"] == true, v["by"].as_str().expect("by").to_string()));
                }
            }
            out
        };
        sync(&off(json!({"text": ["tables"], "cad": ["dwg", "dxf"]})), "user:anna");
        assert_eq!(said(), [("text".to_string(), true, true, "anna".to_string()), ("cad".to_string(), false, true, "anna".to_string())]);
        sync(&off(json!({"text": ["tables", "poems"], "cad": ["dxf", "dwg"], "word": ["docx"]})), "user:anna");
        assert!(said().is_empty(), "nothing this version knows changed");
        sync(&off(json!({"text": []})), "owner-token");
        assert_eq!(said().len(), 2, "both are on again");
        let lines: Vec<(String, String)> = k2_core::auth_audit::tail(1000)
            .expect("audit")
            .into_iter()
            .filter(|e| e["event"] == AUDIT_TYPES)
            .map(|e| (e["user"].as_str().expect("user").to_string(), e["outcome"].as_str().expect("outcome").to_string()))
            .collect();
        let line = |u: &str, o: &str| (u.to_string(), o.to_string());
        assert_eq!(
            lines,
            [line("user:anna", "core=text off=tables"), line("user:anna", "core=cad off=dxf,dwg"), line("owner-token", "core=text off=-"), line("owner-token", "core=cad off=-")]
        );
        all_off();
    });
}

/// Turning a type off closes the open docs of that type and no other, as a
/// core's own switch does; a write that turns nothing off closes nothing.
#[test]
fn turning_a_type_off_closes_the_docs_of_that_type() {
    let _m = mirror_lock();
    crate::test_support::with_temp_home(|| {
        all_off();
        sync(&TypesOff::default(), "owner-token");
        set_for_test("text", true);
        set_for_test("any-file", true);
        let key = |p: &str| DocKey { space: "p1".into(), path: p.into() };
        let open = Open(Mutex::new(["a.csv", "main.rs", "talk.pptx", "photo.png", "b.tsv"].map(key).to_vec()));
        let left = || open.0.lock().expect("open").iter().map(|k| k.path.clone()).collect::<Vec<_>>();
        sync_with(&off(json!({"text": ["tables"]})), "user:anna", Some(&open));
        assert_eq!(left(), ["main.rs", "talk.pptx", "photo.png"]);
        sync_with(&off(json!({"text": ["tables"], "word": ["docx"]})), "user:anna", Some(&open));
        sync_with(&off(json!({"text": []})), "user:anna", Some(&open));
        assert_eq!(left().len(), 3);
        // Another core's switch moves a deck to a core where its type is off.
        sync_with(&off(json!({"slides": ["pptx"]})), "user:anna", Some(&open));
        assert_eq!(left().len(), 3, "any-file serves the deck, and its presentations are on");
        let cores = |on: &[&str]| on.iter().map(|c| (c.to_string(), true)).collect::<BTreeMap<_, _>>();
        let r = crate::docs::cores::sync_with(&cores(&["text", "any-file", "slides"]), "user:anna", Some(&open), || {});
        assert_eq!(left(), ["main.rs", "photo.png"], "{r:?}");
        assert_eq!((r.closed, r.paths), (1, vec!["talk.pptx".to_string()]));
        sync(&TypesOff::default(), "owner-token");
        all_off();
    });
}

/// A core turned on over docs that can't be written, one of them of a type
/// that is off there: the failure is in the answer, in the audit and at the
/// type, whether the core reopens its files itself (CAD) or the type's switch
/// closes them (Slides), also when that type was never switched in this
/// process. A deleted doc is named no more.
#[test]
fn a_core_turned_on_names_the_files_it_could_not_write() {
    let _m = mirror_lock();
    crate::test_support::with_temp_home(|| {
        for (core, ty, file) in [("cad", "dxf", "plan.dxf"), ("slides", "pptx", "talk.pptx")] {
            all_off();
            last_changes().clear();
            boot(&off(json!({ core: [ty] })));
            set_for_test("any-file", true);
            let key = DocKey { space: "p1".into(), path: file.into() };
            let stuck = Stuck(key.clone());
            let r = crate::docs::cores::sync_with(&BTreeMap::from([("any-file".to_string(), true), (core.to_string(), true)]), "user:anna", Some(&stuck), || {});
            assert_eq!(r.failed, vec![(file.to_string(), "no room".to_string())], "{core}: {r:?}");
            let named = |core: &str| rows_of(core).into_iter().find(|t| t["id"] == ty).expect("type")["lastChange"].clone();
            let l = named(core);
            assert_eq!((&l["on"], &l["failed"]), (&json!(false), &json!([{"path": file, "error": "no room"}])), "{core}: {l}");
            let line = format!("core={core} path={file} error=no room");
            let audited = k2_core::auth_audit::tail(1000).expect("audit").iter().filter(|e| e["event"] == crate::docs::cores::AUDIT_CLOSE_FAILED && e["outcome"] == line.as_str()).count();
            assert_eq!(audited, 1, "{core}");
            on_audit(&AuditEvent::DocDeleted { key, connections: Vec::new() });
            assert_eq!(named(core)["failed"], json!([]), "{core}: deleted");
        }
        last_changes().clear();
        sync(&TypesOff::default(), "owner-token");
        all_off();
    });
}

/// One loaded doc whose file can't be written, closed once.
struct Stuck(DocKey);

impl crate::docs::cores::CloseSessions for Stuck {
    fn close_where(&self, matches: &dyn Fn(&DocKey) -> bool) -> Vec<crate::docs::cores::Closed> {
        static CLOSED: Mutex<Vec<DocKey>> = Mutex::new(Vec::new());
        let mut closed = CLOSED.lock().expect("closed");
        if closed.contains(&self.0) || !matches(&self.0) {
            return Vec::new();
        }
        closed.push(self.0.clone());
        vec![crate::docs::cores::Closed { key: self.0.clone(), written: false, error: Some("no room".into()) }]
    }
}

/// Loaded docs, closed as they are asked to be.
struct Open(Mutex<Vec<DocKey>>);

impl crate::docs::cores::CloseSessions for Open {
    fn close_where(&self, matches: &dyn Fn(&DocKey) -> bool) -> Vec<crate::docs::cores::Closed> {
        let mut open = self.0.lock().expect("open");
        let (gone, stay) = open.drain(..).partition(|k| matches(k));
        *open = stay;
        let gone: Vec<DocKey> = gone;
        gone.into_iter().map(|key| crate::docs::cores::Closed { key, written: false, error: None }).collect()
    }
}

/// Whether a file may be a live doc is asked in one place ([`opens`], behind
/// `cores::gate`): a file's type may be off while its core is on, so a new
/// door that asks for the core alone would let it in. The calls below are the
/// ones that mean the core itself; the number says how many. A new one: use
/// `cores::gate`, or add it here with its reason.
#[test]
fn nobody_else_asks_for_a_core_alone() {
    let known: BTreeMap<&str, (usize, &str)> = BTreeMap::from([
        ("agent_live.rs", (3, "which core a refusal names; the type is asked right after, or was by the gate")),
        ("blend_read_only.rs", (1, "caps the edit right of what the gate let in")),
        ("blob_packs.rs", (1, "which pack a file opens with, once it may open")),
        ("cad.rs", (2, "names the CAD core for a drawing; the gate follows, per drawing")),
        ("cad_read_only.rs", (1, "caps the edit right of what the gate let in")),
        ("live.rs", (1, "the socket's test stand-in, inside `core_is_on`")),
        ("target.rs", (1, "which core serves a file")),
        ("types.rs", (4, "here")),
    ]);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/docs");
    let mut files: Vec<std::path::PathBuf> = Vec::new();
    let mut dirs = vec![dir.clone()];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).expect("src/docs") {
            let p = e.expect("entry").path();
            if p.is_dir() {
                dirs.push(p);
            } else if p.extension().is_some_and(|x| x == "rs") {
                files.push(p);
            }
        }
    }
    assert!(files.len() > 40, "{}", files.len());
    let mut found: BTreeMap<String, usize> = BTreeMap::new();
    for f in files {
        let name = f.strip_prefix(&dir).expect("under it").to_string_lossy().replace('\\', "/");
        if name.ends_with("tests.rs") || name == "cores.rs" {
            continue;
        }
        let text = std::fs::read_to_string(&f).expect("source");
        let code = text.split("\n#[cfg(test)]\nmod tests").next().unwrap_or_default();
        let n = code.lines().filter(|l| !l.trim_start().starts_with("//")).map(|l| l.matches("cores::is_on(").count()).sum();
        if n > 0 {
            found.insert(name, n);
        }
    }
    let want: BTreeMap<String, usize> = known.iter().map(|(f, (n, _))| (f.to_string(), *n)).collect();
    assert_eq!(found, want, "ask `cores::gate` instead: {known:?}");
}

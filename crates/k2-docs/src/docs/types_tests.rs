use super::*;
use crate::docs::target::{Target, Tier};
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
                    if c.id != "board" {
                        assert_eq!(core_of_path(&name), c.id, "{name}");
                    }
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
    for e in tables.into_iter().flatten().copied().chain(k2_mpc_text::types::extensions()) {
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

/// `?path=` says whether the path's type is off and how it opens for a
/// person, in the core that serves it now; the type is the core's own (off
/// in one core is not off in another), and the gate and the core's own
/// answer don't move.
#[test]
fn a_type_that_is_off_changes_only_how_people_open_it() {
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
        let csv = Target { project_id: "p1".into(), root: "/w".into(), rel: "a.csv".into(), abs: "/w/a.csv".into(), tier: Tier::of("a.csv") };
        assert!(gate(&csv).is_ok(), "no docs route refuses it");
        let tables = rows_of("text").into_iter().find(|t| t["id"] == "tables").expect("tables");
        assert_eq!(tables, json!({"id": "tables", "name": "Tables", "extensions": ["csv", "tsv"], "on": false}));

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
        assert_eq!(says("plan.k5board"), ("board".into(), true, true, false));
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

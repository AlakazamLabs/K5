//! "Desktop mode" (0363): the shared layout's rules and store, fail loud.

use super::*;
use uuid::Uuid;

fn place(id: &str, r: [f64; 4]) -> DesktopOp {
    DesktopOp::Place { id: id.into(), r }
}

fn ops(json: &str) -> Vec<DesktopOp> {
    serde_json::from_str(json).expect("ops parse")
}

#[test]
fn guard_ops_parse_from_the_renderers_wire() {
    let got = ops(r#"[
        {"op":"place","id":"tab-1","r":[0.1,0.1,0.5,0.5]},
        {"op":"move","id":"tab-1","r":[0,0,1,1]},
        {"op":"slot","id":"tab-1","slot":"tl"},
        {"op":"slot","id":"tab-1","slot":null},
        {"op":"min","id":"tab-1","on":true},
        {"op":"forget","id":"tab-1"},
        {"op":"pin","on":true}
    ]"#);
    assert_eq!(got.len(), 7);
    assert_eq!(got[2], DesktopOp::Slot { id: "tab-1".into(), slot: Some(Slot::Tl) });
    for bad in [
        r#"[{"op":"slot","id":"t","slot":"middle"}]"#,
        r#"[{"op":"raise","id":"t"}]"#,
        r#"[{"op":"place","id":"t","r":[0,0,1]}]"#,
        r#"[{"op":"place","id":"t","r":[0,0,1,1],"z":3}]"#,
    ] {
        assert!(serde_json::from_str::<Vec<DesktopOp>>(bad).is_err(), "must not parse: {bad}");
    }
}

#[test]
fn guard_rects_clamp_and_bad_ones_refuse_the_whole_list() {
    let s = apply_ops(&DesktopState::default(), &[place("a", [-1.0, 2.0, 3.0, 0.01])]).expect("clamped");
    assert_eq!(s.windows["a"].r, [0.0, 1.0, 1.0, MIN_FRACTION]);
    for r in [[0.0, 0.0, 0.0, 0.5], [0.0, 0.0, 0.5, -1.0], [f64::NAN, 0.0, 0.5, 0.5], [0.0, f64::INFINITY, 0.5, 0.5]] {
        let err = apply_ops(&DesktopState::default(), &[place("ok", [0.0, 0.0, 0.5, 0.5]), place("b", r)]).expect_err("bad rect");
        assert_eq!(err, DesktopError::BadRect("b".into()));
    }
}

#[test]
fn guard_ids_are_short_and_free_of_control_characters() {
    for id in ["", "a\nb", "a\u{0}", &"x".repeat(ID_BYTES + 1), &"é".repeat(65), "__proto__", "constructor", "prototype"] {
        assert!(!valid_id(id), "{id:?}");
        assert!(matches!(apply_ops(&DesktopState::default(), &[place(id, [0.0, 0.0, 0.5, 0.5])]), Err(DesktopError::BadId(_))));
    }
    assert!(valid_id("app:files"));
    assert!(valid_id(&"x".repeat(ID_BYTES)));
}

#[test]
fn guard_only_place_makes_a_window_and_move_clears_a_snap() {
    let empty = DesktopState::default();
    let same = apply_ops(&empty, &ops(r#"[{"op":"move","id":"t","r":[0,0,0.5,0.5]},{"op":"slot","id":"t","slot":"l"},{"op":"min","id":"t","on":true},{"op":"forget","id":"t"}]"#)).unwrap();
    assert_eq!(same, empty, "no entry: nothing happens");
    let s = apply_ops(&empty, &ops(r#"[{"op":"place","id":"t","r":[0.1,0.1,0.5,0.5]},{"op":"slot","id":"t","slot":"l"}]"#)).unwrap();
    assert_eq!(s.windows["t"].slot, Some(Slot::L));
    assert_eq!(s.windows["t"].r, [0.1, 0.1, 0.5, 0.5], "a snap keeps the free rect");
    let s = apply_ops(&s, &ops(r#"[{"op":"move","id":"t","r":[0.2,0.2,0.4,0.4]}]"#)).unwrap();
    assert_eq!(s.windows["t"], DesktopWindow { r: [0.2, 0.2, 0.4, 0.4], slot: None, min: false });
}

#[test]
fn guard_the_wire_has_no_stacking_and_matches_the_renderer() {
    let s = apply_ops(&DesktopState::default(), &ops(r#"[{"op":"place","id":"t","r":[0,0,0.5,0.5]},{"op":"min","id":"t","on":true},{"op":"pin","on":true}]"#)).unwrap();
    let json = serde_json::to_value(&s).unwrap();
    assert_eq!(json, serde_json::json!({ "v": 1, "windows": { "t": { "r": [0.0, 0.0, 0.5, 0.5], "min": true } }, "dockPinned": true }));
    assert!(!json.to_string().contains("\"z\""));
}

#[test]
fn guard_the_caps_hold() {
    let many: Vec<DesktopOp> = (0..=MAX_OPS).map(|i| place(&format!("t{i}"), [0.0, 0.0, 0.5, 0.5])).collect();
    assert_eq!(apply_ops(&DesktopState::default(), &many), Err(DesktopError::TooManyOps(MAX_OPS + 1)));
    let mut s = DesktopState::default();
    for i in 0..MAX_WINDOWS {
        s.windows.insert(format!("w{i}"), DesktopWindow { r: [0.0, 0.0, 0.5, 0.5], slot: None, min: false });
    }
    assert_eq!(apply_ops(&s, &[place("one-more", [0.0, 0.0, 0.5, 0.5])]), Err(DesktopError::TooManyWindows(MAX_WINDOWS + 1)));
    let mut big = DesktopState::default();
    for i in 0..(MAX_WINDOWS - 1) {
        big.windows.insert(format!("{i:0>300}"), DesktopWindow { r: [0.123456789, 0.123456789, 0.5, 0.5], slot: Some(Slot::Max), min: true });
    }
    assert!(matches!(apply_ops(&big, &[DesktopOp::Pin { on: true }]), Err(DesktopError::StateTooBig(_))));
}

// ── The store (the shared test database) ───────────────────────────────

fn workspace() -> (String, String) {
    let project = format!("p-desktop-{}", Uuid::new_v4());
    let db = crate::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path) VALUES (?1, 'website', ?2)",
        params![project, format!("/tmp/k2-desktop-test-{project}")],
    )
    .expect("insert project row");
    let ws = format!("w-{project}");
    conn.execute("INSERT INTO workspaces (id, project_id, name) VALUES (?1, ?2, 'main')", params![ws, project])
        .expect("insert workspace row");
    (project, ws)
}

#[test]
fn guard_apply_writes_bumps_the_revision_and_a_no_op_writes_nothing() {
    let (p, w) = workspace();
    assert_eq!(load(&p, &w).unwrap(), (DesktopState::default(), 0), "empty before any write");
    let a = apply(&p, &w, &[place("tab-1", [0.1, 0.1, 0.5, 0.5])]).unwrap();
    assert_eq!((a.revision, a.changed), (1, true));
    let b = apply(&p, &w, &[DesktopOp::Pin { on: true }]).unwrap();
    assert_eq!((b.revision, b.changed), (2, true));
    let c = apply(&p, &w, &[DesktopOp::Pin { on: true }, DesktopOp::Min { id: "gone".into(), on: true }]).unwrap();
    assert_eq!((c.revision, c.changed), (2, false), "nothing changed: same revision");
    let (state, revision) = load(&p, &w).unwrap();
    assert_eq!(revision, 2);
    assert!(state.dock_pinned);
    assert!(state.windows.contains_key("tab-1"));
    let refused = apply(&p, &w, &[DesktopOp::Pin { on: false }, place("bad", [0.0, 0.0, 0.0, 0.0])]);
    assert!(refused.is_err());
    assert_eq!(load(&p, &w).unwrap().1, 2, "a refused list writes nothing");
    assert!(load_all().unwrap().iter().any(|(pp, ww, s, r)| pp == &p && ww == &w && s.dock_pinned && *r == 2));
}

#[test]
fn guard_a_load_drops_windows_whose_tab_left_the_layout() {
    let (p, w) = workspace();
    apply(&p, &w, &[place("tab-1", [0.0, 0.0, 0.5, 0.5]), place("tab-2", [0.5, 0.0, 0.5, 0.5]), place("tab-3", [0.5, 0.5, 0.5, 0.5]), place("app:files", [0.0, 0.5, 0.5, 0.5])]).unwrap();
    assert_eq!(load(&p, &w).unwrap().0.windows.len(), 4, "no tab layout yet: nothing counts as gone");
    {
        let db = crate::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO workspace_layouts (id, project_id, workspace_id, layout_json) VALUES (?1, ?2, ?3, ?4)",
            params![format!("{p}:{w}"), p, w, r#"{"version":2,"tabs":[{"id":"tab-1"}],"extraGroups":[{"tabs":[{"id":"tab-3"}]}]}"#],
        )
        .expect("insert layout");
    }
    let ids: Vec<String> = load(&p, &w).unwrap().0.windows.into_keys().collect();
    assert_eq!(ids, vec!["app:files".to_string(), "tab-1".to_string(), "tab-3".to_string()], "a split column's tab stays");
}

#[test]
fn guard_a_layout_without_its_tab_list_prunes_nothing() {
    let (p, w) = workspace();
    apply(&p, &w, &[place("tab-1", [0.0, 0.0, 0.5, 0.5])]).unwrap();
    {
        let db = crate::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO workspace_layouts (id, project_id, workspace_id, layout_json) VALUES (?1, ?2, ?3, '{}')",
            params![format!("{p}:{w}"), p, w],
        )
        .expect("insert layout");
    }
    assert!(load(&p, &w).unwrap().0.windows.contains_key("tab-1"));
}

#[test]
fn guard_a_database_before_0363_reads_empty() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE workspace_layouts (id TEXT, project_id TEXT, workspace_id TEXT, layout_json TEXT)").unwrap();
    assert_eq!(load_with(&conn, "p", "w").unwrap(), (DesktopState::default(), 0));
    assert_eq!(read_row(&conn, "p", "w").unwrap(), None);
    assert!(load_all_with(&conn).unwrap().is_empty());
}

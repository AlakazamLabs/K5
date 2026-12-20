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
    assert_eq!(s.windows["a"].r, [0.0, 1.0 - MIN_FRACTION, 1.0, MIN_FRACTION], "the top-left stays inside the area");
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

/// A project with Desktop mode on and one workspace.
fn workspace() -> (String, String) {
    workspace_with(true)
}

fn workspace_with(desktop_mode: bool) -> (String, String) {
    let project = format!("p-desktop-{}", Uuid::new_v4());
    let db = crate::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, desktop_mode) VALUES (?1, 'website', ?2, ?3)",
        params![project, format!("/tmp/k2-desktop-test-{project}"), desktop_mode as i64],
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

// ── Writes only for a real workspace, with the switch on ───────────────

fn rows_for(project_id: &str) -> i64 {
    let db = crate::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT COUNT(*) FROM workspace_desktops WHERE project_id = ?1", params![project_id], |r| r.get(0))
        .expect("count rows")
}

fn stored_json(project_id: &str, workspace_id: &str) -> Option<String> {
    let db = crate::db::shared();
    let conn = db.lock();
    read_row(&conn, project_id, workspace_id).expect("read row").map(|(j, _)| j)
}

#[test]
fn guard_apply_writes_only_for_a_real_workspace_of_the_project() {
    let (p, _) = workspace();
    let (_, others) = workspace();
    for ws in ["made-up-1", "made-up-2", others.as_str()] {
        assert!(apply(&p, ws, &[place("tab-1", [0.0, 0.0, 0.5, 0.5])]).is_err(), "{ws}: not a workspace of this project");
    }
    assert_eq!(rows_for(&p), 0, "no row was made");
}

#[test]
fn guard_apply_refuses_while_desktop_mode_is_off() {
    let (p, w) = workspace_with(false);
    assert!(apply(&p, &w, &[DesktopOp::Pin { on: true }]).is_err(), "the switch is off");
    assert_eq!(rows_for(&p), 0, "nothing written");
}

#[test]
fn guard_apply_caps_desktops_per_project() {
    let (p, _) = workspace();
    {
        let db = crate::db::shared();
        let conn = db.lock();
        for i in 0..65 {
            conn.execute("INSERT INTO workspaces (id, project_id, name) VALUES (?1, ?2, 'more')", params![format!("w-{p}-{i}"), p])
                .expect("insert workspace row");
        }
    }
    let refused = (0..65).filter(|i| apply(&p, &format!("w-{p}-{i}"), &[DesktopOp::Pin { on: true }]).is_err()).count();
    assert_eq!((rows_for(&p), refused), (64, 1), "at most 64 desktops in one project");
}

/// `load_all` reads every desktop and its tab layout in one statement.
fn load_all_statements(rows: usize) -> usize {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mut conn = Connection::open_in_memory().expect("open");
    crate::db::run_migrations(&conn).expect("migrations");
    let run = Uuid::new_v4();
    for i in 0..rows {
        let (p, w) = (format!("count-{i}"), format!("w-{i}"));
        conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, 'p', ?2)", params![p, format!("/tmp/k2-desktop-count-{run}-{i}")])
            .expect("project");
        conn.execute(
            "INSERT INTO workspace_desktops (project_id, workspace_id, state_json, revision) VALUES (?1, ?2, ?3, 1)",
            params![p, w, r#"{"v":1,"windows":{"tab-1":{"r":[0,0,0.5,0.5]},"tab-2":{"r":[0,0,0.5,0.5]}},"dockPinned":false}"#],
        )
        .expect("desktop");
        if i % 2 == 0 {
            conn.execute("INSERT INTO workspaces (id, project_id, name) VALUES (?1, ?2, 'w')", params![w, p]).expect("workspace");
            conn.execute(
                "INSERT INTO workspace_layouts (id, project_id, workspace_id, layout_json) VALUES (?1, ?2, ?3, ?4)",
                params![format!("{p}:{w}"), p, w, r#"{"tabs":[{"id":"tab-1"}]}"#],
            )
            .expect("layout");
        }
    }
    let count = std::sync::Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    conn.trace_v2(
        rusqlite::trace::TraceEventCodes::SQLITE_TRACE_STMT,
        Some(move |e: rusqlite::trace::TraceEvent<'_>| {
            if let rusqlite::trace::TraceEvent::Stmt(..) = e {
                seen.fetch_add(1, Ordering::SeqCst);
            }
        }),
    )
    .expect("trace");
    let all = load_all_with(&conn).expect("load all");
    assert_eq!(all.len(), rows);
    let pruned = all.iter().filter(|(_, _, s, _)| s.windows.len() == 1).count();
    assert_eq!(pruned, rows.div_ceil(2), "a desktop with a tab layout drops the tab that left it");
    count.load(Ordering::SeqCst)
}

#[test]
fn guard_load_all_runs_the_same_statements_for_2_desktops_as_for_40() {
    let (small, large) = (load_all_statements(2), load_all_statements(40));
    assert_eq!(small, large, "statements for 2 desktops ({small}) vs 40 ({large})");
}

#[test]
fn guard_desktop_reads_go_through_the_read_pool() {
    let (p, w) = workspace();
    let total = |c: crate::db::read_pool::ReadCounts| c.pool + c.held_lock + c.no_pool + c.nested;
    let before = total(crate::db::read_pool::read_counts_for_test());
    load(&p, &w).expect("load");
    load_all().expect("load all");
    let after = total(crate::db::read_pool::read_counts_for_test());
    assert!(after >= before + 2, "load and load_all each read through db::read ({before} -> {after})");
}

// ── An apply never prunes ──────────────────────────────────────────────

#[test]
fn guard_apply_keeps_a_window_whose_tab_is_not_in_the_layout_yet() {
    let (p, w) = workspace();
    {
        let db = crate::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO workspace_layouts (id, project_id, workspace_id, layout_json) VALUES (?1, ?2, ?3, ?4)",
            params![format!("{p}:{w}"), p, w, r#"{"tabs":[{"id":"tab-1"}]}"#],
        )
        .expect("insert layout");
    }
    apply(&p, &w, &[place("tab-1", [0.0, 0.0, 0.5, 0.5]), place("tab-new", [0.5, 0.0, 0.5, 0.5])]).expect("place");
    apply(&p, &w, &[DesktopOp::Pin { on: true }]).expect("pin");
    let stored: DesktopState = serde_json::from_str(&stored_json(&p, &w).expect("a row")).expect("parse");
    assert!(stored.windows.contains_key("tab-new"), "the new tab's window is still stored: {stored:?}");
    assert!(stored.dock_pinned);
    assert!(!load(&p, &w).unwrap().0.windows.contains_key("tab-new"), "a load still leaves it out until the tab layout has it");
}

// ── Small rules ────────────────────────────────────────────────────────

#[test]
fn guard_a_rect_has_no_negative_zero_and_its_top_left_stays_inside() {
    let r = clean_rect([-0.0, -0.0, 0.5, 0.5]).expect("a rect");
    assert!(r.iter().all(|v| v.is_sign_positive()), "no -0.0: {r:?}");
    assert_eq!(clean_rect([0.9, 0.9, 0.5, 0.5]), Some([0.5, 0.5, 0.5, 0.5]));
    assert_eq!(clean_rect([1.0, 1.0, 0.3, 0.3]), Some([1.0 - 0.3, 1.0 - 0.3, 0.3, 0.3]));
    assert_eq!(clean_rect([0.2, 0.3, 0.5, 0.5]), Some([0.2, 0.3, 0.5, 0.5]), "a rect inside is kept as it is");
}

#[test]
fn guard_place_on_a_window_keeps_its_snap_and_minimise() {
    let s = apply_ops(&DesktopState::default(), &ops(r#"[{"op":"place","id":"t","r":[0.1,0.1,0.5,0.5]},{"op":"slot","id":"t","slot":"l"},{"op":"min","id":"t","on":true}]"#)).unwrap();
    let s = apply_ops(&s, &[place("t", [0.2, 0.2, 0.4, 0.4])]).unwrap();
    assert_eq!(s.windows["t"], DesktopWindow { r: [0.2, 0.2, 0.4, 0.4], slot: Some(Slot::L), min: true }, "only the free rect moved");
}

fn put_row(p: &str, w: &str, json: &str, revision: i64) {
    let db = crate::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO workspace_desktops (project_id, workspace_id, state_json, revision) VALUES (?1, ?2, ?3, ?4)",
        params![p, w, json, revision],
    )
    .expect("insert desktop row");
}

fn row_of(p: &str, w: &str) -> (String, i64) {
    let db = crate::db::shared();
    let conn = db.lock();
    read_row(&conn, p, w).expect("read").expect("a row")
}

#[test]
fn guard_a_newer_or_unreadable_state_is_never_written_over() {
    for stored in [
        r#"{"v":2,"windows":{"t":{"r":[0,0,0.5,0.5],"slot":"middle"}},"dockPinned":false,"more":1}"#,
        r#"{"v":2,"windows":{},"dockPinned":true}"#,
        "not json",
    ] {
        let (p, w) = workspace();
        put_row(&p, &w, stored, 7);
        assert!(apply(&p, &w, &[DesktopOp::Pin { on: false }, place("tab-1", [0.0, 0.0, 0.5, 0.5])]).is_err(), "{stored}: refused");
        assert_eq!(row_of(&p, &w), (stored.to_string(), 7), "{stored}: kept as it was");
        let (_, revision) = load(&p, &w).expect("a load still answers");
        assert_eq!(revision, 7, "{stored}");
        assert_eq!(row_of(&p, &w), (stored.to_string(), 7), "{stored}: a load writes nothing");
    }
}

#[test]
fn guard_deleting_a_tab_layout_or_a_workspace_deletes_its_desktop() {
    let (p, w) = workspace();
    let (keep_p, keep_w) = workspace();
    apply(&keep_p, &keep_w, &[DesktopOp::Pin { on: true }]).unwrap();
    apply(&p, &w, &[DesktopOp::Pin { on: true }]).unwrap();
    crate::db_ops::workspace_layout_delete(&p, Some(&w)).expect("delete layout");
    assert_eq!(rows_for(&p), 0, "a tab layout's delete takes its desktop");
    apply(&p, &w, &[DesktopOp::Pin { on: false }, place("t", [0.0, 0.0, 0.5, 0.5])]).unwrap();
    crate::db_ops::workspace_layout_delete(&p, None).expect("delete layouts");
    assert_eq!(rows_for(&p), 0, "a project's layouts' delete takes its desktops");
    apply(&p, &w, &[place("t", [0.0, 0.0, 0.5, 0.5])]).unwrap();
    crate::db_ops::workspaces_delete(&w).expect("delete workspace");
    assert_eq!(rows_for(&p), 0, "a workspace's delete takes its desktop");
    assert_eq!(rows_for(&keep_p), 1, "another project's desktop stays");
}

#[test]
fn guard_the_orphan_sweep_clears_desktops() {
    let conn = Connection::open_in_memory().expect("open");
    crate::db::run_migrations(&conn).expect("migrations");
    conn.execute_batch(
        "INSERT INTO projects (id, name, path) VALUES ('keep', 'k', '/tmp/k2-desktop-keep'), ('gone', 'g', '/tmp/k2-desktop-gone');
         INSERT INTO workspace_desktops (project_id, workspace_id, state_json) VALUES ('keep', 'w', '{}'), ('gone', 'w', '{}');
         PRAGMA foreign_keys = OFF; DELETE FROM projects WHERE id = 'gone'; PRAGMA foreign_keys = ON;",
    )
    .expect("seed an orphan");
    crate::db::purge_orphan_project_children(&conn).expect("sweep");
    let left: Vec<String> = conn
        .prepare("SELECT project_id FROM workspace_desktops")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(left, vec!["keep".to_string()]);
}

#[test]
fn guard_layout_tabs_walks_every_column() {
    let ids = |v: &serde_json::Value| layout_tabs(v).filter_map(|t| t["id"].as_str().map(str::to_string)).collect::<Vec<_>>();
    let split = serde_json::json!({
        "version": 2,
        "tabs": [{ "id": "a" }],
        "extraGroups": [{ "tabs": [{ "id": "b" }, { "id": "c" }] }, { "id": "no-tab-list" }, { "tabs": [{ "id": "d" }] }]
    });
    assert_eq!(ids(&split), ["a", "b", "c", "d"], "column 0, then every split column");
    let only_split = serde_json::json!({ "extraGroups": [{ "tabs": [{ "id": "x" }] }, { "tabs": [{ "id": "y" }] }] });
    assert_eq!(ids(&only_split), ["x", "y"], "no column 0 list: every split column still");
    for empty in [serde_json::json!({}), serde_json::json!({ "tabs": null, "extraGroups": "no" }), serde_json::json!([]), serde_json::Value::Null] {
        assert_eq!(layout_tabs(&empty).count(), 0, "{empty}");
    }
    // The load's orphan view reads the same walker.
    let got = tab_ids_of(Some(&split.to_string())).expect("a tab list");
    assert_eq!(got, ["a", "b", "c", "d"].into_iter().map(String::from).collect::<HashSet<_>>());
    assert!(tab_ids_of(Some(&only_split.to_string())).is_none(), "no tab list: nothing counts as gone");
}

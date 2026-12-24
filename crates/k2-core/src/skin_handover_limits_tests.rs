//! A role's folder limits go where its room goes: over, back, on to a third
//! workspace, under a live session, or the move is refused whole.

use super::*;
use crate::skin::paths::{allows_rel, hides_rel, set_role_room_paths, PathNeed};
use crate::skin::*;

const SVC: &str = "5c5c5c5c-1111-4222-8333-444444444444";

fn room() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// A role of the Service that may read files in each of `rooms`.
fn role(name: &str, rooms: &[&str]) -> SkinRole {
    let mut p = RoomPolicy::new();
    for r in rooms {
        p.insert((*r).to_string(), vec![CAP_THREAD_READ.to_string(), CAP_FILES_READ.to_string()]);
    }
    create_role_for_app(name, &p, Some(SVC)).expect("role")
}

fn limits(read: &[&str], hide: &[&str]) -> RoomPathScope {
    let list = |l: &[&str]| l.iter().map(|s| (*s).to_string()).collect();
    RoomPathScope { read: list(read), hide: list(hide), ..Default::default() }
}

/// A person with this role on the Service, signed in.
fn signed_in(name: &str, role: &SkinRole) -> String {
    add_principal_for_app(name, None, SVC, Some(&role.id), "owner").expect("person");
    create_app_session_token(name, SVC).expect("sign-in").raw
}

/// The folders this session has in `room` now.
fn scope(raw: &str, room: &str) -> RoomPathScope {
    let pass = resolve_skin_token(raw).expect("the session lives");
    assert!(pass.has_cap_in_room(room, CAP_FILES_READ), "reads files in {room}: {:?}", pass.room_policy);
    pass.path_scope(room).expect("readable limits")
}

fn reads(s: &RoomPathScope, rel: &str) -> bool {
    allows_rel(s, rel, PathNeed::Read).expect("a good path")
}

/// Every column of every role and grant and session, to compare before and after.
fn everything() -> Vec<String> {
    with_conn(|c| {
        let mut out = Vec::new();
        for t in ["roles", "grants", "tokens", "principals", "app_owner_grants"] {
            let mut st = c.prepare(&format!("SELECT * FROM {t} ORDER BY rowid")).map_err(|e| e.to_string())?;
            let n = st.column_count();
            let mut rows = st.query([]).map_err(|e| e.to_string())?;
            while let Some(r) = rows.next().map_err(|e| e.to_string())? {
                let cells: Vec<String> = (0..n).map(|i| format!("{:?}", r.get_ref(i).expect("cell"))).collect();
                out.push(format!("{t}: {}", cells.join(" | ")));
            }
        }
        Ok(out)
    })
    .expect("read")
}

#[test]
fn folder_limits_and_hidden_folders_move_with_the_room() {
    let _home = crate::test_env::TempHome::new();
    let (a, b) = (room(), room());
    let r = role("reader", &[&a]);
    set_role_room_paths(&r.id, &a, &limits(&["jobs"], &["jobs/private"])).unwrap();
    // The session was opened before the switch and stays open across it.
    let raw = signed_in("alice", &r);
    let before = scope(&raw, &a);
    assert!(reads(&before, "jobs/one.txt") && !reads(&before, "books/pay.txt"));

    assert!(limits_stuck(SVC, &a, &b).unwrap().is_empty());
    move_rooms(SVC, &a, &b).unwrap();

    let after = scope(&raw, &b);
    assert_eq!(after, before, "the same limits in the new room");
    assert!(reads(&after, "jobs/one.txt"));
    assert!(!reads(&after, "books/pay.txt"), "never the whole room");
    assert!(hides_rel(&after, "jobs/private/x.txt"), "hidden stays hidden");
    let fresh = create_app_session_token("alice", SVC).unwrap().raw;
    assert_eq!(scope(&fresh, &b), before, "a new sign-in too");
    move_rooms(SVC, &a, &b).unwrap();
    assert_eq!(scope(&raw, &b), before, "once more changes nothing");
}

#[test]
fn a_line_with_only_hidden_folders_keeps_them() {
    let _home = crate::test_env::TempHome::new();
    let (a, b) = (room(), room());
    let r = role("reader", &[&a]);
    set_role_room_paths(&r.id, &a, &limits(&[], &["payroll"])).unwrap();
    let raw = signed_in("alice", &r);
    move_rooms(SVC, &a, &b).unwrap();
    let after = scope(&raw, &b);
    assert!(hides_rel(&after, "payroll/june.txt"));
    assert!(reads(&after, "notes.txt"), "the rest of the room as before");
}

#[test]
fn undo_brings_the_limits_back() {
    let _home = crate::test_env::TempHome::new();
    let (a, b) = (room(), room());
    let r = role("reader", &[&a]);
    set_role_room_paths(&r.id, &a, &limits(&["jobs"], &["jobs/private"])).unwrap();
    let raw = signed_in("alice", &r);
    let before = scope(&raw, &a);
    apply_guests(SVC, &a, &b, &[], "ho-1", false).unwrap();
    assert_eq!(scope(&raw, &b), before);
    // Changed at the new workspace: undo takes back what holds now.
    set_role_room_paths(&r.id, &b, &limits(&["jobs/open"], &[])).unwrap();
    undo_guests(SVC, &a, &b, "ho-1").unwrap();
    let back = scope(&raw, &a);
    assert!(reads(&back, "jobs/open/x.txt") && !reads(&back, "jobs/one.txt"), "{back:?}");
}

#[test]
fn handed_over_twice_the_limits_arrive_at_the_third() {
    let _home = crate::test_env::TempHome::new();
    let (a, b, c) = (room(), room(), room());
    let r = role("reader", &[&a]);
    set_role_room_paths(&r.id, &a, &limits(&["jobs"], &["jobs/private"])).unwrap();
    let raw = signed_in("alice", &r);
    let before = scope(&raw, &a);
    move_rooms(SVC, &a, &b).unwrap();
    move_rooms(SVC, &b, &c).unwrap();
    assert_eq!(scope(&raw, &c), before);
    assert_eq!(find_role(&r.id).unwrap().unwrap().room_paths.keys().collect::<Vec<_>>(), [&c], "and nowhere else");
}

#[test]
fn only_the_moved_room_of_several_changes() {
    let _home = crate::test_env::TempHome::new();
    let (a, b, stays, open) = (room(), room(), room(), room());
    let r = role("reader", &[&a, &stays, &open]);
    set_role_room_paths(&r.id, &a, &limits(&["jobs"], &[])).unwrap();
    set_role_room_paths(&r.id, &stays, &limits(&["plans"], &["plans/draft"])).unwrap();
    let raw = signed_in("alice", &r);
    let (moved, other) = (scope(&raw, &a), scope(&raw, &stays));
    move_rooms(SVC, &a, &b).unwrap();
    assert_eq!(scope(&raw, &b), moved);
    assert_eq!(scope(&raw, &stays), other, "the other limited room as before");
    assert!(!scope(&raw, &open).has_walls(), "the open room stays open");
}

/// One line can't hold two sets of limits, whichever side has them.
#[test]
fn a_role_with_both_rooms_and_limits_refuses_and_nothing_changes() {
    for limited_side in ["from", "to", "both"] {
        let _home = crate::test_env::TempHome::new();
        let (a, b) = (room(), room());
        let r = role("reader", &[&a, &b]);
        let plain = role("another", &[&a]);
        if limited_side != "to" {
            set_role_room_paths(&r.id, &a, &limits(&["jobs"], &[])).unwrap();
        }
        if limited_side != "from" {
            set_role_room_paths(&r.id, &b, &limits(&["plans"], &[])).unwrap();
        }
        let raw = signed_in("alice", &r);
        signed_in("bob", &plain);
        let before = everything();
        assert_eq!(limits_stuck(SVC, &a, &b).unwrap(), [StuckRole { role: "reader".into(), why: LimitsStuck::BothRooms }], "{limited_side}");
        assert!(move_rooms(SVC, &a, &b).unwrap_err().contains("reader"), "{limited_side}: names the role");
        assert!(apply_guests(SVC, &a, &b, &[], "ho-1", false).is_err(), "{limited_side}");
        assert_eq!(everything(), before, "{limited_side}: nothing moved, not even the other role");
        assert!(resolve_skin_token(&raw).is_some());
    }
}

#[test]
fn a_role_with_both_rooms_and_no_limits_still_moves() {
    let _home = crate::test_env::TempHome::new();
    let (a, b) = (room(), room());
    let r = role("reader", &[&a, &b]);
    let raw = signed_in("alice", &r);
    move_rooms(SVC, &a, &b).unwrap();
    assert!(!scope(&raw, &b).has_walls());
}

#[test]
fn limits_that_cant_be_read_refuse_the_move() {
    let _home = crate::test_env::TempHome::new();
    let (a, b) = (room(), room());
    let r = role("reader", &[&a]);
    signed_in("alice", &r);
    with_conn(|c| c.execute("UPDATE roles SET room_paths = 'not json' WHERE id = ?1", params![r.id]).map_err(|e| e.to_string())).unwrap();
    let before = everything();
    assert_eq!(limits_stuck(SVC, &a, &b).unwrap(), [StuckRole { role: "reader".into(), why: LimitsStuck::Unreadable }]);
    assert!(move_rooms(SVC, &a, &b).is_err());
    assert_eq!(everything(), before);
}

/// Limits stored for a workspace the role doesn't name are kept when the
/// room comes there without any: a line without an entry is the whole room.
#[test]
fn limits_waiting_at_the_target_are_kept() {
    let _home = crate::test_env::TempHome::new();
    let (a, b) = (room(), room());
    let r = role("reader", &[&b]);
    with_conn(|c| {
        c.execute("UPDATE roles SET room_paths = ?2 WHERE id = ?1", params![r.id, serde_json::json!({ a.as_str(): { "read": ["jobs"] } }).to_string()])
            .map_err(|e| e.to_string())
    })
    .unwrap();
    let raw = signed_in("alice", &r);
    move_rooms(SVC, &b, &a).unwrap();
    let s = scope(&raw, &a);
    assert!(reads(&s, "jobs/x.txt") && !reads(&s, "books/x.txt"), "{s:?}");
}

/// Every column of `roles`, read from the schema, is on one of two lists. A
/// new one goes red here until somebody says what a handover does with it.
#[test]
fn a_handover_knows_every_column_of_a_role() {
    const MOVED: &[&str] = &["rooms", "room_policy", "room_paths"];
    const NOT_NEEDED: &[(&str, &str)] = &[
        ("id", "the role's own id"),
        ("name", "a word"),
        ("caps", "rights, no workspace"),
        ("created_at", "a time"),
        ("app_id", "the Service, which stays the same"),
    ];
    let _home = crate::test_env::TempHome::new();
    let columns: BTreeSet<String> = with_conn(|c| {
        let mut st = c.prepare("SELECT name FROM pragma_table_info('roles')").map_err(|e| e.to_string())?;
        let it = st.query_map([], |r| r.get(0)).map_err(|e| e.to_string())?;
        it.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
    })
    .unwrap();
    let known: BTreeSet<String> = MOVED.iter().copied().chain(NOT_NEEDED.iter().map(|(c, _)| *c)).map(str::to_string).collect();
    assert_eq!(columns, known, "say here whether a handover moves the column, and move it in move_rooms_conn if it names a workspace");

    // And what is on the first list really moves: no trace of the old room.
    let (a, b) = (room(), room());
    let r = role("reader", &[&a]);
    set_role_room_paths(&r.id, &a, &limits(&["jobs"], &[])).unwrap();
    move_rooms(SVC, &a, &b).unwrap();
    for col in &columns {
        let v: String = with_conn(|c| {
            c.query_row(&format!("SELECT COALESCE(CAST({col} AS TEXT), '') FROM roles WHERE id = ?1"), params![r.id], |x| x.get(0)).map_err(|e| e.to_string())
        })
        .unwrap();
        assert!(!v.contains(&a), "{col} still names the old workspace: {v}");
        assert_eq!(v.contains(&b), MOVED.contains(&col.as_str()), "{col}: {v}");
    }
}

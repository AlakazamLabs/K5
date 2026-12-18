use super::*;

const DB: &str = "ws_1f0c5b1e_0000_4000_8000_00000000000a";

/// Databases `shop` (dropped) and one with a long name, a workspace whose id
/// is no uuid, and an App connected to `shop`.
pub(in crate::ops) fn records() -> k2_core::db::TestDbGuard {
    let guard = k2_core::db::scoped_for_test();
    let h = k2_core::db::shared();
    let conn = h.lock();
    conn.execute("INSERT INTO projects (id, name, path) VALUES ('team-one', 'one', '/tmp/one')", []).expect("a workspace");
    for (id, name, status) in [("d1", "shop", "dropped"), ("d2", long_name().as_str(), "active")] {
        conn.execute(
            "INSERT INTO sql_databases (id, name, project_id, status, created_at) VALUES (?1, ?2, 'team-one', ?3, 1)",
            rusqlite::params![id, name, status],
        )
        .expect("a database");
    }
    conn.execute(
        "INSERT INTO app_db_connections (app_id, database_name, database_project, group_role, login_role, inherit_from, created_by, created_at) \
         VALUES ('app-1', 'shop', 'team-one', 'shop_app_desk', 'shop_app_desk__g1', 'shop_agent', 'owner', 1)",
        [],
    )
    .expect("an App on shop");
    drop(conn);
    guard
}

pub(in crate::ops) fn long_name() -> String {
    format!("{}_with_a_long_id", "warehouse_of_the_second_building_in_town")
}

/// (a name, K2 makes it, no database binds it)
pub(in crate::ops) fn names() -> Vec<(String, bool, bool)> {
    let mut v: Vec<(String, bool, bool)> = Vec::new();
    // On record: a database's own (dropped too), a workspace's login, an
    // App's roles, and a recorded workspace's grant on a recorded database.
    for made in [
        "shop_agent".to_string(), "shop_migrator".into(), "ws_team_one_agent".into(), "shop_app_desk".into(), "shop_app_desk__g1".into(),
        super::super::groups::group_role("shop", "team-one"), super::super::groups::group_role(&long_name(), "team-one"),
        agent_of(&long_name()),
    ]
    .into_iter()
    .chain(authenticator_of("shop"))
    .chain(k2_root_proto::k2_auth::authenticator_role(&long_name()))
    {
        v.push((made, true, true));
    }
    for kept in ["pg_monitor", "postgres", "k2_admin", "k2_repl_0123456789ab", "anon", "authenticated", "service_role"] {
        v.push((kept.to_string(), false, true));
    }
    // Named like K2's, with no record of it: the owner's, made by hand.
    for owners in [
        "support_agent", "shop_reader", "shop_app_reader", "shop_app_desk2", "ws_reports", "ws_reports_agent", "shop__ws_0123456789", "Reader",
        &format!("{DB}_agent"), &format!("{DB}_migrator"), &format!("{DB}_authenticator"), &format!("{DB}_app_crm"), &format!("{DB}_se_0123abcd_authn"),
        &format!("{DB}__support_agent"), &format!("{DB}__agent"), &super::super::groups::group_role("shop", "not-on-record"),
        &format!("WS_{}_agent", &DB[3..]),
    ] {
        v.push((owners.to_string(), false, false));
    }
    v
}

#[test]
fn the_list_is_the_records_never_a_name() {
    let _db = records();
    let k2 = K2Roles::load().expect("the records");
    for (name, made, kept) in names() {
        assert_eq!(k2.holds(&name), made, "{name}: does K2 make it");
        assert_eq!(k2.keeps(&name), kept, "{name}: is it kept");
        assert!(!kept || !k2.free_for_a_new_role(&name), "{name}: kept, so not free");
    }
}

#[test]
fn a_new_name_leaves_room_for_later_databases() {
    let _db = records();
    let k2 = K2Roles::load().expect("the records");
    for no in ["support_agent", "Later_Migrator", "x_authenticator", "ws_anything", "a_app_b", "PG_x", "Anon", "K2_x"] {
        assert!(!k2.free_for_a_new_role(no), "{no}");
    }
    for yes in ["app_reader", "app_user", "reporting", "rw", "Reader"] {
        assert!(k2.free_for_a_new_role(yes), "{yes}");
    }
}

/// An owner's role that only looks like K2's is the database's own.
#[test]
fn a_bound_role_that_looks_like_ours_is_the_databases_own() {
    let _db = records();
    let row = |bind: &str| DbRow {
        id: "d2".into(), name: long_name(), project_id: "team-one".into(), agent_secret_ref: None, migrator_secret_ref: None,
        status: "active".into(), bind_role: Some(bind.into()),
    };
    assert_eq!(super::super::settle::own_roles(&row("support_agent")).expect("the records").bind(), Some("support_agent"));
    for kept in ["anon", "shop_agent", "pg_monitor"] {
        assert_eq!(super::super::settle::own_roles(&row(kept)).expect("the records").bind(), None, "{kept}");
    }
}

/// A role an agent made is refused as a bind role by its record alone, the
/// server's mark not looked at; the SQL-equal answer stays the records'.
#[test]
fn a_recorded_agent_made_role_is_refused_as_the_bind_role() {
    let _db = records();
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS db_roles (id TEXT PRIMARY KEY NOT NULL, database_id TEXT NOT NULL, name TEXT NOT NULL, pg_role TEXT NOT NULL, \
             state TEXT NOT NULL DEFAULT 'making', created_by TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);\n\
             INSERT INTO db_roles (id, database_id, name, pg_role, state, created_by, created_at, updated_at) VALUES ('r-loader', 'd2', 'loader', 'agent_loader', 'ready', 'agent', 1, 1);\n\
             INSERT INTO db_roles (id, database_id, name, pg_role, state, created_by, created_at, updated_at) VALUES ('r-old', 'd2', 'old', 'agent_old', 'dropped', 'agent', 1, 1);",
        )
        .expect("the roles agents made");
    }
    let k2 = K2Roles::load().expect("the records");
    assert!(k2.keeps("agent_loader") && !k2.free_for_a_new_role("agent_loader"), "on record: refused as a bind role");
    assert!(!k2.holds("agent_loader"), "the answer the SQL gives asks the server's mark too");
    assert!(!k2.keeps("agent_old") && k2.free_for_a_new_role("agent_old"), "dropped: not on record");
}

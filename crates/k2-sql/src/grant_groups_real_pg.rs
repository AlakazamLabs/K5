//! Real Postgres: each workspace's database login is its own. Sharing a
//! database, connecting an App to one, and binding a role leave every
//! login's password, and the databases it opens, as they were.
//!
//! `#[ignore]`, as `restore_real_pg.rs`: REALPG_GROUPS=1 and `REALPG_BIN`,
//! on a Linux compute node.

use crate::ops::{self, OpsError};
use crate::secrets::{MemSecretStore, SecretStore};
use crate::test_pg::{bin, check, run, Server};
use serde_json::Value;

static PORT: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5483);

/// A login over TCP with a password, as any client on the server's machine.
fn login(role: &str, pw: &str, db: &str, sql: &str) -> Result<String, String> {
    let p = PORT.to_string();
    run(
        &format!("{}/psql", bin()),
        &[
            "-X",
            "-q",
            "-tA",
            "-h",
            "127.0.0.1",
            "-p",
            &p,
            "-U",
            role,
            "-d",
            db,
            "-v",
            "ON_ERROR_STOP=1",
            "-c",
            sql,
        ],
        &[("PGPASSWORD", pw)],
        None,
    )
}

#[test]
#[ignore = "runs only with REALPG_GROUPS=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_login_is_its_own_workspaces() {
    assert_eq!(
        std::env::var("REALPG_GROUPS").as_deref(),
        Ok("1"),
        "REALPG_GROUPS=1 marks the throwaway job"
    );
    let (srv, _stop) = Server::start(*PORT, "grp");
    let major = srv.major();
    let _home = k2_core::test_env::TempHome::new();
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let _ = crate::host::ensure_standalone_test_vault();
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        for t in ["sql_grants", "sql_databases", "sql_clusters", "sql_server"] {
            conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
        }
        conn.execute(
            "INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', ?1, 'localhost', 1)",
            [major as i64],
        )
        .unwrap();
    }
    let secrets = MemSecretStore::default();
    let mut f = Vec::new();
    let mk = |tag: &str| {
        let dir = std::env::temp_dir().join(format!("k2-grp-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(k2_core::workspace_dot_dir(&dir).join("db/migrations")).unwrap();
        let path = dir.to_string_lossy().into_owned();
        let id = uuid::Uuid::new_v4().to_string();
        k2_core::db::shared()
            .lock()
            .execute(
                "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
                [&id, &format!("grp-{tag}-{}", &id[..6]), &path],
            )
            .unwrap();
        (id, path)
    };
    let ((a, path_a), (b, path_b)) = (mk("a"), mk("b"));
    let on = |run: &dyn Fn() -> Result<Value, OpsError>| {
        crate::routes::with_test_ops(srv, run).map_err(|e| e.hint().to_string())
    };
    let create = |p: &str| {
        on(&|| ops::create_database(srv, &secrets, p, 1, None, None)).expect("create")["name"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let (db_a, db_b) = (create(&a), create(&b));
    let (agent_a, agent_b) = (format!("{db_a}_agent"), format!("{db_b}_agent"));
    let pw_of = |db: &str| -> String {
        let sref: String = k2_core::db::shared()
            .lock()
            .query_row(
                "SELECT agent_secret_ref FROM sql_databases WHERE name = ?1",
                [db],
                |r| r.get(0),
            )
            .unwrap();
        secrets.resolve(&sref).unwrap().expect("a password")
    };
    let (pw_a, pw_b) = (pw_of(&db_a), pw_of(&db_b));
    // Each has a table of its own.
    let migrate = |p: &str, path: &str, n: &str, sql: &str| {
        let file = k2_core::workspace_dot_dir(std::path::Path::new(path))
            .join(format!("db/migrations/{n}.sql"));
        std::fs::write(&file, sql).unwrap();
        let r = on(&|| ops::migrate(srv, &secrets, p, path, None));
        if r.is_err() {
            std::fs::remove_file(&file).unwrap();
        }
        r
    };
    for (p, path) in [(&a, &path_a), (&b, &path_b)] {
        migrate(
            p,
            path,
            "0001_init",
            "CREATE TABLE own (v text); INSERT INTO own VALUES ('mine');",
        )
        .expect("migrate");
    }
    on(&|| ops::grant_access(srv, &secrets, None, &db_a, &b, "read", false, &[])).expect("grant");
    check(
        "B reads its own database",
        login(&agent_b, &pw_b, &db_b, "SELECT v FROM own;").as_deref() == Ok("mine"),
        "",
        &mut f,
    );
    check(
        "B reads the one shared with it",
        login(&agent_b, &pw_b, &db_a, "SELECT v FROM own;").as_deref() == Ok("mine"),
        "",
        &mut f,
    );

    // After each of these, B's login answers to its own password and to no
    // other, whatever was answered.
    let same = |what: &str, r: String, f: &mut Vec<String>| {
        let mine = login(&agent_b, &pw_b, &db_b, "SELECT v FROM own;");
        check(
            &format!("{what}: B's login keeps its password"),
            mine.as_deref() == Ok("mine"),
            format!("{mine:?} after {r}"),
            f,
        );
        let other = login(&agent_b, "another", &db_b, "SELECT v FROM own;");
        check(
            &format!("{what}: no other password opens B's database"),
            other.is_err(),
            format!("{other:?}"),
            f,
        );
        srv.su(
            "postgres",
            &format!("ALTER ROLE \"{agent_b}\" PASSWORD '{pw_b}';"),
        );
    };
    let as_b = format!("SET ROLE \"{agent_b}\"; ALTER ROLE \"{agent_b}\" PASSWORD 'another';");
    let r = migrate(&a, &path_a, "0002_direct", &format!("{as_b} RESET ROLE;"));
    same("a migration", format!("{r:?}"), &mut f);
    let quoted = as_b.replace('\'', "''");
    let r = migrate(
        &a,
        &path_a,
        "0003_do",
        &format!("DO $x$ BEGIN EXECUTE '{quoted}'; END $x$; RESET ROLE;"),
    );
    same("a migration's DO block", format!("{r:?}"), &mut f);
    let row = ops::target_row(&a, Some(&db_a)).unwrap();
    let (mig, mig_pw) = ops::migrator_creds(&secrets, &row).unwrap();
    let r = login(&mig, &mig_pw, &db_a, &as_b);
    same("a session of the migrate URL", format!("{r:?}"), &mut f);

    // An App's login on its workspace's own database.
    let target = ops::app_db_target(&a, &db_a).expect("target");
    let (group, app) = (format!("{db_a}_app_shop"), format!("{db_a}_app_shop_1"));
    ops::provision_app_roles(srv, &target, &group, &app, "app-pass").expect("connect");
    check(
        "the App reads its database",
        login(&app, "app-pass", &db_a, "SELECT v FROM own;").as_deref() == Ok("mine"),
        "",
        &mut f,
    );
    let r = login(
        &app,
        "app-pass",
        &db_a,
        &format!("SET ROLE \"{agent_a}\"; ALTER ROLE \"{agent_a}\" PASSWORD 'another';"),
    );
    let mine = login(&agent_a, &pw_a, &db_a, "SELECT v FROM own;");
    check(
        "an App's session: its workspace's login keeps its password",
        mine.as_deref() == Ok("mine"),
        format!("{mine:?} after {r:?}"),
        &mut f,
    );
    srv.su(
        "postgres",
        &format!("ALTER ROLE \"{agent_a}\" PASSWORD '{pw_a}';"),
    );

    // A bind role is the database's own, never one Postgres or another
    // database has.
    for role in [
        "pg_execute_server_program".to_string(),
        format!("{db_b}_migrator"),
        agent_b.clone(),
    ] {
        let r = on(&|| ops::bind_role(srv, Some(&db_a), None, &role));
        let may = srv.su(
            "postgres",
            &format!("SELECT pg_has_role('{agent_a}', '{role}', 'MEMBER');"),
        );
        check(
            &format!("bind refuses {}", role.replace(&db_b, "B")),
            r.is_err() && may == ["f"],
            format!("{r:?} {may:?}"),
            &mut f,
        );
        srv.su(
            "postgres",
            &format!("REVOKE \"{role}\" FROM \"{agent_a}\";"),
        );
    }
    k2_core::db::shared()
        .lock()
        .execute("UPDATE sql_databases SET bind_role = NULL", [])
        .unwrap();

    // Every login here, and the other logins it may act as: none but a
    // migrator's own database login.
    let reach = || {
        srv.su(
            "postgres",
            "SELECT l.rolname || ' > ' || r.rolname FROM pg_roles l, pg_roles r WHERE l.rolcanlogin AND NOT l.rolsuper AND r.rolcanlogin \
             AND l.oid <> r.oid AND pg_has_role(l.oid, r.oid, 'SET') \
             AND NOT (l.rolname LIKE '%\\_migrator' AND r.rolname = regexp_replace(l.rolname, '_migrator$', '_agent')) ORDER BY 1;",
        )
    };
    check(
        "no login may act as another's",
        reach().is_empty(),
        reach(),
        &mut f,
    );

    // What sharing gives stays what it was: a right and a policy an App's
    // migration writes for the workspace's login hold on its own sessions
    // and on the App-session lane (the migrator, acting as the grant's role).
    let group_b = ops::groups::group_role(&db_a, &b);
    migrate(
        &a,
        &path_a,
        "0004_docs",
        &format!(
            "CREATE TABLE docs (id int, body text); INSERT INTO docs VALUES (1, 'shown'), (2, 'hidden'); ALTER TABLE docs ENABLE ROW LEVEL SECURITY;\n\
             CREATE POLICY shown ON docs FOR SELECT TO \"{agent_b}\" USING (id = 1);\n\
             CREATE TABLE log (line text); GRANT INSERT ON log TO \"{agent_b}\";"
        ),
    )
    .expect("migrate");
    let lane = |sql: &str| {
        login(
            &mig,
            &mig_pw,
            &db_a,
            &format!("SET ROLE \"{group_b}\"; {sql}"),
        )
    };
    let uses = |what: &str, f: &mut Vec<String>| {
        let (own, on_lane) = (
            login(&agent_b, &pw_b, &db_a, "SELECT body FROM docs;"),
            lane("SELECT body FROM docs;"),
        );
        check(
            &format!("{what}: a policy for the login applies on both"),
            own.as_deref() == Ok("shown") && on_lane == own,
            format!("{own:?} {on_lane:?}"),
            f,
        );
        let (own, on_lane) = (
            login(&agent_b, &pw_b, &db_a, "INSERT INTO log VALUES ('x');"),
            lane("INSERT INTO log VALUES ('x');"),
        );
        check(
            &format!("{what}: a right given by a migration holds on both"),
            own.is_ok() && on_lane.is_ok(),
            format!("{own:?} {on_lane:?}"),
            f,
        );
        let more = login(&agent_b, &pw_b, &db_a, "INSERT INTO own VALUES ('x');");
        check(
            &format!("{what}: and nothing more"),
            more.as_ref()
                .is_err_and(|e| e.contains("permission denied")),
            &more,
            f,
        );
    };
    uses("shared", &mut f);

    // An App of B's, connected to A's database: that one, not B's others.
    let granted = ops::app_db_target(&b, &db_a).expect("target");
    let (group_2, app_2) = (format!("{db_a}_app_desk"), format!("{db_a}_app_desk_1"));
    ops::provision_app_roles(srv, &granted, &group_2, &app_2, "app-pass").expect("connect");
    let r = login(&app_2, "app-pass", &db_a, "SELECT v FROM own;");
    check(
        "B's App reads the shared database",
        r.as_deref() == Ok("mine"),
        &r,
        &mut f,
    );
    let r = login(&app_2, "app-pass", &db_b, "SELECT v FROM own;");
    check(
        "B's App opens no other database of B's",
        r.is_err(),
        &r,
        &mut f,
    );

    // A bind role of the database's own, for its sessions and its Apps.
    let connected = |group: &str, app: &str, from: &str, ws: &str| {
        k2_core::db::shared()
            .lock()
            .execute(
                "INSERT INTO app_db_connections (app_id, database_name, database_project, group_role, login_role, inherit_from, created_by, created_at) \
                 VALUES (?1, ?2, ?3, ?1, ?4, ?5, 'owner', 1)",
                [group, &db_a, ws, app, from],
            )
            .unwrap();
    };
    connected(&group, &app, &agent_a, &a);
    connected(&group_2, &app_2, &granted.inherit_from, &a);
    let takes = |role: &str| {
        login(
            &app,
            "app-pass",
            &db_a,
            &format!("SET ROLE {role}; SELECT current_user;"),
        )
    };
    on(&|| ops::bind_role(srv, Some(&db_a), None, "desk_rw")).expect("bind");
    check(
        "an App may act as its database's bind role",
        takes("desk_rw").as_deref() == Ok("desk_rw"),
        takes("desk_rw"),
        &mut f,
    );
    on(&|| ops::bind_role(srv, Some(&db_a), None, "desk_rw")).expect("bind again");
    on(&|| ops::bind_role(srv, Some(&db_a), None, "desk_ro")).expect("another");
    check(
        "a new bind role takes the old one's place",
        takes("desk_ro").is_ok() && takes("desk_rw").is_err(),
        format!("{:?} {:?}", takes("desk_ro"), takes("desk_rw")),
        &mut f,
    );
    let r = on(&|| ops::bind_role(srv, Some(&db_a), None, "desk_rw"));
    check(
        "a role that exists already is not taken for one",
        r.as_ref().is_err_and(|e| e.contains("exists")),
        &r,
        &mut f,
    );

    // Bound already to a role with powers of Postgres's own: it
    // stays as it is, and binding it again is refused with the reason.
    srv.su(
        "postgres",
        "CREATE ROLE old_signal NOLOGIN; GRANT pg_signal_backend TO old_signal; CREATE ROLE old_rls NOLOGIN BYPASSRLS; CREATE ROLE old_both NOLOGIN; GRANT old_rls TO old_both;",
    );
    for (role, why) in [
        ("old_signal", "pg_signal_backend"),
        ("old_rls", "BYPASSRLS"),
        ("old_both", "old_rls: BYPASSRLS"),
    ] {
        let held = |set: bool| {
            if set {
                srv.su("postgres", &format!("GRANT {role} TO \"{agent_a}\";"));
            }
            srv.su("postgres", &format!("SELECT count(*) FROM pg_auth_members WHERE roleid = '{role}'::regrole ORDER BY 1;"))
        };
        k2_core::db::shared()
            .lock()
            .execute(
                "UPDATE sql_databases SET bind_role = ?1 WHERE name = ?2",
                [role, db_a.as_str()],
            )
            .unwrap();
        let before = held(true);
        let r = on(&|| ops::bind_role(srv, Some(&db_a), None, role));
        check(
            &format!("bound again: {role} is refused, with the reason"),
            r.as_ref()
                .is_err_and(|e| e.contains(why) && e.contains("still bound")),
            &r,
            &mut f,
        );
        ops::provision_app_roles(srv, &target, &group, &app, "app-pass").expect("connect");
        crate::routes::with_test_ops(srv, || ops::groups::boot(srv, &secrets));
        check(
            &format!("{role}: no one new holds it, and the login still does"),
            held(false) == before,
            held(false),
            &mut f,
        );
        check(
            &format!("{role}: an App doesn't get it"),
            takes(role).is_err(),
            takes(role),
            &mut f,
        );
        srv.su("postgres", &format!("REVOKE {role} FROM \"{agent_a}\";"));
    }
    k2_core::db::shared()
        .lock()
        .execute(
            "UPDATE sql_databases SET bind_role = 'desk_ro' WHERE name = ?1",
            [&db_a],
        )
        .unwrap();
    crate::routes::with_test_ops(srv, || ops::groups::boot(srv, &secrets));

    // Rights kept on the logins themselves, as an older dump has them, of
    // grants on record on their own roles: the next start sets them so.
    let state = || {
        srv.su(
            &db_a,
            "SELECT r.rolname || ' ' || m.rolname || ' ' || x.inherit_option || ' ' || x.set_option FROM pg_auth_members x JOIN pg_roles r ON r.oid = x.roleid \
                 JOIN pg_roles m ON m.oid = x.member WHERE m.rolname LIKE 'ws\\_%' \
                 UNION ALL SELECT 'acl ' || c.relname || ' ' || array_to_string(ARRAY(SELECT a::text FROM unnest(c.relacl) a ORDER BY 1), ',') FROM pg_class c \
                 WHERE c.relnamespace = 'public'::regnamespace AND c.relkind = 'r' AND c.relname NOT LIKE '\\_k2\\_%' \
                 UNION ALL SELECT 'default ' || defaclobjtype::text || ' ' || array_to_string(ARRAY(SELECT a::text FROM unnest(defaclacl) a ORDER BY 1), ',') FROM pg_default_acl \
                 UNION ALL SELECT 'policy ' || policyname || ' ' || array_to_string(ARRAY(SELECT r::text FROM unnest(roles) r ORDER BY 1), ',') FROM pg_policies WHERE tablename = 'docs' \
                 ORDER BY 1;",
        )
    };
    let now = state();
    let older = || {
        srv.su(
            &db_a,
            &format!(
                "REVOKE ALL ON ALL TABLES IN SCHEMA public FROM \"{group_b}\"; REVOKE ALL ON ALL SEQUENCES IN SCHEMA public FROM \"{group_b}\"; \
                 REVOKE ALL ON SCHEMA public FROM \"{group_b}\"; \
                 ALTER DEFAULT PRIVILEGES FOR ROLE \"{mig}\" IN SCHEMA public REVOKE ALL ON TABLES FROM \"{group_b}\"; \
                 ALTER DEFAULT PRIVILEGES FOR ROLE \"{mig}\" IN SCHEMA public REVOKE ALL ON SEQUENCES FROM \"{group_b}\"; \
                 ALTER POLICY shown ON docs TO \"{agent_b}\"; DROP ROLE \"{group_b}\"; \
                 SET ROLE \"{mig}\"; GRANT USAGE ON SCHEMA public TO \"{agent_b}\"; GRANT SELECT ON own, docs, log TO \"{agent_b}\"; GRANT INSERT ON log TO \"{agent_b}\"; \
                 ALTER DEFAULT PRIVILEGES IN SCHEMA public GRANT SELECT ON TABLES TO \"{agent_b}\"; \
                 ALTER DEFAULT PRIVILEGES IN SCHEMA public GRANT SELECT ON SEQUENCES TO \"{agent_b}\"; RESET ROLE; \
                 GRANT \"{agent_b}\" TO \"{mig}\"; GRANT \"{agent_a}\" TO \"{group}\" WITH SET TRUE; GRANT \"{agent_b}\" TO \"{group_2}\";"
            ),
        );
        // The records stay as this version keeps them (the grant moved, its
        // App on the grant's role): the rights are as an older dump has them.
    };
    older();
    check(
        "before the start: the grants are on the logins",
        reach().len() >= 3,
        reach(),
        &mut f,
    );
    for pass in ["the next start", "the start after"] {
        let said = crate::routes::with_test_ops(srv, || ops::groups::boot(srv, &secrets));
        let got = state();
        check(
            &format!("{pass}: the roles are as this version makes them"),
            got == now,
            format!("{said:?} {got:?} {now:?}"),
            &mut f,
        );
        check(
            &format!("{pass}: no login may act as another's"),
            reach().is_empty(),
            reach(),
            &mut f,
        );
        uses(pass, &mut f);
        let r = login(&app_2, "app-pass", &db_a, "SELECT v FROM own;");
        check(
            &format!("{pass}: B's App still reads the shared database"),
            r.as_deref() == Ok("mine"),
            &r,
            &mut f,
        );
        let from: String = k2_core::db::shared()
            .lock()
            .query_row(
                "SELECT inherit_from FROM app_db_connections WHERE group_role = ?1",
                [&group_2],
                |r| r.get(0),
            )
            .unwrap();
        check(
            &format!("{pass}: and is on record with the grant's role"),
            from == group_b,
            &from,
            &mut f,
        );
    }
    // A role of that name that isn't the grant's is left alone.
    older();
    srv.su("postgres", &format!("CREATE ROLE \"{group_b}\" LOGIN;"));
    let said = crate::routes::with_test_ops(srv, || ops::groups::boot(srv, &secrets));
    let r = login(&agent_b, &pw_b, &db_a, "SELECT v FROM own;");
    check(
        "a login with the role's name: not used, said, and the grant still works",
        said.len() == 1 && r.as_deref() == Ok("mine"),
        format!("{said:?} {r:?}"),
        &mut f,
    );
    srv.su("postgres", &format!("DROP ROLE \"{group_b}\";"));
    crate::routes::with_test_ops(srv, || ops::groups::boot(srv, &secrets));
    check(
        "once it is gone, the next start finishes",
        state() == now,
        state(),
        &mut f,
    );

    // A password changed by hand goes on working after a start. Only the
    // command sets K2's again, and says first what stops working.
    srv.su(
        "postgres",
        &format!("ALTER ROLE \"{agent_b}\" PASSWORD 'another';"),
    );
    let said = crate::routes::with_test_ops(srv, || ops::groups::boot(srv, &secrets));
    let by_hand = || login(&agent_b, "another", &db_b, "SELECT v FROM own;").as_deref() == Ok("mine");
    let k2s = || login(&agent_b, &pw_b, &db_b, "SELECT v FROM own;").as_deref() == Ok("mine");
    check("a password changed by hand works after a start, and it is said", by_hand() && !k2s() && said.len() == 1, &said, &mut f);
    let reset = |who: Option<&str>, yes: bool| {
        crate::routes::with_test_ops(srv, || ops::passwords::reset(srv, &secrets, who, &agent_b, yes)).map_err(|e| e.code().to_string())
    };
    let open = k2_core::bg_proc::command(format!("{}/psql", bin()))
        .args(["-X", "-h", "127.0.0.1", "-p", &PORT.to_string(), "-U", &agent_b, "-d", &db_b, "-c", "SELECT pg_sleep(30);"])
        .env("PGPASSWORD", "another")
        .env("PGAPPNAME", "nightly report")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    let mut open = open.expect("psql");
    for _ in 0..50 {
        if srv.su("postgres", "SELECT count(*) FROM pg_stat_activity WHERE application_name = 'nightly report';") == ["1"] {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let r = reset(Some(&b), false);
    let note = r.as_ref().map(|v| v["note"].as_str().unwrap_or("").to_string()).unwrap_or_default();
    check("without --yes nothing changes", by_hand() && r.as_ref().is_ok_and(|v| v["changed"] == false), &r, &mut f);
    check("and it says who would be refused, and the command", note.contains("nightly report (1)") && note.contains(&format!("db reset-password {agent_b} --yes")), &note, &mut f);
    let r = reset(Some(&a), true);
    check("another workspace's agent may not", r.as_ref().is_err_and(|c| c == "forbidden") && by_hand(), &r, &mut f);
    let r = reset(Some(&b), true);
    check("the workspace's own agent may: the vault's works, the other one doesn't", r.as_ref().is_ok_and(|v| v["changed"] == true) && k2s() && !by_hand(), &r, &mut f);
    let still = srv.su("postgres", "SELECT count(*) FROM pg_stat_activity WHERE application_name = 'nightly report';");
    check("an open session stays", still == ["1"], &still, &mut f);
    let _ = open.kill();
    let _ = open.wait();
    let r = reset(Some(&b), true);
    check("once more: nothing to do", r.as_ref().is_ok_and(|v| v["changed"] == false), &r, &mut f);

    // Taken back: nothing of it is left but the policy's name for it.
    on(&|| ops::revoke_access(srv, None, &db_a, &b)).expect("revoke");
    let r = login(&agent_b, &pw_b, &db_a, "SELECT v FROM own;");
    check(
        "taken back: B doesn't open the database",
        r.is_err(),
        &r,
        &mut f,
    );
    let left = srv.su(
        &db_a,
        &format!(
            "SELECT 'member ' || pg_get_userbyid(x.member) FROM pg_auth_members x WHERE pg_get_userbyid(x.roleid) = '{group_b}' \
             UNION ALL SELECT c.relname::text FROM pg_class c, aclexplode(c.relacl) a WHERE pg_get_userbyid(a.grantee) IN ('{group_b}', '{agent_b}');"
        ),
    );
    check(
        "taken back: no member and no right is left",
        left.is_empty(),
        &left,
        &mut f,
    );
    on(&|| ops::grant_access(srv, &secrets, None, &db_a, &b, "read", false, &[]))
        .expect("grant again");
    let r = login(&agent_b, &pw_b, &db_a, "SELECT v FROM own;");
    check(
        "given again: B reads it",
        r.as_deref() == Ok("mine"),
        &r,
        &mut f,
    );
    let r = on(&|| ops::drop_database(srv, &a));
    check("no drop while Apps use it", r.as_ref().is_err_and(|e| e.contains("an App still uses")), &r, &mut f);
    k2_core::db::shared().lock().execute("DELETE FROM app_db_connections", []).expect("the Apps came off");
    on(&|| ops::drop_database(srv, &a)).expect("drop");
    let left = srv.su(
        "postgres",
        &format!("SELECT rolname FROM pg_roles WHERE rolname = '{group_b}';"),
    );
    check(
        "a dropped database's grant roles go too",
        left.is_empty(),
        &left,
        &mut f,
    );

    for p in [path_a, path_b] {
        let _ = std::fs::remove_dir_all(p);
    }
    assert!(
        f.is_empty(),
        "{} check(s) failed:\n{}",
        f.len(),
        f.join("\n")
    );
}

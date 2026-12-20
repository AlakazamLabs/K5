//! Real Postgres: who a role is a member of, what it owns and who may open
//! the database, after a restore, a switch, a revoke and a first start: what
//! the server's records say, however a role came by the rest.
//!
//! `#[ignore]`: REALPG_RESTORE=1 and `REALPG_BIN`, on a Linux compute node;
//! `bash scripts/test/db-restore-drills.sh restore`.

use super::*;

/// The names an App's roles have on a database with a long name.
fn app_names(db: &str, tag: &str) -> (String, String) {
    let g = format!("{}_app_{tag}", &db[..41]);
    (g.clone(), format!("{g}__g1"))
}

/// `w`'s App `app` on the database, with roles named as the server names
/// them; `on_record`: and its connection kept.
fn connect_as(x: &Fx, w: &Ws, app: &str, login: &str, group: &str, on_record: bool) {
    let target = ops::app_db_target(&w.id, DB).expect("target");
    x.on(|| ops::provision_app_roles(x.rig, &target, group, login, "app-pass")).expect("connect");
    if on_record {
        k2_core::db::shared()
            .lock()
            .execute(
                "INSERT OR REPLACE INTO app_db_connections (app_id, database_name, database_project, group_role, login_role, inherit_from, created_by, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'owner', 1)",
                [app, DB, &x.a.id, group, login, &target.inherit_from],
            )
            .unwrap();
    }
}

/// `member > role inherit set admin`, a line each, for `role`'s members.
fn members(srv: &Server, role: &str) -> Vec<String> {
    srv.su(
        "postgres",
        &format!("SELECT pg_get_userbyid(member) || ' ' || inherit_option || ' ' || set_option || ' ' || admin_option FROM pg_auth_members WHERE pg_get_userbyid(roleid) = '{role}' ORDER BY 1;"),
    )
}

fn settle(x: &Fx) -> Result<(), String> {
    let row = ops::target_row(&x.a.id, Some(DB)).unwrap();
    let cl = cluster::for_db(DB).unwrap();
    x.on(|| ops::settle::settle(x.rig, &row, &cl, false, true)).map(|_| ()).map_err(|e| e.hint().to_string())
}

/// Whose each object named `theirs%` is, with how it runs.
fn owners(srv: &Server) -> Vec<String> {
    srv.su(
        DB,
        "SELECT 'rel ' || c.relname || ' ' || pg_get_userbyid(c.relowner) || ' ' || coalesce(array_to_string(c.reloptions, ','), '') FROM pg_class c WHERE c.relname LIKE 'theirs%' AND c.relkind IN ('r', 'v', 'S')\n\
         UNION ALL SELECT 'fn ' || p.proname || ' ' || pg_get_userbyid(p.proowner) || ' ' || p.prosecdef FROM pg_proc p WHERE p.proname LIKE 'theirs%'\n\
         UNION ALL SELECT 'lo ' || pg_get_userbyid(l.lomowner) FROM pg_largeobject_metadata l\n\
         UNION ALL SELECT 'schema ' || pg_get_userbyid(n.nspowner) FROM pg_namespace n WHERE n.nspname = 'theirs' ORDER BY 1;",
    )
}

/// Objects `who` makes itself: a table with a sequence, a view of a table it
/// can't read, a function that runs as its owner, a large object, a schema.
fn make_things(srv: &Server, who: &str) {
    srv.su(DB, &format!("GRANT USAGE, CREATE ON SCHEMA app TO \"{who}\"; GRANT CREATE ON DATABASE \"{DB}\" TO \"{who}\";"));
    srv.su(DB, &format!(
        "SET ROLE \"{who}\"; CREATE TABLE app.theirs (id serial, v text); INSERT INTO app.theirs (v) VALUES ('t');\n\
         CREATE VIEW app.theirs_view AS SELECT s FROM app.secret;\n\
         CREATE FUNCTION app.theirs_fn() RETURNS text LANGUAGE sql SECURITY DEFINER AS 'SELECT current_user::text';\n\
         CREATE SCHEMA theirs; SELECT lo_create(0); RESET ROLE;"
    ));
}

fn all_of(v: &[String], who: &str) -> bool {
    v.len() == 6 && v.iter().all(|l| l.contains(&format!(" {who}")))
}

#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_password_is_set_by_its_databases_owner() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    // A's default database is handed over; its login keeps A's name.
    let db = ops::pg_ident_for_project(&x.a.id);
    x.create(&db);
    let (new_owner, third) = (ws("new"), ws("third"));
    let live = format!("{db}_agent");
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        conn.execute("UPDATE sql_databases SET project_id = ?1 WHERE name = ?2", [&new_owner.id, &db]).unwrap();
        // And A has a grant on a third workspace's database, older than it.
        conn.execute("UPDATE sql_databases SET project_id = ?1, created_at = 1 WHERE name = ?2", [third.id.as_str(), DB]).unwrap();
        conn.execute(
            "INSERT INTO sql_grants (database_id, project_id, level, can_manage, agent_secret_ref, created_at, updated_at) \
             SELECT d.id, ?1, 'read', 0, (SELECT agent_secret_ref FROM sql_databases WHERE name = ?2), 1, 1 FROM sql_databases d WHERE d.name = ?3",
            [x.a.id.as_str(), &db, DB],
        )
        .unwrap();
    }
    srv.su("postgres", &format!("ALTER ROLE \"{live}\" PASSWORD 'by-hand';"));
    let by_hand = || login(*PORT, &live, "by-hand", &db, "SELECT 1;").as_deref() == Ok("1");
    let reset = |who: &Ws| x.on(|| ops::passwords::reset(srv, &x.secrets, Some(&who.id), &live, true)).map_err(|e| format!("{} {}", e.code(), e.hint()));
    let r = reset(&x.a);
    check("the workspace whose name it has can't set it", r.is_err() && by_hand(), &r, &mut f);
    let r = reset(&third);
    check("nor one that shares a database with that workspace", r.is_err() && by_hand(), &r, &mut f);
    let r = reset(&new_owner);
    check("its database's owner can", r.as_ref().is_ok_and(|v| v["changed"] == true) && !by_hand(), &r, &mut f);
    done(x, vec![&new_owner, &third], f);
}

#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_only_those_on_record_are_members() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", SCHEMA);
    let (one, two, gone) = (ws("one"), ws("two"), ws("gone"));
    x.grant(DB, &one, "write", false, &[]).expect("grant");
    x.grant(DB, &two, "read", false, &[]).expect("grant");
    x.grant(DB, &gone, "read", false, &[]).expect("grant");
    x.on(|| ops::revoke_access(x.rig, Some(&x.a.id), DB, &gone.id)).expect("revoke");
    x.on(|| ops::bind_role(x.rig, Some(DB), None, "desk_rw")).expect("bind");
    let (agent, mig) = (format!("{DB}_agent"), format!("{DB}_migrator"));

    // The owner's App, and a login named like one of its own; and an App
    // that isn't connected any more. Neither of the latter two is on record:
    // they are the owner's, whatever their names.
    let (desk, desk1) = app_names(DB, "00000000aa");
    let desk2 = format!("{desk}__g2");
    connect_as(&x, &x.a, "desk", &desk1, &desk, false);
    connect_as(&x, &x.a, "desk", &desk2, &desk, true);
    let (shop, shop1) = app_names(DB, "00000000bb");
    connect_as(&x, &two, "shop", &shop1, &shop, false);
    let app = |login_: &str, sql: &str| login(*PORT, login_, "app-pass", DB, sql);
    assert_eq!(app(&shop1, "SELECT count(*) FROM people;").as_deref(), Ok("1"), "it can");

    let (g1, rg) = (group(DB, &one), role(&gone));
    srv.su("postgres", &format!(
        "CREATE ROLE helper NOLOGIN; GRANT \"{agent}\" TO helper; GRANT helper TO \"{rg}\" WITH INHERIT TRUE;\n\
         CREATE ROLE \"shared_apps__ws_0123456789\" NOLOGIN; GRANT \"shared_apps__ws_0123456789\", \"{shop}\" TO \"{mig}\";\n\
         CREATE ROLE giver NOLOGIN; GRANT \"{g1}\" TO giver WITH ADMIN OPTION;\n\
         GRANT \"{g1}\" TO \"{r1}\" WITH ADMIN OPTION; GRANT \"{g1}\" TO \"{r1}\" WITH SET TRUE GRANTED BY giver;\n\
         GRANT \"{g1}\" TO \"{rg}\"; ALTER ROLE desk_rw CREATEDB;",
        r1 = role(&one)
    ));
    // The Supabase layer's roles, as the whole cluster shares them.
    let layer = k2_root_proto::k2_auth::authenticator_role(DB).unwrap();
    srv.su("postgres", &format!(
        "CREATE ROLE anon NOLOGIN; CREATE ROLE authenticated NOLOGIN; CREATE ROLE service_role NOLOGIN BYPASSRLS; CREATE ROLE \"{layer}\" LOGIN;\n\
         GRANT service_role, authenticated TO \"{layer}\"; GRANT authenticated TO \"{mig}\"; GRANT service_role TO \"{rg}\", \"{}\", \"{agent}\", helper;",
        role(&two)
    ));
    srv.su(DB, &format!(
        "CREATE SCHEMA auth; DO $$ BEGIN EXECUTE format('COMMENT ON SCHEMA auth IS %L', (SELECT m FROM unnest(ARRAY[{}]) m LIMIT 1)); END $$;",
        k2_root_proto::k2_auth::auth_schema_marks_sql().trim_matches(['(', ')'])
    ));
    super::layer_on_record(DB);
    let connects = |r: &str| srv.su("postgres", &format!("SELECT has_database_privilege('{r}', '{DB}', 'CONNECT');")) == ["t"];
    assert!(connects(&rg), "through a role made by hand");

    let has = |role_: &str, member: &str| members(srv, role_).iter().any(|m| m.starts_with(&format!("{member} ")));
    // giver is a role made by hand, so it isn't a member the server may
    // take away by itself: the step says so, and changes nothing.
    let r = settle(&x);
    check("a member made by hand is said, not taken", r.as_ref().is_err_and(|e| e.contains("is not this database's grant role")) && members(srv, &g1).iter().any(|m| m.starts_with("giver ")), format!("{r:?}"), &mut f);
    srv.su("postgres", &format!("REVOKE \"{g1}\" FROM giver CASCADE; GRANT \"{g1}\" TO \"{}\" WITH ADMIN OPTION, SET TRUE;", role(&one)));
    let g2 = group(DB, &two);
    let r = settle(&x);
    check("so is an App's role without a record", r.as_ref().is_err_and(|e| e.contains(&g2)) && has(&g2, &shop), format!("{r:?}"), &mut f);
    // Its owner takes it away: from the grant's role, the login, and the
    // database's door.
    srv.su("postgres", &format!("REVOKE \"{g2}\", \"{}\" FROM \"{shop}\" CASCADE; REVOKE CONNECT ON DATABASE \"{DB}\" FROM \"{shop}\";", role(&two)));

    let r = settle(&x);
    check("it is set", r.is_ok(), &r, &mut f);
    check("a workspace has its grant's role as granted, and may not pass it on", members(srv, &g1).contains(&format!("{} true false false", role(&one))) && members(srv, &g1).len() == 2, members(srv, &g1), &mut f);
    check("one without a grant gets nowhere through a role made by hand", !connects(&rg) && !has("helper", &rg) && has(&agent, "helper"), format!("{:?}", members(srv, "helper")), &mut f);
    check("an App not on record has nothing once its owner took it away", !connects(&shop1) && !has(&g2, &shop) && app(&shop1, "SELECT 1;").is_err(), members(srv, &g2), &mut f);
    check("a login named like an App's, not on record, is left as it is", has(&desk, &desk1) && app(&desk1, "SELECT count(*) FROM people;").as_deref() == Ok("1"), members(srv, &desk), &mut f);
    let (listed, _) = x.on(|| ops::ungranted::report(x.rig));
    let words = serde_json::to_string(&listed).unwrap();
    check("and the doctor says whose they are", [&desk1, &shop, &shop1].iter().all(|r| words.contains(&format!("{r} has a name like"))), &words, &mut f);
    check("the App's login now works", app(&desk2, "SELECT count(*) FROM people;").as_deref() == Ok("1"), app(&desk2, "SELECT 1;"), &mut f);
    check("a bind role with powers of Postgres's own is nobody's", members(srv, "desk_rw").is_empty(), members(srv, "desk_rw"), &mut f);
    let of_mig = member_of(srv, &mig);
    check("the migrator acts as the grants' roles and its own login, and keeps what the owner gave it", of_mig.contains(&shop) && of_mig.contains(&"shared_apps__ws_0123456789".to_string()) && of_mig.contains(&g1), &of_mig, &mut f);
    let service: Vec<String> = srv.su("postgres", "SELECT pg_get_userbyid(member) FROM pg_auth_members WHERE pg_get_userbyid(roleid) = 'service_role' ORDER BY 1;");
    let mut want = vec![layer.clone(), "helper".to_string()];
    want.sort();
    let mut got = service.clone();
    got.sort();
    check("the layer's service_role is its login's alone among the server's roles", got == want, &service, &mut f);
    check("and its other roles are as they were", has("authenticated", &layer) && has("authenticated", &mig), members(srv, "authenticated"), &mut f);
    for (w, sql) in [(&one, "INSERT INTO people VALUES (7, 'x') RETURNING id;"), (&two, "SELECT 7;")] {
        let r = login(*PORT, &role(w), &x.pw(w), DB, sql);
        check(&format!("{} works as granted", w.name), r.as_deref() == Ok("7"), &r, &mut f);
    }
    done(x, vec![&one, &two, &gone], f);
}

#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_what_a_workspace_made_is_the_databases_once_its_grant_is_gone() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", SCHEMA);
    let (one, two, never) = (ws("one"), ws("two"), ws("never"));
    let (mig, r1, r2) = (format!("{DB}_migrator"), role(&one), role(&two));
    let runs_as_caller = |v: &[String]| v.iter().any(|l| l.contains("theirs_fn") && l.ends_with(" false")) && v.iter().any(|l| l.contains("theirs_view") && l.contains("security_invoker=true"));
    let clear = || {
        srv.su(DB, "DROP TABLE IF EXISTS app.theirs CASCADE; DROP VIEW IF EXISTS app.theirs_view; DROP FUNCTION IF EXISTS app.theirs_fn(); DROP SCHEMA IF EXISTS theirs; SELECT lo_unlink(oid) FROM pg_largeobject_metadata;");
    };

    // A revoke.
    x.grant(DB, &two, "write", false, &[]).expect("grant");
    make_things(srv, &r2);
    assert!(all_of(&owners(srv), &r2), "{:?}", owners(srv));
    let r = x.on(|| ops::revoke_access(x.rig, Some(&x.a.id), DB, &two.id));
    let now = owners(srv);
    check("a revoke: what it made is the database's own", r.is_ok() && all_of(&now, &mig), format!("{now:?} {r:?}"), &mut f);
    check("and a function or view of it runs as its caller", runs_as_caller(&now), &now, &mut f);
    check("the answer names it", r.as_ref().is_ok_and(|v| v["ownedByTheDatabase"].to_string().contains("app.theirs")), &r, &mut f);
    check("it holds nothing there", written(srv, DB, &[&r2]).is_empty(), written(srv, DB, &[&r2]), &mut f);
    clear();

    // A restore and a switch share this step. Another database's migrator
    // made some too: its own database stays its own.
    x.create(DB2);
    let mig2 = format!("{DB2}_migrator");
    srv.su("postgres", "CREATE ROLE maker NOLOGIN;");
    for who in [&r2, &mig2] {
        make_things(srv, who);
        srv.su(DB, "CREATE TABLE app.by_hand (id int); ALTER TABLE app.by_hand OWNER TO maker;");
        let r = settle(&x);
        let now = owners(srv);
        check(&format!("set again: what {who} made is the database's own"), r.is_ok() && all_of(&now, &mig) && runs_as_caller(&now), format!("{now:?} {r:?}"), &mut f);
        let of = srv.su("postgres", &format!("SELECT pg_get_userbyid(datdba) FROM pg_database WHERE datname = '{DB2}';"));
        check("and the other database keeps its owner", of == [mig2.clone()], &of, &mut f);
        let by_hand = srv.su(DB, "SELECT pg_get_userbyid(relowner) FROM pg_class WHERE relname = 'by_hand';");
        check("a role made by hand keeps what it owns", by_hand == ["maker"], &by_hand, &mut f);
        srv.su(DB, "DROP TABLE app.by_hand;");
        clear();
    }
    srv.su(DB, "CREATE TABLE app.by_hand (id int); ALTER TABLE app.by_hand OWNER TO maker;");
    let row = ops::target_row(&x.a.id, Some(DB)).unwrap();
    let said = x.on(|| ops::settle::settle(x.rig, &row, &cluster::for_db(DB).unwrap(), true, true)).map(|s| {
        let mut v = json!({});
        (s.tell(&row, &mut v), v)
    });
    check("and the answer says so", said.as_ref().is_ok_and(|(_, v)| v["rightsKept"].as_array().is_some_and(|a| a.iter().any(|k| k["role"] == "maker" && k["rights"] == "OWNER"))), format!("{:?}", said.map_err(|e| e.hint().to_string())), &mut f);
    srv.su(DB, "DROP TABLE app.by_hand;");

    // A first start. One has a grant: what it made stays its own, and its
    // App, which uses the grant's role now, still reads and writes it.
    x.grant(DB, &one, "write", false, &[]).expect("grant");
    let (g, l) = connect(&x, &one, "one");
    older(&x, &one, &g);
    make_things(srv, &r1);
    let writes = || login(*PORT, &l, "app-pass", DB, "INSERT INTO app.theirs (v) VALUES ('a'); SELECT count(*) > 0 FROM app.theirs;");
    check("before the start its App writes it", writes().as_deref() == Ok("t"), writes(), &mut f);
    let start = || x.on(|| ops::groups::boot(x.rig, &x.secrets));
    let said = start();
    check("after it too", writes().as_deref() == Ok("t") && member_of(srv, &g) == [group(DB, &one)], format!("{:?} {said:?}", writes()), &mut f);
    check("and it is still its own", all_of(&owners(srv), &r1), owners(srv), &mut f);

    // Its grant went off the record while the server kept a sign of it.
    srv.su("postgres", &format!("GRANT \"{r1}\" TO \"{mig}\";"));
    k2_core::db::shared().lock().execute("DELETE FROM sql_grants WHERE project_id = ?1", [&one.id]).unwrap();
    let rights = || written(srv, DB, &[&r1, &group(DB, &one)]);
    let had = rights();
    assert!(!had.is_empty());
    let said = start();
    check("a start after its grant is gone, while a function and a view run with its rights: all of it stays", all_of(&owners(srv), &r1) && rights() == had, format!("{:?} {:?} was {had:?} {said:?}", owners(srv), rights()), &mut f);
    let (found, _) = x.on(|| ops::ungranted::report(x.rig));
    let words = serde_json::to_string(&found).unwrap();
    check("and db doctor lists both", words.contains("app.theirs_fn()") && words.contains("view app.theirs_view"), &words, &mut f);
    srv.su(DB, "DROP FUNCTION app.theirs_fn(); DROP VIEW app.theirs_view;");
    let said = start();
    let now = owners(srv);
    check("without them the rest is the database's own at the next start", now.len() == 4 && now.iter().all(|l| l.contains(&format!(" {mig}"))), format!("{now:?} {said:?}"), &mut f);
    check("and nothing of the grant is left", rights().is_empty(), rights(), &mut f);
    clear();

    // Never granted, as far as the server knows: left alone, and listed.
    let rn = role(&never);
    srv.su("postgres", &format!("CREATE ROLE \"{rn}\" LOGIN;"));
    make_things(srv, &rn);
    srv.su(DB, &format!("REVOKE ALL ON SCHEMA app FROM \"{rn}\"; REVOKE ALL ON DATABASE \"{DB}\" FROM \"{rn}\";"));
    let said = start();
    check("one that never had a grant keeps what it made at a start", all_of(&owners(srv), &rn), format!("{:?} {said:?}", owners(srv)), &mut f);
    let (found, unread) = x.on(|| ops::ungranted::report(x.rig));
    let line = found.iter().find(|v| v["role"] == json!(rn)).map(|v| v["can"].to_string()).unwrap_or_default();
    check("and db doctor lists it", line.contains("change and drop") && line.contains("app.theirs"), format!("{found:?} {unread:?}"), &mut f);
    done(x, vec![&one, &two, &never], f);
}

#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_the_database_opens_for_those_on_record_only() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", SCHEMA);
    let one = ws("one");
    x.grant(DB, &one, "read", false, &[]).expect("grant");
    srv.su("postgres", "CREATE ROLE stranger LOGIN PASSWORD 'p';");
    let stranger = |port: u16| login(port, "stranger", "p", DB, "SELECT 1;");
    check("nobody else comes in to begin with", stranger(*PORT).is_err(), stranger(*PORT), &mut f);

    // What came back lets everyone in, and the records can't be set.
    x.dump("d.dump");
    let squat = group(DB, &one);
    let s = srv;
    *x.rig.hook.lock().unwrap() = Some(Arc::new(move |at| {
        if at == "restored" {
            s.su("postgres", &format!("GRANT CONNECT ON DATABASE \"{DB}\" TO PUBLIC, stranger;"));
        }
    }));
    srv.su("postgres", &format!("ALTER ROLE \"{squat}\" LOGIN;"));
    let r = x.restore("d.dump");
    *x.rig.hook.lock().unwrap() = None;
    let theirs = login(*PORT, &role(&one), &x.pw(&one), DB, "SELECT 1;");
    check("it can't be set: those it is shared with stay out, whatever came back", r.is_err() && theirs.is_err(), format!("{theirs:?} {}", say(&r)), &mut f);
    let own = login(*PORT, &format!("{DB}_agent"), &x.own_pw(), DB, "SELECT 1;");
    check("its own login comes in", own.as_deref() == Ok("1"), &own, &mut f);
    let everyone = srv.su("postgres", &format!("SELECT count(*) FROM pg_database d, aclexplode(d.datacl) a WHERE d.datname = '{DB}' AND a.grantee = 0 AND a.privilege_type = 'CONNECT';"));
    check("and the door isn't everyone's", everyone == ["0"], &everyone, &mut f);
    srv.su("postgres", &format!("ALTER ROLE \"{squat}\" NOLOGIN; REVOKE CONNECT ON DATABASE \"{DB}\" FROM stranger;"));
    x.on(|| ops::groups::boot(x.rig, &x.secrets));

    // A copy with nothing written about who may open it.
    let stop_copy = copy_now(&x, false);
    x.rig.copy.su("postgres", &format!("UPDATE pg_database SET datacl = NULL WHERE datname = '{DB}';"));
    check("there everyone may open it", stranger(*COPY_PORT).is_ok(), stranger(*COPY_PORT), &mut f);
    let v = x.on(|| crate::switch::switch(x.rig, &x.secrets, DB, "stcopy", true, "owner")).map_err(|e| format!("{e:?}"));
    check("the switch answers ok", v.as_ref().is_ok_and(|v| v["ok"] == json!(true)), format!("{v:?}"), &mut f);
    check("after it nobody but those on record", stranger(*COPY_PORT).is_err(), stranger(*COPY_PORT), &mut f);
    let theirs = login(*COPY_PORT, &role(&one), &x.pw(&one), DB, "SELECT count(*) FROM people;");
    check("and those come in", theirs.as_deref() == Ok("1"), &theirs, &mut f);
    drop(stop_copy);
    done(x, vec![&one], f);
}

/// Everything that changes who may use a database waits for the change
/// before it, and changes nothing when that takes too long.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_one_change_to_a_database_at_a_time() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", SCHEMA);
    let (one, two) = (ws("one"), ws("two"));
    x.grant(DB, &one, "read", false, &[]).expect("grant");
    let mig = format!("{DB}_migrator");
    let row = ops::target_row(&x.a.id, Some(DB)).unwrap();
    let state = || {
        let mut v = srv.su("postgres", "SELECT pg_get_userbyid(roleid) || ' > ' || pg_get_userbyid(member) FROM pg_auth_members ORDER BY 1;");
        v.extend(written(srv, DB, &[&role(&one), &role(&two), &mig, "PUBLIC"]));
        v.extend(srv.su(DB, "SELECT relname FROM pg_class WHERE relname LIKE 'late%';"));
        v.push(format!("{:?} {:?}", x.on_record(&one), x.on_record(&two)));
        v
    };
    let before = state();

    // A restore or a switch is at work, on another thread.
    let (held, is_held) = std::sync::mpsc::channel();
    let (end, ended) = std::sync::mpsc::channel::<()>();
    let other = std::thread::spawn(move || {
        let _busy = crate::switch::DbBusy::take(DB).map_err(|_| "busy").unwrap();
        held.send(()).unwrap();
        let _ = ended.recv();
    });
    is_held.recv().unwrap();
    let dir = k2_core::workspace_dot_dir(std::path::Path::new(&x.a.path)).join("db/migrations");
    std::fs::write(dir.join("0002_late.sql"), "CREATE TABLE late_a (id int);").unwrap();
    let target = ops::app_db_target(&x.a.id, DB).expect("target");
    let (g, l) = app_names(DB, "00000000cc");
    let code = |r: Result<(), OpsError>| r.map_err(|e| e.code().to_string());
    let tried = [
        ("grant", code(x.grant(DB, &two, "read", false, &[]).map(|_| ()))),
        ("revoke", code(x.on(|| ops::revoke_access(x.rig, Some(&x.a.id), DB, &one.id)).map(|_| ()))),
        ("bind", code(x.on(|| ops::bind_role(x.rig, Some(DB), None, "late_rw")).map(|_| ()))),
        ("connect", code(x.on(|| ops::provision_app_roles(x.rig, &target, &g, &l, "p")).map(|_| ()))),
        ("migrate", code(x.on(|| ops::migrate_db(x.rig, &x.secrets, &x.a.id, Some(DB), &x.a.path, None)).map(|_| ()))),
        ("migrate --sql", code(x.on(|| ops::migrate_sql(x.rig, &x.secrets, &row, "20260101000000", "late", "CREATE TABLE late_b (id int);")).map(|_| ()))),
        ("drop", code(x.on(|| ops::drop_database_db(x.rig, &x.a.id, Some(DB))).map(|_| ()))),
        ("Supabase layer", code(x.on(|| crate::compat_ops::turn_on(x.rig, &x.secrets, &row.id, DB, None, &[])).map(|_| ()))),
    ];
    let not_ready = OpsError::NotReady(String::new()).code();
    for (what, r) in &tried {
        check(&format!("{what}: says another change is running"), r.as_ref().is_err_and(|c| c == not_ready), r, &mut f);
    }
    let now = state();
    check("and nothing changed", now == before, format!("{now:#?} was {before:#?}"), &mut f);
    end.send(()).unwrap();
    other.join().unwrap();
    let r = x.grant(DB, &two, "read", false, &[]);
    check("after it, a grant works", r.is_ok(), &r, &mut f);
    done(x, vec![&one, &two], f);
}

/// The server stopped in the middle of a restore, and Postgres went on with
/// it: the next start ends it before the records are set.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_an_interrupted_restore_is_over_before_the_database_opens() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", SCHEMA);
    let one = ws("one");
    x.grant(DB, &one, "read", false, &["public.people"]).expect("grant");
    let row = ops::target_row(&x.a.id, Some(DB)).unwrap();
    let waiting = json!({ row.id.clone(): {"name": DB, "why": "a restore was interrupted", "dump": true, "since": 1} });
    k2_core::db::shared().lock().execute("INSERT OR REPLACE INTO app_settings (key, value) VALUES ('db_grants_pending_v1', ?1)", [waiting.to_string()]).unwrap();
    let mig = format!("{DB}_migrator");
    let pw = x.on(|| ops::migrator_creds(&x.secrets, &row)).map(|(_, p)| p).unwrap_or_else(|e| panic!("{}", e.hint()));
    let mut left = k2_core::bg_proc::command(format!("{}/psql", bin()))
        .args(["-X", "-h", "127.0.0.1", "-p", &PORT.to_string(), "-U", &mig, "-d", DB, "-c", "SELECT pg_sleep(6);", "-c"])
        .arg(format!("GRANT SELECT ON public.salaries TO PUBLIC, \"{}\"; GRANT CONNECT ON DATABASE \"{DB}\" TO PUBLIC;", role(&one)))
        .env("PGPASSWORD", pw)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("psql");
    let mine = format!("SELECT count(*) FROM pg_stat_activity WHERE usename = '{mig}' AND query LIKE '%pg_sleep(6)%';");
    for _ in 0..50 {
        if srv.su("postgres", &mine) == ["1"] {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(srv.su("postgres", &mine), ["1"], "the restore that goes on");
    let said = x.on(|| ops::groups::boot(x.rig, &x.secrets));
    let end = left.wait().unwrap();
    check("the start ends it", !end.success(), end, &mut f);
    let now = (may(srv, DB, &role(&one)), written(srv, DB, &["PUBLIC"]).into_iter().filter(|l| l.contains("salaries") || l.starts_with("database")).collect::<Vec<_>>());
    check("and what it would have given isn't there", now.0 == ["CONNECT", "public.people SELECT"] && now.1.iter().all(|l| !l.contains("CONNECT") && !l.contains("salaries")), format!("{now:?} {said:?}"), &mut f);
    let reads = login(*PORT, &role(&one), &x.pw(&one), DB, "SELECT id FROM people;");
    check("the one on record reads", reads.as_deref() == Ok("1"), &reads, &mut f);
    done(x, vec![&one], f);
}

/// What one session of `w`'s guests on the database answers.
fn guest(x: &Fx, w: &Ws, sql: &str) -> Result<String, String> {
    let who = crate::actor::GuestActor::session("11111111-1111-4111-8111-111111111111", "pass-1");
    let stmt = crate::query::classify_guest_sql(sql).unwrap_or_else(|e| panic!("{sql}: {}", e.hint()));
    x.on(|| ops::exec_guest_query(x.rig, &x.secrets, &w.id, &who, &stmt, &[])).map(|v| v["rows"].to_string()).map_err(|e| format!("{} {}", e.code(), e.hint()))
}

/// A policy may need a function that runs with the rights of the workspace
/// that made it. A start leaves both as they are; taking the access away
/// names what changes.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_policys_function_finds_the_same_rows_after_a_start() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", &format!(
        "{SCHEMA}CREATE TABLE orgs (org int, who text); INSERT INTO orgs VALUES (1, 'x'), (2, 'y');\n\
         CREATE TABLE docs (id int, org int); INSERT INTO docs VALUES (10, 1), (20, 2); ALTER TABLE docs ENABLE ROW LEVEL SECURITY;\n\
         CREATE TABLE notes (id int, org int); INSERT INTO notes VALUES (30, 1), (40, 2); ALTER TABLE notes ENABLE ROW LEVEL SECURITY;"
    ));
    let (one, two, left) = (ws("one"), ws("two"), ws("left"));
    let mig = format!("{DB}_migrator");
    x.grant(DB, &one, "read", false, &[]).expect("grant");
    x.grant(DB, &two, "read", false, &["public.docs"]).expect("grant");
    x.grant(DB, &left, "read", false, &[]).expect("grant");
    // One function each: of a workspace that reads all, of a limited one
    // that has one table more from a migration, and of one whose grant is
    // off the record.
    for (w, n, table) in [(&one, "one", "docs"), (&two, "two", "docs"), (&left, "left", "notes")] {
        let r = role(w);
        srv.su(DB, &format!(
            "GRANT USAGE, CREATE ON SCHEMA app TO \"{r}\"; GRANT SELECT ON orgs TO \"{r}\";\n\
             SET ROLE \"{r}\"; CREATE FUNCTION app.orgs_{n}() RETURNS SETOF int LANGUAGE sql STABLE SECURITY DEFINER AS 'SELECT org FROM public.orgs WHERE who = ''x'''; RESET ROLE;\n\
             CREATE POLICY by_{n} ON {table} FOR SELECT USING (org IN (SELECT app.orgs_{n}()));"
        ));
    }
    let (own, ol) = app_names(DB, "00000000dd");
    connect_as(&x, &x.a, "own", &ol, &own, true);
    let ((g1, l1), (g2, l2)) = (connect(&x, &one, "one"), connect(&x, &two, "two"));
    older(&x, &one, &g1);
    older(&x, &two, &g2);
    srv.su("postgres", &format!("GRANT \"{}\" TO \"{mig}\";", role(&left)));
    k2_core::db::shared().lock().execute("DELETE FROM sql_grants WHERE project_id = ?1", [&left.id]).unwrap();
    let sees = || {
        let mut v: Vec<String> = [&ol, &l1, &l2].iter().map(|l| format!("{:?}", login(*PORT, l, "app-pass", DB, "SELECT string_agg(id::text, ',') FROM docs;"))).collect();
        v.push(format!("{:?}", login(*PORT, &ol, "app-pass", DB, "SELECT string_agg(id::text, ',') FROM notes;")));
        v.push(format!("{:?}", guest(&x, &one, "SELECT id FROM docs")));
        v.push(format!("{:?}", guest(&x, &two, "SELECT id FROM docs")));
        v
    };
    let functions = || srv.su(DB, "SELECT proname || ' ' || pg_get_userbyid(proowner) || ' ' || prosecdef || ' ' || coalesce(proacl::text, '') FROM pg_proc WHERE proname LIKE 'orgs\\_%' ORDER BY 1;");
    let (before, was) = (sees(), functions());
    assert!(before[..4].iter().all(|r| r.contains("10") && !r.contains("20")) || before[3].contains("30"), "{before:?}");
    let said = x.on(|| ops::groups::boot(x.rig, &x.secrets));
    check("every App and session reads the same rows after the start", sees() == before, format!("{:?} was {before:?} {said:?}", sees()), &mut f);
    let of = |v: &[String]| v.iter().map(|l| l.split(' ').take(3).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>();
    check("and the functions are whose they were and run as they did", of(&functions()) == of(&was), format!("{:?} was {was:?}", functions()), &mut f);
    let (listed, unread) = x.on(|| ops::ungranted::report(x.rig));
    let words = serde_json::to_string(&listed).unwrap();
    let all = ["orgs_one", "orgs_two", "orgs_left"].iter().all(|n| words.contains(n)) && words.contains("policy by_one on public.docs") && words.contains("policy by_left on public.notes");
    check("the doctor names each with the policy that uses it", all && unread.is_empty(), format!("{words} {unread:?}"), &mut f);
    let member = || member_of(srv, &mig).contains(&role(&left));
    check("the sign that one had a grant stays with the rest", member(), member_of(srv, &mig), &mut f);
    let again = x.on(|| ops::groups::boot(x.rig, &x.secrets));
    check("the next start has nothing more to say, and they read the same", again.is_empty() && sees() == before && member(), format!("{again:?} {:?}", sees()), &mut f);

    // Taken away, narrowed, set again: the answer names what runs as its
    // caller now, and the policy.
    let r = x.on(|| ops::revoke_access(x.rig, Some(&x.a.id), DB, &left.id));
    let names = |r: &Result<Value, OpsError>, n: &str, p: &str| r.as_ref().is_ok_and(|v| {
        let (now, notes) = (v["runsAsCallerNow"].to_string(), v["notes"].to_string());
        now.contains(n) && now.contains(p) && notes.contains(n) && notes.contains(p)
    });
    check("a revoke names the function and the policy", names(&r, "app.orgs_left()", "policy by_left on public.notes"), &r, &mut f);
    let r = x.grant(DB, &one, "read", false, &["public.docs"]);
    check("a narrower grant does too", names(&r, "app.orgs_one()", "policy by_one on public.docs"), &r, &mut f);
    let row = ops::target_row(&x.a.id, Some(DB)).unwrap();
    let r = x.on(|| ops::settle::settle(x.rig, &row, &cluster::for_db(DB).unwrap(), false, true)).map(|s| {
        let mut v = json!({});
        v["notes"] = s.tell(&row, &mut v.clone()).into();
        s.tell(&row, &mut v);
        v
    });
    check("and a restore or a switch", names(&r, "app.orgs_two()", "policy by_two on public.docs"), &r, &mut f);
    let now = of(&functions());
    check("then they are the database's own and run as their caller", now.iter().all(|l| l.contains(&format!(" {mig} false"))), &now, &mut f);
    done(x, vec![&one, &two, &left], f);
}

/// A grant whose workspace's login something names stays on that login
/// until nothing does.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_grant_stays_on_a_login_that_a_policy_names() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    let (one, two) = (ws("one"), ws("two"));
    let (r1, g) = (role(&one), group(DB, &one));
    x.migrate(DB, "0001_init", &format!(
        "{SCHEMA}CREATE TABLE docs (id int); INSERT INTO docs VALUES (1), (2); ALTER TABLE docs ENABLE ROW LEVEL SECURITY;\n\
         CREATE TABLE theirs (id int); ALTER TABLE theirs ENABLE ROW LEVEL SECURITY;"
    ));
    x.grant(DB, &one, "write", false, &[]).expect("grant");
    // Limited, and with a table of another role beside its limit.
    x.grant(DB, &two, "read", false, &["public.people"]).expect("grant");
    srv.su(DB, &format!("CREATE POLICY mine ON docs USING (id = 1 AND pg_has_role(current_user, '{r1}', 'member'));"));
    // And a policy for the other login, on a table made by hand.
    srv.su("postgres", "CREATE ROLE maker NOLOGIN;");
    srv.su(DB, &format!("INSERT INTO theirs VALUES (5); CREATE POLICY two ON theirs FOR SELECT TO \"{}\" USING (true); ALTER TABLE theirs OWNER TO maker; GRANT SELECT ON theirs TO \"{0}\", \"{}\";", role(&two), group(DB, &two)));
    let ((a1, l1), (a2, l2)) = (connect(&x, &one, "one"), connect(&x, &two, "two"));
    older(&x, &one, &a1);
    older(&x, &two, &a2);
    let sees = || {
        [
            login(*PORT, &l1, "app-pass", DB, "SELECT string_agg(id::text, ',') FROM docs;"),
            login(*PORT, &l1, "app-pass", DB, "INSERT INTO people VALUES (9, 'x') RETURNING id;").and_then(|r| login(*PORT, &l1, "app-pass", DB, "DELETE FROM people WHERE id = 9;").map(|_| r)),
            login(*PORT, &l2, "app-pass", DB, "SELECT id FROM theirs;"),
            guest(&x, &one, "SELECT id FROM docs"),
            guest(&x, &two, "SELECT id FROM theirs"),
        ]
        .map(|r| format!("{r:?}"))
    };
    let start = || x.on(|| ops::groups::boot(x.rig, &x.secrets));
    let before = sees();
    assert!(before.iter().all(|r| r.starts_with("Ok")), "{before:?}");
    let said = start();
    check("after the start every App and session reads and writes the same", sees() == before, format!("{:?} was {before:?} {said:?}", sees()), &mut f);
    check("the grant that is named stays on the login", member_of(srv, &a1) == [r1.clone()] && member_of(srv, &format!("{DB}_migrator")).contains(&r1), member_of(srv, &a1), &mut f);
    check("the other one moved", member_of(srv, &a2) == [group(DB, &two)], member_of(srv, &a2), &mut f);
    let (listed, _) = x.on(|| ops::ungranted::report(x.rig));
    let words = serde_json::to_string(&listed).unwrap();
    check("the doctor names the place and what to write", words.contains("policy mine on public.docs") && words.contains(&format!("pg_has_role(current_user, '{g}', 'member')")), &words, &mut f);
    check("a start says it once", said.iter().any(|s| s.contains("depend on")) && start().is_empty(), &said, &mut f);

    // Whatever is done to the database meanwhile keeps it so.
    x.migrate(DB, "0002_more", "CREATE TABLE more (id int);");
    check("after a migration", sees() == before, format!("{:?}", sees()), &mut f);
    x.grant(DB, &one, "write", false, &[]).expect("grant");
    check("after the same grant again", sees() == before, format!("{:?}", sees()), &mut f);
    // A dump is the migrator's: without the table that isn't its own.
    srv.su(DB, "DROP TABLE theirs;");
    let of_one = |v: [String; 5]| [v[0].clone(), v[1].clone(), v[3].clone()];
    let before = of_one(before);
    let sees = || of_one(sees());
    x.dump("d.dump");
    let r = x.restore("d.dump");
    check("after a restore", r.is_ok() && sees() == before, format!("{:?} {}", sees(), say(&r)), &mut f);

    // What the message says to write works before the move and after it.
    srv.su(DB, &format!("ALTER POLICY mine ON docs USING (id = 1 AND pg_has_role(current_user, '{g}', 'member'));"));
    check("written anew, they read the same", sees() == before, format!("{:?}", sees()), &mut f);
    let said = start();
    check("the next start moves it, and they still do", sees() == before && member_of(srv, &a1) == [g.clone()] && !member_of(srv, &format!("{DB}_migrator")).contains(&r1), format!("{:?} {:?} {said:?}", sees(), member_of(srv, &a1)), &mut f);
    done(x, vec![&one, &two], f);
}

/// A database that can't be moved for a while is served all that time,
/// its Apps' sign-ins and its guests' sessions.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_database_that_waits_for_its_move_is_served_meanwhile() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", &format!("{SCHEMA}CREATE TABLE log (n int); CREATE TABLE docs (id int);"));
    let one = ws("one");
    x.grant(DB, &one, "write", false, &[]).expect("grant");
    let (g1, l1) = connect(&x, &one, "one");
    older(&x, &one, &g1);
    srv.su(DB, &format!("CREATE POLICY seen ON docs FOR SELECT TO \"{}\" USING (true);", role(&one)));
    let held = srv.su(DB, "SELECT pg_get_userbyid(member) || ' ' || pg_get_userbyid(roleid) FROM pg_auth_members ORDER BY 1;");
    let uses = || {
        let app = login(*PORT, &l1, "app-pass", DB, "INSERT INTO log VALUES (1) RETURNING n;");
        let session = guest(&x, &one, "SELECT id FROM people").and_then(|r| guest(&x, &one, "INSERT INTO log VALUES (2)").map(|_| r));
        (app.as_deref() == Ok("1") && session.is_ok(), format!("{app:?} {session:?}"))
    };
    check("before: its App and its sessions read and write", uses().0, uses().1, &mut f);
    let mut busy = k2_core::bg_proc::command(format!("{}/psql", bin()))
        .args(["-X", "-h", &srv.sock(), "-p", &PORT.to_string(), "-U", "postgres", "-d", DB, "-c", "BEGIN; LOCK TABLE docs IN ACCESS SHARE MODE; SELECT pg_sleep(60);"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("psql");
    for _ in 0..50 {
        if srv.su(DB, "SELECT 1 FROM pg_locks WHERE relation = 'docs'::regclass AND granted;") == ["1"] {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    for time in ["the first try", "the second try"] {
        let said = x.on(|| ops::groups::boot(x.rig, &x.secrets));
        check(&format!("{time} says it has to wait"), said.iter().any(|s| s.contains("next try")), &said, &mut f);
        check(&format!("after {time}: they read and write as before"), uses().0, uses().1, &mut f);
        let now = srv.su(DB, "SELECT pg_get_userbyid(member) || ' ' || pg_get_userbyid(roleid) FROM pg_auth_members ORDER BY 1;");
        check(&format!("after {time}: nothing is changed"), now == held, format!("{now:?} was {held:?}"), &mut f);
    }
    let _ = busy.kill();
    let _ = busy.wait();
    srv.su("postgres", "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE query LIKE '%pg_sleep(60)%' AND pid <> pg_backend_pid();");

    // While it moves, too: a session at every step.
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let (s, l) = (seen.clone(), l1.clone());
    *x.rig.hook.lock().unwrap() = Some(Arc::new(move |at| {
        if let Err(e) = login(*PORT, &l, "app-pass", DB, "INSERT INTO log VALUES (3) RETURNING n;") {
            s.lock().unwrap().push(format!("{at}: {e}"));
        }
    }));
    let said = x.on(|| ops::groups::boot(x.rig, &x.secrets));
    *x.rig.hook.lock().unwrap() = None;
    let refused = seen.lock().unwrap().clone();
    check("its App writes at every step of the move", refused.is_empty(), &refused, &mut f);
    check("then it has moved, and they read and write", member_of(srv, &g1) == [group(DB, &one)] && uses().0, format!("{:?} {said:?} {}", member_of(srv, &g1), uses().1), &mut f);
    done(x, vec![&one], f);
}

/// Rights someone passed on are taken also when that one can't reach the
/// schema any more, and a function everyone may run closes whoever opened it.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_rights_passed_on_go_whoever_gave_them() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", &format!("{SCHEMA}CREATE FUNCTION app.as_owner() RETURNS text LANGUAGE sql SECURITY DEFINER AS 'SELECT s FROM app.secret'; REVOKE EXECUTE ON FUNCTION app.as_owner() FROM PUBLIC;"));
    let (one, gone) = (ws("one"), ws("gone"));
    x.grant(DB, &one, "read", false, &[]).expect("grant");
    x.grant(DB, &gone, "read", false, &[]).expect("grant");
    x.on(|| ops::revoke_access(x.rig, Some(&x.a.id), DB, &gone.id)).expect("revoke");
    let (rg, mig) = (role(&gone), format!("{DB}_migrator"));
    srv.su("postgres", "CREATE ROLE bob NOLOGIN; CREATE ROLE by_bob NOLOGIN; CREATE ROLE carol NOLOGIN;");
    srv.su(DB, &format!(
        "GRANT USAGE ON SCHEMA app TO bob; GRANT SELECT ON app.secret TO bob WITH GRANT OPTION; GRANT EXECUTE ON FUNCTION app.as_owner() TO bob WITH GRANT OPTION;\n\
         GRANT USAGE ON SCHEMA app TO carol;\n\
         SET ROLE bob; GRANT SELECT ON app.secret TO \"{rg}\", by_bob; GRANT SELECT ON app.secret TO carol WITH GRANT OPTION; GRANT EXECUTE ON FUNCTION app.as_owner() TO PUBLIC; RESET ROLE;\n\
         SET ROLE carol; GRANT SELECT ON app.secret TO \"{rg}\", by_bob; RESET ROLE;\n\
         REVOKE USAGE ON SCHEMA app FROM bob, carol;\n\
         CREATE SCHEMA auth; CREATE FUNCTION auth.uid() RETURNS text LANGUAGE sql SECURITY DEFINER AS 'SELECT s FROM app.secret';\n\
         ALTER SCHEMA auth OWNER TO \"{mig}\"; ALTER FUNCTION auth.uid() OWNER TO \"{mig}\";"
    ));
    // The one without a grant has it from bob, and from carol, who has it from bob.
    let twice = srv.su(DB, &format!("SELECT DISTINCT pg_get_userbyid(a.grantor) FROM pg_class c, aclexplode(c.relacl) a WHERE c.oid = 'app.secret'::regclass AND pg_get_userbyid(a.grantee) = '{rg}' ORDER BY 1;"));
    assert_eq!(twice, ["bob", "carol"]);
    let bob = written(srv, DB, &["bob", "by_bob", "carol"]);
    let row = ops::target_row(&x.a.id, Some(DB)).unwrap();
    let r = x.on(|| ops::settle::settle(x.rig, &row, &cluster::for_db(DB).unwrap(), true, true)).map(|_| ()).map_err(|e| e.hint().to_string());
    check("it is set", r.is_ok(), &r, &mut f);
    check("what bob gave the one without a grant is gone", written(srv, DB, &[&rg]).is_empty(), written(srv, DB, &[&rg]), &mut f);
    check("what bob has, and gave a role made by hand, stays", written(srv, DB, &["bob", "by_bob", "carol"]) == bob, format!("{:?} was {bob:?}", written(srv, DB, &["bob", "by_bob", "carol"])), &mut f);
    for sig in ["app.as_owner()", "auth.uid()"] {
        let open = srv.su(DB, &format!("SELECT count(*) FROM pg_proc p, aclexplode(coalesce(p.proacl, acldefault('f', p.proowner))) a WHERE p.oid = '{sig}'::regprocedure AND a.grantee = 0;"));
        check(&format!("{sig} isn't everyone's"), open == ["0"], &open, &mut f);
    }
    done(x, vec![&one, &gone], f);
}

/// A restore may leave a workspace's login as a name without a login. The
/// next thing that needs it as one makes it one, with the password it has.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_login_left_as_a_name_signs_in_again() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", SCHEMA);
    let (one, two) = (ws("one"), ws("two"));
    x.grant(DB, &one, "read", false, &[]).expect("grant");
    x.grant(DB, &two, "read", false, &[]).expect("grant");
    let name_only = |w: &Ws| srv.su("postgres", &format!("ALTER ROLE \"{}\" NOLOGIN PASSWORD NULL;", role(w)));
    name_only(&one);
    let major = srv.major();
    let of_cluster = |w: &Ws| k2_core::db::shared().lock().execute("UPDATE sql_clusters SET owner_project = ?1", [&w.id]).unwrap();
    of_cluster(&one);
    let r = x.on(|| ops::create_database_in_cluster(x.rig, &x.secrets, &one.id, 5, None, None, Some(major), &format!("{major}/stmain"))).map_err(|e| e.hint().to_string());
    of_cluster(&x.a);
    let own = ops::pg_ident_for_project(&one.id);
    let signs_in = login(*PORT, &role(&one), &x.pw(&one), &own, "SELECT 1;");
    check("a new database's own login signs in", r.is_ok() && signs_in.as_deref() == Ok("1"), format!("{r:?} {signs_in:?}"), &mut f);

    let stop_copy = copy_now(&x, false);
    x.rig.copy.su("postgres", &format!("ALTER ROLE \"{}\" NOLOGIN PASSWORD NULL;", role(&two)));
    let v = x.on(|| crate::switch::switch(x.rig, &x.secrets, DB, "stcopy", true, "owner")).map_err(|e| format!("{e:?}"));
    let reads = login(*COPY_PORT, &role(&two), &x.pw(&two), DB, "SELECT count(*) FROM people;");
    check("after a switch the one it is shared with signs in", v.is_ok() && reads.as_deref() == Ok("1"), format!("{v:?} {reads:?}"), &mut f);
    drop(stop_copy);
    done(x, vec![&one, &two], f);
}

/// A copy changes the names of roles and nothing else that is spelled like
/// one.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_copy_keeps_every_word_that_isnt_a_role() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    let (agent, agent2) = (format!("{DB}_agent"), format!("{DB2}_agent"));
    x.migrate(DB, "0001_init", &format!(
        "{SCHEMA}CREATE SCHEMA \"two words\"; CREATE TABLE \"two words\".docs (id int, \"{agent}\" text, note text);\n\
         INSERT INTO \"two words\".docs VALUES (1, 'x', 'by {agent}'), (2, 'x', 'by {agent2}'); ALTER TABLE \"two words\".docs ENABLE ROW LEVEL SECURITY;\n\
         CREATE POLICY \"{agent}\" ON \"two words\".docs FOR SELECT TO \"{agent}\" USING (note = 'by {agent}' AND \"{agent}\" = 'x');\n\
         COMMENT ON POLICY \"{agent}\" ON \"two words\".docs IS 'rows of {agent}\n--\n-- Name: x; Type: ACL; Schema: y; Owner: -\n--\n';\n\
         GRANT SELECT (\"{agent}\") ON \"two words\".docs TO \"{agent}\";"
    ));
    x.dump("words.dump");
    x.create(DB2);
    let r = x.on(|| ops::restore_db(x.rig, &x.secrets, &x.a.id, Some(DB2), &x.a.path, ".k2/db/dumps/words.dump")).map_err(|e| e.hint().to_string());
    check("the restore answers ok", r.is_ok(), say(&r), &mut f);
    let all = |db: &str| srv.su(db, "SELECT p.polname, pg_get_expr(p.polqual, p.polrelid), obj_description(p.oid, 'pg_policy') FROM pg_policy p WHERE p.polrelid = '\"two words\".docs'::regclass ORDER BY 1;");
    check("the policy's name, condition and comment are the same", all(DB2) == all(DB) && !all(DB).is_empty(), format!("{:?} was {:?}", all(DB2), all(DB)), &mut f);
    let to = srv.su(DB2, "SELECT pg_get_userbyid(r) FROM pg_policy p, unnest(p.polroles) r WHERE p.polrelid = '\"two words\".docs'::regclass;");
    check("it is for this database's login", to == [agent2.clone()], &to, &mut f);
    let sees = srv.script(&agent2, DB2, "SELECT id FROM \"two words\".docs;");
    check("which sees the same row", sees.as_deref() == Ok(&["1".to_string()][..]), &sees, &mut f);
    done(x, vec![], f);
}

/// One of every kind of object, all of them a role's made by hand, used by
/// the Apps and sessions of a workspace: the same before the first start and
/// after it, whether the grant is limited or not. And gone with a revoke.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_apps_keep_every_kind_of_object_of_another_role() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", SCHEMA);
    let (all, limited, crew) = (ws("all"), ws("limited"), ws("crew"));
    x.grant(DB, &all, "write", false, &[]).expect("grant");
    x.grant(DB, &limited, "read", false, &["public.people"]).expect("grant");
    x.grant(DB, &crew, "read", false, &[]).expect("grant");
    let ((g1, l1), (g2, l2), (g3, l3)) = (connect(&x, &all, "all"), connect(&x, &limited, "limited"), connect(&x, &crew, "crew"));
    for (w, g) in [(&all, &g1), (&limited, &g2), (&crew, &g3)] {
        older(&x, w, g);
    }
    let csv = x.rig.main.root.join("far.csv");
    std::fs::write(&csv, "7\n").unwrap();
    srv.su("postgres", "CREATE ROLE maker NOLOGIN; CREATE ROLE crew NOLOGIN;");
    let (r1, r2, mig) = (role(&all), role(&limited), format!("{DB}_migrator"));
    srv.su(DB, &format!(
        "CREATE SCHEMA made; CREATE TYPE made.mood AS ENUM ('fine'); CREATE DOMAIN made.pos AS int CHECK (VALUE > 0);\n\
         CREATE TABLE made.t (id serial PRIMARY KEY, m made.mood DEFAULT 'fine', n made.pos DEFAULT 1, secret text DEFAULT 's'); INSERT INTO made.t DEFAULT VALUES;\n\
         CREATE TABLE made.parts (id int, k int) PARTITION BY LIST (k); CREATE TABLE made.part_1 PARTITION OF made.parts FOR VALUES IN (1); INSERT INTO made.parts VALUES (5, 1);\n\
         CREATE TABLE made.cols (seen int, unseen int); INSERT INTO made.cols VALUES (3, 4);\n\
         CREATE VIEW made.v AS SELECT id FROM made.t; CREATE MATERIALIZED VIEW made.mv AS SELECT id FROM made.t;\n\
         CREATE FUNCTION made.f() RETURNS int LANGUAGE sql AS 'SELECT 11'; CREATE PROCEDURE made.p() LANGUAGE sql AS 'SELECT 1';\n\
         CREATE EXTENSION file_fdw; CREATE SERVER far FOREIGN DATA WRAPPER file_fdw; CREATE FOREIGN TABLE made.ft (id int) SERVER far OPTIONS (filename '{csv}', format 'csv');\n\
         SELECT lo_from_bytea(4242, 'abc'::bytea); SELECT lo_from_bytea(4343, 'xyz'::bytea); ALTER LARGE OBJECT 4343 OWNER TO \"{mig}\";\n\
         CREATE TABLE made.crews (id int); INSERT INTO made.crews VALUES (9);\n\
         REVOKE ALL ON FUNCTION made.f() FROM PUBLIC; REVOKE ALL ON PROCEDURE made.p() FROM PUBLIC; REVOKE ALL ON TYPE made.mood, made.pos FROM PUBLIC;\n\
         ALTER SCHEMA made OWNER TO maker; ALTER TYPE made.mood OWNER TO maker; ALTER DOMAIN made.pos OWNER TO maker; ALTER TABLE made.t OWNER TO maker; ALTER TABLE made.parts OWNER TO maker; ALTER TABLE made.part_1 OWNER TO maker;\n\
         ALTER TABLE made.cols OWNER TO maker; ALTER VIEW made.v OWNER TO maker; ALTER MATERIALIZED VIEW made.mv OWNER TO maker; ALTER FUNCTION made.f() OWNER TO maker; ALTER PROCEDURE made.p() OWNER TO maker; ALTER FOREIGN TABLE made.ft OWNER TO maker;\n\
         ALTER LARGE OBJECT 4242 OWNER TO maker; ALTER TABLE made.crews OWNER TO crew; GRANT USAGE ON SCHEMA made TO crew;\n\
         GRANT crew TO \"{r3}\" WITH INHERIT TRUE;",
        csv = csv.display(),
        r3 = role(&crew),
    ));
    for r in [&r1, &r2] {
        srv.su(DB, &format!(
            "GRANT USAGE ON SCHEMA made TO \"{r}\"; GRANT SELECT, INSERT, DELETE ON made.t, made.parts TO \"{r}\"; GRANT USAGE ON SEQUENCE made.t_id_seq TO \"{r}\"; GRANT SELECT ON made.part_1, made.v, made.mv, made.ft TO \"{r}\";\n\
             GRANT SELECT (seen) ON made.cols TO \"{r}\"; GRANT EXECUTE ON FUNCTION made.f() TO \"{r}\"; GRANT EXECUTE ON PROCEDURE made.p() TO \"{r}\"; GRANT USAGE ON TYPE made.mood, made.pos TO \"{r}\"; GRANT USAGE ON FOREIGN SERVER far TO \"{r}\";\n\
             GRANT SELECT, UPDATE ON LARGE OBJECT 4242 TO \"{r}\"; GRANT SELECT ON LARGE OBJECT 4343 TO \"{r}\";"
        ));
    }
    // Each by itself, so one that fails says which.
    const USES: [(&str, &str); 16] = [
        ("table", "SELECT m FROM made.t WHERE id = 1"),
        ("write, with its sequence and types", "WITH i AS (INSERT INTO made.t DEFAULT VALUES RETURNING n) SELECT n FROM i"),
        ("cast to its types", "SELECT 'fine'::made.mood"),
        ("partitioned table", "SELECT id FROM made.parts WHERE id = 5"),
        ("write to a partition through it", "WITH i AS (INSERT INTO made.parts VALUES (6, 1) RETURNING k) SELECT k FROM i"),
        ("partition", "SELECT count(*) > 0 AS any FROM made.part_1"),
        ("one column", "SELECT seen FROM made.cols"),
        ("the other column", "SELECT unseen FROM made.cols"),
        ("view", "SELECT count(*) > 0 AS any FROM made.v"),
        ("materialized view", "SELECT id FROM made.mv"),
        ("foreign table", "SELECT id FROM made.ft"),
        ("function", "SELECT made.f()"),
        ("large object", "SELECT convert_from(lo_get(4242), 'UTF8')"),
        ("large object of the migrator's", "SELECT convert_from(lo_get(4343), 'UTF8')"),
        ("right to the type", "SELECT has_type_privilege('made.mood', 'USAGE') AND has_type_privilege('made.pos', 'USAGE')"),
        ("right to the server", "SELECT has_server_privilege('far', 'USAGE')"),
    ];
    let uses = |login_: &str, w: &Ws| -> Vec<String> {
        let short = |r: Result<String, String>| r.unwrap_or_else(|e| format!("refused: {}", if e.contains("permission denied") { "permission denied" } else { e.as_str() }));
        let mut v: Vec<String> = Vec::new();
        for (what, sql) in USES {
            v.push(format!("App, {what}: {}", short(login(*PORT, login_, "app-pass", DB, sql))));
            v.push(format!("session, {what}: {}", short(guest(&x, w, sql))));
        }
        v.push(format!("App, procedure: {}", short(login(*PORT, login_, "app-pass", DB, "CALL made.p();"))));
        v
    };
    let before = (uses(&l1, &all), uses(&l2, &limited));
    // An App may do all of it but that column. What a session doesn't take at
    // all is the same before and after.
    let refused: Vec<&String> = before.0.iter().chain(&before.1).filter(|l| l.contains("refused") && l.starts_with("App")).collect();
    check("before the start an App uses each kind, but the column it may not see", refused.len() == 2 && refused.iter().all(|l| l.contains("the other column")), &refused, &mut f);
    let sessions: Vec<&String> = before.0.iter().filter(|l| l.contains("refused") && l.starts_with("session")).collect();
    eprintln!("a session doesn't take: {sessions:#?}");
    let crews = || (login(*PORT, &l3, "app-pass", DB, "SELECT id FROM made.crews;"), guest(&x, &crew, "SELECT id FROM made.crews"));
    let crews_before = crews();
    // A session takes nothing through a role made by hand; an App does.
    assert!(crews_before.0.as_deref() == Ok("9"), "{crews_before:?}");

    let said = x.on(|| ops::groups::boot(x.rig, &x.secrets));
    let differs = |was: &[String], now: &[String]| was.iter().zip(now).filter(|(a, b)| a != b).map(|(a, b)| format!("{b} (was {a})")).collect::<Vec<_>>();
    let now = (uses(&l1, &all), uses(&l2, &limited));
    check("after the start, with a grant on everything: each kind as before", now.0 == before.0, format!("{:#?} {said:?}", differs(&before.0, &now.0)), &mut f);
    check("and with a limited grant", now.1 == before.1, format!("{:#?}", differs(&before.1, &now.1)), &mut f);
    check("both moved to their own roles", member_of(srv, &g1) == [group(DB, &all)] && member_of(srv, &g2) == [group(DB, &limited)], format!("{:?} {:?}", member_of(srv, &g1), member_of(srv, &g2)), &mut f);
    check("what comes through a role made by hand works as before", crews() == crews_before, format!("{:?} was {crews_before:?}", crews()), &mut f);
    check("that grant stays on its login", member_of(srv, &g3) == [role(&crew)], member_of(srv, &g3), &mut f);
    let (listed, _) = x.on(|| ops::ungranted::report(x.rig));
    let words = serde_json::to_string(&listed).unwrap();
    check("and the doctor says why", words.contains("its membership in role crew"), &words, &mut f);
    x.migrate(DB, "0002_more", "CREATE TABLE more (id int);");
    let now = (uses(&l1, &all), uses(&l2, &limited));
    check("a migration changes nothing about it", now == before, format!("{:#?} {:#?}", differs(&before.0, &now.0), differs(&before.1, &now.1)), &mut f);

    x.on(|| ops::revoke_access(x.rig, Some(&x.a.id), DB, &limited.id)).map(|_| ()).unwrap_or_else(|e| f.push(format!("revoke: {}", e.hint())));
    let now = uses(&l2, &limited);
    // A right that is gone is refused, or a question about it answers false.
    let left: Vec<&String> = now.iter().filter(|l| !l.contains("refused") && !l.ends_with(": f")).collect();
    check("after a revoke none of it is left", left.is_empty(), &left, &mut f);
    done(x, vec![&all, &limited, &crew], f);
}

/// A login without a record of its password (its last grant was revoked) gets a new
/// password with the next grant, and the answer says whom that locks out.
/// One an operator switched off stays off.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_grant_says_what_it_does_to_the_login() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", SCHEMA);
    let (one, two) = (ws("one"), ws("two"));
    let grant = |w: &Ws| x.grant(DB, w, "read", false, &[]).map_err(|e| e.hint().to_string());
    let revoke = |w: &Ws| x.on(|| ops::revoke_access(x.rig, Some(&x.a.id), DB, &w.id)).map(|_| ()).expect("revoke");
    let words = |r: &Result<Value, String>| r.as_ref().map_or_else(|e| e.clone(), |v| v["notes"].to_string());
    let signs_in = |w: &Ws, pw: &str| login(*PORT, &role(w), pw, DB, "SELECT id FROM people;").as_deref() == Ok("1");
    let off = |w: &Ws| srv.su("postgres", &format!("SELECT NOT rolcanlogin FROM pg_roles WHERE rolname = '{}';", role(w))) == ["t"];
    let switch_off = |w: &Ws| srv.su("postgres", &format!("ALTER ROLE \"{}\" NOLOGIN;", role(w)));

    let r = grant(&one);
    check("a first grant has nothing to say about the login", r.is_ok() && !words(&r).contains(&role(&one)), &r, &mut f);
    let before = x.pw(&one);
    revoke(&one);
    let mut open = k2_core::bg_proc::command(format!("{}/psql", bin()))
        .args(["-X", "-h", "127.0.0.1", "-p", &PORT.to_string(), "-U", &role(&one), "-d", "postgres", "-c", "SELECT pg_sleep(90);"])
        .env("PGPASSWORD", &before)
        .env("PGAPPNAME", "nightly report")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("psql");
    let inside = format!("SELECT count(*) FROM pg_stat_activity WHERE usename = '{}';", role(&one));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while srv.su("postgres", &inside) != ["1"] {
        assert!(std::time::Instant::now() < until, "the revoked login didn't sign in");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let r = grant(&one);
    check("the next one sets a new password, and it works", r.is_ok() && x.pw(&one) != before && signs_in(&one, &x.pw(&one)) && !signs_in(&one, &before), &r, &mut f);
    let said = words(&r);
    check("says so, and who is signed in", said.contains("had no record of") && said.contains("signed in now: nightly report (1)"), &said, &mut f);
    let _ = open.kill();
    let _ = open.wait();
    let r = grant(&one);
    check("a grant to one on record leaves its password alone and says nothing", !words(&r).contains(&role(&one)) && signs_in(&one, &x.pw(&one)), &r, &mut f);

    // Switched off, with its password on record, and without.
    switch_off(&one);
    let r = grant(&one);
    check("one that is switched off stays off, and the grant says so", r.is_ok() && off(&one) && words(&r).contains("switched off"), &r, &mut f);
    grant(&two).expect("grant");
    let had = x.pw(&two);
    revoke(&two);
    switch_off(&two);
    let r = grant(&two);
    let said = words(&r);
    check("also without a record of its password", r.is_ok() && off(&two) && said.contains("switched off") && said.contains(&format!("db reset-password {} --yes", role(&two))), &r, &mut f);
    srv.su("postgres", &format!("ALTER ROLE \"{}\" LOGIN;", role(&two)));
    check("its password wasn't touched", signs_in(&two, &had), "", &mut f);
    let reset = x.on(|| ops::passwords::reset(srv, &x.secrets, Some(&two.id), &role(&two), true)).map_err(|e| e.hint().to_string());
    check("the command it names gives it the kept one", reset.is_ok() && signs_in(&two, &x.pw(&two)), &reset, &mut f);

    // Something else has the name of the grant's role, so the grant fails
    // after its login is ready.
    let three = ws("three");
    let new_one = "has a new password since this step; its old one is refused";
    let squat = group(DB, &three);
    grant(&three).expect("grant");
    let had = x.pw(&three);
    srv.su("postgres", &format!("ALTER ROLE \"{squat}\" LOGIN;"));
    let r = grant(&three);
    check("a grant that fails with the password left alone doesn't speak of it", r.as_ref().is_err_and(|e| !e.contains("password")) && signs_in(&three, &had), &r, &mut f);
    srv.su("postgres", &format!("ALTER ROLE \"{squat}\" NOLOGIN;"));
    revoke(&three);
    srv.su("postgres", &format!("CREATE ROLE \"{squat}\" LOGIN;"));
    let r = grant(&three);
    let still = login(*PORT, &role(&three), &had, "postgres", "SELECT 1;");
    check("one that fails after it set a new one says so", r.as_ref().is_err_and(|e| e.ends_with(&format!("{} {new_one}", role(&three)))) && still.as_ref().is_err_and(|e| e.contains("password authentication failed")), format!("{r:?} {still:?}"), &mut f);
    // A grant that failed takes back the role it was for: this one too.
    srv.su("postgres", &format!("DROP ROLE IF EXISTS \"{squat}\";"));
    let r = grant(&three);
    check("and the next one works", r.is_ok() && signs_in(&three, &x.pw(&three)), &r, &mut f);

    let stop_copy = copy_now(&x, false);
    let v = x.on(|| crate::switch::switch(x.rig, &x.secrets, DB, "stcopy", true, "owner")).map_err(|e| format!("{e:?}"));
    let there = x.rig.copy.su("postgres", &format!("SELECT rolname || ' ' || rolcanlogin FROM pg_roles WHERE rolname IN ('{}', '{}') ORDER BY rolcanlogin;", role(&one), role(&two)));
    check("a switch leaves it off too", v.is_ok() && there == [format!("{} false", role(&one)), format!("{} true", role(&two))], format!("{v:?} {there:?}"), &mut f);
    drop(stop_copy);
    done(x, vec![&one, &two, &three], f);
}

/// Two restores at once need the same role, which neither the records nor
/// Postgres have. The first ends while the second still needs it: only the
/// second's dump has a policy for it.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_two_restores_share_a_role_only_their_files_name() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.create(DB2);
    let (named, only_in_file) = (ws("named"), ws("file"));
    let (r, unused) = (role(&named), role(&only_in_file));
    let dump = |db: &str| format!(".k2/db/dumps/{}.dump", &db[db.len() - 3..]);
    for db in [DB, DB2] {
        x.migrate(db, if db == DB { "0001_init" } else { "0001_two" }, SCHEMA);
        for w in [&named, &only_in_file] {
            x.grant(db, w, "read", false, &[]).expect("grant");
        }
        if db == DB2 {
            srv.su(db, &format!("CREATE POLICY theirs ON people TO \"{r}\" USING (true);"));
        }
        x.on(|| ops::dump_db(x.rig, &x.secrets, &x.a.id, Some(db), &x.a.path, Some(&dump(db)))).unwrap_or_else(|e| panic!("dump: {}", e.hint()));
    }
    for db in [DB, DB2] {
        srv.su(db, "DROP POLICY IF EXISTS theirs ON people;");
        for w in [&named, &only_in_file] {
            x.on(|| ops::revoke_access(x.rig, Some(&x.a.id), db, &w.id)).expect("revoke");
        }
    }
    for db in [DB, DB2, "postgres"] {
        srv.su(db, &format!("DROP OWNED BY \"{r}\", \"{unused}\";"));
    }
    srv.su("postgres", &format!("DROP ROLE \"{r}\"; DROP ROLE \"{unused}\";"));
    let there = || srv.su("postgres", &format!("SELECT rolname FROM pg_roles WHERE rolname IN ('{r}', '{unused}') ORDER BY 1;"));
    assert!(there().is_empty(), "{:?}", there());

    // The second starts when the first has its roles; the first goes on when
    // the second has them too; the second when the first is done.
    let pair = || {
        let (send, get) = std::sync::mpsc::channel::<()>();
        (send, Mutex::new(get))
    };
    let (first_has, wait_first) = pair();
    let (second_has, wait_second) = pair();
    let (first_done, wait_done) = pair();
    let patience = std::time::Duration::from_secs(60);
    *x.rig.hook.lock().unwrap() = Some(Arc::new(move |at| {
        if at != "restoring" {
            return;
        }
        if std::thread::current().name() == Some("first") {
            first_has.send(()).unwrap();
            wait_second.lock().unwrap().recv_timeout(patience).expect("the second restore's roles");
        } else {
            second_has.send(()).unwrap();
            wait_done.lock().unwrap().recv_timeout(patience).expect("the first restore's end");
        }
    }));
    let (rig, secrets, id, path) = (x.rig, &x.secrets, x.a.id.as_str(), x.a.path.as_str());
    let restore = |db: &'static str| {
        crate::routes::with_test_ops(rig, || ops::restore_db(rig, secrets, id, Some(db), path, &dump(db))).map(|_| ()).map_err(|e| e.hint().to_string())
    };
    let (a, b) = std::thread::scope(|s| {
        let first = std::thread::Builder::new().name("first".into()).spawn_scoped(s, || restore(DB)).unwrap();
        wait_first.lock().unwrap().recv_timeout(patience).expect("the first restore's roles");
        let second = std::thread::Builder::new().name("second".into()).spawn_scoped(s, || restore(DB2)).unwrap();
        let a = first.join().unwrap();
        first_done.send(()).unwrap();
        (a, second.join().unwrap())
    });
    *x.rig.hook.lock().unwrap() = None;
    check("the first is restored", a.is_ok(), &a, &mut f);
    check("and the second, which still needed the role", b.is_ok(), &b, &mut f);
    let p = srv.su(DB2, "SELECT polname || ' ' || pg_get_userbyid(polroles[1]) FROM pg_policy WHERE polname = 'theirs';");
    check("the second's policy is back", p == [format!("theirs {r}")], &p, &mut f);
    check("the role a policy names stays, the other goes with the last restore", there() == [r.clone()], there(), &mut f);
    done(x, vec![&named, &only_in_file], f);
}

/// Roles an owner made by hand with names like the ones K5 gives a database's
/// Apps and grants: no record says K5 made them, so they are the owner's. A
/// first start, a revoke and a settle leave them exactly as they were, also
/// the migrator's membership in the login: doctor names it.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_role_named_like_k5s_without_a_record_is_the_owners() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", SCHEMA);
    let (one, two) = (ws("one"), ws("two"));
    x.grant(DB, &one, "read", false, &[]).expect("grant");
    x.grant(DB, &two, "read", false, &[]).expect("grant");
    let (reader, _) = app_names(DB, "reader");
    let grantish = format!("{}__ws_0123456789", &DB[..48]);
    let mig = format!("{DB}_migrator");
    srv.su("postgres", &format!(
        "CREATE ROLE \"{reader}\" LOGIN PASSWORD 'by-hand' NOINHERIT; CREATE ROLE \"{grantish}\" NOLOGIN; CREATE ROLE crew NOLOGIN;\n\
         GRANT crew TO \"{reader}\"; GRANT \"{grantish}\" TO \"{reader}\"; GRANT \"{reader}\" TO \"{mig}\"; GRANT \"{}\" TO \"{reader}\";\n\
         GRANT CONNECT ON DATABASE \"{DB}\" TO \"{reader}\", \"{grantish}\";",
        group(DB, &one)
    ));
    srv.su(DB, &format!(
        "GRANT USAGE ON SCHEMA app TO \"{reader}\", \"{grantish}\"; GRANT SELECT ON people, app.secret TO \"{reader}\"; GRANT SELECT, UPDATE ON salaries TO \"{grantish}\";\n\
         CREATE TABLE theirs_by_hand (id int); ALTER TABLE theirs_by_hand OWNER TO \"{grantish}\";\n\
         CREATE POLICY readers ON people TO \"{reader}\" USING (true);"
    ));
    let state = || {
        let mut v = srv.su("postgres", &format!(
            "SELECT rolname || ' ' || rolcanlogin || ' ' || rolinherit || ' ' || (rolpassword IS NOT NULL) FROM pg_authid WHERE rolname IN ('{reader}', '{grantish}') ORDER BY 1;\n\
             SELECT pg_get_userbyid(roleid) || ' > ' || pg_get_userbyid(member) FROM pg_auth_members WHERE pg_get_userbyid(member) IN ('{reader}', '{grantish}') OR pg_get_userbyid(roleid) IN ('{reader}', '{grantish}') ORDER BY 1;"
        ));
        v.extend(written(srv, DB, &[&reader, &grantish]));
        v.extend(srv.su(DB, "SELECT relname || ' ' || pg_get_userbyid(relowner) FROM pg_class WHERE relname = 'theirs_by_hand'; SELECT polname || ' ' || pg_get_userbyid(polroles[1]) FROM pg_policy WHERE polname = 'readers';"));
        // A place in the role of a grant K5 took back goes with that role.
        let theirs_gone = format!("{} > ", group(DB, &one));
        v.retain(|l| !l.starts_with(&theirs_gone));
        v
    };
    let differs = |was: &[String], now: &[String]| -> Vec<String> {
        was.iter().filter(|l| !now.contains(l)).map(|l| format!("gone: {l}")).chain(now.iter().filter(|l| !was.contains(l)).map(|l| format!("new: {l}"))).collect()
    };
    let reads = || login(*PORT, &reader, "by-hand", DB, "SELECT count(*) FROM people;");
    let before = state();
    check("it reads before", reads().as_deref() == Ok("1"), reads(), &mut f);

    k2_core::db::shared().lock().execute("DELETE FROM app_settings WHERE key = 'db_grants_moved_v1'", []).unwrap();
    let said = x.on(|| ops::groups::boot(x.rig, &x.secrets));
    let now = state();
    check("a first start leaves them as they were", now == before, format!("{:?} {said:?}", differs(&before, &now)), &mut f);
    let r = x.on(|| ops::revoke_access(x.rig, Some(&x.a.id), DB, &one.id)).map_err(|e| e.hint().to_string());
    let now = state();
    check("a revoke leaves them as they were", r.is_ok() && now == before, format!("{:?} {r:?}", differs(&before, &now)), &mut f);
    let after_revoke = now;
    let r = settle(&x);
    let now = state();
    check("a settle leaves them as they were", now == after_revoke, format!("{:?} {r:?}", differs(&after_revoke, &now)), &mut f);
    check("and it still reads", reads().as_deref() == Ok("1"), reads(), &mut f);
    let (listed, _) = x.on(|| ops::ungranted::report(x.rig));
    let words = serde_json::to_string(&listed).unwrap();
    check("the doctor names what the migrator can act as", words.contains(&format!("is a member of {reader}: it can act as that role")), &words, &mut f);
    check("the doctor says both are their owner's", [&reader, &grantish].iter().all(|r| words.contains(&format!("{r} has a name like")) && words.contains("left as its owner's; no workspace here uses it")), &words, &mut f);

    // The login of a workspace this server doesn't have, still let in.
    let gone = ops::default_agent_role(&uuid::Uuid::new_v4().to_string());
    srv.su("postgres", &format!("CREATE ROLE \"{gone}\" LOGIN PASSWORD 'old'; GRANT CONNECT ON DATABASE \"{DB}\" TO \"{gone}\";"));
    let (listed, _) = x.on(|| ops::ungranted::report(x.rig));
    let words = serde_json::to_string(&listed).unwrap();
    check("and names a login no workspace here has", words.contains(&format!("{gone} has a name like a workspace's")), &words, &mut f);
    done(x, vec![&one, &two], f);
}

/// Roles an agent made for its database with K5 carry K5's mark and are on
/// record; the database's inspect role carries its mark. They are the
/// database's own: a first start, a revoke, a settle and a restore leave
/// them as they are. A role with a mark K5 has no record of, or with the
/// record's name and no mark, is its owner's. (Its tables stay the
/// migrator's: a dump reads them as it.)
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_roles_an_agent_made_are_the_databases_own() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let srv = x.rig.main;
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", SCHEMA);
    let one = ws("one");
    x.grant(DB, &one, "read", false, &[]).expect("grant");
    let db_id = ops::target_row(&x.a.id, Some(DB)).unwrap().id;
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        // As db_roles keeps them.
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS db_roles (id TEXT PRIMARY KEY NOT NULL, database_id TEXT NOT NULL, name TEXT NOT NULL, pg_role TEXT NOT NULL, \
             state TEXT NOT NULL DEFAULT 'making', created_by TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);",
        )
        .unwrap();
        for (id, name, pg) in [("r-loader", "loader", "agent_loader"), ("r-plain", "plain", "agent_plain")] {
            conn.execute(
                "INSERT INTO db_roles (id, database_id, name, pg_role, state, created_by, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, 'ready', 'agent', 1, 1)",
                [id, &db_id, name, pg],
            )
            .unwrap();
        }
    }
    let inspect = "settle_drill_inspect";
    srv.su("postgres", &format!(
        "CREATE ROLE agent_loader LOGIN PASSWORD 'made'; COMMENT ON ROLE agent_loader IS 'k2:dbrole:r-loader';\n\
         CREATE ROLE {inspect} NOLOGIN; COMMENT ON ROLE {inspect} IS 'k2:platform:inspect:{DB}';\n\
         CREATE ROLE agent_plain NOLOGIN;\n\
         CREATE ROLE agent_fake NOLOGIN; COMMENT ON ROLE agent_fake IS 'k2:dbrole:no-such-record';\n\
         GRANT CONNECT ON DATABASE \"{DB}\" TO agent_loader;"
    ));
    let made = ["agent_loader", inspect, "agent_plain", "agent_fake"];
    srv.su(DB, &format!(
        "GRANT USAGE ON SCHEMA app TO {all}; GRANT SELECT ON people, app.secret TO {all}; GRANT INSERT ON people TO agent_loader;",
        all = made.join(", ")
    ));
    // Asked of Postgres: which K5 counts as its own, and as the database's.
    let row = ops::target_row(&x.a.id, Some(DB)).unwrap();
    let ask = |which: &dyn Fn(&str) -> String| -> Vec<String> {
        made.iter()
            .filter(|r| srv.su("postgres", &format!("SELECT {};", which(&ops::pg_quote_literal(r)))) == ["t"])
            .map(|r| r.to_string())
            .collect()
    };
    let k2 = ask(&|lit| ops::settle::k2_role_sql(lit).unwrap());
    let own = ask(&|lit| ops::settle::own_roles(&row).expect("the records").sql(lit));
    let ours = vec!["agent_loader".to_string(), inspect.to_string()];
    check("the server's: the marked ones on record, not the others", k2 == ours, &k2, &mut f);
    check("and the database's own", own == ours, &own, &mut f);

    let state = || {
        let mut v = written(srv, DB, &made);
        v.extend(srv.su("postgres", "SELECT rolname || ' ' || rolcanlogin FROM pg_roles WHERE rolname LIKE 'agent\\_%' OR rolname LIKE 'settle\\_drill\\_%' ORDER BY 1;"));
        v
    };
    let differs = |was: &[String], now: &[String]| -> Vec<String> {
        was.iter().filter(|l| !now.contains(l)).map(|l| format!("gone: {l}")).chain(now.iter().filter(|l| !was.contains(l)).map(|l| format!("new: {l}"))).collect()
    };
    let reads = || login(*PORT, "agent_loader", "made", DB, "SELECT count(*) FROM people;");
    let before = state();
    check("the agent's login reads before", reads().as_deref() == Ok("1"), reads(), &mut f);
    k2_core::db::shared().lock().execute("DELETE FROM app_settings WHERE key = 'db_grants_moved_v1'", []).unwrap();
    let said = x.on(|| ops::groups::boot(x.rig, &x.secrets));
    let now = state();
    check("a first start leaves them as they were", now == before, format!("{:?} {said:?}", differs(&before, &now)), &mut f);
    let r = x.on(|| ops::revoke_access(x.rig, Some(&x.a.id), DB, &one.id)).map_err(|e| e.hint().to_string());
    let now = state();
    check("a revoke too", r.is_ok() && now == before, format!("{:?} {r:?}", differs(&before, &now)), &mut f);
    let r = settle(&x);
    let now = state();
    check("a settle too", r.is_ok() && now == before, format!("{:?} {r:?}", differs(&before, &now)), &mut f);
    x.dump("made.dump");
    let r = x.restore("made.dump");
    let now = state();
    check("a restore too", r.is_ok() && now == before, format!("{:?} {r:?}", differs(&before, &now)), &mut f);
    check("and the agent's login reads after it", reads().as_deref() == Ok("1"), reads(), &mut f);
    done(x, vec![&one], f);
}

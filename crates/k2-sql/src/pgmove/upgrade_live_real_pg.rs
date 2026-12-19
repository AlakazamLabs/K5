//! Real Postgres: `db upgrade --live` from 16 to 17, through the machine's own
//! steps ([`start`], [`tick`], [`switch`], [`abort_run`]), over the two servers
//! of [`super::upgrade_real_pg`]. The root helper's steps run its own SQL
//! ([`k2_root_proto::pg_dual`]); K2's records are the fakes' ([`FakeStore`]).
//! `#[ignore]`, and run with that one.

use std::time::{Duration, Instant};

use k2_root_proto::pg_dual::{self as pd, DualNames, DualSecret};

use super::upgrade_real_pg::{jobs, moved_whole, now, Pg, Two, DB, OWNER};
use super::*;
use crate::pgmove::subscribe::subscribe;
use crate::table_counts::fixture::ROWS;
use crate::test_pg::check;

impl DualOps for Two {
    fn ready(&self) -> Result<(), String> {
        Ok(())
    }
    fn logical_conf(&self, _m: Major, _wal_keep_mb: Option<u32>, _if_logical: bool) -> Result<Value, String> {
        Ok(json!({"walLevel": "logical", "changed": false}))
    }
    fn dump_schema(&self, _from: Major, _to: Major, db: &str, tag: &str) -> Result<u64, String> {
        self.dump_as(db, tag, &["--schema-only"])
    }
    fn restore_keep_force_off(&self, _to: Major, db: &str, tag: &str, role: &str, password: &str) -> Result<Vec<u32>, String> {
        self.restore_as_owner(db, tag, role, password, true)
    }
    fn force_rls(&self, m: Major, db: &str, oids: &[u32]) -> Result<(), String> {
        self.on(m).su(db, &pd::force_rls_sql(oids)).map(|_| ())
    }
    fn dual(&self, op: DualOp, _from: Major, _to: Major, db: &str, id: &str, password: Option<&str>) -> Result<Value, String> {
        let n = DualNames::of(id).ok_or("not a run's id")?;
        let secret = || password.map(|p| DualSecret { password: p.into() }).ok_or("no password");
        let drop_both = || -> Result<(), String> {
            if self.new.su(db, &pd::subscription_count_sql(&n)).is_ok_and(|c| c == "1") {
                self.new.su(db, &pd::drop_subscription_sql(&n))?;
            }
            self.old.su(db, &pd::detach_source_sql(&n, db)).map(|_| ())
        };
        let side = |pg: &Pg, sql: String| -> Value {
            pg.su(db, &sql).and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string())).unwrap_or_else(|e| json!({ "error": e }))
        };
        match op {
            DualOp::SetupSource => {
                self.old.su("postgres", &pd::setup_role_sql(&n, db, &secret()?))?;
                self.old.su(db, &pd::setup_db_sql(&n, db))?;
            }
            DualOp::Subscribe => subscribe(self, 16, 17, db, id, &secret()?)?,
            DualOp::Detach => drop_both()?,
            DualOp::Teardown => {
                // The kept source is closed by now: opened for the cleanup alone.
                let closed = self.old.su("postgres", &pd::db_open_sql(db))? == "false";
                if closed {
                    self.old.su("postgres", &pd::open_for_cleanup_sql(db))?;
                }
                drop_both()?;
                if closed {
                    self.old.su("postgres", &pd::close_after_cleanup_sql(db))?;
                }
                self.old.su("postgres", &pd::drop_role_sql(&n, db))?;
            }
            DualOp::Status => return Ok(json!({"source": side(&self.old, pd::status_source_sql(&n)), "target": side(&self.new, pd::status_target_sql(&n))})),
        }
        Ok(json!({}))
    }
    fn restart_cluster(&self, _m: Major) -> Result<(), String> {
        Err("not part of the test".into())
    }
    fn refresh_matviews(&self, m: Major, _port: u16, db: &str, role: &str, password: &str, _timeout_secs: u64) -> Result<(), String> {
        self.on(m).login(role, password, db, pd::REFRESH_SQL).map(|_| ())
    }
}

/// Ticks until every table streams.
fn streams(two: &Two, env: &FakeEnv, store: &FakeStore, mut run: DualRun) -> DualRun {
    let end = Instant::now() + Duration::from_secs(90);
    loop {
        run = tick(two, two, env, store, run);
        if run.state == RunState::Streaming {
            return run;
        }
        let log = two.new.log().lines().rev().take(40).collect::<Vec<_>>().join("\n");
        assert!(Instant::now() < end && run.state == RunState::Syncing, "it doesn't stream: {:?} {:?}\n{log}", run.state, run.lag);
        std::thread::sleep(Duration::from_millis(300));
    }
}

fn begin((two, env): (Two, FakeEnv)) -> (Two, FakeEnv, FakeStore, DualRun) {
    let store = FakeStore::new();
    let o = LiveOpts { base: now(), replica_identity_full: true, dual_ok: true };
    let run = start(&two, &two, &env, &store, DB, &o).expect("the live upgrade starts");
    let run = streams(&two, &env, &store, run);
    (two, env, store, run)
}

const SUBSCRIBER: &str = "SELECT pg_catalog.pg_get_userbyid(subowner) FROM pg_catalog.pg_subscription;";

#[test]
#[ignore = "needs Postgres 16 and 17 binaries (REALPG_UPGRADE=1, REALPG_BIN16, REALPG_BIN17)"]
fn real_pg_an_upgrade_live() {
    let (two, env, store, live) = begin(jobs(5497, "live"));
    let mut f: Vec<String> = Vec::new();
    let whose = two.new.su("postgres", SUBSCRIBER);
    check("the subscription is the database's owner's", whose.as_deref() == Ok(OWNER), &whose, &mut f);
    let pause = crate::pgmove::pause::of(&two, 16, DB);
    check("the pause is estimated", pause == Some((2, 5)), pause, &mut f);
    // Writes while it streams: a table without a key, and one with.
    two.old
        .login(
            OWNER,
            "pw-m",
            DB,
            "INSERT INTO app.orders SELECT 'while it streams', v FROM generate_series(1, 3) v;\nUPDATE app.orders SET note = 'changed' WHERE id = 7;\nDELETE FROM app.orders WHERE id = 6;\n\
             INSERT INTO app.keyed VALUES (4);\nUPDATE app.keyed SET id = 5 WHERE id = 1;\nDELETE FROM app.keyed WHERE id = 2;",
        )
        .expect("writes on the source");
    let live = streams(&two, &env, &store, live);
    check("it streams", live.lag.errors.is_empty() && live.lag.sync_errors == 0 && live.lag.apply_errors == 0, &live.lag, &mut f);
    let (p, run) = switch(&two, &two, &env, &store, DB, &SwitchOpts { actor: "owner".into(), now: true, refresh_timeout_secs: None }).expect("the switch");
    check("the switch succeeds", p.state == MoveState::Succeeded && run.state == RunState::Switched && p.diff.is_empty(), (&p.state, &p.last_error, &p.diff, &p.warnings), &mut f);
    if p.state == MoveState::Succeeded {
        // orders: 7 + 3 - 1; keyed: 3 + 1 - 1.
        let rows = ROWS.map(|(t, n)| (t, if t == "app.orders" { n + 2 } else { n }));
        moved_whole(&two, &rows, &mut f);
        let changed = two.new.login(OWNER, "pw-m", DB, "SELECT count(*) FROM app.orders WHERE note = 'changed';\nSELECT string_agg(id::text, ',' ORDER BY id) FROM app.keyed;");
        check("updates and deletes came along", changed.as_deref() == Ok("1\n3,4,5"), &changed, &mut f);
    }
    let left = two.new.su("postgres", "SELECT count(*) FROM pg_catalog.pg_subscription;");
    check("no subscription stays", left.as_deref() == Ok("0"), &left, &mut f);
    assert!(f.is_empty(), "{} check(s) failed:\n{}", f.len(), f.join("\n"));
}

#[test]
#[ignore = "needs Postgres 16 and 17 binaries (REALPG_UPGRADE=1, REALPG_BIN16, REALPG_BIN17)"]
fn real_pg_a_live_upgrade_is_aborted() {
    let (two, env, store, live) = begin(jobs(5499, "abort"));
    let mut f: Vec<String> = Vec::new();
    let run = abort_run(&two, &two, &env, &store, live, "the test ends it", false);
    check("it is aborted", run.state == RunState::Aborted, (&run.state, &run.last_error), &mut f);
    let left = two.old.su("postgres", "SELECT (SELECT count(*) FROM pg_catalog.pg_replication_slots) + (SELECT count(*) FROM pg_catalog.pg_roles WHERE rolname LIKE 'k2\\_repl\\_%');");
    check("no slot and no role stays on 16", left.as_deref() == Ok("0"), &left, &mut f);
    let copy = two.new.su("postgres", &format!("SELECT count(*) FROM pg_catalog.pg_database WHERE datname = '{DB}';"));
    check("the new copy is gone", copy.as_deref() == Ok("0"), &copy, &mut f);
    let serves = two.old.login(OWNER, "pw-m", DB, "CREATE TABLE app.after_it (id int);\nSELECT count(*) FROM app.orders;");
    check("the source serves, schema changes too", serves.as_deref() == Ok("7"), &serves, &mut f);
    let (old, new) = (crate::table_counts::fixture::notes(&two.old.log()), crate::table_counts::fixture::notes(&two.new.log()));
    check("every note is a t", old.1 + new.1 == 0, (old, new), &mut f);
    assert!(f.is_empty(), "{} check(s) failed:\n{}", f.len(), f.join("\n"));
}

/// A run whose subscription is still postgres's, with the new copy's server
/// down at first; and the tables whose owner the database's owner can't act as.
#[test]
#[ignore = "needs Postgres 16 and 17 binaries (REALPG_UPGRADE=1, REALPG_BIN16, REALPG_BIN17)"]
fn real_pg_a_live_upgrade_open_at_the_start_gets_its_owner() {
    let (two, env) = jobs(5501, "open");
    let mut f: Vec<String> = Vec::new();
    let others = || {
        let t = two.old.su(DB, &crate::pgmove::helper_ops::script(DB, &catalog::live_facts_sql())).expect("the facts");
        serde_json::from_str::<Value>(&t).expect("JSON")["notTheOwners"].clone()
    };
    two.old
        .su(DB, &format!("CREATE ROLE third;\nGRANT third TO {OWNER} WITH INHERIT TRUE, SET FALSE;\nCREATE TABLE app.thirds (id int) PARTITION BY RANGE (id);\nALTER TABLE app.thirds OWNER TO third;"))
        .expect("a third role's table");
    let named = others();
    check("a table of a role the owner can't act as is named", named == json!(["app.thirds"]), &named, &mut f);
    two.old.su(DB, &format!("GRANT third TO {OWNER} WITH SET TRUE;")).expect("now it can");
    let named = others();
    check("and not once it can", named == json!([]), &named, &mut f);
    two.old.su(DB, "DROP TABLE app.thirds;\nDROP ROLE third;").expect("gone again");

    let (two, env, store, mut live) = begin((two, env));
    two.new.su(DB, &format!("ALTER SUBSCRIPTION \"k2_dual_{}\" OWNER TO postgres;", live.objects.object_id)).expect("as an older setup left it");
    live.objects.subscription_owned = false;
    store.save_run(&live).expect("on record");
    two.new.down();
    let told = boot_runs(&two, &two, &env, &store);
    check("the start says it couldn't", told.len() == 1 && told[0].contains("the subscription's owner"), &told, &mut f);
    let run = tick(&two, &two, &env, &store, store.only());
    check("a look while it is down changes nothing", !run.objects.subscription_owned && run.state.open(), (&run.state, &run.lag), &mut f);
    two.new.up();
    let run = tick(&two, &two, &env, &store, store.only());
    let whose = two.new.su("postgres", SUBSCRIBER);
    check("the next look hands it over", run.objects.subscription_owned && whose.as_deref() == Ok(OWNER), (&whose, &run.lag), &mut f);
    two.old.login(OWNER, "pw-m", DB, "INSERT INTO app.orders VALUES ('after it', 1);").expect("one more row");
    let end = Instant::now() + Duration::from_secs(60);
    while two.new.su(DB, "SELECT count(*) FROM pg_catalog.pg_stat_subscription WHERE pid IS NOT NULL;").as_deref() != Ok("1")
        || two.old.su("postgres", "SELECT count(*) FROM pg_catalog.pg_stat_replication;").as_deref() != Ok("1")
    {
        assert!(Instant::now() < end, "its worker doesn't come back:\n{}", two.new.log().lines().rev().take(30).collect::<Vec<_>>().join("\n"));
        std::thread::sleep(Duration::from_millis(300));
    }
    streams(&two, &env, &store, store.only());
    let (p, _) = switch(&two, &two, &env, &store, DB, &SwitchOpts { actor: "owner".into(), now: true, refresh_timeout_secs: None }).expect("the switch");
    check("the switch succeeds", p.state == MoveState::Succeeded && p.diff.is_empty(), (&p.state, &p.last_error, &p.diff), &mut f);
    if p.state == MoveState::Succeeded {
        moved_whole(&two, &ROWS.map(|(t, n)| (t, if t == "app.orders" { n + 1 } else { n })), &mut f);
    }
    assert!(f.is_empty(), "{} check(s) failed:\n{}", f.len(), f.join("\n"));
}

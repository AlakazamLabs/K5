//! Real Postgres: a removal of people that starts while its database is
//! being switched to another copy. The dump it takes first is of the copy
//! it then deletes from, never of the one that is being left.

use super::*;

/// The copy has a row the database left behind has lost since: the dump
/// made after the switch holds it, and none is made half way.
#[test]
#[ignore = "runs only with REALPG_RESTORE=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_a_removals_dump_waits_for_a_switch() {
    let _g = crate::sql_server_test_lock();
    let x = fx();
    let mut f = Vec::new();
    x.migrate(DB, "0001_init", &format!("{SCHEMA}CREATE TABLE theirs (v text); INSERT INTO theirs VALUES ('only in the copy');"));
    let stop_copy = copy_now(&x, false);
    x.rig.main.su(DB, "DELETE FROM theirs;");
    let secrets: &'static MemSecretStore = Box::leak(Box::new(MemSecretStore { map: Mutex::new(x.secrets.map.lock().unwrap().clone()) }));
    let (rig, id, path) = (x.rig, x.a.id.clone(), x.a.path.clone());
    let dump_first = move || {
        crate::routes::with_test_ops(rig, || ops::dump_before_removal(rig, secrets, &id, DB, &path, &|_| {}).map(|(rel, _)| rel).map_err(|e| e.hint().to_string()))
    };
    let beside: Arc<Mutex<Vec<Result<String, String>>>> = Arc::default();
    let (began, at) = (beside.clone(), dump_first.clone());
    let double = crate::host::removal_double::set(None, move |_| {
        let at = at.clone();
        began.lock().unwrap().push(std::thread::spawn(at).join().unwrap());
    });
    let v = x.on(|| crate::switch::switch(x.rig, &x.secrets, DB, "stcopy", true, "owner")).map_err(|e| format!("{e:?}"));
    drop(double);
    check("the switch goes on beside it", v.as_ref().is_ok_and(|v| v["switched"] == json!(true)), format!("{v:?}"), &mut f);
    let beside = beside.lock().unwrap().clone();
    check("a dump asked for half way: none is taken, and it says what runs", matches!(&beside[..], [Err(e)] if e.contains("another change to")), &beside, &mut f);
    let after = dump_first();
    let rows = after.clone().and_then(|rel| {
        let out = x.rig.run_cmd("pg_restore", &["-a", "-n", "public", "-t", "theirs", "-f", "-", &format!("{}/{rel}", x.a.path)], &[], None)?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    });
    check("after it, the dump is of the copy it is on now", rows.as_ref().is_ok_and(|r| r.contains("only in the copy")), &rows, &mut f);
    drop(stop_copy); // before its folder goes with the first server's
    done(x, vec![], f);
}

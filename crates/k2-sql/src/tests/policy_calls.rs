//! The warning of `db migrate` and the list of `db doctor` about policies
//! that call a function once per row, on the in-memory Postgres stand-in.
//! What real servers answer is `real_pg_helpers`'s.

use super::*;

#[test]
fn migrate_warns_the_doctor_lists_and_neither_fails() {
    let _g = sql_server_test_lock();
    k2_core::db::init_for_tests();
    seed_running_sidecar();
    let dir = std::env::temp_dir().join(format!("k2-policy-calls-{}", uuid::Uuid::new_v4()));
    let migs = dir.join(".k2/db/migrations");
    std::fs::create_dir_all(&migs).unwrap();
    let path = dir.to_string_lossy().into_owned();
    let pid = insert_project("policy-calls", &path);
    let ops = FakeSystemOps::baked();
    let secrets = MemSecretStore::default();
    let db = ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create")["name"].as_str().expect("name").to_string();
    let bare = serde_json::json!([{
        "table": "public.notes", "policy": "own", "qual": "(owner = k2.skin_uid())", "check": null, "functions": [{ "schema": "k2", "name": "skin_uid", "call": "k2.skin_uid()", "kind": "plain" }],
    }])
    .to_string();
    let answers = |a: &[&str]| ops.pg.lock().expect("pg").policy_calls = a.iter().map(|s| s.to_string()).collect();
    let mut n = 0;
    let mut migrate = || {
        n += 1;
        std::fs::write(migs.join(format!("000{n}_t{n}.sql")), format!("CREATE TABLE t{n} (id int);")).unwrap();
        ops::migrate(&ops, &secrets, &pid, &path, None).expect("a warning never fails a migration")
    };

    answers(&["[]", &bare]);
    let v = migrate();
    let w = v["warnings"].as_array().expect("warned");
    assert_eq!(w.len(), 1, "{v}");
    let line = w[0].as_str().unwrap();
    assert!(line.contains("ALTER POLICY \"own\" ON public.notes USING ((owner = (SELECT k2.skin_uid())));") && line.contains("study db"), "{line}");
    assert_eq!(v["applied"], serde_json::json!(["0001_t1"]));

    answers(&[&bare, &bare]);
    assert!(migrate().get("warnings").is_none(), "an older policy isn't warned about again");
    answers(&["garbage", &bare]);
    let v = migrate();
    assert!(v["ok"] == true && v.get("warnings").is_none(), "an answer that can't be read is the doctor's to say: {v}");
    let v = ops::migrate(&ops, &secrets, &pid, &path, None).expect("nothing to run");
    assert!(v["noop"] == true && v.get("warnings").is_none(), "{v}");

    answers(&[]);
    let plain = supervisor::doctor_with(&ops);
    assert_eq!((&plain["policyCalls"], &plain["policiesNotChecked"]), (&serde_json::json!([]), &serde_json::json!([])));
    answers(&[&bare]);
    let d = supervisor::doctor_with(&ops);
    assert_eq!(d["policyCalls"][0]["database"], db, "{d}");
    assert_eq!(d["policyCalls"][0]["calls"], serde_json::json!(["k2.skin_uid()"]), "{d}");
    assert_eq!(d["ok"], plain["ok"], "the server's health is its own answer");
    assert!(d["hint"].as_str().is_some_and(|h| h.contains("ALTER POLICY")), "the person output prints the hint: {d}");
    answers(&["garbage"]);
    let d = supervisor::doctor_with(&ops);
    assert!(d["policiesNotChecked"][0].as_str().is_some_and(|u| u.starts_with(&db)), "{d}");
    let _ = std::fs::remove_dir_all(dir);
}

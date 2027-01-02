//! A node that is removed, or taken from a workspace, takes the secrets
//! shared with jobs on it along: granting it again, or adding the machine
//! again, brings none back. Other workspaces, other nodes and `*` keep
//! theirs. Temp HOME, test DB and vault.

use k2_vault::{Consumer, Delivery, GrantRequest, Kind, Namespace, PutRequest, Scope, SecretBytes, SecretStore, Selector};
use serde_json::{json, Value};

use super::*;
use crate::compute_secrets::{covering, Via};

pub(crate) fn ws(tag: &str) -> (String, String) {
    let id = uuid::Uuid::new_v4().to_string();
    let handle = format!("{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let db = k2_core::db::shared();
    db.lock()
        .execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", rusqlite::params![id, handle, format!("/tmp/node-gone-{handle}")])
        .expect("seed project");
    (id, handle)
}

/// An active node granted to each of `to`. Returns its row.
pub(crate) fn node(name: &str, fp: &str, to: &[&str]) -> NodeRow {
    let id = format!("node-gone-{}", uuid::Uuid::new_v4().simple());
    let db = k2_core::db::shared();
    let conn = db.lock();
    store::insert_pending_node(&conn, &id, name, fp, "pem", &BTreeMap::new(), "owner", "123456", 1).expect("node");
    store::confirm_node(&conn, &id, "owner", 2).expect("confirm");
    for w in to {
        store::set_grant(&conn, &id, w, &store::GrantLimits::default(), "owner", 3).expect("grant");
    }
    store::node_by_id(&conn, &id).expect("row")
}

pub(crate) fn secret(ws_id: &str, name: &str) -> String {
    let mut r = PutRequest::new(Namespace::User, Scope::workspace(ws_id), name, Kind::Generic);
    r.default_delivery = Some(Delivery::Env);
    r.delivery_ceiling = Some(Delivery::Env);
    crate::vault::get().expect("vault open").put(r, SecretBytes::from_slice(b"k2test-node-gone-NOT-REAL"), &Actor::Owner).expect("put").meta.id
}

pub(crate) fn share(secret_id: &str, ws_id: &str, node: &str) {
    let g = GrantRequest {
        selector: Selector::Id(secret_id.into()),
        consumer: Consumer::compute(ws_id, node),
        delivery: Delivery::Env,
        env_name: None,
        file_name: None,
        hosts_narrowed: None,
        expires_at: None,
        version: None,
    };
    crate::vault::get().expect("vault open").grant(g, &Actor::Owner).expect("owner shares");
}

/// Serve another vault in the test vault's place, as a restore does: here
/// one more opening of the same files.
pub(crate) fn put_in_place() -> std::sync::Arc<k2_vault::LocalVault> {
    let old = crate::vault::ensure_test_vault();
    let v = k2_vault::LocalVault::open(old.dir(), old.key_store().clone(), k2_vault::OpenOptions { kdf: k2_vault::confirm::KdfCost::Floor }).expect("open");
    let v = std::sync::Arc::new(v);
    crate::vault::replace(v.clone());
    v
}

/// The names of the secrets shared with `ws_id`'s jobs on `node`.
pub(crate) fn shared(ws_id: &str, node: &str) -> Vec<String> {
    let mut n: Vec<String> = crate::vault::get().expect("vault open").grants_to(&Consumer::compute(ws_id, node)).expect("grants").into_iter().map(|(_, n)| n).collect();
    n.sort();
    n
}

/// The events of `kind` on `node`: (who, workspace, detail).
fn events(kind: &str, node: &str) -> Vec<(String, Option<String>, Value)> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let mut st = conn.prepare("SELECT actor, workspace_id, detail_json FROM compute_events WHERE kind = ?1 AND node_id = ?2 ORDER BY workspace_id").expect("sql");
    let rows = st.query_map([kind, node], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?))).expect("rows");
    rows.map(|r| r.map(|(a, w, d)| (a, w, serde_json::from_str(&d).expect("json"))).expect("row")).collect()
}

fn revoke(node: &str, handle: &str) -> Value {
    grant_revoke(&Who::Owner, json!({ "node": node, "workspace": handle }).to_string().as_bytes(), None).expect("revoked")
}

fn regrant(n: &NodeRow, ws_id: &str) {
    let db = k2_core::db::shared();
    store::set_grant(&db.lock(), &n.id, ws_id, &store::GrantLimits::default(), "owner", 9).expect("grant again");
}

#[test]
fn a_node_taken_from_a_workspace_takes_its_secrets_along() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    crate::vault::ensure_test_vault();
    let ((a, a_handle), (b, _)) = (ws("nga"), ws("ngb"));
    let n = node("gone-n1", "fp-gone-1", &[&a, &b]);
    let other = node("gone-n2", "fp-gone-2", &[&a]);
    let (s1, s2, sb) = (secret(&a, "KEY_ONE"), secret(&a, "KEY_TWO"), secret(&b, "KEY_B"));
    for s in [&s1, &s2] {
        share(s, &a, &n.id);
    }
    share(&s1, &a, &other.id);
    share(&s1, &a, "*");
    share(&sb, &b, &n.id);
    assert!(matches!(covering(&a, &n, &s2), Some((_, Via::Node))));

    let out = revoke("gone-n1", &a_handle);
    assert_eq!((&out["removed"], &out["secretsRemoved"]), (&json!(true), &json!(["KEY_ONE", "KEY_TWO"])), "{out}");
    assert!(out["note"].as_str().is_some_and(|x| x.contains("KEY_ONE, KEY_TWO") && x.contains("only sharing it again brings that back")), "{out}");
    assert!(shared(&a, &n.id).is_empty());
    assert_eq!((shared(&a, &other.id), shared(&a, "*"), shared(&b, &n.id)), (vec!["KEY_ONE".to_string()], vec!["KEY_ONE".to_string()], vec!["KEY_B".to_string()]), "the others keep theirs");
    assert_eq!(events("secret_shares_removed", &n.id), vec![("owner".to_string(), Some(a.clone()), json!({ "name": "gone-n1", "secrets": ["KEY_ONE", "KEY_TWO"] }))]);

    // Granted again: none comes back.
    regrant(&n, &a);
    assert!(shared(&a, &n.id).is_empty());
    assert!(covering(&a, &n, &s2).is_none(), "a person shares it again");

    // With nothing shared the answer is as it always was.
    let out = revoke("gone-n1", &a_handle);
    assert_eq!(out["note"], "queued and running jobs keep going; new runs are refused", "{out}");
    assert!(out.get("secretsRemoved").is_none() && out.get("secretsLeft").is_none(), "{out}");
}

#[test]
fn a_removed_node_takes_every_workspaces_secrets_along() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    crate::vault::ensure_test_vault();
    let ((a, _), (b, _)) = (ws("ngc"), ws("ngd"));
    let n = node("gone-n3", "fp-gone-3", &[&a, &b]);
    let other = node("gone-n4", "fp-gone-4", &[&a]);
    let (sa, sb) = (secret(&a, "KEY_A"), secret(&b, "KEY_B"));
    share(&sa, &a, &n.id);
    share(&sb, &b, &n.id);
    share(&sa, &a, &other.id);

    crate::compute_routes::remove_now("owner", &n).expect("removed");
    assert!(shared(&a, &n.id).is_empty() && shared(&b, &n.id).is_empty());
    assert_eq!(shared(&a, &other.id), ["KEY_A"], "another node keeps its own");
    let said = events("secret_shares_removed", &n.id);
    assert!(said.iter().all(|(who, _, _)| who == "owner"), "{said:?}");
    let mut of: Vec<(Option<String>, Value)> = said.into_iter().map(|(_, w, d)| (w, d["secrets"].clone())).collect();
    of.sort_by_key(|(w, _)| w.clone());
    let mut want = vec![(Some(a.clone()), json!(["KEY_A"])), (Some(b.clone()), json!(["KEY_B"]))];
    want.sort_by_key(|(w, _)| w.clone());
    assert_eq!(of, want);

    // The same machine under the same name again: a node of its own.
    let again = node("gone-n3", "fp-gone-3", &[&a, &b]);
    assert_ne!(again.id, n.id);
    assert!(covering(&a, &again, &sa).is_none() && covering(&b, &again, &sb).is_none());
}

/// A retired agent's jobs get nothing any more, whatever the share named,
/// and bringing it back returns none.
#[test]
fn a_retired_agents_shares_go_and_stay_gone() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    crate::vault::ensure_test_vault();
    let ((a, a_handle), (b, _)) = (ws("nge"), ws("ngf"));
    let n = node("gone-n5", "fp-gone-5", &[&a, &b]);
    // Shared with it, never granted to it: no grant row leads there.
    let far = node("gone-n6", "fp-gone-6", &[]);
    let (sa, sb) = (secret(&a, "KEY_A"), secret(&b, "KEY_B"));
    for at in [n.id.as_str(), far.id.as_str(), "*"] {
        share(&sa, &a, at);
    }
    share(&sb, &b, &n.id);
    let retire = |route: &str, body: Value| -> Value {
        let owner = crate::sidecar_routes::Caller::Owner;
        let r = match route {
            "set" => crate::agent_retirement_routes::handle_set(owner, true, body.to_string().as_bytes(), "test"),
            _ => crate::agent_retirement_routes::handle_clear(owner, true, body.to_string().as_bytes(), "test"),
        };
        assert!(r.status.starts_with("200"), "{route}: {}", r.body);
        serde_json::from_str(&r.body).expect("json")
    };
    let v = retire("set", json!({ "q": a_handle, "note": "its work is done", "successor": "" }));
    let step = v["steps"].as_array().expect("steps").iter().find(|s| s["step"] == "remove-compute-secrets").cloned().expect("the step");
    assert_eq!((&step["status"], &step["secrets"]), (&json!("done"), &json!(["KEY_A"])), "{step}");
    let none = |what: &str| {
        for at in [n.id.as_str(), far.id.as_str(), "*"] {
            assert!(shared(&a, at).is_empty(), "{what}: {at}");
        }
    };
    none("retired");
    assert_eq!(shared(&b, &n.id), ["KEY_B"], "another agent keeps its own");
    retire("clear", json!({ "q": a_handle }));
    regrant(&n, &a);
    none("brought back");
}

/// "Allow compute nodes" off takes the shares along, every kind; on again
/// gives the nodes back and no share.
#[test]
fn the_compute_switch_off_takes_the_shares() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    crate::vault::ensure_test_vault();
    let (a, a_handle) = ws("ngg");
    let n = node("gone-n7", "fp-gone-7", &[&a]);
    let sa = secret(&a, "KEY_A");
    share(&sa, &a, &n.id);
    share(&sa, &a, "*");
    let switch = |on: bool| crate::compute_routes::set_agent_compute(&a, &a_handle, on, &store::GrantLimits::default(), "owner").expect("switched");
    let v = switch(false);
    assert_eq!(v["secretsRemoved"], json!(["KEY_A"]), "{v}");
    assert!(shared(&a, &n.id).is_empty() && shared(&a, "*").is_empty());
    switch(true);
    assert!(store::grant(&k2_core::db::shared().lock(), &n.id, &a).is_some(), "the node is back");
    assert!(covering(&a, &n, &sa).is_none(), "the secret isn't");
}

/// Deleting a workspace leaves neither a grant nor a share, by whichever of
/// the three ways it is deleted.
#[test]
fn a_deleted_workspace_leaves_no_share() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    crate::vault::ensure_test_vault();
    let (b, _) = ws("ngi");
    let n = node("gone-n8", "fp-gone-8", &[&b]);
    share(&secret(&b, "KEY_B"), &b, &n.id);
    for way in ["projects/delete", "workspace/remove", "agent/retire"] {
        let (a, handle) = ws("ngh");
        regrant(&n, &a);
        share(&secret(&a, "KEY_A"), &a, &n.id);
        let r = match way {
            "projects/delete" => crate::db_routes::handle_projects_delete_as(json!({ "id": a }).to_string().as_bytes(), true),
            "workspace/remove" => {
                let p = std::collections::HashMap::from([("path".to_string(), format!("/tmp/node-gone-{handle}"))]);
                crate::workspace_routes::dispatch("/cli/workspace/remove", &p).expect("the route")
            }
            _ => crate::agent_retire::handle_agent_retire_as(json!({ "q": handle }).to_string().as_bytes(), true),
        };
        assert!(r.status.starts_with("200"), "{way}: {}", r.body);
        assert!(shared(&a, &n.id).is_empty(), "{way}");
        assert!(store::grant(&k2_core::db::shared().lock(), &n.id, &a).is_none(), "{way}: its grant row went too");
    }
    assert_eq!(shared(&b, &n.id), ["KEY_B"], "another workspace keeps its own");
}

/// The vault closed while a node is taken: the node goes at once, nothing is
/// granted there again until the share is gone, and it goes when the vault
/// is open.
#[test]
fn a_closed_vault_keeps_nothing_alive() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    crate::vault::ensure_test_vault();
    let (a, a_handle) = ws("ngj");
    let n = node("gone-n9", "fp-gone-9", &[&a]);
    let sa = secret(&a, "KEY_A");
    share(&sa, &a, &n.id);
    let granted = || store::grant(&k2_core::db::shared().lock(), &n.id, &a).is_some();
    let grant = || crate::compute_routes::grant_set(&Who::Owner, json!({ "node": "gone-n9", "workspace": a_handle }).to_string().as_bytes(), None);

    crate::vault::close_for_test();
    let out = revoke("gone-n9", &a_handle);
    assert_eq!((&out["removed"], &out["secretsLeft"]), (&json!(true), &json!("vault_not_open")), "{out}");
    assert!(!granted(), "the node is gone at once");
    assert_eq!(marks_at(&path()).expect("marks"), [Mark::node_of(&n, &a, "owner")]);
    let e = grant().expect_err("not while the share is there");
    assert_eq!((e.status, e.code), (409, LEFT));
    assert!(crate::compute_routes::set_agent_compute(&a, &a_handle, true, &store::GrantLimits::default(), "owner").is_err(), "nor by the switch");
    assert!(!granted());
    assert_eq!(settle_all(), 1, "still closed");

    crate::vault::ensure_test_vault();
    assert_eq!(shared(&a, &n.id), ["KEY_A"], "still in the vault");
    grant().expect("the grant settles it first");
    assert!(granted() && shared(&a, &n.id).is_empty());
    assert!(!path().exists(), "no mark is left");

    // The same by the sweep alone.
    share(&sa, &a, &n.id);
    mark(&Mark::node_of(&n, &a, "owner")).expect("mark");
    assert_eq!(settle_all(), 0);
    assert!(shared(&a, &n.id).is_empty() && !path().exists());

    // A mark file that can't be read isn't "no marks".
    std::fs::write(path(), b"not json").expect("write");
    assert_eq!(grant().expect_err("unreadable").code, LEFT);
    let _lock = hold();
    assert_eq!(before_share(&a).expect_err("unreadable").code, LEFT);
}

/// A change that fails while an earlier one still waits for the vault leaves
/// that one's mark: the share goes when the vault opens.
#[test]
fn a_failed_second_try_keeps_the_first_mark() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    crate::vault::ensure_test_vault();
    let (a, _) = ws("ngm");
    let n = node("gone-n13", "fp-gone-13", &[&a]);
    share(&secret(&a, "KEY_A"), &a, &n.id);
    crate::vault::close_for_test();
    crate::compute_routes::remove_now("owner", &n).expect("removed");
    crate::compute_routes::remove_now("owner", &n).expect_err("it is removed already");
    assert_eq!(marks_at(&path()).expect("marks"), [Mark::node(&n, "owner")]);
    crate::vault::ensure_test_vault();
    assert_eq!(settle_all(), 0);
    assert!(shared(&a, &n.id).is_empty());
}

/// The mark can't be written and the vault is closed: the access is gone, the
/// person is told, nothing is granted meanwhile, and the share goes when the
/// vault opens.
#[test]
fn a_mark_the_disk_refuses_still_counts() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    crate::vault::ensure_test_vault();
    let (a, a_handle) = ws("ngn");
    let n = node("gone-n14", "fp-gone-14", &[&a]);
    share(&secret(&a, "KEY_A"), &a, &n.id);
    let dir = path().parent().expect("dir").to_path_buf();
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::write(&dir, b"a file where the folder goes").expect("blocked");
    crate::vault::close_for_test();
    let out = revoke("gone-n14", &a_handle);
    assert_eq!((&out["removed"], &out["secretsLeft"]), (&json!(true), &json!(NOT_NOTED)), "{out}");
    let grant = || crate::compute_routes::grant_set(&Who::Owner, json!({ "node": "gone-n14", "workspace": a_handle }).to_string().as_bytes(), None);
    assert_eq!(grant().expect_err("not while it waits").code, LEFT);
    std::fs::remove_file(&dir).expect("unblocked");
    assert_eq!(settle_all(), 1, "still closed");
    assert_eq!(marks_at(&path()).expect("written now"), [Mark::node_of(&n, &a, "owner")]);
    assert_eq!(unwritten().len(), 0);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(path()).expect("file").permissions().mode() & 0o777, 0o600);
    }
    crate::vault::ensure_test_vault();
    grant().expect("settled first");
    assert!(shared(&a, &n.id).is_empty());
}

/// A new machine isn't granted by itself to a workspace whose shares still
/// wait to be removed; the others get it, and the answer says who didn't.
#[test]
fn a_new_machine_waits_for_what_was_taken() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    crate::vault::ensure_test_vault();
    let ((a, a_handle), (b, _)) = (ws("ngo"), ws("ngp"));
    for w in [&a, &b] {
        k2_core::compute::store::set_agents_can_use_compute(&k2_core::db::shared().lock(), w, true).expect("on");
    }
    share(&secret(&a, "KEY_A"), &a, "*");
    crate::vault::close_for_test();
    {
        let _lock = hold();
        mark(&Mark::workspace(&a, "owner")).expect("mark");
    }
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::insert_pending_node(&conn, "gone-new", "gone-n15", "fp-gone-15", "pem", &BTreeMap::new(), "owner", "123456", 1).expect("node");
    }
    let confirm = json!({ "node": "gone-n15", "sas": "123456" }).to_string();
    let v = crate::compute_routes::node_confirm(&Who::Owner, confirm.as_bytes(), None).expect("confirmed");
    assert_eq!(v["notGranted"], json!([a_handle]), "{v}");
    let has = |w: &str| store::grant(&k2_core::db::shared().lock(), "gone-new", w).is_some();
    assert_eq!((has(&a), has(&b)), (false, true));
}

/// A try that fails never drops a mark that was there before it: one that was
/// only in memory until the disk worked again, and one on a disk that
/// couldn't be read for a moment.
#[test]
fn a_failed_try_leaves_every_earlier_mark() {
    let _home = crate::test_support::TempHome::new();
    let m = Mark { workspace: Some("w-1".into()), node: Some("n-1".into()), name: None, by: "owner".into() };
    let fail = |before: &dyn Fn()| {
        let r: Result<((), _), ()> = take(&m, || {
            before();
            Err(())
        });
        assert!(r.is_err());
    };
    unwritten().push(m.clone());
    fail(&|| ());
    assert_eq!(marks().expect("marks"), [m.clone()], "it is written now");

    let whole = std::fs::read(path()).expect("the file");
    std::fs::write(path(), b"not json").expect("unreadable");
    fail(&|| std::fs::write(path(), &whole).expect("readable again"));
    assert_eq!((marks_at(&path()).expect("marks"), unwritten().len()), (vec![m.clone()], 0));

    // Its own goes.
    unmark(&m).expect("none");
    fail(&|| ());
    assert!(marks().expect("marks").is_empty());
}

/// Whoever takes something away while the vault is closed reads in the answer
/// that the secrets are still there, whichever way it was done; and when that
/// couldn't even be written down, that it holds only while the server runs,
/// in the answer and in the Inbox for compute notices.
#[test]
fn what_is_left_reaches_who_took_it() {
    let home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    crate::vault::ensure_test_vault();
    crate::vault::close_for_test();
    let said = |r: &crate::cli_response::CliResponse| -> Value {
        assert!(r.status.starts_with("200"), "{}", r.body);
        serde_json::from_str(&r.body).expect("json")
    };
    for way in ["projects/delete", "workspace/remove", "agent/retire", "node/remove", "node/retire"] {
        let (a, handle) = ws("ngr");
        let v = match way {
            "projects/delete" => said(&crate::db_routes::handle_projects_delete_as(json!({ "id": a }).to_string().as_bytes(), true)),
            "workspace/remove" => {
                let p = std::collections::HashMap::from([("path".to_string(), format!("/tmp/node-gone-{handle}"))]);
                said(&crate::workspace_routes::dispatch("/cli/workspace/remove", &p).expect("the route"))
            }
            "agent/retire" => said(&crate::agent_retire::handle_agent_retire_as(json!({ "q": handle }).to_string().as_bytes(), true)),
            _ => {
                let n = node(&format!("gone-{}", &handle[..8]), &handle, &[]);
                let body = json!({ "node": n.id }).to_string();
                if way == "node/remove" {
                    crate::compute_node_remove::node_remove(&Who::Owner, body.as_bytes()).expect("removed")
                } else {
                    crate::compute_routes::node_retire(&Who::Owner, body.as_bytes(), None).expect("retired")
                }
            }
        };
        assert_eq!(v["secretsLeft"], "vault_not_open", "{way}: {v}");
        assert!(v["secretsLeftNote"].as_str().is_some_and(|t| t.contains("removed as soon as it opens")), "{way}: {v}");
    }

    // Not even a mark: the same ways, other words, and a notice.
    let it = home.path().join("it");
    std::fs::create_dir_all(&it).expect("folder");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES ('ws-it', 'it', ?1, 'it')", [it.to_string_lossy().to_string()]).expect("project");
        k2_core::compute::admin::set_setting(&conn, k2_core::compute::admin::ALERTS_TO, Some("ws-it"), "owner", 1).expect("setting");
    }
    let dir = path().parent().expect("dir").to_path_buf();
    std::fs::remove_dir_all(&dir).expect("gone");
    std::fs::write(&dir, b"x").expect("blocked");
    let n = node("gone-n18", "fp-gone-18", &[]);
    let v = crate::compute_node_remove::node_remove(&Who::Owner, json!({ "node": n.id }).to_string().as_bytes()).expect("removed");
    assert_eq!(v["secretsLeft"], NOT_NOTED, "{v}");
    assert!(v["secretsLeftNote"].as_str().is_some_and(|t| t.contains("only while this server keeps running")), "{v}");
    fn texts(dir: &Path, out: &mut String) {
        for e in std::fs::read_dir(dir).expect("ls").flatten() {
            match e.path().is_dir() {
                true => texts(&e.path(), out),
                false => out.push_str(&std::fs::read_to_string(e.path()).unwrap_or_default()),
            }
        }
    }
    let mut inbox = String::new();
    texts(&it, &mut inbox);
    assert!(inbox.contains("only while this server keeps running") && inbox.contains("gone-n18"), "{inbox}");
}

/// A share is made in the vault that is served when its turn comes, not in
/// the one the call began with.
#[test]
fn a_vault_put_in_place_meanwhile_is_the_one_that_counts() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let old = crate::vault::ensure_test_vault();
    assert!(crate::vault_routes::served_now(&old).is_none());
    let new = put_in_place();
    let now = crate::vault_routes::served_now(&old).expect("another one");
    assert!(std::sync::Arc::ptr_eq(&now, &new));
}

/// While a secret is being shared, no machine takes another's name.
#[test]
fn a_rename_waits_for_a_share() {
    let _home = crate::test_support::TempHome::new();
    let db = k2_core::db::scoped_for_test();
    let n = node("gone-n16", "fp-gone-16", &[]);
    let name = || store::node_by_id(&k2_core::db::shared().lock(), &n.id).expect("row").name;
    let lock = hold();
    let (tx, rx) = std::sync::mpsc::channel();
    let handle = db.handle();
    let t = std::thread::spawn(move || {
        let r = k2_core::db::with_scoped_handle(handle, || node_rename(&Who::Owner, br#"{"node":"gone-n16","name":"gone-n17"}"#, None));
        tx.send(()).expect("said");
        r.is_ok()
    });
    assert!(rx.recv_timeout(std::time::Duration::from_millis(300)).is_err(), "it waits");
    assert_eq!(name(), "gone-n16");
    drop(lock);
    assert!(t.join().expect("thread"));
    assert_eq!(name(), "gone-n17");
}

/// An older vault put back holds the shares it held then: the sentence names
/// how many and how to list them. None for a vault without any.
#[test]
fn what_an_older_vault_brings_back_is_said() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let v = crate::vault::ensure_test_vault();
    let (a, a_handle) = ws("ngq");
    let before: usize = v.compute_share_workspaces().expect("count").values().sum();
    let s = secret(&a, "KEY_A");
    if before == 0 {
        assert_eq!(came_back(&v), None);
    }
    share(&s, &a, "n-old");
    share(&s, &a, "*");
    assert_eq!(v.compute_share_workspaces().expect("count").get(&a), Some(&2));
    let said = came_back(&v).expect("said");
    assert!(said.contains("came back with this vault") && (before > 0 || said.contains(&format!("compute secrets --workspace {a_handle}"))), "{said}");
}

/// A change that fails takes nothing.
#[test]
fn a_change_that_fails_takes_no_share() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    crate::vault::ensure_test_vault();
    let (a, _) = ws("ngk");
    let n = node("gone-n10", "fp-gone-10", &[&a]);
    let sa = secret(&a, "KEY_A");
    share(&sa, &a, &n.id);
    let r: Result<((), _), &str> = take(&Mark::node(&n, "owner"), || Err("no"));
    assert_eq!(r.expect_err("failed"), "no");
    assert_eq!(shared(&a, &n.id), ["KEY_A"]);
    assert!(!path().exists());
}

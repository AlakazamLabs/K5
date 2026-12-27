use super::*;
use crate::docs::blob_flow_tests::fx;
use crate::docs::target::Tier;

/// A registered workspace, held to its folder, in a folder of its own.
struct Ws(PathBuf);

type Guards = (crate::test_support::TempHome, k2_core::db::TestDbGuard);

/// A home and a database of the test's own.
fn guards() -> Guards {
    (crate::test_support::TempHome::new(), k2_core::db::scoped_for_test())
}

fn register(root: &Path) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let id = uuid::Uuid::new_v4().to_string();
    conn.execute("INSERT INTO projects (id, name, path, isolation_mode) VALUES (?1, ?1, ?2, 'fence')", rusqlite::params![id, root.to_string_lossy()]).expect("registered");
}

impl Ws {
    fn new() -> Ws {
        let d = std::env::temp_dir().join(format!("k2-kept-{}", uuid::Uuid::new_v4().simple())).join("ws");
        std::fs::create_dir_all(d.join(".k2/conflicts")).expect("workspace");
        std::fs::create_dir_all(d.join("plans")).expect("folder");
        let d = dunce::canonicalize(&d).expect("canon");
        register(&d);
        Ws(d)
    }
    fn target(&self, rel: &str) -> Target {
        std::fs::write(self.0.join(rel), b"now").expect("the document");
        Target { project_id: "ws-1".into(), root: self.0.clone(), rel: rel.into(), abs: self.0.join(rel), tier: Tier::Blob }
    }
    fn kept(&self, name: &str) {
        std::fs::write(self.0.join(".k2/conflicts").join(name), b"kept").expect("a copy");
    }
}

impl Drop for Ws {
    fn drop(&mut self) {
        std::fs::remove_dir_all(self.0.parent().expect("its folder")).expect("clean up");
    }
}

const COPY: &str = "notes (conflict Ann 2023-11-14 221320).md";

/// Asked with a store that has no history of the file.
fn asked(t: &Target) -> (Vec<String>, String) {
    let f = fx("asked");
    let e = entry(t, &names(&["Ann"]), Some(f.store.as_ref()), "person:ann", "x");
    (found(&e), e["k2"].as_str().expect("k2").to_string())
}

fn names(n: &[&str]) -> Traces {
    Traces { names: n.iter().map(|s| s.to_string()).collect(), copies: BTreeSet::new() }
}

fn found(e: &Value) -> Vec<String> {
    e["copies"].as_array().expect("copies").iter().map(|c| c["path"].as_str().expect("path").to_string()).collect()
}

/// A person's copy and an agent's, in the folder K5 keeps them in and beside
/// the file, under the names K5's own code gives them.
#[test]
fn a_persons_and_an_agents_copy_are_found_by_name() {
    let _guards = guards();
    let ws = Ws::new();
    let t = ws.target("plans/notes.md");
    let persons = k2_mpc_base::session::conflict_copy_name("notes.md", 1_700_000_000_000, "Ann Lee");
    let agents = super::super::conflicts::agent_copy_name("notes.md", "Ada");
    ws.kept(&persons);
    ws.kept(&agents);
    ws.kept(&persons.replace(").md", ") 2.md"));
    std::fs::write(ws.0.join("plans").join(&persons), b"kept").expect("beside it");
    // Not K5's: another document's copy, a person's own file, a folder.
    ws.kept(&persons.replace("notes", "other"));
    ws.kept("notes (my talk with Ann Lee).md");
    ws.kept("notes about Ann Lee.md");
    std::fs::create_dir(ws.0.join(".k2/conflicts/notes (Ann Lee's version).md")).expect("folder");

    let e = entry(&t, &names(&["Ann Lee", "ann"]), None, "person:ann", "Former member");
    let want = vec![format!(".k2/conflicts/{}", persons.replace(").md", ") 2.md")), format!(".k2/conflicts/{persons}"), format!("plans/{persons}")];
    let mut got = found(&e);
    got.sort();
    let mut sorted = want.clone();
    sorted.sort();
    assert_eq!(got, sorted);
    assert_eq!(e["what"], json!("KeptCopies"));
    for c in &want {
        assert!(e["k2"].as_str().expect("k2").contains(&format!("\n  {c}")), "{e}");
    }
    assert!(!e["k2"].as_str().expect("k2").contains("history of its own"), "nobody opened one: {e}");
    let e = entry(&t, &names(&["Ada"]), None, "agent:ada", "Former agent");
    assert_eq!(found(&e), [format!(".k2/conflicts/{agents}")]);
    // Nothing was touched.
    assert!(ws.0.join(".k2/conflicts").join(&persons).exists() && ws.0.join("plans").join(&persons).exists());
}

/// A name counts as a word of its own, in any case, never as a part of one.
#[test]
fn a_name_inside_another_word_is_not_that_person() {
    let _guards = guards();
    let ws = Ws::new();
    let t = ws.target("notes.md");
    let copy = |who: &str| k2_mpc_base::session::conflict_copy_name("notes.md", 1_700_000_000_000, who);
    for who in ["Annual", "Joann", "Ann2", "Hann-Annex"] {
        ws.kept(&copy(who));
    }
    let e = entry(&t, &names(&["Ann"]), None, "person:ann", "x");
    assert_eq!(found(&e), Vec::<String>::new(), "{e}");
    for who in ["Ann", "ANN Lee", "Lee, Ann", "Mary-Ann"] {
        ws.kept(&copy(who));
    }
    let e = entry(&t, &names(&["Ann"]), None, "person:ann", "x");
    assert_eq!(found(&e).len(), 4, "{e}");
}

/// The general sentence is always there, also with no copy and no folder.
#[test]
fn a_document_without_copies_still_gets_the_sentence() {
    let _guards = guards();
    let ws = Ws::new();
    let t = ws.target("notes.md");
    std::fs::remove_dir(ws.0.join(".k2/conflicts")).expect("no copies yet");
    let f = fx("none");
    let e = entry(&t, &names(&["Ann"]), Some(f.store.as_ref()), "person:ann", "x");
    assert!(e["describe"].as_str().expect("describe").contains("can still hold the person's name"), "{e}");
    let how = e["k2"].as_str().expect("k2");
    assert!(how.contains("inbox can be deleted") && how.contains("Thread") && how.contains("Access Audit") && how.ends_with(&format!("No copy with the name in its file name was found{BESIDE_A_LINK}")), "{how}");
    assert!(!ws.0.join(".k2/conflicts").exists(), "looking makes no folder");
}

#[test]
fn more_than_twenty_copies_are_counted() {
    let _guards = guards();
    let ws = Ws::new();
    let t = ws.target("notes.md");
    for i in 0..MOST as u64 + 3 {
        ws.kept(&k2_mpc_base::session::conflict_copy_name("notes.md", 1_700_000_000_000 + i * 1000, "Ann"));
    }
    let f = fx("many");
    let e = entry(&t, &names(&["Ann"]), Some(f.store.as_ref()), "person:ann", "x");
    assert_eq!((found(&e).len(), &e["more"]), (MOST, &json!(3)));
    assert!(e["k2"].as_str().expect("k2").ends_with(&format!("\n  and 3 more{BESIDE_A_LINK}")), "{e}");
}

/// The place K5 itself gives a copy today, asked of the same code.
#[test]
fn a_copy_is_found_where_k5_puts_it() {
    let _guards = guards();
    let ws = Ws::new();
    let t = ws.target("plans/notes.md");
    std::fs::remove_dir(ws.0.join(".k2/conflicts")).expect("none yet");
    let dir = super::super::host::conflict_dir_for(&t.abs).expect("a conflict folder");
    std::fs::write(dir.join(COPY), b"kept").expect("a copy");
    let (got, how) = asked(&t);
    assert_eq!(got, [format!(".k2/conflicts/{COPY}")]);
    assert!(!how.contains("not looked through"), "{how}");
}

/// Copies from before a nearer folder had a workspace's own folder in it.
#[test]
fn an_older_copy_further_up_in_the_workspace_is_found() {
    let _guards = guards();
    let ws = Ws::new();
    let t = ws.target("plans/notes.md");
    ws.kept(COPY);
    std::fs::create_dir_all(ws.0.join("plans/.k2/conflicts")).expect("a nearer one");
    std::fs::write(ws.0.join("plans/.k2/conflicts").join(COPY), b"kept").expect("a copy");
    assert_eq!(asked(&t).0, [format!(".k2/conflicts/{COPY}"), format!("plans/.k2/conflicts/{COPY}")]);
}

/// Above the workspace nothing is read: the answer names the place. The same
/// for the workspace around one that lies inside it.
#[test]
fn a_place_above_the_workspace_is_named_and_not_read() {
    let _guards = guards();
    let outer = Ws::new();
    outer.kept(COPY);
    let above = outer.0.parent().expect("above").join(".k2/conflicts");
    std::fs::create_dir_all(&above).expect("a folder above");
    std::fs::write(above.join(COPY), b"kept").expect("a copy there");
    let (got, how) = asked(&outer.target("notes.md"));
    assert_eq!(got, [format!(".k2/conflicts/{COPY}")]);
    assert!(how.contains(&format!("not looked through: {} (above this workspace", above.display())), "{how}");

    let inner = outer.0.join("inner");
    std::fs::create_dir_all(inner.join(".k2/conflicts")).expect("a workspace in the workspace");
    register(&inner);
    std::fs::write(inner.join("notes.md"), b"now").expect("the document");
    let t = Target { project_id: "ws-2".into(), root: inner.clone(), rel: "notes.md".into(), abs: inner.join("notes.md"), tier: Tier::Blob };
    let (got, how) = asked(&t);
    assert_eq!(got, Vec::<String>::new());
    assert!(how.contains("found in the places looked through"), "not simply none: {how}");
    for place in [outer.0.join(".k2/conflicts"), above.clone()] {
        assert!(how.contains(&format!("not looked through: {} (above this workspace", place.display())), "{how}");
    }
    std::fs::write(inner.join(".k2/conflicts").join(COPY), b"kept").expect("a copy");
    assert_eq!(asked(&t).0, [format!(".k2/conflicts/{COPY}")]);
    assert!(above.join(COPY).exists() && outer.0.join(".k2/conflicts").join(COPY).exists(), "nothing is touched there");
}

/// The conflict folder is a link that leads out: it isn't read, the answer
/// says so, and the copy K5 then keeps beside the file is found.
#[cfg(unix)]
#[test]
fn a_link_out_of_the_workspace_is_not_followed() {
    let _guards = guards();
    let (ws, outside) = (Ws::new(), Ws::new());
    let t = ws.target("notes.md");
    outside.kept(COPY);
    std::fs::remove_dir(ws.0.join(".k2/conflicts")).expect("folder");
    std::os::unix::fs::symlink(outside.0.join(".k2/conflicts"), ws.0.join(".k2/conflicts")).expect("link");
    let (got, how) = asked(&t);
    assert_eq!(got, Vec::<String>::new());
    assert!(how.contains("not looked through: .k2/conflicts (it leads out") && how.contains("in the places looked through"), "{how}");
    assert_eq!(super::super::host::conflict_dir_for(&t.abs), None, "so K5 keeps copies beside the file");
    std::fs::write(ws.0.join(COPY), b"kept").expect("beside it");
    assert_eq!(asked(&t).0, [COPY]);
}

/// Which workspace the file is in can't be told: never simply "no copy".
#[test]
fn an_unknown_workspace_is_said() {
    let _guards = guards();
    let ws = Ws::new();
    let t = ws.target("notes.md");
    k2_core::db::shared().lock().execute("DELETE FROM projects", []).expect("forgotten");
    let (got, how) = asked(&t);
    assert_eq!(got, Vec::<String>::new());
    assert!(how.contains("can't be told") && how.contains("in the places looked through"), "{how}");
}

/// A copy somebody opened is a document: marked, with the command for it.
#[test]
fn a_copy_with_a_history_of_its_own_is_marked_with_the_command() {
    let _guards = guards();
    let ws = Ws::new();
    let mut t = ws.target("poster's.bin");
    let f = fx("kept");
    t.project_id = f.key.space.clone();
    let name = "poster's (conflict Ann 2023-11-14 221320).bin";
    ws.kept(name);
    ws.kept(&name.replace("221320", "221321"));
    let key = DocKey { space: t.project_id.clone(), path: format!(".k2/conflicts/{name}") };
    f.mgr.open_blob(super::super::blob_packs::pack_for(&key.path), &key, Some(&mut &b"kept"[..])).expect("somebody opens it");
    let e = entry(&t, &names(&["Ann"]), Some(f.store.as_ref()), "person:ann", "It's gone");
    let marks: Vec<&Value> = e["copies"].as_array().expect("copies").iter().map(|c| &c["hasHistory"]).collect();
    assert_eq!(marks, [&json!(true), &json!(false)], "{e}");
    let at = ws.0.join(".k2/conflicts").join(name).to_string_lossy().replace('\'', r"'\''");
    let line = format!("this copy has a history of its own; remove the person there too: {CLI_NAME} doc erase-participant --participant 'person:ann' --pseudonym 'It'\\''s gone' '{at}'");
    assert_eq!(e["k2"].as_str().expect("k2").matches("history of its own").count(), 1);
    assert!(e["k2"].as_str().expect("k2").contains(&line), "{e}");
}

/// What a person is called now, their login, and what the document's
/// versions called them; "agent" alone is nobody's name.
#[test]
fn a_person_is_looked_for_under_every_name_the_document_knows() {
    crate::test_support::with_temp_home(|| {
        let _db = k2_core::db::scoped_for_test();
        let f = fx("names");
        let s = f.open(b"one");
        use k2_mpc_base::session::{Participant, ParticipantKind, Stay};
        f.host.rights.lock().expect("rights").insert("person:ann".into(), super::super::host::DocRights::FULL);
        let c = s.join(Participant::new("person:ann", "Ann Before", "#123456", ParticipantKind::Person, "cli"), Stay::Held).expect("join").conn;
        s.write_bytes(c, b"two", s.status().expect("status").version).expect("write");
        let n = traces_of("person:ann", &f.key, Some(f.store.as_ref())).names;
        assert!(n.contains("Ann Before") && n.contains("ann"), "{n:?}");
        assert!(traces_of("agent:none", &f.key, None).names.is_empty());
    });
}

/// The route's answer: an erasure has K5's own lines beside the kit's, a purge
/// of comments has its one and not the erasure's.
#[test]
fn the_answers_carry_our_lines() {
    crate::test_support::with_temp_home(|| {
        let _db = k2_core::db::scoped_for_test();
        let ws = Ws::new();
        let f = fx("answers");
        let mut t = ws.target("notes.bin");
        (t.project_id, t.rel) = (f.key.space.clone(), f.key.path.clone());
        let s = f.open(b"one");
        f.host.rights.lock().expect("rights").insert("person:owner".into(), super::super::host::DocRights::OWNER);
        writes(&f, &s, "person:ann", b"two");
        let owner = super::super::caller::owner();
        let params = std::collections::HashMap::new();
        let answer = |path: &str, body: Value| -> Vec<String> {
            let input = super::super::routes::Input { params: &params, body };
            let c = super::super::routes::Call { caller: &owner, on_behalf: None, target: &t, input: &input, rights: super::super::host::DocRights::OWNER, turn: None };
            let v = super::super::annotations::route_on(path, &s, &c, Some(f.store.as_ref())).unwrap_or_else(|_| panic!("{path}"));
            v["notReached"].as_array().expect("list").iter().map(|n| n["what"].as_str().expect("what").to_string()).collect()
        };
        let disk = |of: &[Value]| of.iter().find(|n| n["what"] == json!("ServerDisk")).map(|n| n["describe"].clone());
        assert_eq!(disk(&never_reached("person:ann")), Some(json!("some records of this document on the server's disk: they may still hold the person's name or words")));
        assert_eq!(disk(&purge_never_reaches()), Some(json!("some records of this document on the server's disk: they may still hold the same words")));
        let erased = answer(super::super::annotations::ERASE, json!({ "participant": "person:ann", "pseudonym": "x" }));
        for what in ["TheFile", "KeptCopies", "OtherDocuments", "Words", "Memory", "ServerDisk", "GitHistory"] {
            assert_eq!(erased.iter().filter(|w| *w == what).count(), 1, "{what}: {erased:?}");
        }
        assert_eq!(erased[0], "TheFile", "the file itself comes first: {erased:?}");
        let purged = answer(super::super::annotations::PURGE, json!({ "all": true }));
        assert!(purged.contains(&"OpenedCopies".into()) && purged.contains(&"LiveNotes".into()) && purged.contains(&"ServerDisk".into()) && !purged.contains(&"KeptCopies".into()) && !purged.contains(&"TheFile".into()), "{purged:?}");
    });
}

/// The answer says first that the file and its saved versions keep what is in
/// them, and so they do: only who wrote a version changes.
#[test]
fn an_erasure_says_that_the_contents_stay() {
    crate::test_support::with_temp_home(|| {
        let _db = k2_core::db::scoped_for_test();
        let ws = Ws::new();
        let f = fx("contents");
        let mut t = ws.target("notes.bin");
        (t.project_id, t.rel) = (f.key.space.clone(), f.key.path.clone());
        let s = f.open(b"one");
        writes(&f, &s, "person:ann", b"two, by Ann");
        let id = f.store.find(&f.key).expect("find").expect("stored");
        let versions = || f.store.blob_versions(id).expect("versions");
        let before = versions();
        let v = forget(&f, &t, &s, "person:ann").expect("erased");
        assert_eq!(
            v["notReached"][0],
            json!({ "what": "TheFile", "describe": "the file and its saved versions: their contents weren't changed; they may still hold the person's name or words" })
        );
        let after = versions();
        assert!(before.iter().any(|(_, v)| v.author == "person:ann") && after.iter().all(|(_, v)| v.author != "person:ann"), "{after:?}");
        let contents = |of: &[(u64, k2_mpc_base::store::BlobVersion)]| of.iter().map(|(n, v)| (*n, v.blob)).collect::<Vec<_>>();
        assert_eq!(contents(&before), contents(&after));
    });
}

/// An agent that is connected on behalf of the person when they are erased,
/// beside another connection of its own, can't write their id back.
#[test]
fn nobody_writes_the_erased_id_back() {
    let _guards = guards();
    use k2_mpc_base::session::{Participant, ParticipantKind, Stay};
    crate::test_support::with_temp_home(|| {
        let ws = Ws::new();
        let mut f = fx("closed");
        // Agents may write a file of this kind.
        f.key.path = "notes.bin".into();
        let mut t = ws.target("notes.bin");
        (t.project_id, t.rel) = (f.key.space.clone(), f.key.path.clone());
        let s = f.open(b"one");
        for (pid, r) in [("person:owner", super::super::host::DocRights::OWNER), ("person:ann", super::super::host::DocRights::FULL), ("agent:a", super::super::host::DocRights::FULL), ("agent:b", super::super::host::DocRights::FULL)] {
            f.host.rights.lock().expect("rights").insert(pid.into(), r);
        }
        let join = |pid: &str, on_behalf: Option<&str>| {
            let mut p = Participant::new(pid, pid, "#123456", if pid.starts_with("agent") { ParticipantKind::Agent } else { ParticipantKind::Person }, "cli");
            p.on_behalf_of = on_behalf.map(str::to_string);
            s.join(p, Stay::Held)
        };
        let version = || s.status().expect("status").version;
        let person = join("person:ann", None).expect("join").conn;
        let acting = join("agent:a", Some("person:ann")).expect("join").conn;
        let own = join("agent:a", None).expect("join").conn;
        let other = join("agent:b", None).expect("join").conn;
        s.write_bytes(acting, b"two", version()).expect("an agent writes for the person");
        s.write_bytes(own, b"three", version()).expect("and for itself last");

        let owner = super::super::caller::owner();
        let params = std::collections::HashMap::new();
        let input = super::super::routes::Input { params: &params, body: json!({ "participant": "person:ann", "pseudonym": "Former member" }) };
        let c = super::super::routes::Call { caller: &owner, on_behalf: None, target: &t, input: &input, rights: super::super::host::DocRights::OWNER, turn: None };
        super::super::annotations::route_on(super::super::annotations::ERASE, &s, &c, Some(f.store.as_ref())).unwrap_or_else(|_| panic!("erased"));

        for (conn, who) in [(acting, "the agent acting for the person"), (person, "the person")] {
            assert!(s.write_bytes(conn, b"four", version()).is_err(), "{who} still writes");
        }
        s.write_bytes(other, b"five", version()).expect("everybody else stays connected");
        let id = f.store.find(&f.key).expect("find").expect("stored");
        for (n, v) in f.store.blob_versions(id).expect("versions") {
            assert!(v.author != "person:ann" && v.on_behalf_of.as_deref() != Some("person:ann"), "version {n}: {v:?}");
        }
        // Afterwards they may come back, as somebody new.
        join("person:ann", None).expect("the door is open again");
        // And during it nobody gets in under that id.
        let _closed = super::super::host::Erasing::begin(&f.key, "person:ann");
        assert!(join("person:ann", None).is_err() && join("agent:a", Some("person:ann")).is_err());
        join("agent:a", None).expect("the agent for itself");
    });
}

/// After an erasure an agent can name the person as the one it works for only
/// while their login is there: then it is as if they opened the file again,
/// and the answer has said so. A login that is gone is refused.
#[test]
fn an_agent_names_an_erased_person_only_while_their_login_is_there() {
    let _guards = guards();
    let agent = super::super::caller::DocCaller::Agent { project_id: "ws-1".into(), session: None };
    let naming = |who: &str| super::super::caller::on_behalf_pid(&agent, Some(who));
    k2_core::connect_users::add_user("ann", "a long made up password 7").expect("a login");
    for who in ["ann", "person:ann"] {
        assert_eq!(naming(who).unwrap_or_else(|r| panic!("{}", r.body)).as_deref(), Some("person:ann"));
    }
    let access = || never_reached("person:ann").into_iter().find(|n| n["what"] == json!("Access")).map(|n| n["describe"].as_str().expect("words").to_string());
    assert!(access().expect("said").contains("they, or an agent working for them, can still open this file"));
    // Somebody who can't open the file themselves, but whom agents serve.
    k2_core::connect_users::set_role("ann", k2_core::connect_users::Role::VoiceChat).expect("a lower role");
    assert_eq!(naming("ann").unwrap_or_else(|r| panic!("{}", r.body)).as_deref(), Some("person:ann"));
    assert_eq!(access().expect("said"), "the person's login: an agent working for them can still write in this file under their name");
    k2_core::connect_users::remove_user("ann").expect("removed");
    for who in ["ann", "person:ann"] {
        let r = naming(who).expect_err("nobody of that name any more");
        assert!(r.status.starts_with("404") && r.body.contains("person_not_found"), "{}", r.body);
    }
    assert_eq!(access(), None, "nobody can bring them back");
}

/// A copy that was opened may have been copied again. The erasure of the copy
/// finds those by the copy's own name, which holds the pattern already.
#[test]
fn copies_of_a_copy_are_found() {
    let _guards = guards();
    let ws = Ws::new();
    let again = k2_mpc_base::session::conflict_copy_name(COPY, 1_700_000_100_000, "Ann");
    ws.kept(&again);
    ws.kept("notes (conflict Ann 2023-11-14 230000).md");
    let t = ws.target(&format!(".k2/conflicts/{COPY}"));
    assert_eq!(asked(&t).0, [format!(".k2/conflicts/{again}")], "its own copy, not itself nor the original's others");
}

/// A file reached through a link: a copy may lie above
/// the link's place. That can't be known, so every answer ends with it.
#[cfg(unix)]
#[test]
fn a_copy_beside_a_link_to_the_file_is_not_known_and_that_is_said() {
    let _guards = guards();
    let (ws, elsewhere) = (Ws::new(), Ws::new());
    let t = ws.target("notes.md");
    std::os::unix::fs::symlink(&t.abs, elsewhere.0.join("notes.md")).expect("a link to the file");
    elsewhere.kept(COPY);
    let (got, how) = asked(&t);
    assert_eq!(got, Vec::<String>::new());
    assert!(how.ends_with(" can't find a copy that somebody renamed or moved, nor look beside a link the file was opened through"), "{how}");
}

/// K5 set the earlier document of this path aside: it is in the store alone,
/// under a name of its own. The answer names it, and says that no command
/// opens it.
#[test]
fn an_earlier_history_of_the_path_is_named() {
    let _guards = guards();
    let ws = Ws::new();
    let mut t = ws.target("plans/notes.bin");
    let f = fx("earlier");
    t.project_id = f.key.space.clone();
    let id = "0123456789abcdef0123456789abcdef";
    let mine = format!("plans/notes (earlier history {id}).bin");
    for rel in [mine.as_str(), "plans/other (earlier history 0123456789abcdef0123456789abcdef).bin", "plans/deeper/notes (earlier history 0123456789abcdef0123456789abcdef).bin"] {
        let key = DocKey { space: t.project_id.clone(), path: rel.into() };
        f.mgr.open_blob(super::super::blob_packs::pack_for(rel), &key, Some(&mut &b"before"[..])).expect("a document");
    }
    let e = entry(&t, &names(&["Ann"]), Some(f.store.as_ref()), "person:ann", "x");
    assert_eq!(e["earlierHistories"], json!([mine]), "{e}");
    let how = e["k2"].as_str().expect("k2");
    assert!(how.contains("was found in the places looked through"), "a history nobody searched: never simply none: {how}");
    assert!(how.contains(&format!("no command opens it yet: {mine}")) && how.matches("earlier history of this path").count() == 1, "{how}");
    assert!(how.contains("this file's own history goes on naming the copies"), "{how}");
}

/// A document on its file, with a person in it.
struct Kept {
    ws: Ws,
    f: super::super::blob_flow_tests::Fx,
}

impl Kept {
    fn new(tag: &str) -> Kept {
        let (ws, f) = (Ws::new(), fx(tag));
        f.host.rights.lock().expect("rights").insert("person:ann".into(), super::super::host::DocRights::FULL);
        Kept { ws, f }
    }
    fn key(&self, rel: &str) -> DocKey {
        DocKey { space: self.f.key.space.clone(), path: rel.into() }
    }
    fn target(&self, rel: &str) -> Target {
        Target { project_id: self.f.key.space.clone(), root: self.ws.0.clone(), rel: rel.into(), abs: self.ws.0.join(rel), tier: Tier::Blob }
    }
    /// Ann writes the document at `rel`, and another program saves over it:
    /// the kit keeps both. The new copy, relative to the workspace.
    fn clash(&self, rel: &str) -> String {
        self.clash_of(rel, "person:ann", "Ann")
    }
    fn clash_of(&self, rel: &str, pid: &str, name: &str) -> String {
        use k2_mpc_base::session::{Participant, ParticipantKind, Stay};
        let dir = self.ws.0.join(".k2/conflicts");
        let there = || -> BTreeSet<String> { std::fs::read_dir(&dir).expect("copies").map(|e| e.expect("entry").file_name().to_string_lossy().into_owned()).collect() };
        let (before, abs) = (there(), self.ws.0.join(rel));
        std::fs::write(&abs, format!("{rel}, as it was")).expect("the file");
        let s = self.f.mgr.open_blob_file(super::super::blob_packs::pack_for(rel), &self.key(rel), &abs, &self.ws.0).expect("open");
        self.f.host.rights.lock().expect("rights").insert(pid.into(), super::super::host::DocRights::FULL);
        let kind = if pid.starts_with("agent") { ParticipantKind::Agent } else { ParticipantKind::Person };
        let c = s.join(Participant::new(pid, name, "#123456", kind, "cli"), Stay::Held).expect("join").conn;
        s.write_bytes(c, format!("{rel}, by Ann, longer").as_bytes(), s.status().expect("status").version).expect("write");
        s.flush(c).expect("on disk");
        std::fs::write(&abs, format!("{rel}, by another program, longer still")).expect("saved over");
        s.check_disk().expect("looked at");
        s.leave(c).expect("leave");
        let new: Vec<String> = there().difference(&before).filter(|n| *n != ".gitignore").cloned().collect();
        assert_eq!(new.len(), 1, "one copy was kept: {new:?}");
        format!(".k2/conflicts/{}", new[0])
    }
    /// The file and its document get another name, as K5's rename does it.
    fn moved(&self, from: &str, to: &str) {
        std::fs::create_dir_all(self.ws.0.join(to).parent().expect("folder")).expect("folder");
        std::fs::rename(self.ws.0.join(from), self.ws.0.join(to)).expect("rename");
        self.f.mgr.rekey(&self.key(from), self.key(to)).expect("its document goes along");
    }
    fn asked(&self, rel: &str) -> Value {
        entry(&self.target(rel), &names(&["Ann"]), Some(self.f.store.as_ref()), "person:ann", "x")
    }
}

fn own(e: &Value) -> Vec<String> {
    e["copies"].as_array().expect("copies").iter().filter(|c| c["inThisFilesHistory"] == json!(true)).map(|c| c["path"].as_str().expect("path").to_string()).collect()
}

/// The copies go with the document, whatever it is called now and however
/// deep it lies: renamed, renamed again, renamed and moved.
#[test]
fn copies_of_a_renamed_and_moved_document_are_found() {
    let _guards = guards();
    let k = Kept::new("renamed");
    let copy = k.clash("notes.bin");
    assert_eq!(own(&k.asked("notes.bin")), [copy.clone()]);
    let mut at = "notes.bin";
    for to in ["deeper/down/notes.bin", "deeper/down/plan.bin", "draft.bin", "plans/final.bin"] {
        k.moved(at, to);
        at = to;
        let e = k.asked(at);
        assert_eq!(own(&e), [copy.clone()], "as {at}: {e}");
        assert!(e["notFound"] == json!([]) && e["maybeMore"].is_null(), "{e}");
    }
}

/// Two documents swap their names. Each answer names its own copy as its own;
/// the other's is only one called after this file's name, and the answer says
/// to look before deleting it.
#[test]
fn documents_that_swapped_names_keep_their_own_copies() {
    let _guards = guards();
    let k = Kept::new("swapped");
    let (a, b) = (k.clash("a.bin"), k.clash("b.bin"));
    k.moved("a.bin", "c.bin");
    k.moved("b.bin", "a.bin");
    k.moved("c.bin", "b.bin");
    for (rel, mine, others) in [("b.bin", &a, &b), ("a.bin", &b, &a)] {
        let e = k.asked(rel);
        assert_eq!(own(&e), [mine.clone()], "{rel}: {e}");
        let how = e["k2"].as_str().expect("k2");
        let (first, second) = how.split_once("they may be another file's, so look before you delete one:").expect("two lists");
        assert!(first.contains(mine.as_str()) && !first.contains(others.as_str()) && second.contains(others.as_str()), "{how}");
    }
}

/// A new file took the path: the old document was set aside, and its copies
/// are called as the new file is.
#[test]
fn copies_of_a_document_that_was_set_aside_are_named() {
    let _guards = guards();
    let k = Kept::new("aside");
    let copy = k.clash("notes.bin");
    let aside = "notes (earlier history 0123456789abcdef0123456789abcdef).bin";
    k.f.mgr.rekey(&k.key("notes.bin"), k.key(aside)).expect("set aside");
    std::fs::write(k.ws.0.join("notes.bin"), b"a new file").expect("the new file");
    let e = k.asked("notes.bin");
    assert_eq!((found(&e), own(&e)), (vec![copy], Vec::new()), "found, and not called its own: {e}");
    assert_eq!(e["earlierHistories"], json!([aside]));
}

/// A copy the history names that isn't there any more, or was renamed by
/// hand: named, and never "no copy was found" without a word.
#[test]
fn a_recorded_copy_that_is_not_there_is_named() {
    let _guards = guards();
    let k = Kept::new("gone");
    let copy = k.clash("notes.bin");
    std::fs::rename(k.ws.0.join(&copy), k.ws.0.join(".k2/conflicts/mine.bin")).expect("renamed by hand");
    let e = k.asked("notes.bin");
    let name = copy.rsplit('/').next().expect("name");
    assert_eq!((found(&e), &e["notFound"]), (Vec::new(), &json!([name])), "{e}");
    let how = e["k2"].as_str().expect("k2");
    assert!(how.contains("found in the places looked through") && how.contains(&format!("(deleted, renamed or moved): {name}")), "{how}");
}

/// The history can't be asked, or older versions are gone from it: there may
/// be more, and the answer says so.
#[test]
fn a_history_that_cannot_say_all_is_said() {
    let _guards = guards();
    let k = Kept::new("thinned");
    k.clash("notes.bin");
    let id = k.f.store.find(&k.key("notes.bin")).expect("find").expect("stored");
    assert!(k.asked("notes.bin")["maybeMore"].is_null(), "whole: nothing to say");
    k.f.store.delete_blob_version(id, 1, 1_000_000).expect("thinned out");
    let e = k.asked("notes.bin");
    assert!(e["maybeMore"].as_str().is_some_and(|w| w.contains("there may be more copies")) && e["k2"].as_str().expect("k2").contains("are gone from its history"), "{e}");
    let e = entry(&k.target("notes.bin"), &names(&["Bob"]), None, "person:bob", "x");
    let how = e["k2"].as_str().expect("k2");
    assert!(how.contains("history can't be read") && how.contains("found in the places looked through"), "{how}");
}

/// K5 doesn't offer removing a person from live documents yet, so no product
/// file calls the kit's purge (`Session::purge`, any `PurgeScope`). This test
/// goes when K5 offers it, and the words of `live_docs_keep_people` with it.
#[test]
fn purging_live_documents_is_not_offered_yet() {
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(d).expect("source").flatten() {
            let (p, n) = (e.path(), e.file_name().to_string_lossy().into_owned());
            if p.is_dir() && n != "tests" {
                walk(&p, out);
            } else if n.ends_with(".rs") && !n.contains("tests") {
                out.push(p);
            }
        }
    }
    /// The kit's purge in `text`, which is not test code.
    fn calls(text: &str) -> Vec<String> {
        let mut kit = text.contains("mpc_base");
        kit |= text.contains("BlobSession") || text.contains("Arc<Session>");
        let mut lines = Vec::new();
        let all: Vec<&str> = text.lines().collect();
        // A file's own tests, written in it, are its end.
        let end = all.windows(2).position(|w| w[0].starts_with("#[cfg(test)]") && w[1].starts_with("mod ") && w[1].ends_with('{')).unwrap_or(all.len());
        for l in all[..end].iter().map(|l| l.trim()).filter(|l| !l.starts_with("//")) {
            if kit && ["PurgeScope", "PurgeRequest", ".purge(", "purge_tier0", "Session::purge"].iter().any(|w| l.contains(w)) {
                lines.push(l.to_string());
            }
        }
        lines
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for c in ["k2-docs/src", "k2-daemon/src"] {
        walk(&root.join(c), &mut files);
    }
    assert!(files.len() > 300, "the search finds the source: {}", files.len());
    let found: Vec<String> = files.iter().flat_map(|p| calls(&std::fs::read_to_string(p).expect("source")).into_iter().map(move |l| format!("{}: {l}", p.display()))).collect();
    assert!(found.is_empty(), "K5 doesn't offer purging live documents yet; read this test's note first: {found:#?}");
    // And it would see one.
    assert_eq!(calls("use k2_mpc_base::session::PurgeScope;\n// PurgeScope\n    s.purge(conn, r)?;\n").len(), 2);
}

/// The sentence names every live kind there is: a new one has to be put here
/// and there.
#[test]
fn every_live_kind_is_named() {
    let words = live_docs_keep_people!();
    let named = |rel: &str| match Tier::of(rel) {
        Tier::Markdown => Some("Markdown"),
        Tier::Text(_) => Some("other text files"),
        Tier::Deck => Some("slides"),
        Tier::Timeline => Some("timelines"),
        Tier::Scene => Some("3D scenes"),
        Tier::Blob => None,
    };
    for (rel, kind) in [("a.md", "Markdown"), ("a.txt", "other text files"), ("a.csv", "other text files"), ("a.tsv", "other text files"), ("a.pptx", "slides"), ("a.otio", "timelines"), ("a.blend", "3D scenes")] {
        assert_eq!(named(rel), Some(kind), "{rel}");
        assert!(words.contains(kind), "{kind}: {words}");
    }
    assert!(words.contains("(CSV too)"), "{words}");
    // Spreadsheets, documents and pictures open as any-file documents.
    for rel in ["a.xlsx", "a.docx", "a.psd", "a.png", "a.pdf", "a.dxf", "a.k5board"] {
        assert_eq!(named(rel), None, "{rel}");
    }
}

/// `pid` joins `s` and writes `bytes`; its connection.
fn writes(f: &super::super::blob_flow_tests::Fx, s: &k2_mpc_base::session::BlobSession, pid: &str, bytes: &[u8]) -> k2_mpc_base::session::ConnId {
    use k2_mpc_base::session::{Participant, ParticipantKind, Stay};
    f.host.rights.lock().expect("rights").insert(pid.into(), super::super::host::DocRights::FULL);
    let c = s.join(Participant::new(pid, "Ann", "#123456", ParticipantKind::Person, "cli"), Stay::Held).expect("join").conn;
    s.write_bytes(c, bytes, s.status().expect("status").version).expect("write");
    c
}

/// The owner asks `f`'s document to forget `participant`.
fn forget(f: &super::super::blob_flow_tests::Fx, t: &Target, s: &k2_mpc_base::session::BlobSession, participant: &str) -> Result<Value, Value> {
    f.host.rights.lock().expect("rights").insert("person:owner".into(), super::super::host::DocRights::OWNER);
    let (owner, params) = (super::super::caller::owner(), std::collections::HashMap::new());
    let input = super::super::routes::Input { params: &params, body: json!({ "participant": participant, "pseudonym": "Former member" }) };
    let c = super::super::routes::Call { caller: &owner, on_behalf: None, target: t, input: &input, rights: super::super::host::DocRights::OWNER, turn: None };
    refused(super::super::annotations::route_on(super::super::annotations::ERASE, s, &c, Some(f.store.as_ref())))
}

fn refused(r: Result<Value, super::super::routes::VerbError>) -> Result<Value, Value> {
    use super::super::routes::VerbError;
    r.map_err(|e| match e {
        VerbError::Response(r) => {
            let mut v: Value = serde_json::from_str(&r.body).expect("JSON");
            v["status"] = json!(r.status);
            v
        }
        VerbError::Session(e) => panic!("the kit refused: {e:?}"),
    })
}

/// The records have one spelling of an id. Any other the owner types is the
/// same person: removed, and disconnected.
#[test]
fn a_person_is_removed_under_any_spelling_of_their_id() {
    let _guards = guards();
    for typed in ["person:ann", "person:Ann", " PERSON:ANN ", "Person: aNN"] {
        let (ws, f) = (Ws::new(), fx("spelled"));
        let mut t = ws.target("notes.bin");
        (t.project_id, t.rel) = (f.key.space.clone(), f.key.path.clone());
        let s = f.open(b"one");
        let conn = writes(&f, &s, "person:ann", b"two");
        let v = forget(&f, &t, &s, typed).unwrap_or_else(|e| panic!("{typed}: {e}"));
        assert_eq!(v["erased"], json!("person:ann"), "{typed}");
        assert_eq!(versions_with("person:ann", &f.key, Some(f.store.as_ref())), Ok(Vec::new()), "{typed}");
        assert!(s.write_bytes(conn, b"three", s.status().expect("status").version).is_err(), "{typed}: still connected");
    }
    let id = "0123ABCD-89ab-4def-8123-456789abcdef";
    let as_recorded = super::super::host::pid_as_recorded;
    assert_eq!(as_recorded(&format!("Agent:{id}")), Some(format!("agent:{}", id.to_lowercase())));
    assert_eq!(as_recorded("agent:Not-A-Uuid").as_deref(), Some("agent:Not-A-Uuid"));
    for no_id in ["ann", "person:", "C:\\work", "workspace: x"] {
        assert_eq!(as_recorded(no_id), None, "{no_id}");
    }
}

/// Nobody of that id in the document: said, and never "erased".
#[test]
fn removing_somebody_who_is_not_there_is_not_called_done() {
    let _guards = guards();
    let (ws, f) = (Ws::new(), fx("nobody"));
    let mut t = ws.target("notes.bin");
    (t.project_id, t.rel) = (f.key.space.clone(), f.key.path.clone());
    let s = f.open(b"one");
    writes(&f, &s, "person:ann", b"two");
    let e = forget(&f, &t, &s, "person:anne").expect_err("nothing to remove");
    assert_eq!((&e["ok"], &e["error"]["code"], &e["error"]["exit"]), (&json!(false), &json!("participant_not_in_doc"), &json!(4)), "{e}");
    assert!(e["status"].as_str().expect("status").starts_with("404") && e["erased"].is_null(), "{e}");
    let hint = e["error"]["hint"].as_str().expect("hint");
    assert!(hint.starts_with("nothing was removed: person:anne isn't in this document's records\n") && hint.contains("No copy with the name"), "{hint}");
    assert_eq!(versions_with("person:ann", &f.key, Some(f.store.as_ref())).expect("read").len(), 1, "ann is untouched");
}

/// A save that landed in the same moment brought the id back: the answer goes
/// by what the records hold afterwards.
#[test]
fn an_id_that_came_back_during_the_erasure_is_said() {
    use k2_mpc_base::session::{Participant, ParticipantKind, Stay};
    let _guards = guards();
    let (ws, f) = (Ws::new(), fx("back"));
    let mut t = ws.target("notes.bin");
    (t.project_id, t.rel) = (f.key.space.clone(), f.key.path.clone());
    let s = f.open(b"one");
    writes(&f, &s, "person:ann", b"two");
    f.host.rights.lock().expect("rights").insert("person:owner".into(), super::super::host::DocRights::OWNER);
    let o = s.join(Participant::new("person:owner", "Owner", "#123456", ParticipantKind::Person, "cli"), Stay::Held).expect("join").conn;
    let outcome = s.erase_participant(o, "person:ann", "Former member").expect("erased");
    writes(&f, &s, "person:ann", b"three");
    let came_back = s.status().expect("status").version;

    let (owner, params) = (super::super::caller::owner(), std::collections::HashMap::new());
    let input = super::super::routes::Input { params: &params, body: json!({}) };
    let c = super::super::routes::Call { caller: &owner, on_behalf: None, target: &t, input: &input, rights: super::super::host::DocRights::OWNER, turn: None };
    let answer = |store| refused(super::super::annotations::finish(&c, store, "person:ann", "Former member", names(&["Ann"]), &outcome)).expect_err("not done");
    let e = answer(Some(f.store.as_ref()));
    assert_eq!((&e["error"]["code"], &e["stillInVersions"], &e["erased"]), (&json!("participant_still_in_doc"), &json!([came_back]), &Value::Null), "{e}");
    let hint = e["error"]["hint"].as_str().expect("hint");
    assert!(hint.starts_with("not done: person:ann is in this document again") && hint.contains("with another pseudonym"), "{hint}");
    assert!(hint.contains("to keep them out, take their access away first") || access_left("person:ann").is_none(), "{hint}");
    // Records nobody can read say nothing, so neither does the answer.
    let e = answer(None);
    assert_eq!((&e["error"]["code"], &e["erased"]), (&json!("erase_not_checked"), &Value::Null), "{e}");
}

/// Earlier histories that couldn't be asked for are a place not looked
/// through, in the words and in the list.
#[test]
fn earlier_histories_that_cannot_be_read_are_a_place_not_looked_through() {
    let nothing = || Looked { copies: Vec::new(), not: Vec::new(), missing: Vec::new(), maybe_more: None };
    let e = say(nothing(), Err("unreadable".into()), "person:ann", "x");
    let how = e["k2"].as_str().expect("k2");
    assert!(how.contains("was found in the places looked through") && how.matches("not looked through: earlier histories").count() == 1, "{how}");
    assert!(e["notLookedThrough"].as_array().expect("list").iter().any(|n| n.as_str().is_some_and(|n| n.contains("earlier histories"))), "{e}");
    let e = say(nothing(), Ok(Vec::new()), "person:ann", "x");
    assert!(!e["k2"].as_str().expect("k2").contains("places looked through"), "everything was: {e}");
}

/// A conflict folder that can't even be asked about is not one that isn't
/// there; nor is one of another name beside the one in use.
#[cfg(unix)]
#[test]
fn a_conflict_folder_that_cannot_be_asked_about_is_named() {
    let _guards = guards();
    let ws = Ws::new();
    let above = ws.0.parent().expect("above").join(".k2");
    std::os::unix::fs::symlink(&above, &above).expect("a link to itself");
    let (_, how) = asked(&ws.target("notes.md"));
    assert!(how.contains(&format!("not looked through: {} (above this workspace; it can't be read)", above.join("conflicts").display())), "{how}");
    assert!(how.contains("was found in the places looked through"), "{how}");
    std::fs::remove_file(&above).expect("gone");
    // Every name the folder has or had, beside the one in use and above.
    let above = ws.0.parent().expect("above");
    for name in k2_core::paths::WORKSPACE_DOT_DIR_NAMES {
        std::fs::create_dir_all(above.join(name).join("conflicts")).expect("one above");
        std::fs::create_dir_all(ws.0.join(name).join("conflicts")).expect("one beside");
    }
    let (_, how) = asked(&ws.target("notes.md"));
    for name in k2_core::paths::WORKSPACE_DOT_DIR_NAMES {
        assert!(how.contains(&format!("not looked through: {} (above this workspace; copies may lie there)", above.join(name).join("conflicts").display())), "{name}: {how}");
        let beside = format!("not looked through: {} (copies may lie there)", ws.0.join(name).join("conflicts").display());
        assert_eq!(how.contains(&beside), *name != ".k2", "{name}, the one in use is looked through: {how}");
    }
}

/// A writer's name with ` (` in it, in the name of a copy whose document was
/// renamed since.
#[test]
fn a_writer_with_brackets_in_the_name_is_found_after_a_rename() {
    let _guards = guards();
    let k = Kept::new("brackets");
    let copy = k.clash_of("notes.bin", "agent:ada", "Ada (Ops)");
    assert!(copy.ends_with("notes (Ada (Ops)'s version).bin"), "{copy}");
    k.moved("notes.bin", "plan.bin");
    let e = entry(&k.target("plan.bin"), &names(&["Ada (Ops)"]), Some(k.f.store.as_ref()), "agent:ada", "x");
    assert_eq!(own(&e), [copy.clone()], "by the file name: {e}");
    // The versions say who wrote what the copy keeps, whatever it is called.
    let mut who = traces_of("agent:ada", &k.key("plan.bin"), Some(k.f.store.as_ref()));
    who.names.clear();
    let e = entry(&k.target("plan.bin"), &who, Some(k.f.store.as_ref()), "agent:ada", "x");
    assert_eq!(own(&e), [copy], "by the record: {e}");
    assert!(traces_of("person:ann", &k.key("plan.bin"), Some(k.f.store.as_ref())).copies.is_empty(), "it is nobody else's");
}

/// An accented letter is one character or two, and the file system decides
/// which a file name has.
#[test]
fn accents_are_the_same_however_they_are_written() {
    let _guards = guards();
    let (one, two) = ("Ren\u{e9}", "Rene\u{301}");
    for (name, on_disk) in [(one, two), (two, one)] {
        let ws = Ws::new();
        let t = ws.target(&format!("r{}sum{}.md", '\u{e9}', '\u{e9}'));
        ws.kept(&format!("re\u{301}sume\u{301} (conflict {on_disk} 2023-11-14 221320).md"));
        assert_eq!(found(&entry(&t, &names(&[name]), None, "person:rene", "x")).len(), 1, "{name:?} in {on_disk:?}");
    }
    assert!(!holds(two, "Rene") && !holds(one, "Rene"), "another name");
    assert!(!holds("Ann\u{334}", "Ann"), "a mark on the last letter belongs to the word");
}

/// The command is for a shell that quotes as it does. Windows gets the words
/// and the path, and so does a name no line can hold.
#[test]
fn where_no_command_can_be_given_the_words_and_the_path_are() {
    let at = Path::new("/w/it's.bin");
    assert!(how_to_erase("person:ann", "x", at, false).ends_with(r"erase-participant --participant 'person:ann' --pseudonym 'x' '/w/it'\''s.bin'"));
    for (path, windows) in [(at, true), (Path::new("/w/a\nb.bin"), false)] {
        let how = how_to_erase("person:ann", "x", path, windows);
        assert!(!how.contains("--participant") && how.contains("erase-participant on this copy: /w/"), "{how}");
    }
}

/// Who may ask comes first, and a refused erasure makes no document of the
/// file. The one test here with the running documents of a server of its own.
#[test]
fn a_refused_erasure_opens_nothing() {
    use super::super::{annotations, caller, cores, routes};
    let _guards = guards();
    let ws = Ws::new();
    let id: String = k2_core::db::shared().lock().query_row("SELECT id FROM projects WHERE path = ?1", [ws.0.to_string_lossy()], |r| r.get(0)).expect("the workspace");
    for core in [k2_core::docs_cores::MARKDOWN, k2_core::docs_cores::ANY_FILE] {
        cores::set_for_test(core, true);
    }
    k2_core::connect_users::add_user("ann", "a long made up password 7").expect("a login");
    k2_core::connect_users::set_role("ann", k2_core::connect_users::Role::Member).expect("a member");
    super::super::start();
    let store = super::super::runtime().unwrap_or_else(|_| panic!("running")).store().expect("a store");
    let member = caller::DocCaller::Person { key: "ann".into(), via: caller::VIA_CLI };
    let agent = caller::DocCaller::Agent { project_id: id.clone(), session: None };
    for (rel, owners, code) in [("live.md", "400", "comments_any_file_only"), ("any.bin", "404", "participant_not_in_doc")] {
        std::fs::write(ws.0.join(rel), b"text\n").expect("a file");
        for (who, status, code) in [(&member, "403", "not_the_owner"), (&agent, "403", "not_the_owner"), (&caller::owner(), owners, code)] {
            let body = json!({ "workspace": id, "path": rel, "participant": "person:bob", "pseudonym": "x" }).to_string();
            let r = routes::handle("POST", annotations::ERASE, &std::collections::HashMap::new(), body.as_bytes(), who);
            assert!(r.status.starts_with(status) && r.body.contains(code), "{rel}: {} {}", r.status, r.body);
            let key = DocKey { space: id.clone(), path: rel.into() };
            assert_eq!(store.find(&key).expect("asked"), None, "{rel}: a document was made for {}", who.pid());
        }
    }
    drop(store);
    super::super::release("the test is over");
}

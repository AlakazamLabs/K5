use super::super::profile::tests::QWEN;
use super::*;

const PERSON: Author<'static> = Author { by: "owner", origin: "person", workspace_id: None };

/// The sample profile under its own id, so tests share one database.
fn sample(id: &str) -> String {
    QWEN.replace("\"id\": \"qwen-code\"", &format!("\"id\": \"{id}\""))
}

fn uid(tag: &str) -> String {
    format!("{tag}-{}", uuid::Uuid::new_v4().simple())
}

#[test]
fn a_draft_changes_and_a_submitted_revision_never_does() {
    let db = crate::db::init_for_tests();
    let conn = db.lock();
    let id = uid("rev");
    let text = sample(&id);
    let (first, _) = save_draft(&conn, &text, PERSON).expect("draft");
    assert_eq!(first, 1);
    let edited = text.replace("\"--quiet\"", "\"--loud\"");
    assert_eq!(save_draft(&conn, &edited, PERSON).expect("edit").0, 1, "a draft is edited in place");
    assert_eq!(get(&conn, &id, 1).expect("read").expect("row").text, edited, "the exact file");

    submit(&conn, &id, 1).expect("submit");
    let err = conn
        .execute("UPDATE model_profiles SET profile_json = '{}' WHERE id = ?1", [&id])
        .expect_err("its file is fixed now");
    assert!(err.to_string().contains("make a new revision"), "{err}");
    assert_eq!(save_draft(&conn, &text, PERSON).expect("a change").0, 2, "a change is a new revision");
    assert_eq!(get(&conn, &id, 1).expect("read").expect("row").state, State::Waiting);
}

#[test]
fn one_revision_is_in_use_and_every_new_row_is_a_draft() {
    let db = crate::db::init_for_tests();
    let conn = db.lock();
    let id = uid("use");
    for origin in ["person", "file", "agent", "shipped"] {
        let (rev, _) = save_draft(&conn, &sample(&id), Author { by: "x", origin, workspace_id: None }).expect(origin);
        assert_eq!(get(&conn, &id, rev).expect("read").expect("row").state, State::Draft, "{origin}");
        approve(&conn, &id, rev, "owner").expect("approve");
        assert_eq!(approved(&conn, &id).expect("read").expect("one in use").revision, rev);
    }
    assert_eq!(get(&conn, &id, 1).expect("read").expect("row").state, State::Retired);
    match approve(&conn, &id, 1, "owner") {
        Err(StoreError::State(State::Retired)) => {}
        other => panic!("a retired revision isn't approved again: {other:?}"),
    }
    match submit(&conn, &id, 99) {
        Err(StoreError::NotFound) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_refused_file_stores_nothing() {
    let db = crate::db::init_for_tests();
    let conn = db.lock();
    let id = uid("bad");
    let bad = sample(&id).replace("\"launch\"", "\"lanch\"");
    let Err(StoreError::Problems(p)) = save_draft(&conn, &bad, PERSON) else { panic!("refused") };
    assert_eq!(p[0].at, "lanch");
    assert!(newest(&conn, &id).expect("read").is_none());
}

#[test]
fn a_preset_runs_the_approved_profiles_command() {
    let db = crate::db::init_for_tests();
    let conn = db.lock();
    let id = uid("link");
    let preset = uid("preset");
    crate::db::schema::AgentPreset::create(&conn, &preset, "Mine", "old-command", None, 1, 900, 0).expect("preset");
    let text = sample(&id).replace("\"--quiet\"", "\"a b\", \"it's\", \"{\\\"k\\\":1}\"");
    let (rev, checked) = save_draft(&conn, &text, PERSON).expect("draft");
    match use_for_preset(&conn, &preset, &id, rev) {
        Err(StoreError::State(State::Draft)) => {}
        other => panic!("only an approved one runs: {other:?}"),
    }
    approve(&conn, &id, rev, "owner").expect("approve");
    use_for_preset(&conn, &preset, &id, rev).expect("use it");
    let row = crate::db::schema::AgentPreset::get(&conn, &preset).expect("row");
    assert_eq!((row.profile_id.as_deref(), row.profile_revision), (Some(id.as_str()), Some(rev)));
    assert_eq!(row.danger_flags.as_deref(), Some(r#"["--yolo"]"#));
    let (program, args) = crate::workspace::agent_resolve::parse_command_string(&row.command);
    let mut words = vec![program];
    words.extend(args);
    assert_eq!(words, checked.profile.command_words(), "the saved line reads back word for word: {}", row.command);

    let built_in: String = conn.query_row("SELECT id FROM agent_presets WHERE is_built_in = 1 LIMIT 1", [], |r| r.get(0)).expect("a built-in");
    match use_for_preset(&conn, &built_in, &id, rev) {
        Err(StoreError::NotFound) => {}
        other => panic!("never a built-in: {other:?}"),
    }
}

#[test]
fn the_migration_runs_without_the_two_numbers_before_it_and_again() {
    let conn = rusqlite::Connection::open_in_memory().expect("db");
    crate::db::run_migrations_through(&conn, Some("0357_workspace_hold_messages")).expect("an older database");
    conn.execute("INSERT INTO agent_presets (id, label, command, icon, enabled, sort_order, is_built_in) VALUES ('p', 'P', 'p --x', '', 1, 1, 0)", [])
        .expect("a custom preset from before");
    crate::db::run_migrations(&conn).expect("upgrade");
    let (command, profile): (String, Option<String>) =
        conn.query_row("SELECT command, profile_id FROM agent_presets WHERE id = 'p'", [], |r| Ok((r.get(0)?, r.get(1)?))).expect("kept");
    assert_eq!((command.as_str(), profile), ("p --x", None));
    conn.execute("DELETE FROM _migrations WHERE name = '0360_model_profiles'", []).expect("forget it ran");
    crate::db::run_migrations(&conn).expect("a second run changes nothing");
    conn.execute("INSERT INTO model_profiles (id, revision, profile_json, runs_hash, origin, created_by) VALUES ('x', 1, '{}', 'h', 'person', 'owner')", [])
        .expect("the table is there");
}

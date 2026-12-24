//! 0359 (`msg_deliveries` rebuilt with `owner`): test E and K2's four
//! conditions on the rebuild (indexes and Postal uniqueness, counts in the
//! transaction, a failure rolls back and the boot comes up, the cost on a
//! large table as SQLite's own count of its work), no foreign key at the
//! table, and the soft migration's rule
//! (always soft, wherever it sits: the run goes on past it; a later
//! migration naming its tables is skipped, never a hard stop, and kept out
//! of the list by a build-time test; the free-space check; the retry).

use super::*;

const M0359: &str = "0359_msg_deliveries_owner";
const SQL_0359: &str = include_str!("../../drizzle_sql/0359_msg_deliveries_owner.sql");

/// A database as the boot finds it before 0359 (every migration through 0340).
fn at_0340() -> Connection {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    run_migrations_through(&c, Some("0340_agent_pane")).unwrap();
    c
}

fn scratch_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!(
        "k2-0359-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

struct Dir(std::path::PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn applied(c: &Connection, name: &str) -> bool {
    c.query_row("SELECT COUNT(*) > 0 FROM _migrations WHERE name = ?1", [name], |r| r.get(0)).unwrap()
}

/// The table's named indexes: (name, sql, unique, partial, columns).
fn indexes(c: &Connection) -> Vec<(String, Option<String>, i64, i64, String)> {
    let mut out: Vec<(String, Option<String>, i64, i64, String)> = c
        .prepare(
            "SELECT l.name, m.sql, l.\"unique\", l.partial FROM pragma_index_list('msg_deliveries') l \
             LEFT JOIN sqlite_master m ON m.type = 'index' AND m.name = l.name \
             WHERE l.name NOT LIKE 'sqlite_autoindex_%' ORDER BY l.name",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, String::new())))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    for ix in &mut out {
        let cols: Vec<String> = c
            .prepare("SELECT COALESCE(name, '<expr>') || ':' || \"desc\" FROM pragma_index_xinfo(?1) WHERE key = 1 ORDER BY seqno")
            .unwrap()
            .query_map([&ix.0], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        ix.4 = cols.join(",");
    }
    out
}

/// Every column but `owner` and `state`, every row, in id order.
fn checksum(c: &Connection) -> (i64, String) {
    let cols: Vec<String> = c
        .prepare("SELECT name FROM pragma_table_info('msg_deliveries') WHERE name NOT IN ('owner', 'state') ORDER BY cid")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let quoted: Vec<String> = cols.iter().map(|n| format!("quote(\"{n}\")")).collect();
    let sql = format!(
        "SELECT COUNT(*), COALESCE(group_concat(r, char(10)), '') FROM (SELECT {} AS r FROM msg_deliveries ORDER BY id)",
        quoted.join(" || '|' || ")
    );
    c.query_row(&sql, [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
}

fn row(c: &Connection, id: &str) -> (Option<String>, Option<String>, i64) {
    c.query_row("SELECT state, owner, delivered FROM msg_deliveries WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
}

/// Mixed rows, as a dev box or a 0.47.5/0.47.6 database may hold them.
fn seed_mixed(c: &Connection) {
    c.execute_batch(
        r#"
        INSERT INTO msg_deliveries (id, via, target, delivered, state, reason, summary) VALUES
          ('m_typedplain', 'passport', 'a', 1, 'typed_in', NULL, 'hello'),
          ('m_panehold01', 'owner', 'a', 0, 'held_in_pane', NULL, NULL),
          ('m_paneacc001', 'owner', 'a', 1, 'accepted', NULL, NULL),
          ('m_panerefraw', 'owner', 'a', 0, 'refused', 'the raw CLI is open', NULL),
          ('m_handback01', 'owner', 'a', 1, NULL, NULL, NULL),
          ('m_heldprompt', 'owner', 'a', 0, 'held_at_prompt', 'a prompt is open', NULL),
          ('m_failpane01', 'owner', 'a', 0, 'failed', 'x', NULL),
          ('m_failtyped1', 'owner', 'a', 0, 'failed', 'x', NULL),
          ('m_failplain1', 'owner', 'a', 0, 'failed', 'x', NULL),
          ('m_old0000001', 'owner', 'a', 1, NULL, NULL, NULL);
        INSERT INTO msg_deliveries (id, via, target, delivered, landed, sender_address) VALUES
          ('m_postsend01', 'postal', 'p@x', 1, '{"outgoing":"o1","state":"delivered"}', 'me@here'),
          ('m_postsend02', 'postal', 'p@x', 0, '{"outgoing":"o2","state":"failed","reason":"expired"}', 'me@here'),
          ('m_postsend03', 'postal', 'p@x', 0, '{"outgoing":"o3","state":"held"}', 'me@here');
        INSERT INTO msg_deliveries (id, via, target, delivered, postal_msg_id, sender_address, badge, landed) VALUES
          ('m_postrecv01', 'postal', '/w/a', 1, 'pm-1', 'them@there', 'p_00000000000000000001', '{"done":["terminal"]}'),
          ('m_postrecv02', 'postal', '/w/a', 0, 'pm-2', 'them@there', 'p_00000000000000000002', '{"terminal_started":true}');
        INSERT INTO pane_commands (session_id, seq, kind, delivery_id, state, queued_at, body) VALUES
          ('s1', 1, 'deliver', 'm_panehold01', 'queued', 1, NULL),
          ('s1', 2, 'deliver', 'm_paneacc001', 'accepted', 2, NULL),
          ('s1', 3, 'deliver', 'm_panerefraw', 'refused', 3, '{"kept":{"typing":false}}'),
          ('s1', 4, 'deliver', 'm_handback01', 'refused', 4, NULL),
          ('s1', 5, 'deliver', 'm_heldprompt', 'refused', 5, NULL),
          ('s1', 6, 'deliver', 'm_failpane01', 'failed', 6, NULL),
          ('s0', 1, 'deliver', 'm_failtyped1', 'refused', 1, NULL),
          ('s1', 7, 'deliver', 'm_failtyped1', 'refused', 7, '{"kept":{"typing":true}}');
        "#,
    )
    .unwrap();
}

#[test]
fn e_the_backfill_classifies_every_row_and_a_second_run_changes_nothing() {
    let c = at_0340();
    seed_mixed(&c);
    run_migrations(&c).unwrap();
    assert!(applied(&c, M0359));
    let want: &[(&str, Option<&str>, Option<&str>, i64)] = &[
        ("m_typedplain", Some("typed_in"), None, 1),
        ("m_panehold01", Some("held_in_pane"), Some("pane"), 0),
        ("m_paneacc001", Some("accepted"), Some("pane"), 1),
        ("m_panerefraw", Some("refused"), Some("pane"), 0),
        ("m_handback01", None, Some("typed"), 1),
        ("m_heldprompt", Some("held_at_prompt"), Some("typed"), 0),
        ("m_failpane01", Some("failed"), Some("pane"), 0),
        ("m_failtyped1", Some("failed"), Some("typed"), 0),
        ("m_failplain1", Some("failed"), None, 0),
        ("m_old0000001", None, None, 1),
        ("m_postsend01", Some("sent_remote"), None, 1),
        ("m_postsend02", Some("failed"), None, 0),
        ("m_postsend03", Some("queued_remote"), None, 0),
        ("m_postrecv01", Some("typed_in"), None, 1),
        ("m_postrecv02", Some("pending"), None, 0),
    ];
    for (id, state, owner, delivered) in want {
        assert_eq!(row(&c, id), (state.map(str::to_owned), owner.map(str::to_owned), *delivered), "{id}");
    }
    // Idempotent: the backfill again (a dev box, a re-run) changes 0 rows.
    let before: i64 = c.query_row("SELECT total_changes()", [], |r| r.get(0)).unwrap();
    let backfill: Vec<&str> = SQL_0359.split("--> statement-breakpoint").map(str::trim).filter(|s| s.starts_with("-- backfill")).collect();
    assert_eq!(backfill.len(), 5, "the five backfill statements");
    for stmt in backfill {
        c.execute_batch(stmt).unwrap();
    }
    let after: i64 = c.query_row("SELECT total_changes()", [], |r| r.get(0)).unwrap();
    assert_eq!(after, before, "a second backfill changes nothing");
}

/// Exactly the four indexes, with the same definitions, and the
/// Postal (and badge) uniqueness still refuses a duplicate.
#[test]
fn k2_1_the_four_indexes_survive_and_postal_uniqueness_still_refuses_a_duplicate() {
    let c = at_0340();
    seed_mixed(&c);
    let before = indexes(&c);
    run_migrations(&c).unwrap();
    let after = indexes(&c);
    assert_eq!(before, after, "index list and definitions before == after");
    let names: Vec<&str> = after.iter().map(|i| i.0.as_str()).collect();
    assert_eq!(names, ["msg_deliveries_badge", "msg_deliveries_postal_msg_id", "msg_deliveries_sender", "msg_deliveries_target"]);
    for (name, _, unique, partial, _) in &after {
        let want = matches!(name.as_str(), "msg_deliveries_badge" | "msg_deliveries_postal_msg_id");
        assert_eq!((*unique == 1, *partial == 1), (want, want), "{name}");
    }
    let dup = c.execute("INSERT INTO msg_deliveries (id, via, target, postal_msg_id, state) VALUES ('m_dup0000001', 'postal', 'x', 'pm-1', 'pending')", []);
    assert!(dup.is_err(), "a second row for a Postal message id is refused");
    let dup = c.execute("INSERT INTO msg_deliveries (id, via, target, badge, state) VALUES ('m_dup0000002', 'postal', 'x', 'p_00000000000000000001', 'pending')", []);
    assert!(dup.is_err(), "a second row for a badge is refused");
    let dup = c.execute("INSERT INTO msg_deliveries (id, via, target, state) VALUES ('m_typedplain', 'owner', 'x', 'pending')", []);
    assert!(dup.is_err(), "the primary key is still unique");
    // The new CHECKs.
    for (ok, sql) in [
        (true, "INSERT INTO msg_deliveries (id, via, target, state, owner) VALUES ('m_chk0000001', 'owner', 'x', 'failed_unsent', 'pane')"),
        (true, "INSERT INTO msg_deliveries (id, via, target, state) VALUES ('m_chk0000002', 'postal', 'x', 'landed')"),
        (false, "INSERT INTO msg_deliveries (id, via, target, state) VALUES ('m_chk0000003', 'owner', 'x', 'bogus')"),
        (false, "INSERT INTO msg_deliveries (id, via, target, state, owner) VALUES ('m_chk0000004', 'owner', 'x', 'pending', 'someone')"),
        (false, "INSERT INTO msg_deliveries (id, via, target, state) VALUES ('m_chk0000005', 'email', 'x', 'pending')"),
    ] {
        assert_eq!(c.execute(sql, []).is_ok(), ok, "{sql}");
    }
}

#[test]
fn no_foreign_key_points_at_msg_deliveries() {
    let c = Connection::open_in_memory().unwrap();
    run_migrations(&c).unwrap();
    let tables: Vec<String> = c
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(tables.len() > 50, "every table is looked at ({})", tables.len());
    for t in tables {
        let n: i64 = c.query_row("SELECT COUNT(*) FROM pragma_foreign_key_list(?1) WHERE \"table\" = 'msg_deliveries'", [&t], |r| r.get(0)).unwrap();
        assert_eq!(n, 0, "{t} has a foreign key to msg_deliveries");
    }
    let triggers: i64 = c.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type IN ('trigger', 'view') AND sql LIKE '%msg_deliveries%'", [], |r| r.get(0)).unwrap();
    assert_eq!(triggers, 0, "no trigger or view names it");
}

/// Every row and column survives (owner and the Postal states
/// aside), and the count check inside the transaction refuses a copy that
/// lost a row.
#[test]
fn k2_2_counts_and_columns_survive_and_a_short_copy_rolls_back() {
    let c = at_0340();
    seed_mixed(&c);
    let before = checksum(&c);
    run_migrations(&c).unwrap();
    assert_eq!(checksum(&c), before, "count and every column but owner/state");

    // A copy one row short: the count check's CHECK fails, all rolls back.
    let c = at_0340();
    seed_mixed(&c);
    let (before, ix) = (checksum(&c), indexes(&c));
    let short = SQL_0359.replacen("  FROM msg_deliveries;", "  FROM msg_deliveries ORDER BY id LIMIT -1 OFFSET 1;", 1);
    assert_ne!(short, SQL_0359, "the copy statement was found");
    let e = run_single_migration(&c, M0359, &short).unwrap_err();
    assert!(e.to_string().contains("CHECK constraint failed"), "{e}");
    assert_eq!((checksum(&c), indexes(&c)), (before, ix), "the old table and its indexes are untouched");
    assert!(!applied(&c, M0359));
    let has_owner: i64 = c.query_row("SELECT COUNT(*) FROM pragma_table_info('msg_deliveries') WHERE name = 'owner'", [], |r| r.get(0)).unwrap();
    assert_eq!(has_owner, 0);
}

/// A view by 0359's work table's name: its first statement fails (the
/// stand-in for a full disk or a broken database).
fn block_0359(c: &Connection) {
    c.execute_batch("CREATE VIEW msg_deliveries_0359 AS SELECT 1 AS x;").unwrap();
}

/// A failed 0359 rolls back, the boot comes up at the old schema,
/// and the retry applies it once the cause is gone, with no restart.
#[test]
fn k2_3_a_failed_0359_rolls_back_the_boot_comes_up_and_the_retry_applies_it() {
    let c = at_0340();
    seed_mixed(&c);
    block_0359(&c);
    let (before, ix) = (checksum(&c), indexes(&c));
    let names = |c: &Connection| -> Vec<String> {
        c.prepare("SELECT name FROM _migrations ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap()
    };
    let migrations = names(&c);
    // The boot's own steps (init_database's, after its checks).
    run_migrations(&c).expect("a failed 0359 doesn't stop the boot");
    seed_agent_presets(&c).unwrap();
    seed_audit_sentinels(&c).unwrap();
    let f = soft_migration::soft_failure().expect("kept for the daemon");
    assert_eq!(f.name, M0359);
    assert!(f.reason.contains("DROP VIEW"), "{f:?}");
    assert_eq!((checksum(&c), indexes(&c)), (before.clone(), ix.clone()), "rolled back");
    // Not recorded; the ones after it in the list are applied all the same.
    let at = MIGRATIONS_BY_HAND.iter().position(|(n, _)| *n == M0359).unwrap();
    let after = MIGRATIONS_BY_HAND[at + 1..].iter().map(|(n, _)| n.to_string());
    assert_eq!(names(&c), migrations.into_iter().chain(after).collect::<Vec<_>>(), "0359 alone is missing");
    assert!(!crate::hire::deliveries::rule::ready(&c), "the writers refuse");
    // Reading works at the old schema.
    assert!(crate::hire::deliveries::get(&c, "m_typedplain").is_some());
    // Still blocked: the retry says so.
    assert!(matches!(soft_migration::retry(&c).unwrap(), soft_migration::Retry::StillFailing(_)));
    // The cause goes; the next retry applies it.
    c.execute_batch("DROP VIEW msg_deliveries_0359;").unwrap();
    assert_eq!(soft_migration::retry(&c).unwrap(), soft_migration::Retry::Applied(M0359.to_owned()));
    assert!(applied(&c, M0359) && crate::hire::deliveries::rule::ready(&c));
    assert_eq!(soft_migration::soft_failure(), None);
    assert_eq!(checksum(&c), before);
    assert_eq!(soft_migration::retry(&c).unwrap(), soft_migration::Retry::NothingPending);
}

/// A file database through `through`, with 3000 rows of about 1 KB in
/// `msg_deliveries`, on a fake disk with 1 MB free: 0359's rebuild needs
/// some 6 MB, so its free-space check fails (the faked full disk).
fn on_a_full_disk(tag: &str, through: &str) -> (Dir, Connection, crate::disk_guard::fake::FakeGuard) {
    use crate::disk_guard::{fake, RawStat};
    let dir = Dir(scratch_dir(tag));
    let c = open_with_resilience(dir.0.join("k2.db")).unwrap();
    run_migrations_through(&c, Some(through)).unwrap();
    c.execute_batch(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 3000)
         INSERT INTO msg_deliveries (id, via, target, state, summary) SELECT 'm_fd' || i, 'owner', 't', 'typed_in', hex(randomblob(500)) FROM n;",
    )
    .unwrap();
    let disk = fake::install(&dir.0, &format!("fake:{tag}"), "/fake", RawStat::sized(100_000_000, 1_000_000), None);
    (dir, c, disk)
}

fn has_table(c: &Connection, name: &str) -> bool {
    c.query_row("SELECT COUNT(*) > 0 FROM sqlite_master WHERE type = 'table' AND name = ?1", [name], |r| r.get(0)).unwrap()
}

fn has_column(c: &Connection, table: &str, column: &str) -> bool {
    c.query_row("SELECT COUNT(*) > 0 FROM pragma_table_info(?1) WHERE name = ?2", [table, column], |r| r.get(0)).unwrap()
}

/// 0359's softness doesn't depend on its place. A full disk fails it while
/// an unrelated migration after it is pending: the boot comes up, the later
/// one applies, 0359 is kept for the retry, and the retry applies it once
/// there is space.
#[test]
fn a_full_disk_fails_0359_softly_while_an_unrelated_later_migration_applies() {
    let (_dir, c, disk) = on_a_full_disk("t1", "0340_agent_pane");
    let mut list: Vec<(&str, &str)> = MIGRATIONS_BY_HAND.to_vec();
    list.push(("9999_made_up", "CREATE TABLE made_up_9999 (x INTEGER);"));
    run_migration_list(&c, &list, None).expect("a failed 0359 doesn't stop the boot, with a migration after it");
    let f = soft_migration::soft_failure().expect("kept for the daemon");
    assert_eq!(f.name, M0359);
    assert!(f.reason.starts_with("not enough free disk space to upgrade the message log"), "{f:?}");
    assert!(applied(&c, "9999_made_up") && has_table(&c, "made_up_9999"), "the later migration applied");
    assert!(!applied(&c, M0359) && !crate::hire::deliveries::rule::ready(&c), "0359 waits for the retry");
    disk.set(crate::disk_guard::RawStat::sized(100_000_000, 90_000_000));
    assert_eq!(soft_migration::retry(&c).unwrap(), soft_migration::Retry::Applied(M0359.to_owned()));
    assert!(crate::hire::deliveries::rule::ready(&c));
    assert_eq!(soft_migration::soft_failure(), None);
}

/// The upgrade from 0.47.6 (its last migration is 0357), wherever 0360
/// (custom models) sits beside 0359 (in the list: 0360, 0365, 0340, 0359).
/// On a full disk every migration but 0359 applies, 0340 and 0360 included.
#[test]
fn a_0476_database_upgrades_on_a_full_disk_with_every_later_migration_applied() {
    const Q0477_0360: (&str, &str) = ("0360_model_profiles", include_str!("../../tests/fixtures/q0477/0360_model_profiles.sql"));
    let (_dir, c, disk) = on_a_full_disk("t1b", "0357_workspace_hold_messages");
    let mut list: Vec<(&str, &str)> = MIGRATIONS_BY_HAND.to_vec();
    // The migration list may already hold 0360 (before 0340 and 0359); when
    // it doesn't, the fixture's copy goes after 0359. Either order must
    // come up.
    if !list.iter().any(|(n, _)| *n == Q0477_0360.0) {
        list.push(Q0477_0360);
    }
    run_migration_list(&c, &list, None).expect("the upgrade comes up on a full disk");
    assert_eq!(soft_migration::soft_failure().map(|f| f.name), Some(M0359.to_owned()));
    let missing: Vec<&str> = list.iter().map(|(n, _)| *n).filter(|n| !applied(&c, n)).collect();
    assert_eq!(missing, vec![M0359], "every migration but 0359 applied");
    assert!(has_table(&c, "model_profiles") && has_table(&c, "pane_commands"));
    assert!(has_column(&c, "agent_presets", "profile_id"));
    disk.set(crate::disk_guard::RawStat::sized(100_000_000, 90_000_000));
    run_migration_list(&c, &list, None).unwrap();
    assert!(applied(&c, M0359) && crate::hire::deliveries::rule::ready(&c), "the retry applies it");
}

/// The run-time refusal is soft itself. With 0359 unapplied, a later
/// migration naming `msg_deliveries` (or `pane_commands`) is skipped, not
/// run and not recorded, and the boot still comes up; an unrelated one
/// beside it applies. Once 0359 applies, the skipped one runs in the same
/// run.
#[test]
fn a_later_migration_naming_0359s_tables_is_skipped_and_the_boot_comes_up() {
    for (table, sql) in [
        ("msg_deliveries", "ALTER TABLE msg_deliveries ADD COLUMN made_up_9998 TEXT;"),
        ("pane_commands", "ALTER TABLE pane_commands ADD COLUMN made_up_9998 TEXT;"),
    ] {
        let c = at_0340();
        block_0359(&c);
        let mut list: Vec<(&str, &str)> = MIGRATIONS_BY_HAND.to_vec();
        list.push(("9998_names_it", sql));
        list.push(("9999_unrelated", "CREATE TABLE made_up_9999 (x INTEGER);"));
        run_migration_list(&c, &list, None).unwrap_or_else(|e| panic!("{table}: the boot comes up: {e}"));
        assert_eq!(soft_migration::soft_failure().map(|f| f.name), Some(M0359.to_owned()), "{table}");
        assert!(!applied(&c, M0359) && !applied(&c, "9998_names_it"), "{table}: neither recorded");
        assert!(!has_column(&c, table, "made_up_9998"), "{table}: the skipped one never ran");
        assert!(applied(&c, "9999_unrelated"), "{table}: the unrelated one applied");
        // The cause goes: the retry's run applies 0359, then the skipped one.
        c.execute_batch("DROP VIEW msg_deliveries_0359;").unwrap();
        run_migration_list(&c, &list, None).unwrap();
        assert!(applied(&c, M0359) && applied(&c, "9998_names_it") && has_column(&c, table, "made_up_9998"), "{table}");
    }
}

/// The build-time half of the rule: no migration after a soft one names a
/// table it reads or writes, and each soft one's tables are really in its
/// SQL. The scanner itself is checked first, so the test can bite.
#[test]
fn no_migration_after_a_soft_one_names_its_tables() {
    let tables: &[&'static str] = &["msg_deliveries", "pane_commands"];
    assert_eq!(soft_migration::names_any("-- see MSG_Deliveries\nSELECT 1;", tables).as_deref(), Some("msg_deliveries"));
    assert_eq!(soft_migration::names_any("UPDATE main.\"pane_commands\" SET x = 1;", tables).as_deref(), Some("pane_commands"));
    assert_eq!(soft_migration::names_any("CREATE TABLE model_profiles (id TEXT);", tables), None);
    assert_eq!(soft_migration::names_any("CREATE TABLE msg_deliveries_0359 (id TEXT);", tables), None, "whole names only");
    assert_eq!(
        soft_migration::made_by("CREATE TABLE IF NOT EXISTS m1 (x);\nCREATE UNIQUE INDEX ix_m1 ON m1 (x);\nALTER TABLE main.\"other\" ADD COLUMN y TEXT;"),
        vec!["m1".to_owned(), "ix_m1".to_owned(), "other".to_owned()]
    );
    for soft in soft_migration::SOFT {
        let at = MIGRATIONS_BY_HAND.iter().position(|(n, _)| *n == soft.name).unwrap_or_else(|| panic!("{} is in the list", soft.name));
        for t in soft.tables {
            assert!(soft_migration::names_any(MIGRATIONS_BY_HAND[at].1, &[t]).is_some(), "{} names {t}", soft.name);
        }
        for (name, sql) in &MIGRATIONS_BY_HAND[at + 1..] {
            assert_eq!(
                soft_migration::names_any(sql, soft.tables),
                None,
                "{name} comes after the soft migration {} and names one of its tables: it would be skipped while that is unapplied (db::soft_migration's rule)",
                soft.name
            );
        }
    }
}

/// The chain. A migration skipped for 0359 makes its own tables missing
/// too: a later one naming them is skipped as well, the boot comes up, and
/// both apply on the retry once 0359 does.
#[test]
fn a_migration_naming_a_skipped_ones_table_is_skipped_too() {
    let c = at_0340();
    block_0359(&c);
    let mut list: Vec<(&str, &str)> = MIGRATIONS_BY_HAND.to_vec();
    list.push(("9997_m1", "CREATE TABLE m1_9997 (x INTEGER);\n--> statement-breakpoint\nINSERT INTO m1_9997 SELECT 1 FROM msg_deliveries LIMIT 0;"));
    list.push(("9998_m2", "ALTER TABLE m1_9997 ADD COLUMN y TEXT;"));
    run_migration_list(&c, &list, None).expect("the boot comes up: m2 waits with m1");
    assert!(!applied(&c, M0359) && !applied(&c, "9997_m1") && !applied(&c, "9998_m2"));
    assert!(!has_table(&c, "m1_9997"));
    c.execute_batch("DROP VIEW msg_deliveries_0359;").unwrap();
    run_migration_list(&c, &list, None).unwrap();
    assert!(applied(&c, M0359) && applied(&c, "9997_m1") && applied(&c, "9998_m2"));
    assert!(has_column(&c, "m1_9997", "y"));
}

/// Once 0359 applies on a retry, a migration that waited for it and then
/// fails isn't dropped. The retry answers OthersPending (never
/// NothingPending while any migration is unapplied), Postal rows with no
/// state are filled anyway, and a later retry applies it.
#[test]
fn a_migration_that_waited_for_0359_and_fails_after_it_applies_is_retried_with_the_postal_fill() {
    let c = at_0340();
    block_0359(&c);
    let mut list: Vec<(&str, &str)> = MIGRATIONS_BY_HAND.to_vec();
    list.push(("9998_dep", "INSERT INTO dep_blocker_9998 SELECT 1 FROM msg_deliveries LIMIT 0;"));
    run_migration_list(&c, &list, None).unwrap();
    assert!(!applied(&c, M0359) && !applied(&c, "9998_dep"));
    // 0359 can apply now; the migration that waited for it still fails.
    c.execute_batch("DROP VIEW msg_deliveries_0359;").unwrap();
    let r = soft_migration::retry_with(&c, &list).expect("a failing later migration is an answer, not an error");
    assert!(matches!(&r, soft_migration::Retry::OthersPending { name, .. } if name == "9998_dep"), "{r:?}");
    assert!(applied(&c, M0359) && !applied(&c, "9998_dep"));
    // A Postal row an older version wrote with no state (after a downgrade).
    c.execute("INSERT INTO msg_deliveries (id, via, target, postal_msg_id, delivered) VALUES ('m_p_late', 'postal', 't', 'pm-late', 1)", []).unwrap();
    let r = soft_migration::retry_with(&c, &list).unwrap();
    assert!(matches!(&r, soft_migration::Retry::OthersPending { name, .. } if name == "9998_dep"), "still pending, never NothingPending: {r:?}");
    let state: Option<String> = c.query_row("SELECT state FROM msg_deliveries WHERE id = 'm_p_late'", [], |r| r.get(0)).unwrap();
    assert_eq!(state.as_deref(), Some("typed_in"), "the Postal fill ran");
    // Its cause goes: the next retry applies it, and then nothing is pending.
    c.execute_batch("CREATE TABLE dep_blocker_9998 (x INTEGER);").unwrap();
    assert_eq!(soft_migration::retry_with(&c, &list).unwrap(), soft_migration::Retry::Applied("9998_dep".to_owned()));
    assert_eq!(soft_migration::retry_with(&c, &list).unwrap(), soft_migration::Retry::NothingPending);
}

/// While 0359 is blocked the table is measured once (a scan of every row
/// under the daemon's write lock), not at every minute's try; a new row
/// makes the next try measure again.
#[test]
fn the_table_is_measured_once_while_0359_is_blocked() {
    let (_dir, c, _disk) = on_a_full_disk("size", "0340_agent_pane");
    run_migrations(&c).unwrap();
    assert!(soft_migration::soft_failure().is_some());
    let at_boot = soft_migration::testing::measured();
    assert!(at_boot >= 1);
    for _ in 0..5 {
        assert!(matches!(soft_migration::retry(&c).unwrap(), soft_migration::Retry::StillFailing(_)));
    }
    assert_eq!(soft_migration::testing::measured(), at_boot, "not measured again while no row was added");
    c.execute("INSERT INTO msg_deliveries (id, via, target) VALUES ('m_size_new', 'owner', 't')", []).unwrap();
    assert!(matches!(soft_migration::retry(&c).unwrap(), soft_migration::Retry::StillFailing(_)));
    assert_eq!(soft_migration::testing::measured(), at_boot + 1, "a new row: measured again");
}

/// The rebuild itself hits a full disk (the free-space check passed). Its
/// rollback leaves no grown WAL behind, and it isn't tried again until free
/// space grows, even once it would succeed.
#[test]
fn after_the_rebuild_itself_hits_a_full_disk_it_waits_for_free_space_to_grow() {
    use crate::disk_guard::{fake, RawStat};
    let dir = Dir(scratch_dir("gate"));
    let path = dir.0.join("k2.db");
    let c = open_with_resilience(&path).unwrap();
    run_migrations_through(&c, Some("0340_agent_pane")).unwrap();
    c.execute_batch(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 6000)
         INSERT INTO msg_deliveries (id, via, target, state, summary) SELECT 'm_gt' || i, 'owner', 't', 'typed_in', hex(randomblob(500)) FROM n;",
    )
    .unwrap();
    // Plenty free by the probe, so the check passes; the database itself may
    // grow by only 800 pages, so the copy fails with SQLite's own full disk.
    let disk = fake::install(&dir.0, "fake:gate", "/fake", RawStat::sized(1_000_000_000, 500_000_000), None);
    c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).unwrap();
    c.execute_batch("PRAGMA cache_size = 50;").unwrap();
    let pages: i64 = c.query_row("PRAGMA page_count", [], |r| r.get(0)).unwrap();
    let cap: i64 = c.query_row(&format!("PRAGMA max_page_count = {}", pages + 800), [], |r| r.get(0)).unwrap();
    assert_eq!(cap, pages + 800);
    run_migrations(&c).unwrap();
    let f = soft_migration::soft_failure().expect("soft failure");
    assert!(f.reason.contains("full"), "{f:?}");
    let wal = std::fs::metadata(format!("{}-wal", path.display())).map(|m| m.len()).unwrap_or(0);
    assert!(wal < 1_000_000, "the rolled-back copy's WAL is truncated: {wal} bytes");
    // A rebuild would succeed now, but free space hasn't grown: not tried.
    let _: i64 = c.query_row("PRAGMA max_page_count = 1073741823", [], |r| r.get(0)).unwrap();
    for _ in 0..3 {
        assert!(matches!(soft_migration::retry(&c).unwrap(), soft_migration::Retry::StillFailing(_)));
    }
    assert!(!applied(&c, M0359), "not tried again on a disk with no more room");
    disk.set(RawStat::sized(1_000_000_000, 600_000_000));
    assert_eq!(soft_migration::retry(&c).unwrap(), soft_migration::Retry::Applied(M0359.to_owned()));
}

/// The same when free space can't be read (an in-memory database): after the
/// rebuild's own full disk it waits, two minutes first.
#[test]
fn with_no_free_space_reading_a_full_rebuild_waits_before_the_next_try() {
    let c = at_0340();
    c.execute_batch(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000)
         INSERT INTO msg_deliveries (id, via, target, state, summary) SELECT 'm_nf' || i, 'owner', 't', 'typed_in', hex(randomblob(500)) FROM n;",
    )
    .unwrap();
    let pages: i64 = c.query_row("PRAGMA page_count", [], |r| r.get(0)).unwrap();
    let _: i64 = c.query_row(&format!("PRAGMA max_page_count = {}", pages + 50), [], |r| r.get(0)).unwrap();
    run_migrations(&c).unwrap();
    assert!(soft_migration::soft_failure().is_some());
    let _: i64 = c.query_row("PRAGMA max_page_count = 1073741823", [], |r| r.get(0)).unwrap();
    assert!(matches!(soft_migration::retry(&c).unwrap(), soft_migration::Retry::StillFailing(_)), "not before the wait");
    soft_migration::testing::advance(std::time::Duration::from_secs(121));
    assert_eq!(soft_migration::retry(&c).unwrap(), soft_migration::Retry::Applied(M0359.to_owned()));
}

/// A minute's tries with the same reason log once, for the failing soft
/// migration and for a migration skipped for it (a free-space figure that
/// moves is the same reason).
#[test]
fn tries_with_the_same_reason_log_once() {
    let (_dir, c, disk) = on_a_full_disk("log", "0340_agent_pane");
    let mut list: Vec<(&str, &str)> = MIGRATIONS_BY_HAND.to_vec();
    list.push(("9998_names_it", "ALTER TABLE msg_deliveries ADD COLUMN made_up_9998 TEXT;"));
    let before = soft_migration::testing::lines().len();
    run_migration_list(&c, &list, None).unwrap();
    for i in 0..5u64 {
        disk.set(crate::disk_guard::RawStat::sized(100_000_000, 1_000_000 + i * 1_000_000));
        assert!(matches!(soft_migration::retry_with(&c, &list).unwrap(), soft_migration::Retry::StillFailing(_)));
    }
    let lines = soft_migration::testing::lines()[before..].to_vec();
    let of = |n: &str| lines.iter().filter(|l| l.contains(n)).count();
    assert_eq!((of(&format!("migration {M0359} failed")), of("migration 9998_names_it skipped")), (1, 1), "{lines:?}");
}

/// Before the rebuild, the free space is compared with what it needs (about
/// twice the table plus the WAL): too little is the soft failure, with that
/// reason; nothing is written. Then the space comes back and it applies.
#[test]
fn too_little_free_space_is_a_soft_failure_with_that_reason() {
    use crate::disk_guard::{fake, RawStat};
    let dir = Dir(scratch_dir("space"));
    let path = dir.0.join("k2.db");
    let c = open_with_resilience(&path).unwrap();
    run_migrations_through(&c, Some("0340_agent_pane")).unwrap();
    c.execute_batch(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 3000)
         INSERT INTO msg_deliveries (id, via, target, state, summary) SELECT 'm_sp' || i, 'owner', 't', 'typed_in', hex(randomblob(500)) FROM n;",
    )
    .unwrap();
    // 3000 rows of about 1 KB: the rebuild needs some 6 MB; 1 MB is free.
    let disk = fake::install(&dir.0, "fake:space", "/fake", RawStat::sized(100_000_000, 1_000_000), None);
    run_migrations(&c).unwrap();
    let f = soft_migration::soft_failure().expect("soft failure");
    assert!(f.reason.starts_with("not enough free disk space to upgrade the message log"), "{f:?}");
    assert!(!applied(&c, M0359));
    disk.set(RawStat::sized(100_000_000, 90_000_000));
    assert_eq!(soft_migration::retry(&c).unwrap(), soft_migration::Retry::Applied(M0359.to_owned()));
    drop(c);
}

/// The boot's migrations from 0340 on a store whose `msg_deliveries` has
/// `rows` rows, one in 7 with a pane command and one in 10 a Postal row:
/// the work SQLite does (its VM steps, counted by its progress handler)
/// and the time it took. Every row is kept and the pane rows get their
/// owner.
fn the_rebuild_of(rows: u32) -> (u64, std::time::Duration) {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    const STEP: i32 = 1000;
    let dir = Dir(scratch_dir("work"));
    let mut c = open_with_resilience(dir.0.join("k2.db")).unwrap();
    run_migrations_through(&c, Some("0340_agent_pane")).unwrap();
    c.execute_batch(&format!(
        r#"WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {rows})
         INSERT INTO msg_deliveries (id, sender_workspace_id, via, target, target_workspace_id, delivered, state, summary, postal_msg_id, landed, at)
         SELECT printf('m_%010d', i), 'ws-' || (i % 50), CASE WHEN i % 10 = 0 THEN 'postal' ELSE 'passport' END, '/w/a', 'ws-' || (i % 37),
                i % 2, CASE WHEN i % 10 = 0 THEN NULL WHEN i % 7 = 0 THEN 'held_in_pane' ELSE 'typed_in' END,
                'a summary line of a message number ' || i, CASE WHEN i % 10 = 0 THEN 'pm-' || i END,
                CASE WHEN i % 20 = 0 THEN '{{"outgoing":"o","state":"delivered"}}' END, 1700000000 + i
         FROM n;
         WITH RECURSIVE n(i) AS (SELECT 7 UNION ALL SELECT i + 7 FROM n WHERE i <= {rows} - 7)
         INSERT INTO pane_commands (session_id, seq, kind, delivery_id, state, queued_at) SELECT 's1', i, 'deliver', printf('m_%010d', i), 'queued', i FROM n;"#
    ))
    .unwrap();
    let count = |c: &Connection| -> i64 { c.query_row("SELECT COUNT(*) FROM msg_deliveries", [], |r| r.get(0)).unwrap() };
    let before = count(&c);
    let steps = Arc::new(AtomicU64::new(0));
    let n = Arc::clone(&steps);
    c.progress_handler(
        STEP,
        Some(move || {
            n.fetch_add(STEP as u64, Ordering::Relaxed);
            false
        }),
    )
    .unwrap();
    let t = std::time::Instant::now();
    run_migrations(&c).unwrap();
    let took = t.elapsed();
    c.progress_handler(0, None::<fn() -> bool>).unwrap();
    assert!(applied(&c, M0359), "{:?}", soft_migration::soft_failure());
    assert_eq!(count(&c), before);
    let panes: i64 = c.query_row("SELECT COUNT(*) FROM msg_deliveries WHERE owner = 'pane'", [], |r| r.get(0)).unwrap();
    assert!(panes > i64::from(rows) / 10, "{panes} of {rows}");
    (steps.load(Ordering::Relaxed), took)
}

/// It runs at startup, so its work is measured on a large table: 200,000
/// rows (more than a year of heavy use) against 50,000. Four times the
/// rows is at most five times the work (a sort or an index build costs a
/// little more per row as a table grows; a lookup that scans the other
/// table for each row would cost sixteen times). The work is SQLite's own
/// count, the same on any machine and under any load; the time is printed
/// beside it (about 2 s for 200,000 rows on an idle compute node).
#[test]
fn k2_4_the_rebuild_grows_with_its_rows_and_no_faster() {
    let (small, small_took) = the_rebuild_of(50_000);
    let (large, large_took) = the_rebuild_of(200_000);
    println!("0359 work: 50000 rows {small} steps in {} ms, 200000 rows {large} steps in {} ms", small_took.as_millis(), large_took.as_millis());
    assert!(small > 0, "the progress handler counted nothing");
    assert!(large <= small * 5, "4x the rows took {:.1}x the work ({small} -> {large} VM steps)", large as f64 / small as f64);
}

/// A migration whose record can't be written (a trigger refuses it here,
/// the stand-in for a full disk at that write) leaves no transaction open
/// on the connection, and nothing of it applied.
#[test]
fn a_migration_whose_record_fails_leaves_no_transaction_open() {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(
        "CREATE TABLE _migrations (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, applied_at INTEGER NOT NULL DEFAULT (unixepoch()));
         CREATE TRIGGER no_record BEFORE INSERT ON _migrations BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END;",
    )
    .unwrap();
    let err = run_single_migration(&c, "9999_record_fails", "CREATE TABLE t9999 (x INTEGER);").unwrap_err();
    assert!(err.to_string().contains("disk is full"), "{err}");
    assert!(c.is_autocommit(), "no transaction left open");
    let t: i64 = c.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name = 't9999'", [], |r| r.get(0)).unwrap();
    assert_eq!(t, 0, "rolled back");
}

/// 0.47.6 (a downgrade after 0359 ran) writes Postal rows with no state;
/// back on this version, the next boot gives them theirs by 0359's own
/// backfill, so their writers take them.
#[test]
fn postal_rows_a_downgrade_wrote_with_no_state_get_theirs_at_the_next_boot() {
    use crate::hire::deliveries::{rule, State};
    let c = at_0340();
    run_migrations(&c).unwrap();
    assert!(applied(&c, M0359));
    // As 0.47.6 writes them: no state, no owner.
    c.execute_batch(
        r#"
        INSERT INTO msg_deliveries (id, via, target, delivered, landed, sender_address) VALUES
          ('m_dgsend0001', 'postal', 'p@x', 0, '{"outgoing":"o9","state":"held"}', 'me@here');
        INSERT INTO msg_deliveries (id, via, target, delivered, postal_msg_id, sender_address, badge) VALUES
          ('m_dgrecv0001', 'postal', '/w/a', 0, 'pm-9', 'them@there', 'p_00000000000000000009');
        "#,
    )
    .unwrap();
    run_migrations(&c).unwrap();
    assert_eq!(row(&c, "m_dgsend0001").0.as_deref(), Some("queued_remote"));
    assert_eq!(row(&c, "m_dgrecv0001").0.as_deref(), Some("pending"));
    rule::update(&c, "m_dgsend0001", rule::Writer::PostalSent, State::SentRemote, None, "reason = ?4", &[&None::<String>]).expect("PostalSent takes it");
    rule::update(&c, "m_dgrecv0001", rule::Writer::PostalLanded, State::Landed, None, "reason = ?4", &[&None::<String>]).expect("PostalLanded takes it");
}

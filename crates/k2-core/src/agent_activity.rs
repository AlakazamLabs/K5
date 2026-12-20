//! What each agent changed (`agent_activity`, migration 0369; 0.47.7).
//!
//! One row per successful change a request made with a session's passport:
//! when, which agent (its workspace), from which session, the verb, the
//! target's NAME, whose rights it used, how the agent was known, and the
//! server. Never content: no message text, secret, setting value or file
//! contents. The daemon decides what a row says (`k2_daemon::agent_activity`)
//! and writes rows here in batches ([`insert`]), never on a request.
//!
//! Kept for [`KEEP_DAYS`] days and at most [`MAX_PER_WORKSPACE`] rows per
//! workspace, the oldest going first ([`prune`]).

use rusqlite::{params, Connection};

/// How long a row is kept.
pub const KEEP_DAYS: i64 = 90;
/// The most rows kept for one workspace. The busiest agent measured sends
/// about 500 messages and starts about 1,100 compute jobs a day: 90 such
/// days fit, and only a runaway script reaches this.
pub const MAX_PER_WORKSPACE: i64 = 200_000;
/// The longest target, name or ref kept, in characters.
pub const MAX_NAME: usize = 120;

pub const RIGHTS_OWN: &str = "own";
pub const RIGHTS_OWNER: &str = "owner";
pub const PROOF_PASSPORT: &str = "passport";
pub const PROOF_CGROUP: &str = "cgroup";

const DAY_MS: i64 = 86_400_000;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Row {
    /// Unix milliseconds.
    pub at: i64,
    pub workspace_id: String,
    pub session_id: String,
    /// `main` | `sidecar` | `heartbeat` | `terminal` | `api` | `unknown`.
    pub session_kind: String,
    /// The sidecar's or heartbeat's name.
    pub session_name: String,
    /// The verb (`workspace set`).
    pub what: String,
    /// What it was done to, by name.
    pub target: String,
    /// Another agent the request named as the one it acts for.
    pub acted_for: String,
    /// The id of what it made (a message, a job, a card).
    pub reference: String,
    /// [`RIGHTS_OWN`] | [`RIGHTS_OWNER`].
    pub rights: String,
    /// [`PROOF_PASSPORT`] | [`PROOF_CGROUP`].
    pub proof: String,
    pub server: String,
    /// A switch's new value, `true` | `false`, when the change set one on/off
    /// setting; else empty. Never any other value.
    pub value: String,
    /// The row's id once stored (0 before).
    pub id: i64,
}

const COLS: &str = "at, workspace_id, session_id, session_kind, session_name, what, target, acted_for, ref, rights, proof, server, value";

/// Add rows in one transaction.
pub fn insert(conn: &Connection, rows: &[Row]) -> rusqlite::Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    {
        let mut st = tx.prepare_cached(&format!(
            "INSERT INTO agent_activity ({COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)"
        ))?;
        for r in rows {
            st.execute(params![
                r.at,
                r.workspace_id,
                r.session_id,
                r.session_kind,
                r.session_name,
                r.what,
                r.target,
                r.acted_for,
                r.reference,
                r.rights,
                r.proof,
                r.server,
                r.value
            ])?;
        }
    }
    tx.commit()
}

/// A row as [`list`] and [`changes_by_ref`] select it ([`COLS`], then `id`).
fn row_of(r: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    Ok(Row {
        at: r.get(0)?,
        workspace_id: r.get(1)?,
        session_id: r.get(2)?,
        session_kind: r.get(3)?,
        session_name: r.get(4)?,
        what: r.get(5)?,
        target: r.get(6)?,
        acted_for: r.get(7)?,
        reference: r.get(8)?,
        rights: r.get(9)?,
        proof: r.get(10)?,
        server: r.get(11)?,
        value: r.get(12)?,
        id: r.get(13)?,
    })
}

/// When this server began keeping the list (Unix ms), or `None` when that
/// isn't known.
pub fn started_at(conn: &Connection) -> rusqlite::Result<Option<i64>> {
    use rusqlite::OptionalExtension;
    conn.query_row("SELECT at FROM agent_activity_started WHERE id = 1", [], |r| r.get(0)).optional()
}

/// Rows newest first: one agent's, or every agent's with `None`; from
/// `since_ms` on, and before `before_ms` (not at it).
pub fn list(conn: &Connection, workspace_id: Option<&str>, since_ms: Option<i64>, before_ms: Option<i64>, limit: usize) -> rusqlite::Result<Vec<Row>> {
    let mut st = conn.prepare(&format!(
        "SELECT {COLS}, id FROM agent_activity WHERE {} AND at >= ?2 AND at < ?4 ORDER BY at DESC, id DESC LIMIT ?3",
        if workspace_id.is_some() { "workspace_id = ?1" } else { "?1 IS NULL" }
    ))?;
    let rows = st.query_map(params![workspace_id, since_ms.unwrap_or(i64::MIN), limit as i64, before_ms.unwrap_or(i64::MAX)], row_of)?;
    rows.collect()
}

/// Whether any row is older than [`KEEP_DAYS`]: a read, so a prune that has
/// nothing to do never takes the write lock.
pub fn has_old(conn: &Connection, now_ms: i64) -> rusqlite::Result<bool> {
    conn.query_row("SELECT EXISTS (SELECT 1 FROM agent_activity WHERE at < ?1)", params![now_ms - KEEP_DAYS * DAY_MS], |r| r.get(0))
}

/// Remove at most `batch` rows older than [`KEEP_DAYS`], the oldest first.
/// How many went: fewer than `batch` means none are left.
pub fn prune_old(conn: &Connection, now_ms: i64, batch: usize) -> rusqlite::Result<usize> {
    conn.execute(
        "DELETE FROM agent_activity WHERE id IN (SELECT id FROM agent_activity WHERE at < ?1 ORDER BY at LIMIT ?2)",
        params![now_ms - KEEP_DAYS * DAY_MS, batch as i64],
    )
}

/// How many rows a workspace has (its index).
pub fn count(conn: &Connection, workspace_id: &str) -> rusqlite::Result<i64> {
    conn.query_row("SELECT COUNT(*) FROM agent_activity WHERE workspace_id = ?1", params![workspace_id], |r| r.get(0))
}

/// Remove at most `batch` of a workspace's rows beyond its newest `cap`, the
/// oldest first. How many went.
pub fn prune_over(conn: &Connection, workspace_id: &str, cap: i64, batch: usize) -> rusqlite::Result<usize> {
    conn.execute(
        "DELETE FROM agent_activity WHERE id IN (SELECT id FROM agent_activity WHERE workspace_id = ?1 \
         ORDER BY at, id LIMIT max(0, min(?3, (SELECT COUNT(*) FROM agent_activity WHERE workspace_id = ?1) - ?2)))",
        params![workspace_id, cap, batch as i64],
    )
}

/// [`changes_by_ref`]'s query.
fn by_ref_sql() -> String {
    format!("SELECT {COLS}, id FROM agent_activity WHERE ref = ?1 AND ref != '' AND workspace_id = ?2 LIMIT 1")
}

/// The change row that made each of these (workspace, ref) pairs, where one
/// did: a list shows the thing with its change.
pub fn changes_by_ref(conn: &Connection, refs: &[(String, String)]) -> rusqlite::Result<Vec<Row>> {
    // `ref != ''` lets SQLite use the index on ref (it leaves out empty refs).
    let mut st = conn.prepare_cached(&by_ref_sql())?;
    let mut found = Vec::new();
    for (ws, r) in refs {
        if r.is_empty() {
            continue;
        }
        let mut rows = st.query_map(params![r, ws], row_of)?;
        if let Some(row) = rows.next() {
            found.push(row?);
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let conn = Connection::open_in_memory().expect("db");
        crate::db::run_migrations(&conn).expect("migrations");
        conn
    }

    fn row(ws: &str, at: i64, what: &str) -> Row {
        Row { at, workspace_id: ws.into(), what: what.into(), rights: RIGHTS_OWN.into(), proof: PROOF_PASSPORT.into(), ..Row::default() }
    }

    #[test]
    fn rows_come_back_newest_first_per_agent_and_for_all() {
        let c = db();
        insert(&c, &[row("a", 10, "one"), row("b", 20, "two"), row("a", 30, "three")]).expect("insert");
        let what = |v: Vec<Row>| v.into_iter().map(|r| r.what).collect::<Vec<_>>();
        assert_eq!(what(list(&c, Some("a"), None, None, 10).expect("list")), ["three", "one"]);
        assert_eq!(what(list(&c, None, None, None, 10).expect("list")), ["three", "two", "one"]);
        assert_eq!(what(list(&c, None, Some(20), None, 10).expect("list")), ["three", "two"], "since is included");
        assert_eq!(what(list(&c, None, None, None, 1).expect("list")), ["three"]);
        assert_eq!(what(list(&c, None, None, Some(30), 10).expect("list")), ["two", "one"], "before is left out");
        assert_eq!(what(list(&c, Some("a"), Some(10), Some(30), 10).expect("list")), ["one"], "a window");
    }

    #[test]
    fn the_list_knows_when_it_began() {
        let c = db();
        let first = started_at(&c).expect("read").expect("written when the table was made");
        assert!(first > 1_700_000_000_000, "milliseconds: {first}");
        crate::db::run_migrations(&c).expect("again");
        assert_eq!(started_at(&c).expect("read"), Some(first), "never written again");
        c.execute("DELETE FROM agent_activity_started", []).expect("delete");
        assert_eq!(started_at(&c).expect("read"), None, "unknown");
    }

    #[test]
    fn a_row_keeps_every_field() {
        let c = db();
        let r = Row {
            at: 5,
            workspace_id: "w".into(),
            session_id: "s".into(),
            session_kind: "sidecar".into(),
            session_name: "reviewer".into(),
            what: "done".into(),
            target: "t".into(),
            acted_for: "other".into(),
            reference: "m_1".into(),
            rights: RIGHTS_OWNER.into(),
            proof: PROOF_CGROUP.into(),
            server: "alice.k2.dev".into(),
            value: "false".into(),
            id: 0,
        };
        insert(&c, std::slice::from_ref(&r)).expect("insert");
        let got = list(&c, Some("w"), None, None, 10).expect("list");
        assert!(got[0].id > 0, "its id once stored");
        assert_eq!(got, [Row { id: got[0].id, ..r }]);
    }

    #[test]
    fn pruning_drops_the_old_and_the_oldest_over_the_cap_in_batches() {
        let c = db();
        let now = 1_000 * DAY_MS;
        let old = now - KEEP_DAYS * DAY_MS;
        let mut rows: Vec<Row> = (0..5).map(|i| row("a", old - 1 - i, &format!("too old {i}"))).collect();
        rows.push(row("a", old, "last day"));
        rows.extend((0..5).map(|i| row("b", now - i, &format!("b{i}"))));
        insert(&c, &rows).expect("insert");
        assert!(has_old(&c, now).expect("probe"));
        assert_eq!((prune_old(&c, now, 2).expect("batch"), prune_old(&c, now, 2).expect("batch"), prune_old(&c, now, 2).expect("batch")), (2, 2, 1));
        assert!(!has_old(&c, now).expect("probe"), "none left");
        assert_eq!(list(&c, Some("a"), None, None, 10).expect("list").len(), 1);
        assert_eq!(count(&c, "b").expect("count"), 5);
        assert_eq!((prune_over(&c, "b", 3, 1).expect("batch"), prune_over(&c, "b", 3, 5).expect("batch"), prune_over(&c, "b", 3, 5).expect("batch")), (1, 1, 0));
        let b: Vec<String> = list(&c, Some("b"), None, None, 10).expect("list").into_iter().map(|r| r.what).collect();
        assert_eq!(b, ["b0", "b1", "b2"], "the newest stay");
    }

    /// The lookup uses the index on ref, never a scan of the table.
    #[test]
    fn a_ref_is_found_by_its_index() {
        let c = db();
        let plan: Vec<String> = c
            .prepare(&format!("EXPLAIN QUERY PLAN {}", by_ref_sql()))
            .expect("plan")
            .query_map(params!["m_1", "a"], |r| r.get::<_, String>(3))
            .expect("rows")
            .collect::<rusqlite::Result<_>>()
            .expect("plan");
        assert!(plan.iter().any(|l| l.contains("agent_activity_by_ref")), "{plan:?}");
    }

    #[test]
    fn a_ref_tells_what_a_change_made() {
        let c = db();
        insert(&c, &[Row { reference: "m_1".into(), ..row("a", 10, "msg") }]).expect("insert");
        let refs = [("a".to_string(), "m_1".to_string()), ("b".to_string(), "m_1".to_string()), ("a".to_string(), "m_2".to_string()), ("a".to_string(), String::new())];
        let found: Vec<(String, String)> = changes_by_ref(&c, &refs).expect("read").into_iter().map(|r| (r.workspace_id, r.reference)).collect();
        assert_eq!(found, [("a".to_string(), "m_1".to_string())]);
    }

    #[test]
    fn update_day_starts_with_no_rows_and_moves_nothing() {
        let c = Connection::open_in_memory().expect("db");
        crate::db::run_migrations_through(&c, Some("0360_model_profiles")).expect("an older database");
        c.execute("INSERT INTO projects (id, name, path) VALUES ('p', 'old', '/tmp/old')", []).expect("project");
        crate::db::schema::log_activity(&c, "p", Some("old"), "task.done", Some("old"), None, None, Some("x"));
        crate::db::run_migrations(&c).expect("upgrade");
        assert_eq!(list(&c, None, None, None, 10).expect("list"), [], "nothing older is written into it");
        let feed: i64 = c.query_row("SELECT COUNT(*) FROM activity_feed", [], |r| r.get(0)).expect("feed");
        assert_eq!(feed, 1, "the old feed stays where it is");
    }

    /// The numbers the change is judged by: `cargo test -p k2-core --release
    /// agent_activity::tests::measure -- --ignored --nocapture`.
    #[test]
    #[ignore = "a measurement, run by hand"]
    fn measure_size_and_speed() {
        let dir = std::env::temp_dir().join(format!("agent-activity-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("m.db");
        let c = Connection::open(&path).expect("db");
        c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;").expect("pragmas");
        crate::db::run_migrations(&c).expect("migrations");
        let size = || -> i64 {
            c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").expect("checkpoint");
            std::fs::metadata(&path).expect("size").len() as i64
        };
        let before = size();
        let n = 100_000i64;
        let rows: Vec<Row> = (0..n)
            .map(|i| Row {
                at: 1_797_000_000_000 + i,
                workspace_id: format!("0f3c2d1e-aaaa-4bbb-8ccc-{:012}", i % 20),
                session_id: format!("7f3c2d1e-aaaa-4bbb-8ccc-{:012}", i % 60),
                session_kind: "sidecar".into(),
                session_name: "reviewer".into(),
                what: "workspace set".into(),
                target: "default_model".into(),
                reference: "m_0123456789abcdef".into(),
                rights: RIGHTS_OWN.into(),
                proof: PROOF_CGROUP.into(),
                server: "alice.k2.dev".into(),
                ..Row::default()
            })
            .collect();
        let t = std::time::Instant::now();
        for chunk in rows.chunks(10) {
            insert(&c, chunk).expect("insert");
        }
        let write = t.elapsed();
        let bytes = (size() - before) / n;
        let t = std::time::Instant::now();
        let got = list(&c, Some(&rows[0].workspace_id), None, None, 50).expect("list").len();
        let read = t.elapsed();
        let t = std::time::Instant::now();
        let all = list(&c, None, None, None, 50).expect("list").len();
        let read_all = t.elapsed();
        let t = std::time::Instant::now();
        let mut gone = 0;
        for k in 0..20 {
            let ws = format!("0f3c2d1e-aaaa-4bbb-8ccc-{:012}", k);
            loop {
                let batch = prune_over(&c, &ws, 2_500, 5_000).expect("prune");
                gone += batch;
                if batch < 5_000 {
                    break;
                }
            }
        }
        println!(
            "MEASURE bytes/row={bytes} write/row={:?} (batches of 10) list50={read:?} ({got}) all50={read_all:?} ({all}) prune {gone} rows={:?}",
            write / n as u32,
            t.elapsed()
        );
        drop(c);
        std::fs::remove_dir_all(&dir).expect("clean up");
        assert_eq!((got, all, gone), (50, 50, 50_000));
    }
}

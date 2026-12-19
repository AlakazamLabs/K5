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
    let rows = st.query_map(params![workspace_id, since_ms.unwrap_or(i64::MIN), limit as i64, before_ms.unwrap_or(i64::MAX)], |r| {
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
    })?;
    rows.collect()
}

/// Remove rows older than [`KEEP_DAYS`] and, per workspace, all but the
/// newest [`MAX_PER_WORKSPACE`]. How many went.
pub fn prune(conn: &Connection, now_ms: i64) -> rusqlite::Result<usize> {
    prune_to(conn, now_ms, MAX_PER_WORKSPACE)
}

fn prune_to(conn: &Connection, now_ms: i64, cap: i64) -> rusqlite::Result<usize> {
    let tx = conn.unchecked_transaction()?;
    let mut gone = tx.execute("DELETE FROM agent_activity WHERE at < ?1", params![now_ms - KEEP_DAYS * DAY_MS])?;
    let over: Vec<String> = {
        let mut st = tx.prepare("SELECT workspace_id FROM agent_activity GROUP BY workspace_id HAVING COUNT(*) > ?1")?;
        let ids = st.query_map(params![cap], |r| r.get(0))?;
        ids.collect::<rusqlite::Result<_>>()?
    };
    for ws in over {
        gone += tx.execute(
            "DELETE FROM agent_activity WHERE id IN (SELECT id FROM agent_activity WHERE workspace_id = ?1 \
             ORDER BY at DESC, id DESC LIMIT -1 OFFSET ?2)",
            params![ws, cap],
        )?;
    }
    tx.commit()?;
    Ok(gone)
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
    fn pruning_drops_the_old_and_the_oldest_over_the_cap() {
        let c = db();
        let now = 1_000 * DAY_MS;
        let mut rows = vec![row("a", now - KEEP_DAYS * DAY_MS - 1, "too old"), row("a", now - KEEP_DAYS * DAY_MS, "last day")];
        rows.extend((0..5).map(|i| row("b", now - i, &format!("b{i}"))));
        insert(&c, &rows).expect("insert");
        assert_eq!(prune_to(&c, now, 3).expect("prune"), 3);
        assert_eq!(list(&c, Some("a"), None, None, 10).expect("list").len(), 1);
        let b: Vec<String> = list(&c, Some("b"), None, None, 10).expect("list").into_iter().map(|r| r.what).collect();
        assert_eq!(b, ["b0", "b1", "b2"], "the newest stay");
        assert_eq!(prune_to(&c, now, 3).expect("again"), 0);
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
        let gone = prune_to(&c, 1_797_000_000_000 + n, 2_500).expect("prune");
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

//! The upgrade audit (§8; S8b).
//!
//! A stored `on` can sit masked while its provider isn't supported: the
//! server's switch (a hand-edited settings file) or, once the workspace
//! rule allows it, a workspace's override. It takes effect with no one
//! touching it the day a build makes that provider supported. So at boot,
//! for each provider that is supported now and was never announced, this
//! writes one `pane-switch` audit line per stored `on` that now applies
//! (the server's, and each workspace whose override is `on`), then adds the
//! provider to the announced set.
//!
//! **The marker is keyed by what is supported, not by the build**: a file
//! in the K2 home holding the providers already announced, one per line
//! (the house pattern is a stored marker per one-time pass). So it fires
//! when the gate commit makes Grok supported, and again for agy, Codex and
//! Claude with no new code. With the gates closed nothing is supported and
//! nothing is written. If the database isn't ready, the pass is skipped and
//! the marker left as it was. The lines are written before the marker, so
//! a crash between them repeats a line at the next boot, never loses one.

use std::collections::BTreeSet;
use std::path::Path;

use super::toggle::{supported_with, Gates, PROVIDERS};

/// The marker's file name under the K2 home.
pub const MARKER_FILE: &str = "pane-announced";

/// At boot, under the choke point's gates ([`super::launch::gates`]).
/// Returns how many audit lines were written.
pub fn run_at_boot() -> usize {
    run_at_boot_on(crate::db::try_shared())
}

/// [`run_at_boot`] on `db`, the store the boot hands it: the daemon runs
/// it after `ready` on a blocking thread, never on the boot path.
pub fn run_at_boot_on(db: Option<std::sync::Arc<crate::db::DbLock>>) -> usize {
    let Some(db) = db else {
        crate::log_debug!("[pane] upgrade audit skipped: the database isn't ready");
        return 0;
    };
    // The lock is held only for the one read, never over the settings
    // file, the audit file or the marker.
    let read = || workspaces_on(&db.lock());
    match run_with(&crate::paths::k2_home(), read, super::launch::gates(), cfg!(unix)) {
        Ok(n) => n,
        Err(e) => {
            crate::log_debug!("[pane] upgrade audit skipped: {e}");
            0
        }
    }
}

/// The pass under `gates`, with the marker in `home`; `workspaces` reads
/// the workspaces whose override is on. Nothing is written when they can't
/// be read. The lines are written before the marker: a crash between them
/// writes a line again at the next boot, never loses one.
pub fn run_with(
    home: &Path,
    workspaces: impl FnOnce() -> rusqlite::Result<Vec<String>>,
    gates: Gates,
    unix: bool,
) -> Result<usize, String> {
    let marker = home.join(MARKER_FILE);
    let mut announced = read_marker(&marker);
    let newly: Vec<&'static str> = PROVIDERS
        .iter()
        .map(|p| p.id)
        .filter(|id| supported_with(gates, id, unix) && !announced.contains(*id))
        .collect();
    if newly.is_empty() {
        return Ok(0);
    }
    let workspaces = workspaces().map_err(|e| format!("the workspace overrides: {e}"))?;
    let server = crate::app_settings::load().use_agent_pane;
    let mut lines = Vec::new();
    for id in &newly {
        if server.get(*id).copied().unwrap_or(false) {
            lines.push(format!("upgrade:provider:{id}:on takes effect ({id} is supported now)"));
        }
        for ws in &workspaces {
            lines.push(format!("upgrade:workspace:{ws}:on takes effect for {id} ({id} is supported now)"));
        }
        announced.insert((*id).to_string());
    }
    // The lines first, then the marker: a line is never lost.
    for outcome in &lines {
        // The daemon itself acts: it is named by the brand's CLI name.
        let ev = crate::auth_audit::AuditEvent::new("pane-switch", crate::brand::CLI_NAME, outcome.clone(), "boot", "-", "daemon");
        crate::auth_audit::record(&ev);
    }
    write_marker(&marker, &announced).map_err(|e| format!("the marker {}: {e}", marker.display()))?;
    crate::log_debug!("[pane] upgrade audit: {} provider(s) newly supported ({}), {} line(s)", newly.len(), newly.join(", "), lines.len());
    Ok(lines.len())
}

/// The workspaces whose override is `on`, by id.
fn workspaces_on(conn: &rusqlite::Connection) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare("SELECT id FROM projects WHERE use_agent_pane = 'on' ORDER BY id")?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    rows.collect()
}

/// The providers already announced (a missing or unreadable file: none).
fn read_marker(path: &Path) -> BTreeSet<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

fn write_marker(path: &Path, set: &BTreeSet<String>) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut text = set.iter().cloned().collect::<Vec<_>>().join("\n");
    text.push('\n');
    crate::fs_atomic::atomic_write(path, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUILT: Gates = Gates { rewrite_built: true, first_prompt_taken: false, resume_taken: false };
    /// The gates as S8b leaves them (`Gates::CURRENT` until the gate commit).
    const CLOSED: Gates = Gates { rewrite_built: false, first_prompt_taken: false, resume_taken: false };

    fn insert_project(on: bool) -> String {
        let db = crate::db::shared();
        let conn = db.lock();
        let id = uuid::Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO projects (id, name, path, use_agent_pane) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![id, "announce", format!("/tmp/k2-pane-announce-{id}"), if on { "on" } else { "" }],
        )
        .expect("insert project");
        id
    }

    fn pane_lines() -> Vec<serde_json::Value> {
        crate::auth_audit::read_all()
            .unwrap_or_default()
            .into_iter()
            .filter(|v| v["event"] == "pane-switch")
            .collect()
    }

    #[test]
    fn with_the_gate_closed_nothing_is_supported_and_nothing_is_written() {
        let home = crate::test_env::TempHome::new();
        let _db = crate::db::scoped_for_test();
        std::fs::write(crate::app_settings::settings_file(), r#"{"useAgentPane": {"grok": true}}"#).expect("settings");
        let _ws = insert_project(true);
        let db = crate::db::shared();
        let n = run_with(home.path(), || workspaces_on(&db.lock()), CLOSED, true).expect("runs");
        assert_eq!(n, 0);
        assert!(pane_lines().is_empty());
        assert!(!home.path().join(MARKER_FILE).exists(), "nothing announced, nothing marked");
    }

    /// The gate opening for Grok: one line for the server's stored on, one
    /// per workspace whose override is on; then never again for Grok.
    #[test]
    fn a_provider_newly_supported_announces_each_stored_on_once() {
        let home = crate::test_env::TempHome::new();
        let _db = crate::db::scoped_for_test();
        std::fs::write(crate::app_settings::settings_file(), r#"{"useAgentPane": {"grok": true}}"#).expect("settings");
        let a = insert_project(true);
        let b = insert_project(true);
        let _off = insert_project(false);
        let db = crate::db::shared();
        let n = run_with(home.path(), || workspaces_on(&db.lock()), BUILT, true).expect("runs");
        assert_eq!(n, 3, "the server's on and two workspaces'");
        let lines = pane_lines();
        let outcomes: Vec<String> = lines.iter().map(|v| v["outcome"].as_str().unwrap_or("").to_string()).collect();
        assert!(outcomes.iter().any(|o| o.starts_with("upgrade:provider:grok:on")), "{outcomes:?}");
        for ws in [&a, &b] {
            assert!(outcomes.iter().any(|o| o.starts_with(&format!("upgrade:workspace:{ws}:on")) && o.contains("for grok")), "{outcomes:?}");
        }
        assert!(lines.iter().all(|v| v["user"] == crate::brand::CLI_NAME), "{lines:?}");
        assert_eq!(std::fs::read_to_string(home.path().join(MARKER_FILE)).unwrap(), "grok\n");
        // The next boot: Grok was announced.
        assert_eq!(run_with(home.path(), || workspaces_on(&db.lock()), BUILT, true).expect("runs"), 0);
        assert_eq!(pane_lines().len(), 3);
        // Not Unix: nothing is supported.
        let other = crate::test_env::unique_temp_path("announce-other");
        assert_eq!(run_with(&other, || workspaces_on(&db.lock()), BUILT, false).expect("runs"), 0);
    }

    /// The lines come before the marker: a marker that can't be written
    /// fails the pass after its lines are in the audit log, so the next boot
    /// repeats them rather than losing them.
    #[test]
    fn the_lines_are_written_before_the_marker() {
        let home = crate::test_env::TempHome::new();
        let _db = crate::db::scoped_for_test();
        std::fs::write(crate::app_settings::settings_file(), r#"{"useAgentPane": {"grok": true}}"#).expect("settings");
        let not_a_dir = home.path().join("a-file");
        std::fs::write(&not_a_dir, "x").unwrap();
        let db = crate::db::shared();
        let e = run_with(&not_a_dir, || workspaces_on(&db.lock()), BUILT, true).expect_err("no marker can be written");
        assert!(e.contains("marker"), "{e}");
        assert_eq!(pane_lines().len(), 1, "the line is in the log");
        let failed = run_with(home.path(), || Err(rusqlite::Error::InvalidQuery), BUILT, true).expect_err("unreadable");
        assert!(failed.contains("workspace overrides"), "{failed}");
        assert_eq!(pane_lines().len(), 1, "nothing written when the overrides can't be read");
        assert!(!home.path().join(MARKER_FILE).exists());
    }

    /// A provider supported with nothing stored on is still marked, so a
    /// later `on` set through the switch is audited by the switch, not here.
    #[test]
    fn a_provider_with_nothing_stored_is_marked_with_no_line() {
        let home = crate::test_env::TempHome::new();
        let _db = crate::db::scoped_for_test();
        let db = crate::db::shared();
        assert_eq!(run_with(home.path(), || workspaces_on(&db.lock()), BUILT, true).expect("runs"), 0);
        assert_eq!(std::fs::read_to_string(home.path().join(MARKER_FILE)).unwrap(), "grok\n");
        assert!(pane_lines().is_empty());
    }
}

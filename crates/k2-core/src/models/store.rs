//! Where model profiles are kept (migration 0360): `model_profiles`, one
//! row per revision, and the preset and tab columns that name one.
//!
//! A draft may change. A submitted revision never does (a trigger holds
//! that): a change is a new revision, so what a person approved is what
//! runs, and a session keeps the revision it started with. Importing,
//! copying or shipping a profile never carries an approval: a new row is
//! always a draft.

use rusqlite::{params, Connection, OptionalExtension};

use super::profile::{self, Checked, Problem};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Draft,
    Waiting,
    Approved,
    Retired,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Draft => "draft",
            State::Waiting => "waiting",
            State::Approved => "approved",
            State::Retired => "retired",
        }
    }

    fn parse(s: &str) -> Option<State> {
        [State::Draft, State::Waiting, State::Approved, State::Retired].into_iter().find(|x| x.as_str() == s)
    }
}

/// Who wrote a profile, and where it came from.
#[derive(Debug, Clone, Copy)]
pub struct Author<'a> {
    /// `owner`, `login:<user>` or `agent:<workspace id>`.
    pub by: &'a str,
    /// `shipped`, `file`, `person` or `agent`.
    pub origin: &'a str,
    /// The workspace whose agent drafts it.
    pub workspace_id: Option<&'a str>,
}

/// One stored revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub id: String,
    pub revision: i64,
    pub state: State,
    /// The exact file.
    pub text: String,
    pub runs_hash: String,
    pub origin: String,
    pub created_by: String,
    pub workspace_id: Option<String>,
    pub approved_by: Option<String>,
    pub approved_at: Option<i64>,
    /// What the last test proved, as JSON.
    pub tested: Option<String>,
}

#[derive(Debug)]
pub enum StoreError {
    /// The file is refused: every problem in it.
    Problems(Vec<Problem>),
    NotFound,
    /// The revision isn't in the state the step needs: the one it is in.
    State(State),
    Db(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::Problems(p) => {
                for (i, p) in p.iter().enumerate() {
                    if i > 0 {
                        f.write_str("; ")?;
                    }
                    if p.at.is_empty() {
                        f.write_str(&p.what)?;
                    } else {
                        write!(f, "{} {}", p.at, p.what)?;
                    }
                }
                Ok(())
            }
            StoreError::NotFound => f.write_str("no such model profile"),
            StoreError::State(s) => write!(f, "this revision is {}", s.as_str()),
            StoreError::Db(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::Db(e.to_string())
    }
}

const COLUMNS: &str = "id, revision, state, profile_json, runs_hash, origin, created_by, workspace_id, approved_by, approved_at, tested";

fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Stored> {
    let state: String = r.get(2)?;
    Ok(Stored {
        id: r.get(0)?,
        revision: r.get(1)?,
        state: State::parse(&state).ok_or_else(|| rusqlite::Error::InvalidColumnType(2, state, rusqlite::types::Type::Text))?,
        text: r.get(3)?,
        runs_hash: r.get(4)?,
        origin: r.get(5)?,
        created_by: r.get(6)?,
        workspace_id: r.get(7)?,
        approved_by: r.get(8)?,
        approved_at: r.get(9)?,
        tested: r.get(10)?,
    })
}

pub fn get(conn: &Connection, id: &str, revision: i64) -> Result<Option<Stored>, StoreError> {
    Ok(conn
        .query_row(&format!("SELECT {COLUMNS} FROM model_profiles WHERE id = ?1 AND revision = ?2"), params![id, revision], from_row)
        .optional()?)
}

/// The newest revision, whatever its state.
pub fn newest(conn: &Connection, id: &str) -> Result<Option<Stored>, StoreError> {
    Ok(conn
        .query_row(&format!("SELECT {COLUMNS} FROM model_profiles WHERE id = ?1 ORDER BY revision DESC LIMIT 1"), params![id], from_row)
        .optional()?)
}

/// The newest revision of every model, by id.
pub fn all(conn: &Connection) -> Result<Vec<Stored>, StoreError> {
    let mut st = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM model_profiles p WHERE revision = (SELECT MAX(revision) FROM model_profiles WHERE id = p.id) ORDER BY id"
    ))?;
    let rows = st.query_map([], from_row)?.collect::<rusqlite::Result<Vec<Stored>>>()?;
    Ok(rows)
}

/// The revision in use.
pub fn approved(conn: &Connection, id: &str) -> Result<Option<Stored>, StoreError> {
    Ok(conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM model_profiles WHERE id = ?1 AND state = 'approved' ORDER BY revision DESC LIMIT 1"),
            params![id],
            from_row,
        )
        .optional()?)
}

/// Check `text` and keep it as a draft of the model it names: the newest
/// revision while that is still a draft, else a new one. The stored file is
/// `text` exactly.
pub fn save_draft(conn: &Connection, text: &str, author: Author<'_>) -> Result<(i64, Checked), StoreError> {
    let checked = profile::parse(text).map_err(StoreError::Problems)?;
    // A new draft never approves its own tool calls from its environment
    // (stored revisions keep running; a start that may not skip approvals
    // refuses them instead).
    let approving: Vec<profile::Problem> = checked
        .profile
        .launch
        .env
        .iter()
        .filter_map(|(k, v)| profile::approves_by_itself(k, v).map(|why| (k, why)))
        .map(|(k, why)| profile::Problem { at: format!("launch.env.{k}"), what: format!("{why}; put it in launch.skipApprovalsEnv, which only a start that may skip approvals gets") })
        .collect();
    if !approving.is_empty() {
        return Err(StoreError::Problems(approving));
    }
    let id = checked.profile.id.as_str();
    let revision = match newest(conn, id)? {
        Some(s) if s.state == State::Draft => {
            conn.execute(
                "UPDATE model_profiles SET profile_json = ?3, runs_hash = ?4, origin = ?5, created_by = ?6, workspace_id = ?7, \
                     created_at = unixepoch(), tested = NULL, tested_at = NULL \
                 WHERE id = ?1 AND revision = ?2",
                params![id, s.revision, text, checked.runs_hash, author.origin, author.by, author.workspace_id],
            )?;
            s.revision
        }
        other => {
            let revision = other.map_or(1, |s| s.revision + 1);
            conn.execute(
                "INSERT INTO model_profiles (id, revision, state, profile_json, runs_hash, origin, created_by, workspace_id) \
                 VALUES (?1, ?2, 'draft', ?3, ?4, ?5, ?6, ?7)",
                params![id, revision, text, checked.runs_hash, author.origin, author.by, author.workspace_id],
            )?;
            revision
        }
    };
    Ok((revision, checked))
}

/// A draft is sent for approval: its file is fixed from here on.
pub fn submit(conn: &Connection, id: &str, revision: i64) -> Result<(), StoreError> {
    step(conn, id, revision, &[State::Draft], State::Waiting, None)
}

/// A submitted revision nobody allowed (denied, expired, withdrawn) is a
/// draft again.
pub fn reopen(conn: &Connection, id: &str, revision: i64) -> Result<(), StoreError> {
    step(conn, id, revision, &[State::Waiting], State::Draft, None)
}

/// Take a draft away. Any other revision stays: a session may run it.
pub fn drop_draft(conn: &Connection, id: &str, revision: i64) -> Result<(), StoreError> {
    let now = get(conn, id, revision)?.ok_or(StoreError::NotFound)?;
    match conn.execute("DELETE FROM model_profiles WHERE id = ?1 AND revision = ?2 AND state = 'draft'", params![id, revision])? {
        0 => Err(StoreError::State(now.state)),
        _ => Ok(()),
    }
}

/// The model was taken off the server: no revision is in use. A session
/// that runs one keeps it.
pub fn retire(conn: &Connection, id: &str) -> Result<(), StoreError> {
    conn.execute("UPDATE model_profiles SET state = 'retired' WHERE id = ?1 AND state = 'approved'", params![id])?;
    Ok(())
}

/// What a test of exactly this file proved (JSON, [`super::engine::Tested`]).
/// `runs_hash`: what the test ran; a draft edited since keeps no result.
pub fn set_tested(conn: &Connection, id: &str, revision: i64, runs_hash: &str, tested: &str) -> Result<bool, StoreError> {
    let changed = conn.execute(
        "UPDATE model_profiles SET tested = ?4, tested_at = unixepoch() WHERE id = ?1 AND revision = ?2 AND runs_hash = ?3",
        params![id, revision, runs_hash, tested],
    )?;
    Ok(changed > 0)
}

/// What an approval changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Put {
    pub name: String,
    /// The model was there before (its command is now the profile's).
    pub existed: bool,
}

/// A person's yes, whole or not at all: the revision is approved, the model
/// is on the list (made when it isn't there) and runs by it. Never a
/// built-in. A model that was turned off stays off.
pub fn put(conn: &Connection, id: &str, revision: i64, by: &str) -> Result<Put, StoreError> {
    let stored = get(conn, id, revision)?.ok_or(StoreError::NotFound)?;
    let p = profile::parse(&stored.text).map_err(StoreError::Problems)?.profile;
    let tx = conn.unchecked_transaction()?;
    approve(&tx, id, revision, by)?;
    let row: Option<i64> = tx.query_row("SELECT is_built_in FROM agent_presets WHERE id = ?1", params![id], |r| r.get(0)).optional()?;
    match row {
        Some(0) => {
            tx.execute("UPDATE agent_presets SET label = ?2, icon = COALESCE(?3, icon) WHERE id = ?1", params![id, p.name, p.icon])?;
        }
        Some(_) => return Err(StoreError::Db(format!("{id} is a model this server ships; give yours another id"))),
        None => {
            let last: i64 = tx.query_row("SELECT COALESCE(MAX(sort_order), -1) + 1 FROM agent_presets", [], |r| r.get(0))?;
            crate::db::schema::AgentPreset::create(&tx, id, &p.name, &command_line(&p.command_words()), p.icon.as_deref(), 1, last, 0)?;
        }
    }
    use_for_preset(&tx, id, id, revision)?;
    tx.commit()?;
    Ok(Put { name: p.name, existed: row.is_some() })
}

/// A person approved this revision (`by`: the audit name). The one in use
/// before it is retired; sessions running it keep it.
pub fn approve(conn: &Connection, id: &str, revision: i64, by: &str) -> Result<(), StoreError> {
    step(conn, id, revision, &[State::Draft, State::Waiting], State::Approved, Some(by))?;
    conn.execute("UPDATE model_profiles SET state = 'retired' WHERE id = ?1 AND state = 'approved' AND revision <> ?2", params![id, revision])?;
    Ok(())
}

fn step(conn: &Connection, id: &str, revision: i64, from: &[State], to: State, by: Option<&str>) -> Result<(), StoreError> {
    let now = get(conn, id, revision)?.ok_or(StoreError::NotFound)?;
    if !from.contains(&now.state) {
        return Err(StoreError::State(now.state));
    }
    let changed = conn.execute(
        "UPDATE model_profiles SET state = ?3, approved_by = COALESCE(?4, approved_by), \
             approved_at = CASE WHEN ?4 IS NULL THEN approved_at ELSE unixepoch() END \
         WHERE id = ?1 AND revision = ?2 AND state = ?5",
        params![id, revision, to.as_str(), by, now.state.as_str()],
    )?;
    if changed == 0 {
        return Err(StoreError::State(now.state));
    }
    Ok(())
}

/// Make the custom preset `preset_id` run by an approved revision: its
/// command line and its declared skip-approval flags become the profile's,
/// so every list and every older client shows what really runs. The
/// preset's own ready rule, message keys and environment stay a person's
/// choice on this server, over the profile's.
pub fn use_for_preset(conn: &Connection, preset_id: &str, id: &str, revision: i64) -> Result<(), StoreError> {
    let stored = get(conn, id, revision)?.ok_or(StoreError::NotFound)?;
    if stored.state != State::Approved {
        return Err(StoreError::State(stored.state));
    }
    let profile = profile::parse(&stored.text).map_err(StoreError::Problems)?.profile;
    let skip = serde_json::to_string(&profile.launch.skip_approvals).map_err(|e| StoreError::Db(e.to_string()))?;
    let changed = conn.execute(
        "UPDATE agent_presets SET command = ?2, danger_flags = ?3, profile_id = ?4, profile_revision = ?5 WHERE id = ?1 AND is_built_in = 0",
        params![preset_id, command_line(&profile.command_words()), skip, id, revision],
    )?;
    if changed == 0 {
        return Err(StoreError::NotFound);
    }
    Ok(())
}

/// A command line `agent_resolve::parse_command_string` reads back into the
/// same words. The profile's checks refuse a word with both quotes in it.
pub fn command_line(words: &[String]) -> String {
    words
        .iter()
        .map(|w| {
            if w.contains('"') {
                format!("'{w}'")
            } else if w.contains([' ', '\'']) {
                format!("\"{w}\"")
            } else {
                w.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// What an extra tab was started from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabModel {
    pub preset_id: String,
    pub profile_revision: Option<i64>,
    /// It takes messages: it has a Thread and an address.
    pub agent: bool,
}

/// Record what the tab `pane_group_id` runs now (`None`: no preset).
pub fn stamp_tab(conn: &Connection, project_id: &str, pane_group_id: &str, model: Option<&TabModel>) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE workspace_tab_sessions SET preset_id = ?3, profile_revision = ?4, custom_agent = ?5 WHERE project_id = ?1 AND pane_group_id = ?2",
        params![
            project_id,
            pane_group_id,
            model.map(|m| m.preset_id.as_str()),
            model.and_then(|m| m.profile_revision),
            model.is_some_and(|m| m.agent)
        ],
    )?;
    Ok(())
}

/// What the tab `agent_name` (`tab-…`) ran when it last started.
pub fn tab(conn: &Connection, project_id: &str, agent_name: &str) -> Result<Option<TabModel>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT preset_id, profile_revision, custom_agent FROM workspace_tab_sessions \
             WHERE project_id = ?1 AND agent_name = ?2 AND preset_id IS NOT NULL",
            params![project_id, agent_name],
            |r| Ok(TabModel { preset_id: r.get(0)?, profile_revision: r.get(1)?, agent: r.get(2)? }),
        )
        .optional()?)
}

/// Every tab that runs a custom model which takes messages.
pub fn agent_tabs(conn: &Connection) -> Result<Vec<String>, StoreError> {
    let mut st = conn.prepare("SELECT agent_name FROM workspace_tab_sessions WHERE custom_agent = 1")?;
    let names = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    Ok(names)
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;

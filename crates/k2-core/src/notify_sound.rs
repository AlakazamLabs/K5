//! Each person's own desktop sounds (migration 0365, 0.47.7). Daemon-owned,
//! so a person's choice follows them to every computer they sign in from.
//!
//! **Person key:** the same one as the phone pushes
//! ([`crate::notify_prefs`]). The owner at the computer itself (the owner
//! token, no login) is [`crate::notify_prefs::OWNER`], and so is every login
//! the owner linked as theirs.
//!
//! **Does an agent make a sound for me?** My own choice for that agent, else
//! my choice for every agent on this server (`all`), else the shared default:
//! the server's switch (`completionSoundEnabled`) and the workspace's
//! (`projects.completion_sound_enabled`, 0101), both on. A person with no row
//! here hears exactly what they heard before this existed.
//!
//! Choosing `all` drops the person's choices per agent: "all" means all, and
//! what they change afterwards is the exception.
//!
//! What plays (`tone`, `volume`) and what for (`when`) are per person and
//! server; unset, they follow the server's shared sound and "when done".

use std::collections::HashMap;

use rusqlite::{params, Connection, OptionalExtension};

use crate::app_settings::{completion_sound_volume_from, AppSettings, COMPLETION_SOUNDS};
use crate::notify_prefs::DEFAULT_PRINCIPAL;

/// What makes a sound for a person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// An agent finished (what everyone had before 0.47.7).
    Done,
    /// Only when an agent needs me.
    NeedsYou,
    /// Both.
    Both,
}

impl When {
    pub const DEFAULT: Self = Self::Done;

    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::NeedsYou => "needs_you",
            Self::Both => "both",
        }
    }

    pub fn from_wire(s: &str) -> Option<Self> {
        [Self::Done, Self::NeedsYou, Self::Both].into_iter().find(|w| w.as_wire() == s)
    }
}

/// Where an agent's effective sound came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The person's choice for this agent.
    User,
    /// The person's choice for every agent on this server.
    All,
    /// Nothing chosen: the shared default.
    Default,
}

impl Source {
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::All => "all",
            Self::Default => "default",
        }
    }
}

/// The server's shared sound settings: what an unset choice follows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shared {
    pub on: bool,
    pub tone: String,
    pub volume: u8,
}

impl Shared {
    pub fn of(s: &AppSettings) -> Self {
        Self { on: s.completion_sound_enabled, tone: s.completion_sound.clone(), volume: s.completion_sound_volume }
    }
}

/// One person's choices. `None` anywhere: not chosen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SoundPrefs {
    pub all: Option<bool>,
    pub when: Option<When>,
    pub tone: Option<String>,
    pub volume: Option<u8>,
    pub agents: HashMap<String, bool>,
}

impl SoundPrefs {
    /// Does this agent make a sound for the person, and whose choice that is.
    /// `workspace_on` is the workspace's shared switch.
    pub fn effective(&self, project_id: &str, shared: &Shared, workspace_on: bool) -> (bool, Source) {
        if let Some(on) = self.agents.get(project_id) {
            return (*on, Source::User);
        }
        match self.all {
            Some(on) => (on, Source::All),
            None => (shared.on && workspace_on, Source::Default),
        }
    }
}

/// A change to a person's choices for the whole server. Outer `None`: not
/// sent; inner `None`: back to not chosen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerChange {
    pub all: Option<Option<bool>>,
    pub when: Option<Option<When>>,
    pub tone: Option<Option<String>>,
    pub volume: Option<Option<u8>>,
}

impl ServerChange {
    /// Read `{all?, when?, tone?, volume?}`; a key with a bad value, an
    /// unknown key or nothing at all is refused, and nothing is written.
    pub fn parse(v: &serde_json::Value) -> Result<Self, String> {
        let o = v.as_object().ok_or("sound must be an object")?;
        let mut c = Self::default();
        for (key, v) in o {
            let unset = v.is_null();
            match key.as_str() {
                "all" => {
                    c.all = Some(if unset { None } else { Some(v.as_bool().ok_or("sound.all must be true, false or null")?) })
                }
                "when" => {
                    let w = v.as_str().and_then(When::from_wire);
                    if !unset && w.is_none() {
                        return Err("sound.when must be done, needs_you, both or null".into());
                    }
                    c.when = Some(w);
                }
                "tone" => {
                    let t = v.as_str().filter(|t| COMPLETION_SOUNDS.contains(t));
                    if !unset && t.is_none() {
                        return Err(format!("sound.tone must be one of {} or null", COMPLETION_SOUNDS.join("|")));
                    }
                    c.tone = Some(t.map(str::to_string));
                }
                "volume" => {
                    let n = completion_sound_volume_from(v);
                    if !unset && n.is_none() {
                        return Err("sound.volume must be a number 0-100 or null".into());
                    }
                    c.volume = Some(n);
                }
                other => return Err(format!("unknown sound setting '{other}'")),
            }
        }
        if c == Self::default() {
            return Err("sound needs all, when, tone or volume".into());
        }
        Ok(c)
    }
}

/// True when migration 0365 has run (the `notify-sound-v1` feature gate).
pub fn tables_exist(conn: &Connection) -> bool {
    conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' \
         AND name IN ('notify_sound_prefs', 'notify_sound_server_prefs')",
        [],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n == 2)
    .unwrap_or(false)
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn read_err(e: rusqlite::Error) -> String {
    format!("sound prefs read: {e}")
}

fn write_err(e: rusqlite::Error) -> String {
    format!("sound prefs write: {e}")
}

/// One person's choices. A value this build doesn't know (written by a newer
/// one) reads as not chosen.
pub fn load(conn: &Connection, person: &str) -> Result<SoundPrefs, String> {
    let mut prefs = conn
        .query_row(
            "SELECT sound_all, sound_when, tone, volume FROM notify_sound_server_prefs WHERE principal = ?1",
            params![person],
            |r| {
                Ok(SoundPrefs {
                    all: r.get::<_, Option<i64>>(0)?.map(|n| n != 0),
                    when: r.get::<_, Option<String>>(1)?.as_deref().and_then(When::from_wire),
                    tone: r.get::<_, Option<String>>(2)?.filter(|t| COMPLETION_SOUNDS.contains(&t.as_str())),
                    volume: r.get::<_, Option<i64>>(3)?.map(|n| n.clamp(0, 100) as u8),
                    agents: HashMap::new(),
                })
            },
        )
        .optional()
        .map_err(read_err)?
        .unwrap_or_default();
    let mut stmt = conn.prepare("SELECT project_id, sound FROM notify_sound_prefs WHERE principal = ?1").map_err(read_err)?;
    let rows = stmt.query_map(params![person], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? != 0))).map_err(read_err)?;
    prefs.agents = rows.collect::<Result<_, _>>().map_err(read_err)?;
    Ok(prefs)
}

fn is_person(person: &str) -> Result<(), String> {
    if person == DEFAULT_PRINCIPAL || person.trim().is_empty() {
        return Err("a sound choice belongs to a person".into());
    }
    Ok(())
}

/// The person's choice for one agent; `None` drops it.
pub fn set_agent(conn: &Connection, person: &str, project_id: &str, sound: Option<bool>) -> Result<(), String> {
    is_person(person)?;
    match sound {
        Some(on) => conn.execute(
            "INSERT INTO notify_sound_prefs (principal, project_id, sound, updated_at) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(principal, project_id) DO UPDATE SET sound = excluded.sound, updated_at = excluded.updated_at",
            params![person, project_id, on as i64, now_secs()],
        ),
        None => conn.execute(
            "DELETE FROM notify_sound_prefs WHERE principal = ?1 AND project_id = ?2",
            params![person, project_id],
        ),
    }
    .map_err(write_err)?;
    Ok(())
}

/// The person's choices for the whole server. Sending `all` (a value or a
/// reset) also drops their choices per agent. Two writes: the caller runs it
/// in a transaction.
pub fn set_server(conn: &Connection, person: &str, change: &ServerChange) -> Result<(), String> {
    is_person(person)?;
    let cur = load(conn, person)?;
    let all = change.all.unwrap_or(cur.all);
    let when = change.when.unwrap_or(cur.when);
    let tone = change.tone.clone().unwrap_or(cur.tone);
    let volume = change.volume.unwrap_or(cur.volume);
    if change.all.is_some() {
        conn.execute("DELETE FROM notify_sound_prefs WHERE principal = ?1", params![person]).map_err(write_err)?;
    }
    conn.execute(
        "INSERT INTO notify_sound_server_prefs (principal, sound_all, sound_when, tone, volume, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
         ON CONFLICT(principal) DO UPDATE SET sound_all = excluded.sound_all, sound_when = excluded.sound_when, \
         tone = excluded.tone, volume = excluded.volume, updated_at = excluded.updated_at",
        params![person, all.map(|b| b as i64), when.map(When::as_wire), tone, volume.map(i64::from), now_secs()],
    )
    .map_err(write_err)?;
    Ok(())
}

/// Drop everything a removed person chose.
pub fn delete_person(conn: &Connection, person: &str) -> Result<usize, String> {
    let a = conn.execute("DELETE FROM notify_sound_prefs WHERE principal = ?1", params![person]).map_err(write_err)?;
    let b = conn.execute("DELETE FROM notify_sound_server_prefs WHERE principal = ?1", params![person]).map_err(write_err)?;
    Ok(a + b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ON: Shared = Shared { on: true, tone: String::new(), volume: 50 };

    fn db() -> (crate::db::TestDbGuard, String, String) {
        let g = crate::db::scoped_for_test();
        let ids = [uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string()];
        {
            let h = g.handle();
            let conn = h.lock();
            for id in &ids {
                conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?1, ?2)", params![id, format!("/tmp/ns-{id}")])
                    .expect("seed project");
            }
        }
        let [a, b] = ids;
        (g, a, b)
    }

    fn change(v: serde_json::Value) -> ServerChange {
        ServerChange::parse(&v).expect("a good change")
    }

    #[test]
    fn a_person_who_chose_nothing_follows_both_shared_switches() {
        let (g, a, _) = db();
        let h = g.handle();
        let conn = h.lock();
        assert!(tables_exist(&conn));
        let p = load(&conn, "mo").expect("load");
        assert_eq!(p, SoundPrefs::default());
        assert_eq!(p.effective(&a, &ON, true), (true, Source::Default));
        assert_eq!(p.effective(&a, &ON, false), (false, Source::Default), "the workspace's switch is off");
        let off = Shared { on: false, ..ON };
        assert_eq!(p.effective(&a, &off, true), (false, Source::Default), "the server's switch is off");
    }

    #[test]
    fn one_persons_choice_wins_for_them_and_never_reaches_another() {
        let (g, a, b) = db();
        let h = g.handle();
        let conn = h.lock();
        set_agent(&conn, "mo", &a, Some(false)).expect("mo off");
        set_agent(&conn, "gina", &a, Some(true)).expect("gina on");
        let (mo, gina) = (load(&conn, "mo").expect("mo"), load(&conn, "gina").expect("gina"));
        assert_eq!(mo.effective(&a, &ON, true), (false, Source::User));
        assert_eq!(mo.effective(&b, &ON, true), (true, Source::Default), "another agent is untouched");
        let off = Shared { on: false, ..ON };
        assert_eq!(gina.effective(&a, &off, false), (true, Source::User), "her own yes beats a shared no");
        set_agent(&conn, "mo", &a, None).expect("mo back");
        assert_eq!(load(&conn, "mo").expect("mo"), SoundPrefs::default());
    }

    #[test]
    fn all_means_all_then_an_agent_is_the_exception() {
        let (g, a, b) = db();
        let h = g.handle();
        let conn = h.lock();
        set_agent(&conn, "mo", &a, Some(true)).expect("a");
        set_agent(&conn, "gina", &a, Some(true)).expect("gina");
        set_server(&conn, "mo", &change(json!({ "all": false, "volume": 20 }))).expect("none");
        let p = load(&conn, "mo").expect("mo");
        assert_eq!(p.effective(&a, &ON, true), (false, Source::All), "the earlier choice for it is gone");
        assert_eq!(load(&conn, "gina").expect("gina").agents.len(), 1, "another person's stays");
        set_agent(&conn, "mo", &b, Some(true)).expect("b");
        // A change without `all` keeps the exceptions and everything else.
        set_server(&conn, "mo", &change(json!({ "when": "needs_you", "tone": "pop" }))).expect("when");
        let p = load(&conn, "mo").expect("mo");
        assert_eq!(p.effective(&b, &ON, true), (true, Source::User));
        assert_eq!((p.all, p.when, p.tone.as_deref(), p.volume), (Some(false), Some(When::NeedsYou), Some("pop"), Some(20)));
        // Reset: back to the shared default for every agent.
        set_server(&conn, "mo", &change(json!({ "all": null }))).expect("reset");
        let p = load(&conn, "mo").expect("mo");
        assert_eq!(p.effective(&b, &ON, false), (false, Source::Default));
        assert_eq!(p.volume, Some(20), "the volume is its own choice");
    }

    #[test]
    fn bad_changes_are_refused_by_name() {
        for (v, why) in [
            (json!({ "all": 1 }), "sound.all"),
            (json!({ "when": "always" }), "sound.when"),
            (json!({ "tone": "gong" }), "sound.tone"),
            (json!({ "volume": "loud" }), "sound.volume"),
            (json!({ "loudness": 3 }), "loudness"),
            (json!({}), "needs all"),
            (json!(true), "object"),
        ] {
            let e = ServerChange::parse(&v).expect_err("refused");
            assert!(e.contains(why), "{v}: {e}");
        }
        assert_eq!(change(json!({ "volume": 140 })).volume, Some(Some(100)), "clamped as the shared volume is");
    }

    #[test]
    fn nobody_is_not_a_person_and_a_removed_person_leaves_nothing() {
        let (g, a, _) = db();
        let h = g.handle();
        let conn = h.lock();
        for who in ["*", " "] {
            set_agent(&conn, who, &a, Some(true)).expect_err("not a person");
            set_server(&conn, who, &change(json!({ "all": true }))).expect_err("not a person");
        }
        set_agent(&conn, "gina", &a, Some(false)).expect("row");
        set_server(&conn, "gina", &change(json!({ "tone": "ding" }))).expect("server row");
        crate::notify_prefs::cleanup_removed_user(&conn, "Gina").expect("cleanup");
        assert_eq!(load(&conn, "gina").expect("gina"), SoundPrefs::default());
        // A removed agent takes the choices about it along.
        set_agent(&conn, "mo", &a, Some(false)).expect("row");
        conn.execute("DELETE FROM projects WHERE id = ?1", params![a]).expect("remove the agent");
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM notify_sound_prefs", [], |r| r.get(0)).expect("count");
        assert_eq!(n, 0);
    }

    /// A database without 0365's tables: a removed person's other rows and
    /// their phones still go.
    #[test]
    fn a_missing_table_never_stops_the_rest_of_a_removal() {
        let (g, a, _) = db();
        let h = g.handle();
        let conn = h.lock();
        conn.execute_batch("DROP TABLE notify_sound_prefs; DROP TABLE notify_sound_server_prefs;").expect("before 0365");
        crate::notify_prefs::set_workspace(&conn, "gina", &a, Some(false), "gina").expect("a push row");
        crate::push_devices::upsert_device("ns-dev-gina", "apns", "ns-tok-gina", "gina").expect("device");
        crate::notify_prefs::cleanup_removed_user(&conn, "gina").expect("the removal goes through");
        for (table, column) in [("notify_workspace_prefs", "principal"), ("push_devices", "username")] {
            let n: i64 = conn.query_row(&format!("SELECT COUNT(*) FROM {table} WHERE {column} = 'gina'"), [], |r| r.get(0)).expect("count");
            assert_eq!(n, 0, "{table}");
        }
    }

    /// Upgrading writes nothing: every shared switch keeps its value and no
    /// person gets a choice they didn't make. Safe to run twice.
    #[test]
    fn the_migration_chooses_nothing_for_anyone() {
        let conn = Connection::open_in_memory().expect("db");
        crate::db::run_migrations_through(&conn, Some("0360_model_profiles")).expect("an older database");
        conn.execute("INSERT INTO projects (id, name, path, completion_sound_enabled) VALUES ('q', 'q', '/tmp/q', 0)", []).expect("a quiet one");
        crate::db::run_migrations(&conn).expect("upgrade");
        let on: i64 = conn.query_row("SELECT completion_sound_enabled FROM projects WHERE id = 'q'", [], |r| r.get(0)).expect("kept");
        assert_eq!(on, 0);
        let p = load(&conn, "owner").expect("load");
        assert_eq!(p.effective("q", &ON, on != 0), (false, Source::Default));
        conn.execute("DELETE FROM _migrations WHERE name = '0365_notify_sound_prefs'", []).expect("forget it ran");
        crate::db::run_migrations(&conn).expect("a second run changes nothing");
        assert_eq!(load(&conn, "owner").expect("load"), SoundPrefs::default());
    }
}

//! One App's Supabase-compatible layer settings (`app_compat`, migration
//! 0326): what `k2 app compat on|set` wrote, read live by the doors
//! (lane C: [`for_app`]) and by the identity code here.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use k2_core::brand::CLI_NAME;

/// Supabase's defaults (§7.1): 1,000 rows a response, 8 s a statement for
/// `authenticated`, 3 s for `anon`, none for `service_role`, 10 MiB bodies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Limits {
    pub max_rows: u32,
    pub authenticated_timeout_ms: u32,
    pub anon_timeout_ms: u32,
    pub service_timeout_ms: Option<u32>,
    pub max_body_bytes: u64,
    /// The most one answer of the data and storage doors may hold, in MiB
    /// (`max-answer`): a longer one is refused (413). An older row reads as
    /// the default.
    pub max_answer_mib: u32,
    /// `k2 app compat set <app> admin-password as-given`: a password the
    /// server key sets (`auth.admin.createUser` / `updateUserById`) is
    /// usable as set, as on Supabase. Off (the default): the person must
    /// change it before they sign in with it. Kept in the `limits` JSON so
    /// it needs no migration (an older row reads as off).
    pub admin_password_as_given: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_rows: 1000,
            authenticated_timeout_ms: 8000,
            anon_timeout_ms: 3000,
            service_timeout_ms: None,
            max_body_bytes: 10 * 1024 * 1024,
            max_answer_mib: (crate::sql::reply_limit::DOOR_MOST >> 20) as u32,
            admin_password_as_given: false,
        }
    }
}

impl Limits {
    /// [`Limits::max_answer_mib`] in bytes, within the ceiling.
    pub fn answer_most(&self) -> usize {
        (self.max_answer_mib as usize).clamp(1, crate::sql::reply_limit::DOOR_CEILING >> 20) << 20
    }
}

/// What `sub` is on a third-party token's requests (§6.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SubMode {
    /// (a) the issuer's own id (the cut-over setting).
    #[default]
    Token,
    /// (b) the App user's id; the issuer's id moves to `<issuer_key>_uid`.
    User,
}

/// A valid third-party token whose email is no user of the App (§6.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum UnknownEmail {
    /// 403 `not_a_user` (the default).
    #[default]
    Refuse,
    /// Supabase's behaviour: `authenticated` with the token's own claims.
    Authenticated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DoorConfig {
    pub app_id: String,
    /// The database the doors bind to (never the workspace's oldest).
    pub database: String,
    pub database_id: String,
    /// The door's login, `<db>_authenticator`.
    pub authenticator: String,
    /// Its password's ref in the db secret store.
    pub authenticator_secret_ref: String,
    pub anon: bool,
    pub service_key_public: bool,
    pub origins: Vec<String>,
    pub schemas: Vec<String>,
    pub limits: Limits,
    pub sub_mode: SubMode,
    pub unknown_email: UnknownEmail,
    /// `session-bearer-public`: Supabase's own model for server code
    /// outside K2 (@supabase/ssr on another host). On the public host a
    /// session answer's JSON carries the tokens (as well as the cookies) and
    /// a web session's pass is taken as a bearer. Off by default: then the
    /// token never reaches page script (R4). Kept in the `limits` column's
    /// JSON (`sessionBearerPublic`), beside the door's other tunables.
    /// Not available in this release: read through [`bearer_public`],
    /// which keeps it off.
    #[serde(default)]
    pub session_bearer_public: bool,
}

/// The key `session_bearer_public` is kept under in the `limits` JSON.
const SESSION_BEARER_PUBLIC_KEY: &str = "sessionBearerPublic";

/// The `limits` column's text: the limits and the switches kept with them.
fn limits_text(cfg: &DoorConfig) -> String {
    let mut v = serde_json::to_value(&cfg.limits).unwrap_or_else(|_| serde_json::json!({}));
    if let Some(o) = v.as_object_mut() {
        o.insert(SESSION_BEARER_PUBLIC_KEY.into(), serde_json::Value::Bool(cfg.session_bearer_public));
    }
    v.to_string()
}

/// `session-bearer-public` is not available in this release: it is
/// forced off and `k2 app compat set` refuses it. The token it would hand
/// out needs to be its own (short-lived, bound to the compat doors,
/// rotated) and the switch the owner's in person before it comes back.
pub(crate) const SESSION_BEARER_PUBLIC_AVAILABLE: bool = false;

/// The switch as the doors read it: off while it isn't available, whatever
/// a stored row or a built config says.
pub(crate) fn bearer_public(cfg_value: bool) -> bool {
    SESSION_BEARER_PUBLIC_AVAILABLE && cfg_value
}

/// The stored switch, read as off while it isn't available (a row written
/// with it on behaves as off, and the next write stores it off).
fn session_bearer_public_of(limits: &str) -> bool {
    bearer_public(serde_json::from_str::<serde_json::Value>(limits).ok().and_then(|v| v.get(SESSION_BEARER_PUBLIC_KEY).and_then(serde_json::Value::as_bool)).unwrap_or(false))
}

impl DoorConfig {
    /// The door login's password, from the db secret store.
    pub fn authenticator_password(&self) -> Result<String, String> {
        use crate::sql::secrets::SecretStore as _;
        crate::sql::secrets::FileSecretStore::default()
            .resolve(&self.authenticator_secret_ref)?
            .ok_or_else(|| format!("the door login's password for {} is missing from the vault ({CLI_NAME} app compat on {} again)", self.app_id, self.app_id))
    }
}

/// The row as stored, with what the doors don't need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stored {
    pub config: DoorConfig,
    pub claims_key_ref: String,
    pub users_synced_at: Option<i64>,
    pub created_by: String,
    pub created_at: i64,
}

const COLS: &str = "app_id, database_name, database_id, authenticator_role, authenticator_secret_ref, anon, service_key_public, origins, \
                    schemas, limits, sub_mode, unknown_email, claims_key_ref, users_synced_at, created_by, created_at";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Stored> {
    let list = |s: String| serde_json::from_str::<Vec<String>>(&s).unwrap_or_default();
    let limits: String = r.get(9)?;
    Ok(Stored {
        config: DoorConfig {
            app_id: r.get(0)?,
            database: r.get(1)?,
            database_id: r.get(2)?,
            authenticator: r.get(3)?,
            authenticator_secret_ref: r.get(4)?,
            anon: r.get::<_, i64>(5)? != 0,
            service_key_public: r.get::<_, i64>(6)? != 0,
            origins: list(r.get(7)?),
            schemas: list(r.get(8)?),
            limits: serde_json::from_str(&limits).unwrap_or_default(),
            sub_mode: if r.get::<_, String>(10)? == "user" { SubMode::User } else { SubMode::Token },
            unknown_email: if r.get::<_, String>(11)? == "authenticated" { UnknownEmail::Authenticated } else { UnknownEmail::Refuse },
            session_bearer_public: session_bearer_public_of(&limits),
        },
        claims_key_ref: r.get(12)?,
        users_synced_at: r.get(13)?,
        created_by: r.get(14)?,
        created_at: r.get(15)?,
    })
}

pub(crate) fn load_in(c: &Connection, app_id: &str) -> Result<Option<Stored>, String> {
    c.query_row(&format!("SELECT {COLS} FROM app_compat WHERE app_id = ?1"), params![app_id], row)
        .optional()
        .map_err(|e| format!("app_compat: {e}"))
}

pub(crate) fn load(app_id: &str) -> Result<Option<Stored>, String> {
    let h = k2_core::db::shared();
    let c = h.lock();
    load_in(&c, app_id)
}

/// Every App with the layer on.
pub(crate) fn all() -> Result<Vec<Stored>, String> {
    let h = k2_core::db::shared();
    let c = h.lock();
    let mut st = c.prepare(&format!("SELECT {COLS} FROM app_compat ORDER BY app_id")).map_err(|e| format!("app_compat: {e}"))?;
    let rows = st.query_map([], row).map_err(|e| format!("app_compat: {e}"))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| format!("app_compat: {e}"))
}

/// The Apps with the layer on for database `db`.
pub(crate) fn for_database(db: &str) -> Result<Vec<Stored>, String> {
    Ok(all()?.into_iter().filter(|s| s.config.database == db).collect())
}

/// Lane C's read: the App's door settings, live. `None`: the layer is off
/// for the App (or its row can't be read; logged).
pub fn for_app(app_id: &str) -> Option<DoorConfig> {
    match load(app_id) {
        Ok(s) => s.map(|s| s.config),
        Err(e) => {
            k2_core::log_debug!("[compat] {app_id}: {e}");
            None
        }
    }
}

pub(crate) fn upsert(s: &Stored, now: i64) -> Result<(), String> {
    in_one(|c| upsert_in(c, s, now))
}

fn upsert_in(c: &Connection, s: &Stored, now: i64) -> rusqlite::Result<()> {
    let cfg = &s.config;
    let json = |v: &Vec<String>| serde_json::to_string(v).unwrap_or_else(|_| "[]".into());
    c.execute(
        "INSERT INTO app_compat (app_id, database_id, database_name, authenticator_role, authenticator_secret_ref, claims_key_ref, \
           anon, service_key_public, origins, schemas, limits, sub_mode, unknown_email, users_synced_at, created_by, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?16) \
         ON CONFLICT(app_id) DO UPDATE SET database_id = excluded.database_id, database_name = excluded.database_name, \
           authenticator_role = excluded.authenticator_role, authenticator_secret_ref = excluded.authenticator_secret_ref, \
           claims_key_ref = excluded.claims_key_ref, anon = excluded.anon, service_key_public = excluded.service_key_public, \
           origins = excluded.origins, schemas = excluded.schemas, limits = excluded.limits, sub_mode = excluded.sub_mode, \
           unknown_email = excluded.unknown_email, users_synced_at = excluded.users_synced_at, updated_at = ?16",
        params![
            cfg.app_id,
            cfg.database_id,
            cfg.database,
            cfg.authenticator,
            cfg.authenticator_secret_ref,
            s.claims_key_ref,
            cfg.anon as i64,
            cfg.service_key_public as i64,
            json(&cfg.origins),
            json(&cfg.schemas),
            limits_text(cfg),
            match cfg.sub_mode {
                SubMode::Token => "token",
                SubMode::User => "user",
            },
            match cfg.unknown_email {
                UnknownEmail::Refuse => "refuse",
                UnknownEmail::Authenticated => "authenticated",
            },
            s.users_synced_at,
            s.created_by,
            now,
        ],
    )
    .map(|_| ())
}

pub(crate) fn mark_synced(app_id: &str, now: i64) -> Result<(), String> {
    let h = k2_core::db::shared();
    let c = h.lock();
    c.execute("UPDATE app_compat SET users_synced_at = ?2 WHERE app_id = ?1", params![app_id, now]).map_err(|e| format!("app_compat: {e}"))?;
    Ok(())
}

/// Remove the App's settings and issuers for good, switched on or kept
/// (`off --forget`, an uninstalled App). Whether there were any.
pub(crate) fn remove(app_id: &str) -> Result<bool, String> {
    in_one(|c| {
        c.execute("DELETE FROM app_identity_issuers WHERE app_id = ?1", params![app_id])?;
        Ok(c.execute("DELETE FROM app_compat WHERE app_id = ?1", params![app_id])? + c.execute("DELETE FROM app_compat_kept WHERE app_id = ?1", params![app_id])? > 0)
    })
}

/// One transaction on the main database.
fn in_one<T>(f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T, String> {
    let h = k2_core::db::shared();
    let c = h.lock();
    let tx = c.unchecked_transaction().map_err(|e| format!("app_compat: {e}"))?;
    let out = f(&tx).map_err(|e| format!("app_compat: {e}"))?;
    tx.commit().map_err(|e| format!("app_compat: {e}"))?;
    Ok(out)
}

// ── switched off, settings kept (migration 0371) ─────────────────────

/// One trusted issuer as kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct KeptIssuer {
    pub key: String,
    pub issuer: String,
    pub audience: String,
    pub jwks: String,
    pub by: String,
    pub at: i64,
}

/// What `off` kept, or what the last `on` left off. Nothing but `on`,
/// `off`, `set` and `status` reads it: no door, no issuer check and no sync
/// may.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Kept {
    pub stored: Stored,
    pub issuers: Vec<KeptIssuer>,
    pub at: i64,
    pub by: String,
}

/// The settings that let more callers reach the App's data on its public
/// host (`routes::PERSON_ONLY_SETTINGS`, and the issuers). What needs a
/// person present to be opened needs one to come back.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Reach {
    pub anon: bool,
    pub service_key_public: bool,
    pub unknown_email: bool,
    pub origins: Vec<String>,
    pub issuers: Vec<KeptIssuer>,
}

impl Reach {
    /// What is kept and isn't in force beside `live` (the App's settings and
    /// its issuers: one is the same by its key or by its URL).
    pub fn kept_off(k: &Kept, live: Option<(&DoorConfig, &[super::issuers::Issuer])>) -> Reach {
        let c = &k.stored.config;
        let on = |f: fn(&DoorConfig) -> bool| f(c) && !live.is_some_and(|(l, _)| f(l));
        Reach {
            anon: on(|c| c.anon),
            service_key_public: on(|c| c.service_key_public),
            unknown_email: on(|c| c.unknown_email == UnknownEmail::Authenticated),
            origins: c.origins.iter().filter(|o| !live.is_some_and(|(l, _)| l.origins.contains(o))).cloned().collect(),
            issuers: k.issuers.iter().filter(|i| !live.is_some_and(|(_, l)| l.iter().any(|l| l.key == i.key || l.issuer == i.issuer))).cloned().collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.words().is_empty()
    }

    /// The three that open one database's tables, apart from the App's own
    /// origins and issuers.
    pub fn of_the_database(&self) -> Reach {
        Reach { origins: Vec::new(), issuers: Vec::new(), ..self.clone() }
    }

    pub fn of_the_app(&self) -> Reach {
        Reach { origins: self.origins.clone(), issuers: self.issuers.clone(), ..Reach::default() }
    }

    /// Each, as `set` spells it.
    pub fn words(&self) -> Vec<String> {
        let mut w = Vec::new();
        for (on, what) in [(self.anon, "anon on"), (self.service_key_public, "service-key-public on"), (self.unknown_email, "unknown-email authenticated")] {
            if on {
                w.push(what.to_string());
            }
        }
        if !self.origins.is_empty() {
            w.push(format!("origins {}", self.origins.join(",")));
        }
        if !self.issuers.is_empty() {
            w.push(format!("issuers {}", self.issuers.iter().map(|i| i.key.as_str()).collect::<Vec<_>>().join(",")));
        }
        w
    }

    /// Put these on in `c` (the issuers have a table of their own).
    pub fn open(&self, c: &mut DoorConfig) {
        c.anon |= self.anon;
        c.service_key_public |= self.service_key_public;
        if self.unknown_email {
            c.unknown_email = UnknownEmail::Authenticated;
        }
        for o in &self.origins {
            if !c.origins.contains(o) {
                c.origins.push(o.clone());
            }
        }
    }
}

/// `c` with none of [`Reach`].
pub(crate) fn closed(c: &DoorConfig) -> DoorConfig {
    DoorConfig { anon: false, service_key_public: false, unknown_email: UnknownEmail::Refuse, origins: Vec::new(), ..c.clone() }
}

fn kept_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Kept> {
    let raw: String = r.get(16)?;
    let issuers = serde_json::from_str(&raw).map_err(|e| rusqlite::Error::FromSqlConversionFailure(16, rusqlite::types::Type::Text, Box::new(e)))?;
    Ok(Kept { stored: row(r)?, issuers, at: r.get(17)?, by: r.get(18)? })
}

/// Make the kept row hold exactly `reach` of the settings [`Reach`] names.
fn set_kept_reach(c: &Connection, app_id: &str, reach: &Reach) -> rusqlite::Result<()> {
    let json = |v: serde_json::Result<String>| v.map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)));
    c.execute(
        "UPDATE app_compat_kept SET anon = ?2, service_key_public = ?3, unknown_email = ?4, origins = ?5, issuers = ?6 WHERE app_id = ?1",
        params![
            app_id,
            reach.anon as i64,
            reach.service_key_public as i64,
            if reach.unknown_email { "authenticated" } else { "refuse" },
            json(serde_json::to_string(&reach.origins))?,
            json(serde_json::to_string(&reach.issuers))?,
        ],
    )
    .map(|_| ())
}

fn all_kept() -> Result<Vec<Kept>, String> {
    let h = k2_core::db::shared();
    let c = h.lock();
    let mut st = c
        .prepare(&format!("SELECT {COLS}, issuers, kept_at, kept_by FROM app_compat_kept ORDER BY app_id"))
        .map_err(|e| format!("app_compat_kept: {e}"))?;
    let rows = st.query_map([], kept_row).map_err(|e| format!("app_compat_kept: {e}"))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| format!("app_compat_kept: {e}"))
}

/// The App's kept settings, if its layer was switched off.
pub(crate) fn kept(app_id: &str) -> Result<Option<Kept>, String> {
    Ok(all_kept()?.into_iter().find(|k| k.stored.config.app_id == app_id))
}

/// Every App with the layer, on or switched off.
pub(crate) fn with_layer() -> Result<Vec<Stored>, String> {
    let mut a = all()?;
    a.extend(all_kept()?.into_iter().map(|k| k.stored));
    Ok(a)
}

/// The Apps whose layer is switched off, kept on database `db`.
pub(crate) fn kept_for_database(db: &str) -> Result<Vec<Stored>, String> {
    let live: Vec<String> = all()?.into_iter().map(|s| s.config.app_id).collect();
    Ok(all_kept()?.into_iter().map(|k| k.stored).filter(|s| s.config.database == db && !live.contains(&s.config.app_id)).collect())
}

/// What is kept for an App beside its live settings, not in force: the
/// kept row, and what of it.
pub(crate) fn kept_off(live: &DoorConfig) -> Result<Option<(Kept, Reach)>, String> {
    let issuers = super::issuers::list(&live.app_id)?;
    Ok(kept(&live.app_id)?.map(|k| {
        let r = Reach::kept_off(&k, Some((live, &issuers)));
        (k, r)
    }).filter(|(_, r)| !r.is_empty()))
}

/// `off`: the App's settings and issuers leave the live tables for the kept
/// one, in one step. What the last `on` left off stays kept beside them,
/// except what opened another database.
pub(crate) fn keep(app_id: &str, by: &str, now: i64) -> Result<(), String> {
    const ROW: &str = "app_id, database_id, database_name, authenticator_role, authenticator_secret_ref, claims_key_ref, anon, service_key_public, \
                       origins, schemas, limits, sub_mode, unknown_email, users_synced_at, created_by, created_at, updated_at";
    let before = kept(app_id)?;
    in_one(|c| {
        let mut issuers: Vec<KeptIssuer> = c
            .prepare("SELECT issuer_key, issuer, audience, jwks_url, created_by, created_at FROM app_identity_issuers WHERE app_id = ?1 ORDER BY issuer_key")?
            .query_map(params![app_id], |r| Ok(KeptIssuer { key: r.get(0)?, issuer: r.get(1)?, audience: r.get(2)?, jwks: r.get(3)?, by: r.get(4)?, at: r.get(5)? }))?
            .collect::<Result<_, _>>()?;
        c.execute("DELETE FROM app_compat_kept WHERE app_id = ?1", params![app_id])?;
        let n = c.execute(
            &format!("INSERT INTO app_compat_kept ({ROW}, kept_at, kept_by) SELECT {ROW}, ?2, ?3 FROM app_compat WHERE app_id = ?1"),
            params![app_id, now, by],
        )?;
        if n != 1 {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        let mut cfg = c.query_row(&format!("SELECT {COLS} FROM app_compat WHERE app_id = ?1"), params![app_id], row)?.config;
        if let Some(k) = &before {
            let left = Reach::kept_off(k, None);
            let left = if k.stored.config.database_id == cfg.database_id { left } else { left.of_the_app() };
            left.open(&mut cfg);
            issuers.extend(left.issuers.into_iter().filter(|i| !issuers.iter().any(|l| l.key == i.key || l.issuer == i.issuer)).collect::<Vec<_>>());
        }
        let reach = Reach {
            anon: cfg.anon,
            service_key_public: cfg.service_key_public,
            unknown_email: cfg.unknown_email == UnknownEmail::Authenticated,
            origins: cfg.origins,
            issuers,
        };
        set_kept_reach(c, app_id, &reach)?;
        c.execute("DELETE FROM app_identity_issuers WHERE app_id = ?1", params![app_id])?;
        c.execute("DELETE FROM app_compat WHERE app_id = ?1", params![app_id])?;
        Ok(())
    })
}

/// `on` beside a kept row: `s` goes live and `issuers` with it, and only
/// `left` stays kept (nothing: the row goes), in one step. Returns the
/// issuers that were added again meanwhile (the newer one stays).
pub(crate) fn bring_back(s: &Stored, issuers: &[KeptIssuer], left: &Reach, now: i64) -> Result<Vec<String>, String> {
    in_one(|c| {
        upsert_in(c, s, now)?;
        let mut newer = Vec::new();
        for i in issuers {
            let n = c.execute(
                "INSERT INTO app_identity_issuers (app_id, issuer_key, issuer, audience, jwks_url, created_by, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
                 ON CONFLICT DO NOTHING",
                params![s.config.app_id, i.key, i.issuer, i.audience, i.jwks, i.by, i.at],
            )?;
            if n == 0 {
                newer.push(i.key.clone());
            }
        }
        if left.is_empty() {
            c.execute("DELETE FROM app_compat_kept WHERE app_id = ?1", params![s.config.app_id])?;
        } else {
            set_kept_reach(c, &s.config.app_id, left)?;
        }
        Ok(newer)
    })
}

/// A setting was decided anew (`set`, `issuer add`, `issuer rm`): what was kept of it no
/// longer waits to come back. Whether anything was.
pub(crate) fn decided(app_id: &str, of: impl FnOnce(&mut Reach)) -> Result<bool, String> {
    let Some(k) = kept(app_id)? else { return Ok(false) };
    let was = Reach::kept_off(&k, None);
    let mut now = was.clone();
    of(&mut now);
    if now == was {
        return Ok(false);
    }
    let live = load(app_id)?.is_some();
    in_one(|c| match live && now.is_empty() {
        // Beside live settings the row is only there for what is left off.
        true => c.execute("DELETE FROM app_compat_kept WHERE app_id = ?1", params![app_id]).map(|_| ()),
        false => set_kept_reach(c, app_id, &now),
    })?;
    Ok(true)
}

// ── people in auth.users who are no user of the database's Apps ──────

/// One person's id as the record keeps it: nobody's id, and the same for the
/// same person.
fn seen_as(id: &str) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(id.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Is someone among `ids` whom the owner hasn't been told of for `db`?
pub(crate) fn unlisted_news(db: &str, ids: &[String]) -> Result<bool, String> {
    in_one(|c| {
        let seen: Option<String> = c.query_row("SELECT seen FROM app_compat_unlisted WHERE database_name = ?1", params![db], |r| r.get(0)).optional()?;
        let seen: std::collections::HashSet<String> = seen.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        Ok(ids.iter().any(|id| !seen.contains(&seen_as(id))))
    })
}

/// Record who is there now. `told`: the owner knows of all of them; else who
/// they know of stays as it was, and the next sync tells them.
pub(crate) fn record_unlisted(db: &str, ids: &[String], told: bool) -> Result<(), String> {
    in_one(|c| {
        if ids.is_empty() {
            return c.execute("DELETE FROM app_compat_unlisted WHERE database_name = ?1", params![db]).map(|_| ());
        }
        let seen = serde_json::Value::from(ids.iter().filter(|_| told).map(|id| seen_as(id)).collect::<Vec<_>>()).to_string();
        c.execute(
            "INSERT INTO app_compat_unlisted (database_name, people, seen, seen_at) VALUES (?1, ?2, ?3, CAST(strftime('%s', 'now') AS INTEGER)) \
             ON CONFLICT (database_name) DO UPDATE SET people = excluded.people, seen_at = excluded.seen_at, seen = CASE WHEN ?4 THEN excluded.seen ELSE seen END",
            params![db, ids.len() as i64, seen, told],
        )
        .map(|_| ())
    })
}

/// How many the last sync of `db` saw.
pub(crate) fn unlisted_people(db: &str) -> Result<usize, String> {
    let h = k2_core::db::shared();
    let c = h.lock();
    c.query_row("SELECT people FROM app_compat_unlisted WHERE database_name = ?1", params![db], |r| r.get::<_, i64>(0))
        .optional()
        .map(|n| n.unwrap_or(0) as usize)
        .map_err(|e| format!("app_compat_unlisted: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(app: &str) -> Stored {
        Stored {
            config: DoorConfig {
                app_id: app.into(),
                database: "ws_x_main".into(),
                database_id: "db-1".into(),
                authenticator: "ws_x_main_authenticator".into(),
                authenticator_secret_ref: "ref-pw".into(),
                anon: false,
                service_key_public: false,
                origins: vec![],
                schemas: vec!["public".into()],
                limits: Limits::default(),
                sub_mode: SubMode::Token,
                unknown_email: UnknownEmail::Refuse,
                session_bearer_public: false,
            },
            claims_key_ref: "ref-key".into(),
            users_synced_at: None,
            created_by: "owner".into(),
            created_at: 5,
        }
    }

    #[test]
    fn the_row_round_trips_and_off_is_none() {
        let _home = crate::test_support::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        assert_eq!(for_app("crm"), None);
        let mut s = stored("crm");
        upsert(&s, 5).unwrap();
        assert_eq!(for_app("crm"), Some(s.config.clone()));
        assert_eq!(for_app("crm").unwrap().limits.max_rows, 1000);
        s.config.anon = true;
        s.config.sub_mode = SubMode::User;
        s.config.unknown_email = UnknownEmail::Authenticated;
        s.config.origins = vec!["https://a.example".into()];
        s.config.limits.max_rows = 50;
        s.config.limits.admin_password_as_given = true;
        upsert(&s, 6).unwrap();
        let back = load("crm").unwrap().unwrap();
        assert_eq!(back.config, s.config);
        assert_eq!(back.created_at, 5, "created_at stays");
        assert_eq!(back.config.limits.max_rows, 50, "and the limits beside it");
        // A row written before the switch existed reads as off.
        assert!(!session_bearer_public_of(r#"{"maxRows":1000}"#));
        assert!(!session_bearer_public_of("not json"));
        assert_eq!(for_database("ws_x_main").unwrap().len(), 1);
        assert!(remove("crm").unwrap());
        assert_eq!(for_app("crm"), None);
    }

    fn issuer(key: &str) -> super::super::issuers::Issuer {
        super::super::issuers::Issuer { app_id: "crm".into(), key: key.into(), issuer: format!("https://{key}.example.com"), audience: "aud".into(), jwks_url: format!("https://{key}.example.com/jwks") }
    }

    /// Off empties the live tables and on fills them again, with every
    /// column as it was. An issuer trusted again meanwhile stays as it is.
    #[test]
    fn off_keeps_everything_out_of_force_and_on_brings_it_back() {
        let _home = crate::test_support::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        let mut s = stored("crm");
        s.config.anon = true;
        s.config.service_key_public = true;
        s.config.origins = vec!["https://a.example".into()];
        s.config.schemas = vec!["public".into(), "api".into()];
        s.config.sub_mode = SubMode::User;
        s.config.unknown_email = UnknownEmail::Authenticated;
        s.config.limits.max_rows = 50;
        s.users_synced_at = Some(9);
        upsert(&s, 5).unwrap();
        for k in ["phone", "web"] {
            super::super::issuers::add(&issuer(k), "login:ann", 7).unwrap();
        }
        keep("crm", "login:ann", 11).unwrap();
        assert_eq!((load("crm").unwrap(), for_app("crm")), (None, None), "off for every reader");
        assert!(all().unwrap().is_empty() && for_database("ws_x_main").unwrap().is_empty());
        assert!(super::super::issuers::list("crm").unwrap().is_empty(), "no issuer is trusted");
        let k = kept("crm").unwrap().expect("kept");
        assert_eq!((&k.stored, k.at, k.by.as_str()), (&s, 11, "login:ann"));
        assert_eq!(k.issuers.iter().map(|i| (i.key.as_str(), i.by.as_str(), i.at)).collect::<Vec<_>>(), [("phone", "login:ann", 7), ("web", "login:ann", 7)]);
        assert!(keep("crm", "owner", 12).is_err(), "nothing live to keep: what was kept stays");
        assert!(kept("crm").unwrap().is_some());

        let newer = super::super::issuers::Issuer { audience: "another".into(), ..issuer("phone") };
        super::super::issuers::add(&newer, "owner", 13).unwrap();
        assert_eq!(bring_back(&k.stored, &k.issuers, &Reach::default(), 14).unwrap(), ["phone"], "the newer one stays");
        assert_eq!(load("crm").unwrap().unwrap(), Stored { created_at: 14, ..s }, "as it was, on since now");
        let back = super::super::issuers::list("crm").unwrap();
        assert_eq!(back.iter().map(|i| (i.key.as_str(), i.audience.as_str())).collect::<Vec<_>>(), [("phone", "another"), ("web", "aud")]);
        assert_eq!(kept("crm").unwrap(), None);

        keep("crm", "owner", 15).unwrap();
        assert!(remove("crm").unwrap(), "forgetting takes what is kept too");
        assert_eq!(kept("crm").unwrap(), None);
        assert!(!remove("crm").unwrap());
    }

    /// Turned on without what opens the App: that stays kept through
    /// another off, leaves the list when it is decided anew, and what
    /// opened another database isn't carried along.
    #[test]
    fn what_on_left_off_stays_kept_until_it_is_decided() {
        let _home = crate::test_support::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        let mut s = stored("crm");
        s.config.anon = true;
        s.config.origins = vec!["https://a.example".into()];
        upsert(&s, 5).unwrap();
        super::super::issuers::add(&issuer("phone"), "owner", 7).unwrap();
        keep("crm", "owner", 8).unwrap();
        let all = Reach::kept_off(&kept("crm").unwrap().unwrap(), None);
        assert_eq!(all.words(), ["anon on", "origins https://a.example", "issuers phone"]);
        let shut = Stored { config: closed(&s.config), ..s.clone() };
        bring_back(&shut, &[], &all, 9).unwrap();
        let live = for_app("crm").unwrap();
        assert!(!live.anon && live.origins.is_empty() && super::super::issuers::list("crm").unwrap().is_empty(), "none in force");
        assert_eq!(kept_off(&live).unwrap().unwrap().1, all);
        assert!(kept_for_database("ws_x_main").unwrap().is_empty(), "the App is on, not switched off");

        keep("crm", "agent", 10).unwrap();
        assert_eq!(Reach::kept_off(&kept("crm").unwrap().unwrap(), None), all, "still all of it after another off");
        bring_back(&shut, &[], &all, 11).unwrap();
        assert!(decided("crm", |r| r.anon = false).unwrap());
        assert!(!decided("crm", |r| r.anon = false).unwrap());
        assert_eq!(kept_off(&live).unwrap().unwrap().1.words(), ["origins https://a.example", "issuers phone"]);

        let elsewhere = Stored { config: DoorConfig { database: "ws_x_two".into(), database_id: "db-2".into(), ..shut.config.clone() }, ..shut };
        bring_back(&elsewhere, &[], &all, 12).unwrap();
        keep("crm", "owner", 13).unwrap();
        let k = kept("crm").unwrap().unwrap();
        assert_eq!((k.stored.config.database.as_str(), Reach::kept_off(&k, None).words()), ("ws_x_two", vec!["origins https://a.example".to_string(), "issuers phone".to_string()]));
    }

    /// The kept table holds every column app_compat has: one added there
    /// and not here would be lost by switching the layer off and on.
    #[test]
    fn the_kept_table_has_every_column_of_the_live_one() {
        let _home = crate::test_support::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        let h = k2_core::db::shared();
        let c = h.lock();
        let cols = |t: &str| -> Vec<(String, String, i64)> {
            let mut st = c.prepare(&format!("SELECT name, type, \"notnull\" FROM pragma_table_info('{t}') ORDER BY cid")).unwrap();
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(Result::unwrap).collect()
        };
        let (live, kept) = (cols("app_compat"), cols("app_compat_kept"));
        assert_eq!(live.len(), 17, "a new column of app_compat goes to app_compat_kept and to `keep` too");
        assert_eq!(kept[..live.len()], live[..]);
    }

    #[test]
    fn the_owner_hears_of_a_set_of_people_once() {
        let _home = crate::test_support::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        let ids = |s: &str| s.chars().map(String::from).collect::<Vec<_>>();
        assert!(unlisted_news("db", &ids("abc")).unwrap(), "new");
        record_unlisted("db", &ids("abc"), false).unwrap();
        assert_eq!(unlisted_people("db").unwrap(), 3);
        assert!(unlisted_news("db", &ids("abc")).unwrap(), "the notice wasn't filed: still news");
        record_unlisted("db", &ids("abc"), true).unwrap();
        assert!(!unlisted_news("db", &ids("abc")).unwrap() && !unlisted_news("db", &ids("ab")).unwrap(), "told, and fewer of them");
        assert!(unlisted_news("db", &ids("ad")).unwrap(), "fewer, with someone new among them");
        record_unlisted("db", &ids("ad"), false).unwrap();
        assert!(!unlisted_news("db", &ids("b")).unwrap(), "whom they were told of stays told");
        record_unlisted("db", &ids("ad"), true).unwrap();
        assert_eq!((unlisted_people("db").unwrap(), unlisted_people("other").unwrap()), (2, 0));
        record_unlisted("db", &[], true).unwrap();
        assert_eq!(unlisted_people("db").unwrap(), 0);
        assert!(unlisted_news("db", &ids("ad")).unwrap(), "back again is news");
    }

    /// `session-bearer-public` is not available in this release: a row
    /// stored with it on (an earlier build of this branch) reads as off,
    /// and the doors' reading of a config built with it on is off too.
    #[test]
    fn session_bearer_public_stored_on_reads_as_off() {
        let _home = crate::test_support::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        assert!(!SESSION_BEARER_PUBLIC_AVAILABLE);
        let mut s = stored("crm");
        s.config.session_bearer_public = true;
        upsert(&s, 6).unwrap();
        let raw: String = {
            let h = k2_core::db::shared();
            let c = h.lock();
            c.query_row("SELECT limits FROM app_compat WHERE app_id = 'crm'", [], |r| r.get(0)).unwrap()
        };
        assert!(raw.contains(r#""sessionBearerPublic":true"#), "the row holds it on: {raw}");
        assert!(!load("crm").unwrap().unwrap().config.session_bearer_public, "read back as off");
        assert!(!session_bearer_public_of(r#"{"sessionBearerPublic":true}"#));
        assert!(!bearer_public(true), "a config built with it on is read as off");
        assert_eq!(for_database("ws_x_main").unwrap().len(), 1);
        assert!(remove("crm").unwrap());
        assert_eq!(for_app("crm"), None);
    }

    #[test]
    fn a_limits_row_from_before_the_password_switch_reads_as_must_change() {
        let old: Limits = serde_json::from_str(r#"{"maxRows":50,"authenticatedTimeoutMs":8000,"anonTimeoutMs":3000,"serviceTimeoutMs":null,"maxBodyBytes":10}"#).unwrap();
        assert_eq!(old.max_rows, 50);
        assert!(!old.admin_password_as_given, "an older row: the person still changes a key-set password");
        let on = Limits { admin_password_as_given: true, ..Limits::default() };
        let text = serde_json::to_string(&on).unwrap();
        assert!(text.contains(r#""adminPasswordAsGiven":true"#), "{text}");
        assert_eq!(serde_json::from_str::<Limits>(&text).unwrap(), on);
    }
}

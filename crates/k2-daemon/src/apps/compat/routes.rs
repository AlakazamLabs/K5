//! `k2 app compat …`, `k2 app identity …`, `k2 app user meta` (lane A's
//! verbs, prd-app-supabase-compat-v1 §11.3).
//!
//! People (the owner, an Admin) and the App's own workspace agent with
//! "Build and run Apps" change the settings; Members read the status. K2 is
//! a service (R6): risky settings answer with a warning, not a wall. The
//! exception is [`PERSON_ONLY_SETTINGS`] and `identity issuer add`: what
//! lets more callers reach the App's data on its public host is an Owner's
//! or an Admin's to turn on, never an agent passport's or a K2 shell tab's;
//! the agent may turn it back (or remove the issuer).

use std::collections::HashMap;

use serde_json::{json, Value as J};

use super::super::routes::{agent_ws, app_for, for_caller, json_body, need_build, need_credential, no, s, Refusal, Who, R};
use super::door_config::{self, closed, DoorConfig, Kept, Limits, Reach, Stored, SubMode, UnknownEmail};
use super::removal::{after_imports, under_way, Removal};
use super::users_sync::{self, people, Unlisted};
use crate::sql::compat_ops;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};

pub const ON: &str = "/cli/app/compat/on";
pub const OFF: &str = "/cli/app/compat/off";
pub const STATUS: &str = "/cli/app/compat/status";
pub const SET: &str = "/cli/app/compat/set";
pub const SYNC_USERS: &str = "/cli/app/compat/sync-users";
pub const ISSUER_ADD: &str = "/cli/app/identity/issuer/add";
pub const ISSUER_RM: &str = "/cli/app/identity/issuer/rm";
pub const ISSUERS: &str = "/cli/app/identity/issuers";
pub const UNLINK: &str = "/cli/app/identity/unlink";
pub const USER_META: &str = "/cli/app/user/meta";

pub const ROUTES: &[&str] = &[ON, OFF, STATUS, SET, SYNC_USERS, ISSUER_ADD, ISSUER_RM, ISSUERS, UNLINK, USER_META];
pub const POST_ROUTES: &[&str] = &[ON, OFF, SET, SYNC_USERS, ISSUER_ADD, ISSUER_RM, UNLINK, USER_META];

/// In the query of a request a permission card runs: whoever clicked isn't
/// present at it.
pub const BY_CARD: &str = "byCard";
/// The routes that take [`BY_CARD`]: each opens something, or deletes people.
pub const SAYS_BY_CARD: &[&str] = &[ON, SET, SYNC_USERS, ISSUER_ADD];

pub mod codes {
    pub const USAGE: &str = "usage";
    /// The layer is off for the App.
    pub const OFF: &str = "compat_off";
    /// The layer is on for another database: off first.
    pub const OTHER_DB: &str = "compat_other_db";
    /// Postgres or the vault refused a step.
    pub const FAILED: &str = "compat_failed";
    pub const USER_NOT_FOUND: &str = "user_not_found";
    /// auth.users holds people who are no user of the App: stopped before
    /// any change.
    pub const UNKNOWN_PEOPLE: &str = "compat_unknown_people";
    /// People are being removed from the database (`--remove-unknown`):
    /// what adds users to it or changes its layer waits.
    pub const REMOVAL_RUNNING: &str = "removal_running";
}

fn usage(h: impl Into<String>) -> super::super::routes::Refusal {
    no(codes::USAGE, 400, h)
}

fn failed(h: impl Into<String>) -> super::super::routes::Refusal {
    no(codes::FAILED, 502, h)
}

fn ops_refusal(e: crate::sql::ops::OpsError) -> super::super::routes::Refusal {
    let status = e.status().get(..3).and_then(|s| s.parse::<u16>().ok()).unwrap_or(500);
    no(e.code(), status, e.hint().to_string())
}

/// 423 while people are being removed from `db` ([`super::removal::held`]).
fn not_while_removing(db: &str) -> R<()> {
    super::removal::held(db).map_or(Ok(()), |why| Err(no(codes::REMOVAL_RUNNING, 423, why)))
}

/// [`not_while_removing`] for the App's database, its layer on or off.
fn not_while_removing_from(app_id: &str) -> R<()> {
    super::removal::held_for_app(app_id).map_err(failed)?.map_or(Ok(()), |why| Err(no(codes::REMOVAL_RUNNING, 423, why)))
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn by(who: &Who) -> String {
    super::super::routes::actor(who)
}

fn audit(app: &str, event: &str, who: &Who, payload: J) {
    let h = k2_core::db::shared();
    let c = h.lock();
    if let Err(e) = k2_core::deploy::audit::append(&c, k2_core::deploy::audit::SUBJECT_APP, app, event, &by(who), None, &payload) {
        // A lost audit row must show (never the payload).
        k2_core::log_debug!("[compat] WARN audit {app} {event}: {e}");
    }
}

pub(crate) fn handle(path: &str, who: &Who, body: &[u8], params: &HashMap<String, String>) -> R<J> {
    need_credential(who)?;
    let by_card = params.contains_key(BY_CARD);
    match path {
        ON => on(who, body, by_card),
        OFF => off(who, body),
        STATUS => status(who, params),
        SET => set(who, body, by_card),
        SYNC_USERS => sync_users(who, body, by_card),
        ISSUER_ADD => issuer_add(who, body, by_card),
        ISSUER_RM => issuer_rm(who, body),
        ISSUERS => issuers(who, params),
        UNLINK => unlink(who, body),
        USER_META => user_meta(who, body),
        _ => Err(no("not_found", 404, "no such compat route")),
    }
}

fn loaded(app_id: &str) -> R<Stored> {
    door_config::load(app_id).map_err(failed)?.ok_or_else(|| layer_off(app_id))
}

fn layer_off(app_id: &str) -> Refusal {
    no(codes::OFF, 409, format!("the Supabase-compatible layer is off for {app_id} ({CLI_NAME} app compat on {app_id} --db <db>)"))
}

/// Warnings for the App's current settings (R6: tools and warnings).
fn warnings(cfg: &DoorConfig) -> Vec<String> {
    let mut w = Vec::new();
    match compat_ops::exposure(crate::sql::routes::current_ops(), &cfg.database, &cfg.schemas) {
        Ok(x) => {
            if cfg.anon {
                w.push(format!(
                    "the anon lane is on: anyone with the publishable key reaches {} table(s) or view(s) anon can read and {} it can write",
                    x.anon_read, x.anon_write
                ));
            }
            if x.no_rls_readable > 0 {
                w.push(format!(
                    "{} table(s) that anon or authenticated can read have no row security (ALTER TABLE … ENABLE ROW LEVEL SECURITY)",
                    x.no_rls_readable
                ));
            }
        }
        Err(e) => w.push(format!("couldn't count what the standard roles reach: {}", e.hint())),
    }
    if cfg.service_key_public {
        w.push("the server key is accepted on the public host: anyone who holds it bypasses every row rule".into());
    }
    if cfg.unknown_email == UnknownEmail::Authenticated {
        w.push("a valid third-party token whose email is no App user runs as authenticated (Supabase's behaviour)".into());
    }
    if cfg.limits.admin_password_as_given {
        w.push(
            "admin-password as-given: a password the server key sets (createUser, updateUserById) works as set, so whoever holds the key or its code knows it; the person is never asked to choose their own"
                .into(),
        );
    }
    if cfg.origins.iter().any(|o| !o.starts_with("https://")) {
        w.push("an allowed origin is not https".into());
    }
    if !cfg.origins.is_empty() {
        w.push("cookies across sites need SameSite=None: a listed origin on another site makes the session cookie cross-site".into());
    }
    match door_config::unlisted_people(&cfg.database) {
        Ok(0) => {}
        Ok(n) => w.push(format!(
            "auth.users holds {} {PRODUCT_NAME} doesn't have among the App's users (left as they are; they can't sign in). Who they are, and what to do: {CLI_NAME} app compat status {} --unknown",
            people(n),
            cfg.app_id
        )),
        Err(e) => w.push(format!("couldn't read how many people in auth.users aren't users of the App: {e}")),
    }
    let others: Vec<String> = door_config::all().unwrap_or_default().into_iter().map(|s| s.config.database).collect();
    let n = compat_ops::neighbours_in_cluster(&cfg.database, &others);
    if !n.is_empty() {
        w.push(format!(
            "the standard role names are shared by every database in this cluster, and {} is also a compat database here: a moved App is best given its own cluster",
            n.join(", ")
        ));
    }
    w
}

fn view(s: &Stored) -> J {
    let c = &s.config;
    json!({
        "app": c.app_id, "database": c.database, "authenticator": c.authenticator, "anon": c.anon,
        "serviceKeyPublic": c.service_key_public, "origins": c.origins, "schemas": c.schemas, "limits": c.limits,
        "sub": c.sub_mode, "unknownEmail": c.unknown_email, "usersSyncedAt": s.users_synced_at, "since": s.created_at, "by": s.created_by,
    })
}

/// `--remove-unknown <n>`: how many people the caller expects to delete.
/// Whoever may build and run the App may, an agent too: it deletes rows in
/// its own database as it is. Never by a card: the one who clicks hasn't
/// seen who they are.
fn remove_unknown(v: &J, by_card: bool) -> R<Option<usize>> {
    match v.get("removeUnknown") {
        None | Some(J::Null) => Ok(None),
        Some(_) if by_card => Err(no(
            k2_core::deploy::codes::OWNER_ONLY,
            403,
            "deleting people from auth.users never goes by a card: whoever may build and run the App does it themselves",
        )),
        Some(n) => {
            let n = n.as_u64().map(|n| n as usize).or_else(|| n.as_str().and_then(|s| s.trim().parse().ok()));
            n.filter(|n| *n > 0).map(Some).ok_or_else(|| usage("--remove-unknown takes the number of people to delete"))
        }
    }
}

/// The people `asked` for, when the count is the one there; else the
/// refusal, before any change. `again`: the command that deletes them.
fn people_to_delete(app_id: &str, db: &str, u: &Unlisted, asked: Option<usize>, again: &str) -> R<Vec<String>> {
    let n = u.ids.len();
    if n == 0 || asked == Some(n) {
        return Ok(u.ids.clone());
    }
    let removed = match u.removed {
        0 => String::new(),
        r if r == n => format!(" (removed in {PRODUCT_NAME} meanwhile)"),
        r => format!(" ({r} of them removed in {PRODUCT_NAME} meanwhile)"),
    };
    let count = asked.map_or_else(String::new, |a| format!(", not {a}"));
    Err(no(
        codes::UNKNOWN_PEOPLE,
        409,
        format!(
            "{db}'s auth.users holds {}{count}, whom {PRODUCT_NAME} doesn't have among the users of {app_id}{removed}. Nothing was changed. See who they are: \
             {CLI_NAME} app compat status {app_id} --db {db} --unknown. Then import them, with their ids: {CLI_NAME} app user import {app_id} --file users.jsonl \
             (then --apply; {CLI_NAME} study supabase-compat, MOVING AN APP). If they should go for good, with every row that refers to them ON DELETE CASCADE: \
             {CLI_NAME} app compat {again} --remove-unknown with their number (a dump of the database is made first)",
            people(n)
        ),
    ))
}

/// People about to be deleted, with the dump that holds them.
struct Doomed {
    ids: Vec<String>,
    /// Its path in the workspace, and its size.
    dump: (String, u64),
    removal: Removal,
}

/// The people `asked` for, after a dump of the database as it is now:
/// nobody is deleted for good without one that is whole and was read back.
/// No dump, nobody deleted. None: there is nobody to delete. Not in the
/// database's turn: a big database takes a while, and others wait for the
/// turn. [`still_the_same`] then looks again in it.
fn dump_and_people(app: &k2_core::deploy::store::AppRow, db: &str, svc: Option<&str>, asked: Option<usize>, again: &str) -> R<Option<Doomed>> {
    let there = users_sync::unlisted(db, &app.owner_workspace, svc).map_err(failed)?;
    let ids = people_to_delete(&app.app_id, db, &there, asked, again)?;
    if ids.is_empty() {
        return Ok(None);
    }
    let removal = Removal::start(&app.app_id, db).map_err(|why| no(codes::REMOVAL_RUNNING, 423, why))?;
    let ws = k2_core::workspace_compose_history::project_path_for_id(&app.owner_workspace).ok_or_else(|| failed(format!("{}'s workspace has no folder on record", app.app_id)))?;
    let secrets = crate::sql::secrets::FileSecretStore::default();
    let dump = crate::sql::ops::dump_before_removal(crate::sql::routes::current_ops(), &secrets, &app.owner_workspace, db, &ws, &|s| removal.step(s))
        .map_err(|e| failed(format!("nobody was deleted: the dump of {db} that comes first failed: {}", e.hint())))?;
    // The next look at who is there ([`still_the_same`]) sees what they wrote.
    after_imports();
    Ok(Some(Doomed { ids, dump, removal }))
}

/// A delete this long is slow, and the answer says why if it can.
const SLOW: std::time::Duration = std::time::Duration::from_secs(5);

/// Deletes them, all or nobody. Not in the database's turn: it may take an
/// hour, and every change of the App's users waits for the turn. How many
/// were deleted, and what made it slow.
fn delete_people(app: &k2_core::deploy::store::AppRow, db: &str, d: &Doomed) -> R<(u64, Option<String>)> {
    let ops = crate::sql::routes::current_ops();
    d.removal.step(&format!("deleting {} and what refers to them", people(d.ids.len())));
    let t = std::time::Instant::now();
    let r = compat_ops::delete_people(ops, &crate::sql::secrets::FileSecretStore::default(), &app.owner_workspace, db, &d.ids);
    let took = t.elapsed();
    let slow = match &r {
        Ok(_) => took >= SLOW,
        Err(e) => e.hint().contains("statement timeout"),
    };
    let why = if slow { compat_ops::keys_without_index(ops, db).ok().and_then(|k| no_index_note(&k)) } else { None };
    match r {
        Ok(n) => Ok((n, why.map(|w| format!("deleting them took {} s: {w}", took.as_secs())))),
        Err(e) => Err(failed(format!("nobody was deleted: {}{} (the dump made first stays: {})", e.hint(), why.map(|w| format!(" Why it is slow: {w}")).unwrap_or_default(), d.dump.0))),
    }
}

/// "public.events (user_id) has no index, …", for tables where it matters.
fn no_index_note(keys: &[compat_ops::NoIndex]) -> Option<String> {
    let large: Vec<String> = keys.iter().filter(|k| k.bytes > 8 << 20).map(|k| format!("{} ({})", k.table, k.columns)).collect();
    let first = large.first()?;
    let (have, each) = if large.len() == 1 { ("has", "the whole table") } else { ("have", "each of them whole") };
    Some(format!("{} {have} no index, so every person deleted reads {each}; a migration with CREATE INDEX ON {first} makes it fast", large.join(", ")))
}

/// In the database's turn: the same people are there as when the dump was
/// made, or the refusal.
fn still_the_same(app: &k2_core::deploy::store::AppRow, db: &str, svc: Option<&str>, was: &[String], again: &str) -> R<()> {
    let there = users_sync::unlisted(db, &app.owner_workspace, svc).map_err(failed)?;
    if there.ids == was {
        return Ok(());
    }
    // Someone came or went meanwhile: the count is asked for once more.
    people_to_delete(&app.app_id, db, &there, None, again).map(|_| ())
}

/// What to run to open what `on` left off: a person only.
fn opens_with(app_id: &str, live: &DoorConfig, k: &Kept, left: &Reach) -> String {
    let again = format!("{CLI_NAME} app compat on {app_id} --db {}", live.database);
    if k.stored.config.database_id == live.database_id {
        return again;
    }
    // Opened for another database: each is decided for this one.
    let mut run: Vec<String> = left.of_the_database().words().iter().map(|w| format!("{CLI_NAME} app compat set {app_id} {w}")).collect();
    if !left.of_the_app().is_empty() {
        run.push(again);
    }
    run.join(" ; ")
}

/// "Kept, but off: …", with the command that opens it, for a switched-on
/// App. None when nothing is.
fn left_off(live: &DoorConfig) -> R<Option<(J, String)>> {
    let Some((k, left)) = door_config::kept_off(live).map_err(failed)? else { return Ok(None) };
    let words = left.words();
    let run = opens_with(&live.app_id, live, &k, &left);
    let note = format!("kept, but off, since each lets more callers reach the App's data and a person opens it: {}. An Owner or Admin, from their own login: {run}", words.join(", "));
    Ok(Some((json!({ "settings": words, "command": run }), note)))
}

/// POST `/cli/app/compat/on {app, db, removeUnknown?}`.
/// `by_card`: a permission card runs it ([`BY_CARD`]).
fn on(who: &Who, body: &[u8], by_card: bool) -> R<J> {
    need_build(who)?;
    let v = json_body(body)?;
    let app = app_for(who, s(&v, "app"))?;
    super::super::suspend::refuse_if_suspended(&app.app_id)?;
    super::super::ownership::refuse_if_parked(&app)?;
    let db = s(&v, "db").ok_or_else(|| usage(concat!("name the database: --db <name> (one the App's workspace owns; ", k2_core::cli_name!(), " db list)")))?.to_string();
    let asked = remove_unknown(&v, by_card)?;
    let (_, db_name) = compat_ops::owned_db(&app.owner_workspace, &db).map_err(ops_refusal)?;
    // Until the App's record is kept nobody drops the database: it is held
    // here, or a removal of people is on record there, which refuses a drop
    // too (a removal may take an hour, too long to hold it).
    let hold = || crate::sql::switch::hold_database(&db_name).map_err(ops_refusal);
    let mut db_hold = if asked.is_none() { Some(hold()?) } else { None };
    let (db_id, db_name) = compat_ops::owned_db(&app.owner_workspace, &db_name).map_err(ops_refusal)?;
    // Nobody becomes a user there while a removal deletes people, and what
    // the App had is not read while it may still change.
    not_while_removing(&db_name)?;
    not_while_removing_from(&app.app_id)?;
    let existing = door_config::load(&app.app_id).map_err(failed)?;
    if let Some(e) = &existing {
        if e.config.database != db_name {
            return Err(no(
                codes::OTHER_DB,
                409,
                format!("the layer is on for {} with {}: {CLI_NAME} app compat off {} first", app.app_id, e.config.database, app.app_id),
            ));
        }
    }
    let kept = door_config::kept(&app.app_id).map_err(failed)?;
    // Before any change: turning the layer on never deletes anyone it
    // wasn't asked to.
    let again = format!("on {} --db {db_name}", app.app_id);
    let doomed = dump_and_people(&app, &db_name, Some(&app.service_id), asked, &again)?;
    if doomed.is_none() && db_hold.is_none() {
        db_hold = Some(hold()?);
        compat_ops::owned_db(&app.owner_workspace, &db_name).map_err(ops_refusal)?;
    }
    // From here to the first write the database's background sync waits.
    let turn = users_sync::turn(&db_name);
    let mut held = turn.lock.lock();
    // Looked at again in the turn, where a removal looks at who is there:
    // either it sees this App's people or this waits for it.
    if doomed.is_none() {
        not_while_removing(&db_name)?;
    }
    still_the_same(&app, &db_name, Some(&app.service_id), doomed.as_ref().map_or(&[][..], |d| &d.ids[..]), &again)?;
    let secrets = crate::sql::secrets::FileSecretStore::default();
    let refs = existing
        .as_ref()
        .or(kept.as_ref().map(|k| &k.stored).filter(|s| s.config.database_id == db_id))
        .map(|e| (e.config.authenticator_secret_ref.as_str(), e.claims_key_ref.as_str()));
    let others: Vec<String> = door_config::all().map_err(failed)?.into_iter().map(|s| s.config.database).collect();
    let made = compat_ops::turn_on(crate::sql::routes::current_ops(), &secrets, &db_id, &db_name, refs, &others).map_err(ops_refusal)?;
    if !made.stripped.is_empty() {
        eprintln!("[compat] {}: memberships of the standard roles that weren't {PRODUCT_NAME}'s were revoked: {}", db_name, made.stripped);
    }
    // With the roles and `auth` in place, and before the layer is on: when
    // it can't be done, the layer stays as it was.
    let mut removed = (0, None);
    if let Some(d) = &doomed {
        drop(held);
        removed = delete_people(&app, &db_name, d)?;
        tell_owner(who, &app, &db_name, removed.0, &d.dump);
        held = turn.lock.lock();
    }
    let failed_after = |e: String| after_delete(failed(e), &app.app_id, &db_name, removed.0, doomed.as_ref());
    let t = now();
    let same_db = |x: &Stored| x.config.database_id == db_id;
    let before = existing.as_ref().or(kept.as_ref().map(|k| &k.stored));
    let mut config = match (&existing, &kept) {
        (Some(e), _) => e.config.clone(),
        (None, Some(k)) => closed(&k.stored.config),
        (None, None) => DoorConfig {
            app_id: app.app_id.clone(),
            database: String::new(),
            database_id: String::new(),
            authenticator: String::new(),
            authenticator_secret_ref: String::new(),
            anon: false,
            service_key_public: false,
            origins: Vec::new(),
            schemas: vec!["public".into()],
            limits: Limits::default(),
            sub_mode: SubMode::Token,
            unknown_email: UnknownEmail::Refuse,
            session_bearer_public: false,
        },
    };
    // What opened the App to more callers waits for a person at their own
    // login, and what opened another database waits for `set`.
    let waiting = match (&existing, &kept) {
        (Some(e), Some(_)) => door_config::kept_off(&e.config).map_err(failed_after)?.map(|(_, r)| r).unwrap_or_default(),
        (None, Some(k)) => Reach::kept_off(k, None),
        (_, None) => Reach::default(),
    };
    let in_person = agent_ws(who).is_none() && !by_card;
    let (opens, stays) = match &kept {
        Some(_) if !in_person => (Reach::default(), waiting),
        Some(k) if !same_db(&k.stored) => (waiting.of_the_app(), waiting.of_the_database()),
        _ => (waiting, Reach::default()),
    };
    opens.open(&mut config);
    let stored = Stored {
        // Only for the database it was written for.
        users_synced_at: before.filter(|b| same_db(b)).and_then(|b| b.users_synced_at),
        created_by: before.map_or_else(|| by(who), |b| b.created_by.clone()),
        created_at: before.map_or(t, |b| b.created_at),
        claims_key_ref: made.claims_key_ref.clone(),
        config: DoorConfig {
            database: db_name.clone(),
            database_id: db_id.clone(),
            authenticator: made.authenticator.clone(),
            authenticator_secret_ref: made.authenticator_secret_ref.clone(),
            ..config
        },
    };
    let newer = door_config::bring_back(&stored, &opens.issuers, &stays, t).map_err(failed_after)?;
    crate::sql::routes::refresh_platform_roles(Some(&db_id), &db_name);
    drop(db_hold);
    let back = (kept.is_some() && existing.is_none()) || !opens.is_empty();
    let mut users = users_sync::sync_in_turn(&db_name, &turn)
        .map_err(|e| failed_after(format!("the layer is on, but auth.users wasn't written: {e} ({CLI_NAME} app compat sync-users {})", app.app_id)))?;
    drop(held);
    users.deleted += removed.0;
    audit(
        &app.app_id,
        "compat.on",
        who,
        json!({ "db": db_name, "authenticator": made.authenticator, "rolesStripped": made.stripped, "unknownRemoved": removed.0, "dump": doomed.as_ref().map(|d| &d.dump.0), "opened": opens.words(), "leftOff": stays.words() }),
    );
    let stored = door_config::load(&app.app_id).map_err(failed_after)?.unwrap_or(stored);
    let mut w = warnings(&stored.config);
    if !made.stripped.is_empty() {
        w.push(format!("memberships of the standard roles that weren't {PRODUCT_NAME}'s were revoked: {}", made.stripped));
    }
    let mut out = json!({ "ok": true, "compat": view(&stored), "users": users, "rolesStripped": made.stripped, "warnings": w });
    let mut notes = Vec::new();
    if back {
        let opened = opens.words();
        out["broughtBack"] = json!({ "opened": opened, "issuersNewer": newer });
        if existing.is_none() {
            notes.push("the settings it had when it was switched off are back".to_string());
        }
        if !opened.is_empty() {
            notes.push(format!("this opens the App's data on its public host again: {}", opened.join(", ")));
        }
        if !newer.is_empty() {
            notes.push(format!("an issuer added since stays as it is: {}", newer.join(", ")));
        }
    }
    if let Some((what, note)) = left_off(&stored.config)? {
        out["leftOff"] = what;
        notes.push(note);
    }
    if let Some(d) = &doomed {
        notes.push(deleted_note(&app.app_id, &db_name, removed.0, &d.dump));
        notes.extend(removed.1);
        (out["dump"], out["dumpBytes"]) = (d.dump.0.as_str().into(), d.dump.1.into());
    }
    if !notes.is_empty() {
        out["note"] = notes.join(". ").into();
    }
    Ok(out)
}

/// The owner hears of every removal: the App, how many, by whom, and where
/// the dump lies.
fn tell_owner(who: &Who, app: &k2_core::deploy::store::AppRow, db: &str, n: u64, (dump, bytes): &(String, u64)) {
    let n = people(n as usize);
    let body = format!(
        "{} deleted {n} from auth.users of {}'s database {db}, whom {PRODUCT_NAME} didn't have among the App's users, with everything that refers to them ON DELETE CASCADE.\n\n\
         The database as it was just before is in the App's workspace, in {dump} ({}). This puts all of it back, them included (what was written since is lost):\n\n\
         {CLI_NAME} db restore {dump} --db {db}",
        by(who),
        app.app_id,
        k2_core::disk_guard::human_gib(*bytes),
    );
    super::super::runtime_notes::owner_notice(&format!("{}: {n} deleted from its database", app.app_id), &body);
}

/// Where the people just deleted still are, and the way back.
fn deleted_note(app_id: &str, db: &str, n: u64, (dump, bytes): &(String, u64)) -> String {
    format!(
        "{} deleted; {app_id}'s database as it was just before is in {dump} ({}), and {CLI_NAME} db restore {dump} --db {db} puts all of it back, \
         them included (what was written since the dump began isn't in it and is lost, also rows the App's own server wrote for them)",
        people(n as usize),
        k2_core::disk_guard::human_gib(*bytes)
    )
}

/// An error that comes after people were deleted, with where they still are:
/// whoever asked for it hears of the dump whatever happens next.
fn after_delete(r: Refusal, app_id: &str, db: &str, n: u64, d: Option<&Doomed>) -> Refusal {
    match d {
        Some(d) => Refusal { hint: format!("{}. {}", r.hint.trim_end_matches('.'), deleted_note(app_id, db, n, &d.dump)), ..r },
        None => r,
    }
}

/// `out` with what a `--remove-unknown` under way is doing.
fn with_removal(app_id: &str, mut out: J) -> J {
    if let Some(r) = under_way(app_id) {
        let says = format!("removing people: {}", r["says"].as_str().unwrap_or_default());
        out["note"] = match out["note"].as_str() {
            Some(n) => format!("{says}. {n}"),
            None => says,
        }
        .into();
        out["removing"] = r;
    }
    out
}

/// POST `/cli/app/compat/off {app, forget?}`. The door login stops (unless
/// another compat App uses the same database); the `auth` schema and
/// `auth.users` stay, since the App's foreign keys point at them. The
/// settings and issuers are kept, out of force, for the next `on`; with
/// `forget` they go for good, also when the layer is off already. It changes
/// an App, so an agent needs "Build and run Apps", except to free its own
/// database ([`frees_own_database`]); `forget` always needs it.
fn off(who: &Who, body: &[u8]) -> R<J> {
    need_credential(who)?;
    let v = json_body(body)?;
    let app = app_for(who, s(&v, "app"))?;
    let forget = v.get("forget").is_some_and(|f| f == &J::Bool(true) || f.as_str() == Some("1"));
    let live = door_config::load(&app.app_id).map_err(failed)?;
    if forget || !live.as_ref().is_some_and(|s| frees_own_database(who, &app, &s.config)) {
        need_build(who)?;
    }
    // Its people may be among those being deleted: the layer stays as it is
    // until the removal has said what it did.
    not_while_removing_from(&app.app_id)?;
    if forget && live.is_none() {
        if door_config::kept(&app.app_id).map_err(failed)?.is_none() {
            return Err(layer_off(&app.app_id));
        }
        let mut gone = Ok(false);
        users_sync::leaving(&app.app_id, &app.service_id, || gone = door_config::remove(&app.app_id));
        gone.map_err(failed)?;
        audit(&app.app_id, "compat.forget", who, json!({}));
        return Ok(json!({ "ok": true, "app": app.app_id, "kept": false, "note": "the settings and issuers kept for this App are gone; the next on starts from the defaults" }));
    }
    let s0 = live.ok_or_else(|| layer_off(&app.app_id))?;
    let shared = door_config::for_database(&s0.config.database).map_err(failed)?.iter().any(|o| o.config.app_id != app.app_id);
    if !shared {
        compat_ops::turn_off(crate::sql::routes::current_ops(), &s0.config.database, &s0.config.authenticator).map_err(ops_refusal)?;
    }
    if forget {
        let mut gone = Ok(false);
        users_sync::leaving(&app.app_id, &app.service_id, || gone = door_config::remove(&app.app_id));
        gone.map_err(failed)?;
    } else {
        door_config::keep(&app.app_id, &by(who), now()).map_err(failed)?;
    }
    crate::sql::routes::refresh_platform_roles(Some(&s0.config.database_id), &s0.config.database);
    audit(&app.app_id, "compat.off", who, json!({ "db": s0.config.database, "loginKept": shared, "forget": forget }));
    let settings = if forget {
        "its settings and issuers are gone".to_string()
    } else {
        format!("its settings and issuers are kept, out of force, for the next on ({CLI_NAME} app compat off {} --forget deletes them)", app.app_id)
    };
    let there = if matches!(crate::sql::ops::dropped(&app.owner_workspace, &s0.config.database), Ok(true)) {
        format!("{} was dropped before this", s0.config.database)
    } else {
        "auth.users and the auth schema stay in the database".to_string()
    };
    Ok(json!({ "ok": true, "app": app.app_id, "database": s0.config.database, "loginKept": shared, "kept": !forget,
               "note": format!("{there}; the doors answer 404 for this App; {settings}") }))
}

/// `db drop` waits until no App uses the database, so the agent of the
/// workspace that owns it may take its own App off without a switch: the
/// App is that workspace's, and the database is too, or is gone. Like
/// `k2 app db disconnect`, it only takes access away, and what the App had
/// set is kept.
fn frees_own_database(who: &Who, app: &k2_core::deploy::store::AppRow, c: &DoorConfig) -> bool {
    agent_ws(who).is_some_and(|ws| ws == app.owner_workspace && crate::sql::ops::is_own_or_gone(ws, &c.database, &c.database_id))
}

/// What `status` says about a switched-off App's kept settings.
fn kept_view(k: &Kept) -> J {
    let c = &k.stored.config;
    json!({
        "database": c.database, "since": k.at, "by": k.by, "issuers": k.issuers.iter().map(|i| &i.key).collect::<Vec<_>>(), "origins": c.origins,
        "anon": c.anon, "serviceKeyPublic": c.service_key_public, "schemas": c.schemas, "limits": c.limits, "sub": c.sub_mode, "unknownEmail": c.unknown_email,
    })
}

/// How many people `--unknown` lists.
const LIST_AT_MOST: usize = 200;

/// GET `/cli/app/compat/status?app=&unknown=1[&db=]`: who is in auth.users
/// without being a user of the database's Apps. `db`: before the layer is on.
fn unknown_people(who: &Who, app: &k2_core::deploy::store::AppRow, db: Option<&str>) -> R<J> {
    need_build(who)?;
    let live = door_config::load(&app.app_id).map_err(failed)?.map(|s| s.config.database);
    let db = match (&live, db) {
        (Some(l), None) => l.clone(),
        (Some(l), Some(db)) if l == db => l.clone(),
        (_, Some(db)) => compat_ops::owned_db(&app.owner_workspace, db).map_err(ops_refusal)?.1,
        (None, None) => match door_config::kept(&app.app_id).map_err(failed)? {
            Some(k) => k.stored.config.database,
            None => return Err(usage("the layer is off: name the database (--db <name>)")),
        },
    };
    let there = users_sync::unlisted(&db, &app.owner_workspace, live.is_none().then_some(app.service_id.as_str())).map_err(failed)?;
    let n = there.ids.len();
    let shown = &there.ids[..n.min(LIST_AT_MOST)];
    let secrets = crate::sql::secrets::FileSecretStore::default();
    let list = compat_ops::people_in(crate::sql::routes::current_ops(), &secrets, &app.owner_workspace, &db, shown).map_err(ops_refusal)?;
    let on = if live.is_some() { format!("sync-users {}", app.app_id) } else { format!("on {} --db {db}", app.app_id) };
    let note = match n {
        0 => format!("{PRODUCT_NAME} knows everyone in {db}'s auth.users"),
        _ => format!(
            "{} of {db}'s auth.users aren't users of {} in {PRODUCT_NAME}{}. Let them in: {CLI_NAME} app user import {} --file users.jsonl (then --apply). \
             Delete them and what refers to them ON DELETE CASCADE, after a dump: {CLI_NAME} app compat {on} --remove-unknown {n}",
            people(n),
            app.app_id,
            if n > shown.len() { format!(" (the first {})", shown.len()) } else { String::new() },
            app.app_id,
        ),
    };
    Ok(json!({ "ok": true, "app": app.app_id, "database": db, "unknown": n, "people": list, "note": note }))
}

/// GET `/cli/app/compat/status?app=`.
fn status(who: &Who, params: &HashMap<String, String>) -> R<J> {
    let app = app_for(who, params.get("app").map(String::as_str))?;
    if params.get("unknown").is_some_and(|u| u == "1") {
        return unknown_people(who, &app, params.get("db").map(String::as_str).filter(|d| !d.is_empty()));
    }
    let Some(st) = door_config::load(&app.app_id).map_err(failed)? else {
        let mut out = json!({ "ok": true, "app": app.app_id, "on": false });
        if let Some(k) = door_config::kept(&app.app_id).map_err(failed)? {
            let db = &k.stored.config.database;
            let opens = Reach::kept_off(&k, None).words();
            let reach = if opens.is_empty() {
                "brings them back".to_string()
            } else {
                format!("brings them back; run by an Owner or Admin from their own login, it also opens the App again: {}", opens.join(", "))
            };
            out["note"] = format!(
                "its settings are kept for the next on, none in force (database {db}): {CLI_NAME} app compat on {} --db {db} {reach}. {CLI_NAME} app compat off {} --forget deletes them",
                app.app_id, app.app_id
            )
            .into();
            out["kept"] = kept_view(&k);
        }
        return Ok(with_removal(&app.app_id, out));
    };
    let issuers: Vec<J> = super::issuers::list(&app.app_id)
        .map_err(failed)?
        .into_iter()
        .map(|i| json!({ "key": i.key, "issuer": i.issuer, "audience": i.audience, "jwks": i.jwks_url, "keys": super::issuers::key_status(&i.jwks_url) }))
        .collect();
    let mut w = warnings(&st.config);
    for i in &issuers {
        if let Some(x) = i["keys"]["warning"].as_str() {
            w.push(format!("{}'s signing keys didn't refresh: {x}", i["issuer"].as_str().unwrap_or("")));
        }
    }
    let mut out = json!({ "ok": true, "app": app.app_id, "on": true, "compat": view(&st), "issuers": issuers, "warnings": w });
    if let Some((what, note)) = left_off(&st.config)? {
        out["leftOff"] = what;
        out["note"] = note.into();
    }
    Ok(with_removal(&app.app_id, out))
}

fn on_off(v: &str) -> R<bool> {
    match v {
        "on" | "true" | "yes" => Ok(true),
        "off" | "false" | "no" => Ok(false),
        _ => Err(usage(format!("{v}: on or off"))),
    }
}

fn list(v: &str) -> Vec<String> {
    if v == "none" {
        return Vec::new();
    }
    v.split(',').map(str::trim).filter(|x| !x.is_empty()).map(str::to_string).collect()
}

/// The setting `k2 app compat set` refuses in this release: its token
/// would leave the App's hosts unrotated (it comes back with a token of
/// its own, short-lived and bound to the compat doors).
pub const UNAVAILABLE_SETTINGS: &[&str] = &["session-bearer-public"];

/// The settings that, turned on, let more callers reach the App's data on
/// its public host: the server key there (`service-key-public on`), anyone
/// with the publishable key (`anon on`), a valid third-party token whose
/// email is no App user (`unknown-email authenticated`), and pages on
/// another site calling with a person's session (`origins`, adding one).
/// Only a person turns them on (an Owner or Admin login, or the owner
/// token); an agent's passport or a K2 shell tab gets `owner_only`,
/// whatever its switches. Turning one back (off, refuse, fewer origins)
/// stays open to the agent: it narrows.
pub const PERSON_ONLY_SETTINGS: &[&str] = &["service-key-public", "anon", "unknown-email", "origins"];

/// Does `key value` widen who reaches the App's data on its public host
/// (see [`PERSON_ONLY_SETTINGS`])? `origins_now`: the App's listed origins.
fn widens_reach(key: &str, value: &str, origins_now: &[String]) -> bool {
    let norm = |o: &str| o.trim().trim_end_matches('/').to_ascii_lowercase();
    match key {
        "service-key-public" | "anon" => on_off(value).unwrap_or(false),
        "unknown-email" => value == "authenticated",
        "origins" => list(value).iter().any(|o| !origins_now.iter().any(|x| norm(x) == norm(o))),
        _ => false,
    }
}

/// The refusal an agent's passport or a shell tab gets for turning a
/// [`PERSON_ONLY_SETTINGS`] setting on.
fn person_only(who: &Who, key: &str, value: &str) -> Refusal {
    let back = match key {
        "unknown-email" => "unknown-email refuse".to_string(),
        "origins" => "origins with fewer entries, or origins none".to_string(),
        k => format!("{k} off"),
    };
    let asked = if key == "origins" { "adding an origin".to_string() } else { format!("{key} {value}") };
    no(
        k2_core::deploy::codes::OWNER_ONLY,
        403,
        for_caller(
            who,
            format!(
                "{asked}: only an Owner or Admin turns this on, from their own login ({PRODUCT_NAME} as that person, or {CLI_NAME} from a \
                 terminal outside {PRODUCT_NAME}): ask your person. Turning it back ({back}) stays open to you"
            ),
        ),
    )
}

/// POST `/cli/app/compat/set {app, key, value}`.
fn set(who: &Who, body: &[u8], by_card: bool) -> R<J> {
    need_build(who)?;
    let v = json_body(body)?;
    if let Some(k) = s(&v, "key").filter(|k| UNAVAILABLE_SETTINGS.contains(k)) {
        return Err(usage(format!("{k}: not available yet")));
    }
    let app = app_for(who, s(&v, "app"))?;
    let key = s(&v, "key").ok_or_else(|| usage("name the setting: anon, service-key-public, origins, schemas, max-rows, max-answer, sub, unknown-email, admin-password"))?;
    let value = s(&v, "value").ok_or_else(|| usage(format!("give {key} a value")))?;
    let existing = door_config::load(&app.app_id).map_err(failed)?;
    // An agent's passport or a K2 shell tab never widens who reaches the
    // App's data on its public host, whatever its switches. Checked before
    // the layer's own state, so the answer doesn't depend on it.
    let origins_now = existing.as_ref().map_or(&[][..], |e| e.config.origins.as_slice());
    if (agent_ws(who).is_some() || by_card) && widens_reach(key, value, origins_now) {
        return Err(person_only(who, key, value));
    }
    let mut st = existing.ok_or_else(|| layer_off(&app.app_id))?;
    not_while_removing(&st.config.database)?;
    let c = &mut st.config;
    match key {
        "anon" => c.anon = on_off(value)?,
        "service-key-public" => c.service_key_public = on_off(value)?,
        "origins" => {
            let o = list(value);
            if let Some(bad) = o.iter().find(|x| url::Url::parse(x).map(|u| u.origin().ascii_serialization() != x.trim_end_matches('/')).unwrap_or(true)) {
                return Err(usage(format!("{bad} is not an origin (scheme://host[:port])")));
            }
            c.origins = o;
        }
        "schemas" => {
            let sc = list(value);
            if sc.is_empty() || sc.iter().any(|x| !k2_root_proto::pg_major::role_name_ok(x) || x == "auth" || x == "k2" || x == "storage") {
                return Err(usage("schemas: a comma list of your own schema names (not auth, storage or k2)"));
            }
            c.schemas = sc;
        }
        "max-rows" => {
            c.limits.max_rows = value.parse::<u32>().ok().filter(|n| (1..=100_000).contains(n)).ok_or_else(|| usage("max-rows: 1 to 100000"))?;
        }
        "max-answer" => {
            let most = crate::sql::reply_limit::DOOR_CEILING >> 20;
            let n = value
                .parse::<u32>()
                .ok()
                .filter(|n| (1..=most as u32).contains(n))
                .ok_or_else(|| usage(format!("max-answer: the most one answer may hold, in MiB: 1 to {most} (32 by default)")))?;
            // Past the default and past what it is, a raise is a person's
            // (Owner, Admin) or a switch-2 agent's; lowering stays open.
            let open = (crate::sql::reply_limit::DOOR_MOST >> 20) as u32;
            if n > open.max(c.limits.max_answer_mib) && (by_card || (agent_ws(who).is_some() && !crate::apps::access::self_widens(who))) {
                return Err(no(
                    k2_core::deploy::codes::OWNER_ONLY,
                    403,
                    for_caller(
                        who,
                        format!(
                            "max-answer {n}: raising this App's limit for one answer past {open} MiB is for an Owner or Admin, or an agent \
                             that manages its Apps end to end: ask your person. Lowering it, or setting it up to {open}, stays open to you"
                        ),
                    ),
                ));
            }
            c.limits.max_answer_mib = n;
        }
        "sub" => {
            c.sub_mode = match value {
                "token" => SubMode::Token,
                "user" => SubMode::User,
                _ => return Err(usage("sub: token (the issuer's id, the cut-over setting) or user (the App user's id)")),
            }
        }
        "unknown-email" => {
            c.unknown_email = match value {
                "refuse" => UnknownEmail::Refuse,
                "authenticated" => UnknownEmail::Authenticated,
                _ => return Err(usage("unknown-email: refuse or authenticated")),
            }
        }
        "admin-password" => {
            c.limits.admin_password_as_given = match value {
                "must-change" => false,
                "as-given" => true,
                _ => return Err(usage("admin-password: must-change (the person chooses their own first, the default) or as-given (Supabase's: it works as the server key set it)")),
            }
        }
        other => return Err(usage(format!("{other}: not a setting (anon, service-key-public, origins, schemas, max-rows, max-answer, sub, unknown-email, admin-password)"))),
    }
    door_config::upsert(&st, now()).map_err(failed)?;
    door_config::decided(&app.app_id, |r| match key {
        "anon" => r.anon = false,
        "service-key-public" => r.service_key_public = false,
        "unknown-email" => r.unknown_email = false,
        "origins" => r.origins.clear(),
        _ => {}
    })
    .map_err(failed)?;
    audit(&app.app_id, "compat.set", who, json!({ "key": key, "value": value }));
    Ok(json!({ "ok": true, "compat": view(&st), "warnings": warnings(&st.config) }))
}

/// POST `/cli/app/compat/sync-users {app, removeUnknown?}`. With the count,
/// the people in auth.users who are no user of the database's Apps are
/// deleted too.
fn sync_users(who: &Who, body: &[u8], by_card: bool) -> R<J> {
    need_build(who)?;
    let v = json_body(body)?;
    let app = app_for(who, s(&v, "app"))?;
    let asked = remove_unknown(&v, by_card)?;
    let st = loaded(&app.app_id)?;
    let db = st.config.database;
    let again = format!("sync-users {}", app.app_id);
    // Never written yet: whoever is there came before K2 knew the App's
    // people, and the first write waits for an answer about them.
    if asked.is_none() && door_config::for_database(&db).map_err(failed)?.iter().all(|s| s.users_synced_at.is_none()) {
        let there = users_sync::unlisted(&db, &app.owner_workspace, None).map_err(failed)?;
        people_to_delete(&app.app_id, &db, &there, None, &again)?;
    }
    let doomed = if asked.is_some() { dump_and_people(&app, &db, None, asked, &again)? } else { None };
    if asked.is_some() && doomed.is_none() {
        return Err(usage(format!("{PRODUCT_NAME} knows everyone in {db}'s auth.users: there is nobody to remove")));
    }
    let turn = users_sync::turn(&db);
    let in_turn = || turn.lock.lock();
    let mut removed = (0, None);
    if let Some(d) = &doomed {
        {
            let _turn = in_turn();
            still_the_same(&app, &db, None, &d.ids, &again)?;
        }
        removed = delete_people(&app, &db, d)?;
        tell_owner(who, &app, &db, removed.0, &d.dump);
        audit(&app.app_id, "compat.remove-unknown", who, json!({ "db": db, "people": removed.0, "dump": d.dump.0 }));
    }
    let mut w = {
        let _turn = in_turn();
        users_sync::sync_in_turn(&db, &turn).map_err(|e| after_delete(failed(e), &app.app_id, &db, removed.0, doomed.as_ref()))?
    };
    w.deleted += removed.0;
    if w.changed() {
        eprintln!("[compat] {db}: sync-users repaired auth.users ({} added, {} changed, {} removed)", w.inserted, w.updated, w.deleted);
    }
    let cfg = loaded(&app.app_id)?.config;
    let warnings = if w.unlisted == 0 { Vec::new() } else { warnings(&cfg) };
    let mut out = json!({ "ok": true, "database": db, "users": w, "warnings": warnings });
    if let Some(d) = &doomed {
        let notes: Vec<String> = std::iter::once(deleted_note(&app.app_id, &db, removed.0, &d.dump)).chain(removed.1).collect();
        out["note"] = notes.join(". ").into();
        (out["dump"], out["dumpBytes"]) = (d.dump.0.as_str().into(), d.dump.1.into());
    }
    Ok(out)
}

/// `identity issuer add` is a person's, like [`PERSON_ONLY_SETTINGS`]:
/// whoever controls an issuer the App trusts can sign a token with any App
/// user's email and act as them on the public host. An agent's passport
/// or a K2 shell tab gets `owner_only`, whatever its switches; `issuer rm`
/// stays open to it (it narrows).
fn issuer_add_person_only(who: &Who, by_card: bool) -> R<()> {
    if agent_ws(who).is_none() && !by_card {
        return Ok(());
    }
    Err(no(
        k2_core::deploy::codes::OWNER_ONLY,
        403,
        for_caller(
            who,
            format!(
                "adding an issuer: only an Owner or Admin trusts a new issuer, from their own login ({PRODUCT_NAME} as that person, or \
                 {CLI_NAME} from a terminal outside {PRODUCT_NAME}): ask your person. Removing one ({CLI_NAME} app identity issuer rm) \
                 stays open to you"
            ),
        ),
    ))
}

fn issuer_add(who: &Who, body: &[u8], by_card: bool) -> R<J> {
    need_build(who)?;
    let v = json_body(body)?;
    let app = app_for(who, s(&v, "app"))?;
    issuer_add_person_only(who, by_card)?;
    loaded(&app.app_id)?;
    let i = super::issuers::Issuer {
        app_id: app.app_id.clone(),
        key: s(&v, "key").unwrap_or("").to_string(),
        issuer: s(&v, "issuer").unwrap_or("").to_string(),
        audience: s(&v, "audience").unwrap_or("").to_string(),
        jwks_url: s(&v, "jwks").unwrap_or("").to_string(),
    };
    super::issuers::add(&i, &by(who), now()).map_err(usage)?;
    // Decided anew: the same one, by its key or its URL, waits no more.
    door_config::decided(&app.app_id, |r| r.issuers.retain(|k| k.key != i.key && k.issuer != i.issuer)).map_err(failed)?;
    audit(&app.app_id, "identity.issuer.add", who, json!({ "key": i.key, "issuer": i.issuer, "audience": i.audience, "jwks": i.jwks_url }));
    Ok(json!({ "ok": true, "issuer": i }))
}

fn issuer_rm(who: &Who, body: &[u8]) -> R<J> {
    need_build(who)?;
    let v = json_body(body)?;
    let app = app_for(who, s(&v, "app"))?;
    let which = s(&v, "issuer").ok_or_else(|| usage("name the issuer (its iss or its key)"))?;
    let live = super::issuers::remove(&app.app_id, which).map_err(failed)?;
    let kept = door_config::decided(&app.app_id, |r| r.issuers.retain(|i| i.key != which && i.issuer != which)).map_err(failed)?;
    if !live && !kept {
        return Err(no("not_found", 404, format!("{} trusts no issuer {which}", app.app_id)));
    }
    audit(&app.app_id, "identity.issuer.rm", who, json!({ "issuer": which }));
    Ok(json!({ "ok": true, "removed": which }))
}

fn issuers(who: &Who, params: &HashMap<String, String>) -> R<J> {
    let app = app_for(who, params.get("app").map(String::as_str))?;
    let rows: Vec<J> = super::issuers::list(&app.app_id)
        .map_err(failed)?
        .into_iter()
        .map(|i| json!({ "key": i.key, "issuer": i.issuer, "audience": i.audience, "jwks": i.jwks_url, "keys": super::issuers::key_status(&i.jwks_url) }))
        .collect();
    Ok(json!({ "ok": true, "app": app.app_id, "issuers": rows }))
}

/// One of the App's users, by username, email or id.
fn app_user(service_id: &str, who: &str) -> R<k2_core::skin::compat::AppUser> {
    let w = who.trim().to_lowercase();
    k2_core::skin::compat::app_users(service_id)
        .map_err(failed)?
        .into_iter()
        .find(|u| u.id == who || u.username.to_lowercase() == w || u.email.as_deref().is_some_and(|e| e.to_lowercase() == w))
        .ok_or_else(|| no(codes::USER_NOT_FOUND, 404, format!("{who} is not a user of this App ({CLI_NAME} app guests)")))
}

fn unlink(who: &Who, body: &[u8]) -> R<J> {
    need_build(who)?;
    let v = json_body(body)?;
    let app = app_for(who, s(&v, "app"))?;
    let u = app_user(&app.service_id, s(&v, "user").ok_or_else(|| usage("name the user"))?)?;
    let n = k2_core::skin::compat::unlink(&app.service_id, &u.id).map_err(failed)?;
    audit(&app.app_id, "identity.unlink", who, json!({ "user": u.id, "cleared": n }));
    Ok(json!({ "ok": true, "user": u.username, "cleared": n }))
}

/// POST `/cli/app/user/meta {app, user, appMetadata?, userMetadata?}`: the
/// owner or the App's agent sets either object (each replaces the old
/// one); without either, it reads them.
fn user_meta(who: &Who, body: &[u8]) -> R<J> {
    let v = json_body(body)?;
    let app = app_for(who, s(&v, "app"))?;
    let u = app_user(&app.service_id, s(&v, "user").ok_or_else(|| usage("name the user"))?)?;
    let am = v.get("appMetadata").filter(|x| !x.is_null());
    let um = v.get("userMetadata").filter(|x| !x.is_null());
    if am.is_none() && um.is_none() {
        return Ok(json!({ "ok": true, "user": u.username, "id": u.id, "appMetadata": u.app_metadata, "userMetadata": u.user_metadata }));
    }
    need_build(who)?;
    k2_core::skin::compat::set_metadata(&app.service_id, &u.id, am, um).map_err(usage)?;
    super::users_sync::after_user_change(&app.service_id);
    audit(&app.app_id, "user.meta", who, json!({ "user": u.id, "app": am.is_some(), "user_": um.is_some() }));
    let u = app_user(&app.service_id, &u.id)?;
    Ok(json!({ "ok": true, "user": u.username, "id": u.id, "appMetadata": u.app_metadata, "userMetadata": u.user_metadata }))
}

/// Removing the App: the layer's row and issuers go, switched on or kept
/// (an App installed later under the same id starts with none of them); the
/// door login stops unless another compat App shares the database. Never
/// fails the caller.
pub(crate) fn forget_for_uninstall(app_id: &str, service_id: &str) {
    let st = door_config::load(app_id);
    users_sync::leaving(app_id, service_id, || {
        if let Err(e) = door_config::remove(app_id) {
            k2_core::log_debug!("[compat] {app_id}: {e}");
        }
    });
    if let Ok(Some(st)) = st {
        let shared = door_config::for_database(&st.config.database).unwrap_or_default().iter().any(|o| o.config.app_id != app_id);
        if !shared {
            if let Err(e) = compat_ops::turn_off(crate::sql::routes::current_ops(), &st.config.database, &st.config.authenticator) {
                k2_core::log_debug!("[compat] {app_id}: door login not stopped: {}", e.hint());
            }
        }
        crate::sql::routes::refresh_platform_roles(Some(&st.config.database_id), &st.config.database);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `session-bearer-public` is not available in this release: setting
    /// it, on or off, is refused before anything is looked up or written.
    #[test]
    fn session_bearer_public_is_not_settable() {
        for value in ["on", "off"] {
            let body = json!({ "app": "crm", "key": "session-bearer-public", "value": value }).to_string();
            let e = handle(SET, &Who::Owner, body.as_bytes(), &HashMap::new()).expect_err("refused");
            assert_eq!((e.code, e.status), (codes::USAGE, 400), "{}", e.hint);
            assert_eq!(e.hint, "session-bearer-public: not available yet");
        }
    }

    /// `max-answer` raises an App's limit for one answer and lowers it
    /// again, within 1 to 256 MiB; the doors' login takes it.
    #[test]
    fn the_limit_for_one_answer_goes_up_and_down() {
        let _home = crate::test_support::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        app_with_an_issuer("crm");
        let most = || door_config::load("crm").expect("read").expect("on").config.limits;
        assert_eq!((most().max_answer_mib, most().answer_most()), (32, 32 << 20), "the default");
        let set = |value: &str| handle(SET, &Who::Owner, json!({ "app": "crm", "key": "max-answer", "value": value }).to_string().as_bytes(), &HashMap::new());
        let up = set("256").expect("raised");
        assert_eq!(up["compat"]["limits"]["maxAnswerMib"], json!(256), "{up}");
        assert_eq!(most().answer_most(), 256 << 20);
        set("8").expect("lowered");
        assert_eq!(most().answer_most(), 8 << 20);
        for bad in ["0", "257", "1.5", "big"] {
            let e = set(bad).expect_err(bad);
            assert_eq!((e.code, e.status), (codes::USAGE, 400), "{bad}: {}", e.hint);
            assert!(e.hint.contains("1 to 256"), "{}", e.hint);
        }
        assert_eq!(most().max_answer_mib, 8, "a refused value changes nothing");
    }

    /// An agent with "Build and run Apps" raises the limit only up to 32
    /// MiB (or what it is); with "…end to end" too, as far as the ceiling.
    /// Lowering stays open to it.
    #[test]
    fn an_agent_raises_the_limit_past_the_default_only_end_to_end() {
        let _home = crate::test_support::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        app_with_an_issuer("crm");
        let switches = |build: i64, full: i64| {
            let h = k2_core::db::shared();
            let c = h.lock();
            c.execute(
                "INSERT INTO projects (id, name, path, handle, agents_can_manage_skin, agents_can_manage_apps_full) VALUES ('ws-demo', 'ws-demo', '/tmp/ws-demo', 'ws-demo', ?1, ?2) \
                 ON CONFLICT(id) DO UPDATE SET agents_can_manage_skin = ?1, agents_can_manage_apps_full = ?2",
                rusqlite::params![build, full],
            )
            .expect("the workspace's switches");
        };
        let agent = Who::Agent { project_id: "ws-demo".into(), session_id: "sess-demo".into() };
        let set = |value: &str| handle(SET, &agent, json!({ "app": "crm", "key": "max-answer", "value": value }).to_string().as_bytes(), &HashMap::new());
        let most = || door_config::load("crm").expect("read").expect("on").config.limits.max_answer_mib;
        switches(1, 0);
        let e = set("64").expect_err("switch 1: not past 32");
        assert_eq!(e.status, 403, "{}", e.hint);
        assert!(e.hint.contains("Lowering it, or setting it up to 32, stays open to you"), "{}", e.hint);
        assert_eq!(most(), 32);
        set("16").expect("lowering");
        set("32").expect("up to the default");
        switches(1, 1);
        set("128").expect("switch 2: past it");
        switches(1, 0);
        set("64").expect("lowering from 128 stays open");
        assert!(set("65").is_err(), "a raise past what it is");
        assert_eq!(most(), 64);
    }

    /// An App on record, its layer on with one trusted issuer. All of them on
    /// one database, so the door login is shared and no Postgres is needed.
    fn app_with_an_issuer(app: &str) {
        {
            let h = k2_core::db::shared();
            let c = h.lock();
            c.execute(
                "INSERT INTO apps (app_id, service_id, owner_workspace, state, created_by, created_at, updated_at) VALUES (?1, ?2, 'ws-demo', 'running', 'test', 1, 1)",
                rusqlite::params![app, format!("svc-{app}")],
            )
            .expect("the App's row");
        }
        let layer = Stored {
            config: DoorConfig {
                app_id: app.into(),
                database: "ws_demo_main".into(),
                database_id: "db-1".into(),
                authenticator: "ws_demo_main_authenticator".into(),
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
        };
        door_config::upsert(&layer, 5).expect("the layer's row");
        let issuer = json!({ "app": app, "key": "phone", "issuer": "https://issuer.example/demo", "audience": "demo", "jwks": "https://keys.example/jwks.json" });
        handle(ISSUER_ADD, &Who::Owner, issuer.to_string().as_bytes(), &HashMap::new()).expect("issuer add");
    }

    /// The App's rows in each table the layer writes: live, issuers, kept.
    fn rows(app: &str) -> [i64; 3] {
        let h = k2_core::db::shared();
        let c = h.lock();
        ["app_compat", "app_identity_issuers", "app_compat_kept"].map(|t| {
            c.query_row(&format!("SELECT COUNT(*) FROM {t} WHERE app_id = ?1"), rusqlite::params![app], |r| r.get(0)).expect(t)
        })
    }

    /// Uninstalling an App clears its layer and the issuers it trusts, with
    /// the layer on and with it already off (`off` keeps them, out of force);
    /// another App's stay.
    #[test]
    fn uninstall_clears_the_issuers_on_or_off() {
        let _home = crate::test_support::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        for app in ["crm", "shop", "desk"] {
            app_with_an_issuer(app);
            assert_eq!(rows(app), [1, 1, 0], "{app}: on, with its issuer");
        }
        forget_for_uninstall("crm", "svc-crm");
        assert_eq!(rows("crm"), [0, 0, 0], "uninstalled with the layer on");

        let off = handle(OFF, &Who::Owner, json!({ "app": "shop" }).to_string().as_bytes(), &HashMap::new()).expect("off");
        assert_eq!(off["kept"], json!(true), "{off}");
        assert_eq!(rows("shop"), [0, 0, 1], "off keeps the settings and issuers out of force");
        let kept = door_config::kept("shop").expect("read").expect("kept");
        assert_eq!(kept.issuers.iter().map(|i| i.key.as_str()).collect::<Vec<_>>(), ["phone"], "the issuer is among what off kept");
        forget_for_uninstall("shop", "svc-shop");
        assert_eq!(rows("shop"), [0, 0, 0], "uninstalled with the layer already off");

        assert_eq!(rows("desk"), [1, 1, 0], "another App's stay");
    }
}

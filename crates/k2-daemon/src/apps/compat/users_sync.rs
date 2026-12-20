//! `auth.users`, the daemon-written projection of the App user store
//! (prd-app-supabase-compat-v1 §5.4; lane A).
//!
//! - One database may serve several compat Apps: its `auth.users` is the
//!   union of their users (by id; ids are K2's principal ids, kept as they
//!   are, so an imported user keeps its Supabase id).
//! - **When it is written:** at turn-on; at daemon start (the whole table is
//!   checked; a difference is logged loudly and repaired, the store wins);
//!   on `k2 app compat sync-users`; when skin.db's access generation moves
//!   (a user added, changed, disabled or removed; [`spawn_watcher`]); and
//!   for a call that makes a user ([`after_user_change`]) before it
//!   answers, so an insert that references the new id never
//!   races (a database that can't be written gets the change with a later
//!   round; the call answers all the same).
//! - `last_sign_in_at` follows a sign-in within about 2 s
//!   ([`super::sign_ins`]). On a database several compat Apps share, its one
//!   row per person shows the newest sign-in to those Apps
//!   (`auth.sessions` lists their sessions too); never to an App on another
//!   database.
//! - A removed user's row is deleted, so the App's `ON DELETE` rules fire.
//!   A disabled user is banned (`banned_until = infinity`).
//! - **Nobody else is deleted.** A person in `auth.users` whom no App lists
//!   and whom the store has no removal of
//!   ([`skin::compat::removed_users`]) is someone K2 never knew (an App
//!   moved here before its people were imported) or lost (the store put
//!   back from an older copy, the App's service made again). They can't sign
//!   in; their row, and what the App's tables hang off it, stays, and the
//!   owner hears of it once ([`told_of_unlisted`]). Turning the layer on and
//!   a database's first write stop before any change instead ([`unlisted`]).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Map, Value};
use tokio::sync::watch;

use super::pauses::Pauses;
use super::sign_ins::without_addresses;
use crate::cli_response::CliResponse;
use crate::sql::compat_ops::{self, UsersWrite};
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::skin;

/// One `auth.users` row as the daemon sends it (times in unix seconds).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UserRow {
    pub id: String,
    pub email: Option<String>,
    pub raw_app_meta_data: Value,
    pub raw_user_meta_data: Value,
    pub created_at: i64,
    pub last_sign_in_at: Option<i64>,
    pub email_confirmed: bool,
    pub banned: bool,
}

pub fn row_for(app_id: &str, u: &k2_core::skin::compat::AppUser) -> UserRow {
    let mut am: Map<String, Value> = u.app_metadata.as_object().cloned().unwrap_or_default();
    am.entry("provider").or_insert(json!("email"));
    am.entry("providers").or_insert(json!(["email"]));
    am.insert("k2_app".into(), json!(app_id));
    if let Some(r) = &u.role_name {
        am.insert("k2_role".into(), json!(r));
    }
    let mut um: Map<String, Value> = u.user_metadata.as_object().cloned().unwrap_or_default();
    if let Some(n) = u.full_name.as_ref().filter(|n| !n.trim().is_empty()) {
        um.entry("full_name").or_insert(json!(n));
    }
    UserRow {
        id: u.id.clone(),
        email: u.email.as_deref().map(str::to_lowercase),
        raw_app_meta_data: Value::Object(am),
        raw_user_meta_data: Value::Object(um),
        created_at: u.created_at,
        last_sign_in_at: u.last_sign_in_at,
        email_confirmed: u.email.is_some(),
        banned: !u.enabled,
    }
}

/// The rows a database with these compat Apps should hold: their users.
/// Ids that aren't uuids can't be `auth.users` ids: skipped and named.
fn rows_of(apps: &[super::door_config::Stored]) -> Result<(Vec<UserRow>, Vec<String>, String), String> {
    let mut rows: Vec<UserRow> = Vec::new();
    let mut skipped = Vec::new();
    let mut project = String::new();
    for s in apps {
        let app = {
            let h = k2_core::db::shared();
            let c = h.lock();
            k2_core::deploy::store::get_app(&c, &s.config.app_id).map_err(|e| e.to_string())?
        };
        let Some(app) = app else { continue };
        project = app.owner_workspace.clone();
        for u in k2_core::skin::compat::app_users(&app.service_id)? {
            if uuid::Uuid::parse_str(&u.id).is_err() {
                skipped.push(u.username.clone());
                continue;
            }
            match rows.iter_mut().find(|r| r.id == u.id) {
                Some(r) => r.last_sign_in_at = r.last_sign_in_at.max(u.last_sign_in_at),
                None => rows.push(row_for(&s.config.app_id, &u)),
            }
        }
    }
    Ok((rows, skipped, project))
}

/// One writer of a database's `auth.users` at a time, from reading the store
/// to the end of the write, so an older reading never lands on top of a newer
/// one; and which changes it has written.
pub(crate) struct Turn {
    pub(crate) lock: parking_lot::Mutex<()>,
    /// Changes so far: each is saved in the store before it counts itself.
    changes: AtomicU64,
    /// A thread of [`write_soon`] is at it.
    writing: AtomicBool,
    through: watch::Sender<Through>,
}

/// Up to which change the writes have come.
#[derive(Debug, Default, Clone, Copy)]
struct Through {
    /// All of these are in `auth.users`.
    written: u64,
    /// These had a write that failed: a later round brings them.
    given_up: u64,
}

impl Default for Turn {
    fn default() -> Turn {
        Turn { lock: Default::default(), changes: AtomicU64::new(0), writing: AtomicBool::new(false), through: watch::Sender::new(Through::default()) }
    }
}

impl Turn {
    /// Whether a change isn't in `auth.users` yet.
    fn behind(&self) -> bool {
        self.through.borrow().written < self.changes.load(Ordering::SeqCst)
    }
}

static TURNS: Mutex<BTreeMap<String, Arc<Turn>>> = Mutex::new(BTreeMap::new());

pub(crate) fn turn(db: &str) -> Arc<Turn> {
    TURNS.lock().unwrap_or_else(|e| e.into_inner()).entry(db.to_string()).or_default().clone()
}

/// The published services of these compat Apps.
fn services(apps: &[super::door_config::Stored]) -> Result<Vec<String>, String> {
    let h = k2_core::db::shared();
    let c = h.lock();
    let mut out = Vec::new();
    for s in apps {
        out.extend(k2_core::deploy::store::get_app(&c, &s.config.app_id).map_err(|e| e.to_string())?.map(|a| a.service_id));
    }
    Ok(out)
}

/// The people in a database's `auth.users` who are no user of its Apps.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Unlisted {
    pub ids: Vec<String>,
    /// How many of them K2 took off one of these Apps.
    pub removed: usize,
}

/// Who `db`'s `auth.users` holds that is no user of its Apps: the ones with
/// the layer on, `and` (the App it is being turned on for, by service), and
/// the ones it is switched off for (their people are theirs, only not
/// written). Read in the database's turn.
pub(crate) fn unlisted(db: &str, project: &str, and: Option<&str>) -> Result<Unlisted, String> {
    let live = super::door_config::for_database(db)?;
    let mut svcs = services(&live)?;
    svcs.extend(and.map(str::to_string));
    let mut known = BTreeSet::new();
    for svc in svcs.iter().chain(&services(&super::door_config::kept_for_database(db)?)?) {
        known.extend(skin::compat::app_users(svc)?.into_iter().map(|u| u.id).filter(|id| uuid::Uuid::parse_str(id).is_ok()));
    }
    let known: Vec<String> = known.into_iter().collect();
    let secrets = crate::sql::secrets::FileSecretStore::default();
    let ids = compat_ops::unlisted_users(crate::sql::routes::current_ops(), &secrets, project, db, &known).map_err(|e| e.hint().to_string())?;
    let gone: BTreeSet<String> = skin::compat::removals(&svcs)?.into_iter().map(|r| r.principal).collect();
    Ok(Unlisted { removed: ids.iter().filter(|id| gone.contains(*id)).count(), ids })
}

/// "1 person", "3 people".
pub(crate) fn people(n: usize) -> String {
    if n == 1 { "1 person".into() } else { format!("{n} people") }
}

/// Write `db`'s `auth.users` from the store and delete whom K2 removed.
/// Returns what changed. The daemon's own callers hold the turn
/// ([`sync_in_turn`]); tests call this.
#[cfg(test)]
pub(crate) fn sync_database(db: &str) -> Result<UsersWrite, String> {
    let turn = turn(db);
    let _turn = turn.lock.lock();
    let w = sync_in_turn(db, &turn)?;
    PAUSES.worked(db);
    Ok(w)
}

/// [`sync_database`] for a caller that holds the database's [`turn`].
pub(crate) fn sync_in_turn(db: &str, turn: &Turn) -> Result<UsersWrite, String> {
    // Read first: every change counted by now is in what is read next.
    let upto = turn.changes.load(Ordering::SeqCst);
    let w = write_now(db)?;
    turn.through.send_modify(|t| t.written = t.written.max(upto));
    Ok(w)
}

fn write_now(db: &str) -> Result<UsersWrite, String> {
    let apps = super::door_config::for_database(db)?;
    // The removals before the users: whoever is removed in between is still
    // among the users read, and their mark waits for the next write.
    let removals = skin::compat::removals(&services(&apps)?)?;
    let (rows, skipped, project) = rows_of(&apps)?;
    if project.is_empty() {
        return Ok(UsersWrite::default());
    }
    for u in &skipped {
        eprintln!("[compat] {db}: user {u} has no uuid id; not in auth.users");
    }
    // The first write of a database: whoever is there came before K2 knew
    // the App's people. An App in use was written before, so this never
    // stops one.
    if apps.iter().all(|s| s.users_synced_at.is_none()) {
        let u = unlisted(db, &project, None)?;
        told_of_unlisted(db, &apps, &u.ids)?;
        if !u.ids.is_empty() {
            return Err(format!("it holds {} {PRODUCT_NAME} doesn't have among the users of its Apps; nothing was changed", people(u.ids.len())));
        }
    }
    let mut gone: BTreeSet<String> = removals.iter().map(|r| r.principal.clone()).collect();
    // Still a user of an App whose layer is only switched off here: theirs.
    for svc in services(&super::door_config::kept_for_database(db)?)? {
        for u in skin::compat::app_users(&svc)? {
            gone.remove(&u.id);
        }
    }
    let gone: Vec<String> = gone.into_iter().filter(|id| uuid::Uuid::parse_str(id).is_ok()).collect();
    let json = serde_json::to_string(&rows).map_err(|e| e.to_string())?;
    let secrets = crate::sql::secrets::FileSecretStore::default();
    let mut w = compat_ops::write_users(crate::sql::routes::current_ops(), &secrets, &project, db, &json, &gone).map_err(|e| e.hint().to_string())?;
    // Carried out, also where the person stays as a user of another App on
    // this database: an old mark must not take them when that App goes. (An
    // App has one compat database.) Not cleared, it is carried out again.
    if let Err(e) = skin::compat::removals_done(&removals) {
        eprintln!("[compat] {db}: the removals carried out stay on the list: {e}");
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    for s in &apps {
        let _ = super::door_config::mark_synced(&s.config.app_id, now);
    }
    // Written is written: what can't be said about the others is logged.
    let left = if w.unlisted == 0 { Ok(Unlisted::default()) } else { unlisted(db, &project, None) };
    match left.and_then(|u| told_of_unlisted(db, &apps, &u.ids).map(|()| u.ids.len() as u64)) {
        Ok(n) => w.unlisted = n,
        Err(e) => eprintln!("[compat] {db}: who else is in auth.users couldn't be checked: {}", without_addresses(&e)),
    }
    // The session list follows with its own writer's next pass.
    super::sessions_sync::write_again(db);
    Ok(w)
}

/// A dump is about to be put back into `db` (`SqlHost::before_restore`):
/// the people in it come back with it, so no removal from before may take
/// them again. In the database's turn, so no write that read the old marks
/// is still under way.
pub(crate) fn before_restore(db: &str) {
    let turn = turn(db);
    let _turn = turn.lock.lock();
    let apps = super::door_config::for_database(db).and_then(|mut a| {
        a.extend(super::door_config::kept_for_database(db)?);
        Ok(a)
    });
    if let Err(e) = apps.and_then(|a| services(&a)).and_then(|s| skin::compat::forget_removals(&s)) {
        eprintln!("[compat] {db}: the removals from before the restore stay on the list: {e}");
    }
}

/// The App behind `service_id` leaves its database (its layer forgotten,
/// or the App uninstalled; `detach` does it), in the database's turn. A
/// removal from another App there of someone who is still this App's user
/// waits for a write that would have kept them for this App: it is carried
/// out the same way here, and they stay. Without it the next write, with
/// this App gone, would delete them and their rows in its tables. This
/// App's own removals go with it.
pub(crate) fn leaving(app_id: &str, service_id: &str, detach: impl FnOnce()) {
    let db = match super::door_config::load(app_id) {
        Ok(Some(s)) => Some(s.config.database),
        Ok(None) => super::door_config::kept(app_id).ok().flatten().map(|k| k.stored.config.database),
        Err(_) => None,
    };
    let turn = db.as_deref().map(turn);
    let _turn = turn.as_ref().map(|t| t.lock.lock());
    if let Some(db) = &db {
        let others = super::door_config::for_database(db)
            .and_then(|mut a| {
                a.extend(super::door_config::kept_for_database(db)?);
                Ok(a)
            })
            .and_then(|a| services(&a))
            .map(|s| s.into_iter().filter(|s| s != service_id).collect::<Vec<_>>());
        let theirs = skin::compat::app_users(service_id).map(|u| u.into_iter().map(|u| u.id).collect::<Vec<_>>());
        if let Err(e) = others.and_then(|o| theirs.and_then(|t| skin::compat::forget_removals_of(&o, &t))) {
            eprintln!("[compat] {db}: removals from its other Apps of {app_id}'s users stay on the list: {e}");
        }
    }
    if let Err(e) = skin::compat::forget_removals(&[service_id.to_string()]) {
        eprintln!("[compat] {app_id}: its removals stay on the list: {e}");
    }
    detach();
}

/// Record who is in `db`'s `auth.users` without being a user of its Apps,
/// and tell the owner when someone new is among them. Told is told only once
/// the notice is filed.
fn told_of_unlisted(db: &str, apps: &[super::door_config::Stored], ids: &[String]) -> Result<(), String> {
    use super::door_config::{record_unlisted, unlisted_news};
    let Some(app) = apps.first().map(|s| s.config.app_id.as_str()).filter(|_| !ids.is_empty()) else { return record_unlisted(db, ids, true) };
    if !unlisted_news(db, ids)? {
        return record_unlisted(db, ids, true);
    }
    let (n, them) = (people(ids.len()), if ids.len() == 1 { "them" } else { "each of them" });
    let body = format!(
        "auth.users in the database {db} holds {n} {PRODUCT_NAME} doesn't have among the users of its App ({app}) and didn't remove. \
         They can't sign in. {PRODUCT_NAME} leaves {them}, with everything in the database that refers to them.\n\n\
         - To see who they are: {CLI_NAME} app compat status {app} --unknown\n\
         - To let them in, import them with their ids: {CLI_NAME} app user import {app} --file users.jsonl (then --apply)\n\
         - To delete them, and what refers to them with ON DELETE CASCADE: {CLI_NAME} app compat sync-users {app} --remove-unknown {}",
        ids.len()
    );
    let told = super::super::runtime_notes::owner_notice(&format!("{db}: {n} {PRODUCT_NAME} doesn't know"), &body);
    record_unlisted(db, ids, told)
}

/// How long the answer to a call that changed a user waits for the write.
const CHANGE_WAIT: Duration = Duration::from_secs(5);

/// A change a call made, for [`settled`] to wait for.
pub(crate) struct Change {
    turn: Arc<Turn>,
    number: u64,
}

thread_local! {
    /// The changes of the call this thread is handling ([`noting`]).
    static NOTED: RefCell<Option<Vec<Change>>> = const { RefCell::new(None) };
}

/// Run a call's handler; with its answer, the changes of users it made. The
/// answer goes out once they are [`settled`].
pub(crate) fn noting<T>(handler: impl FnOnce() -> T) -> (T, Vec<Change>) {
    /// The thread goes back to the pool without a list, a panic included.
    struct Clean;
    impl Drop for Clean {
        fn drop(&mut self) {
            NOTED.set(None);
        }
    }
    let _clean = Clean;
    NOTED.set(Some(Vec::new()));
    let answer = handler();
    (answer, NOTED.take().unwrap_or_default())
}

/// Until each of `changes` is in `auth.users` (an insert that references a
/// new id works then), or is left to a later round: its database is in its
/// pause, its write failed, or [`CHANGE_WAIT`] is over. It holds no thread.
pub(crate) async fn settled(changes: Vec<Change>) {
    let all = async {
        for c in changes {
            let mut through = c.turn.through.subscribe();
            drop(through.wait_for(|t| t.written.max(t.given_up) >= c.number).await);
        }
    };
    let _ = tokio::time::timeout(CHANGE_WAIT, all).await;
}

/// A route's answer, its handler run off the async threads: what it changed
/// is [`settled`].
pub(crate) async fn answer_settled(handler: impl FnOnce() -> CliResponse + Send + 'static) -> CliResponse {
    match crate::rt::spawn_blocking(move || noting(handler)).await {
        Ok((answer, changes)) => {
            settled(changes).await;
            answer
        }
        Err(e) => CliResponse::internal_error(format!("worker join: {e}")),
    }
}

/// A call made, changed or removed a user of the App whose service is
/// `service_id`: the projection is written now. A no-op when no App with
/// that service has the layer on.
///
/// The change itself is saved already, and the call answers whatever
/// happens here. The route waits for the write before the answer goes out
/// ([`noting`], [`settled`]); this returns at once. Changes at the same
/// moment share a write, one at a time per database.
pub fn after_user_change(service_id: &str) {
    let dbs: Vec<String> = match super::door_config::all() {
        Ok(a) => {
            let h = k2_core::db::shared();
            let c = h.lock();
            a.into_iter()
                .filter(|s| k2_core::deploy::store::get_app(&c, &s.config.app_id).ok().flatten().is_some_and(|app| app.service_id == service_id))
                .map(|s| s.config.database)
                .collect()
        }
        Err(_) => return,
    };
    for db in dbs {
        let turn = turn(&db);
        let number = turn.changes.fetch_add(1, Ordering::SeqCst) + 1;
        // Counted first: a write that fails after this gives it up too.
        if PAUSES.due(&db) && write_soon(&db, &turn) {
            NOTED.with_borrow_mut(|noted| {
                if let Some(noted) = noted {
                    noted.push(Change { turn, number });
                }
            });
        }
    }
}

/// See that a thread writes `db`'s changes, one after the other until none
/// is left or a write fails: one thread per database, however many calls
/// changed something. `false`: there is none to be had.
fn write_soon(db: &str, turn: &Arc<Turn>) -> bool {
    if turn.writing.swap(true, Ordering::SeqCst) {
        // It looks once more after it said it is done.
        return true;
    }
    let (name, t) = (db.to_string(), turn.clone());
    #[cfg(test)]
    let (scoped, ops) = (k2_core::db::scoped_handle_for_test(), crate::sql::routes::current_ops());
    let work = move || loop {
        while t.behind() && PAUSES.due(&name) {
            let _turn = t.lock.lock();
            if t.behind() && PAUSES.due(&name) {
                let _ = attempt(&name, &t);
            }
        }
        t.writing.store(false, Ordering::SeqCst);
        if !(t.behind() && PAUSES.due(&name)) || t.writing.swap(true, Ordering::SeqCst) {
            return;
        }
    };
    #[cfg(test)]
    let work = move || {
        let work = || crate::sql::routes::with_test_ops(ops, work);
        match scoped {
            Some(h) => k2_core::db::with_scoped_handle(h, work),
            None => work(),
        }
    };
    let spawned = std::thread::Builder::new().name("compat-change".into()).spawn(work);
    if spawned.is_err() {
        turn.writing.store(false, Ordering::SeqCst);
    }
    spawned.is_ok()
}

/// One write with `db`'s turn held: what came of it goes to its pause and
/// the log, and a failed one leaves the change for a later round.
fn attempt(db: &str, turn: &Turn) -> Option<UsersWrite> {
    let (gen, started) = (k2_core::skin::write_generation(), Instant::now());
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sync_in_turn(db, turn))).unwrap_or_else(|_| Err("the write stopped on an internal error".into()));
    match r {
        Ok(w) => {
            // No second write of the same in the next round. The first after
            // a start stays the round's: the boot check logs it.
            if let Some(last) = WRITTEN.lock().unwrap_or_else(|e| e.into_inner()).get_mut(db) {
                *last = (gen, started);
            }
            if PAUSES.worked(db) {
                eprintln!("[compat] {db}: auth.users written again ({} added, {} changed, {} removed)", w.inserted, w.updated, w.deleted);
            }
            Some(w)
        }
        Err(e) => {
            let pause = PAUSES.failed(db, started.elapsed());
            // After the pause began: who counts itself from here on sees it.
            turn.through.send_modify(|t| t.given_up = turn.changes.load(Ordering::SeqCst));
            if let Some(pause) = pause {
                eprintln!("[compat] {db}: auth.users NOT synced, tried again from {} s on: {}", pause.as_secs(), without_addresses(&e));
            }
            None
        }
    }
}

static WATCHING: AtomicBool = AtomicBool::new(false);
/// A full check of a database at least this often, whatever changed.
const FULL_EVERY: Duration = Duration::from_secs(15 * 60);
/// When a database that fails is tried again.
static PAUSES: Pauses = Pauses::new(Duration::from_secs(5), FULL_EVERY);
/// Per database: the access generation its last full write that worked saw,
/// and when that was.
static WRITTEN: Mutex<BTreeMap<String, (u64, Instant)>> = Mutex::new(BTreeMap::new());

/// Once per daemon: three threads, each a round every 2 s.
///
/// - `compat-signouts` carries out the sign-outs a DELETE on `auth.sessions`
///   queued and rewrites the session list when it changed
///   ([`super::sessions_sync::tick`]).
/// - `compat-sign-ins` writes new sign-in times ([`super::sign_ins`]).
/// - `compat-users` first completes the store's record of sign-ins
///   ([`skin::profile::fill_sign_ins`], after the first start of a version
///   that keeps one), then writes `auth.users` ([`round`]).
pub fn spawn_watcher() {
    if WATCHING.swap(true, Ordering::SeqCst) {
        return;
    }
    let every = |name: &str, what: fn()| {
        let spawned = std::thread::Builder::new().name(name.into()).spawn(move || loop {
            let _ = std::panic::catch_unwind(what);
            std::thread::sleep(Duration::from_secs(2));
        });
        if let Err(e) = spawned {
            eprintln!("[compat] {name}: {e}");
        }
    };
    every("compat-signouts", super::sessions_sync::tick);
    every("compat-sign-ins", super::sign_ins::round);
    every("compat-users", || {
        static TOLD: Once = Once::new();
        TOLD.call_once(|| _ = std::panic::catch_unwind(notice_unmoved_metadata));
        // Who the users are doesn't wait for when they signed in: a fill
        // that fails is tried again next round, and the users are written.
        static FILL_FAILED: AtomicBool = AtomicBool::new(false);
        match skin::profile::fill_sign_ins() {
            Ok(()) => FILL_FAILED.store(false, Ordering::SeqCst),
            Err(e) if !FILL_FAILED.swap(true, Ordering::SeqCst) => eprintln!("[compat] the record of sign-ins isn't complete yet, tried again: {e}"),
            Err(_) => {}
        }
        round();
    });
}

/// One round over `auth.users`: every compat database with a change still
/// to carry over ([`after_user_change`]), or not written since
/// skin.db's access generation last moved, or in [`FULL_EVERY`] (a
/// safety net for the sign-in times). The first write after a start is
/// the boot check: a difference is logged as one. A database that fails
/// keeps its turn, after a pause that grows ([`Pauses`]).
pub(crate) fn round() {
    let Ok(all) = super::door_config::all() else { return };
    let dbs: BTreeSet<String> = all.into_iter().map(|s| s.config.database).collect();
    static TIDIED: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let mut last = TIDIED.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_none_or(|t| t.elapsed() >= FULL_EVERY) {
            *last = Some(Instant::now());
            let r = super::door_config::with_layer().and_then(|a| services(&a)).and_then(|s| skin::compat::forget_removals_but(&s));
            if let Err(e) = r {
                eprintln!("[compat] the list of removals wasn't tidied: {e}");
            }
        }
    }
    let written = || WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
    written().retain(|db, _| dbs.contains(db));
    TURNS.lock().unwrap_or_else(|e| e.into_inner()).retain(|db, t| dbs.contains(db) || Arc::strong_count(t) > 1);
    PAUSES.keep(|db| dbs.contains(db));
    let gen = k2_core::skin::write_generation();
    let due = dbs.into_iter().filter(|db| turn(db).behind() || written().get(db).is_none_or(|(g, at)| *g != gen || at.elapsed() >= FULL_EVERY)).collect();
    for db in PAUSES.ready(due) {
        let turn = turn(&db);
        // A call's own write is under way: what is still due is in the next
        // round.
        let Some(_turn) = turn.lock.try_lock() else { continue };
        if !PAUSES.due(&db) {
            continue;
        }
        let started = Instant::now();
        let Some(w) = attempt(&db, &turn) else { continue };
        let first = !written().contains_key(&db);
        if first {
            written().insert(db.clone(), (gen, started));
        }
        let n = format!("({} added, {} changed, {} removed)", w.inserted, w.updated, w.deleted);
        if first && w.changed() {
            eprintln!("[compat] {db}: auth.users differed from the App users and was repaired {n}");
        } else if first || w.changed() {
            eprintln!("[compat] {db}: auth.users in step {n}");
        }
    }
}

/// Once: tell the owner which App users' 0.46.18 `app_metadata` wasn't
/// moved to an App (they belong to more than one App, so nobody can tell
/// which App wrote it), so each App that uses it sets it again. Marked
/// told after the notice is filed; never repeated.
pub(crate) fn notice_unmoved_metadata() {
    let pairs = match k2_core::skin::compat::unmoved_metadata_to_notice() {
        Ok(p) if !p.is_empty() => p,
        Ok(_) => return,
        Err(e) => {
            eprintln!("[compat] app_metadata notice: {e}");
            return;
        }
    };
    let app_name = |svc: &str| {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::deploy::store::get_app_by_service(&conn, svc).ok().flatten().map(|a| a.app_id).unwrap_or_else(|| svc.to_string())
    };
    let lines: Vec<String> = pairs.iter().map(|p| format!("- {} · {}", app_name(&p.app_service), p.username)).collect();
    let body = format!(
        "app_metadata is now each App's own (it was one object per person, shared by every App the person belongs to). \
         These people belong to more than one App, so their old app_metadata was moved to none of them and their claims \
         carry none: set it again for each App that uses it ({CLI_NAME} app user meta <app> <user> --app-metadata '{{…}}', \
         or the App's server key).\n{}",
        lines.join("\n")
    );
    super::super::runtime_notes::owner_notice("App users' app_metadata to set again", &body);
    if let Err(e) = k2_core::skin::compat::mark_unmoved_metadata_noticed(&pairs) {
        eprintln!("[compat] app_metadata notice: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The owner hears once which App users' 0.46.18 app_metadata wasn't
    /// moved (people in more than one App), naming the App and the user.
    #[test]
    fn the_owner_hears_once_whose_app_metadata_was_not_moved() {
        use super::super::super::runtime_notes::{captured, Captured};
        let f = super::super::door::tests::fx("unmoved");
        let user = k2_core::skin::list_principals().unwrap().into_iter().find(|p| p.id == f.ann_id).unwrap().username;
        k2_core::skin::compat::record_unmoved_metadata_for_tests(&f.svc, &f.ann_id).unwrap();
        let notices = || -> Vec<String> {
            captured().into_iter().filter_map(|c| match c {
                Captured::Notice { title, body } if title == "App users' app_metadata to set again" => Some(body),
                _ => None,
            }).collect()
        };
        notice_unmoved_metadata();
        let n = notices();
        assert_eq!(n.len(), 1, "{n:?}");
        assert!(n[0].contains(&format!("- {} · {user}", f.app)), "{}", n[0]);
        notice_unmoved_metadata();
        assert_eq!(notices().len(), 1, "never twice");
    }

    #[test]
    fn a_call_s_changes_are_its_own_and_none_outlives_it() {
        let note = |number| {
            NOTED.with_borrow_mut(|n| {
                let Some(n) = n else { return false };
                n.push(Change { turn: Default::default(), number });
                true
            })
        };
        let (answer, changes) = noting(|| {
            note(1);
            note(2);
            "answer"
        });
        assert_eq!((answer, changes.iter().map(|c| c.number).collect::<Vec<_>>()), ("answer", vec![1, 2]));
        assert!(std::panic::catch_unwind(|| noting::<()>(|| panic!("in a handler"))).is_err());
        assert!(!note(3), "nobody is listening on this thread");
        assert!(noting(|| ()).1.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_waits_for_its_own_change_five_seconds_at_most() {
        let turn = Arc::new(Turn::default());
        let wait = |number| {
            let (turn, t) = (turn.clone(), tokio::time::Instant::now());
            async move {
                settled(vec![Change { turn, number }]).await;
                t.elapsed().as_secs()
            }
        };
        let later = |secs, what: fn(&mut Through)| {
            let turn = turn.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(secs)).await;
                turn.through.send_modify(what);
            });
        };
        later(1, |t| t.written = 3);
        assert_eq!(tokio::join!(wait(1), wait(3)), (1, 1), "both in one write");
        assert_eq!(wait(2).await, 0, "written already");
        later(1, |t| t.written = 3);
        later(2, |t| t.given_up = 4);
        assert_eq!(wait(4).await, 2, "another's write is none of its; a failed one ends the wait");
        assert_eq!(wait(5).await, 5, "nothing comes");
    }

    #[test]
    fn a_row_carries_the_users_metadata_and_k2s_keys() {
        let u = k2_core::skin::compat::AppUser {
            id: "11111111-1111-1111-1111-111111111111".into(),
            username: "ann".into(),
            email: Some("Ann@Example.com".into()),
            full_name: Some("Ann Lee".into()),
            enabled: false,
            created_at: 10,
            last_sign_in_at: Some(20),
            role_name: Some("staff".into()),
            app_metadata: json!({"tier": "gold", "k2_app": "spoof"}),
            user_metadata: json!({"theme": "dark"}),
        };
        let r = row_for("crm", &u);
        assert_eq!(r.email.as_deref(), Some("ann@example.com"));
        assert_eq!(r.raw_app_meta_data, json!({"tier": "gold", "k2_app": "crm", "k2_role": "staff", "provider": "email", "providers": ["email"]}));
        assert_eq!(r.raw_user_meta_data, json!({"theme": "dark", "full_name": "Ann Lee"}));
        assert!(r.banned && r.email_confirmed);
        assert_eq!((r.created_at, r.last_sign_in_at), (10, Some(20)));
    }
}

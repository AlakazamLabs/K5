//! What each agent changed: one row per successful change a request made
//! with a session's passport (`k2_core::agent_activity`, migration 0369;
//! 0.47.7; read with `GET /cli/agent-activity`, [`crate::agent_activity_read`]).
//!
//! One place, not one call per handler: the TCP dispatcher notes each
//! request after its gates ([`note_tcp`]), the body reader names the target
//! ([`note_body`]), and the answer writer says how it went ([`answered`]).
//! The session socket does all three after its dispatch ([`cell_answered`]).
//! A route added later is recorded without a line of its own.
//!
//! - **What counts:** a POST to a `/cli/*` route that answered 2xx and whose
//!   answer doesn't say it failed, was held, changed nothing or was a dry
//!   run ([`outcome`]). A `db query` whose COMMIT got no answer is one too,
//!   said as one that may be saved or not ([`answered_unknown`]). A GET
//!   can't change anything here (0.44.4), and the POST routes that only
//!   read or are the harness's own plumbing are listed in [`reads`].
//! - **Who:** the passport the request was made with. A request made with
//!   the owner token may carry the session's passport in [`HEADER`]: the
//!   row then says the agent did it with the owner's rights. The header is
//!   for this record only. No permission check reads it, and one that
//!   doesn't check out changes nothing, the request included.
//! - **Names only:** the target comes from a fixed list of keys that name
//!   things ([`NAME_KEYS`]); a setting is its name, never its value (the one
//!   value kept is a switch's on or off). A message's text, a secret, a title
//!   or a file's contents is never looked at. A URL's or a DSN's login and
//!   query are cut off, and a name that looks like a credential or holds a
//!   value the vault knows is left out ([`kept_name`]).
//! - **Cost:** nothing is written or parsed on a request. Its body (up to
//!   256 KiB; a longer one is not read) and its answer are kept as they are,
//!   and the writer thread reads the names in them and writes the rows once a
//!   second in one transaction, at shutdown, and before a read. A write that
//!   fails is tried again, less often each time; the change it is about
//!   already answered.
//!
//! Not recorded here: changes over a WebSocket (typing in a terminal, live
//! documents), answers a route writes to the socket itself (file downloads),
//! anything sent with the owner token and no header, and reads.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use k2_core::agent_activity::{self as store, Row, MAX_NAME, PROOF_CGROUP, PROOF_PASSPORT, RIGHTS_OWN, RIGHTS_OWNER};
use serde::de::{Deserialize, Deserializer, IgnoredAny, MapAccess, Visitor};
use serde_json::Value;

use crate::session_token::ValidatedHook;

/// The header an owner-token request names its session's passport in.
pub const HEADER: &str = "x-k5-acting-passport";

const FLUSH_EVERY: Duration = Duration::from_secs(1);
/// A write that keeps failing is tried again at most this far apart.
const FLUSH_BACKOFF_MAX: Duration = Duration::from_secs(60);
const PRUNE_EVERY: Duration = Duration::from_secs(3600);
/// The first prune after a start: never while the server is starting.
const PRUNE_FIRST_AFTER: Duration = Duration::from_secs(600);
/// Rows one prune step deletes; the write lock is let go between steps.
const PRUNE_BATCH: usize = 5_000;
/// The longest request body whose names are read; a longer one gives the
/// names its query has.
const MAX_BODY: usize = 256 * 1024;
/// The most bytes of bodies and answers waiting for the writer at once;
/// past it a request's are read where it is served (each at most
/// [`MAX_BODY`] or [`MAX_ANSWER`]).
const MAX_PENDING: usize = 32 << 20;
/// The most rows that wait in memory (a database that can't be written).
const MAX_WAITING: usize = 10_000;
/// An answer longer than this is not read for how it went: errors are short.
const MAX_ANSWER: usize = 256 * 1024;

// ── the request being served ─────────────────────────────────────────

/// The agent a request was made by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Acting {
    pub workspace_id: String,
    pub session_id: String,
    /// The passport's own agent name.
    pub agent: String,
    pub rights: &'static str,
    pub proof: &'static str,
}

impl Acting {
    fn of(v: &ValidatedHook, rights: &'static str) -> Acting {
        // A passport bound to its agent's cgroup got past the socket's check
        // of it. With the owner token nothing checked that: the passport only.
        let checked = rights == RIGHTS_OWN && v.agent_cgroup.is_some() && k2_core::agent_cgroup::availability().is_ok();
        Acting {
            workspace_id: v.principal.workspace_uuid.clone(),
            session_id: v.session_id.clone(),
            agent: v.principal.agent_address.trim().to_string(),
            rights,
            proof: if checked { PROOF_CGROUP } else { PROOF_PASSPORT },
        }
    }
}

/// Bytes kept for the writer to read, counted against [`MAX_PENDING`].
pub struct Held(Vec<u8>);

static PENDING: AtomicUsize = AtomicUsize::new(0);

impl Held {
    /// A copy of `raw`, when it fits in what may wait.
    fn keep(raw: &[u8]) -> Option<Held> {
        let n = raw.len();
        if PENDING.fetch_add(n, Ordering::Relaxed) + n > MAX_PENDING {
            PENDING.fetch_sub(n, Ordering::Relaxed);
            return None;
        }
        Some(Held(raw.to_vec()))
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        PENDING.fetch_sub(self.0.len(), Ordering::Relaxed);
    }
}

impl Clone for Held {
    fn clone(&self) -> Self {
        PENDING.fetch_add(self.0.len(), Ordering::Relaxed);
        Held(self.0.clone())
    }
}

impl PartialEq for Held {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for Held {}

impl std::fmt::Debug for Held {
    /// Its length only: what is in it is never shown.
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Held({} bytes)", self.0.len())
    }
}

struct Noted {
    path: String,
    who: Acting,
    names: Names,
}

tokio::task_local! {
    static CURRENT: RefCell<Option<Noted>>;
}

/// Run one TCP connection with its current request's note.
pub fn scope<F: Future>(f: F) -> impl Future<Output = F::Output> {
    CURRENT.scope(RefCell::new(None), f)
}

/// Forget the last request (the keep-alive loop, before the next).
pub fn reset() {
    let _ = CURRENT.try_with(|c| *c.borrow_mut() = None);
}

/// Note a TCP request, after the gates every request passes. `query` is the
/// effective auth query; `local` a connection from this computer.
pub fn note_tcp(method: &str, path: &str, query: &str, head: &str, owner_token: &str, local: bool) {
    if !records(method, path) {
        return;
    }
    let Some(presented) = crate::routes::http::extract_token(query).filter(|t| !t.is_empty()) else { return };
    let who = if crate::routes::http::ct_eq_token(presented, owner_token) {
        if !local {
            return;
        }
        let head = crate::routes::http::request_head(head);
        let Some(v) = crate::routes::http::extract_header(head, HEADER).and_then(crate::session_token::validate_hook) else {
            return;
        };
        Acting::of(&v, RIGHTS_OWNER)
    } else {
        // A passport is `<sid>.<secret>`; nothing else is looked up.
        if !presented.contains('.') {
            return;
        }
        let Some(v) = crate::session_token::validate_hook(presented) else { return };
        Acting::of(&v, RIGHTS_OWN)
    };
    if kept_elsewhere(path) && who.rights == RIGHTS_OWN {
        return;
    }
    let mut names = Names::default();
    names.add_params(path, crate::routes::http::parse_params("", query).iter());
    let _ = CURRENT.try_with(|c| *c.borrow_mut() = Some(Noted { path: path.to_string(), who, names }));
}

/// The agent behind the owner-token request now being served, as its header
/// says ([`HEADER`]). For a record's wording only, never a permission.
pub fn acting_with_owner_rights() -> Option<Acting> {
    CURRENT
        .try_with(|c| c.borrow().as_ref().map(|n| n.who.clone()))
        .ok()
        .flatten()
        .filter(|w| w.rights == RIGHTS_OWNER)
}

/// The current request's body: kept for the writer, which reads the names in
/// it ([`Names::settle`]).
pub fn note_body(raw: &[u8]) {
    let _ = CURRENT.try_with(|c| {
        if let Some(n) = c.borrow_mut().as_mut() {
            let path = n.path.clone();
            n.names.hold_body(&path, raw);
        }
    });
}

/// The current TCP request was answered. Writes nothing: a change waits for
/// the next flush.
pub fn answered(status: &str, body: &str) {
    let noted = CURRENT.try_with(|c| c.borrow_mut().take()).ok().flatten();
    if let Some(n) = noted {
        finish(&n.path, n.who, n.names, status, body);
    }
}

/// The request being served may have changed something or not, whatever
/// its answer: a row says so in `said`'s words.
pub fn answered_unknown(said: &'static str) {
    let noted = CURRENT.try_with(|c| c.borrow_mut().take()).ok().flatten();
    if let Some(n) = noted {
        let key = crate::workspace_roster::map_key_for_session(Some(&n.who.session_id)).unwrap_or_default();
        push(Waiting { key, path: n.path, who: n.who, names: n.names, answer: Answer::Read(Some(String::new())), at: now_ms(), said });
    }
}

/// A request on a session's own socket was answered there (one handed on to
/// TCP is noted there instead).
pub fn cell_answered(path: &str, names: Names, v: &ValidatedHook, status: &str, body: &str) {
    finish(path, Acting::of(v, RIGHTS_OWN), names, status, body);
}

/// The names in a session socket's request, before its handler takes the
/// request; `None` when it is not one that is recorded.
pub fn cell_names(method: &str, path: &str, params: &HashMap<String, String>, body: &[u8]) -> Option<Names> {
    if !records(method, path) || kept_elsewhere(path) {
        return None;
    }
    let mut names = Names::default();
    names.add_params(path, params.iter());
    names.hold_body(path, body);
    Some(names)
}

fn finish(path: &str, who: Acting, names: Names, status: &str, body: &str) {
    if !status.starts_with('2') {
        return;
    }
    // An answer the writer reads for how it went ([`outcome`]). One that
    // can't wait (too much waits already) isn't read at all: a 2xx with no
    // ref. Nothing is parsed here, on the request.
    let answer = if body.len() > MAX_ANSWER || !body.trim_start().starts_with('{') {
        Answer::Read(Some(String::new()))
    } else {
        Held::keep(body.as_bytes()).map_or(Answer::Read(Some(String::new())), Answer::Kept)
    };
    let key = crate::workspace_roster::map_key_for_session(Some(&who.session_id)).unwrap_or_default();
    push(Waiting { key, path: path.to_string(), who, names, answer, at: now_ms(), said: "" });
}

/// A request's answer, for the row's ref and whether it changed something.
#[derive(Debug, PartialEq, Eq)]
enum Answer {
    Kept(Held),
    /// [`outcome`] read already.
    Read(Option<String>),
}

/// The row of a waiting change, its names read and cleaned; `None` when the
/// answer says nothing changed. Without its session's name and the server.
fn built(w: &Waiting) -> Option<Row> {
    let reference = match &w.answer {
        Answer::Kept(h) => outcome("200 OK", &String::from_utf8_lossy(&h.0))?,
        Answer::Read(r) => r.clone()?,
    };
    let names = w.names.settled(&w.path);
    let for_another = FOR_ANOTHER.contains(&w.path.as_str());
    let acted_for = if for_another && names.agent != w.who.agent { names.agent.clone() } else { String::new() };
    // The agent it acts for is in `for`, not its target too.
    let target = names.target();
    let target = if for_another && target == names.agent { String::new() } else { target };
    Some(Row {
        at: w.at,
        workspace_id: w.who.workspace_id.clone(),
        session_id: w.who.session_id.clone(),
        what: match w.said {
            "" => verb(&w.path, &names.action),
            said => format!("{} ({said})", verb(&w.path, &names.action)),
        },
        value: names.switch_value(),
        target: kept(&target),
        acted_for: kept(&acted_for),
        reference: kept(&reference),
        rights: w.who.rights.to_string(),
        proof: w.who.proof.to_string(),
        ..Row::default()
    })
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

// ── which requests are changes ───────────────────────────────────────

/// `agent=` on these names the agent the request acts for.
const FOR_ANOTHER: &[&str] = &["/cli/done", "/cli/agent/complete"];

fn records(method: &str, path: &str) -> bool {
    method.eq_ignore_ascii_case("POST") && path.starts_with("/cli/") && !reads(path)
}

/// The vault writes its own row for every use and change, with the agent
/// and its session on it. Only one made with the owner's rights, where that
/// row says `owner`, is written here too.
fn kept_elsewhere(path: &str) -> bool {
    path.starts_with("/cli/vault/")
}

/// POST routes that change nothing a person would ask about: reads that
/// take a body, previews and checks, and the calls a harness or a client
/// makes by itself (hooks, cursors, presence, read marks).
fn reads(path: &str) -> bool {
    const READS: &[&str] = &[
        "agent-templates/diff",
        "agents/editor-context",
        "agents/lock",
        "agents/save-session-id",
        "agents/unlock",
        "app/domain/check",
        "app/links/check",
        "app/pairing/check",
        "app/push/check",
        "app/validate",
        "awareness/publish",
        "canonical/detect-state",
        "checkin",
        "clone/preview",
        "compute/verify",
        "db/doctor",
        "db/query",
        "docs/claim",
        "docs/cursor",
        "docs/lease",
        "docs/leave",
        "docs/view",
        "domains/refresh",
        "events",
        "folder-trust/status",
        "fs/resolve-links",
        "fs/search-tree",
        "fs/untitled-name",
        "git-tools/recheck",
        "heartbeat/active-projects",
        "heartbeat/check",
        "heartbeat/preview-schedule",
        "heartbeat/show-sessions",
        "home-chat/ack",
        "home-chat/typing",
        "home-chat/view",
        "link-preview/fetch",
        "mail/attachments",
        "mail/doctor",
        "mail/domain/check",
        "onboarding/agents-md-generate-enabled",
        "onboarding/harness-fanout-enabled",
        "organization/bulletin/read",
        "project-group/read",
        "projects/touch-interaction",
        "projects/touch-interaction-clear",
        "session/complete",
        "session/set-surfaced",
        "sim/screenshot",
        "sim/wait",
        "skills/list",
        "terminal/log",
        "terminal/pin-size",
        "terminal/resize",
        "terminal/scroll",
        "terminal/set-focus",
        "thread/catchup",
        "thread/read",
        "thread/read-all",
        "usage/limits/refresh",
        "usage/subscriptions/refresh",
        "window-state/set",
        "workspace/session-get",
        "zen/garden/check",
        "zen/widget/check",
        "zen/widget/folder/check",
        "zen/widget/preview",
        "zen/widget/run",
        "zen/widget/shot",
    ];
    path.strip_prefix("/cli/").is_some_and(|p| READS.binary_search(&p).is_ok() || p.starts_with("agent-activity"))
}

/// How the change reads in the list: the route's words (`/cli/workspace/set`
/// is `workspace set`), and the request's `action` when it names one.
fn verb(path: &str, action: &str) -> String {
    let p = path.strip_prefix("/cli/").unwrap_or(path).trim_matches('/');
    let words = match p {
        "workspace/msg" => "msg".to_string(),
        "project-group/msg" => "project msg".to_string(),
        "db/sql" => "db query".to_string(),
        _ => p.replace('/', " "),
    };
    let one = !action.is_empty()
        && action.len() <= 32
        && action.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.'));
    if one && !words.ends_with(action) {
        format!("{words} {action}")
    } else {
        words
    }
}

/// Did it change something? `Some(ref)` with the id of what it made (empty
/// when the answer names none); `None` for a refusal, a failure, a dry run,
/// something held for a person, or an answer that says nothing changed.
fn outcome(status: &str, body: &str) -> Option<String> {
    if !status.starts_with('2') {
        return None;
    }
    if body.len() > MAX_ANSWER || !body.trim_start().starts_with('{') {
        return Some(String::new());
    }
    let Ok(Value::Object(v)) = serde_json::from_str::<Value>(body) else { return Some(String::new()) };
    let is = |k: &str, want: bool| v.get(k).and_then(Value::as_bool) == Some(want);
    let failed = is("ok", false)
        || is("success", false)
        || v.get("error").is_some_and(|e| !e.is_null())
        || is("changed", false)
        || is("held", true)
        || is("dryRun", true)
        || is("dry_run", true)
        || v.get("status").and_then(Value::as_str) == Some("held");
    if failed {
        return None;
    }
    const IDS: &[&str] = &["deliveryId", "jobId", "requestId", "request_id", "runId", "run", "messageId", "id"];
    const THINGS: &[&str] = &["job", "request", "message", "item", "ticket", "reminder", "run", "post"];
    let id = |o: &serde_json::Map<String, Value>| {
        IDS.iter().find_map(|k| o.get(*k).and_then(Value::as_str)).filter(|s| token_shaped(s)).map(str::to_string)
    };
    let nested = || THINGS.iter().find_map(|k| v.get(*k).and_then(Value::as_object).and_then(id));
    Some(id(&v).or_else(nested).unwrap_or_default())
}

// ── names ────────────────────────────────────────────────────────────

/// Keys that name a thing, the most telling first. A key that can hold
/// words of any kind (text, title, why, note, value, url, label …) is not
/// here and must never be: a row holds names, not content.
const NAME_KEYS: &[&str] = &[
    "target",
    "to",
    "name",
    "handle",
    "app",
    "garden",
    "widget",
    "branch",
    "file",
    "path",
    "domain",
    "host",
    "zone",
    "database",
    "db",
    "table",
    "workspace",
    "user",
    "username",
    "member",
    "channel",
    "room",
    "group",
    "addr",
    "address",
    "session",
    "sessionId",
    "agent",
    "node",
    "job",
    "id",
];
/// The names among them that may have spaces; any other is kept only as one
/// word, so a sentence sent under a name is left out.
const SPACED: &[&str] = &["name", "file", "path", "workspace", "garden", "widget", "group"];
/// Routes that set settings: the target is the settings' names, never a
/// value. Any route with a `settings` or `config` part is one
/// ([`is_settings`]); these are named too.
const SETTINGS: &[&str] = &["/cli/workspace/set", "/cli/settings/update"];

/// A route that sets settings or configuration ([`SETTINGS`], or a path with a
/// `settings` or `config` part: `/cli/app/config`, `/cli/mail/config/set`,
/// `/cli/compliance/settings`, …).
fn is_settings(path: &str) -> bool {
    SETTINGS.contains(&path) || path.split('/').any(|p| matches!(p, "settings" | "config"))
}
/// The most settings named in one row.
const MAX_FIELDS: usize = 6;

/// The names a request gives.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Names {
    /// The best name so far, by its place in [`NAME_KEYS`].
    best: Option<(usize, String)>,
    fields: BTreeSet<String>,
    /// The fields set to on or off ([`Flag`]): only that, never a value.
    flags: HashMap<String, bool>,
    /// `value=` beside `field=` in a query or a form, when it is on or off.
    flag_param: Option<bool>,
    /// The request's body, until the writer reads it ([`Names::settled`]).
    pending: Option<Held>,
    agent: String,
    action: String,
}

impl Names {
    /// Keep a request's body for the writer. A body over [`MAX_BODY`], or one
    /// that can't wait because too much waits already, is not read: the names
    /// the query has are the row's. Nothing is parsed here, on the request.
    fn hold_body(&mut self, _path: &str, raw: &[u8]) {
        if raw.len() <= MAX_BODY {
            self.pending = Held::keep(raw);
        }
    }

    /// These names with the kept body read.
    fn settled(&self, path: &str) -> Names {
        let mut n = Names { pending: None, ..self.clone_without_body() };
        if let Some(h) = &self.pending {
            n.add_body(path, &h.0);
        }
        n
    }

    fn clone_without_body(&self) -> Names {
        Names {
            best: self.best.clone(),
            fields: self.fields.clone(),
            flags: self.flags.clone(),
            flag_param: self.flag_param,
            pending: None,
            agent: self.agent.clone(),
            action: self.action.clone(),
        }
    }

    /// `true` | `false`: the change set one switch (an on/off setting) to that;
    /// else empty.
    fn switch_value(&self) -> String {
        let mut each = self.fields.iter();
        let (Some(field), None) = (each.next(), each.next()) else { return String::new() };
        if !is_switch(field) {
            return String::new();
        }
        self.flags.get(field).copied().or(self.flag_param).map(|on| on.to_string()).unwrap_or_default()
    }

    fn target(&self) -> String {
        if !self.fields.is_empty() {
            let mut names: Vec<&str> = self.fields.iter().take(MAX_FIELDS).map(String::as_str).collect();
            if self.fields.len() > MAX_FIELDS {
                names.push("…");
            }
            return clip(&names.join(", "));
        }
        self.best.as_ref().map(|(_, v)| v.clone()).unwrap_or_default()
    }

    fn add(&mut self, key: &str, value: &str) {
        let value = value.trim();
        if value.is_empty() {
            return;
        }
        match key {
            "agent" if token_shaped(value) => self.agent = kept(value),
            "action" => self.action = value.to_string(),
            _ => {}
        }
        let Some(rank) = NAME_KEYS.iter().position(|k| *k == key) else { return };
        let one_line = !value.contains(['\n', '\r', '\t']) && value.chars().count() <= 4096;
        if !one_line || !(SPACED.contains(&key) || token_shaped(value)) {
            return;
        }
        // A URL's login and query never; a credential never.
        let value = kept(value);
        if value.is_empty() {
            return;
        }
        if self.best.as_ref().is_none_or(|(r, _)| rank < *r) {
            self.best = Some((rank, value));
        }
    }

    fn add_several(&mut self, key: &str, first: Option<&str>, n: usize) {
        let before = self.best.clone();
        if let Some(first) = first {
            self.add(key, first);
        }
        if let (true, Some((_, v))) = (n > 1 && self.best != before, self.best.as_mut()) {
            v.push_str(&format!(" +{}", n - 1));
        }
    }

    fn add_params<'a>(&mut self, path: &str, params: impl Iterator<Item = (&'a String, &'a String)>) {
        let settings = is_settings(path);
        for (k, v) in params {
            if !settings {
                self.add(k, v);
            } else if k == "field" && token_shaped(v) && !kept(v).is_empty() {
                self.fields.insert(kept(v));
            } else if k == "value" {
                self.flag_param = flag_of_text(v);
            }
        }
    }

    fn add_body(&mut self, path: &str, raw: &[u8]) {
        if raw.len() > MAX_BODY {
            return;
        }
        let Ok(s) = std::str::from_utf8(raw) else { return };
        let s = s.trim_start();
        if !s.starts_with('{') {
            // A form. Anything else (an upload) has no keys of ours.
            if raw.len() <= MAX_ANSWER && s.contains('=') {
                self.add_params(path, crate::routes::http::parse_form_body(raw).iter());
            }
            return;
        }
        if is_settings(path) {
            if let Ok(SettingNames(names)) = serde_json::from_str(s) {
                for (k, flag) in names.iter().filter(|(k, _)| !NOT_A_SETTING.contains(&k.as_str()) && token_shaped(k)) {
                    let k = kept(k);
                    if k.is_empty() {
                        continue;
                    }
                    if let Flag(Some(on)) = flag {
                        self.flags.insert(k.clone(), *on);
                    }
                    self.fields.insert(k);
                }
            }
            return;
        }
        let Ok(Named(picked)) = serde_json::from_str(s) else { return };
        for (k, v) in &picked {
            match v {
                Scalar::Text(v) => self.add(k, v),
                // Several (a mail's people): the first, and how many more.
                Scalar::Several(first, n) => self.add_several(k, first.as_deref(), *n),
                Scalar::Skip => {}
            }
        }
    }
}

/// The members of a JSON body whose key names a thing, each as at most one
/// short string ([`Scalar`]). Every other value is skipped as it is read,
/// never copied.
struct Named(Vec<(String, Scalar)>);

/// The longest string a name is read from.
const MAX_SCALAR: usize = 4096;

/// A member's value as a name may come from it: a short string or a number;
/// for a list, its first such and how many there are. Anything else, and a
/// longer string, is skipped without a copy.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Scalar {
    Text(String),
    Several(Option<String>, usize),
    Skip,
}

impl<'de> Deserialize<'de> for Scalar {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Scalar;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("any value")
            }
            fn visit_str<E>(self, s: &str) -> Result<Scalar, E> {
                Ok(if s.len() <= MAX_SCALAR { Scalar::Text(s.to_string()) } else { Scalar::Skip })
            }
            fn visit_i64<E>(self, n: i64) -> Result<Scalar, E> {
                Ok(Scalar::Text(n.to_string()))
            }
            fn visit_u64<E>(self, n: u64) -> Result<Scalar, E> {
                Ok(Scalar::Text(n.to_string()))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Scalar, E> {
                Ok(Scalar::Skip)
            }
            fn visit_bool<E>(self, _: bool) -> Result<Scalar, E> {
                Ok(Scalar::Skip)
            }
            fn visit_unit<E>(self) -> Result<Scalar, E> {
                Ok(Scalar::Skip)
            }
            fn visit_none<E>(self) -> Result<Scalar, E> {
                Ok(Scalar::Skip)
            }
            fn visit_seq<S: serde::de::SeqAccess<'de>>(self, mut q: S) -> Result<Scalar, S::Error> {
                let first = match q.next_element::<Scalar>()? {
                    None => return Ok(Scalar::Several(None, 0)),
                    Some(Scalar::Text(t)) => Some(t),
                    Some(_) => None,
                };
                let mut n = 1;
                while q.next_element::<IgnoredAny>()?.is_some() {
                    n += 1;
                }
                Ok(Scalar::Several(first, n))
            }
            fn visit_map<M: MapAccess<'de>>(self, mut m: M) -> Result<Scalar, M::Error> {
                while m.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(Scalar::Skip)
            }
        }
        d.deserialize_any(V)
    }
}

impl<'de> Deserialize<'de> for Named {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Named;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut m: M) -> Result<Named, M::Error> {
                let mut out = Vec::new();
                while let Some(k) = m.next_key::<String>()? {
                    if k == "action" || NAME_KEYS.contains(&k.as_str()) {
                        out.push((k, m.next_value()?));
                    } else {
                        m.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(Named(out))
            }
        }
        d.deserialize_map(V)
    }
}

/// A settings body's names: the keys of its `fields`, else its own. The
/// values are skipped as they are read.
struct SettingNames(Vec<(String, Flag)>);

impl<'de> Deserialize<'de> for SettingNames {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = SettingNames;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut m: M) -> Result<SettingNames, M::Error> {
                let (mut own, mut fields) = (Vec::new(), None);
                while let Some(k) = m.next_key::<String>()? {
                    if k == "fields" {
                        fields = Some(m.next_value::<HashMap<String, Flag>>()?.into_iter().collect());
                    } else {
                        let flag = m.next_value::<Flag>()?;
                        own.push((k, flag));
                    }
                }
                Ok(SettingNames(fields.unwrap_or(own)))
            }
        }
        d.deserialize_map(V)
    }
}

/// What a settings request says besides the settings.
/// A setting's value read only for whether it is on or off: `true`, `false`,
/// 1, 0, or a short word that says so ([`flag_of_text`]). Any other value is
/// skipped as it is read, never copied.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Flag(Option<bool>);

impl<'de> Deserialize<'de> for Flag {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Flag;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("any value")
            }
            fn visit_bool<E>(self, b: bool) -> Result<Flag, E> {
                Ok(Flag(Some(b)))
            }
            fn visit_i64<E>(self, n: i64) -> Result<Flag, E> {
                Ok(Flag(matches!(n, 0 | 1).then_some(n == 1)))
            }
            fn visit_u64<E>(self, n: u64) -> Result<Flag, E> {
                Ok(Flag(matches!(n, 0 | 1).then_some(n == 1)))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Flag, E> {
                Ok(Flag(None))
            }
            fn visit_str<E>(self, s: &str) -> Result<Flag, E> {
                Ok(Flag(flag_of_text(s)))
            }
            fn visit_unit<E>(self) -> Result<Flag, E> {
                Ok(Flag(None))
            }
            fn visit_none<E>(self) -> Result<Flag, E> {
                Ok(Flag(None))
            }
            fn visit_seq<S: serde::de::SeqAccess<'de>>(self, mut q: S) -> Result<Flag, S::Error> {
                while q.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Flag(None))
            }
            fn visit_map<M: MapAccess<'de>>(self, mut m: M) -> Result<Flag, M::Error> {
                while m.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(Flag(None))
            }
        }
        d.deserialize_any(V)
    }
}

/// On or off, as a setting's text says it.
fn flag_of_text(s: &str) -> Option<bool> {
    match s {
        "true" | "1" | "on" | "yes" => Some(true),
        "false" | "0" | "off" | "no" => Some(false),
        _ => None,
    }
}

/// The settings that are a switch: on or off and nothing else.
pub const SWITCHES: &[&str] = &[
    "agent_enabled",
    "pinned",
    "heartbeat_enabled",
    "worktree_mode",
    "use_session_stream",
    "allow_remote_instruct",
    "dns_manage_enabled",
    "agents_can_create_connections",
    "api_skip_permissions",
    "mobile_tab_enabled",
];

/// A switch: one of [`SWITCHES`], or a setting named `…_enabled` / `…Enabled`.
pub fn is_switch(key: &str) -> bool {
    SWITCHES.contains(&key) || key.ends_with("_enabled") || key.ends_with("Enabled")
}

const NOT_A_SETTING: &[&str] = &["fields", "field", "value", "values", "project", "project_path", "project_id", "workspace", "token", "app", "key", "name"];

/// A name as a row may keep it ([`kept_name`]), at most [`MAX_NAME`]
/// characters: cleaned first, cut after, so a long secret is never cut short
/// of what finds it.
fn kept(s: &str) -> String {
    clip(&kept_name(s))
}

/// A name as a row may keep it: no control character, terminal escape or
/// invisible format character ([`plain_text`]), no login, query or fragment of
/// a URL or a DSN ([`without_secrets`]), and nothing at all when it looks like
/// a credential or holds a value the vault knows.
fn kept_name(s: &str) -> String {
    let s = without_secrets(&plain_text(s));
    if s.is_empty() || k2_core::secret_paths::looks_like_credential(&s) {
        return String::new();
    }
    let masked = k2_core::redaction::redact(&s);
    if masked != s {
        return String::new();
    }
    s
}

/// `s` without control characters, terminal escape sequences (CSI and OSC)
/// and the invisible format characters that reorder or hide text (bidi
/// controls, zero-width characters).
fn plain_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' {
            match it.peek() {
                // CSI: up to its final byte.
                Some('[') => {
                    it.next();
                    for c in it.by_ref() {
                        if ('\u{40}'..='\u{7e}').contains(&c) {
                            break;
                        }
                    }
                }
                // OSC: up to BEL or ST.
                Some(']') => {
                    it.next();
                    while let Some(c) = it.next() {
                        if c == '\u{7}' || (c == '\u{1b}' && it.peek() == Some(&'\\')) {
                            if c == '\u{1b}' {
                                it.next();
                            }
                            break;
                        }
                    }
                }
                _ => {
                    it.next();
                }
            }
            continue;
        }
        if c.is_control() || is_format(c) {
            continue;
        }
        out.push(c);
    }
    out
}

/// Unicode format characters that reorder or hide text: bidi embeddings,
/// overrides, isolates and marks, zero-width characters, the soft hyphen
/// and the byte order mark.
fn is_format(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

/// `s` without what may carry a credential, in every part of it (split at
/// white space and commas): every URL's login (`scheme://user:password@`, a
/// password with `/`, `?` or `#` in it too), every query and fragment, and a
/// DSN's login with no scheme (`user:password@host`).
fn without_secrets(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut part = String::new();
    for c in s.chars() {
        if c.is_whitespace() || c == ',' {
            out.push_str(&scrub(&part));
            part.clear();
            out.push(c);
        } else {
            part.push(c);
        }
    }
    out.push_str(&scrub(&part));
    out
}

/// [`without_secrets`] of one part with no white space or comma.
fn scrub(p: &str) -> String {
    // Each URL's login: from its `://` to the last `@` before the next `://`.
    let mut s = p.to_string();
    let mut from = 0;
    while let Some(i) = s[from..].find("://").map(|i| from + i + 3) {
        let next = s[i..].find("://").map_or(s.len(), |j| i + j);
        match s[i..next].rfind('@') {
            Some(at) => {
                s.replace_range(i..=i + at, "");
                from = i;
            }
            None => from = i,
        }
    }
    // A query or a fragment, anywhere.
    if let Some(q) = s.find(['?', '#']) {
        s.truncate(q);
    }
    // `user:password@host` with no scheme; an email address has no `:`.
    if !s.contains("://") {
        if let Some((login, host)) = s.rsplit_once('@') {
            if login.contains(':') {
                return host.to_string();
            }
        }
    }
    s
}

/// One word of ordinary characters.
fn token_shaped(s: &str) -> bool {
    !s.is_empty() && s.len() <= 512 && !s.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// At most [`MAX_NAME`] characters; a long path keeps its end.
fn clip(s: &str) -> String {
    let s = s.trim();
    let n = s.chars().count();
    if n <= MAX_NAME {
        return s.to_string();
    }
    if s.contains('/') {
        return format!("…{}", s.chars().skip(n + 1 - MAX_NAME).collect::<String>());
    }
    format!("{}…", s.chars().take(MAX_NAME - 1).collect::<String>())
}

// ── waiting rows and the writer ──────────────────────────────────────

/// A row before its session's and target's names are looked up, which the
/// writer does.
struct Waiting {
    key: String,
    path: String,
    who: Acting,
    names: Names,
    answer: Answer,
    at: i64,
    /// How it went, when its answer can't say ([`answered_unknown`]).
    said: &'static str,
}

impl Waiting {
    /// This row with its kept body and answer read, so nothing it holds counts
    /// against [`MAX_PENDING`] any more.
    fn settled(self) -> Waiting {
        let answer = match &self.answer {
            Answer::Kept(h) => Answer::Read(outcome("200 OK", &String::from_utf8_lossy(&h.0))),
            Answer::Read(r) => Answer::Read(r.clone()),
        };
        Waiting { names: self.names.settled(&self.path), answer, ..self }
    }
}

static WAITING: Mutex<Vec<Waiting>> = Mutex::new(Vec::new());
/// One writer at a time, so a read that flushed sees every row before it.
static WRITER: Mutex<()> = Mutex::new(());
static DROPPED: AtomicU64 = AtomicU64::new(0);

fn push(w: Waiting) {
    let mut g = WAITING.lock().unwrap_or_else(|p| p.into_inner());
    if g.len() >= MAX_WAITING {
        drop(g);
        // Said once per thousand: the database hasn't taken a row for long.
        if DROPPED.fetch_add(1, Ordering::Relaxed).is_multiple_of(1000) {
            k2_core::log_debug!("[agent-activity] {MAX_WAITING} rows wait for the database; newer ones are not kept");
        }
        return;
    }
    g.push(w);
}

/// Write the waiting rows. On an error they wait for the next try.
pub fn flush() -> Result<(), String> {
    let _one = WRITER.lock().unwrap_or_else(|p| p.into_inner());
    let batch = std::mem::take(&mut *WAITING.lock().unwrap_or_else(|p| p.into_inner()));
    if batch.is_empty() {
        return Ok(());
    }
    let written = match k2_core::db::try_shared() {
        Some(db) => {
            let server = server_address();
            let rows: Vec<Row> = batch.iter().filter_map(|w| finished(w, &server)).collect();
            let conn = db.lock();
            let done = store::insert(&conn, &rows).map_err(|e| e.to_string());
            if done.is_ok() {
                let mut touched = TOUCHED.lock().unwrap_or_else(|p| p.into_inner());
                touched.extend(rows.iter().map(|r| r.workspace_id.clone()));
            }
            done
        }
        None => Err("the database isn't open".to_string()),
    };
    if written.is_err() {
        // Read now what was kept: a database that is down never holds bodies.
        let batch: Vec<Waiting> = batch.into_iter().map(Waiting::settled).collect();
        let mut g = WAITING.lock().unwrap_or_else(|p| p.into_inner());
        let newer = std::mem::replace(&mut *g, batch);
        g.extend(newer);
        if g.len() > MAX_WAITING {
            let over = g.len() - MAX_WAITING;
            g.truncate(MAX_WAITING);
            DROPPED.fetch_add(over as u64, Ordering::Relaxed);
            k2_core::log_debug!("[agent-activity] {over} newer rows not kept: {MAX_WAITING} wait for the database");
        }
    }
    written
}

/// The workspaces with rows written since the last prune: the only ones that
/// can have gone over [`store::MAX_PER_WORKSPACE`].
static TOUCHED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// The waiting row with its session's kind and name and the server; every
/// name cleaned ([`kept_name`]). `None`: nothing changed.
fn finished(w: &Waiting, server: &str) -> Option<Row> {
    let mut r = built(w)?;
    (r.session_kind, r.session_name) = session_name(&r.workspace_id, &r.session_id, &w.key, &w.who.agent);
    r.session_name = kept(&r.session_name);
    r.server = server.to_string();
    Some(r)
}

/// A session's kind and its own name: a sidecar's or a heartbeat's, a job's.
fn session_name(ws: &str, session_id: &str, key: &str, agent: &str) -> (String, String) {
    if let Some(job) = agent.strip_prefix("job:") {
        return ("job".into(), job.to_string());
    }
    if key.is_empty() {
        return ("unknown".into(), String::new());
    }
    let lane = crate::start_record::lane(ws, key);
    match lane.split_once(' ') {
        Some((kind, name)) => (kind.to_string(), name.to_string()),
        // A person's terminal: the login that opened it, `owner` for the owner.
        None if lane == "terminal" => {
            let opener = k2_core::session::SessionId::parse(session_id).and_then(|id| crate::session_origin::opener(&id)).unwrap_or_default();
            (lane, opener.strip_prefix("login:").unwrap_or(&opener).to_string())
        }
        None if lane == "sidecar" => {
            let name = sidecar_handle(ws, session_id, key).unwrap_or_default();
            (lane, name)
        }
        None => (lane, String::new()),
    }
}

/// [`session_name`] of a session as it runs now.
pub fn live_session_name(ws: &str, session_id: &str) -> (String, String) {
    let key = crate::workspace_roster::map_key_for_session(Some(session_id)).unwrap_or_default();
    session_name(ws, session_id, &key, "")
}

/// The name a tab's chat answers at (`reviewer` of `ws/reviewer`), as the
/// roster shows it.
fn sidecar_handle(ws: &str, session_id: &str, key: &str) -> Option<String> {
    let s = crate::v2_session_map::lookup_by_session_id(&k2_core::session::SessionId::parse(session_id)?)?;
    let cwd = s.cwd.as_ref()?.to_string_lossy().into_owned();
    let conversation = crate::v2_spawn::conversation_id_for_agent(key, &cwd, s.program.as_deref(), &s.args);
    let pane = key.strip_prefix("tab-").unwrap_or(key);
    let ck = k2_core::workspace_session_handles::conversation_key_for(conversation.as_deref(), pane);
    k2_core::db::read(|conn| k2_core::sidecar::handle_read_only(conn, ws, &ck))
}

/// This server's address, or empty with no name of its own.
pub fn server_address() -> String {
    k2_core::tunnel::config::load()
        .ok()
        .map(|c| c.subdomain.trim().to_ascii_lowercase())
        .filter(|l| !l.is_empty())
        .map(|l| k2_core::tunnel::names::this_primary_host(&l))
        .unwrap_or_default()
}

/// Remove old rows and the oldest over a workspace's cap, a batch at a time,
/// the write lock let go between batches. Nothing is locked for writing when
/// there is nothing to remove.
fn prune() {
    let Some(db) = k2_core::db::try_shared() else { return };
    let now = now_ms();
    let mut gone = 0;
    if k2_core::db::read(|conn| store::has_old(conn, now)).unwrap_or(false) {
        loop {
            let n = match store::prune_old(&db.lock(), now, PRUNE_BATCH) {
                Ok(n) => n,
                Err(e) => {
                    k2_core::log_debug!("[agent-activity] old rows not removed: {e}");
                    break;
                }
            };
            gone += n;
            if n < PRUNE_BATCH {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let touched = std::mem::take(&mut *TOUCHED.lock().unwrap_or_else(|p| p.into_inner()));
    for ws in touched {
        if k2_core::db::read(|conn| store::count(conn, &ws)).unwrap_or(0) <= store::MAX_PER_WORKSPACE {
            continue;
        }
        loop {
            let n = store::prune_over(&db.lock(), &ws, store::MAX_PER_WORKSPACE, PRUNE_BATCH).unwrap_or(0);
            gone += n;
            if n < PRUNE_BATCH {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    if gone > 0 {
        k2_core::log_debug!("[agent-activity] {gone} old rows removed");
    }
}

/// Is a prune due: never in the first [`PRUNE_FIRST_AFTER`] of a start, then
/// every [`PRUNE_EVERY`].
fn prune_due(since_start: Duration, since_last: Option<Duration>) -> bool {
    since_start >= PRUNE_FIRST_AFTER && since_last.is_none_or(|t| t >= PRUNE_EVERY)
}

/// The wait before the next try of a write that failed `failures` times in a
/// row: a second, doubling, at most [`FLUSH_BACKOFF_MAX`].
fn flush_wait(failures: u32) -> Duration {
    FLUSH_EVERY.saturating_mul(1u32 << failures.min(6)).min(FLUSH_BACKOFF_MAX)
}

/// Write waiting rows once a second and remove old ones once an hour, not
/// at a start. The last write, at shutdown, is `daemon_main`'s.
pub fn spawn_writer() {
    let spawned = std::thread::Builder::new().name("k2-agent-activity".into()).spawn(|| {
        let started = std::time::Instant::now();
        let mut pruned: Option<std::time::Instant> = None;
        let mut failures: u32 = 0;
        loop {
            match flush() {
                Ok(()) => failures = 0,
                Err(e) => {
                    if failures == 0 {
                        k2_core::log_debug!("[agent-activity] rows not written (kept, tried again less often): {e}");
                    }
                    failures = failures.saturating_add(1);
                }
            }
            if prune_due(started.elapsed(), pruned.map(|t| t.elapsed())) {
                prune();
                pruned = Some(std::time::Instant::now());
            }
            std::thread::sleep(if failures == 0 { FLUSH_EVERY } else { flush_wait(failures) });
        }
    });
    if let Err(e) = spawned {
        k2_core::log_debug!("[agent-activity] the writer did not start: {e}");
    }
}

#[cfg(test)]
#[path = "agent_activity_tests.rs"]
mod tests;

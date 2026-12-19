//! The self-learning spam filter of hosted mail: Stalwart's classifier and
//! the per-server switch for it (the route is
//! [`super::spam_filter`]).
//!
//! Two rules decide everything here: never touch what an owner set, and
//! never guess.
//!
//! - **A server that trained stays as it is.** An update writes nothing to a
//!   mail server whose classifier trained, or may have ([`history`]): it runs
//!   in [`FilterMode::Before`] until a person picks a mode, and the owner is
//!   told once. Only where nothing was learned for certain does it start in
//!   [`FilterMode::Learning`].
//! - **The ledger** ([`Record::held`]). Each setting changed here has an
//!   entry: the value it had (`was`), ours (`ours`), and the one about to be
//!   written (`next`), saved BEFORE the write. Whatever happens in between,
//!   the next run compares the entry with the live value ([`settle`]) and
//!   finishes or undoes. A live value that is neither is somebody else's:
//!   it stays, in every mode, from then on ([`Record::theirs`]). Only a value
//!   still at Stalwart's default is ever taken; one that merely equals ours
//!   is the owner's.
//! - **An older version could come back** until an update is confirmed, so
//!   nothing is written before that (`update_routes::confirmed`). The record
//!   is a key of its own in `app_settings`, which older versions leave alone.
//!
//! The mail server is restarted for one thing only, a start-over, and only
//! while the person who asked for it waits ([`start_over_now`]): mail can't be
//! reached meanwhile. No update, no change of mode and no later run does it.
//!
//! One run at a time: the mail server's latch within this process, a file
//! lock across processes, both let go when a run fails.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::defaults::{str_field, writable_body};
use super::jmap::{ListError, StalwartClient};

const P: &str = "[mail/self-learning]";

// ── The modes ───────────────────────────────────────────────────────────

/// The per-server switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FilterMode {
    /// As the mail server had it: Stalwart's own settings and model.
    Before,
    /// The model is off: no verdicts, no examples.
    Off,
    /// It learns from what people mark; its verdict scores 0.
    Learning,
    /// Its verdict counts, but never reaches the spam line by itself.
    On,
}

impl FilterMode {
    pub fn as_str(self) -> &'static str {
        match self {
            FilterMode::Before => "before",
            FilterMode::Off => "off",
            FilterMode::Learning => "learning",
            FilterMode::On => "on",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "before" => Some(FilterMode::Before),
            "off" => Some(FilterMode::Off),
            "learning" => Some(FilterMode::Learning),
            "on" => Some(FilterMode::On),
            _ => None,
        }
    }
}

/// The mode of a server whose classifier never trained, when nobody chose.
pub const DEFAULT_FILTER_MODE: FilterMode = FilterMode::Learning;

/// The examples of each kind `on` needs, and the classifier trains from.
pub const MIN_SAMPLES: u64 = 200;
/// `on` also needs the smaller kind to be at least 1/this of the larger.
pub const MAX_RATIO: u64 = 3;

/// Stalwart 0.16.25's defaults for what its training needs, and how long it
/// keeps an example (180 days).
pub const STOCK_MIN_SAMPLES: u64 = 100;
pub const STOCK_HOLD_MS: i64 = 15_552_000_000;

/// The classifier's settings every server in `learning` or `on` gets:
/// (field, Stalwart's default, ours). It trains from enough of both kinds,
/// and only from what people mark: not from block-list hits or traps (its
/// own verdicts), and not from a reply or a saved contact, which a sender
/// can bring about.
pub fn safe_fields() -> [(&'static str, Value, Value); 6] {
    [
        ("minHamSamples", json!(STOCK_MIN_SAMPLES), json!(MIN_SAMPLES)),
        ("minSpamSamples", json!(STOCK_MIN_SAMPLES), json!(MIN_SAMPLES)),
        ("learnSpamFromRblHits", json!(2), json!(0)),
        ("learnSpamFromTraps", json!(true), json!(false)),
        (LEARN_FROM_REPLY, json!(true), json!(false)),
        (LEARN_FROM_CARD, json!(true), json!(false)),
    ]
}
const LEARN_FROM_REPLY: &str = "learnHamFromReply";
const LEARN_FROM_CARD: &str = "learnHamFromCard";

/// The verdict's tags: (tag, the spam rules' score, the most `on` gives it).
/// `PROB_SPAM_UNCERTAIN` is 0 everywhere.
pub const TAGS: [(&str, f64, f64); 6] = [
    ("PROB_SPAM_HIGH", 8.0, 4.0),
    ("PROB_SPAM_MEDIUM", 6.0, 3.0),
    ("PROB_SPAM_LOW", 2.0, 2.0),
    ("PROB_HAM_LOW", -2.0, -2.0),
    ("PROB_HAM_MEDIUM", -6.0, -6.0),
    ("PROB_HAM_HIGH", -8.0, -8.0),
];
/// How far below the server's spam line a verdict alone stays in `on`.
const BELOW_THE_LINE: f64 = 1.0;

const MODEL: &str = "model";

/// Stalwart 0.16.25's default model (written when a person turns on a
/// classifier that was found off).
pub fn stock_model() -> Value {
    json!({
        "@type": "FtrlFh",
        "featureL2Normalize": true,
        "featureLogScale": true,
        "parameters": { "alpha": 2.0, "beta": 1.0, "l1Ratio": 0.001, "l2Ratio": 0.0001, "numFeatures": "20" },
    })
}

fn model_off() -> Value {
    json!({ "@type": "Disabled" })
}

fn is_off(model: &Value) -> bool {
    str_field(model, "@type") == Some("Disabled")
}

/// Stalwart's own value for a setting; `None` for the model, which has no
/// single one.
fn stock(key: &str) -> Option<Value> {
    let field = safe_fields().into_iter().find(|f| f.0 == key).map(|f| f.1);
    field.or_else(|| TAGS.iter().find(|t| t.0 == key).map(|t| json!(t.1)))
}

/// Same JSON value; numbers compare by value (`100` == `100.0`).
fn same(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

// ── The record ──────────────────────────────────────────────────────────

/// One setting changed here (the module's doc: the ledger).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Held {
    /// What it was, for [`FilterMode::Before`].
    pub was: Value,
    /// Ours, known to be live at some point.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ours: Option<Value>,
    /// About to be written, or written without an answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<Value>,
}

/// How far a "start over" got; each step may run twice, none is skipped.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "step")]
pub enum StartOver {
    /// Remove the examples nobody marked.
    Examples,
    /// Have the stored model deleted.
    Reset,
    /// The task that deletes it; then the mail server must let go of the copy
    /// in its memory, which takes a restart.
    Unload { task: String },
    /// It was restarted: it is still to answer, without the old model.
    Restarted,
}

/// Everything kept about the filter on this server.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Record {
    /// The first look is done.
    pub looked: bool,
    /// It had trained by then, or may have: `before` is open to this server.
    pub kept: bool,
    /// The mode a person chose (`None`: nobody did, [`mode_of`]).
    pub mode: Option<FilterMode>,
    /// The mode is still to be put on the mail server, all or in part.
    pub due: bool,
    pub held: BTreeMap<String, Held>,
    /// Settings found with somebody else's value: never written again.
    pub theirs: BTreeSet<String>,
    /// Something was written that the mail server has not loaded yet.
    pub reload_due: bool,
    /// Since when (unix seconds) the mail server learns from marks only.
    pub marks_since: Option<i64>,
    pub start_over: Option<StartOver>,
    /// The owner is still to be told of the modes.
    pub notice_due: bool,
}

impl Record {
    /// Is anything left to do for this record?
    pub fn unfinished(&self) -> bool {
        !self.looked || self.due || self.reload_due || self.notice_due || self.start_over.is_some() || self.held.values().any(|h| h.next.is_some())
    }

    /// Is a start-over only waiting for the mail server's next restart?
    pub fn awaits_restart(&self) -> bool {
        matches!(self.start_over, Some(StartOver::Unload { .. }))
    }
}

/// The mode a server runs: what a person chose; else `before` while nothing
/// is changed (not looked yet, or kept), else the default.
pub fn mode_of(r: &Record) -> FilterMode {
    r.mode.unwrap_or(if !r.looked || r.kept { FilterMode::Before } else { DEFAULT_FILTER_MODE })
}

const RECORD_KEY: &str = "hostmail.self_learning_filter";
const WINDOWS_KEY: &str = "hostmail.self_learning_filter.imports";

fn setting(key: &str) -> Result<Option<String>, String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    match conn.query_row("SELECT value FROM app_settings WHERE key = ?1", [key], |r| r.get::<_, Option<String>>(0)) {
        Ok(v) => Ok(v),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(format!("the filter's record can't be read: {e}")),
    }
}

/// The record. One that can't be read is an Err, never an empty one: nothing
/// is changed then.
pub fn load() -> Result<Record, String> {
    match setting(RECORD_KEY)? {
        None => Ok(Record::default()),
        Some(s) => serde_json::from_str(&s).map_err(|e| format!("the filter's record is damaged: {e}")),
    }
}

pub(crate) fn save(r: &Record) -> Result<(), String> {
    let text = serde_json::to_string(r).map_err(|e| format!("the filter's record: {e}"))?;
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT OR REPLACE INTO app_settings (key, value) VALUES (?1, ?2)", rusqlite::params![RECORD_KEY, text])
        .map(|_| ())
        .map_err(|e| format!("the filter's record can't be written: {e}"))
}

// ── Mail that was brought in ────────────────────────────────────────────

/// While `mail import` fills a Junk folder Stalwart takes every message as
/// marked by its mailbox's person. These times say when, so none of it
/// counts as a mark (unix seconds).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    pub from: i64,
    pub to: i64,
}

/// A window is open for this long past its last message, so an import that
/// dies leaves no hole.
const WINDOW_AHEAD: i64 = 86_400;
/// Windows older than this are dropped (Stalwart keeps examples 180 days;
/// the margin covers a longer time set by hand), and at most this many kept.
const WINDOW_KEEP: i64 = 400 * 86_400;
const WINDOWS_MAX: usize = 500;

pub fn windows() -> Result<Vec<Window>, String> {
    match setting(WINDOWS_KEY)? {
        None => Ok(Vec::new()),
        Some(s) => serde_json::from_str(&s).map_err(|e| format!("the filter's import times are damaged: {e}")),
    }
}

fn change_windows(now: i64, change: impl FnOnce(&mut Vec<Window>)) -> Result<(), String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let stored: Option<String> = match conn.query_row("SELECT value FROM app_settings WHERE key = ?1", [WINDOWS_KEY], |r| r.get(0)) {
        Ok(v) => v,
        Err(rusqlite::Error::QueryReturnedNoRows) => None,
        Err(e) => return Err(format!("the filter's import times can't be read: {e}")),
    };
    let mut all: Vec<Window> = match stored {
        None => Vec::new(),
        Some(s) => serde_json::from_str(&s).map_err(|e| format!("the filter's import times are damaged: {e}"))?,
    };
    all.retain(|w| w.to >= now - WINDOW_KEEP);
    change(&mut all);
    if all.len() > WINDOWS_MAX {
        all.drain(..all.len() - WINDOWS_MAX);
    }
    let text = serde_json::to_string(&all).map_err(|e| e.to_string())?;
    conn.execute("INSERT OR REPLACE INTO app_settings (key, value) VALUES (?1, ?2)", rusqlite::params![WINDOWS_KEY, text])
        .map(|_| ())
        .map_err(|e| format!("the filter's import times can't be written: {e}"))
}

/// An import into a Junk folder, noted before its first message.
pub struct ImportWindow {
    now: Window,
}

impl ImportWindow {
    pub fn open() -> Result<Self, String> {
        let at = now_secs();
        let w = Window { from: at, to: at + WINDOW_AHEAD };
        change_windows(at, |all| all.push(w))?;
        Ok(ImportWindow { now: w })
    }

    /// Before each message: the window still covers it.
    pub fn keep(&mut self) -> Result<(), String> {
        let at = now_secs();
        if at < self.now.to - WINDOW_AHEAD / 2 {
            return Ok(());
        }
        self.set(Window { from: self.now.from, to: at + WINDOW_AHEAD }, at)
    }

    /// The import is over. When this fails the window only stays too long.
    pub fn close(mut self) -> Result<(), String> {
        let at = now_secs();
        self.set(Window { from: self.now.from, to: at }, at)
    }

    fn set(&mut self, to: Window, at: i64) -> Result<(), String> {
        let was = self.now;
        change_windows(at, |all| match all.iter_mut().find(|w| **w == was) {
            Some(w) => *w = to,
            None => all.push(to),
        })?;
        self.now = to;
        Ok(())
    }
}

/// One message moved through `mail spam train`: an agent may do that, so it
/// is no person's mark.
pub fn note_trained_by_command() -> Result<(), String> {
    let at = now_secs();
    change_windows(at, |all| all.push(Window { from: at, to: at }))
}

// ── Counting examples ───────────────────────────────────────────────────

/// Training examples Stalwart holds, by where they came from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SampleCounts {
    /// What people marked in a mailbox since the mail server learns from
    /// marks only. What counts for `on`.
    pub person_ham: u64,
    pub person_spam: u64,
    /// In a mailbox, but from before that: a reply or a saved contact taught
    /// it too, and Stalwart doesn't say which.
    pub earlier_ham: u64,
    pub earlier_spam: u64,
    /// Learned at delivery (block lists, traps): in no mailbox.
    pub auto_ham: u64,
    pub auto_spam: u64,
    /// Brought in with `mail import`, or through `mail spam train`.
    pub imported_ham: u64,
    pub imported_spam: u64,
}

/// A window covers an example made this long before or after it: the two
/// clocks are the same machine's, the write takes a moment.
const WINDOW_PAD: i64 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    Auto,
    Imported,
    Mailbox { created: i64 },
}

/// `x:SpamClassifier.holdSamplesFor` in ms; loud when it is absent.
pub fn hold_ms(classifier: &Value) -> Result<i64, String> {
    classifier
        .get("holdSamplesFor")
        .and_then(Value::as_i64)
        .filter(|ms| *ms > 0)
        .ok_or_else(|| "x:SpamClassifier has no holdSamplesFor".to_string())
}

/// Where one example came from. Its `expiresAt` is when it was made plus the
/// hold; one that can't be read is loud.
fn origin(sample: &Value, hold_ms: i64, windows: &[Window], pad: i64) -> Result<Origin, String> {
    if sample.get("accountId").is_none_or(Value::is_null) {
        return Ok(Origin::Auto);
    }
    let expires = str_field(sample, "expiresAt")
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
        .ok_or_else(|| format!("x:SpamTrainingSample/get: example {} has no readable expiresAt", sample["id"]))?;
    let created = expires.timestamp() - hold_ms / 1000;
    if windows.iter().any(|w| created >= w.from - pad && created <= w.to + pad) {
        return Ok(Origin::Imported);
    }
    Ok(Origin::Mailbox { created })
}

fn is_spam(sample: &Value) -> Result<bool, String> {
    sample.get("isSpam").and_then(Value::as_bool).ok_or_else(|| format!("x:SpamTrainingSample/get: example {} has no isSpam", sample["id"]))
}

/// Count the examples (pure). `since`: [`Record::marks_since`].
pub fn count_samples(samples: &[Value], hold_ms: i64, windows: &[Window], since: Option<i64>) -> Result<SampleCounts, String> {
    let mut c = SampleCounts::default();
    for s in samples {
        let (ham, spam) = match origin(s, hold_ms, windows, WINDOW_PAD)? {
            Origin::Auto => (&mut c.auto_ham, &mut c.auto_spam),
            Origin::Imported => (&mut c.imported_ham, &mut c.imported_spam),
            Origin::Mailbox { created } if since.is_some_and(|t| created >= t) => (&mut c.person_ham, &mut c.person_spam),
            Origin::Mailbox { .. } => (&mut c.earlier_ham, &mut c.earlier_spam),
        };
        *(if is_spam(s)? { spam } else { ham }) += 1;
    }
    Ok(c)
}

/// May this server go `on`? `Err` says what is missing.
pub fn on_allowed(r: &Record, c: &SampleCounts) -> Result<(), String> {
    if r.marks_since.is_none() {
        let own = [LEARN_FROM_REPLY, LEARN_FROM_CARD].into_iter().filter(|f| r.theirs.contains(*f)).collect::<Vec<_>>();
        return Err(if own.is_empty() {
            format!("the self-learning filter has to be in learning first: from then on it learns only from what people mark, and {MIN_SAMPLES} of each kind are needed")
        } else {
            format!("this mail server is set by hand to learn from replies or contacts too ({}), so what people marked can't be counted", own.join(", "))
        });
    }
    let (ham, spam) = (c.person_ham, c.person_spam);
    if ham < MIN_SAMPLES || spam < MIN_SAMPLES {
        return Err(format!(
            "since it learns from marks only, people have marked {ham} messages Not junk and {spam} Junk; \
             it needs {MIN_SAMPLES} of each before it may move mail"
        ));
    }
    if ham.min(spam) * MAX_RATIO < ham.max(spam) {
        return Err(format!(
            "the self-learning filter's examples are lopsided ({ham} Not junk, {spam} Junk); the smaller \
             kind must be at least a third of the larger before it may move mail"
        ));
    }
    Ok(())
}

// ── The mail server ─────────────────────────────────────────────────────

/// What is asked of the mail server. Production = [`StalwartClient`].
pub trait FilterApi {
    fn ping(&self) -> Result<(), String>;
    fn classifier(&self) -> Result<Value, String>;
    fn classifier_set(&self, patch: Value) -> Result<(), String>;
    /// `x:SpamSettings`.
    fn spam_settings(&self) -> Result<Value, String>;
    fn tags(&self) -> Result<Vec<Value>, ListError>;
    fn tag_set(&self, id: &str, body: Value) -> Result<(), String>;
    fn reload(&self) -> Result<(), String>;
    /// Does the classifier give a verdict on a message to `to`, so is there a
    /// model? `false` proves nothing (an uncertain verdict scores 0).
    fn gives_a_verdict(&self, to: &str) -> Result<bool, String>;
    fn samples(&self) -> Result<Vec<Value>, ListError>;
    fn samples_delete(&self, ids: &[String]) -> Result<(), String>;
    fn accounts(&self) -> Result<Vec<Value>, ListError>;
    fn domains(&self) -> Result<Vec<Value>, ListError>;
    /// Queue the task that deletes the stored model; its id.
    fn reset_queue(&self) -> Result<String, String>;
    fn task_done(&self, id: &str) -> Result<bool, String>;
}

impl FilterApi for StalwartClient {
    fn ping(&self) -> Result<(), String> {
        StalwartClient::ping(self)
    }
    fn classifier(&self) -> Result<Value, String> {
        self.spam_classifier_get()
    }
    fn classifier_set(&self, patch: Value) -> Result<(), String> {
        self.spam_classifier_update(patch)
    }
    fn spam_settings(&self) -> Result<Value, String> {
        self.spam_settings_get()
    }
    fn tags(&self) -> Result<Vec<Value>, ListError> {
        self.registry_all("SpamTag", None)
    }
    fn tag_set(&self, id: &str, body: Value) -> Result<(), String> {
        self.registry_update("SpamTag", id, body)
    }
    fn reload(&self) -> Result<(), String> {
        self.action_reload_settings()
    }
    fn gives_a_verdict(&self, to: &str) -> Result<bool, String> {
        self.spam_classifier_gives_a_verdict(to)
    }
    fn samples(&self) -> Result<Vec<Value>, ListError> {
        self.registry_all("SpamTrainingSample", Some(&["accountId", "isSpam", "expiresAt"]))
    }
    fn samples_delete(&self, ids: &[String]) -> Result<(), String> {
        self.spam_samples_delete(ids)
    }
    fn accounts(&self) -> Result<Vec<Value>, ListError> {
        self.registry_all("Account", Some(&["@type", "name", "domainId", "createdAt", "encryptionAtRest"]))
    }
    fn domains(&self) -> Result<Vec<Value>, ListError> {
        self.registry_all("Domain", Some(&["name", "createdAt"]))
    }
    fn reset_queue(&self) -> Result<String, String> {
        self.queue_spam_classifier_reset()
    }
    fn task_done(&self, id: &str) -> Result<bool, String> {
        self.task_is_done(id)
    }
}

/// What the mail server has now, by setting.
#[derive(Debug, Clone)]
struct Live {
    /// Only settings the mail server has: a tag its rules don't bring yet,
    /// or a field its version doesn't know, is absent.
    values: BTreeMap<String, Value>,
    tags: BTreeMap<String, Value>,
    /// The lowest score that moves, refuses or drops a message.
    line: f64,
    classifier: Value,
}

/// One tag's value: its score, or all of it when it isn't a score.
fn tag_value(tag: &Value) -> Value {
    match (str_field(tag, "@type"), tag.get("score").filter(|s| s.is_number())) {
        (Some("Score"), Some(score)) => score.clone(),
        _ => writable_body(tag),
    }
}

/// `scoreSpam`, or a lower score that refuses or drops (0: not in use).
fn spam_line(settings: &Value) -> Result<f64, String> {
    let read = |k: &str| settings.get(k).and_then(Value::as_f64).ok_or_else(|| format!("x:SpamSettings has no {k}"));
    let limits = [read("scoreReject")?, read("scoreDiscard")?];
    Ok(limits.into_iter().filter(|s| *s > 0.0).fold(read("scoreSpam")?, f64::min))
}

fn read_live(api: &dyn FilterApi) -> Result<Live, String> {
    let classifier = api.classifier()?;
    let line = spam_line(&api.spam_settings()?)?;
    let all = api.tags().map_err(|e| e.to_string())?;
    let mut values = BTreeMap::new();
    for key in safe_fields().map(|f| f.0).into_iter().chain([MODEL]) {
        if let Some(v) = classifier.get(key) {
            values.insert(key.to_string(), v.clone());
        }
    }
    let mut tags = BTreeMap::new();
    for (name, ..) in TAGS {
        if let Some(t) = all.iter().find(|t| str_field(t, "tag") == Some(name)) {
            values.insert(name.to_string(), tag_value(t));
            tags.insert(name.to_string(), t.clone());
        }
    }
    if !values.contains_key(MODEL) {
        return Err("x:SpamClassifier has no model".into());
    }
    Ok(Live { values, tags, line, classifier })
}

// ── The first look ──────────────────────────────────────────────────────

/// The recipient that is no mailbox: the model's general guess.
const NO_MAILBOX: &str = "postmaster@localhost";

/// What can be shown about a classifier found on a mail server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum History {
    /// It was off: a person's choice.
    Off,
    /// It never trained, so its verdict never counted: why.
    NeverTrained(String),
    /// It trained, or that can't be ruled out: why.
    MayHaveTrained(String),
}

fn at(v: &Value, key: &str) -> Option<i64> {
    str_field(v, key).and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map(|t| t.timestamp())
}

/// A store younger than this, set up here within it, can be shown never to
/// have trained: Stalwart's first automatic training comes a whole
/// `trainFrequency` after it starts (0.16.25, `task_manager::scheduler`: with
/// no model the first one is due one period on), 12 hours as shipped.
pub const FRESH_SECS: i64 = 3600;
/// Stalwart's `trainFrequency` as shipped (ms).
const STOCK_TRAIN_FREQUENCY_MS: i64 = 43_200_000;
/// At most this many mailboxes' models are asked; with more, it is kept.
pub const MAX_ASKED: usize = 50;

/// Did this classifier ever train? Stalwart keeps nothing K5 could read that
/// says so (the model and its time are in its own store and memory), so it
/// counts as trained, and stays as it is, unless all of this holds:
/// `set_up_now`: this is the first look, made at the end of K5's own set-up of
/// the mail server, before any mailbox or mail could reach it (a model can be
/// trained by hand in the first minutes, and its answer on a test message can
/// be uncertain, so nothing later shows it never learned); the store is younger than [`FRESH_SECS`] (every mailbox and
/// domain in it, and its set-up here); its training settings, schedule and
/// keeping time are Stalwart's own, so no training was due yet; every list
/// read whole; no mailbox with encryption at rest; fewer than 100 examples of
/// one kind; and the model gives no verdict, asked for no mailbox and for each
/// mailbox (at most [`MAX_ASKED`], stopping at the first verdict). Anything
/// missing, cut short or unknown counts as trained. `Err`: the mail server
/// couldn't be asked (look again).
pub fn history(api: &dyn FilterApi, classifier: &Value, installed_at: Option<i64>, now: i64, set_up_now: bool) -> Result<History, String> {
    let may = |why: &str| Ok(History::MayHaveTrained(why.to_string()));
    if classifier.get(MODEL).is_some_and(is_off) {
        return Ok(History::Off);
    }
    if !set_up_now {
        return may(&format!("only a mail server looked at as {PRODUCT_NAME} sets it up can be shown never to have learned"));
    }
    let stock = hold_ms(classifier) == Ok(STOCK_HOLD_MS)
        && classifier.get("trainFrequency").and_then(Value::as_i64) == Some(STOCK_TRAIN_FREQUENCY_MS)
        && ["minHamSamples", "minSpamSamples"].iter().all(|f| classifier.get(f).and_then(Value::as_u64) == Some(STOCK_MIN_SAMPLES));
    if !stock {
        return may("its training settings were changed");
    }
    macro_rules! list {
        ($call:expr) => {
            match $call {
                Ok(l) => l,
                Err(ListError::Read(e)) => return Err(e),
                Err(ListError::Incomplete(e)) => return may(&e),
            }
        };
    }
    let Some(installed_at) = installed_at else { return may("when hosted mail was set up here isn't known") };
    let accounts = list!(api.accounts());
    if let Some(why) = hides_samples(&accounts) {
        return may(&why);
    }
    let domains = list!(api.domains());
    let mut oldest = installed_at;
    for row in accounts.iter().chain(&domains) {
        let Some(made) = at(row, "createdAt") else { return may("the mail server doesn't say how old its data is") };
        oldest = oldest.min(made);
    }
    if domains.is_empty() || !(0..FRESH_SECS).contains(&(now - oldest)) {
        return may("only a mail server set up within the hour can be shown never to have learned");
    }
    // The model itself: Stalwart doesn't show it, but it answers. It learns
    // per mailbox, so each is asked with its own address, and once with none.
    let mut asked = vec![NO_MAILBOX.to_string()];
    for a in accounts.iter().filter(|a| str_field(a, "@type") == Some("User")) {
        let domain = domains.iter().find(|d| d.get("id") == a.get("domainId")).and_then(|d| str_field(d, "name"));
        match (str_field(a, "name"), domain) {
            (Some(name), Some(domain)) => asked.push(format!("{name}@{domain}")),
            _ => return may(&format!("mailbox {} has no address to ask its model with", a["id"])),
        }
    }
    if asked.len() > MAX_ASKED + 1 {
        return may(&format!("{} mailboxes, more than the {MAX_ASKED} whose model is asked", asked.len() - 1));
    }
    for to in &asked {
        if api.gives_a_verdict(to)? {
            return may(&format!("it gives a verdict on mail to {to}, so it has a trained model"));
        }
    }
    let (mut ham, mut spam) = (0u64, 0u64);
    for s in &list!(api.samples()) {
        *(if is_spam(s)? { &mut spam } else { &mut ham }) += 1;
    }
    if ham < STOCK_MIN_SAMPLES || spam < STOCK_MIN_SAMPLES {
        Ok(History::NeverTrained(format!("set up within the hour, {ham} ham and {spam} spam examples")))
    } else {
        may(&format!("{ham} ham and {spam} spam examples"))
    }
}

/// Can one of these accounts keep examples out of the count? A mailbox with
/// encryption at rest: Stalwart deletes its examples after the training they
/// were used in. One that doesn't say counts too; a group has no mail.
pub fn hides_samples(accounts: &[Value]) -> Option<String> {
    if accounts.is_empty() {
        return Some("the mail server lists no mailbox at all".into());
    }
    accounts.iter().find_map(|a| {
        let encryption = a.get("encryptionAtRest").and_then(|e| str_field(e, "@type"));
        match (str_field(a, "@type"), encryption) {
            (Some("Group"), _) | (Some("User"), Some("Disabled")) => None,
            (Some("User"), Some(_)) => Some(format!("mailbox {} has encryption at rest, so its examples can be gone after use", a["id"])),
            _ => Some(format!("mailbox {} doesn't say whether it has encryption at rest", a["id"])),
        }
    })
}

// ── The ledger ──────────────────────────────────────────────────────────

/// Compare every entry with what the mail server has: a write that landed
/// is ours now, one that didn't is forgotten, and a value that is neither is
/// somebody else's from here on.
fn settle(r: &mut Record, live: &Live) {
    let mut held = BTreeMap::new();
    for (key, mut h) in std::mem::take(&mut r.held) {
        let now = live.values.get(&key);
        let is = |v: &Option<Value>| now.zip(v.as_ref()).is_some_and(|(a, b)| same(a, b));
        if is(&h.next) {
            h.ours = h.next.take();
        } else if is(&h.ours) {
            h.next = None;
        } else if h.ours.is_none() && now.is_some_and(|v| same(v, &h.was)) {
            continue; // never written
        } else {
            // The model is what a mode means, so a person choosing one may
            // change it again; every other setting is theirs to keep.
            if key != MODEL {
                r.theirs.insert(key);
            }
            continue;
        }
        if !h.ours.as_ref().is_some_and(|o| same(o, &h.was)) {
            held.insert(key, h);
        }
    }
    r.held = held;
}

/// What each setting should be for the record's mode, only where it may be
/// changed and isn't so already.
fn writes(r: &mut Record, live: &Live) -> BTreeMap<String, Value> {
    let mode = mode_of(r);
    let mut want: BTreeMap<String, Value> = BTreeMap::new();
    match mode {
        FilterMode::Before => want.extend(r.held.iter().map(|(k, h)| (k.clone(), h.was.clone()))),
        FilterMode::Off => {
            want.insert(MODEL.into(), model_off());
        }
        FilterMode::Learning | FilterMode::On => {
            let most = (live.line - BELOW_THE_LINE).max(0.0);
            let fields = safe_fields().into_iter().map(|(k, _, ours)| (k, ours));
            let scores = TAGS.into_iter().map(|(k, _, on)| (k, json!(if mode == FilterMode::On { on.min(most) } else { 0.0 })));
            for (key, value) in fields.chain(scores) {
                let Some(now) = live.values.get(key) else { continue };
                if r.theirs.contains(key) {
                    continue;
                }
                if r.held.contains_key(key) || stock(key).is_some_and(|s| same(&s, now)) {
                    want.insert(key.into(), value);
                } else {
                    r.theirs.insert(key.into());
                }
            }
            if live.values.get(MODEL).is_some_and(is_off) {
                let back = r.held.get(MODEL).map(|h| h.was.clone()).filter(|m| !is_off(m));
                want.insert(MODEL.into(), back.unwrap_or_else(stock_model));
            }
        }
    }
    want.retain(|k, v| live.values.get(k).is_none_or(|now| !same(now, v)));
    want.retain(|k, _| live.values.contains_key(k));
    want
}

/// One run's surroundings.
pub struct Run<'a> {
    pub api: &'a dyn FilterApi,
    pub save: &'a mut dyn FnMut(&Record) -> Result<(), String>,
    /// Restart the mail server: only with a person waiting for a start-over.
    pub restart: Option<&'a mut dyn FnMut() -> Result<(), String>>,
    pub windows: Vec<Window>,
    /// `mail_server.installed_at`.
    pub installed_at: Option<i64>,
    /// This run comes at the end of K5's own set-up of the mail server.
    pub set_up_now: bool,
    pub now: i64,
    /// Between two looks at something the mail server is doing.
    pub pause: Duration,
    pub lines: Vec<String>,
    /// How long the mail server was away for its restart.
    pub away: Option<Duration>,
    /// Why it stopped before its end.
    pub stopped: Option<String>,
}

/// How long a run waits between two looks, and how many looks it takes
/// before it leaves the rest for later (a minute in all; tests wait less).
const PAUSE: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 500 });
const LOOKS: u32 = 120;

impl Run<'_> {
    fn say(&mut self, line: impl std::fmt::Display) {
        self.lines.push(format!("{P} {line}"));
    }

    /// Everything that is owed, as far as it goes. Stops at the first thing
    /// that can't be read or recorded; the record then says what is left.
    pub fn go(&mut self, r: &mut Record) {
        if let Err(e) = self.steps(r) {
            self.say(format!("stopped, the rest follows later: {e}"));
            self.stopped = Some(e);
        }
    }

    fn steps(&mut self, r: &mut Record) -> Result<(), String> {
        let mut live = read_live(self.api)?;
        if !r.looked {
            self.look(r, &live)?;
        }
        let was = r.clone();
        settle(r, &live);
        if !r.due && mode_of(r) == FilterMode::On && !writes(r, &live).is_empty() {
            self.say(format!("the spam line is {} now: the scores follow", live.line));
            r.due = true;
        }
        self.note_marks(r, &live);
        if *r != was {
            (self.save)(r)?;
        }
        if r.due || r.reload_due {
            live = self.apply(r, live)?;
            self.note_marks(r, &live);
            (self.save)(r)?;
        }
        if r.start_over.is_some() {
            self.start_over(r, &live)?;
        }
        Ok(())
    }

    /// Once: what was this server's filter before?
    fn look(&mut self, r: &mut Record, live: &Live) -> Result<(), String> {
        match history(self.api, &live.classifier, self.installed_at, self.now, self.set_up_now)? {
            History::Off => {
                self.say("the classifier is off: left so");
                r.mode.get_or_insert(FilterMode::Off);
            }
            History::NeverTrained(why) => {
                self.say(format!("never trained ({why})"));
                r.due = true;
            }
            History::MayHaveTrained(why) => {
                self.say(format!("left as it is ({why})"));
                r.kept = true;
                r.notice_due = r.mode.is_none();
            }
        }
        r.looked = true;
        (self.save)(r)
    }

    /// Since when does the mail server learn from marks only?
    fn note_marks(&self, r: &mut Record, live: &Live) {
        let marks_only = [LEARN_FROM_REPLY, LEARN_FROM_CARD].iter().all(|f| live.values.get(*f) == Some(&json!(false)));
        if !marks_only {
            r.marks_since = None;
        } else if !r.reload_due {
            r.marks_since.get_or_insert(self.now);
        }
    }

    /// Put the mode on the mail server. Returns what it has afterwards.
    fn apply(&mut self, r: &mut Record, live: Live) -> Result<Live, String> {
        let mode = mode_of(r);
        let todo = writes(r, &live);
        for (key, value) in &todo {
            let now = live.values.get(key).cloned().unwrap_or(Value::Null);
            r.held.entry(key.clone()).or_insert(Held { was: now, ours: None, next: None }).next = Some(value.clone());
        }
        r.reload_due |= !todo.is_empty();
        // Before the first write, and no write without it.
        (self.save)(r)?;

        // The scores first: a model is turned on only with them in place.
        let mut failed = false;
        for (name, tag) in live.tags.iter().filter(|(n, _)| todo.contains_key(*n)) {
            let (id, value) = (str_field(tag, "id").unwrap_or_default(), &todo[name]);
            let mut body = writable_body(tag);
            body["score"] = value.clone();
            match self.api.tag_set(id, body) {
                Ok(()) => self.say(format!("{name} {} → {value} ({})", live.values[name], mode.as_str())),
                Err(e) => {
                    failed = true;
                    self.say(format!("{name}: FAILED: {e}"));
                }
            }
        }
        let patch: serde_json::Map<String, Value> = todo.iter().filter(|(k, _)| !live.tags.contains_key(*k)).map(|(k, v)| (k.clone(), v.clone())).collect();
        if failed && patch.get(MODEL).is_some_and(|m| !is_off(m)) {
            self.say("the model stays off until the scores are in place");
        } else if !patch.is_empty() {
            let what = patch.iter().map(|(k, v)| format!("{k} {v}")).collect::<Vec<_>>().join(", ");
            match self.api.classifier_set(Value::Object(patch)) {
                Ok(()) => self.say(format!("{what} ({})", mode.as_str())),
                Err(e) => self.say(format!("{what}: FAILED: {e}")),
            }
        }

        // What did the mail server really take?
        let live = read_live(self.api)?;
        settle(r, &live);
        (self.save)(r)?;
        if r.reload_due {
            self.api.reload().map_err(|e| format!("the settings are saved, but the mail server refused to load them: {e}"))?;
            r.reload_due = false;
        }
        let missing = TAGS.iter().filter(|t| !live.values.contains_key(t.0)).map(|t| t.0).collect::<Vec<_>>();
        if matches!(mode, FilterMode::Learning | FilterMode::On) && !missing.is_empty() {
            self.say(format!("{} not in the mail server's rules yet", missing.join(", ")));
        } else if writes(r, &live).is_empty() {
            r.due = false;
            if !r.theirs.is_empty() {
                self.say(format!("set by hand, left alone: {}", r.theirs.iter().cloned().collect::<Vec<_>>().join(", ")));
            }
        }
        Ok(live)
    }

    /// Drop what it learned: the examples nobody marked, the stored model,
    /// and the copy the mail server works with, which only a restart drops
    /// (0.16.25 loads a model at its start and after a training).
    fn start_over(&mut self, r: &mut Record, live: &Live) -> Result<(), String> {
        while let Some(step) = r.start_over.clone() {
            r.start_over = match step {
                StartOver::Examples => {
                    let hold = hold_ms(&live.classifier)?;
                    let mut ids = Vec::new();
                    for s in &self.api.samples().map_err(|e| e.to_string())? {
                        if !matches!(origin(s, hold, &self.windows, 0)?, Origin::Mailbox { .. }) {
                            ids.push(str_field(s, "id").ok_or("an example without an id")?.to_string());
                        }
                    }
                    if !ids.is_empty() {
                        self.api.samples_delete(&ids)?;
                    }
                    self.say(format!("start over: {} examples nobody marked are gone", ids.len()));
                    Some(StartOver::Reset)
                }
                StartOver::Reset => Some(StartOver::Unload { task: self.api.reset_queue()? }),
                StartOver::Unload { task } => {
                    self.wait("the mail server to delete its model", |api| api.task_done(&task))?;
                    // Whether a model is in its memory can't be told for sure
                    // (a verdict may score 0), so with the model on it restarts.
                    let on = live.values.get(MODEL).is_some_and(|m| !is_off(m));
                    if on {
                        let Some(restart) = self.restart.as_mut() else {
                            self.say(format!("start over: the mail server goes on with the model in its memory until it restarts ({CLI_NAME} hostmail spam filter start-over --yes does that)"));
                            return Ok(());
                        };
                        let from = std::time::Instant::now();
                        restart().map_err(|e| format!("the mail server goes on with the model in its memory until it restarts: {e}"))?;
                        // Recorded at once: a later run never restarts it again.
                        r.start_over = Some(StartOver::Restarted);
                        (self.save)(r)?;
                        self.wait("the mail server to come back", |api| api.ping().map(|()| true))?;
                        self.away = Some(from.elapsed());
                        self.check_restarted()?;
                        None
                    } else {
                        self.say("start over: the classifier is off, so the mail server has no model in its memory");
                        None
                    }
                }
                StartOver::Restarted => {
                    self.check_restarted()?;
                    None
                }
            };
            (self.save)(r)?;
        }
        Ok(())
    }

    /// After the restart: it answers, and without the old model.
    fn check_restarted(&mut self) -> Result<(), String> {
        if self.api.gives_a_verdict(NO_MAILBOX)? {
            return Err("the mail server still has a model after its restart".into());
        }
        self.say("start over: the mail server restarted without its old model");
        Ok(())
    }

    fn wait(&self, what: &str, mut done: impl FnMut(&dyn FilterApi) -> Result<bool, String>) -> Result<(), String> {
        let mut last = String::new();
        for _ in 0..LOOKS {
            match done(self.api) {
                Ok(true) => return Ok(()),
                Ok(false) => {}
                Err(e) => last = format!(": {e}"),
            }
            std::thread::sleep(self.pause);
        }
        Err(format!("waited for {what}{last}"))
    }
}

// ── The switch ──────────────────────────────────────────────────────────

/// `before` on a server whose filter had learned nothing.
pub const NOTHING_BEFORE: &str = "this mail server's filter had learned nothing before its modes came, so there is nothing to go back to: use learning or off";

/// Would choosing `mode` change anything? `Err`: it can't be chosen.
pub fn may_choose(r: &Record, mode: FilterMode) -> Result<bool, String> {
    if mode == FilterMode::Before && r.looked && !r.kept {
        return Err(NOTHING_BEFORE.into());
    }
    // A default nobody chose becomes a choice; `before` is what a server
    // nobody chose for already does.
    Ok(r.mode != Some(mode) && !(r.mode.is_none() && mode == FilterMode::Before))
}

/// Record a person's choice; [`Run::go`] puts it on the mail server. `on`
/// needs `counts` that pass [`on_allowed`]. `Ok(false)`: nothing changes.
pub fn choose(r: &mut Record, mode: FilterMode, counts: Option<&SampleCounts>) -> Result<bool, String> {
    if !may_choose(r, mode)? {
        return Ok(false);
    }
    if mode == FilterMode::On {
        on_allowed(r, counts.ok_or_else(|| format!("{PRODUCT_NAME} could not count the filter's examples, so it can't turn it on yet"))?)?;
    }
    r.mode = Some(mode);
    r.due = true;
    // They know the modes.
    r.notice_due = false;
    Ok(true)
}

/// "Start over": from the first step, also when one is under way.
pub fn start_over(r: &mut Record) {
    r.start_over = Some(StartOver::Examples);
}

// ── The owner's notice ──────────────────────────────────────────────────

/// The owner's notice on a server whose filter stays as it was: its title.
pub const KEPT_NOTICE_TITLE: &str = "You can now choose how this mail server's self-learning spam filter works";

pub fn kept_notice_body() -> String {
    format!(
        "Nothing changed with this update. The filter goes on as before, with everything it has learned.\n\n\
         If nearly everything lands in Junk, it learned from too few or one-sided examples: run \
         `{CLI_NAME} hostmail spam filter learning`, and it stops moving mail.\n\n\
         It can send a message to Junk on its own, even from a sender who passes every other check. \
         {PRODUCT_NAME} can now hold it back. An owner or an Admin runs one of these on the server:\n\n\
         - `{CLI_NAME} hostmail spam filter learning`: it learns from what people mark, and never moves mail. \
         The other spam checks decide, so more spam may reach the inbox than today.\n\
         - `{CLI_NAME} hostmail spam filter on`: its opinion counts, but never enough to send a message to Junk alone. \
         Choose learning first: it needs {MIN_SAMPLES} messages marked Junk and {MIN_SAMPLES} marked Not junk by people from then on.\n\
         - `{CLI_NAME} hostmail spam filter off`: it neither learns nor counts.\n\n\
         `{CLI_NAME} hostmail spam filter before` goes back to how it is now. If it works well for you, do nothing."
    )
}

/// File the notice once: one with this title, open or closed, is the one.
pub(crate) fn post_notice(r: &mut Record, save: &mut dyn FnMut(&Record) -> Result<(), String>) -> Result<(), String> {
    if !r.notice_due {
        return Ok(());
    }
    let ws = k2_core::db::AUDIT_SENTINEL_IDS[0];
    let filed = k2_core::feedback::list_for_project(ws, &k2_core::feedback::ListFilter::All).map_err(|e| format!("the notices can't be read: {e}"))?;
    if !filed.iter().any(|i| i.title == KEPT_NOTICE_TITLE) {
        crate::feedback_routes::file_owner_notice(ws, "Hosted mail", KEPT_NOTICE_TITLE, &kept_notice_body())?;
    }
    r.notice_due = false;
    save(r)
}

// ── One at a time ───────────────────────────────────────────────────────

/// The only run on this mail server, in this process and any other. Let go
/// when dropped, also by a panic.
pub(crate) struct Busy {
    _latch: super::defaults::EndEnable,
    _file: k2_core::llm_accounts::store::FileLock,
}

/// Take it for a latch already held.
fn lock_file(latch: super::defaults::EndEnable) -> Option<Busy> {
    let path = k2_core::paths::k2_home_opt()?.join("hostmail-filter.lock");
    let file = k2_core::llm_accounts::store::FileLock::acquire(&path, Duration::ZERO).ok()?;
    Some(Busy { _latch: latch, _file: file })
}

/// `None`: something else is at the mail server.
pub(crate) fn busy() -> Option<Busy> {
    lock_file(super::defaults::EndEnable::take()?)
}

#[cfg(test)]
thread_local! {
    static TEST_CONFIRMED: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}
#[cfg(test)]
pub(crate) fn set_test_confirmed(yes: bool) {
    TEST_CONFIRMED.with(|t| t.set(yes));
}

/// Can no older version come back by itself any more?
pub(crate) fn confirmed() -> bool {
    #[cfg(test)]
    return TEST_CONFIRMED.with(std::cell::Cell::get);
    #[cfg(not(test))]
    crate::update_routes::confirmed()
}

pub(crate) fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

// ── Live wiring ─────────────────────────────────────────────────────────

/// What one [`pass`] did.
#[derive(Debug, Default)]
pub(crate) struct Passed {
    pub lines: Vec<String>,
    /// Something is left that a later pass can do.
    pub left: bool,
    /// Why it stopped early.
    pub stopped: Option<String>,
    pub away: Option<Duration>,
}

/// One run on the mail server behind `client`, alone.
pub(crate) fn pass(client: &StalwartClient, installed_at: Option<i64>, set_up_now: bool, restart: Option<&mut dyn FnMut() -> Result<(), String>>) -> Passed {
    let quiet = |why: String| Passed { lines: vec![format!("{P} {why}")], left: true, stopped: Some(why), away: None };
    if !confirmed() {
        return quiet("waits until this update is confirmed".into());
    }
    let Some(_busy) = super::defaults::wait_and_lock(client, "self-learning filter").and_then(lock_file) else {
        return quiet("the mail server is busy or away".into());
    };
    let (mut r, windows) = match load().and_then(|r| windows().map(|w| (r, w))) {
        Ok(v) => v,
        Err(e) => return quiet(format!("nothing is changed: {e}")),
    };
    let mut keep = |r: &Record| save(r);
    // Borrowed for this run only.
    let mut restart = restart.map(|r| move || r());
    let restart = restart.as_mut().map(|r| r as &mut dyn FnMut() -> Result<(), String>);
    let mut run = Run { api: client, save: &mut keep, restart, windows, installed_at, set_up_now, now: now_secs(), pause: PAUSE, lines: Vec::new(), away: None, stopped: None };
    run.go(&mut r);
    let (mut lines, away, stopped) = (run.lines, run.away, run.stopped);
    if let Err(e) = post_notice(&mut r, &mut keep) {
        lines.push(format!("{P} the owner's notice was not filed: {e}"));
    }
    // A restart isn't this server's to make, so there is nothing to try again.
    let left = Record { start_over: r.start_over.clone().filter(|_| !r.awaits_restart()), ..r }.unfinished();
    Passed { lines, left, stopped, away }
}

#[cfg(test)]
type TestRestart = Box<dyn FnMut() -> Result<(), String>>;
#[cfg(test)]
thread_local! {
    static TEST_RESTART: std::cell::RefCell<Option<TestRestart>> = const { std::cell::RefCell::new(None) };
}
#[cfg(test)]
pub(crate) fn set_test_restart(f: Option<TestRestart>) {
    TEST_RESTART.with(|t| *t.borrow_mut() = f);
}

fn restart_now() -> Result<(), String> {
    #[cfg(test)]
    if let Some(r) = TEST_RESTART.with(|t| t.borrow_mut().as_mut().map(|f| f())) {
        return r;
    }
    super::defaults::restart_live()
}

/// The recorded start-over, while the person who asked waits, with the
/// restart it takes. `Ok`: it is done, and how long the mail server was away
/// (`None`: there was no model, so it didn't restart).
pub(crate) fn start_over_now() -> Result<Option<Duration>, String> {
    let client = super::supervisor::mgmt_client_from_row()?;
    // A later run waits for a mail server that is away; a person doesn't.
    client.ping().map_err(|e| format!("the mail server doesn't answer: {e}"))?;
    let did = pass(&client, super::defaults::mail_installed_at(), false, Some(&mut restart_now));
    for line in &did.lines {
        k2_core::log_debug!("{line} (start-over)");
    }
    match (load()?.start_over, did.stopped) {
        (None, _) => Ok(did.away),
        (Some(_), why) => Err(why.unwrap_or_else(|| "it was stopped".into())),
    }
}

/// Between two tries, and how many fail before it waits for the next start.
const AGAIN: Duration = Duration::from_secs(60);
const TRIES: u32 = 30;

/// At boot, after an enable or an upgrade, and after a change: run until
/// nothing is left. On the caller's thread; never restarts the mail server.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn run_until_done(reason: &str) {
    let mut tries = 0;
    loop {
        // Nothing to do here until the update is confirmed, so no try.
        if confirmed() {
            let status = super::supervisor::current_status();
            if let Some(why) = super::defaults::gate(status.as_deref(), super::supervisor::enable_completed()) {
                k2_core::log_debug!("{P} skipped ({reason}) because {why}");
                return;
            }
            let client = match super::supervisor::mgmt_client_from_row() {
                Ok(c) => c,
                Err(e) => {
                    k2_core::log_debug!("{P} skipped ({reason}): {e}");
                    return;
                }
            };
            // The set-up's own run (also when it tries again in this process).
            let did = pass(&client, super::defaults::mail_installed_at(), reason == "enable", None);
            for line in did.lines {
                k2_core::log_debug!("{line} ({reason})");
            }
            tries += 1;
            if !did.left || tries >= TRIES {
                return;
            }
        }
        std::thread::sleep(AGAIN);
    }
}

/// After a person's change: [`run_until_done`] on a thread of its own.
pub(crate) fn spawn(reason: &'static str) {
    if !super::supervisor::mail_supported() || cfg!(test) {
        return;
    }
    let spawned = std::thread::Builder::new().name("mail-self-learning".into()).spawn(move || {
        if std::panic::catch_unwind(|| run_until_done(reason)).is_err() {
            k2_core::log_debug!("{P} FAILED (daemon carries on): panicked ({reason})");
        }
    });
    if let Err(e) = spawned {
        k2_core::log_debug!("{P} FAILED (daemon carries on): thread spawn: {e}");
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod live_tests;

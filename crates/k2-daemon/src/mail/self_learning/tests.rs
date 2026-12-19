//! The self-learning filter against a mail server that is only simulated
//! here: it can fail at any call, lose an answer, or have K5 die there. The
//! same steps on a real one: `tests/mail/stalwart-spam-filter-e2e.py`.

use std::cell::{Cell, RefCell};

use super::*;

const NOW: i64 = 1_760_000_000;
const DAY: i64 = 86_400;

fn stamp(t: i64) -> String {
    chrono::DateTime::from_timestamp(t, 0).expect("time").to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn fixture(file: &str) -> Value {
    let path = format!("{}/src/mail/fixtures/{file}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))).expect("json")
}

/// An example in a mailbox (`account`) or learned at delivery (`None`).
fn example(id: &str, account: Option<&str>, spam: bool, made: i64) -> Value {
    json!({ "id": id, "accountId": account, "isSpam": spam, "expiresAt": stamp(made + STOCK_HOLD_MS / 1000) })
}

fn examples(ham: u64, spam: u64, made: i64) -> Vec<Value> {
    (0..ham).map(|i| example(&format!("h{i}"), Some("u1"), false, made)).chain((0..spam).map(|i| example(&format!("s{i}"), Some("u1"), true, made))).collect()
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum How {
    /// No answer, nothing done, from that call on.
    Silent,
    /// Done, the answer lost, from that call on.
    AnswerLost,
    /// Done, then K5 is gone: it neither calls nor records anything more.
    Died,
}

struct Server {
    classifier: RefCell<Value>,
    settings: RefCell<Value>,
    tags: RefCell<Vec<Value>>,
    examples: RefCell<Vec<Value>>,
    accounts: RefCell<Vec<Value>>,
    domains: RefCell<Vec<Value>>,
    /// What a list answers instead.
    list_error: RefCell<Option<(&'static str, ListError)>>,
    model_stored: Cell<bool>,
    model_loaded: Cell<bool>,
    /// The run comes at the end of K5's set-up of this server.
    set_up_now: Cell<bool>,
    /// A model that answers only for this mailbox (it learned there).
    seen_only_by: RefCell<Option<String>>,
    reload_refused: Cell<bool>,
    restarts: Cell<u32>,
    installed_at: Cell<Option<i64>>,
    windows: RefCell<Vec<Window>>,
    now: Cell<i64>,
    calls: RefCell<Vec<String>>,
    fail: Cell<Option<(usize, How)>>,
    stored: RefCell<Record>,
}

impl Server {
    /// As installed ten days ago, never trained.
    fn new() -> Self {
        let mut classifier = fixture("stalwart-0.16.25-spam-classifier-defaults.json")["x:SpamClassifier"]["defaults"].clone();
        classifier["id"] = json!("singleton");
        classifier["model"] = stock_model();
        let tags = fixture("spam-filter-v3.0.2-prob-tags.json")["SpamTag"].as_array().expect("tags").clone();
        // Set up ten minutes ago.
        let made = stamp(NOW - 600);
        Server {
            classifier: RefCell::new(classifier),
            settings: RefCell::new(fixture("stalwart-0.16.25-spam-classifier-defaults.json")["x:SpamSettings"]["defaults"].clone()),
            tags: RefCell::new(tags.into_iter().enumerate().map(|(i, mut t)| { t["id"] = json!(format!("tag{i}")); t }).collect()),
            examples: RefCell::new(Vec::new()),
            accounts: RefCell::new(vec![
                json!({ "id": "u1", "@type": "User", "name": "alice", "domainId": "d1", "createdAt": made, "encryptionAtRest": { "@type": "Disabled" } }),
                json!({ "id": "g1", "@type": "Group", "createdAt": made }),
            ]),
            domains: RefCell::new(vec![json!({ "id": "d1", "name": "example.test", "createdAt": made })]),
            list_error: RefCell::new(None),
            model_stored: Cell::new(false),
            model_loaded: Cell::new(false),
            set_up_now: Cell::new(true),
            seen_only_by: RefCell::new(None),
            reload_refused: Cell::new(false),
            restarts: Cell::new(0),
            installed_at: Cell::new(Some(NOW - 600)),
            windows: RefCell::new(Vec::new()),
            now: Cell::new(NOW),
            calls: RefCell::new(Vec::new()),
            fail: Cell::new(None),
            stored: RefCell::new(Record::default()),
        }
    }

    /// One whose filter learned, and sends mail to Junk.
    fn trained() -> Self {
        let s = Server::new();
        *s.examples.borrow_mut() = examples(110, 130, NOW - DAY);
        s.model_stored.set(true);
        s.model_loaded.set(true);
        s
    }

    fn failing(&self) -> Option<How> {
        let (n, how) = self.fail.get()?;
        (self.calls.borrow().len() >= n).then_some(how)
    }

    /// Has K5 died before this call?
    fn gone(&self) -> bool {
        self.fail.get().is_some_and(|(n, how)| how == How::Died && self.calls.borrow().len() > n)
    }

    fn call<T>(&self, what: impl Into<String>, act: impl FnOnce() -> T) -> Result<T, String> {
        self.calls.borrow_mut().push(what.into());
        if self.gone() || self.failing() == Some(How::Silent) {
            return Err("no answer".into());
        }
        let out = act();
        if self.failing().is_some() { Err("the answer was lost".into()) } else { Ok(out) }
    }

    fn list(&self, what: &'static str, rows: &RefCell<Vec<Value>>) -> Result<Vec<Value>, ListError> {
        if let Some((_, e)) = self.list_error.borrow().as_ref().filter(|(w, _)| *w == what) {
            return Err(e.clone());
        }
        self.call(what, || rows.borrow().clone()).map_err(ListError::Read)
    }

    /// One run as the daemon makes it, after `change` was recorded as the
    /// route records it. It has no way to restart the mail server.
    fn run(&self, change: impl FnOnce(&mut Record)) -> Vec<String> {
        self.run_with(change, false).0
    }

    /// A start-over, with the person waiting: how long mail was away.
    fn over(&self) -> Option<Duration> {
        self.run_with(start_over, true).1
    }

    fn run_with(&self, change: impl FnOnce(&mut Record), person: bool) -> (Vec<String>, Option<Duration>) {
        self.calls.borrow_mut().clear();
        change(&mut self.stored.borrow_mut());
        let mut r = self.stored.borrow().clone();
        let mut save = |r: &Record| {
            // Died: as if the process had ended at that call.
            if self.gone() || self.failing() == Some(How::Died) {
                return Err("gone".into());
            }
            *self.stored.borrow_mut() = r.clone();
            Ok(())
        };
        let mut restart = || {
            self.call("restart", || {
                self.restarts.set(self.restarts.get() + 1);
                self.model_loaded.set(self.model_stored.get());
            })
        };
        let mut run = Run {
            api: self,
            save: &mut save,
            restart: if person { Some(&mut restart) } else { None },
            windows: self.windows.borrow().clone(),
            installed_at: self.installed_at.get(),
            set_up_now: self.set_up_now.get(),
            now: self.now.get(),
            pause: Duration::ZERO,
            lines: Vec::new(),
            away: None,
            stopped: None,
        };
        run.go(&mut r);
        (run.lines, run.away)
    }

    fn pick(&self, mode: FilterMode) -> Vec<String> {
        self.run(|r| {
            let enough = SampleCounts { person_ham: 300, person_spam: 300, ..Default::default() };
            choose(r, mode, Some(&enough)).unwrap_or_else(|e| panic!("{mode:?}: {e}"));
        })
    }

    fn record(&self) -> Record {
        self.stored.borrow().clone()
    }

    fn state(&self) -> (Value, Vec<Value>) {
        (self.classifier.borrow().clone(), self.tags.borrow().clone())
    }

    fn score(&self, tag: &str) -> f64 {
        self.tags.borrow().iter().find(|t| t["tag"] == tag).expect(tag)["score"].as_f64().expect("score")
    }

    fn by_hand(&self, tag: &str, score: f64) {
        self.tags.borrow_mut().iter_mut().find(|t| t["tag"] == tag).expect(tag)["score"] = json!(score);
    }

    fn field(&self, name: &str) -> Value {
        self.classifier.borrow()[name].clone()
    }

    fn writes(&self) -> Vec<String> {
        self.calls.borrow().iter().filter(|c| c.starts_with("set ") || c.starts_with("delete") || *c == "reset").cloned().collect()
    }
}

fn merge(into: &RefCell<Value>, patch: &Value) {
    for (k, v) in patch.as_object().expect("patch") {
        into.borrow_mut()[k] = v.clone();
    }
}

impl FilterApi for Server {
    fn ping(&self) -> Result<(), String> {
        self.call("ping", || ())
    }
    fn classifier(&self) -> Result<Value, String> {
        self.call("classifier", || self.classifier.borrow().clone())
    }
    fn classifier_set(&self, patch: Value) -> Result<(), String> {
        self.call(format!("set classifier {patch}"), || merge(&self.classifier, &patch))
    }
    fn spam_settings(&self) -> Result<Value, String> {
        self.call("settings", || self.settings.borrow().clone())
    }
    fn tags(&self) -> Result<Vec<Value>, ListError> {
        self.list("tags", &self.tags)
    }
    fn tag_set(&self, id: &str, body: Value) -> Result<(), String> {
        self.call(format!("set {id} {body}"), || {
            let mut tags = self.tags.borrow_mut();
            let t = tags.iter_mut().find(|t| t["id"] == id).expect("tag");
            *t = body;
            t["id"] = json!(id);
        })
    }
    fn reload(&self) -> Result<(), String> {
        if self.reload_refused.get() {
            return Err("a rule does not parse".into());
        }
        self.call("reload", || ())
    }
    fn gives_a_verdict(&self, to: &str) -> Result<bool, String> {
        self.call(format!("verdict {to}"), || {
            let only = self.seen_only_by.borrow().as_deref() == Some(to);
            (self.model_loaded.get() || only) && !is_off(&self.field(MODEL))
        })
    }
    fn samples(&self) -> Result<Vec<Value>, ListError> {
        self.list("examples", &self.examples)
    }
    fn samples_delete(&self, ids: &[String]) -> Result<(), String> {
        self.call(format!("delete {}", ids.len()), || self.examples.borrow_mut().retain(|e| !ids.iter().any(|i| e["id"] == **i)))
    }
    fn accounts(&self) -> Result<Vec<Value>, ListError> {
        self.list("accounts", &self.accounts)
    }
    fn domains(&self) -> Result<Vec<Value>, ListError> {
        self.list("domains", &self.domains)
    }
    fn reset_queue(&self) -> Result<String, String> {
        self.call("reset", || {
            self.model_stored.set(false);
            "t1".to_string()
        })
    }
    fn task_done(&self, _id: &str) -> Result<bool, String> {
        self.call("task", || true)
    }
}

const OURS: [(&str, f64); 6] =
    [("PROB_SPAM_HIGH", 0.0), ("PROB_SPAM_MEDIUM", 0.0), ("PROB_SPAM_LOW", 0.0), ("PROB_HAM_LOW", 0.0), ("PROB_HAM_MEDIUM", 0.0), ("PROB_HAM_HIGH", 0.0)];

fn has_our_fields(s: &Server) -> bool {
    safe_fields().iter().all(|(k, _, ours)| same(&s.field(k), ours))
}

// ── What an update does ─────────────────────────────────────────────────

#[test]
fn stalwarts_defaults_are_what_the_tables_say() {
    let s = Server::new();
    for (field, theirs, ours) in safe_fields() {
        assert!(same(&s.field(field), &theirs), "{field}");
        assert!(!same(&theirs, &ours), "{field}");
    }
    for (tag, rules, on) in TAGS {
        assert_eq!(s.score(tag), rules, "{tag}");
        assert!(on <= rules.max(0.0) && on < 5.0, "{tag}");
    }
    assert_eq!(hold_ms(&s.classifier.borrow()), Ok(STOCK_HOLD_MS));
    assert_eq!(spam_line(&s.settings.borrow()), Ok(5.0));
}

/// A mail server that never trained goes to learning: six settings, six
/// scores at 0, one reload; the owner isn't bothered; a later start writes
/// nothing.
#[test]
fn a_server_that_never_trained_goes_to_learning() {
    let s = Server::new();
    *s.examples.borrow_mut() = examples(60, 99, NOW - 60);
    let lines = s.run(|_| {});
    assert!(has_our_fields(&s), "{lines:?}");
    for (tag, want) in OURS {
        assert_eq!(s.score(tag), want, "{tag}");
    }
    assert_eq!(s.writes().len(), 7, "{:?}", s.writes());
    assert_eq!(s.calls.borrow().iter().filter(|c| *c == "reload").count(), 1);
    let r = s.record();
    assert_eq!((mode_of(&r), r.mode, r.kept, r.notice_due, r.marks_since), (FilterMode::Learning, None, false, false, Some(NOW)));
    assert!(!r.unfinished() && r.theirs.is_empty() && r.held.len() == 12, "{r:?}");
    s.run(|_| {});
    assert!(s.writes().is_empty(), "{:?}", s.writes());
}

/// An update writes nothing to a trained server, at no start, and tells the
/// owner once.
#[test]
fn a_trained_server_stays_as_it_is() {
    let s = Server::trained();
    let was = s.state();
    for round in 0..2 {
        s.run(|_| {});
        assert!(s.writes().is_empty() && s.state() == was, "{round}: {:?}", s.writes());
    }
    let r = s.record();
    assert!(r.looked && r.kept && r.notice_due && !r.due && r.held.is_empty(), "{r:?}");
    assert_eq!(mode_of(&r), FilterMode::Before);
}

/// "never trained" needs every piece of its proof. With one
/// missing, cut short or unknown the server counts as trained.
#[test]
fn never_trained_needs_the_whole_proof() {
    let old = || stamp(NOW - 200 * DAY);
    type Case = (&'static str, fn(&Server, String));
    let cases: [Case; 20] = [
        ("a loaded model, its examples gone", |s, _| s.model_loaded.set(true)),
        // A young server whose examples are gone (a mailbox deleted, say): the
        // model's general guess is uncertain, its answer for the mailbox isn't.
        ("a model that answers only for the mailbox it learned in", |s, _| *s.seen_only_by.borrow_mut() = Some("alice@example.test".into())),
        ("a mailbox with no address to ask with", |s, _| s.accounts.borrow_mut()[0]["name"] = Value::Null),
        // The model is uncertain and the examples were deleted: nothing shows
        // it never learned on a server set up before the hour.
        ("ten days old, the model uncertain, the examples deleted", |s, _| {
            let made = stamp(NOW - 10 * DAY);
            s.installed_at.set(Some(NOW - 10 * DAY));
            s.accounts.borrow_mut().iter_mut().for_each(|a| a["createdAt"] = json!(made));
            s.domains.borrow_mut().iter_mut().for_each(|d| d["createdAt"] = json!(made));
        }),
        // A model trained by hand in the first minutes, its examples deleted,
        // and its answer uncertain: only K5's own set-up can rule it out.
        ("looked at for the first time after the set-up", |s, _| s.set_up_now.set(false)),
        ("a changed training schedule", |s, _| s.classifier.borrow_mut()["trainFrequency"] = json!(3_600_000)),
        ("more mailboxes than are asked", |s, _| {
            let first = s.accounts.borrow()[0].clone();
            let more = (0..MAX_ASKED).map(|i| {
                let mut a = first.clone();
                a["id"] = json!(format!("m{i}"));
                a["name"] = json!(format!("m{i}"));
                a
            });
            s.accounts.borrow_mut().extend(more);
        }),
        ("enough examples of both", |s, _| *s.examples.borrow_mut() = examples(100, 100, NOW - DAY)),
        ("a cut short list of examples", |s, _| *s.list_error.borrow_mut() = Some(("examples", ListError::Incomplete("40 of 240".into())))),
        ("a cut short list of mailboxes", |s, _| *s.list_error.borrow_mut() = Some(("accounts", ListError::Incomplete("40 of 41".into())))),
        ("a cut short list of domains", |s, _| *s.list_error.borrow_mut() = Some(("domains", ListError::Incomplete("0 of 1".into())))),
        ("no mailbox at all", |s, _| s.accounts.borrow_mut().clear()),
        ("encryption at rest", |s, _| s.accounts.borrow_mut()[0]["encryptionAtRest"] = json!({ "@type": "Aes256" })),
        ("a mailbox that doesn't say", |s, _| s.accounts.borrow_mut()[0]["encryptionAtRest"] = Value::Null),
        ("a moved server: an old mailbox, set up here just now", |s, old| {
            s.accounts.borrow_mut()[0]["createdAt"] = json!(old);
            s.installed_at.set(Some(NOW));
        }),
        ("a moved server: an old domain", |s, old| s.domains.borrow_mut()[0]["createdAt"] = json!(old)),
        ("set up long ago, its data replaced since", |s, _| s.installed_at.set(Some(NOW - 200 * DAY))),
        ("no set-up time", |s, _| s.installed_at.set(None)),
        ("a shorter time for examples", |s, _| s.classifier.borrow_mut()["holdSamplesFor"] = json!(86_400_000)),
        ("a lower floor", |s, _| s.classifier.borrow_mut()["minSpamSamples"] = json!(10)),
    ];
    for (what, set) in cases {
        let s = Server::new();
        set(&s, old());
        let was = s.state();
        let lines = s.run(|_| {});
        assert!(s.record().kept && s.record().notice_due && s.state() == was && s.writes().is_empty(), "{what}: {lines:?}");
    }
}

/// A question without an answer decides nothing: it is asked again.
#[test]
fn an_unanswered_question_decides_nothing() {
    let clean = {
        let s = Server::new();
        s.run(|_| {});
        s.state()
    };
    // Eight questions: three for the settings, the mailboxes, the domains,
    // the model twice (for no mailbox, then for alice), the examples.
    for n in 1..=8 {
        let s = Server::new();
        let was = s.state();
        s.fail.set(Some((n, How::Silent)));
        s.run(|_| {});
        assert!(!s.record().looked && s.state() == was, "{n}: {:?}", s.calls.borrow());
        s.fail.set(None);
        s.run(|_| {});
        assert_eq!(s.state(), clean, "{n}");
    }
}

/// One that was found off stays off.
#[test]
fn a_filter_found_off_stays_off() {
    let s = Server::new();
    s.classifier.borrow_mut()["model"] = model_off();
    let was = s.state();
    s.run(|_| {});
    assert!(s.state() == was && s.record().mode == Some(FilterMode::Off) && !s.record().unfinished(), "{:?}", s.record());
}

// ── The modes ───────────────────────────────────────────────────────────

/// `learning` and `on` bring the safety settings whatever the server
/// looked like at first, before the model is turned on.
#[test]
fn a_filter_found_off_gets_the_safety_settings_when_it_is_turned_on() {
    for mode in [FilterMode::Learning, FilterMode::On] {
        let s = Server::new();
        s.classifier.borrow_mut()["model"] = model_off();
        s.run(|_| {});
        s.stored.borrow_mut().marks_since = Some(1);
        s.pick(mode);
        assert!(has_our_fields(&s), "{mode:?}");
        assert_eq!(s.field(MODEL), stock_model(), "{mode:?}");
        let w = s.writes();
        assert!(w.last().expect("writes").starts_with("set classifier") && w.last().expect("w").contains("minHamSamples"), "the scores first, then the settings with the model: {w:?}");
        s.pick(FilterMode::Off);
        assert_eq!(s.field(MODEL), model_off());
    }
}

/// `before` puts back exactly what was there, whatever was tried.
#[test]
fn before_puts_everything_back() {
    use FilterMode::{Before, Learning, Off, On};
    for tried in [vec![Learning], vec![Off], vec![On], vec![Learning, On, Off], vec![Off, Learning]] {
        let s = Server::trained();
        s.classifier.borrow_mut()["model"]["parameters"]["alpha"] = json!(1.5);
        s.run(|_| {});
        s.stored.borrow_mut().marks_since = Some(1);
        let was = s.state();
        for round in 0..2 {
            for mode in &tried {
                s.stored.borrow_mut().marks_since = Some(1);
                s.pick(*mode);
                assert!(!s.record().unfinished(), "{:?}", s.record());
                assert_ne!(s.state(), was, "{mode:?} does something");
            }
            s.pick(Before);
            assert_eq!(s.state(), was, "{tried:?} round {round}");
            assert!(s.record().held.is_empty() && s.record().theirs.is_empty(), "{:?}", s.record());
        }
        assert!(s.model_stored.get(), "no mode drops the model");
    }
}

/// A value that merely equals one of ours is the owner's. It stays on
/// update day, in every mode, and after it.
#[test]
fn an_owners_value_that_equals_ours_stays() {
    use FilterMode::{Before, Learning, Off, On};
    let theirs = [("PROB_SPAM_HIGH", 4.0), ("PROB_SPAM_MEDIUM", 0.0), ("PROB_HAM_LOW", -1.5)];
    for s in [Server::trained(), Server::new()] {
        for (tag, score) in theirs {
            s.by_hand(tag, score);
        }
        s.classifier.borrow_mut()["learnSpamFromTraps"] = json!(false);
        let was = s.state();
        s.run(|_| {});
        let kept = s.record().kept;
        for mode in [Learning, On, Learning, Off, On] {
            s.stored.borrow_mut().marks_since = Some(1);
            s.pick(mode);
            for (tag, score) in theirs {
                assert_eq!(s.score(tag), score, "kept {kept}, {mode:?}, {tag}");
            }
            assert_eq!(s.field("learnSpamFromTraps"), json!(false));
            assert_eq!(s.record().theirs.len(), 4, "{:?}", s.record().theirs);
        }
        if kept {
            s.pick(Before);
            assert_eq!(s.state(), was);
        }
    }
}

/// What an owner changes while one of our modes runs stays too, also when it
/// is the stock value again, and `before` puts back the rest.
#[test]
fn an_owners_change_during_a_mode_stays() {
    for (score, ham) in [(5.5, 150), (8.0, 100), (4.0, 100)] {
        let s = Server::trained();
        s.run(|_| {});
        s.pick(FilterMode::Learning);
        s.by_hand("PROB_SPAM_HIGH", score);
        s.classifier.borrow_mut()["minHamSamples"] = json!(ham);
        s.run(|_| {});
        for mode in [FilterMode::On, FilterMode::Learning, FilterMode::Before] {
            assert_eq!((s.score("PROB_SPAM_HIGH"), s.field("minHamSamples")), (score, json!(ham)), "before {mode:?}");
            s.pick(mode);
        }
        assert_eq!((s.score("PROB_SPAM_HIGH"), s.field("minHamSamples")), (score, json!(ham)));
        assert_eq!((s.score("PROB_SPAM_MEDIUM"), s.field("minSpamSamples")), (6.0, json!(100)), "the rest goes back");
    }
}

/// `on` stays below the line the server really has, also when it is
/// lowered later, and below a score that refuses or drops.
#[test]
fn on_stays_below_the_servers_own_line() {
    for (settings, high, medium, low) in [
        (json!({}), 4.0, 3.0, 2.0),
        (json!({ "scoreSpam": 9.0 }), 4.0, 3.0, 2.0),
        (json!({ "scoreSpam": 4.0 }), 3.0, 3.0, 2.0),
        (json!({ "scoreSpam": 2.5 }), 1.5, 1.5, 1.5),
        (json!({ "scoreSpam": 0.5 }), 0.0, 0.0, 0.0),
        (json!({ "scoreReject": 3.5 }), 2.5, 2.5, 2.0),
        (json!({ "scoreDiscard": 3.0 }), 2.0, 2.0, 2.0),
    ] {
        for later in [false, true] {
            let s = Server::trained();
            s.run(|_| {});
            s.stored.borrow_mut().marks_since = Some(1);
            if later {
                s.pick(FilterMode::On);
                merge(&s.settings, &settings);
                s.run(|_| {});
            } else {
                merge(&s.settings, &settings);
                s.pick(FilterMode::On);
            }
            assert_eq!((s.score("PROB_SPAM_HIGH"), s.score("PROB_SPAM_MEDIUM"), s.score("PROB_SPAM_LOW")), (high, medium, low), "{settings} later {later}");
            assert_eq!(s.score("PROB_HAM_HIGH"), -8.0);
        }
    }
    // A line that can't be read: nothing is written.
    let s = Server::trained();
    s.run(|_| {});
    let was = s.state();
    s.settings.borrow_mut().as_object_mut().expect("settings").remove("scoreSpam");
    s.pick(FilterMode::Learning);
    assert!(s.state() == was && s.record().due);
}

/// A rule the mail server hasn't downloaded yet: the rest lands, the score
/// follows when it is there.
#[test]
fn a_missing_score_follows_later() {
    let s = Server::new();
    let tags = std::mem::take(&mut *s.tags.borrow_mut());
    s.run(|_| {});
    assert!(has_our_fields(&s) && s.record().unfinished(), "{:?}", s.record());
    *s.tags.borrow_mut() = tags;
    s.run(|_| {});
    assert!(s.score("PROB_SPAM_HIGH") == 0.0 && !s.record().unfinished(), "{:?}", s.record());
}

// ── Something goes wrong in the middle ────────────────────────────

/// Every change, cut at every call in three ways: the next run finishes it,
/// and `before` still puts back everything that was there.
#[test]
fn a_change_cut_anywhere_is_finished_and_can_be_undone() {
    use FilterMode::{Before, Learning, Off, On};
    let start = || {
        let s = Server::trained();
        s.by_hand("PROB_SPAM_MEDIUM", 3.0);
        s.classifier.borrow_mut()["model"]["parameters"]["alpha"] = json!(1.5);
        s.run(|_| {});
        s
    };
    let was = start().state();
    let to = |s: &Server, path: &[FilterMode]| {
        for mode in path {
            s.stored.borrow_mut().marks_since = Some(1);
            s.pick(*mode);
        }
    };
    let mut cuts = 0;
    for path in [vec![Learning], vec![Off], vec![Learning, On], vec![Learning, Off], vec![Off, Learning], vec![Learning, On, Before], vec![Off, Before]] {
        let (last, first) = path.split_last().expect("a path");
        let clean = start();
        to(&clean, &path);
        let calls = clean.calls.borrow().len();
        for how in [How::Silent, How::AnswerLost, How::Died] {
            for n in 1..=calls {
                let s = start();
                to(&s, first);
                s.stored.borrow_mut().marks_since = Some(1);
                s.fail.set(Some((n, how)));
                s.pick(*last);
                s.fail.set(None);
                let at = format!("{path:?} {how:?} at {n}: {:?}", s.calls.borrow().get(n - 1));
                assert_eq!(s.record().mode, Some(*last), "{at}");
                s.run(|_| {});
                assert_eq!(s.state(), clean.state(), "{at}");
                assert!(!s.record().unfinished(), "{at}: {:?}", s.record());
                assert_eq!(s.record().theirs, clean.record().theirs, "{at}: ours is never taken for the owner's");
                s.pick(Before);
                assert_eq!(s.state(), was, "{at}: before");
                assert_eq!(s.restarts.get(), 0, "{at}");
                cuts += 1;
            }
        }
    }
    assert!(cuts > 150, "{cuts}");
}

/// And when a person changes their mind right after the cut.
#[test]
fn another_choice_after_a_cut_is_put_whole() {
    use FilterMode::{Before, Learning, Off};
    for how in [How::Silent, How::AnswerLost, How::Died] {
        for n in 1..=15 {
            for next in [Before, Off] {
                let s = Server::trained();
                s.run(|_| {});
                let was = s.state();
                s.fail.set(Some((n, how)));
                s.pick(Learning);
                s.fail.set(None);
                s.pick(next);
                if next == Off {
                    assert_eq!(s.field(MODEL), model_off(), "{how:?} {n}");
                    s.pick(Before);
                }
                assert_eq!(s.state(), was, "{how:?} {n} {next:?}");
            }
        }
    }
}

/// Nothing is written that isn't recorded first.
#[test]
fn no_write_without_its_record() {
    let s = Server::trained();
    s.run(|_| {});
    let was = s.state();
    let mut r = s.record();
    choose(&mut r, FilterMode::Learning, None).expect("learning");
    let mut save = |_: &Record| Err("disk full".to_string());
    let mut run = Run { api: &s, save: &mut save, restart: None, windows: vec![], installed_at: None, set_up_now: true, now: NOW, pause: Duration::ZERO, lines: vec![], away: None, stopped: None };
    run.go(&mut r);
    assert!(s.state() == was && run.lines.iter().any(|l| l.contains("disk full")), "{:?}", run.lines);
}

/// A refused reload is tried again later. It never restarts the mail server:
/// mail would be away for something nobody asked for.
#[test]
fn a_refused_reload_never_restarts_the_mail_server() {
    let s = Server::new();
    s.reload_refused.set(true);
    let lines = s.run(|_| {});
    assert!(s.record().reload_due && s.record().marks_since.is_none() && s.restarts.get() == 0, "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("refused to load them")), "{lines:?}");
    s.reload_refused.set(false);
    s.run(|_| {});
    assert!(!s.record().unfinished() && s.writes().is_empty() && s.restarts.get() == 0, "{:?}", s.writes());
}

// ── Start over ──────────────────────────────────────────────────────────

fn mixed() -> Server {
    let s = Server::trained();
    *s.windows.borrow_mut() = vec![Window { from: NOW - 5000, to: NOW - 4000 }];
    s.examples.borrow_mut().extend([
        example("a1", None, true, NOW - DAY),
        example("a2", None, false, NOW - DAY),
        example("i1", Some("u1"), true, NOW - 4500),
    ]);
    s.run(|_| {});
    s
}

/// The model is gone from the mail server's memory too, and so are the
/// examples nobody marked; the marks and every setting stay.
#[test]
fn start_over_drops_the_model_and_what_nobody_marked() {
    let s = mixed();
    let was = s.state();
    assert!(s.over().is_some(), "it says how long mail was away");
    assert!(!s.model_loaded.get() && !s.model_stored.get() && s.restarts.get() == 1);
    assert_eq!(s.examples.borrow().len(), 240, "what people marked stays");
    assert!(s.state() == was && s.record().start_over.is_none());
    s.run(|_| {});
    assert!(s.writes().is_empty() && s.restarts.get() == 1, "once");
}

/// It restarts whenever the model is on: whether one is in the mail
/// server's memory can't be told for sure. With the model off, no restart.
#[test]
fn start_over_restarts_unless_the_model_is_off() {
    let s = Server::new();
    s.run(|_| {});
    assert!(s.over().is_some() && s.restarts.get() == 1, "a model nobody can see");
    let s = Server::new();
    s.classifier.borrow_mut()["model"] = model_off();
    s.run(|_| {});
    assert_eq!(s.over(), None);
    assert!(s.restarts.get() == 0 && s.record().start_over.is_none());
}

/// Cut anywhere, a later run finishes what it can without a restart, which
/// it never makes by itself; asked again, it is done.
#[test]
fn a_start_over_cut_anywhere_restarts_only_when_asked() {
    let calls = {
        let s = mixed();
        s.over();
        let n = s.calls.borrow().len();
        n
    };
    for how in [How::Silent, How::AnswerLost, How::Died] {
        for n in 1..=calls {
            let s = mixed();
            s.fail.set(Some((n, how)));
            s.over();
            s.fail.set(None);
            let (restarts, at) = (s.restarts.get(), format!("{how:?} {n}"));
            let lines = s.run(|_| {});
            assert!(s.restarts.get() == restarts && s.examples.borrow().len() == 240 && !s.model_stored.get(), "{at}");
            // Still waiting for a restart only where it may not have happened:
            // its answer was lost. Then only the person's yes restarts it.
            if s.record().awaits_restart() {
                assert!(lines.iter().any(|l| l.contains("goes on with the model in its memory until it restarts")), "{at}: {lines:?}");
                // With no model in memory, a restart did happen: its answer was lost.
                assert!(s.model_loaded.get() || restarts > 0, "{at}");
                s.over();
                assert!(s.restarts.get() <= restarts + 1, "{at}");
            }
            assert!(!s.model_loaded.get() && s.record().start_over.is_none(), "{at}: {:?}", s.record());
        }
    }
    // A restart for another reason can't be told from none (a verdict may
    // score 0): it goes on waiting for the person's yes, which restarts once.
    let s = mixed();
    s.run(start_over);
    assert!(s.record().awaits_restart());
    s.model_loaded.set(false);
    s.run(|_| {});
    assert!(s.record().awaits_restart() && s.restarts.get() == 0);
    s.over();
    assert!(s.record().start_over.is_none() && s.restarts.get() == 1);
}

// ── What counts as a mark ───────────────────────────────────────────────

/// Only what people marked since the server learns from marks only.
#[test]
fn only_marks_count_toward_on() {
    let since = NOW - 10_000;
    let list = [
        example("1", Some("u"), false, since),
        example("2", Some("u"), true, NOW),
        example("3", Some("u"), false, since - 1),
        example("4", None, true, NOW),
        example("5", Some("u"), true, NOW - 5000),
    ];
    let windows = [Window { from: NOW - 5050, to: NOW - 4900 }];
    let c = count_samples(&list, STOCK_HOLD_MS, &windows, Some(since)).expect("counts");
    assert_eq!(c, SampleCounts { person_ham: 1, person_spam: 1, earlier_ham: 1, auto_spam: 1, imported_spam: 1, ..Default::default() });
    let c = count_samples(&list, STOCK_HOLD_MS, &windows, None).expect("counts");
    assert_eq!((c.person_ham, c.person_spam, c.earlier_ham, c.earlier_spam), (0, 0, 2, 1));
    for bad in [json!({ "id": "x", "accountId": "u", "isSpam": true }), json!({ "id": "x", "accountId": null })] {
        count_samples(&[bad], STOCK_HOLD_MS, &[], None).expect_err("loud");
    }
}

#[test]
fn on_needs_enough_marks_of_both_kinds() {
    let r = Record { looked: true, marks_since: Some(1), ..Default::default() };
    let c = |ham, spam| SampleCounts { person_ham: ham, person_spam: spam, earlier_ham: 900, earlier_spam: 900, ..Default::default() };
    for (ham, spam, ok) in [(200, 200, true), (200, 600, true), (199, 600, false), (200, 199, false), (200, 601, false)] {
        assert_eq!(on_allowed(&r, &c(ham, spam)).is_ok(), ok, "{ham} {spam}");
    }
    // Not before it learns from marks only.
    let e = on_allowed(&Record { marks_since: None, ..r.clone() }, &c(900, 900)).expect_err("learning first");
    assert!(e.contains("learning first"), "{e}");
    let own = Record { marks_since: None, theirs: [LEARN_FROM_REPLY.to_string()].into(), ..r };
    let e = on_allowed(&own, &c(900, 900)).expect_err("by hand");
    assert!(e.contains(LEARN_FROM_REPLY), "{e}");
}

/// The start of "marks only" holds through every mode but `before`.
#[test]
fn marks_count_from_learning_on() {
    let s = Server::trained();
    s.run(|_| {});
    assert_eq!(s.record().marks_since, None);
    s.pick(FilterMode::Learning);
    assert_eq!(s.record().marks_since, Some(NOW));
    s.now.set(NOW + DAY);
    for mode in [FilterMode::On, FilterMode::Off, FilterMode::Learning] {
        s.pick(mode);
        assert_eq!(s.record().marks_since, Some(NOW), "{mode:?}");
    }
    s.pick(FilterMode::Before);
    assert_eq!(s.record().marks_since, None);
    s.pick(FilterMode::Learning);
    assert_eq!(s.record().marks_since, Some(NOW + DAY));
}

/// An import is noted before its first message and for long enough
/// when it dies; closed, it ends then.
#[test]
fn an_import_is_noted_before_it_starts() {
    let _db = k2_core::db::scoped_for_test();
    assert_eq!(windows(), Ok(vec![]));
    let before = now_secs();
    let mut w = ImportWindow::open().expect("open");
    let open = windows().expect("windows");
    assert!(open.len() == 1 && open[0].from >= before && open[0].to >= before + WINDOW_AHEAD, "{open:?}");
    w.keep().expect("keep");
    w.close().expect("close");
    let closed = windows().expect("windows");
    assert!(closed.len() == 1 && closed[0].to <= now_secs(), "{closed:?}");
    note_trained_by_command().expect("note");
    assert_eq!(windows().expect("windows").len(), 2);
    change_windows(now_secs() + WINDOW_KEEP + DAY, |_| {}).expect("later");
    assert_eq!(windows(), Ok(vec![]), "old ones go");
    // A damaged list is an error, never an empty one.
    put(WINDOWS_KEY, "not json");
    windows().expect_err("loud");
    ImportWindow::open().err().expect("no import without its note");
}

fn put(key: &str, value: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT OR REPLACE INTO app_settings (key, value) VALUES (?1, ?2)", rusqlite::params![key, value]).expect("put");
}

// ── The record, the notice, one at a time ───────────────────────────────

#[test]
fn the_record_round_trips_and_a_damaged_one_is_loud() {
    let _db = k2_core::db::scoped_for_test();
    assert_eq!(load(), Ok(Record::default()));
    let s = mixed();
    s.pick(FilterMode::Learning);
    s.fail.set(Some((5, How::Died)));
    s.over();
    let r = Record { start_over: Some(StartOver::Unload { task: "t".into() }), ..s.record() };
    save(&r).expect("save");
    assert_eq!(load(), Ok(r));
    put(RECORD_KEY, "{");
    load().expect_err("loud");
}

/// One notice, also when K5 ended between filing and recording it, and
/// not again once the owner closed it.
#[test]
fn the_notice_is_filed_once() {
    let _db = k2_core::db::scoped_for_test();
    let ws = k2_core::db::AUDIT_SENTINEL_IDS[0];
    let filed = || {
        let all = k2_core::feedback::list_for_project(ws, &k2_core::feedback::ListFilter::All).expect("notices");
        all.into_iter().filter(|i| i.title == KEPT_NOTICE_TITLE).collect::<Vec<_>>()
    };
    let owed = || Record { looked: true, kept: true, notice_due: true, ..Default::default() };
    post_notice(&mut owed(), &mut |_| Err("gone".into())).expect_err("not recorded");
    assert_eq!(filed().len(), 1);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE feedback SET status = 'resolved' WHERE id = ?1", [&filed()[0].id]).expect("closed");
    }
    let mut r = owed();
    post_notice(&mut r, &mut |_| Ok(())).expect("recorded");
    assert!(!r.notice_due && filed().len() == 1);
    let body = kept_notice_body();
    for want in ["Nothing changed with this update", "can send a message to Junk on its own", "more spam may reach the inbox", "Choose learning first", "hostmail spam filter before` goes back", "do nothing"] {
        assert!(body.contains(want), "{want}: {body}");
    }
}

/// One at a time, in this process and between two, and let go by a
/// panic.
#[test]
fn only_one_is_at_the_mail_server() {
    let _lock = crate::mail::mail_server_test_lock();
    let home = crate::test_support::TempHome::new();
    let first = busy().expect("free");
    assert!(busy().is_none(), "in this process");
    drop(first);
    let path = k2_core::paths::k2_home_opt().expect("home").join("hostmail-filter.lock");
    let other = k2_core::llm_accounts::store::FileLock::acquire(&path, Duration::ZERO).expect("another process");
    assert!(busy().is_none(), "between processes");
    drop(other);
    let panicked = std::panic::catch_unwind(|| {
        let _busy = busy().expect("free");
        panic!("in the middle");
    });
    assert!(panicked.is_err() && busy().is_some(), "let go");
    drop(home);
}

/// Nothing is asked or written while the version before could come back.
#[test]
fn nothing_happens_before_the_update_is_confirmed() {
    set_test_confirmed(false);
    let client = StalwartClient::new("http://127.0.0.1:1".to_string(), "no key");
    let did = pass(&client, Some(1), true, None);
    set_test_confirmed(true);
    assert!(did.left && did.lines.len() == 1 && did.lines[0].contains("waits until this update is confirmed"), "{did:?}");
}

/// The switch's answers before and after the first look.
#[test]
fn what_can_be_chosen() {
    use FilterMode::{Before, Learning, Off};
    let new = Record { looked: true, ..Default::default() };
    let kept = Record { looked: true, kept: true, ..Default::default() };
    assert_eq!(may_choose(&Record::default(), Before), Ok(false), "before the first look nothing is changed");
    assert_eq!(may_choose(&kept, Before), Ok(false));
    assert_eq!(may_choose(&new, Before), Err(NOTHING_BEFORE.into()));
    assert_eq!(may_choose(&new, Learning), Ok(true), "a default becomes a choice");
    assert_eq!(may_choose(&Record { mode: Some(Learning), ..kept.clone() }, Learning), Ok(false));
    assert_eq!(may_choose(&Record { mode: Some(Learning), ..kept }, Off), Ok(true));
}

// ── On the wire ─────────────────────────────────────────────────────────

mod wire {
    use super::*;
    use crate::mail::jmap::tests::{body_json, spawn_mock_server, NORMAL_SESSION_FIXTURE};

    fn reply(method: &str, args: Value) -> String {
        json!({ "methodResponses": [[method, args, "0"]] }).to_string()
    }

    /// `NORMAL_SESSION_FIXTURE`, allowing `n` objects at once.
    fn session(n: u64) -> String {
        let mut s: Value = serde_json::from_str(NORMAL_SESSION_FIXTURE).expect("session");
        s["capabilities"]["urn:ietf:params:jmap:core"]["maxObjectsInGet"] = json!(n);
        s.to_string()
    }

    fn ask(replies: Vec<String>) -> (Result<Vec<Value>, ListError>, Vec<Value>) {
        let (port, rx) = spawn_mock_server(replies);
        let client = StalwartClient::new(format!("http://127.0.0.1:{port}"), "k2-test-key");
        let out = client.registry_all("SpamTrainingSample", Some(&["isSpam"]));
        let calls = std::iter::from_fn(|| rx.try_recv().ok()).filter(|r| r.contains("methodCalls")).map(|r| body_json(&r)["methodCalls"][0][1].clone()).collect();
        (out, calls)
    }

    fn got(ids: &[&str]) -> String {
        reply("x:SpamTrainingSample/get", json!({ "list": ids.iter().map(|i| json!({ "id": i })).collect::<Vec<_>>(), "notFound": [] }))
    }

    /// Pages of two, objects two at a time, every page with its total:
    /// the whole list.
    #[test]
    fn a_list_is_read_to_its_end() {
        let page = |ids: Value| reply("x:SpamTrainingSample/query", json!({ "ids": ids, "total": 5 }));
        let (out, calls) = ask(vec![
            session(2),
            page(json!(["a", "b"])),
            page(json!(["c", "d"])),
            page(json!(["e"])),
            session(2),
            got(&["a", "b"]),
            got(&["d", "c"]),
            got(&["e"]),
        ]);
        assert_eq!(out.expect("all").len(), 5);
        let at: Vec<&Value> = calls.iter().take(3).map(|c| &c["position"]).collect();
        assert_eq!(at, [&json!(0), &json!(2), &json!(4)]);
        assert!(calls.iter().take(3).all(|c| c["calculateTotal"] == true), "{calls:?}");
        assert_eq!(calls[3]["ids"], json!(["a", "b"]));
    }

    /// Anything short of that is an error, never a shorter list.
    #[test]
    fn a_short_list_is_never_the_whole_one() {
        let q = |v: Value| reply("x:SpamTrainingSample/query", v);
        let s = || NORMAL_SESSION_FIXTURE.to_string();
        for (what, replies) in [
            ("no total", vec![s(), q(json!({ "ids": ["a"] }))]),
            ("no ids", vec![s(), q(json!({ "total": 700 }))]),
            ("an empty page before the end", vec![s(), q(json!({ "ids": ["a"], "total": 3 })), q(json!({ "ids": [], "total": 3 }))]),
            ("the same page twice", vec![s(), q(json!({ "ids": ["a", "b"], "total": 4 })), q(json!({ "ids": ["a", "b"], "total": 4 }))]),
            ("more than the total", vec![s(), q(json!({ "ids": ["a", "b"], "total": 1 }))]),
            ("an object missing", vec![s(), q(json!({ "ids": ["a", "b"], "total": 2 })), s(), got(&["a"])]),
            ("another object", vec![s(), q(json!({ "ids": ["a", "b"], "total": 2 })), s(), got(&["a", "z"])]),
        ] {
            let (out, _) = ask(replies);
            assert!(matches!(out, Err(ListError::Incomplete(_))), "{what}: {out:?}");
        }
        let (out, _) = ask(vec![s(), q(json!({ "ids": ["a"], "total": 2 })), q(json!({ "ids": ["b"], "total": 3 }))]);
        assert!(matches!(out, Err(ListError::Read(_))), "changed meanwhile: {out:?}");
    }

    /// The exact bodies: the question for a verdict, the reset, and a score
    /// written whole without its id.
    #[test]
    fn the_requests_are_what_stalwart_takes() {
        let (port, rx) = spawn_mock_server(vec![
            NORMAL_SESSION_FIXTURE.to_string(),
            // The rules' tags add up to 2.2; the classifier's +8 is in the total only.
            reply("x:Action/set", json!({ "created": { "k2": { "score": 10.2, "tags": { "RCPT_COUNT_ONE": { "score": 0.0 }, "HELO_NOT_FQDN": { "score": 2.2 } } } } })),
            reply("x:Action/set", json!({ "created": { "k2": { "score": 2.2, "tags": { "RCPT_COUNT_ONE": { "score": 0.0 }, "HELO_NOT_FQDN": { "score": 2.2 } } } } })),
            reply("x:Action/set", json!({ "created": { "k2": { "score": 0.0, "tags": {} } } })),
            reply("x:Task/set", json!({ "created": { "k2": { "id": "t9" } } })),
            reply("x:Task/get", json!({ "list": [{ "id": "t9", "status": { "@type": "Pending" } }] })),
            reply("x:Task/get", json!({ "list": [], "notFound": ["t9"] })),
        ]);
        let client = StalwartClient::new(format!("http://127.0.0.1:{port}"), "k2-test-key");
        assert_eq!(client.spam_classifier_gives_a_verdict("alice@example.test"), Ok(true));
        assert_eq!(client.spam_classifier_gives_a_verdict("postmaster@localhost"), Ok(false));
        client.spam_classifier_gives_a_verdict("postmaster@localhost").expect_err("no tags is no answer");
        assert_eq!(client.queue_spam_classifier_reset().as_deref(), Ok("t9"));
        assert_eq!((client.task_is_done("t9"), client.task_is_done("t9")), (Ok(false), Ok(true)));
        let _ = rx.recv().expect("session");
        let asked = body_json(&rx.recv().expect("verdict"))["methodCalls"][0][1]["create"]["k2"].clone();
        assert_eq!((&asked["@type"], &asked["envRcptTo"]), (&json!("ClassifySpam"), &json!({ "alice@example.test": true })));
        let _ = (rx.recv(), rx.recv());
        let task = body_json(&rx.recv().expect("reset"))["methodCalls"][0][1]["create"]["k2"].clone();
        assert_eq!((&task["@type"], &task["maintenanceType"]), (&json!("SpamFilterMaintenance"), &json!("reset")));
    }
}

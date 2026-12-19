//! Tests for the 0.45.1 field-fix reconcile. Fixtures only: a recording
//! fake registry, captured Stalwart object shapes, the checked-in
//! spam-filter release excerpts. Never a real Stalwart, never the network.

use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use super::*;
use crate::mail::cert_names::PointsHere;
use crate::mail::cert_owner::CertMgmtApi;
use std::cell::RefCell;

// ── Fixtures ────────────────────────────────────────────────────────────

/// The `mx` route as Stalwart 0.16.10 returns it (rehearsal 2026-10-08).
fn mx_route(strategy: &str) -> Value {
    serde_json::json!({
        "id": "jinysbhmadab",
        "name": "mx",
        "@type": "Mx",
        "ipLookupStrategy": strategy,
        "maxMultihomed": 2,
        "maxMxHosts": 2,
        "description": null,
    })
}

fn local_route() -> Value {
    serde_json::json!({ "id": "jinysbhmadqb", "name": "local", "@type": "Local" })
}

fn tls(id: &str, name: &str, dane: &str) -> Value {
    serde_json::json!({
        "id": id,
        "name": name,
        "allowInvalidCerts": name == "invalid-tls",
        "dane": dane,
        "mtaSts": "optional",
        "startTls": "optional",
        "description": null,
    })
}

fn default_tls() -> Vec<Value> {
    vec![tls("jinysbhmacab", "invalid-tls", "optional"), tls("jinysbhmacqb", "default", "optional")]
}

fn excerpt(file: &str) -> Vec<Value> {
    let raw = match file {
        "v3.0.1" => include_str!("../fixtures/spam-filter-v3.0.1-dnsbl.json"),
        "v3.0.2" => include_str!("../fixtures/spam-filter-v3.0.2-dnsbl.json"),
        other => panic!("no excerpt {other}"),
    };
    let doc: Value = serde_json::from_str(raw).expect("excerpt JSON");
    doc["SpamDnsblServer"].as_array().expect("SpamDnsblServer list").clone()
}

/// The 3 DNSBL rules as the registry stores them: the release objects
/// plus a server-set id.
fn dnsbl_from(version: &str) -> Vec<Value> {
    excerpt(version)
        .into_iter()
        .enumerate()
        .map(|(i, mut o)| {
            o["id"] = Value::String(format!("jinysczmb{i}aa"));
            o
        })
        .collect()
}

fn v(s: &str) -> Ver {
    parse_version(s).expect("version")
}

/// The `x:SpamClassifier` singleton as a 0.16.25 box returns it: the
/// schema defaults (checked-in excerpt) plus the default `FtrlFh` model.
fn stalwart_classifier() -> Value {
    let doc: Value = serde_json::from_str(include_str!("../fixtures/stalwart-0.16.25-spam-classifier-defaults.json"))
        .expect("defaults JSON");
    let mut obj = doc["x:SpamClassifier"]["defaults"].clone();
    obj["id"] = Value::String("singleton".into());
    obj["model"] = serde_json::json!({
        "@type": "FtrlFh",
        "featureL2Normalize": true,
        "featureLogScale": true,
        "parameters": { "alpha": 2.0, "beta": 1.0, "l1Ratio": 0.001, "l2Ratio": 0.0001, "numFeatures": "20" },
    });
    obj
}

/// The PROB_* + allow tags as the registry stores them (release objects
/// plus a server-set id).
fn prob_tags() -> Vec<Value> {
    let doc: Value = serde_json::from_str(include_str!("../fixtures/spam-filter-v3.0.2-prob-tags.json")).expect("tags JSON");
    doc["SpamTag"]
        .as_array()
        .expect("SpamTag list")
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let mut o = o.clone();
            o["id"] = Value::String(format!("tag{i}"));
            o
        })
        .collect()
}

fn classifier_off() -> Value {
    let mut c = stalwart_classifier();
    c["model"] = serde_json::json!({ "@type": "Disabled" });
    c
}

fn tag_score(tags: &[Value], name: &str) -> f64 {
    tags.iter()
        .find(|t| t["tag"] == name)
        .unwrap_or_else(|| panic!("no tag {name}"))["score"]
        .as_f64()
        .expect("score")
}

// ── Recording fake registry ─────────────────────────────────────────────

/// The reconcile's clock in these tests.
const NOW: i64 = 1_760_000_000;

/// A mailbox with this `encryptionAtRest` type.
fn mailbox(id: &str, encryption: &str) -> (String, Option<Value>) {
    (id.into(), Some(serde_json::json!({ "id": id, "@type": "User", "encryptionAtRest": { "@type": encryption } })))
}

/// What `mailbox_encryption` answers.
type Mailboxes = Result<Vec<(String, Option<Value>)>, String>;

struct Fake {
    cm: RefCell<CertManagement>,
    routes: RefCell<Vec<Value>>,
    tls: RefCell<Vec<Value>>,
    dnsbl: RefCell<Vec<Value>>,
    url: RefCell<Option<String>>,
    tasks: RefCell<Vec<AcmeTask>>,
    classifier: RefCell<Value>,
    tags: RefCell<Vec<Value>>,
    reset_err: RefCell<Option<String>>,
    /// Training samples held, (ham, spam).
    samples: RefCell<Result<(u64, u64), String>>,
    /// The accounts, as `mailbox_encryption` gives them.
    mailboxes: RefCell<Mailboxes>,
    installed_at: Option<i64>,
    reload_err: Option<String>,
    set_err: Option<(String, String)>,
    calls: RefCell<Vec<String>>,
}

impl Fake {
    fn new() -> Self {
        Fake {
            cm: RefCell::new(CertManagement::Automatic {
                acme_provider_id: "acme-p1".into(),
                subject_alternative_names: vec![],
            }),
            routes: RefCell::new(vec![mx_route("v4ThenV6"), local_route()]),
            tls: RefCell::new(default_tls()),
            dnsbl: RefCell::new(dnsbl_from("v3.0.1")),
            url: RefCell::new(Some(RULES_URL_LATEST.into())),
            tasks: RefCell::new(vec![]),
            classifier: RefCell::new(stalwart_classifier()),
            tags: RefCell::new(prob_tags()),
            reset_err: RefCell::new(None),
            samples: RefCell::new(Ok((0, 0))),
            mailboxes: RefCell::new(Ok(vec![mailbox("u1", "Disabled"), ("g1".into(), Some(serde_json::json!({ "id": "g1", "@type": "Group" })))])),
            installed_at: Some(NOW - 30 * 86_400),
            reload_err: None,
            set_err: None,
            calls: RefCell::new(vec![]),
        }
    }
    fn log(&self, s: String) {
        self.calls.borrow_mut().push(s);
    }
    fn writes(&self) -> Vec<String> {
        self.calls
            .borrow()
            .iter()
            .filter(|c| c.starts_with("set") || c.starts_with("reload") || c.starts_with("task"))
            .cloned()
            .collect()
    }
    fn fail(&self, what: &str, id: &str) -> Result<(), String> {
        match &self.set_err {
            Some((w, i)) if w == what && i == id => Err(format!("{what} update rejected — invalidPatch")),
            _ => Ok(()),
        }
    }
}

fn replace(list: &RefCell<Vec<Value>>, id: &str, body: &Value) {
    for o in list.borrow_mut().iter_mut() {
        if o["id"] == id {
            let name = o["name"].clone();
            *o = body.clone();
            o["id"] = Value::String(id.into());
            o["name"] = name;
        }
    }
}

impl CertMgmtApi for Fake {
    fn mail_domain_id(&self, host: &str) -> Result<Option<String>, String> {
        self.log(format!("id {host}"));
        Ok(Some("dom-1".into()))
    }
    fn get(&self, _id: &str) -> Result<CertManagement, String> {
        self.log("get-cm".into());
        Ok(self.cm.borrow().clone())
    }
    fn set_manual(&self, id: &str) -> Result<(), String> {
        self.log(format!("set-manual {id}"));
        Ok(())
    }
    fn set_locked(&self, id: &str, provider: &str, host: &str) -> Result<(), String> {
        self.log(format!("set-locked {id} {provider} {host}"));
        *self.cm.borrow_mut() = CertManagement::Automatic {
            acme_provider_id: provider.into(),
            subject_alternative_names: vec![host.into()],
        };
        Ok(())
    }
    fn acme_providers(&self) -> Result<Vec<String>, String> {
        Ok(vec!["acme-p1".into()])
    }
}

impl DefaultsApi for Fake {
    fn mta_routes(&self) -> Result<Vec<Value>, String> {
        self.log("get-routes".into());
        Ok(self.routes.borrow().clone())
    }
    fn mta_route_set(&self, id: &str, obj: Value) -> Result<(), String> {
        self.log(format!("set-route {id} {obj}"));
        self.fail("route", id)?;
        replace(&self.routes, id, &obj);
        Ok(())
    }
    fn tls_strategies(&self) -> Result<Vec<Value>, String> {
        self.log("get-tls".into());
        Ok(self.tls.borrow().clone())
    }
    fn tls_strategy_set(&self, id: &str, obj: Value) -> Result<(), String> {
        self.log(format!("set-tls {id} {}", obj["dane"]));
        self.fail("tls", id)?;
        replace(&self.tls, id, &obj);
        Ok(())
    }
    fn dnsbl_servers(&self) -> Result<Vec<Value>, String> {
        self.log("get-dnsbl".into());
        Ok(self.dnsbl.borrow().clone())
    }
    fn dnsbl_server_set(&self, id: &str, obj: Value) -> Result<(), String> {
        self.log(format!("set-dnsbl {id}"));
        self.fail("dnsbl", id)?;
        replace(&self.dnsbl, id, &obj);
        Ok(())
    }
    fn spam_rules_url(&self) -> Result<Option<String>, String> {
        self.log("get-url".into());
        Ok(self.url.borrow().clone())
    }
    fn set_spam_rules_url(&self, url: &str) -> Result<(), String> {
        self.log(format!("set-url {url}"));
        *self.url.borrow_mut() = Some(url.into());
        Ok(())
    }
    fn reload_settings(&self) -> Result<(), String> {
        self.log("reload".into());
        match &self.reload_err {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    }
    fn acme_tasks(&self) -> Result<Vec<AcmeTask>, String> {
        self.log("get-tasks".into());
        Ok(self.tasks.borrow().clone())
    }
    fn queue_acme_renewal(&self, domain_id: &str) -> Result<String, String> {
        self.log(format!("task-create {domain_id}"));
        Ok("task-k2-1".into())
    }
    fn spam_classifier(&self) -> Result<Value, String> {
        self.log("get-classifier".into());
        Ok(self.classifier.borrow().clone())
    }
    fn spam_classifier_set(&self, patch: Value) -> Result<(), String> {
        self.log(format!("set-classifier {patch}"));
        self.fail("classifier", "singleton")?;
        let mut c = self.classifier.borrow_mut();
        for (k, v) in patch.as_object().expect("patch object") {
            c[k.as_str()] = v.clone();
        }
        Ok(())
    }
    fn queue_spam_classifier_reset(&self) -> Result<String, String> {
        self.log("task-reset".into());
        match self.reset_err.borrow().clone() {
            Some(e) => Err(e),
            None => Ok("task-reset-1".into()),
        }
    }
    fn spam_sample_totals(&self) -> Result<(u64, u64), String> {
        self.log("get-samples".into());
        self.samples.borrow().clone()
    }
    fn mailbox_hiding_samples(&self) -> Result<Option<String>, String> {
        self.log("get-mailboxes".into());
        self.mailboxes.borrow().clone().map(|rows| hides_samples(&rows))
    }
    fn spam_tags(&self) -> Result<Vec<Value>, String> {
        self.log("get-tags".into());
        Ok(self.tags.borrow().clone())
    }
    fn spam_tag_set(&self, id: &str, obj: Value) -> Result<(), String> {
        self.log(format!("set-tag {id} {} {}", obj["tag"].as_str().unwrap_or("?"), obj["score"]));
        self.fail("tag", id)?;
        for o in self.tags.borrow_mut().iter_mut() {
            if o["id"] == id {
                *o = obj.clone();
                o["id"] = Value::String(id.into());
            }
        }
        Ok(())
    }
}

/// [`Fake`], its classifier unreadable.
struct Unreadable<'a>(&'a Fake);

impl CertMgmtApi for Unreadable<'_> {
    fn mail_domain_id(&self, host: &str) -> Result<Option<String>, String> {
        self.0.mail_domain_id(host)
    }
    fn get(&self, _id: &str) -> Result<CertManagement, String> {
        self.0.get(_id)
    }
    fn set_manual(&self, id: &str) -> Result<(), String> {
        self.0.set_manual(id)
    }
    fn set_locked(&self, id: &str, provider: &str, host: &str) -> Result<(), String> {
        self.0.set_locked(id, provider, host)
    }
    fn acme_providers(&self) -> Result<Vec<String>, String> {
        self.0.acme_providers()
    }
}

impl DefaultsApi for Unreadable<'_> {
    fn mta_routes(&self) -> Result<Vec<Value>, String> {
        self.0.mta_routes()
    }
    fn mta_route_set(&self, id: &str, obj: Value) -> Result<(), String> {
        self.0.mta_route_set(id, obj)
    }
    fn tls_strategies(&self) -> Result<Vec<Value>, String> {
        self.0.tls_strategies()
    }
    fn tls_strategy_set(&self, id: &str, obj: Value) -> Result<(), String> {
        self.0.tls_strategy_set(id, obj)
    }
    fn dnsbl_servers(&self) -> Result<Vec<Value>, String> {
        self.0.dnsbl_servers()
    }
    fn dnsbl_server_set(&self, id: &str, obj: Value) -> Result<(), String> {
        self.0.dnsbl_server_set(id, obj)
    }
    fn spam_rules_url(&self) -> Result<Option<String>, String> {
        self.0.spam_rules_url()
    }
    fn set_spam_rules_url(&self, url: &str) -> Result<(), String> {
        self.0.set_spam_rules_url(url)
    }
    fn reload_settings(&self) -> Result<(), String> {
        self.0.reload_settings()
    }
    fn acme_tasks(&self) -> Result<Vec<AcmeTask>, String> {
        self.0.acme_tasks()
    }
    fn queue_acme_renewal(&self, domain_id: &str) -> Result<String, String> {
        self.0.queue_acme_renewal(domain_id)
    }
    fn spam_classifier(&self) -> Result<Value, String> {
        Err("connection refused".into())
    }
    fn spam_classifier_set(&self, patch: Value) -> Result<(), String> {
        self.0.spam_classifier_set(patch)
    }
    fn queue_spam_classifier_reset(&self) -> Result<String, String> {
        self.0.queue_spam_classifier_reset()
    }
    fn spam_sample_totals(&self) -> Result<(u64, u64), String> {
        self.0.spam_sample_totals()
    }
    fn mailbox_hiding_samples(&self) -> Result<Option<String>, String> {
        self.0.mailbox_hiding_samples()
    }
    fn spam_tags(&self) -> Result<Vec<Value>, String> {
        self.0.spam_tags()
    }
    fn spam_tag_set(&self, id: &str, obj: Value) -> Result<(), String> {
        self.0.spam_tag_set(id, obj)
    }
}

fn task(id: &str, domain: &str, state: &str) -> AcmeTask {
    AcmeTask {
        id: id.into(),
        domain_id: domain.into(),
        state: state.into(),
        reason: (state != "Pending").then(|| "connection refused".to_string()),
        at: Some("2026-10-07T20:00:00Z".into()),
        due: None,
    }
}

struct Inputs {
    owner: CertOwner,
    plan: Option<&'static str>,
    served: &'static str,
    points: PointsHere,
}

impl Inputs {
    fn stalwart() -> Self {
        Inputs { owner: CertOwner::StalwartAcme, plan: Some("tls-alpn"), served: "self-signed", points: PointsHere::Yes }
    }
}

fn run(api: &Fake, inp: &Inputs, installed: &str, markers: Option<Markers>, restart_ok: bool) -> (Outcome, usize) {
    let served = || inp.served.to_string();
    let points = || inp.points.clone();
    let ctx = Ctx {
        cert: CertInputs {
            host: "mail.example.com",
            owner: inp.owner,
            port_plan: inp.plan,
            served_state: &served,
            points_here: &points,
        },
        installed: Some(installed),
        mail_installed_at: api.installed_at,
        now: NOW,
    };
    let mut restarts = 0usize;
    let mut restart = || {
        restarts += 1;
        if restart_ok {
            Ok(())
        } else {
            Err("no door (mail helper missing)".to_string())
        }
    };
    let out = reconcile(api, &ctx, markers, &mut restart);
    (out, restarts)
}

// ── Versions + markers ──────────────────────────────────────────────────

#[test]
fn versions_parse_and_order() {
    assert_eq!(parse_version("0.16.10"), Some((0, 16, 10)));
    assert_eq!(parse_version("v0.16.20"), Some((0, 16, 20)));
    assert_eq!(parse_version("0.16.25-k2.1"), Some((0, 16, 25)));
    assert_eq!(parse_version("0.16"), None);
    assert_eq!(parse_version("garbage"), None);
    assert!(v("0.16.10") < V_DANE_SELF_OFF && v("0.16.20") >= V_DANE_SELF_OFF);
    assert!(v("0.16.22") < V_BIT_AND && v("0.16.23") >= V_BIT_AND);
}

#[test]
fn markers_round_trip_and_garbage_is_loud() {
    assert_eq!(parse_markers(None).expect("null"), Markers::default());
    assert_eq!(parse_markers(Some("  ")).expect("empty"), Markers::default());
    let err = parse_markers(Some("{not json")).expect_err("garbage");
    assert!(err.contains("outbound_json"), "{err}");
    let m = Markers {
        mx_route: Some(RouteMark { id: "r".into(), from: "v4ThenV6".into(), to: Some("v4Only".into()), at: 5 }),
        dane: vec![DaneMark { id: "t".into(), name: "default".into(), from: "optional".into(), at: 5 }],
        ..Default::default()
    };
    let json = serde_json::to_string(&m).expect("ser");
    assert!(json.contains("\"mxRoute\"") && json.contains("\"dane\""), "{json}");
    assert!(!json.contains("spamUrl") && !json.contains("pendingReload"), "only what changed: {json}");
    assert_eq!(parse_markers(Some(&json)).expect("back"), m);
}

// ── x:Task/get parser ───────────────────────────────────────────────────

#[test]
fn acme_task_parser_reads_pending_retry_failed_and_refuses_unknowns() {
    let reply = serde_json::json!({
        "list": [
            { "id": "t1", "@type": "AcmeRenewal", "domainId": "dom-1",
              "status": { "@type": "Pending", "createdAt": "2026-10-07T10:00:00Z", "due": "2026-10-07T10:00:00Z" } },
            { "id": "t2", "@type": "AcmeRenewal", "domainId": "dom-1",
              "status": { "@type": "Retry", "createdAt": "2026-10-07T11:00:00Z", "due": "2026-10-07T11:02:08Z",
                          "attemptNumber": 2, "failureReason": "tls-alpn-01: connection refused" } },
            { "id": "t3", "@type": "AcmeRenewal", "domainId": "dom-2",
              "status": { "@type": "Failed", "createdAt": "2026-10-06T09:00:00Z", "failedAt": "2026-10-06T09:05:00Z",
                          "failedAttemptNumber": 3, "failureReason": "rateLimited" } },
        ],
        "notFound": [],
    });
    let t = parse_acme_tasks(&reply).expect("parse");
    assert_eq!(t.len(), 3);
    assert_eq!((t[0].state.as_str(), t[0].reason.as_deref()), ("Pending", None));
    assert_eq!(t[0].due.as_deref(), Some("2026-10-07T10:00:00Z"));
    assert_eq!((t[1].state.as_str(), t[1].reason.as_deref()), ("Retry", Some("tls-alpn-01: connection refused")));
    assert!(t[1].is_live() && t[0].is_live() && !t[2].is_live());
    assert_eq!(t[2].at.as_deref(), Some("2026-10-06T09:05:00Z"), "Failed reports failedAt");
    assert_eq!(t[2].domain_id, "dom-2");

    let unknown = serde_json::json!({ "list": [
        { "id": "t9", "@type": "AcmeRenewal", "domainId": "d", "status": { "@type": "Running" } } ] });
    assert!(parse_acme_tasks(&unknown).expect_err("unknown status").contains("Running"));
    // 0.16.10 can't filter by type: other task types are skipped.
    let other = serde_json::json!({ "list": [
        { "id": "t8", "@type": "DkimManagement", "domainId": "d", "status": { "@type": "Pending" } } ] });
    assert!(parse_acme_tasks(&other).expect("skip").is_empty());
    let untyped = serde_json::json!({ "list": [ { "id": "t7", "status": { "@type": "Pending" } } ] });
    assert!(parse_acme_tasks(&untyped).expect_err("no @type").contains("t7"));
    assert!(parse_acme_tasks(&serde_json::json!({})).is_err(), "no list is loud");
    // The exact Failed task a scratch Stalwart 0.16.10 returned (2026-10-08).
    let live = serde_json::json!({ "list": [{ "domainId": "b", "status": { "createdAt": "2026-10-08T05:52:13Z",
        "failedAt": "2026-10-08T05:52:13Z", "failedAttemptNumber": 0,
        "failureReason": "Invalid request: ACME not configured for domain", "@type": "Failed" },
        "@type": "AcmeRenewal", "id": "jiotgfghkrqa" }] });
    let t = parse_acme_tasks(&live).expect("live shape");
    assert_eq!(t[0].reason.as_deref(), Some("Invalid request: ACME not configured for domain"));
    assert_eq!((t[0].state.as_str(), t[0].domain_id.as_str()), ("Failed", "b"));
}

// ── A4 ──────────────────────────────────────────────────────────────────

/// The vendored v3.0.1 bodies are byte-equal (as JSON) to the checked-in
/// release excerpt — no download in tests.
#[test]
fn vendored_v301_tags_match_the_release_excerpt() {
    let objs = excerpt("v3.0.1");
    assert_eq!(objs.len(), 3);
    for o in &objs {
        let name = o["name"].as_str().expect("name");
        assert!(REPAIR_NAMES.contains(&name), "{name}");
        assert_eq!(v301_tag(name).expect("vendored"), o["tag"], "{name}");
    }
    assert!(v301_tag("STWT_OTHER").is_none());
    // And v3.0.2 differs only in `tag` (HF1).
    for (a, b) in excerpt("v3.0.1").iter().zip(excerpt("v3.0.2").iter()) {
        assert_eq!(a["name"], b["name"]);
        assert_eq!(a["zone"], b["zone"]);
        assert_eq!(a["@type"], b["@type"]);
        assert_eq!(a["enable"], b["enable"]);
        assert_ne!(a["tag"], b["tag"]);
    }
}

#[test]
fn function_scanner_flags_bit_and_but_not_known_functions_or_literals() {
    assert_eq!(called_functions("bit_and(octets[3], 2) != 0"), vec!["bit_and"]);
    assert_eq!(called_functions("is_ip_in_cidr(ip, '10.0.0.0/8')"), vec!["is_ip_in_cidr"]);
    assert!(called_functions("'bit_and(' + value").is_empty(), "inside quotes");
    assert!(called_functions("\"bit_and(x)\"").is_empty(), "double quotes");
    assert!(called_functions("octets[3] == 16").is_empty());
    assert_eq!(called_functions("key_exists ('surbl-hashbl', host)"), vec!["key_exists"]);
    let known = known_functions(v("0.16.20"));
    let flagged = |e: &str| {
        let obj = serde_json::json!({ "tag": { "else": "false", "match": { "0": { "if": e, "then": "'X'" } } } });
        unknown_functions(&obj, &known)
    };
    assert_eq!(flagged("bit_and(x, 2)"), vec!["bit_and"]);
    assert!(flagged("is_ip_in_cidr(ip, '1.2.3.0/24')").is_empty());
    assert!(flagged("'bit_and(' == value").is_empty());
    // A list-shaped `match` is read too.
    let arr = serde_json::json!({ "else": "false", "match": [ { "if": "bit_and(a, 1)", "then": "'Y'" } ] });
    assert_eq!(unknown_functions(&arr, &known), vec!["bit_and"]);
    // From 0.16.23 bit_and is known.
    assert!(unknown_functions(&arr, &known_functions(v("0.16.23"))).is_empty());
}

/// K2's function list for the 0.16.x pin = the copy taken from Stalwart
/// 0.16.20 (`FUNCTIONS` + `ASYNC_FUNCTIONS`), same length, same names.
#[test]
fn function_list_matches_stalwart_0_16_20() {
    let copy: Vec<&str> = include_str!("../fixtures/stalwart-0.16.20-expr-functions.txt")
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .collect();
    assert_eq!(copy.len(), STALWART_0_16_FUNCTIONS.len());
    assert_eq!(copy, STALWART_0_16_FUNCTIONS);
    assert!(!copy.contains(&"bit_and"));
}

#[test]
fn spam_repair_rewrites_exactly_the_three_bit_and_rules() {
    let servers = dnsbl_from("v3.0.2");
    let plan = plan_spam_repair(&servers, v("0.16.10"));
    assert_eq!(plan.len(), 3, "{plan:?}");
    for (w, s) in plan.iter().zip(servers.iter()) {
        assert_eq!(w.id, s["id"].as_str().expect("id"));
        assert_eq!(w.body["tag"], v301_tag(&w.name).expect("tag"));
        assert!(w.body.get("id").is_none() && w.body.get("name").is_none(), "read-only id/name left out");
        assert_eq!(w.body["@type"], s["@type"], "@type rides along (HF3)");
        assert_eq!(w.body["zone"], s["zone"], "zone untouched");
        assert_eq!(w.body["enable"], s["enable"]);
    }
    assert_eq!(plan_spam_repair(&servers, v("0.16.20")).len(), 3, "0.16.20 lacks bit_and too");
    assert!(plan_spam_repair(&servers, v("0.16.23")).is_empty(), "never revert a box that has bit_and");
    assert!(plan_spam_repair(&dnsbl_from("v3.0.1"), v("0.16.10")).is_empty(), "already v3.0.1");
    // An unknown rule using bit_and is never written (the doctor names it).
    let mut odd = servers[0].clone();
    odd["name"] = "STWT_SOMETHING_NEW".into();
    odd["id"] = "x1".into();
    assert!(plan_spam_repair(&[odd.clone()], v("0.16.10")).is_empty());
    let check = spam_rules_load_check(&Ok(vec![("SpamDnsblServer".into(), odd)]), Some(v("0.16.10")));
    assert_eq!(check.status, ST_WARN);
    assert!(check.detail.contains("STWT_SOMETHING_NEW") && check.detail.contains("bit_and"), "{}", check.detail);
}

#[test]
fn spam_url_is_pinned_only_from_stalwarts_latest_default_and_once() {
    let old = Some(v("0.16.20"));
    assert_eq!(plan_spam_url(Some(RULES_URL_LATEST), None, old), Some(RULES_URL_PINNED));
    assert_eq!(plan_spam_url(Some(RULES_URL_LATEST), None, None), Some(RULES_URL_PINNED), "unknown → v3.0.1");
    assert_eq!(plan_spam_url(Some("https://example.com/rules.json.gz"), None, old), None, "a person set it");
    assert_eq!(plan_spam_url(None, None, old), None, "unset = no downloads; leave it");
    assert_eq!(plan_spam_url(Some(RULES_URL_PINNED), None, old), None);
    let mark = UrlMark { from: RULES_URL_LATEST.into(), to: RULES_URL_PINNED.into(), at: 1 };
    assert_eq!(plan_spam_url(Some(RULES_URL_LATEST), Some(&mark), old), None, "K2 pinned once already");
    assert_eq!(plan_spam_url(Some(RULES_URL_PINNED), Some(&mark), old), None, "already right");
}

/// HF2 (0.45.4): the pin moves with the installed Stalwart. 0.16.25 has
/// `bit_and`, so a fresh box pins v3.0.2 and K2's own v3.0.1 pin moves
/// to v3.0.2 after the upgrade. A URL a person changed never moves.
#[test]
fn spam_url_pin_moves_to_v3_0_2_on_a_stalwart_with_bit_and() {
    assert_eq!(rules_url_for(Some(v("0.16.22"))), RULES_URL_PINNED);
    assert_eq!(rules_url_for(Some(v("0.16.23"))), RULES_URL_PINNED_BIT_AND);
    assert_eq!(rules_url_for(Some(v(crate::mail::supervisor::STALWART_PINNED_VERSION))), RULES_URL_PINNED_BIT_AND);
    assert_eq!(rules_url_for(None), RULES_URL_PINNED);
    let new = Some(v("0.16.25"));
    assert_eq!(plan_spam_url(Some(RULES_URL_LATEST), None, new), Some(RULES_URL_PINNED_BIT_AND));
    let k2_v301 = UrlMark { from: RULES_URL_LATEST.into(), to: RULES_URL_PINNED.into(), at: 1 };
    assert_eq!(plan_spam_url(Some(RULES_URL_PINNED), Some(&k2_v301), new), Some(RULES_URL_PINNED_BIT_AND));
    assert_eq!(plan_spam_url(Some(RULES_URL_PINNED), Some(&k2_v301), None), None, "version unknown: no move");
    // A person changed it after K2's pin (to latest, or another URL).
    assert_eq!(plan_spam_url(Some(RULES_URL_LATEST), Some(&k2_v301), new), None);
    assert_eq!(plan_spam_url(Some("https://example.com/r.json.gz"), Some(&k2_v301), new), None);
    // K2 set v3.0.2 already → nothing; on an old version it would go back.
    let k2_v302 = UrlMark { to: RULES_URL_PINNED_BIT_AND.into(), ..k2_v301.clone() };
    assert_eq!(plan_spam_url(Some(RULES_URL_PINNED_BIT_AND), Some(&k2_v302), new), None);
    assert_eq!(
        plan_spam_url(Some(RULES_URL_PINNED_BIT_AND), Some(&k2_v302), Some(v("0.16.20"))),
        Some(RULES_URL_PINNED)
    );
    assert_eq!(rules_url_label(RULES_URL_PINNED_BIT_AND), "v3.0.2");
    assert_eq!(rules_url_label(RULES_URL_LATEST), "releases/latest");
}

/// The functions v3.0.2 calls (release asset, 2026-10-10) all exist in
/// the 0.16.25 table: K2 can pin it there and never repair it.
#[test]
fn spam_filter_v3_0_2_functions_load_on_0_16_25() {
    let v302 = [
        "bit_and", "contains", "contains_ignore_case", "ends_with", "has_digits", "hash",
        "if_then", "is_empty", "is_intersect", "key_exists", "len", "split", "split_once",
        "starts_with", "to_lowercase", "to_uppercase", "trim",
    ];
    let known = known_functions(v("0.16.25"));
    for f in v302 {
        assert!(known.contains(&f), "{f} missing from 0.16.25");
    }
    assert!(!known_functions(v("0.16.20")).contains(&"bit_and"));
}

/// The 0.16.25 function table, copied verbatim from upstream
/// `crates/common/src/expr/functions/mod.rs` at v0.16.25: 0.16.20's
/// table plus `bit_and` and nothing else.
#[test]
fn function_list_matches_stalwart_0_16_25() {
    let copy: Vec<&str> = include_str!("../fixtures/stalwart-0.16.25-expr-functions.txt")
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .collect();
    let mut ours = known_functions(v("0.16.25"));
    let mut theirs = copy.clone();
    ours.sort_unstable();
    theirs.sort_unstable();
    assert_eq!(ours, theirs);
}

/// A box K2 pinned to v3.0.1 on 0.16.20, after the 0.16.25 upgrade:
/// the URL moves to v3.0.2 (original `from` kept), DANE comes back, no
/// rule is rewritten, one reload.
#[test]
fn reconcile_after_the_0_16_25_upgrade_moves_k2s_rules_pin() {
    let api = Fake::new();
    *api.dnsbl.borrow_mut() = dnsbl_from("v3.0.2");
    let k2 = Inputs { owner: CertOwner::K2, ..Inputs::stalwart() };
    let (out, _) = run(&api, &k2, "0.16.10", Some(Markers::default()), true);
    assert_eq!(out.markers.spam_url.as_ref().map(|u| u.to.as_str()), Some(RULES_URL_PINNED));
    assert_eq!(out.markers.spam_repair.len(), 3);
    api.calls.borrow_mut().clear();
    let (out2, _) = run(&api, &k2, "0.16.25", Some(out.markers), true);
    let w = api.writes();
    assert!(w.contains(&format!("set-url {RULES_URL_PINNED_BIT_AND}")), "{w:?}");
    assert!(!w.iter().any(|c| c.starts_with("set-dnsbl")), "0.16.25 has bit_and: {w:?}");
    assert_eq!(w.iter().filter(|c| c.starts_with("set-tls")).count(), 2, "DANE back: {w:?}");
    assert_eq!(w.last().map(String::as_str), Some("reload"));
    assert_eq!(w.iter().filter(|c| *c == "reload").count(), 1);
    let mark = out2.markers.spam_url.clone().expect("mark");
    assert_eq!(mark.to, RULES_URL_PINNED_BIT_AND);
    assert_eq!(mark.from, RULES_URL_LATEST, "the original from survives the move");
    assert!(out2.lines.iter().any(|l| l.contains("pinned to v3.0.2 (was v3.0.1; Stalwart 0.16.25)")), "{:?}", out2.lines);
    // And then it is settled.
    api.calls.borrow_mut().clear();
    let (out3, _) = run(&api, &k2, "0.16.25", Some(out2.markers.clone()), true);
    assert!(api.writes().is_empty(), "{:?}", api.writes());
    assert_eq!(out3.markers, out2.markers);
}

/// A fresh enable on 0.16.25 pins v3.0.2 straight away.
#[test]
fn reconcile_on_a_fresh_0_16_25_box_pins_v3_0_2() {
    let api = Fake::new();
    *api.dnsbl.borrow_mut() = dnsbl_from("v3.0.2");
    let (out, _) = run(&api, &Inputs::stalwart(), "0.16.25", Some(Markers::default()), true);
    let w = api.writes();
    assert!(w.contains(&format!("set-url {RULES_URL_PINNED_BIT_AND}")), "{w:?}");
    assert!(!w.iter().any(|c| c.starts_with("set-dnsbl")), "{w:?}");
    assert!(!w.iter().any(|c| c.starts_with("set-tls")), "0.16.25 keeps DANE optional: {w:?}");
    assert!(out.markers.spam_repair.is_empty());
    assert!(out.markers.dane.is_empty());
}

#[test]
fn spam_rules_load_check_passes_clean_rules() {
    let objs: Vec<(String, Value)> = dnsbl_from("v3.0.1").into_iter().map(|o| ("SpamDnsblServer".to_string(), o)).collect();
    let c = spam_rules_load_check(&Ok(objs), Some(v("0.16.20")));
    assert_eq!(c.status, ST_PASS, "{}", c.detail);
    let bad: Vec<(String, Value)> = dnsbl_from("v3.0.2").into_iter().map(|o| ("SpamDnsblServer".to_string(), o)).collect();
    let c = spam_rules_load_check(&Ok(bad.clone()), Some(v("0.16.20")));
    assert_eq!(c.status, ST_WARN);
    for n in REPAIR_NAMES {
        assert!(c.detail.contains(n), "{}", c.detail);
    }
    assert_eq!(spam_rules_load_check(&Ok(bad), Some(v("0.16.23"))).status, ST_PASS);
    assert_eq!(spam_rules_load_check(&Err("down".into()), Some(v("0.16.20"))).status, ST_UNKNOWN);
    assert_eq!(spam_rules_load_check(&Ok(vec![]), None).status, ST_UNKNOWN);
}

// ── A1 ──────────────────────────────────────────────────────────────────

#[test]
fn mx_route_default_gets_v4only_once_as_a_whole_object() {
    let routes = vec![mx_route("v4ThenV6"), local_route()];
    let RoutePlan::Write { id, body, from } = plan_mx_route(&routes, None) else {
        panic!("expected a write");
    };
    assert_eq!((id.as_str(), from.as_str()), ("jinysbhmadab", "v4ThenV6"));
    assert_eq!(
        body,
        serde_json::json!({
            "@type": "Mx",
            "ipLookupStrategy": "v4Only",
            "maxMultihomed": 2,
            "maxMxHosts": 2,
            "description": null,
        }),
        "whole object minus id + name; enum value case-exact"
    );
    // A person's choice is recorded, never written.
    for s in ["v6ThenV4", "v4Only", "v6Only"] {
        assert_eq!(
            plan_mx_route(&[mx_route(s)], None),
            RoutePlan::Record { id: "jinysbhmadab".into(), from: s.into() }
        );
    }
    // Decided once: a later v4ThenV6 (a person's revert) is left alone.
    let mark = RouteMark { id: "jinysbhmadab".into(), from: "v4ThenV6".into(), to: Some("v4Only".into()), at: 1 };
    assert!(matches!(plan_mx_route(&routes, Some(&mark)), RoutePlan::Skip(_)));
    // A fresh Stalwart (new route id) is decided again.
    let other = RouteMark { id: "gone".into(), ..mark };
    assert!(matches!(plan_mx_route(&routes, Some(&other)), RoutePlan::Write { .. }));
    assert!(matches!(plan_mx_route(&[local_route()], None), RoutePlan::Skip(_)));
}

/// {0.16.10, 0.16.20} × {optional, disable by hand, disable by K2} →
/// the exact writes. A hand-set `disable` is never flipped.
#[test]
fn dane_rule_table() {
    let k2_mark = |id: &str, name: &str| DaneMark { id: id.into(), name: name.into(), from: "optional".into(), at: 1 };
    let writes = |p: &DanePlan| p.writes.iter().map(|w| format!("{} {}", w.name, w.to)).collect::<Vec<_>>();

    // 0.16.10 + optional → disable, marked.
    let p = plan_dane(&default_tls(), &[], v("0.16.10"), 9);
    assert_eq!(writes(&p), vec!["invalid-tls disable", "default disable"]);
    assert_eq!(p.marks.len(), 2);
    assert!(p.writes.iter().all(|w| w.body.get("id").is_none() && w.body.get("name").is_none()));
    assert_eq!(p.writes[1].body["startTls"], "optional", "the rest of the object is written back");
    // 0.16.10 + disable by hand → nothing, no marker (a customer box).
    let hand = vec![tls("a", "invalid-tls", "disable"), tls("b", "default", "disable")];
    let p = plan_dane(&hand, &[], v("0.16.10"), 9);
    assert!(p.writes.is_empty() && p.marks.is_empty());
    // 0.16.10 + disable by K2 → nothing, marker kept.
    let p = plan_dane(&hand, &[k2_mark("a", "invalid-tls"), k2_mark("b", "default")], v("0.16.10"), 9);
    assert!(p.writes.is_empty());
    assert_eq!(p.marks.len(), 2);
    // 0.16.10 + K2 marked but a person turned it back on → respected.
    let p = plan_dane(&default_tls(), &[k2_mark("jinysbhmacqb", "default")], v("0.16.10"), 9);
    assert_eq!(writes(&p), vec!["invalid-tls disable"]);

    // 0.16.20 + optional → nothing.
    let p = plan_dane(&default_tls(), &[], v("0.16.20"), 9);
    assert!(p.writes.is_empty() && p.marks.is_empty());
    // 0.16.20 + disable by hand → never flipped (the same box after its upgrade).
    let p = plan_dane(&hand, &[], v("0.16.20"), 9);
    assert!(p.writes.is_empty());
    // 0.16.20 + disable by K2 → back to optional, markers gone.
    let p = plan_dane(&hand, &[k2_mark("a", "invalid-tls"), k2_mark("b", "default")], v("0.16.20"), 9);
    assert_eq!(writes(&p), vec!["invalid-tls optional", "default optional"]);
    assert!(p.marks.is_empty());
    // Mixed: K2 restores only its own.
    let p = plan_dane(&hand, &[k2_mark("b", "default")], v("0.16.20"), 9);
    assert_eq!(writes(&p), vec!["default optional"]);
    // A marker for a strategy that is gone is dropped.
    let p = plan_dane(&default_tls(), &[k2_mark("gone", "x")], v("0.16.10"), 9);
    assert!(p.marks.iter().all(|m| m.id != "gone"));
}

// ── A2 ──────────────────────────────────────────────────────────────────

fn cert(api: &Fake, inp: &Inputs) -> CertStep {
    let served = || inp.served.to_string();
    let points = || inp.points.clone();
    cert_step(
        api,
        &CertInputs { host: "Mail.Example.com.", owner: inp.owner, port_plan: inp.plan, served_state: &served, points_here: &points },
    )
    .expect("cert step")
}

#[test]
fn cert_lock_cases() {
    // stalwart-acme + empty list → one lock write (+ the guarded retry).
    let api = Fake::new();
    let out = cert(&api, &Inputs::stalwart());
    let CertStep::Locked { previous, retry } = out else { panic!("{out:?}") };
    assert!(previous.is_empty());
    assert_eq!(retry, RetryDecision::Queued { domain_id: "dom-1".into(), task_id: "task-k2-1".into() });
    assert_eq!(api.writes(), vec!["set-locked dom-1 acme-p1 mail.example.com", "task-create dom-1"]);
    // Locked → no write.
    assert_eq!(cert(&api, &Inputs::stalwart()), CertStep::AlreadyLocked);
    assert_eq!(api.writes().len(), 2);
    // Manual → no write.
    let manual = Fake::new();
    *manual.cm.borrow_mut() = CertManagement::Manual;
    assert_eq!(cert(&manual, &Inputs::stalwart()), CertStep::NotAutomatic);
    assert!(manual.writes().is_empty());
    // K2 owner → the Manual path is cert_owner's; not even a read here.
    let k2 = Fake::new();
    assert!(matches!(cert(&k2, &Inputs { owner: CertOwner::K2, ..Inputs::stalwart() }), CertStep::Skipped(_)));
    assert!(k2.calls.borrow().is_empty());
    let unknown = Fake::new();
    assert!(matches!(cert(&unknown, &Inputs { owner: CertOwner::Unknown, ..Inputs::stalwart() }), CertStep::Skipped(_)));
    // Not tls-alpn → Stalwart ACME doesn't run.
    let http = Fake::new();
    assert!(matches!(cert(&http, &Inputs { plan: Some("http-01"), ..Inputs::stalwart() }), CertStep::Skipped(_)));
    assert!(http.calls.borrow().is_empty());
}

/// §10 sign-off (Seoca): a valid certificate + a fresh lock → ZERO
/// AcmeRenewal tasks. The lock only narrows the next scheduled renewal.
#[test]
fn valid_cert_with_a_fresh_lock_queues_zero_acme_orders() {
    let api = Fake::new();
    let out = cert(&api, &Inputs { served: "issued", ..Inputs::stalwart() });
    let CertStep::Locked { retry: RetryDecision::NotQueued(why), .. } = out else { panic!("{out:?}") };
    assert!(why.contains("never re-ordered"), "{why}");
    assert!(!api.calls.borrow().iter().any(|c| c.starts_with("task") || c == "get-tasks"), "{:?}", api.calls.borrow());
    assert_eq!(api.writes(), vec!["set-locked dom-1 acme-p1 mail.example.com"]);
}

#[test]
fn acme_retry_guards() {
    // A record elsewhere → no task.
    let api = Fake::new();
    let out = cert(&api, &Inputs { points: PointsHere::No("mail.example.com A 198.51.100.9 is not this box".into()), ..Inputs::stalwart() });
    let CertStep::Locked { retry: RetryDecision::NotQueued(why), .. } = out else { panic!("{out:?}") };
    assert!(why.contains("add the A record") && why.contains(&format!("{CLI_NAME} hostmail cert renew")), "{why}");
    assert!(!api.writes().iter().any(|w| w.starts_with("task")));
    // DNS unknown → no task.
    let api = Fake::new();
    let out = cert(&api, &Inputs { points: PointsHere::Unknown("timeout".into()), ..Inputs::stalwart() });
    assert!(matches!(out, CertStep::Locked { retry: RetryDecision::NotQueued(_), .. }));
    assert!(!api.writes().iter().any(|w| w.starts_with("task")));
    // An existing Retry (or Pending) task for this Domain → no task.
    for state in ["Retry", "Pending"] {
        let api = Fake::new();
        api.tasks.borrow_mut().push(task("t-old", "dom-1", state));
        let out = cert(&api, &Inputs::stalwart());
        let CertStep::Locked { retry: RetryDecision::NotQueued(why), .. } = out else { panic!("{out:?}") };
        assert!(why.contains("t-old"), "{why}");
        assert!(!api.writes().iter().any(|w| w.starts_with("task")), "{state}");
    }
    // A Failed task, or a live task for ANOTHER Domain, doesn't block.
    let api = Fake::new();
    api.tasks.borrow_mut().push(task("t-failed", "dom-1", "Failed"));
    api.tasks.borrow_mut().push(task("t-other", "dom-9", "Retry"));
    let out = cert(&api, &Inputs::stalwart());
    assert!(matches!(out, CertStep::Locked { retry: RetryDecision::Queued { .. }, .. }), "{out:?}");
    // Missing cert counts like self-signed.
    let api = Fake::new();
    let out = cert(&api, &Inputs { served: "missing", ..Inputs::stalwart() });
    assert!(matches!(out, CertStep::Locked { retry: RetryDecision::Queued { .. }, .. }));
}

/// 0.46.1: after a fresh lock, an expired cert or one that does not cover
/// the mail host queues the one order too; `unknown` (unparseable leaf)
/// never does.
#[test]
fn fresh_lock_retry_covers_expired_and_mismatch() {
    for served in ["expired", "mismatch"] {
        let api = Fake::new();
        let out = cert(&api, &Inputs { served, ..Inputs::stalwart() });
        assert!(matches!(out, CertStep::Locked { retry: RetryDecision::Queued { .. }, .. }), "{served}: {out:?}");
        assert_eq!(api.writes().iter().filter(|w| w.starts_with("task-create")).count(), 1, "{served}");
    }
    let api = Fake::new();
    let out = cert(&api, &Inputs { served: "unknown", ..Inputs::stalwart() });
    assert!(matches!(out, CertStep::Locked { retry: RetryDecision::NotQueued(_), .. }), "{out:?}");
    assert!(!api.writes().iter().any(|w| w.starts_with("task")));
}

// ── 0.46.1 live-cert order (stalwart-acme) ──────────────────────────────

fn locked(api: &Fake) {
    *api.cm.borrow_mut() = CertManagement::Automatic {
        acme_provider_id: "acme-p1".into(),
        subject_alternative_names: vec!["mail.example.com".into()],
    };
}

fn live_order(api: &Fake, points: PointsHere) -> crate::mail::cert_trigger::StalwartOrder {
    let points = move || points.clone();
    live_cert_order(api, "Mail.Example.com.", &points)
}

#[test]
fn live_cert_order_queues_one_task_on_a_locked_automatic_domain() {
    use crate::mail::cert_trigger::StalwartOrder;
    let api = Fake::new();
    locked(&api);
    assert_eq!(live_order(&api, PointsHere::Yes), StalwartOrder::Queued("task-k2-1".into()));
    assert_eq!(api.writes(), vec!["task-create dom-1"], "never anything but the one task");
}

#[test]
fn live_cert_order_guards() {
    use crate::mail::cert_trigger::StalwartOrder;
    // Name list not locked yet (the setup default orders five names).
    let api = Fake::new();
    let out = live_order(&api, PointsHere::Yes);
    assert!(matches!(&out, StalwartOrder::NotNow(w) if w.contains("not locked")), "{out:?}");
    assert!(api.writes().is_empty(), "{:?}", api.writes());
    // Manual / another type: not Stalwart ACME's to order.
    let api = Fake::new();
    *api.cm.borrow_mut() = CertManagement::Manual;
    assert!(matches!(live_order(&api, PointsHere::Yes), StalwartOrder::NotEligible(_)));
    assert!(api.writes().is_empty());
    let api = Fake::new();
    *api.cm.borrow_mut() = CertManagement::Other("Custom".into());
    assert!(matches!(live_order(&api, PointsHere::Yes), StalwartOrder::NotEligible(_)));
    assert!(api.writes().is_empty());
    // Host elsewhere / DNS unknown.
    for points in [PointsHere::No("A 198.51.100.9 is not this box".into()), PointsHere::Unknown("timeout".into())] {
        let api = Fake::new();
        locked(&api);
        assert!(matches!(live_order(&api, points), StalwartOrder::NotNow(_)));
        assert!(api.writes().is_empty());
    }
    // A live task already runs for this Domain.
    for state in ["Pending", "Retry"] {
        let api = Fake::new();
        locked(&api);
        api.tasks.borrow_mut().push(task("t-old", "dom-1", state));
        let out = live_order(&api, PointsHere::Yes);
        assert!(matches!(&out, StalwartOrder::NotNow(w) if w.contains("t-old")), "{out:?}");
        assert!(api.writes().is_empty());
    }
}

// ── The reconcile ───────────────────────────────────────────────────────

/// A customer box: 0.16.10, v3.0.2 rules, defaults everywhere. A4 lands before
/// A1, then exactly one reload.
#[test]
fn reconcile_heals_a_quahog_shaped_box_in_order_with_one_reload() {
    let api = Fake::new();
    *api.dnsbl.borrow_mut() = dnsbl_from("v3.0.2");
    let (out, restarts) = run(&api, &Inputs::stalwart(), "0.16.10", Some(Markers::default()), true);
    assert_eq!(restarts, 0);
    let w = api.writes();
    let pos = |p: &str| w.iter().position(|c| c.starts_with(p)).unwrap_or_else(|| panic!("{p} missing: {w:?}"));
    assert!(pos("set-locked") < pos("set-url"));
    assert!(pos("set-url") < pos("set-dnsbl"), "A4 before A1");
    assert!(pos("set-dnsbl") < pos("set-route"), "A4 before A1");
    assert!(pos("set-route") < pos("set-tls"));
    assert_eq!(w.iter().filter(|c| *c == "reload").count(), 1, "{w:?}");
    assert_eq!(w.last().map(String::as_str), Some("reload"));
    assert_eq!(w.iter().filter(|c| c.starts_with("set-dnsbl")).count(), 3);
    assert_eq!(w.iter().filter(|c| c.starts_with("set-tls")).count(), 2);
    assert!(w.iter().any(|c| c.starts_with("set-route jinysbhmadab") && c.contains("\"ipLookupStrategy\":\"v4Only\"")));
    assert!(pos("set-tls") < pos("set-classifier"), "A5 after A1, before the one reload");
    assert_eq!(w.iter().filter(|c| c.starts_with("set-tag")).count(), 6);
    // url + 3 rules + route + 2 DANE + classifier + 6 learning tag scores (a reset task would need no reload).
    assert_eq!(out.settings_written, 1 + 3 + 1 + 2 + 1 + 6);
    let m = &out.markers;
    assert_eq!(m.mx_route.as_ref().map(|r| r.to.as_deref()), Some(Some("v4Only")));
    assert_eq!(m.dane.len(), 2);
    assert_eq!(m.spam_repair.len(), 3);
    assert_eq!(m.spam_url.as_ref().map(|u| u.to.as_str()), Some(RULES_URL_PINNED));
    assert_eq!(m.acme_retry.as_ref().map(|a| a.task_id.as_str()), Some("task-k2-1"));
    assert!(m.pending_reload.is_none());

    // Second boot: nothing to do, no reload.
    api.calls.borrow_mut().clear();
    let (out2, _) = run(&api, &Inputs::stalwart(), "0.16.10", Some(out.markers.clone()), true);
    assert!(api.writes().is_empty(), "{:?}", api.writes());
    assert_eq!(out2.settings_written, 0);
    assert_eq!(out2.markers, out.markers);
}

/// A customer box after a hand fix: v4Only + DANE disable by hand, v3.0.1
/// rules. No A1/A4 writes; it stays off after the 0.16.20 upgrade.
#[test]
fn reconcile_never_undoes_a_hand_fix() {
    let api = Fake::new();
    *api.routes.borrow_mut() = vec![mx_route("v4Only")];
    *api.tls.borrow_mut() = vec![tls("a", "invalid-tls", "disable"), tls("b", "default", "disable")];
    *api.url.borrow_mut() = Some("https://example.com/my-rules.json.gz".into());
    // The classifier tuned by hand (learnSpamFromTraps false = K2's value, set by a person).
    {
        let mut c = api.classifier.borrow_mut();
        c["minHamSamples"] = serde_json::json!(500);
        c["minSpamSamples"] = serde_json::json!(50);
        c["learnSpamFromRblHits"] = serde_json::json!(3);
        c["learnSpamFromTraps"] = serde_json::json!(false);
    }
    // Every classifier tag rescored by hand (none of the rules' or K2's values).
    for t in api.tags.borrow_mut().iter_mut() {
        if CLASSIFIER_TAGS.iter().any(|r| t["tag"] == r.0) {
            let s = t["score"].as_f64().expect("score");
            t["score"] = serde_json::json!(s + 0.5);
        }
    }
    let (out, _) = run(&api, &Inputs { served: "issued", ..Inputs::stalwart() }, "0.16.10", Some(Markers::default()), true);
    assert_eq!(api.writes(), vec!["set-locked dom-1 acme-p1 mail.example.com"], "lock only");
    let cm = out.markers.spam_classifier.clone().expect("the classifier look is recorded");
    assert!(cm.from.is_empty() && cm.reset_task.is_none() && !cm.reset_due, "{cm:?}");
    assert!(out.markers.spam_tags.is_empty(), "hand-set scores = no K2 marker");
    assert_eq!(out.markers.mx_route.as_ref().map(|r| (r.from.as_str(), r.to.clone())), Some(("v4Only", None)));
    assert!(out.markers.dane.is_empty(), "hand-set = no K2 marker");
    // Upgrade to 0.16.20: still nothing touched.
    api.calls.borrow_mut().clear();
    let (_, _) = run(&api, &Inputs { served: "issued", ..Inputs::stalwart() }, "0.16.20", Some(out.markers), true);
    assert!(api.writes().is_empty(), "{:?}", api.writes());
    let st = dane_disabled_check(&Ok(api.tls.borrow().clone()), &Markers::default(), Some(v("0.16.20")));
    assert_eq!(st.status, ST_WARN, "HF19: stays visible");
    assert!(st.detail.contains(&format!("{CLI_NAME} hostmail outbound dane on")), "{}", st.detail);
}

/// After the 0.16.20 upgrade K2 puts back only what it changed.
#[test]
fn reconcile_restores_k2s_dane_after_the_upgrade() {
    let api = Fake::new();
    let (out, _) = run(&api, &Inputs { owner: CertOwner::K2, ..Inputs::stalwart() }, "0.16.10", Some(Markers::default()), true);
    assert_eq!(out.markers.dane.len(), 2);
    api.calls.borrow_mut().clear();
    let (out2, _) = run(&api, &Inputs { owner: CertOwner::K2, ..Inputs::stalwart() }, "0.16.20", Some(out.markers), true);
    assert_eq!(
        api.writes(),
        vec!["set-tls jinysbhmacab \"optional\"", "set-tls jinysbhmacqb \"optional\"", "reload"]
    );
    assert!(out2.markers.dane.is_empty());
    assert!(out2.markers.mx_route.is_some(), "the route decision stays recorded");
}

/// ReloadSettings refused (a bit_and rule K2 can't repair) → one restart;
/// no restart door → saved, `pendingReload`, retried next boot.
#[test]
fn refused_reload_falls_back_to_one_restart_then_pending() {
    let api = Fake { reload_err: Some("x:Action/set create rejected — validationFailed: SpamDnsblServer bit_and".into()), ..Fake::new() };
    let k2 = Inputs { owner: CertOwner::K2, ..Inputs::stalwart() };
    let (out, restarts) = run(&api, &k2, "0.16.20", Some(Markers::default()), true);
    assert_eq!(restarts, 1);
    assert!(out.markers.pending_reload.is_none());
    assert!(out.lines.iter().any(|l| l.contains("restarted it once")), "{:?}", out.lines);

    let api = Fake { reload_err: Some("validationFailed".into()), ..Fake::new() };
    let (out, restarts) = run(&api, &k2, "0.16.20", Some(Markers::default()), false);
    assert_eq!(restarts, 1);
    let p = out.markers.pending_reload.clone().expect("pending");
    assert!(p.error.contains("validationFailed") && p.error.contains("no door"), "{}", p.error);
    // Next boot with nothing new to write still retries the reload.
    let api2 = Fake::new();
    for t in api2.tags.borrow_mut().iter_mut() {
        if CLASSIFIER_TAGS.iter().any(|r| t["tag"] == r.0) {
            t["score"] = serde_json::json!(0.0);
        }
    }
    *api2.url.borrow_mut() = Some(RULES_URL_PINNED.into());
    *api2.routes.borrow_mut() = vec![mx_route("v4Only")];
    let (out2, _) = run(&api2, &k2, "0.16.20", Some(out.markers), true);
    assert_eq!(api2.writes(), vec!["reload"]);
    assert!(out2.markers.pending_reload.is_none());
}

/// One failing step never blocks the others; a failed write records
/// nothing (so it's retried).
#[test]
fn a_failed_step_is_isolated_and_unrecorded() {
    let api = Fake { set_err: Some(("route".into(), "jinysbhmadab".into())), ..Fake::new() };
    let (out, _) = run(&api, &Inputs { owner: CertOwner::K2, ..Inputs::stalwart() }, "0.16.10", Some(Markers::default()), true);
    assert!(out.markers.mx_route.is_none(), "failed route write is not recorded");
    assert_eq!(out.markers.dane.len(), 2, "DANE still ran");
    assert!(out.lines.iter().any(|l| l.contains("mx route: FAILED")), "{:?}", out.lines);
    let api = Fake { set_err: Some(("tls".into(), "jinysbhmacqb".into())), ..Fake::new() };
    let (out, _) = run(&api, &Inputs { owner: CertOwner::K2, ..Inputs::stalwart() }, "0.16.10", Some(Markers::default()), true);
    assert_eq!(out.markers.dane.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), vec!["jinysbhmacab"]);
}

/// Unreadable outbound_json: the once-only steps are skipped, never
/// redone blind; the repair and the cert lock still run.
#[test]
fn unreadable_markers_skip_the_once_only_steps() {
    let api = Fake::new();
    *api.dnsbl.borrow_mut() = dnsbl_from("v3.0.2");
    let (out, _) = run(&api, &Inputs::stalwart(), "0.16.10", None, true);
    let w = api.writes();
    assert!(!w.iter().any(|c| c.starts_with("set-route") || c.starts_with("set-tls") || c.starts_with("set-url")), "{w:?}");
    assert_eq!(w.iter().filter(|c| c.starts_with("set-dnsbl")).count(), 3);
    assert!(w.iter().any(|c| c.starts_with("set-locked")));
    assert!(out.lines[0].contains("unreadable"), "{:?}", out.lines);
}

#[test]
fn reconcile_gate_runs_on_error_but_not_disabled_or_installing() {
    assert!(gate(None, true).is_some());
    for s in ["running", "degraded", "stopped", "error"] {
        assert_eq!(gate(Some(s), true), None, "{s}");
    }
    for s in ["disabled", "installing"] {
        assert!(gate(Some(s), true).is_some(), "{s}");
    }
    assert!(gate(Some("running"), false).is_some());
}

// ── A5: spam classifier ─────────────────────────────────────────────────

fn k2box() -> Inputs {
    Inputs { owner: CertOwner::K2, ..Inputs::stalwart() }
}

fn counts(ham: u64, spam: u64) -> SampleCounts {
    SampleCounts { person_ham: ham, person_spam: spam, ..Default::default() }
}

/// K2's tables compare against Stalwart's REAL defaults (the checked-in
/// 0.16.25 schema excerpt) and the rules' real scores (v3.0.2 excerpt):
/// a drift in either turns this red instead of silently skipping boxes.
#[test]
fn classifier_tables_match_stalwart_0_16_25_and_the_rules() {
    let stalwart = stalwart_classifier();
    for (field, default, k2) in classifier_safe_fields() {
        assert_eq!(stalwart[field], default, "{field}: Stalwart 0.16.25's default");
        assert_ne!(default, k2, "{field}: K2 changes it");
    }
    let doc: Value = serde_json::from_str(include_str!("../fixtures/stalwart-0.16.25-spam-classifier-defaults.json")).expect("json");
    assert_eq!(doc["x:SpamSettings"]["defaults"]["scoreSpam"].as_f64(), Some(STALWART_SCORE_SPAM));
    let tags = prob_tags();
    for (tag, rules, _, _) in CLASSIFIER_TAGS {
        assert_eq!(tag_score(&tags, tag), rules, "{tag}: the rules' score");
    }
    assert_eq!(tag_score(&tags, "PROB_SPAM_UNCERTAIN"), 0.0, "the one PROB tag K2 never needs to touch");
    assert_eq!(stalwart_default_model(), stalwart_classifier()["model"], "the model K2 writes back is Stalwart's default");
    for m in ["off", "learning", "on", " On "] {
        assert_eq!(FilterMode::parse(m).map(FilterMode::as_str), Some(m.trim().to_ascii_lowercase().as_str()));
    }
    assert_eq!(FilterMode::parse("auto"), None);
    assert_eq!(DEFAULT_FILTER_MODE, FilterMode::Learning);
}

/// The field report's invariants: in `learning` the classifier's verdict
/// moves nothing (every PROB tag 0); in `on` it can never push a message
/// over the spam line alone, and DMARC/DKIM/SPF-passing mail needs more
/// than 1.0 more from the rules.
#[test]
fn learning_scores_zero_and_on_never_junks_alone() {
    let tags = prob_tags();
    let auth_pass = tag_score(&tags, "DMARC_POLICY_ALLOW") + tag_score(&tags, "DKIM_ALLOW") + tag_score(&tags, "SPF_ALLOW");
    for row in CLASSIFIER_TAGS {
        assert_eq!(tag_target(&row, FilterMode::Learning), 0.0, "{}: learning never moves mail", row.0);
        let on = tag_target(&row, FilterMode::On);
        assert!(on < STALWART_SCORE_SPAM, "{}: on {on} must stay below {STALWART_SCORE_SPAM}", row.0);
        assert!(on + auth_pass < STALWART_SCORE_SPAM - 1.0, "{}: an authenticated sender needs > 1.0 more", row.0);
        assert!(on <= row.1, "{}: on never scores spam higher than the rules", row.0);
    }
    assert!(CLASSIFIER_TAGS.iter().any(|r| r.1 >= STALWART_SCORE_SPAM), "the uncapped rules junk alone (why K2 caps)");
}

/// A server whose classifier never trained (a new one, or an existing one
/// with too few examples): one patch of exactly the four fields, every PROB
/// tag to 0 (learning), one reload, no reset; the second run writes nothing.
#[test]
fn classifier_safe_default_lands_once_in_learning_where_it_never_trained() {
    let api = Fake::new();
    *api.samples.borrow_mut() = Ok((99, 620));
    let (out, restarts) = run(&api, &k2box(), "0.16.25", Some(Markers::default()), true);
    assert_eq!(restarts, 0, "never a restart for the classifier");
    let w = api.writes();
    let set: Vec<&String> = w.iter().filter(|c| c.starts_with("set-classifier")).collect();
    assert_eq!(set.len(), 1, "{w:?}");
    let patch: Value = serde_json::from_str(set[0].trim_start_matches("set-classifier ")).expect("patch");
    assert_eq!(
        patch,
        serde_json::json!({ "minHamSamples": 200, "minSpamSamples": 200, "learnSpamFromRblHits": 0, "learnSpamFromTraps": false })
    );
    let c = api.classifier.borrow().clone();
    assert_eq!(c["learnHamFromReply"], true, "person-driven ham learning stays");
    assert_eq!(c["learnHamFromCard"], true);
    assert_eq!(c["model"]["@type"], "FtrlFh", "learning keeps the model (it must collect samples)");
    assert!(!w.contains(&"task-reset".to_string()), "nothing it learned is dropped: {w:?}");
    let pos = |p: &str| w.iter().position(|c| c.starts_with(p)).unwrap_or_else(|| panic!("{p} missing: {w:?}"));
    assert!(pos("set-classifier") < pos("set-tag"));
    for (tag, ..) in CLASSIFIER_TAGS {
        assert!(w.iter().any(|c| c.starts_with("set-tag ") && c.ends_with(&format!(" {tag} 0.0"))), "{tag}: {w:?}");
        assert_eq!(tag_score(&api.tags.borrow(), tag), 0.0);
    }
    assert_eq!(w.iter().filter(|c| c.starts_with("set-tag")).count(), 6);
    assert_eq!(w.last().map(String::as_str), Some("reload"));
    assert_eq!(w.iter().filter(|c| *c == "reload").count(), 1);
    // + the rules-URL pin and the mx route this fresh box also gets.
    assert_eq!(out.settings_written, 1 + 6 + 2);
    let cm = out.markers.spam_classifier.clone().expect("mark");
    assert!(cm.reset_task.is_none() && !cm.reset_due && !cm.first_look_due && cm.mode.is_none());
    assert!(!cm.kept && !cm.notice_due, "nothing changes for this server's mail, so nobody is told: {cm:?}");
    assert_eq!(effective_mode(Some(&cm)), FilterMode::Learning);
    assert_eq!(cm.from.get("minHamSamples"), Some(&serde_json::json!(100)));
    assert_eq!(cm.to.get("learnSpamFromTraps"), Some(&serde_json::json!(false)));
    assert_eq!(out.markers.spam_tags.iter().find(|t| t.tag == "PROB_SPAM_HIGH").map(|t| (t.from, t.to)), Some((8.0, 0.0)));
    assert!(out.lines.iter().any(|l| l.contains("never trained (99 ham and 620 spam")), "{:?}", out.lines);
    // The markers survive the JSON round trip (they live in outbound_json).
    let json = serde_json::to_string(&out.markers).expect("ser");
    assert!(json.contains("\"spamClassifier\"") && json.contains("\"spamTags\""), "{json}");
    assert!(!json.contains("resetDue") && !json.contains("firstLookDue") && !json.contains("\"mode\"") && !json.contains("kept"), "{json}");
    assert_eq!(parse_markers(Some(&json)).expect("back"), out.markers);

    // Second boot: settled. Even a person putting a default back is left alone.
    api.classifier.borrow_mut()["minHamSamples"] = serde_json::json!(100);
    api.calls.borrow_mut().clear();
    let (out2, _) = run(&api, &k2box(), "0.16.25", Some(out.markers.clone()), true);
    assert!(api.writes().is_empty(), "{:?}", api.writes());
    assert_eq!(out2.markers, out.markers);
}

/// Per field: only Stalwart's exact default moves; a hand-set score stays
/// (and is named once in the log).
#[test]
fn classifier_moves_only_values_k2_knows() {
    let api = Fake::new();
    api.classifier.borrow_mut()["minHamSamples"] = serde_json::json!(1000);
    api.classifier.borrow_mut()["learnSpamFromRblHits"] = serde_json::json!(4);
    for t in api.tags.borrow_mut().iter_mut() {
        if t["tag"] == "PROB_SPAM_HIGH" {
            t["score"] = serde_json::json!(9.5);
        }
    }
    let (out, _) = run(&api, &k2box(), "0.16.25", Some(Markers::default()), true);
    let w = api.writes();
    let set = w.iter().find(|c| c.starts_with("set-classifier")).expect("patch");
    let patch: Value = serde_json::from_str(set.trim_start_matches("set-classifier ")).expect("json");
    assert_eq!(patch, serde_json::json!({ "minSpamSamples": 200, "learnSpamFromTraps": false }));
    assert_eq!(api.classifier.borrow()["minHamSamples"], 1000);
    assert_eq!(api.classifier.borrow()["learnSpamFromRblHits"], 4);
    assert!(!w.iter().any(|c| c.contains("PROB_SPAM_HIGH")), "{w:?}");
    assert_eq!(tag_score(&api.tags.borrow(), "PROB_SPAM_HIGH"), 9.5);
    assert_eq!(out.markers.spam_tags.len(), 5);
    assert!(out.lines.iter().any(|l| l.contains("PROB_SPAM_HIGH set by hand")), "{:?}", out.lines);
    // A Discard/Reject action on a PROB tag is a person's too.
    let (writes, report) = plan_spam_tags(
        &[serde_json::json!({ "id": "x", "@type": "Discard", "tag": "PROB_SPAM_HIGH" })],
        FilterMode::Learning,
    );
    assert!(writes.is_empty());
    assert_eq!(report.hand_set, vec!["PROB_SPAM_HIGH"]);
}

/// A classifier found off: recorded as the box's mode `off`, no patch, no
/// reset, no tag writes; it stays off on later boots.
#[test]
fn classifier_found_off_becomes_mode_off() {
    let api = Fake::new();
    *api.classifier.borrow_mut() = classifier_off();
    let (out, _) = run(&api, &k2box(), "0.16.25", Some(Markers::default()), true);
    let w = api.writes();
    assert!(!w.iter().any(|c| c.starts_with("set-classifier") || c == "task-reset" || c.starts_with("set-tag")), "{w:?}");
    assert!(!api.calls.borrow().iter().any(|c| c == "get-tags"), "off never reads or writes the tags");
    let cm = out.markers.spam_classifier.clone().expect("recorded");
    assert_eq!(cm.mode, Some(FilterMode::Off));
    assert!(cm.from.is_empty() && cm.reset_task.is_none() && cm.saved_model.is_none());
    assert!(out.lines.iter().any(|l| l.contains("model Disabled")), "{:?}", out.lines);
    api.calls.borrow_mut().clear();
    let (out2, _) = run(&api, &k2box(), "0.16.25", Some(out.markers.clone()), true);
    assert!(api.writes().is_empty(), "{:?}", api.writes());
    assert_eq!(out2.markers, out.markers);
    // A person turns it on from K2: Stalwart's default model goes back.
    let mut m = out.markers;
    assert!(choose_mode(&mut m, FilterMode::Learning, None, 9).expect("learning needs no counts"));
    api.calls.borrow_mut().clear();
    let (out3, _) = run(&api, &k2box(), "0.16.25", Some(m), true);
    let w = api.writes();
    assert_eq!(w[0], format!("set-classifier {}", serde_json::json!({ "model": stalwart_default_model() })), "{w:?}");
    assert_eq!(api.classifier.borrow()["model"]["@type"], "FtrlFh");
    assert_eq!(w.iter().filter(|c| c.starts_with("set-tag")).count(), 6, "learning scores: {w:?}");
    assert!(!w.contains(&"task-reset".to_string()), "turning it on is not a reset");
    assert_eq!(out3.markers.spam_classifier.and_then(|c| c.mode), Some(FilterMode::Learning));
}

/// The switch: `on` only with enough person-marked mail of both kinds,
/// balanced; `on` caps, `off` disables (keeping the model), `learning`
/// restores it and zeroes the tags. The rule checks are never touched.
#[test]
fn mode_switch_on_off_learning() {
    let api = Fake::new();
    let (out, _) = run(&api, &k2box(), "0.16.25", Some(Markers::default()), true);
    let mut m = out.markers;
    // On is refused below the floor, lopsided, or uncounted — nothing recorded.
    for (c, want) in [
        (Some(counts(103, 620)), "needs 200 of each"),
        (Some(counts(199, 400)), "needs 200 of each"),
        (Some(counts(200, 620)), "lopsided"),
        (None, "could not count"),
    ] {
        let before = m.clone();
        let err = choose_mode(&mut m, FilterMode::On, c.as_ref(), 9).expect_err("refused");
        assert!(err.contains(want), "{err}");
        assert_eq!(m, before);
    }
    // Auto-learned samples never count toward on.
    let err = on_allowed(&SampleCounts { person_ham: 10, person_spam: 10, auto_ham: 900, auto_spam: 900, ..Default::default() }).expect_err("auto");
    assert!(err.contains("10 mail marked Not junk and 10 marked Junk"), "{err}");
    assert!(choose_mode(&mut m, FilterMode::On, Some(&counts(200, 600)), 9).expect("allowed"));
    assert!(!choose_mode(&mut m, FilterMode::On, Some(&counts(200, 600)), 9).expect("same"), "no change, no write");
    api.calls.borrow_mut().clear();
    let (out, _) = run(&api, &k2box(), "0.16.25", Some(m), true);
    let w = api.writes();
    assert_eq!(
        w,
        vec![
            "set-tag tag0 PROB_SPAM_HIGH 4.0",
            "set-tag tag1 PROB_SPAM_MEDIUM 3.0",
            "set-tag tag2 PROB_SPAM_LOW 2.0",
            "set-tag tag4 PROB_HAM_LOW -2.0",
            "set-tag tag5 PROB_HAM_MEDIUM -6.0",
            "set-tag tag6 PROB_HAM_HIGH -8.0",
            "reload"
        ]
    );
    assert_eq!(out.markers.spam_tags.iter().find(|t| t.tag == "PROB_SPAM_HIGH").map(|t| (t.from, t.to)), Some((8.0, 4.0)), "from stays the rules'");
    // Off: model Disabled, the model object kept; tags untouched.
    let mut m = out.markers;
    assert!(choose_mode(&mut m, FilterMode::Off, None, 10).expect("off"));
    api.calls.borrow_mut().clear();
    let (out, _) = run(&api, &k2box(), "0.16.25", Some(m), true);
    assert_eq!(api.writes(), vec![r#"set-classifier {"model":{"@type":"Disabled"}}"#, "reload"]);
    let kept = out.markers.spam_classifier.as_ref().and_then(|c| c.saved_model.clone()).expect("model kept");
    assert_eq!(kept, stalwart_classifier()["model"]);
    // Learning: the kept model goes back, the tags go to 0.
    let mut m = out.markers;
    assert!(choose_mode(&mut m, FilterMode::Learning, None, 11).expect("learning"));
    api.calls.borrow_mut().clear();
    let (out, _) = run(&api, &k2box(), "0.16.25", Some(m), true);
    let w = api.writes();
    assert_eq!(w[0], format!("set-classifier {}", serde_json::json!({ "model": kept })));
    assert_eq!(w.iter().filter(|c| c.starts_with("set-tag") && c.ends_with(" 0.0")).count(), 6, "{w:?}");
    assert!(out.markers.spam_classifier.as_ref().is_some_and(|c| c.saved_model.is_none()));
    assert_eq!(api.classifier.borrow()["model"], stalwart_classifier()["model"]);
}

/// The switch used before K2's first look (a box updated mid-way): the
/// first look still patches the fields.
#[test]
fn switch_before_the_first_look_still_gets_it() {
    let api = Fake::new();
    let mut m = Markers::default();
    assert!(choose_mode(&mut m, FilterMode::On, Some(&counts(300, 300)), 5).expect("on"));
    assert!(m.spam_classifier.as_ref().is_some_and(|c| c.first_look_due));
    let (out, _) = run(&api, &k2box(), "0.16.25", Some(m), true);
    let w = api.writes();
    assert!(w.iter().any(|c| c.starts_with("set-classifier") && c.contains("minHamSamples")), "{w:?}");
    assert!(!w.contains(&"task-reset".to_string()), "{w:?}");
    assert!(w.contains(&"set-tag tag0 PROB_SPAM_HIGH 4.0".to_string()), "{w:?}");
    let cm = out.markers.spam_classifier.expect("mark");
    assert_eq!((cm.mode, cm.first_look_due), (Some(FilterMode::On), false));
}

/// "Start over": exactly one reset at the next run, nothing else.
#[test]
fn start_over_queues_one_reset() {
    let api = Fake::new();
    let (out, _) = run(&api, &k2box(), "0.16.25", Some(Markers::default()), true);
    let mut m = out.markers;
    start_over(&mut m, 20);
    api.calls.borrow_mut().clear();
    let (out, _) = run(&api, &k2box(), "0.16.25", Some(m), true);
    assert_eq!(api.writes(), vec!["task-reset"], "no settings change, so no reload");
    api.calls.borrow_mut().clear();
    let (_, _) = run(&api, &k2box(), "0.16.25", Some(out.markers), true);
    assert!(api.writes().is_empty());
}

/// A refused reset is owed, retried next boot, then settled; a refused
/// patch records nothing (retried whole next boot).
#[test]
fn classifier_failures_are_retried_not_recorded() {
    let api = Fake::new();
    *api.reset_err.borrow_mut() = Some("x:Task/set create rejected — forbidden".into());
    let mut m = Markers::default();
    start_over(&mut m, 4);
    let (out, _) = run(&api, &k2box(), "0.16.25", Some(m), true);
    let cm = out.markers.spam_classifier.clone().expect("the settings landed");
    assert!(cm.reset_due && cm.reset_task.is_none(), "{cm:?}");
    assert!(out.lines.iter().any(|l| l.contains("model reset FAILED")), "{:?}", out.lines);
    *api.reset_err.borrow_mut() = None;
    api.calls.borrow_mut().clear();
    let (out2, _) = run(&api, &k2box(), "0.16.25", Some(out.markers), true);
    assert_eq!(api.writes(), vec!["task-reset"], "only the owed reset; no reload for a task");
    let cm2 = out2.markers.spam_classifier.clone().expect("mark");
    assert_eq!((cm2.reset_task.as_deref(), cm2.reset_due), (Some("task-reset-1"), false));
    assert_eq!(cm2.from, cm.from, "the original from survives");

    let api = Fake { set_err: Some(("classifier".into(), "singleton".into())), ..Fake::new() };
    let (out, _) = run(&api, &k2box(), "0.16.25", Some(Markers::default()), true);
    assert!(out.markers.spam_classifier.is_none(), "failed patch = no mark");
    assert!(!api.writes().iter().any(|c| c == "task-reset"), "no reset without the new floor");
    assert!(!api.writes().iter().any(|c| c.starts_with("set-tag")) && out.markers.spam_tags.is_empty(), "no score before the look is done");
}

/// The classifier of `api`, its tags and its settings, as one value.
fn filter_state(api: &Fake) -> (Value, Vec<Value>) {
    (api.classifier.borrow().clone(), api.tags.borrow().clone())
}

/// The writes that touch the spam classifier.
fn filter_writes(api: &Fake) -> Vec<String> {
    api.writes().into_iter().filter(|c| c.starts_with("set-classifier") || c.starts_with("set-tag") || c == "task-reset").collect()
}

/// The update itself makes nobody's mail worse: a mail server whose
/// classifier trained keeps its settings, scores and model, at the first
/// start and at every later one; the owner is told once.
#[test]
fn a_trained_filter_is_kept_as_it_is_until_a_person_picks_a_mode() {
    let api = Fake::new();
    *api.samples.borrow_mut() = Ok((103, 620));
    // The owner's own score, one K2 uses too (`on`'s): it can't be told
    // from K2's by its value, so `before` must not score at all.
    api.tags.borrow_mut().iter_mut().find(|t| t["tag"] == "PROB_SPAM_HIGH").expect("tag")["score"] = serde_json::json!(4.0);
    let was = filter_state(&api);
    let (out, _) = run(&api, &k2box(), "0.16.25", Some(Markers::default()), true);
    assert_eq!(filter_writes(&api), Vec::<String>::new());
    assert_eq!(filter_state(&api), was);
    let cm = out.markers.spam_classifier.clone().expect("recorded");
    assert!(cm.kept && cm.notice_due && cm.mode.is_none() && cm.from.is_empty() && !cm.reset_due, "{cm:?}");
    assert_eq!(effective_mode(Some(&cm)), FilterMode::Before);
    // Later starts: still nothing, whatever the samples say by then.
    let mut m = out.markers;
    m.spam_classifier.as_mut().expect("mark").notice_due = false;
    *api.samples.borrow_mut() = Ok((0, 0));
    let (out, _) = run(&api, &k2box(), "0.16.25", Some(m.clone()), true);
    assert_eq!((filter_writes(&api), filter_state(&api)), (Vec::new(), was));
    assert_eq!(out.markers.spam_classifier, m.spam_classifier, "told once, kept for good");
    // A start whose read of the classifier failed doesn't score a thing either.
    assert_eq!(classifier_step(&Unreadable(&api), &mut m, None, NOW, &mut Vec::new()), 0);
    assert_eq!((filter_writes(&api), m.spam_tags.len()), (Vec::new(), 0));
}

/// A person tries the modes on a kept server and goes back: the settings,
/// the scores and the model object are what they were, and the model was
/// never dropped.
#[test]
fn a_kept_filter_goes_back_to_before_exactly() {
    for tried in [vec![FilterMode::Learning], vec![FilterMode::Off], vec![FilterMode::Learning, FilterMode::On, FilterMode::Off]] {
        let api = Fake::new();
        *api.samples.borrow_mut() = Ok((900, 900));
        api.classifier.borrow_mut()["minHamSamples"] = serde_json::json!(150);
        let was = filter_state(&api);
        let (out, _) = run(&api, &k2box(), "0.16.25", Some(Markers::default()), true);
        let mut m = out.markers;
        for round in 0..2 {
            for mode in &tried {
                assert!(choose_mode(&mut m, *mode, Some(&counts(300, 300)), 9).expect("picked"), "{tried:?} {round}");
                m = run(&api, &k2box(), "0.16.25", Some(m), true).0.markers;
                let cm = m.spam_classifier.as_ref().expect("mark");
                assert!(cm.kept && !cm.notice_due && !cm.first_look_due, "{cm:?}");
                assert_ne!(filter_state(&api), was, "{mode:?} does something");
                assert_eq!(api.classifier.borrow()["minHamSamples"], 150, "a person's value stays");
            }
            assert!(choose_mode(&mut m, FilterMode::Before, None, 10).expect("back"));
            m = run(&api, &k2box(), "0.16.25", Some(m), true).0.markers;
            assert_eq!(filter_state(&api), was, "{tried:?} round {round}");
            assert!(m.spam_tags.is_empty() && m.spam_classifier.as_ref().is_some_and(|c| c.from.is_empty() && c.saved_model.is_none()));
            assert!(!choose_mode(&mut m, FilterMode::Before, None, 11).expect("same"));
        }
        assert!(!api.writes().contains(&"task-reset".to_string()), "no mode drops what it learned");
    }
}

/// `before` leaves alone what a person changed meanwhile, and is refused on
/// a server that had nothing to go back to.
#[test]
fn before_puts_back_only_what_k2_changed() {
    let api = Fake::new();
    *api.samples.borrow_mut() = Ok((900, 900));
    let mut m = run(&api, &k2box(), "0.16.25", Some(Markers::default()), true).0.markers;
    assert!(choose_mode(&mut m, FilterMode::Learning, None, 9).expect("learning"));
    m = run(&api, &k2box(), "0.16.25", Some(m), true).0.markers;
    api.classifier.borrow_mut()["minSpamSamples"] = serde_json::json!(300);
    api.tags.borrow_mut().iter_mut().find(|t| t["tag"] == "PROB_SPAM_HIGH").expect("tag")["score"] = serde_json::json!(5.5);
    assert!(choose_mode(&mut m, FilterMode::Before, None, 10).expect("back"));
    run(&api, &k2box(), "0.16.25", Some(m), true);
    assert_eq!((&api.classifier.borrow()["minSpamSamples"], &api.classifier.borrow()["minHamSamples"]), (&serde_json::json!(300), &serde_json::json!(100)));
    assert_eq!((tag_score(&api.tags.borrow(), "PROB_SPAM_HIGH"), tag_score(&api.tags.borrow(), "PROB_SPAM_MEDIUM")), (5.5, 6.0));

    let api = Fake::new();
    let mut m = run(&api, &k2box(), "0.16.25", Some(Markers::default()), true).0.markers;
    let before = m.clone();
    assert_eq!(choose_mode(&mut m, FilterMode::Before, None, 9), Err(NOTHING_BEFORE.to_string()));
    assert_eq!(m, before);
}

/// Only a proof counts as never trained: every sample it ever saw must
/// still be there, and too few of one kind.
#[test]
fn never_trained_needs_proof() {
    let c = stalwart_classifier();
    let (day, hold) = (86_400, HOLD_MS / 1000);
    let never = |totals, installed| matches!(filter_history(&c, totals, None, installed, NOW), FilterHistory::NeverTrained(_));
    assert!(never((0, 0), Some(NOW)), "a new server");
    assert!(never((99, 5_000), Some(NOW - 90 * day)) && never((5_000, 99), Some(NOW - 90 * day)));
    assert!(!never((100, 100), Some(NOW - 90 * day)), "Stalwart's floor: it trains at 100 and 100");
    assert!(never((0, 0), Some(NOW - hold + 1)) && !never((0, 0), Some(NOW - hold)), "older than its samples can be");
    assert!(!never((0, 0), None) && !never((0, 0), Some(NOW + day)), "an age nobody knows");
    let mut low = c.clone();
    low["minHamSamples"] = serde_json::json!(20);
    assert!(matches!(filter_history(&low, (20, 100), None, Some(NOW), NOW), FilterHistory::MayHaveTrained(_)), "a floor set lower by hand");
    let mut high = c.clone();
    high["minHamSamples"] = serde_json::json!(500);
    assert!(matches!(filter_history(&high, (100, 100), None, Some(NOW), NOW), FilterHistory::MayHaveTrained(_)), "raised since: it may have trained at 100");
    let mut no_hold = c;
    no_hold.as_object_mut().expect("object").remove("holdSamplesFor");
    assert!(matches!(filter_history(&no_hold, (0, 0), None, Some(NOW), NOW), FilterHistory::MayHaveTrained(_)));
}

/// Stalwart deletes an encrypted mailbox's examples after the training that
/// used them, so with one such mailbox (or one that doesn't say) a low
/// count proves nothing: the filter stays as it is.
#[test]
fn a_mailbox_with_encryption_at_rest_hides_whether_it_trained() {
    let silent = ("u2".to_string(), Some(serde_json::json!({ "id": "u2", "@type": "User" })));
    for odd in [mailbox("u2", "Aes256"), mailbox("u2", "Aes128"), mailbox("u2", "SomethingNew"), silent, ("u2".into(), None)] {
        let api = Fake::new();
        api.mailboxes.borrow_mut().as_mut().expect("rows").push(odd.clone());
        let was = filter_state(&api);
        let (out, _) = run(&api, &k2box(), "0.16.25", Some(Markers::default()), true);
        assert_eq!((filter_writes(&api), filter_state(&api)), (Vec::new(), was), "{odd:?}");
        let cm = out.markers.spam_classifier.clone().expect("recorded");
        assert!(cm.kept && cm.notice_due && effective_mode(Some(&cm)) == FilterMode::Before, "{odd:?}: {cm:?}");
        assert!(out.lines.iter().any(|l| l.contains("kept as it is (mailbox u2 ")), "{:?}", out.lines);
    }
    assert!(hides_samples(&[]).is_some_and(|w| w.contains("no mailbox")), "a mail server always has one");
    // All of them answer, none is encrypted: the count counts.
    let api = Fake::new();
    let (out, _) = run(&api, &k2box(), "0.16.25", Some(Markers::default()), true);
    assert!(out.markers.spam_classifier.is_some_and(|c| !c.kept));
    // The mailboxes can't be listed: nothing written, looked at again.
    *api.mailboxes.borrow_mut() = Err("connection refused".into());
    api.calls.borrow_mut().clear();
    let (out, _) = run(&api, &k2box(), "0.16.25", Some(Markers::default()), true);
    assert!(filter_writes(&api).is_empty() && out.markers.spam_classifier.is_none());
    assert_eq!(effective_mode(None), FilterMode::Before);
}

/// Uncounted: nothing at all is written, nothing recorded, and the next
/// start looks again.
#[test]
fn an_uncounted_filter_is_left_alone_and_looked_at_again() {
    let api = Fake::new();
    *api.samples.borrow_mut() = Err("connection refused".into());
    let (out, _) = run(&api, &k2box(), "0.16.25", Some(Markers::default()), true);
    assert_eq!(filter_writes(&api), Vec::<String>::new());
    assert!(out.markers.spam_classifier.is_none());
    *api.samples.borrow_mut() = Ok((100, 100));
    let (out, _) = run(&api, &k2box(), "0.16.25", Some(out.markers), true);
    assert!(out.markers.spam_classifier.is_some_and(|c| c.kept) && filter_writes(&api).is_empty());
}

/// "Start over" on a kept server: its one reset, and it stays in `before`.
#[test]
fn start_over_on_a_kept_filter_changes_no_setting() {
    let api = Fake::new();
    *api.samples.borrow_mut() = Ok((900, 900));
    let was = filter_state(&api);
    let mut m = Markers::default();
    start_over(&mut m, 5);
    let (out, _) = run(&api, &k2box(), "0.16.25", Some(m), true);
    assert_eq!((filter_writes(&api), filter_state(&api)), (vec!["task-reset".to_string()], was));
    assert_eq!(effective_mode(out.markers.spam_classifier.as_ref()), FilterMode::Before);
}

/// The owner's notice: filed once, says that nothing changed, what today's
/// filter can do, what learning costs, and how to go back.
#[test]
fn the_kept_notice_is_filed_once_and_says_what_matters() {
    let _db = k2_core::db::scoped_for_test();
    let body = kept_notice_body();
    for want in ["Nothing changed with this update", "If nearly everything lands in Junk, it learned from too few or one-sided examples: run `", "can send a message to Junk on its own", "more spam may reach the inbox", "hostmail spam filter before` goes back", "do nothing"] {
        assert!(body.contains(want), "{want}: {body}");
    }
    let filed = || {
        k2_core::feedback::list_for_project(k2_core::db::AUDIT_SENTINEL_IDS[0], &k2_core::feedback::ListFilter::Open)
            .expect("tickets")
            .into_iter()
            .filter(|i| i.title == KEPT_NOTICE_TITLE)
            .count()
    };
    let owed = || Markers { spam_classifier: Some(ClassifierMark { kept: true, notice_due: true, ..Default::default() }), ..Default::default() };
    for _ in 0..2 {
        let mut m = owed();
        post_kept_notice(&mut m);
        assert!(m.spam_classifier.is_some_and(|c| !c.notice_due));
        assert_eq!(filed(), 1, "once while it is open");
    }
    let mut m = Markers::default();
    post_kept_notice(&mut m);
    assert_eq!((m, filed()), (Markers::default(), 1));
}

/// Rules not downloaded yet (fresh enable): no tag write, a line; the
/// scores land on the next run once the tags exist.
#[test]
fn tag_scores_wait_for_the_rules_download() {
    let api = Fake::new();
    api.tags.borrow_mut().clear();
    let (out, _) = run(&api, &k2box(), "0.16.25", Some(Markers::default()), true);
    assert!(out.markers.spam_tags.is_empty());
    assert!(out.lines.iter().any(|l| l.contains("PROB_SPAM_HIGH, PROB_SPAM_MEDIUM") && l.contains("not in Stalwart's rules yet")), "{:?}", out.lines);
    *api.tags.borrow_mut() = prob_tags();
    api.calls.borrow_mut().clear();
    let (out2, _) = run(&api, &k2box(), "0.16.25", Some(out.markers), true);
    let w = api.writes();
    assert_eq!(w.iter().filter(|c| c.starts_with("set-tag")).count(), 6, "{w:?}");
    assert_eq!(w.last().map(String::as_str), Some("reload"));
    assert_eq!(out2.markers.spam_tags.len(), 6);
}

/// 180 days, Stalwart's default `holdSamplesFor`.
const HOLD_MS: i64 = 15_552_000_000;

/// A sample's `expiresAt` for one created at `created` (unix seconds).
fn expires(created: i64) -> String {
    chrono::DateTime::from_timestamp(created + HOLD_MS / 1000, 0)
        .expect("time")
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn sample(id: &str, account: Option<&str>, spam: bool, created: i64) -> Value {
    serde_json::json!({ "id": id, "accountId": account, "isSpam": spam, "expiresAt": expires(created) })
}

/// The sample count reads who classified each sample, and is loud on a
/// sample it can't read.
#[test]
fn sample_counts_split_person_and_delivery_time() {
    let t = 1_765_000_000;
    let list = vec![
        sample("s1", Some("a1"), true, t),
        sample("s2", Some("a1"), false, t),
        sample("s3", None, true, t),
        serde_json::json!({ "id": "s4", "isSpam": true }),
        sample("s5", None, false, t),
    ];
    let ctx = CountCtx { hold_ms: HOLD_MS, windows: &[] };
    let mut c = SampleCounts::default();
    count_samples(&list, &ctx, &mut c).expect("count");
    assert_eq!(c, SampleCounts { person_ham: 1, person_spam: 1, auto_ham: 1, auto_spam: 2, ..Default::default() });
    let err = count_samples(&[serde_json::json!({ "id": "s9", "accountId": "a1" })], &ctx, &mut c).expect_err("no isSpam");
    assert!(err.contains("s9") && err.contains("isSpam"), "{err}");
    let err = count_samples(&[serde_json::json!({ "id": "s8", "accountId": "a1", "isSpam": true })], &ctx, &mut c)
        .expect_err("no expiresAt");
    assert!(err.contains("s8") && err.contains("expiresAt"), "{err}");
    assert_eq!(hold_ms(&stalwart_classifier()).expect("hold"), HOLD_MS);
    assert!(hold_ms(&serde_json::json!({})).is_err());
    assert!(on_allowed(&counts(200, 200)).is_ok());
    assert!(on_allowed(&counts(600, 200)).is_ok(), "1 : 3 is the edge");
    assert!(on_allowed(&counts(601, 200)).is_err());
}

/// A `k2 mail import` of a Spam folder makes account samples that look
/// person-marked: those made inside an import window (padded 10 min) are
/// counted apart and never let the box go `on`.
#[test]
fn import_trained_samples_never_count_toward_on() {
    let t = 1_765_000_000;
    let windows = [ImportWindow { from: t, to: t + 300 }];
    let ctx = CountCtx { hold_ms: HOLD_MS, windows: &windows };
    let list = vec![
        sample("in", Some("a1"), true, t + 100),
        sample("before", Some("a1"), true, t - 5_000),
        sample("in-ham", Some("a1"), false, t + 200),
        sample("pad", Some("a1"), true, t + 300 + IMPORT_WINDOW_PAD_SECS - 1),
        sample("after", Some("a1"), true, t + 300 + IMPORT_WINDOW_PAD_SECS + 1),
        sample("auto", None, true, t + 100),
    ];
    let mut c = SampleCounts::default();
    count_samples(&list, &ctx, &mut c).expect("count");
    assert_eq!(
        c,
        SampleCounts { person_ham: 0, person_spam: 2, auto_ham: 0, auto_spam: 1, imported_ham: 1, imported_spam: 2 }
    );
    // A 600-message Spam folder import plus 250 Not junk / 50 Junk real marks: not enough Junk marks.
    let mut big = vec![];
    for i in 0..600 {
        big.push(sample(&format!("imp{i}"), Some("a1"), true, t + 10 + (i % 250)));
    }
    for i in 0..250 {
        big.push(sample(&format!("ham{i}"), Some("a1"), false, t + 50_000 + i));
    }
    for i in 0..50 {
        big.push(sample(&format!("spam{i}"), Some("a1"), true, t + 60_000 + i));
    }
    let mut c = SampleCounts::default();
    count_samples(&big, &ctx, &mut c).expect("count");
    assert_eq!((c.person_ham, c.person_spam, c.imported_spam), (250, 50, 600));
    let mut m = Markers::default();
    let err = choose_mode(&mut m, FilterMode::On, Some(&c), 9).expect_err("imports don't count");
    assert!(err.contains("250 mail marked Not junk and 50 marked Junk"), "{err}");
    // Without the window the same samples would have let it on: the window is what refuses.
    let mut open = SampleCounts::default();
    count_samples(&big, &CountCtx { hold_ms: HOLD_MS, windows: &[] }, &mut open).expect("count");
    assert!(on_allowed(&open).is_ok(), "{open:?}");
}

/// Windows: newest kept, old ones dropped; an import recorded while a
/// reconcile holds an older copy of the markers survives that save.
#[test]
fn import_windows_are_kept_bounded_and_survive_a_stale_save() {
    let now = 2_000_000_000;
    let mut m = Markers::default();
    add_import_window(&mut m, now - IMPORT_WINDOW_KEEP_SECS - 10, now - IMPORT_WINDOW_KEEP_SECS - 5, now);
    add_import_window(&mut m, now - 50, now - 100, now);
    assert_eq!(m.spam_import_windows, vec![ImportWindow { from: now - 100, to: now - 50 }], "past the keep time: dropped; from/to ordered");
    add_import_window(&mut m, now, now + 1, now + 10);
    assert_eq!(m.spam_import_windows.len(), 2);
    for i in 0..(IMPORT_WINDOWS_MAX as i64 + 20) {
        add_import_window(&mut m, now + i, now + i, now);
    }
    assert_eq!(m.spam_import_windows.len(), IMPORT_WINDOWS_MAX);
    assert_eq!(m.spam_import_windows.last().map(|w| w.to), Some(now + IMPORT_WINDOWS_MAX as i64 + 19), "the newest stay");

    let _g = crate::mail::mail_server_test_lock();
    let _clean = crate::mail::MailServerRowCleanup;
    let _ = k2_core::db::init_for_tests();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = conn.execute("DELETE FROM mail_server WHERE id = 1", []);
        conn.execute(
            "INSERT INTO mail_server (id, status, pinned_version, updated_at) VALUES (1, 'running', '0.16.25', 1)",
            [],
        )
        .expect("seed");
    }
    let stale = load_markers().expect("load");
    record_import_window(100, 200).expect("record");
    let mut later = stale.clone();
    later.spam_url = Some(UrlMark { from: "a".into(), to: "b".into(), at: 3 });
    save_markers(&later).expect("save");
    let back = load_markers().expect("load");
    assert_eq!(back.spam_import_windows, vec![ImportWindow { from: 100, to: 200 }], "the import survives");
    assert_eq!(back.spam_url, later.spam_url, "the reconcile's change landed too");
}

// ── Status + doctor (pure) ──────────────────────────────────────────────

#[test]
fn acme_status_expands_the_empty_list_and_picks_the_last_task() {
    let empty = CertManagement::Automatic { acme_provider_id: "p".into(), subject_alternative_names: vec![] };
    let tasks = vec![task("t1", "dom-1", "Failed"), Task2::retry("t2", "dom-1", "2026-10-07T22:00:00Z")];
    let v = acme_status("mail.example.com", &Ok(Some(("dom-1".into(), "example.com".into(), empty))), &Ok(tasks));
    assert_eq!(v["mode"], "Automatic");
    assert_eq!(v["locked"], false);
    assert_eq!(
        v["orderNames"],
        serde_json::json!([
            "autoconfig.example.com", "autodiscover.example.com", "mail.example.com",
            "mta-sts.example.com", "ua-auto-config.example.com"
        ])
    );
    assert_eq!(v["lastTask"]["id"], "t2", "newest wins");
    let locked = CertManagement::Automatic { acme_provider_id: "p".into(), subject_alternative_names: vec!["mail.example.com".into()] };
    let v = acme_status("mail.example.com", &Ok(Some(("dom-1".into(), "example.com".into(), locked))), &Ok(vec![]));
    assert_eq!(v["orderNames"], serde_json::json!(["mail.example.com"]));
    assert_eq!(v["locked"], true);
    assert!(v["lastTask"].is_null());
    let v = acme_status("mail.example.com", &Ok(Some(("dom-1".into(), "example.com".into(), CertManagement::Manual))), &Err("down".into()));
    assert_eq!(v["mode"], "Manual");
    assert_eq!(v["lastTaskError"], "down");
    assert_eq!(order_names(&["autoconfig".into()], "example.com", "mail.example.com"), vec!["autoconfig.example.com"]);
}

struct Task2;
impl Task2 {
    fn retry(id: &str, dom: &str, at: &str) -> AcmeTask {
        AcmeTask { at: Some(at.into()), ..task(id, dom, "Retry") }
    }
}

/// `lastError` = `acme: <reason>` only when the supervisor has none, the
/// cert is not issued and the last task failed; a healthy cert → none.
#[test]
fn last_error_falls_back_to_the_acme_task() {
    let acme = serde_json::json!({ "lastTask": { "state": "Failed", "reason": "urn:ietf:params:acme:error:connection" } });
    assert_eq!(
        last_error_fallback(None, "missing", &acme).as_deref(),
        Some("acme: urn:ietf:params:acme:error:connection")
    );
    assert!(last_error_fallback(None, "issued", &acme).is_none(), "healthy cert → null");
    assert!(last_error_fallback(Some("start: boom"), "missing", &acme).is_none(), "supervisor wins");
    let pending = serde_json::json!({ "lastTask": { "state": "Pending" } });
    assert!(last_error_fallback(None, "self-signed", &pending).is_none());
    assert!(last_error_fallback(None, "missing", &serde_json::json!({ "lastTask": null })).is_none());
}

/// 0.46.1 (partii on a customer box): `cert renew` issued the real certificate and
/// the older Pending task stayed listed. A task older than the served
/// certificate reads `unknown` (Stalwart's word kept in `staleState`);
/// a newer one, or any task while the cert is not issued, is untouched.
#[test]
fn a_task_older_than_the_served_cert_reads_unknown() {
    // Served certificate issued 2026-10-17T12:00:00Z.
    let nb = chrono::DateTime::parse_from_rfc3339("2026-10-17T12:00:00Z").expect("ts").timestamp();
    let pending_before = || serde_json::json!({ "lastTask": { "id": "t1", "state": "Pending", "at": "2026-10-17T11:00:00Z", "due": "2026-10-17T11:00:00Z" } });
    let mut acme = pending_before();
    mark_stale_last_task(&mut acme, "issued", Some(nb));
    assert_eq!(acme["lastTask"]["state"], "unknown", "{acme}");
    assert_eq!(acme["lastTask"]["staleState"], "Pending", "{acme}");
    let note = acme["lastTask"]["note"].as_str().expect("note");
    assert!(note.contains("Pending") && note.contains("2026-10-17T12:00:00Z"), "{note}");

    // Not issued (self-signed still served): Stalwart's word stands.
    let mut acme = pending_before();
    mark_stale_last_task(&mut acme, "self-signed", Some(nb));
    assert_eq!(acme["lastTask"]["state"], "Pending", "{acme}");

    // A task created after the served cert (the next renewal) stands.
    let mut acme = serde_json::json!({ "lastTask": { "state": "Pending", "at": "2026-10-17T13:00:00Z" } });
    mark_stale_last_task(&mut acme, "issued", Some(nb));
    assert_eq!(acme["lastTask"]["state"], "Pending", "{acme}");
    assert!(acme["lastTask"].get("staleState").is_none(), "{acme}");

    // No timestamp at all next to an issued cert: unknown, not Pending.
    let mut acme = serde_json::json!({ "lastTask": { "state": "Pending", "at": null } });
    mark_stale_last_task(&mut acme, "issued", Some(nb));
    assert_eq!(acme["lastTask"]["state"], "unknown", "{acme}");

    // No task: nothing to mark.
    let mut acme = serde_json::json!({ "lastTask": null });
    mark_stale_last_task(&mut acme, "issued", Some(nb));
    assert!(acme["lastTask"].is_null(), "{acme}");
}

#[test]
fn next_renewal_note_only_for_a_valid_wider_cert_under_a_lock() {
    let locked = serde_json::json!({ "locked": true });
    let served = vec!["mail.example.com".to_string(), "mta-sts.example.com".to_string()];
    let note = next_renewal_note("mail.example.com", "issued", &served, &locked).expect("note");
    assert!(note.contains("mta-sts.example.com") && note.contains("covers mail.example.com only"), "{note}");
    assert!(next_renewal_note("mail.example.com", "issued", &served[..1], &locked).is_none());
    assert!(next_renewal_note("mail.example.com", "self-signed", &served, &locked).is_none());
    assert!(next_renewal_note("mail.example.com", "issued", &served, &serde_json::json!({ "locked": false })).is_none());
}

#[test]
fn outbound_status_says_who_set_what() {
    let mut m = Markers::default();
    let out = outbound_status(&Ok(vec![mx_route("v4ThenV6")]), &Ok(default_tls()), &m, None);
    assert_eq!(out["ipStrategy"], "v4ThenV6");
    assert_eq!(out["ipStrategySetBy"], "default");
    assert_eq!(out["daneSummary"], "optional");
    assert_eq!(out["daneAutoOff"], false);
    m.mx_route = Some(RouteMark { id: "jinysbhmadab".into(), from: "v4ThenV6".into(), to: Some("v4Only".into()), at: 1 });
    m.dane = vec![
        DaneMark { id: "jinysbhmacab".into(), name: "invalid-tls".into(), from: "optional".into(), at: 1 },
        DaneMark { id: "jinysbhmacqb".into(), name: "default".into(), from: "optional".into(), at: 1 },
    ];
    let off = vec![tls("jinysbhmacab", "invalid-tls", "disable"), tls("jinysbhmacqb", "default", "disable")];
    let out = outbound_status(&Ok(vec![mx_route("v4Only")]), &Ok(off.clone()), &m, Some("ok"));
    assert_eq!(out["ipStrategySetBy"], "k2");
    assert_eq!(out["daneSummary"], format!("off ({PRODUCT_NAME}, until 0.16.20)"));
    assert_eq!(out["dnssec"], "ok");
    let out = outbound_status(&Ok(vec![mx_route("v4Only")]), &Ok(off), &Markers::default(), None);
    assert_eq!(out["ipStrategySetBy"], "hand");
    assert_eq!(out["daneSummary"], "off (set by hand)");
    assert_eq!(out["dane"][0]["setBy"], "hand");
    let out = outbound_status(&Err("down".into()), &Err("down".into()), &Markers::default(), None);
    assert_eq!(out["routeError"], "down");
    assert_eq!(out["daneError"], "down");
}

#[test]
fn doctor_checks_for_dane_route_queue_and_acme() {
    // HF19: warn whenever any strategy has dane: disable.
    let k2 = Markers { dane: vec![DaneMark { id: "b".into(), name: "default".into(), from: "optional".into(), at: 1 }], ..Default::default() };
    let off = vec![tls("a", "invalid-tls", "optional"), tls("b", "default", "disable")];
    let c = dane_disabled_check(&Ok(off.clone()), &k2, Some(v("0.16.10")));
    assert_eq!(c.status, ST_WARN);
    assert!(c.detail.contains(&format!("{PRODUCT_NAME} turned it off")) && c.detail.contains(&format!("{CLI_NAME} hostmail upgrade")), "{}", c.detail);
    let c = dane_disabled_check(&Ok(off), &Markers::default(), Some(v("0.16.10")));
    assert!(c.detail.contains("set by hand") && c.detail.contains(&format!("after `{CLI_NAME} hostmail upgrade`")), "{}", c.detail);
    assert_eq!(dane_disabled_check(&Ok(default_tls()), &k2, Some(v("0.16.10"))).status, ST_PASS);
    assert_eq!(dane_disabled_check(&Err("x".into()), &k2, None).status, ST_UNKNOWN);

    assert_eq!(outbound_route_check(&Ok(vec![mx_route("v4Only")]), Some(v("0.16.10"))).status, ST_PASS);
    assert_eq!(outbound_route_check(&Ok(vec![mx_route("v4ThenV6")]), Some(v("0.16.10"))).status, ST_WARN);
    assert_eq!(outbound_route_check(&Ok(vec![mx_route("v6ThenV4")]), Some(v("0.16.20"))).status, ST_INFO);

    use crate::mail::jmap::QueuedMessageInfo;
    let q = vec![
        QueuedMessageInfo {
            id: "jinywvj7aaaa".into(),
            next_retry: None,
            return_path: None,
            recipients: serde_json::json!({ "x@marbleuniques.com": { "status": { "errorMessage":
                "lookup error: DNS resolution error: DNS error: DNSSEC Negative Record Response for d360910b.ess.barracudanetworks.com. IN AAAA, Bogus" } } }),
        },
        QueuedMessageInfo { id: "ok1".into(), next_retry: None, return_path: None, recipients: serde_json::json!({}) },
    ];
    let c = queue_dnssec_check(&Ok(q));
    assert_eq!(c.status, ST_WARN);
    assert!(c.detail.contains("jinywvj7aaaa") && !c.detail.contains("ok1") && c.detail.contains(&format!("{CLI_NAME} hostmail queue retry")), "{}", c.detail);
    assert_eq!(queue_dnssec_check(&Ok(vec![])).status, ST_PASS);

    let mut c = DoctorCheck { id: "acme-cert-names".into(), label: "x".into(), status: ST_PASS, detail: "Stalwart ACME orders mail.example.com only".into(), gates_direct: false };
    acme_check_extras(&mut c, &serde_json::json!({ "lastTask": { "state": "Failed", "reason": "connection refused", "at": "2026-10-07T20:00:00Z" } }), Some("the next renewal covers mail.example.com only"));
    assert!(c.detail.contains("last ACME task Failed (2026-10-07T20:00:00Z): connection refused"), "{}", c.detail);
    assert!(c.detail.contains("next renewal"), "{}", c.detail);
    assert_eq!(c.status, ST_INFO);
}

#[test]
fn dane_on_is_refused_below_0_16_20_and_turns_every_disable_back() {
    let api = Fake::new();
    *api.tls.borrow_mut() = vec![tls("a", "invalid-tls", "disable"), tls("b", "default", "disable")];
    let mut m = Markers { dane: vec![DaneMark { id: "a".into(), name: "invalid-tls".into(), from: "optional".into(), at: 1 }], ..Default::default() };
    let mut restart = || -> Result<(), String> { panic!("no restart expected") };
    let err = dane_on(&api, Some("0.16.10"), &mut m, &mut restart).expect_err("old");
    assert!(err.contains(&format!("{CLI_NAME} hostmail upgrade")), "{err}");
    assert!(api.writes().is_empty());
    let changed = dane_on(&api, Some("0.16.20"), &mut m, &mut restart).expect("on");
    assert_eq!(changed, vec!["invalid-tls", "default"]);
    assert_eq!(api.writes(), vec!["set-tls a \"optional\"", "set-tls b \"optional\"", "reload"]);
    assert!(m.dane.is_empty());
}

// ── DNSSEC probe (captured wire bytes, never a socket) ──────────────────

/// `. DNSKEY` with DO over TCP from 1.1.1.1, captured 2026-10-07: 1414
/// bytes (truncated over UDP), carrying the RRSIG over the key set.
const DNSKEY_DO: &[u8] = include_bytes!("../fixtures/dnskey-root-tcp-do.bin");
/// Same question without the DO bit: keys, no RRSIG.
const DNSKEY_NO_DO: &[u8] = include_bytes!("../fixtures/dnskey-root-tcp-no-do.bin");

#[test]
fn dnskey_query_matches_the_captured_question() {
    // The capture's query bytes (id 0x4b32, RD, root DNSKEY IN, OPT 1232 DO).
    let q = dnskey_query(0x4b32);
    assert_eq!(
        q.iter().map(|b| format!("{b:02x}")).collect::<String>(),
        "4b3201000001000000000001000030000100002904d0000080000000"
    );
}

#[test]
fn dnskey_parser_reads_captured_answers() {
    let a = parse_dnskey_tcp(0x4b32, DNSKEY_DO).expect("DO answer");
    assert_eq!(a.bytes, 1414, "the root DNSKEY set no longer fits a 1232-byte UDP reply");
    assert_eq!(a.rcode, 0);
    assert!(!a.truncated);
    assert!(a.dnskeys >= 2, "{a:?}");
    assert!(a.rrsig_over_dnskey, "{a:?}");
    let b = parse_dnskey_tcp(0x4b33, DNSKEY_NO_DO).expect("no-DO answer");
    assert!(b.dnskeys >= 2 && !b.rrsig_over_dnskey, "{b:?}");
    assert!(parse_dnskey_tcp(0x4b33, DNSKEY_DO).expect_err("id").contains("id"));
    assert!(parse_dnskey_tcp(0x4b32, &DNSKEY_DO[..700]).expect_err("short").contains("short"));
    assert!(parse_dnskey_tcp(0x4b32, &[]).is_err());
}

#[test]
fn resolv_conf_parsing() {
    let text = "# managed\nnameserver 127.0.0.53\noptions edns0 trust-ad\nsearch .\nnameserver 2001:db8::53 ; v6\n#nameserver 9.9.9.9\n";
    assert_eq!(resolv_conf_nameservers(text), vec!["127.0.0.53", "2001:db8::53"]);
}

#[test]
fn dnssec_resolver_check_per_nameserver() {
    let ns = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    // Answer with the captured stream, re-stamped with the query's id.
    let serve = |stream: &'static [u8]| {
        move |_ns: &str, q: &[u8]| -> Result<Vec<u8>, String> {
            let mut s = stream.to_vec();
            s[2] = q[0];
            s[3] = q[1];
            Ok(s)
        }
    };
    let ok = serve(DNSKEY_DO);
    let c = dnssec_resolver_check(&ns(&["127.0.0.53"]), &ok, Some(v("0.16.10")));
    assert_eq!(c.status, ST_PASS, "{}", c.detail);
    // Two nameservers on Stalwart < 0.16.23: the race warning (HF5).
    let c = dnssec_resolver_check(&ns(&["10.0.0.2", "10.0.0.3"]), &ok, Some(v("0.16.20")));
    assert_eq!(c.status, ST_WARN);
    assert!(c.detail.contains("0.16.23") && c.detail.contains("more than one nameserver"), "{}", c.detail);
    assert_eq!(dnssec_resolver_check(&ns(&["10.0.0.2", "10.0.0.3"]), &ok, Some(v("0.16.23"))).status, ST_PASS);
    // Signatures stripped.
    let stripped = serve(DNSKEY_NO_DO);
    let c = dnssec_resolver_check(&ns(&["127.0.0.53"]), &stripped, Some(v("0.16.10")));
    assert_eq!(c.status, ST_WARN);
    assert!(c.detail.contains("DANE can't work here") && c.detail.contains("RRSIG"), "{}", c.detail);
    // TCP/53 blocked (a timeout).
    let blocked = |_ns: &str, _q: &[u8]| -> Result<Vec<u8>, String> { Err("TCP/53 connect: timed out".into()) };
    let c = dnssec_resolver_check(&ns(&["127.0.0.53"]), &blocked, Some(v("0.16.10")));
    assert_eq!(c.status, ST_WARN);
    assert!(c.detail.contains("check TCP/53 egress") && c.detail.contains("timed out"), "{}", c.detail);
    assert_eq!(dnssec_resolver_check(&[], &ok, None).status, ST_UNKNOWN);
}

#[test]
fn mail_host_address_check_fails_a_missing_or_foreign_a() {
    use crate::mail::dns_verify::{DnsError, DnsResolver, MxHost, SrvAnswer};
    struct R(Option<Vec<std::net::Ipv4Addr>>);
    impl DnsResolver for R {
        fn mx(&self, _: &str) -> Result<Vec<MxHost>, DnsError> { Err(DnsError::NotFound) }
        fn txt(&self, _: &str) -> Result<Vec<Vec<String>>, DnsError> { Err(DnsError::NotFound) }
        fn a(&self, _: &str) -> Result<Vec<std::net::Ipv4Addr>, DnsError> { self.0.clone().ok_or(DnsError::NotFound) }
        fn ptr(&self, _: std::net::IpAddr) -> Result<Vec<String>, DnsError> { Err(DnsError::NotFound) }
        fn srv(&self, _: &str) -> Result<Vec<SrvAnswer>, DnsError> { Err(DnsError::NotFound) }
    }
    let addrs = crate::mail::cert_names::BoxAddrs::default();
    let c = mail_host_address_check(&R(None), "mail.example.com", Some("203.0.113.7"), &addrs);
    assert_eq!(c.status, crate::mail::doctor::ST_FAIL);
    assert!(c.detail.contains("mail.example.com A 203.0.113.7") && c.detail.contains("cert renew"), "{}", c.detail);
    assert!(!c.gates_direct);
    let c = mail_host_address_check(&R(Some(vec!["198.51.100.1".parse().unwrap()])), "mail.example.com", Some("203.0.113.7"), &addrs);
    assert_eq!(c.status, crate::mail::doctor::ST_FAIL);
    let c = mail_host_address_check(&R(Some(vec!["203.0.113.7".parse().unwrap()])), "mail.example.com", Some("203.0.113.7"), &addrs);
    assert_eq!(c.status, ST_PASS, "{}", c.detail);
}

// ── Against the loopback mock (exact wire bodies) ───────────────────────

mod wire {
    use super::*;
    use crate::mail::jmap::tests::{body_json, spawn_mock_server, NORMAL_SESSION_FIXTURE};

    fn reply(method: &str, args: Value) -> String {
        serde_json::json!({ "methodResponses": [[method, args, "0"]] }).to_string()
    }

    /// The PRD's canned-reply case: the default `mx` route gets exactly
    /// one update to v4Only (whole object minus id/name) plus one
    /// ReloadSettings; nothing else is written.
    #[test]
    fn default_mx_route_gets_one_v4only_update_and_one_reload() {
        let routes = serde_json::json!({ "list": [mx_route("v4ThenV6"), local_route()], "notFound": [] });
        let (port, rx) = spawn_mock_server(vec![
            NORMAL_SESSION_FIXTURE.to_string(),
            reply("x:SpamSettings/get", serde_json::json!({ "list": [{ "id": "singleton", "spamFilterRulesUrl": RULES_URL_PINNED }] })),
            reply("x:SpamDnsblServer/get", serde_json::json!({ "list": dnsbl_from("v3.0.1") })),
            reply("x:MtaRoute/get", routes),
            reply("x:MtaRoute/set", serde_json::json!({ "updated": { "jinysbhmadab": null } })),
            reply("x:MtaTlsStrategy/get", serde_json::json!({ "list": default_tls() })),
            reply("x:SpamClassifier/get", serde_json::json!({ "list": [classifier_off()] })),
            reply("x:Action/set", serde_json::json!({ "created": { "k2": { "id": "act1" } } })),
        ]);
        let client = StalwartClient::new(format!("http://127.0.0.1:{port}"), "k2-test-key");
        let served = || "issued".to_string();
        let points = || PointsHere::Yes;
        let ctx = Ctx {
            cert: CertInputs { host: "mail.example.com", owner: CertOwner::K2, port_plan: Some("tls-alpn"), served_state: &served, points_here: &points },
            installed: Some("0.16.20"),
            mail_installed_at: Some(1),
            now: 7,
        };
        let mut restart = || -> Result<(), String> { panic!("no restart") };
        let out = reconcile(&client, &ctx, Some(Markers::default()), &mut restart);
        assert_eq!(out.settings_written, 1, "{:?}", out.lines);
        let _session = rx.recv().expect("session");
        let methods: Vec<Value> = (0..7).map(|_| body_json(&rx.recv().expect("call"))).collect();
        let names: Vec<&str> = methods.iter().map(|b| b["methodCalls"][0][0].as_str().expect("m")).collect();
        assert_eq!(
            names,
            vec![
                "x:SpamSettings/get",
                "x:SpamDnsblServer/get",
                "x:MtaRoute/get",
                "x:MtaRoute/set",
                "x:MtaTlsStrategy/get",
                "x:SpamClassifier/get",
                "x:Action/set"
            ]
        );
        assert_eq!(methods[5]["methodCalls"][0][1]["ids"], serde_json::json!(["singleton"]));
        let set = &methods[3]["methodCalls"][0][1]["update"];
        assert_eq!(set.as_object().expect("update").len(), 1);
        assert_eq!(
            set["jinysbhmadab"],
            serde_json::json!({ "@type": "Mx", "ipLookupStrategy": "v4Only", "maxMultihomed": 2, "maxMxHosts": 2, "description": null })
        );
        assert_eq!(methods[6]["methodCalls"][0][1]["create"]["k2"]["@type"], "ReloadSettings");
        assert!(rx.try_recv().is_err(), "nothing else was sent");
    }

    /// A `v6ThenV4` route gets no write, and with nothing written there is
    /// no reload.
    #[test]
    fn a_hand_set_route_gets_no_write_and_no_reload() {
        let (port, rx) = spawn_mock_server(vec![
            NORMAL_SESSION_FIXTURE.to_string(),
            reply("x:SpamSettings/get", serde_json::json!({ "list": [{ "id": "singleton", "spamFilterRulesUrl": null }] })),
            reply("x:SpamDnsblServer/get", serde_json::json!({ "list": [] })),
            reply("x:MtaRoute/get", serde_json::json!({ "list": [mx_route("v6ThenV4")] })),
            reply("x:MtaTlsStrategy/get", serde_json::json!({ "list": default_tls() })),
            reply("x:SpamClassifier/get", serde_json::json!({ "list": [classifier_off()] })),
        ]);
        let client = StalwartClient::new(format!("http://127.0.0.1:{port}"), "k2-test-key");
        let served = || "issued".to_string();
        let points = || PointsHere::Yes;
        let ctx = Ctx {
            cert: CertInputs { host: "mail.example.com", owner: CertOwner::K2, port_plan: Some("tls-alpn"), served_state: &served, points_here: &points },
            installed: Some("0.16.20"),
            mail_installed_at: Some(1),
            now: 7,
        };
        let mut restart = || -> Result<(), String> { panic!("no restart") };
        let out = reconcile(&client, &ctx, Some(Markers::default()), &mut restart);
        assert_eq!(out.settings_written, 0);
        assert_eq!(out.markers.mx_route.as_ref().map(|r| r.to.clone()), Some(None));
        let _ = rx.recv().expect("session");
        for want in [
            "x:SpamSettings/get",
            "x:SpamDnsblServer/get",
            "x:MtaRoute/get",
            "x:MtaTlsStrategy/get",
            "x:SpamClassifier/get",
        ] {
            assert_eq!(body_json(&rx.recv().expect("call"))["methodCalls"][0][0], want);
        }
        assert!(rx.try_recv().is_err(), "no write, no reload");
    }

    /// A reply that doesn't list the examples is an error, never "none":
    /// "none" would prove that a filter never trained.
    #[test]
    fn a_sample_list_without_ids_is_not_an_empty_one() {
        let (port, _rx) = spawn_mock_server(vec![
            NORMAL_SESSION_FIXTURE.to_string(),
            reply("x:SpamTrainingSample/query", serde_json::json!({ "total": 700 })),
        ]);
        let client = StalwartClient::new(format!("http://127.0.0.1:{port}"), "k2-test-key");
        let err = client.spam_sample_totals().expect_err("no ids");
        assert!(err.contains("x:SpamTrainingSample/query"), "{err}");
    }

    /// A5 on the wire (a box whose other steps are settled): the classifier
    /// patch carries exactly the four fields on the `singleton`, the reset
    /// is a `SpamFilterMaintenance` task of type `reset` (0.16.25 enum
    /// spelling), each `learning` score (0) writes the whole tag minus `id`, then ONE reload.
    /// Nothing touches a mailbox.
    #[test]
    fn classifier_patch_reset_task_and_caps_exact_bodies() {
        // PROB_SPAM_HIGH, PROB_SPAM_MEDIUM, PROB_SPAM_LOW.
        let tags: Vec<Value> = prob_tags().into_iter().take(3).collect();
        let served = || "issued".to_string();
        let points = || PointsHere::Yes;
        let ctx = Ctx {
            cert: CertInputs { host: "mail.example.com", owner: CertOwner::K2, port_plan: Some("tls-alpn"), served_state: &served, points_here: &points },
            installed: Some("0.16.25"),
            mail_installed_at: Some(1),
            now: 7,
        };
        // Every once-only step but A5 already decided: no URL/route/DANE calls.
        let mut settled = Markers {
            spam_url: Some(UrlMark { from: RULES_URL_LATEST.into(), to: RULES_URL_PINNED_BIT_AND.into(), at: 1 }),
            mx_route: Some(RouteMark { id: "jinysbhmadab".into(), from: "v4ThenV6".into(), to: Some("v4Only".into()), at: 1 }),
            ..Default::default()
        };
        // "Start over", so the reset goes too.
        start_over(&mut settled, 2);
        // The rules URL, rules, route and TLS strategies are still read (no writes).
        let (port, rx) = spawn_mock_server(vec![
            NORMAL_SESSION_FIXTURE.to_string(),
            reply("x:SpamSettings/get", serde_json::json!({ "list": [{ "id": "singleton", "spamFilterRulesUrl": RULES_URL_PINNED_BIT_AND }] })),
            reply("x:SpamDnsblServer/get", serde_json::json!({ "list": [] })),
            reply("x:MtaRoute/get", serde_json::json!({ "list": [mx_route("v4Only")] })),
            reply("x:MtaTlsStrategy/get", serde_json::json!({ "list": default_tls() })),
            reply("x:SpamClassifier/get", serde_json::json!({ "list": [stalwart_classifier()], "notFound": [] })),
            reply("x:SpamTrainingSample/query", serde_json::json!({ "ids": ["s1", "s2"] })),
            reply("x:SpamTrainingSample/get", serde_json::json!({ "list": [{ "id": "s1", "isSpam": true }, { "id": "s2", "isSpam": false }] })),
            reply("x:Account/query", serde_json::json!({ "ids": ["u1", "g1"] })),
            reply("x:Account/get", serde_json::json!({ "list": [mailbox("u1", "Disabled").1, { "id": "g1", "@type": "Group" }] })),
            reply("x:SpamClassifier/set", serde_json::json!({ "updated": { "singleton": null } })),
            reply("x:Task/set", serde_json::json!({ "created": { "k2": { "id": "task-r1" } } })),
            reply("x:SpamTag/get", serde_json::json!({ "list": tags })),
            reply("x:SpamTag/set", serde_json::json!({ "updated": { "tag0": null } })),
            reply("x:SpamTag/set", serde_json::json!({ "updated": { "tag1": null } })),
            reply("x:SpamTag/set", serde_json::json!({ "updated": { "tag2": null } })),
            reply("x:Action/set", serde_json::json!({ "created": { "k2": { "id": "act1" } } })),
        ]);
        let client = StalwartClient::new(format!("http://127.0.0.1:{port}"), "k2-test-key");
        let mut restart = || -> Result<(), String> { panic!("no restart") };
        let out = reconcile(&client, &ctx, Some(settled), &mut restart);
        assert_eq!(out.settings_written, 4, "{:?}", out.lines);
        assert_eq!(out.markers.spam_classifier.as_ref().and_then(|c| c.reset_task.as_deref()), Some("task-r1"));
        let _session = rx.recv().expect("session");
        let calls: Vec<Value> = (0..16).map(|_| body_json(&rx.recv().expect("call"))).collect();
        let names: Vec<&str> = calls.iter().map(|b| b["methodCalls"][0][0].as_str().expect("m")).collect();
        assert_eq!(
            names,
            vec![
                "x:SpamSettings/get",
                "x:SpamDnsblServer/get",
                "x:MtaRoute/get",
                "x:MtaTlsStrategy/get",
                "x:SpamClassifier/get",
                "x:SpamTrainingSample/query",
                "x:SpamTrainingSample/get",
                "x:Account/query",
                "x:Account/get",
                "x:SpamClassifier/set",
                "x:Task/set",
                "x:SpamTag/get",
                "x:SpamTag/set",
                "x:SpamTag/set",
                "x:SpamTag/set",
                "x:Action/set"
            ]
        );
        let asked = &calls[8]["methodCalls"][0][1];
        assert_eq!((&asked["ids"], &asked["properties"]), (&serde_json::json!(["u1", "g1"]), &serde_json::json!(["@type", "encryptionAtRest"])));
        assert_eq!(
            calls[9]["methodCalls"][0][1]["update"],
            serde_json::json!({ "singleton": {
                "minHamSamples": 200, "minSpamSamples": 200, "learnSpamFromRblHits": 0, "learnSpamFromTraps": false } })
        );
        let task = &calls[10]["methodCalls"][0][1]["create"]["k2"];
        assert_eq!(task["@type"], "SpamFilterMaintenance");
        assert_eq!(task["maintenanceType"], "reset");
        assert_eq!(task["status"]["@type"], "Pending");
        assert!(task["status"]["due"].as_str().is_some_and(|d| d.ends_with('Z')), "{task}");
        assert_eq!(
            calls[12]["methodCalls"][0][1]["update"],
            serde_json::json!({ "tag0": { "@type": "Score", "tag": "PROB_SPAM_HIGH", "score": 0.0 } })
        );
        assert_eq!(
            calls[13]["methodCalls"][0][1]["update"],
            serde_json::json!({ "tag1": { "@type": "Score", "tag": "PROB_SPAM_MEDIUM", "score": 0.0 } })
        );
        assert_eq!(
            calls[14]["methodCalls"][0][1]["update"],
            serde_json::json!({ "tag2": { "@type": "Score", "tag": "PROB_SPAM_LOW", "score": 0.0 } })
        );
        assert_eq!(calls[15]["methodCalls"][0][1]["create"]["k2"]["@type"], "ReloadSettings");
        assert!(rx.try_recv().is_err(), "nothing else was sent");
    }

    /// The `on` check's count: one query (position 0, limit 1000), one get
    /// asking only `accountId`, `isSpam`, `expiresAt`; a short page ends it.
    #[test]
    fn sample_counts_query_then_get() {
        let (port, rx) = spawn_mock_server(vec![
            NORMAL_SESSION_FIXTURE.to_string(),
            reply("x:SpamTrainingSample/query", serde_json::json!({ "ids": ["s1", "s2", "s3"] })),
            reply("x:SpamTrainingSample/get", serde_json::json!({ "list": [
                sample("s1", Some("a1"), false, 1_765_000_000),
                sample("s2", None, true, 1_765_000_000),
                sample("s3", Some("a2"), true, 1_765_000_000) ] })),
        ]);
        let client = StalwartClient::new(format!("http://127.0.0.1:{port}"), "k2-test-key");
        let c = client.spam_sample_counts(&CountCtx { hold_ms: HOLD_MS, windows: &[] }).expect("counts");
        assert_eq!(c, SampleCounts { person_ham: 1, person_spam: 1, auto_spam: 1, ..Default::default() });
        let _ = rx.recv().expect("session");
        let q = body_json(&rx.recv().expect("query"));
        assert_eq!(q["methodCalls"][0][1]["position"], 0);
        assert_eq!(q["methodCalls"][0][1]["limit"], 1000);
        let g = body_json(&rx.recv().expect("get"));
        assert_eq!(g["methodCalls"][0][1]["ids"], serde_json::json!(["s1", "s2", "s3"]));
        assert_eq!(g["methodCalls"][0][1]["properties"], serde_json::json!(["accountId", "isSpam", "expiresAt"]));
        assert!(rx.try_recv().is_err(), "a short page ends the count");
    }

    /// `notUpdated` on a registry write is a loud Err with the server's
    /// SetError (the rehearsal's read-only `name` refusal).
    #[test]
    fn not_updated_is_a_loud_error() {
        let (port, _rx) = spawn_mock_server(vec![
            NORMAL_SESSION_FIXTURE.to_string(),
            reply("x:MtaRoute/set", serde_json::json!({ "notUpdated": { "jinysbhmadab": {
                "type": "invalidPatch", "description": "Cannot modify read-only property" } } })),
        ]);
        let client = StalwartClient::new(format!("http://127.0.0.1:{port}"), "k2-test-key");
        let err = client
            .registry_update("MtaRoute", "jinysbhmadab", serde_json::json!({ "name": "mx" }))
            .expect_err("refused");
        assert!(err.contains("notUpdated") && err.contains("read-only"), "{err}");
    }

    /// An unsupported filter (live 2026-10-08: `type` instead of `@type`
    /// is refused on 0.16.10 and 0.16.20): K2 re-queries unfiltered and
    /// keeps the AcmeRenewal tasks itself.
    #[test]
    fn acme_tasks_fall_back_to_an_unfiltered_query_on_0_16_10() {
        let (port, rx) = spawn_mock_server(vec![
            NORMAL_SESSION_FIXTURE.to_string(),
            serde_json::json!({ "methodResponses": [["error", { "type": "unsupportedFilter", "description": "type" }, "0"]] }).to_string(),
            reply("x:Task/query", serde_json::json!({ "ids": ["t1", "t2"] })),
            reply("x:Task/get", serde_json::json!({ "list": [
                { "id": "t1", "@type": "AcmeRenewal", "domainId": "b", "status": { "@type": "Failed",
                  "createdAt": "2026-10-08T05:52:13Z", "failedAt": "2026-10-08T05:52:13Z",
                  "failedAttemptNumber": 0, "failureReason": "Invalid request: ACME not configured for domain" } },
                { "id": "t2", "@type": "DkimManagement", "domainId": "b", "status": { "@type": "Pending" } },
            ] })),
        ]);
        let client = StalwartClient::new(format!("http://127.0.0.1:{port}"), "k2-test-key");
        let t = client.acme_renewal_tasks().expect("tasks");
        assert_eq!(t.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), vec!["t1"]);
        let _ = rx.recv().expect("session");
        let q1 = body_json(&rx.recv().expect("filtered"));
        assert_eq!(q1["methodCalls"][0][1]["filter"]["@type"], "AcmeRenewal");
        let q2 = body_json(&rx.recv().expect("unfiltered"));
        assert!(q2["methodCalls"][0][1].get("filter").is_none(), "{q2}");
        let g = body_json(&rx.recv().expect("get"));
        assert_eq!(g["methodCalls"][0][1]["ids"], serde_json::json!(["t1", "t2"]));
    }

    #[test]
    fn acme_tasks_query_then_get_and_spam_url_round_trip() {
        let (port, rx) = spawn_mock_server(vec![
            NORMAL_SESSION_FIXTURE.to_string(),
            reply("x:Task/query", serde_json::json!({ "ids": ["t1"] })),
            reply("x:Task/get", serde_json::json!({ "list": [{ "id": "t1", "@type": "AcmeRenewal", "domainId": "dom-1",
                "status": { "@type": "Retry", "createdAt": "2026-10-07T10:00:00Z", "due": "2026-10-07T10:02:00Z",
                            "attemptNumber": 1, "failureReason": "connection refused" } }] })),
            reply("x:SpamSettings/get", serde_json::json!({ "list": [{ "id": "singleton", "spamFilterRulesUrl": RULES_URL_LATEST }] })),
            reply("x:SpamSettings/set", serde_json::json!({ "updated": { "singleton": null } })),
        ]);
        let client = StalwartClient::new(format!("http://127.0.0.1:{port}"), "k2-test-key");
        let t = client.acme_renewal_tasks().expect("tasks");
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].reason.as_deref(), Some("connection refused"));
        assert_eq!(client.spam_filter_rules_url().expect("url").as_deref(), Some(RULES_URL_LATEST));
        client.set_spam_filter_rules_url(RULES_URL_PINNED).expect("set");
        let _ = rx.recv().expect("session");
        let q = body_json(&rx.recv().expect("query"));
        assert_eq!(q["methodCalls"][0][1]["filter"], serde_json::json!({ "@type": "AcmeRenewal" }), "live: the key is @type");
        let g = body_json(&rx.recv().expect("get"));
        assert_eq!(g["methodCalls"][0][1]["ids"], serde_json::json!(["t1"]));
        let _ = rx.recv().expect("settings get");
        let s = body_json(&rx.recv().expect("settings set"));
        assert_eq!(s["methodCalls"][0][1]["update"]["singleton"], serde_json::json!({ "spamFilterRulesUrl": RULES_URL_PINNED }));
    }
}

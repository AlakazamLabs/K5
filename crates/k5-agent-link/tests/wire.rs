//! The link fixtures: hand-written JSON as it crosses between the pane and
//! the daemon, at least one file per command kind, ack kind and route body.
//! Each must deserialise into its type and serialise back to the same JSON
//! value. A failure means the types drifted from the wire: change the wire
//! on purpose (both sides, and CONTRACT_VERSION's rules), never a fixture
//! alone.

use std::collections::BTreeSet;
use std::fmt::Debug;
use std::path::PathBuf;

use k5_agent_link::{
    decode_batch, AckRequest, AckResult, Command, CommandsQuery, CommandsResponse, DeliveryState,
    EventsRequest, EventsResponse, HelloRequest, HelloResponse, LinkError, Numbered, PaneRunId,
    Rejected, CONTRACT_VERSION, LINK_SECRET_HEADER, POLL_WAIT_SECS,
};
use k5_agent_link::{
    encoded_len, DeliverySource, Gap, LinkErrorKind, LinkItem, BATCH_ENVELOPE_BYTES,
    MAX_DELIVER_BYTES,
};
use k5_agent_proto::{ErrorKind, Event, TurnStarted};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn read(name: &str) -> Value {
    let p = fixtures_dir().join(name);
    let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: not JSON: {e}", p.display()))
}

/// Deserialises `wire` as `T`, serialises it back, and fails unless the two
/// are the same JSON value.
fn round_trip<T: Serialize + DeserializeOwned + Debug>(name: &str, wire: &Value) -> T {
    let parsed: T = serde_json::from_value(wire.clone()).unwrap_or_else(|e| {
        panic!(
            "{name}: does not parse as {}: {e}",
            std::any::type_name::<T>()
        )
    });
    let back = serde_json::to_value(&parsed).unwrap_or_else(|e| panic!("{name}: serialise: {e}"));
    assert_eq!(
        &back, wire,
        "{name}: serialising {parsed:?} gave different JSON"
    );
    parsed
}

fn kind_of(name: &str, v: &Value) -> String {
    match v.get("kind") {
        Some(Value::String(k)) => k.clone(),
        other => panic!("{name}: expected a string `kind`, found {other:?}"),
    }
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| s.to_string()).collect()
}

fn run_id() -> PaneRunId {
    PaneRunId::new("run-0001-a1b2").expect("valid run id")
}

#[test]
fn every_fixture_round_trips_and_every_kind_has_one() {
    let mut names: Vec<String> = std::fs::read_dir(fixtures_dir())
        .expect("tests/fixtures is readable")
        .map(|e| {
            e.expect("dir entry")
                .file_name()
                .into_string()
                .expect("UTF-8 name")
        })
        .collect();
    names.sort();
    assert!(!names.is_empty(), "no fixtures found");

    let mut commands = BTreeSet::new();
    let mut acks = BTreeSet::new();
    let mut routes = BTreeSet::new();
    for name in &names {
        assert!(name.ends_with(".json"), "{name}: fixtures are .json files");
        let wire = read(name);
        let route = if name.starts_with("command_") {
            round_trip::<Command>(name, &wire);
            commands.insert(kind_of(name, &wire));
            continue;
        } else if name.starts_with("route_hello_request") {
            round_trip::<HelloRequest>(name, &wire);
            "hello_request"
        } else if name.starts_with("route_hello_response") {
            round_trip::<HelloResponse>(name, &wire);
            "hello_response"
        } else if name.starts_with("route_events_request") {
            let req = round_trip::<EventsRequest>(name, &wire);
            assert!(!req.events.is_empty(), "{name}: carries events");
            "events_request"
        } else if name.starts_with("route_events_response") {
            round_trip::<EventsResponse>(name, &wire);
            "events_response"
        } else if name.starts_with("route_commands_response") {
            round_trip::<CommandsResponse>(name, &wire);
            "commands_response"
        } else if name.starts_with("route_ack_request") {
            round_trip::<AckRequest>(name, &wire);
            acks.insert(kind_of(name, &wire["result"]));
            "ack_request"
        } else if name.starts_with("route_link_error") {
            round_trip::<LinkError>(name, &wire);
            "link_error"
        } else {
            panic!("{name}: no type is mapped to this fixture; add it here");
        };
        routes.insert(route.to_owned());
    }

    assert_eq!(
        commands,
        set(&["answer", "deliver", "interrupt", "set_model", "stop", "withdraw"]),
        "command kinds covered by fixtures"
    );
    assert_eq!(
        acks,
        set(&["accepted", "failed", "refused", "waiting_in_turn"]),
        "ack result kinds covered by fixtures"
    );
    assert_eq!(
        routes,
        set(&[
            "ack_request",
            "commands_response",
            "events_request",
            "events_response",
            "hello_request",
            "hello_response",
            "link_error",
        ]),
        "route bodies covered by fixtures"
    );
}

#[test]
fn a_hello_with_only_first_contact_fields_parses() {
    let wire = json!({
        "contract_version": 1,
        "pane_version": "0.1.0",
        "pane_run_id": "run-0001-a1b2",
        "link_secret": "00ff",
    });
    let hello: HelloRequest = serde_json::from_value(wire).expect("minimal hello parses");
    assert_eq!(hello.contract_version, 1, "a version 1 pane's hello still reads");
    assert_eq!(hello.last_event_seq, None);
    assert_eq!(hello.claim, None);

    // The handshake's fields are not part of hello: a pane
    // that sends them is read, and they are ignored.
    let old = json!({
        "contract_version": 1,
        "pane_version": "0.1.0",
        "pane_run_id": "run-0001-a1b2",
        "link_secret": "00ff",
        "cli_version": "1.5.12",
        "capabilities": {"load": true},
    });
    let parsed: HelloRequest = serde_json::from_value(old).expect("extra fields ignored");
    assert_eq!(parsed, hello);
}

#[test]
fn the_secret_appears_only_in_its_own_field_and_never_in_debug() {
    let secret = "a1".repeat(32);
    let hello = HelloRequest {
        contract_version: CONTRACT_VERSION,
        pane_version: "0.1.0".into(),
        pane_run_id: run_id(),
        last_event_seq: None,
        claim: Some("claim-placeholder-0001".into()),
        link_secret: secret.clone(),
    };
    let body = serde_json::to_string(&hello).expect("serialises");
    assert_eq!(body.matches(&secret).count(), 1, "{body}");
    let v: Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(v["link_secret"], json!(secret));
    let others: Vec<&Value> = v
        .as_object()
        .expect("object")
        .iter()
        .filter(|(k, _)| k.as_str() != "link_secret")
        .map(|(_, v)| v)
        .collect();
    for other in others {
        assert!(!other.to_string().contains(&secret), "secret leaked: {v}");
    }
    let header = LINK_SECRET_HEADER.to_ascii_lowercase();
    assert!(
        !body.to_ascii_lowercase().contains(&header),
        "the header's name is not in the body: {body}"
    );

    let debug = format!("{hello:?}");
    assert!(!debug.contains(&secret), "Debug prints the secret: {debug}");
    assert!(!debug.contains("claim-placeholder-0001"), "{debug}");

    // Later requests carry the secret in the header only: no body or query
    // has a field for it.
    let events = serde_json::to_string(&EventsRequest::<Numbered<LinkItem>> {
        pane_run_id: run_id(),
        events: Vec::new(),
    })
    .expect("serialises");
    let ack = serde_json::to_string(&AckRequest {
        pane_run_id: run_id(),
        command_seq: 1,
        delivery_id: None,
        result: AckResult::WaitingInTurn,
    })
    .expect("serialises");
    let query = CommandsQuery {
        pane_run_id: run_id(),
        from: 1,
        wait: POLL_WAIT_SECS,
    }
    .to_query();
    for text in [events, ack, query] {
        assert!(!text.contains("secret"), "{text}");
        assert!(!text.contains("claim"), "{text}");
    }
}

#[test]
fn a_command_batch_with_one_unknown_element_decodes_the_rest() {
    let wire = json!({
        "commands": [
            {"seq": 9, "at_ms": 1, "body": {"kind": "deliver", "delivery_id": "dlv-1", "text": "hi", "source": "msg"}},
            {"seq": 10, "at_ms": 2, "body": {"kind": "fork", "from": "turn-3"}},
            {"seq": 11, "at_ms": 3, "body": {"kind": "deliver", "delivery_id": "dlv-2", "text": "yo", "source": "telepathy"}},
            {"seq": 12, "at_ms": 4, "body": {"kind": "interrupt"}},
        ]
    });
    let batch: CommandsResponse<Value> = serde_json::from_value(wire).expect("outer body parses");
    let decoded = decode_batch::<Numbered<Command>>(batch.commands);
    assert_eq!(decoded.len(), 4);

    let first = decoded[0].as_ref().expect("first decodes");
    assert_eq!(first.seq, 9);
    assert!(matches!(first.body, Command::Deliver { .. }));
    let last = decoded[3].as_ref().expect("last decodes");
    assert_eq!(last.body, Command::Interrupt);

    // A newer command kind and a newer enum value are refused one by one,
    // and each is acked `refused` with `unsupported`, never dropped.
    let mut acks = Vec::new();
    for result in &decoded {
        if let Err(e) = result {
            let seq = e.seq.expect("the element's seq is readable");
            acks.push(AckRequest {
                pane_run_id: run_id(),
                command_seq: seq,
                delivery_id: None,
                result: AckResult::unsupported(e.reason.clone()),
            });
        }
    }
    assert_eq!(
        acks.iter().map(|a| a.command_seq).collect::<Vec<_>>(),
        [10, 11]
    );
    for ack in &acks {
        assert_eq!(ack.result.delivery_state(), DeliveryState::Refused);
        let AckResult::Refused { error_kind, .. } = &ack.result else {
            panic!("{ack:?}")
        };
        assert_eq!(*error_kind, Some(ErrorKind::Unsupported));
    }
}

#[test]
fn an_events_batch_with_one_bad_element_reports_it_in_rejected() {
    let mut wire = read("route_events_request.json");
    wire["events"].as_array_mut().expect("events array").insert(
        1,
        json!({"seq": 114, "at_ms": 5, "body": {"kind": "sparkle", "turn_id": "turn-8"}}),
    );
    let batch: EventsRequest<Value> = serde_json::from_value(wire).expect("outer body parses");
    assert_eq!(batch.pane_run_id, run_id());

    // What the daemon does: store what decodes, reject the rest by seq.
    let mut stored: Vec<Numbered<LinkItem>> = Vec::new();
    let mut rejected = Vec::new();
    for result in decode_batch::<Numbered<LinkItem>>(batch.events) {
        match result {
            Ok(ev) => stored.push(ev),
            Err(e) => rejected.push(Rejected {
                seq: e.seq.expect("seq is readable"),
                reason: e.reason,
            }),
        }
    }
    let reply = EventsResponse {
        stored_through: stored.iter().map(|e| e.seq).max().expect("some stored"),
        rejected,
    };
    assert_eq!(
        stored.iter().map(|e| e.seq).collect::<Vec<_>>(),
        [113, 115, 116]
    );
    assert_eq!(reply.stored_through, 116, "highest stored; gaps are legal");
    assert_eq!(reply.rejected.len(), 1);
    assert_eq!(reply.rejected[0].seq, 114);
    // The reason names the element and serde's category, never the input
    // (the unknown kind here).
    assert!(!reply.rejected[0].reason.contains("sparkle"), "{reply:?}");
    assert!(reply.rejected[0].reason.starts_with("element 1: data error"), "{reply:?}");
}

#[test]
fn a_rejected_element_never_quotes_its_content() {
    let canary = "CANARY-7f3a9c-do-not-log";
    let elements = vec![
        // A wrong-typed field holding the canary (serde would print it).
        json!({"seq": 1, "at_ms": 5, "body": {"kind": "turn_started", "turn_id": 7, "delivery_id": canary}}),
        json!({"seq": 2, "at_ms": 5, "body": {"kind": "turn_started", "turn_id": canary, "extra": [canary]}, "at": canary}),
        // An unknown kind named by the canary.
        json!({"seq": 3, "at_ms": 5, "body": {"kind": canary}}),
        // An item whose text is a number, beside the canary.
        json!({"seq": 4, "at_ms": canary, "body": {"kind": "error", "message": canary}}),
    ];
    let decoded = decode_batch::<Numbered<LinkItem>>(elements);
    let mut errors = 0;
    for (i, result) in decoded.iter().enumerate() {
        if let Err(e) = result {
            errors += 1;
            assert!(!e.reason.contains(canary), "element {i}: {}", e.reason);
            assert!(!e.reason.contains("CANARY"), "element {i}: {}", e.reason);
            assert!(e.reason.starts_with(&format!("element {i}: ")), "{}", e.reason);
        }
    }
    assert!(errors >= 3, "the malformed elements are rejected: {decoded:?}");
}

#[test]
fn an_element_with_no_seq_cannot_be_rejected_by_number() {
    let decoded = decode_batch::<Numbered<Command>>(vec![json!({"body": {"kind": "stop"}})]);
    let err = decoded[0].as_ref().expect_err("no seq, no at_ms");
    assert_eq!(err.seq, None);
}

#[test]
fn fields_added_later_have_defaults() {
    let mut wire = read("route_hello_response.json");
    let obj = wire.as_object_mut().expect("object");
    obj.remove("restart_requested");
    let launch = obj["launch"].as_object_mut().expect("launch");
    for key in ["first_prompt_held", "env_remove", "env_set"] {
        launch.remove(key);
    }
    let profile = launch["profile"].as_object_mut().expect("profile");
    profile.remove("failure_patterns");
    profile.remove("extensions");
    let hello: HelloResponse = serde_json::from_value(wire).expect("defaults fill in");
    assert!(!hello.restart_requested);
    assert!(!hello.launch.first_prompt_held);
    assert!(hello.launch.env_remove.is_empty());
    assert!(hello.launch.env_set.is_empty());

    let mut ack = read("route_events_response.json");
    ack.as_object_mut().expect("object").remove("rejected");
    let parsed: EventsResponse = serde_json::from_value(ack).expect("rejected defaults");
    assert!(parsed.rejected.is_empty());
}

#[test]
fn a_full_launch_spec_fills_the_resume_template_and_open_params() {
    let hello: HelloResponse =
        serde_json::from_value(read("route_hello_response_full_launch.json")).expect("parses");
    assert!(hello.restart_requested);
    assert_eq!(hello.next_command_seq, 1);
    let launch = &hello.launch;
    assert_eq!(
        launch.raw_resume_argv_for("sess-0009").expect("can resume"),
        ["agy", "--resume", "sess-0009"]
    );
    assert_eq!(
        launch.login_argv.as_deref(),
        Some(&["agy".to_owned(), "acp".to_owned(), "--login".to_owned()][..])
    );
    assert_eq!(launch.profile.tested_min.as_deref(), Some("1.5.12"));
    assert_eq!(launch.profile.no_response_timeout_secs, 120);
    assert_eq!(launch.profile.cancel_grace_secs, 15);
    assert_eq!(launch.profile.driver_profile().cancel_grace, Some(std::time::Duration::from_secs(15)));
    // A profile that names none (a daemon from before the field): the default.
    let older: k5_agent_link::ProfileRules = serde_json::from_value(json!({"no_response_timeout_secs": 120})).expect("parses");
    assert_eq!(older.cancel_grace_secs, k5_agent_link::launch::DEFAULT_CANCEL_GRACE_SECS);
    assert_eq!(k5_agent_link::launch::DEFAULT_CANCEL_GRACE_SECS, 10);
    assert_eq!(launch.profile.driver_profile().never_ask_argv.as_deref(), Some(&["agy".to_owned(), "--example-skip-approvals".to_owned(), "acp".to_owned()][..]));
    assert_eq!(older.never_ask_argv, None, "a profile that names none has none");

    let params = launch.open_params(PathBuf::from("/work/alice"));
    assert_eq!(params.argv, ["agy", "acp"]);
    assert_eq!(params.env_remove, launch.env_remove);
    assert_eq!(params.env_set, launch.env_set);
    assert_eq!(params.approval_mode, launch.approval_mode);
    assert_eq!(params.model.as_deref(), Some("example-model-pro"));
    assert_eq!(
        params.profile.no_response_timeout.map(|d| d.as_secs()),
        Some(120)
    );
    assert_eq!(params.profile.failure_patterns, launch.profile.failure_patterns);
    assert_eq!(params.profile.extensions, launch.profile.extensions);
    assert_eq!(params.identity_brief.as_ref().map(|b| b.expose()), launch.identity_brief.as_ref().map(|b| b.expose()));
    assert!(params.identity_brief.as_ref().is_some_and(|b| b.expose().contains("address:")));

    let plain: HelloResponse =
        serde_json::from_value(read("route_hello_response.json")).expect("parses");
    assert_eq!(plain.launch.raw_resume_argv_for("sess-1"), None);
    assert_eq!(plain.launch.identity_brief, None, "added after version 1: absent means none");
    assert_eq!(plain.launch.open_params(PathBuf::from("/w")).identity_brief, None);
    let back = serde_json::to_value(&plain.launch).expect("encodes");
    assert!(back.get("identity_brief").is_none(), "an absent brief is left off the wire");
}

/// The identity brief rides a command line (the vendor's own flag) or its
/// own field: a debug print of the LaunchSpec, its profile or the hello
/// shows neither, only each line's program and argument count.
#[test]
fn a_launch_spec_debug_prints_no_argument_and_no_brief() {
    let mut hello: HelloResponse =
        serde_json::from_value(read("route_hello_response_full_launch.json")).expect("parses");
    hello.launch.protocol_argv = vec!["agy".into(), "--rules".into(), "example cell words".into(), "acp".into()];
    hello.launch.raw_argv = vec!["agy".into(), "--rules".into(), "example cell words".into()];
    for s in [format!("{:?}", hello.launch), format!("{hello:?}"), format!("{:?}", hello.launch.profile)] {
        assert!(!s.contains("example cell"), "{s}");
        assert!(!s.contains("workspace: example-ws"), "{s}");
        assert!(!s.contains("--example-skip-approvals"), "{s}");
    }
    let s = format!("{:?}", hello.launch);
    assert!(s.contains("\"agy\" +3 args"), "{s}");
    assert!(s.contains("IdentityBrief(<"), "{s}");
    assert!(s.contains("EXAMPLE_CLI_DISABLE_AUTO_UPDATE"), "{s}");
}

/// Adds `"extra_field"` to the object at each JSON pointer in `paths`.
fn with_extras(mut v: Value, paths: &[&str]) -> Value {
    for path in paths {
        let obj = v
            .pointer_mut(path)
            .and_then(Value::as_object_mut)
            .unwrap_or_else(|| panic!("no object at {path:?}"));
        obj.insert("extra_field".into(), json!({"n": 7}));
    }
    v
}

#[test]
fn unknown_fields_are_ignored() {
    let wire = read("route_hello_response_full_launch.json");
    let plain: HelloResponse = serde_json::from_value(wire.clone()).expect("parses");
    let parsed: HelloResponse = serde_json::from_value(with_extras(
        wire,
        &["", "/settings", "/launch", "/launch/profile"],
    ))
    .expect("unknown fields ignored");
    assert_eq!(parsed, plain);

    let wire = read("route_ack_request_failed.json");
    let plain: AckRequest = serde_json::from_value(wire.clone()).expect("parses");
    let parsed: AckRequest =
        serde_json::from_value(with_extras(wire, &["", "/result"])).expect("ignored");
    assert_eq!(parsed, plain);

    let wire = read("route_commands_response.json");
    let plain: CommandsResponse = serde_json::from_value(wire.clone()).expect("parses");
    let parsed: CommandsResponse =
        serde_json::from_value(with_extras(wire, &["", "/commands/0", "/commands/0/body"]))
            .expect("ignored");
    assert_eq!(parsed, plain);
}

fn refused<T: DeserializeOwned + Debug>(what: &str, v: Value) {
    let r = serde_json::from_value::<T>(v.clone());
    assert!(r.is_err(), "{what}: {v} must be refused, parsed as {r:?}");
}

#[test]
fn unknown_kinds_are_refused_one_value_at_a_time() {
    refused::<Command>("command kind", json!({"kind": "reboot"}));
    let mut deliver = read("command_deliver.json");
    deliver["source"] = json!("email");
    refused::<Command>("delivery source", deliver);

    let mut ack = read("route_ack_request_accepted.json");
    ack["result"] = json!({"kind": "turn_started", "turn_id": "t"});
    refused::<AckRequest>("turn_started is not an ack", ack);

    let mut ack = read("route_ack_request_failed.json");
    ack["result"]["error_kind"] = json!("gremlins");
    refused::<AckRequest>("ack error kind", ack);

    refused::<DeliveryState>("delivery state", json!("delivered"));
    refused::<PaneRunId>("run id with a space", json!("run 1"));
    refused::<PaneRunId>("empty run id", json!(""));
    refused::<PaneRunId>("run id too long", json!("a".repeat(65)));
}

#[test]
fn the_poll_query_needs_no_escaping() {
    let q = CommandsQuery {
        pane_run_id: run_id(),
        from: 9,
        wait: POLL_WAIT_SECS,
    };
    assert_eq!(q.to_query(), "pane_run_id=run-0001-a1b2&from=9&wait=20");
    assert!(PaneRunId::new("run&from=0").is_none());
    assert!(PaneRunId::new("run/1").is_none());
    assert!(PaneRunId::new("Run_1.a-b").is_some());
}

#[test]
fn ack_results_map_to_delivery_states() {
    let cases = [
        (
            AckResult::Accepted { turn_id: None },
            DeliveryState::Accepted,
        ),
        (AckResult::WaitingInTurn, DeliveryState::WaitingInTurn),
        (
            AckResult::Refused {
                reason: "r".into(),
                error_kind: None,
            },
            DeliveryState::Refused,
        ),
        (
            AckResult::Failed {
                reason: "f".into(),
                error_kind: Some(ErrorKind::NoResponse),
            },
            DeliveryState::Failed,
        ),
    ];
    for (result, state) in cases {
        assert_eq!(result.delivery_state(), state, "{result:?}");
        let wire = serde_json::to_value(&result).expect("serialises");
        assert_eq!(kind_of("ack", &wire), state.as_str(), "ack kind == column");
    }
}

#[test]
fn a_gap_rides_the_events_batch_beside_agent_events() {
    let wire = read("route_events_request_gap.json");
    let req: EventsRequest = serde_json::from_value(wire).expect("parses");
    let gap = req
        .events
        .iter()
        .find_map(|e| match &e.body {
            LinkItem::Gap(g) => Some(g.clone()),
            _ => None,
        })
        .expect("the fixture has a gap");
    assert_eq!(
        gap,
        Gap {
            from_seq: 4100,
            to_seq: 4380,
            reason: "the event buffer filled while the daemon was away".into(),
        }
    );
    assert!(matches!(
        req.events[0].body,
        LinkItem::Event(Event::TurnStarted(TurnStarted { .. }))
    ));

    // A gap is the link's kind, not an agent event's.
    let as_event = serde_json::from_value::<Event>(json!({
        "kind": "gap", "from_seq": 1, "to_seq": 2, "reason": "r"
    }));
    assert!(as_event.is_err(), "{as_event:?}");
}

#[test]
fn link_errors_have_their_own_kinds() {
    for kind in [
        "stale_pane",
        "claim_spent",
        "peer_refused",
        "too_large",
        "not_ready",
        "daemon_unreachable",
        "ended",
    ] {
        let e: LinkError = serde_json::from_value(json!({"error_kind": kind, "message": "m"}))
            .unwrap_or_else(|e| panic!("{kind}: {e}"));
        assert_eq!(
            serde_json::to_value(e.error_kind).expect("serialises"),
            json!(kind)
        );
    }
    let refusal: LinkError = serde_json::from_value(read("route_link_error.json")).expect("parses");
    assert_eq!(refusal.error_kind, LinkErrorKind::StalePane);
    assert_eq!(refusal.retry_after_ms, None);
    let wait: LinkError =
        serde_json::from_value(read("route_link_error_not_ready.json")).expect("parses");
    assert_eq!(wait.error_kind, LinkErrorKind::NotReady);
    assert_eq!(wait.retry_after_ms, Some(250));
    // Agent errors are not link errors.
    refused::<LinkError>(
        "agent kind on the link",
        json!({"error_kind": "no_response", "message": "m"}),
    );
}

#[test]
fn one_maximal_deliver_fits_a_batch() {
    // Text made of characters JSON escapes, so the encoding is far longer
    // than the raw text: the cap is on the encoding.
    let raw = "\n\"".repeat(64);
    let deliver = Command::Deliver {
        delivery_id: "dlv-1".into(),
        text: raw.clone(),
        source: DeliverySource::Msg,
    };
    let len = encoded_len(&deliver).expect("encodes");
    assert!(
        len > 2 * raw.len(),
        "escaping lengthens: {len} vs {}",
        raw.len()
    );

    // Grow the text until the command's encoding is as big as allowed.
    let base = encoded_len(&Command::Deliver {
        delivery_id: "dlv-1".into(),
        text: String::new(),
        source: DeliverySource::Msg,
    })
    .expect("encodes");
    let biggest = Command::Deliver {
        delivery_id: "dlv-1".into(),
        text: "a".repeat(MAX_DELIVER_BYTES - base),
        source: DeliverySource::Msg,
    };
    assert_eq!(encoded_len(&biggest).expect("encodes"), MAX_DELIVER_BYTES);

    let batch = CommandsResponse {
        commands: vec![Numbered {
            seq: u64::MAX,
            at_ms: u64::MAX,
            body: biggest,
        }],
    };
    let envelope = encoded_len(&batch).expect("encodes") - MAX_DELIVER_BYTES;
    assert!(
        envelope <= BATCH_ENVELOPE_BYTES,
        "the batch envelope is {envelope} bytes"
    );
    assert!(encoded_len(&batch).expect("encodes") <= k5_agent_link::MAX_BATCH_BYTES);
}

/// The fixed names: internal ids stay K2's.
#[test]
fn the_claim_variable_and_the_secret_header_have_k2_names() {
    assert_eq!(k5_agent_link::CLAIM_ENV, "K2_PANE_CLAIM");
    assert_eq!(k5_agent_link::LINK_SECRET_HEADER, "X-K2-Pane-Link");
}

/// Only an argument that is exactly the placeholder takes the
/// session id; a brief that quotes it keeps its words.
#[test]
fn the_resume_template_fills_only_a_whole_placeholder_argument() {
    let hello: HelloResponse =
        serde_json::from_value(read("route_hello_response_full_launch.json")).expect("parses");
    let mut launch = hello.launch.clone();
    launch.raw_resume_argv = Some(vec![
        "agy".into(),
        "--rules".into(),
        "a brief that names {session_id} in its words".into(),
        "--resume".into(),
        k5_agent_link::launch::SESSION_ID_PLACEHOLDER.into(),
    ]);
    assert_eq!(
        launch.raw_resume_argv_for("sess-0010").expect("can resume"),
        ["agy", "--rules", "a brief that names {session_id} in its words", "--resume", "sess-0010"]
    );
}

#[test]
fn a_log_line_and_an_audit_record_round_trip_beside_events() {
    use k5_agent_link::{AuditKind, LinkAudit, LinkLog, LogLevel};
    let wire = json!([
        {"seq": 7, "at_ms": 1, "body": {"kind": "log", "level": "warn", "line": "refused fs/read_text_file from the agent (session s-1)"}},
        {"seq": 8, "at_ms": 2, "body": {"kind": "audit", "audit": "auto_answer", "session_id": "s-1", "method": "session/request_permission", "at_ms": 3}},
        {"seq": 9, "at_ms": 4, "body": {"kind": "log", "line": "no level: info"}}
    ]);
    let items: Vec<Numbered<LinkItem>> = serde_json::from_value(wire.clone()).expect("parses");
    assert_eq!(items[0].body, LinkItem::Log(LinkLog { level: LogLevel::Warn, line: "refused fs/read_text_file from the agent (session s-1)".into() }));
    match &items[1].body {
        LinkItem::Audit(a) => assert_eq!(a, &LinkAudit { kind: AuditKind::AutoAnswer, session_id: "s-1".into(), method: "session/request_permission".into(), at_ms: 3, count: 1 }),
        other => panic!("{other:?}"),
    }
    assert_eq!(items[2].body, LinkItem::Log(LinkLog { level: LogLevel::Info, line: "no level: info".into() }));
    let mut back = serde_json::to_value(&items).unwrap();
    assert_eq!(back[2]["body"]["level"], "info");
    back[2]["body"].as_object_mut().unwrap().remove("level");
    assert_eq!(back, wire);
    // A folded record carries its count; one of one leaves it off.
    let folded: Numbered<LinkItem> = serde_json::from_value(json!({"seq": 10, "at_ms": 5, "body": {"kind": "audit", "audit": "refused_request", "session_id": "s-1", "method": "fs/read_text_file", "at_ms": 5, "count": 12}})).unwrap();
    assert!(matches!(&folded.body, LinkItem::Audit(a) if a.count == 12));
    // An unknown audit kind is refused for that element only.
    let bad = decode_batch::<Numbered<LinkItem>>(vec![json!({"seq": 1, "at_ms": 1, "body": {"kind": "audit", "audit": "something_else", "session_id": "", "method": "m", "at_ms": 1}})]);
    assert!(bad[0].is_err());
}

/// Contract 2 (S8b): what a stored launch needs, and what a pane uses of a
/// launch under the version the daemon answered with.
#[test]
fn a_launch_with_a_brief_needs_contract_2_and_a_v1_reply_drops_it() {
    const { assert!(CONTRACT_VERSION >= 2) };
    let full: HelloResponse = serde_json::from_value(read("route_hello_response_full_launch.json")).expect("parses");
    assert!(full.launch.identity_brief.is_some());
    assert_eq!(full.launch.needs_contract(), 2, "the brief in its own field (route a)");
    let plain: HelloResponse = serde_json::from_value(read("route_hello_response.json")).expect("parses");
    assert_eq!(plain.launch.needs_contract(), 1, "nothing of version 2");
    let mut flag = plain.launch.clone();
    flag.profile.sign_in_argv = Some(vec!["agy".into(), "acp".into()]);
    assert_eq!(flag.needs_contract(), 2, "a sign-in line kept apart from a line with the brief (route c)");
    // A new pane given a version 1 reply uses no field of version 2.
    let v1 = full.launch.clone().for_contract(1);
    assert_eq!(v1.identity_brief, None);
    assert_eq!(v1.open_params(PathBuf::from("/w")).identity_brief, None, "no brief sent");
    assert_eq!(flag.clone().for_contract(1).profile.sign_in_argv, None);
    assert_eq!(full.launch.clone().for_contract(2), full.launch, "version 2 keeps everything");
    assert_eq!(v1.protocol_argv, full.launch.protocol_argv, "the protocol line is unchanged");
    let old: k5_agent_link::ProfileRules = serde_json::from_value(json!({"no_response_timeout_secs": 1})).expect("parses");
    assert_eq!(old.sign_in_argv, None, "added in 2, with a default");
    assert_eq!(old.driver_profile().sign_in_argv, None);
}

/// Contract 3 (S4a): the raw run's purpose, and the two shared refusal
/// reasons. The strings are the pane's and the daemon's one copy.
#[test]
fn contract_3_names_the_raw_purpose_and_the_two_refusal_reasons() {
    assert_eq!(CONTRACT_VERSION, 3);
    assert_eq!(k5_agent_link::RAW_PURPOSE_SINCE, 3);
    assert_eq!(k5_agent_link::RAW_OPEN_REASON, "the raw CLI is open", "unchanged from the pane's old constant");
    assert_ne!(k5_agent_link::SIGN_IN_REASON, k5_agent_link::RAW_OPEN_REASON);
    // Nothing a launch carries needs 3: a version 2 pane still says hello
    // and is asked to restart after its turn.
    let plain: HelloResponse = serde_json::from_value(read("route_hello_response.json")).expect("parses");
    assert!(plain.launch.needs_contract() < 3);
}

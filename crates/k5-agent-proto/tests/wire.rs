//! The wire fixtures: hand-written JSON as it appears between the pane and
//! the daemon, one file per event kind, command kind and route body. Each
//! must deserialise into its type and serialise back to the same JSON value.
//! A failure means the Rust types drifted from the wire: change the wire on
//! purpose (both sides at once), never a fixture alone.

use std::collections::BTreeSet;
use std::fmt::Debug;
use std::path::PathBuf;

use k5_agent_proto::{
    AckRequest, Command, CommandsResponse, Event, EventsRequest, EventsResponse, HelloRequest,
    HelloResponse, Numbered,
};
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

/// What the fixtures covered, gathered while round-tripping them.
#[derive(Default)]
struct Seen {
    events: BTreeSet<String>,
    item_bodies: BTreeSet<String>,
    commands: BTreeSet<String>,
    ack_results: BTreeSet<String>,
    routes: BTreeSet<&'static str>,
}

impl Seen {
    fn event(&mut self, name: &str, v: &Value) {
        let kind = kind_of(name, v);
        if kind == "item" || kind == "session_item" {
            let body = v
                .pointer("/item/body")
                .unwrap_or_else(|| panic!("{name}: no item.body"));
            self.item_bodies.insert(kind_of(name, body));
        }
        self.events.insert(kind);
    }
}

fn check_fixture(name: &str, seen: &mut Seen) {
    let wire = read(name);
    if name.starts_with("event_") {
        round_trip::<Event>(name, &wire);
        seen.event(name, &wire);
    } else if name.starts_with("command_") {
        round_trip::<Command>(name, &wire);
        seen.commands.insert(kind_of(name, &wire));
    } else if name == "route_hello_request.json" {
        round_trip::<HelloRequest>(name, &wire);
        seen.routes.insert("hello_request");
    } else if name.starts_with("route_hello_response") {
        round_trip::<HelloResponse>(name, &wire);
        seen.routes.insert("hello_response");
    } else if name.starts_with("route_events_request") {
        let req = round_trip::<EventsRequest>(name, &wire);
        assert!(
            !req.events.is_empty(),
            "{name}: an events batch fixture should carry events"
        );
        for (i, ev) in wire["events"]
            .as_array()
            .expect("events is an array")
            .iter()
            .enumerate()
        {
            seen.event(&format!("{name}[{i}]"), &ev["body"]);
        }
        seen.routes.insert("events_request");
    } else if name == "route_events_response.json" {
        round_trip::<EventsResponse>(name, &wire);
        seen.routes.insert("events_response");
    } else if name.starts_with("route_commands_response") {
        round_trip::<CommandsResponse>(name, &wire);
        seen.routes.insert("commands_response");
    } else if name.starts_with("route_ack_request") {
        round_trip::<AckRequest>(name, &wire);
        seen.ack_results.insert(kind_of(name, &wire["result"]));
        seen.routes.insert("ack_request");
    } else {
        panic!("{name}: no type is mapped to this fixture; add it to check_fixture");
    }
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| s.to_string()).collect()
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
    for name in &names {
        assert!(name.ends_with(".json"), "{name}: fixtures are .json files");
    }

    let mut seen = Seen::default();
    for name in &names {
        check_fixture(name, &mut seen);
    }

    assert_eq!(
        seen.events,
        set(&[
            "approval_asked",
            "approval_closed",
            "error",
            "item",
            "raw_closed",
            "raw_open",
            "session",
            "session_item",
            "turn_ended",
            "turn_started",
        ]),
        "event kinds covered by fixtures"
    );
    assert_eq!(
        seen.item_bodies,
        set(&[
            "agent_message",
            "command_output",
            "file_edit",
            "plan",
            "reasoning",
            "tool_call",
            "user_message",
        ]),
        "item body kinds covered by fixtures"
    );
    assert_eq!(
        seen.commands,
        set(&["answer", "deliver", "interrupt", "set_model", "stop"]),
        "command kinds covered by fixtures"
    );
    assert_eq!(
        seen.ack_results,
        set(&[
            "accepted",
            "failed",
            "refused",
            "turn_started",
            "waiting_in_turn"
        ]),
        "ack result kinds covered by fixtures"
    );
    let routes: BTreeSet<String> = seen.routes.iter().map(|s| s.to_string()).collect();
    assert_eq!(
        routes,
        set(&[
            "ack_request",
            "commands_response",
            "events_request",
            "events_response",
            "hello_request",
            "hello_response",
        ]),
        "route bodies covered by fixtures"
    );
}

/// Adds `"extra_field"` to the object at each JSON pointer in `paths`.
fn with_extras(mut v: Value, paths: &[&str]) -> Value {
    for path in paths {
        let obj = v
            .pointer_mut(path)
            .and_then(Value::as_object_mut)
            .unwrap_or_else(|| panic!("no object at {path:?}"));
        obj.insert(
            "extra_field".into(),
            json!({"added": "by a newer peer", "n": 7}),
        );
    }
    v
}

#[test]
fn unknown_fields_are_ignored_at_every_level() {
    let wire = read("event_item_tool_call.json");
    let plain: Event = serde_json::from_value(wire.clone()).expect("fixture parses");
    let extended = with_extras(wire, &["", "/item", "/item/body"]);
    let parsed: Event = serde_json::from_value(extended).expect("unknown fields are ignored");
    assert_eq!(parsed, plain);

    let wire = read("route_hello_request.json");
    let plain: HelloRequest = serde_json::from_value(wire.clone()).expect("fixture parses");
    let parsed: HelloRequest = serde_json::from_value(with_extras(wire, &["", "/capabilities"]))
        .expect("unknown fields are ignored");
    assert_eq!(parsed, plain);

    let wire = read("route_hello_response.json");
    let plain: HelloResponse = serde_json::from_value(wire.clone()).expect("fixture parses");
    let parsed: HelloResponse =
        serde_json::from_value(with_extras(wire, &["", "/settings", "/launch"]))
            .expect("unknown fields are ignored");
    assert_eq!(parsed, plain);

    let wire = read("route_events_request.json");
    let plain: EventsRequest = serde_json::from_value(wire.clone()).expect("fixture parses");
    let parsed: EventsRequest = serde_json::from_value(with_extras(wire, &["", "/events/0"]))
        .expect("unknown fields are ignored");
    assert_eq!(parsed, plain);

    let wire = read("route_ack_request_refused.json");
    let plain: AckRequest = serde_json::from_value(wire.clone()).expect("fixture parses");
    let parsed: AckRequest = serde_json::from_value(with_extras(wire, &["", "/result"]))
        .expect("unknown fields are ignored");
    assert_eq!(parsed, plain);

    let wire = read("command_deliver.json");
    let plain: Command = serde_json::from_value(wire.clone()).expect("fixture parses");
    let parsed: Command =
        serde_json::from_value(with_extras(wire, &[""])).expect("unknown fields are ignored");
    assert_eq!(parsed, plain);
}

fn refused<T: DeserializeOwned + Debug>(what: &str, v: Value) {
    let r = serde_json::from_value::<T>(v.clone());
    assert!(r.is_err(), "{what}: {v} must be refused, parsed as {r:?}");
}

#[test]
fn unknown_kinds_are_refused() {
    refused::<Event>("event kind", json!({"kind": "turn_paused", "turn_id": "t"}));
    refused::<Event>("event with no kind", json!({"turn_id": "t"}));
    refused::<Command>("command kind", json!({"kind": "reboot"}));
    refused::<Numbered<Command>>(
        "numbered command",
        json!({"seq": 1, "body": {"kind": "reboot"}}),
    );

    let mut item = read("event_item_reasoning.json");
    item["item"]["body"]["kind"] = json!("daydream");
    refused::<Event>("item body kind", item);

    let mut edit = read("event_item_file_edit_diff.json");
    edit["item"]["body"]["change"]["kind"] = json!("patch");
    refused::<Event>("file change kind", edit);

    let mut ack = read("route_ack_request_accepted.json");
    ack["result"]["kind"] = json!("delivered");
    refused::<AckRequest>("ack result kind", ack);

    // Enums that carry no data are plain strings, and closed too.
    let mut ended = read("event_turn_ended.json");
    ended["outcome"] = json!("maybe");
    refused::<Event>("turn outcome", ended);

    let mut ended = read("event_turn_ended.json");
    ended["outcome_source"] = json!("guess");
    refused::<Event>("outcome source", ended);

    let mut error = read("event_error.json");
    error["error_kind"] = json!("unknown");
    refused::<Event>("error kind", error);

    let mut deliver = read("command_deliver.json");
    deliver["source"] = json!("email");
    refused::<Command>("delivery source", deliver);

    let mut closed = read("event_approval_closed.json");
    closed["answered_by"] = json!("robot");
    refused::<Event>("answerer", closed);

    let mut hello = read("route_hello_response.json");
    hello["settings"]["approval_mode"] = json!("sometimes");
    refused::<HelloResponse>("approval mode", hello);

    let mut plan = read("event_item_plan.json");
    plan["item"]["body"]["entries"][0]["status"] = json!("blocked");
    refused::<Event>("plan entry status", plan);

    let mut status = read("event_item_agent_message.json");
    status["item"]["status"] = json!("paused");
    refused::<Event>("item status", status);
}

#[test]
fn ack_results_map_to_delivery_states() {
    use k5_agent_proto::{AckResult, DeliveryState};
    let cases = [
        (
            AckResult::Accepted { turn_id: None },
            DeliveryState::Accepted,
        ),
        (
            AckResult::TurnStarted {
                turn_id: "t".into(),
            },
            DeliveryState::TurnStarted,
        ),
        (AckResult::WaitingInTurn, DeliveryState::WaitingInTurn),
        (
            AckResult::Refused { reason: "r".into() },
            DeliveryState::Refused,
        ),
        (
            AckResult::Failed { reason: "f".into() },
            DeliveryState::Failed,
        ),
    ];
    for (result, state) in cases {
        assert_eq!(result.delivery_state(), state, "{result:?}");
        // The ack's kind and the stored state are the same word.
        let wire = serde_json::to_value(&result).expect("serialises");
        assert_eq!(kind_of("ack", &wire), state.as_str());
    }
}

#[test]
fn hello_response_carries_a_full_launch_spec() {
    let wire = read("route_hello_response_full_launch.json");
    let hello: HelloResponse = serde_json::from_value(wire).expect("fixture parses");
    let launch = hello.launch;
    assert_eq!(launch.harness, "agy");
    assert_eq!(launch.protocol_argv, ["agy", "acp"]);
    assert_eq!(launch.raw_argv, ["agy", "--resume", "sess-0003"]);
    assert_eq!(launch.model.as_deref(), Some("example-model-pro"));
    assert_eq!(
        launch.resume_vendor_session_id.as_deref(),
        Some("sess-0003")
    );
    assert!(launch.first_prompt_held);
    assert_eq!(launch.approval_mode, k5_agent_proto::ApprovalMode::Ask);
    assert_eq!(
        launch.env_remove,
        ["EXAMPLE_API_KEY", "EXAMPLE_CLOUD_PROJECT"]
    );
    assert_eq!(
        launch.env_set,
        [("EXAMPLE_CLI_DISABLE_AUTO_UPDATE".to_owned(), "1".to_owned())]
    );
    let note = launch.help_note.expect("the full fixture has a help note");
    assert!(note.starts_with("You sign in"), "{note}");
    assert!(hello.settings.headless);
}

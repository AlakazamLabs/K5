//! The event fixtures: hand-written JSON as a host sends it, at least one
//! file per event kind and item body kind. Each must deserialise and
//! serialise back to the same JSON value. A failure means the Rust types
//! drifted from the wire: change the wire on purpose, never a fixture alone.

use std::collections::BTreeSet;
use std::path::PathBuf;

use k5_agent_proto::{
    cut_detail, cut_field, Event, ItemBody, ItemDeltaField, ItemStatus, PlanEntry, ToolCall,
    DETAIL_MAX_BYTES, FIELD_MAX_BYTES,
};
use serde_json::{json, Value};

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn read(name: &str) -> Value {
    let p = fixtures_dir().join(name);
    let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: not JSON: {e}", p.display()))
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

    let mut events = BTreeSet::new();
    let mut bodies = BTreeSet::new();
    for name in &names {
        assert!(
            name.starts_with("event_") && name.ends_with(".json"),
            "{name}: fixtures here are event_*.json"
        );
        let wire = read(name);
        let parsed: Event = serde_json::from_value(wire.clone())
            .unwrap_or_else(|e| panic!("{name}: does not parse as Event: {e}"));
        let back = serde_json::to_value(&parsed).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(
            back, wire,
            "{name}: serialising {parsed:?} gave different JSON"
        );
        let kind = kind_of(name, &wire);
        if kind == "item" || kind == "session_item" {
            let body = wire
                .pointer("/item/body")
                .unwrap_or_else(|| panic!("{name}: no item.body"));
            bodies.insert(kind_of(name, body));
        }
        events.insert(kind);
    }

    assert_eq!(
        events,
        set(&[
            "approval_asked",
            "approval_closed",
            "error",
            "item",
            "item_delta",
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
        bodies,
        set(&[
            "agent_message",
            "binary",
            "command_output",
            "file_edit",
            "plan",
            "reasoning",
            "tool_call",
            "user_message",
        ]),
        "item body kinds covered by fixtures"
    );
}

#[test]
fn a_streamed_item_carries_its_field_empty_with_the_true_size() {
    let ev: Event =
        serde_json::from_value(read("event_item_command_output_streamed.json")).expect("parses");
    let Event::Item(turn_item) = ev else {
        panic!("not an item event")
    };
    assert_eq!(turn_item.item.status, ItemStatus::Completed);
    let ItemBody::CommandOutput(out) = turn_item.item.body else {
        panic!("not command output")
    };
    assert!(out.streamed);
    assert_eq!(out.output, "");
    assert_eq!(out.size, Some(5 * 1024 * 1024));

    let ev: Event = serde_json::from_value(read("event_item_delta.json")).expect("parses");
    let Event::ItemDelta(delta) = ev else {
        panic!("not a delta event")
    };
    assert_eq!(delta.field, ItemDeltaField::Output);
    assert_eq!(delta.offset, 1024 * 1024);
}

#[test]
fn unset_flags_and_null_input_stay_off_the_wire() {
    let mut v = read("event_item_tool_call.json");
    v["item"]["body"]
        .as_object_mut()
        .expect("body object")
        .remove("input");
    let ev: Event = serde_json::from_value(v.clone()).expect("input may be absent");
    let back = serde_json::to_value(&ev).expect("serialises");
    assert_eq!(back, v, "absent input is not written back as null");
    let body = &back["item"]["body"];
    assert!(body.get("input").is_none());
    assert!(
        body.get("output_streamed").is_none(),
        "false flags are omitted"
    );
    assert!(body.get("input_streamed").is_none());
    assert!(
        body.get("status").is_none(),
        "Item.status is the one status"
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
    let cases: [(&str, &[&str]); 7] = [
        ("event_item_tool_call.json", &["", "/item", "/item/body"]),
        ("event_item_file_edit_snippets.json", &["/item/body/change"]),
        ("event_approval_asked.json", &["", "/options/0"]),
        ("event_session.json", &["", "/capabilities"]),
        ("event_turn_ended.json", &["", "/usage"]),
        ("event_item_delta.json", &[""]),
        ("event_raw_closed.json", &[""]),
    ];
    for (name, paths) in cases {
        let wire = read(name);
        let plain: Event = serde_json::from_value(wire.clone()).expect("fixture parses");
        let parsed: Event = serde_json::from_value(with_extras(wire, paths))
            .unwrap_or_else(|e| panic!("{name}: unknown fields must be ignored: {e}"));
        assert_eq!(parsed, plain, "{name}");
    }
}

fn refused(what: &str, v: Value) {
    let r = serde_json::from_value::<Event>(v.clone());
    assert!(r.is_err(), "{what}: {v} must be refused, parsed as {r:?}");
}

#[test]
fn unknown_kinds_are_refused() {
    refused("event kind", json!({"kind": "turn_paused", "turn_id": "t"}));
    refused("event with no kind", json!({"turn_id": "t"}));

    let mut v = read("event_item_reasoning.json");
    v["item"]["body"]["kind"] = json!("daydream");
    refused("item body kind", v);

    let mut v = read("event_item_file_edit_diff.json");
    v["item"]["body"]["change"]["kind"] = json!("patch");
    refused("file change kind", v);

    // Enums that carry no data are plain strings, and closed too.
    let cases: [(&str, &str, &str, Value); 10] = [
        (
            "turn outcome",
            "event_turn_ended.json",
            "/outcome",
            json!("maybe"),
        ),
        (
            "outcome source",
            "event_turn_ended.json",
            "/outcome_source",
            json!("guess"),
        ),
        (
            "error kind",
            "event_error.json",
            "/error_kind",
            json!("unknown"),
        ),
        (
            "answerer",
            "event_approval_closed.json",
            "/answered_by",
            json!("robot"),
        ),
        (
            "option kind",
            "event_approval_asked.json",
            "/options/0/kind",
            json!("maybe"),
        ),
        (
            "plan status",
            "event_item_plan.json",
            "/item/body/entries/0/status",
            json!("blocked"),
        ),
        (
            "item status",
            "event_item_agent_message.json",
            "/item/status",
            json!("paused"),
        ),
        (
            "delta field",
            "event_item_delta.json",
            "/field",
            json!("summary"),
        ),
        (
            "raw open error",
            "event_raw_open_fallback.json",
            "/error_kind",
            json!("oops"),
        ),
        (
            "raw open purpose",
            "event_raw_open_sign_in.json",
            "/purpose",
            json!("login"),
        ),
    ];
    for (what, name, pointer, bad) in cases {
        let mut v = read(name);
        *v.pointer_mut(pointer)
            .unwrap_or_else(|| panic!("{name}: no {pointer}")) = bad;
        refused(what, v);
    }
}

#[test]
fn gap_is_not_an_agent_event() {
    refused(
        "gap belongs to the host's link",
        json!({"kind": "gap", "from_seq": 1, "to_seq": 2, "reason": "r"}),
    );
}

#[test]
fn approval_detail_is_cut_at_a_utf8_boundary() {
    let short = "make test";
    assert_eq!(cut_detail(short), (short.to_owned(), false));

    let exact = "a".repeat(DETAIL_MAX_BYTES);
    assert_eq!(cut_detail(&exact), (exact.clone(), false));

    // A 3-byte character straddles the limit: the cut falls before it.
    let straddle = format!("{}\u{20ac}tail", "a".repeat(DETAIL_MAX_BYTES - 1));
    let (cut, was_cut) = cut_detail(&straddle);
    assert!(was_cut);
    assert_eq!(cut, "a".repeat(DETAIL_MAX_BYTES - 1));

    let long = "\u{e9}".repeat(DETAIL_MAX_BYTES);
    let (cut, was_cut) = cut_detail(&long);
    assert!(was_cut);
    assert!(cut.len() <= DETAIL_MAX_BYTES && cut.len() >= DETAIL_MAX_BYTES - 1);
    assert!(long.starts_with(&cut));

    let ev: Event =
        serde_json::from_value(read("event_approval_asked_detail_cut.json")).expect("parses");
    let Event::ApprovalAsked(asked) = ev else {
        panic!("not an approval")
    };
    assert!(asked.detail_cut);
    assert_eq!(asked.item_id.as_deref(), Some("turn-7:7"));
}

#[test]
fn unstreamed_fields_are_cut_at_64_kib_with_a_flag() {
    assert_eq!(FIELD_MAX_BYTES, 64 * 1024);
    let exact = "a".repeat(FIELD_MAX_BYTES);
    assert_eq!(cut_field(&exact), (exact.clone(), false));
    let straddle = format!("{}\u{20ac}tail", "a".repeat(FIELD_MAX_BYTES - 1));
    let (cut, was_cut) = cut_field(&straddle);
    assert!(was_cut);
    assert_eq!(cut, "a".repeat(FIELD_MAX_BYTES - 1));

    // The flags default to false and stay off the wire when unset.
    let call: ToolCall =
        serde_json::from_value(json!({"tool": "t", "title": "x", "error": "boom"})).expect("parses");
    assert!(!call.error_cut);
    assert!(serde_json::to_value(&call).expect("ser").get("error_cut").is_none());
    let call: ToolCall = serde_json::from_value(
        json!({"tool": "t", "title": "x", "error": "boo", "error_cut": true}),
    )
    .expect("parses");
    assert!(call.error_cut);
    let entry: PlanEntry =
        serde_json::from_value(json!({"content": "c", "status": "pending"})).expect("parses");
    assert!(!entry.content_cut);
    let entry: PlanEntry = serde_json::from_value(
        json!({"content": "c", "content_cut": true, "status": "pending"}),
    )
    .expect("parses");
    assert!(entry.content_cut);
}

#[test]
fn diff_and_input_stream_like_output() {
    let ev: Event =
        serde_json::from_value(read("event_item_tool_call_streamed.json")).expect("parses");
    let Event::Item(turn_item) = ev else {
        panic!("not an item event")
    };
    let ItemBody::ToolCall(call) = turn_item.item.body else {
        panic!("not a tool call")
    };
    assert!(
        call.input.is_null(),
        "a streamed input is absent on the item"
    );
    assert!(call.input_streamed && call.output_streamed);
    assert_eq!(call.input_size, Some(2_621_440));

    for (name, field) in [
        ("event_item_delta_input.json", ItemDeltaField::Input),
        ("event_item_delta_diff.json", ItemDeltaField::Diff),
    ] {
        let ev: Event = serde_json::from_value(read(name)).expect("parses");
        let Event::ItemDelta(delta) = ev else {
            panic!("{name}: not a delta event")
        };
        assert_eq!(delta.field, field, "{name}");
    }
}

#[test]
fn a_session_without_models_parses_and_writes_none() {
    let v = read("event_session.json");
    let e: Event = serde_json::from_value(v.clone()).expect("parses");
    match &e {
        Event::Session(s) => assert!(s.models.is_empty(), "no models listed: {:?}", s.models),
        other => panic!("not a session: {other:?}"),
    }
    let back = serde_json::to_value(&e).expect("serialises");
    assert!(back.get("models").is_none(), "an empty list stays off the wire: {back}");
    let with = read("event_session_models.json");
    match serde_json::from_value::<Event>(with).expect("parses") {
        Event::Session(s) => {
            assert_eq!(s.models.len(), 2);
            assert_eq!(s.models[1].name, None);
        }
        other => panic!("not a session: {other:?}"),
    }
}

/// S4a: `raw_open` says what the raw run is for. An event without the
/// field (every older pane's) reads as the raw CLI and is written back
/// without it; a sign-in round-trips; an older reader that ignores the
/// field still reads a sign-in `raw_open` as a `raw_open`.
#[test]
fn raw_open_carries_its_purpose_and_an_absent_one_is_the_raw_cli() {
    use k5_agent_proto::RawPurpose;
    for name in ["event_raw_open.json", "event_raw_open_fallback.json"] {
        let v = read(name);
        assert!(v.get("purpose").is_none(), "{name}: the shape with no purpose");
        let ev: Event = serde_json::from_value(v.clone()).expect("parses");
        let Event::RawOpen(r) = &ev else { panic!("{name}: not raw_open") };
        assert_eq!((r.purpose, r.purpose()), (None, RawPurpose::RawCli), "{name}");
        assert_eq!(serde_json::to_value(&ev).unwrap(), v, "{name}: written back as it came");
    }
    let v = read("event_raw_open_sign_in.json");
    let ev: Event = serde_json::from_value(v.clone()).expect("parses");
    let Event::RawOpen(r) = &ev else { panic!("not raw_open") };
    assert_eq!(r.purpose(), RawPurpose::SignIn);
    assert_eq!(serde_json::to_value(&ev).unwrap(), v);
    let raw = Event::RawOpen(k5_agent_proto::RawOpen { purpose: Some(RawPurpose::RawCli), ..Default::default() });
    assert_eq!(serde_json::to_value(&raw).unwrap(), json!({"kind": "raw_open", "purpose": "raw_cli"}));
    // An older reader (no `purpose` field) reads a new pane's event.
    #[derive(serde::Deserialize)]
    struct OldRawOpen {
        kind: String,
        #[serde(default)]
        error_kind: Option<String>,
    }
    let old: OldRawOpen = serde_json::from_value(v).expect("an older reader ignores the field");
    assert_eq!((old.kind.as_str(), old.error_kind), ("raw_open", None));
}

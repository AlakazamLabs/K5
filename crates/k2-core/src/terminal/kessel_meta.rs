//! A ptyd session's meta, from the old terminal path's keys to
//! kessel-term's.
//!
//! The old path keeps the session's label and pin at the meta's top level
//! (`label`, `label_source` as `"Pty"`/`"Seed"`/`"Locked"`, `pin` as
//! `{cols, rows, set_by}` or null: `daemon_pty::sync_ptyd_meta`).
//! kessel-term keeps its own state under one key, [`KEY`]:
//!
//! ```text
//! "kessel_term": {
//!   "label": "<text>",
//!   "label_source": "pty" | "seed" | "locked",
//!   "pin": null | {"cols": N, "rows": N, "set_by": "<who>" | null},
//!   "osc5377": {"gen", "pseq", "rseq", "subscribed"}   (osc-5377 builds only)
//! }
//! ```
//!
//! When kessel-term adopts a session an old-path daemon spawned (no
//! [`KEY`] yet), [`for_adoption`] writes that object once from the old
//! keys. It is pure (the caller sends the result to ptyd) and leaves every
//! other key, the old ones included, as it was, so an old-path daemon that
//! adopts the session later still reads them. No `osc5377` block: an
//! old-path session never had OSC 5377, and kessel-term writes no block for
//! a gen of 0 (its counters start fresh; it writes the block itself once
//! the adopted session goes live).

use serde_json::{json, Map, Value};

/// kessel-term's key in a ptyd session's meta.
pub const KEY: &str = kessel_term::session::META_KEY;

/// kessel-term's word for the old path's `label_source`. Anything else
/// (missing, another word, not text) is `pty`, as the old path's adoption
/// reads it.
pub fn label_source_word(old: Option<&Value>) -> &'static str {
    match old.and_then(Value::as_str) {
        Some("Locked") => "locked",
        Some("Seed") => "seed",
        _ => "pty",
    }
}

/// The old path's `pin` as kessel-term's: `{cols, rows, set_by}` with both
/// sides 1 to 65535, or null (no pin, or one the old path would not
/// restore either).
fn pin(old: Option<&Value>) -> Value {
    let Some(p) = old.and_then(Value::as_object) else { return Value::Null };
    let side = |k: &str| p.get(k).and_then(Value::as_u64).filter(|n| (1..=u64::from(u16::MAX)).contains(n));
    match (side("cols"), side("rows")) {
        (Some(cols), Some(rows)) => json!({ "cols": cols, "rows": rows, "set_by": p.get("set_by").and_then(Value::as_str) }),
        _ => Value::Null,
    }
}

/// The meta to store when kessel-term adopts the session with `meta`:
/// `Some(meta with [KEY] added)` for a session an old-path daemon spawned,
/// `None` when there is nothing to do (it has kessel-term's object
/// already, or the meta is not an object).
pub fn for_adoption(meta: &Value) -> Option<Value> {
    let obj = meta.as_object()?;
    if obj.get(KEY).is_some_and(Value::is_object) {
        return None;
    }
    let mut out: Map<String, Value> = obj.clone();
    let state = json!({
        "label": obj.get("label").and_then(Value::as_str).unwrap_or_default(),
        "label_source": label_source_word(obj.get("label_source")),
        "pin": pin(obj.get("pin")),
    });
    out.insert(KEY.to_string(), state);
    Some(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `daemon_pty` writes at spawn and on a label or pin change.
    fn old_meta() -> Value {
        json!({
            "session_id": "1ade4322-dfe4-47d9-af31-de9b03a6baf7",
            "cwd": "/work/a",
            "program": "claude",
            "durable_args": ["--resume", "x"],
            "label": "Build",
            "label_source": "Locked",
            "pin": {"cols": 120, "rows": 40, "set_by": "anna"},
            "sandbox": "passthrough",
            "spawned_at": 1766300000,
            "agent_key": "a",
        })
    }

    #[test]
    fn an_old_session_gets_kessel_term_s_object_and_keeps_every_key() {
        let old = old_meta();
        let new = for_adoption(&old).expect("an old-path session is mapped");
        assert_eq!(
            new[KEY],
            json!({"label": "Build", "label_source": "locked", "pin": {"cols": 120, "rows": 40, "set_by": "anna"}})
        );
        let mut without = new.as_object().expect("an object").clone();
        without.remove(KEY);
        assert_eq!(Value::Object(without), old, "every other key, the old ones too, as it was");
        assert!(new[KEY].get("osc5377").is_none(), "an old-path session never had OSC 5377: no block, its counters start fresh");
    }

    #[test]
    fn it_maps_once() {
        let once = for_adoption(&old_meta()).expect("mapped");
        assert_eq!(for_adoption(&once), None, "a session with kessel-term's object is left alone");
        let mut changed = once.clone();
        changed["label"] = json!("renamed by an old daemon");
        assert_eq!(for_adoption(&changed), None, "kessel-term's own object wins over the old keys from then on");
    }

    #[test]
    fn each_label_source_word() {
        for (old, new) in [
            (json!("Locked"), "locked"),
            (json!("Seed"), "seed"),
            (json!("Pty"), "pty"),
            (json!("locked"), "pty"),
            (json!(3), "pty"),
            (Value::Null, "pty"),
        ] {
            assert_eq!(label_source_word(Some(&old)), new, "{old}");
        }
        assert_eq!(label_source_word(None), "pty");
    }

    #[test]
    fn a_pin_the_old_path_would_not_restore_is_none() {
        for bad in [
            Value::Null,
            json!({"cols": 0, "rows": 40}),
            json!({"cols": 120}),
            json!({"cols": 70000, "rows": 40}),
            json!({"cols": "120", "rows": 40}),
            json!([120, 40]),
        ] {
            let mut m = old_meta();
            m["pin"] = bad.clone();
            assert_eq!(for_adoption(&m).expect("mapped")[KEY]["pin"], Value::Null, "{bad}");
        }
        let mut m = old_meta();
        m["pin"] = json!({"cols": 80, "rows": 24});
        assert_eq!(for_adoption(&m).expect("mapped")[KEY]["pin"], json!({"cols": 80, "rows": 24, "set_by": null}), "no set_by");
    }

    #[test]
    fn a_bare_meta_maps_to_the_defaults() {
        let new = for_adoption(&json!({"session_id": "s"})).expect("mapped");
        assert_eq!(new[KEY], json!({"label": "", "label_source": "pty", "pin": null}));
        let mut garbage = old_meta();
        garbage[KEY] = json!("not an object");
        assert!(for_adoption(&garbage).expect("a non-object is mapped over")[KEY].is_object());
        assert_eq!(for_adoption(&json!("not an object")), None);
        assert_eq!(for_adoption(&Value::Null), None);
    }
}

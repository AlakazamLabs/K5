//! A settings file with a field of the wrong type costs that field alone:
//! every other one is read as it stands. For `settings.json`'s two readers,
//! `k2_core::app_settings` and [`crate::app_settings_view`].

use serde_json::{Map, Value};

/// `defaults` with every field of `obj` that `reads` takes, and where the
/// others are. Those have their default. `reads`: can the whole be read?
pub fn field_by_field(defaults: Value, obj: &Map<String, Value>, reads: &dyn Fn(&Value) -> bool) -> (Value, Vec<Vec<String>>) {
    let mut out = defaults;
    let mut bad = Vec::new();
    for (k, v) in obj {
        put(&mut out, &mut vec![k.clone()], v, reads, &mut bad);
    }
    (out, bad)
}

fn put(out: &mut Value, at: &mut Vec<String>, v: &Value, reads: &dyn Fn(&Value) -> bool, bad: &mut Vec<Vec<String>>) {
    let with = |v: &Value| {
        let mut c = out.clone();
        set(&mut c, at, v);
        Some(c).filter(|c| reads(c))
    };
    if let Some(c) = with(v) {
        *out = c;
        return;
    }
    // Part of it can only be right where fields belong: an object put where a
    // plain value goes is wrong as a whole.
    let holds_fields = match find(out, at) {
        Some(Value::Object(_)) => true,
        None | Some(Value::Null) => with(&Value::Object(Map::new())).is_some(),
        Some(_) => false,
    };
    match v.as_object() {
        Some(fields) if holds_fields && !fields.is_empty() => {
            for (k, v) in fields {
                at.push(k.clone());
                put(out, at, v, reads, bad);
                at.pop();
            }
        }
        _ => bad.push(at.clone()),
    }
}

/// The value at `at`.
pub fn find<'a>(v: &'a Value, at: &[String]) -> Option<&'a Value> {
    at.iter().try_fold(v, |v, k| v.get(k))
}

/// Put `v` at `at`, the fields of an object into the one there.
pub fn set(out: &mut Value, at: &[String], v: &Value) {
    let mut here = out;
    for k in at {
        if !here.is_object() {
            *here = Value::Object(Map::new());
        }
        let Some(map) = here.as_object_mut() else { return };
        here = map.entry(k.clone()).or_insert(Value::Null);
    }
    merge(here, v);
}

fn merge(here: &mut Value, v: &Value) {
    match (here.as_object_mut(), v.as_object()) {
        (Some(into), Some(from)) => {
            for (k, v) in from {
                merge(into.entry(k.clone()).or_insert(Value::Null), v);
            }
        }
        _ => *here = v.clone(),
    }
}

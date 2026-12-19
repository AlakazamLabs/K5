//! A refused request as the card rules (`permission::generic`) read it: the
//! whole request. A one-off card (`request.once`) shows exactly what it runs.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use serde::de::{DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};

use super::generic::is_stamp_key;
use super::walls::Refused;
use crate::own_workspace_routes::{is_claim_key, Own, WORKSPACE_KEYS};

/// The request as it was sent, beside its merged parameters and parsed body.
#[derive(Debug, Clone, Default)]
pub(crate) struct Said {
    /// Its parameters, in order.
    pub pairs: Vec<(String, String)>,
    /// Values of its JSON body that the parsed body doesn't hold.
    pub repeats: Vec<(String, Value)>,
    /// It has a body nobody read.
    pub unread: bool,
}

impl Said {
    /// Read from a request's raw query and body.
    pub(crate) fn read(query: &str, body: &[u8]) -> Said {
        let mut said = Said::of_body(body);
        let mut pairs = pairs_of(query);
        pairs.append(&mut said.pairs);
        said.pairs = pairs;
        said
    }

    /// Read from a raw body alone.
    pub(crate) fn of_body(body: &[u8]) -> Said {
        let Ok(text) = std::str::from_utf8(body) else { return Said::default() };
        let text = text.trim();
        match text.as_bytes().first() {
            None | Some(b'[') => Said::default(),
            Some(b'{') => Said { repeats: repeats_of(text), ..Said::default() },
            Some(_) => Said { pairs: pairs_of(text), ..Said::default() },
        }
    }
}

/// A query or form as its pairs, decoded as the request's parameters are.
fn pairs_of(query: &str) -> Vec<(String, String)> {
    query.split('&').flat_map(|pair| crate::routes::http::parse_params("/x", pair)).collect()
}

/// [`Said::repeats`] of a JSON text; none when it doesn't parse.
fn repeats_of(text: &str) -> Vec<(String, Value)> {
    struct Walk<'a>(&'a mut Vec<(String, Value)>);
    impl<'de> DeserializeSeed<'de> for Walk<'_> {
        type Value = Value;
        fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Value, D::Error> {
            d.deserialize_any(self)
        }
    }
    impl<'de> Visitor<'de> for Walk<'_> {
        type Value = Value;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("JSON")
        }
        fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
            Ok(v.into())
        }
        fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
            Ok(v.into())
        }
        fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
            Ok(v.into())
        }
        fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
            Ok(v.into())
        }
        fn visit_str<E>(self, v: &str) -> Result<Value, E> {
            Ok(v.into())
        }
        fn visit_unit<E>(self) -> Result<Value, E> {
            Ok(Value::Null)
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
            let mut out = Vec::new();
            while let Some(v) = seq.next_element_seed(Walk(&mut *self.0))? {
                out.push(v);
            }
            Ok(Value::Array(out))
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
            let mut out = Map::new();
            while let Some(k) = map.next_key::<String>()? {
                let v = map.next_value_seed(Walk(&mut *self.0))?;
                if let Some(before) = out.insert(k.clone(), v) {
                    if out.get(&k) != Some(&before) {
                        self.0.push((k, before));
                    }
                }
            }
            Ok(Value::Object(out))
        }
    }
    let mut repeats = Vec::new();
    let mut d = serde_json::Deserializer::from_str(text);
    match Walk(&mut repeats).deserialize(&mut d) {
        Ok(_) => repeats,
        Err(_) => Vec::new(),
    }
}

/// A scalar as the text a query would give it.
fn text_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.trim().to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// The scalars of `v`, as text.
fn scalars(v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::Array(a) => a.iter().for_each(|x| scalars(x, out)),
        v => out.extend(text_of(v)),
    }
}

/// Calls `f` on the values of `key` in `v`.
fn each_under<'a>(v: &'a Value, key: &str, f: &mut dyn FnMut(&'a Value)) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                if k == key {
                    f(x);
                }
                each_under(x, key, f);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| each_under(x, key, f)),
        _ => {}
    }
}

/// What the request gives `key`, as text.
pub(crate) fn values(req: &Refused<'_>, said: Option<&Said>, key: &str) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = req.params.get(key).map(|v| v.trim().to_string()).into_iter().collect();
    if let Some(body) = req.body {
        each_under(body, key, &mut |v| scalars(v, &mut out));
    }
    if let Some(said) = said {
        out.extend(said.pairs.iter().filter(|(k, _)| k == key).map(|(_, v)| v.trim().to_string()));
        said.repeats.iter().filter(|(k, _)| k == key).for_each(|(_, v)| scalars(v, &mut out));
        said.repeats.iter().for_each(|(_, v)| each_under(v, key, &mut |x| scalars(x, &mut out)));
    }
    out
}

/// Every text the request gives, under any key; a list sent as one text is
/// each of its texts.
pub(crate) fn texts(req: &Refused<'_>, said: Option<&Said>) -> BTreeSet<String> {
    fn each(v: &Value, out: &mut BTreeSet<String>) {
        match v {
            Value::String(s) => add(s, out),
            Value::Array(a) => a.iter().for_each(|x| each(x, out)),
            Value::Object(m) => m.values().for_each(|x| each(x, out)),
            _ => {}
        }
    }
    fn add(s: &str, out: &mut BTreeSet<String>) {
        let s = s.trim();
        match s.starts_with('[').then(|| serde_json::from_str::<Vec<String>>(s)) {
            Some(Ok(list)) => out.extend(list.iter().map(|x| x.trim().to_string())),
            _ => {
                out.insert(s.to_string());
            }
        }
    }
    let mut out = BTreeSet::new();
    // What the request named before the server's stamp counts too.
    let sent = |k: &str| !is_stamp_key(k) || is_claim_key(k);
    req.params.iter().filter(|(k, _)| sent(k)).for_each(|(_, v)| add(v, &mut out));
    req.body.into_iter().for_each(|b| each(b, &mut out));
    if let Some(said) = said {
        said.pairs.iter().filter(|(k, _)| sent(k)).for_each(|(_, v)| add(v, &mut out));
        said.repeats.iter().for_each(|(_, v)| each(v, &mut out));
    }
    out
}

/// Does the request give `key`?
pub(crate) fn gives(req: &Refused<'_>, said: Option<&Said>, key: &str) -> bool {
    let mut found = req.params.contains_key(key);
    if let Some(body) = req.body {
        each_under(body, key, &mut |_| found = true);
    }
    if let Some(said) = said {
        found |= said.pairs.iter().any(|(k, _)| k == key) || said.repeats.iter().any(|(k, _)| k == key);
        said.repeats.iter().for_each(|(_, v)| each_under(v, key, &mut |_| found = true));
    }
    found
}

/// What a workspace value stands for beside another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stands {
    /// No choice of the request's: the asker's own workspace, which the CLI
    /// puts on every request.
    Own,
    /// A folder no workspace has: it names none.
    Folder,
    Name,
}

fn stands_for(v: &str, own: Option<&Own>) -> Stands {
    if v.is_empty() || own.is_some_and(|o| o.named_by(v)) {
        Stands::Own
    } else if Path::new(v).is_absolute() && super::routes::workspace_id_of(v).is_none() {
        Stands::Folder
    } else {
        Stands::Name
    }
}

/// A key the request gives no single value for: a card couldn't show what it
/// runs.
pub(crate) fn disagreement(req: &Refused<'_>, said: Option<&Said>) -> Option<String> {
    let mut given: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    let mut add = |k, v: String| {
        if !is_stamp_key(k) && !is_claim_key(k) {
            given.entry(k).or_default().insert(v);
        }
    };
    // The server's own marks in the merged parameters aren't the request's.
    match said {
        Some(said) => said.pairs.iter().for_each(|(k, v)| add(k.as_str(), v.trim().to_string())),
        None => req.params.iter().for_each(|(k, v)| add(k.as_str(), v.trim().to_string())),
    }
    if let Some(Value::Object(body)) = req.body {
        body.iter().for_each(|(k, v)| add(k.as_str(), text_of(v).unwrap_or_else(|| v.to_string())));
    }
    let own = std::cell::OnceCell::new();
    let own = || own.get_or_init(|| own_of(req.workspace_id)).as_ref();
    let stands = |k: &str, v: &str| if WORKSPACE_KEYS.contains(&k) { stands_for(v, own()) } else { Stands::Name };
    let two = |k: &str, vs: &BTreeSet<String>| {
        let count = |s: Stands| vs.iter().filter(|v| stands(k, v) == s).count();
        vs.len() > 1 && (count(Stands::Name) > 1 || count(Stands::Folder) > 1)
    };
    if let Some((k, _)) = given.iter().find(|(k, vs)| two(k, vs)) {
        return Some((*k).to_string());
    }
    let repeated = said?.repeats.iter().find(|(k, v)| stands(k, &text_of(v).unwrap_or_else(|| v.to_string())) != Stands::Own)?;
    Some(repeated.0.clone())
}

fn own_of(workspace_id: &str) -> Option<Own> {
    let path = crate::workspace_msg::resolve_workspace(workspace_id)?;
    let handle = k2_core::workspace_session_handles::workspace_address_name_shared(workspace_id).unwrap_or_default();
    Some(Own { id: workspace_id.to_string(), path, handle })
}

/// The line for a request with no single value for `key`.
pub(crate) fn disagreement_reason(key: &str) -> String {
    let plain = key.len() <= 40 && key.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
    let named = if plain { key } else { "one of its keys" };
    format!("This request gives {named} more than one value, and a card runs exactly one: send it again with one value.")
}

/// The merged parameters of a request kept for a card, as a map.
pub(crate) fn params_of(query: &BTreeMap<String, String>) -> HashMap<String, String> {
    query.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
}

#[cfg(test)]
#[path = "said_tests.rs"]
pub(in crate::permission) mod tests;

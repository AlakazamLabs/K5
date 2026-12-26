//! A request's body never says who asks: the merges themselves, and that
//! every place that turns a body into params is known here.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use super::http::{merge_json_object_params, params_with_form_body};
use crate::caller_workspace::{CELL_SESSION_KEY, CLIENT_PROJECT_KEY, PRINCIPAL_BOUND_KEY};
use crate::workspace_sessions_routes::CALLER_KIND_KEY;

const KEYS: [&str; 5] = ["token", PRINCIPAL_BOUND_KEY, CELL_SESSION_KEY, CLIENT_PROJECT_KEY, CALLER_KIND_KEY];

/// The credential and the keys only the server writes: from the query the
/// token alone, from a body none; everything else as sent, the body over
/// the query.
#[test]
fn a_body_sets_no_key_about_who_asks() {
    let form = KEYS.iter().map(|k| format!("{k}=theirs")).chain(["project=B".into(), "text=hi".into()]).collect::<Vec<_>>().join("&");
    let query = KEYS.iter().map(|k| format!("{k}=q")).chain(["project=A".into(), "only=q".into()]).collect::<Vec<_>>().join("&");
    let got = params_with_form_body("/cli/x", &query, form.as_bytes());
    let want: HashMap<String, String> = [("token", "q"), ("project", "B"), ("text", "hi"), ("only", "q")].map(|(k, v)| (k.into(), v.into())).into();
    assert_eq!(got, want, "a form body");

    let json = serde_json::json!({ "token": "theirs", PRINCIPAL_BOUND_KEY: 1, CELL_SESSION_KEY: "theirs", CLIENT_PROJECT_KEY: "theirs", CALLER_KIND_KEY: "theirs", "text": "hi" }).to_string();
    let only: HashMap<String, String> = [("text".to_string(), "hi".to_string())].into();
    let mut params = HashMap::new();
    merge_json_object_params(&mut params, json.as_bytes());
    assert_eq!(params, only, "a JSON body");
    let mut params = HashMap::new();
    crate::heartbeat_app_routes::fold_json_body(&mut params, json.as_bytes());
    assert_eq!(params, only, "a heartbeat's JSON body");
}

/// Every file of this crate that reads a form body or writes a request's
/// keys into its params, how often, and why no body names the asker there.
/// A new one fails here: use `http::params_with_form_body`, or ask
/// `http::body_may_set`, and name it.
#[test]
fn every_merge_of_a_body_is_known() {
    const NEEDLES: [&str; 4] = ["parse_form_body(", "form_body_without_bound_passport(", "params.insert(k,", "params.insert(k.clone(),"];
    const KNOWN: &[(&str, usize, &str)] = &[
        ("agent_activity.rs", 1, "reads names for the record, answers nothing"),
        ("agent_allow.rs", 1, "drops the token, then strips the server's keys"),
        ("agent_isolation.rs", 2, "form_body_without_bound_passport itself"),
        ("browser_routes.rs", 1, "takes `url` alone"),
        ("cell_server.rs", 2, "asks body_may_set"),
        ("dns/routes.rs", 1, "has its own list of identity keys"),
        ("domains/routes.rs", 1, "has its own list of identity keys"),
        ("fs_scope.rs", 1, "reads the folders a body names, for the files gate"),
        ("heartbeat_app_routes.rs", 1, "asks body_may_set"),
        ("model_test.rs", 1, "takes `addr` and `text` alone, for a test's own session"),
        ("overlay_routes/body.rs", 5, "asks body_may_set"),
        ("overlay_routes/system_notice.rs", 1, "looks whether a key is there"),
        ("passport_routes.rs", 1, "drops the token, then strips the server's keys"),
        ("routes/body_params.rs", 2, "params_with_form_body itself, asking body_may_set"),
        ("routes/dispatcher.rs", 5, "/cli/respond and /cli/session/complete take their credential from the body; /cli/hooks/install reads `remove` alone"),
        ("routes/http.rs", 3, "the merges themselves, each asking body_may_set"),
        ("routes/pass_gate.rs", 1, "notes the request for its answer"),
        ("site_gate/mod.rs", 1, "a published site's own PIN form"),
        ("usage_routes.rs", 1, "takes `tool` and the account alone"),
    ];
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found: BTreeMap<String, usize> = BTreeMap::new();
    let mut stack = vec![src.clone()];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let (p, name) = (e.path(), e.file_name().to_string_lossy().into_owned());
            if p.is_dir() {
                if name != "tests" {
                    stack.push(p);
                }
                continue;
            }
            if !name.ends_with(".rs") || name.ends_with("_tests.rs") || name == "tests.rs" {
                continue;
            }
            let text = std::fs::read_to_string(&p).unwrap();
            // Without its tests, but with whatever stands after them.
            let prod = match text.split_once("\n#[cfg(test)]\nmod tests {") {
                Some((before, rest)) => format!("{before}{}", rest.split_once("\n}\n").map_or("", |(_, after)| after)),
                None => text,
            };
            let n = prod.lines().filter(|l| !l.trim_start().starts_with("//") && NEEDLES.iter().any(|x| l.contains(x))).count();
            if n > 0 {
                found.insert(p.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/"), n);
            }
        }
    }
    let known: BTreeMap<String, usize> = KNOWN.iter().map(|(f, n, _)| (f.to_string(), *n)).collect();
    assert_eq!(found, known, "a body is turned into params somewhere new");
    // The two routes that take a credential from the body, and no third.
    let dispatcher = std::fs::read_to_string(src.join("routes/dispatcher.rs")).unwrap();
    assert_eq!(dispatcher.matches("form_body_without_bound_passport(").count(), 2);
}

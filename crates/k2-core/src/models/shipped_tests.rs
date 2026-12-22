use super::super::{local::Model, profile::parse};
use super::*;

fn server(kind: Kind) -> Server {
    Server { kind, url: "http://127.0.0.1:11434".into(), version: None, models: Vec::new(), memory: None }
}

fn llm(context: Option<u64>) -> Model {
    Model { name: "qwen3:8b".into(), tools: Some(true), context, context_max: Some(262_144), size: None }
}

/// Every file is a profile this K2 reads whole, for each kind of server it
/// says it can use, and an agent's takes messages.
#[test]
fn every_shipped_profile_is_a_good_one() {
    assert_eq!(all().iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["qwen-code", "opencode", "goose", "crush", "aider"]);
    for s in all() {
        assert!(!s.licence.is_empty() && !s.install.is_empty() && !s.find.is_empty(), "{}", s.id);
        let mut files = vec![s.file("mine")];
        if s.takes_local() {
            for kind in super::super::local::KINDS {
                files.push(s.local("mine", &server(kind), &llm(Some(4096)), 16_384).unwrap_or_else(|| panic!("{} with {kind:?}", s.id)));
            }
        }
        for f in files {
            let c = parse(&f.to_string()).unwrap_or_else(|p| panic!("{}: {p:?}", s.id));
            assert!(c.newer.is_empty(), "{}: {:?}", s.id, c.newer);
            assert_eq!(c.profile.id, "mine");
            assert_eq!(c.profile.message.is_some(), s.agent, "{}: only an agent is written to", s.id);
            assert!(s.agent || s.note.is_some(), "{}: say why it is a terminal only", s.id);
        }
    }
}

/// The settings that make a program approve its own tool calls, from its
/// environment: why, when `key=value` is one. A program that runs this way
/// only gets it from the skip-approvals power (its `skipApprovals` flags),
/// never from a shipped profile's environment.
fn approves_by_itself(key: &str, value: &str) -> Option<&'static str> {
    match key {
        // Goose's own default is `auto` too: only `approve` (or
        // `smart_approve`) asks.
        "GOOSE_MODE" if !matches!(value, "approve" | "smart_approve") => Some("goose approves every tool call"),
        "AIDER_YES" | "AIDER_YES_ALWAYS" => Some("aider says yes to every question"),
        "OPENCODE_PERMISSION" => Some("opencode's permissions are set from outside"),
        "OPENCODE_CONFIG_CONTENT" if serde_json::from_str::<Value>(value).is_ok_and(|c| c.get("permission").is_some()) => {
            Some("opencode's permissions are set in its config")
        }
        _ => None,
    }
}

/// No shipped profile lets its program approve its own tool calls, as
/// launched or pointed at any kind of local server: nothing in its
/// environment says so. Goose, whose own default approves everything, is
/// told to ask.
#[test]
fn no_shipped_profile_approves_tool_calls_by_itself() {
    for s in all() {
        let mut files = vec![("as shipped".to_string(), s.file("mine"))];
        if s.takes_local() {
            for kind in super::super::local::KINDS {
                files.push((format!("{kind:?}"), s.local("mine", &server(kind), &llm(Some(4096)), 16_384).expect("local")));
            }
        }
        for (how, f) in files {
            let p = parse(&f.to_string()).unwrap_or_else(|e| panic!("{} {how}: {e:?}", s.id)).profile;
            for (k, v) in &p.launch.env {
                assert_eq!(approves_by_itself(k, v), None, "{} {how}: {k}={v}", s.id);
            }
            if s.id == "goose" {
                assert_eq!(p.launch.env.get("GOOSE_MODE").map(String::as_str), Some("approve"), "{how}: goose is told to ask");
            }
        }
    }
    // The rule itself.
    assert!(approves_by_itself("GOOSE_MODE", "auto").is_some());
    assert!(approves_by_itself("GOOSE_MODE", "approve").is_none());
    assert!(approves_by_itself("OPENCODE_CONFIG_CONTENT", r#"{"permission":{"edit":"allow"}}"#).is_some());
    assert!(approves_by_itself("OPENCODE_CONFIG_CONTENT", r#"{"provider":{}}"#).is_none());
}

#[test]
fn a_local_llm_is_in_the_command_and_needs_no_key() {
    let p = |s: &str, kind| parse(&find(s).expect(s).local("q", &server(kind), &llm(Some(4096)), 16_384).expect("local").to_string()).expect("good").profile;
    let q = p("Qwen Code", Kind::Ollama);
    assert_eq!(q.name, "Qwen Code (qwen3:8b)");
    assert_eq!(q.launch.args, ["--auth-type", "openai", "--openai-base-url", "http://127.0.0.1:11434/v1", "--openai-api-key", "local", "--model", "qwen3:8b"]);
    assert_eq!((q.sign_in, q.launch.needs_secrets.len()), (None, 0));
    let o = p("opencode", Kind::Vllm);
    let config: Value = serde_json::from_str(&o.launch.env["OPENCODE_CONFIG_CONTENT"]).expect("its config, as text");
    assert_eq!(config["provider"]["local"]["models"]["qwen3:8b"]["name"], "qwen3:8b");
    assert_eq!(config["provider"]["local"]["options"]["baseURL"], "http://127.0.0.1:11434/v1");
    let (g, h) = (p("goose", Kind::Ollama), p("goose", Kind::LmStudio));
    assert_eq!(g.launch.env["OLLAMA_HOST"], "http://127.0.0.1:11434");
    assert_eq!((h.launch.env["OPENAI_API_KEY"].as_str(), h.launch.env["GOOSE_MODE"].as_str()), ("local", "approve"));
    assert!(find("crush").expect("crush").local("c", &server(Kind::Ollama), &llm(None), 16_384).is_none());
    assert!(find("no-such-thing").is_none());
}

/// Ollama gives an LLM 4096 tokens unless it is asked for more: Goose asks,
/// the others can't, and nothing is made up where a server doesn't say.
#[test]
fn goose_asks_ollama_for_the_room_it_needs() {
    let g = find("goose").expect("goose");
    let env = |kind, context| parse(&g.local("g", &server(kind), &llm(context), 16_384).expect("local").to_string()).expect("good").profile.launch.env;
    assert!(g.raises_context(Kind::Ollama) && !g.raises_context(Kind::Vllm) && !find("qwen").expect("qwen").raises_context(Kind::Ollama));
    assert_eq!(env(Kind::Ollama, Some(4096))["GOOSE_INPUT_LIMIT"], "32768");
    assert_eq!(env(Kind::Ollama, Some(65536))["GOOSE_INPUT_LIMIT"], "65536", "never less than it has");
    let v = env(Kind::Vllm, Some(40960));
    assert_eq!((v.get("GOOSE_INPUT_LIMIT"), v["GOOSE_CONTEXT_LIMIT"].as_str()), (None, "40960"));
    assert_eq!(env(Kind::Other, None).get("GOOSE_CONTEXT_LIMIT"), None);
}

/// Qwen Code refuses to start with a flag it doesn't know, so it is only
/// given one from the version on that needs it.
#[test]
fn a_flag_goes_only_to_versions_that_know_it() {
    let s = find("qwen-code").expect("qwen-code").since(Kind::Ollama).expect("since");
    let [flag, tools] = s.args.as_slice() else { panic!("{:?}", s.args) };
    let tools: Vec<&str> = tools.split(',').collect();
    assert!(flag == "--exclude-tools" && tools.starts_with(&["tool_search", "tool_call"]), "{:?}", s.args);
    for kept in ["run_shell_command", "read_file", "write_file", "edit", "glob", "grep_search", "web_fetch", "skill", "read_mcp_resource"] {
        assert!(!tools.contains(&kept), "{kept} is what people expect of it");
    }
    for (have, want) in [("0.25.0", Some(true)), ("0.30.6", Some(true)), ("1.0", Some(true)), ("v0.25.1-nightly.3", Some(true)), ("0.24.9", Some(false)), ("0.3.0", Some(false)), ("", None), ("latest", None)] {
        assert_eq!(at_least(have, &s.version), want, "{have}");
    }
    assert!(find("goose").expect("goose").since(Kind::Ollama).is_none());
    let file = find("qwen-code").expect("qwen-code").local("q", &server(Kind::Ollama), &llm(Some(32768)), 16_384).expect("local");
    assert!(!file.to_string().contains("exclude-tools"), "never without knowing the version");
}

/// What each program needs was measured, not assumed.
#[test]
fn every_agent_for_a_local_llm_has_a_measured_size() {
    for s in all().into_iter().filter(|s| s.agent && s.takes_local()) {
        assert!((3_000..30_000).contains(&s.own_tokens()) && s.own_tokens() != local::USUAL_OWN, "{}: {}", s.id, s.own_tokens());
    }
}

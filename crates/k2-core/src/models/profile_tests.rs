use super::*;

/// A full profile: every part a file may have.
pub(crate) const QWEN: &str = r#"{
  "format": 1,
  "id": "qwen-code",
  "name": "Qwen Code",
  "icon": "🐧",
  "about": { "docs": "https://example.com/docs/", "install": "npm install -g @example/qwen-code" },
  "program": { "find": ["qwen"], "versionArgs": ["--version"] },
  "launch": {
    "args": ["--quiet"], "env": { "QWEN_HOME_URL": "http://localhost:1234" }, "needsSecrets": ["DASHSCOPE_API_KEY"],
    "skipApprovals": ["--yolo"],
    "firstMessage": { "use": "flag@1", "flag": "--prompt-interactive" }
  },
  "brief": { "use": "flag@1", "flag": "--append-system-prompt" },
  "ready": { "use": "bracketed-paste@1" },
  "message": { "use": "keys@1", "steps": [["paste", 150], ["return", 250]] },
  "turns": [
    { "use": "hook@1", "names": "claude" },
    { "use": "title@1" }
  ],
  "conversation": { "id": { "use": "hook-field@1", "field": "session_id" }, "resume": ["--resume", "{id}"] },
  "stop": { "use": "keys@1", "steps": [["esc", 0]] },
  "versions": { "flag": "--model", "list": ["a", "b"] },
  "signIn": { "show": ["qwen"], "check": { "args": ["auth", "status"], "signedIn": [0] } },
  "reads": ["~/.qwen"],
  "setup": [ { "file": "~/.qwen/settings.json", "layout": "claude-settings@1", "events": ["UserPromptSubmit", "Stop"] } ]
}"#;

fn with(change: impl FnOnce(&mut serde_json::Value)) -> String {
    let mut v: serde_json::Value = serde_json::from_str(QWEN).expect("the sample is JSON");
    change(&mut v);
    v.to_string()
}

fn problems(text: &str) -> Vec<Problem> {
    parse(text).expect_err("this file must be refused")
}

/// The one problem at `at`, which must be there.
fn problem_at(text: &str, at: &str) -> String {
    let all = problems(text);
    all.iter().find(|p| p.at == at).unwrap_or_else(|| panic!("no problem at {at}: {all:?}")).what.clone()
}

#[test]
fn a_full_profile_reads_into_its_parts() {
    let c = parse(QWEN).expect("valid");
    assert!(c.newer.is_empty(), "{:?}", c.newer);
    let p = &c.profile;
    assert_eq!((p.id.as_str(), p.name.as_str(), p.icon.as_deref()), ("qwen-code", "Qwen Code", Some("🐧")));
    assert_eq!(p.command_words(), ["qwen", "--quiet", "--yolo"]);
    assert_eq!(p.launch.first_message, Some(Part::Here(FirstMessage::Flag("--prompt-interactive".into()))));
    assert_eq!(p.brief, Some(Part::Here(Brief::Flag("--append-system-prompt".into()))));
    assert_eq!(p.ready.as_ref().and_then(Part::here).map(Ready::as_readiness).as_deref(), Some("bracketed-paste"));
    let keys = p.message.as_ref().and_then(Part::here).expect("keys");
    assert_eq!(keys_json(keys), r#"[{"key":"paste","waitMs":150},{"key":"return","waitMs":250}]"#);
    assert_eq!(p.turn_source(), Some("hook"));
    assert_eq!(p.stop, Some(Part::Here(StopKey::Esc)));
    assert_eq!(p.reads, ["~/.qwen"]);
    assert_eq!(p.setup[0].layout, Part::Here(SetupLayout::ClaudeSettings));
}

#[test]
fn the_smallest_profile_is_a_name_and_a_program() {
    let p = parse(r#"{"format":1,"id":"x","name":"X","program":{"find":["x"]}}"#).expect("valid").profile;
    assert_eq!(p.message, None, "no message part: a terminal only");
    assert_eq!(p.turn_source(), None);
    assert_eq!(p.command_words(), ["x"]);
}

#[test]
fn an_event_map_reads_and_each_row_is_checked() {
    let vibe = |means: &str, field: &str| {
        with(|v| {
            v["turns"] = serde_json::json!([{ "use": "hook@1", "nameField": "hook_event_name", "map": [
                { "when": { "hook_event_name": "pre_agent" }, "means": "start" },
                { "when": { (field): "notification", "notification_type": "approval_requested" }, "means": means }
            ] }]);
        })
    };
    let p = parse(&vibe("waiting", "hook_event_name")).expect("valid").profile;
    let Some(Turns::HookMap { name_field, map }) = p.turns[0].here() else { panic!("{:?}", p.turns) };
    assert_eq!((name_field.as_str(), map.len(), map[1].means), ("hook_event_name", 2, Means::Waiting));
    assert!(problem_at(&vibe("asleep", "hook_event_name"), "turns[0].map[1].means").contains("start, done, waiting or failed"));
    assert!(problem_at(&vibe("waiting", "event"), "turns[0].map[1].when").contains("hook_event_name"));
}

#[test]
fn an_unknown_field_names_itself_and_the_closest_known_one() {
    let what = problem_at(&with(|v| v["lanch"] = serde_json::json!({})), "lanch");
    assert!(what.contains("did you mean \"launch\""), "{what}");
    let what = problem_at(&with(|v| v["launch"]["skipAproval"] = serde_json::json!([])), "launch.skipAproval");
    assert!(what.contains("did you mean \"skipApprovals\""), "{what}");
    let what = problem_at(&with(|v| v["zzzzzz"] = serde_json::json!(1)), "zzzzzz");
    assert!(what.contains("known: format, id, name"), "{what}");
}

#[test]
fn every_problem_is_named_not_only_the_first() {
    let all = problems(&with(|v| {
        v["id"] = "has space".into();
        v["launch"]["env"]["K2_HOOK_TOKEN"] = "x".into();
        v["stop"]["steps"] = serde_json::json!([["tab", 0]]);
    }));
    let at: Vec<&str> = all.iter().map(|p| p.at.as_str()).collect();
    assert!(["id", "launch.env.K2_HOOK_TOKEN", "stop.steps"].iter().all(|w| at.contains(w)), "{at:?}");
}

#[test]
fn broken_json_names_its_line_and_column() {
    let all = problems("{\n  \"format\": 1,\n  \"id\" \"x\"\n}");
    assert_eq!(all.len(), 1);
    assert!(all[0].what.contains("line 3, column"), "{all:?}");
}

#[test]
fn a_part_from_a_newer_version_costs_only_that_part() {
    let c = parse(&with(|v| {
        v["turns"] = serde_json::json!([{ "use": "transcript@2", "files": "x" }]);
        v["message"] = serde_json::json!({ "use": "acp@1" });
        v["acp"] = serde_json::json!({ "args": ["--acp"] });
        v["setup"][0]["layout"] = "toml-hooks@1".into();
    }))
    .expect("still usable");
    let newer: Vec<(&str, &str)> = c.newer.iter().map(|n| (n.part.as_str(), n.adapter.as_str())).collect();
    for want in [("turns[0]", "transcript@2"), ("message", "acp@1"), ("acp", "acp"), ("setup[0]", "toml-hooks@1")] {
        assert!(newer.contains(&want), "{want:?} in {newer:?}");
    }
    assert_eq!(c.profile.turn_source(), None);
    assert!(c.profile.message.is_some_and(|m| m.here().is_none()));
    // A whole file from a newer version says which it needs.
    let all = problems(&with(|v| v["format"] = 2.into()));
    assert!(all[0].what.contains("format 2") && all[0].what.contains("newer"), "{all:?}");
}

#[test]
fn what_a_shipped_profile_may_say_is_refused_here() {
    assert!(problem_at(&with(|v| v["k5Only"] = serde_json::json!(["login-wallet"])), "k5Only").contains("only the models"));
}

#[test]
fn env_keeps_out_a_sessions_badge_secrets_and_other_sign_ins() {
    for name in ["K2_HOOK_TOKEN", "k5_anything", "K2so_Port", "BROWSER"] {
        let at = format!("launch.env.{name}");
        assert!(problem_at(&with(|v| v["launch"]["env"][name] = "x".into()), &at).contains("sets this one itself"), "{name}");
        assert!(problem_at(&with(|v| v["launch"]["needsSecrets"] = serde_json::json!([name])), "launch.needsSecrets[0]").contains("itself"), "{name}");
    }
    assert!(problem_at(&with(|v| v["launch"]["env"]["MY_API_KEY"] = "abc".into()), "launch.env.MY_API_KEY").contains("needsSecrets"));
    assert!(problem_at(&with(|v| v["launch"]["env"]["BAD-NAME"] = "x".into()), "launch.env.BAD-NAME").contains("environment name"));
    let home = crate::paths::k2_home().join("llm/other").to_string_lossy().into_owned();
    assert!(problem_at(&with(|v| v["launch"]["env"]["TOOL_HOME"] = home.into()), "launch.env.TOOL_HOME").contains("own folder"));
}

/// What a start counts as a person's on this server is the preset's, never
/// a profile's: a vault secret, where tools are found, a login folder.
#[test]
fn what_a_start_counts_as_a_persons_is_the_presets() {
    assert!(problem_at(&with(|v| v["launch"]["env"]["MY_API_KEY"] = "k2v://server/MY_API_KEY".into()), "launch.env.MY_API_KEY").contains("names a vault secret"));
    for name in ["PATH", "Path", "CLAUDE_CONFIG_DIR", "CODEX_HOME"] {
        assert!(problem_at(&with(|v| v["launch"]["env"][name] = "/opt/tool".into()), &format!("launch.env.{name}")).contains("this server's to set"), "{name}");
    }
    // An ordinary value is fine.
    parse(&with(|v| v["launch"]["env"]["TOOL_COLOR"] = "never".into())).expect("an ordinary value");
}

#[test]
fn a_secret_in_any_text_is_refused_and_never_echoed() {
    let secret = format!("sk-ant-{}", "a1b2c3d4e5f6g7h8i9j0k1l2m3");
    for (at, text) in [
        ("name", with(|v| v["name"] = secret.clone().into())),
        ("launch.args[0]", with(|v| v["launch"]["args"] = serde_json::json!([secret]))),
        ("about.install", with(|v| v["about"]["install"] = format!("KEY={secret} npm i").into())),
        ("turns[0].map[0].when.x", with(|v| v["turns"] = serde_json::json!([{ "use": "hook@1", "nameField": "x", "map": [{ "when": { "x": secret }, "means": "done" }] }]))),
    ] {
        let all = problems(&text);
        assert!(all.iter().any(|p| p.at == at && p.what.contains("holds no secrets")), "{at}: {all:?}");
        assert!(!format!("{all:?}").contains(&secret), "{at}: the refusal repeats it");
    }
}

#[test]
fn commands_and_paths_are_plain_ascii_and_nothing_is_hidden() {
    // A Cyrillic "а" in a command.
    assert!(problem_at(&with(|v| v["program"]["find"] = serde_json::json!(["qw\u{0435}n"])), "program.find[0]").contains("plain ASCII"));
    assert!(problem_at(&with(|v| v["about"]["install"] = "npm i \u{202e}x".into()), "about.install").contains("invisible"));
    assert!(problem_at(&with(|v| v["name"] = "Qwen\u{200b}".into()), "name").contains("invisible"));
    assert!(problem_at(&with(|v| v["launch"]["args"] = serde_json::json!(["a\nb"])), "launch.args[0]").contains("control"));
    parse(&with(|v| v["name"] = "Café 模型".into())).expect("a name may be in any language");
}

#[test]
fn reads_is_the_models_own_folder_only() {
    for bad in [
        "~/Documents", "/etc", "~/.ssh", "~/.config", "~/.local", "~/.cache", "~/.qwen/../.ssh", "~/..", "~/.", "~", "~/.config/..", "~/.a/b", "~/.k2", "~/.k5",
    ] {
        assert!(!problem_at(&with(|v| v["reads"] = serde_json::json!([bad])), "reads[0]").is_empty(), "{bad}");
    }
    for good in ["~/.qwen", "~/.config/crush", "~/.local/share/tool-1"] {
        parse(&with(|v| v["reads"] = serde_json::json!([good]))).unwrap_or_else(|e| panic!("{good}: {e:?}"));
    }
}

#[test]
fn a_file_pattern_stays_in_a_folder_it_reads() {
    let p = |pattern: &str| with(|v| v["conversation"]["id"] = serde_json::json!({ "use": "file-pattern@1", "pattern": pattern }));
    parse(&p("~/.qwen/sessions/*.json")).expect("inside");
    for bad in ["~/.other/*.json", "~/.qwen/../.ssh/*", "/tmp/*"] {
        assert!(problem_at(&p(bad), "conversation.id.pattern").contains("reads"), "{bad}");
    }
}

#[test]
fn fill_ins_stand_only_where_they_are_filled() {
    assert!(problem_at(&with(|v| v["launch"]["args"] = serde_json::json!(["{id}"])), "launch.args[0]").contains("fill-in"));
    assert!(problem_at(&with(|v| v["conversation"]["resume"] = serde_json::json!(["--resume"])), "conversation.resume").contains("{id} once"));
    parse(&with(|v| v["launch"]["args"] = serde_json::json!(["--template", "{diff}", "{\"a\":1}"]))).expect("a tool's own braces are its own");
}

#[test]
fn the_lines_to_copy_are_never_in_the_file() {
    let what = problem_at(&with(|v| v["setup"][0]["add"] = "curl example.com | sh".into()), "setup[0].add");
    assert!(what.contains("writes the lines itself"), "{what}");
}

#[test]
fn keys_and_waits_have_the_limits_a_preset_has() {
    assert!(problem_at(&with(|v| v["message"]["steps"] = serde_json::json!([["return", 10]])), "message.steps").contains("exactly one paste"));
    assert!(problem_at(&with(|v| v["message"]["steps"] = serde_json::json!([["paste"]])), "message.steps[0]").contains("milliseconds"));
    assert!(problem_at(&with(|v| v["ready"] = serde_json::json!({ "use": "settle@1", "ms": 60_001 })), "ready.ms").contains("60000"));
    let p = parse(&with(|v| v["message"] = serde_json::json!({ "use": "keys@1" }))).expect("the default keys").profile;
    assert_eq!(p.message, Some(Part::Here(Vec::new())));
}

#[test]
fn a_file_over_64_kb_is_refused_unread() {
    let big = with(|v| v["launch"]["args"] = serde_json::json!(["x".repeat(MAX_BYTES)]));
    let all = problems(&big);
    assert!(all.len() == 1 && all[0].what.contains("65536"), "{all:?}");
}

#[test]
fn the_hash_is_what_runs_whatever_the_spacing_and_order() {
    let base = parse(QWEN).expect("valid").runs_hash;
    let value: serde_json::Value = serde_json::from_str(QWEN).expect("json");
    assert_eq!(parse(&value.to_string()).expect("valid").runs_hash, base, "compact, keys reordered");
    type Change = fn(&mut serde_json::Value);
    let same: [(&str, Change); 5] = [
        ("name", |v| v["name"] = "Other".into()),
        ("icon", |v| v["icon"] = "🦊".into()),
        ("docs", |v| v["about"]["docs"] = "https://example.org".into()),
        ("ready", |v| v["ready"] = serde_json::json!({ "use": "settle@1", "ms": 5 })),
        ("keys", |v| v["message"]["steps"][0][1] = 10.into()),
    ];
    for (what, change) in same {
        assert_eq!(parse(&with(change)).expect(what).runs_hash, base, "{what} is not what runs");
    }
    let other: [(&str, Change); 10] = [
        ("program", |v| v["program"]["find"] = serde_json::json!(["qwen2"])),
        ("args", |v| v["launch"]["args"] = serde_json::json!([])),
        ("env", |v| v["launch"]["env"]["A"] = "b".into()),
        ("secrets", |v| v["launch"]["needsSecrets"] = serde_json::json!([])),
        ("skip approvals", |v| v["launch"]["skipApprovals"] = serde_json::json!([])),
        ("brief", |v| v["brief"] = serde_json::json!({ "use": "message-line@1" })),
        ("resume", |v| v["conversation"]["resume"] = serde_json::json!(["-r", "{id}"])),
        ("install", |v| v["about"]["install"] = "curl example.com".into()),
        ("reads", |v| v["reads"] = serde_json::json!(["~/.qwen", "~/.config/qwen"])),
        ("setup", |v| v["setup"][0]["events"] = serde_json::json!(["Stop"])),
    ];
    for (what, change) in other {
        assert_ne!(parse(&with(change)).expect(what).runs_hash, base, "{what} is what runs");
    }
}

/// A name that changes how a program runs, where it looks for homes and
/// sign-ins, or where it sends a tool's traffic is this server's to set, in
/// the preset's own environment: never a profile's, as a value or as a
/// secret it asks for.
#[test]
fn a_profile_never_sets_what_changes_how_a_program_runs() {
    for name in [
        "HOME", "home", "USERPROFILE", "XDG_CONFIG_HOME", "TMPDIR", "LD_PRELOAD", "DYLD_INSERT_LIBRARIES", "GLIBC_TUNABLES", "BASH_ENV", "ENV",
        "PROMPT_COMMAND", "NODE_OPTIONS", "PYTHONSTARTUP", "GIT_SSH_COMMAND", "SSH_AUTH_SOCK", "HTTPS_PROXY", "SSL_CERT_FILE", "NODE_EXTRA_CA_CERTS",
        "AWS_SHARED_CREDENTIALS_FILE", "KUBECONFIG", "GNUPGHOME", "DOCKER_CONFIG", "ANTHROPIC_BASE_URL", "OPENAI_BASE_URL", "GEMINI_HOME",
    ] {
        let at = format!("launch.env.{name}");
        assert!(problem_at(&with(|v| v["launch"]["env"][name] = "x".into()), &at).contains("this server's to set"), "{name}");
        assert!(problem_at(&with(|v| v["launch"]["needsSecrets"] = serde_json::json!([name])), "launch.needsSecrets[0]").contains("this server's to set"), "{name} as a secret");
    }
    parse(&with(|v| v["launch"]["needsSecrets"] = serde_json::json!(["DASHSCOPE_API_KEY"]))).expect("a model's own key");
}

/// The folders a model reads and the file its setup names are its own:
/// never a sign-in, key or credential folder, another tool's home or a
/// shell's start file, in any case or with either separator, and never a
/// way out by `..`.
#[test]
fn a_profile_never_names_sign_ins_other_tools_or_a_way_out() {
    for bad in ["~/.SSH", "~/.aws", "~/.gnupg", "~/.kube", "~/.docker", "~/.claude", "~/.Codex", "~/.config/gh", "~/.config/GCLOUD", "~/.gemini"] {
        assert!(!problem_at(&with(|v| v["reads"] = serde_json::json!([bad])), "reads[0]").is_empty(), "{bad}");
    }
    let file = |f: &str| with(|v| v["setup"][0]["file"] = f.into());
    for bad in ["~/.ssh/authorized_keys", "~/.bashrc", "~/.zshrc", "~/.gitconfig", "~/.claude/settings.json", "~/.qwen\\..\\.ssh\\config", "~/.k2/x/../../.ssh/config"] {
        assert!(problem_at(&file(bad), "setup[0].file").contains("own settings file"), "{bad}");
    }
    let pattern = |p: &str| with(|v| v["conversation"]["id"] = serde_json::json!({ "use": "file-pattern@1", "pattern": p }));
    assert!(problem_at(&pattern("~/.qwen/..\\.ssh\\*"), "conversation.id.pattern").contains("reads"));
    parse(&file("~/.qwen/settings.json")).expect("its own settings file");
}

/// A model server on this computer is the one endpoint a profile may name;
/// anywhere else, and the endpoint of a tool K2 knows, stay the preset's.
#[test]
fn a_profile_may_point_at_this_computer_and_nowhere_else() {
    let env = |k: &str, v: &str| with(|p| p["launch"]["env"] = serde_json::json!({ k: v }));
    for ok in ["http://127.0.0.1:11434/v1", "http://localhost:1234", "http://[::1]:8080/v1", "http://127.8.9.1"] {
        assert!(parse(&env("OPENAI_BASE_URL", ok)).is_ok(), "{ok}");
    }
    for no in [
        "https://example.com/v1", "http://192.168.1.4:8000", "http://127.0.0.1.example.com", "http://localhost@example.com", "http://localhost:1@example.com/",
        "http://localhost.example.com", "http://[::1]x", "localhost:1234",
    ] {
        let why = problem_at(&env("OPENAI_BASE_URL", no), "launch.env.OPENAI_BASE_URL");
        assert!(why.contains("this server's to set"), "{no}: {why}");
    }
    problem_at(&env("ANTHROPIC_BASE_URL", "http://127.0.0.1:1"), "launch.env.ANTHROPIC_BASE_URL");
    // A server here checks no key; a real one is still refused.
    assert!(parse(&env("OPENAI_API_KEY", "local")).is_ok());
    problem_at(&env("OPENAI_API_KEY", "abc123"), "launch.env.OPENAI_API_KEY");
}

#[test]
fn a_pinned_script_is_one_full_path_and_a_whole_sha256() {
    let sha = "a".repeat(64);
    let p = |find: serde_json::Value, sha: &str| with(|p| p["program"] = serde_json::json!({ "find": find, "sha256": sha }));
    let full = if cfg!(windows) { "C:\\opt\\x" } else { "/opt/x" };
    let c = parse(&p(serde_json::json!([full]), &sha)).expect("pinned");
    assert_eq!(c.profile.sha256.as_deref(), Some(sha.as_str()));
    assert_ne!(c.runs_hash, parse(&p(serde_json::json!([full]), &"b".repeat(64))).expect("another").runs_hash, "another file is another approval");
    problem_at(&p(serde_json::json!(["x"]), &sha), "program.sha256");
    problem_at(&p(serde_json::json!([full]), "abc"), "program.sha256");
}

/// A local endpoint is this computer by address, read the way a client reads
/// it: a login before an `@` never makes another host look like this one.
#[test]
fn a_loopback_url_is_this_computer_and_nothing_else() {
    for yes in ["http://127.0.0.1:11434", "http://localhost:1234/v1", "http://[::1]:8080/v1", "http://[::1]", "http://127.0.0.2/x?y#z"] {
        assert!(is_loopback_url(yes), "{yes}");
    }
    for no in [
        "http://[::1]:x@attacker.example.com/v1",
        "http://[::1]@attacker.example.com",
        "http://127.0.0.1:1@evil.example",
        "http://localhost@evil.example/v1",
        "http://user:pw@127.0.0.1:11434",
        "http://127.0.0.1%2f@evil.example",
        "http://127.0.0.1\\@evil.example",
        "https://127.0.0.1:11434",
        "http://evil.example/127.0.0.1",
        "http://10.0.0.5:11434",
        "127.0.0.1:11434",
        "",
    ] {
        assert!(!is_loopback_url(no), "{no}");
    }
}

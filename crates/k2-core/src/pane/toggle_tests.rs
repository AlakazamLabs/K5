//! The toggle: the pure decision through explicit gates, the server
//! setting's checks, and the workspace override's own reader and writer.

use super::*;

const CLOSED: Gates = Gates { rewrite_built: false, resume_taken: false };
const BUILT: Gates = Gates { rewrite_built: true, resume_taken: false };

fn launch(provider: &str) -> Launch<'_> {
    Launch::agent(provider)
}

fn inputs(launch: Launch<'_>) -> Inputs<'_> {
    Inputs { launch, has_profile: true, unix: true, workspace: Override::Inherit, provider_on: false }
}

fn d(gates: Gates, i: &Inputs<'_>) -> (Path, Reason) {
    let x = decide_with(gates, i);
    (x.path, x.reason)
}

/// Pins the gates, `rewrite_built` (S8b) and `resume_taken` (S5): opening
/// one starts by changing this pin. A first prompt has no gate (S4b: the
/// door holds it).
#[test]
fn gates_today_are_pinned() {
    assert!(!Gates::CURRENT.rewrite_built, "the rewrite is not built");
    assert!(Gates::CURRENT.resume_taken, "resumes are taken");
    assert_eq!(Gates::ALL_OPEN, Gates { rewrite_built: true, resume_taken: true }, "two gates, no first-prompt gate");
}

#[test]
fn the_providers_are_four_in_a_fixed_order() {
    let ids: Vec<_> = PROVIDERS.iter().map(|p| p.id).collect();
    assert_eq!(ids, ["grok", "agy", "claude", "codex"]);
    assert_eq!(provider_list(), "grok, agy, claude, codex");
    assert_eq!(provider("cursor"), None);
}

/// The ids are the resume table's (the ones `workspace_sessions.harness`
/// holds), each with the same command, agy (the agy terminal preset) too.
#[test]
fn the_providers_match_the_resume_table() {
    for p in PROVIDERS {
        let row = crate::workspace::provider_resume::provider_resume_for_provider(p.id);
        let row = row.unwrap_or_else(|| panic!("{} is not in the resume table", p.id));
        assert_eq!(row.command, p.command, "{}", p.id);
    }
}

#[test]
fn a_command_names_its_provider() {
    assert_eq!(provider_for_command("grok --always-approve").map(|p| p.id), Some("grok"));
    assert_eq!(provider_for_command("/usr/local/bin/claude --x").map(|p| p.id), Some("claude"));
    assert_eq!(provider_for_command("agy").map(|p| p.id), Some("agy"));
    assert_eq!(provider_for_command("cursor-agent"), None);
    assert_eq!(provider_for_command(""), None);
}

#[test]
fn not_an_agent_launch_never_gets_the_pane() {
    for kind in [LaunchKind::Login, LaunchKind::Shell, LaunchKind::HostSession, LaunchKind::Sandbox] {
        let mut i = inputs(Launch { kind, ..launch("grok") });
        i.workspace = Override::On;
        i.provider_on = true;
        assert_eq!(d(Gates::ALL_OPEN, &i), (Path::TypedKeys, Reason::NotAnAgent), "{kind:?}");
    }
}

#[test]
fn an_unsupported_provider_keeps_typed_keys_whatever_is_set() {
    let mut on = inputs(launch("grok"));
    on.workspace = Override::On;
    on.provider_on = true;
    assert_eq!(d(CLOSED, &on), (Path::TypedKeys, Reason::Unsupported), "the rewrite isn't built");
    assert_eq!(d(Gates::CURRENT, &on), (Path::TypedKeys, Reason::Unsupported), "unsupported");
    let no_profile = Inputs { has_profile: false, ..on };
    assert_eq!(d(Gates::ALL_OPEN, &no_profile), (Path::TypedKeys, Reason::Unsupported), "no profile");
    let windows = Inputs { unix: false, ..on };
    assert_eq!(d(Gates::ALL_OPEN, &windows), (Path::TypedKeys, Reason::Unsupported), "not Unix");
    let unknown = Inputs { launch: launch("cursor"), ..on };
    assert_eq!(d(Gates::ALL_OPEN, &unknown), (Path::TypedKeys, Reason::Unsupported), "not one of the four");
}

#[test]
fn the_workspace_override_wins_over_the_provider() {
    let mut i = inputs(launch("grok"));
    i.workspace = Override::On;
    assert_eq!(d(BUILT, &i), (Path::Pane, Reason::WorkspaceOn));
    i.provider_on = true;
    i.workspace = Override::Off;
    assert_eq!(d(BUILT, &i), (Path::TypedKeys, Reason::WorkspaceOff));
}

#[test]
fn with_no_override_the_provider_setting_applies_and_off_is_the_default() {
    let mut i = inputs(launch("grok"));
    assert_eq!(d(BUILT, &i), (Path::TypedKeys, Reason::DefaultOff));
    i.provider_on = true;
    assert_eq!(d(BUILT, &i), (Path::Pane, Reason::ProviderOn));
}

#[test]
fn a_resume_keeps_typed_keys_until_s5() {
    let mut i = inputs(Launch { resume: true, ..launch("grok") });
    i.provider_on = true;
    assert_eq!(d(BUILT, &i), (Path::TypedKeys, Reason::Resume), "closed");
    let s5 = Gates { resume_taken: true, ..BUILT };
    assert_eq!(d(s5, &i), (Path::Pane, Reason::ProviderOn), "open");
    i.workspace = Override::On;
    assert_eq!(d(BUILT, &i), (Path::TypedKeys, Reason::Resume), "the workspace's on too");
    assert_eq!(d(s5, &i), (Path::Pane, Reason::WorkspaceOn));
}

/// S5b narrowed `resume`: with the gate open, a resume the profile maps
/// goes to the pane; one in a form the profile can't hand the pane keeps
/// typed keys under `resume`, and that never turns an off into anything.
#[test]
fn a_resume_the_profile_cant_hand_the_pane_keeps_typed_keys_as_resume() {
    let s5 = Gates { resume_taken: true, ..BUILT };
    let mut i = inputs(Launch { resume: true, resume_unmapped: true, ..launch("grok") });
    i.provider_on = true;
    assert_eq!(d(s5, &i), (Path::TypedKeys, Reason::Resume), "unmapped, gate open");
    let mapped = Inputs { launch: Launch { resume: true, ..launch("grok") }, ..i };
    assert_eq!(d(s5, &mapped), (Path::Pane, Reason::ProviderOn), "mapped: the pane");
    let off = Inputs { workspace: Override::Off, ..i };
    assert_eq!(d(s5, &off), (Path::TypedKeys, Reason::WorkspaceOff));
}

#[test]
fn a_fail_safe_never_turns_an_off_into_anything_else() {
    let i = inputs(Launch { resume: true, ..launch("grok") });
    assert_eq!(d(BUILT, &i), (Path::TypedKeys, Reason::DefaultOff));
    let off = Inputs { workspace: Override::Off, ..i };
    assert_eq!(d(BUILT, &off), (Path::TypedKeys, Reason::WorkspaceOff));
}

/// S8b's pure checks come after the settings and S8a's fail-safes, each
/// typed keys with its own reason, and never turn an off into anything.
#[test]
fn s8b_checks_follow_the_settings_and_each_names_its_reason() {
    let on = |l: Launch<'static>| Inputs { provider_on: true, ..inputs(l) };
    let cases = [
        (Launch { fenced: true, ..launch("grok") }, Reason::Fenced),
        (Launch { fenced: true, ..launch("agy") }, Reason::Fenced),
        (Launch { fenced: true, no_cell_identity: true, no_identity_route: true, vendor_args: true, ask_mode: true, ..launch("grok") }, Reason::Fenced),
        (Launch { no_cell_identity: true, ..launch("grok") }, Reason::NoCellIdentity),
        (Launch { no_cell_identity: true, ..launch("agy") }, Reason::NoCellIdentity),
        (Launch { no_cell_identity: true, ..launch("codex") }, Reason::NoCellIdentity),
        (Launch { no_cell_identity: true, no_identity_route: true, vendor_args: true, ask_mode: true, ..launch("grok") }, Reason::NoCellIdentity),
        (Launch { no_identity_route: true, ..launch("grok") }, Reason::NoIdentityRoute),
        (Launch { vendor_args: true, ..launch("grok") }, Reason::VendorArgs),
        (Launch { ask_mode: true, ..launch("grok") }, Reason::AskMode),
        (Launch { vault_env: true, ..launch("grok") }, Reason::VaultEnv),
        (Launch { ask_mode: true, vault_env: true, ..launch("grok") }, Reason::AskMode),
        (Launch { no_identity_route: true, vendor_args: true, ask_mode: true, ..launch("grok") }, Reason::NoIdentityRoute),
        (Launch { vendor_args: true, ask_mode: true, ..launch("grok") }, Reason::VendorArgs),
    ];
    for (l, want) in cases {
        assert_eq!(d(BUILT, &on(l)), (Path::TypedKeys, want), "{l:?}");
        let off = Inputs { provider_on: false, ..on(l) };
        assert_eq!(d(BUILT, &off), (Path::TypedKeys, Reason::DefaultOff), "off stays off: {l:?}");
        assert_eq!(d(CLOSED, &on(l)), (Path::TypedKeys, Reason::Unsupported), "the gate first: {l:?}");
    }
    let resume = Launch { resume: true, no_cell_identity: true, ..launch("grok") };
    assert_eq!(d(BUILT, &on(resume)), (Path::TypedKeys, Reason::Resume), "a resume is decided before the session's identity");
    let resume_fenced = Launch { resume: true, fenced: true, ..launch("grok") };
    assert_eq!(d(BUILT, &on(resume_fenced)), (Path::TypedKeys, Reason::Resume), "a resume is decided before the fence");
    let ws_fenced = Inputs { workspace: Override::On, ..inputs(Launch { fenced: true, ..launch("grok") }) };
    assert_eq!(d(BUILT, &ws_fenced), (Path::TypedKeys, Reason::Fenced), "the workspace's on too");
    let ws_on = Inputs { workspace: Override::On, ..inputs(Launch { no_cell_identity: true, ..launch("grok") }) };
    assert_eq!(d(BUILT, &ws_on), (Path::TypedKeys, Reason::NoCellIdentity), "the workspace's on too");
    assert_eq!(d(BUILT, &on(launch("grok"))), (Path::Pane, Reason::ProviderOn), "none set: the pane");
}

#[test]
fn reasons_have_fixed_snake_case_names() {
    let names: Vec<_> = Reason::ALL.iter().map(|r| r.as_wire()).collect();
    assert_eq!(
        names,
        [
            "not_an_agent",
            "unsupported",
            "workspace_on",
            "workspace_off",
            "override_unread",
            "provider_on",
            "default_off",
            "resume",
            "fenced",
            "no_cell_identity",
            "no_identity_route",
            "vendor_args",
            "ask_mode",
            "vault_env",
            "link_unavailable",
            "no_binary",
            "no_vendor_cli",
            "msg_log_upgrading"
        ]
    );
    for r in Reason::ALL {
        assert_eq!(serde_json::to_value(r).unwrap(), serde_json::json!(r.as_wire()));
    }
    assert_eq!(serde_json::to_value(Path::TypedKeys).unwrap(), serde_json::json!("typed_keys"));
}

#[test]
fn supported_needs_a_profile_the_rewrite_and_unix() {
    assert!(supported_with(BUILT, "grok", true), "grok has a profile");
    assert!(!supported_with(CLOSED, "grok", true));
    assert!(!supported_with(BUILT, "grok", false));
    assert!(!supported_with(BUILT, "agy", true), "no agy profile yet");
    assert!(!supported_with(BUILT, "cursor", true));
    for p in PROVIDERS {
        assert!(!supported(p.id), "{}: nothing is supported in S8a", p.id);
    }
}

#[test]
fn the_unsupported_sentence_is_plain_and_branded() {
    assert_eq!(
        unsupported_sentence("grok"),
        format!("The {} agent pane isn't available for grok yet.", crate::brand::PRODUCT_NAME)
    );
    assert_eq!(
        unknown_provider_hint(),
        format!("providers: grok, agy, claude, codex ({} llm pane)", crate::brand::CLI_NAME)
    );
}

// ── The server setting ──────────────────────────────────────────────

#[test]
fn turning_an_unsupported_provider_on_is_refused_and_nothing_is_kept() {
    let _home = crate::test_env::TempHome::new();
    let e = set_provider_with("grok", true, Gates::CURRENT).expect_err("unsupported");
    assert_eq!(e.code(), "pane_unsupported");
    assert_eq!(e.hint(), unsupported_sentence("grok"));
    assert!(crate::app_settings::load().pane.use_agent_pane.is_empty(), "not saved");
    let e = crate::app_settings::update(serde_json::json!({ SETTING_KEY: { "grok": true } })).expect_err("every writer");
    assert_eq!(e, unsupported_sentence("grok"));
    assert!(!provider_on("grok"));
}

#[test]
fn turning_off_is_allowed_and_a_no_op_when_already_off() {
    let _home = crate::test_env::TempHome::new();
    let c = set_provider_with("agy", false, Gates::CURRENT).expect("off is allowed");
    assert_eq!(c, Change { old: false, new: false });
    assert!(!c.changed());
    crate::app_settings::update(serde_json::json!({ SETTING_KEY: { "codex": false, "claude": null } })).expect("off via update");
    assert!(crate::app_settings::load().pane.use_agent_pane.is_empty(), "off is never stored");
}

#[test]
fn with_the_gates_open_a_provider_turns_on_and_off() {
    let _home = crate::test_env::TempHome::new();
    let c = set_provider_with("grok", true, BUILT).expect("grok is supported once built");
    assert_eq!(c, Change { old: false, new: true });
    assert!(provider_on("grok"));
    let again = set_provider_with("grok", true, BUILT).expect("already on");
    assert!(!again.changed());
    let states = provider_states_with(BUILT);
    assert_eq!(states.iter().map(|s| s.provider).collect::<Vec<_>>(), ["grok", "agy", "claude", "codex"]);
    assert!(states[0].pane && states[0].supported && states[0].note.is_none(), "{states:?}");
    assert!(!states[1].pane && !states[1].supported);
    let today = provider_states_with(Gates::CURRENT);
    assert!(!today[0].pane && !today[0].supported, "a stored on reads off while unsupported: {today:?}");
    let off = set_provider_with("grok", false, BUILT).expect("off");
    assert_eq!(off, Change { old: true, new: false });
    assert!(crate::app_settings::load().pane.use_agent_pane.is_empty());
}

#[test]
fn an_unknown_provider_is_not_found() {
    let _home = crate::test_env::TempHome::new();
    let e = set_provider_with("cursor", false, Gates::ALL_OPEN).expect_err("unknown");
    assert_eq!(e.code(), "not_found");
    assert_eq!(e.hint(), unknown_provider_hint());
    let e = crate::app_settings::update(serde_json::json!({ SETTING_KEY: { "vim": false } })).expect_err("unknown");
    assert!(e.contains("unknown provider \"vim\""), "{e}");
    let e = crate::app_settings::update(serde_json::json!({ SETTING_KEY: { "grok": "on" } })).expect_err("not a bool");
    assert!(e.contains("must be true or false"), "{e}");
    let e = crate::app_settings::update(serde_json::json!({ SETTING_KEY: true })).expect_err("not an object");
    assert!(e.contains("must be an object"), "{e}");
}

/// A hand-edited file: a stored on for an unsupported provider still
/// answers typed keys, and any shape but `true` reads as off.
#[test]
fn a_stored_on_for_an_unsupported_provider_still_answers_typed_keys() {
    let _home = crate::test_env::TempHome::new();
    let _db = crate::db::scoped_for_test();
    let file = crate::app_settings::settings_file();
    std::fs::write(&file, r#"{"useAgentPane": {"grok": true, "agy": "yes", "codex": 1}, "airgap": true}"#).expect("write");
    let s = crate::app_settings::load();
    assert_eq!(s.pane.use_agent_pane.len(), 1, "{:?}", s.pane.use_agent_pane);
    assert!(s.airgap, "the rest of the file still reads");
    assert!(provider_on("grok"));
    let id = insert_project("stored-on");
    assert_eq!(decide(&id, &launch("grok")), Decision { path: Path::TypedKeys, reason: Reason::Unsupported });
    let states = provider_states_with(Gates::CURRENT);
    assert!(!states[0].pane && !states[0].supported);
    std::fs::write(&file, r#"{"useAgentPane": ["grok"]}"#).expect("write");
    assert!(crate::app_settings::load().pane.use_agent_pane.is_empty());
}

// ── The workspace override ──────────────────────────────────────────

fn insert_project(label: &str) -> String {
    let db = crate::db::shared();
    let conn = db.lock();
    let id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
        rusqlite::params![id, label, format!("/tmp/k2-pane-toggle-{label}-{id}")],
    )
    .expect("insert project");
    id
}

fn pin_harness(project_id: &str, harness: &str) {
    let db = crate::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO workspace_sessions (id, project_id, harness) VALUES (?1, ?2, ?3)",
        rusqlite::params![uuid::Uuid::new_v4().to_string(), project_id, harness],
    )
    .expect("insert pinned chat");
}

#[test]
fn the_override_defaults_to_inherit_and_round_trips_through_its_own_writer() {
    let _home = crate::test_env::TempHome::new();
    let _db = crate::db::scoped_for_test();
    let id = insert_project("roundtrip");
    pin_harness(&id, "grok");
    assert_eq!(workspace_override(&id), Ok(None), "0340's default is inherit");
    let c = set_workspace_with(&id, Some(true), BUILT).expect("on with grok supported");
    assert_eq!(c, Change { old: None, new: Some(true) });
    assert_eq!(workspace_override(&id), Ok(Some(true)));
    assert!(!set_workspace_with(&id, Some(true), BUILT).expect("again").changed());
    assert_eq!(set_workspace_with(&id, Some(false), Gates::CURRENT).expect("off"), Change { old: Some(true), new: Some(false) });
    assert_eq!(set_workspace_with(&id, None, Gates::CURRENT).expect("inherit"), Change { old: Some(false), new: None });
    let raw: String = {
        let db = crate::db::shared();
        let conn = db.lock();
        conn.query_row("SELECT use_agent_pane FROM projects WHERE id = ?1", [&id], |r| r.get(0)).unwrap()
    };
    assert_eq!(raw, "", "inherit is the empty string 0340 checks for");
}

#[test]
fn a_workspace_on_is_refused_while_its_provider_is_unsupported() {
    let _home = crate::test_env::TempHome::new();
    let _db = crate::db::scoped_for_test();
    let id = insert_project("unsupported");
    pin_harness(&id, "grok");
    let e = set_workspace_with(&id, Some(true), Gates::CURRENT).expect_err("unsupported");
    assert_eq!(e.code(), "pane_unsupported");
    assert_eq!(e.hint(), unsupported_sentence("grok"));
    assert_eq!(workspace_override(&id), Ok(None), "not saved");
    let other = insert_project("other-agent");
    pin_harness(&other, "gemini");
    let e = set_workspace_with(&other, Some(true), Gates::ALL_OPEN).expect_err("none of the four");
    assert_eq!(e.hint(), unsupported_workspace_sentence());
    assert!(set_workspace_with(&other, Some(false), Gates::CURRENT).expect("off always goes").changed());
}

#[test]
fn an_unknown_workspace_is_not_found() {
    let _home = crate::test_env::TempHome::new();
    let _db = crate::db::scoped_for_test();
    assert!(workspace_override("no-such-workspace").is_err());
    let e = set_workspace_with("no-such-workspace", None, Gates::ALL_OPEN).expect_err("unknown");
    assert_eq!(e.code(), "not_found");
    assert!(workspace_state_with("no-such-workspace", Gates::ALL_OPEN).is_err());
}

/// The generic `POST /cli/workspace/set` writes through
/// `update_project_setting`; the column must never be on its allow-list.
#[test]
fn the_generic_workspace_writer_refuses_the_column() {
    let _db = crate::db::scoped_for_test();
    let id = insert_project("generic");
    let path: String = {
        let db = crate::db::shared();
        let conn = db.lock();
        conn.query_row("SELECT path FROM projects WHERE id = ?1", [&id], |r| r.get(0)).unwrap()
    };
    assert!(!crate::workspace::settings::allowed_project_setting_fields().contains(&"use_agent_pane"));
    let e = crate::workspace::settings::update_project_setting(&path, "use_agent_pane", "on").expect_err("not allow-listed");
    assert!(e.contains("Unknown setting"), "{e}");
    assert_eq!(workspace_override(&id), Ok(None));
    let json = crate::workspace::settings::get_project_settings(&path).expect("settings").to_string();
    assert!(!json.contains("use_agent_pane") && !json.contains("useAgentPane"), "{json}");
}

#[test]
fn the_workspace_provider_is_the_pinned_chat_else_the_default_agent() {
    let _home = crate::test_env::TempHome::new();
    let _db = crate::db::scoped_for_test();
    let pinned = insert_project("pinned");
    pin_harness(&pinned, "codex");
    assert_eq!(workspace_provider(&pinned).map(|p| p.id), Some("codex"));
    let cmd = insert_project("pinned-command");
    pin_harness(&cmd, "agy --some-flag");
    assert_eq!(workspace_provider(&cmd).map(|p| p.id), Some("agy"), "a whole command string resolves by its name");
    let other = insert_project("pinned-other");
    pin_harness(&other, "gemini");
    assert_eq!(workspace_provider(&other), None);
    let fresh = insert_project("default-agent");
    {
        let db = crate::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO agent_presets (id, label, command, icon, enabled, sort_order, is_built_in) VALUES ('p-agy', 'Agy test', 'agy', '', 1, 99, 0)",
            [],
        )
        .expect("insert preset");
        conn.execute("UPDATE projects SET default_agent = 'p-agy' WHERE id = ?1", [&fresh]).expect("default agent");
    }
    assert_eq!(workspace_provider(&fresh).map(|p| p.id), Some("agy"), "never started: the default agent's");
    assert_eq!(preset_providers().get("p-agy"), Some(&Some("agy")), "the page's map");
    // A custom model wrapping agy is no pane provider: no dead switch.
    crate::db::shared()
        .lock()
        .execute(
            "INSERT INTO agent_presets (id, label, command, icon, enabled, sort_order, is_built_in, profile_id) VALUES ('p-agy-model', 'Agy model', 'agy', '', 1, 100, 0, 'mp-test')",
            [],
        )
        .expect("insert a preset with a model profile");
    assert_eq!(preset_providers().get("p-agy-model"), Some(&None), "a preset with a model profile names no provider");
}

#[test]
fn the_workspace_state_names_its_source() {
    let s = state_of(None, Some("grok"), true, true);
    assert_eq!((s.effective, s.source), (true, "provider"));
    let s = state_of(Some(false), Some("grok"), true, true);
    assert_eq!((s.effective, s.source, s.override_), (false, "workspace", Some(false)));
    let s = state_of(Some(true), Some("grok"), false, true);
    assert_eq!((s.effective, s.source, s.provider_supported), (false, "unsupported", false));
    let s = state_of(None, None, false, false);
    assert_eq!((s.effective, s.source, s.provider), (false, "unsupported", None));
}

#[test]
fn decide_reads_the_override_and_the_setting() {
    let _home = crate::test_env::TempHome::new();
    let _db = crate::db::scoped_for_test();
    let id = insert_project("decide");
    for p in PROVIDERS {
        let x = decide(&id, &launch(p.id));
        assert_eq!(x, Decision { path: Path::TypedKeys, reason: Reason::Unsupported }, "{}: nothing is turned on", p.id);
    }
    let login = Launch { kind: LaunchKind::Login, ..launch("grok") };
    assert_eq!(decide(&id, &login).reason, Reason::NotAnAgent);
}

/// The accessor past its first branch: with the gates open, `decide_at`
/// reads the stored override and the stored setting for the launch.
#[test]
fn decide_reads_the_stored_override_and_setting_with_the_gates_open() {
    let _home = crate::test_env::TempHome::new();
    let _db = crate::db::scoped_for_test();
    let id = insert_project("decide-open");
    pin_harness(&id, "grok");
    let at = |l: &Launch<'_>| decide_at(BUILT, &id, l);
    assert_eq!(at(&launch("grok")), Decision { path: Path::TypedKeys, reason: Reason::DefaultOff });
    set_provider_with("grok", true, BUILT).expect("on");
    assert_eq!(at(&launch("grok")), Decision { path: Path::Pane, reason: Reason::ProviderOn });
    set_workspace_with(&id, Some(false), BUILT).expect("off");
    assert_eq!(at(&launch("grok")), Decision { path: Path::TypedKeys, reason: Reason::WorkspaceOff });
    set_workspace_with(&id, Some(true), BUILT).expect("on");
    set_provider_with("grok", false, BUILT).expect("provider off");
    assert_eq!(at(&launch("grok")), Decision { path: Path::Pane, reason: Reason::WorkspaceOn });
    let resume = Launch { resume: true, ..launch("grok") };
    assert_eq!(at(&resume).reason, Reason::Resume, "S5's fail-safe holds through the accessor");
    assert_eq!(decide(&id, &launch("grok")).reason, Reason::Unsupported, "the current gates");
}

/// A failed override lookup fails closed: typed keys with its own reason,
/// even where the provider's setting says on.
#[test]
fn an_override_that_cant_be_read_is_typed_keys_never_inherit() {
    let _home = crate::test_env::TempHome::new();
    let _db = crate::db::scoped_for_test();
    set_provider_with("grok", true, BUILT).expect("on");
    assert_eq!(
        decide_at(BUILT, "no-such-workspace", &launch("grok")),
        Decision { path: Path::TypedKeys, reason: Reason::OverrideUnread }
    );
    let mut i = inputs(launch("grok"));
    i.workspace = Override::Unread;
    i.provider_on = true;
    assert_eq!(d(Gates::ALL_OPEN, &i), (Path::TypedKeys, Reason::OverrideUnread));
}

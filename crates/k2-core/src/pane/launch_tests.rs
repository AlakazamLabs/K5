//! The rewrite's pure half: the doors' word, the vendor-line accounting,
//! the reasons in order, the five command lines, the identity routes and
//! the credential rule, all on [`plan`] with test profiles and a fake host.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};

use super::*;
use crate::pane::toggle::Path;

const SID: &str = "00000000-0000-4000-8000-0000000000a1";
const PREMINT: &str = "11111111-2222-4333-8444-555555555555";
const BRIEF: &str = "example cell (this session)\nworkspace: example-ws\naddress:   example-ws";
const VENDOR: &str = "/opt/example/bin/grok";
const PANE: &str = "/opt/example/helpers/example-agent";

const BUILT: Gates = Gates { rewrite_built: true, resume_taken: false };
/// The gates as S8b leaves them (`Gates::CURRENT` until the gate commit).
const CLOSED: Gates = Gates { rewrite_built: false, resume_taken: false };

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

/// A profile shaped like Grok's, with `route` as its identity route.
fn grok_profile(route: Option<serde_json::Value>) -> Profile {
    let mut v = serde_json::json!({
        "harness": "grok",
        "protocol": "acp",
        "protocol_argv": ["grok", "agent", "stdio"],
        "env_set": [["EXAMPLE_NO_UPDATE", "1"]],
        "env_remove": ["XAI_API_KEY", "EXAMPLE_OTHER_KEY"],
        "login_argv": ["grok", "login", "--device-auth"],
        "rules": {"no_response_timeout_secs": 120, "never_ask_argv": ["grok", "agent", "--always-approve", "stdio"]},
        "vendor_line": {"model_flags": ["--model", "-m"], "premint_flag": "--session-id", "skip_approval_flags": ["--always-approve"], "identity_flag": "--rules"}
    });
    if let Some(r) = route {
        v["identity_route"] = r;
    }
    serde_json::from_value(v).expect("test profile")
}

fn flag_route() -> Option<serde_json::Value> {
    Some(serde_json::json!({"flag": {"name": "--rules", "before": "agent"}}))
}

/// A profile for another provider (`codex`, `claude`, `agy`): its CLI,
/// a skip flag, and no route.
fn other_profile(harness: &str, route: Option<serde_json::Value>) -> Profile {
    let mut v = serde_json::json!({
        "harness": harness,
        "protocol": "acp",
        "protocol_argv": [harness, "proto"],
        "rules": {"no_response_timeout_secs": 60},
        "vendor_line": {"skip_approval_flags": ["--yes"]}
    });
    if let Some(r) = route {
        v["identity_route"] = r;
    }
    serde_json::from_value(v).expect("test profile")
}

/// What the box says, and what was asked of it.
struct FakeHost {
    over: Override,
    on: bool,
    link: bool,
    pane: Result<PathBuf, String>,
    vendor: Result<PathBuf, String>,
    guard: Result<String, String>,
    settings_read: Cell<u32>,
    box_read: Cell<u32>,
    resolved: RefCell<Vec<String>>,
    msg_log: bool,
}

impl FakeHost {
    fn up() -> FakeHost {
        FakeHost {
            over: Override::Inherit,
            on: true,
            link: true,
            pane: Ok(PathBuf::from(PANE)),
            vendor: Ok(PathBuf::from(VENDOR)),
            guard: Ok(PANE.to_string()),
            settings_read: Cell::new(0),
            box_read: Cell::new(0),
            resolved: RefCell::new(Vec::new()),
            msg_log: true,
        }
    }
}

impl Host for FakeHost {
    fn workspace_override(&self, _: &str) -> Override {
        self.settings_read.set(self.settings_read.get() + 1);
        self.over
    }
    fn provider_on(&self, _: &str) -> bool {
        self.settings_read.set(self.settings_read.get() + 1);
        self.on
    }
    fn link_available(&self) -> bool {
        self.box_read.set(self.box_read.get() + 1);
        self.link
    }
    fn pane_binary(&self) -> Result<PathBuf, String> {
        self.box_read.set(self.box_read.get() + 1);
        self.pane.clone()
    }
    fn resolve_vendor(&self, program: &str) -> Result<PathBuf, String> {
        self.box_read.set(self.box_read.get() + 1);
        self.resolved.borrow_mut().push(program.to_string());
        self.vendor.clone()
    }
    fn guard_pane(&self, _: &FsPath) -> Result<String, String> {
        self.box_read.set(self.box_read.get() + 1);
        self.guard.clone()
    }
    fn msg_log_ready(&self) -> bool {
        self.box_read.set(self.box_read.get() + 1);
        self.msg_log
    }
}

fn pane(brief: Option<&str>) -> PaneLaunch {
    PaneLaunch { workspace_id: "ws-1".into(), identity_brief: brief.map(IdentityBrief::new), first_prompt_line: None, env: Default::default() }
}

/// A typed-keys Grok line, as door A composes it.
fn grok_line() -> Vec<String> {
    s(&["--always-approve", "-m", "grok-4", "--session-id", PREMINT, "--rules", BRIEF])
}

fn run(gates: Gates, program: &str, args: &[String], env: &HashMap<String, String>, pane: Option<&PaneLaunch>, profiles: &[Profile], host: &FakeHost) -> Plan {
    run_isolated(gates, program, args, env, pane, profiles, host, None)
}

#[allow(clippy::too_many_arguments)]
fn run_isolated(
    gates: Gates,
    program: &str,
    args: &[String],
    env: &HashMap<String, String>,
    pane: Option<&PaneLaunch>,
    profiles: &[Profile],
    host: &FakeHost,
    isolation: Option<&crate::agent_cgroup::SessionIsolation>,
) -> Plan {
    let facts = Facts { session_id: SID, program: Some(program), args, env, pane, isolation };
    let list = profiles.to_vec();
    plan(gates, &facts, &move |h: &str| list.iter().find(|p| p.harness == h).cloned(), host)
}

fn grok_plan(args: &[String], env: &HashMap<String, String>, p: &PaneLaunch, profile: Profile, host: &FakeHost) -> Plan {
    run(BUILT, "grok", args, env, Some(p), &[profile], host)
}

fn start(plan: Plan) -> PaneStart {
    match plan {
        Plan::Pane(p) => *p,
        other => panic!("expected the pane, got {other:?}"),
    }
}

fn reason(plan: &Plan) -> Reason {
    match plan {
        Plan::TypedKeys(d) => {
            assert_eq!(d.path, Path::TypedKeys);
            d.reason
        }
        other => panic!("expected typed keys, got {other:?}"),
    }
}

// ── the doors ──────────────────────────────────────────────────────────

#[test]
fn door_a_names_agent_launches_only() {
    let p = for_door_a("ws-1", Some("grok"), "ws-1", Some(BRIEF.into()), None).expect("an agent launch");
    assert_eq!(p.workspace_id.as_str(), "ws-1");
    assert_eq!(p.identity_brief.as_ref().map(IdentityBrief::expose), Some(BRIEF));
    assert_eq!(p.first_prompt_line, None);
    let held = for_door_a("ws-1", Some("grok"), "ws-1", Some(BRIEF.into()), Some(s(&["--always-approve"]))).expect("an agent launch");
    assert_eq!(held.first_prompt_line, Some(s(&["--always-approve"])), "the line without the first prompt");
    assert_eq!(for_door_a("remote-shell-abcd1234-0001", Some("grok"), "ws-1", None, None), None, "the remote-session shell");
    assert_eq!(for_door_a("api-x-0001", Some("grok"), "ws-1", None, None), None, "a /v1 host session");
    assert_eq!(for_door_a("ws-1", None, "ws-1", None, None), None, "no command: a shell");
    assert_eq!(for_door_a("ws-1", Some("  "), "ws-1", None, None), None);
    assert_eq!(for_door_a("bare-agent", Some("grok"), "", None, None), None, "no workspace");
    assert_eq!(for_door_a("ws-1", Some("grok"), "ws-1", Some(String::new()), None).unwrap().identity_brief, None);
}

#[test]
fn door_b_names_agent_tabs_only() {
    let p = for_door_b("tab-1", Some("grok"), "ws-1", false, false, Some(BRIEF.into()), Some(s(&["x"]))).expect("a person's agent tab");
    assert_eq!(p.first_prompt_line, Some(s(&["x"])));
    assert_eq!(for_door_b("api-x-0001", Some("grok"), "ws-1", false, false, None, None), None, "an /v1 host session");
    assert_eq!(for_door_b("remote-shell-abcd1234-0001", Some("grok"), "ws-1", false, false, None, None), None, "the remote-session shell");
    assert_eq!(for_door_b("tab-1", Some("grok"), "ws-1", true, false, None, None), None, "a microVM sandbox");
    assert_eq!(for_door_b("tab-1", Some("grok"), "ws-1", false, true, None, None), None, "a forced session id");
    assert_eq!(for_door_b("tab-1", None, "ws-1", false, false, None, None), None, "a shell tab");
    assert_eq!(for_door_b("tab-1", Some("grok"), " ", false, false, None, None), None, "no workspace");
}

#[test]
fn the_brief_debug_prints_its_size_only() {
    let p = PaneLaunch { first_prompt_line: Some(s(&["--rules", BRIEF])), ..pane(Some(BRIEF)) };
    let s = format!("{p:?}");
    assert!(!s.contains("example cell") && s.contains("bytes") && s.contains("<2 args>"), "{s}");
}

// ── the accounting ─────────────────────────────────────────────────────

fn line() -> VendorLine {
    grok_profile(None).vendor_line
}

#[test]
fn every_mapped_token_is_accounted_for() {
    let a = account("grok", &grok_line(), &line(), Some(BRIEF)).expect("all mapped");
    assert_eq!(a.model.as_deref(), Some("grok-4"));
    assert_eq!(a.approval, ApprovalMode::Never);
    assert!(a.has_identity);
    assert_eq!(a.premint_at, Some(3));
    let a = account("grok", &s(&["--model=grok-4"]), &line(), None).expect("--model=");
    assert_eq!((a.model.as_deref(), a.approval, a.has_identity, a.premint_at), (Some("grok-4"), ApprovalMode::Ask, false, None));
    assert_eq!(account("grok", &s(&["--model", "grok-4", "--always-approve"]), &line(), None).unwrap().model.as_deref(), Some("grok-4"));
    assert_eq!(account("grok", &[], &line(), Some(BRIEF)).unwrap().approval, ApprovalMode::Ask, "an empty line asks");
}

/// Anything else on the line is an argument the pane would drop: a resume,
/// `--continue`, a positional prompt, `--print`, a directory, an MCP flag.
#[test]
fn any_other_token_is_unmapped_and_named_by_its_index() {
    let cases: &[(&[&str], usize)] = &[
        (&["--always-approve", "--resume", "abc"], 1),
        (&["-r", "abc"], 0),
        (&["--continue"], 0),
        (&["--always-approve", "fix the build"], 1),
        (&["--print", "hello"], 0),
        (&["/home/example/project"], 0),
        (&["--mcp-config", "mcp.json"], 0),
        (&["-c", "model=grok-4"], 0),
        (&["--model", "a", "-m", "b"], 2),
        (&["--model"], 0),
        (&["--model", "--always-approve"], 0),
        (&["--session-id", "not-a-uuid"], 0),
        (&["--session-id", PREMINT, "--session-id", PREMINT], 2),
        (&["--session-id"], 0),
        (&["--rules", "other rules"], 0),
        (&["--rules"], 0),
    ];
    for (args, at) in cases {
        assert_eq!(account("grok", &s(args), &line(), Some(BRIEF)), Err(*at), "{args:?}");
    }
    // The identity flag with no brief to match: a person's own rules.
    assert_eq!(account("grok", &s(&["--rules", BRIEF]), &line(), None), Err(0));
    // Twice, even with the brief.
    assert_eq!(account("grok", &s(&["--rules", BRIEF, "--rules", BRIEF]), &line(), Some(BRIEF)), Err(2));
    // The typed-keys splice that joined a person's rules to the brief.
    assert_eq!(account("grok", &s(&["--rules", &format!("mine\n\n{BRIEF}")]), &line(), Some(BRIEF)), Err(0));
    // A profile that lists `-c` (Codex's config form) maps the id alone.
    let config = VendorLine { model_flags: vec!["-c".into()], ..VendorLine::default() };
    assert_eq!(account("codex", &s(&["-c", "model=gpt-x"]), &config, None).unwrap().model.as_deref(), Some("gpt-x"));
    assert_eq!(account("codex", &s(&["-c", "model="]), &config, None), Err(0), "an empty id");
    // A profile that lists no model flag maps none.
    let bare = VendorLine::default();
    assert_eq!(account("grok", &s(&["-m", "x"]), &bare, None), Err(0));
    assert_eq!(account("grok", &s(&["--always-approve"]), &bare, None), Err(0));
}

// ── the plan, in order ─────────────────────────────────────────────────

#[test]
fn not_an_agent_launch_or_another_cli_is_never_considered_and_reads_nothing() {
    let env = HashMap::new();
    let host = FakeHost::up();
    let p = pane(Some(BRIEF));
    let profiles = [grok_profile(flag_route())];
    assert_eq!(run(Gates::ALL_OPEN, "grok", &grok_line(), &env, None, &profiles, &host), Plan::NotConsidered, "no word from a door");
    for program in ["cursor-agent", "zsh", "/bin/sh", ""] {
        assert_eq!(run(Gates::ALL_OPEN, program, &[], &env, Some(&p), &profiles, &host), Plan::NotConsidered, "{program}");
    }
    let facts = Facts { session_id: SID, program: None, args: &[], env: &env, pane: Some(&p), isolation: None };
    assert_eq!(plan(Gates::ALL_OPEN, &facts, &|_: &str| None, &host), Plan::NotConsidered, "no program");
    assert_eq!((host.settings_read.get(), host.box_read.get()), (0, 0));
}

/// With the gate closed (production, until the gate commit) every launch is
/// `unsupported`, and neither a setting nor the box is read for it.
#[test]
fn with_the_gate_closed_every_launch_is_unsupported_and_nothing_is_read() {
    let _env = crate::test_env::lock();
    assert_eq!(gates(), Gates::CURRENT, "no override outside a test that sets one");
    let env = HashMap::new();
    let host = FakeHost::up();
    let p = pane(Some(BRIEF));
    let plan = run(CLOSED, "grok", &grok_line(), &env, Some(&p), &[grok_profile(flag_route())], &host);
    assert_eq!(reason(&plan), Reason::Unsupported);
    assert!(plan.runs_vendor_steps());
    assert_eq!((host.settings_read.get(), host.box_read.get()), (0, 0));
    // No profile at all: unsupported with the gates open too.
    assert_eq!(reason(&run(BUILT, "grok", &grok_line(), &env, Some(&p), &[], &host)), Reason::Unsupported);
}

#[test]
fn the_settings_come_first_and_off_is_the_default() {
    let env = HashMap::new();
    let p = pane(Some(BRIEF));
    let mut host = FakeHost::up();
    host.on = false;
    assert_eq!(reason(&grok_plan(&grok_line(), &env, &p, grok_profile(flag_route()), &host)), Reason::DefaultOff);
    host.over = Override::Off;
    host.on = true;
    assert_eq!(reason(&grok_plan(&grok_line(), &env, &p, grok_profile(flag_route()), &host)), Reason::WorkspaceOff);
    host.over = Override::Unread;
    assert_eq!(reason(&grok_plan(&grok_line(), &env, &p, grok_profile(flag_route()), &host)), Reason::OverrideUnread);
    assert_eq!(host.box_read.get(), 0, "the box is asked only for a pane answer");
    host.over = Override::On;
    host.on = false;
    assert_eq!(start(grok_plan(&grok_line(), &env, &p, grok_profile(flag_route()), &host)).decision.reason, Reason::WorkspaceOn);
}

/// Grok gets a brief in typed keys, so a profile with no route keeps typed
/// keys; a provider that gets none needs none.
#[test]
fn a_provider_needs_a_route_for_its_brief_whether_or_not_it_gets_one_today() {
    let env = HashMap::new();
    let host = FakeHost::up();
    let p = pane(Some(BRIEF));
    assert_eq!(reason(&grok_plan(&grok_line(), &env, &p, grok_profile(None), &host)), Reason::NoIdentityRoute);
    // The real Grok profile names no route in S8b.
    let real = k5_agent_profiles::for_harness("grok").expect("grok");
    assert_eq!(reason(&grok_plan(&grok_line(), &env, &p, real, &host)), Reason::NoIdentityRoute);
    // A launch with no brief has no cell identity: that comes first (S8c).
    let none = pane(None);
    let line = s(&["--always-approve"]);
    assert_eq!(reason(&grok_plan(&line, &env, &none, grok_profile(None), &host)), Reason::NoCellIdentity);
    assert!(gets_brief_today("claude") && gets_brief_today("grok") && gets_brief_today("pi"));
    assert!(!gets_brief_today("agy") && !gets_brief_today("codex"));
    // agy and Codex get none in typed keys, but every agent launch has the
    // door's brief (no_cell_identity above): with no route they keep typed
    // keys rather than drop it (an_explicit_brief_with_no_route_keeps_typed_keys).
    for harness in ["agy", "codex"] {
        let plan = run(BUILT, harness, &s(&["--yes"]), &env, Some(&p), &[other_profile(harness, None)], &host);
        assert_eq!(reason(&plan), Reason::NoIdentityRoute, "{harness}");
    }
    // A flag route whose token is missing from the never-ask line can't
    // place the brief: no route.
    let mut broken = grok_profile(flag_route());
    broken.rules.never_ask_argv = Some(s(&["grok", "--always-approve", "stdio"]));
    assert_eq!(reason(&grok_plan(&grok_line(), &env, &p, broken, &host)), Reason::NoIdentityRoute);
}

/// A door that handed a brief for a provider with no route (one that gets
/// none in typed keys) keeps typed keys: the brief is never dropped
/// silently.
#[test]
fn an_explicit_brief_with_no_route_keeps_typed_keys() {
    let env = HashMap::new();
    let host = FakeHost::up();
    for harness in ["agy", "codex"] {
        let plan = run(BUILT, harness, &s(&["--yes"]), &env, Some(&pane(Some(BRIEF))), &[other_profile(harness, None)], &host);
        assert_eq!(reason(&plan), Reason::NoIdentityRoute, "{harness}");
        let slot = Some(serde_json::json!({"acp_system_prompt": "append"}));
        let routed = run(BUILT, harness, &s(&["--yes"]), &env, Some(&pane(Some(BRIEF))), &[other_profile(harness, slot)], &host);
        assert!(matches!(routed, Plan::Pane(_)), "{harness}: a route places it: {routed:?}");
    }
}

/// S8c's backstop: a launch whose session has no cell identity (no brief
/// from its door) keeps typed keys for every provider, Grok with a route,
/// agy and Codex that need none, decided before the box is asked anything.
#[test]
fn a_launch_with_no_cell_identity_keeps_typed_keys_for_every_provider() {
    let env = HashMap::new();
    let host = FakeHost::up();
    let none = pane(None);
    assert_eq!(reason(&grok_plan(&grok_line(), &env, &none, grok_profile(flag_route()), &host)), Reason::NoCellIdentity, "grok");
    let route = Some(serde_json::json!({"acp_system_prompt": "append"}));
    assert_eq!(reason(&grok_plan(&grok_line(), &env, &none, grok_profile(route), &host)), Reason::NoCellIdentity, "grok, the slot route");
    for harness in ["agy", "codex"] {
        let plan = run(BUILT, harness, &s(&["--yes"]), &env, Some(&none), &[other_profile(harness, None)], &host);
        assert_eq!(reason(&plan), Reason::NoCellIdentity, "{harness}");
        assert!(plan.runs_vendor_steps(), "{harness}: typed keys keeps the vendor's own steps");
    }
    // A blank brief is none, from a door or built by hand.
    for blank in ["", "  \n\t"] {
        assert_eq!(reason(&grok_plan(&grok_line(), &env, &pane(Some(blank)), grok_profile(flag_route()), &host)), Reason::NoCellIdentity, "{blank:?}");
    }
    assert!(for_door_a("hb", Some("grok"), "ws-1", Some(" \n".into()), None).is_some_and(|p| p.identity_brief.is_none()), "a door drops a blank brief");
    // Headless too (a heartbeat or a wake with no identity).
    assert_eq!(reason(&grok_plan(&grok_line(), &env, &pane(None), grok_profile(flag_route()), &host)), Reason::NoCellIdentity);
    assert_eq!(host.box_read.get(), 0, "the link, the pane binary and the vendor CLI are never asked");
    assert!(host.resolved.borrow().is_empty());
    // The settings still come first: off stays off.
    let mut off = FakeHost::up();
    off.on = false;
    assert_eq!(reason(&grok_plan(&grok_line(), &env, &none, grok_profile(flag_route()), &off)), Reason::DefaultOff);
}

#[test]
fn vendor_arguments_the_profile_does_not_map_keep_typed_keys() {
    let env = HashMap::new();
    let host = FakeHost::up();
    let p = pane(Some(BRIEF));
    let extras: Vec<Vec<&str>> = vec![vec!["-r", "abc"], vec!["--continue"], vec!["fix the build"], vec!["--print"], vec!["/tmp/example"], vec!["--mcp-config", "m.json"]];
    for extra in extras {
        let mut args = grok_line();
        args.extend(s(&extra));
        assert_eq!(reason(&grok_plan(&args, &env, &p, grok_profile(flag_route()), &host)), Reason::VendorArgs, "{extra:?}");
    }
    assert_eq!(host.box_read.get(), 0);
}

/// A Grok profile that maps the resume flag (the shipped one does, S5b).
fn grok_resuming() -> Profile {
    let mut p = grok_profile(flag_route());
    p.vendor_line.resume_flag = Some("--resume".into());
    p
}

/// A Grok vendor session id (a UUID, as the shape rule wants for grok).
const G7: &str = "7d1e2f3a-4b5c-4d6e-8f70-81a2b3c4d5e6";

/// A resume line, as door A composes it from the resolver's resume args.
fn resume_line(id: &str) -> Vec<String> {
    s(&["--always-approve", "-m", "grok-4", "--rules", BRIEF, "--resume", id])
}

/// S5b, the resume launch: the plan accounts `--resume <id>`, the
/// LaunchSpec carries the id for the pane to load by protocol, and the
/// raw lines lose it (the raw CLI resumes with `raw_resume_argv` and the
/// id the pane holds). The gate decides first; a profile with no resume
/// flag keeps typed keys as `resume`, never `vendor_args`.
#[test]
fn a_resume_line_goes_to_the_pane_with_its_vendor_id_in_the_spec() {
    let env = HashMap::new();
    let p = pane(Some(BRIEF));
    let open = Gates { resume_taken: true, ..BUILT };
    let host = FakeHost::up();
    let st = start(run(open, "grok", &resume_line(G7), &env, Some(&p), &[grok_resuming()], &host));
    assert_eq!(st.spec.resume_vendor_session_id.as_deref(), Some(G7), "the id the pane loads");
    assert_eq!(st.spec.raw_argv, s(&[VENDOR, "--always-approve", "-m", "grok-4", "--rules", BRIEF]), "no resume on the raw line");
    assert_eq!(st.spec.raw_resume_argv, Some(s(&[VENDOR, "--always-approve", "-m", "grok-4", "--rules", BRIEF, "--resume", "{session_id}"])));
    assert!(!st.spec.protocol_argv.iter().any(|a| a == G7 || a == "--resume"), "never on the protocol line");
    let a = account("grok", &resume_line(G7), &grok_resuming().vendor_line, Some(BRIEF)).unwrap();
    assert_eq!(a.resume, Some((5, G7.to_owned())));

    let host = FakeHost::up();
    let closed = run(BUILT, "grok", &resume_line(G7), &env, Some(&p), &[grok_resuming()], &host);
    assert_eq!(reason(&closed), Reason::Resume, "the gate closed");
    let unmapped = run(open, "grok", &resume_line(G7), &env, Some(&p), &[grok_profile(flag_route())], &host);
    assert_eq!(reason(&unmapped), Reason::Resume, "no resume flag in the profile: typed keys resumes it");
    for bad in [vec!["--resume"], vec!["--resume", "-x"], vec!["--resume", G7, "--resume", G7], vec!["--resume", G7, "--session-id", PREMINT]] {
        let mut line = s(&["--always-approve", "--rules", BRIEF]);
        line.extend(s(&bad));
        assert_eq!(reason(&run(open, "grok", &line, &env, Some(&p), &[grok_resuming()], &host)), Reason::Resume, "{bad:?}");
    }
    // An id not of the vendor's shape is never the pane's to load (a flag,
    // shell or `.cmd` launcher metacharacters, an over-long id, a non-UUID
    // for grok).
    let long = "a".repeat(257);
    for bad in ["-rf", "x&y", "x|y", "x<y", "x>y", "x^y", "x%y", "x\"y", long.as_str(), "vendor-7"] {
        assert_eq!(account("grok", &resume_line(bad), &grok_resuming().vendor_line, Some(BRIEF)).map(|a| a.resume), Err(5), "{bad:?}");
        assert!(account("agy", &resume_line(bad), &grok_resuming().vendor_line, Some(BRIEF)).is_err(), "{bad:?}: agy's ids are UUIDs too");
        assert_eq!(account("pi", &resume_line(bad), &grok_resuming().vendor_line, Some(BRIEF)).is_ok(), bad == "vendor-7", "{bad:?}: only a UUID-less vendor takes a plain id");
        assert_eq!(reason(&run(open, "grok", &resume_line(bad), &env, Some(&p), &[grok_resuming()], &host)), Reason::Resume, "{bad:?}: never a pane start");
    }
    assert_eq!(host.box_read.get(), 0, "decided before the box is asked");
    let off = FakeHost { on: false, ..FakeHost::up() };
    assert_eq!(reason(&run(open, "grok", &resume_line("v"), &env, Some(&p), &[grok_resuming()], &off)), Reason::DefaultOff, "off stays off");
}

/// The shipped profiles' resume flag is the provider's own resume grammar,
/// the one typed keys builds a resume line with (`provider_resume`), so
/// the line the resolver builds is the line the plan maps. This is the pin
/// on the resume flag's two sources: `account()` reads the profile's flag,
/// `resumes()` reads provider_resume's grammar, and on every shipped
/// profile both read the resolver's line as a resume of the same id, so
/// `Launch.resume` and the LaunchSpec's id always agree.
#[test]
fn each_profiles_resume_flag_is_its_providers_resume_grammar() {
    let mut checked = 0;
    for p in k5_agent_profiles::all() {
        let Some(flag) = p.vendor_line.resume_flag.as_deref() else { continue };
        let r = provider_resume_for_provider(&p.harness).unwrap_or_else(|| panic!("{}: a provider_resume entry", p.harness));
        assert!(matches!(r.grammar, ResumeGrammar::Flag(f) if f == flag), "{}: {:?}", p.harness, r.grammar);
        let built = r.resume_args(&s(&["--always-approve"]), G7);
        assert!(resumes(&p.harness, &built), "{}: the plan reads it as a resume (`resumes`, provider_resume's grammar)", p.harness);
        assert_eq!(account(&p.harness, &built, &p.vendor_line, None).unwrap().resume, Some((1, G7.to_owned())), "{}", p.harness);
        checked += 1;
    }
    assert!(checked >= 1, "grok's profile maps the resume flag");
}

/// An ask-mode launch keeps typed keys, so every LaunchSpec built
/// says never.
#[test]
fn an_ask_mode_launch_keeps_typed_keys_until_s7() {
    let env = HashMap::new();
    let host = FakeHost::up();
    let p = pane(Some(BRIEF));
    let ask = s(&["-m", "grok-4", "--rules", BRIEF]);
    assert_eq!(reason(&grok_plan(&ask, &env, &p, grok_profile(flag_route()), &host)), Reason::AskMode);
    assert_eq!(start(grok_plan(&grok_line(), &env, &p, grok_profile(flag_route()), &host)).spec.approval_mode, ApprovalMode::Never);
}

#[test]
fn the_box_is_checked_last_link_then_binary_then_the_vendor_cli_and_the_guard() {
    let env = HashMap::new();
    let p = pane(Some(BRIEF));
    let go = |host: &FakeHost| reason(&grok_plan(&grok_line(), &env, &p, grok_profile(flag_route()), host));
    let mut host = FakeHost::up();
    host.link = false;
    host.pane = Err("no_binary: x".into());
    assert_eq!(go(&host), Reason::LinkUnavailable);
    host.link = true;
    assert_eq!(go(&host), Reason::NoBinary);
    host.pane = Ok(PathBuf::from(PANE));
    host.vendor = Err("`grok` is not installed".into());
    assert_eq!(go(&host), Reason::NoVendorCli);
    host.vendor = Ok(PathBuf::from(VENDOR));
    host.guard = Err("refusing: the pane is not in a shim dir".into());
    assert_eq!(go(&host), Reason::NoVendorCli, "the guard refuses the pane");
}

#[test]
fn a_relative_vendor_path_or_pane_binary_keeps_typed_keys() {
    let env = HashMap::new();
    let p = pane(Some(BRIEF));
    let go = |host: &FakeHost| reason(&grok_plan(&grok_line(), &env, &p, grok_profile(flag_route()), host));
    for rel in ["./grok", "bin/grok", "grok"] {
        let mut host = FakeHost::up();
        host.vendor = Ok(PathBuf::from(rel));
        assert_eq!(go(&host), Reason::NoVendorCli, "vendor path {rel}");
    }
    for rel in ["./k5-agent", "bin/k5-agent"] {
        let mut host = FakeHost::up();
        host.pane = Ok(PathBuf::from(rel));
        assert_eq!(go(&host), Reason::NoBinary, "pane binary {rel}");
    }
}
/// While 0359 isn't applied (its soft failure is retried every minute), a
/// launch stays in typed keys with that reason: a pane couldn't record a
/// delivery.
#[test]
fn a_message_log_not_yet_upgraded_keeps_the_launch_in_typed_keys() {
    let env = HashMap::new();
    let p = pane(Some(BRIEF));
    let mut host = FakeHost::up();
    host.msg_log = false;
    assert_eq!(reason(&grok_plan(&grok_line(), &env, &p, grok_profile(flag_route()), &host)), Reason::MsgLogUpgrading);
    host.msg_log = true;
    let _ = start(grok_plan(&grok_line(), &env, &p, grok_profile(flag_route()), &host));
}

// ── the pane start ─────────────────────────────────────────────────────

#[test]
fn the_bare_line_names_the_harness_and_session_and_nothing_else() {
    let env = HashMap::new();
    let host = FakeHost::up();
    let st = start(grok_plan(&grok_line(), &env, &pane(Some(BRIEF)), grok_profile(flag_route()), &host));
    assert_eq!(st.exec_program, PANE);
    assert_eq!(st.exec_args, ["run", "--harness", "grok", "--session", SID]);
    assert_eq!(k5_agent_link::LaunchArgs::from_argv(&st.exec_args).unwrap().session, SID);
    assert!(!st.exec_args.iter().any(|a| a == "--headless"), "the pane always draws (S4b)");
    assert_eq!(st.provider, "grok");
    assert_eq!(host.resolved.borrow().as_slice(), ["grok"], "the launch's own program is resolved");
}

/// The vendor's absolute path is `argv[0]` of all five lines;
/// the launch's own program is what is resolved, not the profile's literal.
#[test]
fn every_command_line_starts_with_the_resolved_vendor_path() {
    let env = HashMap::new();
    let host = FakeHost::up();
    let facts_program = "/home/example/bin/grok";
    let profiles = [grok_profile(flag_route())];
    let p = pane(Some(BRIEF));
    let st = start(run(BUILT, facts_program, &grok_line(), &env, Some(&p), &profiles, &host));
    assert_eq!(host.resolved.borrow().as_slice(), [facts_program]);
    let spec = &st.spec;
    let lines = [
        Some(spec.protocol_argv.clone()),
        spec.profile.never_ask_argv.clone(),
        Some(spec.raw_argv.clone()),
        spec.raw_resume_argv.clone(),
        spec.login_argv.clone(),
    ];
    for (i, l) in lines.iter().enumerate() {
        let l = l.as_ref().unwrap_or_else(|| panic!("line {i} is there"));
        assert_eq!(l[0], VENDOR, "line {i}: {l:?}");
    }
}

/// Route (c): the flag and the brief sit just before the named token in
/// both protocol lines; the raw lines keep the typed-keys line with the
/// brief; the LaunchSpec carries no brief field.
#[test]
fn the_flag_route_writes_the_brief_into_both_protocol_lines() {
    let env = HashMap::new();
    let host = FakeHost::up();
    let st = start(grok_plan(&grok_line(), &env, &pane(Some(BRIEF)), grok_profile(flag_route()), &host));
    let spec = st.spec;
    assert_eq!(spec.protocol_argv, s(&[VENDOR, "--rules", BRIEF, "agent", "stdio"]));
    assert_eq!(spec.profile.never_ask_argv, Some(s(&[VENDOR, "--rules", BRIEF, "agent", "--always-approve", "stdio"])));
    assert_eq!(spec.identity_brief, None, "route (c) needs no brief field");
    assert_eq!(spec.profile.sign_in_argv, Some(s(&[VENDOR, "agent", "stdio"])), "a sign-in line without the brief");
    assert_eq!(spec.needs_contract(), 2, "a pane below contract 2 would show the brief at sign-in");
    assert_eq!(spec.raw_argv, s(&[VENDOR, "--always-approve", "-m", "grok-4", "--session-id", PREMINT, "--rules", BRIEF]));
    assert_eq!(
        spec.raw_resume_argv,
        Some(s(&[VENDOR, "--always-approve", "-m", "grok-4", "--rules", BRIEF, "--resume", "{session_id}"])),
        "no pre-minted id on a resume"
    );
    assert_eq!(spec.login_argv, Some(s(&[VENDOR, "login", "--device-auth"])));
    assert_eq!(spec.model.as_deref(), Some("grok-4"));
    assert!(!spec.first_prompt_held);
    assert_eq!(spec.resume_vendor_session_id, None);
    assert_eq!(spec.env_set, [("EXAMPLE_NO_UPDATE".to_owned(), "1".to_owned())]);
    assert_eq!(st.brief_hash.as_deref(), Some(brief_hash(BRIEF).as_str()));
    // A launch with no brief never becomes a pane with nothing inserted: it
    // keeps typed keys (S8c).
    let none = grok_plan(&s(&["--always-approve"]), &env, &pane(None), grok_profile(flag_route()), &host);
    assert_eq!(reason(&none), Reason::NoCellIdentity);
}

/// S4b: a launch whose door attached a first prompt is planned on the
/// door's line without it. That line is what the plan accounts (the prompt
/// alone would be an argument the profile doesn't map) and what the raw CLI
/// runs; the LaunchSpec says the prompt is held. The prompt's text never
/// reaches the spec.
#[test]
fn a_first_prompt_is_planned_on_the_doors_line_without_it_and_held() {
    let env = HashMap::new();
    let host = FakeHost::up();
    let mut with_prompt = grok_line();
    with_prompt.push("[from example] a first message".into());
    let alone = grok_plan(&with_prompt, &env, &pane(Some(BRIEF)), grok_profile(flag_route()), &host);
    assert_eq!(reason(&alone), Reason::VendorArgs, "the prompt on the line is an argument the profile doesn't map");
    let held = PaneLaunch { first_prompt_line: Some(grok_line()), ..pane(Some(BRIEF)) };
    let st = start(grok_plan(&with_prompt, &env, &held, grok_profile(flag_route()), &host));
    assert!(st.spec.first_prompt_held, "the door holds the prompt");
    assert_eq!(st.spec.raw_argv, s(&[VENDOR, "--always-approve", "-m", "grok-4", "--session-id", PREMINT, "--rules", BRIEF]), "the raw CLI runs the line without it");
    let json = serde_json::to_string(&st.spec).expect("spec");
    assert!(!json.contains("a first message"), "the prompt's text is nowhere in the spec");
    let plain = start(grok_plan(&grok_line(), &env, &pane(Some(BRIEF)), grok_profile(flag_route()), &host));
    assert!(!plain.spec.first_prompt_held, "no first prompt, nothing held");
}

/// Door B's line lacks the brief (its `durable_args`), so the raw
/// line gets it from the door's word: the raw fallback never loses it.
#[test]
fn a_line_without_the_brief_gets_it_on_the_raw_lines() {
    let env = HashMap::new();
    let host = FakeHost::up();
    let st = start(grok_plan(&s(&["--always-approve"]), &env, &pane(Some(BRIEF)), grok_profile(flag_route()), &host));
    assert_eq!(st.spec.raw_argv, s(&[VENDOR, "--always-approve", "--rules", BRIEF]));
    assert_eq!(st.spec.raw_resume_argv, Some(s(&[VENDOR, "--always-approve", "--rules", BRIEF, "--resume", "{session_id}"])));
}

/// Route (a): the brief rides the LaunchSpec for the protocol's slot, and
/// the protocol lines are the profile's own.
#[test]
fn the_slot_route_carries_the_brief_in_the_launch_spec() {
    let env = HashMap::new();
    let host = FakeHost::up();
    let route = Some(serde_json::json!({"acp_system_prompt": "append"}));
    let st = start(grok_plan(&grok_line(), &env, &pane(Some(BRIEF)), grok_profile(route), &host));
    assert_eq!(st.spec.identity_brief.as_ref().map(IdentityBrief::expose), Some(BRIEF));
    assert_eq!(st.spec.protocol_argv, s(&[VENDOR, "agent", "stdio"]));
    assert_eq!(st.spec.open_params(PathBuf::from("/w")).identity_brief.as_ref().map(IdentityBrief::expose), Some(BRIEF));
    assert_eq!(st.spec.profile.sign_in_argv, None, "the protocol line carries no brief");
    assert_eq!(st.spec.needs_contract(), 2, "a pane below contract 2 would drop the brief");
}

/// No debug print of the plan, its start or its LaunchSpec shows the brief.
#[test]
fn the_plan_debug_never_prints_the_brief() {
    let env = HashMap::new();
    let host = FakeHost::up();
    for route in [flag_route(), Some(serde_json::json!({"acp_system_prompt": "append"}))] {
        let plan = grok_plan(&grok_line(), &env, &pane(Some(BRIEF)), grok_profile(route), &host);
        let s = format!("{plan:?}");
        assert!(!s.contains("example cell") && !s.contains("example-ws"), "{s}");
    }    // The facts hold the env (tokens) and the args (the brief).
    let mut env = HashMap::new();
    env.insert("K2_HOOK_TOKEN".to_owned(), "a-token-value".to_owned());
    let p = pane(Some(BRIEF));
    let args = grok_line();
    let facts = Facts { session_id: SID, program: Some("grok"), args: &args, env: &env, pane: Some(&p), isolation: None };
    let s = format!("{facts:?}");
    assert!(!s.contains("a-token-value") && !s.contains("example cell"), "{s}");
    assert!(s.contains("K2_HOOK_TOKEN") && s.contains("<7 args>"), "{s}");
}

// ── credentials ─────────────────────────────────────────────

/// A name the launch's own env sets (the person's API-token login) is kept
/// for the vendor's child; the same name only the daemon's environment has
/// is removed.
#[test]
fn a_remove_name_is_kept_only_when_the_launch_sets_it() {
    let host = FakeHost::up();
    let p = pane(Some(BRIEF));
    let mut wallet = HashMap::new();
    wallet.insert("XAI_API_KEY".to_owned(), "the person's own key".to_owned());
    let kept = start(grok_plan(&grok_line(), &wallet, &p, grok_profile(flag_route()), &host));
    assert_eq!(kept.spec.env_remove, ["EXAMPLE_OTHER_KEY"], "the wallet's key survives");
    assert!(!format!("{kept:?}").contains("the person's own key"), "no value is read or printed");
    let removed = start(grok_plan(&grok_line(), &HashMap::new(), &p, grok_profile(flag_route()), &host));
    assert_eq!(removed.spec.env_remove, ["XAI_API_KEY", "EXAMPLE_OTHER_KEY"], "inherited from the daemon only: removed");
    assert_eq!(env_remove_for(&s(&["A", "B"]), &HashMap::from([("B".to_owned(), String::new())])), ["A"]);
}

/// A launch whose environment holds a secret, by the door's word, keeps
/// typed keys with its own reason, after the settings, and nothing of the
/// box is read.
#[test]
fn a_launch_with_a_secret_in_its_env_keeps_typed_keys() {
    let env = HashMap::new();
    let host = FakeHost::up();
    let p = pane(Some(BRIEF)).with_env(s(&["EXAMPLE_FLAG"]), true);
    assert_eq!(reason(&grok_plan(&grok_line(), &env, &p, grok_profile(flag_route()), &host)), Reason::VaultEnv);
    assert_eq!(host.box_read.get(), 0, "decided before the box");
    let off = FakeHost { on: false, ..FakeHost::up() };
    assert_eq!(reason(&grok_plan(&grok_line(), &env, &p, grok_profile(flag_route()), &off)), Reason::DefaultOff, "off stays off");
    let plain = pane(Some(BRIEF)).with_env(s(&["EXAMPLE_FLAG"]), false);
    assert!(matches!(grok_plan(&grok_line(), &env, &plain, grok_profile(flag_route()), &host), Plan::Pane(_)));
}

/// The door's names: the launch's own, kept only where the door left the
/// launch's value.
#[test]
fn the_launch_env_names_are_those_the_door_left_as_they_were() {
    let before = HashMap::from([("A".to_owned(), "1".to_owned()), ("B".to_owned(), "2".to_owned()), ("C".to_owned(), "3".to_owned())]);
    let after = HashMap::from([("A".to_owned(), "1".to_owned()), ("B".to_owned(), "the door's".to_owned()), ("D".to_owned(), "4".to_owned())]);
    assert_eq!(launch_env_names(&before, &after), ["A"]);
}

/// [`crate::pane::launch_env::build`] on `child` for a launch whose own
/// names are `launch_env`'s (a preset's), with the claim `"the claim"`.
fn build_env(child: &mut HashMap<String, String>, launch_env: &HashMap<String, String>, spec: &mut LaunchSpec, fence: bool) -> crate::pane::launch_env::Built {
    let sources = crate::pane::launch_env::LaunchEnv { preset: launch_env.keys().cloned().collect(), ..Default::default() };
    let inputs = crate::pane::launch_env::Inputs {
        sources: &sources,
        values: launch_env,
        claim: "the claim",
        isolation: crate::pane::launch_env::Isolation { fence, identity: fence },
        inherited: &|_| false,
    };
    crate::pane::launch_env::build(&inputs, child, spec)
}

/// The launch's own env leaves the pane's process and rides the LaunchSpec
/// to the vendor's child: a value the spawn changed stays, the claim's
/// names never move, and the profile's own `env_set` keeps its value.
#[test]
fn the_launch_env_moves_to_the_vendor_child_only() {
    let launch_env = HashMap::from([
        ("EXAMPLE_PRESET_FLAG".to_owned(), "on".to_owned()),
        ("EXAMPLE_NO_UPDATE".to_owned(), "0".to_owned()),
        ("PATH".to_owned(), "/opt/example/bin".to_owned()),
        (sessions_claim_name(), "the person's".to_owned()),
    ]);
    let mut child = launch_env.clone();
    child.insert("PATH".into(), "/opt/k2/bin:/opt/example/bin".into());
    child.insert("K2_HOOK_SOCK".into(), "/run/example.sock".into());
    let mut spec = start(grok_plan(&grok_line(), &HashMap::new(), &pane(Some(BRIEF)), grok_profile(flag_route()), &FakeHost::up())).spec;
    let built = build_env(&mut child, &launch_env, &mut spec, false);
    assert_eq!(built.moved, ["EXAMPLE_NO_UPDATE", "EXAMPLE_PRESET_FLAG"]);
    assert!(!child.contains_key("EXAMPLE_PRESET_FLAG") && !child.contains_key("EXAMPLE_NO_UPDATE"), "not on the pane's own process");
    assert_eq!(child.get("PATH").map(String::as_str), Some("/opt/k2/bin:/opt/example/bin"), "the spawn changed it: its own");
    assert_eq!(child.get(&sessions_claim_name()).map(String::as_str), Some("the claim"), "the claim never moves");
    assert!(child.contains_key("K2_HOOK_SOCK"), "not the launch's: stays");
    assert_eq!(
        spec.env_set,
        [("EXAMPLE_PRESET_FLAG".to_owned(), "on".to_owned()), ("EXAMPLE_NO_UPDATE".to_owned(), "1".to_owned())],
        "the launch's first, then the profile's, whose value wins"
    );
}

/// The allow-list for `env_set`: K5's own names never, the claim's never,
/// and inside the fence never one the fence sets or drops.
#[test]
fn env_set_takes_only_what_the_allow_list_allows() {
    use crate::pane::launch_env::{env_set_allows, Isolation, Refused};
    let open = Isolation::default();
    let fenced = Isolation { fence: true, identity: true };
    assert_eq!(env_set_allows("EXAMPLE_FLAG", fenced), Ok(()));
    assert_eq!(env_set_allows("TMPDIR", open), Ok(()), "no fence: an ordinary name");
    for n in ["TMPDIR", "SSH_AUTH_SOCK", "DBUS_SESSION_BUS_ADDRESS", "CARGO_HOME", "npm_config_cache_dir"] {
        assert_eq!(env_set_allows(n, fenced), Err(Refused::Fence), "{n}");
    }
    for n in ["K2_AGENT_CGROUP", "k5_anything", "K2SO_HOME", "K2_AGENT_EXEC_ENV_0"] {
        assert_eq!(env_set_allows(n, open), Err(Refused::Brand), "{n}");
    }
    for n in k2_client::env_names::PANE_CLAIM {
        assert_eq!(env_set_allows(n, open), Err(Refused::Claim), "{n}");
    }
    assert_eq!(env_set_allows("", open), Err(Refused::Malformed));
    assert_eq!(env_set_allows("A=B", open), Err(Refused::Malformed));
}

fn sessions_claim_name() -> String {
    crate::pane::sessions::claim_env_name().to_owned()
}

/// An isolated start carries the program's whole environment as data in the
/// exec helper's own (`agent_fence::helper_env`), built from the
/// child's environment once the launch's is out of it (`DaemonPtySession::
/// spawn`): the launch's variables are in neither the helper's own nor the
/// program's entries, and the claim is one program entry, never a variable
/// of the helper's.
#[test]
fn an_isolated_pane_start_carries_the_claim_to_the_pane_and_never_the_launch_env() {
    let launch_env = HashMap::from([
        ("EXAMPLE_PRESET_FLAG".to_owned(), "on".to_owned()),
        ("EXAMPLE_NO_UPDATE".to_owned(), "0".to_owned()),
    ]);
    let mut child = launch_env.clone();
    child.insert("TERM".into(), "xterm-256color".into());
    let mut spec = start(grok_plan(&grok_line(), &HashMap::new(), &pane(Some(BRIEF)), grok_profile(flag_route()), &FakeHost::up())).spec;
    build_env(&mut child, &launch_env, &mut spec, true);
    let program: std::collections::BTreeMap<String, String> = child.into_iter().collect();
    let helper = crate::agent_fence::helper_env("{}", &program, |_| None);
    let claim = sessions_claim_name();
    assert!(!helper.contains_key(&claim), "the claim is no variable of the helper's: {:?}", helper.keys().collect::<Vec<_>>());
    let entries: Vec<&String> = helper.iter().filter(|(k, _)| k.starts_with(crate::agent_fence::ENV_ENTRY)).map(|(_, v)| v).collect();
    assert_eq!(entries.len(), program.len(), "every program variable is one entry");
    assert_eq!(entries.iter().filter(|v| v.starts_with(&format!("{claim}="))).count(), 1, "the claim rides the program's environment: {entries:?}");
    for k in ["EXAMPLE_PRESET_FLAG", "EXAMPLE_NO_UPDATE"] {
        assert!(!helper.contains_key(k), "{k} is no helper variable");
        assert!(!entries.iter().any(|v| v.starts_with(&format!("{k}="))), "{k} never reaches the pane: {entries:?}");
        assert!(spec.env_set.iter().any(|(n, _)| n == k), "{k} rides the LaunchSpec");
    }
}

/// The spawn builds the pane's environment once (the claim in, the launch's
/// own out), after the mint and before the isolated start builds the
/// program's environment from it (above).
#[test]
fn the_spawn_moves_the_launch_env_before_the_isolated_start_reads_the_child_env() {
    let src = std::fs::read_to_string(FsPath::new(env!("CARGO_MANIFEST_DIR")).join("src/terminal/daemon_pty.rs")).unwrap();
    // The spawn's first step is its prelude's second half (`finish_child`,
    // which the kessel-term engine shares, after the plan it shares too):
    // the mint, the build and the stored LaunchSpec happen there, before the
    // spawn goes on to the isolated start.
    let fn_body = |sig: &str| {
        let from = src.find(sig).unwrap_or_else(|| panic!("no {sig}"));
        let rest = &src[from..];
        &rest[..rest.find("\n    }\n").unwrap_or_else(|| panic!("{sig} doesn't end"))]
    };
    let spawn = fn_body("pub(crate) fn spawn_planned(mut cfg: DaemonPtyConfig, planned: Planned)");
    let prelude = fn_body("fn finish_child(cfg: &DaemonPtyConfig, planned: Planned)");
    let at = |body: &str, n: &str| body.find(n).unwrap_or_else(|| panic!("no {n}"));
    let mint = at(prelude, "crate::pane::sessions::mint_claim(&sid_text)");
    let built = at(prelude, "crate::pane::launch_env::build(&inputs, &mut child_env, &mut spec)");
    let stored = at(prelude, "crate::pane::sessions::store_launch_spec(&sid_text, claim.as_str(), &spec)");
    let prepared = at(spawn, "Self::finish_child(&cfg, planned)?");
    let isolated = at(spawn, "Self::isolate_child(&cfg, shell, child_env, pane_spec.as_ref(), pane_guard.is_some(), device_ok)?");
    let isolate = fn_body("fn isolate_child(");
    let program_env = at(isolate, "let program_env = {");
    let wrap = at(isolate, "crate::agent_cgroup::wrap_with(iso, program, args, harness, &program_env, device_ok)");
    let helper = at(isolate, "child_env = wrapped.env.into_iter().collect();");
    let hold = at(isolate, "crate::agent_pty_hold::record(k);");
    assert!(mint < built && built < stored, "in the prelude: mint, build, LaunchSpec stored");
    assert!(prepared < isolated && program_env < wrap && wrap < helper, "the prelude, then program env, wrap, helper env");
    assert!(prepared < isolated && helper > hold, "the LaunchSpec is stored (in the prelude) before the hold is recorded");

    assert_eq!(src.matches("sessions::set_launch_spec(").count(), 0, "the spawn stores only under its claim");
    assert_eq!(src.matches("launch_env::build(").count(), 1, "one build, in the spawn");
    assert!(!spawn.contains("claim_env_name().to_string(), claim") && !prelude.contains("claim_env_name().to_string(), claim"), "the claim goes in only through the build");
}

// ── the vendor-only steps ───────────────────────────────────

/// Codex's version note, `--no-daemon` and tab marker, and Claude's
/// process-name link never run for a pane launch; they do for typed keys.
#[test]
fn the_vendor_steps_are_skipped_for_a_pane_launch_of_codex_or_claude() {
    let env = HashMap::new();
    let host = FakeHost::up();
    let p = pane(Some(BRIEF));
    for harness in ["codex", "claude"] {
        // Both need a route for the door's brief to take the pane.
        let route = Some(serde_json::json!({"acp_system_prompt": "append"}));
        let plan = run(BUILT, harness, &s(&["--yes"]), &env, Some(&p), &[other_profile(harness, route.clone())], &host);
        assert!(matches!(plan, Plan::Pane(_)), "{harness}: {plan:?}");
        assert!(!plan.runs_vendor_steps(), "{harness}");
        let typed = run(CLOSED, harness, &s(&["--yes"]), &env, Some(&p), &[other_profile(harness, route)], &host);
        assert!(typed.runs_vendor_steps(), "{harness}: typed keys keeps them");
    }
    assert!(Plan::NotConsidered.runs_vendor_steps());
}

// ── the log helpers ────────────────────────────────────────────────────

#[test]
fn the_brief_is_logged_as_twelve_hex_of_its_sha256() {
    let h = brief_hash(BRIEF);
    assert_eq!(h.len(), 12);
    assert!(h.bytes().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(brief_hash("abc"), "ba7816bf8f01", "sha256(abc)");
    let args = s(&["--always-approve", "--rules", BRIEF]);
    let red = redact_brief(&args, BRIEF);
    assert_eq!(red[1], "--rules");
    assert_eq!(red[2], format!("<brief sha256:{h}>"));
    let joined = s(&["--rules", &format!("mine\n\n{BRIEF}")]);
    assert_eq!(redact_brief(&joined, BRIEF)[1], format!("mine\n\n<brief sha256:{h}>"));
    assert_eq!(redact_brief(&args, ""), args);
}

#[test]
fn a_test_override_opens_the_gates_and_ends_with_its_guard() {
    let _env = crate::test_env::lock();
    let real = k5_agent_profiles::for_harness("grok");
    assert_eq!(gates(), Gates::CURRENT);
    assert_eq!(profile_for("grok"), real, "the crate's own profile");
    {
        let mine = grok_profile(Some(serde_json::json!({"acp_system_prompt": "append"})));
        let _o = TestOverride::set(Gates::ALL_OPEN, vec![mine.clone()]);
        assert_eq!(gates(), Gates::ALL_OPEN);
        assert_eq!(profile_for("grok"), Some(mine), "the test's");
        assert!(profile_for("agy").is_none(), "only the test's profiles");
    }
    assert_eq!(gates(), Gates::CURRENT);
    assert_eq!(profile_for("grok"), real);
    // Nested: the inner one's drop puts back the outer one.
    {
        let outer = grok_profile(Some(serde_json::json!({"acp_system_prompt": "append"})));
        let _o = TestOverride::set(BUILT, vec![outer.clone()]);
        {
            let _i = TestOverride::set(CLOSED, vec![grok_profile(None)]);
            assert_eq!(gates(), CLOSED);
            assert_eq!(profile_for("grok").unwrap().identity_route, None);
        }
        assert_eq!(gates(), BUILT, "the outer override holds again");
        assert_eq!(profile_for("grok"), Some(outer));
    }
    assert_eq!(gates(), Gates::CURRENT);
}

// ── the spawn-site check ───────────────────────────────────

/// The script beside `pane-dep-guard.sh`, under cargo: its selftest shows
/// each refusal first (a new site, a second call, a stale entry, a verdict
/// the code contradicts, a misplaced bypass, a caller of the dead
/// tombstone, a test site listed as code), then the real tree against its
/// list. Unix only (bash); it fails, never skips, without bash or python3.
#[cfg(unix)]
#[test]
fn the_spawn_site_check_passes_and_fails_first() {
    for tool in ["bash", "python3"] {
        let found = std::process::Command::new(tool).arg("--version").output();
        assert!(
            found.as_ref().is_ok_and(|o| o.status.success()),
            "the spawn-site check needs {tool} on PATH, and this test fails without it: {found:?}"
        );
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = std::process::Command::new("bash")
        .arg(root.join("scripts/ci/pane-spawn-sites.sh"))
        .arg("selftest")
        .output()
        .expect("run bash");
    let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "pane-spawn-sites.sh selftest failed:\n{text}");
    assert!(text.contains("the real tree matches its list"), "{text}");
}

/// An isolation as the spawn path builds it (`agent_cgroup::intent`), by
/// hand: `identity` and `fence` set as asked.
fn isolation(identity: bool, fence: bool) -> crate::agent_cgroup::SessionIsolation {
    crate::agent_cgroup::SessionIsolation {
        ws: "ws-1".into(),
        identity,
        root_placed: false,
        fence,
        workspace: Some(PathBuf::from("/w/example")),
        start: None,
        scope: None,
        secrets_dir: None,
        profile_reads: Vec::new(),
        given: Default::default(),
        record: false,
    }
}

/// S5a: a session inside its workspace's isolation fence keeps typed keys
/// (`fenced`), decided before the box is asked anything and so before any
/// mint, for every provider; identity-only isolation keeps the pane.
/// `fenced` comes after `resume` and the settings, and before
/// `no_cell_identity` and `no_identity_route`.
#[test]
fn a_fenced_session_keeps_typed_keys_and_identity_only_keeps_the_pane() {
    let env = HashMap::new();
    let p = pane(Some(BRIEF));
    let fence = isolation(true, true);
    let fence_only = isolation(false, true);
    let identity = isolation(true, false);
    let grok = |iso: Option<&crate::agent_cgroup::SessionIsolation>, p: &PaneLaunch, profile: Profile, host: &FakeHost| {
        run_isolated(BUILT, "grok", &grok_line(), &env, Some(p), &[profile], host, iso)
    };
    for iso in [&fence, &fence_only] {
        let host = FakeHost::up();
        let plan = grok(Some(iso), &p, grok_profile(flag_route()), &host);
        assert_eq!(plan, Plan::TypedKeys(Decision::typed(Reason::Fenced)), "{iso:?}");
        assert!(plan.runs_vendor_steps());
        assert_eq!(host.box_read.get(), 0, "the link, the pane binary and the vendor CLI are never asked");
        assert!(host.resolved.borrow().is_empty());
        for harness in ["agy", "codex"] {
            let plan = run_isolated(BUILT, harness, &s(&["--yes"]), &env, Some(&p), &[other_profile(harness, None)], &host, Some(iso));
            assert_eq!(reason(&plan), Reason::Fenced, "{harness}");
        }
    }
    // Identity only: the helper exec()s, the PTY child is the pane.
    let host = FakeHost::up();
    let st = start(grok(Some(&identity), &p, grok_profile(flag_route()), &host));
    assert_eq!(st.decision.reason, Reason::ProviderOn, "identity-only isolation keeps the pane");
    assert_eq!(start(grok(None, &p, grok_profile(flag_route()), &FakeHost::up())).decision.reason, Reason::ProviderOn, "no isolation: the pane");
    // The order.
    let host = FakeHost::up();
    assert_eq!(reason(&grok(Some(&fence), &pane(None), grok_profile(flag_route()), &host)), Reason::Fenced, "before no_cell_identity");
    assert_eq!(reason(&grok(Some(&fence), &p, grok_profile(None), &host)), Reason::Fenced, "before no_identity_route");
    assert_eq!(reason(&grok(Some(&identity), &pane(None), grok_profile(None), &host)), Reason::NoCellIdentity, "identity only: the next reason");
    let off = FakeHost { on: false, ..FakeHost::up() };
    assert_eq!(reason(&grok(Some(&fence), &p, grok_profile(flag_route()), &off)), Reason::DefaultOff, "off stays off");
    let ws_off = FakeHost { over: Override::Off, ..FakeHost::up() };
    assert_eq!(reason(&grok(Some(&fence), &p, grok_profile(flag_route()), &ws_off)), Reason::WorkspaceOff);
    let closed = run_isolated(CLOSED, "grok", &grok_line(), &env, Some(&p), &[grok_profile(flag_route())], &FakeHost::up(), Some(&fence));
    assert_eq!(reason(&closed), Reason::Unsupported, "the gate first");
}

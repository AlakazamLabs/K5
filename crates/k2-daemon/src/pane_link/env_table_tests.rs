//! One table over every source of a pane launch's environment (a role
//! file, a preset, a person, the LLM login wallet, the vault, the daemon's
//! own, the claim and its aliases), each fenced and not (S8b). Each cell runs
//! the real path: the door's word ([`super::door_launch_env`]), the plan (typed
//! keys for a secret), the one build ([`k2_core::pane::launch_env::build`]), the
//! exec helper's environment ([`k2_core::agent_fence::helper_env`]) and the
//! fence's view ([`k2_core::agent_cgroup::view_env`],
//! [`k2_core::agent_fence::given_names`]). It asserts what ends up in `env_set`,
//! `env_remove`, the pane's own environment and the helper's. Every value is
//! made up.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use k2_core::pane::launch::{plan, Facts, Host, Plan};
use k2_core::pane::launch_env::{build, Inputs, Isolation};
use k2_core::pane::toggle::{Gates, Override, Reason};

use super::{door_launch_env, DoorEnv};

const SID: &str = "00000000-0000-4000-8000-0000000000e1";
const BRIEF: &str = "example cell (this session)\nworkspace: example-ws";
const CLAIM: &str = "the-claim-this-spawn-minted";
const STALE: &str = "a-stale-claim";

struct TableHost;

impl Host for TableHost {
    fn workspace_override(&self, _: &str) -> Override {
        Override::Inherit
    }
    fn provider_on(&self, _: &str) -> bool {
        true
    }
    fn link_available(&self) -> bool {
        true
    }
    fn pane_binary(&self) -> Result<PathBuf, String> {
        Ok(PathBuf::from("/opt/example/helpers/example-agent"))
    }
    fn resolve_vendor(&self, _: &str) -> Result<PathBuf, String> {
        Ok(PathBuf::from("/opt/example/bin/grok"))
    }
    fn guard_pane(&self, p: &Path) -> Result<String, String> {
        Ok(p.display().to_string())
    }
}

/// Where a row's variables come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Src {
    RoleFile,
    Preset,
    Owner,
    WalletKey,
    WalletHome,
    Vault,
    Inherited,
}

/// Where a row's variables end up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum In {
    /// `env_set` only, with the launch's value: never the pane's own
    /// environment, never a helper entry.
    EnvSet,
    /// Nowhere: not in `env_set`, not on the pane, not a helper entry.
    Out,
    /// The pane's own environment as the spawn set it (a helper entry inside
    /// the fence), never `env_set`.
    Pane,
    /// Blanked on the pane (an inherited claim alias), never `env_set`.
    Blank,
}

/// The fence's view for a row's harness home.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    /// Not a harness home.
    None,
    /// Given to this session: the view opens it.
    Opens,
    /// Not given and another login's: the fenced start is refused.
    Refused,
}

struct Row {
    what: &'static str,
    src: Src,
    vars: &'static [(&'static str, &'static str)],
    /// Typed keys (`vault_env`): no pane environment is built.
    typed_keys: bool,
    open: In,
    fenced: In,
    view: View,
}

const ROWS: &[Row] = &[
    Row { what: "a role file's own", src: Src::RoleFile, vars: &[("EXAMPLE_ROLE_FLAG", "on")], typed_keys: false, open: In::EnvSet, fenced: In::EnvSet, view: View::None },
    Row {
        what: "a role file setting what the fence sets or drops",
        src: Src::RoleFile,
        vars: &[("TMPDIR", "/tmp/example"), ("SSH_AUTH_SOCK", "/tmp/example-agent.sock"), ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/tmp/example-bus"), ("CARGO_HOME", "/srv/example/.cargo")],
        typed_keys: false,
        open: In::EnvSet,
        fenced: In::Out,
        view: View::None,
    },
    Row { what: "a preset's own", src: Src::Preset, vars: &[("EXAMPLE_PRESET_FLAG", "on"), ("LD_PRELOAD", "/nonexistent/example.so")], typed_keys: false, open: In::EnvSet, fenced: In::EnvSet, view: View::None },
    Row {
        what: "a preset setting the fence's caches",
        src: Src::Preset,
        vars: &[("GOCACHE", "/srv/example/go-build"), ("npm_config_cache_dir", "/srv/example/pnpm")],
        typed_keys: false,
        open: In::EnvSet,
        fenced: In::Out,
        view: View::None,
    },
    Row { what: "a preset setting one of K5's own names", src: Src::Preset, vars: &[("K2_AGENT_CGROUP", "example-mark")], typed_keys: false, open: In::Pane, fenced: In::Pane, view: View::None },
    Row { what: "an Owner-given harness home", src: Src::Owner, vars: &[("CLAUDE_CONFIG_DIR", "/srv/example-slots/claude-a")], typed_keys: false, open: In::EnvSet, fenced: In::EnvSet, view: View::Opens },
    Row { what: "a role file's harness home it wasn't given", src: Src::RoleFile, vars: &[("CODEX_HOME", "/srv/example-slots/codex-b")], typed_keys: false, open: In::EnvSet, fenced: In::EnvSet, view: View::Refused },
    Row { what: "the wallet's API key", src: Src::WalletKey, vars: &[("XAI_API_KEY", "example-wallet-key-value")], typed_keys: true, open: In::Out, fenced: In::Out, view: View::None },
    Row { what: "the wallet's subscription home", src: Src::WalletHome, vars: &[("GROK_HOME", "/srv/example-slots/grok-c")], typed_keys: false, open: In::Pane, fenced: In::Pane, view: View::Opens },
    Row { what: "a vault delivery", src: Src::Vault, vars: &[("EXAMPLE_DB_URL", "postgres://db.example/app")], typed_keys: true, open: In::Out, fenced: In::Out, view: View::None },
    Row {
        what: "a key in a header",
        src: Src::Preset,
        vars: &[("ANTHROPIC_CUSTOM_HEADERS", "x-api-key: sk-ant-api03-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx")],
        typed_keys: true,
        open: In::Out,
        fenced: In::Out,
        view: View::None,
    },
    Row { what: "a proxy with a password", src: Src::Preset, vars: &[("HTTPS_PROXY", "https://example-user:example-pass@proxy.example:8080")], typed_keys: true, open: In::Out, fenced: In::Out, view: View::None },
    Row { what: "a base address with a token", src: Src::Preset, vars: &[("EXAMPLE_BASE_URL", "https://example-token-value@api.example/v1")], typed_keys: true, open: In::Out, fenced: In::Out, view: View::None },
    Row { what: "a bearer credential", src: Src::Preset, vars: &[("EXAMPLE_LLM", "Bearer example-credential-value")], typed_keys: true, open: In::Out, fenced: In::Out, view: View::None },
    Row { what: "a proxy with no credential", src: Src::Preset, vars: &[("HTTPS_PROXY", "https://proxy.example:8080")], typed_keys: false, open: In::EnvSet, fenced: In::EnvSet, view: View::None },
    Row { what: "claim aliases from a preset", src: Src::Preset, vars: &[("K5_PANE_CLAIM", STALE), ("K2SO_PANE_CLAIM", STALE)], typed_keys: false, open: In::Out, fenced: In::Out, view: View::None },
    Row { what: "a claim alias the daemon inherited", src: Src::Inherited, vars: &[("K5_PANE_CLAIM", STALE)], typed_keys: false, open: In::Blank, fenced: In::Blank, view: View::None },
];

/// What one cell came to.
enum Cell {
    Typed(Reason),
    Pane { spec: k5_agent_link::LaunchSpec, pane: HashMap<String, String>, helper: Option<BTreeMap<String, String>>, view: Option<Result<BTreeMap<String, String>, String>> },
}

fn run(row: &Row, fenced: bool, home: &Path, ws: &Path) -> Cell {
    let vars: HashMap<String, String> = row.vars.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
    let mut before = HashMap::new();
    let mut owner = HashMap::new();
    let mut wallet: Vec<(String, String)> = Vec::new();
    let mut vault: Vec<String> = Vec::new();
    let mut inherited: Vec<String> = Vec::new();
    match row.src {
        Src::RoleFile | Src::Preset => before.extend(vars.clone()),
        Src::Owner => {
            before.extend(vars.clone());
            owner.extend(vars.clone());
        }
        Src::WalletKey | Src::WalletHome => wallet.extend(vars.clone()),
        Src::Vault => vault.extend(vars.keys().cloned()),
        Src::Inherited => inherited.extend(vars.keys().cloned()),
    }
    // The door's own additions, then the wallet's and the vault's.
    let mut after = before.clone();
    after.insert("PATH".into(), "/usr/bin:/bin".into());
    after.insert("K2_HOOK_SOCK".into(), "/run/example/cell.sock".into());
    if matches!(row.src, Src::WalletKey | Src::WalletHome | Src::Vault) {
        after.extend(vars.clone());
    }
    let env = door_launch_env(&DoorEnv {
        before: &before,
        after: &after,
        owner: &owner,
        from_role_file: row.src == Src::RoleFile,
        vault_delivered: &vault,
        wallet: &wallet,
        wallet_api_key: row.src == Src::WalletKey,
    });
    let pane = k2_core::pane::launch::for_door_b("example-agent", Some("grok"), "ws-example", false, false, Some(BRIEF.into()), None)
        .expect("an agent tab")
        .with_launch_env(env.clone());
    let args: Vec<String> = ["--always-approve", "--rules", BRIEF].iter().map(|a| (*a).to_owned()).collect();
    let facts = Facts { session_id: SID, program: Some("grok"), args: &args, env: &after, pane: Some(&pane), isolation: None };
    let profile = k2_core::pane::launch::test_grok_with_flag_route();
    let start = match plan(Gates::ALL_OPEN, &facts, &move |h: &str| (h == "grok").then(|| profile.clone()), &TableHost) {
        Plan::TypedKeys(d) => return Cell::Typed(d.reason),
        Plan::Pane(start) => start,
        Plan::NotConsidered => panic!("{}: not considered", row.what),
    };
    let mut spec = start.spec.clone();
    let mut child = after.clone();
    child.insert("TERM".into(), "xterm-256color".into());
    let is_inherited = |n: &str| inherited.iter().any(|i| i == n);
    let inputs = Inputs { sources: &env, values: &after, claim: CLAIM, isolation: Isolation { fence: fenced, identity: fenced }, inherited: &is_inherited };
    build(&inputs, &mut child, &mut spec);
    let program: BTreeMap<String, String> = child.clone().into_iter().collect();
    let helper = fenced.then(|| k2_core::agent_fence::helper_env("{}", &program, |_| None));
    let view = fenced.then(|| {
        let given: BTreeMap<String, String> = if row.view == View::Opens { vars.clone().into_iter().collect() } else { BTreeMap::new() };
        k2_core::agent_fence::given_names(&k2_core::agent_cgroup::view_env(&program, &spec.env_set), &given, "/usr/bin:/bin", home, ws)
    });
    Cell::Pane { spec, pane: child, helper, view }
}

/// The claim the pane reads: the first of the claim's names that is set and
/// not empty, on its own environment or, failing that, inherited.
fn claim_read(pane: &HashMap<String, String>, row: &Row) -> Option<String> {
    k2_core::env_names::PANE_CLAIM.iter().find_map(|n| {
        let inherited = (row.src == Src::Inherited && row.vars.iter().any(|(k, _)| k == n)).then(|| STALE.to_owned());
        pane.get(*n).cloned().or(inherited).filter(|v| !v.is_empty())
    })
}

/// Every cell is checked, and every cell that fails is named at the end
/// (each one's panic is printed as it happens).
#[test]
fn every_source_of_a_pane_launchs_environment_fenced_and_not() {
    let root = std::env::temp_dir().join(format!("pane-env-table-{}", uuid::Uuid::new_v4()));
    let (home, ws) = (root.join("home"), root.join("ws"));
    let mut failed: Vec<String> = Vec::new();
    for row in ROWS {
        for fenced in [false, true] {
            let at = format!("{} ({})", row.what, if fenced { "fenced" } else { "not fenced" });
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check(row, fenced, &at, &home, &ws))).is_err() {
                failed.push(at);
            }
        }
    }
    assert!(failed.is_empty(), "{} of {} cells failed:\n  {}", failed.len(), ROWS.len() * 2, failed.join("\n  "));
}

fn check(row: &Row, fenced: bool, at: &str, home: &Path, ws: &Path) {
    {
        {
            let (spec, pane, helper, view) = match run(row, fenced, home, ws) {
                Cell::Typed(reason) => {
                    assert!(row.typed_keys, "{at}: typed keys ({reason:?}), not the pane");
                    assert_eq!(reason, Reason::VaultEnv, "{at}");
                    return;
                }
                Cell::Pane { spec, pane, helper, view } => (spec, pane, helper, view),
            };
            assert!(!row.typed_keys, "{at}: a secret reached the pane's environment");
            let want = if fenced { row.fenced } else { row.open };
            let entries: Vec<String> = helper.as_ref().map(|h| h.iter().filter(|(k, _)| k.starts_with(k2_core::agent_fence::ENV_ENTRY)).map(|(_, v)| v.clone()).collect()).unwrap_or_default();
            let entry = |k: &str| entries.iter().find(|e| e.starts_with(&format!("{k}="))).cloned();
            for (k, v) in row.vars {
                let set = spec.env_set.iter().find(|(n, _)| n == k).map(|(_, x)| x.as_str());
                match want {
                    In::EnvSet => {
                        assert_eq!(set, Some(*v), "{at}: {k} rides env_set");
                        assert!(!pane.contains_key(*k), "{at}: {k} is on the pane's own environment");
                        assert_eq!(entry(*k), None, "{at}: {k} reaches the helper");
                    }
                    In::Out => {
                        assert_eq!(set, None, "{at}: {k} is in env_set");
                        assert!(!pane.contains_key(*k), "{at}: {k} is on the pane's own environment");
                        assert_eq!(entry(*k), None, "{at}: {k} reaches the helper");
                    }
                    In::Pane => {
                        assert_eq!(set, None, "{at}: {k} is in env_set");
                        assert_eq!(pane.get(*k).map(String::as_str), Some(*v), "{at}: {k} stays on the pane as the spawn set it");
                        if fenced {
                            assert_eq!(entry(*k), Some(format!("{k}={v}")), "{at}: {k} is a helper entry");
                        }
                    }
                    In::Blank => {
                        assert_eq!(set, None, "{at}: {k} is in env_set");
                        assert_eq!(pane.get(*k).map(String::as_str), Some(""), "{at}: {k} is blanked on the pane");
                    }
                }
            }
            // K5's own names are never in env_set, nor (fenced) the fence's.
            for (n, _) in &spec.env_set {
                assert!(k2_core::pane::launch_env::env_set_allows(n, Isolation { fence: fenced, identity: fenced }).is_ok(), "{at}: {n} is in env_set");
            }
            // Inside the fence the vendor's child never gets back what the fence drops.
            for n in k2_core::agent_fence::FENCE_ENV_DROP {
                assert_eq!(spec.env_remove.iter().any(|r| r == n), fenced, "{at}: {n} in env_remove");
            }
            // The claim: on the pane under its one name, read first, a
            // program entry and never a helper variable.
            let claim_name = k2_core::pane::sessions::claim_env_name();
            assert_eq!(pane.get(claim_name).map(String::as_str), Some(CLAIM), "{at}");
            assert_eq!(claim_read(&pane, row).as_deref(), Some(CLAIM), "{at}: the pane reads another claim first");
            if let Some(h) = &helper {
                assert!(!h.contains_key(claim_name), "{at}: the claim is a helper variable");
                assert_eq!(entries.iter().filter(|e| e.starts_with(&format!("{claim_name}="))).count(), 1, "{at}");
            }
            // The fence's view of a harness home.
            match (row.view, view) {
                (_, None) => assert!(!fenced, "{at}"),
                (View::None, Some(v)) => {
                    v.unwrap_or_else(|e| panic!("{at}: the view refused: {e}"));
                }
                (View::Opens, Some(v)) => {
                    let v = v.unwrap_or_else(|e| panic!("{at}: the view refused: {e}"));
                    for (k, x) in row.vars {
                        assert_eq!(v.get(*k).map(String::as_str), Some(*x), "{at}: the view opens {k}");
                    }
                }
                (View::Refused, Some(v)) => assert!(v.is_err(), "{at}: a home it wasn't given is refused: {v:?}"),
            }
        }
    }
}

/// The door's stricter checks, value by value: a key anywhere in a value, a
/// bearer or basic credential, an address with a user, a credential's or a
/// header's name; and none of them on plain values.
#[test]
fn the_door_calls_a_secret_wherever_a_credential_sits_in_a_value() {
    use super::value_is_secret;
    for (k, v) in [
        ("EXAMPLE_HEADERS", "anything: at-all"),
        ("EXAMPLE_SETTING", "x-api-key: sk-ant-api03-xxxxxxxxxxxxxxxxxxxxxxxxxxxx"),
        ("EXAMPLE_SETTING", "Authorization: Bearer example-credential-value"),
        ("EXAMPLE_SETTING", "token example-credential-value"),
        ("ALL_PROXY", "socks5://example-user:example-pass@proxy.example:1080"),
        ("EXAMPLE_URL", "https://example-token-value@git.example/repo.git"),
        ("LLM_AUTH", "example"),
        ("EXAMPLE_CREDENTIALS", "example"),
        ("NEXT_PUBLIC_EXAMPLE_KEY", "example"),
        ("EXAMPLE_ANON_KEY", "example"),
    ] {
        assert!(value_is_secret(k, v), "{k}={v}");
    }
    for (k, v) in [
        ("HTTPS_PROXY", "https://proxy.example:8080"),
        ("SSH_AUTH_SOCK", "/tmp/example-agent.sock"),
        ("EXAMPLE_BASE_URL", "https://api.example/v1"),
        ("GIT_AUTHOR_NAME", "Example Person"),
        ("EXAMPLE_MODE", "basic mode"),
        ("EXAMPLE_API_KEY", ""),
        ("EXAMPLE_FLAG", "on"),
    ] {
        assert!(!value_is_secret(k, v), "{k}={v}");
    }
}

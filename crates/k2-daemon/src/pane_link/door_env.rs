//! A door's word on an agent launch's environment (S8b), set on its
//! [`k2_core::pane::launch::PaneLaunch`] just before the spawn: every name,
//! by where it came from ([`k2_core::pane::launch_env::LaunchEnv`]), and the
//! names whose value is a secret by the vault's own checks and the stricter
//! ones a pane launch adds here. No value leaves here; the choke point
//! builds the pane's environment from these names
//! ([`k2_core::pane::launch_env::build`]).

use std::collections::HashMap;

use k2_core::pane::launch_env::LaunchEnv;

/// What a door holds about a launch's environment, each source by name.
#[derive(Debug, Clone, Copy)]
pub struct DoorEnv<'a> {
    /// The launch's own environment, as the door got it (a role file's
    /// `launch:` block, a preset, a client's request), before any of the
    /// door's own additions.
    pub before: &'a HashMap<String, String>,
    /// The environment the door hands the spawn (`cfg.env`).
    pub after: &'a HashMap<String, String>,
    /// The part a person set (`owner_env`).
    pub owner: &'a HashMap<String, String>,
    /// The rest of the launch's own came from a role file's `launch:` block
    /// (else from a preset or a client's request).
    pub from_role_file: bool,
    /// The names the vault delivered (`vault::spawn::materialize`).
    pub vault_delivered: &'a [String],
    /// What the LLM login wallet set (`apply_spawn_login`).
    pub wallet: &'a [(String, String)],
    /// The wallet's login is an API key.
    pub wallet_api_key: bool,
}

/// The door's word: the launch's own names (those `after` still holds as
/// `before` had them) split by source, the wallet's and the vault's names,
/// and the launch names whose value is a secret ([`value_is_secret`]). A
/// wallet name that is not a login home folder counts as its API key, whatever
/// the login says.
pub fn door_launch_env(d: &DoorEnv<'_>) -> LaunchEnv {
    let mut env = LaunchEnv::default();
    for k in k2_core::pane::launch::launch_env_names(d.before, d.after) {
        let v = d.after.get(&k).map(String::as_str).unwrap_or_default();
        if value_is_secret(&k, v) {
            env.flagged.push(k.clone());
        }
        if d.owner.get(&k).is_some_and(|o| o == v) {
            env.owner.push(k);
        } else if d.from_role_file {
            env.role_file.push(k);
        } else {
            env.preset.push(k);
        }
    }
    let homes = k2_core::agent_fence::login_home_vars();
    for (k, _) in d.wallet {
        env.wallet.push(k.clone());
        if d.wallet_api_key || !homes.contains(&k.as_str()) {
            env.wallet_keys.push(k.clone());
        }
    }
    env.wallet.sort();
    env.wallet.dedup();
    env.wallet_keys.sort();
    env.wallet_keys.dedup();
    env.vault = d.vault_delivered.to_vec();
    env.vault.sort();
    env
}

/// Name segments (split on `_`) that name a credential or what carries one.
const SECRET_SEGMENTS: &[&str] =
    &["AUTH", "AUTHORIZATION", "CREDENTIAL", "CREDENTIALS", "HEADER", "HEADERS", "COOKIE", "COOKIES", "PASSPHRASE", "PASSWD", "APIKEY"];

/// A launch value a pane launch treats as a secret (it keeps typed keys): a
/// non-empty value that isn't a vault reference, under a name the vault's
/// doctor flags or that names a credential or a header
/// ([`name_is_secret`]), or holding a known provider's key anywhere in it, a
/// bearer or basic credential, or an address with a user or password in it
/// ([`carries_secret`]). Stricter than the doctor's own check, by design: a
/// miss puts a secret in the pane's LaunchSpec, a false alarm only keeps
/// typed keys.
pub fn value_is_secret(name: &str, value: &str) -> bool {
    let v = value.trim();
    !v.is_empty() && !k2_vault::refs::VaultRef::is_ref(v) && (name_is_secret(name) || carries_secret(v))
}

/// The doctor's name rule, with no exception for public-looking keys (any
/// `_KEY`), and the credential and header names ([`SECRET_SEGMENTS`]).
pub fn name_is_secret(name: &str) -> bool {
    let upper = name.trim().to_ascii_uppercase();
    // A socket's path, not a credential (its value is still checked).
    if upper == "SSH_AUTH_SOCK" {
        return false;
    }
    crate::vault_routes::doctor_flags_name(name)
        || upper.ends_with("_KEY")
        || upper.split('_').any(|seg| SECRET_SEGMENTS.contains(&seg))
}

/// A value that carries a credential anywhere in it.
pub fn carries_secret(value: &str) -> bool {
    let split = |c: char| c.is_whitespace() || "\"'`:=,;@/?&#()[]{}<>|".contains(c);
    let key_shaped = value.split(split).any(|t| !t.is_empty() && k2_vault::inject::detect(t.as_bytes()).is_some());
    let words: Vec<&str> = value.split(|c: char| c.is_whitespace() || c == '"' || c == '\'').filter(|w| !w.is_empty()).collect();
    let bearer = words.windows(2).any(|w| {
        let scheme = w[0].trim_end_matches(':');
        (scheme.eq_ignore_ascii_case("bearer") || scheme.eq_ignore_ascii_case("basic") || scheme.eq_ignore_ascii_case("token")) && w[1].len() >= 8
    });
    key_shaped || k2_vault::inject::detect(value.as_bytes()).is_some() || bearer || url_has_userinfo(value)
}

/// `scheme://user[:password]@host…` anywhere in `value`.
fn url_has_userinfo(value: &str) -> bool {
    value.match_indices("://").any(|(i, _)| {
        let rest = &value[i + 3..];
        let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '/' | '?' | '#' | '"' | '\'')).unwrap_or(rest.len());
        rest[..end].rfind('@').is_some_and(|at| at > 0)
    })
}

#[cfg(all(test, unix))]
#[path = "env_table_tests.rs"]
mod env_table_tests;

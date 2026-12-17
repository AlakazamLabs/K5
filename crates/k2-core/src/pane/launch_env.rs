//! A pane launch's environment, decided in one place (§3.4; S8b): [`build`]
//! makes the final environment of every pane launch, from every source by
//! name.
//!
//! **The sources.** The door names the launch's own (a role file's `launch:`
//! block, a preset or a client's request, a person's part), the LLM login
//! wallet's and the vault's, and the launch names whose value the vault's
//! checks call a secret ([`LaunchEnv`]; names only, never a value). The spawn
//! adds the rest: the launch's values as the door handed them, the claim it
//! minted, the isolation it starts under, and the daemon's own (inherited)
//! environment.
//!
//! **What comes out**, for each:
//! - a secret (the wallet's API key, a name the vault delivered, a flagged
//!   value): the launch keeps typed keys (`vault_env`, [`LaunchEnv::secret`])
//!   and nothing here runs, until the pane can be handed secrets. No secret
//!   reaches the pane's own process or its LaunchSpec in plain text.
//! - the launch's own names, still holding the launch's value: they leave the
//!   pane's own environment and ride `LaunchSpec.env_set` to the vendor's
//!   child, under the allow-list ([`env_set_allows`]): never one of K5's own
//!   names (a brand prefix, the claim's), which stay as the spawn has them;
//!   inside the fence never one the fence sets or drops
//!   ([`crate::agent_fence::fence_env_names`]), which is left out of both.
//!   The fence's rules come last: the profile's own `env_set` is held to the
//!   same list, and the vendor's child inside the fence gets
//!   [`crate::agent_fence::FENCE_ENV_DROP`] in `env_remove`.
//! - the wallet's subscription home (K5's own login step, a folder): stays in
//!   the pane's environment, as the spawn set it; the fence's view takes it
//!   from there.
//! - a harness home among the launch's own (an Owner's `CLAUDE_CONFIG_DIR`):
//!   in `env_set` only; the fence's view reads `env_set` with the program's
//!   own (`agent_cgroup::view_env`), so a home the session was given is
//!   opened and one it wasn't is refused.
//! - the claim: every alias of [`k2_client::env_names::PANE_CLAIM`] leaves
//!   the pane's environment, one the daemon inherited is blanked over (the
//!   pane reads the first one that isn't empty), and the claim goes in under
//!   [`super::sessions::claim_env_name`] alone.

use std::collections::HashMap;

use k5_agent_link::LaunchSpec;

/// Where each name of a launch's environment came from, by the door's word.
/// Names only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchEnv {
    /// A role file's `launch:` block (an agent can write it).
    pub role_file: Vec<String>,
    /// A preset, or a client's request.
    pub preset: Vec<String>,
    /// The part a person set (the Owner's preset or request).
    pub owner: Vec<String>,
    /// What the LLM login wallet set for this session: a subscription's
    /// home, or an API key.
    pub wallet: Vec<String>,
    /// Of `wallet`, the API key names (anything but a home folder): a secret.
    pub wallet_keys: Vec<String>,
    /// What the vault delivered into the environment: a secret.
    pub vault: Vec<String>,
    /// Of the launch's own names, those whose value the vault's checks call
    /// a secret (a key's prefix anywhere in it, a bearer credential, an
    /// address with a password, a credential's or header's name).
    pub flagged: Vec<String>,
}

impl LaunchEnv {
    /// The launch's own names (a role file's, a preset's or request's, a
    /// person's) that the door left as they were: what a pane launch hands
    /// to the vendor's child alone. Sorted, once each.
    pub fn launch_names(&self) -> Vec<String> {
        let mut v: Vec<String> = self.role_file.iter().chain(&self.preset).chain(&self.owner).cloned().collect();
        v.sort();
        v.dedup();
        v
    }

    /// The launch holds a secret: the wallet's API key, a name the vault
    /// delivered, or a launch value the vault's checks flag. It keeps typed
    /// keys (`vault_env`) until the pane can be handed secrets.
    pub fn secret(&self) -> bool {
        !self.wallet_keys.is_empty() || !self.vault.is_empty() || !self.flagged.is_empty()
    }
}

/// The isolation a pane launch starts under, as far as its environment goes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Isolation {
    /// The folder fence: the exec helper sets and drops
    /// [`crate::agent_fence::fence_env_names`] for the pane.
    pub fence: bool,
    /// The agent's own cgroup (its mark is under K5's own name).
    pub identity: bool,
}

/// What [`build`] takes besides the pane's environment and its LaunchSpec.
pub struct Inputs<'a> {
    /// The door's names, by source.
    pub sources: &'a LaunchEnv,
    /// The launch's values, as the door handed them to the spawn (`cfg.env`).
    pub values: &'a HashMap<String, String>,
    /// The claim this spawn minted.
    pub claim: &'a str,
    pub isolation: Isolation,
    /// Whether the daemon's own environment has a name (the pane inherits
    /// it, unless the pane's environment sets it).
    pub inherited: &'a dyn Fn(&str) -> bool,
}

/// What [`build`] did, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Built {
    /// Launch names that left the pane's environment for the vendor's child.
    pub moved: Vec<String>,
    /// Launch names left out of both (the fence's own, inside the fence).
    pub left_out: Vec<String>,
}

/// Why a name may not go into `LaunchSpec.env_set`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Not a name a process environment can carry.
    Malformed,
    /// One of the claim's names.
    Claim,
    /// One of K5's own names (`K2_`, `K5_`, `K2SO_`, any case).
    Brand,
    /// Inside the fence, a name the fence sets or drops.
    Fence,
}

/// The allow-list for `LaunchSpec.env_set`: a well-formed name that is none
/// of K5's own and, inside the fence, none the fence sets or drops.
pub fn env_set_allows(name: &str, isolation: Isolation) -> Result<(), Refused> {
    if name.is_empty() || name.contains(['=', '\0']) {
        return Err(Refused::Malformed);
    }
    if k2_client::env_names::PANE_CLAIM.iter().any(|c| c.eq_ignore_ascii_case(name)) {
        return Err(Refused::Claim);
    }
    let upper = name.to_ascii_uppercase();
    if k2_client::env_names::PREFIXES.iter().any(|p| upper.starts_with(p)) {
        return Err(Refused::Brand);
    }
    if isolation.fence && crate::agent_fence::fence_env_names().contains(&name) {
        return Err(Refused::Fence);
    }
    Ok(())
}

/// Build a pane launch's final environment: `child_env` (the pane's own
/// process environment, as the spawn has made it) and `spec` (the
/// LaunchSpec, with the profile's `env_set` and `env_remove`), after the
/// claim is minted and before the isolated start reads `child_env` (module
/// doc). Only a launch that holds no secret gets here ([`LaunchEnv::secret`]
/// keeps the rest typed keys). Returns what moved and what was left out.
pub fn build(i: &Inputs<'_>, child_env: &mut HashMap<String, String>, spec: &mut LaunchSpec) -> Built {
    // The claim, under its one name: no alias may shadow it.
    let claim_name = super::sessions::claim_env_name();
    for alias in k2_client::env_names::PANE_CLAIM.iter().copied().filter(|n| *n != claim_name) {
        child_env.remove(alias);
        if (i.inherited)(alias) {
            child_env.insert(alias.to_string(), String::new());
        }
    }
    child_env.insert(claim_name.to_string(), i.claim.to_string());

    // The launch's own names that still hold the launch's value (one the
    // spawn changed, such as a PATH it extended, is the spawn's own).
    let mut built = Built::default();
    let mut set: Vec<(String, String)> = Vec::new();
    for name in i.sources.launch_names() {
        let unchanged = matches!((child_env.get(&name), i.values.get(&name)), (Some(now), Some(given)) if now == given);
        if !unchanged {
            continue;
        }
        match env_set_allows(&name, i.isolation) {
            // K5's own names stay as the spawn has them.
            Err(Refused::Malformed | Refused::Claim | Refused::Brand) => {}
            Err(Refused::Fence) => {
                child_env.remove(&name);
                built.left_out.push(name);
            }
            Ok(()) => {
                if let Some(v) = child_env.remove(&name) {
                    // A name the profile also sets keeps the profile's value.
                    if !spec.env_set.iter().any(|(k, _)| *k == name) {
                        set.push((name.clone(), v));
                    }
                    built.moved.push(name);
                }
            }
        }
    }
    set.sort();
    // The fence's rules last: the profile's own list is held to the same
    // allow-list, and inside the fence the vendor's child never gets back
    // what the fence drops.
    let mut profile = std::mem::take(&mut spec.env_set);
    profile.retain(|(k, _)| env_set_allows(k, i.isolation).is_ok());
    set.extend(profile);
    spec.env_set = set;
    if i.isolation.fence {
        for n in crate::agent_fence::FENCE_ENV_DROP {
            if !spec.env_remove.iter().any(|r| r.as_str() == *n) {
                spec.env_remove.push((*n).to_string());
            }
        }
    }
    built.moved.sort();
    built.left_out.sort();
    built
}

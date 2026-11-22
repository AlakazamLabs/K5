//! What `main` does before anything else: take the claim out of the
//! environment, read the command line, make the link secret and the run
//! id, and find the session socket.
//!
//! **The claim is removed first, before any thread exists**: changing a
//! process's environment is unsafe once another thread may read it. Removal
//! only cleans what children inherit. The claim stays readable in this
//! process's start-up environment (`/proc/<pid>/environ`, `ps -E`) by
//! same-uid processes until the daemon voids it; the daemon's peer check
//! (pid and start time) is what protects it, and the vendor CLI only starts
//! after hello has spent it.

use std::path::PathBuf;

use k2_client::env_names;
use k5_agent_link::{LaunchArgs, PaneRunId};

/// The start-up claim, read from the first of `PANE_CLAIM`'s names that is
/// set and not empty. Never printed (no `Debug`).
pub struct Claim(String);

impl Claim {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Read the claim and remove **every** name in `PANE_CLAIM` from this
/// process's environment, so no child can inherit any of them. Call first
/// in `main`, before any thread or runtime starts.
pub fn take_claim() -> Option<Claim> {
    let found = env_names::PANE_CLAIM
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()));
    for name in env_names::PANE_CLAIM {
        std::env::remove_var(name);
    }
    found.map(Claim)
}

/// Read `run --harness <h> --session <id> [--headless]`, refusing anything
/// else.
pub fn parse_args(args: &[String]) -> Result<LaunchArgs, String> {
    LaunchArgs::from_argv(args).map_err(|e| e.to_string())
}

/// 32 random bytes, lower-case hex: the pane's link secret.
pub fn make_secret() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).map_err(|e| format!("no randomness for the link secret: {e}"))?;
    Ok(hex(&bytes))
}

/// A new id for this pane process: its pid and 8 random bytes.
pub fn new_run_id() -> Result<PaneRunId, String> {
    let mut bytes = [0u8; 8];
    getrandom::getrandom(&mut bytes).map_err(|e| format!("no randomness for the run id: {e}"))?;
    PaneRunId::new(format!("{}-{}", std::process::id(), hex(&bytes))).ok_or_else(|| "run id".to_owned())
}

/// The session's socket to the daemon, from `HOOK_SOCK`'s names.
pub fn hook_sock() -> Option<PathBuf> {
    env_names::first_set_os(env_names::HOOK_SOCK).map(|(_, v)| PathBuf::from(v)).filter(|p| !p.as_os_str().is_empty())
}

pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_secret_is_64_hex_characters_and_fresh() {
        let a = make_secret().unwrap();
        let b = make_secret().unwrap();
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_ne!(a, b);
    }

    #[test]
    fn a_run_id_is_valid() {
        let id = new_run_id().unwrap();
        assert!(PaneRunId::new(id.as_str()).is_some());
    }

    #[test]
    fn only_the_launch_line_is_accepted() {
        let ok: Vec<String> = ["run", "--harness", "grok", "--session", "s1", "--headless"].iter().map(|s| s.to_string()).collect();
        let a = parse_args(&ok).unwrap();
        assert!(a.headless);
        let bad: Vec<String> = ["run", "--harness", "grok", "--prompt", "x"].iter().map(|s| s.to_string()).collect();
        assert!(parse_args(&bad).is_err());
        assert!(parse_args(&[]).is_err());
    }

    /// The claim test changes this process's environment: it runs in its
    /// own process (nextest), and the names are this test's own.
    #[test]
    fn every_claim_name_is_removed_and_the_first_set_one_is_read() {
        for name in env_names::PANE_CLAIM {
            std::env::set_var(name, format!("claim-from-{name}"));
        }
        let claim = take_claim().expect("a claim");
        assert_eq!(claim.as_str(), format!("claim-from-{}", env_names::PANE_CLAIM[0]));
        for name in env_names::PANE_CLAIM {
            assert!(std::env::var_os(name).is_none(), "{name} is still set");
        }
        assert!(take_claim().is_none());
    }
}

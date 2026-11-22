//! "Open the raw CLI here" (§5.5) and sign-in: the vendor's own
//! terminal app runs in this PTY, with the terminal to itself. It stays in
//! the pane's process group, the terminal's foreground group, so it can
//! read the keyboard; the pane meanwhile ignores ^C (its SIGINT is the raw
//! app's) and keeps polling the daemon.

use std::process::{Child, Command, Stdio};

use k5_agent_link::LaunchSpec;

/// What the raw run is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// The person opened the raw CLI.
    Raw,
    /// The vendor's login command; the session is retried once after.
    SignIn,
    /// The protocol handshake failed at start-up; the pane exits after.
    Fallback,
}

/// The command line for `purpose`: the raw CLI resumed on the vendor
/// session when the launch has a template and there is a session, else the
/// raw CLI on a new session (`new_session` true); or the login command.
pub fn argv_for(spec: &LaunchSpec, purpose: Purpose, vendor_session_id: Option<&str>) -> Option<(Vec<String>, bool)> {
    match purpose {
        Purpose::SignIn => spec.login_argv.clone().filter(|a| !a.is_empty()).map(|a| (a, false)),
        Purpose::Raw | Purpose::Fallback => {
            if let Some(argv) = vendor_session_id.and_then(|id| spec.raw_resume_argv_for(id)).filter(|a| !a.is_empty()) {
                return Some((argv, false));
            }
            (!spec.raw_argv.is_empty()).then(|| (spec.raw_argv.clone(), true))
        }
    }
}

/// Start the raw command with the terminal's stdio, environment changes
/// applied as for the protocol child.
pub fn start(argv: &[String], spec: &LaunchSpec) -> std::io::Result<Child> {
    let (prog, args) = argv.split_first().ok_or_else(|| std::io::Error::other("an empty command"))?;
    let mut cmd = Command::new(prog);
    cmd.args(args).stdin(Stdio::inherit()).stdout(Stdio::inherit()).stderr(Stdio::inherit());
    for name in &spec.env_remove {
        cmd.env_remove(name);
    }
    for (k, v) in &spec.env_set {
        cmd.env(k, v);
    }
    cmd.spawn()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(resume: Option<Vec<&str>>, login: Option<Vec<&str>>) -> LaunchSpec {
        let mut v = serde_json::json!({
            "harness": "grok", "protocol_argv": ["grok", "agent", "stdio"], "raw_argv": ["grok"],
            "approval_mode": "never", "profile": {"no_response_timeout_secs": 120}
        });
        if let Some(r) = resume {
            v["raw_resume_argv"] = serde_json::json!(r);
        }
        if let Some(l) = login {
            v["login_argv"] = serde_json::json!(l);
        }
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn the_raw_cli_resumes_the_session_when_it_can_and_says_when_it_cannot() {
        let s = spec(Some(vec!["grok", "--resume", "{session_id}"]), None);
        assert_eq!(argv_for(&s, Purpose::Raw, Some("v1")), Some((vec!["grok".into(), "--resume".into(), "v1".into()], false)));
        assert_eq!(argv_for(&s, Purpose::Raw, None), Some((vec!["grok".into()], true)));
        let no_template = spec(None, None);
        assert_eq!(argv_for(&no_template, Purpose::Raw, Some("v1")), Some((vec!["grok".into()], true)));
        assert_eq!(argv_for(&no_template, Purpose::SignIn, None), None);
        let login = spec(None, Some(vec!["agy", "acp", "--login"]));
        assert_eq!(argv_for(&login, Purpose::SignIn, None).unwrap().0, vec!["agy", "acp", "--login"]);
    }
}

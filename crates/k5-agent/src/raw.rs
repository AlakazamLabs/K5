//! "Open the raw CLI here" (§5.5) and sign-in: the vendor's own
//! terminal app runs in this PTY, with the terminal to itself. It stays in
//! the pane's process group, the terminal's foreground group, so it can
//! read the keyboard; the pane meanwhile ignores ^C (its SIGINT is the raw
//! app's) and keeps polling the daemon.

use std::process::{Child, Command, Stdio};

use k5_agent_link::LaunchSpec;
use k5_agent_proto::SignInCommand;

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

/// A raw command: its command line, whether it opens a new session, and the
/// environment it adds.
type RawCommand = (Vec<String>, bool, Vec<(String, String)>);

/// The command line for `purpose`: the raw CLI resumed on the vendor
/// session when the launch has a template and there is a session, else the
/// raw CLI on a new session (`new_session` true); or, to sign in, the
/// agent's own sign-in command when it offered one (with the variables it
/// named), else the profile's login command.
pub fn argv_for(
    spec: &LaunchSpec,
    purpose: Purpose,
    vendor_session_id: Option<&str>,
    sign_in: Option<&SignInCommand>,
) -> Option<RawCommand> {
    match purpose {
        Purpose::SignIn => {
            if let Some(s) = sign_in.filter(|s| !s.argv.is_empty()) {
                return Some((s.argv.clone(), false, s.env.clone()));
            }
            spec.login_argv.clone().filter(|a| !a.is_empty()).map(|a| (a, false, vec![]))
        }
        Purpose::Raw | Purpose::Fallback => {
            if let Some(argv) = vendor_session_id.and_then(|id| spec.raw_resume_argv_for(id)).filter(|a| !a.is_empty()) {
                return Some((argv, false, vec![]));
            }
            (!spec.raw_argv.is_empty()).then(|| (spec.raw_argv.clone(), true, vec![]))
        }
    }
}

/// Start the raw command with the terminal's stdio, environment changes
/// applied as for the protocol child, then `extra_env` (a sign-in method's).
pub fn start(argv: &[String], spec: &LaunchSpec, extra_env: &[(String, String)]) -> std::io::Result<Child> {
    command(argv, spec, extra_env)?.spawn()
}

/// [`start`]'s command. `extra_env` comes from the vendor: a name of our
/// own (`K2_`, `K5_`, `K2SO_`, in any case), a loader or proxy variable
/// (`LD_*`, `DYLD_*`, `*_PROXY`) or one the launch removes is never set from
/// it, and it goes first, so the launch's own `env_set` always wins.
fn command(argv: &[String], spec: &LaunchSpec, extra_env: &[(String, String)]) -> std::io::Result<Command> {
    let (prog, args) = argv.split_first().ok_or_else(|| std::io::Error::other("an empty command"))?;
    let mut cmd = Command::new(prog);
    cmd.args(args).stdin(Stdio::inherit()).stdout(Stdio::inherit()).stderr(Stdio::inherit());
    for name in &spec.env_remove {
        cmd.env_remove(name);
    }
    let allowed = |k: &str| {
        let upper = k.to_ascii_uppercase();
        !["K2_", "K5_", "K2SO_", "LD_", "DYLD_"].iter().any(|p| upper.starts_with(p))
            && !upper.ends_with("_PROXY")
            && !spec.env_remove.iter().any(|r| r.eq_ignore_ascii_case(k))
    };
    for (k, v) in extra_env.iter().filter(|(k, _)| allowed(k)).chain(spec.env_set.iter()) {
        cmd.env(k, v);
    }
    Ok(cmd)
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
        assert_eq!(argv_for(&s, Purpose::Raw, Some("v1"), None), Some((vec!["grok".into(), "--resume".into(), "v1".into()], false, vec![])));
        assert_eq!(argv_for(&s, Purpose::Raw, None, None), Some((vec!["grok".into()], true, vec![])));
        let no_template = spec(None, None);
        assert_eq!(argv_for(&no_template, Purpose::Raw, Some("v1"), None), Some((vec!["grok".into()], true, vec![])));
        assert_eq!(argv_for(&no_template, Purpose::SignIn, None, None), None);
        let login = spec(None, Some(vec!["agy", "acp", "--login"]));
        assert_eq!(argv_for(&login, Purpose::SignIn, None, None).unwrap().0, vec!["agy", "acp", "--login"]);
    }

    #[test]
    fn the_agent_own_sign_in_method_wins_over_the_profile_login_command() {
        let s = spec(None, Some(vec!["grok", "login", "--device-auth"]));
        let method = SignInCommand { argv: vec!["agy".into(), "acp".into(), "--login".into()], env: vec![("MODE".into(), "paste".into())] };
        let (argv, new_session, env) = argv_for(&s, Purpose::SignIn, None, Some(&method)).unwrap();
        assert_eq!((argv, new_session, env), (method.argv.clone(), false, method.env.clone()));
        assert_eq!(argv_for(&s, Purpose::SignIn, None, None).unwrap().0, ["grok", "login", "--device-auth"]);
    }

    /// A sign-in method's variables come before the launch's own: the
    /// launch's `env_set` wins a name both set, and a loader or
    /// proxy variable is never taken from the vendor.
    #[test]
    fn a_sign_in_methods_variables_never_override_the_launch_or_set_a_loader_or_proxy() {
        let mut s = spec(None, None);
        s.env_set = vec![("EXAMPLE_NO_UPDATE".into(), "1".into())];
        let extra: Vec<(String, String)> = [("EXAMPLE_NO_UPDATE", "0"), ("LD_PRELOAD", "v"), ("DYLD_INSERT_LIBRARIES", "v"), ("https_proxy", "v"), ("MODE", "paste")]
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        let cmd = command(&["agy".into(), "acp".into(), "--login".into()], &s, &extra).unwrap();
        let mut envs: Vec<(String, Option<String>)> = cmd
            .get_envs()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned())))
            .collect();
        envs.sort();
        assert_eq!(envs, [("EXAMPLE_NO_UPDATE".to_owned(), Some("1".to_owned())), ("MODE".to_owned(), Some("paste".to_owned()))]);
    }

    /// A sign-in method's variables come from the vendor: our own names are
    /// dropped whatever their case, and a name the launch removes stays
    /// removed.
    #[test]
    fn a_sign_in_methods_variables_never_set_our_names_or_bring_back_a_removed_one() {
        let mut s = spec(None, None);
        s.env_remove = vec!["EXAMPLE_API_KEY".into()];
        s.env_set = vec![("EXAMPLE_NO_UPDATE".into(), "1".into())];
        let extra: Vec<(String, String)> = [("MODE", "paste"), ("K2_HOOK_TOKEN", "v"), ("k5_session", "v"), ("K2so_Home", "v"), ("example_api_key", "v"), ("EXAMPLE_API_KEY", "v")]
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        let cmd = command(&["agy".into(), "acp".into(), "--login".into()], &s, &extra).unwrap();
        let mut envs: Vec<(String, Option<String>)> = cmd
            .get_envs()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned())))
            .collect();
        envs.sort();
        assert_eq!(
            envs,
            [("EXAMPLE_API_KEY".to_owned(), None), ("EXAMPLE_NO_UPDATE".to_owned(), Some("1".to_owned())), ("MODE".to_owned(), Some("paste".to_owned()))]
        );
    }
}

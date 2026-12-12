//! Whether this session sees the K5 Admin Agent's commands, as the shell
//! CLI asks before the study list, the usage and the list as JSON
//! (`_admin_agent_study_on` and `_admin_agents_seen`,
//! `cli/src/admin-agent.sh`): where it does, they name the `admin-agent`
//! topic ([`TOPIC`]), after the cards-only and the bridge's topics. The
//! daemon says so for an agent that is an admin agent now and for a
//! person's own tab; any other agent never reads about them.
//!
//! The shell's rule, for a page:
//!
//! - No passport (`SCOPED_TOKEN`): off, and nothing is asked.
//! - A passport and `HOOK_SOCK` a socket (`[ -S ]`): one `GET
//!   /cli/admin-agent/me` on the cell socket, the passport as Bearer.
//! - Else, a port: the same GET over TCP, the passport as Bearer.
//! - Else off, nothing asked.
//!
//! One try, connect 1 s, at most 1 s, after the permission cards probe
//! ([`crate::cards`]), which asks the same way: [`ask`] is [`cards::ask`],
//! with its rules for when the page goes to the shell instead, decided
//! before anything is sent. On only for a 200 whose body holds
//! `"on":true` ([`ON`]), as the shell's pattern reads it (no Python, so
//! the answer is the same without `python3`); anything else is off and
//! prints nothing: a 404, no answer in time, a close, a reset. The shell
//! asks it once a command.

use crate::cards::{self, Ask};
use crate::offline::{Env, Prelude};
use crate::transport::Auth;
use std::path::Path;

/// With a passport, the study list, the usage and the list as JSON ask
/// the daemon whether this session sees the commands, after the cards.
/// True: the binary asks the same way and prints the page for both
/// answers. False: the shell answers them.
pub const STUDY_NATIVE: bool = true;

/// What the answer's body holds while the commands are this caller's and
/// the server switch is on.
pub const ON: &str = r#""on":true"#;

/// The topic's id (`_study_topic_ids_all`). Its page is the shell's
/// (`cli/text/study/_admin-agent.txt`, a file the binary doesn't serve as
/// a topic), so `study admin-agent` goes to the shell.
pub const TOPIC: &str = "admin-agent";

/// Its title (`_study_title`).
pub const TITLE: &str = "An agent that manages your other agents' permissions";

/// Its line in the list: after the whole list, the usage lines at its end
/// included (`_study_catalog_all`'s last `echo`).
pub const CATALOG_LINE: &str =
    "  admin-agent         An agent that manages your other agents' permissions";

/// Its line in the usage, after the cards' and the bridge's
/// (`_study_usage_all`).
pub const USAGE_LINE: &str = "  admin-agent";

/// What the shell's probe will do in `env`, or `None`: the page goes to
/// the shell. Decide it before the cards probe is sent (a re-minted
/// passport that answer may write is not the one the shell holds).
pub fn ask(env: &Env, p: &Prelude, would_refuse: impl FnOnce() -> bool) -> Option<Ask> {
    let settings = cards::shell_settings(env, Path::new("/"))?;
    let Auth::Passport { .. } = &settings.auth else {
        return Some(Ask::Off);
    };
    // The Codex tab gate holds the cards' answer, not this one: the
    // shell's.
    if crate::codex_gate::held() {
        return None;
    }
    cards::ask(env, p, would_refuse)
}

/// Sends the request, if there is one, and reads the answer.
pub fn listed(ask: Ask) -> bool {
    match ask {
        Ask::Off => false,
        Ask::Request { mut client, .. } => client
            .admin_agent_me()
            .is_ok_and(|r| r.status == 200 && says_on(&r.body)),
    }
}

/// The shell's `*'"on":true'*` on the body.
fn says_on(body: &[u8]) -> bool {
    body.windows(ON.len()).any(|w| w == ON.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src(file: &str) -> String {
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../cli/src")
            .join(file);
        std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
    }

    #[test]
    fn on_only_where_the_body_says_on() {
        for on in [r#"{"ok":true,"on":true}"#, r#"{"on":true}"#] {
            assert!(says_on(on.as_bytes()), "{on:?}");
        }
        for off in [
            "",
            "{}",
            r#"{"ok":true,"on":false}"#,
            r#"{"on": true}"#,
            r#"{"on":"true"}"#,
            "on",
        ] {
            assert!(!says_on(off.as_bytes()), "{off:?}");
        }
    }

    /// The lines are the shell's: its title, its catalog and usage lines,
    /// and the probe's rule.
    #[test]
    fn the_lines_are_the_shell_s() {
        let index = src("study-index.sh");
        for line in [
            format!("        {TOPIC}) echo \"{TITLE}\" ;;\n"),
            "    if _admin_agent_study_on; then ids=\"$ids admin-agent\"; fi\n".to_string(),
            format!("    if _admin_agent_study_on; then\n        echo \"{USAGE_LINE}\"\n    fi\n}}\n"),
            format!("    }}\n    if _admin_agent_study_on; then\n        echo \"{CATALOG_LINE}\"\n    fi\n}}\n"),
        ] {
            assert!(index.contains(&line), "no {line:?} in study-index.sh");
        }
        let admin = src("admin-agent.sh");
        for line in [
            "    [ -n \"${SCOPED_TOKEN:-}\" ] && _admin_agents_listed\n",
            "                case \"$me\" in *'\"on\":true'*) _K2_ADMIN_AGENTS_BOOT=on ;; *) _K2_ADMIN_AGENTS_BOOT=off ;; esac\n",
        ] {
            assert!(admin.contains(line), "no {line:?} in admin-agent.sh");
        }
        assert!(
            crate::text::study(TOPIC).is_none(),
            "the page is the shell's"
        );
    }
}

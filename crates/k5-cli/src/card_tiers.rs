//! Whether the permission card tiers are on, as the shell CLI asks when
//! the permission family itself is off (`_card_tiers_listed`,
//! `cli/src/permission.sh`): one `GET /boot-status`.
//!
//! The shell's rule with a passport:
//!
//! - `HOOK_SOCK` a socket (`[ -S ]`): the GET on the cell socket, with no
//!   credential (its curl config is empty there).
//! - Else, a port: the same GET over TCP, the passport as Bearer (where an
//!   owner token on disk could take its place, the page goes to the
//!   shell).
//! - Else off, nothing asked.
//!
//! One try, connect 1 s, at most 1 s: [`ask`] is [`cards::ask`], with its
//! rules for when the shell answers instead, decided before anything is
//! sent. On only when the body (of any status: the shell's curl has no
//! `-f` and reads no status) is what the shell's Python reads as a JSON
//! object whose `"features"` is a list holding [`FEATURE`]; anything else
//! is off and prints nothing.

use crate::cards::{self, Ask, Decode, Reader};
use crate::offline::{Env, Prelude};
use crate::out::json::Value;
use crate::transport::Auth;
use std::path::Path;

/// The feature `/boot-status` lists while the card tiers are on.
pub const FEATURE: &str = "card-tiers-v1";

/// What the shell's probe will do in `env`, or `None`: the page goes to
/// the shell. Decide it before the cards probe is sent (a re-minted
/// passport that answer may write is not the one the shell holds).
pub fn ask(env: &Env, p: &Prelude, would_refuse: impl FnOnce() -> bool) -> Option<Ask> {
    let settings = cards::shell_settings(env, Path::new("/"))?;
    let Auth::Passport { sock, .. } = &settings.auth else {
        return Some(Ask::Off);
    };
    // The Codex tab gate holds the cards' answer, not this one: the
    // shell's.
    if crate::codex_gate::held() {
        return None;
    }
    let socket = sock
        .as_deref()
        .is_some_and(crate::transport::client::is_socket);
    // Over TCP the shell sends `$TOKEN`, which an open verb in a session
    // (`_cli_apply_auth_for_verb`) sets to the owner token it read from
    // disk: never sent from here.
    if !socket && settings.session && !settings.no_owner_fallback && owner_on_disk(&settings.home) {
        return None;
    }
    cards::ask(env, p, would_refuse)
}

/// Either owner token file is in the K2 home (the shell reads the first
/// readable one).
fn owner_on_disk(home: &Path) -> bool {
    ["heartbeat.token", "daemon.token"]
        .iter()
        .any(|f| home.join(f).exists())
}

/// Sends the request, if there is one, and reads the answer.
pub fn listed(ask: Ask) -> bool {
    match ask {
        Ask::Off => false,
        Ask::Request { mut client, reader } => match client.card_tiers_boot() {
            Ok(r) => match reader {
                Reader::Python(decode) => lists(&r.body, decode),
                Reader::ShellWithout => false,
                Reader::Own => lists(&r.body, Decode::Lossy),
            },
            Err(_) => false,
        },
    }
}

/// The shell's Python on the body: a `dict` whose `"features"` is a
/// `list` with [`FEATURE`] in it.
pub fn lists(body: &[u8], decode: Decode) -> bool {
    cards::object(body, decode).is_some_and(|o| match cards::get(&o, "features") {
        Some(Value::Array(items)) => items
            .iter()
            .any(|v| matches!(v, Value::Str(s) if s.as_str() == Some(FEATURE))),
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_only_for_the_feature_in_a_features_list() {
        let on = |b: &str| lists(b.as_bytes(), Decode::Strict);
        assert!(on(r#"{"features":["card-tiers-v1"]}"#));
        assert!(on(
            r#"{"ok":true,"features":["send-once","card-tiers-v1"],"x":[NaN]}"#
        ));
        assert!(on(r#"{"features":"x","features":["card\u002dtiers-v1"]}"#));
        for off in [
            "",
            "{}",
            r#"{"features":[]}"#,
            r#"{"features":"card-tiers-v1"}"#,
            r#"{"features":{"card-tiers-v1":true}}"#,
            r#"{"features":["card-tiers-v2"]}"#,
            r#"{"features":[["card-tiers-v1"]]}"#,
            r#"{"Features":["card-tiers-v1"]}"#,
            r#"[{"features":["card-tiers-v1"]}]"#,
            r#"{"features":["card-tiers-v1"]}x"#,
            "card-tiers-v1",
        ] {
            assert!(!on(off), "{off:?}");
        }
        assert!(lists(
            b"{\"features\":[\0\"card-tiers-v1\"]}",
            Decode::Strict
        ));
    }
}

//! Exact-value redaction for text K2 itself stores (K2 vault KV33): Thread
//! posts, tickets, the activity feed, compose send history and inbox
//! notes. The daemon installs the vault's matcher at boot; every active
//! `user` secret (8+ bytes, plus its base64/hex/percent/JSON forms) is
//! replaced by `[k2v:NAME]`. A backstop, not the control: values are
//! meant to stay out of these places in the first place. Not applied to
//! terminal scrollback (memory only) or vendor transcripts.
//!
//! The hook counts what it replaced, so [`redact_counted`] says how many
//! values went without guessing from the output (a pane delivery's typed
//! fallback announces the count, never the values). [`redact`] is the same
//! call with the count dropped, so the two forms redact identically.

use std::sync::OnceLock;

/// The installed matcher: the text with values replaced, and how many
/// replacements it made.
type Hook = Box<dyn Fn(&str) -> (String, usize) + Send + Sync>;

static HOOK: OnceLock<Hook> = OnceLock::new();

/// Install the matcher (once; later calls are refused and return false).
pub fn install(f: Hook) -> bool {
    HOOK.set(f).is_ok()
}

/// Is a matcher installed? Without one [`redact`] changes nothing.
pub fn installed() -> bool {
    HOOK.get().is_some()
}

/// `s` with known secret values replaced (unchanged without a hook).
pub fn redact(s: &str) -> String {
    redact_counted(s).0
}

/// [`redact`], with how many values it replaced (0 without a hook).
pub fn redact_counted(s: &str) -> (String, usize) {
    match HOOK.get() {
        Some(f) if !s.is_empty() => f(s),
        _ => (s.to_string(), 0),
    }
}

pub fn redact_opt(s: Option<&str>) -> Option<String> {
    s.map(redact)
}

/// Every test value k2-core's tests redact, and the name each becomes.
#[cfg(test)]
const TEST_VALUES: &[(&str, &str)] = &[
    ("vault-value-77aa88bb99cc", "K"),
    ("vault-value-0a1b2c3d4e5f", "TEST_KEY"),
    ("vault-value-5e6f7a8b9c0d", "TEST_KEY"),
    ("k2-note-test-secret-value-9f8e7d6c5b4a", "TEST"),
];

/// The one test hook, installed by whichever test runs first in a process
/// (the hook is process-wide, so every test shares it, with or
/// without one process per test).
#[cfg(test)]
pub(crate) fn install_for_tests() {
    let _ = install(Box::new(|s: &str| {
        let mut out = s.to_owned();
        let mut n = 0;
        for (value, name) in TEST_VALUES {
            n += out.matches(value).count();
            out = out.replace(value, &format!("[k2v:{name}]"));
        }
        (out, n)
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_forms_redact_identically_and_the_count_is_the_matchers() {
        const KEY: &str = "vault-value-77aa88bb99cc";
        install_for_tests();
        for text in ["", "nothing here", &format!("one {KEY}"), &format!("{KEY} and {KEY}{KEY}")] {
            let (counted, n) = redact_counted(text);
            assert_eq!(redact(text), counted, "{text:?}");
            assert_eq!(n, text.matches(KEY).count(), "{text:?}");
            assert!(!counted.contains(KEY));
        }
    }
}

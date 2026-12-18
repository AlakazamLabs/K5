//! Other services' secrets: the one list of what their tokens look like,
//! read by every place that hides or refuses one (tool lines, App request
//! paths, App refusal lines, the product-feedback scrub, files leaving in an
//! email, agent templates, permission cards). K2's own secrets are
//! [`crate::token_prefixes::ALL`].
//!
//! A new kind of token goes in [`ALL`] and every one of those places covers
//! it at once; a test reads the crates' sources and fails when a file brings
//! its own list. Not for the scan clone and Thread files share
//! (`secret_paths::content_has_credential_str`): a false hit there silently
//! drops a source file, so it stays narrow.
//!
//! Three strengths, for what a false hit costs:
//! - [`find`] / [`at_start`]: the whole shape (prefix, alphabet, length).
//!   Anywhere a false hit refuses something or loses text.
//! - [`likely`]: also a telling prefix and 16 token characters with a digit.
//! - [`telling`] / [`telling_prefix`]: a telling prefix alone. A short prefix that starts
//!   ordinary words (`SG.`, `ya29.`, `ASIA`) is never telling.

/// A Claude key's start; also what account metadata must never hold.
pub const ANTHROPIC: &str = "sk-ant-";

/// A JWT's start: base64 of `{"`.
pub const JWT: &str = "eyJ";

/// The characters a token is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Set {
    Alnum,
    /// Letters, digits, `_` and `-`.
    Url,
    /// [`Set::Url`] and `.`: a token made of parts (`ya29.c.…`).
    Dotted,
}

impl Set {
    fn has(self, b: u8) -> bool {
        b.is_ascii_alphanumeric() || (self != Set::Alnum && (b == b'_' || b == b'-')) || (self == Set::Dotted && b == b'.')
    }
}

/// What follows the prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Body {
    /// At least `min` characters; `digit`: one of them a digit, so a
    /// placeholder (`xoxb-your-bot-token-goes-here`) is no hit.
    Run { set: Set, min: usize, digit: bool },
    /// Exactly `len` characters, then something else.
    Exact { set: Set, len: usize },
    /// 16 upper-case letters or digits, then no other token character,
    /// unless it's the kind of key the documentation prints
    /// (`AKIAIOSFODNN7EXAMPLE`). `digit`: one of them a digit, for a prefix
    /// that starts ordinary words (`ASIAPACIFICREGIONALS`).
    Aws { digit: bool },
    /// SendGrid's two parts: 22 characters, `.`, 43 characters.
    SendGrid,
}

/// One kind of token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VendorToken {
    pub prefix: &'static str,
    /// What to call it in a refusal (`a GitHub token`).
    pub kind: &'static str,
    body: Body,
    /// The prefix alone tells: no ordinary word starts with it.
    telling: bool,
    /// The prefix is a hit inside a longer word too (`xghp_…`). Off for one
    /// that ordinary words hold (`task-1234…`) or that turns up in base64.
    inside: bool,
}

const fn run(min: usize) -> Body {
    Body::Run { set: Set::Url, min, digit: true }
}

const fn row(prefix: &'static str, kind: &'static str, body: Body, telling: bool, inside: bool) -> VendorToken {
    VendorToken { prefix, kind, body, telling, inside }
}

const OPENAI_KIND: &str = "an API key (sk-…)";
const GITHUB: Body = Body::Run { set: Set::Alnum, min: 20, digit: false };

/// Each kind once, a longer prefix before the shorter one it starts with.
pub const ALL: &[VendorToken] = &[
    row(ANTHROPIC, "an Anthropic API key", run(16), true, true),
    row("sk-proj-", OPENAI_KIND, run(16), true, true),
    row("sk-svcacct-", OPENAI_KIND, run(16), true, true),
    row("sk-admin-", OPENAI_KIND, run(16), true, true),
    row("sk-", OPENAI_KIND, Body::Run { set: Set::Alnum, min: 32, digit: true }, true, false),
    row("ghp_", "a GitHub token", GITHUB, true, true),
    row("gho_", "a GitHub token", GITHUB, true, true),
    row("ghu_", "a GitHub token", GITHUB, true, true),
    row("ghs_", "a GitHub token", GITHUB, true, true),
    row("ghr_", "a GitHub token", GITHUB, true, true),
    row("github_pat_", "a GitHub token", run(16), true, true),
    row("glpat-", "a GitLab token", run(20), true, true),
    row("sk_live_", "a Stripe key", run(16), true, true),
    row("rk_live_", "a Stripe key", run(16), true, true),
    row("sb_secret_", "a Supabase secret key", run(16), true, true),
    row("xoxb-", "a Slack token", run(16), true, true),
    row("xoxp-", "a Slack token", run(16), true, true),
    row("xoxa-", "a Slack token", run(16), true, true),
    row("xoxs-", "a Slack token", run(16), true, true),
    row("xoxr-", "a Slack token", run(16), true, true),
    row("AKIA", "an AWS access key", Body::Aws { digit: false }, true, false),
    row("ASIA", "an AWS access key", Body::Aws { digit: true }, false, false),
    row("AIza", "a Google API key", Body::Exact { set: Set::Url, len: 35 }, true, false),
    row("ya29.", "a Google access token", Body::Run { set: Set::Dotted, min: 30, digit: true }, false, false),
    row("SG.", "a SendGrid key", Body::SendGrid, false, false),
];

/// How many of `s`'s first bytes are in `set`, counting at most `cap`.
fn run_len(s: &[u8], set: Set, cap: usize) -> usize {
    s.iter().take(cap).take_while(|b| set.has(**b)).count()
}

impl VendorToken {
    /// Is `rest` (what follows the prefix) this token's body?
    fn body_matches(&self, rest: &str) -> bool {
        let b = rest.as_bytes();
        match self.body {
            Body::Run { set, min, digit } => {
                let n = run_len(b, set, 64);
                n >= min && (!digit || b[..n].iter().any(u8::is_ascii_digit))
            }
            Body::Exact { set, len } => run_len(b, set, len + 1) == len,
            Body::Aws { digit } => {
                let key = &b[..b.len().min(16)];
                key.len() == 16
                    && key.iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
                    && (!digit || key.iter().any(u8::is_ascii_digit))
                    && !b.get(16).is_some_and(|c| Set::Url.has(*c))
                    && !key.windows(7).any(|w| w == b"EXAMPLE")
            }
            Body::SendGrid => {
                run_len(b, Set::Url, 23) == 22 && b.get(22) == Some(&b'.') && run_len(&b[23..], Set::Url, 44) == 43
            }
        }
    }

    /// A made-up token of this kind, for tests that a place hides it. Built
    /// here, so no file holds anything shaped like a real key.
    pub fn sample(&self) -> String {
        let body = match self.body {
            Body::Run { min, .. } => "a1B2c3D4e5".repeat(min / 10 + 1),
            Body::Exact { len, .. } => "a1B2c3D4e5".repeat(len / 10 + 1)[..len].to_string(),
            Body::Aws { .. } => "Z2GH7QK4LMNP6RST".to_string(),
            Body::SendGrid => format!("{}.{}", &"a1B2c3D4e5".repeat(3)[..22], &"f6G7h8J9k0".repeat(5)[..43]),
        };
        format!("{}{body}", self.prefix)
    }
}

/// Does a token start at byte `i` of `text` (no token character before it)?
fn starts_word(text: &str, i: usize) -> bool {
    i == 0 || !Set::Url.has(text.as_bytes()[i - 1])
}

/// The token `s` starts with, by its whole shape.
pub fn at_start(s: &str) -> Option<&'static VendorToken> {
    ALL.iter().find(|t| s.strip_prefix(t.prefix).is_some_and(|rest| t.body_matches(rest)))
}

/// A token anywhere in `text`, by its whole shape.
pub fn find(text: &str) -> Option<&'static VendorToken> {
    ALL.iter().find(|t| {
        text.match_indices(t.prefix)
            .any(|(i, p)| (t.inside || starts_word(text, i)) && t.body_matches(&text[i + p.len()..]))
    })
}

/// [`find`], or a word that starts with a telling prefix and 16 token
/// characters with a digit among them.
pub fn likely(text: &str) -> Option<&'static VendorToken> {
    ALL.iter().find(|t| {
        text.match_indices(t.prefix).any(|(i, p)| {
            let rest = &text[i + p.len()..];
            let starts = starts_word(text, i);
            ((t.inside || starts) && t.body_matches(rest))
                || (t.telling && starts && {
                    let n = run_len(rest.as_bytes(), Set::Url, 64);
                    // AWS keeps its own shape: its documentation key has a digit.
                    !matches!(t.body, Body::Aws { .. }) && n >= 16 && rest.as_bytes()[..n].iter().any(u8::is_ascii_digit)
                })
        })
    })
}

/// GitHub's classic tokens (`ghp_…` and the other `gh?_`) anywhere in
/// `text`: all the narrow scan clone and Thread files share knows of these.
pub fn github_present(text: &str) -> bool {
    ALL.iter().filter(|t| t.body == GITHUB).any(|t| {
        text.match_indices(t.prefix).any(|(i, p)| t.body_matches(&text[i + p.len()..]))
    })
}

/// Does `s` start with a telling prefix and at least `min` bytes more?
pub fn telling(s: &str, min: usize) -> bool {
    ALL.iter().any(|t| t.telling && s.len() >= t.prefix.len() + min && s.starts_with(t.prefix))
}

/// The telling prefix `s` starts with, whatever follows.
pub fn telling_prefix(s: &str) -> Option<&'static str> {
    ALL.iter().find(|t| t.telling && s.starts_with(t.prefix)).map(|t| t.prefix)
}

/// Does `s` start like a JWT (`eyJ…`, 16 characters or more)?
pub fn jwt_like(s: &str) -> bool {
    s.starts_with(JWT) && s.len() >= 16
}

#[cfg(test)]
#[path = "vendor_tokens_tests.rs"]
mod tests;

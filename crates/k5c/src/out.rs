//! What the person reads: answers on stdout, our own lines on stderr behind
//! `[k5c]`, and the words for sizes, times and money.

use std::io::{self, Write};
use std::sync::OnceLock;

/// The token, so no line of ours can carry it ([`redact`]).
static SECRET: OnceLock<String> = OnceLock::new();

pub fn hide(token: &str) {
    let _ = SECRET.set(token.to_string());
}

/// `s` without the token (the whole of it, or its secret part alone), and
/// without anything else shaped like one: a token given by mistake, or one
/// a service sends back, isn't the configured one.
pub fn redact(s: &str) -> String {
    let s = hide_tokens(s);
    let Some(token) = SECRET.get() else { return s };
    let s = s.replace(token.as_str(), "k5c_[hidden]");
    match token.splitn(3, '_').nth(2) {
        Some(secret) if secret.len() >= 8 => s.replace(secret, "[hidden]"),
        _ => s,
    }
}

/// Each `k5c_<id>_<secret>` (a secret of 8 or more) as `k5c_[hidden]`.
fn hide_tokens(s: &str) -> String {
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("k5c_") {
        let after = &rest[i + 4..];
        let n = after.bytes().take_while(|b| word(*b)).count();
        let secret = after[..n].split_once('_').map_or("", |(id, secret)| if id.is_empty() { "" } else { secret });
        out.push_str(&rest[..i]);
        if secret.len() >= 8 {
            out.push_str("k5c_[hidden]");
            rest = &after[n..];
        } else {
            out.push_str("k5c_");
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// Characters that could move the cursor, recolour the screen or reorder the
/// text: the control characters, and Unicode's direction marks.
fn unsafe_to_show(c: char) -> bool {
    c.is_control() || matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Text that isn't ours (the service's, a file's name), fit to show on one
/// line: no control characters, no token.
pub fn clean(s: &str) -> String {
    let flat: String = s.chars().map(|c| if matches!(c, '\n' | '\t') { ' ' } else { c }).collect();
    redact(&flat.chars().filter(|c| !unsafe_to_show(*c)).collect::<String>())
}

/// JSON for `--json`, on one line. Control characters are escaped, not
/// dropped: a compact document has them only inside strings.
pub fn json(v: &serde_json::Value) -> String {
    let mut s = String::new();
    for c in v.to_string().chars() {
        if unsafe_to_show(c) {
            s.push_str(&format!("\\u{:04x}", c as u32));
        } else {
            s.push(c);
        }
    }
    redact(&s)
}

fn line(s: &str) {
    let _ = writeln!(io::stderr(), "[k5c] {}", redact(s));
}

/// A line of ours.
pub fn say(s: &str) {
    line(s);
}

/// A line of ours, for when nothing more will follow.
pub fn say_last(s: &str) {
    line(s);
}

/// An answer of ours on stdout (`get`, `list`), with a newline. A
/// reader that has gone away ends the program as a broken pipe would.
pub fn answer(s: &str) {
    let mut o = io::stdout().lock();
    if writeln!(o, "{}", redact(s)).and_then(|()| o.flush()).is_err() {
        std::process::exit(141);
    }
}

/// `4m 12s`.
pub fn duration(secs: u64) -> String {
    match (secs / 3600, secs / 60 % 60, secs % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, s) => format!("{m}m {s}s"),
        (h, m, s) => format!("{h}h {m}m {s}s"),
    }
}

/// The exact sum, at least two decimals: `$0.0025`, `$1.50`.
pub fn money(microusd: u64) -> String {
    let frac = format!("{:06}", microusd % 1_000_000);
    let kept = frac.trim_end_matches('0').len().max(2);
    format!("${}.{}", microusd / 1_000_000, &frac[..kept])
}

/// `1 file`, `3 files`.
pub fn count(n: u64, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// A Unix time as `2026-12-17 20:15:03Z`.
pub fn utc(unix: u64) -> String {
    let (days, s) = ((unix / 86_400) as i64, unix % 86_400);
    // Days since 1970 to a date (Howard Hinnant's civil_from_days).
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}Z", s / 3600, s / 60 % 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_for_time_money_and_size() {
        assert_eq!(duration(0), "0s");
        assert_eq!(duration(252), "4m 12s");
        assert_eq!(duration(7200), "2h 0m 0s");
        assert_eq!(money(2500), "$0.0025");
        assert_eq!(money(1), "$0.000001");
        assert_eq!(money(1_500_000), "$1.50");
        assert_eq!(money(36_000), "$0.036");
        assert_eq!(utc(0), "1970-01-01 00:00:00Z");
        assert_eq!(utc(951_782_399), "2000-02-28 23:59:59Z");
        assert_eq!(utc(951_782_400), "2000-02-29 00:00:00Z");
        assert_eq!(utc(1_797_538_503), "2026-12-17 20:15:03Z");
    }

    #[test]
    fn anything_shaped_like_a_token_is_hidden() {
        for (s, want) in [
            ("a k5c_other_s3cretsecret b", "a k5c_[hidden] b"),
            ("--token=k5c_x-1_ab_cd-ef_gh.", "--token=k5c_[hidden]."),
            ("k5c_a_12345678k5c_b_abcdefgh", "k5c_[hidden]"),
            ("k5c_a_1234567", "k5c_a_1234567"),
            ("k5c__secretsecret k5c_run k5c_ k5c", "k5c__secretsecret k5c_run k5c_ k5c"),
            ("é k5c_ü_secretsecret", "é k5c_ü_secretsecret"),
            ("x k5c_ab_s3cretsecrét", "x k5c_[hidden]ét"),
        ] {
            assert_eq!(hide_tokens(s), want, "{s}");
        }
    }

    #[test]
    fn text_that_isnt_ours_cant_touch_the_terminal() {
        assert_eq!(clean("a\x1b[31mred\x07\r\nb\u{9b}2J\u{202e}x"), "a[31mred b2Jx");
        assert_eq!(clean("a\u{61c}b\u{200f}c\u{2067}d"), "abcd", "the direction marks, Arabic's too");
        let v = serde_json::json!({"label": "x\u{1b}\u{9b}\u{7f}y"});
        assert_eq!(json(&v), "{\"label\":\"x\\u001b\\u009b\\u007fy\"}");
        assert_eq!(serde_json::from_str::<serde_json::Value>(&json(&v)).unwrap(), v);
    }
}

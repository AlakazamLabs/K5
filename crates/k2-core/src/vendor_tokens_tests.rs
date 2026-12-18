use super::*;
use crate::secret_paths::{scan_attachment, secret_line, SecretHit};
use std::path::{Path, PathBuf};

/// Words that start or look like a token and aren't one.
const PLAIN: &[&str] = &[
    "SG.md",
    "SG.2026.report.final",
    "SG.short.part",
    "ya29.",
    "ya29.notes",
    "ASIAPACIFICREGION",
    "ASIAPACIFICREGIONALS",
    "ASIAPACIFICSOUTHEAST",
    "EURASIANBUSINESSPARTNERS",
    "SOUTHEASTASIAPACIFICOPERATIONS",
    "task-1234567890abcdefghijklmnopqrstuv",
    "AKIAIOSFODNN7EXAMPLE",
    "xoxb-your-bot-token-goes-here",
    "glpat-your-gitlab-token-goes-here",
    "github_pat_your_token_goes_here",
    "sk-learn",
];

#[test]
fn each_kind_once_and_the_longer_prefix_first() {
    for (i, t) in ALL.iter().enumerate() {
        for later in &ALL[i + 1..] {
            assert!(!later.prefix.starts_with(t.prefix), "{} hides {}", t.prefix, later.prefix);
        }
        let s = t.sample();
        assert_eq!(at_start(&s), Some(t), "{s}");
        assert_eq!(find(&format!("use {s}, please")), Some(t), "{s}");
        assert_eq!(likely(&format!("KEY={s}")), Some(t), "{s}");
        assert_eq!(telling(&s, 8), t.telling, "{s}");
        assert_eq!(telling_prefix(&s), t.telling.then_some(t.prefix), "{s}");
    }
}

#[test]
fn a_word_that_only_starts_alike_is_no_token() {
    for w in PLAIN {
        assert_eq!(find(&format!("see {w} here")), None, "{w}");
        assert_eq!(likely(&format!("see {w} here")), None, "{w}");
    }
    // One character short or long of an exact length; a token inside a run of
    // base64 (a short prefix turns up there by chance).
    let google = ALL.iter().find(|t| t.prefix == "AIza").expect("Google").sample();
    assert!(find(&google).is_some());
    for near in [google[..google.len() - 1].to_string(), format!("{google}x"), format!("Zm9v{google}")] {
        assert_eq!(find(&near), None, "{near}");
    }
    let grid = ALL.iter().find(|t| t.prefix == "SG.").expect("SendGrid").sample();
    assert!(find(&grid).is_some());
    for near in [grid[..grid.len() - 1].to_string(), format!("{grid}x"), format!("MS{grid}")] {
        assert_eq!(find(&near), None, "{near}");
    }
}

/// Every place in this crate that hides or refuses a secret knows every
/// kind on the list, and leaves the look-alikes.
/// An AWS key is its 16 characters and no more, at the start of a word.
#[test]
fn an_aws_key_ends_where_its_word_does() {
    let aws = ALL.iter().find(|t| t.prefix == "AKIA").expect("AWS").sample();
    assert_eq!(find(&format!("key {aws} here")).map(|t| t.prefix), Some("AKIA"));
    for near in [format!("{aws}X"), format!("{aws}2"), format!("Z{aws}")] {
        assert_eq!(find(&near), None, "{near}");
        assert_eq!(at_start(&near), None, "{near}");
        assert_eq!(likely(&format!("see {near} here")), None, "{near}");
    }
    for w in ["ASIAPACIFICREGIONALS", "ASIAPACIFICSOUTHEAST"] {
        assert_eq!(at_start(w), None, "{w}");
    }
}

/// A Google access token made of parts (`ya29.c.…`, what a service account
/// or the metadata server hands out) is one token.
#[test]
fn a_google_access_token_in_parts_is_found() {
    let token = format!("ya29.c.{}", "b0AaekmQ9x".repeat(4));
    assert_eq!(find(&format!("Authorization: Bearer {token}")).map(|t| t.prefix), Some("ya29."));
    assert_eq!(at_start(&token).map(|t| t.prefix), Some("ya29."));
}

#[test]
fn every_place_covers_every_kind() {
    let book = crate::product_feedback::scrub::NameBook::default();
    let scrub = |s: &str| crate::product_feedback::scrub::scrub(s, &book);
    for t in ALL {
        let s = t.sample();
        let tail = &s[t.prefix.len()..];
        for (place, out) in [
            ("tool line", crate::agent_hooks::tool_line::redact(&format!("echo {s}"))),
            ("child label", crate::agent_hooks::tool_line::short_label(&format!("job {s}")).expect("a label")),
            ("App request path", crate::app_requests::safe_path(&format!("/hook/{s}/x"))),
            ("feedback word", scrub(&format!("got {s} back"))),
            ("feedback path", scrub(&format!("GET /hook/{s}/x 200"))),
            ("feedback URL", scrub(&format!("fetch https://h.example/hook/{s} failed"))),
            ("feedback list", scrub(&format!("id:{s} next"))),
        ] {
            assert!(!out.contains(tail), "{}: {place} shows it: {out}", t.prefix);
        }
        assert_eq!(scan_attachment("a.txt", format!("see {s}\n").as_bytes()).hit, Some(SecretHit::Content), "{s}: emailed file");
        assert_eq!(secret_line(&format!("intro\nuse {s} here")), Some((2, t.kind)), "{s}: agent template");
    }
    for w in PLAIN {
        assert_eq!(crate::app_requests::safe_path(&format!("/docs/{w}")), format!("/docs/{w}"));
        assert_eq!(scan_attachment("a.txt", format!("see {w}\n").as_bytes()).hit, None, "{w}");
        assert_eq!(secret_line(w), None, "{w}");
    }
    for w in ["SG.md", "SG.2026.report.final", "ASIAPACIFICREGION", "ya29.notes"] {
        assert_eq!(scrub(&format!("see {w} here")), format!("see {w} here"));
        assert_eq!(crate::agent_hooks::tool_line::redact(&format!("cat {w}")), format!("cat {w}"));
    }
}

/// Files that name a token's prefix to recognise or accept one, not to hide
/// it, each with why.
const NOT_REDACTION: &[(&str, &str)] = &[
    ("k2-core/src/compute/git.rs", "tells a person which kind of GitHub token they pasted, and takes only the fine-grained kind"),
    ("k2-core/src/sources/lint.rs", "warns that a source is about to use an account-wide key"),
    ("k2-core/src/agent_hooks/tool_line.rs", "hides any Stripe-looking word on a display line, on top of this list"),
    ("k2-vault/src/inject.rs", "suggests the host a key is for, from its prefix"),
    ("k5-cli/src/families/app/storage.rs", "notices a key typed where a secret's name goes"),
];

/// Prefixes the sweep below looks for beside the list's own: well-known
/// tokens it has no shape for yet. A place that starts hiding one adds it to
/// [`ALL`].
const WATCHED: &[&str] = &["eyJ", "sk_", "rk_", "sk_test_", "rk_test_", "npm_", "hf_", "xapp-", "whsec_", "shpat_", "dop_v1_"];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let p = e.expect("a folder entry").path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// `src` without its `#[cfg(test)]` inline modules (each to the closing brace
/// at its own indent).
fn shipped(src: &str) -> String {
    let mut out = String::new();
    let mut lines = src.lines().peekable();
    while let Some(l) = lines.next() {
        let opens = l.trim() == "#[cfg(test)]" && lines.peek().is_some_and(|n| n.trim_start().starts_with("mod ") && n.trim_end().ends_with('{'));
        if opens {
            let close = format!("{}}}", &l[..l.len() - l.trim_start().len()]);
            for skipped in lines.by_ref() {
                if skipped == close {
                    break;
                }
            }
            continue;
        }
        out.push_str(l);
        out.push('\n');
    }
    out
}

/// The prefixes `src` quotes whole (`"ghp_"`), comments left out.
fn quoted_prefixes(src: &str) -> Vec<&'static str> {
    let code: String = shipped(src).lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
    ALL.iter().map(|t| t.prefix).chain(WATCHED.iter().copied()).filter(|p| code.contains(&format!("\"{p}\""))).collect()
}

/// One list: no other shipped Rust file quotes a token prefix, so a new
/// place that hides secrets has to read this one.
#[test]
fn no_other_file_brings_its_own_list() {
    // The sweep sees one, and not one in a test module or a comment.
    assert_eq!(quoted_prefixes("const MINE: &[&str] = &[\"ghp_\", \"xoxb-\"];\n"), vec!["ghp_", "xoxb-"]);
    assert_eq!(quoted_prefixes("// \"ghp_\"\n#[cfg(test)]\nmod tests {\n    const T: &str = \"ghp_\";\n}\nfn f() {}\n"), Vec::<&str>::new());

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("crates/").to_path_buf();
    let mut files = Vec::new();
    for e in std::fs::read_dir(&root).expect("crates/") {
        let src = e.expect("a crate").path().join("src");
        if src.is_dir() {
            rust_files(&src, &mut files);
        }
    }
    rust_files(&root.parent().expect("the repo").join("src-tauri/src"), &mut files);
    assert!(files.len() > 500, "the sweep read {} files", files.len());
    let mut excused = Vec::new();
    for f in &files {
        let rel = f.strip_prefix(&root).unwrap_or(f).to_string_lossy().replace('\\', "/");
        let test_file = rel.ends_with("_tests.rs") || rel.ends_with("/tests.rs") || rel.contains("/tests/") || rel.contains("/tests_");
        if test_file || rel == "k2-core/src/vendor_tokens.rs" {
            continue;
        }
        let found = quoted_prefixes(&std::fs::read_to_string(f).unwrap_or_else(|e| panic!("{rel}: {e}")));
        if found.is_empty() {
            continue;
        }
        assert!(
            NOT_REDACTION.iter().any(|(file, _)| *file == rel),
            "{rel} has its own token prefixes {found:?}: read k2_core::vendor_tokens instead (add a missing kind there), so every place covers it"
        );
        excused.push(rel);
    }
    for (file, why) in NOT_REDACTION {
        assert!(excused.iter().any(|r| r == file), "{file} no longer names a prefix ({why}): take it off NOT_REDACTION");
    }
}

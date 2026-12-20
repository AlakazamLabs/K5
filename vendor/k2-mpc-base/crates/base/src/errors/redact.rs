//! No absolute path in what the kit hands out (v0.9.8): [`redact`].

use std::path::Path;

use super::Value;

/// `text` with every absolute path made safe to show: a path inside `root` becomes relative
/// to it (`root` itself becomes `.`), any other absolute path `<outside>`.
///
/// `root` is matched as given and as the file system resolves it (`/tmp` and `/private/tmp`
/// on macOS), so a path the kit canonicalised is found too; a Windows root also in each of its
/// spellings (`C:\ws`, `\\?\C:\ws`, `C:/ws`; `\\server\share`, `\\?\UNC\server\share`,
/// `//server/share`). Any other absolute path is a token starting with `/`, a drive (`C:\`,
/// `C:/`), a share (`\\server\share`) or a device (`\\?\`, `\\.\`) after a start of text, a
/// space, a quote, an opening bracket or `=`, up to the next space, quote, closing bracket,
/// comma, semicolon or `: ` (an OS error's separator). Relative paths and text with none of
/// these pass unchanged. The rules are the same on every platform: they read the text alone.
pub fn redact(text: &str, root: &Path) -> String {
    let mut roots = vec![trim(&root.to_string_lossy())];
    if let Ok(c) = std::fs::canonicalize(root) {
        let c = trim(&c.to_string_lossy());
        if !roots.contains(&c) {
            roots.push(c);
        }
    }
    let mut roots: Vec<String> = roots.iter().flat_map(|r| spellings(r)).collect();
    // the longest first, so `/private/tmp/w` wins over `/tmp/w` inside it
    roots.sort_by_key(|r| std::cmp::Reverse(r.len()));
    let mut t = text.to_owned();
    for r in roots.iter().filter(|r| !r.is_empty() && r.as_str() != "/") {
        t = strip_root(&t, r);
    }
    outside(&t)
}

/// The ways a path inside `root` may start: `root` as it is, and for a Windows one (a drive or
/// a share, however `root` spells it) its plain, `\\?\` and `/` forms.
fn spellings(root: &str) -> Vec<String> {
    let plain = match root.strip_prefix(r"\\?\UNC\") {
        Some(share) => format!(r"\\{share}"),
        None => root.strip_prefix(r"\\?\").unwrap_or(root).to_owned(),
    };
    let chars: Vec<(usize, char)> = plain.char_indices().collect();
    let drive = (plain.len() == 2 && plain.ends_with(':')) || starts_drive(&chars, 0);
    let share = plain.starts_with(r"\\") || plain.starts_with("//");
    if !drive && !share {
        return vec![root.to_owned()];
    }
    let plain = plain.replace('/', r"\");
    let long = match plain.strip_prefix(r"\\") {
        Some(share) => format!(r"\\?\UNC\{share}"),
        None => format!(r"\\?\{plain}"),
    };
    vec![long, plain.replace('\\', "/"), plain]
}

fn trim(s: &str) -> String {
    let t = s.trim_end_matches(['/', '\\']);
    if t.is_empty() {
        s.to_owned()
    } else {
        t.to_owned()
    }
}

/// Every `root` followed by a separator or the end of a path: relative (`.` for the root).
fn strip_root(t: &str, root: &str) -> String {
    let mut out = String::with_capacity(t.len());
    let mut rest = t;
    while let Some(i) = rest.find(root) {
        out.push_str(&rest[..i]);
        let after = &rest[i + root.len()..];
        match after.chars().next() {
            Some('/') | Some('\\') => {
                rest = &after[1..];
            }
            None => {
                out.push('.');
                rest = after;
            }
            Some(c) if ends(c) || c == ':' => {
                out.push('.');
                rest = after;
            }
            // a longer name that only starts like the root (`/ws` in `/wsx`): not it
            Some(_) => {
                out.push_str(&rest[i..i + root.len()]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// What ends a path token.
fn ends(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\'' | '`' | ')' | ']' | '}' | ',' | ';')
}

/// What may come right before a path token.
fn starts_after(c: Option<char>) -> bool {
    match c {
        None => true,
        Some(c) => c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '(' | '[' | '{' | '='),
    }
}

/// Whether a drive's path starts at `t[k]`: a letter, `:`, a separator.
fn starts_drive(t: &[(usize, char)], k: usize) -> bool {
    let at = |i: usize| t.get(i).map(|x| x.1);
    at(k).is_some_and(|c| c.is_ascii_alphabetic())
        && at(k + 1) == Some(':')
        && matches!(at(k + 2), Some('/' | '\\'))
}

/// Whether an absolute path starts at `t[k]`: `/name`; a drive's; a share's or a device's, two
/// separators, a name (`?` and `.` are the devices'), a separator and more. Text that escapes
/// each `\` (a path printed as a debug string) has twice as many at both places, so `\\d\\w`,
/// with two at both, is no path.
fn absolute_at(t: &[(usize, char)], k: usize) -> bool {
    let at = |i: usize| t.get(i).map(|x| x.1);
    let run = |i: usize, c: char| (i..).take_while(|&j| at(j) == Some(c)).count();
    if starts_drive(t, k) {
        return true;
    }
    let Some(c @ ('/' | '\\')) = at(k) else {
        return false;
    };
    let first = run(k, c);
    if first == 1 {
        return c == '/' && at(k + 1).is_some_and(|x| !ends(x));
    }
    let name = k + first;
    let in_name = |x: char| x.is_alphanumeric() || matches!(x, '.' | '-' | '_' | '$' | '?');
    let end = name + (name..).take_while(|&j| at(j).is_some_and(in_name)).count();
    let after = match run(end, c) {
        // the other separator: Windows takes the two mixed
        0 if matches!(at(end), Some('/' | '\\')) => end + 1,
        0 => return false,
        n if c == '\\' && 2 * n != first => return false,
        n => end + n,
    };
    end > name && at(after).is_some_and(|x| !ends(x))
}

/// Every remaining absolute path: `<outside>`.
fn outside(t: &str) -> String {
    let chars: Vec<(usize, char)> = t.char_indices().collect();
    let mut out = String::with_capacity(t.len());
    let mut k = 0;
    while k < chars.len() {
        let (_, c) = chars[k];
        let prev = (k > 0).then(|| chars[k - 1].1);
        if starts_after(prev) && absolute_at(&chars, k) {
            // up to the token's end, or ": " (an OS error's separator)
            let mut j = k + 1;
            while j < chars.len() {
                let x = chars[j].1;
                if ends(x) || (x == ':' && chars.get(j + 1).map_or(true, |y| y.1 == ' ')) {
                    break;
                }
                j += 1;
            }
            out.push_str("<outside>");
            k = j;
            continue;
        }
        out.push(c);
        k += 1;
    }
    out
}

/// Every string in `v`, through [`redact`].
pub(super) fn value(v: &mut Value, root: &Path) {
    match v {
        Value::Str(s) => *s = redact(s, root),
        Value::List(l) => l.iter_mut().for_each(|x| value(x, root)),
        Value::Obj(o) => o.iter_mut().for_each(|(_, x)| value(x, root)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inside_relative_outside_hidden() {
        let root = Path::new("/w/space");
        assert_eq!(
            redact("/w/space/a/b.md: not found", root),
            "a/b.md: not found"
        );
        assert_eq!(
            redact("root /w/space is not a folder", root),
            "root . is not a folder"
        );
        assert_eq!(
            redact(
                "/w/space/a.md resolves to /etc/passwd, outside the root",
                root
            ),
            "a.md resolves to <outside>, outside the root"
        );
        assert_eq!(redact("(\"/home/x/y\")", root), "(\"<outside>\")");
        assert_eq!(
            redact("C:\\Users\\x\\f.md: denied", root),
            "<outside>: denied"
        );
        // not paths
        assert_eq!(
            redact("s/files/docs/g and a/b", root),
            "s/files/docs/g and a/b"
        );
        assert_eq!(redact("50/50 split", root), "50/50 split");
        // a sibling that only starts like the root
        assert_eq!(redact("/w/spacex/f", root), "<outside>");
    }

    /// Windows' spellings of an absolute path, inside and outside the root, whichever way the
    /// root is spelled. Plain string work, so the same row holds on every platform: the kit
    /// resolves a root to its `\\?\` form on Windows, and each path under another one carries a
    /// person's name.
    #[test]
    fn every_windows_spelling_is_made_safe() {
        for root in [
            r"C:\Users\ann\ws",
            r"\\?\C:\Users\ann\ws",
            "C:/Users/ann/ws",
            r"C:\Users\ann\ws\",
        ] {
            let root = Path::new(root);
            for (path, want) in [
                (r"C:\Users\ann\ws\docs\a.md", r"docs\a.md"),
                (r"\\?\C:\Users\ann\ws\docs\a.md", r"docs\a.md"),
                ("C:/Users/ann/ws/docs/a.md", "docs/a.md"),
                (r"\\?\C:\Users\ann\ws", "."),
            ] {
                let got = redact(&format!("{path}: denied"), root);
                assert_eq!(got, format!("{want}: denied"), "{root:?}: {path}");
            }
        }
        for root in [r"\\nas\team\ws", r"\\?\UNC\nas\team\ws", "//nas/team/ws"] {
            let root = Path::new(root);
            for (path, want) in [
                (r"\\nas\team\ws\docs\a.md", r"docs\a.md"),
                (r"\\?\UNC\nas\team\ws\docs\a.md", r"docs\a.md"),
                ("//nas/team/ws/docs/a.md", "docs/a.md"),
            ] {
                let got = redact(&format!("{path}: denied"), root);
                assert_eq!(got, format!("{want}: denied"), "{root:?}: {path}");
            }
        }
        for root in ["/w/space", r"C:\Users\ann\ws", r"\\nas\team\ws"] {
            let root = Path::new(root);
            for path in [
                r"C:\Users\bob\f.md",
                "C:/Users/bob/f.md",
                r"\\?\C:\Users\bob\f.md",
                r"\\?\UNC\nas\bob\f.md",
                r"\\nas\bob\f.md",
                r"\\nas/bob/f.md",
                "//nas/bob/f.md",
                r"\\.\C:\Users\bob\f.md",
                // a sibling that only starts like a root
                r"\\?\C:\Users\ann\ws2\f.md",
                r"\\nas\team\ws2\f.md",
            ] {
                let got = redact(&format!("{path}: denied"), root);
                assert_eq!(got, "<outside>: denied", "{root:?}: {path}");
                // as a debug string prints it: each `\` twice, in quotes
                let got = redact(&format!("open {path:?}"), root);
                assert_eq!(got, "open \"<outside>\"", "{root:?}: {path:?}");
            }
            for text in [
                r"\d+\.\w+",
                r"\\d\\w",
                "https://example.org/a",
                "a//b",
                "// a comment",
                "12:/3",
            ] {
                assert_eq!(redact(text, root), text, "{root:?}: not a path");
            }
        }
    }
}

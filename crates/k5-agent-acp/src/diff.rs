//! A unified diff of one file's old and new text, for an edit too large to
//! send as snippets. One hunk: the common leading and trailing lines are
//! cut to three lines of context and everything between is replaced. Not
//! minimal, always correct, and linear in the text's size.

const CONTEXT: usize = 3;

/// The unified diff from `old` (absent: a new file) to `new`, for `path`.
pub(crate) fn unified(path: &str, old: Option<&str>, new: &str) -> String {
    let a: Vec<&str> = old.map(|o| o.split_inclusive('\n').collect()).unwrap_or_default();
    let b: Vec<&str> = new.split_inclusive('\n').collect();
    let mut prefix = 0;
    while prefix < a.len() && prefix < b.len() && a[prefix] == b[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < a.len() - prefix && suffix < b.len() - prefix && a[a.len() - 1 - suffix] == b[b.len() - 1 - suffix] {
        suffix += 1;
    }
    let mut out = String::new();
    match old {
        Some(_) => out.push_str(&format!("--- a/{path}\n")),
        None => out.push_str("--- /dev/null\n"),
    }
    out.push_str(&format!("+++ b/{path}\n"));
    if prefix == a.len() && prefix == b.len() {
        return out;
    }
    let lead = prefix.saturating_sub(CONTEXT);
    let trail_a = (a.len() - suffix + CONTEXT.min(suffix)).min(a.len());
    let trail_b = (b.len() - suffix + CONTEXT.min(suffix)).min(b.len());
    let len_a = trail_a - lead;
    let len_b = trail_b - lead;
    let start = |len: usize| if len == 0 { lead } else { lead + 1 };
    out.push_str(&format!("@@ -{},{} +{},{} @@\n", start(len_a), len_a, start(len_b), len_b));
    let mut line = |mark: char, l: &str| {
        out.push(mark);
        out.push_str(l);
        if !l.ends_with('\n') {
            out.push_str("\n\\ No newline at end of file\n");
        }
    };
    for l in &a[lead..prefix] {
        line(' ', l);
    }
    for l in &a[prefix..a.len() - suffix] {
        line('-', l);
    }
    for l in &b[prefix..b.len() - suffix] {
        line('+', l);
    }
    for l in &a[a.len() - suffix..trail_a] {
        line(' ', l);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_changed_line_keeps_three_lines_of_context() {
        let old = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";
        let new = "1\n2\n3\n4\nfive\n6\n7\n8\n9\n";
        assert_eq!(
            unified("src/a.txt", Some(old), new),
            "--- a/src/a.txt\n+++ b/src/a.txt\n@@ -2,7 +2,7 @@\n 2\n 3\n 4\n-5\n+five\n 6\n 7\n 8\n"
        );
    }

    #[test]
    fn a_new_file_and_a_missing_final_newline() {
        assert_eq!(unified("n.txt", None, "a\nb"), "--- /dev/null\n+++ b/n.txt\n@@ -0,0 +1,2 @@\n+a\n+b\n\\ No newline at end of file\n");
        assert_eq!(unified("same", Some("x\n"), "x\n"), "--- a/same\n+++ b/same\n");
    }
}

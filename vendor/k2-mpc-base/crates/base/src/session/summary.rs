//! What an edit changed, in lines: the ranges to flash and the `(+added -removed)` summary.

use super::position::LineRange;
use crate::text::diff::{self, Hunk};
use crate::text::live::{LiveText, Seen};
use crate::text::myers::{self, Budget};

/// Lines of `after` touched by `hunks` (in `before` coordinates), merged when they touch.
/// A pure deletion marks the line where it happened. The line numbers come from `after`'s index.
pub(crate) fn changed_lines(root: &str, after: &LiveText, hunks: &[Hunk]) -> Vec<LineRange> {
    let mut counts = after.counts();
    let mut out: Vec<LineRange> = Vec::new();
    let mut delta = 0isize;
    for h in hunks {
        let ns = (h.start as isize + delta) as usize;
        let ne = ns + h.insert.len();
        delta += h.insert.len() as isize - (h.end - h.start) as isize;
        let line = counts.breaks(ns) + 1;
        let last = if ne > ns {
            counts.breaks(ne - 1) + 1
        } else {
            line
        };
        match out.last_mut() {
            Some(prev) if prev.last + 1 >= line => prev.last = prev.last.max(last),
            _ => out.push(LineRange {
                root: root.to_owned(),
                first: line,
                last,
            }),
        }
    }
    out
}

/// The bytes of `after` from the start of the first line `hunks` (in the text before's
/// coordinates) touched to the end of the last (its `\n` left out): the lines
/// [`changed_lines`] names, found from the hunks by looking out to the nearest line breaks, so it
/// costs those lines and never the text. `None` without a hunk.
pub(crate) fn edited_span(after: &LiveText, hunks: &[Hunk]) -> Option<(usize, usize)> {
    let (first, (last, before_last)) = (hunks.first()?, hunks.split_last()?);
    let grown: isize = before_last
        .iter()
        .map(|h| h.insert.len() as isize - (h.end - h.start) as isize)
        .sum();
    let at = (last.start as isize + grown) as usize;
    // a `\n` inserted last ends the last line it typed: the line after is not the edit's
    let own_break = !crate::beta_plant::planted("edited-span-takes-next-line");
    let in_last = at + last.insert.len().saturating_sub(usize::from(own_break));
    Some((
        after.start_of_line(first.start),
        after.next_break(in_last).unwrap_or(after.len()),
    ))
}

/// `(lines added, lines removed)` as a line diff (`diff -u`) would count them, computed only
/// over the lines the hunks touch. A change inside one line is that line, changed, whatever its
/// length: only what the hunks span is compared.
pub(crate) fn line_counts(before: &LiveText, after: &LiveText, hunks: &[Hunk]) -> (usize, usize) {
    // the places asked for are in order: each search goes on from the last one
    let (mut starts, mut ends) = (Seen::default(), Seen::default());
    // groups of hunks over disjoint line spans, with the bytes of the old text each spans
    struct Group {
        lines: (usize, usize),
        shift: isize,
        grow: isize,
        span: (usize, usize),
    }
    let mut groups: Vec<Group> = Vec::new();
    let mut delta = 0isize;
    for h in hunks {
        let last = if h.end > h.start { h.end - 1 } else { h.start };
        let grow = h.insert.len() as isize - (h.end - h.start) as isize;
        // in the lines of the hunk before: no search (the old way searched for every hunk)
        if let Some(g) = groups
            .last_mut()
            .filter(|g| last < g.lines.1 && !old_loops!())
        {
            g.grow += grow;
            g.span.1 = h.end;
            delta += grow;
            continue;
        }
        let (s, e) = match old_loops!() {
            // the old way: each search from the text's start
            true => (before.start_of_line(h.start), before.next_break(last)),
            false => (
                before.start_of_line_from(h.start, &mut starts),
                before.next_break_from(last, &mut ends),
            ),
        };
        let e = e.map_or(before.len(), |k| k + 1);
        match groups.last_mut() {
            Some(g) if s < g.lines.1 => {
                g.lines.1 = g.lines.1.max(e);
                g.grow += grow;
                g.span.1 = h.end;
            }
            _ => groups.push(Group {
                lines: (s, e),
                shift: delta,
                grow,
                span: (h.start, h.end),
            }),
        }
        delta += grow;
    }
    let (mut added, mut removed) = (0, 0);
    // One work budget for the whole count, so it is deterministic and O(input) (see text/myers.rs).
    let mut budget = Budget::for_input(before.len() + after.len());
    for g in groups {
        let ((s, e), (a, b), d0, d) = (g.lines, g.span, g.shift, g.grow);
        let new_at = |p: usize, shift: isize| (p as isize + shift) as usize;
        let (ns, ne) = (new_at(s, d0), new_at(e, d0 + d));
        let (old, new) = (&before[a..b], &after[new_at(a, d0)..new_at(b, d0 + d)]);
        text_work!(walked, (old.len() + new.len()) as u64);
        if !old.contains('\n') && !new.contains('\n') {
            if old != new {
                added += usize::from(ne > ns);
                removed += usize::from(e > s);
            }
            continue;
        }
        let (old, new) = (&before[s..e], &after[ns..ne]);
        for c in myers::diff(&diff::lines(old), &diff::lines(new), &mut budget) {
            added += c.new.len();
            removed += c.old.len();
        }
    }
    (added, removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::diff;

    fn sum(before: &str, after: &str) -> (Vec<(usize, usize)>, (usize, usize)) {
        let hs = diff::hunks(before, after);
        let ch = changed_lines("r", &after.to_owned().into(), &hs)
            .into_iter()
            .map(|r| (r.first, r.last))
            .collect();
        let text = |t: &str| LiveText::from(t.to_owned());
        (ch, line_counts(&text(before), &text(after), &hs))
    }

    #[test]
    fn counts_like_diff() {
        assert_eq!(sum("a\nb\nc\n", "a\nB\nc\n"), (vec![(2, 2)], (1, 1)));
        assert_eq!(sum("a\nb\nc\n", "a\nb\nx\ny\nc\n"), (vec![(3, 4)], (2, 0)));
        assert_eq!(sum("a\nb\nc\n", "a\nc\n"), (vec![(2, 2)], (0, 1)));
        assert_eq!(
            sum("a\nb\nc\nd\ne\n", "A\nb\nc\nd\nE\n"),
            (vec![(1, 1), (5, 5)], (2, 2))
        );
        assert_eq!(sum("word here\n", "word there\n"), (vec![(1, 1)], (1, 1)));
        assert_eq!(sum("", "x\ny\n"), (vec![(1, 2)], (2, 0)));
        assert_eq!(
            sum("x", "x\ny"),
            (vec![(1, 2)], (2, 1)),
            "no final newline: like diff -u"
        );
    }
}

//! Which roles had rights on tables taken away since another copy of their
//! database was left. K2 keeps what was asked (`db role add`, `db role
//! set`), not the rights as they stand, so a copy keeps the rights of its
//! moment; what is said here is where to look and what puts it right.
//!
//! The steps are gone through in order, up to that moment and to now, and
//! the two compared: a right taken away and given back isn't named.

use std::collections::BTreeMap;

use super::record::{self, Role};
use super::rights::{Want, Which};
use super::StepError;
use k2_core::brand::CLI_NAME;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    None,
    Read,
    Write,
}

/// What was last asked: for all tables, and for each named since.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Asked {
    all: Option<Level>,
    named: BTreeMap<String, Level>,
}

impl Asked {
    /// Within one step a name counts over `all`.
    fn step(&mut self, w: &Want) {
        let each = [(&w.none, Level::None), (&w.read, Level::Read), (&w.write, Level::Write)];
        for (which, level) in each {
            if *which == Which::All {
                *self = Asked { all: Some(level), named: BTreeMap::new() };
            }
        }
        for (which, level) in each {
            if let Which::Named(names) = which {
                self.named.extend(names.iter().map(|n| (n.strip_prefix("public.").unwrap_or(n).to_string(), level)));
            }
        }
    }

    fn on(&self, table: &str) -> Option<Level> {
        self.named.get(table).copied().or(self.all)
    }
}

/// Is `now` less than `then`? A right nobody asked for here may be there by
/// hand, so taking one away counts then too.
fn less(then: Option<Level>, now: Option<Level>) -> bool {
    match (then, now) {
        (Some(t), Some(n)) => n < t,
        (None, n) => n == Some(Level::None),
        _ => false,
    }
}

/// The options of `db role set` that give what is asked now where it is less
/// than what was asked then. `None`: nothing is.
fn narrower(then: &Asked, now: &Asked) -> Option<String> {
    let mut by: BTreeMap<Level, Vec<String>> = BTreeMap::new();
    if less(then.all, now.all) {
        // `all` puts every table back, so what is asked by name goes along.
        by.entry(now.all?).or_default().push("all".into());
        for (t, l) in now.named.iter().filter(|(_, l)| Some(**l) != now.all) {
            by.entry(*l).or_default().push(t.clone());
        }
    } else {
        let names: std::collections::BTreeSet<&String> = then.named.keys().chain(now.named.keys()).collect();
        for t in names {
            if let Some(l) = now.on(t).filter(|l| less(then.on(t), Some(*l))) {
                by.entry(l).or_default().push(t.clone());
            }
        }
    }
    let flag = |l: &Level| match l {
        Level::None => "--no-access",
        Level::Read => "--read",
        Level::Write => "--write",
    };
    // `all` and names can't share an option: a step of its own for `all`.
    let flags: Vec<String> = by.iter().map(|(l, t)| format!("{} {}", flag(l), t.join(","))).collect();
    (!flags.is_empty()).then(|| flags.join(" "))
}

/// A line for each of `roles` that may do more on a copy of the moment
/// `since` than was asked for it after that.
pub fn lines(db: &str, database_id: &str, roles: &[Role], since: i64) -> Result<Vec<String>, StepError> {
    let steps = record::rights_asked(database_id)?;
    let mut out = Vec::new();
    for r in roles {
        let (mut then, mut now) = (Asked::default(), Asked::default());
        for (_, at, operation, want) in steps.iter().filter(|(name, ..)| *name == r.name) {
            if operation == "role.add" {
                // A role of the name before this one isn't it.
                (then, now) = (Asked::default(), Asked::default());
            }
            now.step(want);
            if *at < since {
                then = now.clone();
            }
        }
        if let Some(flags) = narrower(&then, &now) {
            out.push(format!(
                "{name} had rights on tables taken away after this copy was left, and has them here: look with {CLI_NAME} db role list --db {db}; {CLI_NAME} db role set {name} {flags} --db {db} takes them away here too (without a table this copy doesn't have).",
                name = r.name
            ));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn want(read: &str, write: &str, none: &str) -> Want {
        Want::of(read, write, none).expect("rights")
    }
    fn asked(steps: &[Want]) -> Asked {
        let mut a = Asked::default();
        steps.iter().for_each(|w| a.step(w));
        a
    }
    /// What is said of the steps `before` the copy was left and `after`.
    fn said(before: &[Want], after: &[Want]) -> Option<String> {
        narrower(&asked(before), &asked(&[before, after].concat()))
    }

    #[test]
    fn only_what_is_less_now_is_named() {
        let all = want("", "all", "");
        assert_eq!(said(&[all.clone()], &[]), None, "nothing since");
        assert_eq!(said(&[all.clone()], &[want("", "", "payroll")]).as_deref(), Some("--no-access payroll"));
        assert_eq!(said(&[all.clone()], &[want("payroll", "", "")]).as_deref(), Some("--read payroll"), "reading takes writing away");
        assert_eq!(said(&[all.clone()], &[want("", "", "payroll"), want("", "payroll", "")]), None, "taken and given back");
        assert_eq!(said(&[all.clone()], &[want("", "", "payroll"), want("payroll", "", "")]).as_deref(), Some("--read payroll"), "given back in part");
        assert_eq!(said(&[want("orders", "", "")], &[want("", "orders", "")]), None, "more isn't less");
        assert_eq!(said(&[want("orders", "", "")], &[want("", "", "public.orders")]).as_deref(), Some("--no-access orders"), "one table, two spellings");
        assert_eq!(said(&[], &[want("", "", "payroll")]).as_deref(), Some("--no-access payroll"), "one that had it by hand");
        assert_eq!(said(&[], &[want("payroll", "", "")]), None);
    }

    #[test]
    fn all_tables_and_names_together() {
        let all = want("", "all", "");
        assert_eq!(said(&[all.clone()], &[want("all", "", "")]).as_deref(), Some("--read all"));
        assert_eq!(said(&[all.clone()], &[want("orders", "", "all")]).as_deref(), Some("--no-access all --read orders"), "only these");
        assert_eq!(said(&[all.clone(), want("", "", "payroll")], &[want("all", "", ""), want("", "all", "payroll")]), None, "as it was");
        assert_eq!(said(&[want("", "all", "payroll")], &[want("", "", "orders")]).as_deref(), Some("--no-access orders"), "payroll was closed already");
        // Once more over what it says changes nothing.
        let now = asked(&[all, want("orders", "", "all")]);
        let mut again = now.clone();
        again.step(&want("orders", "", "all"));
        assert_eq!(again, now);
    }
}

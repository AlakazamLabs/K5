//! The command line, read by hand: a verb, its options in either form
//! (`--size l`, `--size=l`), its names.

use crate::out;

/// What a verb's options look like: the ones with a value, and the flags.
pub struct Shape {
    pub values: &'static [&'static str],
    pub flags: &'static [&'static str],
}

#[derive(Default, Debug)]
pub struct Args {
    values: Vec<(&'static str, String)>,
    flags: Vec<&'static str>,
    pub names: Vec<String>,
    /// What came after `--`.
    pub rest: Option<Vec<String>>,
}

/// An argument as an error may repeat it: never a value, which could be a
/// token given by mistake.
pub(crate) fn shown(a: &str) -> String {
    let a = a.split('=').next().unwrap_or("");
    if a.contains("k5c_") { "an argument that looks like a token".into() } else { out::clean(a) }
}

/// Is `--help` or `-h` among a verb's options? Not as another's value
/// (`--label -h`).
pub fn asks_help(args: &[String], shape: &Shape) -> bool {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--help" || a == "-h" {
            return true;
        }
        if a.strip_prefix("--").is_some_and(|n| shape.values.contains(&n)) {
            it.next();
        }
    }
    false
}

impl Args {
    pub fn read(args: &[String], shape: &Shape) -> Result<Args, String> {
        let mut got = Args::default();
        let mut it = args.iter();
        while let Some(a) = it.next() {
            if a == "--" {
                got.rest = Some(it.cloned().collect());
                break;
            }
            let Some(opt) = a.strip_prefix("--") else {
                if a.starts_with('-') && a.len() > 1 {
                    return Err(format!("unknown option {}", shown(a)));
                }
                got.names.push(a.clone());
                continue;
            };
            let (name, inline) = match opt.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (opt, None),
            };
            if let Some(n) = shape.flags.iter().find(|f| **f == name) {
                if inline.is_some() {
                    return Err(format!("--{n} takes no value"));
                }
                got.flags.push(n);
            } else if let Some(n) = shape.values.iter().find(|f| **f == name) {
                let v = inline.or_else(|| it.next().cloned()).ok_or_else(|| format!("--{n} needs a value"))?;
                got.values.push((n, v));
            } else {
                return Err(format!("unknown option {}", shown(a)));
            }
        }
        Ok(got)
    }

    pub fn flag(&self, name: &str) -> bool {
        self.flags.contains(&name)
    }

    /// Every value of an option that repeats.
    pub fn all(&self, name: &'static str) -> impl Iterator<Item = &str> {
        self.values.iter().filter(move |(n, _)| *n == name).map(|(_, v)| v.as_str())
    }

    pub fn one(&self, name: &'static str) -> Result<Option<&str>, String> {
        let mut all = self.all(name);
        match (all.next(), all.next()) {
            (_, Some(_)) => Err(format!("--{name} is given twice")),
            (v, None) => Ok(v),
        }
    }

    /// For a verb that takes no names.
    pub fn no_names(&self) -> Result<(), String> {
        match (&self.names.first(), &self.rest) {
            (Some(n), _) => Err(format!("what is {}?", shown(n))),
            (None, Some(_)) => Err("-- belongs to k5c run".into()),
            _ => Ok(()),
        }
    }

    /// The run ids given.
    pub fn ids(&self) -> Result<&[String], String> {
        if self.names.is_empty() || self.rest.is_some() {
            return Err("name a run (r_…): k5c list shows them".into());
        }
        match self.names.iter().find(|n| !crate::api::id_ok(n) || n.starts_with("k5c_")) {
            Some(n) => Err(format!("{} isn't a run's id (r_…)", shown(n))),
            None => Ok(&self.names),
        }
    }

    pub fn id(&self) -> Result<&str, String> {
        match self.ids()? {
            [id] => Ok(id),
            _ => Err("one run at a time".into()),
        }
    }
}

/// `90s`, `30m`, `2h`, `1h30m`, in seconds.
pub fn duration(s: &str) -> Result<u64, String> {
    let bad = || format!("--timeout {}: give it as 90s, 30m or 1h30m", shown(s));
    let (mut total, mut digits) = (0u64, String::new());
    for c in s.chars() {
        let unit = match c {
            '0'..='9' => {
                digits.push(c);
                continue;
            }
            's' => 1,
            'm' => 60,
            'h' => 3600,
            _ => return Err(bad()),
        };
        let n: u64 = digits.parse().map_err(|_| bad())?;
        total = n.checked_mul(unit).and_then(|n| n.checked_add(total)).ok_or_else(bad)?;
        digits.clear();
    }
    if !digits.is_empty() || total == 0 { Err(bad()) } else { Ok(total) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHAPE: Shape = Shape { values: &["size", "env"], flags: &["json"] };

    fn read(a: &[&str]) -> Result<Args, String> {
        Args::read(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &SHAPE)
    }

    #[test]
    fn options_names_and_the_command() {
        let a = read(&["x", "--size=l", "--env", "A=1", "--env=B=2=3", "--json", "y", "--", "npm", "--json", "--"]).unwrap();
        assert_eq!(a.one("size").unwrap(), Some("l"));
        assert_eq!(a.all("env").collect::<Vec<_>>(), ["A=1", "B=2=3"]);
        assert!(a.flag("json"));
        assert_eq!(a.names, ["x", "y"]);
        assert_eq!(a.rest.unwrap(), ["npm", "--json", "--"]);
        assert!(read(&["--env=1", "--env=2"]).unwrap().one("env").is_err());
        for bad in [&["--size"][..], &["--json=1"], &["--nope"], &["-x"]] {
            assert!(read(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn help_is_an_option_and_not_a_value() {
        let asks = |a: &[&str]| asks_help(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &SHAPE);
        for yes in [&["-h"][..], &["x", "--help"], &["--json", "-h"], &["--size", "l", "--help"], &["--size=l", "-h"], &["--nope", "-h"]] {
            assert!(asks(yes), "{yes:?}");
        }
        for no in [&[][..], &["--size", "-h"], &["--env", "--help", "x"], &["--size=-h"]] {
            assert!(!asks(no), "{no:?}");
        }
    }

    #[test]
    fn a_token_given_by_mistake_isnt_repeated() {
        for a in ["--token=k5c_ab_hunter2hunter2", "--k5c_ab_hunter2hunter2", "-k5c_ab_hunter2hunter2"] {
            assert!(!read(&[a]).unwrap_err().contains("hunter2"), "{a}");
        }
        let a = read(&["k5c_ab_hunter2hunter2"]).unwrap();
        assert!(!a.id().unwrap_err().contains("hunter2") && !a.no_names().unwrap_err().contains("hunter2"));
    }

    #[test]
    fn durations() {
        for (s, n) in [("90s", 90), ("30m", 1800), ("2h", 7200), ("1h30m", 5400)] {
            assert_eq!(duration(s), Ok(n));
        }
        for bad in ["", "30", "0s", "m", "1d", "-1s", "1.5h", "99999999999999999999s", "9999999999999999999h", "1h30"] {
            assert!(duration(bad).is_err(), "{bad:?}");
        }
    }
}

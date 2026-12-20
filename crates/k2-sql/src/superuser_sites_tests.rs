//! `superuser_sites.txt` names every place that runs psql as postgres or as a
//! role, in this crate, the daemon and the root helper.

use std::collections::BTreeMap;
use std::path::Path;

const LIST: &str = include_str!("superuser_sites.txt");
const WORDS: [&str; 12] = ["server", "catalog", "rights", "setup", "rows", "analyze", "live", "dump", "files", "restore", "login", "door"];
/// Functions, by their whole name.
const NAMED: [&str; 6] = ["su_psql", "su_role_sql", "psql", "su", "su_cluster", "sql_at"];
const CALLS: [&str; 13] = [
    "helper_psql(", "count(ctx", "\"psql\"", "PSQL.to_string()", "root_helper_pg_call(", "bin(\"pg_dump\")", "bin(\"pg_restore\")", "\"pg_basebackup\"",
    "\"reindexdb\"", "\"vacuumdb\"", "\"clusterdb\"", "tokio_postgres::Config::new()", "tokio_postgres::connect(",
];

fn calls(code: &str, name: &str) -> bool {
    let call = format!("{name}(");
    code.match_indices(&call).any(|(i, _)| !code[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '.'))
}

/// A cluster's `sql(major, database, text)`, whatever holds the cluster;
/// not a `sql(name)` that only writes SQL.
fn calls_sql(code: &str) -> bool {
    code.match_indices(".sql(").any(|(i, m)| {
        let rest = &code[i + m.len()..];
        rest.split_once(')').map_or(rest, |(args, _)| args).contains(',') || rest.trim().is_empty()
    })
}

/// Does this line of code run psql, or reach Postgres another way? A call
/// may go on over the next lines.
fn runs_psql(code: &str) -> bool {
    let t = code.trim();
    !t.starts_with("//") && (CALLS.iter().any(|c| code.contains(c)) || NAMED.iter().any(|n| calls(code, n)) || calls_sql(code) || t.ends_with(" count("))
}

fn is_test_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    ["tests.rs", "test_pg.rs", "real_move.rs"].contains(&name)
        || ["_tests.rs", "_test.rs", "_fixture.rs"].iter().any(|e| name.ends_with(e))
        || name.contains("real_pg")
        || path.contains("/tests/")
}

/// The function a line begins, if it does.
fn begins(line: &str) -> Option<&str> {
    let mut r = line.trim_start();
    if let Some(x) = r.strip_prefix("pub") {
        r = if x.starts_with('(') { x.split_once(')')?.1 } else { x }.trim_start();
    }
    for w in ["const ", "async ", "unsafe "] {
        r = r.strip_prefix(w).unwrap_or(r);
    }
    r.strip_prefix("fn ")?.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).next()
}

/// function → how many lines of it run psql, outside test code.
fn scan(text: &str) -> BTreeMap<String, usize> {
    let lines: Vec<&str> = text.lines().collect();
    let (mut found, mut inside, mut i) = (BTreeMap::new(), "-", 0);
    while i < lines.len() {
        let (l, t) = (lines[i], lines[i].trim());
        if ["#[cfg(test)]", "#[cfg(any(test", "#[cfg(all(test"].iter().any(|c| t.starts_with(c)) {
            // Over the item it is on: one line, or a block to the brace
            // that stands as far in as the attribute.
            let end = format!("{}}}", &l[..l.len() - l.trim_start().len()]);
            i += 1;
            if t.ends_with([';', ',', '}']) {
                continue;
            }
            while i < lines.len() && lines[i].trim().starts_with("#[") {
                i += 1;
            }
            while i < lines.len() && !lines[i].trim_end().ends_with(['{', ';', ',', '}']) {
                i += 1;
            }
            if i < lines.len() && lines[i].trim_end().ends_with('{') {
                while i < lines.len() && !lines[i].starts_with(&end) {
                    i += 1;
                }
            }
            i += 1;
            continue;
        }
        let mut code = l;
        if let Some(f) = begins(l) {
            inside = f;
            // Its body may begin, or be, on the same line.
            code = l.split_once('{').map_or("", |(_, body)| body);
        }
        if runs_psql(code) {
            *found.entry(inside.to_string()).or_default() += 1;
        }
        i += 1;
    }
    found
}

fn walk(crates: &Path, dir: &Path, found: &mut BTreeMap<(String, String), usize>) {
    for e in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let p = e.expect("an entry").path();
        if p.is_dir() {
            walk(crates, &p, found);
            continue;
        }
        let name = format!("crates/{}", p.strip_prefix(crates).expect("under crates").to_string_lossy());
        if name.ends_with(".rs") && !is_test_file(&name) {
            let text = std::fs::read_to_string(&p).expect("a source file");
            found.extend(scan(&text).into_iter().map(|(f, n)| ((name.clone(), f), n)));
        }
    }
}

#[test]
fn a_call_is_found_wherever_it_stands() {
    let code = "pub(crate) fn one(c: &C) { c.helper_psql(1); }
fn su_psql(a: u8) {
    // su_psql( is only named here
    let b = psql(
        ops,
    );
    guest_psql(b);
    run.ops
        .sql(b, db, text);
    cluster.sql(16, db, text);
    names.sql(b);
}
#[cfg(test)] fn in_one_line() { su_psql(1); }
fn next() { su_psql(1); }
#[cfg(test)]
pub(crate) mod seam {
    fn t() {
        su_psql(1);
    }
}
#[cfg(any(test, feature = \"x\"))]
fn only_in_tests() {
    su_psql(1);
}
impl X {
    #[cfg(test)]
    fn t(&self) {
        su_psql(1);
    }
    fn after(&self) {
        su_psql(1);
    }
}
";
    let found: Vec<(String, usize)> = scan(code).into_iter().collect();
    assert_eq!(found, [("after", 1), ("next", 1), ("one", 1), ("su_psql", 3)].map(|(f, n)| (f.to_string(), n)));
}

#[test]
fn every_place_that_runs_psql_is_on_the_list() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("crates/");
    let mut found = BTreeMap::new();
    for c in ["k2-sql", "k2-daemon", "k2-root-helper"] {
        walk(crates, &crates.join(c).join("src"), &mut found);
    }
    let mut listed = BTreeMap::new();
    for l in LIST.lines().filter(|l| !l.starts_with('#')) {
        let w: Vec<&str> = l.split_whitespace().collect();
        let [word, file, function, calls] = w[..] else { panic!("superuser_sites.txt: {l:?}") };
        assert!(WORDS.contains(&word), "superuser_sites.txt: no such word: {l:?}");
        listed.insert((file.to_string(), function.to_string()), calls.parse::<usize>().expect("how many calls"));
    }
    let new: Vec<_> = found.iter().filter(|(k, n)| listed.get(*k) != Some(*n)).collect();
    let gone: Vec<_> = listed.keys().filter(|k| !found.contains_key(*k)).collect();
    assert!(
        new.is_empty() && gone.is_empty(),
        "crates/k2-sql/src/superuser_sites.txt doesn't match the code. New, or another number of calls: {new:?}. Gone: {gone:?}. \
         Read what each one runs in a database that has an owner, then give it a line with its word."
    );
}

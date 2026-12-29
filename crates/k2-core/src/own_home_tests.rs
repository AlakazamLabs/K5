use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[test]
fn a_name_is_the_servers_with_what_stands_beside_it() {
    for name in ["k2.db", "k2.db-wal", "k2.db-shm", "k2.db.bak", "skin.db.pre-8.bak", "frpc.log.1", "settings.json~", "vault", "logs", "connect-users.json", "daemon.token", "heartbeat.token", "K2.DB", "Vault", ".login-reset-links.json.k2-tmp.1.2.3", ".owner-token-hosts.k2-tmp.1.2.3", "owner-token-hosts.tmp", ".k2.db-wal"] {
        assert_eq!(decided(name), Some(Stays), "{name}");
    }
    for name in ["logs-of-mine", "logs.of-mine", ".logs", "vaults", "k2.dbx", "my-notes.md", "prds", "inbox", "AGENTS.md"] {
        assert_eq!(decided(name), None, "{name}");
    }
    assert_eq!((decided("wiki"), decided("skills"), decided("agent")), (Some(Travels), Some(Travels), Some(Travels)));
    let mut names: Vec<&str> = DECIDED.iter().map(|(n, _)| *n).collect();
    assert!(names.windows(2).all(|w| w[0] < w[1]), "in order, each once");
    names.retain(|n| n.contains('/') || n.is_empty());
    assert_eq!(names, Vec::<&str>::new(), "names, not paths");
}

#[test]
fn a_folder_of_both_is_looked_at_one_further() {
    let id = uuid::Uuid::new_v4().to_string();
    for (rel, servers) in [
        (format!("agents/{id}/tmp/x"), true),
        ("agents/notice.json".into(), true),
        ("agents/walls-record.jsonl".into(), true),
        ("agents/walls-record.jsonl.1".into(), true),
        (format!("AGENTS/{id}/tmp/x"), true),
        ("agents/reviewer/AGENT.md".into(), false),
        ("agents/reviewer/state.json".into(), false),
        ("db/grants-moved-1.json".into(), true),
        ("db/.grants-moved-1.json.k2-tmp.1.2.3".into(), true),
        ("db/supabase-migrations.json".into(), false),
        ("db/dumps/a.dump".into(), false),
        ("db/migrations/0001.sql".into(), false),
        ("wiki/Home.md".into(), false),
        ("logs/a.txt".into(), true),
        ("mine/logs/a.txt".into(), false),
        ("agents".into(), false),
        ("".into(), false),
    ] {
        assert_eq!(stays(Path::new(&rel)), servers, "{rel:?}");
    }
}

/// Every record the database code keeps in the server's `db` folder is known by
/// how its name begins: `<what>-v1.json`, or the rights a database moved with.
#[test]
fn every_record_in_the_db_folder_is_the_servers() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("crates").join("k2-sql/src");
    let mut found = BTreeSet::new();
    for e in std::fs::read_dir(&dir).expect("k2-sql/src") {
        let p = e.expect("an entry").path();
        if p.extension().is_some_and(|x| x == "rs") {
            let text = std::fs::read_to_string(&p).expect("a source");
            found.extend(text.split('"').filter(|t| !t.contains(['/', '\n', ' ']) && (t.ends_with("-v1.json") || t.starts_with("grants-moved-"))).map(str::to_string));
        }
    }
    let open: Vec<&String> = found.iter().filter(|n| !stays(&Path::new("db").join(n))).collect();
    assert!(open.is_empty(), "not in own_home::DB_RECORDS: {open:?}");
    let unused: Vec<&&str> = DB_RECORDS.iter().filter(|r| !found.iter().any(|n| n.starts_with(**r))).collect();
    assert!(unused.is_empty(), "nobody writes these any more: {unused:?}");
}

/// The names the sources join to the server's own folder: straight, through a
/// function of the same file that answers the folder, or through a variable that
/// holds it; a constant by its text.
fn names_in_the_sources() -> BTreeMap<String, String> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("crates");
    let mut files = Vec::new();
    let mut dirs = vec![crates.to_path_buf(), crates.parent().expect("the repository").join("src-tauri/src")];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).unwrap_or_else(|e| panic!("{}: {e}", d.display())) {
            let p = e.expect("an entry").path();
            let name = p.file_name().expect("a name").to_string_lossy().into_owned();
            if p.is_dir() {
                if !["tests", "target", "examples", "benches", "node_modules"].contains(&name.as_str()) {
                    dirs.push(p);
                }
            } else if name.ends_with(".rs") && !["tests.rs", "test.rs", "testkit.rs", "test_env.rs", "own_home.rs"].iter().any(|t| name.ends_with(t)) {
                files.push(p);
            }
        }
    }
    let read = |p: &PathBuf| -> String {
        let all = std::fs::read_to_string(p).expect("a source");
        let tests = ["\n#[cfg(test)]\nmod ", "\n#[cfg(all(test"].iter().filter_map(|t| all.find(t)).min().unwrap_or(all.len());
        let code = &all[..tests];
        code.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n")
    };
    let texts: Vec<(String, String)> = files.iter().map(|p| (p.strip_prefix(crates.parent().expect("root")).expect("below").to_string_lossy().into_owned(), read(p))).collect();
    // `const NAME: &str = "text";`, by file and by name.
    let mut consts: BTreeMap<(&str, &str), &str> = BTreeMap::new();
    let mut anywhere: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (f, s) in &texts {
        for part in s.split("const ").skip(1) {
            let Some((name, rest)) = part.split_once(": &") else { continue };
            let Some(rest) = rest.trim_start_matches("'static ").strip_prefix("str = \"") else { continue };
            if name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_') {
                let text = rest.split('"').next().unwrap_or_default();
                consts.insert((f, name), text);
                anywhere.entry(name).or_default().insert(text);
            }
        }
    }
    const HOME: [&str; 6] = ["k2_home()", "k2_home_opt()", "home_in_use(", "k2_home_in(", "k5_home_in(", "k2_home_from("];
    let is_home = |s: &str| HOME.iter().any(|h| s.contains(h)) && !s.contains(".join(");
    let mut found = BTreeMap::new();
    for (f, s) in &texts {
        let mut ways: BTreeSet<String> = HOME.iter().copied().chain(["k2_home.join(", "k2_dir.join(", "home_k2.join(", "own_home.join("]).map(str::to_string).collect();
        for part in s.split("\nfn ").skip(1).chain(s.split(" fn ").skip(1)) {
            let (Some((name, _)), Some((_, body))) = (part.split_once('('), part.split_once("{\n")) else { continue };
            if part[..part.find("{\n").unwrap_or(0)].contains("-> ") && is_home(body.split("\n}").next().unwrap_or_default()) && !body.split("\n}").next().unwrap_or_default().contains(';') {
                ways.insert(format!("{name}()"));
            }
        }
        for part in s.split("let ").skip(1) {
            let Some((left, right)) = part.split_once(" = ") else { continue };
            if is_home(right.split([';', '{']).next().unwrap_or_default()) {
                let v = left.trim_start_matches("Some(").trim_start_matches("Ok(").trim_start_matches("mut ").split([')', ':', ' ']).next().unwrap_or_default();
                if v.len() > 1 {
                    ways.insert(format!("{v}.join("));
                }
            }
        }
        for way in &ways {
            for (at, _) in s.match_indices(way.as_str()) {
                if s[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.') && !way.starts_with("k2_home") && !way.starts_with("home_in_use") {
                    continue;
                }
                let after = &s[at + way.trim_end_matches(".join(").len()..];
                let after = &after[..after.find([';', '{', '}']).unwrap_or(after.len())];
                let Some(j) = after.find(".join(").filter(|j| *j < 90) else { continue };
                let arg = &after[j + 6..];
                if let Some(text) = arg.strip_prefix('"').and_then(|t| t.split_once('"')) {
                    found.entry(text.0.split('/').next().unwrap_or_default().to_string()).or_insert_with(|| f.clone());
                    continue;
                }
                let name = arg.split([')', ',']).next().unwrap_or_default().trim_start_matches('&').rsplit("::").next().unwrap_or_default();
                let text = consts.get(&(f.as_str(), name)).copied().or_else(|| anywhere.get(name).filter(|t| t.len() == 1).and_then(|t| t.first().copied()));
                if let Some(text) = text {
                    found.entry(text.split('/').next().unwrap_or_default().to_string()).or_insert_with(|| f.clone());
                }
            }
        }
    }
    // The shell command's own files there.
    for e in std::fs::read_dir(crates.parent().expect("root").join("cli/src")).expect("cli/src") {
        let p = e.expect("an entry").path();
        let s = if p.is_file() { std::fs::read_to_string(&p).unwrap_or_default() } else { String::new() };
        for way in ["$K2_HOME/", "${K2_HOME}/"] {
            for part in s.split(way).skip(1) {
                let name: String = part.chars().take_while(|c| c.is_ascii_alphanumeric() || "._-".contains(*c)).collect();
                found.entry(name).or_insert_with(|| p.display().to_string());
            }
        }
    }
    found
}

/// The other lists of what the server keeps there know nothing this one doesn't.
#[test]
fn the_other_lists_name_nothing_undecided() {
    for name in crate::private_home::SECRET_DIRS {
        assert_eq!(decided(name), Some(Stays), "private_home: {name}");
    }
    for name in crate::workspace::own_file::PRODUCT_PARTS {
        assert!(decided(name).is_some(), "own_file: {name}");
    }
}

/// Whoever makes the server write something new at the top of its own folder
/// decides whose it is, in [`DECIDED`]. Bite: take a name out of the list.
#[test]
fn every_name_the_server_writes_is_decided() {
    // Read as names of the folder, and are something else: a variable of the same
    // name in the same file leads elsewhere.
    const ELSEWHERE: [(&str, &str); 10] = [
        (".claude", "clone/inventory.rs"),
        (".k2", "k5_receive.rs"),
        (".k5", "launch_agent.rs"),
        (".snapshots", "compliance/runner.rs"),
        (".local", "commands/settings.rs"),
        ("cli", "commands/settings.rs"),
        ("Library", "k2-menubar/src/lib.rs"),
        ("k5-cli", "cli_install.rs"),
        ("k5-cli.exe", "cli_install.rs"),
        ("vault.db", "shared_routes.rs"),
    ];
    let found = names_in_the_sources();
    let elsewhere = |n: &str, f: &str| ELSEWHERE.iter().any(|(name, file)| *name == n && f.ends_with(file));
    // The sources name them in every build; one without the switch has none of it.
    let switch = |n: &str| !cfg!(any(k2_bridge_serve, k2_bridge_receive)) && ["takeover-pending.json", "takeover.json"].contains(&n);
    let open: Vec<String> = found.iter().filter(|(n, f)| !n.is_empty() && !n.starts_with('{') && !elsewhere(n, f) && !switch(n) && decided(n).is_none()).map(|(n, f)| format!("{n} ({f})")).collect();
    assert!(open.is_empty(), "not decided in own_home::DECIDED: does it stay with the server, or is it an agent's? {open:#?}");
    // The reading itself works: the big ones by each way it knows.
    for name in ["k2.db", "jobs", "llm-accounts", "connect-users.json", "tunnel.json", "federation-outbox", "wiki", "agents", "owner-token-hosts"] {
        assert!(found.contains_key(name), "{name} isn't found any more; {} are", found.len());
    }
    assert!(found.len() >= 120, "{} names", found.len());
}

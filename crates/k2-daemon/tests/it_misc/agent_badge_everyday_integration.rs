//! The everyday `k2` commands show the agent's badge: run from an agent's
//! session (the shell CLI, a real dispatcher on a port, the owner token on
//! disk), they send the session's passport, so the records K2 keeps name
//! that agent. A session whose passport these routes don't take (none, an
//! unknown one, a job's, a remote shell's), or another workspace's folder,
//! gets what the owner token gets.

use std::path::{Path, PathBuf};
use std::process::Command;

use k2_daemon::session_token;

use super::passport_routes_integration::{entries, env, live_passport, Env, OWNER};

/// Who runs the command.
pub(crate) enum Who<'a> {
    /// A person's shell: the owner token from disk.
    Person,
    /// A session with its marker and no passport.
    NoPassport,
    /// A session with this passport.
    Passport(&'a str),
}

pub(crate) struct Cli {
    home: PathBuf,
    port: u16,
}

pub(crate) struct Ran {
    pub(crate) code: Option<i32>,
    pub(crate) out: String,
    pub(crate) err: String,
}

impl Cli {
    /// A home of the command's own, with the files a daemon leaves in
    /// the folder `cli/k2` reads (`~/.k2`, whatever this build's brand). The
    /// daemon's home stays as it is.
    pub(crate) fn new(home: &Path, port: u16) -> Cli {
        let home = dunce::canonicalize(home).expect("canonical home").join("cli-home");
        let dir = home.join(".k2");
        std::fs::create_dir_all(&dir).expect("the command's home");
        k2_core::test_env::cli_server_files(&dir, OWNER, port);
        Cli { home, port }
    }

    pub(crate) fn run(&self, who: &Who, cwd: &str, args: &[&str]) -> Ran {
        let mut c = Command::new(k2_core::test_env::bash_program());
        c.arg(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../cli/k2"))
            .args(args)
            // A clean environment: the outer shell may be an agent's session.
            .env_clear()
            .envs(k2_core::test_env::cli_base_env())
            .env("PATH", std::env::var("PATH").expect("PATH"))
            .env("HOME", &self.home)
            .env("K2_PORT", self.port.to_string())
            .current_dir(cwd);
        if !matches!(who, Who::Person) {
            c.env("K2_HOOK_SOCK", self.home.join("no-socket"));
        }
        if let Who::Passport(p) = who {
            c.env("K2_HOOK_TOKEN", p);
        }
        let o = c.output().expect("run cli/k2");
        Ran {
            code: o.status.code(),
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }
}

fn skill(e: &Env, name: &str) {
    let dir = k2_core::workspace::agent_identity::skills_dir(&e.own).join(name);
    std::fs::create_dir_all(&dir).expect("skill dir");
    std::fs::write(dir.join("SKILL.md"), format!("---\nname: {name}\nrole: dev\n---\nText.\n")).expect("skill");
}

/// A review made with the command is on the feed under the agent's name.
/// With the owner token there is no record of the reviewer at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_review_from_a_session_is_recorded_as_that_agent_s() {
    let t = k2_core::test_env::TempHome::new();
    let (e, _d) = env(&t).await;
    let cli = Cli::new(t.path(), e.port);
    skill(&e, "backend");
    let review = ["review", "feedback", "backend", "--message", "tighten"];
    let r = cli.run(&Who::Person, &e.own, &review);
    assert_eq!(r.code, Some(0), "a person: {} {}", r.out, r.err);
    assert_eq!(entries(&e, "review.changes-requested"), vec![], "a person's review names no agent");
    let r = cli.run(&Who::Passport(&e.passport), &e.own, &review);
    assert_eq!(r.code, Some(0), "the agent: {} {}", r.out, r.err);
    assert_eq!(
        entries(&e, "review.changes-requested"),
        vec![("d1-agent".to_string(), "backend".to_string())],
        "the feed names the agent that reviewed"
    );
    let r = cli.run(&Who::Passport(&e.passport), &e.own, &["done", "--agent", "d1-agent"]);
    assert_eq!(r.code, Some(0), "done: {} {}", r.out, r.err);
    assert_eq!(entries(&e, "task.done"), vec![("d1-agent".to_string(), String::new())]);
}

/// An answer without the second it was made (the wiki index's
/// `generatedAt`): the two runs may fall in different ones.
fn undated(out: &str) -> String {
    let key = "\"generatedAt\":\"";
    match out.split_once(key) {
        Some((head, rest)) => format!("{head}{key}{}", rest.trim_start_matches(|c: char| c.is_ascii_digit())),
        None => out.to_string(),
    }
}

/// The reads print what the owner token's run prints.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_everyday_reads_answer_the_same_with_the_badge() {
    let t = k2_core::test_env::TempHome::new();
    let (e, _d) = env(&t).await;
    let cli = Cli::new(t.path(), e.port);
    let zen = super::passport_routes_integration::http_body(e.port, "POST", "/cli/zen/setup", Some(OWNER), "{}");
    assert_eq!(zen.status, 200, "zen setup: {}", zen.raw);
    let (own, other, peer) = (e.own.as_str(), e.other.as_str(), e.peer.as_str());
    let reads: &[&[&str]] = &[
        &["activity", "--json"],
        &["glossary"],
        &["reviews"],
        &["whats-new", "--all"],
        &["preset", "list", "--json"],
        &["api", "status"],
        &["fed", "status"],
        &["git-tools", "--json"],
        &["push", "devices", "--json"],
        &["push", "e2e", "--json"],
        &["push", "log", "--json"],
        &["onboarding", "scan"],
        &["agent", "conf", own, "--json"],
        &["agent", "conf", peer, "--json"],
        // Not connected: the badge finds no such workspace, the owner does.
        &["agent", "conf", other, "--json"],
        &["agent", "get", own, "mode"],
        &["agent", "template", "list", "--json"],
        &["workspace", "agent-name", own],
        &["workspace", "agent-name", other],
        &["workspace", "default-model", "get", own],
        &["workspace", "default-model", "get", other],
        &["workspace", "design-tab", "get", other],
        &["workspace", "api-guest-policy", "get", own],
        &["workspace", "host-session-cell-cap", "get", own],
        &["wiki", "index", "--json"],
        &["zen", "doctor", "--json"],
        &["zen", "validate", "--json"],
        &["zen", "garden", "list", "--json"],
        &["zen", "theme", "list", "--json"],
        &["zen", "news", "--json"],
        &["zen", "sync", "--json"],
        &["zen", "links", "--json"],
        &["zen", "path", "--json"],
    ];
    for args in reads {
        let person = cli.run(&Who::Person, own, args);
        let agent = cli.run(&Who::Passport(&e.passport), own, args);
        assert_eq!((agent.code, undated(&agent.out)), (person.code, undated(&person.out)), "{args:?}: {} / {}", agent.err, person.err);
        assert!(!agent.err.contains("Ask with") && !agent.err.contains("Invalid or missing"), "{args:?}: {}", agent.err);
    }
}

/// Every kind of session these routes take no passport from, and another
/// workspace's folder: the commands do what they do for the owner.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_kind_of_session_is_refused_for_its_badge() {
    let t = k2_core::test_env::TempHome::new();
    let (e, _d) = env(&t).await;
    let cli = Cli::new(t.path(), e.port);
    let own_path = Path::new(&e.own);
    let (remote, _r) = live_passport(own_path, &e.own_id, "remote-shell-g1", "remote-shell-g1");
    let (api, _a) = live_passport(own_path, &e.own_id, "api-cell-1", "api-cell-1");
    let (beat, _b) = live_passport(own_path, &e.own_id, &format!("{}:hb:daily", e.own_id), "d1-agent");
    let (side, _s) = live_passport(own_path, &e.own_id, &format!("{}:side:bo", e.own_id), "d1-agent");
    let job = session_token::mint_job_passport("job-run1", &e.own_id, "nightly");
    let unknown = format!("{}x", e.passport);
    let kinds: Vec<(&str, Who)> = vec![
        ("a person's shell", Who::Person),
        ("an old session, no passport", Who::NoPassport),
        ("a kept session whose passport this server doesn't know", Who::Passport(&unknown)),
        ("a job with a session socket", Who::Passport(&job)),
        ("a remote shell", Who::Passport(&remote)),
        ("an API session", Who::Passport(&api)),
        ("a heartbeat", Who::Passport(&beat)),
        ("a sidecar", Who::Passport(&side)),
        ("the agent's own session", Who::Passport(&e.passport)),
    ];
    for (i, (kind, who)) in kinds.iter().enumerate() {
        let name = format!("named-{i}");
        let r = cli.run(who, &e.own, &["done", "--agent", &name]);
        assert_eq!(r.code, Some(0), "{kind}: done: {} {}", r.out, r.err);
        assert!(r.out.contains("task.done"), "{kind}: done: {}", r.out);
        // The record-only passport (0.47.7): an agent whose passport K2 knows
        // is the one the feed names, and the name it gave is whom it was for.
        let by = match who {
            Who::Passport(p) if *p != unknown => session_token::validate_hook(p).map(|v| v.principal.agent_address),
            _ => None,
        };
        let want = by.map_or((name.clone(), String::new()), |b| (b, name.clone()));
        assert!(entries(&e, "task.done").contains(&want), "{kind}: the feed says who did it: {want:?}");
        let model = format!("model-{i}");
        let r = cli.run(who, &e.own, &["workspace", "default-model", "set", &e.own, &model]);
        assert_eq!(r.code, Some(0), "{kind}: default-model set: {} {}", r.out, r.err);
        let r = cli.run(who, &e.own, &["workspace", "default-model", "get", &e.own]);
        assert_eq!((r.code, r.out.trim()), (Some(0), model.as_str()), "{kind}: default-model get: {}", r.err);
        let r = cli.run(who, &e.own, &["workspace", "default-model", "set", &e.other, &model]);
        assert_eq!(r.code, Some(0), "{kind}: another workspace's default model: {} {}", r.out, r.err);
        for args in [&["activity"][..], &["preset", "list"], &["agent", "conf", e.other.as_str()]] {
            let r = cli.run(who, &e.other, args);
            assert_eq!(r.code, Some(0), "{kind}, another workspace's folder: {args:?}: {} {}", r.out, r.err);
            assert!(!r.err.contains("Ask with") && !r.err.contains("isn't valid"), "{kind}: {args:?}: {}", r.err);
        }
        let r = cli.run(who, &e.other, &["done", "--agent", "elsewhere"]);
        assert_eq!(r.code, Some(0), "{kind}, another workspace's folder: done: {} {}", r.out, r.err);
    }
}

/// A list of command lines in `tests/cli/agent_badge_everyday.sh`, so this
/// guard covers every form that test does.
fn forms(list: &str) -> Vec<String> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/cli/agent_badge_everyday.sh");
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    let start = format!("\n{list}=(\n");
    let body = text.split_once(&start).unwrap_or_else(|| panic!("no {list} in {path}")).1.split_once("\n)\n").expect("the list's end").0;
    body.lines().filter(|l| !l.trim_start().starts_with('#')).flat_map(|l| l.split('"').skip(1).step_by(2)).map(str::to_string).collect()
}

/// The audit events these forms write when they do what they were asked.
const WRITTEN_WHEN_IT_WORKED: &[&str] = &[];

/// The badge is tried and the command goes on with the owner token, so a
/// refused try must leave nothing: no card in front of a person, no line in the audit
/// log. Every form, with Garden access on, permission cards on and an agent
/// on no Garden's list; and the forms that ask as the owner, with
/// their flags anywhere.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_form_leaves_a_card_or_a_refusal_behind() {
    let t = k2_core::test_env::TempHome::new();
    let (e, _d) = env(&t).await;
    let cli = Cli::new(t.path(), e.port);
    let was_on = k2_core::zen::garden_access::set_switch(true);
    k2_core::permission::gate::set_server_switch(true);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE projects SET agents_can_request_permissions = 1, agents_can_ask_person = 1", []).expect("the agents' switches");
        // A Thread for a card to land on.
        let conv = uuid::Uuid::new_v4().to_string();
        k2_core::db::schema::WorkspaceSession::upsert(&conn, &format!("ws-{conv}"), &e.own_id, None, Some(&conv), "claude", "system", "running").expect("pin");
    }
    let zen = super::passport_routes_integration::http_body(e.port, "POST", "/cli/zen/setup", Some(OWNER), "{}");
    assert_eq!(zen.status, 200, "zen setup: {}", zen.raw);
    let f = k2_core::zen::ZenFiles::local();
    let garden = f.gardens()[0].id.clone();
    f.new_widget("w1", Some("hello")).expect("a widget");
    std::fs::write(
        f.path_of(&k2_core::zen::ZenFile::Garden(garden.clone())),
        "schema = 1\n\n[layout]\nkind = \"columns\"\n[[layout.column]]\nsize = 100\nmin-width = 200\n\n[[widget]]\nid = \"b1\"\nkind = \"custom\"\nwidget = \"w1\"\ncolumn = 0\n",
    )
    .expect("the Garden places it");
    let cards = || -> Vec<String> {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mut st = conn.prepare("SELECT action FROM permission_requests ORDER BY created_at, id").expect("cards");
        let rows = st.query_map([], |r| r.get(0)).expect("cards");
        rows.map(|r| r.expect("a card")).collect()
    };
    // Every audit line of this run, rotated ones too.
    let audit = || -> Vec<String> {
        let mut all = Vec::new();
        for p in [k2_core::auth_audit::rotated_path(), k2_core::auth_audit::path()] {
            if p.exists() {
                all.extend(std::fs::read_to_string(&p).expect("the audit log").lines().map(str::to_string));
            }
        }
        all
    };
    // Every new line counts, whatever its words, but for the events a form
    // that worked writes.
    let stray = |l: &String| !WRITTEN_WHEN_IT_WORKED.iter().any(|w| l.contains(&format!("\"event\":\"{w}\"")));
    // The set-up is what would leave one: an agent's read of that Garden.
    let read = format!("/cli/zen/get?garden={garden}&preview=both");
    let direct = super::passport_routes_integration::http(e.port, "GET", &read, Some(&e.passport));
    assert_eq!(direct.status, 403, "{}", direct.raw);
    let (seen_cards, seen_audit) = (cards(), audit());
    assert_eq!(seen_cards, ["garden.access"], "such a read puts a card up: {}", direct.raw);
    assert!(seen_audit.iter().any(|l| l.contains("zen.garden.access_needed") && stray(l)), "and is in the audit log: {seen_audit:?}");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("DELETE FROM permission_requests", []).expect("start again");
    }

    let (shown, owners) = (forms("EVERYDAY"), forms("AS_THE_OWNER"));
    assert!(shown.len() > 60 && owners.len() > 15, "{} and {} forms", shown.len(), owners.len());
    let me = Who::Passport(&e.passport);
    let (mut left, mut lines) = (Vec::new(), audit().len());
    // In its own workspace, and in one that isn't its own (there the badge is
    // refused, and the second try does it).
    for (ws, which) in [(e.own.as_str(), "its own workspace"), (e.other.as_str(), "another workspace")] {
        for form in shown.iter().chain(&owners) {
            let words: Vec<&str> = form
                .split(' ')
                .map(|w| match w {
                    "ws" => ws,
                    "g1" => garden.as_str(),
                    w => w,
                })
                .collect();
            let r = cli.run(&me, ws, &words);
            let now = audit();
            let new: Vec<&String> = now[lines..].iter().filter(|l| stray(l)).collect();
            if !cards().is_empty() || !new.is_empty() {
                left.push(format!("{which}: {form} (exit {:?}): cards {:?}, audit {new:?}", r.code, cards()));
                let db = k2_core::db::shared();
                let conn = db.lock();
                conn.execute("DELETE FROM permission_requests", []).expect("start again");
            }
            lines = now.len();
        }
    }
    k2_core::permission::gate::set_server_switch(false);
    k2_core::zen::garden_access::set_switch(was_on);
    assert!(left.is_empty(), "left behind by a refused try:\n{}", left.join("\n"));
}

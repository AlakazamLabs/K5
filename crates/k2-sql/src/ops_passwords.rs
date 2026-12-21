//! The logins K2 keeps a password for, and what happens when Postgres has
//! another one for such a login.
//!
//! K2 sets none back by itself: whatever signs in with the password that
//! works now goes on working. A start compares them ([`check`]) and says so
//! once, to the owner and to the agent whose login it is, with the command
//! that sets K2's again: `k2 db reset-password <login>` ([`reset`]). That one
//! says first what stops working.

use super::groups::words;
use super::settle::{agent_of, migrator_of};
use super::{
    active_row_by_name, cluster_of, default_agent_role, exec_as, grants_for, migrator_creds,
    owner_agent_password, pg_quote_ident, pg_quote_literal, refuse_if_moving, su_psql, su_role_sql,
    vaulted_secret_for_role, DbRow, OpsError,
};
use crate::cluster::Cluster;
use crate::secrets::SecretStore;
use crate::sysops::SystemOps;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

const READ: [&str; 3] = ["-v", "ON_ERROR_STOP=1", "-tA"];

/// A login, the vault's password for it, a database it opens, and the
/// workspace whose login it is.
#[derive(Clone)]
struct Login {
    role: String,
    password: String,
    db: String,
    project: String,
}

/// Whose the own logins of each active database are: role, workspace.
fn owners() -> Result<HashMap<String, String>, OpsError> {
    let h = k2_core::db::shared();
    let conn = h.lock();
    let mut st = conn
        .prepare("SELECT name, project_id FROM sql_databases WHERE status = 'active'")
        .map_err(|e| OpsError::Engine(format!("read the databases: {e}")))?;
    let rows = st
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .and_then(|r| r.collect::<rusqlite::Result<Vec<_>>>())
        .map_err(|e| OpsError::Engine(format!("read the databases: {e}")))?;
    Ok(rows.into_iter().flat_map(|(db, p)| [(agent_of(&db), p.clone()), (migrator_of(&db), p)]).collect())
}

/// The logins K2 keeps a password for on `row`'s database. A database's own
/// login is its owner's: after a handover it still has the name of the
/// workspace that made it, and a grant to that workspace elsewhere doesn't
/// make it that workspace's.
fn logins(secrets: &dyn SecretStore, row: &DbRow, owners: &HashMap<String, String>) -> Result<Vec<Login>, OpsError> {
    let of = |role: String, password: String, project: &str| Login { role, password, db: row.name.clone(), project: project.to_string() };
    let mut v = vec![
        of(agent_of(&row.name), owner_agent_password(secrets, row)?, &row.project_id),
        of(migrator_of(&row.name), migrator_creds(secrets, row)?.1, &row.project_id),
    ];
    let h = k2_core::db::shared();
    let conn = h.lock();
    for g in grants_for(&conn, &row.id) {
        let role = default_agent_role(&g.project_id);
        if owners.get(&role).is_some_and(|p| *p != g.project_id) {
            continue;
        }
        if let Some((_, pw)) = vaulted_secret_for_role(&conn, secrets, &role)? {
            v.push(of(role, pw, &g.project_id));
        }
    }
    Ok(v)
}

/// Those of `rows`, each once per cluster, and a line for each database
/// whose logins can't be read.
fn by_cluster(secrets: &dyn SecretStore, rows: &[DbRow]) -> (Vec<(Cluster, Vec<Login>)>, Vec<String>) {
    let mut on: Vec<(Cluster, Vec<Login>)> = Vec::new();
    let owners = match owners() {
        Ok(o) => o,
        Err(e) => return (on, vec![format!("logins' passwords weren't checked ({})", words(&e, ""))]),
    };
    let mut lines = Vec::new();
    for row in rows {
        match cluster_of(&row.name).and_then(|cl| Ok((cl, logins(secrets, row, &owners)?))) {
            Ok((cl, v)) => {
                let i = on.iter().position(|(c, _)| c.port == cl.port).unwrap_or_else(|| {
                    on.push((cl, Vec::new()));
                    on.len() - 1
                });
                for l in v {
                    if !on[i].1.iter().any(|had| had.role == l.role) {
                        on[i].1.push(l);
                    }
                }
            }
            Err(e) => lines.push(format!("{}: its logins' passwords weren't checked ({})", crate::stale_sweep::role_hash(&row.name), words(&e, &row.name))),
        }
    }
    (on, lines)
}

/// At a start: is each login's password in Postgres the vault's? Compared
/// with the verifier Postgres stores, never by an error's words (those are in
/// the server's language). Nothing is changed. Each login that differs is
/// told once; a line for the log.
pub(super) fn check(ops: &dyn SystemOps, secrets: &dyn SecretStore, rows: &[DbRow]) -> Vec<String> {
    let (on, mut lines) = by_cluster(secrets, rows);
    for (cl, all) in on {
        let checked: Vec<String> = all.iter().map(|l| l.role.clone()).collect();
        let other = match with_another(ops, &cl, all) {
            Ok(v) => v,
            Err(e) => {
                lines.push(format!("logins' passwords on {} weren't checked ({})", cl.label(), words(&e, "")));
                continue;
            }
        };
        let names: Vec<String> = other.iter().map(|l| l.role.clone()).collect();
        if !names.is_empty() {
            lines.push(format!("{} login password(s) on {} aren't the vault's: nothing was changed", names.len(), cl.label()));
        }
        let new = not_told(&told_file(&cl), &checked, &names);
        let told: Vec<&Login> = other.iter().filter(|l| new.contains(&l.role)).collect();
        if told.is_empty() {
            continue;
        }
        crate::host::get().file_owner_notice("Database logins with another password", &notice(&cl, &told));
        let projects: std::collections::BTreeSet<&str> = told.iter().map(|l| l.project.as_str()).collect();
        for p in projects {
            let own: Vec<&Login> = told.iter().copied().filter(|l| l.project == p).collect();
            crate::host::get().tell_workspace(p, &notice(&cl, &own));
        }
    }
    lines
}

fn notice(cl: &Cluster, logins: &[&Login]) -> String {
    let each: String = logins
        .iter()
        .map(|l| format!("\n- {} (database {}): {CLI_NAME} db reset-password {}", l.role, l.db, l.role))
        .collect();
    format!(
        "On {} Postgres has another password for these logins than the one {PRODUCT_NAME} keeps. Nothing was changed: what signs in with the password that works now goes on working. \
         What uses {PRODUCT_NAME}'s password can't sign in as them: Apps, {CLI_NAME} db run, and {CLI_NAME} db migrate for a login that ends in _migrator. \
         The command sets {PRODUCT_NAME}'s password again; without --yes it only says what would stop working. The workspace whose login it is may run it.{each}",
        cl.label()
    )
}

/// The logins told about on `cl`.
fn told_file(cl: &Cluster) -> String {
    format!("passwords-told-{}-v1.json", cl.port)
}

/// Which of `now` weren't told before. `~/.k2/db/<file>` keeps the told
/// ones; one that was `checked` and is in order again is forgotten.
fn not_told(file: &str, checked: &[String], now: &[String]) -> Vec<String> {
    let p = k2_core::paths::k2_home().join("db").join(file);
    let had: Vec<String> = std::fs::read(&p).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let new: Vec<String> = now.iter().filter(|n| !had.contains(n)).cloned().collect();
    let mut keep: Vec<String> = had.iter().filter(|n| !checked.contains(n)).cloned().chain(now.iter().cloned()).collect();
    keep.sort();
    keep.dedup();
    if keep != had {
        let kept = p
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&p, serde_json::json!(keep).to_string()));
        if let Err(e) = kept {
            eprintln!("[db] {}: {e}", p.display());
        }
    }
    new
}

/// Those of `logins` whose stored verifier is another password's.
fn with_another(ops: &dyn SystemOps, cl: &Cluster, logins: Vec<Login>) -> Result<Vec<Login>, OpsError> {
    let names: Vec<String> = logins.iter().map(|l| pg_quote_literal(&l.role)).collect();
    let sql = format!(
        "SELECT {} FROM pg_catalog.pg_authid WHERE rolcanlogin AND rolname = ANY (ARRAY[{}]::pg_catalog.text[]);",
        json_line("k2login", "'role', rolname, 'stored', coalesce(rolpassword, '-')", "rolname"),
        names.join(", ")
    );
    #[derive(serde::Deserialize)]
    struct Stored {
        role: String,
        stored: String,
    }
    let rows: Vec<Stored> = json_rows(&su_psql(ops, cl, "postgres", &READ, Some(sql.as_bytes()))?, "k2login")?;
    let stored: HashMap<&str, &str> = rows.iter().map(|r| (r.role.as_str(), r.stored.as_str())).collect();
    Ok(logins
        .into_iter()
        .filter(|l| match stored.get(l.role.as_str()) {
            None => false,
            Some(v) => !is_password_of(v, &l.password).unwrap_or_else(|| exec_as(ops, &l.db, &l.role, &l.password, "SELECT 1;").is_ok()),
        })
        .collect())
}

/// Before a move of `row`'s database: its logins that are on both clusters
/// with the password K2 keeps, and with another verifier on each (one that
/// was set again has a salt of its own). Unless `dry_run`, each gets on `to`
/// the verifier it has on `from`, so the move finds them the same, and what
/// signs in there goes on. One with another password is left out. Answers
/// their names.
pub(super) fn in_line(ops: &dyn SystemOps, secrets: &dyn SecretStore, row: &DbRow, from: &Cluster, to: &Cluster, dry_run: bool) -> Result<Vec<String>, OpsError> {
    let mut names = vec![agent_of(&row.name), migrator_of(&row.name)];
    {
        let h = k2_core::db::shared();
        names.extend(grants_for(&h.lock(), &row.id).iter().map(|g| default_agent_role(&g.project_id)));
    }
    // Read back, never sent: a statement with a verifier could be logged.
    let sql = format!(
        "SELECT {} FROM pg_catalog.pg_authid WHERE rolname = ANY (ARRAY[{}]::pg_catalog.text[]);",
        json_line(
            "k2both",
            "'role', rolname, 'stored', coalesce(rolpassword, '-'), 'rest', pg_catalog.concat_ws(' ', rolsuper, rolinherit, rolcreaterole, rolcreatedb, rolcanlogin, rolreplication, rolbypassrls, rolconnlimit)",
            "rolname"
        ),
        names.iter().map(|n| pg_quote_literal(n)).collect::<Vec<_>>().join(", ")
    );
    #[derive(serde::Deserialize)]
    struct Stored {
        role: String,
        stored: String,
        rest: String,
    }
    let read = |cl: &Cluster| json_rows::<Stored>(&su_psql(ops, cl, "postgres", &READ, Some(sql.as_bytes()))?, "k2both");
    let there = read(to)?;
    let differ: Vec<(Stored, &Stored)> = read(from)?
        .into_iter()
        .filter_map(|f| there.iter().find(|t| t.role == f.role && t.rest == f.rest && t.stored != f.stored).map(|t| (f, t)))
        .collect();
    if differ.is_empty() {
        return Ok(Vec::new());
    }
    let mut out: Vec<String> = Vec::new();
    for l in logins(secrets, row, &owners()?)? {
        let Some((f, t)) = differ.iter().find(|(f, _)| f.role == l.role && !out.contains(&f.role)) else { continue };
        if [&f.stored, &t.stored].iter().any(|v| is_password_of(v, &l.password) != Some(true)) {
            continue;
        }
        if !dry_run {
            su_role_sql(ops, to, &format!("ALTER ROLE {} PASSWORD {};", pg_quote_ident(&l.role), pg_quote_literal(&f.stored)))
                .map_err(|_| OpsError::Engine(format!("Postgres on {} refused the password of {}", to.label(), l.role)))?;
        }
        out.push(l.role);
    }
    Ok(out)
}

/// `k2 db reset-password <login> [--yes]`: the password K2 keeps for
/// `login`, set in Postgres again. Without `yes` nothing is changed, and the
/// answer says what would stop working. For the workspace whose login it is
/// (`caller`), or a person who is an Owner or Admin.
pub fn reset(ops: &dyn SystemOps, secrets: &dyn SecretStore, caller: Option<&str>, login: &str, yes: bool) -> Result<serde_json::Value, OpsError> {
    if caller.is_none() && !crate::host::get().person_may_manage() {
        return Err(OpsError::RoleRequired);
    }
    super::require_running()?;
    let _turn = super::turn::take();
    let rows: Vec<DbRow> = {
        let h = k2_core::db::shared();
        let conn = h.lock();
        let names: Vec<String> = conn
            .prepare("SELECT name FROM sql_databases WHERE status = 'active' ORDER BY created_at")
            .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
            .map_err(|e| OpsError::Engine(format!("read the databases: {e}")))?;
        drop(conn);
        names.iter().map(|n| active_row_by_name(n)).collect::<Result<_, _>>()?
    };
    let (on, _) = by_cluster(secrets, &rows);
    let on: Vec<(Cluster, Login)> = on.into_iter().filter_map(|(cl, v)| v.into_iter().find(|l| l.role == login).map(|l| (cl, l))).collect();
    let Some((_, first)) = on.first() else {
        return Err(OpsError::NotFound(format!("{PRODUCT_NAME} keeps no password for a login {login:?} of an active database ({CLI_NAME} db list)")));
    };
    if caller.is_some_and(|p| on.iter().any(|(_, l)| l.project != p)) {
        return Err(OpsError::Forbidden("that login is another workspace's: its own agent may set its password again, or an Owner or Admin of this server".into()));
    }
    // A login Postgres hasn't got, or that can't sign in there, is said as
    // it is: nothing is set for it (one switched off stays off).
    let (mut live, mut not_on, mut missing) = (Vec::new(), Vec::new(), 0);
    for (cl, l) in on.iter().cloned() {
        match super::ws_login::state(ops, &cl, login)? {
            super::ws_login::Login::On => live.push((cl, l)),
            super::ws_login::Login::Missing => {
                missing += 1;
                not_on.push(format!("Postgres on {} has no role {login}", cl.label()));
            }
            super::ws_login::Login::Off => not_on.push(format!("{login} is switched off on {} (NOLOGIN): it stays off and keeps its password", cl.label())),
            super::ws_login::Login::NameOnly => not_on.push(format!("{login} is a name only on {} (no password, no LOGIN): {PRODUCT_NAME} signs it in again when a grant or `{CLI_NAME} db dsn` needs it", cl.label())),
        }
    }
    if live.is_empty() {
        let said = format!("Nothing was changed. {}.", not_on.join("; "));
        if missing == on.len() {
            return Err(OpsError::NotFound(said));
        }
        return Ok(serde_json::json!({ "ok": true, "login": login, "changed": false, "note": said }));
    }
    let also = if not_on.is_empty() { String::new() } else { format!(" Not changed: {}.", not_on.join("; ")) };
    let mut other: Vec<(Cluster, Login)> = Vec::new();
    for (cl, l) in live {
        refuse_if_moving(&l.db)?;
        other.extend(with_another(ops, &cl, vec![l])?.into_iter().map(|l| (cl.clone(), l)));
    }
    let answer = |changed: bool, note: String| Ok(serde_json::json!({ "ok": true, "login": login, "changed": changed, "note": format!("{note}{also}") }));
    if other.is_empty() {
        return answer(false, format!("Postgres has the password {PRODUCT_NAME} keeps for {login}: nothing to do."));
    }
    let place = other.iter().map(|(cl, _)| cl.label()).collect::<Vec<_>>().join(" and ");
    let again = if login == migrator_of(&first.db) { format!("{CLI_NAME} db migrate, dump and restore on {}", first.db) } else { format!("Apps and {CLI_NAME} db run that sign in as it") };
    if !yes {
        let open = other.iter().map(|(cl, _)| sessions(ops, cl, login)).collect::<Result<Vec<_>, _>>()?.into_iter().flatten().collect::<Vec<_>>();
        let open = open_words(&open);
        return answer(
            false,
            format!(
                "Nothing was changed. On {place} Postgres has another password for {login} than the one {PRODUCT_NAME} keeps.\n\
                 Would stop working: whatever signs in with the password that works now ({open}). Open sessions stay; their next sign-in is refused.\n\
                 Would work again: {again}.\n\
                 To do it: {CLI_NAME} db reset-password {login} --yes"
            ),
        );
    }
    for (cl, l) in &other {
        let sql = format!("ALTER ROLE {} PASSWORD {};", pg_quote_ident(login), pg_quote_literal(&verifier_of(&l.password)));
        // Postgres's own words may have the statement in them.
        su_role_sql(ops, cl, &sql).map_err(|_| OpsError::Engine(format!("Postgres on {} refused the new password for {login}", cl.label())))?;
        if !with_another(ops, cl, vec![l.clone()])?.is_empty() {
            return Err(OpsError::Engine(format!("the password for {login} on {} still isn't {PRODUCT_NAME}'s", cl.label())));
        }
        // In order again: the next time it differs is told again.
        not_told(&told_file(cl), &[login.to_string()], &[]);
    }
    answer(true, format!("{login} has {PRODUCT_NAME}'s password again on {place}. Works again: {again}. What signed in with the other password is refused at its next sign-in."))
}

fn open_words(open: &[String]) -> String {
    if open.is_empty() { "none is signed in now".to_string() } else { format!("signed in now: {}", open.join(", ")) }
}

/// Who is signed in as `login` on `cl`, in words.
pub(super) fn signed_in(ops: &dyn SystemOps, cl: &Cluster, login: &str) -> Result<String, OpsError> {
    Ok(open_words(&sessions(ops, cl, login)?))
}

/// Who is signed in as `login` on `cl`: "node (2)", by the name a program
/// gives itself.
fn sessions(ops: &dyn SystemOps, cl: &Cluster, login: &str) -> Result<Vec<String>, OpsError> {
    let sql = format!(
        "SELECT {} FROM (SELECT coalesce(nullif(pg_catalog.translate(application_name, E'\\r\\n\\t', '   '), ''), 'a program without a name') AS name, pg_catalog.count(*) AS n \
         FROM pg_catalog.pg_stat_activity WHERE usename = {} GROUP BY 1 ORDER BY 1 LIMIT 20) s;",
        json_line("k2open", "'name', s.name, 'n', s.n", "s.name"),
        pg_quote_literal(login)
    );
    #[derive(serde::Deserialize)]
    struct Open {
        name: String,
        n: i64,
    }
    let rows: Vec<Open> = json_rows(&su_psql(ops, cl, "postgres", &READ, Some(sql.as_bytes()))?, "k2open")?;
    // A name is the program's own word: shown on one line.
    Ok(rows.into_iter().map(|o| format!("{} ({})", o.name.chars().map(|c| if c.is_control() { '?' } else { c }).collect::<String>(), o.n)).collect())
}

/// SQL: a query's rows as one line, `<tag> <JSON array>`; `fields` as
/// `jsonb_build_object` takes them, in `order`. Whatever a name holds (a
/// tab, a line break), it is a JSON string there, and one line stays one.
fn json_line(tag: &str, fields: &str, order: &str) -> String {
    format!(
        "pg_catalog.concat({}, coalesce(pg_catalog.jsonb_agg(pg_catalog.jsonb_build_object({fields}) ORDER BY {order}), '[]'::pg_catalog.jsonb))",
        pg_quote_literal(&format!("{tag} "))
    )
}

/// The rows of every [`json_line`] with this tag in psql's answer. One that
/// can't be read is an error, never a row less.
fn json_rows<T: serde::de::DeserializeOwned>(out: &str, tag: &str) -> Result<Vec<T>, OpsError> {
    let mut all = Vec::new();
    for line in out.lines() {
        let Some(rows) = line.trim_end_matches('\r').strip_prefix(tag).and_then(|r| r.strip_prefix(' ')) else { continue };
        let rows: Vec<T> = serde_json::from_str(rows).map_err(|e| OpsError::Engine(format!("Postgres's answer ({tag}) can't be read: {e}")))?;
        all.extend(rows);
    }
    Ok(all)
}

/// Is `pw` the password of this stored `SCRAM-SHA-256$<rounds>:<salt>$
/// <stored key>:<server key>`? With its own salt and rounds: a new verifier
/// of the same password never looks the same. `None`: another kind.
pub(super) fn is_password_of(verifier: &str, pw: &str) -> Option<bool> {
    use base64::Engine as _;
    if verifier == "-" {
        return Some(false);
    }
    let (how, keys) = verifier.strip_prefix("SCRAM-SHA-256$")?.split_once('$')?;
    let (rounds, salt) = how.split_once(':')?;
    let rounds: u32 = rounds.parse().ok()?;
    let b64 = base64::engine::general_purpose::STANDARD;
    let (salt, stored) = (b64.decode(salt).ok()?, b64.decode(keys.split_once(':')?.0).ok()?);
    // K2's are Postgres's 4096. Far more isn't K2's, nor worth computing.
    if !(1..=1_000_000).contains(&rounds) {
        return Some(false);
    }
    Some(keys_of(pw, &salt, rounds).0[..] == stored[..])
}

/// RFC 5802's StoredKey and ServerKey: PBKDF2's first block (RFC 8018) over
/// the password, then one HMAC each.
fn keys_of(pw: &str, salt: &[u8], rounds: u32) -> ([u8; 32], [u8; 32]) {
    let mut u = hmac(pw.as_bytes(), &[salt, &[0, 0, 0, 1]].concat());
    let mut salted = u;
    for _ in 1..rounds {
        u = hmac(pw.as_bytes(), &u);
        salted.iter_mut().zip(u).for_each(|(s, b)| *s ^= b);
    }
    (Sha256::digest(hmac(&salted, b"Client Key")).into(), hmac(&salted, b"Server Key"))
}

/// What Postgres stores for `pw`, with a salt of its own: sent in its place,
/// the password itself is in no statement, so in no log of statements. `pw`
/// is one K2 makes (hex digits), which SASLprep leaves as it is.
fn verifier_of(pw: &str) -> String {
    use base64::Engine as _;
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let salt = uuid::Uuid::new_v4().into_bytes();
    let (stored, server) = keys_of(pw, &salt, 4096);
    format!("SCRAM-SHA-256$4096:{}${}:{}", b64(&salt), b64(&stored), b64(&server))
}

/// HMAC-SHA-256 (RFC 2104).
fn hmac(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let pad = |x: u8| k.map(|b| b ^ x);
    let inner = Sha256::new().chain_update(pad(0x36)).chain_update(msg).finalize();
    Sha256::new().chain_update(pad(0x5c)).chain_update(inner).finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cluster whose answers the test sets, as `psql 17-pwread postgres|<needle>`.
    fn read_from(answers: &[(&str, String)]) -> (crate::sysops::FakeSystemOps, Cluster) {
        let mut ops = crate::sysops::FakeSystemOps::baked();
        // A helper that serves named clusters.
        ops.query_answers.insert("helper pgnamed".into(), String::new());
        for (needle, answer) in answers {
            ops.query_answers.insert(format!("psql 17-pwread postgres|{needle}"), answer.clone());
        }
        let mut cl = Cluster::layout(17, 5439, "created");
        cl.name = "pwread".into();
        (ops, cl)
    }

    /// A login's name is read whole from Postgres's answer, whatever it
    /// holds: one with a tab in it is compared, never passed over.
    #[test]
    fn a_login_is_read_whole_whatever_its_name_holds() {
        let odd = "ws_odd\tname_agent";
        let other = verifier_of("another password");
        // What Postgres has, as each form of the question prints it.
        let (ops, cl) = read_from(&[
            ("concat_ws(E'\\t', 'k2login'", format!("k2login\t{odd}\t{other}\n")),
            ("'k2login '", format!("k2login {}\n", serde_json::json!([{ "role": odd, "stored": other }]))),
        ]);
        let l = Login { role: odd.into(), password: "the kept one".into(), db: "x".into(), project: "p".into() };
        let got = with_another(&ops, &cl, vec![l]).unwrap_or_else(|e| panic!("{}", e.hint()));
        assert_eq!(got.len(), 1, "another password is found for it");
    }

    /// Who is signed in: each program's name on one line, read whole.
    #[test]
    fn who_is_signed_in_is_read_whole() {
        let (ops, cl) = read_from(&[("'k2open '", format!("k2open {}\n", serde_json::json!([{ "name": "nightly report", "n": 2 }, { "name": "odd\u{7}name", "n": 1 }])))]);
        assert_eq!(sessions(&ops, &cl, "ws_a_agent").unwrap_or_else(|e| panic!("{}", e.hint())), ["nightly report (2)", "odd?name (1)"]);
        let (ops, cl) = read_from(&[("'k2open '", "k2open [{\"name\": 1}]\n".to_string())]);
        assert!(sessions(&ops, &cl, "ws_a_agent").is_err(), "an answer that can't be read is an error, never fewer rows");
    }

    #[test]
    fn a_stored_verifier_is_read_with_its_own_salt() {
        // Made with Python's hashlib for "pencil", RFC 7677's salt.
        let v = "SCRAM-SHA-256$4096:W22ZaJ0SNY7soEsUEjb6gQ==$WG5d8oPm3OtcPnkdi4Uo7BkeZkBFzpcXkuLmtbsT4qY=:x";
        assert_eq!(is_password_of(v, "pencil"), Some(true));
        assert_eq!(is_password_of(v, "Pencil"), Some(false));
        assert_eq!(is_password_of("-", "pencil"), Some(false), "no password at all");
        assert_eq!(is_password_of(&v.replace("4096", "0"), "pencil"), Some(false), "no rounds");
        let ours = verifier_of("pencil");
        assert_eq!((is_password_of(&ours, "pencil"), is_password_of(&ours, "Pencil")), (Some(true), Some(false)));
        assert!(!ours.contains("pencil") && ours != verifier_of("pencil"), "its own salt each time");
        assert_eq!(is_password_of("SCRAM-SHA-256$2000000000:W22ZaJ0SNY7soEsUEjb6gQ==$AAAA:x", "pencil"), Some(false));
        assert_eq!(is_password_of("md5d41d8cd98f00b204e9800998ecf8427e", "pencil"), None, "asked another way");
    }

    #[test]
    fn a_login_is_told_once_until_it_is_in_order_again() {
        let _home = k2_core::test_env::TempHome::new();
        let v = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let (f, all) = ("told.json", v(&["a", "b", "c"]));
        assert_eq!(not_told(f, &all, &v(&["a", "b"])), v(&["a", "b"]));
        assert!(not_told(f, &all, &v(&["a", "b"])).is_empty(), "the next start");
        assert!(not_told(f, &v(&["c"]), &[]).is_empty(), "a look at another database forgets nothing");
        assert_eq!(not_told(f, &all, &v(&["a", "b", "c"])), v(&["c"]), "only the new one");
        assert!(not_told(f, &all, &v(&["b", "c"])).is_empty(), "a is in order");
        assert_eq!(not_told(f, &all, &v(&["a", "b", "c"])), v(&["a"]), "and then not again");
    }
}

//! The run behind `k2 db restore`: which `pg_restore`, what it is asked
//! for, and K2's setup after it.
//!
//! The restore runs as the database's migrator, and every dump K2 makes
//! lists a few things only a superuser may do:
//!
//! - give K2's own helpers in schema `k2` back to postgres;
//! - take the built-ins that run SQL given as text from PUBLIC
//!   ([`k2_root_proto::k2_db::STRING_RUNNERS`]).
//!
//! Postgres refuses each one, and `pg_restore` then ends in an error though
//! every table came back. Those entries are left out: the target (made by
//! `k2 db create`) has both already, and K2's setup runs again as the
//! superuser after the restore. Nothing else is left out, so anything else
//! Postgres refuses is still an error.

use super::restore_grants::{unmake_roles, Plan};
use super::settle::{self, Said};
use super::{migrator_creds, restore_copy, DbRow, OpsError};
use crate::cluster::Cluster;
use crate::import_supabase::Tmp;
use crate::secrets::SecretStore;
use crate::sysops::SystemOps;
use k2_core::brand::PRODUCT_NAME;
use k2_root_proto::k2_db::{is_k2_entry, is_runner_acl};

/// K2's helpers that belong to the superuser who installs them
/// ([`super::k2_helper_owner_sql`]). A `k2 db restore` before 0.47.7 left
/// them the migrator's, and a move between majors compares owners, so the
/// setup gives them back.
pub(super) const SUPERUSER_OWNED_SQL: &str =
    "ALTER FUNCTION k2.principal_hygiene() OWNER TO CURRENT_USER;\n\
     ALTER FUNCTION k2.actor_kind() OWNER TO CURRENT_USER;\n\
     ALTER FUNCTION k2.actor() OWNER TO CURRENT_USER;\n";

/// A `pg_restore` that can read the dump, its major, and the dump's table
/// of contents.
pub(super) struct Tool {
    bin: String,
    major: Option<u32>,
    toc: String,
}

impl Tool {
    /// The database the dump is of, when that isn't `db`.
    pub(super) fn copied_from(&self, db: &str) -> Option<String> {
        restore_copy::copied_from(&self.toc, db)
    }
}

/// The first of [`Cluster::restore_bins`] that can read `src` (a
/// `pg_restore` refuses an archive from a newer `pg_dump`). The cluster's
/// own major first: a newer one sends settings the server may not know.
pub(super) fn pick(ops: &dyn SystemOps, cl: &Cluster, src: &str) -> Result<Tool, OpsError> {
    let mut why = String::from("no pg_restore on this server");
    for (bin, major) in cl.restore_bins(ops) {
        match ops.run_cmd(&bin, &["-l", src], &[("LC_ALL", "C")], None) {
            Ok(toc) => {
                return Ok(Tool {
                    bin,
                    major,
                    toc: String::from_utf8_lossy(&toc).into_owned(),
                })
            }
            Err(e) => why = e,
        }
    }
    Err(OpsError::Engine(why))
}

/// Restore `src` into `row`'s database as its migrator, then K2's setup and
/// who may use it, with nobody else in the database meanwhile. Both are set
/// after a restore Postgres refused part of, too: what did
/// come back (K2's tables, an extension's functions) isn't hardened yet.
pub(super) fn run(
    ops: &dyn SystemOps,
    secrets: &dyn SecretStore,
    row: &DbRow,
    cl: &Cluster,
    tool: &Tool,
    src: &str,
    plan: &Plan,
) -> Result<Said, OpsError> {
    let (user, pw) = migrator_creds(secrets, row)?;
    // K2's own entries are the migrator's of the database the dump is of.
    let from = tool.copied_from(&row.name);
    let owner = from.as_deref().map_or_else(|| user.clone(), settle::migrator_of);
    let mut list = without_superuser_entries(&tool.toc, &owner);
    let mut rights = Vec::new();
    if from.is_some() {
        (list.keep, rights) = restore_copy::split(list.keep);
    }
    eprintln!(
        "[db] restore {}: pg_restore {} (major {}) into the {} cluster on port {}, {} entries left to {PRODUCT_NAME}'s setup",
        row.name,
        tool.bin,
        tool.major.map_or_else(|| "unknown".to_string(), |m| m.to_string()),
        cl.major,
        cl.port,
        list.left_out,
    );
    let tmp = Tmp::new("db-restore")?;
    // Default rights another role gives (the database's owner role) can't
    // come back as the migrator, which is in no role of the agent's: they
    // are read from the dump on their own, checked, and set by K5. (A copy
    // of another database has its rights in `rights`, set as the migrator.)
    let (others, keep): (Vec<String>, Vec<String>) = list.keep.into_iter().partition(|l| others_default_acl(l, &user));
    let keep = tmp.write("keep.list", &keep)?;
    let rights_list = tmp.write("rights.list", &rights)?;
    let port = cl.port_arg();
    let mut args = vec![
        "-h",
        "127.0.0.1",
        "-p",
        &port,
        "-U",
        &user,
        "-d",
        &row.name,
        "--clean",
        "--if-exists",
        "-L",
        &keep,
    ];
    if from.is_some() {
        args.push("--no-owner");
    }
    args.push(src);
    // Nobody else is in the database from here until the records are set.
    settle::begin(ops, row, cl)?;
    let made = plan.make_roles(ops, secrets, row, cl);
    // The people in the dump come back with it: no removal from before may
    // take them. Said right before the dump goes in: nothing that refuses
    // comes after it, and what is refused brings nobody back.
    if made.is_ok() {
        crate::host::get().before_restore(&row.name);
    }
    let restored = match made.as_ref().map(|_| ops.run_cmd(
        &tool.bin,
        &args,
        &[("PGPASSWORD", pw.as_str()), ("LC_ALL", "C")],
        None,
    )) {
        Err(e) => Err(OpsError::Engine(format!("nothing was restored: a role the dump names couldn't be made: {}", e.hint()))),
        Ok(Err(e)) if !only_an_unknown_timeout(&e, cl.major, tool.major) => {
            Err(OpsError::Engine(explain(&e)))
        }
        _ => Ok(()),
    };
    let restored = match &from {
        Some(from) if made.is_ok() && !rights.is_empty() => {
            let names = restore_copy::renames(from, &row.name, &plan.grant_roles);
            let refused = restore_copy::rights(ops, row, (&user, &pw), &tool.bin, &rights_list, src, &names);
            with_rights(restored, refused)
        }
        _ => restored,
    };
    let defaults = if others.is_empty() { Ok(()) } else { default_rights(ops, row, cl, tool, src, &tmp, &others) };
    let restored = match (restored, defaults) {
        (Err(a), Err(b)) => Err(OpsError::Engine(format!("{}\n{}", a.hint(), b.hint()))),
        (Err(e), _) | (_, Err(e)) => Err(e),
        _ => Ok(()),
    };
    // As after a move: the extensions' functions are PUBLIC's again, and the
    // rights are the dump's. Both are set whatever came of the restore.
    let set = settle::finish(ops, row, cl, made.is_ok());
    let swept = unmake_roles(ops, cl, made.as_deref().unwrap_or_default());
    let (said, set) = match set {
        Ok(said) => (said, Ok(())),
        Err(e) => (Said::default(), Err(e)),
    };
    outcome(restored, [set, swept]).map(|()| said).map_err(|e| {
        let words: Vec<String> = std::iter::once(e.hint().to_string()).chain(plan.notes()).collect();
        OpsError::Engine(words.join("\n"))
    })
}

/// The objects' restore and what Postgres refused of the rights after it.
fn with_rights(restored: Result<(), OpsError>, refused: Result<Vec<String>, OpsError>) -> Result<(), OpsError> {
    let more = match refused {
        Ok(lines) if lines.is_empty() => return restored,
        Ok(lines) => lines.join("\n"),
        Err(e) => e.hint().to_string(),
    };
    let first = match restored {
        Ok(()) => "Postgres refused part of this dump (each part is listed below); the rest of it is restored.".to_string(),
        Err(e) => e.hint().to_string(),
    };
    Err(OpsError::Engine(format!("{first}\n{more}")))
}

/// Is this `pg_restore -l` line default rights that a role other than
/// `migrator` gives (`<id>; 826 <oid> DEFAULT ACL <schema> DEFAULT
/// PRIVILEGES FOR TABLES <owner>`)?
fn others_default_acl(line: &str, migrator: &str) -> bool {
    let f: Vec<&str> = line.split_whitespace().collect();
    f.len() >= 8 && f[3] == "DEFAULT" && f[4] == "ACL" && f.last().is_some_and(|o| *o != migrator)
}

/// The default rights of the database's own roles, from the dump: written
/// out as SQL without running it, every statement checked to be only
/// `ALTER DEFAULT PRIVILEGES FOR ROLE <one of its roles> … TO|FROM <one of
/// its roles>`, then set as the superuser. Nothing else from the dump runs
/// with more than the migrator's rights.
fn default_rights(ops: &dyn SystemOps, row: &DbRow, cl: &Cluster, tool: &Tool, src: &str, tmp: &Tmp, lines: &[String]) -> Result<(), OpsError> {
    let list = tmp.write("default-rights.list", lines)?;
    let out = tmp.write("default-rights.sql", &[])?;
    ops.run_cmd(&tool.bin, &["-L", &list, "-f", &out, src], &[("LC_ALL", "C")], None).map_err(|e| OpsError::Engine(explain(&e)))?;
    let text = std::fs::read_to_string(&out).map_err(|e| OpsError::Engine(format!("the dump's default rights: {e}")))?;
    let roles = crate::db_roles::record::roles(&row.id).map_err(|e| OpsError::Engine(e.hint))?;
    let givers: Vec<String> = roles.iter().filter(|r| r.origin == "made").map(|r| r.pg_role.clone()).collect();
    let mut takers = givers.clone();
    takers.extend(roles.iter().map(|r| r.pg_role.clone()));
    takers.extend([format!("{}_migrator", row.name), format!("{}_agent", row.name), crate::db_roles::names::pg_name(&row.name, "inspect")]);
    let (mut ok, mut refused) = (Vec::new(), Vec::new());
    for stmt in statements(&text) {
        if default_acl_ok(&stmt, &givers, &takers) {
            ok.push(stmt);
        } else {
            refused.push(stmt);
        }
    }
    if !ok.is_empty() {
        let sql: String = ok.iter().map(|s| format!("{s}\n")).collect();
        super::su_psql(ops, cl, &row.name, &["-v", "ON_ERROR_STOP=1"], Some(sql.as_bytes()))?;
    }
    if refused.is_empty() {
        Ok(())
    } else {
        Err(OpsError::Engine(format!(
            "{} default right(s) in the dump weren't set: each must be one of {}'s own roles giving to another of them. {}",
            refused.len(),
            row.name,
            refused.iter().map(|s| s.chars().take(200).collect::<String>()).collect::<Vec<_>>().join(" | ")
        )))
    }
}

/// The statements of `pg_restore -f` output, without its session settings,
/// comments and psql meta-commands.
fn statements(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("--") && !l.starts_with('\\') && !l.starts_with("SET ") && !l.starts_with("SELECT pg_catalog.set_config("))
        .map(str::to_string)
        .collect()
}

/// A name as Postgres writes it (`"a""b"` or `ab`), unquoted.
fn ident_token(t: &str) -> Option<String> {
    if let Some(q) = t.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
        (!q.is_empty() && !q.replace("\"\"", "").contains('"')).then(|| q.replace("\"\"", "\""))
    } else {
        (!t.is_empty() && t.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'$')).then(|| t.to_string())
    }
}

/// The words of a statement; a quoted name is one, spaces and all.
fn words_of(stmt: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in stmt.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                cur.push(c);
            }
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if quoted {
        return None;
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    Some(out)
}

/// `ALTER DEFAULT PRIVILEGES FOR ROLE <giver> [IN SCHEMA <s>] GRANT|REVOKE
/// <rights> ON <kind> TO|FROM <taker> [WITH GRANT OPTION];`, and nothing
/// else.
fn default_acl_ok(stmt: &str, givers: &[String], takers: &[String]) -> bool {
    const RIGHTS: [&str; 12] = ["ALL", "SELECT", "INSERT", "UPDATE", "DELETE", "TRUNCATE", "REFERENCES", "TRIGGER", "USAGE", "EXECUTE", "CREATE", "MAINTAIN"];
    let Some(body) = stmt.strip_suffix(';') else { return false };
    let Some(w) = words_of(body) else { return false };
    let w: Vec<&str> = w.iter().map(String::as_str).collect();
    if w.len() < 11 || w[..5] != ["ALTER", "DEFAULT", "PRIVILEGES", "FOR", "ROLE"] {
        return false;
    }
    let Some(giver) = ident_token(w[5]) else { return false };
    let mut i = 6;
    if w.get(i) == Some(&"IN") {
        if w.get(i + 1) != Some(&"SCHEMA") || w.get(i + 2).and_then(|s| ident_token(s)).is_none() {
            return false;
        }
        i += 3;
    }
    let (Some(verb), Some(rights), Some(on), Some(kind), Some(to), Some(taker)) = (w.get(i), w.get(i + 1), w.get(i + 2), w.get(i + 3), w.get(i + 4), w.get(i + 5)) else { return false };
    let grant = *verb == "GRANT";
    let tail = &w[i + 6..];
    let tail_ok = tail.is_empty() || (grant && tail == ["WITH", "GRANT", "OPTION"]);
    (grant || *verb == "REVOKE")
        && rights.split(',').all(|r| RIGHTS.contains(&r))
        && *on == "ON"
        && ["TABLES", "SEQUENCES", "FUNCTIONS", "TYPES", "SCHEMAS"].contains(kind)
        && *to == if grant { "TO" } else { "FROM" }
        && tail_ok
        && givers.contains(&giver)
        && ident_token(taker).is_some_and(|t| takers.contains(&t))
}

/// The restore's answer: every part that failed is in the error. When the
/// setup failed the database is closed to others, so that is said even when
/// the restore itself failed.
fn outcome(
    restored: Result<(), OpsError>,
    setup: [Result<(), OpsError>; 2],
) -> Result<(), OpsError> {
    let mut words: Vec<String> = Vec::new();
    if let Err(e) = &restored {
        words.push(e.hint().to_string());
    }
    words.extend(setup.iter().filter_map(|r| r.as_ref().err()).map(|e| e.hint().to_string()));
    if words.is_empty() {
        Ok(())
    } else {
        Err(OpsError::Engine(words.join("\n")))
    }
}

/// The entries to restore, in the dump's order.
#[derive(Debug, PartialEq, Eq)]
struct List {
    keep: Vec<String>,
    left_out: usize,
}

/// Rights on, or settings of, the database itself: who may come in is the
/// records' to say, and not before the restore is done.
fn is_database_entry(line: &str) -> bool {
    let f: Vec<&str> = line.split_whitespace().collect();
    match f.get(3) {
        Some(&"ACL") => f.get(5) == Some(&"DATABASE"),
        Some(&"DATABASE") => true,
        _ => false,
    }
}

/// `toc` (`pg_restore -l`) without what only a superuser may restore, and
/// without what is about the database itself.
fn without_superuser_entries(toc: &str, migrator: &str) -> List {
    let mut l = List {
        keep: Vec::new(),
        left_out: 0,
    };
    for line in toc.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with(';') {
            continue;
        }
        if is_k2_entry(line, migrator).is_some() || is_runner_acl(line) || is_database_entry(line) {
            l.left_out += 1;
        } else {
            l.keep.push(line.to_string());
        }
    }
    l
}

const ERROR: &str = "pg_restore: error: ";

/// Did the restore stumble only on `SET transaction_timeout = 0`? A
/// `pg_restore` of 17 or later (`tool`; `None`: unknown) sends it first
/// whatever the server, and a server before 17 (`server`) doesn't know it;
/// the rest of the restore goes on. Exactly that statement: a function that
/// sets it is refused with the same words, and is an error.
fn only_an_unknown_timeout(e: &str, server: u32, tool: Option<u32>) -> bool {
    if server >= 17 || tool.is_some_and(|m| m < 17) {
        return false;
    }
    let lines: Vec<&str> = e.lines().map(str::trim).collect();
    let errors: Vec<usize> = (0..lines.len())
        .filter(|i| lines[*i].contains(ERROR))
        .collect();
    let [at] = errors[..] else { return false };
    lines[at].ends_with("pg_restore: error: could not execute query: ERROR:  unrecognized configuration parameter \"transaction_timeout\"")
        && lines.get(at + 1) == Some(&"Command was: SET transaction_timeout = 0;")
        && lines.last() == Some(&"pg_restore: warning: errors ignored on restore: 1")
}

/// A failed restore's words: `pg_restore` goes on past an error, so when it
/// reached the end the rest of the dump is in the database.
fn explain(e: &str) -> String {
    if e.contains("errors ignored on restore: ") {
        format!("Postgres refused part of this dump (each part is listed below); the rest of it is restored. {e}")
    } else {
        e.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_default_rights_between_the_database_s_own_roles_are_set() {
        let (g, t) = (vec!["jobs__owner".to_string()], vec!["jobs__owner".to_string(), "jobs__writer".to_string(), "we ird".to_string()]);
        for ok in [
            "ALTER DEFAULT PRIVILEGES FOR ROLE jobs__owner GRANT SELECT,INSERT,DELETE,UPDATE ON TABLES TO jobs__writer;",
            "ALTER DEFAULT PRIVILEGES FOR ROLE jobs__owner IN SCHEMA app GRANT ALL ON SEQUENCES TO jobs__writer;",
            "ALTER DEFAULT PRIVILEGES FOR ROLE jobs__owner REVOKE ALL ON TABLES FROM jobs__owner;",
            "ALTER DEFAULT PRIVILEGES FOR ROLE jobs__owner GRANT USAGE ON SCHEMAS TO \"we ird\" WITH GRANT OPTION;",
        ] {
            assert!(default_acl_ok(ok, &g, &t), "{ok}");
        }
        for bad in [
            "ALTER DEFAULT PRIVILEGES FOR ROLE jobs__owner GRANT ALL ON TABLES TO PUBLIC;",
            "ALTER DEFAULT PRIVILEGES FOR ROLE jobs__owner GRANT ALL ON TABLES TO other_role;",
            "ALTER DEFAULT PRIVILEGES FOR ROLE postgres GRANT ALL ON TABLES TO jobs__writer;",
            "ALTER DEFAULT PRIVILEGES FOR ROLE jobs__owner GRANT ALL ON TABLES TO jobs__writer; DROP TABLE x;",
            "ALTER DEFAULT PRIVILEGES FOR ROLE jobs__owner GRANT ALL ON TABLES TO jobs__writer",
            "ALTER DEFAULT PRIVILEGES FOR ROLE jobs__owner REVOKE ALL ON TABLES FROM jobs__writer WITH GRANT OPTION;",
            "SET ROLE jobs__owner;",
            "GRANT jobs__owner TO jobs_migrator;",
        ] {
            assert!(!default_acl_ok(bad, &g, &t), "{bad}");
        }
        let lines = "3; 826 16400 DEFAULT ACL - DEFAULT PRIVILEGES FOR TABLES jobs__owner\n4; 826 16401 DEFAULT ACL - DEFAULT PRIVILEGES FOR TABLES jobs_migrator";
        let others: Vec<bool> = lines.lines().map(|l| others_default_acl(l, "jobs_migrator")).collect();
        assert_eq!(others, [true, false]);
        assert_eq!(statements("SET statement_timeout = 0;\n\\restrict abc\n-- c\nSELECT pg_catalog.set_config('search_path', '', false);\nALTER DEFAULT PRIVILEGES FOR ROLE a GRANT ALL ON TABLES TO b;\n"), ["ALTER DEFAULT PRIVILEGES FOR ROLE a GRANT ALL ON TABLES TO b;"]);
    }

    const MIG: &str = "ws_jobs_migrator";

    /// Lines of `pg_restore -l` on a K2 dump (Postgres 16 and 17 print the
    /// same).
    const TOC: &str = ";\n; Archive created at 2026-12-18 10:15:00 UTC\n;     Format: CUSTOM\n;\n\
10; 2615 16407 SCHEMA - k2 ws_jobs_migrator\n\
3563; 0 0 ACL - SCHEMA k2 ws_jobs_migrator\n\
2; 3079 16425 EXTENSION - pgcrypto \n\
3565; 0 0 COMMENT - EXTENSION pgcrypto \n\
240; 1255 16414 FUNCTION k2 actor() postgres\n\
296; 1255 16408 FUNCTION k2 skin_uid() ws_jobs_migrator\n\
304; 1255 16409 FUNCTION k2 set_principal(uuid) postgres\n\
3569; 0 0 ACL k2 FUNCTION clear_principal() postgres\n\
3570; 0 0 ACL k2 FUNCTION set_principal(p uuid) postgres\n\
310; 1255 16499 FUNCTION k2 mine(uuid) ws_jobs_migrator\n\
3576; 0 0 ACL pg_catalog FUNCTION query_to_xml(query text, nulls boolean, tableforest boolean, targetns text) postgres\n\
3586; 0 0 ACL pg_catalog FUNCTION ts_rewrite(tsquery, tsquery, tsquery) postgres\n\
3588; 0 0 ACL pg_catalog FUNCTION pg_read_file(text) postgres\n\
3593; 0 0 ACL public FUNCTION crosstab(text) postgres\n\
221; 1259 16550 TABLE public notes ws_jobs_migrator\n\
3602; 0 0 ACL public TABLE notes ws_jobs_migrator\n\
3550; 0 16550 TABLE DATA public notes ws_jobs_migrator\n";

    #[test]
    fn who_may_open_the_database_is_not_the_dumps_to_say() {
        let toc = "3548; 0 0 ACL - DATABASE ws_jobs ws_jobs_migrator\n\
3549; 1262 16401 DATABASE - ws_jobs ws_jobs_migrator\n\
3551; 0 0 DATABASE PROPERTIES - ws_jobs ws_jobs_migrator\n\
3602; 0 0 ACL public TABLE notes ws_jobs_migrator\n\
3603; 0 0 COMMENT - DATABASE ws_jobs ws_jobs_migrator\n";
        let l = without_superuser_entries(toc, MIG);
        let ids: Vec<&str> = l.keep.iter().map(|x| x.split(';').next().unwrap()).collect();
        assert_eq!((ids, l.left_out), (vec!["3602", "3603"], 3));
    }

    #[test]
    fn only_what_a_superuser_must_do_is_left_out() {
        let l = without_superuser_entries(TOC, MIG);
        let ids: Vec<&str> = l
            .keep
            .iter()
            .map(|x| x.split(';').next().unwrap())
            .collect();
        assert_eq!(
            ids,
            ["3563", "2", "3565", "310", "3588", "3593", "221", "3602", "3550"],
            "the dump's order"
        );
        assert_eq!(l.left_out, 8);
        // Another database's migrator owns nothing of this one's.
        assert!(without_superuser_entries(TOC, "ws_crm_migrator")
            .keep
            .iter()
            .any(|x| x.starts_with("10; 2615")));
        assert_eq!(
            without_superuser_entries("", MIG),
            List {
                keep: vec![],
                left_out: 0
            }
        );
    }

    #[test]
    fn a_newer_pg_restores_timeout_is_the_only_error_let_by() {
        let one = "/usr/lib/postgresql/17/bin/pg_restore -h 127.0.0.1 /x/a.dump: exit Some(1): pg_restore: error: could not execute query: \
ERROR:  unrecognized configuration parameter \"transaction_timeout\"\nCommand was: SET transaction_timeout = 0;\npg_restore: warning: errors ignored on restore: 1";
        let by = |e: &str| only_an_unknown_timeout(e, 16, Some(17));
        assert!(by(one));
        assert!(
            only_an_unknown_timeout(one, 16, None),
            "Debian's wrapper: the major isn't known"
        );
        // Only a newer pg_restore sends it, and only an older server refuses it.
        assert!(!only_an_unknown_timeout(one, 16, Some(16)));
        assert!(
            !only_an_unknown_timeout(one, 17, Some(17)) && !only_an_unknown_timeout(one, 17, None)
        );
        for not in [
            // A function that sets it, refused in the same words.
            one.replace(
                "Command was: SET transaction_timeout = 0;",
                "Command was: CREATE FUNCTION app.slow() RETURNS integer\n    LANGUAGE sql\n    SET transaction_timeout TO '5s'\n    AS 'SELECT 1';",
            ),
            // One error, nothing else to tell it by.
            one.replace("SET transaction_timeout = 0;", "REFRESH MATERIALIZED VIEW app.limits;"),
            one.replace("timeout = 0;", "timeout = 5;"),
            one.replace("Command was: SET transaction_timeout = 0;\n", ""),
            one.replace("restore: 1", "restore: 2"),
            one.replace("\npg_restore: warning", "\npg_restore: error: could not execute query: ERROR:  must be owner of table t\npg_restore: warning"),
            one.replace("transaction_timeout\"", "other\""),
            one.replace("\npg_restore: warning: errors ignored on restore: 1", ""),
            "pg_restore: error: connection to server failed".to_string(),
            String::new(),
        ] {
            assert!(!by(&not), "{not}");
        }
        assert!(
            explain(one).starts_with("Postgres refused part of this dump")
                && explain(one).ends_with(one)
        );
        assert_eq!(
            explain("exit Some(1): no such file"),
            "exit Some(1): no such file"
        );
    }

    #[test]
    fn every_part_that_failed_is_in_the_answer() {
        let e = |w: &str| Err(OpsError::Engine(w.to_string()));
        let said = |r: Result<(), OpsError>| r.unwrap_err().hint().to_string();
        assert!(outcome(Ok(()), [Ok(()), Ok(())]).is_ok());
        assert_eq!(said(outcome(e("refused"), [Ok(()), Ok(())])), "refused");
        for r in [
            outcome(Ok(()), [e("no helpers"), Ok(())]),
            outcome(e("refused"), [e("no helpers"), Ok(())]),
        ] {
            let w = said(r);
            assert!(
                w.contains("no helpers"),
                "{w}"
            );
        }
        let w = said(outcome(e("refused"), [e("no helpers"), e("no grants")]));
        assert!(
            w.starts_with("refused\n") && w.contains("no helpers") && w.contains("no grants"),
            "{w}"
        );
    }
}

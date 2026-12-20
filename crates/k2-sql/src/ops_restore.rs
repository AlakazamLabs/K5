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
    let keep = tmp.write("keep.list", &list.keep)?;
    let rights_list = tmp.write("rights.list", &rights)?;
    // The owner role's default rights come back only from one of its
    // members: the migrator is one for the length of the restore.
    let _member = OwnerForRestore::take(ops, cl, row, &user)?;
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

/// The migrator in the database's owner role (one the agent made, with its
/// mark), until this goes. The setup at a start takes it back too, if K5
/// stopped in between ([`owner_has_no_members_sql`]).
struct OwnerForRestore<'a> {
    ops: &'a dyn SystemOps,
    cl: &'a Cluster,
    sql: Option<String>,
}

impl<'a> OwnerForRestore<'a> {
    fn take(ops: &'a dyn SystemOps, cl: &'a Cluster, row: &DbRow, migrator: &str) -> Result<Self, OpsError> {
        let roles = crate::db_roles::record::roles(&row.id).map_err(|e| OpsError::Engine(e.hint))?;
        let Some(owner) = roles.into_iter().find(|r| r.owner && r.origin == "made" && r.ready()) else { return Ok(Self { ops, cl, sql: None }) };
        let (o, m, mark) = (super::pg_quote_literal(&owner.pg_role), super::pg_quote_literal(migrator), super::pg_quote_literal(&crate::db_roles::sql::mark(&owner.id)));
        let give = format!(
            "DO $k2own$BEGIN IF EXISTS (SELECT 1 FROM pg_catalog.pg_roles r WHERE r.rolname = {o} AND coalesce(pg_catalog.shobj_description(r.oid, 'pg_authid'), '') = {mark}) \
             THEN EXECUTE pg_catalog.format('GRANT %I TO %I WITH INHERIT TRUE, SET TRUE', {o}, {m}); END IF; END$k2own$;\n"
        );
        super::su_psql(ops, cl, "postgres", &["-v", "ON_ERROR_STOP=1"], Some(give.as_bytes()))?;
        Ok(Self { ops, cl, sql: Some(owner_has_no_members_sql(&owner.pg_role, migrator)) })
    }
}

impl Drop for OwnerForRestore<'_> {
    fn drop(&mut self) {
        if let Some(sql) = &self.sql {
            if let Err(e) = super::su_psql(self.ops, self.cl, "postgres", &["-v", "ON_ERROR_STOP=1"], Some(sql.as_bytes())) {
                eprintln!("[db] restore: the migrator is still in the owner role ({}); the next start takes it out", e.hint());
            }
        }
    }
}

/// Take `migrator` out of the owner role `owner`, when it is in it.
pub(super) fn owner_has_no_members_sql(owner: &str, migrator: &str) -> String {
    let (o, m) = (super::pg_quote_literal(owner), super::pg_quote_literal(migrator));
    format!(
        "DO $k2own$BEGIN IF EXISTS (SELECT 1 FROM pg_catalog.pg_auth_members am WHERE am.roleid = pg_catalog.to_regrole({o}) AND am.member = pg_catalog.to_regrole({m})) \
         THEN EXECUTE pg_catalog.format('REVOKE %I FROM %I', {o}, {m}); END IF; END$k2own$;\n"
    )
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

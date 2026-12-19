//! A dump of one database into another: `k2 db dump --db a`, then `k2 db
//! restore <file> --db b`, the way to try a migration on a copy.
//!
//! The dump names the roles of the database it came from: its migrator owns
//! every object, its login has rights and policies. In the other database
//! those are its own roles' ([`renames`]):
//!
//! - every object is restored without its owner (`--no-owner`), so it is the
//!   migrator's that restores it;
//! - rights, default rights and policies are restored after the rest, as
//!   text with the names changed ([`rights`]), as `pg_restore` can't rename.
//!   A policy for the first database's login is for this one's here.
//!
//! A function's body stays as it is, whatever names it has in it.

use super::settle::{agent_of, migrator_of};
use super::{exec_as, DbRow, OpsError};
use crate::sysops::SystemOps;

/// The database a dump was made of (`pg_restore -l` says it), when that
/// isn't `db`.
pub(super) fn copied_from(toc: &str, db: &str) -> Option<String> {
    toc.lines()
        .take_while(|l| l.starts_with(';'))
        .find_map(|l| l.trim_start_matches(';').trim().strip_prefix("dbname:"))
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty() && n != db)
}

/// `from`'s own roles, each with `db`'s in its place. `grants`: the same for
/// the roles of the grants the dump's file names.
pub(super) fn renames(from: &str, db: &str, grants: &[(String, String)]) -> Vec<(String, String)> {
    let mut all = vec![(migrator_of(from), migrator_of(db)), (agent_of(from), agent_of(db))];
    let layer = k2_root_proto::k2_auth::authenticator_role;
    all.extend(layer(from).zip(layer(db)));
    all.extend(grants.iter().cloned());
    all
}

/// The entries of a dump's list: the objects, and the rights and policies
/// (with what is said about a policy).
pub(super) fn split(entries: Vec<String>) -> (Vec<String>, Vec<String>) {
    entries.into_iter().partition(|line| {
        let f: Vec<&str> = line.split_whitespace().collect();
        let after = matches!(f.get(3), Some(&"ACL" | &"POLICY"))
            || f.get(3..5) == Some(&["DEFAULT", "ACL"][..])
            || (f.get(3) == Some(&"COMMENT") && f.get(5) == Some(&"POLICY"));
        !after
    })
}

/// `sql` with each role's name in its place changed: whole names only,
/// quoted or not.
fn renamed(sql: &str, names: &[(String, String)]) -> String {
    let part = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mut out = String::with_capacity(sql.len());
    let mut rest = sql;
    while let Some(c) = rest.chars().next() {
        let end = if part(c) { rest.find(|c| !part(c)).unwrap_or(rest.len()) } else { c.len_utf8() };
        let word = &rest[..end];
        out.push_str(names.iter().find(|(from, _)| from == word).map_or(word, |(_, to)| to));
        rest = &rest[end..];
    }
    out
}

/// `pg_restore`'s text, an entry each: what it is, and its SQL. The lines
/// for psql alone (`\restrict`) are left out.
fn entries(text: &str) -> Vec<(String, String)> {
    const HEAD: &str = "\n--\n-- Name: ";
    let sql: String = text.lines().filter(|l| !l.starts_with("\\restrict ") && !l.starts_with("\\unrestrict ")).map(|l| format!("{l}\n")).collect();
    sql.split(HEAD)
        .skip(1)
        .map(|e| {
            let (what, sql) = e.split_once('\n').unwrap_or((e, ""));
            (what.split("; Schema:").next().unwrap_or(what).replace("; Type:", ","), sql.trim_start_matches("--").trim().to_string())
        })
        .filter(|(_, sql)| !sql.is_empty())
        .collect()
}

/// Restore the rights and policies of `list` (a `pg_restore -L` file) as
/// `row`'s migrator. Answers what Postgres refused, a line each.
pub(super) fn rights(
    ops: &dyn SystemOps,
    row: &DbRow,
    migrator: (&str, &str),
    bin: &str,
    list: &str,
    src: &str,
    names: &[(String, String)],
) -> Result<Vec<String>, OpsError> {
    let text = ops
        .run_cmd(bin, &["-f", "-", "--no-owner", "-L", list, src], &[("LC_ALL", "C")], None)
        .map_err(|e| OpsError::Engine(format!("reading the dump's rights: {e}")))?;
    let all: Vec<(String, String)> = entries(&String::from_utf8_lossy(&text)).into_iter().map(|(what, sql)| (what, renamed(&sql, names))).collect();
    if all.is_empty() {
        return Ok(Vec::new());
    }
    // Names without a schema mean nothing here, as in the dump.
    let run = |sql: &str| exec_as(ops, &row.name, migrator.0, migrator.1, &format!("SELECT pg_catalog.set_config('search_path', '', false);\n{sql}"));
    let together: Vec<&str> = all.iter().map(|(_, sql)| sql.as_str()).collect();
    if run(&together.join("\n")).is_ok() {
        return Ok(Vec::new());
    }
    // One of them is refused, and none is there yet: each by itself.
    Ok(all.iter().filter_map(|(what, sql)| run(sql).err().map(|e| format!("{what}: {}", e.hint()))).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOC: &str = ";\n; Archive created at 2026-12-18 20:00:00 UTC\n;     dbname: ws_a\n;     TOC Entries: 9\n;\n\
        2; 1259 1 TABLE public people ws_a_migrator\n";

    #[test]
    fn a_dump_says_which_database_it_is_of() {
        assert_eq!(copied_from(TOC, "ws_b").as_deref(), Some("ws_a"));
        assert_eq!(copied_from(TOC, "ws_a"), None, "back into the same one");
        assert_eq!(copied_from("2; 1259 1 TABLE public dbname: x\n", "ws_b"), None);
    }

    #[test]
    fn rights_and_policies_come_after_the_objects() {
        let l = |s: &str| s.to_string();
        let all = vec![
            l("2; 1259 1 TABLE public people m"),
            l("3; 0 0 ACL public TABLE people m"),
            l("4; 2604 5 DEFAULT public people id m"),
            l("5; 826 6 DEFAULT ACL public DEFAULT PRIVILEGES FOR TABLES m"),
            l("6; 3256 7 POLICY public people mine m"),
            l("7; 0 8 ROW SECURITY public people m"),
            l("8; 0 0 COMMENT public POLICY people mine m"),
            l("9; 0 0 COMMENT public TABLE people m"),
        ];
        let (objects, rights) = split(all.clone());
        assert_eq!(objects, [all[0].clone(), all[2].clone(), all[5].clone(), all[7].clone()]);
        assert_eq!(rights, [all[1].clone(), all[3].clone(), all[4].clone(), all[6].clone()]);
    }

    #[test]
    fn only_whole_names_are_changed() {
        let names = renames("ws_a", "ws_b", &[("ws_a__ws_0123456789".into(), "ws_b__ws_abcdefabcd".into())]);
        assert_eq!(
            renamed("GRANT SELECT ON TABLE public.ws_a_agents TO ws_a_agent, \"ws_a_agent\", ws_a__ws_0123456789; -- é x_ws_a_agent", &names),
            "GRANT SELECT ON TABLE public.ws_a_agents TO ws_b_agent, \"ws_b_agent\", ws_b__ws_abcdefabcd; -- é x_ws_a_agent"
        );
        assert_eq!(renamed("FOR ROLE ws_a_migrator IN SCHEMA app", &names), "FOR ROLE ws_b_migrator IN SCHEMA app");
    }

    #[test]
    fn the_text_is_read_entry_by_entry() {
        let text = "--\n-- PostgreSQL database dump\n--\n\n\\restrict abc\n\nSET lock_timeout = 0;\n\n--\n-- Name: TABLE people; Type: ACL; Schema: public; Owner: -\n--\n\nGRANT SELECT ON TABLE public.people TO x;\n\n\n\
            --\n-- Name: docs mine; Type: POLICY; Schema: public; Owner: -\n--\n\nCREATE POLICY mine ON public.docs;\n\n\n--\n-- PostgreSQL database dump complete\n--\n\n\\unrestrict abc\n\n";
        let e = entries(text);
        assert_eq!(e.len(), 2, "{e:?}");
        assert_eq!(e[0], ("TABLE people, ACL".to_string(), "GRANT SELECT ON TABLE public.people TO x;".to_string()));
        assert!(e[1].0 == "docs mine, POLICY" && e[1].1.starts_with("CREATE POLICY mine ON public.docs;") && !e[1].1.contains("unrestrict"), "{e:?}");
    }
}

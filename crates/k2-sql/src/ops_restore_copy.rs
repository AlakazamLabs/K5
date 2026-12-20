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
//! A function's body stays as it is, whatever names it has in it, and so
//! does what a policy's condition says in quotes.

use super::settle::{agent_of, migrator_of};
use super::one_query::{tokens, Tok};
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
            // Wherever the word is: a schema's name may have a space in it.
            || (f.get(3) == Some(&"COMMENT") && f.iter().skip(5).any(|w| *w == "POLICY"));
        !after
    })
}

/// `sql` (a right, a default right or a policy, as `pg_restore` writes it)
/// with each role's name changed where the statement names a role: after
/// `TO` or `FROM` outside parentheses, `FOR ROLE`, `GRANTED BY` and `SESSION
/// AUTHORIZATION`. Anything else that is spelled like one stays: a table, a
/// column, a policy's name, its conditions, text, a comment.
fn renamed(sql: &str, names: &[(String, String)]) -> String {
    let mut out = String::with_capacity(sql.len());
    // The word before, the depth of parentheses, and whether a role's name
    // may come next.
    let (mut before, mut depth, mut roles) = (String::new(), 0usize, false);
    for (kind, text) in tokens(sql) {
        let name = match kind {
            Tok::Word => Some(text.to_string()),
            Tok::Name => Some(text.strip_prefix('"').and_then(|t| t.strip_suffix('"')).unwrap_or(text).replace("\"\"", "\"")),
            _ => None,
        };
        match kind {
            Tok::Space | Tok::Comment => {}
            Tok::Other => {
                match text {
                    "(" => depth += 1,
                    ")" => depth = depth.saturating_sub(1),
                    _ => {}
                }
                roles &= text == ",";
            }
            Tok::Text => roles = false,
            Tok::Word | Tok::Name => {
                let is = |w: &str| kind == Tok::Word && text.eq_ignore_ascii_case(w);
                if roles && before == "ROLES" {
                    if let Some((_, to)) = names.iter().find(|(from, _)| Some(from) == name.as_ref()) {
                        out.push_str(&if kind == Tok::Name { format!("\"{}\"", to.replace('"', "\"\"")) } else { to.clone() });
                        before = String::new();
                        continue;
                    }
                    // Not one of ours: the list may go on after a comma.
                    if !is("GROUP") {
                        before = if kind == Tok::Word { text.to_ascii_uppercase() } else { String::new() };
                    }
                } else {
                    let starts = depth == 0
                        && (is("TO") || is("FROM") || (is("ROLE") && before == "FOR") || (is("BY") && before == "GRANTED") || (is("AUTHORIZATION") && before == "SESSION"));
                    roles = starts;
                    before = if starts { "ROLES".into() } else if kind == Tok::Word { text.to_ascii_uppercase() } else { String::new() };
                }
            }
        }
        if roles && text == "," {
            before = "ROLES".into();
        }
        out.push_str(text);
    }
    out
}

/// `pg_restore`'s text, an entry each: what it is, and its SQL. The lines
/// for psql alone (`\restrict`) are left out. Only comments between
/// statements divide it, never the same words in a text.
fn entries(text: &str) -> Vec<(String, String)> {
    const HEAD: &str = "-- Name: ";
    let mut all: Vec<(String, String)> = Vec::new();
    let pieces = tokens(text);
    let (mut line_start, mut skip_to, mut at) = (true, 0, 0);
    for (i, (kind, piece)) in pieces.iter().enumerate() {
        let here = at;
        at += piece.len();
        if here < skip_to {
            continue;
        }
        if *kind == Tok::Comment && line_start && *piece == "--" {
            // `--`, the entry's line, `--`: the entry's head, or the dump's.
            let next = pieces.get(i + 2).map(|(_, p)| *p).unwrap_or_default();
            let is_head = pieces.get(i + 4).is_some_and(|(_, p)| *p == "--") && next.starts_with("-- ");
            if is_head {
                skip_to = at + pieces[i + 1..=i + 4].iter().map(|(_, p)| p.len()).sum::<usize>();
                let what = next.strip_prefix(HEAD).map(|w| w.split("; Schema:").next().unwrap_or(w).replace("; Type:", ","));
                all.push((what.unwrap_or_default(), String::new()));
                continue;
            }
        }
        if *piece == "\\" && line_start {
            skip_to = here + text[here..].find('\n').unwrap_or(text.len() - here);
            continue;
        }
        line_start = piece.ends_with('\n') || (*kind == Tok::Space && line_start);
        if let Some((_, sql)) = all.last_mut() {
            sql.push_str(piece);
        }
    }
    all.into_iter().map(|(what, sql)| (what, sql.trim().to_string())).filter(|(what, sql)| !what.is_empty() && !sql.is_empty()).collect()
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
    fn only_names_of_roles_are_changed() {
        let names = renames("ws_a", "ws_b", &[("ws_a__ws_0123456789".into(), "ws_b__ws_abcdefabcd".into())]);
        let same = |sql: &str| assert_eq!(renamed(sql, &names), sql);
        for (sql, want) in [
            ("GRANT SELECT ON TABLE public.ws_a_agents TO ws_a_agent, \"ws_a_agent\", ws_a__ws_0123456789; -- é ws_a_agent", "GRANT SELECT ON TABLE public.ws_a_agents TO ws_b_agent, \"ws_b_agent\", ws_b__ws_abcdefabcd; -- é ws_a_agent"),
            ("ALTER DEFAULT PRIVILEGES FOR ROLE ws_a_migrator IN SCHEMA app GRANT SELECT ON TABLES TO other, ws_a_agent WITH GRANT OPTION;", "ALTER DEFAULT PRIVILEGES FOR ROLE ws_b_migrator IN SCHEMA app GRANT SELECT ON TABLES TO other, ws_b_agent WITH GRANT OPTION;"),
            // A table, a column, a schema and a policy spelled like the role.
            ("GRANT SELECT(ws_a_agent),UPDATE(\"ws_a_agent\") ON TABLE ws_a_agent.ws_a_agent TO ws_a_agent;", "GRANT SELECT(ws_a_agent),UPDATE(\"ws_a_agent\") ON TABLE ws_a_agent.ws_a_agent TO ws_b_agent;"),
            ("REVOKE ALL ON FUNCTION app.f(ws_a_agent text) FROM ws_a_agent;", "REVOKE ALL ON FUNCTION app.f(ws_a_agent text) FROM ws_b_agent;"),
            ("SET SESSION AUTHORIZATION ws_a_agent;\nGRANT SELECT ON TABLE t TO x;\nRESET SESSION AUTHORIZATION;", "SET SESSION AUTHORIZATION ws_b_agent;\nGRANT SELECT ON TABLE t TO x;\nRESET SESSION AUTHORIZATION;"),
            // What a policy compares with is the person's own words.
            (
                "CREATE POLICY ws_a_agent ON public.ws_a_agent FOR SELECT TO PUBLIC, ws_a_agent USING (((note <> 'written by ws_a_agent'::text) AND (ws_a_agent = $q$to ws_a_agent$q$) AND (x IN ( SELECT y FROM ws_a_agent)))) WITH CHECK ((n = E'it\\'s TO ws_a_agent'::text));",
                "CREATE POLICY ws_a_agent ON public.ws_a_agent FOR SELECT TO PUBLIC, ws_b_agent USING (((note <> 'written by ws_a_agent'::text) AND (ws_a_agent = $q$to ws_a_agent$q$) AND (x IN ( SELECT y FROM ws_a_agent)))) WITH CHECK ((n = E'it\\'s TO ws_a_agent'::text));",
            ),
        ] {
            assert_eq!(renamed(sql, &names), want);
        }
        same("GRANT SELECT ON TABLE t TO \"ws_a_agent-v2\", \"a ws_a_agent\", ws_a_agent_2, \"x\"\"ws_a_agent\";");
        same("COMMENT ON POLICY mine ON public.docs IS 'from ws_a_agent to ws_a_agent';");
    }

    #[test]
    fn the_text_is_read_entry_by_entry() {
        let text = "--\n-- PostgreSQL database dump\n--\n\n\\restrict abc\n\nSET lock_timeout = 0;\n\n--\n-- Name: TABLE people; Type: ACL; Schema: public; Owner: -\n--\n\nGRANT SELECT ON TABLE public.people TO x;\n\n\n\
            --\n-- Name: docs mine; Type: POLICY; Schema: public; Owner: -\n--\n\nCREATE POLICY mine ON public.docs;\n\n\n--\n-- PostgreSQL database dump complete\n--\n\n\\unrestrict abc\n\n";
        let e = entries(text);
        assert_eq!(e.len(), 2, "{e:?}");
        assert_eq!(e[0], ("TABLE people, ACL".to_string(), "GRANT SELECT ON TABLE public.people TO x;".to_string()));
        // The same words in a text don't divide an entry, nor does psql's line there.
        let text = "--\n-- Name: POLICY mine ON docs; Type: COMMENT; Schema: public; Owner: -\n--\n\nCOMMENT ON POLICY mine ON public.docs IS 'a\n--\n-- Name: x; Type: ACL; Schema: y; Owner: -\n--\n\\restrict me\nb';\n\n";
        let two = entries(text);
        assert!(two.len() == 1 && two[0].1.ends_with("\\restrict me\nb';"), "{two:?}");
        assert!(e[1].0 == "docs mine, POLICY" && e[1].1.starts_with("CREATE POLICY mine ON public.docs;") && !e[1].1.contains("unrestrict"), "{e:?}");
    }
}

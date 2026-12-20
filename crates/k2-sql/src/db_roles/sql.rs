//! The statements a role step sends, and how one step runs: one superuser
//! session in the database, one transaction, a look at the catalog before
//! and after. Nothing an agent wrote is in here but names that passed
//! [`super::names`].
//!
//! The session, in order:
//!
//! 1. [`QUIET_ALL_SQL`], as statements of its own before anything else: from
//!    here on Postgres writes none of it down, also when a statement fails.
//! 2. The look before, into a temporary table.
//! 3. `BEGIN`; the step in one `DO` block; `COMMIT`. A dry run takes the
//!    look after inside the transaction and ends with `ROLLBACK`.
//! 4. The look after, and what differs.
//!
//! The session names nothing the database's owner could replace: no function,
//! view, operator or type of the database, only built-in ones (the search
//! path holds nothing else, `ops::su_psql`).
//!
//! The `DO` block catches its own error and raises it again as
//! `k2step|<sqlstate>|<message>`: the code comes back through psql, and the
//! words Postgres adds (the failing statement, with a verifier in it) don't.

use super::StepError;
use crate::cluster::Cluster;
use crate::ops::{pg_quote_ident as ident, pg_quote_literal as lit, su_psql};
use super::snapshot::{self, Diff};
use crate::sysops::SystemOps;
use std::collections::BTreeMap;

/// Turns off everything that writes a statement's text down, for this
/// session: [`k2_root_proto::pg_dual::QUIET_SQL`] plus what logs by
/// sampling, prints parse trees or shows the running statement. Superuser
/// only; before `BEGIN`, so it covers an error at `COMMIT` too.
pub const QUIET_ALL_SQL: &str = "SET log_min_error_statement = panic;\n\
     SET log_statement = 'none';\n\
     SET log_min_duration_statement = -1;\n\
     SET log_min_duration_sample = -1;\n\
     SET log_transaction_sample_rate = 0;\n\
     SET debug_print_parse = off;\n\
     SET debug_print_rewritten = off;\n\
     SET debug_print_plan = off;\n\
     SET track_activities = off;\n\
     DO $k2$BEGIN IF pg_catalog.current_setting('pg_stat_statements.track_utility', true) IS NOT NULL THEN \
     PERFORM pg_catalog.set_config('pg_stat_statements.track_utility', 'off', false); END IF; END$k2$;\n";

/// [`QUIET_ALL_SQL`]. A test may take it away to show that without it the
/// verifier is written down.
pub(crate) fn quiet() -> &'static str {
    #[cfg(test)]
    if LOUD.with(std::cell::Cell::get) {
        return "";
    }
    QUIET_ALL_SQL
}

#[cfg(test)]
thread_local! {
    pub(crate) static LOUD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The mark on a role an agent made: K2 knows its own after a crash, and
/// never takes a role of the same name that was there before.
pub fn mark(record_id: &str) -> String {
    format!("k2:dbrole:{record_id}")
}

/// The verifier Postgres keeps for a password, made here: the password
/// itself is never sent.
pub fn verifier(password: &str) -> String {
    postgres_protocol::password::scram_sha_256(password.as_bytes())
}

const PLAIN: &str = "NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS INHERIT";

/// A new role that can't log in. Plain `CREATE ROLE`: a name that is there
/// already fails the step.
pub fn create(role: &str, record_id: &str) -> String {
    format!("CREATE ROLE {r} NOLOGIN {PLAIN};\nCOMMENT ON ROLE {r} IS {m};\n", r = ident(role), m = lit(&mark(record_id)))
}

/// What the role that owns the tables needs: schemas of its own, and
/// `public`, which Postgres 15 and later open to nobody.
pub fn owner_rights(db: &str, role: &str) -> String {
    format!(
        "GRANT CREATE, CONNECT ON DATABASE {d} TO {r};\nGRANT USAGE, CREATE ON SCHEMA public TO {r};\nGRANT EXECUTE ON FUNCTION k2.platform_roles() TO {r};\n",
        d = ident(db),
        r = ident(role)
    )
}

/// The password alone: every attribute stays as it is.
pub fn password(role: &str, verifier: &str) -> String {
    format!("ALTER ROLE {} PASSWORD {};\n", ident(role), lit(verifier))
}

/// Let a role log in to this database. Its password is a statement of its
/// own ([`password`]).
pub fn login_on(db: &str, role: &str, limit: u32) -> String {
    format!("ALTER ROLE {r} LOGIN CONNECTION LIMIT {limit};\nGRANT CONNECT ON DATABASE {d} TO {r};\n", r = ident(role), d = ident(db))
}

pub fn login_off(db: &str, role: &str) -> String {
    format!("ALTER ROLE {r} NOLOGIN PASSWORD NULL;\nREVOKE CONNECT ON DATABASE {d} FROM {r};\n", r = ident(role), d = ident(db))
}

pub fn bypass(role: &str, on: bool) -> String {
    format!("ALTER ROLE {} {};\n", ident(role), if on { "BYPASSRLS" } else { "NOBYPASSRLS" })
}

pub fn set_principal(role: &str, on: bool) -> String {
    let (verb, to) = if on { ("GRANT", "TO") } else { ("REVOKE", "FROM") };
    format!("{verb} EXECUTE ON FUNCTION k2.set_principal(uuid), k2.clear_principal() {to} {};\n", ident(role))
}

/// Every option written out: what a membership gives never depends on the
/// member's own attributes.
pub fn grant(role: &str, member: &str, inherit: bool, set: bool) -> String {
    let yes = |b: bool| if b { "TRUE" } else { "FALSE" };
    format!("GRANT {} TO {} WITH ADMIN FALSE, INHERIT {}, SET {};\n", ident(role), ident(member), yes(inherit), yes(set))
}

/// Take a membership away, whoever gave it: a plain `REVOKE` leaves one that
/// another role granted.
pub fn revoke(role: &str, members: &[String]) -> String {
    format!(
        "FOR k2r IN SELECT g.rolname AS grantor, m.rolname AS member FROM pg_auth_members am JOIN pg_roles r ON r.oid = am.roleid \
         JOIN pg_roles m ON m.oid = am.member JOIN pg_roles g ON g.oid = am.grantor WHERE r.rolname = {r} AND m.rolname = ANY ({m}) LOOP\n\
         EXECUTE format('REVOKE %I FROM %I GRANTED BY %I CASCADE', {r}, k2r.member, k2r.grantor);\nEND LOOP;\n",
        r = lit(role),
        m = names_array(members)
    )
}

/// `member` out of `role`, whoever put it in, when both are there: a script
/// of its own.
pub fn take_out(role: &str, member: &str) -> String {
    format!("DO $k2out$\nDECLARE k2r record;\nBEGIN\n{}END\n$k2out$;\n", revoke(role, &[member.to_string()]))
}

/// The settings behind an agent's words for time limits.
pub const TIMEOUTS: &[(&str, &str)] = &[
    ("statement", "statement_timeout"),
    ("lock", "lock_timeout"),
    ("idle-transaction", "idle_in_transaction_session_timeout"),
    ("idle", "idle_session_timeout"),
    ("transaction", "transaction_timeout"),
];

pub fn timeout_setting(word: &str) -> Option<&'static str> {
    TIMEOUTS.iter().find(|(w, _)| *w == word).map(|(_, s)| *s)
}

/// `30s`, `500ms`, `5min`, `1h`: a whole number above 0 and a unit, at most
/// what Postgres takes (a little under 25 days).
pub fn timeout_value(v: &str) -> Option<String> {
    let at = v.find(|c: char| !c.is_ascii_digit())?;
    let (n, unit) = v.split_at(at);
    let per: u64 = match unit {
        "ms" => 1,
        "s" => 1_000,
        "min" => 60_000,
        "h" => 3_600_000,
        _ => return None,
    };
    let n: u64 = n.parse().ok()?;
    (n > 0 && n.checked_mul(per)? <= i32::MAX as u64).then(|| format!("{n}{unit}"))
}

/// For this database only, never for the role as a whole. `None` takes one
/// away.
pub fn timeout(db: &str, role: &str, word: &str, value: Option<&str>) -> Option<String> {
    let s = timeout_setting(word)?;
    let head = format!("ALTER ROLE {} IN DATABASE {}", ident(role), ident(db));
    Some(match value {
        Some(v) => format!("{head} SET {s} = {};\n", lit(v)),
        None => format!("{head} RESET {s};\n"),
    })
}

pub fn names_array(names: &[String]) -> String {
    format!("ARRAY[{}]::text[]", names.iter().map(|n| lit(n)).collect::<Vec<_>>().join(", "))
}

/// A step changes only roles K2 made: each of `roles` (its real name and its
/// record's id) must be there with its mark, checked in the block that then
/// changes it. A name alone may be another database's role on this cluster,
/// or one a person made.
pub fn mark_guard<'a>(roles: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    roles
        .map(|(role, id)| {
            format!(
                "IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = {r}) THEN RAISE EXCEPTION 'k2:role_missing|%', {r}; END IF;\n\
                 IF NOT EXISTS (SELECT 1 {it}) THEN RAISE EXCEPTION 'k2:not_the_same|%', {r}; END IF;\n",
                r = lit(role),
                it = marked(role, &mark(id))
            )
        })
        .collect()
}

/// The databases role `who` (a SQL expression of its oid) may enter besides
/// `db`, `postgres` and the templates, by itself or through any membership,
/// also one it would have to `SET ROLE` for. One that takes no connections
/// now counts too: it may be opened again.
fn reached_count(who: &str, db: &str) -> String {
    format!(
        "(SELECT count(*) FROM pg_database d WHERE d.datname NOT IN ('postgres', 'template0', 'template1', {}) \
         AND EXISTS (SELECT 1 FROM pg_roles m WHERE pg_has_role({who}, m.oid, 'MEMBER') AND has_database_privilege(m.oid, d.oid, 'CONNECT')))",
        lit(db)
    )
}

/// A role and the mark it must carry to be one of ours: a name alone may be
/// another database's by now.
pub type MarkedName = (String, Option<String>);

/// The real names of `roles`, each with its mark (a role K2 didn't make has
/// none to check).
pub fn marked_names(roles: &[super::record::Role]) -> Vec<MarkedName> {
    roles.iter().map(|r| (r.pg_role.clone(), (r.origin == "made").then(|| mark(&r.id)))).collect()
}

/// Is the row `x` of `pg_roles` one of `roles`?
pub(super) fn is_ours(x: &str, roles: &[MarkedName]) -> String {
    let one = |(name, mark): &MarkedName| match mark {
        // A role with no comment has none of ours: never NULL here.
        Some(m) => format!("({x}.rolname = {} AND coalesce(shobj_description({x}.oid, 'pg_authid'), '') = {})", lit(name), lit(m)),
        None => format!("{x}.rolname = {}", lit(name)),
    };
    format!("({})", std::iter::once("false".to_string()).chain(roles.iter().map(one)).collect::<Vec<_>>().join(" OR "))
}

/// May whoever is in `g` do more than this database gives? A superuser, or
/// one that makes roles or databases or replicates, whoever made it so.
const REACHES: &str = "(g.rolsuper OR g.rolcreaterole OR g.rolcreatedb OR g.rolreplication)";

/// Ends every step that lets anyone in, joins roles or gives a bypass. Of
/// the database's roles (`roles`), each that skips row security: has no
/// member; is in nothing, however far up, but roles of this database that
/// can't log in and don't skip it themselves (`groups`); and can't reach
/// another database. All of them, not only the step's own: a change to one
/// role can open a way for another.
pub fn alone_guard(db: &str, roles: &[MarkedName], groups: &[MarkedName]) -> String {
    format!(
        "FOR k2r IN SELECT b.oid, b.rolname FROM pg_roles b WHERE b.rolbypassrls AND {ours} ORDER BY b.rolname LOOP\n\
         IF EXISTS (SELECT 1 FROM pg_auth_members am WHERE am.roleid = k2r.oid) OR EXISTS (SELECT 1 FROM pg_roles g WHERE g.oid <> k2r.oid \
         AND pg_has_role(k2r.oid, g.oid, 'MEMBER') AND (g.rolcanlogin OR g.rolbypassrls OR {REACHES} OR NOT {groups})) THEN RAISE EXCEPTION 'k2:bypass_alone|%', k2r.rolname; END IF;\n\
         IF {n} > 0 THEN RAISE EXCEPTION 'k2:cluster_open|%|%', k2r.rolname, {n}; END IF;\nEND LOOP;\n",
        ours = is_ours("b", roles),
        groups = is_ours("g", groups),
        n = reached_count("k2r.oid", db)
    )
}

/// Before anyone joins `role`: all it is, and is in itself, however far up
/// and with whatever options, is this database's own groups (`groups`).
/// Anything else, one of Postgres's own roles, another database's, or one
/// that reaches past the database, would go to the new member too.
pub fn group_guard(role: &str, groups: &[MarkedName]) -> String {
    format!(
        "FOR k2r IN SELECT g.rolname FROM pg_roles r JOIN pg_roles g ON pg_has_role(r.oid, g.oid, 'MEMBER') \
         WHERE r.rolname = {} AND ({REACHES} OR (g.oid <> r.oid AND NOT {})) ORDER BY g.rolname LIMIT 1 LOOP\nRAISE EXCEPTION 'k2:reaches_out|%', k2r.rolname;\nEND LOOP;\n",
        lit(role),
        is_ours("g", groups)
    )
}

/// The count of [`alone_guard`], as a query: `k2reach|<role>|<n>` lines.
pub fn reach_query(db: &str, roles: &[MarkedName]) -> String {
    format!(
        "SELECT 'k2reach|' || r.rolname || '|' || {} FROM pg_roles r WHERE r.rolbypassrls AND {} ORDER BY r.rolname;\n",
        reached_count("r.oid", db),
        is_ours("r", roles)
    )
}

/// What a role owns, anywhere on the cluster, but for its own default
/// rights (they go with it).
fn owned(role: &str) -> String {
    format!(
        "FROM pg_shdepend s WHERE s.refclassid = 'pg_authid'::regclass AND s.refobjid = (SELECT oid FROM pg_roles WHERE rolname = {}) \
         AND s.deptype = 'o' AND s.classid <> 'pg_default_acl'::regclass",
        lit(role)
    )
}

/// The policies that name this role and nobody else.
fn own_policies(role: &str) -> String {
    format!("FROM pg_policy p WHERE p.polroles = ARRAY[(SELECT oid FROM pg_roles WHERE rolname = {})]::oid[]", lit(role))
}

/// What stands in the way of dropping a role: `k2owned|<what>` (the first
/// 20, the rest counted in `k2ownedmore|<n>`), `k2policy|<table>.<name>`.
/// Names only from this database.
pub fn drop_look(role: &str) -> String {
    format!(
        "SELECT 'k2owned|' || x FROM (SELECT CASE WHEN s.dbid = (SELECT oid FROM pg_database WHERE datname = current_database()) \
         THEN pg_describe_object(s.classid, s.objid, 0) ELSE 'something outside this database' END AS x {o} ORDER BY 1 LIMIT 20) y;\n\
         SELECT 'k2ownedmore|' || greatest(count(*) - 20, 0) {o};\n\
         SELECT 'k2policy|' || p.polrelid::regclass::text || '.' || p.polname {p} ORDER BY 1;\n",
        o = owned(role),
        p = own_policies(role)
    )
}

/// Drop the role and everything it may do. It still owns something, or a
/// policy would go and the caller didn't say so: nothing happens.
pub fn drop(role: &str, drop_policies: bool) -> String {
    let policies = if drop_policies {
        String::new()
    } else {
        format!("IF EXISTS (SELECT 1 {}) THEN RAISE EXCEPTION 'k2:role_in_policy'; END IF;\n", own_policies(role))
    };
    format!(
        "IF EXISTS (SELECT 1 {}) THEN RAISE EXCEPTION 'k2:role_owns_things'; END IF;\n{policies}DROP OWNED BY {r};\nDROP ROLE {r};\n",
        owned(role),
        r = ident(role)
    )
}

/// The role with exactly this mark: a name alone may be another database's
/// on another cluster, or one made by hand.
fn marked(role: &str, mark: &str) -> String {
    format!("FROM pg_roles r WHERE r.rolname = {} AND shobj_description(r.oid, 'pg_authid') = {}", lit(role), lit(mark))
}

/// After `k2 db drop`: a role of the database that is gone, wherever it is.
/// One that something else still needs stays: `k2kept|<role>`.
pub fn drop_after_database(role: &str, mark: &str) -> String {
    let it = marked(role, mark);
    format!(
        "DO $k2$BEGIN IF EXISTS (SELECT 1 {it}) THEN DROP ROLE {}; END IF; EXCEPTION WHEN dependent_objects_still_exist THEN NULL; END$k2$;\n\
         SELECT 'k2kept|' || r.rolname {it};\n",
        ident(role)
    )
}

/// After a move made the role anew there, without its mark.
pub fn mark_again(role: &str, record_id: &str) -> String {
    format!(
        "DO $k2$BEGIN IF EXISTS (SELECT 1 FROM pg_roles r WHERE r.rolname = {} AND shobj_description(r.oid, 'pg_authid') IS NULL) THEN COMMENT ON ROLE {} IS {}; END IF; END$k2$;\n",
        lit(role),
        ident(role),
        lit(&mark(record_id))
    )
}

/// What the catalog says about each of these roles that is there, as one
/// JSON line after `k2role|`.
pub fn role_query(roles: &[String]) -> String {
    format!(
        "SELECT 'k2role|' || json_build_object(\
         'name', r.rolname, 'comment', shobj_description(r.oid, 'pg_authid'), 'login', r.rolcanlogin, 'bypassRls', r.rolbypassrls, 'limit', r.rolconnlimit, \
         'connect', has_database_privilege(r.oid, current_database(), 'CONNECT'), \
         'setPrincipal', EXISTS (SELECT 1 FROM pg_proc p, aclexplode(p.proacl) a WHERE p.oid = to_regprocedure('k2.set_principal(uuid)') AND a.privilege_type = 'EXECUTE' AND a.grantee = r.oid), \
         'settings', (SELECT coalesce(json_agg(c ORDER BY c), '[]'::json) FROM pg_db_role_setting s, unnest(s.setconfig) c WHERE s.setrole = r.oid \
         AND s.setdatabase = (SELECT oid FROM pg_database WHERE datname = current_database())), \
         'memberOf', (SELECT coalesce(json_agg(json_build_object('role', g.rolname, 'inherit', am.inherit_option, 'set', am.set_option) ORDER BY g.rolname), '[]'::json) \
         FROM pg_auth_members am JOIN pg_roles g ON g.oid = am.roleid WHERE am.member = r.oid), \
         'members', (SELECT coalesce(json_agg(json_build_object('role', m.rolname, 'inherit', am.inherit_option, 'set', am.set_option) ORDER BY m.rolname), '[]'::json) \
         FROM pg_auth_members am JOIN pg_roles m ON m.oid = am.member WHERE am.roleid = r.oid)\
         )::text FROM pg_roles r WHERE r.rolname = ANY ({});\n",
        names_array(roles)
    )
}

/// `k2stray|<role>|<can log in>` for each role that may enter this database
/// by a right of its own, or holds one in it, and isn't in `known`, nor a
/// superuser or one of Postgres's own.
pub fn stray_query(known: &[String]) -> String {
    format!(
        "SELECT 'k2stray|' || r.rolname || '|' || r.rolcanlogin FROM pg_roles r WHERE NOT r.rolsuper AND left(r.rolname, 3) <> 'pg_' AND r.rolname <> ALL ({}) \
         AND EXISTS (SELECT 1 FROM pg_shdepend s WHERE s.refclassid = 'pg_authid'::regclass AND s.refobjid = r.oid \
         AND (s.dbid = (SELECT oid FROM pg_database WHERE datname = current_database()) \
         OR (s.dbid = 0 AND s.classid = 'pg_database'::regclass AND s.objid = (SELECT oid FROM pg_database WHERE datname = current_database())))) \
         ORDER BY r.rolname;\n",
        names_array(known)
    )
}

// ── one step ─────────────────────────────────────────────────────────

/// Why a step didn't happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fail {
    /// One of K2's own checks said no: its code and what came with it.
    Said(String, Vec<String>),
    /// Postgres refused a statement: its code and words. Nothing changed.
    Postgres { sqlstate: String, message: String },
    /// No answer K2 understands: the step may or may not have happened.
    Unknown(String),
}

/// A line that could hold a password or its verifier never leaves here.
pub fn scrub(text: &str) -> String {
    text.lines()
        .map(|l| {
            let low = l.to_ascii_lowercase();
            if low.contains("scram-sha-256$") || low.contains("password '") {
                "[line with a password left out]"
            } else {
                l
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Read psql's failure: the `k2step|` line the `DO` block raised.
pub fn read_failure(e: &str) -> Fail {
    let Some(at) = e.find("k2step|") else { return Fail::Unknown(scrub(e)) };
    let line = e[at + "k2step|".len()..].lines().next().unwrap_or("");
    let Some((state, message)) = line.split_once('|') else { return Fail::Unknown(scrub(e)) };
    if let Some(own) = message.strip_prefix("k2:") {
        let mut p = own.split('|').map(|s| s.trim().to_string());
        return Fail::Said(p.next().unwrap_or_default(), p.collect());
    }
    Fail::Postgres { sqlstate: state.to_string(), message: scrub(message) }
}

/// One step's whole session. `scope`: the real names of the database's
/// roles, with the one this step makes or drops. `end_sessions`: a role
/// whose open sessions end once the step is committed.
pub fn script(scope: &[String], body: &str, dry_run: bool, end_sessions: Option<&str>) -> String {
    let before = snapshot::take_sql("k2_before", scope);
    let after = snapshot::take_sql("k2_after", scope);
    let compare = snapshot::compare_sql("k2_before", "k2_after");
    let (gone, end) = match end_sessions {
        Some(r) if !dry_run => (
            format!("CREATE TEMP TABLE k2_gone AS SELECT oid FROM pg_roles WHERE rolname = {};\n", lit(r)),
            "SELECT count(pg_terminate_backend(a.pid)) FROM pg_stat_activity a JOIN pg_temp.k2_gone g ON g.oid = a.usesysid;\n".to_string(),
        ),
        _ => (String::new(), String::new()),
    };
    // A tag of its own each time: the body holds names of the database's
    // tables, and Postgres looks for the tag inside quoted names too.
    let tag = format!("k2step_{}", uuid::Uuid::new_v4().simple());
    let step = format!(
        "DO ${tag}$\nDECLARE k2r record; k2was text[];\nBEGIN\n{body}EXCEPTION WHEN OTHERS THEN RAISE EXCEPTION 'k2step|%|%', SQLSTATE, SQLERRM;\nEND\n${tag}$;\n"
    );
    let q = quiet();
    if dry_run {
        format!("{q}{before}BEGIN;\n{step}{after}{compare}ROLLBACK;\n")
    } else {
        format!("{q}{before}{gone}BEGIN;\n{step}COMMIT;\n{end}{after}{compare}")
    }
}

/// Run one step on the database's cluster.
pub fn run(ops: &dyn SystemOps, cl: &Cluster, db: &str, scope: &[String], body: &str, dry_run: bool, end_sessions: Option<&str>) -> Result<Diff, Fail> {
    check_own_sql(body, true).map_err(|e| Fail::Unknown(e.hint))?;
    let sql = script(scope, body, dry_run, end_sessions);
    match su_psql(ops, cl, db, &["-v", "ON_ERROR_STOP=1", "-tA"], Some(sql.as_bytes())) {
        Ok(out) => snapshot::read(&out).ok_or_else(|| Fail::Unknown("the step's answer was cut short".into())),
        Err(e) => Err(read_failure(e.hint())),
    }
}

/// Read-only SQL as the superuser in the database: its lines.
pub fn ask(ops: &dyn SystemOps, cl: &Cluster, db: &str, sql: &str) -> Result<Vec<String>, StepError> {
    let out = su_psql(ops, cl, db, &["-v", "ON_ERROR_STOP=1", "-tA"], Some(format!("SET default_transaction_read_only = on;\n{sql}").as_bytes()))
        .map_err(|e| StepError::failed("postgres", format!("Postgres didn't answer about {db}'s roles: {}", scrub(e.hint()))))?;
    Ok(out.lines().map(str::to_string).collect())
}

/// The lines after a tag, split at `|`.
pub fn tagged(lines: &[String], tag: &str) -> Vec<Vec<String>> {
    let head = format!("{tag}|");
    lines.iter().filter_map(|l| l.strip_prefix(&head)).map(|r| r.split('|').map(str::to_string).collect()).collect()
}

// ── K2's check on its own role SQL ───────────────────────────────────

/// The bare words of `sql`: quoted names, literals and comments left out,
/// so a role called `app_bypassrls` is no attribute. A dollar quote's body
/// is read: it is where the statements are.
fn words(sql: &str) -> BTreeMap<String, usize> {
    let b = sql.as_bytes();
    let mut out = BTreeMap::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            q @ (b'"' | b'\'') => {
                i += 1;
                while i < b.len() {
                    if b[i] == q {
                        if b.get(i + 1) == Some(&q) {
                            i += 2;
                            continue;
                        }
                        break;
                    }
                    i += 1;
                }
                i += 1;
            }
            b'-' if b.get(i + 1) == Some(&b'-') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            c if c.is_ascii_alphanumeric() || c == b'_' => {
                let s = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                *out.entry(sql[s..i].to_ascii_uppercase()).or_insert(0) += 1;
            }
            _ => i += 1,
        }
    }
    out
}

/// No role SQL of K2's gives an attribute that reaches past a database.
/// `bypass_ok`: the one step that may give BYPASSRLS.
pub fn check_own_sql(sql: &str, bypass_ok: bool) -> Result<(), StepError> {
    let w = words(sql);
    for bad in ["SUPERUSER", "CREATEDB", "CREATEROLE", "REPLICATION", "BYPASSRLS"] {
        if w.contains_key(bad) && !(bypass_ok && bad == "BYPASSRLS") {
            return Err(StepError::failed("internal", format!("internal: {} leaked into role SQL", bad.to_ascii_lowercase())));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_check_reads_words_not_letters() {
        for ok in [
            create("app_bypassrls", "id"),
            create("app_superuser", "id"),
            "CREATE ROLE \"x\" NOSUPERUSER NOBYPASSRLS; COMMENT ON ROLE \"x\" IS 'SUPERUSER';".into(),
            "ALTER ROLE \"a\"\"SUPERUSER\" NOLOGIN; -- SUPERUSER".into(),
        ] {
            assert!(check_own_sql(&ok, false).is_ok(), "{ok}");
        }
        // A NO… form elsewhere in the text doesn't cover for the real one.
        for bad in [
            "CREATE ROLE x NOSUPERUSER; ALTER ROLE x SUPERUSER;",
            "ALTER ROLE \"x\" createrole;",
            "ALTER ROLE x REPLICATION",
            "ALTER ROLE x CREATEDB NOCREATEDB",
            "DO $$BEGIN ALTER ROLE x SUPERUSER; END$$;",
        ] {
            assert!(check_own_sql(bad, true).is_err(), "{bad}");
        }
        let b = bypass("jobs__loader", true);
        assert!(check_own_sql(&b, true).is_ok() && check_own_sql(&b, false).is_err());
        assert!(check_own_sql(&bypass("jobs__loader", false), false).is_ok());
    }

    #[test]
    fn a_password_is_a_statement_of_its_own() {
        let v = verifier("pw");
        assert!(v.starts_with("SCRAM-SHA-256$4096:"), "{v}");
        assert_eq!(password("jobs__loader", "SCRAM-SHA-256$x"), "ALTER ROLE \"jobs__loader\" PASSWORD 'SCRAM-SHA-256$x';\n");
        assert!(!login_on("jobs", "jobs__loader", 10).contains("PASSWORD"));
    }

    #[test]
    fn a_membership_says_every_option() {
        assert_eq!(grant("a", "b", true, true), "GRANT \"a\" TO \"b\" WITH ADMIN FALSE, INHERIT TRUE, SET TRUE;\n");
        assert_eq!(grant("a", "b", false, true), "GRANT \"a\" TO \"b\" WITH ADMIN FALSE, INHERIT FALSE, SET TRUE;\n");
    }

    #[test]
    fn time_limits() {
        for (v, want) in [("30s", Some("30s")), ("500ms", Some("500ms")), ("5min", Some("5min")), ("1h", Some("1h")), ("007s", Some("7s"))] {
            assert_eq!(timeout_value(v).as_deref(), want, "{v}");
        }
        for v in ["", "30", "s", "0s", "-1s", "1.5s", "30 s", "30s;", "1d", "99999999999999999999s", "2147484s", "30S"] {
            assert_eq!(timeout_value(v), None, "{v}");
        }
        assert_eq!(
            timeout("jobs", "jobs__loader", "idle-transaction", Some("5s")).as_deref(),
            Some("ALTER ROLE \"jobs__loader\" IN DATABASE \"jobs\" SET idle_in_transaction_session_timeout = '5s';\n")
        );
        assert_eq!(timeout("jobs", "r", "lock", None).as_deref(), Some("ALTER ROLE \"r\" IN DATABASE \"jobs\" RESET lock_timeout;\n"));
        assert_eq!(timeout("jobs", "r", "work_mem", Some("5s")), None);
    }

    #[test]
    fn a_failure_is_read_and_carries_no_verifier() {
        assert_eq!(
            read_failure("psql exit 3: ERROR:  k2step|42710|role \"x\" already exists\nCONTEXT:  PL/pgSQL function inline_code_block line 9 at RAISE"),
            Fail::Postgres { sqlstate: "42710".into(), message: "role \"x\" already exists".into() }
        );
        assert_eq!(read_failure("ERROR:  k2step|P0001|k2:cluster_open|jobs__loader|2\n"), Fail::Said("cluster_open".into(), vec!["jobs__loader".into(), "2".into()]));
        let Fail::Unknown(t) = read_failure("could not connect\nLINE 1: ALTER ROLE x PASSWORD 'SCRAM-SHA-256$4096:aa$bb:cc'") else { panic!("unknown") };
        assert!(t.contains("could not connect") && !t.contains("bb:cc"), "{t}");
    }

    #[test]
    fn a_session_goes_quiet_before_anything_else_and_a_dry_run_ends_in_rollback() {
        let s = script(&["jobs__x".into()], "SELECT 1;\n", false, Some("jobs__x"));
        assert!(s.starts_with(QUIET_ALL_SQL), "{s}");
        let at = |x: &str| s.find(x).unwrap_or_else(|| panic!("{x}"));
        assert!(at("k2_before") < at("BEGIN;\nDO $k2step_") && at("COMMIT;") < at("pg_terminate_backend") && at("COMMIT;") < at("TEMP TABLE k2_after"));
        let tag = |s: &str| s.split("DO $k2step_").nth(1).and_then(|r| r.split('$').next()).map(str::to_string).expect("a tag");
        let again = script(&["jobs__x".into()], "SELECT 1;\n", false, None);
        assert!(tag(&s).len() == 32 && tag(&s) != tag(&again), "the tag is new each time");
        let d = script(&["jobs__x".into()], "SELECT 1;\n", true, Some("jobs__x"));
        assert!(d.ends_with("ROLLBACK;\n") && !d.contains("COMMIT;") && !d.contains("pg_terminate_backend"), "{d}");
        assert!(crate::ops::one_query::refuse_su_input(Some(s.as_bytes())).is_ok(), "no psql command in it");
    }
}

//! What a role may do with the tables: `role add|set … --read all|<tables>
//! --write all|<tables> --no-access all|<tables>`. K2 looks at the tables
//! there are, works out which rights are missing or too many, and sends
//! ordinary `GRANT` and `REVOKE` statements, whoever owns each table. The
//! answer prints them: the same SQL is what an agent writes in a migration.
//!
//! Nothing about rights is kept in K2's record. They are the database's own
//! content: a dump holds them, and a model's own SQL may change them.

use super::record::Role;
use super::{names, sql, StepError};
use crate::cluster::Cluster;
use crate::ops::{pg_quote_ident as ident, pg_quote_literal as lit};
use crate::sysops::SystemOps;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// The tables one flag names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Which {
    #[default]
    Nothing,
    All,
    Named(Vec<String>),
}

/// The three flags.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Want {
    pub read: Which,
    pub write: Which,
    pub none: Which,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    None,
    Read,
    Write,
}

impl Level {
    fn on_tables(self) -> &'static [&'static str] {
        match self {
            Level::None => &[],
            Level::Read => &["SELECT"],
            Level::Write => &["SELECT", "INSERT", "UPDATE", "DELETE"],
        }
    }
    fn on_sequences(self) -> &'static [&'static str] {
        match self {
            Level::Write => &["USAGE", "SELECT", "UPDATE"],
            _ => &[],
        }
    }
}

fn which(flag: &str, given: &str) -> Result<Which, StepError> {
    if given.is_empty() {
        return Ok(Which::Nothing);
    }
    let names: Vec<String> = given.split(',').map(|n| n.trim().to_string()).collect();
    if names.iter().any(String::is_empty) {
        return Err(StepError::usage("usage", format!("{flag} takes all, or tables with commas between them: {flag} orders,order_lines.")));
    }
    if names == ["all"] {
        return Ok(Which::All);
    }
    if names.iter().any(|n| n == "all") {
        return Err(StepError::usage("usage", format!("{flag} takes all or names of tables, not both.")));
    }
    Ok(Which::Named(names))
}

impl Want {
    /// From the flags' text: `all`, or names with commas.
    pub fn of(read: &str, write: &str, none: &str) -> Result<Want, StepError> {
        let w = Want { read: which("--read", read)?, write: which("--write", write)?, none: which("--no-access", none)? };
        if w.read == Which::All && w.write == Which::All {
            return Err(StepError::usage("usage", "--write all includes reading. Give one of the two."));
        }
        if w.none == Which::All && (w.read == Which::All || w.write == Which::All) {
            return Err(StepError::usage("usage", "--no-access all and all tables contradict each other. With names it means: only these."));
        }
        Ok(w)
    }

    pub fn empty(&self) -> bool {
        *self == Want::default()
    }

    /// For the step's record.
    pub fn json(&self) -> Value {
        let one = |w: &Which| match w {
            Which::Nothing => Value::Null,
            Which::All => json!(["all"]),
            Which::Named(n) => json!(n),
        };
        json!({ "read": one(&self.read), "write": one(&self.write), "noAccess": one(&self.none) })
    }

    pub fn from_json(v: &Value) -> Want {
        let one = |k: &str| match v[k].as_array() {
            None => Which::Nothing,
            Some(a) => {
                let n: Vec<String> = a.iter().filter_map(Value::as_str).map(str::to_string).collect();
                if n == ["all"] {
                    Which::All
                } else {
                    Which::Named(n)
                }
            }
        };
        Want { read: one("read"), write: one("write"), none: one("noAccess") }
    }
}

// ── a look at the tables ─────────────────────────────────────────────

/// Schemas and tables that are nobody's to give: K2's, Postgres's, the
/// Supabase layer's.
fn user_sql() -> String {
    format!(
        "left(n.nspname, 3) <> 'pg_' AND n.nspname NOT IN ('k2', 'information_schema') \
         AND NOT (n.nspname = 'auth' AND obj_description(n.oid, 'pg_namespace') IN {})",
        k2_root_proto::k2_auth::auth_schema_marks_sql()
    )
}
const OWN_TABLE: &str = "NOT (n.nspname = 'public' AND c.relname LIKE '\\_k2\\_%')";

#[derive(Debug, Clone, Default, serde::Deserialize)]
struct Table {
    oid: i64,
    schema: String,
    name: String,
    owner: String,
    /// A superuser's: an extension's table, or one made by hand.
    superuser: bool,
    /// What the role has by name, sorted; a right on single columns counts
    /// as `columns`.
    has: Vec<String>,
    /// Row security counts here, and a policy names the role (or everyone).
    rules: bool,
    ruled_in: bool,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
struct Sequence {
    schema: String,
    name: String,
    owner: String,
    superuser: bool,
    /// The table whose column it counts for.
    of: Option<i64>,
    has: Vec<String>,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
struct Schema {
    name: String,
    owner: String,
    superuser: bool,
    usage: bool,
}

/// A right `maker` gives on what it makes later; `schema`: there only.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
struct Later {
    maker: String,
    schema: Option<String>,
    /// TABLES | SEQUENCES | SCHEMAS | FUNCTIONS | TYPES
    kind: String,
    has: Vec<String>,
}

#[derive(Debug, Clone, Default)]
struct Look {
    tables: Vec<Table>,
    sequences: Vec<Sequence>,
    schemas: Vec<Schema>,
    later: Vec<Later>,
}

/// Among a role's rights on a table: it may give one of them to others.
const PASSES_ON: &str = "passes on";

/// The kind of a default right, in the words of `ALTER DEFAULT PRIVILEGES`.
const KIND: &str = "CASE d.defaclobjtype WHEN 'r' THEN 'TABLES' WHEN 'S' THEN 'SEQUENCES' WHEN 'n' THEN 'SCHEMAS' WHEN 'f' THEN 'FUNCTIONS' ELSE 'TYPES' END";

/// Everything above for `role` (which may not be there yet), as lines.
fn look_sql(role: &str) -> String {
    let (r, user) = (lit(role), user_sql());
    // A right it may pass on counts as one more.
    let has = |acl: &str| {
        format!(
            "ARRAY(SELECT DISTINCT x FROM aclexplode({acl}) a JOIN pg_roles g ON g.oid = a.grantee CROSS JOIN LATERAL unnest(CASE WHEN a.is_grantable THEN ARRAY[a.privilege_type::text, '{PASSES_ON}'] ELSE ARRAY[a.privilege_type::text] END) x \
             WHERE g.rolname = {r} ORDER BY 1)"
        )
    };
    format!(
        "SELECT 'k2table|' || json_build_object('oid', c.oid::bigint, 'schema', n.nspname, 'name', c.relname, 'owner', o.rolname, 'superuser', o.rolsuper, \
           'has', {on_table} || CASE WHEN EXISTS (SELECT 1 FROM pg_attribute t, aclexplode(t.attacl) a JOIN pg_roles g ON g.oid = a.grantee WHERE t.attrelid = c.oid AND g.rolname = {r}) THEN ARRAY['columns'] ELSE '{{}}'::text[] END, \
           'rules', c.relrowsecurity, \
           'ruled_in', EXISTS (SELECT 1 FROM pg_policy p, unnest(p.polroles) w WHERE p.polrelid = c.oid AND p.polpermissive AND p.polcmd IN ('r', '*') \
             AND (w = 0 OR (to_regrole(quote_ident({r})) IS NOT NULL AND pg_has_role(to_regrole(quote_ident({r})), w, 'USAGE')))))::text \
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace JOIN pg_roles o ON o.oid = c.relowner \
         WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f') AND {user} AND {OWN_TABLE} ORDER BY n.nspname, c.relname;\n\
         SELECT 'k2sequence|' || json_build_object('schema', n.nspname, 'name', c.relname, 'owner', o.rolname, 'superuser', o.rolsuper, 'has', {on_table}, \
           'of', (SELECT d.refobjid::bigint FROM pg_depend d WHERE d.classid = 'pg_class'::regclass AND d.objid = c.oid AND d.refclassid = 'pg_class'::regclass AND d.deptype IN ('a', 'i') LIMIT 1))::text \
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace JOIN pg_roles o ON o.oid = c.relowner \
         WHERE c.relkind = 'S' AND {user} AND {OWN_TABLE} ORDER BY n.nspname, c.relname;\n\
         SELECT 'k2schema|' || json_build_object('name', n.nspname, 'owner', o.rolname, 'superuser', o.rolsuper, 'usage', 'USAGE' = ANY ({on_schema}))::text \
         FROM pg_namespace n JOIN pg_roles o ON o.oid = n.nspowner WHERE {user} ORDER BY n.nspname;\n\
         SELECT 'k2later|' || json_build_object('maker', pg_get_userbyid(d.defaclrole), 'schema', n.nspname, 'kind', {KIND}, 'has', array_agg(a.privilege_type::text ORDER BY a.privilege_type))::text \
         FROM pg_default_acl d LEFT JOIN pg_namespace n ON n.oid = d.defaclnamespace CROSS JOIN LATERAL aclexplode(d.defaclacl) a JOIN pg_roles g ON g.oid = a.grantee \
         WHERE g.rolname = {r} GROUP BY d.defaclrole, n.nspname, d.defaclobjtype;\n",
        on_table = has("c.relacl"),
        on_schema = has("n.nspacl"),
    )
}

fn read_look(lines: &[String]) -> Result<Look, StepError> {
    fn all<T: serde::de::DeserializeOwned>(lines: &[String], tag: &str) -> Result<Vec<T>, StepError> {
        lines
            .iter()
            .filter_map(|l| l.strip_prefix(tag))
            .map(|j| serde_json::from_str(j).map_err(|e| StepError::failed("postgres", format!("Postgres's answer about the tables can't be read: {e}"))))
            .collect()
    }
    Ok(Look { tables: all(lines, "k2table|")?, sequences: all(lines, "k2sequence|")?, schemas: all(lines, "k2schema|")?, later: all(lines, "k2later|")? })
}

// ── what to send ─────────────────────────────────────────────────────

/// The statements of a step, and what its answer says about them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// Each ends in `;`.
    pub sql: Vec<String>,
    pub lines: Vec<String>,
    /// Owners other than the migrator whose tables it touches.
    others: Vec<String>,
    /// The role that gets or loses rights on tables ([`Plan::body`]).
    on_tables: Option<String>,
    /// Other roles it changes.
    pub also: Vec<String>,
}

/// What `role` may do with tables and sequences that aren't this
/// workspace's to give, as `<oid> <right>`.
fn not_ours(role: &str) -> String {
    format!(
        "SELECT c.oid::text || ' ' || a.privilege_type FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace JOIN pg_roles o ON o.oid = c.relowner \
         CROSS JOIN LATERAL aclexplode(c.relacl) a JOIN pg_roles g ON g.oid = a.grantee WHERE g.rolname = {} AND (o.rolsuper OR NOT ({} AND {OWN_TABLE}))",
        lit(role),
        user_sql()
    )
}

/// Who makes tables in the database: the migrator, and its owner role.
#[derive(Clone, Copy)]
pub struct Makers<'a> {
    pub migrator: &'a str,
    pub owner: Option<&'a str>,
}

/// `orders` (in `public`), `app.orders`: the table it means. Any other name
/// is refused, with what it may have meant: a `--no-access` that silently
/// matched nothing would leave a table readable.
fn find<'a>(look: &'a Look, given: &str, db: &str) -> Result<&'a Table, StepError> {
    let (schema, name) = given.split_once('.').unwrap_or(("public", given));
    let same = |have: &str, want: &str| have == want || have == want.to_lowercase();
    let Some(t) = look.tables.iter().find(|t| same(&t.name, name) && same(&t.schema, schema)) else {
        let near = near(look, schema, name);
        let hint = if near.is_empty() {
            format!("{given}: {db} has no such table. A table has to be there before a role gets rights on it, or loses them. Nothing was changed.")
        } else {
            let are = if near.len() == 1 { "exists" } else { "exist" };
            format!("{given}: not in {schema}; {} {are}. Nothing was changed.", near.join(", "))
        };
        return Err(StepError::failed("table_not_found", hint).with(json!({ "table": given, "near": near })));
    };
    if t.superuser {
        return Err(StepError::refused("table_not_yours", format!("{}.{} belongs to Postgres's superuser (an extension's table, say), so its rights aren't this workspace's to give.", t.schema, t.name)));
    }
    Ok(t)
}

/// At most three tables `schema.name` may have meant: the same name in
/// another schema first, then names that are nearly it.
fn near(look: &Look, schema: &str, name: &str) -> Vec<String> {
    let want = name.to_lowercase();
    let mut v: Vec<(usize, String)> = look
        .tables
        .iter()
        .filter(|t| !t.superuser)
        .filter_map(|t| {
            let have = t.name.to_lowercase();
            let far = if have == want { 0 } else { edits(&have, &want) + usize::from(t.schema != schema) };
            let close = far == 0 || far <= 1 + want.chars().count() / 4 || (want.chars().count() > 3 && (have.contains(&want) || want.contains(&have)));
            close.then(|| (far, format!("{}.{}", t.schema, t.name)))
        })
        .collect();
    v.sort();
    v.into_iter().take(3).map(|(_, n)| n).collect()
}

/// How many letters apart two names are (Levenshtein).
fn edits(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut left = i + 1;
        let mut up_left = std::mem::replace(&mut row[0], left);
        for (j, y) in b.iter().enumerate() {
            left = (up_left + usize::from(x != *y)).min(left + 1).min(row[j + 1] + 1);
            up_left = std::mem::replace(&mut row[j + 1], left);
        }
    }
    row[b.len()]
}

fn sorted(v: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = v.iter().map(|s| s.to_string()).collect();
    v.sort();
    v
}

/// One statement for all the things of one owner, in its order.
fn each_owner(what: impl Iterator<Item = (String, String)>) -> Vec<(String, String)> {
    let mut by: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (owner, name) in what {
        by.entry(owner).or_default().push(name);
    }
    by.into_iter().map(|(o, n)| (o, n.join(", "))).collect()
}

/// What `role` needs so that it has `want`, and no more on those tables.
/// Empty `sql`: it has exactly that.
fn plan(look: &Look, want: &Want, role: &str, makers: Makers<'_>, db: &str) -> Result<Plan, StepError> {
    let mut level: BTreeMap<i64, Level> = BTreeMap::new();
    let mut all = None;
    for (which, l) in [(&want.none, Level::None), (&want.read, Level::Read), (&want.write, Level::Write)] {
        if *which == Which::All {
            all = Some(l);
            level.extend(look.tables.iter().filter(|t| !t.superuser).map(|t| (t.oid, l)));
        }
    }
    let mut named = BTreeSet::new();
    for (which, l) in [(&want.read, Level::Read), (&want.write, Level::Write), (&want.none, Level::None)] {
        let Which::Named(list) = which else { continue };
        for n in list {
            let t = find(look, n, db)?;
            if t.owner == role {
                return Err(StepError::usage("usage", format!("{n} belongs to this role itself, so it may do everything with it.")));
            }
            if !named.insert(t.oid) {
                return Err(StepError::usage("usage", format!("{n} is there twice. Name each table once: --write includes reading.")));
            }
            level.insert(t.oid, l);
        }
    }
    let r = ident(role);
    let on = |t: &Table| format!("{}.{}", ident(&t.schema), ident(&t.name));
    let mut p = Plan { on_tables: Some(role.to_string()), ..Plan::default() };
    let mut owners = BTreeSet::new();

    // Off first, then on.
    let touched: Vec<(&Table, Level)> = look.tables.iter().filter(|t| t.owner != role).filter_map(|t| Some((t, *level.get(&t.oid)?))).collect();
    let extra = |has: &[String], may: &[&str]| has.iter().any(|h| !may.contains(&h.as_str()));
    let lacks = |has: &[String], may: &[&str]| may.iter().any(|m| !has.iter().any(|h| h == m));
    let off: Vec<(&Table, Level)> = touched.iter().copied().filter(|(t, l)| extra(&t.has, l.on_tables())).collect();
    for (passed, end) in [(false, ""), (true, " CASCADE")] {
        let some = off.iter().filter(|(t, _)| t.has.iter().any(|h| h == PASSES_ON) == passed);
        for (o, names) in each_owner(some.map(|(t, _)| (t.owner.clone(), on(t)))) {
            p.sql.push(format!("REVOKE ALL ON TABLE {names} FROM {r}{end};"));
            owners.insert(o);
        }
    }
    let seq_level = |s: &Sequence| s.of.and_then(|t| level.get(&t).copied()).or(all.filter(|_| s.of.is_none()));
    let seqs: Vec<(&Sequence, Level)> = look.sequences.iter().filter(|s| !s.superuser && s.owner != role).filter_map(|s| Some((s, seq_level(s)?))).collect();
    let seq_off = |s: &Sequence, l: Level| extra(&s.has, l.on_sequences());
    for (o, names) in each_owner(seqs.iter().filter(|(s, l)| seq_off(s, *l)).map(|(s, _)| (s.owner.clone(), format!("{}.{}", ident(&s.schema), ident(&s.name))))) {
        p.sql.push(format!("REVOKE ALL ON SEQUENCE {names} FROM {r};"));
        owners.insert(o);
    }

    // The schemas: to use what it may read there. `all` takes every one
    // along, so a table made there later is in reach.
    let wide = all.is_some_and(|l| l > Level::None);
    let into: BTreeSet<&str> = touched.iter().filter(|(_, l)| *l > Level::None).map(|(t, _)| t.schema.as_str()).collect();
    let need = |s: &Schema| into.contains(s.name.as_str()) || (wide && !s.superuser);
    if all == Some(Level::None) {
        for s in look.schemas.iter().filter(|s| s.usage && !need(s) && s.owner != role && makers.owner != Some(role)) {
            p.sql.push(format!("REVOKE USAGE ON SCHEMA {} FROM {r};", ident(&s.name)));
        }
    }
    let enter: Vec<String> = look.schemas.iter().filter(|s| need(s) && !s.usage && s.owner != role).map(|s| ident(&s.name)).collect();
    if !enter.is_empty() {
        p.sql.push(format!("GRANT USAGE ON SCHEMA {} TO {r};", enter.join(", ")));
    }
    for l in [Level::Read, Level::Write] {
        let give = touched.iter().filter(|(t, have)| *have == l && (lacks(&t.has, l.on_tables()) || extra(&t.has, l.on_tables())));
        for (o, names) in each_owner(give.map(|(t, _)| (t.owner.clone(), on(t)))) {
            p.sql.push(format!("GRANT {} ON TABLE {names} TO {r};", l.on_tables().join(", ")));
            owners.insert(o);
        }
    }
    let give = seqs.iter().filter(|(s, l)| *l == Level::Write && (lacks(&s.has, l.on_sequences()) || seq_off(s, *l)));
    for (o, names) in each_owner(give.map(|(s, _)| (s.owner.clone(), format!("{}.{}", ident(&s.schema), ident(&s.name))))) {
        p.sql.push(format!("GRANT {} ON SEQUENCE {names} TO {r};", Level::Write.on_sequences().join(", ")));
        owners.insert(o);
    }

    // What is made later.
    if let Some(l) = all {
        let (sql, of_owner) = later(look, l, role, makers);
        p.sql.extend(sql);
        // It changes what the owner role gives away: that role must be ours.
        p.also.extend(makers.owner.filter(|_| of_owner).map(str::to_string));
    }
    p.others = owners.into_iter().filter(|o| o != makers.migrator).collect();
    p.lines = words(want, &touched);
    // Later tables come in by themselves: so does one made again.
    if let Which::Named(n) = &want.none {
        let comes_in = match all {
            Some(l) => l > Level::None,
            None => look.later.iter().any(|d| d.kind == "TABLES" && d.schema.is_none()),
        };
        if comes_in {
            p.lines.push(format!("It may use later tables by itself, so if {} is dropped and made again, say --no-access again.", n.join(" or ")));
        }
    }
    Ok(p)
}

/// The default rights `all` takes, and whether one of them is the owner
/// role's to give.
fn later(look: &Look, l: Level, role: &str, makers: Makers<'_>) -> (Vec<String>, bool) {
    let r = ident(role);
    let (mut out, mut of_owner) = (Vec::new(), false);
    let place = |d: &Later| d.schema.as_deref().map_or(String::new(), |s| format!(" IN SCHEMA {}", ident(s)));
    if l == Level::None {
        for d in &look.later {
            out.push(format!("ALTER DEFAULT PRIVILEGES FOR ROLE {}{} REVOKE ALL ON {} FROM {r};", ident(&d.maker), place(d), d.kind));
        }
        return (out, false);
    }
    let may = |kind: &str| match kind {
        "TABLES" => l.on_tables(),
        "SEQUENCES" => l.on_sequences(),
        "SCHEMAS" => &["USAGE"][..],
        _ => &[],
    };
    // What was given for one schema, and is more than `all` means now.
    for d in look.later.iter().filter(|d| d.schema.is_some() && d.maker != role && matches!(d.kind.as_str(), "TABLES" | "SEQUENCES")) {
        if d.has.iter().any(|h| !may(&d.kind).contains(&h.as_str())) {
            out.push(format!("ALTER DEFAULT PRIVILEGES FOR ROLE {}{} REVOKE ALL ON {} FROM {r};", ident(&d.maker), place(d), d.kind));
        }
    }
    for maker in [Some(makers.migrator), makers.owner].into_iter().flatten().filter(|m| *m != role) {
        for kind in ["TABLES", "SEQUENCES", "SCHEMAS"] {
            let has = look.later.iter().find(|d| d.maker == maker && d.schema.is_none() && d.kind == kind).map(|d| d.has.clone()).unwrap_or_default();
            let mut sorted_has = has.clone();
            sorted_has.sort();
            if sorted_has == sorted(may(kind)) {
                continue;
            }
            of_owner |= Some(maker) == makers.owner;
            let head = format!("ALTER DEFAULT PRIVILEGES FOR ROLE {}", ident(maker));
            if has.iter().any(|h| !may(kind).contains(&h.as_str())) {
                out.push(format!("{head} REVOKE ALL ON {kind} FROM {r};"));
            }
            if !may(kind).is_empty() {
                out.push(format!("{head} GRANT {} ON {kind} TO {r};", may(kind).join(", ")));
            }
        }
    }
    (out, of_owner)
}

/// The rights in words, and what row rules do to them.
fn words(want: &Want, touched: &[(&Table, Level)]) -> Vec<String> {
    let mut lines = Vec::new();
    for (which, all, some) in [
        (&want.none, "It has no rights of its own on any table now, nor on later ones.", "No rights of its own on"),
        (&want.read, "It may read every table, also ones made later.", "It may read"),
        (&want.write, "It may read and change every table, also ones made later.", "It may read and change"),
    ] {
        match which {
            Which::Nothing => {}
            Which::All => lines.push(all.to_string()),
            Which::Named(n) => lines.push(format!("{some}: {}.", n.join(", "))),
        }
    }
    let ruled: Vec<&Table> = touched.iter().filter(|(t, l)| *l > Level::None && t.rules).map(|(t, _)| *t).collect();
    let (seen, unseen): (Vec<&Table>, Vec<&Table>) = ruled.into_iter().partition(|t| t.ruled_in);
    let list = |v: &[&Table]| {
        let mut n: Vec<String> = v.iter().take(10).map(|t| if t.schema == "public" { t.name.clone() } else { format!("{}.{}", t.schema, t.name) }).collect();
        if v.len() > 10 {
            n.push(format!("{} more", v.len() - 10));
        }
        n.join(", ")
    };
    if !unseen.is_empty() {
        lines.push(format!("Row rules (policies) give it nothing yet on: {}. It gets no rows there until a policy names it, or it may skip row rules.", list(&unseen)));
    }
    if !seen.is_empty() {
        lines.push(format!("Row rules (policies) count for it on: {}. It sees the rows they allow.", list(&seen)));
    }
    lines
}

impl Plan {
    /// Inside the step. The statements name tables, and a table may get
    /// another's name between the look and here: whatever they reached, the
    /// role's rights on tables that aren't this workspace's to give are the
    /// same after them, or the step is undone.
    pub fn body(&self) -> String {
        let all: String = self.sql.iter().map(|s| format!("{s}\n")).collect();
        match self.on_tables.as_deref().filter(|_| !all.is_empty()) {
            None => all,
            Some(role) => {
                let held = not_ours(role);
                format!("k2was := ARRAY({held} ORDER BY 1);\n{all}IF k2was IS DISTINCT FROM ARRAY({held} ORDER BY 1) THEN RAISE EXCEPTION 'k2:tables_changed'; END IF;\n")
            }
        }
    }

    /// The answer's lines: what it may do, and the SQL.
    pub fn say(&self, bypass: bool) -> Vec<String> {
        let mut v: Vec<String> = self.lines.iter().filter(|l| !(bypass && l.starts_with("Row rules"))).cloned().collect();
        if self.sql.is_empty() {
            return v;
        }
        v.push("The SQL:".into());
        v.extend(self.sql.iter().map(|s| format!("  {}", short(s))));
        v.push(if self.others.is_empty() {
            "The same SQL works in a migration.".into()
        } else {
            format!("In a migration it works for the tables your migrations made. Those of {} are that role's to give.", self.others.join(", "))
        });
        v
    }
}

/// A statement as it is shown: a long list of tables is cut.
fn short(s: &str) -> String {
    const SHOWN: usize = 8;
    let (Some(a), Some(b)) = (s.find("ON TABLE ").map(|i| i + 9).or(s.find("ON SEQUENCE ").map(|i| i + 12)), s.rfind(" TO ").or(s.rfind(" FROM "))) else { return s.to_string() };
    let list: Vec<&str> = s[a..b].split(", ").collect();
    if list.len() <= SHOWN {
        return s.to_string();
    }
    format!("{}{}, … ({} in all){}", &s[..a], list[..SHOWN].join(", "), list.len(), &s[b..])
}

/// Look, and work out what `want` takes. `role`: its real name; it may not
/// be there yet.
pub fn work_out(ops: &dyn SystemOps, cl: &Cluster, db: &str, role: &str, want: &Want, makers: Makers<'_>) -> Result<Plan, StepError> {
    if want.empty() {
        return Ok(Plan::default());
    }
    let look = read_look(&sql::ask(ops, cl, db, &look_sql(role))?)?;
    plan(&look, want, role, makers, db)
}

// ── a new owner role ─────────────────────────────────────────────────

/// The roles that may read or change every later table of the migrator's
/// get the same from a new owner role.
pub fn follow_owner(ops: &dyn SystemOps, cl: &Cluster, db: &str, roles: &[Role], migrator: &str, owner: &str) -> Result<Plan, StepError> {
    let mut p = Plan::default();
    if roles.is_empty() {
        return Ok(p);
    }
    let marked: Vec<String> = roles.iter().map(|r| format!("({}, {})", lit(&r.pg_role), lit(&sql::mark(&r.id)))).collect();
    let got = sql::ask(
        ops,
        cl,
        db,
        &format!(
            "SELECT 'k2all|' || g.rolname || '|' || {KIND} || '|' || string_agg(a.privilege_type::text, ', ' ORDER BY a.privilege_type) \
             FROM pg_default_acl d CROSS JOIN LATERAL aclexplode(d.defaclacl) a JOIN pg_roles g ON g.oid = a.grantee \
             WHERE d.defaclnamespace = 0 AND pg_get_userbyid(d.defaclrole) = {} AND (g.rolname::text, shobj_description(g.oid, 'pg_authid')) IN ({}) AND d.defaclobjtype IN ('r', 'S', 'n') GROUP BY g.rolname, d.defaclobjtype ORDER BY 1;\n",
            lit(migrator),
            marked.join(", ")
        ),
    )?;
    let mut who = BTreeSet::new();
    for r in sql::tagged(&got, "k2all").iter().filter(|r| r.len() == 3) {
        p.sql.push(format!("ALTER DEFAULT PRIVILEGES FOR ROLE {} GRANT {} ON {} TO {};", ident(owner), r[2], r[1], ident(&r[0])));
        who.extend(roles.iter().find(|x| x.pg_role == r[0]).map(|x| x.name.clone()));
        if !p.also.contains(&r[0]) {
            p.also.push(r[0].clone());
        }
    }
    if !who.is_empty() {
        p.lines.push(format!("{} may use every table, so also the ones this role will make.", who.into_iter().collect::<Vec<_>>().join(", ")));
    }
    Ok(p)
}

// ── role list ────────────────────────────────────────────────────────

/// What a role may do with the tables there are, by whatever way it has it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    pub reads: i64,
    pub writes: i64,
    pub owns: i64,
    /// The tables that aren't its own.
    pub of: i64,
    pub reads_new: bool,
    pub writes_new: bool,
}

impl Summary {
    pub fn json(&self) -> Value {
        json!({ "reads": self.reads, "writes": self.writes, "owns": self.owns, "of": self.of, "readsNew": self.reads_new, "writesNew": self.writes_new })
    }

    /// `reads all, writes 2 tables`.
    pub fn words(&self) -> String {
        let n = |n: i64| if n == 1 { "1 table".to_string() } else { format!("{n} tables") };
        let mut v = Vec::new();
        if self.owns > 0 {
            v.push(format!("owns {}", n(self.owns)));
        }
        if self.writes_new && self.writes == self.of {
            v.push("writes all".into());
        } else {
            if self.reads_new && self.reads == self.of {
                v.push("reads all".into());
            } else if self.reads > self.writes {
                v.push(format!("reads {}", n(self.reads)));
            }
            if self.writes > 0 {
                v.push(format!("writes {}", n(self.writes)));
            }
        }
        if v.is_empty() {
            "none".into()
        } else {
            v.join(", ")
        }
    }
}

pub fn summaries(ops: &dyn SystemOps, cl: &Cluster, db: &str, roles: &[String], migrator: &str) -> Result<BTreeMap<String, Summary>, StepError> {
    if roles.is_empty() {
        return Ok(BTreeMap::new());
    }
    let may = |p: &str| format!("count(*) FILTER (WHERE c.relowner <> r.oid AND has_schema_privilege(r.oid, n.oid, 'USAGE') AND has_table_privilege(r.oid, c.oid, '{p}'))");
    let new = |p: &str| {
        format!(
            "EXISTS (SELECT 1 FROM pg_default_acl d CROSS JOIN LATERAL aclexplode(d.defaclacl) a WHERE d.defaclnamespace = 0 AND d.defaclobjtype = 'r' \
             AND pg_get_userbyid(d.defaclrole) = {} AND a.grantee = r.oid AND a.privilege_type = '{p}')",
            lit(migrator)
        )
    };
    let got = sql::ask(
        ops,
        cl,
        db,
        &format!(
            "SELECT concat_ws('|', 'k2may', r.rolname, t.reads, t.writes, t.owns, t.others, {reads_new}, {writes_new}) FROM pg_roles r CROSS JOIN LATERAL (\
             SELECT {reads} AS reads, {writes} AS writes, count(*) FILTER (WHERE c.relowner = r.oid) AS owns, count(*) FILTER (WHERE c.relowner <> r.oid) AS others \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace JOIN pg_roles o ON o.oid = c.relowner \
             WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f') AND NOT o.rolsuper AND {user} AND {OWN_TABLE}) t WHERE r.rolname = ANY ({names});\n",
            reads = may("SELECT"),
            writes = may("INSERT, UPDATE, DELETE"),
            reads_new = new("SELECT"),
            writes_new = new("INSERT"),
            user = user_sql(),
            names = sql::names_array(roles),
        ),
    )?;
    Ok(sql::tagged(&got, "k2may")
        .into_iter()
        .filter(|r| r.len() == 7)
        .map(|r| {
            let n = |i: usize| r[i].parse().unwrap_or(0);
            (r[0].clone(), Summary { reads: n(1), writes: n(2), owns: n(3), of: n(4), reads_new: r[5].starts_with('t'), writes_new: r[6].starts_with('t') })
        })
        .collect())
}

/// The refusal for a name that belongs to an App: its rights are the
/// database's everyday login's.
pub fn not_for_apps(app: &str) -> StepError {
    StepError::usage(
        "usage",
        format!("{PRODUCT_NAME} looks after an App's login itself: it has the rights of agent. For app:{app} you can set --timeout only, or put it in a role of yours: {CLI_NAME} db role join app:{app} <group>."),
    )
}

pub fn migrator_of(db: &str) -> String {
    format!("{db}_migrator")
}

/// Is the given flag text one that names a table K2 keeps for itself?
pub fn check_names(w: &Want) -> Result<(), StepError> {
    for which in [&w.read, &w.write, &w.none] {
        let Which::Named(n) = which else { continue };
        if let Some(bad) = n.iter().find(|n| n.len() > 2 * names::MAX_NAME + 1 || n.chars().any(char::is_control)) {
            return Err(StepError::usage("usage", format!("{bad:?} isn't the name of a table.")));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAKERS: Makers<'static> = Makers { migrator: "jobs_migrator", owner: Some("jobs__owner") };

    fn table(oid: i64, name: &str, owner: &str, has: &[&str]) -> Table {
        let (s, n) = name.split_once('.').unwrap_or(("public", name));
        Table { oid, schema: s.into(), name: n.into(), owner: owner.into(), has: has.iter().map(|h| h.to_string()).collect(), ..Table::default() }
    }

    fn look() -> Look {
        Look {
            tables: vec![
                table(1, "orders", "jobs_migrator", &[]),
                table(2, "invoices", "jobs_migrator", &["INSERT", "SELECT"]),
                table(3, "app.items", "jobs__owner", &[]),
                Table { superuser: true, ..table(4, "spatial_ref_sys", "postgres", &[]) },
            ],
            sequences: vec![Sequence { schema: "public".into(), name: "orders_id_seq".into(), owner: "jobs_migrator".into(), of: Some(1), ..Sequence::default() }],
            schemas: vec![
                Schema { name: "app".into(), owner: "jobs__owner".into(), ..Schema::default() },
                Schema { name: "public".into(), owner: "pg_database_owner".into(), usage: true, ..Schema::default() },
            ],
            later: vec![],
        }
    }

    fn sql_of(l: &Look, read: &str, write: &str, none: &str) -> Vec<String> {
        plan(l, &Want::of(read, write, none).unwrap(), "jobs__reporting", MAKERS, "jobs").unwrap().sql
    }

    #[test]
    fn read_all_covers_both_owners_and_what_they_make_later() {
        assert_eq!(
            sql_of(&look(), "all", "", ""),
            [
                r#"REVOKE ALL ON TABLE "public"."invoices" FROM "jobs__reporting";"#,
                r#"GRANT USAGE ON SCHEMA "app" TO "jobs__reporting";"#,
                r#"GRANT SELECT ON TABLE "app"."items" TO "jobs__reporting";"#,
                r#"GRANT SELECT ON TABLE "public"."orders", "public"."invoices" TO "jobs__reporting";"#,
                r#"ALTER DEFAULT PRIVILEGES FOR ROLE "jobs_migrator" GRANT SELECT ON TABLES TO "jobs__reporting";"#,
                r#"ALTER DEFAULT PRIVILEGES FOR ROLE "jobs_migrator" GRANT USAGE ON SCHEMAS TO "jobs__reporting";"#,
                r#"ALTER DEFAULT PRIVILEGES FOR ROLE "jobs__owner" GRANT SELECT ON TABLES TO "jobs__reporting";"#,
                r#"ALTER DEFAULT PRIVILEGES FOR ROLE "jobs__owner" GRANT USAGE ON SCHEMAS TO "jobs__reporting";"#,
            ]
        );
    }

    #[test]
    fn named_tables_bring_their_sequence_with_write_and_nothing_for_later() {
        assert_eq!(
            sql_of(&look(), "", "Orders", "invoices"),
            [
                r#"REVOKE ALL ON TABLE "public"."invoices" FROM "jobs__reporting";"#,
                r#"GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE "public"."orders" TO "jobs__reporting";"#,
                r#"GRANT USAGE, SELECT, UPDATE ON SEQUENCE "public"."orders_id_seq" TO "jobs__reporting";"#,
            ]
        );
        // All but one, and one it may change: the names win.
        let s = sql_of(&look(), "all", "app.items", "invoices");
        assert!(s.iter().any(|x| x.starts_with("GRANT SELECT, INSERT") && x.contains("items")) && s.iter().all(|x| !(x.starts_with("GRANT") && x.contains("invoices"))), "{s:?}");
    }

    #[test]
    fn what_is_right_already_needs_nothing() {
        let mut l = look();
        l.tables[0].has = vec!["SELECT".into()];
        assert!(sql_of(&l, "orders", "", "").is_empty());
        assert!(!sql_of(&l, "", "orders", "").is_empty());
        // A right on single columns is more than none.
        l.tables[0].has = vec!["columns".into()];
        assert_eq!(sql_of(&l, "", "", "orders"), [r#"REVOKE ALL ON TABLE "public"."orders" FROM "jobs__reporting";"#]);
    }

    #[test]
    fn no_access_all_takes_the_later_rights_too_and_names_beside_it_mean_only_these() {
        let mut l = look();
        l.later = vec![Later { maker: "jobs_migrator".into(), schema: None, kind: "TABLES".into(), has: vec!["SELECT".into()] }];
        let s = sql_of(&l, "orders", "", "all");
        assert_eq!(
            s,
            [
                r#"REVOKE ALL ON TABLE "public"."invoices" FROM "jobs__reporting";"#,
                r#"GRANT SELECT ON TABLE "public"."orders" TO "jobs__reporting";"#,
                r#"ALTER DEFAULT PRIVILEGES FOR ROLE "jobs_migrator" REVOKE ALL ON TABLES FROM "jobs__reporting";"#,
            ]
        );
    }

    #[test]
    fn a_table_that_is_not_there_or_not_yours_is_refused_by_name() {
        let code = |read: &str| plan(&look(), &Want::of(read, "", "").unwrap(), "jobs__reporting", MAKERS, "jobs").unwrap_err().code;
        assert_eq!(code("nothing"), "table_not_found");
        let hint = |none: &str| plan(&look(), &Want::of("all", "", none).unwrap(), "jobs__reporting", MAKERS, "jobs").unwrap_err().hint;
        assert!(hint("items").starts_with("items: not in public; app.items exists."), "{}", hint("items"));
        assert!(hint("invoice").contains("public.invoices exists"), "{}", hint("invoice"));
        assert!(hint("app.orders").starts_with("app.orders: not in app; public.orders exists."), "{}", hint("app.orders"));
        assert!(hint("weather").contains("jobs has no such table"), "{}", hint("weather"));
        assert_eq!(code("spatial_ref_sys"), "table_not_yours");
        assert_eq!(code("orders,public.orders"), "usage");
        for (r, w, n) in [("all", "all", ""), ("all", "", "all"), ("a,,b", "", ""), ("all,orders", "", "")] {
            assert_eq!(Want::of(r, w, n).unwrap_err().exit, 2, "{r} {w} {n}");
        }
    }

    #[test]
    fn a_table_whose_row_rules_give_nothing_is_said() {
        let mut l = look();
        l.tables[0].rules = true;
        l.tables[2].rules = true;
        l.tables[2].ruled_in = true;
        let p = plan(&l, &Want::of("all", "", "").unwrap(), "jobs__reporting", MAKERS, "jobs").unwrap();
        let said = p.say(false).join("\n");
        assert!(said.contains("give it nothing yet on: orders.") && said.contains("count for it on: app.items."), "{said}");
        assert!(said.contains("Those of jobs__owner are that role's to give."), "{said}");
        assert!(!p.say(true).join("\n").contains("Row rules"), "a role that skips them");
    }

    #[test]
    fn a_table_kept_out_comes_in_again_when_it_is_made_again_and_that_is_said() {
        let said = |l: &Look, r: &str, n: &str| plan(l, &Want::of(r, "", n).unwrap(), "jobs__reporting", MAKERS, "jobs").unwrap().say(false).join("\n").contains("made again");
        assert!(said(&look(), "all", "invoices"));
        assert!(!said(&look(), "orders", "invoices"));
        let mut l = look();
        l.later = vec![Later { maker: "jobs_migrator".into(), schema: None, kind: "TABLES".into(), has: vec!["SELECT".into()] }];
        assert!(said(&l, "", "invoices"));
    }

    #[test]
    fn letters_apart() {
        assert_eq!([edits("orders", "orders"), edits("order", "orders"), edits("invocies", "invoices"), edits("", "abc")], [0, 1, 2, 3]);
    }

    #[test]
    fn the_rights_are_kept_in_the_steps_record_as_given() {
        let w = Want::of("all", "orders, app.items", "").unwrap();
        assert_eq!(Want::from_json(&w.json()), w);
    }

    #[test]
    fn the_list_says_it_in_a_few_words() {
        let s = |reads, writes, owns, of, reads_new, writes_new| Summary { reads, writes, owns, of, reads_new, writes_new }.words();
        assert_eq!(s(0, 0, 0, 5, false, false), "none");
        assert_eq!(s(5, 0, 0, 5, true, false), "reads all");
        assert_eq!(s(5, 2, 0, 5, true, false), "reads all, writes 2 tables");
        assert_eq!(s(1, 1, 0, 5, false, false), "writes 1 table");
        assert_eq!(s(5, 5, 0, 5, true, true), "writes all");
        assert_eq!(s(0, 0, 3, 5, false, false), "owns 3 tables");
        assert_eq!(s(0, 0, 0, 0, true, false), "reads all");
    }
}

//! Rights a role K2 makes holds on a database without a grant on record.
//!
//! Two ways lead there, and a start treats them apart:
//!
//! - **There was a grant once.** What is left of it is taken away, and the
//!   owner and the database's agent are told whose it was.
//! - **There never was one**, as far as K2 can tell: the App's migration gave
//!   it on purpose. It stays. The database's agent is told once, with the two
//!   commands to choose from, and `k2 db doctor` lists it.
//!
//! K2 kept no history of grants, so "there was one" is what still shows it
//! ([`once_granted`]): an approved `db.read` card, an App connection made
//! through it, the grant's own role, or the migrator's membership in the
//! workspace's login, which only `db grant` ever gave (a migration can't). A
//! grant that left none of these counts as never made.
//!
//! One kind is neither: the login of another database of the same
//! workspace. The database is a copy of that one, and the words say how to
//! make the copy again.
//!
//! After a restore or a switch none of this matters: only the records count.

use super::groups::{self, Wanted};
use super::restore_grants::{grant_command, workspace_word};
use super::settle::{self, Own};
use super::{cluster_of, pg_quote_ident, pg_quote_literal, su_psql, DbRow, OpsError};
use crate::cluster::Cluster;
use crate::sysops::SystemOps;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};

/// `permission_requests.action` of the card that asks to read a database.
const READ_CARD: &str = "db.read";

/// One kind of right on objects of one kind.
struct Right {
    kind: String,
    privileges: String,
    count: usize,
    /// The first few, by name.
    some: String,
    in_public: bool,
}

/// A role and what it holds.
pub(crate) struct Held {
    pub role: String,
    /// There was a grant once.
    pub granted: bool,
    rights: Vec<Right>,
}

/// SQL: a line per role and kind of right, of roles K2 makes that nothing
/// on record gives a place on the database.
fn held_sql(db: &str, own: &Own, recorded: &[String]) -> Result<String, OpsError> {
    let who = format!(
        "NOT r.rolsuper AND r.rolname <> {mig} AND NOT {own} AND {k2} AND r.rolname <> ALL (ARRAY[{rec}]::pg_catalog.text[])",
        mig = pg_quote_literal(&settle::migrator_of(db)),
        own = own.sql("r.rolname"),
        k2 = settle::k2_role_sql("r.rolname")?,
        rec = recorded.iter().map(|r| pg_quote_literal(r)).collect::<Vec<_>>().join(", "),
    );
    Ok(format!(
        "SELECT {line} FROM (SELECT x.*, EXISTS (SELECT 1 FROM pg_catalog.pg_auth_members m WHERE pg_catalog.pg_get_userbyid(m.roleid) = x.who AND pg_catalog.pg_get_userbyid(m.member) = {mig}) AS member FROM (\n\
           SELECT y.who, y.kind, y.privs, pg_catalog.count(*) AS n, pg_catalog.bool_or(y.name LIKE 'public.%' OR y.name = 'public') AS pub, pg_catalog.array_to_string((pg_catalog.array_agg(y.name ORDER BY y.name))[1:6], ', ') AS few FROM (\n\
             SELECT r.rolname AS who, pg_catalog.lower(pg_catalog.split_part(o.what, ' ', 1)) AS kind, pg_catalog.substr(o.what, pg_catalog.strpos(o.what, ' ') + 1) AS name,\n\
               pg_catalog.string_agg(DISTINCT a.privilege_type, ', ' ORDER BY a.privilege_type) AS privs\n\
             FROM ({objects}) o CROSS JOIN LATERAL pg_catalog.aclexplode(o.acl) a JOIN pg_catalog.pg_roles r ON r.oid = a.grantee WHERE {who} GROUP BY 1, 2, 3\n\
             UNION ALL SELECT r.rolname, 'later', coalesce(n.nspname::pg_catalog.text, 'every schema'), pg_catalog.string_agg(DISTINCT a.privilege_type, ', ' ORDER BY a.privilege_type)\n\
             FROM pg_catalog.pg_default_acl d LEFT JOIN pg_catalog.pg_namespace n ON n.oid = d.defaclnamespace CROSS JOIN LATERAL pg_catalog.aclexplode(d.defaclacl) a JOIN pg_catalog.pg_roles r ON r.oid = a.grantee WHERE {who} GROUP BY 1, 2, 3\n\
             UNION ALL SELECT r.rolname, 'own', i.identity, 'OWNER' FROM pg_catalog.pg_roles r JOIN pg_catalog.pg_shdepend s ON {owned} CROSS JOIN LATERAL pg_catalog.pg_identify_object(s.classid, s.objid, 0) i WHERE {who}) y\n\
           GROUP BY 1, 2, 3) x) x;",
        line = super::names::json_line(
            "k2held",
            "'role', x.who, 'granted', x.member, 'kind', x.kind, 'privileges', x.privs, 'count', x.n, 'public', x.pub, 'some', x.few",
            "x.who, x.kind, x.privs"
        ),
        mig = pg_quote_literal(&settle::migrator_of(db)),
        objects = settle::objects_sql(),
        owned = settle::owned_by("r.oid"),
    ))
}

fn read_held(out: &str) -> Result<Vec<Held>, OpsError> {
    #[derive(serde::Deserialize)]
    struct Line {
        role: String,
        granted: bool,
        kind: String,
        privileges: String,
        count: usize,
        public: bool,
        some: String,
    }
    let mut all: Vec<Held> = Vec::new();
    for l in super::names::json_rows::<Line>(out, "k2held")? {
        let right = Right { kind: l.kind, privileges: l.privileges, count: l.count, some: l.some, in_public: l.public };
        match all.iter_mut().find(|h| h.role == l.role) {
            Some(h) => h.rights.push(right),
            None => all.push(Held { role: l.role, granted: l.granted, rights: vec![right] }),
        }
    }
    Ok(all)
}

/// The workspace id in `ws_<uuid>_agent`, as this server writes ids.
pub(super) fn workspace_of(role: &str) -> Option<String> {
    let id = role.strip_prefix("ws_")?.strip_suffix("_agent")?.replace('_', "-");
    uuid::Uuid::parse_str(&id).is_ok_and(|u| u.to_string() == id).then_some(id)
}

/// Does K2 still have a sign that `role` was granted `row`'s database?
/// (The migrator's membership is [`held_sql`]'s.)
fn once_granted(conn: &rusqlite::Connection, row: &DbRow, role: &str) -> Result<bool, OpsError> {
    // A grant's own role: `db grant` made it.
    if role.rsplit_once("__ws_").is_some_and(|(_, t)| t.len() == 10) {
        return Ok(true);
    }
    let read = |e: rusqlite::Error| OpsError::Engine(format!("read what was granted: {e}"));
    let id = workspace_of(role);
    // Only a grant lets an App of another workspace connect, with the
    // workspace's login or the grant's role.
    let through = id.as_deref().map_or_else(|| role.to_string(), |id| groups::group_role(&row.name, id));
    let app: i64 = conn
        .query_row(
            "SELECT count(*) FROM app_db_connections WHERE database_name = ?1 AND (?2 IN (inherit_from, group_role, login_role) OR inherit_from = ?3)",
            [row.name.as_str(), role, through.as_str()],
            |r| r.get(0),
        )
        .map_err(read)?;
    if app > 0 {
        return Ok(true);
    }
    let Some(id) = id else { return Ok(false) };
    let mut st = conn
        .prepare("SELECT params_json FROM permission_requests WHERE workspace_id = ?1 AND action = ?2 AND state = 'approved'")
        .map_err(read)?;
    let cards = st.query_map([&id, READ_CARD], |r| r.get::<_, String>(0)).map_err(read)?.collect::<rusqlite::Result<Vec<_>>>().map_err(read)?;
    Ok(cards.iter().any(|c| {
        let v: serde_json::Value = serde_json::from_str(c).unwrap_or_default();
        v["db"].as_str().is_some_and(|db| db == row.name || db == row.id)
    }))
}

/// Every role that holds something on `row`'s database without a grant on
/// record.
pub(super) fn held(ops: &dyn SystemOps, row: &DbRow, cl: &Cluster, w: &Wanted) -> Result<Vec<Held>, OpsError> {
    let sql = held_sql(&row.name, &w.own, &groups::recorded_roles(&row.name, w))?;
    let mut all = read_held(&su_psql(ops, cl, &row.name, &["-v", "ON_ERROR_STOP=1", "-tA"], Some(sql.as_bytes()))?)?;
    let grants: Vec<String> = all.iter().map(|h| h.role.clone()).filter(|r| r.contains("__ws_")).collect();
    let h = k2_core::db::shared();
    let conn = h.lock();
    for x in &mut all {
        let its_grant = workspace_of(&x.role).is_some_and(|id| grants.contains(&groups::group_role(&row.name, &id)));
        x.granted = x.granted || its_grant || once_granted(&conn, row, &x.role)?;
    }
    Ok(all)
}

/// The roles a start leaves alone: never granted, as far as K2 can tell, or
/// with a function or view that runs with their rights.
pub(crate) fn never_granted(ops: &dyn SystemOps, row: &DbRow) -> Result<Vec<String>, OpsError> {
    let (cl, w) = (cluster_of(&row.name)?, groups::wanted(row, &[])?);
    let found = super::names::look(ops, row, &cl, &w)?;
    Ok(held(ops, row, &cl, &w)?.into_iter().filter(|h| !h.granted || !found.runs_as(&h.role).is_empty()).map(|h| h.role).collect())
}

impl Held {
    /// "read 3 tables (app.a, …), run 1 function (app.f())".
    fn can(&self) -> String {
        let s = |n: usize| if n == 1 { "" } else { "s" };
        let mut parts: Vec<String> = Vec::new();
        for r in &self.rights {
            let has = |p: &str| r.privileges.split(", ").any(|x| x == p);
            let changes = ["INSERT", "UPDATE", "DELETE", "TRUNCATE"].iter().any(|p| has(p));
            let part = match r.kind.as_str() {
                "table" => {
                    let verb = match (has("SELECT"), changes) {
                        (true, false) => "read",
                        (true, true) => "read and change",
                        (false, true) => "change",
                        (false, false) => "refer to",
                    };
                    format!("{verb} {} table{} ({})", r.count, s(r.count), r.some)
                }
                "routine" => format!("run {} function{} ({})", r.count, s(r.count), r.some),
                "own" => format!("change and drop {} of its own ({})", r.count, r.some),
                "later" => format!("use what is made later in {}", r.some),
                "schema" if has("CREATE") => format!("make things in schema{} {}", s(r.count), r.some),
                "database" if has("CREATE") => "make schemas".to_string(),
                // What the others need, and no more than that.
                _ => continue,
            };
            parts.push(part);
        }
        if parts.is_empty() {
            return "connect, and nothing else".into();
        }
        parts.join(", ")
    }

    /// What to say about it: who, what, and the two ways to settle it.
    fn report(&self, conn: &rusqlite::Connection, row: &DbRow) -> Report {
        let in_public = self.rights.iter().any(|r| r.in_public && r.kind != "schema" && r.kind != "own");
        if let Some(from) = copy_of(conn, row, &self.role) {
            let again = format!("{CLI_NAME} db dump --db {from} --out copy.dump, then {CLI_NAME} db restore copy.dump --db {}", row.name);
            return Report { role: self.role.clone(), who: format!("the login of database {from}"), can: self.can(), grant: None, take: again, in_public, copy_of: Some(from) };
        }
        let ws = workspace_of(&self.role).filter(|id| *id != row.project_id && super::project_name(conn, id).is_some());
        let tables: Vec<&Right> = self.rights.iter().filter(|r| r.kind == "table").collect();
        let level = if tables.iter().any(|r| r.privileges != "SELECT") { "write" } else { "read" };
        let named: Vec<(String, String)> = if tables.iter().all(|r| r.count <= 6) {
            let names: std::collections::BTreeSet<&str> = tables.iter().flat_map(|r| r.some.split(", ")).collect();
            names.into_iter().filter_map(|n| n.split_once('.')).filter(|(s, t)| !s.contains('"') && !t.contains('"')).map(|(s, t)| (s.into(), t.into())).collect()
        } else {
            Vec::new()
        };
        let (who, grant, take) = match &ws {
            Some(id) => {
                let word = workspace_word(conn, id);
                (
                    format!("workspace {word}"),
                    Some(grant_command(&word, &row.name, level, false, &named)),
                    format!("{CLI_NAME} db revoke {word} --db {}", row.name),
                )
            }
            None => (
                format!("role {}", self.role),
                None,
                format!("in a migration: REVOKE ALL ON TABLE <schema.table> FROM {};", pg_quote_ident(&self.role)),
            ),
        };
        Report { role: self.role.clone(), who, can: self.can(), grant, take, in_public, copy_of: None }
    }
}

/// The other database of `row`'s workspace whose own login (or migrator)
/// `role` is: what `row` holds for it came with a copy of that one.
fn copy_of(conn: &rusqlite::Connection, row: &DbRow, role: &str) -> Option<String> {
    let names: Vec<String> = conn
        .prepare("SELECT name FROM sql_databases WHERE project_id = ?1 AND name <> ?2 AND status = 'active'")
        .and_then(|mut s| s.query_map([&row.project_id, &row.name], |r| r.get(0))?.collect())
        .unwrap_or_else(|e| {
            eprintln!("[db] read the databases: {e}");
            Vec::new()
        });
    names.into_iter().find(|n| settle::agent_of(n) == role || settle::migrator_of(n) == role)
}

struct Report {
    role: String,
    who: String,
    can: String,
    grant: Option<String>,
    take: String,
    in_public: bool,
    /// The database `row` is a copy of.
    copy_of: Option<String>,
}

impl Report {
    fn words(&self, db: &str) -> String {
        if let Some(from) = &self.copy_of {
            return format!(
                "Database {db} looks like a copy of {from}: {} can {} here. Policies may be for that login, and then {db}'s own login doesn't see every row. Nothing was changed. Make the copy again (it replaces what is in {db}): {}",
                self.who, self.can, self.take
            );
        }
        let mut s = format!("{} can {} of database {db} through a migration, not through a grant. Nothing was changed. Choose one:", self.who, self.can);
        if let Some(g) = &self.grant {
            s.push_str(&format!("\n- make it a real grant: {g}"));
        }
        s.push_str(&format!("\n- take it away: {}", self.take));
        if self.in_public {
            s.push_str(&format!("\nWhat it has in schema public goes at the next migration if it isn't a grant by then: {PRODUCT_NAME} keeps that schema to those on record."));
        }
        s
    }
}

fn reports(row: &DbRow, held: &[Held]) -> Vec<Report> {
    let h = k2_core::db::shared();
    let conn = h.lock();
    held.iter().map(|x| x.report(&conn, row)).collect()
}

/// At a start: the database's agent hears about rights that stay, once for
/// each set of roles. A line for the log when it was told.
pub(super) fn tell_kept(row: &DbRow, kept: &[Held]) -> Option<String> {
    if kept.is_empty() {
        return None;
    }
    let roles: Vec<String> = kept.iter().map(|h| h.role.clone()).collect();
    if !groups::said_once(&format!("rights-told-{}-v1.json", row.id), &roles) {
        return None;
    }
    let words: Vec<String> = reports(row, kept).iter().map(|r| r.words(&row.name)).collect();
    crate::host::get().tell_workspace(&row.project_id, &words.join("\n\n"));
    Some(format!("{} role(s) hold rights through a migration, not a grant: left alone, its agent was told", kept.len()))
}

/// For `k2 db doctor`: every such right on every active database, and the
/// databases that couldn't be read.
pub(crate) fn report(ops: &dyn SystemOps) -> (Vec<serde_json::Value>, Vec<String>) {
    let names: Vec<String> = {
        let h = k2_core::db::shared();
        let conn = h.lock();
        match conn
            .prepare("SELECT name FROM sql_databases WHERE status = 'active' ORDER BY name")
            .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>())
        {
            Ok(n) => n,
            Err(e) => return (Vec::new(), vec![format!("read the databases: {e}")]),
        }
    };
    let (mut found, mut unread) = (Vec::new(), Vec::new());
    for name in names {
        let all = super::active_row_by_name(&name).and_then(|row| {
            let mut held = held(ops, &row, &cluster_of(&name)?, &groups::wanted(&row, &[])?)?;
            // A grant's own role beside its workspace's login is one thing.
            let theirs: Vec<String> = held.iter().filter_map(|h| workspace_of(&h.role)).map(|id| groups::group_role(&row.name, &id)).collect();
            held.retain(|h| !theirs.contains(&h.role));
            Ok(reports(&row, &held))
        });
        match all {
            Ok(all) => found.extend(all.into_iter().map(|r| {
                serde_json::json!({"database": name, "role": r.role, "who": r.who, "can": r.can, "grant": r.grant, "takeAway": r.take, "copyOf": r.copy_of})
            })),
            Err(e) => unread.push(format!("{name}: {}", e.hint())),
        }
        match super::names::report(ops, &name) {
            Ok(all) => found.extend(all),
            Err(e) => unread.push(format!("{name}: {}", e.hint())),
        }
        match migrator_acts_as(ops, &name) {
            Ok(all) => found.extend(all),
            Err(e) => unread.push(format!("{name}: {}", e.hint())),
        }
        match look_alikes(ops, &name) {
            Ok(all) => found.extend(all),
            Err(e) => unread.push(format!("{name}: {}", e.hint())),
        }
    }
    (found, unread)
}

/// Logins that aren't K2's whose rights the database's migrator has: an
/// owner may have given them on purpose (migrations that act as an App's
/// own role), so they stay, and are named.
fn migrator_acts_as(ops: &dyn SystemOps, name: &str) -> Result<Vec<serde_json::Value>, OpsError> {
    let mig = settle::migrator_of(name);
    let sql = format!(
        "SELECT {line} FROM (SELECT DISTINCT r.rolname::pg_catalog.text AS role FROM pg_catalog.pg_auth_members x \
         JOIN pg_catalog.pg_roles r ON r.oid = x.roleid WHERE pg_catalog.pg_get_userbyid(x.member) = {m} AND r.rolcanlogin AND NOT {k2} ORDER BY 1 LIMIT 50) y;",
        line = super::names::json_line("k2acts", "'role', y.role", "y.role"),
        m = pg_quote_literal(&mig),
        k2 = settle::k2_role_sql("r.rolname")?,
    );
    let out = su_psql(ops, &cluster_of(name)?, "postgres", &["-v", "ON_ERROR_STOP=1", "-tA"], Some(sql.as_bytes()))?;
    #[derive(serde::Deserialize)]
    struct Acts {
        role: String,
    }
    Ok(super::names::json_rows::<Acts>(&out, "k2acts")?
        .into_iter()
        .map(|Acts { role }| {
            let say = format!(
                "{PRODUCT_NAME}'s migrator {mig} is a member of {role}: it can act as that role. If that isn't on purpose, take it away in Postgres: REVOKE {} FROM {}",
                pg_quote_ident(&role),
                pg_quote_ident(&mig)
            );
            serde_json::json!({"database": name, "role": role, "say": say})
        })
        .collect())
}

/// Roles named like the ones K2 gives a database's Apps, grants or
/// workspaces, that K2 has no record of making: they are their owner's, and
/// nothing K2 does changes them. A workspace's login is named when it may
/// connect to the database.
fn look_alikes(ops: &dyn SystemOps, name: &str) -> Result<Vec<serde_json::Value>, OpsError> {
    let sql = format!(
        "SELECT {line} FROM (SELECT CASE WHEN r.rolname LIKE {app} THEN 'app' ELSE 'ws' END AS kind, r.rolname::pg_catalog.text AS role \
         FROM pg_catalog.pg_roles r WHERE NOT {k2} AND (r.rolname LIKE {app} OR (r.rolname LIKE {grant} AND r.rolname ~ '__ws_[0-9a-f]{{10}}$') \
         OR (r.rolname ~ '^ws_[0-9a-f]{{8}}(_[0-9a-f]{{4}}){{3}}_[0-9a-f]{{12}}_agent$' AND pg_catalog.has_database_privilege(r.oid, {db}, 'CONNECT'))) ORDER BY 1, 2 LIMIT 50) y;",
        line = super::names::json_line("k2alike", "'kind', y.kind, 'role', y.role", "y.kind, y.role"),
        app = pg_quote_literal(&groups::app_pattern(name)),
        grant = pg_quote_literal(&groups::pattern(name)),
        db = pg_quote_literal(name),
        k2 = settle::k2_role_sql("r.rolname")?,
    );
    let out = su_psql(ops, &cluster_of(name)?, "postgres", &["-v", "ON_ERROR_STOP=1", "-tA"], Some(sql.as_bytes()))?;
    #[derive(serde::Deserialize)]
    struct Alike {
        kind: String,
        role: String,
    }
    Ok(super::names::json_rows::<Alike>(&out, "k2alike")?
        .into_iter()
        .map(|Alike { kind, role }| {
            let like = if kind == "app" { format!("the ones {PRODUCT_NAME} gives the Apps of {name}") } else { "a workspace's or its grant's".to_string() };
            let say = format!("{role} has a name like {like}, and {PRODUCT_NAME} has no record of making it: it is left as its owner's; no workspace here uses it");
            serde_json::json!({"database": name, "role": role, "say": say})
        })
        .collect())
}

/// What `db doctor` says about [`report`]; None when there is nothing.
pub(crate) fn hint(found: &[serde_json::Value], unread: &[String]) -> Option<String> {
    let word = |v: &serde_json::Value, k: &str| v[k].as_str().unwrap_or("").to_string();
    let mut parts: Vec<String> = Vec::new();
    if !found.is_empty() {
        let each: Vec<String> = found
            .iter()
            .map(|v| {
                if let Some(say) = v["say"].as_str() {
                    return say.trim_end_matches('.').to_string();
                }
                if let Some(from) = v["copyOf"].as_str() {
                    return format!("{} looks like a copy of {from}, and its own login may not see every row (make it again: {})", word(v, "database"), word(v, "takeAway"));
                }
                let grant = v["grant"].as_str().map_or(String::new(), |g| format!("a real grant: {g}; "));
                format!("{} can {} of {} ({grant}or take it away: {})", word(v, "who"), word(v, "can"), word(v, "database"), word(v, "takeAway"))
            })
            .collect();
        parts.push(format!("rights through a migration, not a grant: {}", each.join(". ")));
    }
    if !unread.is_empty() {
        parts.push(format!("rights without a grant not checked ({})", unread.join("; ")));
    }
    (!parts.is_empty()).then(|| parts.join(". "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_say_what_it_can_do() {
        let line = |role: &str, granted: bool, kind: &str, privs: &str, n: usize, some: &str| {
            serde_json::json!({"role": role, "granted": granted, "kind": kind, "privileges": privs, "count": n, "public": false, "some": some})
        };
        let b = "ws_11111111_1111_4111_8111_111111111111_agent";
        let rows = serde_json::json!([
            line("ws_00000000-x", false, "table", "SELECT", 1, "app.a"),
            line(b, false, "database", "CONNECT", 1, "d"),
            line(b, false, "schema", "USAGE", 1, "app"),
            line(b, false, "table", "SELECT", 3, "app.a, app.b, app.c"),
            line(b, false, "routine", "EXECUTE", 1, "app.f()"),
            line("ws_22222222_2222_4222_8222_222222222222_agent", true, "database", "CONNECT", 1, "d"),
        ]);
        let out = format!("k2held {rows}\nnoise\n");
        let held = read_held(&out).expect("read");
        assert_eq!(held.len(), 3);
        assert_eq!(held[1].can(), "read 3 tables (app.a, app.b, app.c), run 1 function (app.f())");
        assert!(!held[1].granted && held[2].granted);
        assert_eq!(held[2].can(), "connect, and nothing else");
        assert_eq!(workspace_of(&held[1].role).as_deref(), Some("11111111-1111-4111-8111-111111111111"));
        assert_eq!(workspace_of("ws_rgr_app_agent"), None);
    }
}

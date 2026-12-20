//! The role a shared database gives another workspace: one per grant, made
//! for that database alone, never a login.
//!
//! - `<db>__ws_<hash>` ([`group_role`]) holds the grant's rights: tables,
//!   sequences, default privileges.
//! - The workspace's own login is a member of it and uses its rights
//!   (`INHERIT TRUE, SET FALSE`), and keeps CONNECT.
//! - The database's migrator may act as it (`INHERIT FALSE, SET TRUE`): the
//!   App-session lane runs there. It is a member of no other workspace's
//!   login.
//! - An App's group role uses its workspace's login on a database the
//!   workspace owns, and this role on one shared with it. It acts as
//!   neither.
//!
//! [`settle_roles`] makes all of that so, and again: at a grant, at every
//! privilege sync and after a move. [`super::settle`] does it with the
//! rights themselves, in one transaction: after a restore or a switch, and
//! at each start ([`boot`]).

use sha2::{Digest, Sha256};

use super::own_roles::K2Roles;
use super::settle::{agent_of, migrator_of, own_roles, pg_name, How, Own, PassedOn, Strip};
use super::{
    active_row_by_name, cluster_of_row, default_agent_role, grants_for, pg_quote_ident,
    pg_quote_literal, refuse_dangerous_role_sql_compat, su_psql, sync_grants_for, DbRow,
    OpsError,
};
use crate::cluster::Cluster;
use crate::secrets::SecretStore;
use crate::sysops::SystemOps;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};

const STOP: [&str; 2] = ["-v", "ON_ERROR_STOP=1"];
const TAG: &str = "__ws_";

/// The role of `project_id`'s grant on `db`: `<db>__ws_<10 hex digits>` of
/// the pair's hash, the database's name cut so it fits Postgres's 63.
pub(crate) fn group_role(db: &str, project_id: &str) -> String {
    let h = Sha256::digest(format!("{db}\0{project_id}").as_bytes());
    let tag: String = h.iter().take(5).map(|b| format!("{b:02x}")).collect();
    format!("{}{TAG}{tag}", head(db))
}

/// As much of a database's name as its grants' roles carry.
pub(super) fn head(db: &str) -> &str {
    let mut end = db.len().min(63 - TAG.len() - 10);
    while !db.is_char_boundary(end) {
        end -= 1;
    }
    &db[..end]
}

/// The `LIKE` pattern of the roles of `db`'s grants.
pub(super) fn pattern(db: &str) -> String {
    let h = head(db)
        .replace('\\', "\\\\")
        .replace('_', "\\_")
        .replace('%', "\\%");
    format!("{h}\\_\\_ws\\_%")
}

/// The `LIKE` pattern of the roles of the Apps on `db`: `<db>_app_…`, the
/// name cut as `apps::db_door::app_group_role` cuts it.
pub(super) fn app_pattern(db: &str) -> String {
    let mut end = db.len().min(41);
    while !db.is_char_boundary(end) {
        end -= 1;
    }
    let esc = |s: &str| s.replace('\\', "\\\\").replace('_', "\\_").replace('%', "\\%");
    format!("{}\\_app\\_%", esc(&db[..end]))
}

/// `CREATE ROLE` for a grant's role, when it isn't there.
pub(super) fn create_sql(group: &str) -> String {
    format!(
        "DO $k2grp$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = {l}) THEN \
         CREATE ROLE {g} NOLOGIN NOINHERIT NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS; END IF; END $k2grp$;\n",
        l = pg_quote_literal(group),
        g = pg_quote_ident(group),
    )
}

/// Every membership `member` has in a role `r` with `which`, taken away,
/// whoever granted it. Inside a `DO` block that declares `m record`.
fn leave(member: &str, which: &str) -> String {
    format!(
        "FOR m IN SELECT r.rolname AS grp, pg_catalog.pg_get_userbyid(x.grantor) AS gby FROM pg_catalog.pg_auth_members x \
         JOIN pg_catalog.pg_roles r ON r.oid = x.roleid WHERE pg_catalog.pg_get_userbyid(x.member) = {member} AND {which} LOOP\n\
         EXECUTE pg_catalog.format('REVOKE %I FROM %I GRANTED BY %I CASCADE', m.grp, {member}, m.gby);\n\
         END LOOP;\n",
        member = pg_quote_literal(member),
    )
}

/// An App connected to the database: its group role, and what that group
/// uses: the database's own login, a grant's role, or nothing (its
/// workspace's grant was taken back).
pub(super) struct App {
    pub group: String,
    pub from: Option<String>,
    /// The logins on record for it.
    pub logins: Vec<String>,
    /// Other roles the records make its group a member of: left alone
    /// whenever its memberships are set (`db role join app:<app> <role>`).
    pub also: Vec<String>,
}

/// What [`settle_roles`] sets on one database.
pub(super) struct Wanted {
    /// Workspace id, its login.
    pub shared: Vec<(String, String)>,
    /// Logins among those whose grant isn't on its own role yet
    /// ([`super::moved`]).
    pub unmoved: Vec<String>,
    /// Logins the migrator may stay a member of: those, one whose grant is
    /// moving, and at a start one that keeps what it has.
    pub acts_as: Vec<String>,
    pub apps: Vec<App>,
    /// The database's own roles, its bind role among them.
    pub own: Own,
}

/// The login of `project_id` as someone `db` is shared with: empty when that
/// is the database's own, which always wins. After an App's handover the
/// database has another owner, and its live login still has the old one's
/// name (`ws_<old>_agent`). Such a grant is none: [`super::grants_for`] and
/// the other readers of the records leave it out, `db grant` refuses it
/// ([`super::owner_tables::refuse_own_login`]), and `db revoke` takes nothing
/// from that login.
pub(crate) fn login_of(db: &str, project_id: &str) -> String {
    let login = default_agent_role(project_id);
    if [agent_of(db), migrator_of(db)].contains(&pg_name(&login)) {
        return String::new();
    }
    login
}

/// What the records say. `as_moved`: workspaces whose grant counts as on its
/// own role, on record or not (about to be recorded, or about to move).
pub(super) fn wanted(row: &DbRow, as_moved: &[String]) -> Result<Wanted, OpsError> {
    // Read before the records' lock is taken here.
    let own = own_roles(row)?;
    let joined_to = |group: &str| own.joined().iter().filter(|(m, _)| *m == pg_name(group)).map(|(_, r)| r.clone()).collect::<Vec<_>>();
    let h = k2_core::db::shared();
    let conn = h.lock();
    let mut ids: Vec<String> = grants_for(&conn, &row.id)
        .into_iter()
        .map(|g| g.project_id)
        .collect();
    for p in as_moved {
        if !ids.contains(p) {
            ids.push(p.clone());
        }
    }
    let moved = super::moved::of(&conn, &row.id)?;
    let stays = |p: &String| !moved.contains(p) && !as_moved.contains(p);
    let unmoved: Vec<String> = ids.iter().filter(|p| stays(p)).map(|p| default_agent_role(p)).collect();
    let shared: Vec<(String, String)> = ids
        .into_iter()
        .map(|p| (default_agent_role(&p), p))
        .map(|(l, p)| (p, l))
        .collect();
    let read = |e: rusqlite::Error| OpsError::Engine(format!("read App connections: {e}"));
    let mut st = conn
        .prepare("SELECT DISTINCT group_role, inherit_from, login_role FROM app_db_connections WHERE database_name = ?1 AND kind = 'box' ORDER BY 1, 2")
        .map_err(read)?;
    let rows = st
        .query_map([&row.name], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
        })
        .map_err(read)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(read)?;
    let mut each: Vec<(String, String, Vec<String>)> = Vec::new();
    for (group, from, login) in rows {
        match each.iter_mut().find(|(g, f, _)| *g == group && *f == from) {
            Some((_, _, logins)) => logins.push(login),
            None => each.push((group, from, vec![login])),
        }
    }
    let apps = each
        .into_iter()
        .map(|(group, from, logins)| {
            let from = if pg_name(&from) == agent_of(&row.name) {
                Some(agent_of(&row.name))
            } else {
                let role = |p: &str| group_role(&row.name, p);
                shared.iter().find(|(p, l)| *l == from || role(p) == from).map(|(p, l)| if stays(p) { l.clone() } else { role(p) })
            };
            // What its agent joined it to (`db role join app:<app> <role>`).
            let also = joined_to(&group);
            App { group, from, logins, also }
        })
        .collect();
    Ok(Wanted {
        shared,
        acts_as: unmoved.clone(),
        unmoved,
        apps,
        own,
    })
}

/// The roles of the recorded grants, made when missing.
pub(super) fn creates(db: &str, w: &Wanted) -> Vec<String> {
    w.shared.iter().map(|(project, _)| create_sql(&group_role(db, project))).collect()
}

/// Every role the records give a place on `db`: each workspace it is shared
/// with, its grant's role, and the Apps that use one of those or the
/// database's own login.
pub(super) fn recorded_roles(db: &str, w: &Wanted) -> Vec<String> {
    let shared = w.shared.iter().flat_map(|(p, login)| [pg_name(login), group_role(db, p)]);
    let apps = w.apps.iter().filter(|a| a.from.is_some()).flat_map(|a| std::iter::once(&a.group).chain(&a.logins).map(|r| pg_name(r)));
    shared.chain(apps).collect()
}

/// Each workspace's login uses its grant's role, and the migrator may act
/// as it: exactly so, whatever was granted before and by whom. No other role
/// K2 makes is a member of it. A role of that name that is something else is
/// an error.
pub(super) fn join_sql(db: &str, w: &Wanted) -> Result<String, OpsError> {
    let mig = migrator_of(db);
    let k2 = super::settle::k2_role_sql("pg_catalog.pg_get_userbyid(x.member)")?;
    let mut body = String::new();
    for (project, login) in &w.shared {
        let g = group_role(db, project);
        let mut known = vec![pg_quote_literal(login), pg_quote_literal(&mig)];
        known.extend(w.apps.iter().map(|a| pg_quote_literal(&a.group)));
        body.push_str(&format!(
            "FOR m IN SELECT pg_catalog.pg_get_userbyid(x.member) AS mem, pg_catalog.pg_get_userbyid(x.grantor) AS gby FROM pg_catalog.pg_auth_members x \
             WHERE pg_catalog.pg_get_userbyid(x.roleid) = {gl} AND pg_catalog.pg_get_userbyid(x.member) <> ALL (ARRAY[{known}]::pg_catalog.text[]) AND {k2} LOOP\n\
             EXECUTE pg_catalog.format('REVOKE %I FROM %I GRANTED BY %I CASCADE', {gl}, m.mem, m.gby);\n\
             END LOOP;\n\
             IF EXISTS (SELECT 1 FROM pg_catalog.pg_roles r WHERE r.rolname = {gl} AND (r.rolcanlogin OR r.rolsuper OR r.rolcreatedb OR r.rolcreaterole \
             OR r.rolreplication OR r.rolbypassrls OR EXISTS (SELECT 1 FROM pg_catalog.pg_auth_members x WHERE x.member = r.oid) \
             OR EXISTS (SELECT 1 FROM pg_catalog.pg_auth_members x JOIN pg_catalog.pg_roles o ON o.oid = x.member WHERE x.roleid = r.oid \
             AND o.rolname <> ALL (ARRAY[{known}]::pg_catalog.text[])))) THEN\n\
             RAISE EXCEPTION 'role % is not this database''s grant role', {gl};\n\
             END IF;\n\
             {left}\
             GRANT {g} TO {l} WITH INHERIT TRUE, SET FALSE;\n\
             GRANT {g} TO {m} WITH INHERIT FALSE, SET TRUE;\n",
            gl = pg_quote_literal(&g),
            g = pg_quote_ident(&g),
            l = pg_quote_ident(login),
            m = pg_quote_ident(&mig),
            known = known.join(", "),
            left = leave(login, &format!("r.rolname = {}", pg_quote_literal(&g))) + &leave(&mig, &format!("r.rolname = {}", pg_quote_literal(&g))),
        ));
    }
    Ok(in_do(&body))
}

/// What nobody is a member of, then what the records say: the
/// migrator of no login but the database's own and those of grants that are
/// still on one ([`super::moved`]), an App's group of what it
/// uses, the bind role and what else is recorded for it. `all` (after a
/// restore or a switch): and no role K2 makes reaches this database's roles
/// by any way the records don't have ([`cut_sql`]).
pub(super) fn leave_sql(db: &str, w: &Wanted, all: bool) -> Result<String, OpsError> {
    let (mig, agent) = (migrator_of(db), agent_of(db));
    let own = w.own.literals();
    let may: Vec<String> = own.into_iter().chain(w.acts_as.iter().map(|l| pg_quote_literal(l))).collect();
    // Only K2's logins: one made by hand stays the owner's arrangement, and
    // `db doctor` names it.
    let mut body = leave(&mig, &format!("r.rolcanlogin AND r.rolname <> ALL (ARRAY[{}]::pg_catalog.text[]) AND {}", may.join(", "), super::settle::k2_role_sql("r.rolname")?));
    for l in &w.unmoved {
        body.push_str(&format!(
            "IF EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = {ll}) AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_auth_members x WHERE pg_catalog.pg_get_userbyid(x.roleid) = {ll} AND pg_catalog.pg_get_userbyid(x.member) = {ml}) THEN\n\
             GRANT {l} TO {m} WITH INHERIT FALSE, SET TRUE;\nEND IF;\n",
            ll = pg_quote_literal(l),
            ml = pg_quote_literal(&mig),
            l = pg_quote_ident(l),
            m = pg_quote_ident(&mig),
        ));
    }
    for a in &w.apps {
        // An App of a grant still on its login stays as it is.
        if !all && a.from.as_ref().is_some_and(|f| w.unmoved.contains(f)) {
            continue;
        }
        let also: Vec<String> = a.also.iter().map(|r| pg_quote_literal(r)).collect();
        body.push_str(&leave(&a.group, &format!("r.rolname <> ALL (ARRAY[{}]::pg_catalog.text[])", also.join(", "))));
        let Some(from) = &a.from else { continue };
        body.push_str(&format!(
            "IF EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = {gl}) AND EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = {fl}) THEN\n\
             GRANT {f} TO {g} WITH INHERIT TRUE, SET FALSE;\nEND IF;\n",
            gl = pg_quote_literal(&a.group),
            fl = pg_quote_literal(from),
            f = pg_quote_ident(from),
            g = pg_quote_ident(&a.group),
        ));
        if let Some(b) = w.own.bind().filter(|_| *from == agent) {
            body.push_str(&app_bind_sql(&a.group, b));
        }
    }
    if all {
        body.push_str(&cut_sql(db, w)?);
    }
    Ok(in_do(&body))
}

/// No role K2 makes reaches a role of this database but as the records have
/// it: not directly, and not through roles made by hand. Only the place of
/// K2's role goes; what is between roles made by hand stays. The database's
/// own roles, its migrator aside, may be members of what they like but
/// `service_role`, which is the Supabase layer's login's alone. The bind
/// role is one of them only while it has no power of Postgres's own.
fn cut_sql(db: &str, w: &Wanted) -> Result<String, OpsError> {
    let k2 = |n: &str| super::settle::k2_role_sql(n);
    let (mig, agent) = (migrator_of(db), agent_of(db));
    let grants: Vec<String> = w.shared.iter().map(|(p, _)| group_role(db, p)).collect();
    let lits = |v: &[String]| v.iter().map(|r| pg_quote_literal(&pg_name(r))).collect::<Vec<_>>().join(", ");
    let mut body = String::new();
    let own: Vec<String> = w.own.names().to_vec();
    if let Some(b) = w.own.bind() {
        for m in std::iter::once(&agent).chain(w.apps.iter().map(|a| &a.group)) {
            body.push_str(&format!("IF EXISTS ({}) THEN\n{}END IF;\n", power_sql(b), leave(m, &format!("r.rolname = {}", pg_quote_literal(b)))));
        }
    }
    // The migrator: its database's login, the grants' roles, and what isn't K2's.
    let may: Vec<String> = own.iter().chain(&grants).chain(&w.acts_as).cloned().collect();
    body.push_str(&leave(&mig, &format!("{} AND r.rolname NOT IN ('anon', 'authenticated') AND r.rolname <> ALL (ARRAY[{}]::pg_catalog.text[])", k2("r.rolname")?, lits(&may))));
    let bind: Vec<String> = w.own.bind().map(str::to_string).into_iter().collect();
    let apps: Vec<String> = w.apps.iter().map(|a| a.group.clone()).collect();
    let reached: Vec<String> = own.iter().chain(&bind).chain([&mig]).chain(&grants).chain(&apps).cloned().collect();
    let skip: Vec<String> = own.iter().chain([&mig]).cloned().collect();
    let mut pairs: Vec<(String, String)> = w.shared.iter().map(|(p, l)| (l.clone(), group_role(db, p))).collect();
    for a in &w.apps {
        let b = bind.iter().filter(|_| a.from.as_deref() == Some(agent.as_str()));
        pairs.extend(a.from.iter().chain(&a.also).chain(b).map(|r| (a.group.clone(), r.clone())));
        pairs.extend(a.logins.iter().map(|l| (l.clone(), a.group.clone())));
    }
    // What the agent joined to its roles stays.
    pairs.extend(w.own.joined().iter().cloned());
    let pairs: Vec<String> = [(String::new(), String::new())].iter().chain(&pairs).map(|(m, r)| format!("({}, {})", pg_quote_literal(&pg_name(m)), pg_quote_literal(&pg_name(r)))).collect();
    let (layer_logins, migrators) = super::settle::layer_members()?;
    body.push_str(&format!(
        "FOR m IN WITH RECURSIVE reach(oid) AS (\n\
           SELECT r.oid FROM pg_catalog.pg_roles r WHERE r.rolname = ANY (ARRAY[{reached}]::pg_catalog.text[]) OR {made}\n\
             OR (r.rolname IN ('anon', 'authenticated', 'service_role') AND EXISTS (SELECT 1 FROM pg_catalog.pg_namespace n WHERE n.nspname = 'auth' AND {ours}))\n\
           UNION SELECT x.member FROM pg_catalog.pg_auth_members x JOIN reach ON x.roleid = reach.oid JOIN pg_catalog.pg_roles r ON r.oid = x.member\n\
             WHERE NOT r.rolsuper AND NOT {k2r} AND r.rolname <> ALL (ARRAY[{skip}]::pg_catalog.text[]))\n\
         SELECT g.rolname AS grp, r.rolname AS mem, pg_catalog.pg_get_userbyid(x.grantor) AS gby FROM pg_catalog.pg_auth_members x\n\
           JOIN reach ON reach.oid = x.roleid JOIN pg_catalog.pg_roles g ON g.oid = x.roleid JOIN pg_catalog.pg_roles r ON r.oid = x.member\n\
         WHERE NOT r.rolsuper AND {k2r} AND (g.rolname = 'service_role' OR r.rolname <> ALL (ARRAY[{skip}]::pg_catalog.text[]))\n\
           AND NOT EXISTS (SELECT 1 FROM (VALUES {pairs}) v(mem, grp) WHERE v.mem = r.rolname AND v.grp = g.rolname)\n\
           AND NOT (g.rolname IN ('anon', 'authenticated', 'service_role') AND (r.rolname = ANY ({layer_logins}) OR (g.rolname <> 'service_role' AND r.rolname = ANY ({migrators}))))\n\
         LOOP\n\
         EXECUTE pg_catalog.format('REVOKE %I FROM %I GRANTED BY %I CASCADE', m.grp, m.mem, m.gby);\n\
         END LOOP;\n",
        reached = lits(&reached),
        made = w.own.made_sql("r.rolname"),
        skip = lits(&skip),
        ours = super::settle::k2_schema_sql(),
        k2r = k2("r.rolname")?,
        pairs = pairs.join(", "),
    ));
    Ok(body)
}

/// Before a restore: the migrator, who does it, is a member of its
/// database's own roles, the recorded grants' and roles made by hand.
pub(super) fn migrator_alone(ops: &dyn SystemOps, row: &DbRow, cl: &Cluster) -> Result<(), OpsError> {
    let w = wanted(row, &[])?;
    // Never a role the agent made: those are spared only by what they are.
    let mut may: Vec<String> = w.own.names().iter().map(|n| pg_quote_literal(n)).collect();
    may.extend(w.acts_as.iter().map(|l| pg_quote_literal(l)));
    may.extend(w.shared.iter().map(|(p, _)| pg_quote_literal(&group_role(&row.name, p))));
    may.extend(["'anon'".into(), "'authenticated'".into()]);
    let which = format!("{} AND r.rolname <> ALL (ARRAY[{}]::pg_catalog.text[])", super::settle::k2_role_sql("r.rolname")?, may.join(", "));
    su_psql(ops, cl, "postgres", &STOP, Some(in_do(&leave(&migrator_of(&row.name), &which)).as_bytes())).map(|_| ())
}

fn in_do(body: &str) -> String {
    if body.is_empty() {
        return String::new();
    }
    format!("DO $k2grp$\nDECLARE\n  m record;\nBEGIN\n{body}END\n$k2grp$;\n")
}

/// The superuser SQL behind [`settle_roles`].
fn roles_sql(db: &str, w: &Wanted) -> Result<String, OpsError> {
    Ok(format!("{}{}{}", creates(db, w).concat(), join_sql(db, w)?, leave_sql(db, w, false)?))
}

/// `SELECT` of what makes `role` too powerful for a bind role, a line each
/// after `power: `, its own or through any membership: Postgres's own
/// powers, a login or a grant (those reach another database), a role
/// [`super::settle::k2_role_sql`] says is K5's (an inspect role and those
/// agents made included, by their marks), the Supabase layer's roles and the
/// server's. Nothing: it is fine. Records that can't be read count as too
/// powerful.
pub(super) fn power_sql(role: &str) -> String {
    let k2 = super::settle::k2_role_sql("r.rolname").unwrap_or_else(|_| "true".into());
    format!(
        "WITH RECURSIVE up(oid) AS (SELECT oid FROM pg_catalog.pg_roles WHERE rolname = {} \
         UNION SELECT via.roleid FROM pg_catalog.pg_auth_members via JOIN up ON via.member = up.oid) \
         SELECT 'power: ' || r.rolname || ': ' || w.what FROM pg_catalog.pg_roles r JOIN up ON up.oid = r.oid CROSS JOIN LATERAL (VALUES \
         (r.rolname LIKE E'pg\\\\_%', 'a role of Postgres''s own'), (r.rolsuper, 'SUPERUSER'), (r.rolcreaterole, 'CREATEROLE'), \
         (r.rolreplication, 'REPLICATION'), (r.rolbypassrls, 'BYPASSRLS'), (r.rolcreatedb, 'CREATEDB'), \
         (r.rolcanlogin, 'a login'), (r.rolname ~ '__ws_[0-9a-f]{{10}}$', 'another database''s grant'), \
         ({k2}, {made}), (r.rolname IN ('anon', 'authenticated', 'service_role'), 'a role of the Supabase layer'), \
         (r.rolname LIKE E'k2\\\\_%', 'a role of the server')) AS w(has, what) WHERE w.has ORDER BY 1",
        pg_quote_literal(role),
        made = pg_quote_literal(&format!("a role {PRODUCT_NAME} made")),
    )
}

/// Inside a `DO` block: the role tables held until the statement ends, so
/// what is looked at is what is granted.
pub(super) const HOLD_ROLES: &str = "PERFORM pg_catalog.set_config('lock_timeout', '10s', true);\n\
     LOCK TABLE pg_catalog.pg_authid, pg_catalog.pg_auth_members, pg_catalog.pg_shdescription IN SHARE ROW EXCLUSIVE MODE;\n";

/// The bind role of a database's own login, granted again: not when the
/// role is one [`power_sql`] names (it keeps what it has).
pub(super) fn keep_bind_sql(bind: &str, agent: &str) -> String {
    format!(
        "DO $k2grp$ BEGIN {HOLD_ROLES}IF NOT EXISTS ({}) THEN GRANT {} TO {}; END IF; END $k2grp$;",
        power_sql(bind),
        pg_quote_ident(bind),
        pg_quote_ident(agent)
    )
}

/// An App on a database with a bind role may `SET ROLE` to it, as its
/// workspace's own sessions do. Inside a `DO` block.
fn app_bind_sql(app_group: &str, bind: &str) -> String {
    format!(
        "IF EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = {gl}) AND EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = {bl} AND NOT rolcanlogin) AND NOT EXISTS ({power}) THEN\n\
         GRANT {b} TO {g} WITH INHERIT FALSE, SET TRUE;\nEND IF;\n",
        gl = pg_quote_literal(app_group),
        bl = pg_quote_literal(bind),
        power = power_sql(bind),
        b = pg_quote_ident(bind),
        g = pg_quote_ident(app_group),
    )
}

/// The bind role, when `row`'s database has one, for an App just connected
/// (`app_group`) with the database's own login's rights.
pub(super) fn bind_app(ops: &dyn SystemOps, row: &DbRow, app_group: &str) -> Result<(), OpsError> {
    let Some(b) = row
        .bind_role
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty())
    else {
        return Ok(());
    };
    if K2Roles::load()?.keeps(b) {
        return Ok(());
    }
    let sql = format!(
        "DO $k2grp$ BEGIN\n{HOLD_ROLES}{}END $k2grp$;\n",
        app_bind_sql(app_group, b)
    );
    su_psql(
        ops,
        &cluster_of_row(row)?,
        "postgres",
        &STOP,
        Some(sql.as_bytes()),
    )?;
    Ok(())
}

/// Make the grants' roles and every membership on `row`'s database what
/// the server records (`joining`: a workspace about to be recorded). Runs
/// as the superuser; a second run changes nothing.
pub(crate) fn settle_roles(
    ops: &dyn SystemOps,
    row: &DbRow,
    joining: &[String],
) -> Result<(), OpsError> {
    settle_wanted(ops, row, &wanted(row, joining)?)?;
    let back = apps_back_sql(&row.name, joining)?;
    if back.is_empty() {
        return Ok(());
    }
    su_psql(ops, &cluster_of_row(row)?, "postgres", &STOP, Some(back.as_bytes())).map(|_| ())
}

/// A workspace granted the database (again): the Apps on record that use its
/// grant may connect, as they could before a revoke closed it for them.
fn apps_back_sql(db: &str, joining: &[String]) -> Result<String, OpsError> {
    if joining.is_empty() {
        return Ok(String::new());
    }
    let via: Vec<String> = joining.iter().flat_map(|p| [login_of(db, p), group_role(db, p)]).collect();
    let h = k2_core::db::shared();
    let conn = h.lock();
    let read = |e: rusqlite::Error| OpsError::Engine(format!("read App connections: {e}"));
    let mut st = conn
        .prepare("SELECT DISTINCT group_role, inherit_from FROM app_db_connections WHERE database_name = ?1 AND kind = 'box'")
        .map_err(read)?;
    let groups: Vec<String> = st
        .query_map([db], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(read)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(read)?
        .into_iter()
        .filter(|(_, from)| via.contains(from))
        .map(|(g, _)| g)
        .collect();
    let body: String = groups
        .iter()
        .map(|g| {
            format!(
                "IF EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = {gl}) THEN EXECUTE pg_catalog.format('GRANT CONNECT ON DATABASE %I TO %I', {dl}, {gl}); END IF;\n",
                gl = pg_quote_literal(g),
                dl = pg_quote_literal(db),
            )
        })
        .collect();
    Ok(if body.is_empty() { body } else { in_do(&body) })
}

fn settle_wanted(ops: &dyn SystemOps, row: &DbRow, w: &Wanted) -> Result<(), OpsError> {
    for (project, _) in &w.shared {
        refuse_dangerous_role_sql_compat(&create_sql(&group_role(&row.name, project)))?;
    }
    let sql = roles_sql(&row.name, w)?;
    su_psql(
        ops,
        &cluster_of_row(row)?,
        "postgres",
        &STOP,
        Some(sql.as_bytes()),
    )
    .map(|_| ())
}

/// As the migrator, before the privilege sync of one grant: what its
/// workspace's login holds directly (an App's own migration may grant it
/// there) goes to the grant's role instead. `write`
/// and `limited`: the grant. A limited grant carries nothing: the sync
/// gives it its tables. A policy for the login is for the role too, so it
/// still applies on the App-session lane.
///
/// It only gives. What the logins held goes after every grant has its own
/// ([`let_go_sql`]).
pub(super) fn carry_sql(
    login: &str,
    group: &str,
    write: bool,
    limited: bool,
) -> String {
    format!(
        "DO $k2carry$\n\
         DECLARE\n\
           l pg_catalog.oid := (SELECT oid FROM pg_catalog.pg_roles WHERE rolname = {ll});\n\
           g pg_catalog.oid := (SELECT oid FROM pg_catalog.pg_roles WHERE rolname = {gl});\n\
           r record;\n\
           what text;\n\
         BEGIN\n\
           IF l IS NULL OR g IS NULL THEN RETURN; END IF;\n\
           FOR r IN\n\
             SELECT n.nspname AS sch, c.relname AS rel, c.relkind AS kind, x.priv, x.col,\n\
               {keep} AND NOT (n.nspname = 'public' AND c.relname LIKE E'\\\\_k2\\\\_%') AND ({write} OR NOT EXISTS (\n\
                 SELECT 1 FROM pg_catalog.pg_default_acl d CROSS JOIN LATERAL pg_catalog.aclexplode(d.defaclacl) a\n\
                 WHERE d.defaclnamespace = n.oid AND d.defaclobjtype = 'r' AND a.grantee = l AND a.privilege_type = 'INSERT')) AS keep\n\
             FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace\n\
             CROSS JOIN LATERAL (\n\
               SELECT a.privilege_type AS priv, NULL::text AS col FROM pg_catalog.aclexplode(c.relacl) a WHERE a.grantee = l\n\
               UNION ALL SELECT a.privilege_type, t.attname::text FROM pg_catalog.pg_attribute t CROSS JOIN LATERAL pg_catalog.aclexplode(t.attacl) a\n\
                 WHERE t.attrelid = c.oid AND NOT t.attisdropped AND a.grantee = l) x\n\
             WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f', 'S') AND pg_catalog.pg_get_userbyid(c.relowner) = current_user AND {ours}\n\
           LOOP\n\
             what := CASE WHEN r.kind = 'S' THEN 'SEQUENCE' ELSE 'TABLE' END;\n\
             IF r.keep AND r.col IS NULL THEN\n\
               EXECUTE pg_catalog.format('GRANT %s ON %s %I.%I TO %I', r.priv, what, r.sch, r.rel, {gl});\n\
             ELSIF r.keep THEN\n\
               EXECUTE pg_catalog.format('GRANT %s (%I) ON TABLE %I.%I TO %I', r.priv, r.col, r.sch, r.rel, {gl});\n\
             END IF;\n\
           END LOOP;\n\
           FOR r IN\n\
             SELECT n.nspname AS sch, a.privilege_type AS priv FROM pg_catalog.pg_namespace n CROSS JOIN LATERAL pg_catalog.aclexplode(n.nspacl) a\n\
             WHERE a.grantee = l AND (pg_catalog.pg_get_userbyid(n.nspowner) = current_user OR n.nspname = 'public')\n\
           LOOP\n\
             IF {keep} AND r.priv <> 'USAGE' THEN\n\
               EXECUTE pg_catalog.format('GRANT %s ON SCHEMA %I TO %I', r.priv, r.sch, {gl});\n\
             END IF;\n\
           END LOOP;\n\
           FOR r IN\n\
             SELECT p.oid::pg_catalog.regprocedure::text AS sig FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace CROSS JOIN LATERAL pg_catalog.aclexplode(p.proacl) a\n\
             WHERE a.grantee = l AND pg_catalog.pg_get_userbyid(p.proowner) = current_user AND {ours}\n\
           LOOP\n\
             IF {keep} THEN EXECUTE pg_catalog.format('GRANT EXECUTE ON ROUTINE %s TO %I', r.sig, {gl}); END IF;\n\
           END LOOP;\n\
           FOR r IN\n\
             SELECT p.polname AS pol, n.nspname AS sch, c.relname AS rel,\n\
               (SELECT pg_catalog.string_agg(pg_catalog.quote_ident(pg_catalog.pg_get_userbyid(o)), ', ') FROM pg_catalog.unnest(p.polroles) o) AS who\n\
             FROM pg_catalog.pg_policy p JOIN pg_catalog.pg_class c ON c.oid = p.polrelid JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace\n\
             WHERE l = ANY (p.polroles) AND NOT g = ANY (p.polroles) AND NOT (0::pg_catalog.oid = ANY (p.polroles)) AND pg_catalog.pg_get_userbyid(c.relowner) = current_user\n\
           LOOP\n\
             EXECUTE pg_catalog.format('ALTER POLICY %I ON %I.%I TO %s, %I', r.pol, r.sch, r.rel, r.who, {gl});\n\
           END LOOP;\n\
         END\n\
         $k2carry$;\n",
        ll = pg_quote_literal(login),
        gl = pg_quote_literal(group),
        keep = !limited,
        ours = format!("NOT {}", super::settle::k2_schema_sql()),
    )
}

/// As the migrator, before [`let_go_sql`]: whoever has a right from `login`
/// gets the same one from the owner, so it doesn't go with the login's. A
/// role made by hand keeps what it had.
pub(super) fn hand_on_sql(login: &str) -> String {
    format!(
        "DO $k2carry$\n\
         DECLARE\n\
           l pg_catalog.oid := (SELECT oid FROM pg_catalog.pg_roles WHERE rolname = {ll});\n\
           r record;\n\
         BEGIN\n\
           FOR r IN\n\
             SELECT DISTINCT pg_catalog.format('GRANT %s%s ON %s TO %s%s', x.priv, CASE WHEN x.col IS NULL THEN '' ELSE pg_catalog.format(' (%I)', x.col) END, x.obj,\n\
               CASE WHEN x.grantee = 0 THEN 'PUBLIC' ELSE pg_catalog.quote_ident(pg_catalog.pg_get_userbyid(x.grantee)) END, CASE WHEN x.may THEN ' WITH GRANT OPTION' ELSE '' END) AS give\n\
             FROM (\n\
               SELECT pg_catalog.format('%s %I.%I', CASE WHEN c.relkind = 'S' THEN 'SEQUENCE' ELSE 'TABLE' END, n.nspname, c.relname) AS obj, NULL::text AS col, a.privilege_type AS priv, a.grantee, a.is_grantable AS may\n\
               FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace CROSS JOIN LATERAL pg_catalog.aclexplode(c.relacl) a\n\
               WHERE a.grantor = l AND pg_catalog.pg_get_userbyid(c.relowner) = current_user AND {ours}\n\
               UNION ALL SELECT pg_catalog.format('TABLE %I.%I', n.nspname, c.relname), t.attname::text, a.privilege_type, a.grantee, a.is_grantable\n\
               FROM pg_catalog.pg_attribute t JOIN pg_catalog.pg_class c ON c.oid = t.attrelid JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace CROSS JOIN LATERAL pg_catalog.aclexplode(t.attacl) a\n\
               WHERE a.grantor = l AND NOT t.attisdropped AND pg_catalog.pg_get_userbyid(c.relowner) = current_user AND {ours}\n\
               UNION ALL SELECT pg_catalog.format('SCHEMA %I', n.nspname), NULL, a.privilege_type, a.grantee, a.is_grantable\n\
               FROM pg_catalog.pg_namespace n CROSS JOIN LATERAL pg_catalog.aclexplode(n.nspacl) a\n\
               WHERE a.grantor = l AND (pg_catalog.pg_get_userbyid(n.nspowner) = current_user OR n.nspname = 'public') AND {ours}\n\
               UNION ALL SELECT pg_catalog.concat('ROUTINE ', p.oid::pg_catalog.regprocedure), NULL, a.privilege_type, a.grantee, a.is_grantable\n\
               FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace CROSS JOIN LATERAL pg_catalog.aclexplode(p.proacl) a\n\
               WHERE a.grantor = l AND pg_catalog.pg_get_userbyid(p.proowner) = current_user AND {ours}) x\n\
           LOOP\n\
             EXECUTE r.give;\n\
           END LOOP;\n\
         END\n\
         $k2carry$;\n",
        ll = pg_quote_literal(login),
        ours = format!("NOT {}", super::settle::k2_schema_sql()),
    )
}

/// As the superuser: a policy for `login` is for its grant's role too, on
/// every table ([`carry_sql`] can't on one that isn't the migrator's).
pub(super) fn policies_sql(login: &str, group: &str) -> String {
    format!(
        "DO $k2carry$ DECLARE r record; l pg_catalog.oid := (SELECT oid FROM pg_catalog.pg_roles WHERE rolname = {ll}); g pg_catalog.oid := (SELECT oid FROM pg_catalog.pg_roles WHERE rolname = {gl}); BEGIN\n\
         FOR r IN SELECT p.polname AS pol, n.nspname AS sch, c.relname AS rel,\n\
             (SELECT pg_catalog.string_agg(pg_catalog.quote_ident(pg_catalog.pg_get_userbyid(o)), ', ') FROM pg_catalog.unnest(p.polroles) o) AS who\n\
           FROM pg_catalog.pg_policy p JOIN pg_catalog.pg_class c ON c.oid = p.polrelid JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace\n\
           WHERE l = ANY (p.polroles) AND g IS NOT NULL AND NOT g = ANY (p.polroles) AND NOT (0::pg_catalog.oid = ANY (p.polroles)) LOOP\n\
         EXECUTE pg_catalog.format('ALTER POLICY %I ON %I.%I TO %s, %I', r.pol, r.sch, r.rel, r.who, {gl});\n\
         END LOOP; END $k2carry$;\n",
        ll = pg_quote_literal(login),
        gl = pg_quote_literal(group),
    )
}

/// As the superuser, at a start: what `login` made itself stays its own, and
/// its grant's role may use it as it does. What `login` may do with a thing
/// that is another role's, not the migrator's ([`carry_sql`] has those), its
/// grant's role may too, and so with the kinds [`carry_sql`] doesn't look at
/// (types, large objects, foreign servers, languages), whoever's they are. So
/// its Apps lose nothing, whatever the grant says: a limit is about the
/// migrator's tables.
pub(super) fn reach_sql(db: &str, login: &str, group: &str) -> String {
    let ours = super::settle::k2_schema_sql();
    let rel = "pg_catalog.format('%s %I.%I', CASE WHEN c.relkind = 'S' THEN 'SEQUENCE' ELSE 'TABLE' END, n.nspname, c.relname)";
    let user = format!("n.nspname NOT LIKE E'pg\\\\_%' AND n.nspname <> 'information_schema' AND NOT {ours}");
    format!(
        "DO $k2carry$ DECLARE r record; l pg_catalog.oid := (SELECT oid FROM pg_catalog.pg_roles WHERE rolname = {ll}); m pg_catalog.oid := (SELECT oid FROM pg_catalog.pg_roles WHERE rolname = {ml}); BEGIN\n\
         IF l IS NULL THEN RETURN; END IF;\n\
         FOR r IN\n\
           SELECT DISTINCT x.what, x.priv FROM (\n\
             SELECT {rel} AS what, c.relowner AS owner, 'ALL'::pg_catalog.text AS priv FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f', 'S') AND c.relowner = l AND {user}\n\
             UNION ALL SELECT {rel}, c.relowner, a.privilege_type FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace CROSS JOIN LATERAL pg_catalog.aclexplode(c.relacl) a WHERE a.grantee = l AND {user}\n\
             UNION ALL SELECT {rel}, c.relowner, pg_catalog.format('%s (%I)', a.privilege_type, t.attname) FROM pg_catalog.pg_attribute t JOIN pg_catalog.pg_class c ON c.oid = t.attrelid JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace CROSS JOIN LATERAL pg_catalog.aclexplode(t.attacl) a WHERE a.grantee = l AND NOT t.attisdropped AND {user}\n\
             UNION ALL SELECT pg_catalog.format('SCHEMA %I', n.nspname), n.nspowner, 'ALL' FROM pg_catalog.pg_namespace n WHERE n.nspowner = l AND {user}\n\
             UNION ALL SELECT pg_catalog.format('SCHEMA %I', n.nspname), n.nspowner, a.privilege_type FROM pg_catalog.pg_namespace n CROSS JOIN LATERAL pg_catalog.aclexplode(n.nspacl) a WHERE a.grantee = l AND n.nspname <> 'public' AND {user}\n\
             UNION ALL SELECT pg_catalog.concat('ROUTINE ', p.oid::pg_catalog.regprocedure), p.proowner, 'ALL' FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace WHERE p.proowner = l AND {user}\n\
             UNION ALL SELECT pg_catalog.concat('ROUTINE ', p.oid::pg_catalog.regprocedure), p.proowner, a.privilege_type FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace CROSS JOIN LATERAL pg_catalog.aclexplode(p.proacl) a WHERE a.grantee = l AND {user}\n\
             UNION ALL SELECT pg_catalog.format('LARGE OBJECT %s', o.oid), o.lomowner, 'ALL' FROM pg_catalog.pg_largeobject_metadata o WHERE o.lomowner = l\n\
             UNION ALL SELECT o.what, 0::pg_catalog.oid, a.privilege_type FROM ({objects}) o CROSS JOIN LATERAL pg_catalog.aclexplode(o.acl) a WHERE a.grantee = l AND o.what ~ '^(TYPE|LANGUAGE|FOREIGN DATA WRAPPER|FOREIGN SERVER|LARGE OBJECT) ') x\n\
           WHERE x.owner <> m\n\
         LOOP\n\
           EXECUTE pg_catalog.format('GRANT %s ON %s TO %I', r.priv, r.what, {gl});\n\
         END LOOP; END $k2carry$;\n",
        objects = super::settle::objects_sql(),
        ll = pg_quote_literal(login),
        ml = pg_quote_literal(&migrator_of(db)),
        gl = pg_quote_literal(group),
    )
}

/// As the migrator, after [`carry_sql`] for every grant: what `login` still
/// holds itself on the migrator's own goes. Without `cascade` a right it
/// passed on is an error of Postgres's.
pub(super) fn let_go_sql(login: &str, cascade: bool) -> String {
    format!(
        "DO $k2carry$\n\
         DECLARE\n\
           l pg_catalog.oid := (SELECT oid FROM pg_catalog.pg_roles WHERE rolname = {ll});\n\
           r record;\n\
         BEGIN\n\
           IF l IS NULL THEN RETURN; END IF;\n\
           FOR r IN\n\
             SELECT pg_catalog.format('%s %I.%I', CASE WHEN c.relkind = 'S' THEN 'SEQUENCE' ELSE 'TABLE' END, n.nspname, c.relname) AS what\n\
             FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace\n\
             WHERE pg_catalog.pg_get_userbyid(c.relowner) = current_user AND {ours} AND (EXISTS (SELECT 1 FROM pg_catalog.aclexplode(c.relacl) a WHERE a.grantee = l)\n\
               OR EXISTS (SELECT 1 FROM pg_catalog.pg_attribute t CROSS JOIN LATERAL pg_catalog.aclexplode(t.attacl) a WHERE t.attrelid = c.oid AND a.grantee = l))\n\
             UNION ALL SELECT pg_catalog.format('SCHEMA %I', n.nspname) FROM pg_catalog.pg_namespace n\n\
             WHERE (pg_catalog.pg_get_userbyid(n.nspowner) = current_user OR n.nspname = 'public') AND EXISTS (SELECT 1 FROM pg_catalog.aclexplode(n.nspacl) a WHERE a.grantee = l)\n\
             UNION ALL SELECT pg_catalog.concat('ROUTINE ', p.oid::pg_catalog.regprocedure) FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace\n\
             WHERE pg_catalog.pg_get_userbyid(p.proowner) = current_user AND {ours} AND EXISTS (SELECT 1 FROM pg_catalog.aclexplode(p.proacl) a WHERE a.grantee = l)\n\
           LOOP\n\
             EXECUTE pg_catalog.format('REVOKE ALL ON %s FROM %I{end}', r.what, {ll});\n\
           END LOOP;\n\
           FOR r IN\n\
             SELECT DISTINCT n.nspname AS sch, d.defaclobjtype AS kind FROM pg_catalog.pg_default_acl d\n\
             LEFT JOIN pg_catalog.pg_namespace n ON n.oid = d.defaclnamespace CROSS JOIN LATERAL pg_catalog.aclexplode(d.defaclacl) a\n\
             WHERE pg_catalog.pg_get_userbyid(d.defaclrole) = current_user AND a.grantee = l AND d.defaclobjtype IN ('r', 'S')\n\
           LOOP\n\
             EXECUTE pg_catalog.format('ALTER DEFAULT PRIVILEGES %s REVOKE ALL ON %s FROM %I', CASE WHEN r.sch IS NULL THEN '' ELSE pg_catalog.format('IN SCHEMA %I', r.sch) END,\n\
               CASE WHEN r.kind = 'S' THEN 'SEQUENCES' ELSE 'TABLES' END, {ll});\n\
           END LOOP;\n\
         END\n\
         $k2carry$;\n",
        end = if cascade { " CASCADE" } else { "" },
        ll = pg_quote_literal(login),
        ours = format!("NOT {}", super::settle::k2_schema_sql()),
    )
}

/// Every right `roles` have on `row`'s database, taken away, with the
/// sessions they hold there. `login` (empty: none): a workspace's login stops
/// being used by this database's migrator and Apps (it keeps its own
/// databases). `group`: its grant's role, which goes altogether, unless a
/// policy is for that role alone (then it stays, with no member and no
/// right). A right one of them passed on stops it, and the error says who
/// has it; nothing is taken then. What one of them owned is the migrator's
/// from then on: those objects are the answer.
fn shut_out(ops: &dyn SystemOps, cl: &Cluster, row: &DbRow, login: &str, group: &str) -> Result<super::settle::Said, OpsError> {
    let db = &row.name;
    // Dropped behind the server's back: only the grant's role is left, and
    // the grant must not stay on record for that.
    if super::pg_database_gone(ops, cl, db)? {
        let sql = format!("DO $k2grp$ BEGIN DROP ROLE IF EXISTS {}; EXCEPTION WHEN dependent_objects_still_exist THEN NULL; END $k2grp$;", pg_quote_ident(group));
        su_psql(ops, cl, "postgres", &STOP, Some(sql.as_bytes()))?;
        return Ok(Default::default());
    }
    let mut out = vec![pg_quote_literal(&migrator_of(db))];
    let mut app_roles: Vec<String> = Vec::new();
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        let read = |e: rusqlite::Error| OpsError::Engine(format!("read App connections: {e}"));
        let mut st = conn.prepare("SELECT DISTINCT group_role FROM app_db_connections WHERE database_name = ?1").map_err(read)?;
        let groups = st.query_map([db], |r| r.get::<_, String>(0)).map_err(read)?.collect::<rusqlite::Result<Vec<_>>>().map_err(read)?;
        out.extend(groups.iter().map(|g| pg_quote_literal(g)));
        // The Apps of this grant: they use its login or its role.
        let mut st = conn
            .prepare("SELECT group_role, login_role FROM app_db_connections WHERE database_name = ?1 AND inherit_from IN (?2, ?3)")
            .map_err(read)?;
        let apps = st
            .query_map([db, login, group], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(read)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(read)?;
        for (g, l) in apps {
            for r in [g, l] {
                if !app_roles.contains(&r) {
                    app_roles.push(r);
                }
            }
        }
    }
    let roles = [login.to_string(), group.to_string()];
    let strip = super::settle::strip_sql(db, &own_roles(row)?, &Strip::Out(roles.to_vec()), PassedOn::Refused, &[])?;
    let (ll, gl, g) = (pg_quote_literal(login), pg_quote_literal(group), pg_quote_ident(group));
    // Whoever loses the database here: the login and the grant's Apps. Their
    // sessions end before anything of theirs changes hands (a temporary
    // object of a session can't), and again after, for any that came back
    // before the door closed.
    let gone: Vec<String> = std::iter::once(login.to_string()).chain(app_roles.iter().cloned()).map(|r| pg_quote_literal(&r)).collect();
    let sessions = format!(
        "SELECT pg_catalog.count(pg_catalog.pg_terminate_backend(pid, 5000)) FROM pg_catalog.pg_stat_activity WHERE datname = {dl} AND usename = ANY (ARRAY[{gone}]::pg_catalog.text[]) AND pid <> pg_catalog.pg_backend_pid()",
        dl = pg_quote_literal(db),
        gone = gone.join(", "),
    );
    let apps_out: String = app_roles
        .iter()
        .map(|r| {
            format!(
                "IF EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = {rl}) THEN EXECUTE pg_catalog.format('REVOKE CONNECT ON DATABASE %I FROM %I', {dl}, {rl}); END IF;\n",
                rl = pg_quote_literal(r),
                dl = pg_quote_literal(db),
            )
        })
        .collect();
    let sql = format!(
        "BEGIN;\nSET LOCAL lock_timeout = '10s';\n{sessions};\n{strip}DO $k2grp$ DECLARE m record; BEGIN\n{apps_out}\
         FOR m IN SELECT pg_catalog.pg_get_userbyid(x.roleid) AS grp, pg_catalog.pg_get_userbyid(x.member) AS mem, pg_catalog.pg_get_userbyid(x.grantor) AS gby FROM pg_catalog.pg_auth_members x \
         WHERE pg_catalog.pg_get_userbyid(x.roleid) = {gl} OR (pg_catalog.pg_get_userbyid(x.roleid) = {ll} AND pg_catalog.pg_get_userbyid(x.member) = ANY (ARRAY[{out}]::pg_catalog.text[])) LOOP\n\
         EXECUTE pg_catalog.format('REVOKE %I FROM %I GRANTED BY %I CASCADE', m.grp, m.mem, m.gby);\n\
         END LOOP;\n\
         FOR m IN SELECT p.polname AS pol, n.nspname AS sch, c.relname AS rel, \
         (SELECT pg_catalog.string_agg(CASE WHEN o = 0 THEN 'PUBLIC' ELSE pg_catalog.quote_ident(pg_catalog.pg_get_userbyid(o)) END, ', ') FROM pg_catalog.unnest(p.polroles) o WHERE o = 0 OR pg_catalog.pg_get_userbyid(o) <> {gl}) AS who \
         FROM pg_catalog.pg_policy p JOIN pg_catalog.pg_class c ON c.oid = p.polrelid JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
         WHERE (SELECT r.oid FROM pg_catalog.pg_roles r WHERE r.rolname = {gl}) = ANY (p.polroles) AND pg_catalog.cardinality(p.polroles) > 1 LOOP\n\
         EXECUTE pg_catalog.format('ALTER POLICY %I ON %I.%I TO %s', m.pol, m.sch, m.rel, m.who);\n\
         END LOOP;\n\
         BEGIN DROP ROLE IF EXISTS {g}; EXCEPTION WHEN dependent_objects_still_exist THEN NULL; END;\n\
         END $k2grp$;\nCOMMIT;\n\
         SELECT pg_catalog.count(pg_catalog.pg_terminate_backend(pid)) FROM pg_catalog.pg_stat_activity WHERE datname = {dl} AND usename = ANY (ARRAY[{gone}]::pg_catalog.text[]) \
         AND NOT pg_catalog.has_database_privilege(usesysid, datid, 'CONNECT');\n{owned}",
        gone = gone.join(", "),
        out = out.join(", "),
        dl = pg_quote_literal(db),
        owned = super::settle::OWNED_LINES,
    );
    let out = su_psql(ops, cl, db, &super::settle::ROWS, Some(sql.as_bytes())).map_err(|e| super::owner_tables::passed_on(ops, cl, db, &roles, e))?;
    super::settle::read_said(&out)
}

/// A workspace's access to a database, taken away: its login's and its
/// grant's role's, and that of its Apps there. Answers what it owned there,
/// the database's own now.
pub(super) fn take_back(ops: &dyn SystemOps, row: &DbRow, project_id: &str) -> Result<super::settle::Said, OpsError> {
    shut_out(ops, &cluster_of_row(row)?, row, &login_of(&row.name, project_id), &group_role(&row.name, project_id))
}

/// After `db drop`: `DROP ROLE` of the grants' roles named like `db`'s that
/// nothing in any database depends on, but those on record for another
/// database (a long name's first 48 characters may be another's too).
pub(super) fn drop_left_over_sql(db: &str) -> Result<String, OpsError> {
    let keep: Vec<String> = {
        let h = k2_core::db::shared();
        let conn = h.lock();
        conn.prepare("SELECT d.name, g.project_id FROM sql_grants g JOIN sql_databases d ON d.id = g.database_id")
            .and_then(|mut s| s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>())
            .map_err(|e| OpsError::Engine(format!("read grants: {e}")))?
            .into_iter()
            .map(|(d, p)| pg_quote_literal(&group_role(&d, &p)))
            .collect()
    };
    Ok(format!(
        "DO $k2grp$ DECLARE m record; BEGIN\n\
         FOR m IN SELECT r.rolname AS g FROM pg_catalog.pg_roles r WHERE r.rolname LIKE {like} AND {k2} AND NOT r.rolcanlogin \
         AND r.rolname <> ALL (ARRAY[{keep}]::pg_catalog.text[]) AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_shdepend s WHERE s.refclassid = 'pg_catalog.pg_authid'::pg_catalog.regclass AND s.refobjid = r.oid) LOOP\n\
         EXECUTE pg_catalog.format('DROP ROLE %I', m.g);\n\
         END LOOP; END $k2grp$;\n",
        like = pg_quote_literal(&pattern(db)),
        k2 = super::settle::k2_role_sql("r.rolname")?,
        keep = keep.join(", "),
    ))
}

// ── the bind role ───────────────────────────────────────────────────────

/// What [`rebind`] raises, ahead of what the role can do.
const POWER: &str = "k2-bind-role-power:";

/// The bind role has powers of Postgres's own: what they are, and the way out.
fn power_refusal(row: &DbRow, role: &str, error: &str) -> OpsError {
    let why = error.split_once(POWER).map_or("", |(_, w)| w.lines().next().unwrap_or("").trim()).replace("power: ", "");
    OpsError::Refused(
        "bind_role_power",
        format!(
            "{role} can do more than a database's bind role may ({why}), so it isn't bound again. It is still bound as it was: \
             {CLI_NAME} db bind --db {} --role <new name> takes its place; nothing changed",
            row.name
        ),
    )
}

/// Give the database's login (and the Apps connected as it) the bind role
/// `new`, and take `old` away. A role that exists already is taken only
/// when it is this database's bind role now, and then only one without
/// Postgres's own powers ([`power_sql`]).
pub(super) fn rebind(ops: &dyn SystemOps, row: &DbRow, new: Option<&str>) -> Result<(), OpsError> {
    let cl = cluster_of_row(row)?;
    let agent = agent_of(&row.name);
    let old = row
        .bind_role
        .as_deref()
        .map(str::trim)
        .filter(|o| !o.is_empty() && *o != agent);
    let new = new.filter(|n| *n != agent);
    if let Some(n) = new {
        let k2 = K2Roles::load()?;
        let kept = if Some(n) == old { k2.keeps(n) } else { !k2.free_for_a_new_role(n) };
        if kept {
            return Err(OpsError::Usage(format!("bind role {n} has a name {PRODUCT_NAME} or Postgres keeps for its own roles: pick another")));
        }
        if Some(n) != old && super::pg_role_exists(ops, &cl, n)? {
            return Err(OpsError::Refused(
                "bind_role_taken",
                format!("a role named {n} exists on this server already: {CLI_NAME} db bind makes the role itself, so pick a new name; nothing changed"),
            ));
        }
    }
    let apps: Vec<String> = wanted(row, &[])?
        .apps
        .into_iter()
        .filter(|a| a.from.as_deref() == Some(agent.as_str()))
        .map(|a| a.group)
        .collect();
    let holders = || std::iter::once(agent.as_str()).chain(apps.iter().map(String::as_str));
    let mut body = String::new();
    if let Some(n) = new {
        // Made, looked at and granted in one statement that holds the role
        // tables: what was looked at is what is granted.
        body.push_str(HOLD_ROLES);
        if Some(n) != old {
            let create = super::create_nologin_role_sql(n);
            refuse_dangerous_role_sql_compat(&create)?;
            body.push_str(&format!("{create}\n"));
        }
        body.push_str(&format!(
            "SELECT pg_catalog.string_agg(p.line, '; ') INTO why FROM ({}) AS p(line);\n\
             IF why IS NOT NULL THEN RAISE EXCEPTION '{POWER} %', why; END IF;\n",
            power_sql(n)
        ));
    }
    if let Some(o) = old.filter(|o| Some(*o) != new) {
        for h in holders() {
            body.push_str(&format!(
                "FOR m IN SELECT pg_catalog.pg_get_userbyid(x.grantor) AS gby FROM pg_catalog.pg_auth_members x WHERE pg_catalog.pg_get_userbyid(x.roleid) = {ol} \
                 AND pg_catalog.pg_get_userbyid(x.member) = {hl} LOOP EXECUTE pg_catalog.format('REVOKE %I FROM %I GRANTED BY %I', {ol}, {hl}, m.gby); END LOOP;\n",
                ol = pg_quote_literal(o),
                hl = pg_quote_literal(h),
            ));
        }
    }
    if let Some(n) = new {
        body.push_str(&format!(
            "GRANT {} TO {} WITH INHERIT FALSE, SET TRUE;\n",
            pg_quote_ident(n),
            pg_quote_ident(&agent)
        ));
        for a in &apps {
            body.push_str(&app_bind_sql(a, n));
        }
    }
    if body.is_empty() {
        return Ok(());
    }
    let sql = format!("DO $k2grp$\nDECLARE\n  m record;\n  why text;\nBEGIN\n{body}END\n$k2grp$;\n");
    match su_psql(ops, &cl, "postgres", &STOP, Some(sql.as_bytes())) {
        Ok(_) => Ok(()),
        Err(OpsError::Engine(e)) if e.contains(POWER) => Err(power_refusal(row, new.unwrap_or_default(), &e)),
        // Made by someone else between the look and the statement.
        Err(OpsError::Engine(e)) if new.is_some_and(|n| Some(n) != old) && e.contains("already exists") => Err(OpsError::Refused(
            "bind_role_taken",
            format!("a role named {} exists on this server already: {CLI_NAME} db bind makes the role itself, so pick a new name; nothing changed", new.unwrap_or_default()),
        )),
        Err(e) => Err(e),
    }
}

// ── at each start ───────────────────────────────────────────────────────

/// At each start: databases that still wait for their records
/// ([`super::settle::retry`]), then [`pass`] on every other one.
pub fn boot(ops: &dyn SystemOps, secrets: &dyn SecretStore) -> Vec<String> {
    let mut lines = super::settle::retry(ops);
    lines.extend(pass(ops, secrets, &mut Default::default()));
    lines
}

/// Every active database not in `done` (by id): its logins' passwords
/// compared with the vault's ([`super::passwords::check`]), then its grants as this version keeps them. One that
/// is moving, busy or refuses now stays out of `done`, as it was, for the
/// next pass. One line per database something was said about, by a short
/// hash.
pub fn pass(ops: &dyn SystemOps, secrets: &dyn SecretStore, done: &mut std::collections::BTreeSet<String>) -> Vec<String> {
    let names: Vec<(String, String)> = {
        let h = k2_core::db::shared();
        let conn = h.lock();
        conn.prepare("SELECT id, name FROM sql_databases WHERE status = 'active' ORDER BY created_at")
            .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>())
            .unwrap_or_else(|e| {
                eprintln!("[db] read the databases: {e}");
                Vec::new()
            })
    };
    let rows: Vec<DbRow> = names
        .into_iter()
        .filter(|(id, name)| !done.contains(id) && !crate::pgmove::maint::moving(name) && !crate::pgmove::dual_k2::running(name))
        .filter_map(|(_, name)| active_row_by_name(&name).ok())
        .collect();
    if rows.is_empty() {
        return Vec::new();
    }
    let mut lines = super::passwords::check(ops, secrets, &rows);
    let mut odd_binds = Vec::new();
    // Read once; when the records can't be read, nothing is said about bind roles this time.
    let k2 = K2Roles::load().map_err(|e| eprintln!("[db] bind roles not looked at: {}", e.hint())).ok();
    for row in &rows {
        let id = crate::stale_sweep::role_hash(&row.name);
        if !matches!(super::settle::waits(&row.id), Ok(None)) {
            continue;
        }
        let Ok(_busy) = crate::switch::DbBusy::take(&row.name) else {
            eprintln!("[db] {}: its grants are looked at at the next try; another change is running", row.name);
            continue;
        };
        match boot_one(ops, row) {
            Ok(said) => {
                done.insert(row.id.clone());
                lines.extend(said.into_iter().map(|s| format!("{id}: {s}")));
            }
            Err(e) => lines.push(format!(
                "{id}: its grants are as they were; they are set at the next try ({})",
                words(&e, &row.name)
            )),
        }
        if row.bind_role.as_deref().map(str::trim).is_some_and(|b| !b.is_empty() && b != agent_of(&row.name) && k2.as_ref().is_some_and(|k2| k2.keeps(b))) {
            odd_binds.push(row.name.clone());
        }
    }
    if !odd_binds.is_empty() && said_once("bind-roles-told-v1.json", &odd_binds) {
        crate::host::get().file_owner_notice(
            "Database bind roles to look at",
            &format!(
                "These databases have a bind role with a name {PRODUCT_NAME} or Postgres keeps for its own roles: {}. They still work as they are. \
                 To pick a role of the database's own: {CLI_NAME} db bind --db <database> --role <new name>.",
                odd_binds.join(", ")
            ),
        );
    }
    lines
}

/// Is there an active database [`pass`] hasn't done?
pub fn left(done: &std::collections::BTreeSet<String>) -> bool {
    let h = k2_core::db::shared();
    let conn = h.lock();
    conn.prepare("SELECT id FROM sql_databases WHERE status = 'active'")
        .and_then(|mut s| s.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>())
        .map_or(true, |ids| ids.iter().any(|i| !done.contains(i)))
}

/// Is this list new since the last time it was told? Kept in
/// `~/.k2/db/<file>`, so a start doesn't repeat it.
pub(super) fn said_once(file: &str, names: &[String]) -> bool {
    let p = k2_core::paths::k2_home().join("db").join(file);
    let body = serde_json::json!(names).to_string();
    if std::fs::read_to_string(&p).is_ok_and(|had| had == body) {
        return false;
    }
    let kept = p
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&p, &body));
    if let Err(e) = kept {
        eprintln!("[db] {}: {e}", p.display());
    }
    true
}

/// An error's first line without the database's name.
pub(super) fn words(e: &OpsError, name: &str) -> String {
    e.hint()
        .lines()
        .next()
        .unwrap_or("")
        .replace(name, "…")
        .chars()
        .take(200)
        .collect()
}

/// One transaction: each grant's role is made and filled before anything
/// leaves the workspace's login, so an App has its tables at every moment,
/// and a database that says no (a busy table, after 2 s) stays as it was.
/// Nothing a recorded workspace has goes: it moves to the grant's role. What
/// a grant that was taken back left behind goes, and what a migration gave a
/// workspace that never had one stays ([`super::ungranted`]).
fn boot_one(ops: &dyn SystemOps, row: &DbRow) -> Result<Vec<String>, OpsError> {
    let cl = cluster_of_row(row)?;
    // Grants an earlier start moved whose record was kept beside the records.
    if super::moved::has_pending(&row.id) {
        super::moved::record(row, &[])?;
    }
    let before = wanted(row, &[])?;
    let found = super::names::look(ops, row, &cl, &before)?;
    let mut grants = {
        let h = k2_core::db::shared();
        let conn = h.lock();
        sync_grants_for(&conn, &row.id)?
    };
    // Which grants move: not those something names the login of, and not a
    // limited one whose login runs a function or view (that may need what
    // the login has beyond the grant).
    let limited = |login: &str| grants.iter().any(|g| g.role == login && !g.relations.is_empty());
    let stays = |login: &String| !found.naming(login).is_empty() || (limited(login) && !found.runs_as(login).is_empty());
    let (stay, _): (Vec<String>, Vec<String>) = before.unmoved.iter().cloned().partition(|l| stays(l));
    let moving: Vec<(String, String)> = before.shared.iter().filter(|(_, l)| before.unmoved.contains(l) && !stay.contains(l)).cloned().collect();
    let projects: Vec<String> = moving.iter().map(|(p, _)| p.clone()).collect();
    let mut w = wanted(row, &projects)?;
    // Sessions act as these logins until the move is on record.
    w.acts_as.extend(moving.iter().map(|(_, l)| l.clone()));
    grants.retain(|g| !stay.contains(&g.role));
    for g in &mut grants {
        if let Some((p, l)) = moving.iter().find(|(_, l)| *l == g.role) {
            (g.role, g.login) = (group_role(&row.name, p), l.clone());
        }
    }
    // Of one without a grant, all stays while something runs with its rights:
    // the login's, and those of its grant's own role, which the login uses.
    let in_use: std::collections::BTreeSet<String> = found
        .runs
        .iter()
        .flat_map(|r| std::iter::once(r.role.clone()).chain(super::ungranted::workspace_of(&r.role).map(|id| group_role(&row.name, &id))))
        .collect();
    let (left, kept): (Vec<_>, Vec<_>) = super::ungranted::held(ops, row, &cl, &w)?.into_iter().partition(|h| h.granted && !in_use.contains(&h.role));
    let left: Vec<String> = left.into_iter().map(|h| h.role).collect();
    let spare: Vec<String> = kept.iter().map(|h| h.role.clone()).chain(stay).collect();
    let (as_it_was, kept): (Vec<_>, Vec<_>) = kept.into_iter().partition(|h| h.granted);
    // The migrator's membership too: it is the sign that there was a grant,
    // and the next start has to see the same.
    let as_it_was: Vec<String> = as_it_was.into_iter().map(|h| h.role).collect();
    w.acts_as.extend(as_it_was.iter().cloned());
    let strip = if left.is_empty() { Strip::Nothing } else { Strip::Out(left.clone()) };
    // Their sessions end first: what they own changes hands, and a session's
    // temporary objects can't.
    if !left.is_empty() {
        let sql = format!(
            "SELECT pg_catalog.count(pg_catalog.pg_terminate_backend(pid, 5000)) FROM pg_catalog.pg_stat_activity WHERE datname = {} AND usename = ANY (ARRAY[{}]::pg_catalog.text[]) AND pid <> pg_catalog.pg_backend_pid();",
            pg_quote_literal(&row.name),
            left.iter().map(|r| pg_quote_literal(r)).collect::<Vec<_>>().join(", "),
        );
        su_psql(ops, &cl, "postgres", &STOP, Some(sql.as_bytes()))?;
    }
    let how = How { strip, passed_on: PassedOn::Stays, open: false, missing_ok: true, spare: &spare, lock_timeout: "2s" };
    let said = super::settle::set(ops, row, &cl, &w, &grants, &how)?;
    if !projects.is_empty() {
        super::moved::record(row, &projects)?;
        let mut now = wanted(row, &[])?;
        now.acts_as.extend(as_it_was);
        settle_wanted(ops, row, &now)?;
    }
    let mut lines = Vec::new();
    if !left.is_empty() {
        lines.push(format!("rights of {} role(s) with no grant on record were taken away: a grant that was taken back had left them", left.len()));
        tell_taken(row, &left, &said.owned_words());
    }
    lines.extend(super::ungranted::tell_kept(row, &kept));
    lines.extend(super::names::tell(row, &wanted(row, &[])?, &found));
    Ok(lines)
}

/// The workspaces behind these roles on `row`'s database, by name; else the
/// role's.
pub(super) fn names_of(row: &DbRow, roles: &[String]) -> Vec<String> {
    let h = k2_core::db::shared();
    let conn = h.lock();
    let all: Vec<(String, String)> = conn
        .prepare("SELECT id, name FROM projects")
        .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
        .unwrap_or_default();
    let of = |role: &String| {
        if role == "PUBLIC" {
            return "everyone (PUBLIC)".to_string();
        }
        let ws = all.iter().find(|(id, _)| default_agent_role(id) == *role || group_role(&row.name, id) == *role);
        ws.map_or_else(|| format!("role {role}"), |(_, name)| format!("workspace {name}"))
    };
    roles.iter().map(of).collect::<std::collections::BTreeSet<_>>().into_iter().collect()
}

/// The owner, and the agent whose database it is, hear whose rights went
/// and how to give them back.
fn tell_taken(row: &DbRow, taken: &[String], owned: &str) {
    let words = format!(
        "{} had a grant on database {} that was taken back. Rights from it were still there, and {PRODUCT_NAME} took them away at this start. {owned}\
         If one should have access: {CLI_NAME} db grant <workspace> --db {} --level read|write.",
        names_of(row, taken).join(", "),
        row.name,
        row.name
    );
    crate::host::get().file_owner_notice("Rights without a grant were taken away", &words);
    crate::host::get().tell_workspace(&row.project_id, &words);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, bind: Option<&str>) -> DbRow {
        DbRow {
            id: "d".into(),
            name: name.into(),
            project_id: "a".into(),
            agent_secret_ref: None,
            migrator_secret_ref: None,
            status: "active".into(),
            bind_role: bind.map(str::to_string),
        }
    }

    #[test]
    fn a_grants_role_is_one_database_and_one_workspace() {
        let g = group_role("ws_a", "b");
        assert!(g.starts_with("ws_a__ws_") && g.len() == "ws_a__ws_".len() + 10, "{g}");
        assert_ne!(g, group_role("ws_a", "c"));
        // Postgres keeps 63 bytes: two long names that start alike differ.
        let (x, y) = (
            format!("{}x", "d".repeat(62)),
            format!("{}y", "d".repeat(62)),
        );
        let (gx, gy) = (group_role(&x, "b"), group_role(&y, "b"));
        assert!(gx.len() == 63 && gy.len() == 63 && gx != gy, "{gx} {gy}");
        assert!(k2_root_proto::pg_major::role_name_ok(&gx), "{gx}");
        assert_eq!(pattern("ws_a"), "ws\\_a\\_\\_ws\\_%");
    }

    #[test]
    fn a_login_acts_only_for_its_own_workspace() {
        let w = Wanted {
            shared: vec![("b".into(), "ws_b_agent".into())],
            unmoved: vec![],
            acts_as: vec![],
            apps: vec![App {
                group: "ws_a_app_shop".into(),
                from: Some("ws_a_agent".into()),
                logins: vec!["ws_a_app_shop__g1".into()],
                also: vec!["ws_a__loader".into()],
            }],
            own: own_roles(&row("ws_a", Some("app_rw"))).expect("the records"),
        };
        let sql = roles_sql("ws_a", &w).unwrap();
        let g = group_role("ws_a", "b");
        assert!(
            sql.contains(&format!(
                "CREATE ROLE \"{g}\" NOLOGIN NOINHERIT NOSUPERUSER"
            )),
            "{sql}"
        );
        assert!(
            sql.contains(&format!(
                "GRANT \"{g}\" TO \"ws_b_agent\" WITH INHERIT TRUE, SET FALSE;"
            )),
            "{sql}"
        );
        assert!(
            sql.contains("GRANT \"ws_a_agent\" TO \"ws_a_app_shop\" WITH INHERIT TRUE, SET FALSE;"),
            "{sql}"
        );
        assert!(
            sql.contains("GRANT \"app_rw\" TO \"ws_a_app_shop\" WITH INHERIT FALSE, SET TRUE;"),
            "{sql}"
        );
        assert!(!sql.contains("GRANT \"ws_b_agent\" TO"), "{sql}");
        assert!(sql.contains("'ws_a_app_shop' AND r.rolname <> ALL (ARRAY['ws_a__loader']"), "a recorded membership is left alone: {sql}");
        refuse_dangerous_role_sql_compat(&create_sql(&g)).unwrap();
        crate::ops::app_roles_sql(
            "ws_a",
            "ws_a_app_shop",
            "ws_a_app_shop__g1",
            "p",
            "ws_a_agent",
        )
        .find("GRANT \"ws_a_agent\" TO \"ws_a_app_shop\" WITH INHERIT TRUE, SET FALSE;")
        .expect("an App uses its workspace's rights and never acts as it");
    }

    #[test]
    fn an_apps_roles_are_known_by_the_databases_name() {
        assert_eq!(app_pattern("shop_db"), "shop\\_db\\_app\\_%");
        // The name as `app_group_role` cuts it, with its hash behind.
        let long = "d".repeat(50);
        assert_eq!(app_pattern(&long), format!("{}\\_app\\_%", "d".repeat(41)));
    }

    /// A grant still on its login: the migrator may act as it, its App is
    /// left alone, and the grant's own role is there for who wants to name it.
    #[test]
    fn a_grant_that_has_not_moved_is_served_from_its_login() {
        let w = |unmoved: bool| Wanted {
            shared: vec![("b".into(), "ws_b_agent".into())],
            unmoved: if unmoved { vec!["ws_b_agent".into()] } else { vec![] },
            acts_as: if unmoved { vec!["ws_b_agent".into()] } else { vec![] },
            apps: vec![App { group: "ws_a_app_desk".into(), from: Some(if unmoved { "ws_b_agent".into() } else { group_role("ws_a", "b") }), logins: vec![], also: vec![] }],
            own: own_roles(&row("ws_a", None)).expect("the records"),
        };
        let sql = roles_sql("ws_a", &w(true)).unwrap();
        assert!(sql.contains("GRANT \"ws_b_agent\" TO \"ws_a_migrator\" WITH INHERIT FALSE, SET TRUE;"), "{sql}");
        assert!(sql.contains("r.rolcanlogin AND r.rolname <> ALL (ARRAY['ws_a_agent', 'ws_a_authenticator', 'ws_b_agent']"), "{sql}");
        assert!(!sql.contains("'ws_a_app_desk' AND r.rolname <> ALL"), "its App's memberships are left alone: {sql}");
        assert!(sql.contains(&format!("CREATE ROLE \"{}\" NOLOGIN", group_role("ws_a", "b"))), "{sql}");
        let sql = roles_sql("ws_a", &w(false)).unwrap();
        assert!(!sql.contains("GRANT \"ws_b_agent\" TO"), "moved: nobody acts as the login: {sql}");
    }

    #[test]
    fn an_app_whose_workspace_lost_its_grant_uses_nothing() {
        let w = Wanted { shared: vec![], unmoved: vec![], acts_as: vec![], apps: vec![App { group: "ws_a_app_desk".into(), from: None, logins: vec![], also: vec![] }], own: own_roles(&row("ws_a", Some("app_rw"))).expect("the records") };
        let sql = roles_sql("ws_a", &w).unwrap();
        assert!(!sql.contains("GRANT "), "{sql}");
        assert!(sql.contains("'ws_a_app_desk' AND r.rolname <> ALL (ARRAY[]::pg_catalog.text[]) LOOP"), "every membership it has goes: {sql}");
        assert!(sql.contains("r.rolcanlogin AND r.rolname <> ALL (ARRAY['ws_a_agent', "), "with no grant at all the migrator is looked at too: {sql}");
    }
}

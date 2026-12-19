//! The role steps: what each checks, the statements it sends, what it writes
//! down, and the words of its answer. Every one goes through [`At::open`]
//! (whose database, whose say, the database's lock) and [`At::take`] (written
//! down, run as one transaction, the changes).

use super::access::{self, Weight};
use super::record::{self, Member, NewStep, Open, Outcome, Role, Timeouts};
use super::rights::{self, Want};
use super::sql::{self, Fail};
use super::{names, password, platform, settle, StepError};
use crate::cluster::Cluster;
use crate::ops::{self, DbRow, OpsError};
use crate::secrets::SecretStore;
use super::snapshot::{Diff, SHOWN};
use crate::sysops::SystemOps;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use serde_json::{json, Value};

const DEFAULT_CONNECTIONS: u32 = 10;
const MAX_CONNECTIONS: u32 = 20;

/// Who asks for a step, and where.
#[derive(Clone, Copy)]
pub struct Ask<'a> {
    pub ops: &'a dyn SystemOps,
    pub secrets: &'a dyn SecretStore,
    pub project_id: &'a str,
    /// The workspace's folder (its switch is kept by it).
    pub path: &'a str,
    /// `--db`; none: the workspace's default database.
    pub db: Option<&'a str>,
    /// `--test`: the workspace's test database.
    pub test: bool,
    pub dry_run: bool,
}

impl Ask<'_> {
    /// The database: one this workspace owns, named or not. Another
    /// workspace's, also one it was granted, is never enough. Every verb of
    /// this module and of [`super::list`] gets its database here.
    pub fn row(&self) -> Result<DbRow, StepError> {
        ops::require_running()?;
        if self.test {
            if self.db.is_some_and(|d| !d.trim().is_empty()) {
                return Err(StepError::usage("usage", "--test and --db name two databases. Give one."));
            }
            return Ok(ops::test_row(self.project_id)?);
        }
        match ops::target_row(self.project_id, self.db) {
            Ok(r) if r.project_id == self.project_id => Ok(r),
            // The default of a workspace with none of its own is one that is
            // shared with it.
            Ok(_) => Err(ops::none_of_its_own(self.project_id).into()),
            Err(OpsError::NotFound(h)) => match self.db.map(str::trim).filter(|d| !d.is_empty()) {
                Some(d) if ops::is_someones_database(d) => Err(StepError::refused(
                    "not_your_database",
                    format!("{d} belongs to another workspace. You can manage roles only in databases your workspace owns."),
                )),
                _ => Err(StepError::failed("not_found", h)),
            },
            Err(e) => Err(e.into()),
        }
    }

    /// ` --db jobs` or ` --test`, as the caller gave it, for the commands an
    /// answer names.
    fn flag(&self) -> String {
        match self.db.map(str::trim).filter(|d| !d.is_empty()) {
            _ if self.test => " --test".into(),
            Some(d) => format!(" --db {d}"),
            None => String::new(),
        }
    }
}

/// One database, opened for a step: locked, not moving, with its roles.
struct At<'a> {
    ask: Ask<'a>,
    row: DbRow,
    cl: Cluster,
    roles: Vec<Role>,
    actor: String,
    /// Roles whose last step K2 still can't tell the end of, with why.
    unsettled: Vec<(String, String)>,
    /// What to say about earlier steps that were cut off and not done.
    told: Vec<String>,
    /// The steps begun here: running until this goes, and then, if one is
    /// still open, cut off.
    running: std::cell::RefCell<Vec<record::Running>>,
    _busy: crate::switch::DbBusy,
}

impl<'a> At<'a> {
    fn open(ask: Ask<'a>, weight: Weight) -> Result<At<'a>, StepError> {
        let row = ask.row()?;
        access::may_change(ask.path, &row.id, &row.name, weight)?;
        names::check_database(&row.name)?;
        ops::refuse_if_moving(&row.name)?;
        let busy = crate::switch::DbBusy::turn(&row.name)
            .map_err(|_| StepError::failed("db_busy", format!("Another change is running on {}. Try again in a moment.", row.name)))?;
        let cl = ops::cluster_of_row(&row)?;
        // What was cut off comes first: the record below must be right.
        let settle::Settling { open: unsettled, told } = settle::of_database(ask.ops, ask.secrets, &row.id)?;
        let roles = record::roles(&row.id)?;
        Ok(At { ask, row, cl, roles, actor: access::actor(), unsettled, told, running: Default::default(), _busy: busy })
    }

    /// A role whose last step K2 doesn't know the end of is left alone.
    fn settled(&self, name: &str) -> Result<(), StepError> {
        match self.unsettled.iter().find(|(n, _)| n == name) {
            Some((_, why)) => Err(unsettled(name, why)),
            None => Ok(()),
        }
    }

    fn role(&self, name: &str) -> Result<Role, StepError> {
        self.settled(name)?;
        match self.roles.iter().find(|r| r.name == name) {
            Some(r) if r.ready() => Ok(r.clone()),
            Some(_) => Err(unsettled(name, "its making was cut off")),
            None => Err(no_such_role(name, &self.row.name, &self.ask.flag())),
        }
    }

    fn names(&self) -> Vec<String> {
        self.roles.iter().map(|r| r.pg_role.clone()).collect()
    }

    /// What `want` takes for the role `pg_role`.
    fn rights(&self, pg_role: &str, want: &Want) -> Result<rights::Plan, StepError> {
        let migrator = rights::migrator_of(&self.row.name);
        let owner = self.roles.iter().find(|r| r.owner).map(|r| r.pg_role.as_str());
        rights::work_out(self.ask.ops, &self.cl, &self.row.name, pg_role, want, rights::Makers { migrator: &migrator, owner })
    }

    /// No role of the database that skips row security gets out of it, with
    /// `new` counted in ([`sql::alone_guard`]).
    fn alone(&self, new: Option<&Role>) -> String {
        let all: Vec<Role> = self.roles.iter().chain(new).cloned().collect();
        sql::alone_guard(&self.row.name, &sql::marked_names(&all), &self.groups(&all))
    }

    /// Of `roles`, the ones others may be in.
    fn groups(&self, roles: &[Role]) -> Vec<sql::MarkedName> {
        sql::marked_names(&roles.iter().filter(|r| !r.owner).cloned().collect::<Vec<_>>())
    }

    /// The roles a look at the catalog covers: this database's, K2's own
    /// here, and `with`.
    fn scope(&self, with: &[String]) -> Result<Vec<String>, StepError> {
        let mut v = self.names();
        v.extend(platform::expected(&self.row.id, &self.row.name)?.into_iter().filter(|(_, k)| *k != "shared").map(|(r, _)| r));
        v.extend(with.iter().cloned());
        v.sort();
        v.dedup();
        Ok(v)
    }

    fn begin(&self, operation: &str, role: &str, detail: Value) -> Result<String, StepError> {
        let id = record::begin(&NewStep {
            database_id: &self.row.id,
            database_name: &self.row.name,
            project_id: &self.row.project_id,
            actor: &self.actor,
            operation,
            role: Some(role),
            detail,
            dry_run: self.ask.dry_run,
        })?;
        self.running.borrow_mut().push(record::Running::new(&id));
        Ok(id)
    }

    /// Run the step's statements, after the check that each role it changes
    /// is K2's own. A failure K2 understands is written down here; one it
    /// doesn't is settled from the catalog before it answers.
    fn take(&self, step: &Step<'_>) -> Result<Diff, Stopped> {
        let scope = self.scope(step.with).map_err(|e| self.stop(step, None, e))?;
        let made = self.roles.iter().filter(|r| r.origin == "made" && step.changes.contains(&r.pg_role.as_str()));
        let body = sql::mark_guard(made.map(|r| (r.pg_role.as_str(), r.id.as_str()))) + step.body;
        match sql::run(self.ask.ops, &self.cl, &self.row.name, &scope, &body, self.ask.dry_run, step.end_sessions) {
            Ok(d) => Ok(d),
            Err(Fail::Unknown(why)) if !self.ask.dry_run => {
                let open = Open {
                    id: step.id.to_string(),
                    database_id: self.row.id.clone(),
                    database_name: self.row.name.clone(),
                    operation: step.operation.to_string(),
                    role: Some(step.role.to_string()),
                    dry_run: false,
                };
                let found = match settle::one(self.ask.ops, self.ask.secrets, &open) {
                    Ok(e) if e.happened => format!("{PRODUCT_NAME} looked: it was done."),
                    Ok(e) => format!("{PRODUCT_NAME} looked: it was not done, and nothing changed.{}", e.why.map(|w| format!(" {w}")).unwrap_or_default()),
                    Err(e) => format!("{PRODUCT_NAME} finds out before the next step here whether it was done ({}).", e.hint),
                };
                Err(Stopped { error: StepError::failed("postgres", format!("Postgres's answer was lost. {found} {why}")), settled: true })
            }
            Err(f) => {
                let (outcome, state) = match &f {
                    Fail::Postgres { sqlstate, .. } => ("failed", Some(sqlstate.clone())),
                    Fail::Said(..) => ("refused", None),
                    Fail::Unknown(_) => ("failed", None),
                };
                let e = explain(&f, step, &self.row.name, &self.roles);
                record::finish(step.id, &Outcome { outcome, sqlstate: state, ..Outcome::default() }).map_err(|e| Stopped { error: e, settled: false })?;
                Err(Stopped { error: e, settled: false })
            }
        }
    }

    /// A step that ends before Postgres was asked.
    fn stop(&self, step: &Step<'_>, sqlstate: Option<String>, error: StepError) -> Stopped {
        self.finish_failed(step.id, sqlstate);
        Stopped { error, settled: false }
    }

    fn finish_failed(&self, id: &str, sqlstate: Option<String>) {
        if let Err(e) = record::finish(id, &Outcome { outcome: "failed", sqlstate, ..Outcome::default() }) {
            eprintln!("[db] {}: step {id}: {}", self.row.name, e.hint);
        }
    }

    /// The step is done and K2's record of the roles says so: close it, and
    /// write its line in the Access Audit.
    fn done(&self, step: &Step<'_>, d: &Diff) -> Result<(), StepError> {
        record::finish(
            step.id,
            &Outcome {
                outcome: "done",
                before_hash: Some(d.before.clone()),
                after_hash: Some(d.after.clone()),
                change_count: Some(d.count),
                changes: d.changes.clone(),
                ..Outcome::default()
            },
        )
        .map_err(|e| StepError::failed("record_failed", format!("The change was made, but {PRODUCT_NAME} couldn't write that down; it does at its next start. {}", e.hint)))?;
        if !self.ask.dry_run {
            audit(&self.actor, &self.row, step);
        }
        Ok(())
    }

    /// The step's answer: its own lines, then what changed.
    fn answer(&self, step: &Step<'_>, d: &Diff, mut lines: Vec<String>, more: Value) -> Value {
        for t in self.told.iter().rev() {
            lines.insert(0, format!("From before: {t}"));
        }
        if self.ask.dry_run {
            lines.insert(0, "Dry run: nothing was changed. This is what would happen:".into());
        }
        lines.extend(change_lines(d));
        let mut v = json!({
            "ok": true,
            "db": self.row.name,
            "step": step.id,
            "operation": step.operation,
            "role": step.role,
            "dryRun": self.ask.dry_run,
            "changes": d.changes,
            "changeCount": d.count,
            "lines": lines,
        });
        if let (Value::Object(m), Some(o)) = (more, v.as_object_mut()) {
            o.extend(m);
        }
        v
    }

    /// Nothing to do: no step, no line in the history.
    fn nothing(&self, role: &str, why: String) -> Value {
        json!({ "ok": true, "db": self.row.name, "role": role, "noop": true, "dryRun": self.ask.dry_run, "changes": [], "changeCount": 0, "lines": self.told.iter().map(|t| format!("From before: {t}")).chain([why]).collect::<Vec<_>>() })
    }
}

/// One step on its way to Postgres.
struct Step<'a> {
    id: &'a str,
    operation: &'static str,
    role: &'a str,
    /// The roles it changes, by their real names: each must be K2's own.
    changes: &'a [&'a str],
    /// Roles the look covers besides the database's own.
    with: &'a [String],
    body: &'a str,
    end_sessions: Option<&'a str>,
}

/// A step that didn't go through. `settled`: the answer was lost, so the
/// record follows the catalog (now, or before the next step here) and the
/// caller puts nothing back.
struct Stopped {
    error: StepError,
    settled: bool,
}

pub fn change_lines(d: &Diff) -> Vec<String> {
    if d.count == 0 {
        return vec!["No other change.".into()];
    }
    let mut v = vec!["What changed in the database's catalog:".to_string()];
    v.extend(d.changes.iter().map(|c| format!("  {c}")));
    if d.count > SHOWN as i64 {
        v.push(format!("  … and {} more", d.count - SHOWN as i64));
    }
    v
}

fn audit(actor: &str, row: &DbRow, step: &Step<'_>) {
    use k2_core::auth_audit::{try_record_detail, AuditEvent};
    let ev = AuditEvent::new("db-step", actor, "ok", "loopback", "-", "api");
    let detail = json!({ "step": step.id, "operation": step.operation, "role": step.role, "database": row.name, "workspace": row.project_id });
    if let Err(e) = try_record_detail(&ev, detail) {
        eprintln!("[db] {}: step {} isn't in the Access Audit: {e}", row.name, step.id);
    }
}

fn no_such_role(name: &str, db: &str, flag: &str) -> StepError {
    StepError::failed("role_not_found", format!("{db} has no role {name}. See {CLI_NAME} db role list{flag}."))
}

fn unsettled(name: &str, why: &str) -> StepError {
    StepError::failed("role_unsettled", format!("{PRODUCT_NAME} doesn't know yet how the last step on {name} ended ({why}). It looks again every minute; try again then."))
}

fn role_missing(name: &str, db: &str, flag: &str) -> StepError {
    StepError::refused(
        "role_missing",
        format!("{name} isn't in {db} any more (a restore to an earlier moment takes a later role away). Drop it and add it again: {CLI_NAME} db role drop {name} --yes{flag}."),
    )
}

fn not_the_same(name: &str, pg_role: &str, flag: &str) -> StepError {
    StepError::refused(
        "not_the_same",
        format!(
            "The role {pg_role} in Postgres isn't the one {PRODUCT_NAME} made for {name}, so it is left as it is. Nothing was changed. \
             To forget {PRODUCT_NAME}'s own: {CLI_NAME} db role drop {name} --yes{flag}."
        ),
    )
}

fn bypass_alone(name: &str) -> StepError {
    StepError::refused(
        "bypass_alone",
        format!("{name} skips row security, so nothing may be a member of it, and it can join only plain roles of this database, never agent or an App. Give its work to a separate login."),
    )
}

/// The step is about `name`, and `who` is in it, or would be.
fn bypass_through(who: &str, name: &str) -> StepError {
    StepError::refused(
        "bypass_alone",
        format!(
            "{who} skips row security, so it may only be in groups of this database that can't log in, also through other groups, and nothing may be in it. \
             With this step on {name} that wouldn't be so any more. Nothing was changed. Take {who} out first ({CLI_NAME} db role leave {who} <group>), or use another role."
        ),
    )
}

fn owner_alone(name: &str) -> StepError {
    StepError::refused("owner_alone", format!("{name} owns the tables, so nothing may be a member of it and it joins no role: whoever is in it could do everything it can."))
}

/// A failure in the words of the step it stopped.
fn explain(f: &Fail, step: &Step<'_>, db: &str, roles: &[Role]) -> StepError {
    let name = step.role;
    // A check names a role as Postgres does; an agent knows its short name.
    let short = |real: &str| roles.iter().find(|r| r.pg_role == real).map_or_else(|| name.to_string(), |r| r.name.clone());
    match f {
        Fail::Said(code, with) => match code.as_str() {
            "cluster_open" => {
                let who = with.first().map_or_else(|| name.to_string(), |w| short(w));
                let n = with.get(1).map(String::as_str).unwrap_or("1");
                let many = if n == "1" { "1 other database on this cluster".to_string() } else { format!("{n} other databases on this cluster") };
                let hint = if step.operation == "role.join" {
                    format!("{who} skips row security, and in this group it could enter {many} and skip row security there too. Nothing was changed.")
                } else {
                    format!(
                        "{who} could enter {many}, so it could skip row security there too. Use a cluster of its own ({CLI_NAME} db cluster create), or a policy for {who} instead."
                    )
                };
                StepError::refused("cluster_open", hint)
            }
            "bypass_alone" => match with.first().map(|w| short(w)) {
                Some(who) if who != name => bypass_through(&who, name),
                _ => bypass_alone(name),
            },
            "role_missing" => role_missing(&with.first().map_or_else(|| name.to_string(), |w| short(w)), db, &format!(" --db {db}")),
            "not_the_same" => {
                let real = with.first().map(String::as_str).unwrap_or(name);
                not_the_same(&short(real), real, &format!(" --db {db}"))
            }
            "reaches_out" if with.first().is_some_and(|w| roles.iter().any(|r| r.name == name && r.pg_role == *w)) => StepError::refused(
                "role_reaches_out",
                format!("Somebody gave {name} a right on the whole server (to make roles or databases, to replicate, or a superuser's), so nobody may join it. Nothing was changed. Whoever gave it has to take it back first."),
            ),
            "reaches_out" => {
                let to = with.first().map(String::as_str).unwrap_or("another role");
                let how = if to.starts_with("pg_") { format!("Take it out first: {CLI_NAME} db role leave {name} {to} --db {db}.") } else { "Whoever put it there has to take it out first.".to_string() };
                StepError::refused("role_reaches_out", format!("{name} is in {to}, which isn't a group of {db}, so whoever joins {name} would get that too. Nothing was changed. {how}"))
            }
            "tables_changed" => StepError::failed("tables_changed", "The tables changed while this ran. Nothing was changed. Try again."),
            "role_owns_things" => StepError::refused("role_owns_things", format!("{name} still owns something. Move or drop it first: ALTER TABLE … OWNER TO.")),
            "role_in_policy" => StepError::refused("role_in_policy", format!("A policy names only {name}, and goes with it. Add --drop-policies if that's what you want.")),
            other => StepError::failed("postgres", format!("The step was refused: {other}. Nothing was changed.")),
        },
        Fail::Postgres { sqlstate, message } => match sqlstate.as_str() {
            "0LP01" => StepError::refused("role_circle", format!("That would make a circle: {name} is already a member of it, directly or through another role. Nothing was changed.")),
            _ => StepError::failed("postgres", format!("Postgres refused it ({sqlstate}): {message}. Nothing was changed.")).with(json!({ "sqlstate": sqlstate, "db": db })),
        },
        Fail::Unknown(why) => StepError::failed("postgres", format!("It didn't run: {why}. Nothing was changed.")),
    }
}

// ── who can be a member ──────────────────────────────────────────────

/// An App connected to the database: its group and its logins there.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AppThere {
    group: String,
    logins: Vec<String>,
}

fn app_there(row: &DbRow, app: &str) -> Result<AppThere, StepError> {
    let rows: Vec<(String, String, String)> = record::with(|c| {
        c.prepare(
            "SELECT c.group_role, c.login_role, a.owner_workspace FROM app_db_connections c JOIN apps a ON a.app_id = c.app_id \
             WHERE c.app_id = ?1 AND c.database_id = ?2 AND c.kind = 'box' ORDER BY c.as_name",
        )?
        .query_map([app, &row.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect()
    })?;
    let mine: Vec<&(String, String, String)> = rows.iter().filter(|(_, _, ws)| *ws == row.project_id).collect();
    let Some((group, _, _)) = mine.first() else {
        return Err(if rows.is_empty() {
            StepError::refused("app_not_connected", format!("The App {app} isn't connected to {}. Connect it first: {CLI_NAME} app db connect {app} --db {}.", row.name, row.name))
        } else {
            StepError::refused("not_your_app", format!("The App {app} belongs to another workspace. You can manage only what your own Apps may do in {}.", row.name))
        });
    };
    Ok(AppThere { group: group.clone(), logins: mine.iter().map(|(_, l, _)| l.clone()).collect() })
}

/// Every login K2 made for `app` on the database, whoever's App it is (K2's
/// own upkeep).
pub(super) fn app_logins(database_id: &str, app: &str) -> Result<Vec<String>, StepError> {
    record::with(|c| {
        c.prepare("SELECT DISTINCT login_role FROM app_db_connections WHERE app_id = ?1 AND database_id = ?2 AND kind = 'box' ORDER BY login_role")?
            .query_map([app, database_id], |r| r.get(0))?
            .collect()
    })
}

/// The real names a membership can be kept for, with what an agent calls
/// them.
pub(super) fn member_names(row: &DbRow) -> Result<Vec<(String, String)>, StepError> {
    let mut v: Vec<(String, String)> = record::roles(&row.id)?.into_iter().map(|r| (r.pg_role, r.name)).collect();
    v.push((format!("{}_agent", row.name), "agent".into()));
    let apps: Vec<(String, String)> = record::with(|c| {
        c.prepare("SELECT DISTINCT group_role, app_id FROM app_db_connections WHERE database_id = ?1 AND kind = 'box'")?
            .query_map([&row.id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    })?;
    v.extend(apps.into_iter().map(|(g, a)| (g, format!("app:{a}"))));
    Ok(v)
}

fn app_of(name: &str) -> Option<&str> {
    name.strip_prefix("app:")
}

fn check_app_name(app: &str) -> Result<(), StepError> {
    let ok = !app.is_empty() && app.len() <= 64 && app.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(StepError::usage("usage", format!("app:{app} isn't an App's name. Write app:<app>, as {CLI_NAME} app list names it.")))
    }
}

// ── add ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct Add {
    pub name: String,
    pub owner: bool,
    pub login: bool,
    pub bypass_rls: bool,
    pub vault: Option<String>,
    pub connections: Option<u32>,
    pub exact_name: Option<String>,
    pub tables: Want,
}

fn connections(n: Option<u32>) -> Result<u32, StepError> {
    match n {
        None => Ok(DEFAULT_CONNECTIONS),
        Some(n) if (1..=MAX_CONNECTIONS).contains(&n) => Ok(n),
        Some(_) => Err(StepError::usage("usage", format!("--connections is 1 to {MAX_CONNECTIONS}."))),
    }
}

pub fn add(ask: Ask<'_>, a: &Add) -> Result<Value, StepError> {
    names::check_short(&a.name)?;
    if let Some(x) = &a.exact_name {
        names::check_exact(x)?;
    }
    if a.owner && a.login {
        return Err(StepError::usage("owner_no_login", "The role that owns your tables never logs in by itself. Make a second role with --login for that."));
    }
    if !a.login && (a.vault.is_some() || a.connections.is_some()) {
        return Err(StepError::usage("usage", "--vault and --connections go with --login."));
    }
    let limit = connections(a.connections)?;
    rights::check_names(&a.tables)?;
    let at = At::open(ask, if a.login || a.bypass_rls { Weight::Heavy } else { Weight::Light })?;
    let db = at.row.name.clone();
    at.settled(&a.name)?;
    if at.roles.iter().any(|r| r.name == a.name) {
        return Err(StepError::refused("role_exists", format!("{db} already has a role {}. Choose another name, or change it: {CLI_NAME} db role set {}{}.", a.name, a.name, ask.flag())));
    }
    if let Some(o) = at.roles.iter().find(|r| r.owner).filter(|_| a.owner) {
        return Err(StepError::refused("owner_exists", format!("{db} already has an owner role: {}. There is one per database.", o.name)));
    }
    let pg_role = a.exact_name.clone().unwrap_or_else(|| names::pg_name(&db, &a.name));
    if a.exact_name.is_some() {
        taken_by_you(&at, &pg_role)?;
    }
    let may = at.rights(&pg_role, &a.tables)?;
    let later = if a.owner { rights::follow_owner(ask.ops, &at.cl, &db, &at.roles, &rights::migrator_of(&db), &pg_role)? } else { rights::Plan::default() };
    let mut role = Role {
        id: uuid::Uuid::new_v4().to_string(),
        database_id: at.row.id.clone(),
        name: a.name.clone(),
        pg_role: pg_role.clone(),
        origin: "made".into(),
        exact_name: a.exact_name.is_some(),
        owner: a.owner,
        login: a.login,
        bypass_rls: a.bypass_rls,
        set_principal: false,
        connection_limit: a.login.then_some(limit),
        timeouts: Timeouts::new(),
        vault_name: None,
        verifier_ref: None,
        state: "making".into(),
        created_by: at.actor.clone(),
    };
    let mut found = None;
    if a.login {
        let entry = password::entry_name(a.vault.as_deref(), &role)?;
        found = password::check_entry(ask.project_id, &entry, &at.row, &role)?;
        role.vault_name = Some(entry);
    }
    let detail = json!({
        "realName": pg_role, "owner": a.owner, "login": a.login, "bypassRls": a.bypass_rls,
        "connections": role.connection_limit, "vault": role.vault_name, "vaultVersion": found, "exactName": a.exact_name.is_some(), "tables": a.tables.json(),
    });
    let id = at.begin("role.add", &a.name, detail)?;
    if !ask.dry_run {
        if let Err(e) = record::insert(&role) {
            at.finish_failed(&id, None);
            return Err(e);
        }
    }
    let mut kept = None;
    if let (Some(entry), false) = (&role.vault_name, ask.dry_run) {
        match password::make(ask.secrets, ask.project_id, entry, &at.row, &role) {
            Ok(k) => kept = Some(k),
            Err(e) => {
                at.finish_failed(&id, None);
                record::delete(&role.id)?;
                return Err(e);
            }
        }
    }
    let mut body = sql::create(&pg_role, &role.id);
    if a.owner {
        body.push_str(&sql::owner_rights(&db, &pg_role));
    }
    if a.login {
        if let Some(k) = &kept {
            body.push_str(&sql::password(&pg_role, &k.verifier));
        }
        body.push_str(&sql::login_on(&db, &pg_role, limit));
    }
    body.push_str(&may.body());
    body.push_str(&later.body());
    if a.bypass_rls {
        body.push_str(&sql::bypass(&pg_role, true));
        body.push_str(&at.alone(Some(&role)));
    }
    let with = [pg_role.clone()];
    // The role itself is new: `CREATE ROLE` fails if the name is there.
    let changes: Vec<&str> = later.also.iter().chain(&may.also).map(String::as_str).collect();
    let step = Step { id: &id, operation: "role.add", role: &a.name, changes: &changes, with: &with, body: &body, end_sessions: None };
    let d = match at.take(&step) {
        Ok(d) => d,
        Err(s) => {
            if s.settled {
                password::forget_verifier(ask.secrets, kept.as_ref().map(|k| k.verifier_ref.as_str()));
            } else if !ask.dry_run {
                if let Some(k) = &mut kept {
                    k.undo(ask.secrets, ask.project_id, &at.row, &role);
                }
                record::delete(&role.id)?;
            }
            return Err(name_taken(s.error, a, &pg_role, &db));
        }
    };
    if !ask.dry_run {
        role.state = "ready".into();
        role.verifier_ref = kept.map(|k| k.verifier_ref);
        record::update(&role)?;
    }
    at.done(&step, &d)?;
    let what = match (a.owner, a.login) {
        (true, _) => "the role that owns your tables",
        (_, true) => "a login for this database only",
        _ => "a role to grant things to; it can't log in",
    };
    let mut lines = vec![format!("{} in {db}: {what}.", a.name)];
    lines.push(if a.exact_name.is_some() { format!("Its real name is {pg_role}.") } else { names::real_name_note(&a.name, &pg_role) });
    lines.extend(login_lines(&ask, &role, ask.dry_run));
    lines.extend(may.say(a.bypass_rls));
    lines.extend(later.say(false));
    if a.tables.empty() && !a.owner {
        lines.push(format!("It has no rights on tables yet: {CLI_NAME} db role set {}{} --read all, or --write <table>,<table>.", a.name, ask.flag()));
    }
    if a.bypass_rls {
        lines.push(format!("It sees and changes every row it has rights on, whatever the policies say. A policy for {pg_role} alone is the smaller way, where it works."));
    }
    Ok(at.answer(&step, &d, lines, json!({ "realName": pg_role, "vault": role.vault_name, "sql": may.sql })))
}

fn login_lines(ask: &Ask<'_>, role: &Role, dry: bool) -> Vec<String> {
    let Some(entry) = role.vault_name.as_deref().filter(|_| role.login) else { return Vec::new() };
    vec![
        format!("{PRODUCT_NAME} {} its password and {} it in your vault as {entry}. Nobody sees it.", if dry { "would make" } else { "made" }, if dry { "keep" } else { "keeps" }),
        format!("Use it: {CLI_NAME} db run --role {}{} -- <command>", role.name, ask.flag()),
    ]
}

/// An exact name one of the workspace's own databases has on this cluster:
/// the refusal may name it. Anyone else's is only "not free".
fn taken_by_you(at: &At<'_>, pg_role: &str) -> Result<(), StepError> {
    for (id, db, project) in record::holders_of(pg_role)? {
        if project == at.row.project_id && crate::cluster::for_database(&id, &db).is_ok_and(|c| c.port == at.cl.port) {
            return Err(StepError::refused(
                "name_in_use_by_you",
                format!("{pg_role} belongs to your database {db}. A role belongs to one database. Choose another name, or put this database on its own cluster."),
            ));
        }
    }
    Ok(())
}

/// `CREATE ROLE` found the name in use.
fn name_taken(e: StepError, a: &Add, pg_role: &str, db: &str) -> StepError {
    let state = e.more.as_ref().and_then(|m| m["sqlstate"].as_str()).unwrap_or_default();
    if !matches!(state, "42710" | "23505") {
        return e;
    }
    if a.exact_name.is_some() {
        return StepError::refused(
            "name_not_free",
            format!("The name {pg_role} isn't free on this server. Choose another, or give this database a cluster of its own, where every name is free: {CLI_NAME} db cluster create."),
        );
    }
    StepError::refused("role_exists", format!("A role with the name {pg_role} is already on this server and {PRODUCT_NAME} didn't make it for {db}. Choose another name."))
}

// ── set ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct Set {
    pub name: String,
    pub login: Option<bool>,
    pub bypass_rls: Option<bool>,
    pub set_principal: Option<bool>,
    /// Word and value; `None`: take it away.
    pub timeouts: Vec<(String, Option<String>)>,
    pub vault: Option<String>,
    pub connections: Option<u32>,
    pub tables: Want,
}

impl Set {
    fn empty(&self) -> bool {
        self.login.is_none() && self.bypass_rls.is_none() && self.set_principal.is_none() && self.timeouts.is_empty() && self.connections.is_none() && self.tables.empty()
    }
}

/// `statement=30s`, `lock=off`: each word once, each value one Postgres
/// takes.
fn timeouts_of(given: &[(String, Option<String>)], major: u32) -> Result<Vec<(String, Option<String>)>, StepError> {
    let words = || sql::TIMEOUTS.iter().map(|(w, _)| *w).collect::<Vec<_>>().join(", ");
    let mut out: Vec<(String, Option<String>)> = Vec::new();
    for (w, v) in given {
        if sql::timeout_setting(w).is_none() {
            return Err(StepError::usage("usage", format!("There is no time limit {w:?}. They are: {}.", words())));
        }
        if w == "transaction" && major != 0 && major < 17 {
            return Err(StepError::usage("usage", format!("Postgres {major} has no limit for a whole transaction; that came with 17. Use statement and idle-transaction.")));
        }
        if out.iter().any(|(x, _)| x == w) {
            return Err(StepError::usage("usage", format!("--timeout {w} is there twice.")));
        }
        let v = match v {
            None => None,
            Some(v) => Some(sql::timeout_value(v).ok_or_else(|| {
                StepError::usage("usage", format!("--timeout {w}={v} isn't a time. Write a whole number and ms, s, min or h, such as {w}=30s; {w}=off takes it away."))
            })?),
        };
        out.push((w.clone(), v));
    }
    Ok(out)
}

fn merged(have: &Timeouts, change: &[(String, Option<String>)]) -> Timeouts {
    let mut t = have.clone();
    for (w, v) in change {
        match v {
            Some(v) => t.insert(w.clone(), v.clone()),
            None => t.remove(w),
        };
    }
    t
}

fn timeout_detail(change: &[(String, Option<String>)]) -> Value {
    Value::Object(change.iter().map(|(w, v)| (w.clone(), json!(v))).collect())
}

const TIMEOUT_NOTE: &str = "Time limits count from the next login on, not after SET ROLE.";

pub fn set(ask: Ask<'_>, s: &Set) -> Result<Value, StepError> {
    if s.empty() {
        return Err(StepError::usage("usage", "Say what to change: --read, --write or --no-access with all or <table>,<table>; --login, --no-login, --connections N, --bypass-rls on|off, --set-principal on|off or --timeout <which>=<time>."));
    }
    if let Some(app) = app_of(&s.name) {
        return set_app(ask, app, s);
    }
    if s.login != Some(true) && s.vault.is_some() {
        return Err(StepError::usage("usage", "--vault goes with --login."));
    }
    let heavy = s.login == Some(true) || s.bypass_rls == Some(true) || s.set_principal == Some(true);
    let at = At::open(ask, if heavy { Weight::Heavy } else { Weight::Light })?;
    let db = at.row.name.clone();
    let role = at.role(&s.name)?;
    let pg = role.pg_role.clone();
    if role.owner && s.login == Some(true) {
        return Err(StepError::refused("owner_no_login", "The role that owns your tables never logs in by itself. Make a second role with --login for that."));
    }
    let change = timeouts_of(&s.timeouts, at.cl.major)?;
    rights::check_names(&s.tables)?;
    let may = at.rights(&pg, &s.tables)?;
    let mut now = role.clone();
    let mut body = String::new();
    let mut lines = Vec::new();
    // Off before on: a login that loses its bypass and gets a limit is one
    // transaction either way.
    let log_in = s.login == Some(true) && !role.login;
    let mut found = None;
    if let Some(n) = s.connections {
        let n = connections(Some(n))?;
        if !(role.login || log_in) || s.login == Some(false) {
            return Err(StepError::usage("usage", "--connections goes with a role that can log in."));
        }
        now.connection_limit = Some(n);
    }
    if log_in {
        now.connection_limit = Some(now.connection_limit.unwrap_or(DEFAULT_CONNECTIONS));
        let entry = password::entry_name(s.vault.as_deref(), &role)?;
        found = password::check_entry(ask.project_id, &entry, &at.row, &role)?;
        now.login = true;
        now.vault_name = Some(entry);
    } else if s.login == Some(true) && s.vault.is_some() && s.vault != role.vault_name {
        return Err(StepError::refused(
            "vault_name_kept",
            format!("{} can log in already, and its URL is in {}. To move it: {CLI_NAME} db role set {} --no-login, then --login --vault <name>.", s.name, role.vault_name.as_deref().unwrap_or("your vault"), s.name),
        ));
    }
    if s.login == Some(false) && role.login {
        now.login = false;
        now.connection_limit = None;
        body.push_str(&sql::login_off(&db, &pg));
        lines.push(format!("{} can't log in to {db} any more; its open sessions end and its password is gone.", s.name));
    }
    if let Some(on) = s.bypass_rls.filter(|on| *on != role.bypass_rls) {
        now.bypass_rls = on;
        body.push_str(&sql::bypass(&pg, on));
        if on {
            lines.push(format!("{} sees and changes every row it has rights on, whatever the policies say.", s.name));
        } else {
            lines.push(format!("The policies count for {} again.", s.name));
        }
    }
    if let Some(on) = s.set_principal.filter(|on| *on != role.set_principal) {
        now.set_principal = on;
        body.push_str(&sql::set_principal(&pg, on));
        lines.push(if on {
            format!("{} may say which person it acts for (k2.set_principal).", s.name)
        } else {
            format!("{} can't say any more which person it acts for.", s.name)
        });
    }
    now.timeouts = merged(&role.timeouts, &change);
    for (w, v) in change.iter().filter(|(w, _)| now.timeouts.get(w) != role.timeouts.get(w)) {
        body.extend(sql::timeout(&db, &pg, w, v.as_deref()));
        lines.push(match v {
            Some(v) => format!("{w}: {v}, in {db} only."),
            None => format!("{w}: no limit of its own in {db} any more."),
        });
    }
    if now.timeouts != role.timeouts {
        lines.push(TIMEOUT_NOTE.into());
    }
    body.push_str(&may.body());
    lines.extend(may.say(now.bypass_rls));
    let more_connections = !log_in && now.login && now.connection_limit != role.connection_limit;
    if body.is_empty() && !log_in && !more_connections {
        return Ok(at.nothing(&s.name, format!("{} is that way already. Nothing to do.", s.name)));
    }
    let detail = json!({
        "login": s.login, "bypassRls": s.bypass_rls, "setPrincipal": s.set_principal,
        "connections": s.connections, "timeouts": timeout_detail(&change), "vault": now.vault_name, "tables": s.tables.json(),
    });
    let mut detail = detail;
    if log_in {
        detail["vaultVersion"] = json!(found);
    }
    let id = at.begin("role.set", &s.name, detail)?;
    let mut kept = None;
    if log_in && !ask.dry_run {
        let entry = now.vault_name.clone().unwrap_or_default();
        // The entry's name is in the record before its value changes, so a
        // crash from here on can be settled.
        let made = record::update(&Role { vault_name: Some(entry.clone()), ..role.clone() })
            .and_then(|()| password::make(ask.secrets, ask.project_id, &entry, &at.row, &role));
        match made {
            Ok(k) => kept = Some(k),
            Err(e) => {
                at.finish_failed(&id, None);
                record::update(&role)?;
                return Err(e);
            }
        }
    }
    if let Some(k) = &kept {
        body.push_str(&sql::password(&pg, &k.verifier));
    }
    if log_in || more_connections {
        body.push_str(&sql::login_on(&db, &pg, now.connection_limit.unwrap_or(DEFAULT_CONNECTIONS)));
    }
    // Also for a plain role that becomes a login: one that skips row
    // security may be in it.
    if log_in || s.bypass_rls == Some(true) {
        body.push_str(&at.alone(None));
    }
    let changes: Vec<&str> = std::iter::once(pg.as_str()).chain(may.also.iter().map(String::as_str)).collect();
    let step = Step { id: &id, operation: "role.set", role: &s.name, changes: &changes, with: &[], body: &body, end_sessions: (s.login == Some(false)).then_some(pg.as_str()) };
    let d = match at.take(&step) {
        Ok(d) => d,
        Err(x) => {
            if x.settled {
                password::forget_verifier(ask.secrets, kept.as_ref().map(|k| k.verifier_ref.as_str()));
            } else if let Some(k) = &mut kept {
                k.undo(ask.secrets, ask.project_id, &at.row, &role);
                record::update(&role)?;
            }
            return Err(x.error);
        }
    };
    if !ask.dry_run {
        if let Some(k) = kept {
            now.verifier_ref = Some(k.verifier_ref);
        } else if !now.login {
            now.verifier_ref = None;
        }
        record::update(&now)?;
        if !now.login && role.login {
            password::turn_off(ask.project_id, &at.row, &role)?;
        }
        if now.verifier_ref != role.verifier_ref {
            password::forget_verifier(ask.secrets, role.verifier_ref.as_deref());
        }
    }
    at.done(&step, &d)?;
    if log_in {
        lines.insert(0, format!("{} can log in to {db}, and to no other database.", s.name));
        lines.extend(login_lines(&ask, &now, ask.dry_run));
    } else if more_connections {
        lines.push(format!("{} may have {} connections at once.", s.name, now.connection_limit.unwrap_or(DEFAULT_CONNECTIONS)));
    }
    Ok(at.answer(&step, &d, lines, json!({ "realName": pg, "vault": now.vault_name.filter(|_| now.login), "sql": may.sql })))
}

/// `role set app:<app> --timeout …`: on the App's logins now, and kept, so
/// a login made anew gets them too.
fn set_app(ask: Ask<'_>, app: &str, s: &Set) -> Result<Value, StepError> {
    check_app_name(app)?;
    if !s.tables.empty() {
        return Err(rights::not_for_apps(app));
    }
    if s.login.is_some() || s.bypass_rls.is_some() || s.set_principal.is_some() || s.connections.is_some() || s.vault.is_some() {
        return Err(StepError::usage("usage", format!("{PRODUCT_NAME} looks after an App's login itself. For app:{app} you can set --timeout only.")));
    }
    let at = At::open(ask, Weight::Light)?;
    let there = app_there(&at.row, app)?;
    let change = timeouts_of(&s.timeouts, at.cl.major)?;
    let before = record::app_timeouts(&at.row.id, app)?;
    let now = merged(&before, &change);
    if now == before {
        return Ok(at.nothing(&s.name, format!("{} has those time limits already. Nothing to do.", s.name)));
    }
    let body: String = there.logins.iter().flat_map(|l| change.iter().filter_map(|(w, v)| sql::timeout(&at.row.name, l, w, v.as_deref()))).collect();
    let id = at.begin("role.set", &s.name, json!({ "timeouts": timeout_detail(&change), "logins": there.logins }))?;
    let step = Step { id: &id, operation: "role.set", role: &s.name, changes: &[], with: &there.logins, body: &body, end_sessions: None };
    if !ask.dry_run {
        // What is kept counts: a crash in between is settled from it.
        record::put_app_timeouts(&at.row.id, app, &now)?;
    }
    let d = match at.take(&step) {
        Ok(d) => d,
        Err(x) => {
            if !x.settled && !ask.dry_run {
                record::put_app_timeouts(&at.row.id, app, &before)?;
            }
            return Err(x.error);
        }
    };
    at.done(&step, &d)?;
    let mut lines: Vec<String> = change
        .iter()
        .map(|(w, v)| match v {
            Some(v) => format!("{w}: {v}, for {app}'s login in {} only.", at.row.name),
            None => format!("{w}: no limit of its own any more for {app}'s login in {}.", at.row.name),
        })
        .collect();
    lines.push(format!("{TIMEOUT_NOTE} {PRODUCT_NAME} sets them again when the App gets a new login."));
    Ok(at.answer(&step, &d, lines, json!({})))
}

/// The time limits kept for an App on the database, for `login`: what App
/// connect adds to the statements that make the login anew.
pub fn app_timeouts_sql(database_id: &str, db: &str, group: &str, login: &str, major: u32) -> Result<String, StepError> {
    let app: Option<String> = record::with(|c| {
        use rusqlite::OptionalExtension as _;
        c.query_row("SELECT app_id FROM app_db_connections WHERE database_id = ?1 AND group_role = ?2 LIMIT 1", [database_id, group], |r| r.get(0)).optional()
    })?;
    let Some(app) = app else { return Ok(String::new()) };
    Ok(record::app_timeouts(database_id, &app)?
        .iter()
        .filter(|(w, _)| major == 0 || major >= 17 || w.as_str() != "transaction")
        .filter_map(|(w, v)| sql::timeout(db, login, w, Some(v)))
        .collect())
}

// ── password ─────────────────────────────────────────────────────────

pub fn new_password(ask: Ask<'_>, name: &str) -> Result<Value, StepError> {
    if app_of(name).is_some() {
        return Err(StepError::usage("usage", format!("{PRODUCT_NAME} looks after an App's login itself: {CLI_NAME} app db connect makes it a new one.")));
    }
    let at = At::open(ask, Weight::Light)?;
    let role = at.role(name)?;
    if !role.login {
        return Err(StepError::refused("no_login", format!("{name} can't log in, so it has no password. To let it: {CLI_NAME} db role set {name} --login{}.", ask.flag())));
    }
    let holders = password::holders(ask.project_id, &role)?;
    let seen = settle::look(ask.ops, &at.row, &role.pg_role)?.ok_or_else(|| role_missing(name, &at.row.name, &ask.flag()))?;
    if seen.comment != sql::mark(&role.id) {
        return Err(not_the_same(name, &role.pg_role, &ask.flag()));
    }
    let entry = password::entry_name(None, &role)?;
    let found = password::check_entry(ask.project_id, &entry, &at.row, &role)?;
    let id = at.begin("role.password", name, json!({ "vault": entry, "vaultVersion": found }))?;
    let mut kept = None;
    if !ask.dry_run {
        match password::make(ask.secrets, ask.project_id, &entry, &at.row, &role) {
            Ok(k) => kept = Some(k),
            Err(e) => {
                at.finish_failed(&id, None);
                return Err(e);
            }
        }
    }
    let mut body = String::new();
    if let Some(k) = &kept {
        body.push_str(&sql::password(&role.pg_role, &k.verifier));
    }
    // A restore to a moment turned it off: on again.
    let back_on = !seen.login || !seen.connect;
    if back_on {
        body.push_str(&sql::login_on(&at.row.name, &role.pg_role, role.connection_limit.unwrap_or(DEFAULT_CONNECTIONS)));
        body.push_str(&at.alone(None));
    }
    if body.is_empty() {
        body.push_str("NULL;\n");
    }
    let step = Step { id: &id, operation: "role.password", role: name, changes: &[&role.pg_role], with: &[], body: &body, end_sessions: None };
    let d = match at.take(&step) {
        Ok(d) => d,
        Err(x) => {
            if x.settled {
                password::forget_verifier(ask.secrets, kept.as_ref().map(|k| k.verifier_ref.as_str()));
            } else if let Some(k) = &mut kept {
                k.undo(ask.secrets, ask.project_id, &at.row, &role);
            }
            return Err(x.error);
        }
    };
    if let Some(k) = kept {
        record::update(&Role { verifier_ref: Some(k.verifier_ref), vault_name: Some(entry.clone()), ..role.clone() })?;
        password::forget_verifier(ask.secrets, role.verifier_ref.as_deref());
    }
    at.done(&step, &d)?;
    let mut lines = vec![if ask.dry_run {
        format!("{name} would get a new password, in your vault as {entry}.")
    } else {
        format!("{name} has a new password, in your vault as {entry}. The old one stops working at once; connections that are open stay open until they end.")
    }];
    if back_on {
        lines.push(format!("{name} can log in again."));
    }
    if !holders.is_empty() {
        lines.push("These have the old one. They fail at their next login, until they read the new value:".into());
        lines.extend(holders.iter().map(|(k, n)| format!("  {k} {n}")));
    }
    let who: Vec<Value> = holders.iter().map(|(k, n)| json!({ "kind": k, "name": n })).collect();
    Ok(at.answer(&step, &d, lines, json!({ "vault": entry, "holders": who })))
}

// ── join and leave ─────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct Join {
    /// The group: the role whose rights the member gets.
    pub role: String,
    pub member: String,
    pub inherit: bool,
    pub can_set: bool,
}

fn never(role: &str) -> StepError {
    let what = if role.starts_with("pg_") { format!("{role} is one of Postgres's own roles") } else { format!("{role} is a login {PRODUCT_NAME} looks after") };
    StepError::refused("never_available", format!("{what}, and it can't be given to anyone: what it may do reaches past this database. It can't be requested."))
}

pub fn join(ask: Ask<'_>, g: &Join) -> Result<Value, StepError> {
    if g.role == "agent" || g.role.starts_with("pg_") || app_of(&g.role).is_some() {
        return Err(never(&g.role));
    }
    if g.role == g.member {
        return Err(StepError::usage("usage", format!("{} can't be a member of itself.", g.role)));
    }
    let app = app_of(&g.member);
    if let Some(a) = app {
        check_app_name(a)?;
    }
    let at = At::open(ask, Weight::Light)?;
    let role = at.role(&g.role)?;
    if role.owner {
        return Err(owner_alone(&g.role));
    }
    if role.bypass_rls {
        return Err(bypass_alone(&g.role));
    }
    let member = match (app, g.member.as_str()) {
        (Some(a), _) => app_there(&at.row, a)?.group,
        (_, "agent") => format!("{}_agent", at.row.name),
        (_, m) => {
            let m = at.role(m)?;
            if m.owner {
                return Err(owner_alone(&m.name));
            }
            if m.bypass_rls && !role.plain() {
                return Err(bypass_alone(&m.name));
            }
            m.pg_role
        }
    };
    let detail = json!({ "member": g.member, "memberRealName": member, "inherit": g.inherit, "set": g.can_set });
    let id = at.begin("role.join", &g.role, detail)?;
    let mut body = sql::group_guard(&role.pg_role, &at.groups(&at.roles));
    body.push_str(&sql::grant(&role.pg_role, &member, g.inherit, g.can_set));
    body.push_str(&at.alone(None));
    let with = [member.clone()];
    let step = Step { id: &id, operation: "role.join", role: &g.role, changes: &[&role.pg_role, &member], with: &with, body: &body, end_sessions: None };
    let d = at.take(&step).map_err(|x| x.error)?;
    if !ask.dry_run {
        record::put_member(&at.row.id, &Member { role: role.pg_role.clone(), member: member.clone(), member_label: g.member.clone(), inherit: g.inherit, can_set: g.can_set })?;
    }
    at.done(&step, &d)?;
    let how = match (g.inherit, g.can_set) {
        (true, _) => format!("{} has everything {} may do.", g.member, g.role),
        (false, true) => format!("{} can become {} with SET ROLE, and has none of its rights before that.", g.member, g.role),
        (false, false) => format!("{} is a member of {}, for checks only: it has none of its rights and can't become it.", g.member, g.role),
    };
    Ok(at.answer(&step, &d, vec![how], json!({ "member": g.member })))
}

pub fn leave(ask: Ask<'_>, member: &str, role: &str) -> Result<Value, StepError> {
    let own_pg = role.strip_prefix("pg_").is_some_and(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
    if !own_pg && (role == "agent" || app_of(role).is_some()) {
        return Err(StepError::refused("never_available", format!("{PRODUCT_NAME} looks after who is in {role} itself. An App loses it with {CLI_NAME} app db disconnect.")));
    }
    let app = app_of(member);
    if let Some(a) = app {
        check_app_name(a)?;
    }
    let at = At::open(ask, Weight::Light)?;
    let pg_role = if own_pg { role.to_string() } else { at.role(role)?.pg_role };
    let members: Vec<String> = match (app, member) {
        (Some(a), _) => {
            let t = app_there(&at.row, a)?;
            std::iter::once(t.group).chain(t.logins).collect()
        }
        (_, "agent") => vec![format!("{}_agent", at.row.name)],
        (_, m) => vec![at.role(m)?.pg_role],
    };
    let id = at.begin("role.leave", role, json!({ "member": member, "memberRealNames": members }))?;
    let body = sql::revoke(&pg_role, &members);
    let changes: Vec<&str> = std::iter::once(&pg_role).chain(&members).map(String::as_str).collect();
    let step = Step { id: &id, operation: "role.leave", role, changes: &changes, with: &members, body: &body, end_sessions: None };
    let d = at.take(&step).map_err(|x| x.error)?;
    if !ask.dry_run {
        for m in &members {
            record::forget_member(&at.row.id, &pg_role, m)?;
        }
    }
    at.done(&step, &d)?;
    let line = if d.count == 0 { format!("{member} wasn't a member of {role}. Nothing to do.") } else { format!("{member} isn't a member of {role} any more.") };
    Ok(at.answer(&step, &d, vec![line], json!({ "member": member })))
}

// ── drop ─────────────────────────────────────────────────────────────

pub fn drop(ask: Ask<'_>, name: &str, yes: bool, drop_policies: bool) -> Result<Value, StepError> {
    if !yes && !ask.dry_run {
        return Err(StepError::usage("usage", format!("Dropping a role needs --yes. To see first what would go: {CLI_NAME} db role drop {name} --dry-run{}.", ask.flag())));
    }
    let at = At::open(ask, Weight::Heavy)?;
    let db = at.row.name.clone();
    let role = at.role(name)?;
    let pg = role.pg_role.clone();
    let seen = settle::look(ask.ops, &at.row, &pg)?;
    let (there, ours) = (seen.is_some(), seen.is_some_and(|s| s.comment == sql::mark(&role.id)));
    // One that isn't K2's stays as it is: only the record of K2's own goes.
    let look = if ours { sql::ask(ask.ops, &at.cl, &db, &sql::drop_look(&pg))? } else { Vec::new() };
    let owned: Vec<String> = sql::tagged(&look, "k2owned").into_iter().map(|r| r.join("|")).collect();
    let more: i64 = sql::tagged(&look, "k2ownedmore").first().and_then(|r| r[0].parse().ok()).unwrap_or(0);
    let policies: Vec<String> = sql::tagged(&look, "k2policy").into_iter().map(|r| r.join("|")).collect();
    if !owned.is_empty() {
        let rest = if more > 0 { format!(" and {more} more") } else { String::new() };
        return Err(StepError::refused(
            "role_owns_things",
            format!("{name} still owns {}{rest}. Move or drop them first: ALTER TABLE … OWNER TO.", owned.join(", ")),
        )
        .with(json!({ "owns": owned, "more": more })));
    }
    if !policies.is_empty() && !drop_policies && !ask.dry_run {
        let (is, goes) = if policies.len() == 1 { ("Policy", "names only") } else { ("Policies", "name only") };
        return Err(StepError::refused(
            "role_in_policy",
            format!("{is} {} {goes} {name}, and would go with it. Add --drop-policies if that's what you want.", policies.join(", ")),
        )
        .with(json!({ "policies": policies })));
    }
    let id = at.begin("role.drop", name, json!({ "realName": pg, "dropPolicies": drop_policies, "policies": policies }))?;
    // A restore to an earlier moment can have taken it away already.
    let body = if ours { sql::drop(&pg, drop_policies || ask.dry_run) } else { "NULL;\n".to_string() };
    let changes: &[&str] = if ours { &[&pg] } else { &[] };
    let step = Step { id: &id, operation: "role.drop", role: name, changes, with: &[], body: &body, end_sessions: ours.then_some(pg.as_str()) };
    let d = at.take(&step).map_err(|x| x.error)?;
    if !ask.dry_run {
        password::turn_off(ask.project_id, &at.row, &role)?;
        password::forget_verifier(ask.secrets, role.verifier_ref.as_deref());
        record::mark_dropped(&role)?;
    }
    at.done(&step, &d)?;
    let mut lines = vec![format!("{name} is gone from {db}.")];
    if ask.dry_run {
        lines = vec![format!("{name} would go from {db}, with its open sessions and everything it may do.")];
    }
    if there && !ours {
        lines.push(format!("The role {pg} in Postgres isn't the one {PRODUCT_NAME} made, so it stays as it is."));
    }
    if let Some(v) = role.vault_name.as_deref().filter(|_| role.login) {
        lines.push(format!("Its vault entry {v} {} turned off.", if ask.dry_run { "would be" } else { "is" }));
    }
    if !policies.is_empty() {
        lines.push(format!("These policies name only {name} and {} with it: {}.", if ask.dry_run { "would go" } else { "went" }, policies.join(", ")));
        if ask.dry_run && !drop_policies {
            lines.push("To do it, add --drop-policies.".into());
        }
    }
    Ok(at.answer(&step, &d, lines, json!({ "policies": policies })))
}

// ── using a login ────────────────────────────────────────────────────

/// A role to use as it is. One whose last step was cut off is settled first:
/// its vault may have a password that Postgres doesn't.
fn usable(ask: &Ask<'_>, row: &DbRow, name: &str) -> Result<Role, StepError> {
    if record::cut_off()?.iter().any(|s| s.database_id == row.id && s.role.as_deref() == Some(name)) {
        let _busy = crate::switch::DbBusy::turn(&row.name)
            .map_err(|_| StepError::failed("db_busy", format!("Another change is running on {}. Try again in a moment.", row.name)))?;
        if let Some((_, why)) = settle::of_database(ask.ops, ask.secrets, &row.id)?.open.iter().find(|(n, _)| n == name) {
            return Err(unsettled(name, why));
        }
    }
    record::role(&row.id, name)?.filter(Role::ready).ok_or_else(|| no_such_role(name, &row.name, &ask.flag()))
}

/// What `db run --role` gives its command: the login and its password. Only
/// that command's route answers it, to the CLI, which never prints it.
pub fn connection(ask: Ask<'_>, name: &str) -> Result<Value, StepError> {
    let row = ask.row()?;
    access::may_use(&row.name)?;
    let role = usable(&ask, &row, name)?;
    if !role.login {
        return Err(StepError::refused("no_login", format!("{name} can't log in. To let it: {CLI_NAME} db role set {name} --login{}.", ask.flag())));
    }
    let pw = password::current(ask.project_id, &role)?;
    let cl = ops::cluster_of_row(&row)?;
    Ok(json!({
        "ok": true,
        "db": row.name,
        "role": name,
        "dsn": ops::role_login_url(&row, &role.pg_role, &pw)?,
        "host": "127.0.0.1",
        "port": cl.port,
        "user": role.pg_role,
        "password": pw,
    }))
}

/// `db dsn --ref --role`: where the vault keeps the login's URL, for a
/// service that isn't started by `db run`. Never the URL itself.
pub fn reference(ask: Ask<'_>, name: &str) -> Result<Value, StepError> {
    let row = ask.row()?;
    access::may_use(&row.name)?;
    let role = usable(&ask, &row, name)?;
    let Some(entry) = role.vault_name.as_deref().filter(|_| role.login) else {
        return Err(StepError::refused("no_login", format!("{name} can't log in. To let it: {CLI_NAME} db role set {name} --login{}.", ask.flag())));
    };
    Ok(json!({ "ok": true, "db": row.name, "role": name, "name": entry, "ref": password::reference(ask.project_id, &role)? }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_limits_are_checked_word_by_word() {
        let t = |w: &str, v: Option<&str>| (w.to_string(), v.map(str::to_string));
        let ok = timeouts_of(&[t("statement", Some("30s")), t("lock", None)], 17).expect("ok");
        assert_eq!(ok, [t("statement", Some("30s")), t("lock", None)]);
        assert!(timeouts_of(&[t("transaction", Some("1min"))], 17).is_ok());
        for (bad, major) in [
            (vec![t("work_mem", Some("1s"))], 17),
            (vec![t("transaction", Some("1min"))], 16),
            (vec![t("lock", Some("5"))], 17),
            (vec![t("lock", Some("5s")), t("lock", Some("6s"))], 17),
        ] {
            assert_eq!(timeouts_of(&bad, major).unwrap_err().exit, 2, "{bad:?}");
        }
        let have: Timeouts = [("statement".to_string(), "30s".to_string()), ("lock".to_string(), "1s".to_string())].into();
        let now = merged(&have, &[t("lock", None), t("idle", Some("1h"))]);
        assert_eq!(now.into_iter().collect::<Vec<_>>(), [("idle".to_string(), "1h".to_string()), ("statement".to_string(), "30s".to_string())]);
    }

    #[test]
    fn a_name_in_use_is_said_without_naming_whose_it_is() {
        let e = || StepError::failed("postgres", "x").with(json!({ "sqlstate": "42710" }));
        let exact = Add { name: "loader".into(), exact_name: Some("app_loader".into()), ..Add::default() };
        let a = name_taken(e(), &exact, "app_loader", "jobs");
        assert_eq!((a.code, a.exit), ("name_not_free", 3));
        let b = name_taken(e(), &Add { name: "loader".into(), ..Add::default() }, "jobs__loader", "jobs");
        assert_eq!(b.code, "role_exists");
        let other = name_taken(StepError::failed("postgres", "x"), &exact, "app_loader", "jobs");
        assert_eq!(other.code, "postgres");
    }
}

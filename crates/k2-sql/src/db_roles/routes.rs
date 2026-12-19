//! `/cli/db/role` (one POST for every step), `/cli/db/role/connection` (what
//! `db run --role` gives its command), `/cli/db/roles` and
//! `/cli/db/history`. The body holds names and choices only; there is no
//! field for SQL, and an unknown one is refused.

use super::rights::Want;
use super::{list, steps, StepError};
use crate::identity::{resolve_caller, resolve_caller_params};
use crate::routes::{self, ok_json};
use crate::secrets::FileSecretStore;
use k2_daemon_ctx::CliResponse;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

pub const ROLE: &str = "/cli/db/role";
pub const CONNECTION: &str = "/cli/db/role/connection";
pub const LIST: &str = "/cli/db/roles";
pub const HISTORY: &str = "/cli/db/history";

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Body {
    #[serde(default)]
    project: String,
    db: Option<String>,
    #[serde(default)]
    test: bool,
    #[serde(default)]
    dry_run: bool,
    /// add | set | password | join | leave | drop
    #[serde(default)]
    op: String,
    /// The role's short name; `app:<app>` for `set --timeout`. For `join`
    /// and `leave` the one that does it: a role, `agent` or `app:<app>`.
    #[serde(default)]
    name: String,
    #[serde(default)]
    owner: bool,
    login: Option<bool>,
    bypass_rls: Option<bool>,
    set_principal: Option<bool>,
    exact_name: Option<String>,
    vault: Option<String>,
    connections: Option<u32>,
    /// `{"statement": "30s", "lock": null}`; null takes one away.
    #[serde(default)]
    timeouts: BTreeMap<String, Option<String>>,
    /// join / leave: the group; for `leave` also a `pg_` role.
    #[serde(default)]
    group: String,
    /// `all`, or tables with commas between them.
    #[serde(default)]
    read: String,
    #[serde(default)]
    write: String,
    #[serde(default)]
    no_access: String,
    inherit: Option<bool>,
    set: Option<bool>,
    #[serde(default)]
    yes: bool,
    #[serde(default)]
    drop_policies: bool,
}

pub fn answer(r: Result<Value, StepError>) -> CliResponse {
    match r {
        Ok(v) => ok_json(v),
        Err(e) => CliResponse { status: e.status(), content_type: "application/json", body: e.json().to_string() },
    }
}

/// K2 runs Postgres on Linux only (a test's own server counts).
fn supported() -> Result<(), CliResponse> {
    if crate::sql_supported() || routes::has_test_ops() {
        return Ok(());
    }
    Err(routes::unsupported())
}

fn parse(body: &[u8]) -> Result<Body, CliResponse> {
    serde_json::from_slice(body).map_err(|e| answer(Err(StepError::usage("usage", format!("invalid request: {e}")))))
}

fn need(v: &str, what: &str) -> Result<(), StepError> {
    if v.trim().is_empty() {
        return Err(StepError::usage("usage", format!("missing {what}")));
    }
    Ok(())
}

/// `POST /cli/db/role`.
pub fn handle_role(body: &[u8]) -> CliResponse {
    let b = match parse(body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    if let Err(r) = supported() {
        return r;
    }
    let (path, project_id) = match resolve_caller(&b.project) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let secrets = FileSecretStore::default();
    let ask = steps::Ask { ops: routes::ops(), secrets: &secrets, project_id: &project_id, path: &path, db: b.db.as_deref(), test: b.test, dry_run: b.dry_run };
    answer(step(ask, &b))
}

fn step(ask: steps::Ask<'_>, b: &Body) -> Result<Value, StepError> {
    need(&b.name, "the role's name")?;
    match b.op.as_str() {
        "add" => steps::add(
            ask,
            &steps::Add {
                name: b.name.clone(),
                owner: b.owner,
                login: b.login.unwrap_or(false),
                bypass_rls: b.bypass_rls.unwrap_or(false),
                vault: b.vault.clone(),
                connections: b.connections,
                exact_name: b.exact_name.clone(),
                tables: Want::of(&b.read, &b.write, &b.no_access)?,
            },
        ),
        "set" => steps::set(
            ask,
            &steps::Set {
                name: b.name.clone(),
                login: b.login,
                bypass_rls: b.bypass_rls,
                set_principal: b.set_principal,
                timeouts: b.timeouts.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
                vault: b.vault.clone(),
                connections: b.connections,
                tables: Want::of(&b.read, &b.write, &b.no_access)?,
            },
        ),
        "password" => steps::new_password(ask, &b.name),
        "join" => {
            need(&b.group, "the group")?;
            steps::join(ask, &steps::Join { role: b.group.clone(), member: b.name.clone(), inherit: b.inherit.unwrap_or(true), can_set: b.set.unwrap_or(true) })
        }
        "leave" => {
            need(&b.group, "the group")?;
            steps::leave(ask, &b.name, &b.group)
        }
        "drop" => steps::drop(ask, &b.name, b.yes, b.drop_policies),
        other => Err(StepError::usage("usage", format!("{other:?} isn't a role step: add, set, password, join, leave or drop"))),
    }
}

/// `POST /cli/db/role/connection {project, db?, test?, name}`: the login's
/// URL and password, for `db run --role` to hand to its command.
pub fn handle_connection(body: &[u8]) -> CliResponse {
    let b = match parse(body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    if let Err(r) = supported() {
        return r;
    }
    let (path, project_id) = match resolve_caller(&b.project) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let secrets = FileSecretStore::default();
    let ask = steps::Ask { ops: routes::ops(), secrets: &secrets, project_id: &project_id, path: &path, db: b.db.as_deref(), test: b.test, dry_run: false };
    answer(need(&b.name, "the role's name").and_then(|()| steps::connection(ask, &b.name)))
}

fn read(params: &HashMap<String, String>, f: impl Fn(steps::Ask<'_>) -> Result<Value, StepError>) -> CliResponse {
    if let Err(r) = supported() {
        return r;
    }
    let (path, project_id) = match resolve_caller_params(params) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let secrets = FileSecretStore::default();
    let db = params.get("db").map(String::as_str).filter(|s| !s.trim().is_empty());
    let test = routes::truthy_param(params, "test");
    answer(f(steps::Ask { ops: routes::ops(), secrets: &secrets, project_id: &project_id, path: &path, db, test, dry_run: false }))
}

/// `GET /cli/db/roles?project=&db=&test=&check=&platform=`.
pub fn handle_list(params: &HashMap<String, String>) -> CliResponse {
    read(params, |ask| {
        if routes::truthy_param(params, "platform") {
            list::platform_roles(ask)
        } else {
            list::list(ask, routes::truthy_param(params, "check"))
        }
    })
}

/// `GET /cli/db/history?project=&db=&test=`.
pub fn handle_history(params: &HashMap<String, String>) -> CliResponse {
    read(params, list::history)
}

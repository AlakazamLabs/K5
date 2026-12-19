//! Starting or restarting another agent from a one-off card: what `agent
//! restart` and `workspace launch` send for a workspace that isn't the
//! asker's. A message doesn't help there when that agent isn't running.
//!
//! The card names the agent and says whether a running session ends; nothing
//! runs once that is no longer so. What runs is made here from the agent
//! named, never the request as it came: the cell socket has put the asker's
//! own workspace on that one.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use super::said::{self, Said};
use super::walls::Refused;
use crate::own_workspace_routes::{is_claim_key, WORKSPACE_KEYS};

const LAUNCH: &str = "/cli/workspace/ensure-canonical-session";
const RESTART: &str = "/cli/workspace/ensure-pinned-chat";

const YOURSELF: &str = "You start and restart yourself with no card: run it without naming another agent.";
const ONE_AGENT: &str = "A card starts one agent that is on this server: name it by its handle (your agent list has them).";
const AS_IT_IS: &str = "A card starts an agent as it is set up: send only its name, and whether to restart it.";
const IT_RUNS: &str = "That agent is running: message it, or ask for a restart if it doesn't answer.";

pub(crate) fn is(path: &str) -> bool {
    matches!(path, LAUNCH | RESTART)
}

/// One agent to start, or to end and start again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Start {
    workspace: String,
    folder: String,
    restart: bool,
    path: &'static str,
}

impl Start {
    /// The request that runs: its query and body.
    pub(crate) fn request(&self) -> (BTreeMap<String, String>, Option<Value>) {
        match self.path {
            LAUNCH => (BTreeMap::from([("project".to_string(), self.folder.clone())]), None),
            _ => (BTreeMap::new(), Some(json!({ "project": self.folder, "forceRespawn": self.restart && self.runs() }))),
        }
    }

    /// What the card says it does, as that agent stands now.
    pub(crate) fn words(&self) -> String {
        what(&super::present::workspace_handle(&self.workspace), self.runs())
    }

    fn runs(&self) -> bool {
        let key = crate::canonical_session::canonical_key_for(&self.workspace);
        crate::v2_session_map::lookup_by_agent_name(&key).is_some()
    }
}

fn what(name: &str, runs: bool) -> String {
    if runs {
        format!("restart the agent {name}, which is running: its session ends now, and it starts again with the same conversation")
    } else {
        format!("start the agent {name}, which isn't running: no session ends")
    }
}

/// The agent this request starts, or why no card may; `None` on any other
/// route.
pub(crate) fn start(req: &Refused<'_>, said: Option<&Said>) -> Option<Result<Start, &'static str>> {
    let path = match req.path {
        LAUNCH => LAUNCH,
        RESTART => RESTART,
        _ => return None,
    };
    Some(named(req, said).and_then(|(workspace, folder)| {
        let s = Start { workspace, folder, restart: restarts(req)?, path };
        if s.runs() && !s.restart {
            return Err(IT_RUNS);
        }
        Ok(s)
    }))
}

/// The one other workspace the request names: its id and folder.
fn named(req: &Refused<'_>, said: Option<&Said>) -> Result<(String, String), &'static str> {
    let claims = req.params.iter().filter(|(k, _)| is_claim_key(k)).map(|(_, v)| v.trim().to_string());
    let all = WORKSPACE_KEYS.iter().flat_map(|k| said::values(req, said, k)).chain(claims).filter(|v| !v.is_empty());
    let mut other = None;
    for v in all {
        let id = super::routes::workspace_id_of(&v).ok_or(ONE_AGENT)?;
        if id != req.workspace_id && other.replace(id.clone()).is_some_and(|before| before != id) {
            return Err(ONE_AGENT);
        }
    }
    let id = other.ok_or(YOURSELF)?;
    let folder = crate::workspace_msg::resolve_workspace(&id).ok_or(ONE_AGENT)?;
    Ok((id, folder))
}

/// Does it end a running session? Anything else it asks for (another model,
/// a new conversation) is no card's.
fn restarts(req: &Refused<'_>) -> Result<bool, &'static str> {
    let Some(body) = req.body.and_then(Value::as_object) else { return Ok(false) };
    if body.keys().any(|k| k != "forceRespawn" && !WORKSPACE_KEYS.contains(&k.as_str())) {
        return Err(AS_IT_IS);
    }
    match body.get("forceRespawn") {
        None => Ok(false),
        Some(v) => v.as_bool().filter(|_| req.path == RESTART).ok_or(AS_IT_IS),
    }
}

#[cfg(test)]
#[path = "start_cards_tests.rs"]
mod tests;

//! Kessel on at setup (prd-k5-admin-agent-v3 C-16: Kessel
//! has the switch on from the start).
//!
//! Never a default in code: the Owner's own setup step turns it on. The
//! Kessel sheet's pre-ticked line ("Let Kessel manage your other agents'
//! permissions. You can turn this off any time.") sends `adminAgent: true`
//! with `POST /cli/first-run/kessel`, and one owner check (binding
//! [`SETUP_BINDING`], never the terminal method) covers the server switch
//! and Kessel's. A server that already has a Kessel can take the same step
//! later through `POST /cli/admin-agent/setup` (an Owner, with the check).
//!
//! [`turn_on`] does the step after the check, in C-16's order: Kessel's
//! "Manage the org chart" off (C-5.4, C-16.7); the server switch and
//! Kessel's on (no other agent comes back with it); the oversight context layer (once); its teaching. Kessel's
//! folder fence is left as it is: a setting of its own, on every system.

use k2_core::admin_agent as core;
use serde_json::{json, Value};

/// A setup step that failed for a reason of its own.
pub const FAILED: &str = "admin_agent_setup_failed";

/// The owner check's binding for the setup step (action `admin-agents`).
pub const SETUP_BINDING: &str = "setup:kessel";

/// What [`turn_on`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    pub workspace_id: String,
    pub org_chart_turned_off: bool,
    pub layer_added: bool,
}

impl Done {
    /// What was done, and what the switch says about Kessel on this
    /// computer ([`super::about`]).
    pub fn json(&self) -> Value {
        let mut m = super::about(&self.workspace_id);
        m.insert("on".into(), json!(true));
        m.insert("workspace".into(), json!(self.workspace_id));
        m.insert("orgChartTurnedOff".into(), json!(self.org_chart_turned_off));
        m.insert("contextLayerAdded".into(), json!(self.layer_added));
        Value::Object(m)
    }
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// After the Owner's check passed: make the server's Kessel its admin
/// agent. `by` is the Owner's stamp.
pub(crate) fn turn_on(by: &str) -> Result<Done, (&'static str, String)> {
    let failed = |e: String| (FAILED, e);
    if !core::prereqs::met() {
        return Err((k2_core::admin_agent::codes::NOT_AVAILABLE, core::NOT_AVAILABLE_HINT.into()));
    }
    let kessel = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::orchestrator::live_kessel(&conn).map_err(|e| failed(e.to_string()))?
    }
    .ok_or_else(|| failed(format!("this server has no {}", k2_core::brand::SERVER_AGENT_NAME)))?;
    let ws = kessel.workspace_id.clone();
    // C-5.4 / C-16.7: an admin agent never holds "Manage the org chart".
    let org_chart_turned_off = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let held = k2_core::org_chart::store::agents_can_manage(&conn, &ws);
        if held {
            k2_core::org_chart::store::set_agents_can_manage(&conn, &ws, false).map_err(failed)?;
        }
        held
    };
    let at = now();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        // Rules accepted in an earlier turn go back to proposed, as the one
        // agent switch does: a setup run again never brings an old rule
        // back live unseen (the Steward, 12-05). Before the switch.
        core::reshow_rules(&conn, &ws).map_err(|e| failed(e.to_string()))?;
        core::start_server(&conn, &ws, by, at).map_err(|e| failed(e.to_string()))?;
        core::set_agent(&conn, &ws, true, by, at, &[]).map_err(|e| failed(e.to_string()))?;
    }
    let layer_added = core::ensure_oversight_layer(&ws, &kessel.path, &kessel.name, &crate::permission::present::workspace_handle(&ws), at).map_err(failed)?;
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new("admin_agent.switch", by, format!("setup {ws} on (server on)"), "-", "-", "first-run"));
    super::routes::teach(&ws);
    Ok(Done { workspace_id: ws, org_chart_turned_off, layer_added })
}

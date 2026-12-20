//! The owner's one notice about the database switch. "Let this agent create
//! databases" lets an agent manage everything in its own workspace's
//! databases (`db role`), with no card. Nobody is asked again: a server
//! where an agent has the switch on when it updates gets one notice
//! (Tickets, owners only) saying what a yes allows and where to turn it off.
//! It runs once the database is up on the new version (on Linux the update
//! has confirmed itself by then), and never again: the settings file is
//! marked ([`NOTICE_KEY`]).

use k2_core::product_name;

/// The settings key that records the pass.
pub const NOTICE_KEY: &str = "dbRolesNoticeDone";

/// The notice's title.
pub const NOTICE_TITLE: &str = "\u{201c}Let this agent create databases\u{201d} allows more now";

/// Who files it (the notice's agent name).
const BY: &str = "db";

/// What the notice says, naming the agents that have the switch on.
pub fn body(agents: &[String]) -> String {
    format!(
        concat!(
            "Since this update, an agent with \u{201c}Let this agent create databases\u{201d} on can also manage everything in its own workspace's databases: ",
            "tables, data, logins, their rights and passwords. It can make logins that work outside its sessions, let one skip row rules, and read their history. ",
            "It still reaches no other workspace's database, and ", product_name!(), " keeps every password in your vault. It is on for: {}. ",
            "Nothing needs doing. To turn it off for an agent: Settings \u{2192} Workspaces / Agents \u{2192} <agent> \u{2192} Permissions \u{2192} Database."
        ),
        agents.join(", ")
    )
}

/// The workspaces whose agent has the switch on.
pub fn switched_on() -> Result<Vec<String>, String> {
    Ok(k2_core::projects_ops::projects_list()?.into_iter().filter(|p| p.db_agent_access == "write").map(|p| p.name).collect())
}

/// Once per server. Returns whether it filed the notice.
pub fn notify() -> bool {
    // Unreadable now: nothing is marked, the next start looks again.
    let agents = match switched_on() {
        Ok(a) => a,
        Err(e) => {
            k2_core::log_debug!("ERROR [db] the database switch notice: no workspaces ({e})");
            return false;
        }
    };
    match k2_core::app_settings::mark_once(NOTICE_KEY) {
        Ok(true) if !agents.is_empty() => {}
        Ok(_) => return false,
        Err(e) => {
            // Nothing was marked: the next start tries again.
            k2_core::log_debug!("ERROR [db] the database switch notice: {e}");
            return false;
        }
    }
    match crate::feedback_routes::file_owners_only_notice(k2_core::db::AUDIT_SENTINEL_IDS[0], BY, NOTICE_TITLE, &body(&agents)) {
        Ok(_) => true,
        Err(e) => {
            k2_core::log_debug!("ERROR [db] the database switch notice: {e}");
            false
        }
    }
}

#[cfg(test)]
#[path = "db_switch_notice_tests.rs"]
mod tests;

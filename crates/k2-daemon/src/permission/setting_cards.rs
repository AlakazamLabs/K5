//! A server setting on a one-off card (`request.once` of
//! `POST /cli/settings/update`).
//!
//! Every key the route reads is in exactly one group below, which says
//! whether a card may change it and who answers. The card names each setting
//! the request changes, from what to what, in the settings page's own words
//! (`src/shared/server-setting-words.json`, which the page reads too).
//! Nothing runs once one of them has another value than the card shows.

use std::sync::OnceLock;

use k2_core::app_settings::BootStatusPublic;
use serde_json::{json, Map, Value};

use super::actions::request_once::scrub;

pub(crate) const ROUTE: &str = "/cli/settings/update";

/// What agents may do here: a card, saying what changes.
pub(crate) const AGENTS: &[&str] = &[
    "agentsCanCreateConnections", "allowRemoteInstruct", "mailAgentSend", "dnsManageEnabled", "agentHooks",
    "allowClonePersonalComputers", "appsProcessEngine",
];

/// How this server is reached, and which app people sign in to their mail
/// with: a card that an Owner answers.
pub(crate) const DOORS: &[&str] = &[
    "apiEnabled", "federationEnabled", "remoteSessionsEnabled", "webClientEnabled", "connectLoginIngress",
    "bootStatusPublic", "listenLan", "lanScope", "lanAdvertise", "airgap", "crossBrandClients",
    "mailOauthGmailClientId", "mailOauthMicrosoftClientId", "mailOauthMicrosoftTenant",
];

const MAIL_APPS: &[&str] = &["mailOauthGmailClientId", "mailOauthMicrosoftClientId", "mailOauthMicrosoftTenant"];

/// The server's own sign-in door for Apps, which `/cli/app/auth/set` turns on
/// or off when it names no App. It isn't kept with the settings.
pub(crate) const APP_DOOR: &str = "appSignInDoor";
const APP_DOOR_ROUTE: &str = "/cli/app/auth/set";

/// Postal's own settings route, and the settings its keys write. Turning
/// Postal on has its own card.
const POSTAL_ROUTE: &str = "/cli/postal/settings";
pub(crate) const POSTAL: &[(&str, &str)] = &[("enabled", "postalEnabled"), ("adminsMayAccept", "postalAdminsMayAccept")];

/// The other POST routes that write one of the [`DOORS`] and may have a
/// card: theirs asks whom the setting's own card asks. No other route writes
/// a setting that never has a card.
pub(crate) const OTHER_ROUTES: &[(&str, &[&str])] =
    &[("/cli/remote-session/enable", &["remoteSessionsEnabled"]), ("/cli/remote-session/disable", &["remoteSessionsEnabled"])];

/// The card system itself: never a card.
pub(crate) const CARD_SYSTEM: &[&str] = &[
    "permissionCards", "permissionCardsDefaultApplied", "cardTiers", "cardTiersDefaultApplied", "generalCards",
    "cardForPreview",
];

/// Who cards go to: its own card (`permission.approvers`).
pub(crate) const CARD_READERS: &[&str] = &["permissionApprovers"];

/// How people sign in, and a person's own confirm: never a card.
pub(crate) const SIGN_IN: &[&str] = &["connectMfa", "crossBrandClientsConfirmToken"];

/// Where this server sends its keys and messages: never a card.
pub(crate) const SENT_TO: &[&str] = &["connectDbUrl", "pushGatewayUrl", "pushGatewayToken"];

/// Settings a settings write never changes, whoever sends it: no card.
pub(crate) const REFUSED: &[&str] = &[
    "ownerAccounts", "ownerColor", "ownerAccountPrompt", "ownerDisplayNameCarried", "llmAccountsStorage",
    "postalEnabled", "postalAdminsMayAccept", "k5CliBeta", "k5CliDefaultApplied", "compliance", "adminAgents",
    "admin_agents", "projects", "useAgentPane", "kesselTerm",
];

/// Every other setting: a card, saying what changes.
pub(crate) const ORDINARY: &[&str] = &[
    "terminal", "keybindings", "projectSettings", "focusGroupsEnabled", "activeFocusGroupId", "sidebarCollapsed",
    "leftPanelOpen", "rightPanelOpen", "leftPanelActiveTab", "rightPanelActiveTab", "leftPanelTabs", "rightPanelTabs",
    "sessionArchiveDays", "workspaceLayouts", "defaultAgent", "defaultModels", "timer", "agenticSystemsEnabled",
    "keepDaemonOnQuit", "claudeAuthAutoRefresh", "lastActiveProjectId", "lastActiveWorkspaceId", "activeWindowHours",
    "paneSilenceWindowHours",
    "ownerDisplayName", "ownerTimezone", "orgChart", "orgChartNight", "computePreview", "usageSingleRecord",
    "usageSingleRecordDefaultApplied", "dbRolesNoticeDone", "usageAntigravityLimits", "usageAntigravityLimitsDefaultApplied",
    "usageAntigravityTokens", "agentProcessNames",
    "ciPreview", "voiceRoomsPreview", "homeChat", "homeChatPush", "homeChatPushPreviews", "linkPreviews",
    "boardFilePreview", "betaUpdates", "setupChecklist", "kesselFirstRun", "videoRoomsPreview", "voiceTunnelPreview",
    "voiceRoomsCount", "computePlacement", "gardenAccess", "apps", "appsAutoPrepare", "appsEngineHeal",
    "completionSoundEnabled", "completionSoundVolume", "completionSound", "controlHostFallback", "pushMessagePreviews",
    "pushE2E", "mailAddressCap", "mailQuotaBytes", "mailQuotaMessages", "docsMemoryBudgetMib", "docsSaveImmediately",
    "docsExportWallSecs", "docsExportMemoryMib", "docsExportMaxOutputMib", "docsExportWorkers", "multiplayerCores",
    "multiplayerTypesOff",
    "mailDefaultDomain", "linkedCalendars", "editor", "style", "wakeScheduler", "keepAwake", "tickets", "appsPreview", "companion",
];

/// Why a setting that a settings write never changes gets no card.
const REFUSED_REASON: &str = "A settings write never changes this setting, whoever allows it: it has a command of its own.";

/// One setting a request changes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Change {
    /// The setting, and the part of it (`terminal.ptyd`).
    pub path: String,
    /// Its value now; null when it has none.
    pub from: Value,
    pub to: Value,
}

/// The settings a kept request asks to change; none when it is another
/// route's, or no object.
fn asked<'a>(path: &str, body: Option<&'a Value>) -> Option<&'a Map<String, Value>> {
    body.filter(|_| path == ROUTE)?.as_object()
}

fn known(key: &str) -> bool {
    [AGENTS, DOORS, CARD_SYSTEM, CARD_READERS, SIGN_IN, SENT_TO, ORDINARY].iter().any(|g| g.contains(&key))
}

/// Why this settings write gets no card whatever the never-list says.
pub(crate) fn refusal(path: &str, body: Option<&Value>) -> Option<String> {
    let mut keys = asked(path, body)?.keys();
    let key = keys.find(|k| !known(k))?;
    Some(if REFUSED.contains(&key.as_str()) { REFUSED_REASON.to_string() } else { format!("This server has no setting called {key}.") })
}

/// Where a mail sign-in app is set when its id or secret can't go on a card.
const MAIL_APP_REASON: &str =
    "This id or secret is too much like a token to go on a card: the server's owner sets it in Settings → Email Link → Sign-in apps.";

/// The line for a settings write that holds something a card never shows,
/// where a person has a place for it.
pub(crate) fn kept_off_cards(path: &str, body: Option<&Value>) -> Option<&'static str> {
    let mail_app = asked(path, body).is_some_and(|m| MAIL_APPS.iter().any(|k| m.contains_key(*k)));
    mail_app.then_some(MAIL_APP_REASON)
}

/// An Owner answers: the request changes one of the [`DOORS`], or the
/// route takes it from an Owner alone. The strictest setting decides.
pub(crate) fn needs_owner(path: &str, body: Option<&Value>) -> bool {
    if OTHER_ROUTES.iter().any(|(p, _)| *p == path) || whole_server_s_door(path, body) {
        return true;
    }
    let Some(body) = body.filter(|_| path == ROUTE) else { return false };
    DOORS.iter().any(|k| body.get(*k).is_some()) || crate::settings_routes::owner_alone_writes(body)
}

/// `/cli/app/auth/set` without an App: the door of every App here.
fn whole_server_s_door(path: &str, body: Option<&Value>) -> bool {
    path == APP_DOOR_ROUTE && body.and_then(|b| b["app"].as_str()).is_none_or(|a| a.trim().is_empty())
}

/// The settings a request writes, on any route that does.
fn written(path: &str, body: Option<&Value>) -> Option<Value> {
    match path {
        ROUTE => asked(path, body).map(|m| Value::Object(m.clone())),
        "/cli/remote-session/enable" => Some(json!({ "remoteSessionsEnabled": true })),
        "/cli/remote-session/disable" => Some(json!({ "remoteSessionsEnabled": false })),
        POSTAL_ROUTE => {
            let m = POSTAL.iter().filter_map(|(sent, key)| Some((key.to_string(), body?.get(*sent)?.clone())));
            Some(Value::Object(m.collect()))
        }
        APP_DOOR_ROUTE if whole_server_s_door(path, body) => {
            let door = &body?["door"];
            let on = door.as_bool().or_else(|| door.as_str().map(|d| d == "on"))?;
            Some(json!({ APP_DOOR: on }))
        }
        _ => None,
    }
}

/// What the request changes, as the settings stand now.
pub(crate) fn changes(path: &str, body: Option<&Value>) -> Vec<Change> {
    let Some(mut to) = written(path, body) else { return Vec::new() };
    let settings = k2_core::app_settings::load();
    let mut now = serde_json::to_value(&settings).unwrap_or(Value::Null);
    // Both in the spelling they are stored in, and an unset mode as what it
    // means.
    k2_core::app_settings::normalize_partial(&mut to);
    k2_core::app_settings::normalize_partial(&mut now);
    now["bootStatusPublic"] = settings.boot_status_public().as_wire().into();
    if path == APP_DOOR_ROUTE {
        now[APP_DOOR] = k2_core::skin::auth_door::box_on().unwrap_or(false).into();
    }
    if to.get("bootStatusPublic").is_some_and(Value::is_null) {
        to["bootStatusPublic"] = BootStatusPublic::DEFAULT.as_wire().into();
    }
    let mut out = Vec::new();
    compare(String::new(), &now, &to, &mut out);
    out
}

/// An object changes the parts it names, as the write merges it; anything
/// else is replaced.
fn compare(path: String, now: &Value, to: &Value, out: &mut Vec<Change>) {
    if let (Value::Object(now), Value::Object(to)) = (now, to) {
        for (k, to) in to {
            let path = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
            compare(path, now.get(k).unwrap_or(&Value::Null), to, out);
        }
        return;
    }
    out.push(Change { path, from: now.clone(), to: to.clone() });
}

/// The settings page's words, by setting.
fn page_words() -> &'static Value {
    static WORDS: OnceLock<Value> = OnceLock::new();
    const FILE: &str = include_str!("../../../../src/shared/server-setting-words.json");
    WORDS.get_or_init(|| serde_json::from_str(FILE).expect("server-setting-words.json is JSON"))
}

fn value_words(path: &str, v: &Value) -> String {
    if let Some(s) = v.as_str().and_then(|s| page_words()[path]["values"][s].as_str()) {
        return s.replace("{zone}", &k2_core::tunnel::names::box_zone());
    }
    match v {
        Value::Null => "not set".to_string(),
        Value::String(s) if s.is_empty() => "not set".to_string(),
        Value::Bool(on) => (if *on { "On" } else { "Off" }).to_string(),
        v => {
            // A secret is never shown; the setting's own name says it is one.
            let name = path.rsplit('.').next().unwrap_or(path);
            scrub(Value::Object(Map::from_iter([(name.to_string(), v.clone())])))[name].to_string()
        }
    }
}

/// What the card says changes: each setting, from what to what.
pub(crate) fn words(changes: &[Change]) -> String {
    let one = |c: &Change| {
        let label = page_words()[&c.path]["label"].as_str().unwrap_or(&c.path);
        let (from, to) = (value_words(&c.path, &c.from), value_words(&c.path, &c.to));
        let unset = |v: &Value| v.is_null() || v.as_str() == Some("");
        if c.from == c.to || (unset(&c.from) && unset(&c.to)) { format!("\"{label}\" stays {from}") } else { format!("\"{label}\" from {from} to {to}") }
    };
    match changes {
        [c] => format!("change the server setting {}", one(c)),
        all => format!("change {} server settings: {}", all.len(), all.iter().map(one).collect::<Vec<_>>().join("; ")),
    }
}

#[cfg(test)]
#[path = "setting_cards_tests.rs"]
mod tests;

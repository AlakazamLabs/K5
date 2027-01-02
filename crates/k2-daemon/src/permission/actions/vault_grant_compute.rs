//! `vault.grant-compute secret=NAME node=<node> [as=env] [envName=VAR]`
//! (0.46.20, the Kessel Steward's card): an agent asks for one of its
//! owner's secrets to reach its **own** compute jobs on **one** node.
//!
//! - **Or several at once:** `shares=NAME[=ENV]@node,…` asks for a whole
//!   list on one card (`k2 compute secrets add` files it that way): every
//!   share is on the card, one proof allows exactly that list, and it is
//!   made together or not at all (`compute_secret_shares`).
//! - **The wall:** `k2 compute run --secret NAME` on a node no grant covers
//!   answers `secret_not_granted` (403, exit 3) naming the secret, the node
//!   and, when it isn't the default, the env name
//!   (`compute_secrets::not_granted`); with cards on it ends `Ask with: k2
//!   permission request vault.grant-compute node=<node> secret=NAME --why
//!   "…"` (the walls map).
//! - **What it grants:** exactly what the owner's command in that refusal
//!   grants, `k2 vault grant NAME --scope … --to compute:<ws>/<node> --as
//!   env --env-name VAR`, through `/cli/vault/grant`'s own entry
//!   ([`apply`]), never a second writer. The grantee is always the asking
//!   workspace (it is never a value); the secret is found the way `compute
//!   run` finds it (`compute_secrets::find`: the workspace's own secret by
//!   name, or a `k2v://` reference it may already name), so a name it can't
//!   use answers as a missing one.
//! - **Only a node it may use:** granted to the workspace and on its compute
//!   node list (`k2 compute allow-nodes`); else refused at the ask, with no
//!   card, and stale at the click. A node is one name: `node=` never names
//!   a workspace (`compute:<ws>/<node>`), a lane or `*`.
//! - **Who answers:** the owner only (the owner token or an Owner login), on
//!   any device: the desktop, the web client or a paired phone. The proof is
//!   a fresh vault confirm (`vault-share-service`) from that person: Touch
//!   ID, a login's own sign-in password, or the owner's phone approving the
//!   terminal's step. It is bound to exactly this ask ([`confirm_binding`]:
//!   the request, this action, the secret's id, the node's id and the env
//!   name) and works once; a session token alone mints none.
//! - **What was asked stays what is allowed:** the ask keeps the ids of the
//!   nodes and secrets beside their names ([`pin`]). When a name means
//!   another one by the time of the confirm or the click, the card is
//!   stale.
//! - **Under one lock** (`compute_node_taken::hold`), with every condition
//!   read again: nothing is taken away while it is shared.
//! - **The card's words:** the secret (name and scope), the node, how it is
//!   delivered, and the secret's description. Never its value, nor anything
//!   derived from it.
//! - **Audit:** the vault writes its own `grant` row, as for the CLI's
//!   grant; this card adds one Access Audit line naming the request and the
//!   device it was answered on ([`AUDIT_EVENT`]).
//! - **Deny** changes nothing. A card whose secret is gone, whose node left
//!   the list, or whose grant is already there answers so and changes
//!   nothing.

use k2_core::permission::catalog::{
    ActionSpec, Area, ConfirmAction, Direction, Expiry, Floor, Grant, NotCardableSpec, ParamFrom, ParamKind, ParamSpec, Proof, SettingsRef,
    Undo, Wall, WallCoverage, WallMatch, WallMethod, Words,
};
use k2_vault::{Actor, HumanProof, SecretStore, Selector};
use serde_json::{json, Map, Value};

use super::held::{route_floor, text_param};
use super::vault::{caller_of, SHARE_CONFIRM};
use super::{Answerer, Applied, Check, Ctx, Registered};
use crate::compute_secret_shares::{self as shares, Item, List};
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};

/// The card's id.
pub(crate) const ACTION: &str = "vault.grant-compute";
/// `k2 vault grant NAME --scope … --to compute:<ws>/<node> --as env`.
pub(crate) const ROUTE: &str = crate::vault_routes::GRANT;
/// The refusal `compute run` answers (`k2_core::compute::proto::secret::codes::NOT_GRANTED`).
pub(crate) const WALL_CODE: &str = "secret_not_granted";
/// The Access Audit event of an Allow.
pub(crate) const AUDIT_EVENT: &str = "vault-grant-compute";
/// The list form's value: `NAME[=ENV]@node`, several.
pub(crate) const SHARES: &str = "shares";
/// The vault isn't open, whatever closed it: the card waits for it.
const CLOSED: &str = "vault_not_open";
/// The ids the ask keeps beside the names ([`pin`]). Never an agent's to
/// send: it isn't among the action's values.
const PINNED: &str = "pinned";
/// The one delivery a compute job takes.
pub(crate) const HOWS: [&str; 1] = ["env"];

pub(crate) static GRANT_COMPUTE: ActionSpec = ActionSpec {
    id: ACTION,
    area: Area::Vault,
    params: &[
        ParamSpec { key: "secret", kind: ParamKind::Secret, required: true, list: false, choices: &[] },
        ParamSpec { key: "node", kind: ParamKind::Node, required: true, list: false, choices: &[] },
        ParamSpec { key: "as", kind: ParamKind::Choice, required: false, list: false, choices: &HOWS },
        ParamSpec { key: "envName", kind: ParamKind::DeliveryName, required: false, list: false, choices: &[] },
        // Instead of the others ([`instead`]).
        ParamSpec { key: SHARES, kind: ParamKind::Secret, required: false, list: true, choices: &[] },
    ],
    floor: Floor::Owner,
    direction: Direction::Loosen,
    grant: Grant::OneTime,
    proof: Proof::SettingsConfirm { action: ConfirmAction::VaultShareService },
    expiry: Expiry::STANDARD,
    // `{name}`, `{from}`, `{env}` and `{effect}` are K2's own words
    // ([`with_computed`]); never a value.
    words: Words {
        setting: "Secret {name} for {ws}'s compute jobs on {node}",
        what_changes: "Let {ws}'s compute jobs on {node} get the secret {name} ({from}) as the environment variable {env}",
        consequences: "{effect}",
        scope: "{name} ({from}), for {ws}'s own compute jobs on {node} only",
        duration: "until someone removes it",
        retry: "run your job again",
    },
    undo: Undo::None,
    settings: SettingsRef { page: "vault", path: "Settings → Vault" },
    walls: &[Wall {
        matches: WallMatch::Code { status: 403, code: WALL_CODE },
        route_prefix: "/cli/compute/",
        method: WallMethod::Any,
        params: &[
            ("secret", ParamFrom::Response("/error/secret")),
            ("node", ParamFrom::Response("/error/node")),
            ("envName", ParamFrom::Response("/error/envName")),
        ],
    }],
    coverage: WallCoverage::Code,
    form: None,
    machine_hints: &[],
};

/// May `key` be left out because the other form is used?
pub(crate) fn instead(action: &str, values: &Map<String, Value>) -> bool {
    action == ACTION && values.contains_key(SHARES)
}

/// A name among this action's values, checked by its form alone (never by
/// whether such a secret exists): `None`, another action's or another kind
/// of value; `Some(false)`: not one.
pub(crate) fn names_ok(action: &str, key: &str, value: &str) -> Option<bool> {
    if action != ACTION {
        return None;
    }
    match key {
        "secret" => Some(shares::name_ok(value)),
        // `check` says what is wrong with it.
        "envName" => Some(shares::env_ok(value).is_ok()),
        SHARES => Some(shares::parse(&[value.to_string()]).is_ok()),
        _ => None,
    }
}

/// The secrets' names in this action's values, and the variables those give
/// by themselves, for a `--why` that mentions them. Never a variable the
/// agent made up: it could be anything.
pub(crate) fn names_in(action: &str, values: &Map<String, Value>) -> Vec<String> {
    if action != ACTION {
        return Vec::new();
    }
    let mut out: Vec<String> = values.get("secret").and_then(Value::as_str).map(str::to_string).into_iter().collect();
    out.extend(shares::parse(&texts(values.get(SHARES))).unwrap_or_default().into_iter().map(|it| it.secret));
    let usual: Vec<String> = out.iter().filter(|n| !k2_vault::refs::VaultRef::is_ref(n)).map(|n| k2_vault::delivery::default_env_name(n)).collect();
    out.extend(usual);
    out
}

fn texts(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
}

/// At the ask: nothing this card names can be looked up while the vault is
/// closed, and that isn't the names' fault.
pub(crate) fn gate_ask(action: &str) -> Result<(), crate::cli_response::CliResponse> {
    if action != ACTION {
        return Ok(());
    }
    crate::vault::get().map(|_| ()).map_err(|e| crate::permission::answer::err(503, e.code, format!("{}. Ask again once the vault is open", e.hint)))
}

/// Is this the card for a whole list?
fn is_list(ctx: &Ctx) -> bool {
    ctx.params.contains_key(SHARES)
}

/// What the card asks for, as typed.
fn items(ctx: &Ctx) -> Result<Vec<Item>, String> {
    if let Some(a) = text_param(ctx, "as").filter(|a| !HOWS.contains(a)) {
        return Err(format!("as={a}: a compute job takes a secret as env only"));
    }
    if is_list(ctx) {
        if ["secret", "node", "envName"].iter().any(|k| ctx.params.contains_key(*k)) {
            return Err("name either shares= or one secret= on one node=, not both".into());
        }
        return shares::parse(&texts(ctx.params.get(SHARES)));
    }
    let node = text_param(ctx, "node").ok_or_else(|| format!("name the node: node=<name> ({CLI_NAME} compute nodes)"))?;
    if node.contains('/') || node.contains(':') || node == "*" {
        return Err(format!(
            "node={node}: name one compute node. This card grants only to {}'s own compute jobs, on one node: never another workspace's, a lane or every node",
            ctx.workspace_handle
        ));
    }
    let secret = text_param(ctx, "secret").ok_or_else(|| "name the secret: secret=NAME".to_string())?;
    let env = text_param(ctx, "envName").map(str::to_string);
    if let Some(e) = &env {
        shares::env_ok(e).map_err(|why| format!("envName={e}: {why}"))?;
    }
    Ok(vec![Item { secret: secret.to_string(), env, node: node.to_string() }])
}

/// At the ask, after the values are checked: keep the ids the names mean
/// now, and put a list in its one order, so the same list asked again is the
/// same ask however it is typed. What is there already leaves the list.
/// Nothing for any other action, or for what can't be asked (the check then
/// refuses it).
pub(crate) fn pin(action: &str, workspace_id: &str, values: &mut Map<String, Value>) {
    if action != ACTION {
        return;
    }
    let ctx = Ctx {
        workspace_id: workspace_id.to_string(),
        workspace_handle: crate::permission::present::workspace_handle(workspace_id),
        params: values.clone(),
    };
    let Ok(list) = items(&ctx).and_then(|i| shares::resolve(&ctx.workspace_id, &ctx.workspace_handle, false, &i)) else { return };
    let list = if is_list(&ctx) {
        let all = list.sorted();
        let (rest, _) = all.clone().missing();
        let list = if rest.entries.is_empty() { all } else { rest };
        values.insert(SHARES.into(), json!(list.entries.iter().map(|e| e.item.text()).collect::<Vec<_>>()));
        list
    } else {
        list
    };
    values.insert(PINNED.into(), list.pins());
}

/// What the names mean now, as long as it is what they meant at the ask.
fn target(ctx: &Ctx) -> Result<List, String> {
    let list = shares::resolve(&ctx.workspace_id, &ctx.workspace_handle, false, &items(ctx)?)?;
    list.same_as(ctx.params.get(PINNED))?;
    Ok(list)
}

fn check(ctx: &Ctx) -> Check {
    match target(ctx) {
        Ok(l) if l.entries.iter().all(|e| e.there(&l.ws_id)) => Check::AlreadyDone,
        Ok(_) => Check::Needed,
        Err(why) => Check::Moved(why),
    }
}

/// An Allow while the vault is closed decides nothing: the card stays as it
/// is, for when it is open.
pub(crate) fn gate_answer(r: &k2_core::permission::request::PermissionRequest) -> Result<(), crate::cli_response::CliResponse> {
    if r.action != ACTION {
        return Ok(());
    }
    crate::vault::get().map(|_| ()).map_err(|e| crate::permission::answer::err(503, e.code, format!("{}. The card stays open: allow it once the vault is open", e.hint)))
}

/// The description as the card may show it: one line, at most 200
/// characters, and never something that looks like a secret.
fn shown_description(d: &str) -> String {
    let one: String = d.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    // Never a `{…}` the card's own words would fill in.
    let one = one.replace('{', "(").replace('}', ")").split_whitespace().collect::<Vec<_>>().join(" ");
    if one.is_empty() {
        return "It has no description.".to_string();
    }
    if crate::permission::routes::secret_shaped(&one) {
        return "Its description isn't shown here: it looks like it could hold a secret.".to_string();
    }
    let cut: String = one.chars().take(200).collect();
    let cut = if cut.chars().count() < one.chars().count() { format!("{cut}…") } else { cut };
    format!("What it's for: \"{cut}\".")
}

/// The card's computed words: the secret's own name and scope, the env
/// name, and what Allow does, with the secret's description. Read from the
/// vault and the node table, so a secret gone or re-described between the
/// ask and the click makes the card stale ([`stale_why`] says why).
pub(crate) fn with_computed(action: &str, ctx: &Ctx) -> Option<Ctx> {
    if action != ACTION {
        return None;
    }
    let mut out = ctx.clone();
    let ws = &ctx.workspace_handle;
    let asked = text_param(ctx, "secret").unwrap_or("").to_string();
    let node = text_param(ctx, "node").unwrap_or("").to_string();
    if is_list(ctx) {
        // Its words are its own ([`list_words`]).
        return None;
    }
    let (name, from, env, desc, owner) = match target(ctx) {
        Ok(l) => {
            let e = &l.entries[0];
            let desc = crate::vault::get()
                .ok()
                .and_then(|v| v.meta(&Selector::Id(e.found.secret_id.clone()), &Actor::System("permission-card".into())).ok())
                .map(|m| shown_description(&m.description))
                .unwrap_or_else(|| shown_description(""));
            let mut owner = l.owners().map(|w| format!(" {w}")).unwrap_or_default();
            let replaces = e.replaces(&l.ws_id);
            if !replaces.is_empty() {
                owner.push_str(&format!(" It{}.", replaces.replace(['(', ')'], "")));
            }
            (e.found.secret_name.clone(), e.found.scope_arg.clone(), e.env.clone(), desc, owner)
        }
        Err(why) => (asked.clone(), "?".to_string(), text_param(ctx, "envName").unwrap_or("?").to_string(), format!("Nothing to allow now: {why}."), String::new()),
    };
    let effect = format!(
        "{desc} Every job {ws} runs on {node} can read the value from then on, and so can anything that job runs: it leaves this computer, sealed to {node} when each job starts. Only {ws}'s own jobs, only on {node}.{owner} It stays until someone removes it: Settings → Vault, or {CLI_NAME} vault revoke {name} --scope {from} --from compute:{ws}/{node}."
    );
    out.params.insert("name".into(), json!(name));
    out.params.insert("from".into(), json!(from));
    out.params.insert("env".into(), json!(env));
    out.params.insert("node".into(), json!(node));
    out.params.insert("effect".into(), json!(effect));
    Some(out)
}

/// The words of a card for a whole list: every share, where each secret is
/// kept, whose machines they are and what Allow does. All of it is hashed
/// with the card's words, so a card whose list would read otherwise is
/// stale. `None`: another card.
pub(crate) fn list_words(action: &str, ctx: &Ctx) -> Option<crate::permission::present::Words> {
    if action != ACTION || !is_list(ctx) {
        return None;
    }
    let ws = &ctx.workspace_handle;
    let setting = format!("Secrets for {ws}'s compute jobs");
    let (what, consequences) = match target(ctx) {
        Ok(l) => (
            format!("Let {ws}'s compute jobs get {} (list {}), each named below", l.size(), l.code()),
            format!(
                "{}\n{}Every job {ws} runs on a machine can read the values shared there from then on, and so can anything that job runs: they leave this computer, sealed to the machine when each job starts. Only {ws}'s own jobs, only on the machines named. A job may take a value under another variable name. They stay until someone removes them: {CLI_NAME} compute secrets, or Settings → Vault.",
                l.lines(),
                l.owners().map(|w| format!("{w}\n")).unwrap_or_default()
            ),
        ),
        Err(why) => (format!("Let {ws}'s compute jobs get several secrets"), format!("Nothing to allow now: {why}.")),
    };
    Some(crate::permission::present::Words {
        prompt: format!("{ws} asks: {what}."),
        setting,
        what_changes: format!("{what}."),
        consequences,
        scope: format!("{ws}'s own compute jobs, on the machines named"),
        duration: GRANT_COMPUTE.words.duration.to_string(),
        settings_page: GRANT_COMPUTE.settings.page.to_string(),
        settings_path: GRANT_COMPUTE.settings.path.to_string(),
    })
}

/// Values the card's words already say in full.
pub(crate) fn hides_value(action: &str, key: &str) -> bool {
    action == ACTION && key == SHARES
}

/// The macOS sheet's words for this card's confirm.
pub(crate) fn confirm_words(ctx: &Ctx) -> String {
    if is_list(ctx) {
        return match target(ctx) {
            Ok(l) => format!("send {} to {}'s compute jobs: list {}", l.size(), ctx.workspace_handle, l.code()),
            Err(_) => format!("send secrets to {}'s compute jobs", ctx.workspace_handle),
        };
    }
    let ctx = with_computed(ACTION, ctx).unwrap_or_else(|| ctx.clone());
    crate::permission::present::fill("send {name} ({from}) to {ws}'s compute jobs on {node} as {env}", &ctx)
}

/// Why a click on this card is stale when its words changed since the
/// ask: the current-state check's reason (the secret is gone, the node
/// left the list), else the description changed. `None`: not this card.
pub(crate) fn stale_why(action: &str, ctx: &Ctx) -> Option<String> {
    if action != ACTION {
        return None;
    }
    Some(match check(ctx).filled() {
        Check::Moved(why) | Check::Unavailable { why, .. } => format!("{why}. Nothing changed."),
        _ => "the secret's name, scope or description changed after it was asked, so this card no longer says what Allow would do. Nothing changed; ask again.".to_string(),
    })
}

/// What a confirm for card `r` is bound to: the request, this action, and
/// what Allow would send where (the secret's id, the node's id, the env
/// name), as they are now. A confirm made before any of them changed (the
/// secret replaced under the same name, the node renamed or another one by
/// that name) doesn't fit the card's Allow. `None`: `r` isn't this card;
/// `Err`: the card no longer says what Allow would do.
pub(crate) fn binding_of(r: &k2_core::permission::request::PermissionRequest) -> Option<Result<String, String>> {
    if r.action != ACTION {
        return None;
    }
    let ctx = crate::permission::present::ctx_of(r);
    Some(target(&ctx).map(|l| binding(r.id.as_str(), is_list(&ctx), &l)))
}

/// [`binding_of`] for the card `request` names (tests mint with it).
#[cfg(test)]
pub(crate) fn confirm_binding(request: Option<&str>) -> Option<Result<String, String>> {
    let id = request.map(str::trim).filter(|r| !r.is_empty())?;
    binding_of(&crate::permission::store::get(id).ok().flatten()?)
}

fn binding(request: &str, list: bool, l: &List) -> String {
    match l.entries.first() {
        Some(e) if !list => format!("{request}|{ACTION}|{}|{}|{}", e.found.secret_id, e.node.id, e.env),
        _ => format!("{request}|{ACTION}|list|{}", l.digest()),
    }
}

/// Where the card was answered, for its audit line: the paired phone, else
/// the owner token's desktop app or a login's own session (the desktop app
/// or the web client).
fn answered_on(who: &Answerer) -> String {
    match crate::agent_access::presence::answer_phone() {
        Some(p) => format!("phone:{}", p.device_id),
        None if matches!(who, Answerer::OwnerToken) => "desktop".to_string(),
        None => "login-session".to_string(),
    }
}

/// The owner, on any device, with a fresh confirm bound to exactly this
/// ask ([`confirm_binding`]); then, as that person and with no end, one
/// share or a list through `LocalVault::grant_many`, by ids only.
fn apply(ctx: &Ctx, who: &Answerer, token: Option<&str>) -> Applied {
    let refused = |code: &str, message: String| Applied::Refused { code: code.into(), message };
    // From here on nothing these shares name can be taken away, and the
    // vault stays the one it is: read under the lock, as a restore replaces
    // it under the same one.
    let _lock = crate::compute_node_taken::hold();
    let vault = match crate::vault::get() {
        Ok(v) => v,
        Err(e) => return refused(CLOSED, e.hint),
    };
    if let Err(e) = crate::compute_node_taken::before_share(&ctx.workspace_id) {
        return refused(e.code, e.hint);
    }
    let l = match target(ctx) {
        Ok(l) => l,
        // Closed this moment: the names can't be read, and nothing is stale.
        Err(_) if crate::vault::get().is_err() => return refused(CLOSED, "the vault closed meanwhile".into()),
        Err(e) => return refused("stale", e),
    };
    // The owner only: an Admin's Allow leaves the card open for the owner,
    // before any confirm is spent.
    let owner = match who {
        Answerer::OwnerToken => true,
        Answerer::Login { role, .. } => role == "owner",
        Answerer::AdminAgent(_) => false,
    };
    if !owner {
        return refused(
            super::chat_cards::OWNER_IN_PERSON,
            "only the server's owner can send a secret to compute jobs; it stays open for them".into(),
        );
    }
    if let Err(r) = route_floor(ROUTE, who) {
        return r;
    }
    let Some(request) = super::super::answer::current_request() else {
        return refused("failed", "no request is being answered".into());
    };
    let Some(token) = token else {
        return refused("vault_confirm_required", "confirm it's you first".into());
    };
    let stamp = who.stamp();
    let list = is_list(ctx);
    let method = match vault.confirm.take(token, SHARE_CONFIRM, Some(&binding(&request, list, &l)), &stamp) {
        Ok(HumanProof::Confirmed { method }) => method,
        Ok(HumanProof::None) => return refused("vault_confirm_required", "confirm again".into()),
        Err(e) => return refused(e.code, e.hint),
    };
    if crate::vault::workspace_id(&ctx.workspace_handle).as_deref() != Some(ctx.workspace_id.as_str()) {
        return refused("not_found", format!("{PRODUCT_NAME} can't find the workspace {} any more", ctx.workspace_handle));
    }
    let user = match who {
        Answerer::OwnerToken => "owner".to_string(),
        Answerer::Login { user, .. } => format!("login:{user}"),
        Answerer::AdminAgent(a) => a.stamp(),
    };
    let how = format!("card={request} via=permission-card on={} confirm={method}", answered_on(who));
    if list {
        let (l, _) = l.missing();
        let n = l.entries.len();
        if n == 0 {
            return Applied::Done { message: format!("All of it was shared already. Nothing was changed. {CLI_NAME} compute secrets lists it.") };
        }
        return match make(&vault, &l, &caller_of(who).actor, AUDIT_EVENT, &user, &how, "permission-card") {
            Ok(()) => Applied::Done {
                message: format!(
                    "{}'s compute jobs get {} until someone removes them: run your job again. {CLI_NAME} compute secrets lists them.",
                    ctx.workspace_handle,
                    if n == 1 { "this share".to_string() } else { format!("these {n} shares") }
                ),
            },
            Err(e) => refused(e.code, e.hint),
        };
    }
    // To the node's own id, never by a name.
    let t = &l.entries[0];
    if let Err(e) = vault.grant_many(vec![t.request(&l.ws_id)], &caller_of(who).actor) {
        return refused(e.code, e.hint);
    }
    crate::vault::auth_audit(AUDIT_EVENT, &user, &shared_line(&l, 0, &how), "permission-card");
    Applied::Done {
        message: format!(
            "{}'s compute jobs on {} get {} as ${} until someone removes it: run your job again ({CLI_NAME} compute run {} --secret {} -- …).",
            ctx.workspace_handle,
            t.node.name,
            t.found.secret_name,
            t.env,
            t.node.name,
            text_param(ctx, "secret").unwrap_or(&t.found.secret_name)
        ),
    }
}

/// Make every share of `l` as `actor`, together, and write one Access Audit
/// line for each. The caller holds `compute_node_taken::hold` since it read
/// `l`.
pub(crate) fn make(vault: &k2_vault::LocalVault, l: &List, actor: &Actor, event: &str, user: &str, how: &str, ingress: &str) -> Result<(), k2_vault::VaultError> {
    debug_assert!(crate::compute_node_taken::held(), "a list is shared under the lock it was read under");
    vault.grant_many(l.entries.iter().map(|e| e.request(&l.ws_id)).collect(), actor)?;
    let (n, code) = (l.entries.len(), l.code());
    for i in 0..n {
        crate::vault::auth_audit(event, user, &shared_line(l, i, &format!("{how} item={}/{n} list={code}", i + 1)), ingress);
    }
    Ok(())
}

fn shared_line(l: &List, i: usize, how: &str) -> String {
    let e = &l.entries[i];
    format!("ok {} ({}) to compute:{}/{} as env envName={} {how}", e.found.secret_name, e.found.scope_arg, l.ws_handle, e.node.name, e.env)
}

pub(crate) fn actions() -> Vec<Registered> {
    vec![Registered { spec: &GRANT_COMPUTE, check, apply }]
}

pub(crate) fn not_cardable() -> Vec<&'static NotCardableSpec> {
    Vec::new()
}

#[cfg(test)]
#[path = "vault_grant_compute_tests.rs"]
mod tests;

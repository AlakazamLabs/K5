//! `compute.userns node= [no-addr-filter=on]` and `compute.userns-off
//! node=` (0.47.6): an agent asks on an Admin card for its own jobs on one
//! compute node to make user namespaces (`k2 compute run --userns`), and
//! with `no-addr-filter=on` to drop their per-job address filter too
//! (`--no-addr-filter`, only ever with `--network none`). Until now only
//! `k2 compute grant <node> --workspace <ws> --userns [--no-addr-filter]`
//! in a person's terminal gave it; the `compute.grant` card leaves both
//! keys out on purpose (the walls map's `compute.grant` rows lack them).
//!
//! The pattern is `compute.gpu`'s, with these rules:
//!
//! - **Admin tier, a person.** The Owner or an Admin login answers; never
//!   an agent (its own card or another's), a terminal, a widget, an App
//!   guest or a K5 Admin Agent. The answerer's role is read again at the
//!   click, and once more by the grant route's own floor here
//!   (`switches::route_floor`, Admin) before anything is written.
//! - **One node, owned by this server.** The asked node's id is pinned at
//!   the ask ([`pin`]); a node removed and added again under the same name
//!   is stale. A node shared to this server by another server (this
//!   server is its tenant, or it carries another server's owner label) is
//!   refused at the ask (409 `userns_owner_only`, the same plain reason
//!   the grant route gives) and stale at the click. Turning it off needs
//!   no ownership: taking away is always allowed.
//! - **`no-addr-filter` only beside `--userns`.** The card always grants
//!   `--userns` with it; the off card takes both. A job may use it only
//!   with `--network none`, checked at submit by the controller
//!   (`compute_userns_ask::from_body`, `no_addr_filter_invalid`).
//! - **Allow** goes through the grant route the CLI calls (`POST
//!   /cli/compute/grants/set`) as the person, with the grant's limits as
//!   they are (that route resets a limit it isn't sent), so the grant row
//!   records who set it, a `grant` event is written, and it shows in
//!   `k2 compute grants`. Every answer writes its `card_answers` row
//!   (tier admin) through the answer path.
//! - **Off** (`compute.userns-off`, and "Turn off again" on the card) sets
//!   `allowUserns: false`; new `--userns` jobs are refused at once
//!   (`userns_not_granted`) and queued ones are held at assign.
//!
//! The wall: a refused `--userns` job (`userns_not_granted`, naming the
//! node, and `noAddrFilter: true` when the job asked for it) and the
//! agent's own `k2 compute grant <node> --userns [--no-addr-filter]`
//! (`owner_only`) teach this card with its values (walls.rs).

use std::collections::HashMap;

use k2_core::compute::store::{self, GrantRow, NodeRow};
use k2_core::permission::catalog::{
    ActionSpec, Area, Direction, Expiry, Floor, Grant, NotCardableSpec, ParamFrom, ParamKind, ParamSpec, Proof, SettingsRef, Undo, Wall, WallCoverage,
    WallMatch, WallMethod, Words,
};
use serde_json::{json, Map, Value};

use super::held::{text_param, who_of};
use super::{Answerer, Applied, Check, Ctx, Registered};
use k2_core::brand::CLI_NAME;
use k2_core::cli_name;

/// The route Allow and Off stand in for (`k2 compute grant`).
pub(crate) const GRANT_ROUTE: &str = "/cli/compute/grants/set";

/// The asked node's id, pinned at the ask ([`pin`]). Not a catalog param,
/// so an agent can never send it (`unknown value`).
pub(crate) const PINNED_ID: &str = "nodeId";

/// The card's `no-addr-filter=on` key.
pub(crate) const NAF: &str = "no-addr-filter";

const SETTING: &str = concat!("Allow user namespaces in compute jobs (", cli_name!(), " compute grant <node> --workspace <ws> --userns)");
const SETTINGS: SettingsRef = SettingsRef {
    page: "compute",
    path: concat!(cli_name!(), " compute grant <node> --workspace <ws> --userns [--no-addr-filter] (the owner or an Admin, in a terminal outside the agent)"),
};

const PARAMS: &[ParamSpec] = &[
    ParamSpec { key: "node", kind: ParamKind::Node, required: true, list: false, choices: &[] },
    ParamSpec { key: NAF, kind: ParamKind::Choice, required: false, list: false, choices: &["on"] },
];
const OFF_PARAMS: &[ParamSpec] = &[ParamSpec { key: "node", kind: ParamKind::Node, required: true, list: false, choices: &[] }];

pub(crate) static USERNS: ActionSpec = ActionSpec {
    id: "compute.userns",
    area: Area::Compute,
    params: PARAMS,
    floor: Floor::Admin,
    direction: Direction::Loosen,
    grant: Grant::Standing,
    proof: Proof::Click,
    expiry: Expiry::STANDARD,
    // K2 writes `{change}` and `{effects}` from the values (`with_computed`).
    words: Words {
        setting: SETTING,
        what_changes: "{change}",
        consequences: "{effects}",
        scope: "{ws} on {node}",
        duration: "until someone turns it off",
        retry: "run your command again",
    },
    undo: Undo::Twin { action: "compute.userns-off" },
    settings: SETTINGS,
    walls: &[
        Wall {
            matches: WallMatch::Code { status: 403, code: k2_core::compute::proto::userns::codes::USERNS_NOT_GRANTED },
            route_prefix: "/cli/compute/run",
            method: WallMethod::Post,
            params: &[("node", ParamFrom::Response("/error/node")), (NAF, ParamFrom::ResponseOn("/error/noAddrFilter"))],
        },
        Wall {
            matches: WallMatch::Code { status: 403, code: "owner_only" },
            route_prefix: GRANT_ROUTE,
            method: WallMethod::Post,
            params: &[("node", ParamFrom::Body("/node")), (NAF, ParamFrom::BodyOn("/allowNoAddrFilter"))],
        },
    ],
    coverage: WallCoverage::Code,
    form: None,
    machine_hints: &[],
};

/// The twin: stop it again (asked only, no wall).
pub(crate) static USERNS_OFF: ActionSpec = ActionSpec {
    id: "compute.userns-off",
    area: Area::Compute,
    params: OFF_PARAMS,
    floor: Floor::Admin,
    direction: Direction::Tighten,
    grant: Grant::Standing,
    proof: Proof::Click,
    expiry: Expiry::STANDARD,
    words: Words {
        setting: SETTING,
        what_changes: "Stop {ws}'s jobs on {node} making user namespaces (--userns, and --no-addr-filter with it)",
        consequences: "New --userns jobs of {ws}'s on {node} are refused (userns_not_granted), and its --userns jobs still waiting there are held back, not sent. A job already running there finishes.",
        scope: "{ws} on {node}",
        duration: "until someone turns it on",
        retry: "",
    },
    undo: Undo::None,
    settings: SETTINGS,
    walls: &[],
    coverage: WallCoverage::None,
    form: None,
    machine_hints: &[],
};

fn is_mine(action: &str) -> bool {
    action == USERNS.id || action == USERNS_OFF.id
}

/// At the ask, after the values are checked: pin the asked node's id
/// (`nodeId`) beside its name. Nothing for any other action, or a node
/// that isn't there (the check then refuses the ask).
pub(crate) fn pin(action: &str, values: &mut Map<String, Value>) {
    if !is_mine(action) || !super::compute::compute_on() {
        return;
    }
    let Some(name) = values.get("node").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string) else {
        return;
    };
    let id = {
        let h = k2_core::db::shared();
        let conn = h.lock();
        store::find_node(&conn, &name).filter(|n| n.state == "active").map(|n| n.id)
    };
    if let Some(id) = id {
        values.insert(PINNED_ID.into(), json!(id));
    }
}

/// The card asks `--no-addr-filter` too.
fn wants_naf(ctx: &Ctx) -> bool {
    text_param(ctx, NAF) == Some("on")
}

/// The asked node (the pinned one, still active) and the asking
/// workspace's grant there (`None`: no grant row yet, while its "Let this
/// agent use compute nodes" is on). `Err`: why the card can't hold.
fn asked(ctx: &Ctx, need_grant_or_switch: bool) -> Result<(NodeRow, Option<GrantRow>), String> {
    let name = text_param(ctx, "node").ok_or(concat!("name the node: node=<name> (", cli_name!(), " compute nodes)"))?;
    let h = k2_core::db::shared();
    let conn = h.lock();
    let Some(id) = text_param(ctx, PINNED_ID) else {
        return Err(format!("no active compute node '{name}' on this server ({CLI_NAME} compute nodes)"));
    };
    let n = match store::node_by_id(&conn, id).filter(|n| n.state == "active") {
        Some(n) => n,
        None => {
            return Err(match store::find_node(&conn, name).filter(|n| n.state == "active") {
                Some(now) if now.id != id => format!(
                    "{name} was removed and added to this server again after this was asked, and this card was for the machine that was removed. Ask again for the new {name}"
                ),
                _ => format!("{name} is not an active compute node on this server any more"),
            })
        }
    };
    let g = store::grant(&conn, &n.id, &ctx.workspace_id);
    if g.is_none() && need_grant_or_switch && !store::agents_can_use_compute(&conn, &ctx.workspace_id) {
        return Err(format!(
            "{} has no grant on '{}' and can't use compute nodes: ask for that first ({CLI_NAME} permission request compute.use --why \"…\")",
            ctx.workspace_handle, n.name
        ));
    }
    Ok((n, g))
}

/// `--userns` (and `--no-addr-filter` when asked) is on that grant.
fn granted(g: Option<&GrantRow>, naf: bool) -> bool {
    g.is_some_and(|g| g.allow_userns && (!naf || g.allow_no_addr_filter))
}

fn check_on(ctx: &Ctx) -> Check {
    if !super::compute::compute_on() {
        return Check::Moved("compute nodes are off on this server".into());
    }
    let (n, g) = match asked(ctx, true) {
        Ok(x) => x,
        Err(m) => return Check::Moved(m),
    };
    // Never on a node shared to this server by another server.
    if !crate::compute_userns_ask::owns(&n) {
        return Check::Unavailable {
            code: k2_core::compute::proto::userns::codes::USERNS_OWNER_ONLY,
            why: crate::compute_userns_ask::owner_only_hint(&n.name),
        };
    }
    if granted(g.as_ref(), wants_naf(ctx)) {
        Check::AlreadyDone
    } else {
        Check::Needed
    }
}

fn check_off(ctx: &Ctx) -> Check {
    if !super::compute::compute_on() {
        return Check::Moved("compute nodes are off on this server".into());
    }
    match asked(ctx, false) {
        Ok((_, g)) if g.as_ref().is_some_and(|g| g.allow_userns) => Check::Needed,
        Ok(_) => Check::AlreadyDone,
        Err(m) => Check::Moved(m),
    }
}

/// The grant route's body: the grant's limits as they are (a new grant:
/// the node's defaults, as `compute.grant` gives one), plus the asks.
fn grant_body(ctx: &Ctx, n: &NodeRow, g: Option<&GrantRow>, userns: bool, naf: bool) -> Value {
    let (secs, disk, parallel, queued) = match g {
        Some(g) => (g.max_job_secs, g.max_disk_gb, g.max_parallel, g.max_queued),
        None => {
            let l = k2_core::compute::access::limits_for(n, &Default::default());
            let v = |x: Option<i64>| x.unwrap_or_default();
            (v(l.max_job_secs), v(l.max_disk_gb), v(l.max_parallel), v(l.max_queued))
        }
    };
    let mut body = json!({
        "node": n.id,
        "workspace": ctx.workspace_id,
        "maxJobSecs": secs,
        "maxDiskGb": disk,
        "maxParallel": parallel,
        "maxQueued": queued,
        "allowUserns": userns,
    });
    if naf {
        body["allowNoAddrFilter"] = json!(true);
    }
    body
}

/// A K5 Admin Agent never answers this card, whatever its policy.
fn person_only(who: &Answerer) -> Result<(), Applied> {
    match who {
        Answerer::AdminAgent(_) => Err(Applied::Refused {
            code: "person_only".into(),
            message: "only the owner or an Admin turns user namespaces on or off for a compute grant, never an agent".into(),
        }),
        _ => Ok(()),
    }
}

/// Through the grant route's own entry, as the person. The grant route's
/// floor is checked again here first with the answerer's role as it is
/// now (`switches::route_floor` reads the login's role from the user
/// store, never the role the click carried).
fn apply_on(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    if let Err(a) = person_only(who) {
        return a;
    }
    if !super::compute::compute_on() {
        return Applied::Refused { code: "compute_off".into(), message: "compute nodes are off on this server".into() };
    }
    let (n, g) = match asked(ctx, true) {
        Ok(x) => x,
        Err(m) => return Applied::Refused { code: "stale".into(), message: m },
    };
    if !crate::compute_userns_ask::owns(&n) {
        return Applied::Refused {
            code: k2_core::compute::proto::userns::codes::USERNS_OWNER_ONLY.into(),
            message: crate::compute_userns_ask::owner_only_hint(&n.name),
        };
    }
    if let Err(r) = super::switches::route_floor(who, GRANT_ROUTE) {
        return super::switches::applied(&r, "");
    }
    let naf = wants_naf(ctx);
    let body = grant_body(ctx, &n, g.as_ref(), true, naf);
    let r = crate::compute_routes::handle(GRANT_ROUTE, who_of(who), body.to_string().as_bytes(), &HashMap::new());
    let ws = &ctx.workspace_handle;
    let message = if naf {
        format!(
            "{ws}'s jobs on {} may make user namespaces now (--userns), and drop their address filter with --network none (--no-addr-filter).",
            n.name
        )
    } else {
        format!("{ws}'s jobs on {} may make user namespaces now (--userns).", n.name)
    };
    super::switches::applied(&r, message)
}

/// `allowUserns: false` through the same route (the store takes
/// `--no-addr-filter` with it). Any node, owned or not.
fn apply_off(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    if let Err(a) = person_only(who) {
        return a;
    }
    if !super::compute::compute_on() {
        return Applied::Refused { code: "compute_off".into(), message: "compute nodes are off on this server".into() };
    }
    let (n, g) = match asked(ctx, false) {
        Ok(x) => x,
        Err(m) => return Applied::Refused { code: "stale".into(), message: m },
    };
    let Some(g) = g else {
        return Applied::Refused { code: "stale".into(), message: format!("{} has no grant on {} any more: nothing to turn off", ctx.workspace_handle, n.name) };
    };
    if let Err(r) = super::switches::route_floor(who, GRANT_ROUTE) {
        return super::switches::applied(&r, "");
    }
    let body = grant_body(ctx, &n, Some(&g), false, false);
    let r = crate::compute_routes::handle(GRANT_ROUTE, who_of(who), body.to_string().as_bytes(), &HashMap::new());
    let message = format!("{}'s jobs on {} can't make user namespaces any more: new --userns jobs there are refused.", ctx.workspace_handle, n.name);
    super::switches::applied(&r, message)
}

/// `compute.userns`'s words: `{change}` and `{effects}` from the values
/// and whether the workspace holds a grant there yet.
pub(crate) fn with_computed(action: &str, ctx: &Ctx) -> Option<Ctx> {
    if action != USERNS.id {
        return None;
    }
    let mut out = ctx.clone();
    let ws = &ctx.workspace_handle;
    let node = text_param(ctx, "node").unwrap_or("its node").to_string();
    let naf = wants_naf(ctx);
    let change = if naf {
        format!("Let {ws}'s jobs on {node} make user namespaces (--userns), and drop their address filter when they run with --network none (--no-addr-filter)")
    } else {
        format!("Let {ws}'s jobs on {node} make user namespaces (--userns)")
    };
    let mut effects = vec![format!(
        "By default a compute job can't make user namespaces. With this, a job of {ws}'s on {node} that asks with --userns can: it may build and run containers inside the job (unshare -U, bubblewrap, rootless Podman), be root inside a namespace of its own, and mount file systems there. That opens more of the node's Linux kernel to the job's code, so a kernel bug is easier to reach from it. The job wall's other denials stay (BPF, perf events, the keyring, io_uring, kernel modules and kexec). Only on a node this server owns, never on one shared to it."
    )];
    if naf {
        effects.push(
            "With --no-addr-filter, such a job also runs without its per-job address filter, but only with --network none: its network stays its own namespace with loopback only, so it still reaches no network, not this server, not the node's other jobs and not the internet. It is for tests that watch packets between the job's own namespaces."
                .to_string(),
        );
    }
    // Only whether a grant row is there: never the switch, so turning
    // "Let this agent use compute nodes" off under a waiting card makes it
    // stale for that reason (the check's), not for changed words.
    if asked(ctx, false).is_ok_and(|(_, g)| g.is_none()) {
        effects.push(format!("{ws} has no grant on {node} yet: this gives it one, with the default limits."));
    }
    out.params.insert("change".into(), json!(change));
    out.params.insert("effects".into(), json!(effects.join(" ")));
    out.params.insert("node".into(), json!(node));
    Some(out)
}

/// The card's values beyond the asked ones: the node by name with its
/// facts (who owns it). Shown, not hashed.
pub(crate) fn card_values(action: &str, ctx: &Ctx) -> Vec<k2_core::permission::card::KeyValue> {
    if !is_mine(action) {
        return Vec::new();
    }
    match asked(ctx, false) {
        Ok((n, _)) => vec![k2_core::permission::card::KeyValue { key: n.name.clone(), value: super::compute::node_facts(&n) }],
        Err(_) => Vec::new(),
    }
}

pub(crate) fn actions() -> Vec<Registered> {
    vec![
        Registered { spec: &USERNS, check: check_on, apply: apply_on },
        Registered { spec: &USERNS_OFF, check: check_off, apply: apply_off },
    ]
}

pub(crate) fn not_cardable() -> Vec<&'static NotCardableSpec> {
    Vec::new()
}

#[cfg(test)]
#[path = "compute_userns_tests.rs"]
mod tests;

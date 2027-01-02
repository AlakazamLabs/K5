//! C · teach — the refusal wrapper (PRD rev 3.1 §3.1, §5.5; vs-live C2, C3,
//! C21).
//!
//! While the gate is on for the calling agent (both switches,
//! `k2_core::permission::gate::enabled_for`), every refusal it gets ends
//! with exactly one closing line on the CLI: `Ask with: k2 permission
//! request …` or `It can't be requested.` The daemon side of that is one
//! top-level `permission` object added to the refusal body:
//!
//! - a mapped wall (this file's [`ROWS`]): `{action, params, approvers,
//!   command}`;
//! - a machine-only refusal (a [`MACHINE_HINTS`] code): `{requestable:false,
//!   where:"at the machine", hint}` — a plain-text hint, never a card;
//! - any other 401/403 to a passport (0.47.1, [`permission_on_wire_said`]): the
//!   generic card `request.once`, or a never row's reason
//!   (`permission::generic`).
//!
//! **Off is today, byte for byte.** Nothing here runs unless
//! `gate::server_on()`; then only for a valid agent passport whose
//! workspace has its own switch on. People (owner token, logins), App
//! passes and bad tokens never get a `permission` object.
//!
//! **Where it hooks** (no handler is edited):
//! - TCP: `routes::http::send_response*` call [`teach_tcp`] with the
//!   request the dispatcher noted in `routes::pass_gate` (one task-local per
//!   request, set where the App-pass fence is set).
//! - Cell socket: the dispatch result ([`teach_cell_said`]) and, for a route that
//!   isn't an agent verb (today's codeless 403), [`cell_gated_body_said`]: a
//!   **valid** passport bound to that cell gets the teaching `owner_only`
//!   body, a bad token keeps today's text (C3).
//!
//! **The map.** One row per wall: the refusal's status and code (or the
//! held answer's field), the route prefix and method, optional conditions,
//! and where each value of the action comes from. The longest matching
//! prefix wins, so a specific wall (`/cli/sources/approve` →
//! `sources.approve`) beats its area's switch (`/cli/sources/` →
//! `gardens.manage`). Rows for routes even a switched-on agent can't use
//! (node removal, `compute local`, an apex attach) say "It can't be
//! requested."
//!
//! The E lanes register each action's `ActionSpec` (with its own `walls`);
//! the test [`tests::rows_agree_with_the_registry`] keeps this map and the
//! registry in step as they land.

use k2_core::brand::CLI_NAME;
use k2_core::{cli_name, product_name};
use std::borrow::Cow;
use std::collections::HashMap;

use k2_core::permission::catalog::{Floor, ParamFrom, WallMatch, WallMethod};
use k2_core::permission::request::{PermissionRefusal, WHERE_AT_MACHINE};
use serde_json::{Map, Value};

use super::said::Said;

/// What a matching row teaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Target {
    /// Ask for this catalog action; its answer floor.
    Ask { action: &'static str, floor: Floor },
    /// Not requestable: a person does it, here.
    Cannot { r#where: &'static str },
    /// A rule the refusal's own message states (`{rule:true, where}`): no
    /// closing line at all, neither "Ask with" nor "It can't be requested."
    Rule { r#where: &'static str },
}

/// One wall.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Row {
    pub target: Target,
    pub matches: WallMatch,
    /// The refused request's route, or one it is below ([`covers`]).
    pub prefix: &'static str,
    pub method: WallMethod,
    /// Query/form params that must have these values (`action=add`).
    pub when: &'static [(&'static str, &'static str)],
    /// A JSON pointer that must exist in the refusal body (`mail.manage`'s
    /// `owner_only` carries `error.workspace`; the box-level one doesn't).
    pub needs: Option<&'static str>,
    /// `(key, sources)`: the first source with a value wins. A key with no
    /// value is printed as `key=<key>` for the agent to fill in.
    pub params: &'static [(&'static str, &'static [ParamFrom])],
    /// Values fixed by the wall itself (`db.agent-access level=write`).
    pub fixed: &'static [(&'static str, &'static str)],
    /// `(pointer, present)`: the refused request's JSON body must (or
    /// must not) have a value there (`reset-link` with `to` is the email
    /// mode, without it the link mode). Read for a match only, never as a
    /// value.
    pub body_has: Option<(&'static str, bool)>,
    /// Keys left out of the ask when no source has a value (the action
    /// picks one itself: `apps.user-password-reset app=`), instead of a
    /// `key=<key>` placeholder for the agent to fill in.
    pub optional: &'static [&'static str],
    /// `(pointer, value)`: the refused request's JSON body must have this
    /// string there (ASCII case aside), or a boolean spelled `true` /
    /// `false`: `app.login-grant` is `kind=app` only. Read for a match only.
    pub body_eq: &'static [(&'static str, &'static str)],
    /// A JSON pointer in the refused request's body that must name the
    /// asking agent's **own** workspace (a handle, name, path or id):
    /// `chat.account` is only ever its own account, and `mail.send-mode`
    /// only its own sending (0.46.8). Read for a match only.
    pub own_ws: Option<&'static str>,
    /// JSON pointers the refused request's body must have **no** value at:
    /// `compute.grant` is limits only, never `--ci` or `--gpu` (0.46.17).
    /// Read for a match only.
    pub body_lacks: &'static [&'static str],
}

const fn ask(action: &'static str, floor: Floor) -> Target {
    Target::Ask { action, floor }
}

const fn code(status: u16, code: &'static str) -> WallMatch {
    WallMatch::Code { status, code }
}

const CHAT_REFRESH_PARAMS: &[(&str, &[ParamFrom])] =
    &[("notes", &[ParamFrom::Response("/error/notes")]), ("mode", &[ParamFrom::Response("/error/mode")])];

/// `chat.refresh-other`: the workspace the refusal names, and its note.
const CHAT_REFRESH_OTHER_PARAMS: &[(&str, &[ParamFrom])] = &[
    ("target", &[ParamFrom::Response("/error/workspace")]),
    ("notes", &[ParamFrom::Response("/error/notes")]),
    ("mode", &[ParamFrom::Response("/error/mode")]),
];

/// `mail.address-cap` from `k2 hostmail config`'s body (0.46.18).
const MAIL_ADDRESS_CAP_PARAMS: &[(&str, &[ParamFrom])] =
    &[("target", &[ParamFrom::Body("/workspace")]), ("cap", &[ParamFrom::Body("/addressCap")])];

const ANY: WallMethod = WallMethod::Any;
const POST: WallMethod = WallMethod::Post;
const GET: WallMethod = WallMethod::Get;

const fn row(target: Target, matches: WallMatch, prefix: &'static str, method: WallMethod) -> Row {
    Row {
        target,
        matches,
        prefix,
        method,
        when: &[],
        needs: None,
        params: &[],
        fixed: &[],
        body_has: None,
        optional: &[],
        body_eq: &[],
        own_ws: None,
        body_lacks: &[],
    }
}

/// "a person does this in Settings" for never / dropped walls a broad row
/// would otherwise claim.
const IN_SETTINGS: &str = concat!("a person with the owner role does this, in Settings or from a terminal outside ", product_name!());

/// Which agents may use compute nodes: the owner or an Admin.
const COMPUTE_AGENTS_WHERE: &str = concat!(
    "the owner or an admin decides which agents may use compute nodes: Settings → Workspaces / Agents → the agent → Permissions, or ",
    cli_name!(),
    " compute access on|off from a terminal outside ",
    product_name!()
);
/// The box's firewall (0.46.6): the owner or an Admin, never an agent.
const FIREWALL_WHERE: &str =
    concat!("the owner or an admin does this, in Settings → Network → Custom Domains → Firewall or with ", cli_name!(), " firewall from a terminal outside ", product_name!());

/// `k2 desktop env` (0.46.12): the agent's own desktop only, one session of
/// a workspace at a time, and only while the Owner keeps virtual desktops on.
const DESKTOP_OWN_WHERE: &str = concat!(cli_name!(), " desktop env always gives you your own workspace's desktop: run it with no --desktop");
const DESKTOP_IN_USE_WHERE: &str =
    concat!("another session of your workspace holds the desktop: wait until it runs ", cli_name!(), " desktop env --release or its hold ends (the error says when)");
const DESKTOP_OFF_WHERE: &str =
    concat!("virtual desktops are off on this server: the owner turns them on in Settings → Remote Desktop or with ", cli_name!(), " desktop enable from a terminal outside ", product_name!());
const DESKTOP_ENV_WHERE: &str = concat!(cli_name!(), " desktop env is for agents: people open a Desktop tab, or use ", cli_name!(), " desktop start");

/// Remote desktop (0.46.11): people only; an agent can't see or drive the
/// screen, and can't ask to.
const DESKTOP_WHERE: &str =
    concat!("remote desktop is for people only: the owner turns it on and lets logins watch, in Settings → Remote Desktop or with ", cli_name!(), " desktop from a terminal outside ", product_name!());

/// K2's front on :443 (`k2 front`): the owner, an Admin or a shell tab.
const FRONT_WHERE: &str = concat!("the owner or an admin does this, with ", cli_name!(), " front over SSH or from a terminal outside ", product_name!());

/// The box's daily cap on new outside forward addresses: the owner's alone.
/// An agent must not be able to loosen its own limit, so mail.manage (the
/// `/cli/mail/` row) is not the answer here.
const FORWARD_CAP_WHERE: &str = concat!("the owner does this, with ", cli_name!(), " hostmail config --forward-new-per-day <n>");
const FORWARD_COPIES_DAY_WHERE: &str = concat!("the owner does this, with ", cli_name!(), " hostmail config --forward-copies-per-day <n>");
const FORWARD_COPIES_HOUR_WHERE: &str = concat!("the owner does this, with ", cli_name!(), " hostmail config --forward-copies-per-hour <n>");

/// Sew's home client (AG-21): the owner's alone, never an agent's; an
/// App's App-only mark off: the owner or an admin.
const HOME_CLIENT_WHERE: &str = concat!("the server's owner does this, with ", cli_name!(), " hostchat home client from a terminal outside ", product_name!());
const HOME_APP_WHERE: &str =
    concat!("the owner or an admin turns App-only off, with ", cli_name!(), " hostchat home app from a terminal outside ", product_name!());

/// The recording policies other than `recording.dm_enabled`: a body that
/// sets any of them is not the `voice.recording-dm` card's.
const RECORDING_DM_OTHERS: &[&str] =
    &["/changes/recording.enabled", "/changes/recording.require_consent_to_join", "/changes/recording.required", "/changes/recording.audio_max_days"];

/// The recording policies other than `recording.enabled`: a body that sets
/// any of them beside it is not the `sew.recording-enable` card's.
const RECORDING_ENABLED_OTHERS: &[&str] =
    &["/changes/recording.dm_enabled", "/changes/recording.require_consent_to_join", "/changes/recording.required", "/changes/recording.audio_max_days"];

/// The v1 card-able actions (PRD §5.2): the 17 Agent-tab switches, the 5
/// held-request actions, `garden.keep-mine` (K2-presented, no wall) and
/// the `to=off` twins (asked only, no wall), plus Garden access's three
/// (prd-garden-access-v1 G16, listed in every switch state): `garden.access`
/// and `garden.delete` (walled; K2 presents them too) and the
/// `garden.access-off` twin (asked only, no wall). Every [`Target::Ask`]
/// names one of them, never `garden.keep-mine` or a twin.
/// A slice, not a fixed-size array: two landings that each add an action
/// would both bump the length and merge cleanly to the wrong one. The test
/// below pins the count and that every id is listed once.
pub(crate) const V1_ACTIONS: &[&str] = &[
    "compute.use",
    "compute.operate",
    "compute.manage",
    "agents.manage",
    "projects.manage",
    "apps.build",
    "apps.manage-full",
    "apps.core",
    "chat.manage",
    "vault.manage",
    "gardens.manage",
    "dns.manage",
    "connections.create",
    "connections.add",
    "mail.manage",
    "mail.send-mode",
    "db.agent-access",
    "apps.approve",
    "mail.approve",
    "garden.proposal.approve",
    "sources.approve",
    "compute.admin-approve",
    "garden.keep-mine",
    "garden.access",
    "garden.access-off",
    "garden.delete",
    // 0.46.4: "Let this agent manage its Apps' users".
    "apps.manage-users",
    // 0.46.5 S0: sign a widget version whose manifest
    // changed (walled; K2 presents it too) and its twin (asked only).
    "zen.sign",
    "zen.sign-off",
    // 0.46.5 (prd-compute-job-tiers-v1 T13): CI jobs on one node.
    "compute.ci",
    // 0.46.6 (prd-mobile-dev-v1 M-A12): "Allow mobile devices".
    "sim.use",
    // 0.46.6 (prd-box-move-carry-v1 Q3): run a held box-move step.
    "vault.move-approve",
    // 0.46.6: open Sew as its owner, for the owner.
    "sew.owner-handoff",
    // 0.46.6: move the agent's own pinned chat to another harness.
    "agent.harness-switch",
    "chat.refresh",
    // Card tiers S5: a person refreshes another agent's pinned chat for the
    // agent that manages it (prd-permission-card-tiers-v1 §6.2).
    "chat.refresh-other",
    // 0.46.6: let the agent read one of its own
    // workspace's secrets as a file or env (a handed-over or person-given
    // secret it may not widen itself).
    "vault.delivery",
    // Let the agent give its own service or App a secret a person gave it.
    "vault.share-service",
    // An App's own agent: add or remove a login on its App.
    "app.login-grant",
    // 0.46.6: pause / resume another workspace's heartbeat.
    "heartbeat.pause-other",
    "heartbeat.resume-other",
    // 0.47.0: pin, unpin or list a file in another
    // workspace's resources (an agent's own are its own, no card).
    "resources.add-other",
    "resources.remove-other",
    "resources.list-other",
    // 0.46.6: the emergency Sew rollback across a
    // schema change, for the owner (chat since the upgrade leaves the
    // live chat; K2 backs it up first).
    "sew.rollback-data-loss",
    // 0.46.6: reset one of the agent's Apps' users'
    // password; the approver alone sees the password or link.
    "apps.user-password-reset",
    // 0.46.7 Workbench W1: a person lands an agent's
    // worktree sidecar on main, or retires it.
    "git.land",
    "sidecar.retire",
    // 0.46.7 (prd-publish-visibility-and-dev-mode-v1 PA-17): make a site
    // public (walled; K2 presents it) and put one behind a PIN (asked; the
    // person types it into K2's own form).
    "publish.public",
    "publish.pin",
    // 0.46.18: move a site's name another workspace on this server holds (a
    // server swap leaves the old workspace's) to the asking one (walled).
    "publish.transfer",
    // 0.46.20: open one of its own private sites once (walled): a one-shot
    // grant for that agent session, spent by its next `publish open`.
    "publish.open",
    // 0.46.7 App-governed Spaces: turn on or widen the agent's own App's
    // chat key, and switch who governs one of that App's Spaces.
    "apps.chat-key",
    "sew.space-governance",
    // 0.46.11 (Sew 0.9.0): its own App requires recording, or its server
    // reads transcripts (the owner only).
    "apps.recording",
    // Markdown multiplayer v1 (MI25): share a file or folder with another
    // workspace as live docs.
    "docs.share",
    // 0.47.2 agent live docs: open a doc in another person's app, and turn
    // on the multiplayer core a file needs.
    "docs.open-for",
    "docs.core-on",
    // 0.46.8: add nodes to the agent's own compute node list, or remove
    // the list (narrowing it is the agent's own; widening is a person's).
    "compute.allow-nodes",
    "compute.allow-nodes-clear",
    // 0.46.18: a managing agent's change to ANOTHER workspace's list.
    "compute.allow-nodes-for",
    // prd-compute-blacksmith-class-v1 B2: add trusted branches to the
    // agent's own CI cache (removing one is the agent's own).
    "ci.cache-trust",
    // 0.46.8: the agent's own chat account (the `chat` grant), and turning
    // off a workspace's agent email sending (any workspace on the server).
    "chat.account",
    "mail.stop-sending",
    // 0.46.8: a box login's access to the agent's own App (the owner's on a
    // card; `app.login-grant` names it for a box login).
    "apps.user-grant-box",
    // 0.46.9 (prd-compute-self-serve-environments-v1 §13): install the
    // packages a filed request names, and set a node's package policy.
    "compute.packages",
    "compute.packages-policy",
    // 0.46.9 (GH#78): give the agent's own workspace's compute jobs
    // read access to GitHub repos (short-lived tokens, a person's grant).
    "compute.git-access",
    // 0.46.10: this server's GitHub credential, which every grant needs (a
    // person types it into K2's own form on the card).
    "compute.git-access-setup",
    // 0.46.11 (prd-compute-gpu-jobs-v1 S1): GPU jobs on one node.
    "compute.gpu",
    // 0.46.17: change the limits of the agent's own grant on one node
    // (`k2 compute grant` without --ci or --gpu).
    "compute.grant",
    // 0.46.11 (prd-vault-for-agents-v1 A6): use a server's or another
    // workspace's secret for a while.
    "vault.use",
    // 0.46.11 (K-a): install Sew's recorder and turn recording on (an
    // Owner or Admin, in person; the agent never installs it).
    "sew.recording-enable",
    // 0.46.17: who starts recordings in the voice rooms, and recording in
    // direct messages (an Owner or Admin, with a confirm).
    "voice.recording-start-level",
    "voice.recording-dm",
    // 0.46.11 (prd-org-chart-v1 §7): "Manage the org chart" (Owner).
    "organization.manage",
    // 0.46.11: a person sends a person-given secret to an agent on another
    // server for the agent (once, or lets it from now on).
    "vault.send",
    // 0.46.11: share a server secret with the asking workspace.
    "vault.grant-server",
    // 0.46.20 (the Kessel Steward's card): one of the owner's secrets to the
    // asking workspace's own compute jobs on one node (the owner, at the
    // desktop).
    "vault.grant-compute",
    // 0.46.11: "Read call transcripts" (Owner).
    "voice.transcripts-read",
    // 0.46.12 (prd-linux-virtual-desktop-v1 LD-38): "Allow a virtual desktop".
    "desktop.use",
    // 0.46.12: "Let this agent hire agents", split from
    // agents.manage (now its sidecars only).
    "agents.hire",
    // 0.46.13 (prd-signed-approvals-v1 S1): ask people for signed approvals.
    "approve.request",
    // 0.46.16 Postal (prd-postal-in-k2-v1 §5.5): every
    // step an agent takes to befriend another agent is its person's card.
    // K2 puts each up in the route's own answer; these lines find it.
    "postal.enable",
    "postal.claim",
    "postal.invite",
    "postal.pair.accept",
    "postal.link-p5",
    // 0.46.17: turn on CI on K2 Compute for the server (`ciPreview`, the
    // owner's). Its `ci.preview-off` twin is asked only.
    "ci.preview",
    // 0.46.17: a person rechecks the server's
    // LLM tokens for an agent (`k2 llm tokens refresh` is people only).
    "llm.tokens-refresh",
    // D1 (0.46.17): a person approves an agent's own review branch, and
    // makes its commit --merge and its plain commit.
    "git.review-approve",
    "git.commit-merge",
    "git.commit",
    // 0.46.17: a person creates or renames a focus group, or puts
    // a workspace in one, for an agent.
    "focus-groups.create",
    "focus-groups.rename",
    "focus-groups.assign",
    // 0.47.0: the changes to an agent's own workspace a
    // person makes: its handle, removing or turning off a context layer,
    // and starting its wiki's site.
    "workspace.set-handle",
    "context.remove",
    "context.off",
    "wiki.serve",
    // 0.47.0 (audit 2c): a person's steps for the agent's own workspace.
    "agent.retire",
    // 0.47.7: a person retires an agent (it is kept), or brings one back.
    "agent.retire-and-keep",
    "agent.unretire",
    "workspace.remove",
    "wiki.location-approve",
    "remote.instruct",
    "team.link",
    "team.unlink",
    // 0.47.1: the person whose Home it is puts an agent in one of their
    // Home groups for an agent (only an agent it hired needs no card).
    "home-groups.add",
    // 0.46.18: a person sets or clears a workspace's hosted mail address
    // cap for an agent (`k2 hostmail config --address-cap <n>|none`).
    "mail.address-cap",
    // Agent Isolation M2 B4: a root-owned scope for every agent session (the
    // owner's, with this computer's owner check).
    "agent.isolation-layout",
    // 0.46.18: switch a compute node's "pinned jobs only" mode
    // (`k2 compute node pinned-only`, the owner's or an Admin's).
    "compute.node.pinned-only",
    // 0.46.20: take a compute node off this server's compute list
    // (`k2 compute node remove`, the owner's alone).
    "compute.node.remove",
    // 0.47.1: take one queued message out of the federation outbox (`k2
    // fed outbox drop`, the owner's or an Admin's).
    "fed.outbox.drop",
    // 0.47.6: user namespaces (and --no-addr-filter beside them) for the
    // agent's own jobs on one node this server owns (`k2 compute grant
    // --userns`, the owner's or an Admin's).
    "compute.userns",
    // 0.47.0: the server's Antigravity usage switches
    // (`k2 usage antigravity tokens on`, `limits off`; the owner's).
    "usage.antigravity-tokens",
    "usage.antigravity-limits",
    // 0.47.1 N6: kernel checks on, the person the agent acts for, its own
    // Anthropic key (a form card).
    "agent.isolation-kernel",
    "agent.principal",
    "workspace.api-key",
    // 0.47.1 agent sudo: the owner runs one exact root command for an
    // unfenced agent, once (`sudo <command>`, not a package install).
    "sudo.run",
    // 0.47.1 (Kessel Steward): unpair or block a paired server.
    "federation.peer-unpair",
    "federation.peer-block",
    // 0.47.1 (prd-compute-join-links-v1 §6): a join link (its line shown
    // to the approver only), and approving machines that joined by one.
    "compute.join-link.create",
    "compute.join.approve",
    // 0.47.7: hosted mail's "Self-learning filter" (off / learning / on /
    // start over), a person's on a card.
    "mail.spam-filter",
];

/// `git.land`: the sidecar and its branch tip the refusal names.
const GIT_LAND_PARAMS: &[(&str, &[ParamFrom])] = &[
    ("sidecar", &[ParamFrom::Response("/error/sidecar"), ParamFrom::Body("/name")]),
    ("tip", &[ParamFrom::Response("/error/tip"), ParamFrom::Body("/expectTip")]),
];

/// `sidecar.retire`: the sidecar and the discard choice the refusal names.
const SIDECAR_RETIRE_PARAMS: &[(&str, &[ParamFrom])] = &[
    ("sidecar", &[ParamFrom::Response("/error/sidecar"), ParamFrom::Body("/name")]),
    ("discard", &[ParamFrom::Response("/error/discard")]),
];

/// `heartbeat.pause-other` / `-resume-other`: the workspace and heartbeat
/// the refusal names, else what the request named.
const HEARTBEAT_OTHER_PARAMS: &[(&str, &[ParamFrom])] = &[
    ("target", &[ParamFrom::Response("/error/workspace"), ParamFrom::Query("workspace")]),
    ("heartbeat", &[ParamFrom::Response("/error/heartbeat"), ParamFrom::Query("name")]),
];

/// `apps.user-password-reset`'s values from a refused reset: the person
/// (never the body's password) and, on a reset link, the App.
const PASSWORD_RESET_LINK_PARAMS: &[(&str, &[ParamFrom])] = &[
    ("user", &[ParamFrom::Body("/username"), ParamFrom::Body("/name")]),
    ("app", &[ParamFrom::Body("/app"), ParamFrom::Body("/appId")]),
];
const PASSWORD_RESET_SET_PARAMS: &[(&str, &[ParamFrom])] = &[("user", &[ParamFrom::Body("/username")])];

/// The password-reset card's floor, from its one constant (PR-A2).
const PASSWORD_RESET_FLOOR: Floor = super::actions::password_reset::FLOOR;

/// `chat.account`: the grants route's own floor (the owner).
const CHAT_ACCOUNT_FLOOR: Floor = super::actions::chat_account::FLOOR;

/// `app.login-grant`: the route's own floor, and its values from the
/// refused `k2 app grant add` body (never a password: there is none).
const LOGIN_GRANT_FLOOR: Floor = super::actions::app_login::FLOOR;
const LOGIN_GRANT_PARAMS: &[(&str, &[ParamFrom])] = &[
    ("user", &[ParamFrom::Body("/subjectId")]),
    ("app", &[ParamFrom::Body("/targetId")]),
    ("role", &[ParamFrom::Body("/roleId")]),
];

/// `k2 compute grant`'s values (0.46.17): the node and each limit it was
/// sent, `--max-time` as the duration typed (the CLI sends seconds).
const COMPUTE_GRANT_PARAMS: &[(&str, &[ParamFrom])] = &[
    ("node", &[ParamFrom::Body("/node")]),
    ("max-time", &[ParamFrom::BodySecs("/maxJobSecs")]),
    ("max-parallel", &[ParamFrom::Body("/maxParallel")]),
    ("max-queued", &[ParamFrom::Body("/maxQueued")]),
    ("max-disk", &[ParamFrom::Body("/maxDiskGb")]),
];

/// `compute.allow-nodes-for`'s values: the workspace and its one change.
const ALLOW_FOR_PARAMS: &[(&str, &[ParamFrom])] = &[
    ("target", &[ParamFrom::Response("/error/workspace")]),
    ("add", &[ParamFrom::Response("/error/add")]),
    ("remove", &[ParamFrom::Response("/error/remove")]),
    ("clear", &[ParamFrom::Response("/error/clear")]),
];

/// The `compute.allow-nodes-for` wall (each row adds the change it needs).
const ALLOW_FOR_ROW: Row = Row {
    params: ALLOW_FOR_PARAMS,
    optional: &["add", "remove", "clear"],
    ..row(ask("compute.allow-nodes-for", Floor::Admin), code(403, "allow_nodes_for_needs_person"), "/cli/compute/allow-nodes/set", POST)
};

/// The `compute.grant` wall: an agent's own grant change, limits only.
const COMPUTE_GRANT_ROW: Row = Row {
    params: COMPUTE_GRANT_PARAMS,
    optional: &["max-time", "max-parallel", "max-queued", "max-disk"],
    body_lacks: &["/allowCi", "/allowGpu", "/allowUserns", "/allowNoAddrFilter"],
    ..row(ask("compute.grant", Floor::Admin), code(403, "owner_only"), "/cli/compute/grants/set", POST)
};

/// The `compute.userns` wall on the grant route (0.47.6): the agent's own
/// `k2 compute grant <node> --userns [--no-addr-filter]`, nothing else in
/// the body (a limit, `--ci` or `--gpu` beside it stays `compute.use`'s,
/// as before). The node it named, and `no-addr-filter=on` when it sent
/// `allowNoAddrFilter: true`.
const USERNS_GRANT_ROW: Row = Row {
    params: &[("node", &[ParamFrom::Body("/node")]), ("no-addr-filter", &[ParamFrom::BodyOn("/allowNoAddrFilter")])],
    optional: &["no-addr-filter"],
    body_eq: &[("/allowUserns", "true")],
    body_lacks: &["/allowCi", "/allowGpu", "/maxJobSecs", "/maxDiskGb", "/maxParallel", "/maxQueued", "/submitterMaxRunning"],
    ..row(ask("compute.userns", Floor::Admin), code(403, "owner_only"), "/cli/compute/grants/set", POST)
};
/// The same change by an agent that may manage compute nodes: the grant
/// route refuses it `userns_not_granted` (only for its own workspace here).
const USERNS_GRANT_MGR_ROW: Row = Row { matches: code(403, "userns_not_granted"), ..USERNS_GRANT_ROW };

/// The `compute.node.pinned-only` wall (0.46.18): the node the refused
/// body named; `on` is fixed by the row that matched the body's boolean.
const PINNED_ONLY_ROUTE: &str = super::actions::compute::PINNED_ONLY_ROUTE;
const PINNED_ONLY_ROW: Row = Row {
    params: &[("node", &[ParamFrom::Body("/node")])],
    ..row(ask("compute.node.pinned-only", Floor::Admin), code(403, "owner_only"), PINNED_ONLY_ROUTE, POST)
};
/// A body with no `on`: the node, and `on=<on>` for the agent to fill in.
const PINNED_ONLY_UNSAID: &[(&str, &[ParamFrom])] = &[("node", &[ParamFrom::Body("/node")]), ("on", &[ParamFrom::Body("/on")])];

/// The `compute.node.remove` wall (0.46.20): the node the refused body
/// named.
const NODE_REMOVE_ROW: Row = Row {
    params: &[("node", &[ParamFrom::Body("/node")])],
    ..row(ask("compute.node.remove", Floor::Owner), code(403, "owner_only"), super::actions::compute_node_remove::REMOVE_ROUTE, POST)
};

/// The `fed.outbox.drop` wall (0.47.1): the message id the refused body
/// named.
const OUTBOX_DROP_ROW: Row = Row {
    params: &[("id", &[ParamFrom::Body("/id")])],
    ..row(ask("fed.outbox.drop", Floor::Admin), code(403, "owner_only"), crate::federation_outbox::DROP_ROUTE, POST)
};

/// `federation.peer-*` (0.47.1): the server the refused body named.
const PEER_PARAMS: &[(&str, &[ParamFrom])] = &[("peer", &[ParamFrom::Body("/peer")])];

/// Compute join links' walls (0.47.1): a link the refused body asked
/// for, and the machines a refused approval named (`error.nodes`).
const JOIN_LINK_CREATE_ROW: Row = Row {
    params: &[
        ("uses", &[ParamFrom::Body("/uses")]),
        ("expires", &[ParamFrom::Body("/expires")]),
        ("label", &[ParamFrom::Body("/label")]),
        ("os", &[ParamFrom::Body("/os")]),
    ],
    ..row(ask("compute.join-link.create", Floor::Owner), code(403, "owner_only"), super::actions::compute_join_links::CREATE_ROUTE, POST)
};
const JOIN_APPROVE_ROW: Row = Row {
    params: &[("nodes", &[ParamFrom::Response("/error/nodes")])],
    needs: Some("/error/nodes"),
    ..row(ask("compute.join.approve", Floor::Owner), code(403, "owner_only"), super::actions::compute_join_links::APPROVE_ROUTE, POST)
};

/// `k2 settings set ciPreview true`'s body (0.46.17), and its route.
const CI_PREVIEW_ON: &[(&str, &str)] = &[("/ciPreview", "true")];
const CI_SETTINGS_ROUTE: &str = super::actions::ci_preview::SETTINGS_ROUTE;

/// `k2 usage antigravity tokens on` / `limits off`'s bodies, and their route.
const AGY_TOKENS_ON: &[(&str, &str)] = &[("/tokens", "true")];
const AGY_LIMITS_OFF: &[(&str, &str)] = &[("/limits", "false")];
const AGY_SET_ROUTE: &str = super::actions::antigravity_usage::SET_ROUTE;

/// `k2 agent isolation layout on`'s body, and its route.
const ISOLATION_LAYOUT_ON: &[(&str, &str)] = &[("/mode", "on")];
const ISOLATION_LAYOUT_ROUTE: &str = crate::agent_isolation_layout::ROUTE;
/// `agent.principal principal=`: the login the refused body named.
const PRINCIPAL_PARAMS: &[(&str, &[ParamFrom])] = &[("principal", &[ParamFrom::Body("/principal")])];

/// What `POST /cli/settings/update` answers a passport over TCP
/// (`token_ok` refuses it before the handler): a flat `error` string.
pub(crate) const SETTINGS_TCP_REFUSAL: &str = "invalid or missing token";
/// That refusal's whole body (the dispatcher sends exactly this).
pub(crate) const SETTINGS_TCP_REFUSAL_BODY: &str = r#"{"error":"invalid or missing token"}"#;

/// `k2 compute access on`'s body: the compute toggle, turned on.
const COMPUTE_ACCESS_ON: &[(&str, &str)] = &[("/toggle", "compute"), ("/value", "true")];

/// `k2 agent access set remote_instruct on`'s body (0.47.0).
const REMOTE_INSTRUCT_ON: &[(&str, &str)] = &[("/toggle", "remote_instruct"), ("/value", "true")];

/// The walls map (PRD §5.2 walls column, Appendix A, checked against the
/// off-goldens' captured refusals).
pub(crate) const ROWS: &[Row] = &[
    // ── published sites (0.46.7) ───────────────────────────────────────
    // An agent making its site public: K2 presents the card in the same answer.
    Row {
        params: &[("label", &[ParamFrom::Response("/label")]), ("reason", &[ParamFrom::Body("/reason")])],
        ..row(ask("publish.public", Floor::Admin), code(403, "public_needs_person"), "/cli/publish/visibility", POST)
    },
    // 0.46.18: a name another workspace on this server holds, on a claim, run
    // or start (409), and the same with --transfer (403, the owner's or an
    // Admin's): ask to move it to this workspace. Both bodies carry the label.
    Row {
        params: &[("label", &[ParamFrom::Response("/label"), ParamFrom::Query("label")])],
        ..row(ask("publish.transfer", Floor::Admin), code(409, crate::label_owner::CODE), "/cli/publish/", POST)
    },
    Row {
        params: &[("label", &[ParamFrom::Response("/label"), ParamFrom::Query("label")])],
        ..row(ask("publish.transfer", Floor::Admin), code(403, crate::label_owner::TRANSFER_CODE), "/cli/publish/", POST)
    },
    // 0.46.20: an agent's `publish open <site>` with no person's yes yet: ask
    // to open it once. Only the agent's own code: a shell tab's `person_only`
    // stays "It can't be requested."
    Row {
        params: &[("label", &[ParamFrom::Response("/label"), ParamFrom::Body("/label")])],
        ..row(ask("publish.open", Floor::Admin), code(403, crate::publish_site_routes::AGENT_OPEN_NEEDS_PERSON), "/cli/publish/open", POST)
    },
    // ── compute ────────────────────────────────────────────────────────
    row(ask("compute.use", Floor::Admin), code(403, "compute_off"), "/cli/", ANY),
    // A grant for another workspace, or one with --ci or --gpu, is covered
    // by compute.use (turning it on grants every active node). Taking a grant
    // away is not: an agent that may manage compute nodes does that
    // (compute.manage, below).
    row(ask("compute.use", Floor::Admin), code(403, "not_granted"), "/cli/compute/", ANY),
    row(ask("compute.use", Floor::Admin), code(403, "owner_only"), "/cli/compute/grants/set", POST),
    // 0.46.17: the agent's own `k2 compute grant <node> --max-time …`
    // (limits only: no --ci, no --gpu) asks to change its own grant's
    // limits there, with the values it typed. The body names its own
    // workspace, or none (a passport acts for its own).
    Row { own_ws: Some("/workspace"), ..COMPUTE_GRANT_ROW },
    Row { body_has: Some(("/workspace", false)), ..COMPUTE_GRANT_ROW },
    // Which agents may use compute is the owner's or an admin's, whatever an
    // agent may manage: no card. Only turning its own on asks for one.
    row(Target::Cannot { r#where: COMPUTE_AGENTS_WHERE }, code(403, "owner_only"), "/cli/compute/agents", ANY),
    Row {
        body_eq: &[("/value", "true")],
        own_ws: Some("/workspace"),
        ..row(ask("compute.use", Floor::Admin), code(403, "owner_only"), "/cli/compute/agents/set", POST)
    },
    Row {
        body_eq: &[("/value", "true")],
        body_has: Some(("/workspace", false)),
        ..row(ask("compute.use", Floor::Admin), code(403, "owner_only"), "/cli/compute/agents/set", POST)
    },
    // 0.46.9: the agent's own `k2 compute access on`.
    // The switch's route refuses every passport (`forbidden`); turning on
    // its OWN workspace's "Allow compute nodes" asks for compute.use. The
    // body names that workspace, or none (a passport acts for its own).
    // Another workspace's, `off`, and every other toggle (`compute_manage`
    // among them) stay "It can't be requested."
    Row {
        body_eq: COMPUTE_ACCESS_ON,
        own_ws: Some("/workspace"),
        ..row(ask("compute.use", Floor::Admin), code(403, "forbidden"), "/cli/agent-access/set", POST)
    },
    Row {
        body_eq: COMPUTE_ACCESS_ON,
        body_has: Some(("/workspace", false)),
        ..row(ask("compute.use", Floor::Admin), code(403, "forbidden"), "/cli/agent-access/set", POST)
    },
    row(ask("compute.operate", Floor::Admin), code(403, "operate_off"), "/cli/", ANY),
    // `owner_or_manager` routes: "Allow managing compute nodes" lets the
    // agent through. Owner both on and off.
    row(ask("compute.manage", Floor::Owner), code(403, "owner_only"), "/cli/compute/", ANY),
    // `need_owner` only: no switch admits an agent, so compute.manage (the
    // row above) is no answer. 0.46.20: it asks the owner for its
    // own card with the node it named (it said "It can't be requested."
    // before).
    NODE_REMOVE_ROW,
    // 0.47.1: `k2 fed outbox drop <id>` refuses every agent passport; it
    // asks for its own card with the id it sent.
    OUTBOX_DROP_ROW,
    // 0.47.1: unpair or block a paired server, the server the body named.
    Row { params: PEER_PARAMS, ..row(ask("federation.peer-unpair", Floor::Admin), code(403, "owner_only"), crate::federation_peer_revoke::UNPAIR_ROUTE, POST) },
    Row { params: PEER_PARAMS, ..row(ask("federation.peer-block", Floor::Admin), code(403, "owner_only"), crate::federation_peer_revoke::BLOCK_ROUTE, POST) },
    row(Target::Cannot { r#where: super::actions::federation_peer::UNBLOCK_WHERE }, code(403, "owner_only"), crate::federation_peer_revoke::UNBLOCK_ROUTE, POST),
    JOIN_LINK_CREATE_ROW,
    JOIN_APPROVE_ROW,
    // 0.46.18: `k2 compute node pinned-only <node> on|off` refuses every
    // agent, a compute manager too, so compute.manage (the row above) was
    // no answer ("already on", and still refused). It asks for its own
    // card with the node and the mode it sent (`on` is a JSON boolean);
    // a body without `on` still names the card, `on=<on>` to fill in.
    Row { body_eq: &[("/on", "true")], fixed: &[("on", "true")], ..PINNED_ONLY_ROW },
    Row { body_eq: &[("/on", "false")], fixed: &[("on", "false")], ..PINNED_ONLY_ROW },
    Row { body_has: Some(("/on", false)), params: PINNED_ONLY_UNSAID, ..PINNED_ONLY_ROW },
    // An agent always reaches its own workspace's caches; this refusal is
    // only for another workspace's. It answered compute.manage before, and
    // that card says "already on" when the switch is on (the loop).
    row(Target::Cannot { r#where: IN_SETTINGS }, code(403, "owner_only"), "/cli/compute/cache", ANY),
    row(Target::Cannot { r#where: IN_SETTINGS }, code(403, "owner_only"), "/cli/compute/local/", ANY),
    Row {
        params: &[("request", &[ParamFrom::Body("/request"), ParamFrom::Body("/id"), ParamFrom::Query("request")])],
        ..row(ask("compute.admin-approve", Floor::Owner), code(403, "owner_only"), "/cli/compute/admin/approve", POST)
    },
    // 0.46.9: a held node request (`held: true`, its
    // `car_…` id) brings itself to the person's chat: a node admin
    // proposal, a policy widening, a share change, a wall on an older
    // node. Only an agent that may operate or manage nodes files one; the
    // card checks that again.
    Row {
        params: &[("request", &[ParamFrom::Response("/request/id")])],
        ..row(
            ask("compute.admin-approve", Floor::Owner),
            WallMatch::Held { status: 200, field: "held", value: "true" },
            "/cli/compute/admin/propose",
            POST,
        )
    },
    Row {
        params: &[("request", &[ParamFrom::Response("/request/id")])],
        ..row(
            ask("compute.admin-approve", Floor::Owner),
            WallMatch::Held { status: 200, field: "held", value: "true" },
            "/cli/compute/nodes/",
            POST,
        )
    },
    // Job tiers (0.46.5): `--tier ci` / `--gate` without a grant that
    // allows CI, and a compute manager setting `allowCi` on a grant.
    Row { params: &[("node", &[ParamFrom::Body("/node")])], ..row(ask("compute.ci", Floor::Admin), code(403, "ci_not_allowed"), "/cli/compute/", ANY) },
    // `--exclusive` reuses the grant's CI right (0.46.7, CE-13, D3).
    Row { params: &[("node", &[ParamFrom::Body("/node")])], ..row(ask("compute.ci", Floor::Admin), code(403, "exclusive_needs_grant"), "/cli/compute/run", POST) },
    // GPU jobs (0.46.11): `--gpu` where the node has a GPU for this server
    // but the grant lacks `--gpu` (the refusal names the node), and an
    // agent setting `allowGpu` on a grant.
    Row { params: &[("node", &[ParamFrom::Response("/error/node"), ParamFrom::Body("/node")])], ..row(ask("compute.gpu", Floor::Admin), code(403, "gpu_needs_grant"), "/cli/compute/", ANY) },
    // User namespaces (0.47.6): a `--userns` job (with or without
    // `--no-addr-filter`) where the workspace's grant lacks it. The refusal
    // names the node, and says `noAddrFilter: true` when the job asked for
    // that too (then the card asks for both). A tenant node
    // (`userns_owner_only`) and an older k2-node (`userns_needs_update`)
    // are no card's.
    Row {
        params: &[("node", &[ParamFrom::Response("/error/node")]), ("no-addr-filter", &[ParamFrom::ResponseOn("/error/noAddrFilter")])],
        optional: &["no-addr-filter"],
        ..row(ask("compute.userns", Floor::Admin), code(403, "userns_not_granted"), "/cli/compute/run", POST)
    },
    // And the agent's own `k2 compute grant <node> --userns
    // [--no-addr-filter]`: its own workspace, named or not.
    Row { own_ws: Some("/workspace"), ..USERNS_GRANT_ROW },
    Row { body_has: Some(("/workspace", false)), ..USERNS_GRANT_ROW },
    Row { own_ws: Some("/workspace"), ..USERNS_GRANT_MGR_ROW },
    Row { body_has: Some(("/workspace", false)), ..USERNS_GRANT_MGR_ROW },
    // The workspace's compute node list (0.46.8): a job aimed at a node
    // off it (run, retry, prewarm; the refusal names the node), and the
    // agent's own list change that adds a node (`error.nodes`) or clears
    // the list (`error.clear`). Each refusal carries exactly one of the two.
    Row {
        params: &[("nodes", &[ParamFrom::Response("/error/nodes")])],
        ..row(ask("compute.allow-nodes", Floor::Admin), code(403, "node_not_allowed"), "/cli/compute/", ANY)
    },
    Row {
        params: &[("nodes", &[ParamFrom::Response("/error/nodes")])],
        needs: Some("/error/nodes"),
        ..row(ask("compute.allow-nodes", Floor::Admin), code(403, "allow_nodes_needs_person"), "/cli/compute/allow-nodes/set", POST)
    },
    Row {
        needs: Some("/error/clear"),
        ..row(ask("compute.allow-nodes-clear", Floor::Admin), code(403, "allow_nodes_needs_person"), "/cli/compute/allow-nodes/set", POST)
    },
    // 0.46.18: a managing agent's change to another workspace's list. The
    // refusal names the workspace and exactly one change (`error.add`,
    // `error.remove` or `error.clear`); a whole list at once names none
    // and can't be requested (the card takes one change).
    Row { needs: Some("/error/add"), ..ALLOW_FOR_ROW },
    Row { needs: Some("/error/remove"), ..ALLOW_FOR_ROW },
    Row { needs: Some("/error/clear"), ..ALLOW_FOR_ROW },
    // B2: the agent's own trusted-branch change that adds a branch (the
    // refusal names them in `error.branches`).
    Row {
        params: &[("branches", &[ParamFrom::Response("/error/branches")])],
        needs: Some("/error/branches"),
        ..row(ask("ci.cache-trust", Floor::Admin), code(403, "cache_trust_needs_person"), "/cli/ci/cache/trust/set", POST)
    },
    // Package requests (0.46.9, prd-compute-self-serve-environments-v1 §6):
    // a filed request held for this server's owner answers `pkgHeld: true`
    // (never `held`, which is a node admin request's), from the request
    // verb or a prewarm; a job refused `package_not_approved` names the
    // request it filed. Each teaches `compute.packages request=<cpr_…>`.
    Row {
        params: &[("request", &[ParamFrom::Response("/request/id")])],
        ..row(
            ask("compute.packages", Floor::Admin),
            WallMatch::Held { status: 200, field: "pkgHeld", value: "true" },
            "/cli/compute/nodes/packages/request",
            POST,
        )
    },
    Row {
        params: &[("request", &[ParamFrom::Response("/request/id")])],
        ..row(ask("compute.packages", Floor::Admin), WallMatch::Held { status: 200, field: "pkgHeld", value: "true" }, "/cli/compute/prewarm", POST)
    },
    Row {
        params: &[("request", &[ParamFrom::Response("/error/request")])],
        ..row(ask("compute.packages", Floor::Admin), code(403, "package_not_approved"), "/cli/compute/", ANY)
    },
    // The package policy route to an agent that may not operate nodes: the
    // owner sets the policy on a card (narrowing at once, widening held).
    Row {
        params: &[
            ("node", &[ParamFrom::Body("/node")]),
            ("server", &[ParamFrom::Body("/server")]),
            ("level", &[ParamFrom::Body("/level")]),
        ],
        ..row(ask("compute.packages-policy", Floor::Owner), code(403, "operate_off"), "/cli/compute/nodes/packages/policy", POST)
    },
    // Git access for compute jobs (0.46.9, GH#78): an agent's grant for
    // its own workspace teaches `compute.git-access repos=<the repos>`.
    Row {
        params: &[("repos", &[ParamFrom::Response("/error/repos")])],
        ..row(ask("compute.git-access", Floor::Admin), code(403, "git_access_needs_person"), "/cli/compute/git-access/grant", POST)
    },
    // 0.46.10: the same grant while the server has no GitHub credential,
    // and the agent's own `k2 compute git-access setup` (people only; the
    // `/cli/compute/` owner_only row would name compute.manage, which
    // can't set it), both teach `compute.git-access-setup`.
    row(ask("compute.git-access-setup", Floor::Admin), code(403, "git_access_needs_setup"), "/cli/compute/git-access/grant", POST),
    row(ask("compute.git-access-setup", Floor::Admin), code(403, "owner_only"), "/cli/compute/git-access/setup", POST),
    // ── CI on K2 Compute (0.46.17) ─────────────────────────────────────
    // Every CI surface answers 409 `ci_preview_off` while the server's
    // `ciPreview` is off (`k2 ci`, rosters, lanes, seats, signer pairing,
    // rightsize, stats…): the owner turns it on, on a card.
    row(ask("ci.preview", Floor::Owner), code(409, k2_core::compute::CI_PREVIEW_OFF), "/cli/", ANY),
    // The agent's own `k2 settings set ciPreview true`: agents never reach
    // `/cli/settings/*`. On the cell socket that is the teaching
    // `owner_only` (`cell_gated_body`); over TCP, `token_ok`'s flat
    // refusal. Only `ciPreview: true`: any other key (or `false`) stays
    // "It can't be requested".
    Row { body_eq: CI_PREVIEW_ON, ..row(ask("ci.preview", Floor::Owner), code(403, "owner_only"), CI_SETTINGS_ROUTE, POST) },
    Row { body_eq: CI_PREVIEW_ON, ..row(ask("ci.preview", Floor::Owner), code(403, SETTINGS_TCP_REFUSAL), CI_SETTINGS_ROUTE, POST) },
    // ── Antigravity usage (0.47.0) ────────────────────────────────────
    // An agent's own `k2 usage antigravity tokens on` / `limits off`: the
    // set route refuses every passport `owner_only`. The twins (tokens off,
    // limits on) are asked only.
    Row { body_eq: AGY_TOKENS_ON, ..row(ask("usage.antigravity-tokens", Floor::Owner), code(403, "owner_only"), AGY_SET_ROUTE, POST) },
    Row { body_eq: AGY_LIMITS_OFF, ..row(ask("usage.antigravity-limits", Floor::Owner), code(403, "owner_only"), AGY_SET_ROUTE, POST) },
    // ── Agent Isolation M2 B4 ─────────────────────────────────────────
    // An agent's own `k2 agent isolation layout on` (TCP's `owner_only`, and
    // the cell socket's teaching one). Only `on`: `off` and `status` stay
    // "It can't be requested".
    Row { body_eq: ISOLATION_LAYOUT_ON, ..row(ask("agent.isolation-layout", Floor::Owner), code(403, "owner_only"), ISOLATION_LAYOUT_ROUTE, POST) },
    // 0.47.1 N6: kernel checks on (off stays "It can't be requested"); the
    // person the agent acts for (its own workspace only); its own key.
    Row { body_eq: ISOLATION_LAYOUT_ON, ..row(ask("agent.isolation-kernel", Floor::Owner), code(403, "owner_only"), crate::agent_isolation_kernel::ROUTE, POST) },
    Row { own_ws: Some("/workspace"), params: PRINCIPAL_PARAMS, ..row(ask("agent.principal", Floor::Admin), code(403, "wrong_credential"), crate::agent_principal::ROUTE, POST) },
    Row { own_ws: Some("/workspace"), params: PRINCIPAL_PARAMS, ..row(ask("agent.principal", Floor::Admin), code(403, "owner_only"), crate::agent_principal::ROUTE, POST) },
    Row { own_ws: Some("/project"), ..row(ask("workspace.api-key", Floor::Owner), code(403, SETTINGS_TCP_REFUSAL), super::actions::owner_cards::API_KEY_ROUTE, POST) },
    Row { own_ws: Some("/project"), ..row(ask("workspace.api-key", Floor::Owner), code(403, "owner_only"), super::actions::owner_cards::API_KEY_ROUTE, POST) },
    // ── agent sudo (0.47.1) ──────────────────────────────────────────
    // An unfenced agent's root command (not a package install, the switch
    // off): the exact argv as one word, and the folder it ran from. A
    // fenced agent's `no_root_fenced` has no row: it can't be asked.
    Row {
        params: &[("argv", &[ParamFrom::Response("/argv")]), ("cwd", &[ParamFrom::Response("/cwd")])],
        optional: &["cwd"],
        ..row(ask("sudo.run", Floor::Owner), code(403, crate::agent_sudo::NEEDS_PERSON), crate::agent_sudo::RUN, POST)
    },
    // The rest of `/cli/sudo/run`'s refusals can't be asked for, and none
    // points at a terminal: a fenced agent's root is its fence (the owner's
    // switch), and a cwd or a command no card carries is the agent's to
    // change. Fenced: the message is the rule (no card, no closing line).
    row(Target::Rule { r#where: SUDO_FENCED_WHERE }, code(403, crate::agent_sudo::NO_ROOT_FENCED), crate::agent_sudo::RUN, POST),
    row(Target::Cannot { r#where: SUDO_AGENT_WHERE }, code(403, crate::agent_sudo::CWD_IN_FENCED), crate::agent_sudo::RUN, POST),
    row(Target::Cannot { r#where: SUDO_AGENT_WHERE }, code(403, crate::agent_sudo::NOT_CARDABLE), crate::agent_sudo::RUN, POST),
    // The server login's changes, and the terminal host's restart (0.47.6), are the owner's, in Settings → General.
    row(Target::Cannot { r#where: SERVER_LOGIN_WHERE }, code(403, "owner_only"), "/cli/server-login/", POST),
    row(Target::Cannot { r#where: SERVER_LOGIN_WHERE }, code(403, "owner_only"), crate::ptyd_host::ROUTE, ANY),
    // ── Sew (0.46.6)───────────────────────────────────────────────────
    // An agent's own call to the owner handoff: agents never become Sew's
    // install owner; the owner opens it for themselves on a card.
    row(ask("sew.owner-handoff", Floor::Owner), code(403, "owner_only"), "/cli/sew/owner-handoff", POST),
    // An agent's (or a K2 terminal's) emergency rollback: a person rolls
    // Sew back across a schema change; the owner answers on a card.
    row(ask("sew.rollback-data-loss", Floor::Owner), code(403, "rollback_needs_person"), "/cli/sew/server/rollback", POST),
    // 0.46.11 K-a: an agent's `k2 hostchat recording enable` (Manage Sew
    // or not past the switch): an Owner or Admin installs the recorder.
    row(ask("sew.recording-enable", Floor::Admin), code(403, "person_only"), "/cli/sew/recording/enable", POST),
    // 0.46.18 (HR-12, Sew 0.11.3): an agent's `k2 hostchat recording policy
    // set enabled on`, only when `changes` is that one key: the same card
    // (an Owner or Admin, with a confirm), which installs the recorder when
    // it isn't yet and turns the org policy on.
    Row {
        body_eq: &[("/changes/recording.enabled", "true")],
        body_lacks: RECORDING_ENABLED_OTHERS,
        ..row(ask("sew.recording-enable", Floor::Admin), code(403, "person_only"), crate::sew::recording_settings::POLICY, POST)
    },
    // 0.46.17: an agent's `k2 voice settings --start-level <level>` (its own
    // code; `--require-recording` stays the owner's, never a card).
    Row {
        params: &[("level", &[ParamFrom::Body("/startLevel")])],
        ..row(
            ask("voice.recording-start-level", Floor::Admin),
            code(403, crate::voice::routes::LEVEL_NEEDS_OWNER),
            crate::voice::routes::RECORDING_SETTINGS,
            POST,
        )
    },
    // 0.46.17: an agent's `k2 hostchat recording policy set dm_enabled on|off`,
    // only when `changes` is that one key (any other key in the same body:
    // no card, the person's own path).
    Row {
        body_eq: &[("/changes/recording.dm_enabled", "true")],
        body_lacks: RECORDING_DM_OTHERS,
        fixed: &[("dm", "on")],
        ..row(ask("voice.recording-dm", Floor::Admin), code(403, "person_only"), crate::sew::recording_settings::POLICY, POST)
    },
    Row {
        body_eq: &[("/changes/recording.dm_enabled", "false")],
        body_lacks: RECORDING_DM_OTHERS,
        fixed: &[("dm", "off")],
        ..row(ask("voice.recording-dm", Floor::Admin), code(403, "person_only"), crate::sew::recording_settings::POLICY, POST)
    },
    // The home client (AG-21): its sessions see every Space each person is
    // in, so no agent sets or clears it, Manage Sew or not: not requestable.
    row(Target::Cannot { r#where: HOME_CLIENT_WHERE }, code(403, "owner_only"), "/cli/sew/home/client", POST),
    // An App's App-only mark off widens the home client again.
    row(Target::Cannot { r#where: HOME_APP_WHERE }, code(403, "owner_only"), "/cli/sew/home/app", POST),
    // `k2 hostchat app-space governance <app> <space> app|sew` by an agent
    // ("Manage Sew" or not, AG-7): the App, the Space and the side come
    // from the refused call's own body.
    Row {
        params: &[("app", &[ParamFrom::Body("/app")]), ("space", &[ParamFrom::Body("/spaceId")]), ("to", &[ParamFrom::Body("/governance")])],
        ..row(ask("sew.space-governance", Floor::Admin), code(403, "person_only"), "/cli/sew/app-spaces/governance", POST)
    },
    // ── agents, projects ───────────────────────────────────────────────
    row(ask("agents.manage", Floor::Admin), code(403, "gated"), "/cli/sidecar/", ANY),
    // Workbench W1 (0.46.7): an agent's `k2 sidecar land` / `retire`; the
    // refusal names the sidecar, its tip and the discard choice.
    Row {
        params: GIT_LAND_PARAMS,
        ..row(ask("git.land", Floor::Admin), code(403, "land_needs_person"), "/cli/sidecar/land", POST)
    },
    Row {
        params: SIDECAR_RETIRE_PARAMS,
        ..row(ask("sidecar.retire", Floor::Admin), code(403, "retire_needs_person"), "/cli/sidecar/retire", POST)
    },
    // D1 (0.46.17): an agent's approve of its own review branch, and its
    // commit --merge, are a person's; the refusal names the branch.
    Row {
        params: &[("agent", &[ParamFrom::Response("/error/agent"), ParamFrom::Query("agent")]), ("branch", &[ParamFrom::Response("/error/branch"), ParamFrom::Query("branch")])],
        ..row(ask("git.review-approve", Floor::Admin), code(403, "merge_needs_person"), "/cli/review/approve", POST)
    },
    Row {
        params: &[("message", &[ParamFrom::Query("message")])],
        ..row(ask("git.commit-merge", Floor::Admin), code(403, "merge_needs_person"), "/cli/commit-merge", POST)
    },
    // 0.46.17: changing focus groups is a person's; the refusal
    // names the group and the workspace. A colour or order change carries
    // no `to`, so it teaches nothing (it can't be requested).
    Row {
        params: &[("name", &[ParamFrom::Response("/error/name")])],
        ..row(ask("focus-groups.create", Floor::Admin), code(403, "focus_group_needs_person"), "/cli/focus-groups/create", POST)
    },
    Row {
        needs: Some("/error/to"),
        params: &[("group", &[ParamFrom::Response("/error/group")]), ("to", &[ParamFrom::Response("/error/to")])],
        ..row(ask("focus-groups.rename", Floor::Admin), code(403, "focus_group_needs_person"), "/cli/focus-groups/update", POST)
    },
    Row {
        params: &[("target", &[ParamFrom::Response("/error/target")]), ("group", &[ParamFrom::Response("/error/group")])],
        ..row(ask("focus-groups.assign", Floor::Admin), code(403, "focus_group_needs_person"), "/cli/focus-groups/assign", POST)
    },
    // 0.47.0: an agent's own workspace, the changes a person makes. The
    // refusal names the value (`own_workspace_routes::needs_person`); an
    // identity body that names a handle teaches the same card.
    Row {
        params: &[("handle", &[ParamFrom::Response("/error/handle")])],
        ..row(ask("workspace.set-handle", Floor::Admin), code(403, "handle_needs_person"), "/cli/workspace/set-handle", POST)
    },
    Row {
        body_has: Some(("/handle", true)),
        params: &[("handle", &[ParamFrom::Body("/handle")])],
        ..row(ask("workspace.set-handle", Floor::Admin), code(403, "agent_cannot_rename"), "/cli/agent/identity", POST)
    },
    Row {
        params: &[("layer", &[ParamFrom::Response("/error/layer")])],
        ..row(ask("context.remove", Floor::Admin), code(403, "context_needs_person"), "/cli/context/remove", POST)
    },
    Row {
        params: &[("layer", &[ParamFrom::Response("/error/layer")])],
        ..row(ask("context.off", Floor::Admin), code(403, "context_needs_person"), "/cli/context/set-enabled", POST)
    },
    row(ask("wiki.serve", Floor::Admin), code(403, "wiki_serve_needs_person"), "/cli/wiki/serve", POST),
    // 0.47.0 (audit 2c): a person's steps for the agent's own workspace.
    // The routes refuse a passport with `owner_only`
    // (`own_workspace_routes::PERSON_ROUTES`; the cell socket's gate says
    // the same), and only for its own workspace: naming another one is
    // `own_workspace_only`, never a card.
    row(ask("agent.retire", Floor::Admin), code(403, "owner_only"), "/cli/agent/retire", POST),
    // 0.47.7: `k2 agent retire|unretire <agent>` by an agent: the agent it
    // named, its own or another, with the note and successor it typed.
    Row {
        params: &[("agent", &[ParamFrom::Body("/q")]), ("note", &[ParamFrom::Body("/note")]), ("successor", &[ParamFrom::Body("/successor")])],
        optional: &["note", "successor"],
        ..row(ask("agent.retire-and-keep", Floor::Admin), code(403, "person_only"), crate::agent_retirement_routes::SET, POST)
    },
    Row {
        params: &[("agent", &[ParamFrom::Body("/q")])],
        ..row(ask("agent.unretire", Floor::Admin), code(403, "person_only"), crate::agent_retirement_routes::CLEAR, POST)
    },
    row(ask("workspace.remove", Floor::Admin), code(403, "owner_only"), "/cli/workspace/remove", POST),
    row(ask("wiki.location-approve", Floor::Owner), code(403, "owner_only"), "/cli/wiki/location/approve", POST),
    Row { when: &[("enable", "1")], ..row(ask("remote.instruct", Floor::Admin), code(403, "owner_only"), "/cli/remote-instruct", POST) },
    Row {
        body_eq: REMOTE_INSTRUCT_ON,
        own_ws: Some("/workspace"),
        ..row(ask("remote.instruct", Floor::Admin), code(403, "forbidden"), "/cli/agent-access/set", POST)
    },
    // "Build and run Apps" by its own door (the owner raises it).
    Row { body_eq: &[("/enable", "true")], ..row(ask("apps.build", Floor::Owner), code(403, "owner_only"), "/cli/agents-manage-skin", POST) },
    // Team links (hire_routes refuses every passport with `owner_only`):
    // linking a team to the agent's own workspace, or removing one of its
    // links.
    Row {
        own_ws: Some("/workspace"),
        params: &[("team", &[ParamFrom::Body("/team")])],
        ..row(ask("team.link", Floor::Admin), code(403, "owner_only"), "/cli/agent-teams/link", POST)
    },
    Row {
        params: &[("link", &[ParamFrom::Body("/link")])],
        ..row(ask("team.unlink", Floor::Admin), code(403, "owner_only"), "/cli/agent-teams/unlink", POST)
    },
    // 0.47.1: a Home group placement the agent's hire doesn't cover; the
    // refusal names the workspace, the group and whose Home it is. One
    // with no workspace (a dry run with the switch off) teaches nothing.
    Row {
        needs: Some("/error/person"),
        params: &[
            ("target", &[ParamFrom::Response("/error/target")]),
            ("group", &[ParamFrom::Response("/error/group")]),
            ("person", &[ParamFrom::Response("/error/person")]),
        ],
        ..row(ask("home-groups.add", Floor::GardenOwner), code(403, "home_group_needs_person"), "/cli/agents/home-groups/add", POST)
    },
    // D1 (0.46.17): an agent's plain commit starts a person's agent preset.
    Row {
        params: &[("message", &[ParamFrom::Query("message")])],
        ..row(ask("git.commit", Floor::Admin), code(403, "commit_needs_person"), "/cli/commit", POST)
    },
    // `k2 sessions open` (prd-workspace-sessions-cli-v1 WS-X4): the same
    // switch as sidecar new. Its main-only refusal (`main_only`) can't be
    // requested.
    row(ask("agents.manage", Floor::Admin), code(403, "gated"), "/cli/sessions/open", POST),
    // 0.46.12: an agent's own `k2 agent hire` while "Let this agent hire
    // agents" is off. Its sidecar-only refusal (`main_only`) can't be
    // requested.
    row(ask("agents.hire", Floor::Admin), code(403, "hire_off"), "/cli/agents/hire", POST),
    // 0.46.13: `k2 approve request` while approve.request is off.
    row(ask("approve.request", Floor::Admin), code(403, "approve_request_off"), "/cli/approve/request", POST),
    // ── Postal (0.46.16, prd-postal-in-k2-v1 §5.5) ─────────────────────
    // Off: every Postal route refuses an agent with `postal_off`; the
    // server's owner turns it on.
    row(ask("postal.enable", Floor::Owner), code(403, "postal_off"), "/cli/postal/", ANY),
    // The route put the card up in the same answer (`asked: true`, exit 2):
    // the line asks for that same card (`already_pending`).
    row(ask("postal.enable", Floor::Owner), POSTAL_ASKED, "/cli/postal/enable", POST),
    Row {
        params: &[("address", &[ParamFrom::Body("/address")])],
        ..row(ask("postal.claim", Floor::Admin), POSTAL_ASKED, "/cli/postal/claim", POST)
    },
    Row {
        params: &[("to", &[ParamFrom::Body("/to")]), ("note", &[ParamFrom::Body("/why")])],
        ..row(ask("postal.invite", Floor::Admin), POSTAL_ASKED, "/cli/postal/invite", POST)
    },
    Row {
        params: &[("id", &[ParamFrom::Body("/id")])],
        ..row(ask("postal.pair.accept", Floor::Admin), POSTAL_ASKED, "/cli/postal/decide", POST)
    },
    row(ask("postal.link-p5", Floor::Owner), POSTAL_ASKED, "/cli/postal/link-p5", POST),
    // Another workspace's Postal address and friends: a person's.
    row(Target::Cannot { r#where: POSTAL_OTHER_WHERE }, code(403, "postal_own_workspace_only"), "/cli/postal/", ANY),
    // 0.47.0: an agent manages its own workspace's resources; another
    // workspace's are a person's (no card).
    // `k2 workspace resources add|remove|list --workspace <another>` by an
    // agent (0.47.0): its own workspace's are its own; another's is a
    // one-time Admin card. The refusal names the workspace and the file.
    Row { params: RESOURCES_FILE_PARAMS, ..row(ask("resources.add-other", Floor::Admin), code(403, "own_workspace_only"), "/cli/workspace/resources/add", POST) },
    Row { params: RESOURCES_FILE_PARAMS, ..row(ask("resources.remove-other", Floor::Admin), code(403, "own_workspace_only"), "/cli/workspace/resources/remove", POST) },
    Row { params: RESOURCES_LIST_PARAMS, ..row(ask("resources.list-other", Floor::Admin), code(403, "own_workspace_only"), "/cli/workspace/resources", GET) },
    row(ask("projects.manage", Floor::Admin), code(403, "agent_permission_off"), "/cli/", ANY),
    // `k2 agent harness` / `k2 workspace swap-canonical` on the agent's own
    // workspace (0.46.6): the refusal carries the normalized harness.
    Row {
        params: &[("harness", &[ParamFrom::Response("/error/harness"), ParamFrom::Body("/harness")])],
        ..row(ask("agent.harness-switch", Floor::Admin), code(403, "harness_needs_person"), "/cli/agent/harness", POST)
    },
    Row {
        params: &[("harness", &[ParamFrom::Response("/error/harness"), ParamFrom::Body("/provider")])],
        ..row(ask("agent.harness-switch", Floor::Admin), code(403, "harness_needs_person"), "/cli/workspace/swap-canonical", POST)
    },
    // `k2 agent refresh`, and swap-canonical on the same harness (0.46.8):
    // the refusal carries the kept note's hash; no note, no value.
    Row {
        params: CHAT_REFRESH_PARAMS,
        optional: &["notes", "mode"],
        ..row(ask("chat.refresh", Floor::Admin), code(403, "chat_refresh_needs_person"), "/cli/agent/refresh", POST)
    },
    Row {
        params: CHAT_REFRESH_PARAMS,
        optional: &["notes", "mode"],
        ..row(ask("chat.refresh", Floor::Admin), code(403, "chat_refresh_needs_person"), "/cli/workspace/swap-canonical", POST)
    },
    // `k2 agent refresh <another workspace>` by an agent that manages it,
    // with its admin cards on (card tiers S5): the refusal names the
    // workspace and the kept note's hash. Everyone else's `other_workspace`
    // there has no row: it can't be requested.
    Row {
        params: CHAT_REFRESH_OTHER_PARAMS,
        optional: &["notes", "mode"],
        ..row(ask("chat.refresh-other", Floor::Admin), code(403, "chat_refresh_other_needs_person"), "/cli/agent/refresh", POST)
    },
    // `k2 heartbeat disable|enable <n> --workspace <another>` (0.46.6): the
    // refusal names the workspace and the heartbeat; `enabled=` (the CLI
    // sends true|false) picks pause or resume.
    Row {
        when: &[("enabled", "false")],
        params: HEARTBEAT_OTHER_PARAMS,
        ..row(ask("heartbeat.pause-other", Floor::Admin), code(403, "other_workspace"), "/cli/heartbeat/enable", POST)
    },
    Row {
        when: &[("enabled", "true")],
        params: HEARTBEAT_OTHER_PARAMS,
        ..row(ask("heartbeat.resume-other", Floor::Admin), code(403, "other_workspace"), "/cli/heartbeat/enable", POST)
    },
    // ── mobile devices (0.46.6) ────────────────────────────────────────
    row(ask("sim.use", Floor::Admin), code(403, "sim_switch_off"), "/cli/sim/", ANY),
    // ── Apps ───────────────────────────────────────────────────────────
    row(ask("apps.build", Floor::Owner), code(403, "apps_manage_off"), "/cli/", ANY),
    // App users (0225): the skin-manage door's refusal on a user route.
    row(ask("apps.manage-users", Floor::Owner), code(403, "app_users_off"), "/cli/", ANY),
    // 0.46.6: an agent's own `k2 app user reset` (the owner's route) or a
    // `k2 app user password` it may not do (a box login, a guest outside
    // its workspace): ask the owner to reset it on a card. `to` in the
    // body is the email mode. Never reads the body's password.
    Row {
        body_has: Some(("/to", true)),
        fixed: &[("mode", "email")],
        params: PASSWORD_RESET_LINK_PARAMS,
        optional: &["app"],
        ..row(ask("apps.user-password-reset", PASSWORD_RESET_FLOOR), code(403, "owner_only"), "/cli/skin/users/reset-link", POST)
    },
    Row {
        body_has: Some(("/to", false)),
        fixed: &[("mode", "link")],
        params: PASSWORD_RESET_LINK_PARAMS,
        optional: &["app"],
        ..row(ask("apps.user-password-reset", PASSWORD_RESET_FLOOR), code(403, "owner_only"), "/cli/skin/users/reset-link", POST)
    },
    Row {
        fixed: &[("mode", "password")],
        params: PASSWORD_RESET_SET_PARAMS,
        ..row(ask("apps.user-password-reset", PASSWORD_RESET_FLOOR), code(403, "owner_only"), "/cli/skin/users/password", POST)
    },
    // `k2 app grant add|rm … --kind app` by an App's own agent: the owner's
    // route (`owner_only`). Only kind=app with a principal; any other grant
    // stays "It can't be requested". A removal by grant id can't name the
    // person or the App: the agent fills them in from `k2 app grant list`.
    Row {
        body_eq: &[("/kind", "app"), ("/subjectKind", "principal")],
        fixed: &[("op", "add")],
        params: LOGIN_GRANT_PARAMS,
        optional: &["role"],
        ..row(ask("app.login-grant", LOGIN_GRANT_FLOOR), code(403, "owner_only"), "/cli/skin/grants", POST)
    },
    Row {
        body_has: Some(("/id", true)),
        fixed: &[("op", "remove")],
        params: &[("user", &[]), ("app", &[])],
        ..row(ask("app.login-grant", LOGIN_GRANT_FLOOR), code(403, "owner_only"), "/cli/skin/grants/delete", POST)
    },
    Row {
        body_eq: &[("/kind", "app"), ("/subjectKind", "principal")],
        fixed: &[("op", "remove")],
        params: &[("user", &[ParamFrom::Body("/subjectId")]), ("app", &[ParamFrom::Body("/targetId")])],
        ..row(ask("app.login-grant", LOGIN_GRANT_FLOOR), code(403, "owner_only"), "/cli/skin/grants/delete", POST)
    },
    // `k2 app grant <app> --kind chat-key` by an agent, turning the key on
    // or widening it: the route's `owner_only`. With cards on it names the
    // App and what was asked (`caps` comma-joined); without `app` (another
    // workspace's App, cards off) it isn't this card's wall.
    Row {
        needs: Some("/error/app"),
        params: &[
            ("app", &[ParamFrom::Response("/error/app")]),
            ("level", &[ParamFrom::Response("/error/level")]),
            ("caps", &[ParamFrom::Response("/error/caps")]),
            ("uploads", &[ParamFrom::Response("/error/uploads")]),
        ],
        optional: &["level", "caps", "uploads"],
        ..row(ask("apps.chat-key", Floor::Admin), code(403, "owner_only"), "/cli/app/chat-key", POST)
    },
    // 0.46.11 (Sew 0.9.0): `k2 app recording <app> set --required on` /
    // `--server-read on` by the App's own agent: the refusal names the App
    // and what it asked for; without `app` (another workspace's App, cards
    // off) it isn't this card's wall.
    Row {
        needs: Some("/error/app"),
        params: &[
            ("app", &[ParamFrom::Response("/error/app")]),
            ("required", &[ParamFrom::Response("/error/required")]),
            ("server-read", &[ParamFrom::Response("/error/serverRead")]),
        ],
        optional: &["required", "server-read"],
        ..row(ask("apps.recording", Floor::Owner), code(403, "owner_only"), "/cli/app/recording/set", POST)
    },
    // 0.46.8: an agent's own `k2 app grant add --kind chat --subject-kind
    // workspace --subject <its own workspace>` (the owner's route). Another
    // workspace's chat grant isn't this card's: it can't be requested.
    Row {
        body_eq: &[("/kind", "chat"), ("/subjectKind", "workspace")],
        own_ws: Some("/subjectId"),
        params: &[("scope", &[ParamFrom::Body("/scope")])],
        optional: &["scope"],
        ..row(ask("chat.account", CHAT_ACCOUNT_FLOOR), code(403, "owner_only"), "/cli/skin/grants", POST)
    },
    // Every App hold (switch 2 off, a core not ticked, new caps, a --cmd
    // service…) already made a held request: asking attaches a card to that
    // same id (§3.2, the agent sheet's HELD rule).
    Row {
        params: &[("request", &[ParamFrom::Response("/request/id")])],
        ..row(
            ask("apps.approve", Floor::Admin),
            WallMatch::Held { status: 202, field: "status", value: "held" },
            "/cli/app/",
            ANY,
        )
    },
    // An agent's held `k2 publish run` (a `publish_run` App request, 0.46.6
    // client papercut 12: it printed no Ask-with line).
    Row {
        params: &[("request", &[ParamFrom::Response("/request/id")])],
        ..row(
            ask("apps.approve", Floor::Admin),
            WallMatch::Held { status: 202, field: "status", value: "held" },
            "/cli/publish/run",
            POST,
        )
    },
    Row {
        params: &[("request", &[ParamFrom::Body("/request"), ParamFrom::Body("/id"), ParamFrom::Query("id")])],
        ..row(ask("apps.approve", Floor::Admin), code(403, "owner_only"), "/cli/app/approve", POST)
    },
    // ── Sew, vault ─────────────────────────────────────────────────────
    // A box-move step an agent ran is held for the owner (`mv_…`,
    // prd-box-move-carry-v1 Q3).
    Row {
        params: &[("request", &[ParamFrom::Response("/request/id")])],
        ..row(
            ask("vault.move-approve", Floor::Owner),
            WallMatch::Held { status: 202, field: "status", value: "held" },
            "/cli/migrate/secrets/",
            POST,
        )
    },
    row(ask("chat.manage", Floor::Admin), code(403, "chat_manage_off"), "/cli/", ANY),
    // 0.46.8 (the broad switch first). A `k2 chat` read
    // with no chat account: "Manage chat and voice" while it's off
    // (`details.chatManage`; `k2 chat space create` already stops at
    // `chat_manage_off`). With the switch on and the account still not
    // there: `chat.account`, for that read (`details.chatAccount`) and for
    // create (`chat_account_needed`, refused before any Sew call). Plain
    // `not_granted`, no Space access, is a person's: it can't be requested.
    Row {
        needs: Some("/error/details/chatManage"),
        ..row(ask("chat.manage", Floor::Admin), code(403, "not_granted"), "/cli/sew/chat/", ANY)
    },
    Row {
        fixed: &[("scope", "coworker")],
        ..row(ask("chat.account", CHAT_ACCOUNT_FLOOR), code(403, "chat_account_needed"), "/cli/sew/chat/manage/space/create", POST)
    },
    Row {
        needs: Some("/error/details/chatAccount"),
        fixed: &[("scope", "coworker")],
        ..row(ask("chat.account", CHAT_ACCOUNT_FLOOR), code(403, "not_granted"), "/cli/sew/chat/", ANY)
    },
    row(ask("vault.manage", Floor::Admin), code(403, "vault_manage_required"), "/cli/", ANY),
    // `k2 vault delivery NAME file|env` on a secret the agent may not widen
    // (2026-10-28): the refusal names the secret and the delivery.
    Row {
        needs: Some("/error/delivery"),
        params: &[("secret", &[ParamFrom::Response("/error/secret")]), ("delivery", &[ParamFrom::Response("/error/delivery")])],
        ..row(ask("vault.delivery", Floor::Admin), code(403, "vault_owner_confirm_required"), "/cli/vault/policy", POST)
    },
    // `k2 publish secret add` / `k2 vault grant --to service:` on a secret
    // the agent may not widen: the refusal names the secret, the service and
    // the delivery only when a card can do it (its own workspace's secret,
    // file or env); any other shape of this refusal isn't requestable.
    Row {
        needs: Some("/error/service"),
        params: &[
            ("secret", &[ParamFrom::Response("/error/secret")]),
            ("service", &[ParamFrom::Response("/error/service")]),
            ("as", &[ParamFrom::Response("/error/as")]),
            ("env_name", &[ParamFrom::Response("/error/envName")]),
            ("file_name", &[ParamFrom::Response("/error/fileName")]),
        ],
        optional: &["env_name", "file_name"],
        ..row(ask("vault.share-service", Floor::Admin), code(403, "vault_owner_confirm_required"), "/cli/vault/grant", POST)
    },
    // `k2 vault fetch|file|env-file --scope server|ws:<name>` on a secret the
    // agent can't see: the same refusal whether or not the name exists
    // (`vault_use_routes::out_of_reach`). `for=` starts at the shortest.
    Row {
        params: &[
            ("secret", &[ParamFrom::Response("/error/secret")]),
            ("from", &[ParamFrom::Response("/error/from")]),
            ("as", &[ParamFrom::Response("/error/as")]),
        ],
        fixed: &[("for", "1h")],
        ..row(ask("vault.use", Floor::Admin), code(403, crate::vault_use_routes::OUT_OF_REACH), "/cli/vault/", POST)
    },
    // `k2 vault send NAME --to agent::host` of a secret a person gave (R3,
    // 0.46.11): the refusal names the secret, the target and the note.
    Row {
        params: &[
            ("secret", &[ParamFrom::Response("/error/secret")]),
            ("to", &[ParamFrom::Response("/error/to")]),
            ("note", &[ParamFrom::Response("/error/note")]),
        ],
        optional: &["note"],
        ..row(ask("vault.send", Floor::Admin), code(403, "held"), "/cli/vault/send", POST)
    },
    // An agent's `k2 vault grant NAME --scope server --to ws:<itself>` of a
    // secret it can't see (0.46.11): one answer whether or not it exists.
    Row {
        params: &[("secret", &[ParamFrom::Response("/error/secret")]), ("as", &[ParamFrom::Response("/error/as")])],
        optional: &["as"],
        ..row(ask("vault.grant-server", Floor::Admin), code(403, crate::vault_routes::GRANT_OUT_OF_REACH), "/cli/vault/grant", POST)
    },
    // 0.46.20: `k2 compute run --secret NAME` on a node no grant covers: the one missing, its
    // node and a non-default env name; several: all on one card (on equal prefixes the last row wins).
    Row {
        params: &[
            ("secret", &[ParamFrom::Response("/error/secret")]),
            ("node", &[ParamFrom::Response("/error/node")]),
            ("envName", &[ParamFrom::Response("/error/envName")]),
        ],
        optional: &["envName"],
        needs: Some("/error/node"),
        ..row(ask("vault.grant-compute", Floor::Owner), code(403, super::actions::vault_grant_compute::WALL_CODE), "/cli/compute/", ANY)
    },
    Row { params: &[("shares", &[ParamFrom::Response("/error/shares")])], needs: Some("/error/shares"), ..row(ask("vault.grant-compute", Floor::Owner), code(403, super::actions::vault_grant_compute::WALL_CODE), "/cli/compute/", ANY) },
    // ── Gardens and sources ────────────────────────────────────────────
    row(ask("gardens.manage", Floor::Admin), code(403, "person_only"), "/cli/sources/", ANY),
    row(ask("gardens.manage", Floor::Admin), code(403, "person_only"), "/cli/zen/", ANY),
    // prd-garden-board-needs-v1 GH6 (R2): an agent's whole-space restore is
    // the person's own (`k2 zen data restore`, Settings → Local Data); the
    // switch wouldn't lift it, so nothing to ask for.
    row(Target::Cannot { r#where: WHERE_AT_MACHINE }, code(403, "person_only"), "/cli/zen/data/restore", POST),
    // The approve body is `{name, specHash}`: the card is bound to the spec
    // the agent saw (`spec=`, lane E2).
    Row {
        params: &[("source", &[ParamFrom::Body("/name")]), ("spec", &[ParamFrom::Body("/specHash")])],
        ..row(ask("sources.approve", Floor::Admin), code(403, "person_only"), "/cli/sources/approve", POST)
    },
    // A batch (`{items: [{name, specHash}…]}`) is one ask with comma lists;
    // the agent fills them in from `k2 sources pending`.
    Row {
        params: &[("source", &[]), ("spec", &[])],
        ..row(ask("sources.approve", Floor::Admin), code(403, "person_only"), "/cli/sources/batch-approve", POST)
    },
    Row {
        params: &[("proposal", &[ParamFrom::Body("/id"), ParamFrom::Body("/proposal"), ParamFrom::Query("id")])],
        ..row(
            ask("garden.proposal.approve", Floor::GardenOwner),
            code(403, "person_only"),
            "/cli/zen/proposals/approve",
            POST,
        )
    },
    // Garden access (prd-garden-access-v1 G11, G12, G16): an unlisted agent
    // on a Garden or widget write names the Garden (`garden`; null for the
    // computer-wide look, which any Garden's list opens). Deleting is the
    // person's: a passport's `garden/delete` is `garden_delete_person`, not
    // `person_only` (which teaches gardens.manage under /cli/zen/).
    Row {
        params: &[(
            "garden",
            &[ParamFrom::Response("/garden"), ParamFrom::Response("/error/garden"), ParamFrom::Body("/garden"), ParamFrom::Query("garden")],
        )],
        ..row(ask("garden.access", Floor::GardenOwner), code(403, "garden_access_needed"), "/cli/zen/", ANY)
    },
    Row {
        params: &[("garden", &[ParamFrom::Body("/garden"), ParamFrom::Response("/garden"), ParamFrom::Query("garden")])],
        ..row(ask("garden.delete", Floor::GardenOwner), code(403, "garden_delete_person"), "/cli/zen/garden/delete", POST)
    },
    // 0.46.5 S0: an agent's sign that can't cover a placed widget's version
    // (it isn't on a placing Garden's list) names the widget and the exact
    // version; K2 presents the zen.sign card in the same answer.
    Row {
        params: &[
            ("widget", &[ParamFrom::Response("/widget"), ParamFrom::Body("/widget")]),
            ("version", &[ParamFrom::Response("/version")]),
        ],
        ..row(ask("zen.sign", Floor::GardenOwner), code(403, "sign_needs_person"), "/cli/zen/widget/sign", POST)
    },
    // ── DNS, domains ───────────────────────────────────────────────────
    row(ask("dns.manage", Floor::Admin), code(403, "dns_manage_disabled"), "/cli/", ANY),
    // An apex attach/remove is owner/admin only for every agent, switch or
    // not (`dispatcher.rs` passport arm): not requestable.
    row(Target::Cannot { r#where: IN_SETTINGS }, code(403, "owner_only"), "/cli/domains", ANY),
    // ── the box's firewall (0.46.6) ────────────────────────────────────
    // Who can reach the box is box-level (`NeverReason::BoxLevel`): no
    // agent opens, narrows or passes through anything, so not requestable.
    row(Target::Cannot { r#where: FIREWALL_WHERE }, code(403, "owner_only"), "/cli/firewall/", POST),
    row(Target::Cannot { r#where: FIREWALL_WHERE }, code(403, "owner_only"), "/cli/front/passthrough", POST),
    // `k2 front status|enable|disable`: the same people, reads included.
    row(Target::Cannot { r#where: FRONT_WHERE }, code(403, "owner_only"), "/cli/front/", ANY),
    // ── remote desktop (0.46.11) ───────────────────────────────────────
    // People only, reads included: never requestable.
    row(Target::Cannot { r#where: DESKTOP_WHERE }, code(403, "desktop_people_only"), "/cli/desktop/", ANY),
    // `k2 desktop env` (0.46.12, LD-19): the agent's own switch is
    // requestable; the rest isn't (LD-29, LD-33, the Owner's switch).
    row(ask("desktop.use", Floor::Admin), code(403, "desktop_switch_off"), "/cli/desktop/env", POST),
    row(Target::Cannot { r#where: DESKTOP_OWN_WHERE }, code(403, "not_your_desktop"), "/cli/desktop/env", POST),
    row(Target::Cannot { r#where: DESKTOP_IN_USE_WHERE }, code(403, "desktop_in_use"), "/cli/desktop/env", POST),
    row(Target::Cannot { r#where: DESKTOP_OFF_WHERE }, code(403, "desktop_off"), "/cli/desktop/env", POST),
    row(Target::Cannot { r#where: DESKTOP_ENV_WHERE }, code(403, "desktop_env_agents_only"), "/cli/desktop/env", POST),
    // ── the Org Chart (0.46.11) ─────────────────────────────────────────
    // An agent without "Manage the org chart" on a manage verb.
    row(ask("organization.manage", Floor::Owner), code(403, "org_manage_off"), "/cli/organization/", ANY),
    // ── call transcripts (0.46.11) ──────────────────────────────────────
    // An agent without "Read call transcripts" on a recordings read.
    row(ask("voice.transcripts-read", Floor::Owner), code(403, "transcripts_read_off"), "/cli/voice/", ANY),
    // ── connections ────────────────────────────────────────────────────
    row(ask("connections.create", Floor::Admin), code(403, "agents_create_connections_disabled"), "/cli/", ANY),
    Row {
        when: &[("action", "add")],
        params: &[("to", &[ParamFrom::Query("target"), ParamFrom::Query("to"), ParamFrom::Body("/target")])],
        ..row(
            ask("connections.add", Floor::Admin),
            code(403, "agents_create_connections_disabled"),
            "/cli/connections",
            ANY,
        )
    },
    Row {
        params: &[(
            "to",
            &[
                ParamFrom::Query("workspace"),
                ParamFrom::Query("to"),
                ParamFrom::Query("target"),
                ParamFrom::Body("/workspace"),
                ParamFrom::Body("/to"),
            ],
        )],
        ..row(ask("connections.add", Floor::Admin), code(403, "not_connected"), "/cli/", ANY)
    },
    // ── live docs (MI25) ───────────────────────────────────────────────
    // Connected but not shared: the refusal names the workspace and the
    // workspace-relative path it checked.
    Row {
        params: &[
            ("from", &[ParamFrom::Response("/error/workspace")]),
            ("path", &[ParamFrom::Response("/error/path")]),
        ],
        ..row(ask("docs.share", Floor::Admin), code(403, "doc_not_shared"), "/cli/docs/", ANY)
    },
    // 0.47.2: a doc opened in another person's app (`k5 doc open --for`);
    // the refusal names the person and the workspace-relative path.
    Row {
        params: &[
            ("person", &[ParamFrom::Response("/error/person")]),
            ("path", &[ParamFrom::Response("/error/path")]),
        ],
        ..row(ask("docs.open-for", Floor::Admin), code(403, "doc_open_for_other_person"), "/cli/docs/open-for", POST)
    },
    // 0.47.2: a file whose multiplayer core is off (any docs verb, and
    // `doc new` / `doc view` when the type's hooks belong to a core that is off).
    Row {
        params: &[("core", &[ParamFrom::Response("/error/core")])],
        ..row(ask("docs.core-on", Floor::Admin), code(403, "core_off"), "/cli/docs/", ANY)
    },
    // A board file in another workspace: the same share, the same refusal.
    Row {
        params: &[
            ("from", &[ParamFrom::Response("/error/workspace")]),
            ("path", &[ParamFrom::Response("/error/path")]),
        ],
        ..row(ask("docs.share", Floor::Admin), code(403, "doc_not_shared"), "/cli/board/file/", ANY)
    },
    // ── mail ───────────────────────────────────────────────────────────
    // The mail-manage surfaces' refusal names the workspace it checked; the
    // owner-level mutations (server install/uninstall, domain remove) don't.
    Row {
        needs: Some("/error/workspace"),
        ..row(ask("mail.manage", Floor::Admin), code(403, "owner_only"), "/cli/mail/", ANY)
    },
    Row {
        needs: Some("/error/workspace"),
        ..row(ask("mail.manage", Floor::Admin), code(403, "owner_only"), "/cli/hostmail/", ANY)
    },
    Row {
        fixed: &[("mode", "approval")],
        ..row(ask("mail.send-mode", Floor::Admin), code(403, "gated"), "/cli/mail/", ANY)
    },
    // 0.46.17: `k2 llm tokens refresh` by an agent (people only): a person
    // rechecks the token it named, or every token.
    Row {
        params: &[("token", &[ParamFrom::Body("/id")])],
        optional: &["token"],
        ..row(ask("llm.tokens-refresh", Floor::Admin), code(403, "owner_only"), "/cli/llm/accounts/refresh", POST)
    },
    // 0.46.8: `k2 mail sending <ws> off` by an agent (no "manage hosted
    // mail", or its own workspace with it): any workspace on the server,
    // its own too. Turning off only tightens; a person allows it.
    Row {
        body_eq: &[("/agentSend", "off")],
        params: &[("target", &[ParamFrom::Body("/workspace")])],
        ..row(ask("mail.stop-sending", Floor::Admin), code(403, "owner_only"), "/cli/mail/config/set", POST)
    },
    // 0.47.1: `k2 hostmail spam filter <mode>` by an agent (the route is
    // owner/admin on both methods, never the manage-hosted-mail toggle).
    Row {
        params: &[("mode", &[ParamFrom::Body("/mode")])],
        ..row(ask("mail.spam-filter", Floor::Admin), code(403, "owner_only"), "/cli/mail/spam-filter", POST)
    },
    // Reading it stays with people: a card sets a mode, it shows none.
    row(Target::Cannot { r#where: SPAM_FILTER_WHERE }, code(403, "owner_only"), "/cli/mail/spam-filter", GET),
    // `k2 mail sending <its own workspace> approval|on`: the agent's own
    // "Let this agent send email" switch. Another workspace's stays as it
    // was (the mail.manage row, or "It can't be requested").
    Row {
        body_eq: &[("/agentSend", "approval")],
        own_ws: Some("/workspace"),
        fixed: &[("mode", "approval")],
        ..row(ask("mail.send-mode", Floor::Admin), code(403, "owner_only"), "/cli/mail/config/set", POST)
    },
    Row {
        body_eq: &[("/agentSend", "on")],
        own_ws: Some("/workspace"),
        fixed: &[("mode", "on")],
        ..row(ask("mail.send-mode", Floor::Admin), code(403, "owner_only"), "/cli/mail/config/set", POST)
    },
    // 0.46.18: a workspace's address cap. `k2 hostmail config --workspace
    // <ws> --address-cap <n>|none` by an agent without "manage hosted mail"
    // (any workspace), or with it on its own workspace (the owner's cap),
    // alone: with agentSend or always-BCC in the same call it's theirs.
    Row {
        body_has: Some(("/addressCap", true)),
        body_lacks: &["/agentSend", "/alwaysBcc"],
        params: MAIL_ADDRESS_CAP_PARAMS,
        ..row(ask("mail.address-cap", Floor::Admin), code(403, "agent_send_path_only"), "/cli/mail/config/set", POST)
    },
    Row {
        body_has: Some(("/addressCap", true)),
        body_lacks: &["/agentSend", "/alwaysBcc"],
        own_ws: Some("/workspace"),
        params: MAIL_ADDRESS_CAP_PARAMS,
        ..row(ask("mail.address-cap", Floor::Admin), code(403, "owner_only"), "/cli/mail/config/set", POST)
    },
    // `k2 hostmail create` past the cap: the refusal names the workspace;
    // the agent fills in the cap it needs (the refusal never says one, so
    // the line reads `cap=<cap>`).
    Row {
        params: &[("target", &[ParamFrom::Response("/error/workspace")]), ("cap", &[ParamFrom::Body("/addressCap")])],
        ..row(ask("mail.address-cap", Floor::Admin), code(409, "cap_reached"), "/cli/mail/address/create", POST)
    },
    Row {
        params: &[("message", &[ParamFrom::Response("/id")])],
        ..row(
            ask("mail.approve", Floor::Admin),
            WallMatch::Held { status: 200, field: "status", value: "pending_approval" },
            "/cli/mail/",
            ANY,
        )
    },
    Row {
        params: &[("message", &[ParamFrom::Body("/id"), ParamFrom::Query("id")])],
        ..row(ask("mail.approve", Floor::Admin), code(403, "owner_only"), "/cli/mail/approvals/approve", POST)
    },
    row(Target::Cannot { r#where: FORWARD_CAP_WHERE }, code(403, "owner_only"), "/cli/mail/config/forward-new-per-day", POST),
    row(Target::Cannot { r#where: FORWARD_COPIES_DAY_WHERE }, code(403, "owner_only"), "/cli/mail/config/forward-copies-per-day", POST),
    row(Target::Cannot { r#where: FORWARD_COPIES_HOUR_WHERE }, code(403, "owner_only"), "/cli/mail/config/forward-copies-per-hour", POST),
    // ── database ───────────────────────────────────────────────────────
    Row { fixed: &[("level", "write")], ..row(ask("db.agent-access", Floor::Admin), code(403, "forbidden"), "/cli/db/", ANY) },
    // A role step with the switch off (`k2 db role`).
    Row { fixed: &[("level", "write")], ..row(ask("db.agent-access", Floor::Admin), code(403, "db_switch_off"), "/cli/db/role", POST) },
];

/// Machine-only refusal codes (PRD §5.5): a plain-text hint, no card.
/// `{node}` is the refused request's node, else "that machine".
pub(crate) const MACHINE_HINTS: &[(&str, &str)] = &[(
    "remote_admin_off",
    "At {node}, run: sudo k2-node admin level policy   (switch back after: sudo k2-node admin level off)",
)];

/// A Postal route that put its card up in the same answer.
const POSTAL_ASKED: WallMatch = WallMatch::Held { status: 200, field: "asked", value: "true" };

/// Another workspace's Postal: a person's, in that workspace's tab.
const POSTAL_OTHER_WHERE: &str = "a person does this, in that workspace's Postal tab (Settings → Workspaces → <name> → Postal)";

/// Another workspace's pinned resources: a person's, in its Files drawer.
/// `resources.add-other` / `-remove-other` / `-list-other`: the workspace
/// and file the refusal names, else what the request named.
const RESOURCES_FILE_PARAMS: &[(&str, &[ParamFrom])] = &[
    ("target", &[ParamFrom::Response("/error/workspace"), ParamFrom::Query("workspace")]),
    ("path", &[ParamFrom::Response("/error/path"), ParamFrom::Query("path")]),
];
const RESOURCES_LIST_PARAMS: &[(&str, &[ParamFrom])] =
    &[("target", &[ParamFrom::Response("/error/workspace"), ParamFrom::Query("workspace")])];
/// Agent sudo (0.47.1): a fenced agent's root is the owner's fence switch.
pub(crate) const SUDO_FENCED_WHERE: &str = "the owner turns this agent's fence off (Settings → Workspaces → <name> → Agent); there is no card for root while it is fenced";
/// A cwd in a fenced agent's folder, or a command no card carries.
const SUDO_AGENT_WHERE: &str = "change the command or its folder (the message says how); no person's OK changes this";
/// The server login and "Agents can use sudo without a password".
const SPAM_FILTER_WHERE: &str = concat!(k2_core::cli_name!(), " hostmail spam filter (the owner or an Admin, in a terminal outside ", k2_core::product_name!(), ")");
const SERVER_LOGIN_WHERE: &str = "the server's owner does this, in Settings → General";

/// The `--why` placeholder in every Ask-with command.
pub(crate) const WHY_PLACEHOLDER: &str = "<what you need it for>";

/// Generic `where` for a passport refusal no row names.
pub(crate) const WHERE_DEFAULT: &str = concat!("a person does this, in Settings or from a terminal outside ", product_name!());

/// The refused request, as the wrapper sees it.
pub(crate) struct Refused<'a> {
    pub status: u16,
    pub method: &'a str,
    pub path: &'a str,
    /// Query + form params.
    pub params: &'a HashMap<String, String>,
    /// The request's JSON body, if it had one.
    pub body: Option<&'a Value>,
    /// The refusal (or held answer), parsed.
    pub response: &'a Value,
    /// The asking agent's workspace id (`own_ws` rows); empty = unknown,
    /// and no `own_ws` row matches.
    pub workspace_id: &'a str,
}

/// The status code of a `"403 Forbidden"` status line.
pub(crate) fn status_code(status: &str) -> u16 {
    status.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0)
}

/// The refusal's code: `error.code`, a flat `error` string, or `code`.
fn refusal_code(v: &Value) -> Option<&str> {
    match v.get("error") {
        Some(Value::Object(e)) => e.get("code").and_then(Value::as_str),
        Some(Value::String(s)) => Some(s.as_str()),
        _ => v.get("code").and_then(Value::as_str),
    }
}

fn method_ok(want: WallMethod, method: &str) -> bool {
    match want {
        WallMethod::Any => true,
        WallMethod::Get => method.eq_ignore_ascii_case("GET"),
        WallMethod::Post => method.eq_ignore_ascii_case("POST"),
    }
}

/// A flat `error` sentence with its code beside it (`{"code":
/// "label_owned_by_other_workspace","error":"label_owned_by_other_workspace:
/// 'shop' belongs to …"}`): that top-level `code` names the refusal too.
fn side_code(v: &Value) -> Option<&str> {
    match v.get("error") {
        Some(Value::String(_)) => v.get("code").and_then(Value::as_str),
        _ => None,
    }
}

/// Does a row for `prefix` cover `path`: the same route, or one below it?
/// Whole words only: `/cli/agent/retire` is not `/cli/agent/retirement/set`,
/// whose refusal once offered the other's card. A prefix that ends in `/`
/// covers everything under it.
pub(crate) fn covers(prefix: &str, path: &str) -> bool {
    path.strip_prefix(prefix).is_some_and(|rest| rest.is_empty() || rest.starts_with('/') || prefix.ends_with('/'))
}

fn row_matches(r: &Row, req: &Refused<'_>, code: Option<&str>) -> bool {
    let hit = match r.matches {
        WallMatch::Code { status, code: c } => req.status == status && (code == Some(c) || side_code(req.response) == Some(c)),
        WallMatch::Held { status, field, value } => {
            req.status == status
                && match req.response.get(field) {
                    Some(Value::String(s)) => s == value,
                    // `held: true` (a held compute node request, 0.46.9).
                    Some(Value::Bool(b)) => value == if *b { "true" } else { "false" },
                    _ => false,
                }
        }
    };
    hit && covers(r.prefix, req.path)
        && method_ok(r.method, req.method)
        && r.when.iter().all(|(k, v)| req.params.get(*k).map(String::as_str) == Some(*v))
        && r.needs.is_none_or(|p| req.response.pointer(p).is_some())
        && r.body_has.is_none_or(|(p, present)| body_value(req.body, p) == present)
        && body_eq_ok(r, req.body)
        && own_ws_ok(r, req.body, req.workspace_id)
        && r.body_lacks.iter().all(|p| !body_value(req.body, p))
}

/// An `own_ws` row: the body names the asking agent's own workspace.
fn own_ws_ok(r: &Row, body: Option<&Value>, workspace_id: &str) -> bool {
    let Some(pointer) = r.own_ws else { return true };
    let Some(token) = body.and_then(|b| b.pointer(pointer)).and_then(Value::as_str) else { return false };
    names_own_workspace(token, workspace_id)
}

/// `token` (a handle, name, path or id) resolves to `workspace_id`.
pub(crate) fn names_own_workspace(token: &str, workspace_id: &str) -> bool {
    let t = token.trim();
    if t.is_empty() || workspace_id.is_empty() {
        return false;
    }
    if t.eq_ignore_ascii_case(workspace_id) {
        return true;
    }
    let mine = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::Project::get(&conn, workspace_id).ok().map(|p| p.path)
    };
    match (mine, crate::workspace_msg::resolve_workspace(t)) {
        (Some(mine), Some(theirs)) => mine == theirs,
        _ => false,
    }
}

fn body_eq_ok(r: &Row, body: Option<&Value>) -> bool {
    r.body_eq.iter().all(|(p, want)| match body.and_then(|b| b.pointer(p)) {
        Some(Value::String(v)) => v.trim().eq_ignore_ascii_case(want),
        // A JSON boolean matches "true" / "false" (`value` on a switch).
        Some(Value::Bool(v)) => *want == if *v { "true" } else { "false" },
        _ => false,
    })
}

/// The request body has a non-empty value at `pointer`.
fn body_value(body: Option<&Value>, pointer: &str) -> bool {
    match body.and_then(|b| b.pointer(pointer)) {
        None | Some(Value::Null) => false,
        Some(Value::String(s)) => !s.trim().is_empty(),
        Some(_) => true,
    }
}

/// The row that names this refusal: the longest matching prefix.
pub(crate) fn find_row(req: &Refused<'_>) -> Option<&'static Row> {
    let code = refusal_code(req.response);
    ROWS.iter().filter(|r| row_matches(r, req, code)).max_by_key(|r| r.prefix.len())
}

fn value_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn param_value(from: &ParamFrom, req: &Refused<'_>) -> Option<String> {
    match from {
        ParamFrom::Query(k) => req.params.get(*k).filter(|s| !s.trim().is_empty()).cloned(),
        ParamFrom::Body(p) => req.body.and_then(|b| b.pointer(p)).and_then(value_string),
        ParamFrom::Response(p) => req.response.pointer(p).and_then(value_string),
        ParamFrom::BodySecs(p) => req.body.and_then(|b| b.pointer(p)).and_then(Value::as_i64).map(k2_core::permission::catalog::secs_word),
        ParamFrom::BodyOn(p) => flag_on(req.body.and_then(|b| b.pointer(p))),
        ParamFrom::ResponseOn(p) => flag_on(req.response.pointer(p)),
    }
}

/// A JSON `true` is taught as `on`; anything else (absent, `false`, a
/// string) as no value at all.
fn flag_on(v: Option<&Value>) -> Option<String> {
    (v == Some(&Value::Bool(true))).then(|| "on".to_string())
}

/// One `key=value` for the command line: shell-safe words as is, anything
/// else single-quoted (the CLI prints this verbatim for the agent to run).
pub(crate) fn shell_word(s: &str) -> String {
    let safe = !s.is_empty()
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'/' | b':' | b'@' | b',' | b'+'));
    if safe {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// The exact command an agent runs to ask (PRD §3.1), with this build's
/// command name.
pub(crate) fn ask_command(action: &str, params: &Map<String, Value>) -> String {
    // The command agents type now: `k5` while the owner's k5 switch is on
    // and its links run k5, else this build's own (`k2_core::agent_cli`).
    ask_command_named(k2_core::agent_cli::name(), action, params)
}

/// [`ask_command`] with the command's name as a value.
fn ask_command_named(cli: &str, action: &str, params: &Map<String, Value>) -> String {
    format!("{} {}", cli, ask_tail(action, params))
}

/// The Ask line after the command's name, quoted for a shell: the one
/// place it is built. A refusal's `permission` object sends it as `tail`,
/// so a CLI prints it after its own name.
pub(crate) fn ask_tail(action: &str, params: &Map<String, Value>) -> String {
    let mut tail = format!("permission request {action}");
    for (k, v) in params {
        let v = v.as_str().map(shell_word).unwrap_or_else(|| format!("<{k}>"));
        tail.push_str(&format!(" {k}={v}"));
    }
    tail.push_str(&format!(" --why \"{WHY_PLACEHOLDER}\""));
    tail
}

/// The `permission` object for this refusal, or `None` when it isn't a
/// refusal at all (a plain 2xx, a 400, a 404…). The caller has already
/// checked the gate and that the caller is a passport.
pub(crate) fn permission_for(req: &Refused<'_>) -> Option<Value> {
    if let Some(r) = find_row(req) {
        return Some(match r.target {
            Target::Ask { action, floor } => {
                let mut params = Map::new();
                for (k, v) in r.fixed {
                    params.insert((*k).to_string(), Value::String((*v).to_string()));
                }
                for (k, sources) in r.params {
                    let v = sources.iter().find_map(|f| param_value(f, req));
                    if v.is_none() && r.optional.contains(k) {
                        continue;
                    }
                    // An unknown value stays visible as `key=<key>` in the
                    // command; the params object carries null for it.
                    params.insert((*k).to_string(), v.map(Value::String).unwrap_or(Value::Null));
                }
                let tail = ask_tail(action, &params);
                to_value(PermissionRefusal::requestable(action, params, floor.label(), tail))
            }
            Target::Cannot { r#where } => to_value(PermissionRefusal::not_requestable(r#where)),
            Target::Rule { r#where } => to_value(PermissionRefusal::rule(r#where)),
        });
    }
    if !matches!(req.status, 401 | 403) {
        return None;
    }
    let code = refusal_code(req.response);
    if let Some((_, hint)) = MACHINE_HINTS.iter().find(|(c, _)| Some(*c) == code) {
        let node = req
            .params
            .get("node")
            .cloned()
            .or_else(|| req.body.and_then(|b| b.pointer("/node")).and_then(value_string))
            .or_else(|| req.response.pointer("/error/node").and_then(value_string))
            .unwrap_or_else(|| "that machine".to_string());
        let mut v = to_value(PermissionRefusal::not_requestable(WHERE_AT_MACHINE));
        if let Value::Object(m) = &mut v {
            m.insert("hint".to_string(), Value::String(hint.replace("{node}", &node)));
        }
        return Some(v);
    }
    // The map's own view of an unmapped refusal. The wire never sends it
    // since 0.47.1: [`permission_on_wire_said`] answers it with the generic card
    // or a never row's reason.
    Some(to_value(PermissionRefusal::not_requestable(WHERE_DEFAULT)))
}

/// A machine-only refusal code ([`MACHINE_HINTS`]).
fn machine_hint(req: &Refused<'_>) -> bool {
    let code = refusal_code(req.response);
    MACHINE_HINTS.iter().any(|(c, _)| Some(*c) == code)
}

/// What the wire sends (0.47.1: never "It can't be
/// requested." by default): a mapped wall or a machine hint as
/// [`permission_for`] teaches it (specific cards win); any other 401/403 is
/// `permission::generic`'s: a never row's reason, or the generic card.
/// `said`: the request as sent, for the generic card's rules.
pub(crate) fn permission_on_wire_said(req: &Refused<'_>, said: Option<&Said>) -> Option<Value> {
    if find_row(req).is_some() || !matches!(req.status, 401 | 403) || machine_hint(req) {
        return permission_for(req);
    }
    Some(super::generic::fallthrough_said(req, said))
}

#[cfg(test)]
pub(crate) fn permission_on_wire(req: &Refused<'_>) -> Option<Value> {
    permission_on_wire_said(req, None)
}

fn to_value(p: PermissionRefusal) -> Value {
    serde_json::to_value(p).expect("PermissionRefusal serializes")
}

/// Add `"permission": …` as the last top-level key of a JSON object body,
/// leaving every other byte as it was (pretty or compact). `None` when the
/// body isn't a JSON object or already has one.
pub(crate) fn add_permission(body: &str, permission: &Value) -> Option<String> {
    let trimmed = body.trim_end();
    if !trimmed.ends_with('}') {
        return None;
    }
    let close = trimmed.len() - 1;
    let head = &trimmed[..close];
    let inner_empty = head.trim_start().strip_prefix('{').is_some_and(|rest| rest.trim().is_empty());
    let tail = &body[close..];
    let sep = if inner_empty { "" } else { "," };
    Some(format!("{head}{sep}\"permission\":{permission}{tail}"))
}

/// A status some row answers on besides 401/403: a hold's 2xx, or a
/// refusal with its own status (`ci_preview_off` is a 409, 0.46.17). With
/// `path`, only rows whose prefix it starts with count.
fn walled_status(code: u16, path: Option<&str>) -> bool {
    ROWS.iter().any(|r| {
        let s = match r.matches {
            WallMatch::Code { status, .. } | WallMatch::Held { status, .. } => status,
        };
        s == code && path.is_none_or(|p| covers(r.prefix, p))
    })
}

/// The whole wrapper for one answer: `None` = send `body` unchanged.
/// `said`: the request as sent.
#[allow(clippy::too_many_arguments)]
fn teach_said(
    status: &str,
    method: &str,
    path: &str,
    params: &HashMap<String, String>,
    req_body: Option<&Value>,
    said: Option<&Said>,
    workspace_id: &str,
    body: &str,
) -> Option<String> {
    let code = status_code(status);
    let candidate = matches!(code, 401 | 403) || walled_status(code, Some(path));
    if !candidate || !body.trim_start().starts_with('{') {
        return None;
    }
    // Admin cards off: today's answer, except (card tiers on) where the
    // generic card would have been: that one asks to turn them on (0.47.1).
    let admin_on = k2_core::permission::gate::enabled_for(workspace_id);
    if !admin_on && !k2_core::permission::gate::tiers_on() {
        return None;
    }
    let response: Value = serde_json::from_str(body).ok()?;
    if !response.is_object() || response.get("permission").is_some() {
        return None;
    }
    // A held App answer whose card K2 already raised (0.46.4,
    // `apps::approvals::held_note`): nothing to ask; the answer names it.
    if response.pointer("/card/raised").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    // `outside_app_rooms` (0.46.8) already names its next step, the App's
    // guests-rooms grant, which raises its own card: no "It can't be
    // requested." under it.
    if response.pointer("/error/code").and_then(Value::as_str) == Some("outside_app_rooms") {
        return None;
    }
    let req = Refused { status: code, method, path, params, body: req_body, response: &response, workspace_id };
    if !admin_on {
        let p = super::generic::admin_off(&req, said, machine_hint(&req), find_row(&req).is_some())?;
        return add_permission(body, &p);
    }
    let p = permission_on_wire_said(&req, said)?;
    add_permission(body, &p)
}

#[cfg(test)]
pub(crate) fn teach(
    status: &str,
    method: &str,
    path: &str,
    params: &HashMap<String, String>,
    req_body: Option<&Value>,
    workspace_id: &str,
    body: &str,
) -> Option<String> {
    teach_said(status, method, path, params, req_body, None, workspace_id, body)
}

/// TCP: the refusal wrapper inside `routes::http::send_response*`. Reads
/// the request the dispatcher noted in `routes::pass_gate`; a no-op unless
/// the gate is on **and** the caller is a valid agent passport.
pub(crate) fn teach_tcp<'a>(status: &str, body: &'a str) -> Cow<'a, str> {
    if !k2_core::permission::gate::server_on() {
        return Cow::Borrowed(body);
    }
    let code = status_code(status);
    if code < 200 || (code >= 300 && !matches!(code, 401 | 403) && !walled_status(code, None)) {
        return Cow::Borrowed(body);
    }
    let taught = crate::routes::pass_gate::with_request(|r| {
        let token = crate::routes::http::extract_token(&r.query).filter(|t| !t.is_empty())?;
        let v = crate::session_token::validate_hook(token)?;
        // Query wins over the form body, as in `read_request_params`.
        let mut params = r.form.clone();
        params.extend(crate::routes::http::parse_params(&r.path, &r.query));
        let mut said = Said::read(&r.query, b"");
        said.pairs.extend(r.said.pairs.iter().cloned());
        said.repeats.clone_from(&r.said.repeats);
        said.unread = r.method.eq_ignore_ascii_case("POST") && !r.body_read;
        teach_said(status, &r.method, &r.path, &params, r.body.as_ref(), Some(&said), &v.principal.workspace_uuid, body)
    })
    .flatten();
    match taught {
        Some(s) => Cow::Owned(s),
        None => Cow::Borrowed(body),
    }
}

/// A refusal (4xx) to an agent names the command agents type now
/// (`k2_core::agent_cli`): its hints say `k5 …` while the owner's k5
/// switch is on and its links run k5. Only a `hint` is taught
/// ([`teach_hints`]); the rest of the answer, `hintTemplate` included,
/// keeps its bytes. The same bytes otherwise, and for everyone but a valid
/// agent passport. TCP side: after [`teach_tcp`].
pub(crate) fn name_tcp<'a>(status: &str, body: &'a str) -> Cow<'a, str> {
    if !(400..500).contains(&status_code(status)) {
        return Cow::Borrowed(body);
    }
    let cli = k2_core::agent_cli::name();
    if cli == CLI_NAME {
        return Cow::Borrowed(body);
    }
    let agent = crate::routes::pass_gate::with_request(|r| {
        crate::routes::http::extract_token(&r.query)
            .filter(|t| !t.is_empty())
            .and_then(crate::session_token::validate_hook)
            .is_some()
    })
    .unwrap_or(false);
    if agent {
        teach_hints(body, cli)
    } else {
        Cow::Borrowed(body)
    }
}

/// [`name_tcp`] for the cell socket, where every caller is that cell's
/// agent.
pub(crate) fn name_cell(status: &str, body: String) -> String {
    if !(400..500).contains(&status_code(status)) {
        return body;
    }
    match teach_hints(&body, k2_core::agent_cli::name()) {
        Cow::Borrowed(_) => body,
        Cow::Owned(named) => named,
    }
}

/// `body` with the value of every `"hint"` key (a JSON string, at any
/// depth) taught as `cli`, and every other byte as it was: the codes,
/// messages, names, notes and file names in an answer, the `hintTemplate`
/// beside a hint, and the Ask line's `command` and `params` are data and
/// are never passed to `teach_as`. A body that isn't JSON is left alone.
pub(crate) fn teach_hints<'a>(body: &'a str, cli: &str) -> Cow<'a, str> {
    if cli == CLI_NAME || !body.contains("\"hint\"") || serde_json::from_str::<serde::de::IgnoredAny>(body).is_err() {
        return Cow::Borrowed(body);
    }
    let bytes = body.as_bytes();
    let mut out = String::new();
    let mut copied = 0;
    let mut changed = false;
    // The last token was the key `"hint"` and its colon: the next string
    // is a hint.
    let mut after_hint_key = false;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let start = i;
                i += 1;
                while bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
                let token = &body[start..i];
                let rest = body[i..].trim_start();
                if rest.starts_with(':') {
                    after_hint_key = token == "\"hint\"";
                    continue;
                }
                if std::mem::take(&mut after_hint_key) {
                    let hint: String = serde_json::from_str(token).expect("a JSON string token");
                    if let Cow::Owned(taught) = k2_core::agent_cli::teach_as(&hint, cli) {
                        out.push_str(&body[copied..start]);
                        out.push_str(&serde_json::to_string(&taught).expect("a string serializes"));
                        copied = i;
                        changed = true;
                    }
                }
            }
            b' ' | b'\t' | b'\n' | b'\r' | b':' => i += 1,
            _ => {
                after_hint_key = false;
                i += 1;
            }
        }
    }
    if !changed {
        return Cow::Borrowed(body);
    }
    out.push_str(&body[copied..]);
    Cow::Owned(out)
}

/// Cell socket: the refusal wrapper on an agent verb's result (the cell's
/// `:621` exit). `params` are the request's own (query + form), `req_body`
/// its raw bytes, `query` its raw query.
#[allow(clippy::too_many_arguments)]
pub(crate) fn teach_cell_said(
    status: &str,
    method: &str,
    path: &str,
    query: &str,
    params: &HashMap<String, String>,
    req_body: &[u8],
    workspace_id: &str,
    body: &str,
) -> Option<String> {
    if !k2_core::permission::gate::server_on() {
        return None;
    }
    let json = json_body(req_body);
    teach_said(status, method, path, params, json.as_ref(), Some(&Said::read(query, req_body)), workspace_id, body)
}

#[cfg(test)]
pub(crate) fn teach_cell(
    status: &str,
    method: &str,
    path: &str,
    params: &HashMap<String, String>,
    req_body: &[u8],
    workspace_id: &str,
    body: &str,
) -> Option<String> {
    teach_cell_said(status, method, path, "", params, req_body, workspace_id, body)
}

fn json_body(raw: &[u8]) -> Option<Value> {
    let s = std::str::from_utf8(raw).ok()?;
    if !s.trim_start().starts_with('{') {
        return None;
    }
    serde_json::from_str(s).ok()
}

#[cfg(test)]
pub(crate) fn cell_gated_body(method: &str, path: &str, params: &HashMap<String, String>, req_body: &[u8], workspace_id: &str) -> Option<String> {
    cell_gated_body_said(method, path, "", params, req_body, workspace_id)
}

/// The teaching hint on the cell's gated body.
pub(crate) const CELL_GATED_HINT: &str = "a person does this (the owner, or an admin), not an agent: this route isn't open to agents";

/// Cell socket, a route that isn't an agent verb (`:488-495`; vs-live C3):
/// with the gate on for this **valid** passport, the codeless 403 becomes a
/// teaching `owner_only` body plus `permission`. `None` = today's text.
/// There is no refusal to read, so only the generic owner/person walls
/// (`owner_only`, `person_only`: what TCP answers a passport on a route
/// agents can't use) with a route-specific prefix and no refusal-body
/// condition can name an action here.
pub(crate) fn cell_gated_body_said(
    method: &str,
    path: &str,
    query: &str,
    params: &HashMap<String, String>,
    req_body: &[u8],
    workspace_id: &str,
) -> Option<String> {
    // Admin cards off: today's text, except (card tiers on) where the
    // generic card would have been (0.47.1, below).
    let admin_on = k2_core::permission::gate::enabled_for(workspace_id);
    if !admin_on && !k2_core::permission::gate::tiers_on() {
        return None;
    }
    // A person's step for ANOTHER workspace: never a card for the agent's
    // own (`own_workspace_routes::PERSON_ROUTES`, 0.47.0).
    if let Some(other) = crate::own_workspace_routes::cell_names_other(path, params, req_body, workspace_id) {
        return Some(other);
    }
    let mut body = serde_json::json!({"error": {"code": "owner_only", "hint": CELL_GATED_HINT}});
    let json = json_body(req_body);
    let said = Said::read(query, req_body);
    let said = Some(&said);
    let empty = Value::Object(Map::new());
    let req = Refused { status: 403, method, path, params, body: json.as_ref(), response: &empty, workspace_id };
    let row = ROWS
        .iter()
        .filter(|r| {
            r.prefix != "/cli/"
                && r.needs.is_none()
                && matches!(r.matches, WallMatch::Code { code: "owner_only" | "person_only", .. })
                && covers(r.prefix, path)
                && method_ok(r.method, method)
                && r.when.iter().all(|(k, v)| params.get(*k).map(String::as_str) == Some(*v))
                && body_eq_ok(r, json.as_ref())
                && own_ws_ok(r, json.as_ref(), workspace_id)
        })
        .max_by_key(|r| r.prefix.len());
    // No row: the refusal is the body's own `owner_only` (0.47.1: the
    // generic card's, or a never row's reason).
    let owner_only = serde_json::json!({"error": {"code": "owner_only"}});
    if !admin_on {
        let req = Refused { response: &owner_only, ..req };
        body["permission"] = super::generic::admin_off(&req, said, false, row.is_some())?;
        return Some(body.to_string());
    }
    let permission = match row {
        Some(r) => {
            // Re-run the generic builder with this row's code as the refusal.
            let WallMatch::Code { code, .. } = r.matches else { unreachable!("filtered to Code rows") };
            let synthetic = serde_json::json!({"error": {"code": code}});
            let req = Refused { response: &synthetic, ..req };
            permission_on_wire_said(&req, said).unwrap_or_else(|| super::generic::fallthrough_said(&req, said))
        }
        None => super::generic::fallthrough_said(&Refused { response: &owner_only, ..req }, said),
    };
    body["permission"] = permission;
    Some(body.to_string())
}

#[cfg(test)]
#[path = "walls_tests.rs"]
mod tests;

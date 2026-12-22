//! An agent asks for a model (`k2 model add`, `k2 model remove`).
//!
//! - **`model.approve`**: put this exact draft on the server. An Owner or an
//!   Admin, one click, on a computer or the phone.
//! - **`model.approve-wider`**: the same for a draft whose program is a
//!   script or lies where agents can write, or that reads another model's
//!   folder ([`k2_core::models::review::owners`]). The Owner, at a computer:
//!   they read the script first, on the card.
//! - **`model.remove`**: take one off the server.
//!
//! **What is allowed is what was shown.** A submitted revision's file can't
//! change (a trigger holds it). The card names it by its text's hash, and its
//! words hold the whole command, the program's path as it resolves, its
//! folders, variables and keys: anything that moved since makes the card
//! stale, and nothing is applied.
//!
//! No agent answers one, a K5 Admin Agent included. K2 puts these up itself
//! (`model_routes`), whether or not permission cards are on.

use k2_core::models::profile::Profile;
use k2_core::models::store::{self, Stored};
use k2_core::models::{review, settings};
use k2_core::permission::card::KeyValue;
use k2_core::permission::catalog::{
    ActionSpec, Area, Direction, Expiry, Floor, Grant, NotCardableSpec, ParamKind, ParamSpec, Proof, SettingsRef, Undo, WallCoverage, Words,
};
use k2_core::permission::request::{PermissionRequest, RequestState};
use k2_core::{cli_name, product_name};
use serde_json::{json, Value};

use super::held::text_param;
use super::{Answerer, Applied, Check, Ctx, Registered};
use crate::model_routes;

pub(crate) const APPROVE: &str = "model.approve";
pub(crate) const APPROVE_WIDER: &str = "model.approve-wider";
pub(crate) const REMOVE: &str = "model.remove";

const fn text(key: &'static str) -> ParamSpec {
    ParamSpec { key, kind: ParamKind::Text, required: true, list: false, choices: &[] }
}

const SETTINGS_AT: SettingsRef = SettingsRef { page: "models", path: concat!("Settings → Language Models, or ", cli_name!(), " model add") };

const APPROVE_PARAMS: &[ParamSpec] = &[text("model"), text("draft")];

const fn approve(id: &'static str, floor: Floor) -> ActionSpec {
    ActionSpec {
        id,
        area: Area::Box,
        params: APPROVE_PARAMS,
        floor,
        direction: Direction::Loosen,
        grant: Grant::OneTime,
        proof: Proof::Click,
        expiry: Expiry::STANDARD,
        words: Words {
            setting: "the model {name}",
            what_changes: "{whatHappens}",
            consequences: "{command} {facts}",
            scope: "this server",
            duration: "until someone removes it",
            retry: "",
        },
        undo: Undo::None,
        settings: SETTINGS_AT,
        walls: &[],
        coverage: WallCoverage::None,
        form: None,
        machine_hints: &[],
    }
}

pub(crate) static MODEL_APPROVE: ActionSpec = approve(APPROVE, Floor::Admin);
pub(crate) static MODEL_APPROVE_WIDER: ActionSpec = approve(APPROVE_WIDER, Floor::Owner);

pub(crate) static MODEL_REMOVE: ActionSpec = ActionSpec {
    id: REMOVE,
    area: Area::Box,
    params: &[text("model")],
    floor: Floor::Admin,
    direction: Direction::Tighten,
    grant: Grant::OneTime,
    proof: Proof::Click,
    expiry: Expiry::STANDARD,
    words: Words {
        setting: "the model {name}",
        what_changes: "Remove the model {name} from this server",
        consequences: concat!(
            "Nobody can start it any more. Chats running on it keep running until they stop. Agents set to it start their next chat on {after}, and so do those with no model of their own if it is the server's default; who uses it now stands beside this. Its program stays installed, and ",
            product_name!(),
            " can add it again."
        ),
        scope: "this server",
        duration: "until someone adds it again",
        retry: "",
    },
    undo: Undo::None,
    settings: SETTINGS_AT,
    walls: &[],
    coverage: WallCoverage::None,
    form: None,
    machine_hints: &[],
};

pub(crate) fn is_model_card(action: &str) -> bool {
    is_approve(action) || action == REMOVE
}

fn is_approve(action: &str) -> bool {
    action == APPROVE || action == APPROVE_WIDER
}

/// A draft's name on a card: its revision and the start of its text's hash.
fn mark(s: &Stored) -> String {
    use sha2::{Digest, Sha256};
    let sum = Sha256::digest(s.text.as_bytes());
    format!("{}-{}", s.revision, sum.iter().take(8).map(|b| format!("{b:02x}")).collect::<String>())
}

/// [`found`], still waiting for its answer.
fn asked(ctx: &Ctx) -> Result<(Stored, Profile), String> {
    let (s, p) = found(ctx)?;
    if s.state != store::State::Waiting {
        return Err(format!("this draft is {}, so there is nothing to allow", s.state.as_str()));
    }
    Ok((s, p))
}

/// The very draft the card was put up for. `Err`: why it isn't there.
fn found(ctx: &Ctx) -> Result<(Stored, Profile), String> {
    let (Some(id), Some(want)) = (text_param(ctx, "model"), text_param(ctx, "draft")) else {
        return Err(format!("use {} model add <id> --why \"...\": it puts this card up for your draft", cli_name!()));
    };
    let revision = want.split('-').next().and_then(|r| r.parse().ok()).ok_or_else(|| format!("draft={want} isn't a draft's mark"))?;
    let row = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::get(&conn, id, revision).map_err(|e| e.to_string())?
    };
    let s = row.filter(|s| mark(s) == want).ok_or("the draft changed after it was asked for")?;
    if s.workspace_id.as_deref() != Some(ctx.workspace_id.as_str()) {
        return Err(format!("{} has no draft called {id}", ctx.workspace_handle));
    }
    let p = k2_core::models::parse(&s.text).map_err(|p| store::StoreError::Problems(p).to_string())?.profile;
    Ok((s, p))
}

/// Why the Owner is needed, as the card's program is now.
fn owners(p: &Profile, program: &review::Program) -> Vec<String> {
    let db = k2_core::db::shared();
    let others = model_routes::other_folders(&db.lock()).unwrap_or_default();
    review::owners(p, program, &others)
}

/// The card's words, all of them K2's: what runs, whole, and what it means.
pub(crate) fn with_computed(action: &str, ctx: &Ctx) -> Option<Ctx> {
    let mut out = ctx.clone();
    if action == REMOVE {
        let id = text_param(ctx, "model").unwrap_or_default().to_string();
        let db = k2_core::db::shared();
        let conn = db.lock();
        let name = k2_core::db::schema::AgentPreset::get(&conn, &id).map(|p| p.label).unwrap_or_else(|_| id.clone());
        out.params.insert("after".into(), json!(model_routes::fallback_name(&conn, &id)));
        out.params.insert("name".into(), json!(name));
        return Some(out);
    }
    if !is_approve(action) {
        return None;
    }
    let mut set = |k: &str, v: String| out.params.insert(k.into(), v.into());
    // An answered card keeps its words.
    let (s, p) = match found(ctx) {
        Ok(a) => a,
        Err(why) => {
            let id = text_param(ctx, "model").unwrap_or("a model").to_string();
            set("name", id.clone());
            set("whatHappens", format!("Add the model {id}"));
            set("command", String::new());
            set("facts", why);
            return Some(out);
        }
    };
    let there = is_a_change(&s);
    set("name", p.name.clone());
    let was = if there { before(&s) } else { None };
    // A rename of a model with folders of its own still says them, unless
    // what was on the server already took a yes that stands from an Owner
    // (`session_preset::owner_approved_reads`): allowing this one opens
    // them to its fenced agents.
    let reads_known = p.reads.is_empty() || was_owners(&s);
    if let Some(old) = was.as_ref().filter(|w| reads_known && only_renamed(w, &s)) {
        set("whatHappens", format!("Rename the model {} to {}", old.profile.name, p.name));
        set("command", "Only its name in the list changes.".into());
        set("facts", "What it runs and who uses it stay as they are.".into());
        return Some(out);
    }
    // A change goes by the name people know it by now.
    let known = was.map_or_else(|| p.name.clone(), |w| w.profile.name);
    set("whatHappens", if there { format!("Change the model {known} on this server") } else { format!("Add the model {} to this server", p.name) });
    set("command", format!("It runs: {}", store::command_line(&p.command_words())));
    set("facts", facts(&p));
    Some(out)
}

/// What is on the server under this id from before this draft.
fn before(s: &Stored) -> Option<k2_core::models::Checked> {
    let db = k2_core::db::shared();
    let was = store::approved(&db.lock(), &s.id).ok().flatten().filter(|a| a.revision < s.revision)?;
    k2_core::models::parse(&was.text).ok()
}

/// What is on the server under this id from before this draft took an
/// Owner's yes that still stands.
fn was_owners(s: &Stored) -> bool {
    let db = k2_core::db::shared();
    let was = store::approved(&db.lock(), &s.id).ok().flatten().filter(|a| a.revision < s.revision);
    was.is_some_and(|a| crate::session_preset::approved_by_an_owner_now(a.approved_by.as_deref()))
}

/// The name is all that differs: the same settings, and the same thing runs.
fn only_renamed(was: &k2_core::models::Checked, s: &Stored) -> bool {
    let Ok(now) = k2_core::models::parse(&s.text) else { return false };
    let changes = settings::changes(&was.profile, &now.profile);
    !changes.is_empty() && changes.iter().all(|c| c.setting == "name") && was.runs_hash == now.runs_hash
}

/// A model of this id was on the server before this draft.
fn is_a_change(s: &Stored) -> bool {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let earlier = (1..s.revision).any(|r| store::get(&conn, &s.id, r).ok().flatten().is_some_and(|e| e.approved_at.is_some()));
    let by_hand = k2_core::db::schema::AgentPreset::get(&conn, &s.id).is_ok_and(|p| p.profile_id.is_none());
    earlier || by_hand
}

fn facts(p: &Profile) -> String {
    let mut say = Vec::new();
    match model_routes::card_program(p) {
        Ok(prog) => {
            say.push(format!("The program is {}.", prog.path.display()));
            for why in owners(p, &prog) {
                say.push(format!("It takes the owner because {why}."));
            }
            if prog.package.is_some() {
                say.push(format!("Files beside this program can be changed by {} and by agents that aren't fenced.", model_routes::server_user()));
            }
            if prog.pinned() {
                say.push(format!("If that file changes, {} won't start it until you allow it again.", product_name!()));
            } else {
                say.push(format!("It updates itself like any program; {} doesn't check that.", product_name!()));
            }
        }
        Err(e) => say.push(format!("Its program can't be found now: {e}.")),
    }
    if !p.launch.skip_approvals.is_empty() {
        say.push(format!("With {} it runs commands without asking first.", p.launch.skip_approvals.join(" ")));
    }
    for (k, v) in &p.launch.env {
        say.push(format!("It starts with {k}={v}."));
    }
    if !p.launch.needs_secrets.is_empty() {
        say.push(format!("It needs {}. An agent has it only if its workspace was given that key.", p.launch.needs_secrets.join(", ")));
    }
    if !p.reads.is_empty() {
        say.push(format!("Its own settings folder is {}. Agents on it whose folder fence is on can read it, never change it.", p.reads.join(", ")));
    }
    if !crate::agent_isolation::any_fenced() {
        say.push("Agents here aren't fenced, so it can read and change whatever this server's user can.".into());
    }
    say.push("Any agent on this server can then run on it.".into());
    say.join(" ")
}

/// Beside the words: the test, what changed, a script's whole text, and for
/// a removal who uses the model now.
pub(crate) fn card_values(action: &str, ctx: &Ctx) -> Vec<KeyValue> {
    let kv = |key: &str, value: String| KeyValue { key: key.into(), value };
    if action == REMOVE {
        let id = text_param(ctx, "model").unwrap_or_default();
        let db = k2_core::db::shared();
        let conn = db.lock();
        let Ok(u) = model_routes::used_by(&conn, id) else { return Vec::new() };
        let mut out = Vec::new();
        if u.server_default {
            out.push(kv("server's default", "yes".into()));
        }
        out.push(kv("agents set to it", if u.set_to.is_empty() { "none".into() } else { u.set_to.join(", ") }));
        out.push(kv("running on it now", if u.running.is_empty() { "none".into() } else { u.running.join(", ") }));
        return out;
    }
    if !is_approve(action) {
        return Vec::new();
    }
    let Ok((s, p)) = found(ctx) else { return Vec::new() };
    let mut out = vec![kv("test", test_words(&s))];
    if let Some(was) = before(&s) {
        let none = || "(not set)".to_string();
        let changed: Vec<String> =
            settings::changes(&was.profile, &p).into_iter().map(|c| format!("{}: {} -> {}", c.setting, c.was.unwrap_or_else(none), c.now.unwrap_or_else(none))).collect();
        out.push(kv("changed", changed.join("; ")));
    }
    // Only the bytes pinned: a file changed since shows nothing.
    if let Some(text) = model_routes::card_program(&p).ok().and_then(|g| g.script) {
        out.push(kv("the script", text));
    }
    out
}

fn test_words(s: &Stored) -> String {
    use k2_core::models::engine::{TestResult, Tested};
    let Some(t) = s.tested.as_deref().and_then(|t| serde_json::from_str::<Tested>(t).ok()) else { return "not tested".into() };
    let failed: Vec<String> = t.lines.iter().filter(|l| l.result == TestResult::Fails).map(|l| format!("{}: {}", l.what, l.text.lines().next().unwrap_or(""))).collect();
    if !failed.is_empty() {
        return format!("failed. {}", failed.join("; "));
    }
    format!("works. {}", t.level.label())
}

/// Why the program isn't the very file that was asked for, when it isn't:
/// a pinned one must be at the path the draft names and read as its hash.
/// Anything that can't be told is a no.
pub(crate) fn pin_problem(p: &Profile, prog: &review::Program) -> Option<String> {
    let shown = prog.path.display();
    match &p.sha256 {
        None if prog.pinned() => Some(format!("{shown} is a script, and the draft doesn't hold it: run {} model add again", cli_name!())),
        None => None,
        Some(_) if prog.path != std::path::Path::new(&p.find[0]) => Some(format!("{shown} isn't the file that was asked for ({})", p.find[0])),
        Some(want) => match k2_core::models::engine::file_sha256(&prog.path) {
            Ok(have) if have == *want => None,
            Ok(_) => Some(format!("{shown} changed after it was asked for")),
            Err(e) => Some(format!("{shown} can't be read: {e}")),
        },
    }
}

fn check(ctx: &Ctx) -> Check {
    match asked(ctx) {
        Err(why) => Check::Moved(why),
        Ok((_, p)) => match model_routes::card_program(&p) {
            Err(e) => Check::Moved(e),
            Ok(prog) => pin_problem(&p, &prog).map_or(Check::Needed, Check::Moved),
        },
    }
}

fn opener(who: &Answerer) -> Option<String> {
    match who {
        Answerer::OwnerToken => Some("owner".into()),
        Answerer::Login { user, .. } => Some(format!("login:{user}")),
        Answerer::AdminAgent(_) => None,
    }
}

fn refused(code: &str, message: impl Into<String>) -> Applied {
    Applied::Refused { code: code.into(), message: message.into() }
}

fn apply_as(ctx: &Ctx, who: &Answerer, wider: bool) -> Applied {
    // A K5 Admin Agent never puts a program on the server: a person does.
    let Some(by) = opener(who) else { return crate::admin_agent::person_only_applied() };
    let (s, p) = match asked(ctx) {
        Ok(a) => a,
        Err(e) => return refused("stale", e),
    };
    let program = match model_routes::card_program(&p) {
        Ok(g) => g,
        Err(e) => return refused("stale", e),
    };
    // Looked at again as it is allowed: the file may have changed since.
    if let Some(e) = pin_problem(&p, &program) {
        return refused("stale", e);
    }
    let why = owners(&p, &program);
    let owner = matches!(who, Answerer::OwnerToken) || matches!(who, Answerer::Login { role, .. } if role == "owner");
    if (wider || !why.is_empty()) && !owner {
        return refused(super::chat_cards::OWNER_IN_PERSON, "only the server's owner can allow this one; it stays open for them");
    }
    if (wider || !why.is_empty()) && crate::agent_access::presence::answer_phone().is_some() {
        return refused(crate::agent_access::DESKTOP_ONLY, "read it on a computer to allow it; the card stays open there");
    }
    match model_routes::put(&s, &by) {
        Ok(put) => Applied::Done { message: model_routes::added_words(&s.id, put.existed) },
        Err(e) => refused("failed", e.to_string()),
    }
}

fn apply_add(ctx: &Ctx, who: &Answerer, _: Option<&str>) -> Applied {
    apply_as(ctx, who, false)
}

fn apply_wider(ctx: &Ctx, who: &Answerer, _: Option<&str>) -> Applied {
    apply_as(ctx, who, true)
}

fn check_remove(ctx: &Ctx) -> Check {
    let Some(id) = text_param(ctx, "model") else { return Check::Moved("name the model: model=<id>".into()) };
    match k2_core::db_ops::presets_get(id) {
        Ok(Some(p)) if p.is_built_in == 0 => Check::Needed,
        Ok(Some(_)) => Check::Moved(format!("{id} comes with {} and isn't removed", product_name!())),
        Ok(None) => Check::AlreadyDone,
        Err(e) => Check::Moved(e),
    }
}

fn apply_remove(ctx: &Ctx, who: &Answerer, _: Option<&str>) -> Applied {
    let Some(by) = opener(who) else { return crate::admin_agent::person_only_applied() };
    let id = text_param(ctx, "model").unwrap_or_default().to_string();
    let r = crate::db_routes::dispatch_preset_write("/cli/presets/delete", json!({ "id": id }).to_string().as_bytes(), Some(&by));
    if !r.status.starts_with("200") {
        return refused("failed", r.body);
    }
    let db = k2_core::db::shared();
    if let Err(e) = store::retire(&db.lock(), &id) {
        k2_core::log_debug!("[models] {id} was removed; its revision isn't marked: {e}");
    }
    Applied::Done { message: format!("{id} is off the server.") }
}

// ── K2's side of the card ────────────────────────────────────────────

fn raise(ws: &str, session: &str, action: &str, params: Value, why: &str, to: &[String]) -> (u16, Value) {
    crate::permission::routes::raise_card(ws, session, action, params, why, Some(to).filter(|t| !t.is_empty()))
}

pub(crate) fn ask_to_add(ws: &str, session: &str, s: &Stored, wider: bool, why: &str, to: &[String]) -> (u16, Value) {
    raise(ws, session, if wider { APPROVE_WIDER } else { APPROVE }, json!({ "model": s.id, "draft": mark(s) }), why, to)
}

pub(crate) fn ask_to_remove(ws: &str, session: &str, id: &str, why: &str, to: &[String]) -> (u16, Value) {
    raise(ws, session, REMOVE, json!({ "model": id }), why, to)
}

/// Every ask for a draft of this model by its workspace, the newest first.
fn asks(s: &Stored) -> Vec<PermissionRequest> {
    let Some(ws) = s.workspace_id.as_deref() else { return Vec::new() };
    let mut all = crate::permission::store::for_workspace(ws, 200).unwrap_or_else(|e| {
        k2_core::log_debug!("[models] the asks of {ws} can't be read: {e}");
        Vec::new()
    });
    all.retain(|r| is_approve(&r.action) && r.params["model"] == s.id.as_str());
    all.sort_by_key(|r| std::cmp::Reverse(r.created_at));
    all
}

/// The card this draft waits on, while it can be answered.
pub(crate) fn open_card(s: &Stored) -> Option<PermissionRequest> {
    asks(s).into_iter().find(|r| r.state.is_open() && r.params["draft"] == mark(s).as_str())
}

/// A card for an earlier draft of the model is over: this one takes its
/// place. The same draft's own card stays.
pub(crate) fn withdraw_others(s: &Stored) {
    close(asks(s).into_iter().filter(|r| r.params["draft"] != mark(s).as_str()).collect());
}

pub(crate) fn withdraw(s: &Stored) {
    close(asks(s));
}

fn close(open: Vec<PermissionRequest>) {
    let open: Vec<_> = open.into_iter().filter(PermissionRequest::is_answerable).collect();
    crate::permission::answer::close_open(&open, RequestState::Cancelled, "A newer draft takes its place.");
}

/// What a person said to the last ask, for `show`.
pub(crate) fn last_answer(s: &Stored) -> Option<String> {
    let r = asks(s).into_iter().next()?;
    let by = r.answered_by.as_deref().unwrap_or("someone");
    Some(match r.state {
        RequestState::Denied => format!("Asked for and denied by {by}{}", r.reason.as_ref().map(|w| format!(": \"{w}\"")).unwrap_or_else(|| ", with no reason given.".into())),
        RequestState::Expired => "Asked for, and nobody answered in time. Ask again if it is still wanted.".into(),
        RequestState::Dismissed => format!("The card was closed by {by} without an answer. Ask again if it is still wanted."),
        RequestState::Stale | RequestState::Failed => format!("Allowed, but not added: {}", r.result_message.unwrap_or_default()),
        _ => return None,
    })
}

/// A person said no, or the card ended: the draft can be changed again.
pub(crate) fn on_denied(req: &PermissionRequest) {
    if !is_approve(&req.action) {
        return;
    }
    let Some(id) = req.params["model"].as_str() else { return };
    let revision = req.params["draft"].as_str().and_then(|d| d.split('-').next()).and_then(|r| r.parse().ok()).unwrap_or(0);
    let db = k2_core::db::shared();
    let conn = db.lock();
    if let Err(e) = store::reopen(&conn, id, revision) {
        k2_core::log_debug!("[models] {id}: denied, and the draft stays closed: {e}");
    }
}

pub(crate) fn actions() -> Vec<Registered> {
    vec![
        Registered { spec: &MODEL_APPROVE, check, apply: apply_add },
        Registered { spec: &MODEL_APPROVE_WIDER, check, apply: apply_wider },
        Registered { spec: &MODEL_REMOVE, check: check_remove, apply: apply_remove },
    ]
}

pub(crate) fn not_cardable() -> Vec<&'static NotCardableSpec> {
    Vec::new()
}

//! Secrets for compute jobs as one list: several secrets on several nodes
//! for one workspace, asked for, shown, allowed and shared together.
//!
//! - **The words people type** ([`parse`]): `NAME[=ENV][,NAME…]@node[,node…]`,
//!   repeated for an uneven list. `NAME` as `compute run --secret` takes it.
//! - **What they mean now** ([`resolve`]): secret ids, node ids and env
//!   names, every one of them something the workspace may use. One that
//!   isn't refuses the whole list and says which.
//! - **What was asked stays what is allowed** ([`List::pins`],
//!   [`List::same_as`]): the ids are kept at the ask and compared at the
//!   click.
//!
//! Who uses it: the `vault.grant-compute` card (an agent's ask), and
//! `k2 compute secrets` (`compute_secret_routes`).

use std::collections::{BTreeMap, BTreeSet};

use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::compute::lane_secrets as lanes;
use k2_core::compute::proto::{ci::FEATURE_LANE_SECRETS, crypto::sha256_hex, secret as psecret};
use k2_core::compute::store::{self, NodeRow};
use k2_vault::{Actor, Consumer, Delivery, GrantRequest, SecretStore, Selector};
use serde_json::{json, Value};

use crate::compute_secrets::{self, Ask, Found};

/// The most one list holds.
pub(crate) const MAX_SECRETS: usize = 8;
pub(crate) const MAX_NODES: usize = 16;
pub(crate) const MAX_SHARES: usize = 32;

/// One share as typed.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Item {
    pub secret: String,
    pub env: Option<String>,
    pub node: String,
}

impl Item {
    /// The form a card keeps: `NAME[=ENV]@node`.
    pub(crate) fn text(&self) -> String {
        match &self.env {
            Some(e) => format!("{}={e}@{}", self.secret, self.node),
            None => format!("{}@{}", self.secret, self.node),
        }
    }
}

/// May this be a secret's name (or `k2v://` reference) on a card? By its
/// form alone, whether or not such a secret exists; never something shaped
/// like a key or a token itself.
pub(crate) fn name_ok(s: &str) -> bool {
    let form = if k2_vault::refs::VaultRef::is_ref(s) { k2_vault::refs::VaultRef::parse(s).is_ok() } else { k2_vault::model::validate_name(s, true).is_ok() };
    form && !crate::permission::routes::token_shaped(s)
}

/// May this be the env name a job gets a secret under? `Err`: why not.
pub(crate) fn env_ok(env: &str) -> Result<(), String> {
    if let Err(e) = k2_vault::delivery::validate_env_name(env) {
        return Err(e.hint);
    }
    if let Some(code) = psecret::name_refusal(env) {
        return Err(format!("{code} ({PRODUCT_NAME} names, the node's own names and loader names can't be set)"));
    }
    // A name is made of words; a run this long is a value.
    if crate::permission::routes::token_shaped(env) || env.split('_').any(|w| w.len() >= 32) {
        return Err("it looks like a secret itself".into());
    }
    Ok(())
}

/// The groups as typed → one item per share, in order, each once.
pub(crate) fn parse(groups: &[String]) -> Result<Vec<Item>, String> {
    let form = "write it as NAME[,NAME…]@node[,node…]";
    let many = || Err(format!("one list holds at most {MAX_SHARES} shares: ask for the rest in a second one"));
    // As typed, repeats too: nothing is multiplied out before it is short.
    if groups.len() > MAX_SHARES {
        return many();
    }
    let mut out: Vec<Item> = Vec::new();
    for g in groups {
        let g = g.trim();
        // A reference may hold an `@`; a node's name never does.
        let Some((secrets, nodes)) = g.rsplit_once('@') else {
            return Err(format!("no node is named in one of the shares: {form}"));
        };
        if secrets.split(',').nth(MAX_SHARES).is_some() || nodes.split(',').nth(MAX_SHARES).is_some() {
            return many();
        }
        let mut named = Vec::new();
        for s in secrets.split(',').map(str::trim) {
            let (name, env) = match s.split_once('=') {
                Some((n, e)) => (n.trim(), Some(e.trim())),
                None => (s, None),
            };
            if !name_ok(name) {
                return Err(format!("one of the names before an @ is no secret's name (letters, digits, _ . -, at most 64) nor a k2v:// reference: {form}"));
            }
            if let Some(e) = env {
                env_ok(e).map_err(|why| format!("{name}: the name its jobs would get it under can't be used: {why}"))?;
            }
            named.push((name.to_string(), env.map(str::to_string)));
        }
        for node in nodes.split(',').map(str::trim) {
            if node == "*" || node.contains('/') || node.contains(':') {
                return Err("name each compute node: a list grants only to the workspace's own compute jobs, on the nodes it names, never on every node, a lane or for another workspace".into());
            }
            if !k2_core::compute::enroll::valid_name(node) {
                return Err(format!("{:?} is no compute node's name ({CLI_NAME} compute nodes)", node.chars().filter(|c| !c.is_control()).take(40).collect::<String>()));
            }
            for (name, env) in &named {
                let it = Item { secret: name.clone(), env: env.clone(), node: node.to_string() };
                if !out.contains(&it) {
                    out.push(it);
                }
                if out.len() > MAX_SHARES {
                    return many();
                }
            }
        }
    }
    if out.is_empty() {
        return Err(format!("name at least one share: {form}"));
    }
    Ok(out)
}

/// `name`: a node `ws_id`'s jobs may run on and that may hold a secret for
/// them: confirmed here, granted to it, on its node list, on no lane of this
/// server, and taking secrets from it (by what it last said of itself).
pub(crate) fn usable_node(ws_id: &str, ws_handle: &str, name: &str) -> Result<NodeRow, String> {
    let n = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let n = store::find_node(&conn, name).filter(|n| n.state != "revoked").ok_or_else(|| format!("no compute node '{name}' ({CLI_NAME} compute nodes)"))?;
        if n.state != "active" {
            return Err(format!("'{}' isn't confirmed on this server yet", n.name));
        }
        if store::grant(&conn, &n.id, ws_id).is_none() {
            return Err(format!(
                "'{}' isn't granted to workspace {ws_handle}, so its jobs never run there; a person grants the node first ({CLI_NAME} compute grant {} --workspace {ws_handle})",
                n.name, n.name
            ));
        }
        if !k2_core::compute::allow::allows(&conn, ws_id, &n.id) {
            return Err(format!(
                "'{}' is not on workspace {ws_handle}'s compute node list, so its jobs never go there and a secret can't be granted for it. Ask for the node first: {CLI_NAME} permission request compute.allow-nodes nodes={}",
                n.name, n.name
            ));
        }
        n
    };
    if k2_core::compute::ci_enabled() && lanes::seat_book().seats_with_node(&n.id).into_iter().any(|s| s.active) {
        return Err(format!("'{}' is on one of this server's lanes: a lane's secret is granted to the lane, by a person ({CLI_NAME} study compute-shared)", n.name));
    }
    if let Some(o) = crate::compute_ws::live_view(&n.id).2.or_else(|| n.last_offer.clone()) {
        let has = |f: &str| o.features.iter().any(|x| x == f);
        // A node that takes them under a lane only says both; with no seat
        // on it the value would never be sent.
        if !has(psecret::FEATURE_SECRET_ENV) || (!n.owned_for_secrets() && has(FEATURE_LANE_SECRETS)) {
            return Err(format!(
                "'{}' takes no secrets from this server: it needs Linux with the job wall on, and this server's trust there must be 'own' ({CLI_NAME} compute info {})",
                n.name, n.name
            ));
        }
    }
    Ok(n)
}

/// The secret as `compute run` finds it for `ws_id` (`person`: one who may
/// name any), and active. A name that may not be used reads like a missing
/// one.
pub(crate) fn usable_secret(ws_id: &str, ws_handle: &str, person: bool, name: &str) -> Result<Found, String> {
    let mut found = compute_secrets::find(ws_id, ws_handle, person, &[Ask { name: name.to_string(), env: None }]).map_err(|r| r.hint)?;
    let f = found.pop().ok_or_else(|| format!("--secret {name}: no such secret in workspace {ws_handle}'s vault ({CLI_NAME} vault list)"))?;
    // A disabled or destroyed secret is still found by name; nothing to grant.
    let vault = crate::vault::get().map_err(|e| e.hint)?;
    match vault.meta(&Selector::Id(f.secret_id.clone()), &Actor::System("permission-card".into())) {
        Ok(m) if m.status == k2_vault::SecretStatus::Active => Ok(f),
        _ => Err(format!("{} ({}) is disabled or destroyed, so there is nothing to allow", f.secret_name, if f.scope_arg == "server" { "the server's vault".to_string() } else { format!("vault {}", f.scope_arg) })),
    }
}

/// One share, resolved.
#[derive(Debug, Clone)]
pub(crate) struct Entry {
    pub item: Item,
    pub found: Found,
    pub env: String,
    pub node: NodeRow,
}

impl Entry {
    fn usual_env(&self) -> bool {
        self.env == k2_vault::delivery::default_env_name(&self.found.secret_name)
    }

    /// The share this one takes the place of, in brackets for its line: one
    /// that ends, keeps an older value or arrives under another name.
    /// Nothing when there is none.
    pub(crate) fn replaces(&self, ws_id: &str) -> String {
        let old = crate::vault::get().ok().and_then(|v| v.grants_to(&Consumer::compute(ws_id, &self.node.id)).ok()).and_then(|gs| {
            gs.into_iter().map(|(g, _)| g).find(|g| g.secret_id == self.found.secret_id && g.delivery == Delivery::Env)
        });
        let Some(g) = old else { return String::new() };
        let mut was = Vec::new();
        if let Some(e) = &g.expires_at {
            was.push(format!("ending {e}"));
        }
        if g.version_selector != "latest" {
            was.push(format!("of version {}", g.version_selector));
        }
        if let Some(e) = g.env_name.as_deref().filter(|e| *e != self.env) {
            was.push(format!("as ${e}"));
        }
        if was.is_empty() { String::new() } else { format!(" (replaces the share {})", was.join(", ")) }
    }

    /// Exactly this share is there and stays: on this node, under this env
    /// name, with no end.
    pub(crate) fn there(&self, ws_id: &str) -> bool {
        let Ok(vault) = crate::vault::get() else { return false };
        vault.grants_to(&Consumer::compute(ws_id, &self.node.id)).is_ok_and(|gs| {
            gs.iter().any(|(g, _)| {
                g.secret_id == self.found.secret_id && g.delivery == Delivery::Env && g.expires_at.is_none() && g.version_selector == "latest" && g.env_name.as_deref() == Some(self.env.as_str())
            })
        })
    }

    pub(crate) fn request(&self, ws_id: &str) -> GrantRequest {
        GrantRequest {
            selector: Selector::Id(self.found.secret_id.clone()),
            consumer: Consumer::compute(ws_id, &self.node.id),
            delivery: Delivery::Env,
            env_name: Some(self.env.clone()),
            file_name: None,
            hosts_narrowed: None,
            expires_at: None,
            version: None,
        }
    }
}

/// A resolved list for one workspace.
#[derive(Debug, Clone)]
pub(crate) struct List {
    pub ws_id: String,
    pub ws_handle: String,
    pub entries: Vec<Entry>,
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// What `items` mean now for `ws_id`; the first that can't be used refuses
/// the list.
pub(crate) fn resolve(ws_id: &str, ws_handle: &str, person: bool, items: &[Item]) -> Result<List, String> {
    let mut secrets: BTreeMap<&str, Found> = BTreeMap::new();
    let mut nodes: BTreeMap<&str, NodeRow> = BTreeMap::new();
    let mut entries: Vec<Entry> = Vec::new();
    for it in items {
        if !nodes.contains_key(it.node.as_str()) {
            nodes.insert(&it.node, usable_node(ws_id, ws_handle, &it.node)?);
        }
        if !secrets.contains_key(it.secret.as_str()) {
            secrets.insert(&it.secret, usable_secret(ws_id, ws_handle, person, &it.secret)?);
        }
        let (found, node) = (secrets[it.secret.as_str()].clone(), nodes[it.node.as_str()].clone());
        let env = it.env.clone().unwrap_or_else(|| k2_vault::delivery::default_env_name(&found.secret_name));
        env_ok(&env).map_err(|why| format!("{}: the name its jobs would get it under ({env}) can't be used: {why}. Give another one: {}=<NAME>", found.secret_name, it.secret))?;
        if let Some(twice) = entries.iter().find(|e| e.found.secret_id == found.secret_id && e.node.id == node.id) {
            if twice.env == env {
                continue;
            }
            return Err(format!("{} is named twice for {}, under two names: a share has one", found.secret_name, node.name));
        }
        if let Some(other) = entries.iter().find(|e| e.env == env && e.node.id == node.id) {
            return Err(format!("{} and {} would both arrive as ${env} on {}: give one another name (NAME=ENV)", other.found.secret_name, found.secret_name, node.name));
        }
        entries.push(Entry { item: it.clone(), found, env, node });
    }
    let distinct = |f: &dyn Fn(&Entry) -> String| entries.iter().map(f).collect::<BTreeSet<_>>().len();
    if distinct(&|e| e.found.secret_id.clone()) > MAX_SECRETS || distinct(&|e| e.node.id.clone()) > MAX_NODES {
        return Err(format!("one list holds at most {MAX_SECRETS} secrets and {MAX_NODES} nodes: ask for the rest in a second one"));
    }
    Ok(List { ws_id: ws_id.to_string(), ws_handle: ws_handle.to_string(), entries })
}

impl List {
    /// The items in the one order a list has, however it was typed: equal
    /// lists are equal texts.
    pub(crate) fn sorted(mut self) -> List {
        for e in &mut self.entries {
            e.item.env = (!e.usual_env()).then(|| e.env.clone());
            e.item.node = e.node.name.clone();
        }
        self.entries.sort_by(|a, b| a.item.cmp(&b.item));
        self
    }

    /// Without the shares that are there already, and how those read.
    pub(crate) fn missing(mut self) -> (List, Vec<String>) {
        let ws = self.ws_id.clone();
        let (there, rest): (Vec<Entry>, Vec<Entry>) = self.entries.into_iter().partition(|e| e.there(&ws));
        self.entries = rest;
        (self, there.iter().map(|e| format!("{} on {}", e.found.secret_name, e.node.name)).collect())
    }

    /// What was asked, by id: `[secret, node, env]` of every share, in order.
    pub(crate) fn pins(&self) -> Value {
        Value::Array(self.entries.iter().map(|e| json!([e.found.secret_id, e.node.id, e.env])).collect())
    }

    /// Every name still means what it meant at the ask (`pins`).
    pub(crate) fn same_as(&self, pins: Option<&Value>) -> Result<(), String> {
        let Some(pins) = pins.and_then(Value::as_array) else {
            return Err(format!("this was asked before {PRODUCT_NAME} kept which secrets and machines it was for"));
        };
        if pins.len() != self.entries.len() {
            return Err("the list isn't the one that was asked for".into());
        }
        for (e, p) in self.entries.iter().zip(pins) {
            if p[0] != json!(e.found.secret_id) {
                return Err(format!("{} is another secret now than when this was asked", e.found.secret_name));
            }
            if p[1] != json!(e.node.id) {
                return Err(format!("{} is another machine now than when this was asked", e.node.name));
            }
            if p[2] != json!(e.env) {
                return Err(format!("{} would arrive under another name now than when this was asked", e.found.secret_name));
            }
        }
        Ok(())
    }

    /// SHA-256 over the workspace and every share by id: what a person's
    /// proof for this list is bound to.
    pub(crate) fn digest(&self) -> String {
        let mut pins: Vec<[&str; 3]> = self.entries.iter().map(|e| [e.found.secret_id.as_str(), e.node.id.as_str(), e.env.as_str()]).collect();
        pins.sort_unstable();
        sha256_hex(json!(["k2-compute-secret-shares-1", self.ws_id, pins]).to_string().as_bytes())
    }

    /// The short form of [`List::digest`] people compare.
    pub(crate) fn code(&self) -> String {
        self.digest()[..8].to_string()
    }

    fn count(&self, f: impl Fn(&Entry) -> &str) -> usize {
        self.entries.iter().map(f).collect::<BTreeSet<_>>().len()
    }

    /// "4 secrets on 4 machines, 13 shares".
    pub(crate) fn size(&self) -> String {
        format!(
            "{} on {}, {}",
            plural(self.count(|e| &e.found.secret_id), "secret", "secrets"),
            plural(self.count(|e| &e.node.id), "machine", "machines"),
            plural(self.entries.len(), "share", "shares")
        )
    }

    /// One line per secret: its name, where it is kept, the name its jobs
    /// get it under when that isn't the usual one, and its machines, with the
    /// share each takes the place of.
    pub(crate) fn rows(&self) -> Vec<String> {
        let mut by: Vec<(String, Vec<String>)> = Vec::new();
        for e in &self.entries {
            let from = if e.found.scope_arg == "server" { "the server's vault".to_string() } else { format!("vault {}", e.found.scope_arg) };
            let env = if e.usual_env() { String::new() } else { format!(", as ${}", e.env) };
            let label = format!("{} ({from}{env})", e.found.secret_name);
            let machine = format!("{}{}", e.node.name, e.replaces(&self.ws_id));
            match by.iter_mut().find(|(l, _)| *l == label) {
                Some((_, ms)) => ms.push(machine),
                None => by.push((label, vec![machine])),
            }
        }
        by.into_iter().map(|(l, ms)| format!("{l}: {}", ms.join(", "))).collect()
    }

    /// [`List::rows`] numbered, a line each. Read as one paragraph it still
    /// says which is which.
    pub(crate) fn lines(&self) -> String {
        self.rows().iter().enumerate().map(|(i, r)| format!("{}. {r}.", i + 1)).collect::<Vec<_>>().join("\n")
    }

    /// Whose machines they are, when not this server's own: one plain line.
    pub(crate) fn owners(&self) -> Option<String> {
        owners_line(self.entries.iter().map(|e| &e.node))
    }
}

/// "n1, n2: a machine of host.example; its owner can see what runs there."
pub(crate) fn owners_line<'a>(nodes: impl Iterator<Item = &'a NodeRow>) -> Option<String> {
    let mut by: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for n in nodes.filter(|n| !n.owned_for_secrets()) {
        by.entry(n.owner_label.as_deref().unwrap_or("another server")).or_default().insert(&n.name);
    }
    if by.is_empty() {
        return None;
    }
    let who: Vec<String> = by.iter().map(|(owner, ns)| format!("{} ({owner})", ns.iter().copied().collect::<Vec<_>>().join(", "))).collect();
    Some(format!("Another owner's machines: {}. Their owner can see what runs there.", who.join("; ")))
}

#[cfg(test)]
#[path = "compute_secret_shares_tests.rs"]
mod tests;

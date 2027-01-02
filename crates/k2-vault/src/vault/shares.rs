//! Several shares in one transaction: made together ([`LocalVault::grant_many`], the
//! one way a share is written) and taken back together
//! ([`LocalVault::drop_node_shares`], [`LocalVault::drop_workspace_shares`]).

use super::*;

impl LocalVault {
    /// Several shares, all or none: every check of every share and every row
    /// are in one transaction, so a refusal leaves the vault as it was and
    /// no other write lands in between. One audit row per share, in the
    /// order asked. The same secret, consumer and delivery twice in one
    /// list is refused.
    pub fn grant_many(&self, asked: Vec<GrantRequest>, actor: &Actor) -> Result<Vec<Grant>> {
        if asked.is_empty() {
            return Err(VaultError::bad_request("no_shares", "name at least one share"));
        }
        let stamp = actor.stamp();
        // A refusal by policy is audited, once the transaction is gone.
        let mut denied: Option<Entry> = None;
        let made = self.mutate(true, |tx, keys| {
            let mut made: Vec<Grant> = Vec::with_capacity(asked.len());
            let mut entries = Vec::with_capacity(asked.len());
            for g in &asked {
                let grant = self.checked_grant(tx, keys, g, actor, &mut denied)?;
                if made.iter().any(|x| x.secret_id == grant.secret_id && x.consumer == grant.consumer && x.delivery == grant.delivery) {
                    return Err(VaultError::bad_request("share_twice", "the same share is named twice"));
                }
                Self::write_grant(tx, keys, &grant)?;
                entries.push(Entry::new("grant", &stamp, "ok").secret(&grant.secret_id, None).consumer(grant.consumer.label()));
                made.push(grant);
            }
            Ok((made, entries))
        });
        made.map_err(|e| match denied.take() {
            Some(entry) => self.deny(entry, e),
            None => e,
        })
    }

    /// Everything a share must meet, and the row it becomes. `denied`: the
    /// audit entry of a refusal by policy.
    fn checked_grant(&self, conn: &Connection, keys: &Keys, g: &GrantRequest, actor: &Actor, denied: &mut Option<Entry>) -> Result<Grant> {
        let stamp = actor.stamp();
        let row = self.find_row(conn, keys, &g.selector)?;
        let m = &row.meta;
        if m.status != SecretStatus::Active {
            return Err(VaultError::conflict("secret_not_active", "that secret is disabled or destroyed"));
        }
        if !m.kind.grantable() {
            return Err(VaultError::forbidden(
                "not_grantable",
                "the server login is the owner's alone: it is never granted to an agent, a job or an App",
            ));
        }
        if g.delivery == Delivery::None {
            return Err(VaultError::bad_request("bad_delivery", "pick a delivery"));
        }
        if g.delivery.level() > m.delivery_ceiling.level() {
            return Err(VaultError::forbidden(
                "delivery_above_ceiling",
                format!("this secret can be delivered at most as {}", m.delivery_ceiling),
            ));
        }
        if g.delivery == Delivery::Agent {
            let v = self.decrypt_version(conn, keys, m, m.latest_version)?;
            agent_store::check_agent_delivery(m.kind, &[Delivery::Agent], Some(v.expose()))?;
        }
        match g.consumer.kind {
            ConsumerKind::App | ConsumerKind::Widget => {
                return Err(VaultError::bad_request("consumer_reserved", "app and widget grants aren't available yet"))
            }
            ConsumerKind::Workspace | ConsumerKind::Session | ConsumerKind::PublishedService => {}
            // `k2 job` runs (item 5): user secrets only, id `<ws>/<job>`.
            ConsumerKind::Job if m.namespace == Namespace::User && g.consumer.job_workspace().is_some() => {}
            // Compute jobs on nodes (secret-env SE13/SE14): user secrets
            // only, `<ws>/<node or *>`, env delivery only in v1.
            // Lane grants (V26) are the same: `<ws>/@lane-<seat>`.
            ConsumerKind::Compute if m.namespace == Namespace::User && g.consumer.is_compute_target() => {
                if g.delivery != Delivery::Env {
                    return Err(VaultError::bad_request("bad_delivery", "a compute job gets a secret as env only (--as env)"));
                }
            }
            ConsumerKind::Engine | ConsumerKind::Daemon if m.namespace == Namespace::System => {}
            // Garden v3 data sources [GV42]: a daemon consumer `source:<id>`
            // may hold a User secret (fetch only, narrowed to one origin by
            // the caller). Not a new consumer kind, so older binaries still
            // read every grant.
            ConsumerKind::Daemon
                if m.namespace == Namespace::User && g.consumer.id.starts_with("source:") && g.delivery == Delivery::Fetch => {}
            _ => return Err(VaultError::bad_request("bad_consumer", "that consumer can't hold this secret")),
        }
        if g.consumer.id.is_empty() || g.consumer.id.len() > 128 {
            return Err(VaultError::bad_request("bad_consumer", "consumer id"));
        }
        let env_name = match (&g.env_name, g.delivery) {
            (Some(n), _) => {
                crate::delivery::validate_env_name(n)?;
                Some(n.clone())
            }
            (None, Delivery::Env) => {
                let n = crate::delivery::default_env_name(&m.name);
                crate::delivery::validate_env_name(&n)?;
                Some(n)
            }
            _ => None,
        };
        let file_name = match &g.file_name {
            Some(n) => {
                crate::delivery::validate_file_name(n)?;
                Some(n.clone())
            }
            None => None,
        };
        let hosts_narrowed = match &g.hosts_narrowed {
            Some(h) => {
                let n = hosts::normalise_list(h, true)?;
                if n.iter().any(|x| !m.hosts.contains(x)) {
                    return Err(VaultError::bad_request("hosts_not_subset", "a grant can only narrow the secret's sites"));
                }
                Some(n)
            }
            None => None,
        };
        let facts = self.facts_for(conn, keys, m, actor)?;
        if let Err(e) = policy::can_grant(actor, &facts, &g.consumer, g.delivery, m.default_delivery) {
            *denied = Some(Entry::new("grant", &stamp, "deny").secret(&m.id, None).consumer(g.consumer.label()));
            return Err(e);
        }
        if let Some(x) = &g.expires_at {
            parse_ts(x).ok_or_else(|| VaultError::bad_request("bad_expiry", "expiry must be RFC 3339"))?;
        }
        Ok(Grant {
            id: uuid::Uuid::new_v4().to_string(),
            secret_id: m.id.clone(),
            version_selector: g.version.map(|v| v.to_string()).unwrap_or_else(|| "latest".into()),
            consumer: g.consumer.clone(),
            delivery: g.delivery,
            env_name,
            file_name,
            hosts_narrowed,
            granted_by: stamp,
            granted_at: ts(now()),
            expires_at: g.expires_at.clone(),
        })
    }

    /// One grant per (secret, consumer, delivery): replace.
    fn write_grant(tx: &Transaction<'_>, keys: &Keys, g: &Grant) -> Result<()> {
        tx.execute(
            "DELETE FROM grants WHERE secret_id = ?1 AND consumer_kind = ?2 AND consumer_id = ?3 AND delivery = ?4",
            params![g.secret_id, g.consumer.kind.as_str(), g.consumer.id, g.delivery.as_str()],
        )?;
        let mac = hmac(&keys.row, &grant_mac_input(g));
        tx.execute(
            "INSERT INTO grants (id, secret_id, version_selector, consumer_kind, consumer_id, delivery, env_name, file_name, hosts_narrowed, granted_by, granted_at, expires_at, row_mac)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
            params![
                g.id, g.secret_id, g.version_selector, g.consumer.kind.as_str(), g.consumer.id, g.delivery.as_str(),
                g.env_name, g.file_name, g.hosts_narrowed.as_ref().map(|h| serde_json::to_string(h).expect("hosts")),
                g.granted_by, g.granted_at, g.expires_at, mac.to_vec()
            ],
        )?;
        Ok(())
    }

    /// Every share with compute jobs on the node `node` (an id, never `*`),
    /// of `workspace` only when one is given: removed together, one audit
    /// row each. A `*` or a lane share names no node and stays. Returns what
    /// went, with the secrets' names. For the daemon, when a node goes or is
    /// taken from a workspace: it only ever takes access away.
    pub fn drop_node_shares(&self, node: &str, workspace: Option<&str>, actor: &Actor) -> Result<Vec<(Grant, String)>> {
        let on_node = |c: &Consumer| c.compute_parts().is_some_and(|(w, n)| n == node && n != "*" && workspace.is_none_or(|x| x == w));
        self.drop_compute_shares(&on_node, actor)
    }

    /// Every share with the compute jobs of `workspace`, whatever it names
    /// (a node, `*`, a lane), as [`Self::drop_node_shares`]. For the daemon,
    /// when its agent is retired.
    pub fn drop_workspace_shares(&self, workspace: &str, actor: &Actor) -> Result<Vec<(Grant, String)>> {
        self.drop_compute_shares(&|c| c.compute_workspace() == Some(workspace), actor)
    }

    fn drop_compute_shares(&self, goes: &dyn Fn(&Consumer) -> bool, actor: &Actor) -> Result<Vec<(Grant, String)>> {
        // Nothing there (the usual case): nothing is written.
        if self.compute_shares_where(goes)?.is_empty() {
            return Ok(Vec::new());
        }
        let stamp = actor.stamp();
        self.mutate(true, |tx, keys| {
            let gone = self.find_compute_shares(tx, keys, goes)?;
            let mut entries = Vec::with_capacity(gone.len());
            for (g, _) in &gone {
                entries.push(Self::delete_grant(tx, g, &stamp)?);
            }
            Ok((gone, entries))
        })
    }

    /// Every share with the compute jobs of `workspace`, with the secret's
    /// name.
    pub fn compute_shares(&self, workspace: &str) -> Result<Vec<(Grant, String)>> {
        self.compute_shares_where(&|c| c.compute_workspace() == Some(workspace))
    }

    /// How many shares with compute jobs each workspace has.
    pub fn compute_share_workspaces(&self) -> Result<std::collections::BTreeMap<String, usize>> {
        let mut of = std::collections::BTreeMap::new();
        for (g, _) in self.compute_shares_where(&|_| true)? {
            *of.entry(g.consumer.compute_workspace().unwrap_or_default().to_string()).or_default() += 1;
        }
        Ok(of)
    }

    fn compute_shares_where(&self, of: &dyn Fn(&Consumer) -> bool) -> Result<Vec<(Grant, String)>> {
        let keys = self.keys.read();
        let conn = self.conn.lock();
        self.find_compute_shares(&conn, &keys, of)
    }

    fn find_compute_shares(&self, conn: &Connection, keys: &Keys, of: &dyn Fn(&Consumer) -> bool) -> Result<Vec<(Grant, String)>> {
        let mut st = conn.prepare("SELECT * FROM grants WHERE consumer_kind = ?1 ORDER BY granted_at, id")?;
        let rows = st.query_map(params![ConsumerKind::Compute.as_str()], |r| Ok(read_grant_raw(r)))?;
        let mut out = vec![];
        for r in rows {
            let Some((g, mac)) = tolerate(r)? else { continue };
            if !of(&g.consumer) || !hmac_verify(&keys.row, &grant_mac_input(&g), &mac) {
                continue;
            }
            let name = self.find_row(conn, keys, &Selector::Id(g.secret_id.clone())).map(|r| r.meta.name).unwrap_or_default();
            out.push((g, name));
        }
        Ok(out)
    }

    fn delete_grant(tx: &Transaction<'_>, g: &Grant, stamp: &str) -> Result<Entry> {
        tx.execute("DELETE FROM grants WHERE id = ?1", params![g.id])?;
        Ok(Entry::new("revoke", stamp, "ok").secret(&g.secret_id, None).consumer(g.consumer.label()))
    }

    /// Take several shares back, all or none, one audit row each. Who may
    /// take one back is as for [`SecretStore::revoke`]; an agent also takes
    /// back what was shared with its own workspace's compute jobs on a node
    /// it names, whosever secret it is: that only takes access from itself.
    pub fn revoke_many(&self, grant_ids: &[String], actor: &Actor) -> Result<Vec<Grant>> {
        if grant_ids.is_empty() {
            return Ok(Vec::new());
        }
        let stamp = actor.stamp();
        let mut denied: Option<Entry> = None;
        let gone = self.mutate(true, |tx, keys| {
            let mut gone: Vec<Grant> = Vec::with_capacity(grant_ids.len());
            let mut entries = Vec::with_capacity(grant_ids.len());
            for id in grant_ids {
                let r = tx.query_row("SELECT * FROM grants WHERE id = ?1", params![id], |r| Ok(read_grant_raw(r))).optional()?;
                let (g, mac) = r.ok_or_else(|| VaultError::not_found("no such grant"))??;
                if !hmac_verify(&keys.row, &grant_mac_input(&g), &mac) {
                    return Err(VaultError::tamper("grant failed its integrity check"));
                }
                let row = self.find_row(tx, keys, &Selector::Id(g.secret_id.clone()))?;
                let f = self.facts_for(tx, keys, &row.meta, actor)?;
                let own = row.meta.namespace == Namespace::User
                    && actor.agent().is_some_and(|a| g.consumer.compute_parts().is_some_and(|(w, n)| w == a.workspace_id && n != "*"));
                if !(own || g.granted_by == stamp || policy::can_manage(actor, &f).is_ok() || actor.is_admin_human()) {
                    denied = Some(Entry::new("revoke", &stamp, "deny").secret(&g.secret_id, None));
                    return Err(VaultError::forbidden("vault_not_yours", "only the owner or whoever shared it can remove that share"));
                }
                entries.push(Self::delete_grant(tx, &g, &stamp)?);
                gone.push(g);
            }
            Ok((gone, entries))
        });
        gone.map_err(|e| match denied.take() {
            Some(entry) => self.deny(entry, e),
            None => e,
        })
    }
}

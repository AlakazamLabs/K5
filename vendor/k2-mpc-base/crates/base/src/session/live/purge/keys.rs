//! Words that are keys, at a purge of the whole history of a structured doc (`docs/SESSIONS.md`,
//! "Session::purge"). A deck's or a table's field names are keys, and people write them. A key the
//! live doc still holds stays: it is what people see now. A key it holds no more goes:
//!
//! - from the versions, the change records and the element rows (`store/purge_keys.rs`);
//! - from the engine's state: the standard engine keeps a deleted key's name for good (garbage
//!   collection takes its value, never its name), so when the state holds one, the doc is
//!   **rebuilt** from its live content (`engine/structured/rebuild.rs`): a fresh state, new
//!   identities. Only then: otherwise the state is re-encoded as for any purge.
//!
//! A rebuild ends every open connection's subscriptions and keyed watches (each reads the doc anew
//! and subscribes again), and the answer says so ([`PurgeOutcome::reloads`]). A tab that comes back
//! later reads the doc anew too: a structured doc's changes are never replayed from an older
//! version (`MPC-E112`), and no client of the kit sends engine state. A structured doc runs on the
//! standard engine only.

use std::collections::BTreeSet;

use super::*;

impl Session {
    /// The map keys `(root, key)` this structured doc's history names (its element rows, change
    /// records and versions) that the live doc holds no more, sorted.
    pub(super) fn keys_gone(&self, st: &State, store: &DocStore) -> Result<Vec<(String, String)>> {
        let maps: Vec<&str> = self
            .schema
            .roots
            .iter()
            .filter(|(_, k)| *k == crate::schema::Kind::Map)
            .map(|(n, _)| *n)
            .collect();
        if maps.is_empty() {
            return Ok(Vec::new());
        }
        let mut named: BTreeSet<(String, String)> = BTreeSet::new();
        for ((root, key, _), _) in store.elem_writes(self.doc_id)? {
            if maps.contains(&root.as_str()) {
                named.insert((root, key));
            }
        }
        for (_, rec) in store.revert_records(self.doc_id)? {
            for r in rec.elems.iter().filter(|r| !r.list) {
                for o in r.ops.iter().filter(|o| !o.key.is_empty()) {
                    named.insert((r.root.clone(), o.key.clone()));
                }
            }
        }
        for info in store.version_infos(self.doc_id)? {
            for (root, n) in store.version(self.doc_id, info.id)?.content {
                if let Neutral::Map(m) = n {
                    named.extend(m.into_keys().map(|k| (root.clone(), k)));
                }
            }
        }
        let mut live: BTreeSet<(String, String)> = BTreeSet::new();
        for root in &maps {
            for k in st.doc.map(root)?.into_keys() {
                live.insert(((*root).to_owned(), k));
            }
        }
        Ok(named.difference(&live).cloned().collect())
    }

    /// Whether a purge of `scope` rebuilds the doc: a purge of the whole history whose engine state
    /// holds one of `gone`'s names.
    pub(super) fn rebuild_for(
        &self,
        st: &State,
        scope: &PurgeScope,
        gone: &[(String, String)],
    ) -> Result<bool> {
        if !self.structured || *scope != PurgeScope::History {
            return Ok(false);
        }
        // the plants: a rebuild skipped where it is needed, and one made where nothing asks for it
        if crate::beta_plant::planted("purge-keys-rebuild-skipped") {
            return Ok(false);
        }
        if crate::beta_plant::planted("purge-keys-rebuild-always") {
            return Ok(true);
        }
        let names: Vec<&str> = gone.iter().map(|(_, k)| k.as_str()).collect();
        Ok(st.doc.holds_key(&names)?)
    }

    /// A rebuild gives the doc's text roots new identities (one insert, by the session's client,
    /// past the floor): the provenance rows that give each new element the root its character had
    /// before, `(client, start, end, (root client, root clock))`, so blame names the same writers
    /// and the changes that wrote them. The store replaces the doc's rows with these in the purge's
    /// transaction. The plant (`rebuild-keeps-old-provenance`): none, the old rows left.
    pub(super) fn rebuilt_provenance(
        &self,
        st: &State,
        fresh: &Doc,
    ) -> Result<Option<Vec<crate::store::ProvRowAt>>> {
        if crate::beta_plant::planted("rebuild-keeps-old-provenance") {
            return Ok(None);
        }
        let broken =
            |why: &str| SessionError::Doc(DocError::Apply(format!("rebuilt provenance: {why}")));
        let old = self.rebuild_prov(st)?;
        let units = st.doc.units();
        let mut rows = Vec::new();
        for (root, text) in &st.texts {
            let text = text.as_str();
            // each unit's root before: a run's root names its first unit, and the next ones follow
            let mut olds: Vec<(u64, u64)> = Vec::new();
            for r in old.query(root, text, 0, text.len()) {
                let first = r.root.unwrap_or(r.id);
                olds.extend((0..r.units).map(|k| (first.client, first.clock + k)));
            }
            // each unit's new identity
            let mut news: Vec<(u64, u64)> = Vec::new();
            let mut at = 0usize;
            for r in crate::doc::BlameSource::blame_runs(fresh, root)? {
                let t = text
                    .get(at..at + r.bytes)
                    .ok_or_else(|| broken("the new runs don't fit the text"))?;
                news.extend((0..units.of(t)).map(|k| (r.client, r.clock + k)));
                at += r.bytes;
            }
            if news.len() != olds.len() {
                return Err(broken("the new text isn't the old one"));
            }
            let mut i = 0;
            while i < news.len() {
                let ((c, k), (rc, rk)) = (news[i], olds[i]);
                let mut j = i + 1;
                let step = |j: usize| (j - i) as u64;
                while j < news.len() && news[j] == (c, k + step(j)) && olds[j] == (rc, rk + step(j))
                {
                    j += 1;
                }
                rows.push((c, k, k + step(j), (rc, rk)));
                i = j;
            }
        }
        Ok(Some(rows))
    }

    /// Test builds: this doc's engine state, encoded as the store keeps it.
    #[cfg(test)]
    pub(crate) fn engine_state_for_tests(&self) -> Result<Vec<u8>> {
        Ok(self.lock()?.doc.encode_state()?)
    }
}

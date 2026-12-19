//! Stalwart's spam classifier over the registry ([`super::StalwartClient`]):
//! its settings, the reset of its trained model, and the count of what
//! people marked.

use super::registry_wire::parse_set_created_id;
use super::{parse_get_list, parse_query_ids, StalwartClient, CREATE_TAG, SPAM_SETTINGS_SINGLETON_ID};

impl StalwartClient {
    /// The `x:SpamClassifier` singleton (A5, 0.47.x). Same `singleton` id
    /// as SpamSettings; a reply without it is a loud Err.
    pub fn spam_classifier_get(&self) -> Result<serde_json::Value, String> {
        let resp = self.registry_call(
            "x:SpamClassifier/get",
            serde_json::json!({ "ids": [SPAM_SETTINGS_SINGLETON_ID] }),
        )?;
        parse_get_list("x:SpamClassifier/get", &resp)?
            .into_iter()
            .next()
            .ok_or_else(|| "x:SpamClassifier/get: the classifier singleton is missing".to_string())
    }

    /// Patch the `x:SpamClassifier` singleton: only the fields given (the
    /// SpamSettings rules-URL pattern; every field K2 writes is `mutable`
    /// in the 0.16.25 schema).
    pub fn spam_classifier_update(&self, patch: serde_json::Value) -> Result<(), String> {
        self.registry_update("SpamClassifier", SPAM_SETTINGS_SINGLETON_ID, patch)
    }

    /// Queue one `SpamFilterMaintenance` task of type `reset` (due now):
    /// Stalwart deletes its trained model and trainer blobs. The training
    /// samples stay; a model already loaded keeps scoring until Stalwart
    /// restarts (0.16.25 loads the model only at boot or after a training
    /// run). Returns the task id.
    pub fn queue_spam_classifier_reset(&self) -> Result<String, String> {
        let due = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let args = serde_json::json!({
            "create": {
                CREATE_TAG: {
                    "@type": "SpamFilterMaintenance",
                    "maintenanceType": "reset",
                    "status": { "@type": "Pending", "due": due },
                }
            }
        });
        let resp = self.registry_call("x:Task/set", args)?;
        parse_set_created_id("x:Task/set", &resp)
    }

    /// Count Stalwart's training samples by who classified them (the
    /// self-learning filter's `on` check, [`crate::mail::defaults::on_allowed`]).
    /// `x:SpamTrainingSample/query` as admin lists every account's samples
    /// plus the delivery-time ones (`accountId` null); paged by position.
    /// Samples made while `k2 mail import` filled a Junk folder are counted
    /// apart (`ctx.windows`).
    pub fn spam_sample_counts(
        &self,
        ctx: &crate::mail::defaults::CountCtx<'_>,
    ) -> Result<crate::mail::defaults::SampleCounts, String> {
        let mut counts = crate::mail::defaults::SampleCounts::default();
        self.each_spam_sample_page(&["accountId", "isSpam", "expiresAt"], &mut |page| {
            crate::mail::defaults::count_samples(page, ctx, &mut counts)
        })?;
        Ok(counts)
    }

    /// Every training sample Stalwart holds, (ham, spam), whoever
    /// classified it.
    pub fn spam_sample_totals(&self) -> Result<(u64, u64), String> {
        let (mut ham, mut spam) = (0u64, 0u64);
        self.each_spam_sample_page(&["isSpam"], &mut |page| {
            for s in page {
                match s.get("isSpam").and_then(|v| v.as_bool()) {
                    Some(true) => spam += 1,
                    Some(false) => ham += 1,
                    None => return Err(format!("x:SpamTrainingSample/get: sample {} has no isSpam", s["id"])),
                }
            }
            Ok(())
        })?;
        Ok((ham, spam))
    }

    /// Every account with its `@type` and `encryptionAtRest` (`None`: the
    /// mail server didn't answer for it).
    pub fn mailbox_encryption(&self) -> Result<Vec<(String, Option<serde_json::Value>)>, String> {
        let ids = self.account_query_ids()?;
        let mut rows = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(250) {
            let resp = self.registry_call(
                "x:Account/get",
                serde_json::json!({ "ids": chunk, "properties": ["@type", "encryptionAtRest"] }),
            )?;
            let list = parse_get_list("x:Account/get", &resp)?;
            rows.extend(chunk.iter().map(|id| {
                (id.clone(), list.iter().find(|r| r.get("id").and_then(|v| v.as_str()) == Some(id.as_str())).cloned())
            }));
        }
        Ok(rows)
    }

    /// Read every `x:SpamTrainingSample` with these `properties`, a page at
    /// a time.
    fn each_spam_sample_page(
        &self,
        properties: &[&str],
        page: &mut dyn FnMut(&[serde_json::Value]) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut position = 0usize;
        loop {
            let q = self.registry_call(
                "x:SpamTrainingSample/query",
                serde_json::json!({ "position": position, "limit": 1000 }),
            )?;
            if q.get("ids").and_then(|v| v.as_array()).is_none() {
                return Err("x:SpamTrainingSample/query: the reply lists no ids".into());
            }
            let ids = parse_query_ids(&q);
            for chunk in ids.chunks(250) {
                let resp = self.registry_call(
                    "x:SpamTrainingSample/get",
                    serde_json::json!({ "ids": chunk, "properties": properties }),
                )?;
                page(&parse_get_list("x:SpamTrainingSample/get", &resp)?)?;
            }
            position += ids.len();
            if ids.len() < 1000 {
                return Ok(());
            }
        }
    }
}

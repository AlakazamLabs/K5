//! Stalwart's spam classifier over the registry ([`super::StalwartClient`]):
//! its settings, its examples and its model, and whole lists of registry
//! objects.

use super::registry_wire::{expect_set_clean, parse_set_created_id};
use super::{parse_get_list, StalwartClient, CREATE_TAG, SPAM_SETTINGS_SINGLETON_ID};
use std::collections::HashSet;

/// Why a whole list couldn't be had.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListError {
    /// The mail server didn't answer, or the list changed meanwhile.
    Read(String),
    /// It answered with less than it says it has.
    Incomplete(String),
}

impl std::fmt::Display for ListError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ListError::Read(e) | ListError::Incomplete(e) => f.write_str(e),
        }
    }
}

/// Objects asked for at once, unless the mail server allows fewer.
const AT_ONCE: usize = 250;

impl StalwartClient {
    fn registry_singleton(&self, typ: &str) -> Result<serde_json::Value, String> {
        let method = format!("x:{typ}/get");
        let resp = self.registry_call(&method, serde_json::json!({ "ids": [SPAM_SETTINGS_SINGLETON_ID] }))?;
        parse_get_list(&method, &resp)?.into_iter().next().ok_or_else(|| format!("{method}: the singleton is missing"))
    }

    /// The `x:SpamClassifier` singleton.
    pub fn spam_classifier_get(&self) -> Result<serde_json::Value, String> {
        self.registry_singleton("SpamClassifier")
    }

    /// The `x:SpamSettings` singleton (the spam line).
    pub fn spam_settings_get(&self) -> Result<serde_json::Value, String> {
        self.registry_singleton("SpamSettings")
    }

    /// Patch the `x:SpamClassifier` singleton: only the fields given.
    pub fn spam_classifier_update(&self, patch: serde_json::Value) -> Result<(), String> {
        self.registry_update("SpamClassifier", SPAM_SETTINGS_SINGLETON_ID, patch)
    }

    /// Queue one `SpamFilterMaintenance` task of type `reset` (due now):
    /// Stalwart deletes its trained model and trainer blobs. The examples
    /// stay; a model already loaded keeps scoring until Stalwart restarts
    /// (0.16.25 loads the model only at its start or after a training).
    /// Returns the task id.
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

    /// Is that task done? Stalwart removes a task when it is; one that
    /// failed is an Err.
    pub fn task_is_done(&self, id: &str) -> Result<bool, String> {
        let resp = self.registry_call("x:Task/get", serde_json::json!({ "ids": [id] }))?;
        match parse_get_list("x:Task/get", &resp)?.first() {
            None => Ok(true),
            Some(t) if t["status"]["@type"] == "Failed" => Err(format!("the mail server's task failed: {}", t["status"]["failureReason"])),
            Some(_) => Ok(false),
        }
    }

    /// Does the classifier have a say on a message, so is a trained model
    /// loaded? Stalwart's `ClassifySpam` action scores a message without
    /// delivering it. Its `tags` are the rules' only; the classifier's verdict
    /// is in `score` alone (0.16.25, `spam_filter_finalize`), so a total above
    /// the tags' sum is the verdict. `false` proves nothing: an uncertain
    /// verdict, or a verdict tag scored 0, adds nothing either. `to`: the
    /// recipient. The model learns per mailbox, so for a mailbox's own address
    /// it answers with what that mailbox taught it; for any other address only
    /// with its general guess, which can be uncertain where a mailbox's isn't.
    pub fn spam_classifier_gives_a_verdict(&self, to: &str) -> Result<bool, String> {
        let now = chrono::Utc::now().to_rfc2822();
        let args = serde_json::json!({
            "create": {
                CREATE_TAG: {
                    "@type": "ClassifySpam",
                    "message": format!("From: postmaster@localhost\r\nTo: {to}\r\nSubject: check\r\nDate: {now}\r\n\r\ncheck\r\n"),
                    "remoteIp": "127.0.0.1",
                    "ehloDomain": "localhost",
                    "envFrom": "postmaster@localhost",
                    "envRcptTo": { to: true },
                    "isTls": true,
                }
            }
        });
        let resp = self.registry_call("x:Action/set", args)?;
        expect_set_clean("x:Action/set", &resp)?;
        let made = &resp["created"][CREATE_TAG];
        let tags = made["tags"].as_object().ok_or("x:Action/set ClassifySpam: the reply has no tags")?;
        // Every message gets some tag; none at all is no answer.
        if tags.is_empty() {
            return Err("x:Action/set ClassifySpam: the mail server has no spam rules yet".into());
        }
        let total = made["score"].as_f64().ok_or("x:Action/set ClassifySpam: the reply has no score")?;
        let mut rules = 0.0;
        for (name, t) in tags {
            rules += t["score"].as_f64().ok_or_else(|| format!("x:Action/set ClassifySpam: tag {name} has no score"))?;
        }
        Ok((total - rules).abs() > 0.005)
    }

    /// Remove these training examples.
    pub fn spam_samples_delete(&self, ids: &[String]) -> Result<(), String> {
        for chunk in ids.chunks(self.objects_at_once()?) {
            let resp = self.registry_call("x:SpamTrainingSample/set", serde_json::json!({ "destroy": chunk }))?;
            let gone = resp.get("destroyed").and_then(|v| v.as_array()).map_or(0, Vec::len);
            let missing = resp.get("notDestroyed").and_then(|v| v.as_object()).map_or(0, |m| m.values().filter(|e| e["type"] == "notFound").count());
            if gone + missing != chunk.len() {
                return Err(format!("x:SpamTrainingSample/set: {} of {} examples were not removed", chunk.len() - gone - missing, chunk.len()));
            }
        }
        Ok(())
    }

    /// How many objects one call may name (the session says what the mail
    /// server allows).
    fn objects_at_once(&self) -> Result<usize, String> {
        let session = self.get_json(super::SESSION_PATH)?;
        let limits = &session["capabilities"]["urn:ietf:params:jmap:core"];
        let most = |k: &str| limits[k].as_u64().filter(|n| *n > 0).map_or(AT_ONCE, |n| n as usize);
        Ok(AT_ONCE.min(most("maxObjectsInGet")).min(most("maxObjectsInSet")))
    }

    /// Every object of one registry type, with these properties (`None`:
    /// all of them), or an error: never a part of the list as if it were
    /// all. The total is asked for with every page (also because Stalwart
    /// 0.16.25 pages in another order without it).
    pub fn registry_all(&self, typ: &str, properties: Option<&[&str]>) -> Result<Vec<serde_json::Value>, ListError> {
        let (query, get) = (format!("x:{typ}/query"), format!("x:{typ}/get"));
        let mut ids: Vec<String> = Vec::new();
        let mut total: Option<u64> = None;
        loop {
            let page = self
                .registry_call(&query, serde_json::json!({ "position": ids.len(), "limit": 1000, "calculateTotal": true }))
                .map_err(ListError::Read)?;
            let n = page.get("total").and_then(|v| v.as_u64()).ok_or_else(|| ListError::Incomplete(format!("{query}: the reply has no total")))?;
            if total.is_some_and(|t| t != n) {
                return Err(ListError::Read(format!("{query}: the list changed while it was read")));
            }
            total = Some(n);
            let rows = page.get("ids").and_then(|v| v.as_array()).ok_or_else(|| ListError::Incomplete(format!("{query}: the reply lists no ids")))?;
            for id in rows {
                ids.push(id.as_str().ok_or_else(|| ListError::Incomplete(format!("{query}: an id is no text")))?.to_string());
            }
            if ids.len() as u64 >= n {
                break;
            }
            if rows.is_empty() {
                return Err(ListError::Incomplete(format!("{query}: the mail server lists {} of {n}", ids.len())));
            }
        }
        let distinct: HashSet<&String> = ids.iter().collect();
        if distinct.len() != ids.len() || Some(ids.len() as u64) != total {
            return Err(ListError::Incomplete(format!("{query}: {} different ids of {}", distinct.len(), total.unwrap_or(0))));
        }
        let mut all = Vec::with_capacity(ids.len());
        for chunk in ids.chunks(self.objects_at_once().map_err(ListError::Read)?) {
            let mut args = serde_json::json!({ "ids": chunk });
            if let Some(p) = properties {
                args["properties"] = serde_json::json!(p);
            }
            let resp = self.registry_call(&get, args).map_err(ListError::Read)?;
            let list = parse_get_list(&get, &resp).map_err(ListError::Incomplete)?;
            let got: HashSet<&str> = list.iter().filter_map(|o| o.get("id").and_then(|v| v.as_str())).collect();
            if list.len() != chunk.len() || !chunk.iter().all(|id| got.contains(id.as_str())) {
                return Err(ListError::Incomplete(format!("{get}: {} of {} objects came back", got.len(), chunk.len())));
            }
            all.extend(list);
        }
        Ok(all)
    }
}

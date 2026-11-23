//! ACP's session updates as whole items and deltas (k5-agent-proto's
//! model). One [`Items`] per scope: a turn, or the session for updates that
//! arrive with no turn in flight.
//!
//! - **Messages and reasoning** stream: the item is sent once, empty with
//!   `streamed: true`; each chunk is an `item_delta`; at the end the item
//!   again with its `size`. A run of chunks of one kind (and one message id,
//!   when the agent gives them) is one item, with a minted id
//!   `<scope>:<n>`.
//! - **Tool calls** keep the vendor's id. ACP sends a tool's content whole
//!   on each update; the text that extends what was sent goes as a delta.
//! - **Diffs** in a tool's content become file edits: snippets when small,
//!   a streamed unified diff when larger than [`SNIPPET_MAX_BYTES`].
//! - **Plans** are replaced whole (`<scope>:plan`).

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use agent_client_protocol::v1::schema::{
    ContentBlock, ContentChunk, Plan as AcpPlan, PlanEntryStatus as AcpPlanStatus, ToolCall as AcpToolCall,
    ToolCallContent, ToolCallStatus, ToolCallUpdate, ToolKind,
};
use k5_agent_proto::{
    cut_field, Binary, Event, FileChange, FileEdit, Item, ItemBody, ItemDelta, ItemDeltaField, ItemStatus, Plan,
    PlanEntry, PlanEntryStatus, SessionItem, Snippets, TextBody, ToolCall, TurnItem, UnifiedDiff,
};
use serde_json::Value;

use crate::diff;

/// An edit whose old and new text together are larger than this goes as a
/// streamed unified diff, never as snippets (an event's cap on the link is
/// 1 MiB).
pub const SNIPPET_MAX_BYTES: usize = 256 * 1024;
/// The largest text in one `item_delta`.
pub const DELTA_MAX_BYTES: usize = 64 * 1024;
/// A tool's input larger than this (as JSON) streams as an `input` delta.
pub const INPUT_INLINE_MAX_BYTES: usize = 64 * 1024;
/// How much of a streamed text the driver keeps for `snapshot`: an item
/// whose text is longer is snapshotted as streamed, with its size only.
pub const SNAPSHOT_TEXT_MAX_BYTES: usize = 256 * 1024;
/// How much of a tool's output is kept to tell an extension from a
/// replacement; past it, further output is counted, not kept.
pub const TOOL_OUTPUT_KEEP_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextKind {
    Message,
    Reasoning,
}

#[derive(Debug)]
struct TextItem {
    id: String,
    kind: TextKind,
    message_id: Option<String>,
    len: u64,
    /// The text, while it is under [`SNAPSHOT_TEXT_MAX_BYTES`].
    kept: Option<String>,
    status: ItemStatus,
}

#[derive(Debug)]
struct ToolState {
    id: String,
    tool: String,
    title: String,
    input: Value,
    input_sent: bool,
    status: ItemStatus,
    output: String,
    output_len: u64,
    output_kept: bool,
    error: Option<String>,
    paths: Vec<String>,
    started_at_ms: u64,
    started: Instant,
    duration_ms: Option<u64>,
    edits: Vec<EditState>,
}

#[derive(Debug)]
struct EditState {
    id: String,
    path: String,
    hash: u64,
    change: FileChange,
}

/// The items of one scope.
#[derive(Debug)]
pub(crate) struct Items {
    /// The turn's id, or `None` for the session's own items.
    turn: Option<String>,
    /// What minted ids start with: the turn's id, or the session's scope.
    prefix: String,
    n: u64,
    texts: Vec<TextItem>,
    tools: Vec<ToolState>,
    plan: Option<Plan>,
    plan_status: ItemStatus,
    binaries: Vec<Item>,
    /// The agent's message text in this scope, for the profile's failure
    /// patterns (the newest [`SNAPSHOT_TEXT_MAX_BYTES`] × 4).
    pub(crate) agent_text: String,
    /// Reasoning arrived in this scope.
    pub(crate) saw_reasoning: bool,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn split_deltas(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while rest.len() > DELTA_MAX_BYTES {
        let mut end = DELTA_MAX_BYTES;
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        out.push(&rest[..end]);
        rest = &rest[end..];
    }
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

/// A content block as text for a message or a tool's output.
fn block_text(b: &ContentBlock) -> Option<String> {
    match b {
        ContentBlock::Text(t) => Some(t.text.clone()),
        ContentBlock::ResourceLink(l) => Some(format!("[{}]({})", l.name, l.uri)),
        _ => None,
    }
}

fn tool_kind(k: &ToolKind) -> String {
    serde_json::to_value(k).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_else(|| "other".into())
}

fn tool_status(s: &ToolCallStatus) -> ItemStatus {
    match s {
        ToolCallStatus::Completed => ItemStatus::Completed,
        ToolCallStatus::Failed => ItemStatus::Failed,
        _ => ItemStatus::InProgress,
    }
}

impl Items {
    pub(crate) fn new(turn: Option<String>, prefix: String) -> Items {
        Items {
            turn,
            prefix,
            n: 0,
            texts: Vec::new(),
            tools: Vec::new(),
            plan: None,
            plan_status: ItemStatus::InProgress,
            binaries: Vec::new(),
            agent_text: String::new(),
            saw_reasoning: false,
        }
    }

    fn mint(&mut self) -> String {
        self.n += 1;
        format!("{}:{}", self.prefix, self.n)
    }

    fn item(&self, item: Item) -> Event {
        match &self.turn {
            Some(t) => Event::Item(TurnItem { turn_id: t.clone(), item }),
            None => Event::SessionItem(SessionItem { item }),
        }
    }

    fn delta(&self, item_id: &str, field: ItemDeltaField, offset: u64, text: &str) -> Event {
        Event::ItemDelta(ItemDelta { item_id: item_id.to_owned(), turn_id: self.turn.clone(), field, offset, text: text.to_owned() })
    }

    fn text_item(t: &TextItem, whole: bool) -> Item {
        let (text, streamed) = match (&t.kept, whole) {
            (Some(k), true) => (k.clone(), false),
            _ => (String::new(), true),
        };
        let body = TextBody { text, streamed, size: (t.status != ItemStatus::InProgress || whole).then_some(t.len) };
        Item {
            id: t.id.clone(),
            status: t.status,
            body: match t.kind {
                TextKind::Message => ItemBody::AgentMessage(body),
                TextKind::Reasoning => ItemBody::Reasoning(body),
            },
        }
    }

    /// Close the open message or reasoning item, if any.
    fn close_text(&mut self, out: &mut Vec<Event>) {
        if let Some(t) = self.texts.last_mut() {
            if t.status == ItemStatus::InProgress {
                t.status = ItemStatus::Completed;
                let item = Self::text_item(t, false);
                out.push(self.item(item));
            }
        }
    }

    fn chunk(&mut self, kind: TextKind, c: &ContentChunk, out: &mut Vec<Event>) {
        let text = match block_text(&c.content) {
            Some(t) => t,
            None => {
                if let ContentBlock::Image(img) = &c.content {
                    self.close_text(out);
                    let id = self.mint();
                    let item = Item {
                        id,
                        status: ItemStatus::Completed,
                        body: ItemBody::Binary(Binary { mime: img.mime_type.clone(), size: (img.data.len() as u64) * 3 / 4 }),
                    };
                    self.binaries.push(item.clone());
                    out.push(self.item(item));
                }
                return;
            }
        };
        let message_id = c.message_id.as_ref().map(|m| m.0.to_string());
        let same = self.texts.last().is_some_and(|t| {
            t.status == ItemStatus::InProgress && t.kind == kind && (message_id.is_none() || t.message_id == message_id)
        });
        if !same {
            self.close_text(out);
            let id = self.mint();
            let t = TextItem { id, kind, message_id, len: 0, kept: Some(String::new()), status: ItemStatus::InProgress };
            let item = Self::text_item(&t, false);
            self.texts.push(t);
            out.push(self.item(item));
        }
        if kind == TextKind::Message {
            self.agent_text.push_str(&text);
            let cap = SNAPSHOT_TEXT_MAX_BYTES * 4;
            if self.agent_text.len() > cap {
                let mut cut = self.agent_text.len() - cap;
                while !self.agent_text.is_char_boundary(cut) {
                    cut += 1;
                }
                self.agent_text.drain(..cut);
            }
        } else {
            self.saw_reasoning = true;
        }
        let field = match kind {
            TextKind::Message => ItemDeltaField::Text,
            TextKind::Reasoning => ItemDeltaField::Reasoning,
        };
        let (id, mut offset) = {
            let t = self.texts.last().expect("an open text item");
            (t.id.clone(), t.len)
        };
        let mut events = Vec::new();
        for part in split_deltas(&text) {
            events.push(self.delta(&id, field, offset, part));
            offset += part.len() as u64;
        }
        let t = self.texts.last_mut().expect("an open text item");
        t.len = offset;
        if let Some(k) = t.kept.as_mut() {
            if k.len() + text.len() <= SNAPSHOT_TEXT_MAX_BYTES {
                k.push_str(&text);
            } else {
                t.kept = None;
            }
        }
        out.extend(events);
    }

    pub(crate) fn message_chunk(&mut self, c: &ContentChunk, out: &mut Vec<Event>) {
        self.chunk(TextKind::Message, c, out);
    }

    pub(crate) fn thought_chunk(&mut self, c: &ContentChunk, out: &mut Vec<Event>) {
        self.chunk(TextKind::Reasoning, c, out);
    }

    fn tool_index(&mut self, id: &str, title: Option<&str>) -> usize {
        if let Some(i) = self.tools.iter().position(|t| t.id == id) {
            return i;
        }
        self.tools.push(ToolState {
            id: id.to_owned(),
            tool: "other".into(),
            title: title.unwrap_or("").to_owned(),
            input: Value::Null,
            input_sent: false,
            status: ItemStatus::InProgress,
            output: String::new(),
            output_len: 0,
            output_kept: true,
            error: None,
            paths: Vec::new(),
            started_at_ms: now_ms(),
            started: Instant::now(),
            duration_ms: None,
            edits: Vec::new(),
        });
        self.tools.len() - 1
    }

    pub(crate) fn tool_call(&mut self, tc: &AcpToolCall, out: &mut Vec<Event>) {
        self.close_text(out);
        let id = tc.tool_call_id.0.to_string();
        let i = self.tool_index(&id, Some(&tc.title));
        {
            let t = &mut self.tools[i];
            t.tool = tc.name.clone().unwrap_or_else(|| tool_kind(&tc.kind));
            t.title = tc.title.clone();
            if let Some(v) = &tc.raw_input {
                t.input = v.clone();
            }
            t.paths = tc.locations.iter().map(|l| l.path.display().to_string()).collect();
            t.status = tool_status(&tc.status);
        }
        self.tool_content(i, &tc.content, out);
        self.emit_tool(i, out);
    }

    pub(crate) fn tool_update(&mut self, u: &ToolCallUpdate, out: &mut Vec<Event>) {
        let id = u.tool_call_id.0.to_string();
        let f = &u.fields;
        let i = self.tool_index(&id, f.title.as_deref());
        {
            let t = &mut self.tools[i];
            if let Some(k) = &f.kind {
                if f.name.is_none() && t.tool == "other" {
                    t.tool = tool_kind(k);
                }
            }
            if let Some(n) = &f.name {
                t.tool = n.clone();
            }
            if let Some(title) = &f.title {
                t.title = title.clone();
            }
            if let Some(v) = &f.raw_input {
                t.input = v.clone();
            }
            if let Some(l) = &f.locations {
                t.paths = l.iter().map(|l| l.path.display().to_string()).collect();
            }
            if let Some(s) = &f.status {
                t.status = tool_status(s);
            }
        }
        if let Some(c) = &f.content {
            self.tool_content(i, c, out);
        }
        self.emit_tool(i, out);
    }

    /// A tool's content: its text is the output (deltas for what extends
    /// it), its diffs are file edits.
    fn tool_content(&mut self, i: usize, content: &[ToolCallContent], out: &mut Vec<Event>) {
        let mut text = String::new();
        let mut diffs = Vec::new();
        for c in content {
            match c {
                ToolCallContent::Content(c) => {
                    if let Some(t) = block_text(&c.content) {
                        if !text.is_empty() && !text.ends_with('\n') {
                            text.push('\n');
                        }
                        text.push_str(&t);
                    }
                }
                ToolCallContent::Diff(d) => diffs.push((d.path.display().to_string(), d.old_text.clone(), d.new_text.clone())),
                _ => {}
            }
        }
        let id = self.tools[i].id.clone();
        if !text.is_empty() {
            let t = &self.tools[i];
            let (offset, new_part): (u64, Option<String>) = if t.output_kept && text.starts_with(&t.output) {
                (t.output.len() as u64, Some(text[t.output.len()..].to_owned()))
            } else if t.output_kept {
                // Replaced, not extended: write it again from the start.
                (0, Some(text.clone()))
            } else {
                (t.output_len, None)
            };
            if let Some(part) = new_part {
                let mut events = Vec::new();
                let mut off = offset;
                for p in split_deltas(&part) {
                    events.push(self.delta(&id, ItemDeltaField::Output, off, p));
                    off += p.len() as u64;
                }
                let t = &mut self.tools[i];
                t.output_len = off.max(t.output_len);
                if text.len() <= TOOL_OUTPUT_KEEP_BYTES {
                    t.output = text;
                } else {
                    t.output = String::new();
                    t.output_kept = false;
                }
                out.extend(events);
            }
        }
        for (k, (path, old, new)) in diffs.into_iter().enumerate() {
            let mut h = DefaultHasher::new();
            (&path, &old, &new).hash(&mut h);
            let hash = h.finish();
            let edit_id = format!("{id}:edit:{k}");
            if self.tools[i].edits.iter().any(|e| e.id == edit_id && e.hash == hash) {
                continue;
            }
            let big = old.as_ref().map_or(0, String::len) + new.len() > SNIPPET_MAX_BYTES;
            let status = self.tools[i].status;
            let change = if big {
                let d = diff::unified(&path, old.as_deref(), &new);
                let size = d.len() as u64;
                let item = Item {
                    id: edit_id.clone(),
                    status,
                    body: ItemBody::FileEdit(FileEdit {
                        path: path.clone(),
                        change: FileChange::UnifiedDiff(UnifiedDiff { diff: String::new(), streamed: true, size: Some(size) }),
                    }),
                };
                out.push(self.item(item));
                let mut off = 0u64;
                for p in split_deltas(&d) {
                    out.push(self.delta(&edit_id, ItemDeltaField::Diff, off, p));
                    off += p.len() as u64;
                }
                FileChange::UnifiedDiff(UnifiedDiff { diff: String::new(), streamed: true, size: Some(size) })
            } else {
                let change = FileChange::Snippets(Snippets { old_text: old, new_text: new });
                let item = Item { id: edit_id.clone(), status, body: ItemBody::FileEdit(FileEdit { path: path.clone(), change: change.clone() }) };
                out.push(self.item(item));
                change
            };
            let edits = &mut self.tools[i].edits;
            edits.retain(|e| e.id != edit_id);
            edits.push(EditState { id: edit_id, path, hash, change });
        }
    }

    fn tool_item(t: &ToolState) -> Item {
        let encoded = if t.input.is_null() { 0 } else { serde_json::to_string(&t.input).map(|s| s.len()).unwrap_or(0) };
        let streamed_input = encoded > INPUT_INLINE_MAX_BYTES;
        let (error, error_cut) = match &t.error {
            Some(e) => {
                let (e, cut) = cut_field(e);
                (Some(e), cut)
            }
            None => (None, false),
        };
        Item {
            id: t.id.clone(),
            status: t.status,
            body: ItemBody::ToolCall(ToolCall {
                tool: t.tool.clone(),
                title: t.title.clone(),
                input: if streamed_input { Value::Null } else { t.input.clone() },
                input_streamed: streamed_input,
                input_size: streamed_input.then_some(encoded as u64),
                output: None,
                output_streamed: t.output_len > 0,
                output_size: (t.output_len > 0 && t.status != ItemStatus::InProgress).then_some(t.output_len),
                error,
                error_cut,
                paths: t.paths.clone(),
                started_at_ms: Some(t.started_at_ms),
                duration_ms: t.duration_ms,
            }),
        }
    }

    fn emit_tool(&mut self, i: usize, out: &mut Vec<Event>) {
        {
            let t = &mut self.tools[i];
            if t.status != ItemStatus::InProgress && t.duration_ms.is_none() {
                t.duration_ms = Some(t.started.elapsed().as_millis() as u64);
            }
            if t.status == ItemStatus::Failed && t.error.is_none() && !t.output.is_empty() {
                t.error = Some(t.output.clone());
            }
        }
        let t = &self.tools[i];
        let encoded = if t.input.is_null() { None } else { serde_json::to_string(&t.input).ok() };
        let stream_input = !t.input_sent && encoded.as_ref().is_some_and(|e| e.len() > INPUT_INLINE_MAX_BYTES);
        let item = Self::tool_item(t);
        out.push(self.item(item));
        if stream_input {
            let id = self.tools[i].id.clone();
            let e = encoded.expect("checked");
            let mut off = 0u64;
            for p in split_deltas(&e) {
                out.push(self.delta(&id, ItemDeltaField::Input, off, p));
                off += p.len() as u64;
            }
            self.tools[i].input_sent = true;
        }
    }

    pub(crate) fn plan(&mut self, p: &AcpPlan, out: &mut Vec<Event>) {
        let entries = p
            .entries
            .iter()
            .map(|e| {
                let (content, content_cut) = cut_field(&e.content);
                let status = match e.status {
                    AcpPlanStatus::Completed => PlanEntryStatus::Completed,
                    AcpPlanStatus::InProgress => PlanEntryStatus::InProgress,
                    _ => PlanEntryStatus::Pending,
                };
                PlanEntry { content, content_cut, status }
            })
            .collect();
        let plan = Plan { entries };
        self.plan = Some(plan.clone());
        let item = Item { id: format!("{}:plan", self.prefix), status: self.plan_status, body: ItemBody::Plan(plan) };
        out.push(self.item(item));
    }

    /// The turn is over: every open item settles. Messages and reasoning
    /// are done; a tool still running is `cancelled` when the turn was
    /// interrupted, else `failed`; the plan stands as it is.
    pub(crate) fn settle(&mut self, interrupted: bool, out: &mut Vec<Event>) {
        self.close_text(out);
        let end = if interrupted { ItemStatus::Cancelled } else { ItemStatus::Failed };
        for i in 0..self.tools.len() {
            if self.tools[i].status == ItemStatus::InProgress {
                self.tools[i].status = end;
                self.emit_tool(i, out);
                let edits: Vec<Item> = self.tools[i]
                    .edits
                    .iter()
                    .map(|e| Item { id: e.id.clone(), status: end, body: ItemBody::FileEdit(FileEdit { path: e.path.clone(), change: e.change.clone() }) })
                    .collect();
                for e in edits {
                    out.push(self.item(e));
                }
            }
        }
        if let Some(p) = self.plan.clone() {
            if self.plan_status == ItemStatus::InProgress {
                self.plan_status = ItemStatus::Completed;
                let item = Item { id: format!("{}:plan", self.prefix), status: self.plan_status, body: ItemBody::Plan(p) };
                out.push(self.item(item));
            }
        }
    }

    /// Every item of the scope as it stands, whole where the driver kept the
    /// text (for `snapshot`).
    pub(crate) fn snapshot(&self) -> Vec<Event> {
        let mut out = Vec::new();
        for t in &self.texts {
            out.push(self.item(Self::text_item(t, true)));
        }
        for t in &self.tools {
            let mut item = Self::tool_item(t);
            if let ItemBody::ToolCall(tc) = &mut item.body {
                if t.output_kept && !t.output.is_empty() {
                    tc.output = Some(t.output.clone());
                    tc.output_streamed = false;
                    tc.output_size = Some(t.output_len);
                }
            }
            out.push(self.item(item));
            for e in &t.edits {
                let item = Item { id: e.id.clone(), status: t.status, body: ItemBody::FileEdit(FileEdit { path: e.path.clone(), change: e.change.clone() }) };
                out.push(self.item(item));
            }
        }
        if let Some(p) = &self.plan {
            out.push(self.item(Item { id: format!("{}:plan", self.prefix), status: self.plan_status, body: ItemBody::Plan(p.clone()) }));
        }
        for b in &self.binaries {
            out.push(self.item(b.clone()));
        }
        out
    }

    /// The kind of a tool call this scope knows (for the log of an
    /// auto-answered approval: the kind, never the content).
    pub(crate) fn tool_label(&self, id: &str) -> Option<String> {
        self.tools.iter().find(|t| t.id == id).map(|t| t.tool.clone())
    }

    pub(crate) fn has_tool(&self, id: &str) -> bool {
        self.tools.iter().any(|t| t.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(text: &str) -> ContentChunk {
        serde_json::from_value(serde_json::json!({"content": {"type": "text", "text": text}})).unwrap()
    }

    #[test]
    fn a_run_of_chunks_is_one_streamed_item_settled_with_its_size() {
        let mut items = Items::new(Some("t1".into()), "t1".into());
        let mut out = Vec::new();
        items.message_chunk(&chunk("Hel"), &mut out);
        items.message_chunk(&chunk("lo"), &mut out);
        items.settle(false, &mut out);
        let kinds: Vec<String> = out.iter().map(|e| serde_json::to_value(e).unwrap()["kind"].as_str().unwrap().to_owned()).collect();
        assert_eq!(kinds, ["item", "item_delta", "item_delta", "item"]);
        let last = serde_json::to_value(out.last().unwrap()).unwrap();
        assert_eq!(last["item"]["status"], "completed");
        assert_eq!(last["item"]["body"]["size"], 5);
        assert_eq!(last["item"]["id"], "t1:1");
        assert!(items.agent_text.contains("Hello"));
    }

    #[test]
    fn a_large_edit_is_a_streamed_unified_diff_never_snippets() {
        let mut items = Items::new(Some("t1".into()), "t1".into());
        let old = "a\n".repeat(SNIPPET_MAX_BYTES / 2);
        let new = format!("{old}b\n");
        let tc: AcpToolCall = serde_json::from_value(serde_json::json!({
            "toolCallId": "call-1", "title": "Edit", "kind": "edit", "status": "completed",
            "content": [{"type": "diff", "path": "big.txt", "oldText": old, "newText": new}]
        }))
        .unwrap();
        let mut out = Vec::new();
        items.tool_call(&tc, &mut out);
        let values: Vec<Value> = out.iter().map(|e| serde_json::to_value(e).unwrap()).collect();
        let edit = values.iter().find(|v| v["kind"] == "item" && v["item"]["body"]["kind"] == "file_edit").expect("an edit");
        assert_eq!(edit["item"]["body"]["change"]["kind"], "unified_diff");
        assert_eq!(edit["item"]["body"]["change"]["streamed"], true);
        let diff: String = values.iter().filter(|v| v["kind"] == "item_delta" && v["field"] == "diff").map(|v| v["text"].as_str().unwrap().to_owned()).collect();
        assert!(diff.ends_with("+b\n"), "{}", &diff[diff.len().saturating_sub(40)..]);
        assert!(values.iter().all(|v| serde_json::to_string(v).unwrap().len() < 1024 * 1024), "every event under the link's cap");
    }
}

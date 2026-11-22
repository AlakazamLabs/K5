//! What the pane does to an event before it is numbered and sent, so every
//! event fits the link's limits (k5_agent_link's size rules):
//!
//! - **Cuts.** A tool call's error text and each plan entry's content are
//!   cut with `cut_field` (64 KiB, cut flag set); an approval's detail with
//!   `cut_detail` (4 KiB, `detail_cut`).
//! - **Large text goes as deltas.** An item whose JSON would pass
//!   `MAX_EVENT_BYTES` is sent with its large field empty, `streamed` and
//!   its true `size`, and the text follows as `item_delta` events of at
//!   most [`CHUNK_BYTES`] each (JSON escaping can grow text up to six
//!   times, still under the cap). A delta that is too big is split the
//!   same way.
//! - **A streamed field stops at `MAX_STREAMED_FIELD_BYTES`** (64 MiB):
//!   past it the pane sends no more deltas for that field; the item event
//!   carries the true size.
//!
//! The screen gets the event as the driver reported it; only what goes to
//! the daemon is shaped.

use std::collections::HashMap;

use k5_agent_link::{MAX_EVENT_BYTES, MAX_STREAMED_FIELD_BYTES};
use k5_agent_proto::{
    cut_detail, cut_field, Event, FileChange, Item, ItemBody, ItemDelta, ItemDeltaField, SessionItem, TurnItem,
    UnifiedDiff,
};

/// The most bytes of text in one delta the pane makes.
pub const CHUNK_BYTES: usize = 128 * 1024;
const _: () = assert!(CHUNK_BYTES * 6 + 1024 < MAX_EVENT_BYTES);

#[derive(Default)]
pub struct Shaper {
    /// How far each streamed field has been sent, by (item id, field).
    streamed: HashMap<(String, ItemDeltaField), u64>,
}

impl Shaper {
    pub fn shape(&mut self, event: Event) -> Vec<Event> {
        match event {
            Event::Item(TurnItem { turn_id, item }) => {
                let (item, deltas) = self.item(item, Some(&turn_id));
                let mut out = vec![Event::Item(TurnItem { turn_id, item })];
                out.extend(deltas);
                out
            }
            Event::SessionItem(SessionItem { item }) => {
                let (item, deltas) = self.item(item, None);
                let mut out = vec![Event::SessionItem(SessionItem { item })];
                out.extend(deltas);
                out
            }
            Event::ItemDelta(d) => self.delta(d),
            Event::ApprovalAsked(mut a) => {
                if let Some(detail) = a.detail.take() {
                    let (d, cut) = cut_detail(&detail);
                    a.detail = Some(d);
                    a.detail_cut |= cut;
                }
                vec![Event::ApprovalAsked(a)]
            }
            other => vec![other],
        }
    }

    fn item(&mut self, mut item: Item, turn_id: Option<&str>) -> (Item, Vec<Event>) {
        match &mut item.body {
            ItemBody::ToolCall(t) => {
                if let Some(err) = t.error.take() {
                    let (e, cut) = cut_field(&err);
                    t.error = Some(e);
                    t.error_cut |= cut;
                }
            }
            ItemBody::Plan(p) => {
                for entry in &mut p.entries {
                    let (c, cut) = cut_field(&entry.content);
                    entry.content = c;
                    entry.content_cut |= cut;
                }
            }
            _ => {}
        }
        if k5_agent_link::encoded_len(&Event::SessionItem(SessionItem { item: item.clone() })).unwrap_or(0) + 256 <= MAX_EVENT_BYTES {
            return (item, Vec::new());
        }
        // Too big whole: its large fields go as deltas.
        let mut moved: Vec<(ItemDeltaField, String)> = Vec::new();
        match &mut item.body {
            ItemBody::UserMessage(b) | ItemBody::AgentMessage(b) => {
                let text = std::mem::take(&mut b.text);
                b.streamed = true;
                b.size = Some(text.len() as u64);
                moved.push((ItemDeltaField::Text, text));
            }
            ItemBody::Reasoning(b) => {
                let text = std::mem::take(&mut b.text);
                b.streamed = true;
                b.size = Some(text.len() as u64);
                moved.push((ItemDeltaField::Reasoning, text));
            }
            ItemBody::CommandOutput(c) => {
                let text = std::mem::take(&mut c.output);
                c.streamed = true;
                c.size = Some(text.len() as u64);
                moved.push((ItemDeltaField::Output, text));
            }
            ItemBody::ToolCall(t) => {
                if let Some(out) = t.output.take() {
                    t.output_streamed = true;
                    t.output_size = Some(out.len() as u64);
                    moved.push((ItemDeltaField::Output, out));
                }
                if !t.input.is_null() {
                    let json = serde_json::to_string(&t.input).unwrap_or_default();
                    if json.len() > CHUNK_BYTES {
                        t.input = serde_json::Value::Null;
                        t.input_streamed = true;
                        t.input_size = Some(json.len() as u64);
                        moved.push((ItemDeltaField::Input, json));
                    }
                }
            }
            ItemBody::FileEdit(f) => {
                let diff = match &mut f.change {
                    FileChange::UnifiedDiff(u) => {
                        let d = std::mem::take(&mut u.diff);
                        u.streamed = true;
                        u.size = Some(d.len() as u64);
                        d
                    }
                    FileChange::Snippets(s) => {
                        // A snippet edit too large for one event goes as a
                        // unified diff, which streams.
                        let d = snippets_as_diff(&f.path, s.old_text.as_deref(), &s.new_text);
                        f.change = FileChange::UnifiedDiff(UnifiedDiff { diff: String::new(), streamed: true, size: Some(d.len() as u64) });
                        d
                    }
                };
                moved.push((ItemDeltaField::Diff, diff));
            }
            _ => {}
        }
        let mut deltas = Vec::new();
        for (field, text) in moved {
            deltas.extend(self.delta(ItemDelta {
                item_id: item.id.clone(),
                turn_id: turn_id.map(str::to_owned),
                field,
                offset: 0,
                text,
            }));
        }
        (item, deltas)
    }

    /// Cap and split one delta.
    fn delta(&mut self, d: ItemDelta) -> Vec<Event> {
        let key = (d.item_id.clone(), d.field);
        let cap = MAX_STREAMED_FIELD_BYTES;
        if d.offset >= cap {
            return Vec::new();
        }
        let room = (cap - d.offset) as usize;
        let mut text = d.text;
        if text.len() > room {
            let mut end = room;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
        }
        let reached = d.offset + text.len() as u64;
        let seen = self.streamed.entry(key).or_insert(0);
        *seen = (*seen).max(reached);
        let mut out = Vec::new();
        let mut offset = d.offset;
        let mut rest = text.as_str();
        loop {
            let mut end = rest.len().min(CHUNK_BYTES);
            while !rest.is_char_boundary(end) {
                end -= 1;
            }
            let (piece, tail) = rest.split_at(end);
            out.push(Event::ItemDelta(ItemDelta {
                item_id: d.item_id.clone(),
                turn_id: d.turn_id.clone(),
                field: d.field,
                offset,
                text: piece.to_owned(),
            }));
            offset += piece.len() as u64;
            rest = tail;
            if rest.is_empty() {
                break;
            }
        }
        out
    }
}

fn snippets_as_diff(path: &str, old: Option<&str>, new: &str) -> String {
    let mut d = format!("--- a/{path}\n+++ b/{path}\n");
    if let Some(old) = old {
        for l in old.lines() {
            d.push('-');
            d.push_str(l);
            d.push('\n');
        }
    }
    for l in new.lines() {
        d.push('+');
        d.push_str(l);
        d.push('\n');
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    use k5_agent_proto::{ApprovalAsked, ItemStatus, PlanEntry, PlanEntryStatus, Plan, TextBody, ToolCall, DETAIL_MAX_BYTES, FIELD_MAX_BYTES};

    fn tool(error: Option<String>, output: Option<String>) -> Event {
        Event::Item(TurnItem {
            turn_id: "t1".into(),
            item: Item {
                id: "t1:1".into(),
                status: ItemStatus::Failed,
                body: ItemBody::ToolCall(ToolCall {
                    tool: "bash".into(),
                    title: "run".into(),
                    input: serde_json::json!({"command": "ls"}),
                    input_streamed: false,
                    input_size: None,
                    output,
                    output_streamed: false,
                    output_size: None,
                    error,
                    error_cut: false,
                    paths: vec![],
                    started_at_ms: None,
                    duration_ms: None,
                }),
            },
        })
    }

    #[test]
    fn error_text_plan_entries_and_detail_are_cut() {
        let mut s = Shaper::default();
        let out = s.shape(tool(Some("e".repeat(FIELD_MAX_BYTES + 10)), None));
        let Event::Item(TurnItem { item, .. }) = &out[0] else { panic!() };
        let ItemBody::ToolCall(t) = &item.body else { panic!() };
        assert_eq!(t.error.as_ref().unwrap().len(), FIELD_MAX_BYTES);
        assert!(t.error_cut);

        let plan = Event::Item(TurnItem {
            turn_id: "t1".into(),
            item: Item {
                id: "p".into(),
                status: ItemStatus::InProgress,
                body: ItemBody::Plan(Plan {
                    entries: vec![PlanEntry { content: "p".repeat(FIELD_MAX_BYTES + 1), content_cut: false, status: PlanEntryStatus::Pending }],
                }),
            },
        });
        let out = s.shape(plan);
        let Event::Item(TurnItem { item, .. }) = &out[0] else { panic!() };
        let ItemBody::Plan(p) = &item.body else { panic!() };
        assert!(p.entries[0].content_cut && p.entries[0].content.len() == FIELD_MAX_BYTES);

        let ask = Event::ApprovalAsked(ApprovalAsked {
            request_id: "r".into(),
            turn_id: None,
            item_id: None,
            title: "run?".into(),
            detail: Some("é".repeat(DETAIL_MAX_BYTES)),
            detail_cut: false,
            options: vec![],
            true_stop: false,
        });
        let out = s.shape(ask);
        let Event::ApprovalAsked(a) = &out[0] else { panic!() };
        assert!(a.detail_cut && a.detail.as_ref().unwrap().len() <= DETAIL_MAX_BYTES);
    }

    #[test]
    fn a_large_item_goes_as_a_streamed_item_and_its_deltas() {
        let mut s = Shaper::default();
        let big = "line\n".repeat(MAX_EVENT_BYTES / 5 + 100);
        let out = s.shape(tool(None, Some(big.clone())));
        let Event::Item(TurnItem { item, .. }) = &out[0] else { panic!() };
        let ItemBody::ToolCall(t) = &item.body else { panic!() };
        assert!(t.output.is_none() && t.output_streamed && t.output_size == Some(big.len() as u64));
        let mut joined = String::new();
        for e in &out[1..] {
            let Event::ItemDelta(d) = e else { panic!("{e:?}") };
            assert_eq!(d.offset as usize, joined.len());
            assert_eq!(d.field, ItemDeltaField::Output);
            assert!(k5_agent_link::encoded_len(e).unwrap() <= MAX_EVENT_BYTES);
            joined.push_str(&d.text);
        }
        assert_eq!(joined, big);
        for e in &out {
            assert!(k5_agent_link::encoded_len(e).unwrap() <= MAX_EVENT_BYTES);
        }
        // A small message is left whole.
        let small = Event::Item(TurnItem {
            turn_id: "t".into(),
            item: Item { id: "m".into(), status: ItemStatus::Completed, body: ItemBody::AgentMessage(TextBody { text: "hi".into(), streamed: false, size: None }) },
        });
        assert_eq!(s.shape(small.clone()), vec![small]);
    }

    #[test]
    fn deltas_stop_at_the_streamed_field_cap() {
        let mut s = Shaper::default();
        let d = |offset: u64, text: &str| ItemDelta { item_id: "x".into(), turn_id: None, field: ItemDeltaField::Output, offset, text: text.into() };
        assert_eq!(s.shape(Event::ItemDelta(d(MAX_STREAMED_FIELD_BYTES, "more"))), vec![]);
        let out = s.shape(Event::ItemDelta(d(MAX_STREAMED_FIELD_BYTES - 2, "abcd")));
        let Event::ItemDelta(got) = &out[0] else { panic!() };
        assert_eq!(got.text, "ab");
    }
}

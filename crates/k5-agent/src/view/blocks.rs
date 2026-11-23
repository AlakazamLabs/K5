//! The stream as blocks (§5.0, §5.1, §5.4). Everything the agent
//! reports is shown, nothing summarised or folded by default:
//!
//! - **Finished lines go to scrollback as they arrive.** An item's header
//!   is printed once, then each whole line of its streaming text as soon as
//!   its newline arrives; only the unfinished last line stays live. So a
//!   long streaming output keeps only its tail in the live region.
//! - **A left gutter, one glyph and an indent**, never anything that
//!   depends on the width: `›` your turn, a dim `·` reasoning, `$` a shell
//!   tool, `±` a diff (each line with `+`/`-` in the gutter), the command
//!   name and `›` in blue for a K5 command, `•` any other tool. Its output
//!   stays open below it, indented.
//! - Colours: dim for reasoning, the default for text, blue for K5 lines,
//!   red for errors (the 16 colours only).

use std::collections::HashMap;

use k5_agent_proto::{
    Event, FileChange, Item, ItemBody, ItemDelta, ItemDeltaField, ItemStatus, PlanEntryStatus, TurnEnded, TurnOutcome,
};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::ansi::clean;

pub fn dim() -> Style {
    Style::default().add_modifier(Modifier::DIM)
}
pub fn red() -> Style {
    Style::default().fg(Color::Red)
}
pub fn blue() -> Style {
    Style::default().fg(Color::Blue)
}
pub fn yellow() -> Style {
    Style::default().fg(Color::Yellow)
}
pub fn green() -> Style {
    Style::default().fg(Color::Green)
}

/// The indent under a header.
pub const INDENT: &str = "  ";

/// A line with a gutter glyph.
pub fn gutter(glyph: &'static str, glyph_style: Style, text: String, text_style: Style) -> Line<'static> {
    Line::from(vec![Span::styled(glyph, glyph_style), Span::styled(text, text_style)])
}

struct ItemState {
    item: Item,
    /// Assembled streaming fields.
    fields: HashMap<ItemDeltaField, String>,
    header_printed: bool,
    /// Bytes of the main field already printed as whole lines.
    printed: usize,
}

/// What kind of first line a text block gets.
fn main_field(body: &ItemBody) -> Option<ItemDeltaField> {
    match body {
        ItemBody::UserMessage(_) | ItemBody::AgentMessage(_) => Some(ItemDeltaField::Text),
        ItemBody::Reasoning(_) => Some(ItemDeltaField::Reasoning),
        ItemBody::ToolCall(_) | ItemBody::CommandOutput(_) => Some(ItemDeltaField::Output),
        ItemBody::FileEdit(f) if matches!(f.change, FileChange::UnifiedDiff(_)) => Some(ItemDeltaField::Diff),
        _ => None,
    }
}

/// The inline text of the main field, when the item carries it whole.
fn inline_text(body: &ItemBody) -> Option<&str> {
    match body {
        ItemBody::UserMessage(b) | ItemBody::AgentMessage(b) | ItemBody::Reasoning(b) if !b.streamed => Some(&b.text),
        ItemBody::ToolCall(t) if !t.output_streamed => t.output.as_deref(),
        ItemBody::CommandOutput(c) if !c.streamed => Some(&c.output),
        ItemBody::FileEdit(f) => match &f.change {
            FileChange::UnifiedDiff(u) if !u.streamed => Some(&u.diff),
            _ => None,
        },
        _ => None,
    }
}

fn finished(status: ItemStatus) -> bool {
    !matches!(status, ItemStatus::InProgress)
}

/// The words a shell tool ran, when the call has a `command` input.
pub fn shell_command(input: &serde_json::Value) -> Option<String> {
    match input.get("command")? {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Array(a) => {
            Some(a.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(" "))
        }
        _ => None,
    }
}

/// Is this command line a K5 command (the CLI's name or an alias first)?
pub fn is_k5_command(command: &str) -> bool {
    let first = command.split_whitespace().next().unwrap_or("");
    let base = first.rsplit('/').next().unwrap_or(first);
    base == k2_client::brand::CLI_NAME || k2_client::brand::CLI_ALIASES.contains(&base)
}

/// What the last printed block was, for the blank lines the layout asks
/// for: one before the agent's own text when it follows a tool, a diff or a
/// CLI-name block, and one before each new person turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Last {
    #[default]
    Nothing,
    Person,
    Agent,
    Reasoning,
    /// A tool call, a command's output, a diff or a CLI-name line.
    Tool,
    Note,
}

#[derive(Default)]
pub struct Transcript {
    items: HashMap<String, ItemState>,
    /// Items still in progress, in arrival order (the live region's).
    live: Vec<String>,
    /// Lines waiting to be printed into scrollback.
    out: Vec<Line<'static>>,
    last: Last,
}

fn kind_of(body: &ItemBody) -> Last {
    match body {
        ItemBody::UserMessage(_) => Last::Person,
        ItemBody::AgentMessage(_) => Last::Agent,
        ItemBody::Reasoning(_) => Last::Reasoning,
        _ => Last::Tool,
    }
}

impl Transcript {
    /// Lines to print now, oldest first.
    pub fn take_out(&mut self) -> Vec<Line<'static>> {
        std::mem::take(&mut self.out)
    }

    /// A line straight into scrollback (a note, an error, a local line).
    pub fn print(&mut self, line: Line<'static>) {
        self.out.push(line);
        self.last = Last::Note;
    }

    /// A person's turn (`› …`): one blank line before it, unless nothing
    /// has been printed yet.
    pub fn person(&mut self, lines: Vec<Line<'static>>) {
        if self.last != Last::Nothing {
            self.out.push(Line::default());
        }
        self.out.extend(lines);
        self.last = Last::Person;
    }

    /// One event from the driver, as the driver reported it.
    pub fn on_event(&mut self, event: &Event) {
        match event {
            Event::Item(t) => self.on_item(t.item.clone()),
            Event::SessionItem(s) => self.on_item(s.item.clone()),
            Event::ItemDelta(d) => self.on_delta(d),
            Event::TurnEnded(e) => self.on_turn_ended(e),
            Event::Error(e) => self.out.push(gutter("! ", red(), clean(&e.message), red())),
            _ => {}
        }
    }

    fn on_item(&mut self, item: Item) {
        let id = item.id.clone();
        let st = self.items.entry(id.clone()).or_insert_with(|| ItemState {
            item: item.clone(),
            fields: HashMap::new(),
            header_printed: false,
            printed: 0,
        });
        if let (Some(field), Some(text)) = (main_field(&item.body), inline_text(&item.body)) {
            let have = st.fields.entry(field).or_default();
            if text.len() >= have.len() {
                *have = text.to_owned();
            }
        }
        st.item = item;
        if !finished(st.item.status) && !self.live.contains(&id) {
            self.live.push(id.clone());
        }
        self.advance(&id);
    }

    fn on_delta(&mut self, d: &ItemDelta) {
        let Some(st) = self.items.get_mut(&d.item_id) else {
            // A delta before its item: keep the text for when it comes.
            let mut fields = HashMap::new();
            fields.insert(d.field, d.text.clone());
            self.items.insert(
                d.item_id.clone(),
                ItemState {
                    item: Item {
                        id: d.item_id.clone(),
                        status: ItemStatus::InProgress,
                        body: ItemBody::AgentMessage(Default::default()),
                    },
                    fields,
                    header_printed: false,
                    printed: 0,
                },
            );
            self.live.push(d.item_id.clone());
            self.advance(&d.item_id);
            return;
        };
        let f = st.fields.entry(d.field).or_default();
        let offset = d.offset as usize;
        if offset >= f.len() {
            // In order (or after a lost piece: shown as it comes).
            f.push_str(&d.text);
        } else if offset + d.text.len() > f.len() && f.is_char_boundary(offset) {
            // Overlapping a repeat: keep what is new.
            f.truncate(offset);
            f.push_str(&d.text);
        }
        let id = d.item_id.clone();
        self.advance(&id);
    }

    fn on_turn_ended(&mut self, e: &TurnEnded) {
        // Every item still open is settled by the driver before this; print
        // whatever is left of them, so nothing is lost.
        for id in self.live.clone() {
            if let Some(st) = self.items.get_mut(&id) {
                if finished(st.item.status) {
                    continue;
                }
                st.item.status = ItemStatus::Cancelled;
            }
            self.advance(&id);
        }
        match e.outcome {
            TurnOutcome::Ok => {}
            TurnOutcome::Interrupted => self.out.push(gutter("· ", dim(), "interrupted".into(), dim())),
            TurnOutcome::Failed => {
                let why = e.stop_reason.as_deref().map(|r| format!("the turn failed ({})", clean(r))).unwrap_or_else(|| "the turn failed".into());
                self.out.push(gutter("! ", red(), why, red()));
            }
            TurnOutcome::Refused => self.out.push(gutter("! ", red(), "the agent refused the turn".into(), red())),
        }
    }

    /// Print what is ready of item `id`: its header, its whole lines, and
    /// once it has finished, the rest.
    fn advance(&mut self, id: &str) {
        let Some(st) = self.items.get_mut(id) else { return };
        let field = main_field(&st.item.body);
        let text = field.and_then(|f| st.fields.get(&f)).cloned().unwrap_or_default();
        let done = finished(st.item.status);
        let whole_upto = if done { text.len() } else { text.rfind('\n').map_or(0, |i| i + 1) };
        let has_new = whole_upto > st.printed;
        let kind = kind_of(&st.item.body);
        if !st.header_printed && (has_new || done || header_now(&st.item.body)) {
            if let Some(h) = header(&st.item) {
                self.out.push(h);
                self.last = kind;
            }
            st.header_printed = true;
        }
        if has_new {
            let chunk = &text[st.printed..whole_upto];
            let first_line_of_block = st.printed == 0;
            if first_line_of_block && kind == Last::Agent && self.last == Last::Tool {
                // The agent's own text after a tool block: one blank line.
                self.out.push(Line::default());
            }
            for (i, l) in chunk.split_inclusive('\n').enumerate() {
                let l = l.strip_suffix('\n').unwrap_or(l);
                self.out.push(body_line(&st.item.body, field, l, first_line_of_block && i == 0));
            }
            self.last = kind;
            st.printed = whole_upto;
        }
        if done {
            for l in footer(&st.item) {
                self.out.push(l);
                self.last = kind;
            }
            self.live.retain(|x| x != id);
        }
    }

    /// The live region's share: each item in progress, its header if not
    /// printed yet and its unfinished last line.
    pub fn live_lines(&self) -> Vec<Line<'static>> {
        let mut out = Vec::new();
        for id in &self.live {
            let Some(st) = self.items.get(id) else { continue };
            if !st.header_printed {
                if let Some(mut h) = header(&st.item) {
                    h.spans.push(Span::styled(" …", dim()));
                    out.push(h);
                }
            }
            let field = main_field(&st.item.body);
            let text = field.and_then(|f| st.fields.get(&f)).map(String::as_str).unwrap_or("");
            let tail = &text[st.printed.min(text.len())..];
            if !tail.is_empty() {
                out.push(body_line(&st.item.body, field, tail, st.printed == 0));
            } else if st.header_printed && matches!(st.item.body, ItemBody::ToolCall(_) | ItemBody::CommandOutput(_)) {
                out.push(Line::from(vec![Span::raw(INDENT), Span::styled("running …", dim())]));
            }
        }
        out
    }

    /// Items still in progress.
    pub fn live_count(&self) -> usize {
        self.live.len()
    }
}

/// Bodies whose header goes out at once, before any text (a tool call shows
/// what it runs as soon as it starts).
fn header_now(body: &ItemBody) -> bool {
    matches!(body, ItemBody::ToolCall(_) | ItemBody::CommandOutput(_) | ItemBody::FileEdit(_))
}

/// A non-shell tool's line, after its `•` (the default colour,
/// and the tool's name carries the meaning): "Read src/x.ts". The name,
/// then what it acted on: its first path, else its title when that says
/// more than the name.
fn tool_line(t: &k5_agent_proto::ToolCall) -> String {
    let subject = t
        .paths
        .first()
        .cloned()
        .or_else(|| t.input.get("path").and_then(|p| p.as_str()).map(str::to_owned))
        .or_else(|| (!t.title.is_empty() && t.title != t.tool).then(|| t.title.clone()));
    match subject {
        Some(s) if s.starts_with(&t.tool) => s,
        Some(s) => format!("{} {s}", t.tool),
        None => t.tool.clone(),
    }
}

/// A K5 command's header, `<cli> › <the rest>`: the CLI's name is the
/// marker, so the command's own first word (the name or an alias) is not
/// repeated after it.
fn k5_line(cmd: &str) -> Line<'static> {
    let cmd = clean(cmd);
    let rest = cmd.trim_start().split_once(char::is_whitespace).map_or("", |(_, r)| r.trim_start());
    Line::from(vec![Span::styled(format!("{} › ", k2_client::brand::CLI_NAME), blue()), Span::styled(rest.to_owned(), blue())])
}

fn header(item: &Item) -> Option<Line<'static>> {
    match &item.body {
        ItemBody::ToolCall(t) => Some(match shell_command(&t.input) {
            Some(cmd) if is_k5_command(&cmd) => k5_line(&cmd),
            Some(cmd) => gutter("$ ", Style::default(), clean(&cmd), Style::default()),
            None => gutter("• ", Style::default(), clean(&tool_line(t)), Style::default()),
        }),
        ItemBody::CommandOutput(c) => {
            let cmd = c.command.clone().unwrap_or_default();
            Some(if is_k5_command(&cmd) {
                k5_line(&cmd)
            } else {
                gutter("$ ", Style::default(), clean(&cmd), Style::default())
            })
        }
        ItemBody::FileEdit(f) => Some(gutter("± ", Style::default(), clean(&f.path), Style::default())),
        _ => None,
    }
}

fn body_line(body: &ItemBody, field: Option<ItemDeltaField>, text: &str, first: bool) -> Line<'static> {
    let text = clean(text);
    match (body, field) {
        (ItemBody::UserMessage(_), _) => gutter(if first { "› " } else { INDENT }, Style::default(), text, Style::default()),
        (ItemBody::Reasoning(_), _) => gutter("· ", dim(), text, dim()),
        // The agent's own text: column 0, no glyph.
        (ItemBody::AgentMessage(_), _) => Line::from(Span::raw(text)),
        (_, Some(ItemDeltaField::Diff)) => diff_line(&text),
        _ => gutter(INDENT, Style::default(), text, Style::default()),
    }
}

/// One line of a unified diff, `+`/`-` in the gutter.
fn diff_line(l: &str) -> Line<'static> {
    if l.starts_with("+++") || l.starts_with("---") || l.starts_with("@@") || l.starts_with("diff ") {
        gutter(INDENT, dim(), l.to_owned(), dim())
    } else if let Some(rest) = l.strip_prefix('+') {
        gutter("+ ", green(), rest.to_owned(), green())
    } else if let Some(rest) = l.strip_prefix('-') {
        gutter("- ", red(), rest.to_owned(), red())
    } else {
        gutter(INDENT, Style::default(), l.strip_prefix(' ').unwrap_or(l).to_owned(), Style::default())
    }
}

/// What goes after a finished item: a snippet edit's lines, a plan, an
/// error, an exit code, a binary's type and size.
fn footer(item: &Item) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    match &item.body {
        ItemBody::ToolCall(t) => {
            if let Some(e) = &t.error {
                for l in clean(e).lines() {
                    out.push(gutter("! ", red(), l.to_owned(), red()));
                }
            }
        }
        ItemBody::CommandOutput(c) => {
            if let Some(code) = c.exit_code.filter(|c| *c != 0) {
                out.push(gutter(INDENT, red(), format!("exit {code}"), red()));
            }
        }
        ItemBody::FileEdit(f) => {
            if let FileChange::Snippets(s) = &f.change {
                for l in s.old_text.as_deref().unwrap_or("").lines() {
                    out.push(gutter("- ", red(), clean(l), red()));
                }
                for l in s.new_text.lines() {
                    out.push(gutter("+ ", green(), clean(l), green()));
                }
            }
        }
        ItemBody::Plan(p) => {
            out.push(gutter(INDENT, Style::default(), "Plan".into(), Style::default().add_modifier(Modifier::BOLD)));
            for e in &p.entries {
                let mark = match e.status {
                    PlanEntryStatus::Completed => "[x] ",
                    PlanEntryStatus::InProgress => "[~] ",
                    PlanEntryStatus::Pending => "[ ] ",
                };
                out.push(Line::from(vec![Span::raw(INDENT), Span::raw(mark), Span::raw(clean(&e.content))]));
            }
        }
        ItemBody::Binary(b) => out.push(gutter(INDENT, dim(), format!("[{}, {} bytes]", clean(&b.mime), b.size), dim())),
        _ => {}
    }
    if matches!(item.status, ItemStatus::Failed) && !matches!(&item.body, ItemBody::ToolCall(t) if t.error.is_some()) {
        out.push(gutter("! ", red(), "failed".into(), red()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use k5_agent_proto::{TextBody, ToolCall, TurnItem};

    pub fn text_of(l: &Line<'_>) -> String {
        l.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    fn tool(id: &str, status: ItemStatus, cmd: &str) -> Event {
        Event::Item(TurnItem {
            turn_id: "t1".into(),
            item: Item {
                id: id.into(),
                status,
                body: ItemBody::ToolCall(ToolCall {
                    tool: "bash".into(),
                    title: "Run".into(),
                    input: serde_json::json!({ "command": cmd }),
                    input_streamed: false,
                    input_size: None,
                    output: None,
                    output_streamed: true,
                    output_size: None,
                    error: None,
                    error_cut: false,
                    paths: vec![],
                    started_at_ms: None,
                    duration_ms: None,
                }),
            },
        })
    }

    fn delta(id: &str, field: ItemDeltaField, offset: usize, text: &str) -> Event {
        Event::ItemDelta(ItemDelta { item_id: id.into(), turn_id: Some("t1".into()), field, offset: offset as u64, text: text.into() })
    }

    #[test]
    fn whole_lines_go_to_scrollback_as_they_arrive_and_the_tail_stays_live() {
        let mut t = Transcript::default();
        t.on_event(&tool("c1", ItemStatus::InProgress, "seq 3"));
        let out: Vec<String> = t.take_out().iter().map(text_of).collect();
        assert_eq!(out, vec!["$ seq 3"]);
        t.on_event(&delta("c1", ItemDeltaField::Output, 0, "1\n2\n3"));
        let out: Vec<String> = t.take_out().iter().map(text_of).collect();
        assert_eq!(out, vec!["  1", "  2"]);
        assert_eq!(t.live_lines().iter().map(text_of).collect::<Vec<_>>(), vec!["  3"]);
        t.on_event(&tool("c1", ItemStatus::Completed, "seq 3"));
        let out: Vec<String> = t.take_out().iter().map(text_of).collect();
        assert_eq!(out, vec!["  3"]);
        assert!(t.live_lines().is_empty());
    }

    #[test]
    fn a_k5_command_is_marked_in_blue_and_its_output_stays_open() {
        let mut t = Transcript::default();
        let cmd = format!("{} msg k2 hello", k2_client::brand::CLI_NAME);
        t.on_event(&tool("c1", ItemStatus::InProgress, &cmd));
        let out = t.take_out();
        assert_eq!(text_of(&out[0]), format!("{} › msg k2 hello", k2_client::brand::CLI_NAME), "the CLI's name is not repeated");
        assert_eq!(out[0].spans[0].style.fg, Some(Color::Blue));
        t.on_event(&delta("c1", ItemDeltaField::Output, 0, "{\"ok\":true}\n"));
        assert_eq!(text_of(&t.take_out()[0]), "  {\"ok\":true}");
    }

    #[test]
    fn reasoning_is_dim_with_its_gutter_and_a_message_is_plain() {
        let mut t = Transcript::default();
        t.on_event(&Event::Item(TurnItem {
            turn_id: "t1".into(),
            item: Item { id: "r".into(), status: ItemStatus::Completed, body: ItemBody::Reasoning(TextBody { text: "think\nmore".into(), streamed: false, size: None }) },
        }));
        let out = t.take_out();
        assert_eq!(out.iter().map(text_of).collect::<Vec<_>>(), vec!["· think", "· more"]);
        assert!(out[0].spans[0].style.add_modifier.contains(Modifier::DIM));
        t.on_event(&Event::Item(TurnItem {
            turn_id: "t1".into(),
            item: Item { id: "u".into(), status: ItemStatus::Completed, body: ItemBody::UserMessage(TextBody { text: "do it\nnow".into(), streamed: false, size: None }) },
        }));
        assert_eq!(t.take_out().iter().map(text_of).collect::<Vec<_>>(), vec!["› do it", "  now"]);
    }

    #[test]
    fn a_non_shell_tool_is_a_bullet_with_its_name_and_subject() {
        let mut t = Transcript::default();
        let mut e = tool("r1", ItemStatus::InProgress, "unused");
        if let Event::Item(TurnItem { item, .. }) = &mut e {
            if let ItemBody::ToolCall(c) = &mut item.body {
                c.tool = "Read".into();
                c.title = "Read a file".into();
                c.input = serde_json::json!({"path": "src/x.ts"});
            }
        }
        t.on_event(&e);
        let out = t.take_out();
        assert_eq!(text_of(&out[0]), "• Read src/x.ts");
        assert_eq!(out[0].spans[1].style, Style::default(), "the default colour");
    }

    #[test]
    fn a_diff_has_its_signs_in_the_gutter() {
        let mut t = Transcript::default();
        t.on_event(&Event::Item(TurnItem {
            turn_id: "t1".into(),
            item: Item {
                id: "e".into(),
                status: ItemStatus::Completed,
                body: ItemBody::FileEdit(k5_agent_proto::FileEdit {
                    path: "a.rs".into(),
                    change: FileChange::UnifiedDiff(k5_agent_proto::UnifiedDiff { diff: "@@ -1 +1 @@\n-old\n+new\n same\n".into(), streamed: false, size: None }),
                }),
            },
        }));
        let out: Vec<String> = t.take_out().iter().map(text_of).collect();
        assert_eq!(out, vec!["± a.rs", "  @@ -1 +1 @@", "- old", "+ new", "  same"]);
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    use k5_agent_proto::{TextBody, ToolCall, TurnItem};

    fn text_of(l: &Line<'_>) -> String {
        l.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    fn msg(id: &str, text: &str) -> Event {
        Event::Item(TurnItem {
            turn_id: "t".into(),
            item: Item { id: id.into(), status: ItemStatus::Completed, body: ItemBody::AgentMessage(TextBody { text: text.into(), streamed: false, size: None }) },
        })
    }

    #[test]
    fn the_agents_text_is_at_column_zero_with_a_blank_line_after_a_tool() {
        let mut t = Transcript::default();
        t.person(vec![Line::raw("› go")]);
        t.on_event(&msg("m1", "first words"));
        t.on_event(&Event::Item(TurnItem {
            turn_id: "t".into(),
            item: Item {
                id: "c".into(),
                status: ItemStatus::Completed,
                body: ItemBody::ToolCall(ToolCall {
                    tool: "bash".into(), title: "Run".into(), input: serde_json::json!({"command": "ls"}), input_streamed: false,
                    input_size: None, output: Some("a.rs\n".into()), output_streamed: false, output_size: None, error: None,
                    error_cut: false, paths: vec![], started_at_ms: None, duration_ms: None,
                }),
            },
        }));
        t.on_event(&msg("m2", "after the tool"));
        t.person(vec![Line::raw("› next")]);
        let out: Vec<String> = t.take_out().iter().map(text_of).collect();
        assert_eq!(out, vec!["› go", "first words", "$ ls", "  a.rs", "", "after the tool", "", "› next"]);
    }
}

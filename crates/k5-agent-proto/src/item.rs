//! One item of a session's stream: a message, reasoning, a tool call, a
//! file edit, a plan, a command's output or a binary output. Each `item`
//! event carries the whole item as it stands now, under the same id, until
//! it settles.
//!
//! **Ids.** An item id is unique within the session. When the vendor gives
//! none, the driver mints `<turn_id>:<n>`, counting from 1 within the turn.
//!
//! **Streaming.** A large field that streams (a message's or reasoning's
//! `text`, a tool call's `output` or `input`, a command's `output`, a
//! unified diff) is sent empty on the item, with its `streamed` flag set
//! and the field's true byte length in its `size` once known; its content
//! travels as [`crate::ItemDelta`]s.

use serde::{Deserialize, Serialize};

use crate::is_false;

/// One item, whole.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    /// The item's id, unique within the session.
    pub id: String,
    /// Where the item stands: the one status of the item.
    pub status: ItemStatus,
    /// What the item is.
    pub body: ItemBody,
}

/// Where an item stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemStatus {
    /// Still arriving or running.
    InProgress,
    /// Done.
    Completed,
    /// Ended in failure.
    Failed,
    /// Stopped before it finished.
    Cancelled,
}

/// What an item is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ItemBody {
    /// A message the agent was sent.
    UserMessage(TextBody),
    /// A message the agent wrote.
    AgentMessage(TextBody),
    /// The agent's reasoning, as it reported it.
    Reasoning(TextBody),
    /// A call to one of the agent's own tools.
    ToolCall(ToolCall),
    /// A change to one file.
    FileEdit(FileEdit),
    /// The agent's plan.
    Plan(Plan),
    /// Output from a command the agent ran.
    CommandOutput(CommandOutput),
    /// A binary output (an image, say): its type and size only.
    Binary(Binary),
}

/// The body of a message or reasoning item.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TextBody {
    /// The text, whole; empty when it streams.
    pub text: String,
    /// The text travels as deltas (field `text`, or `reasoning` for a
    /// reasoning item).
    #[serde(default, skip_serializing_if = "is_false")]
    pub streamed: bool,
    /// The text's true length in bytes, once known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

/// One tool call, whole.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    /// The tool's name, as the agent names it.
    pub tool: String,
    /// A short title for a person.
    pub title: String,
    /// The call's input, as the agent sent it; absent when it sent none or
    /// when it streams.
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub input: serde_json::Value,
    /// The input travels as deltas (field `input`, its JSON encoding).
    #[serde(default, skip_serializing_if = "is_false")]
    pub input_streamed: bool,
    /// The input's JSON encoding's true length in bytes, once known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_size: Option<u64>,
    /// The tool's output so far; empty when it streams.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// The output travels as deltas (field `output`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub output_streamed: bool,
    /// The output's true length in bytes, once known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_size: Option<u64>,
    /// The error text, when the call failed. It does not stream: it is cut
    /// to [`crate::FIELD_MAX_BYTES`] ([`crate::cut_field`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The error text was cut to [`crate::FIELD_MAX_BYTES`].
    #[serde(default, skip_serializing_if = "is_false")]
    pub error_cut: bool,
    /// The paths the call touched.
    #[serde(default)]
    pub paths: Vec<String>,
    /// When the call started, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<u64>,
    /// How long it ran, in milliseconds, once it ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

/// The body of a file edit item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEdit {
    /// The file's path, as the agent gave it.
    pub path: String,
    /// The change.
    pub change: FileChange,
}

/// The change in a file edit: old and new text, or a unified diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FileChange {
    /// The old and new text of the part that changed.
    Snippets(Snippets),
    /// A unified diff.
    UnifiedDiff(UnifiedDiff),
}

/// The old and new text of the part of a file that changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snippets {
    /// The text before; absent for a new file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_text: Option<String>,
    /// The text after.
    pub new_text: String,
}

/// A file change as a unified diff.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct UnifiedDiff {
    /// The diff, whole; empty when it streams.
    pub diff: String,
    /// The diff travels as deltas (field `diff`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub streamed: bool,
    /// The diff's true length in bytes, once known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

/// The body of a plan item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    /// The plan's entries, in order.
    pub entries: Vec<PlanEntry>,
}

/// One entry of a plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanEntry {
    /// What the step is, in the agent's words. It does not stream: it is
    /// cut to [`crate::FIELD_MAX_BYTES`] ([`crate::cut_field`]).
    pub content: String,
    /// The content was cut to [`crate::FIELD_MAX_BYTES`].
    #[serde(default, skip_serializing_if = "is_false")]
    pub content_cut: bool,
    /// Where it stands.
    pub status: PlanEntryStatus,
}

/// Where a plan entry stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanEntryStatus {
    /// Not started.
    Pending,
    /// Being worked on.
    InProgress,
    /// Done.
    Completed,
}

/// The body of a command output item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandOutput {
    /// The command line, when the agent gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// The output so far, whole; empty when it streams.
    pub output: String,
    /// The output travels as deltas (field `output`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub streamed: bool,
    /// The output's true length in bytes, once known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// The exit code, once it exited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
}

/// The body of a binary output item: its type and size, never its bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binary {
    /// The media type, as the agent gave it (`image/png`, ...).
    pub mime: String,
    /// The size in bytes.
    pub size: u64,
}

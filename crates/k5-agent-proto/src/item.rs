//! One item of a session's stream: a message, reasoning, a tool call, a
//! file edit, a plan or a command's output. Each `item` event carries the
//! whole item as it stands now, under the same id, until it settles.

use serde::{Deserialize, Serialize};

/// One item, whole.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    /// The item's id, stable while it changes.
    pub id: String,
    /// Where the item stands.
    pub status: ItemStatus,
    /// What the item is.
    pub body: ItemBody,
}

/// Where an item, or a tool call, stands.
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
pub enum ItemBody {
    /// A message the agent was sent.
    UserMessage {
        /// The text, whole.
        text: String,
    },
    /// A message the agent wrote.
    AgentMessage {
        /// The text, whole.
        text: String,
    },
    /// The agent's reasoning, as it reported it.
    Reasoning {
        /// The text, whole.
        text: String,
    },
    /// A call to one of the agent's own tools.
    ToolCall(ToolCall),
    /// A change to one file.
    FileEdit {
        /// The file's path, as the agent gave it.
        path: String,
        /// The change.
        change: FileChange,
    },
    /// The agent's plan.
    Plan {
        /// The plan's entries, in order.
        entries: Vec<PlanEntry>,
    },
    /// Output from a command the agent ran.
    CommandOutput {
        /// The command line, when the agent gave it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<String>,
        /// The output so far, whole.
        output: String,
        /// The exit code, once it exited.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
    },
}

/// One tool call, whole.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    /// The tool's name, as the agent names it.
    pub tool: String,
    /// A short title for a person.
    pub title: String,
    /// The call's input, as the agent sent it.
    #[serde(default)]
    pub input: serde_json::Value,
    /// The tool's output so far.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// The error text, when the call failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The paths the call touched.
    #[serde(default)]
    pub paths: Vec<String>,
    /// When the call started, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<u64>,
    /// How long it ran, in milliseconds, once it ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Where the call stands.
    pub status: ItemStatus,
}

/// The change in a file edit: old and new text, or a unified diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FileChange {
    /// The old and new text of the part that changed.
    Snippets {
        /// The text before; absent for a new file.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        old_text: Option<String>,
        /// The text after.
        new_text: String,
    },
    /// A unified diff.
    UnifiedDiff {
        /// The diff, whole.
        diff: String,
    },
}

/// One entry of a plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanEntry {
    /// What the step is, in the agent's words.
    pub content: String,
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

//! The agent-facing model for driving an AI coding agent's own CLI over its
//! machine protocol (ACP, Codex app-server, Claude's stream mode, ...).
//!
//! A host starts the vendor's CLI in protocol mode through a [`Driver`],
//! one per protocol. The driver turns everything the CLI says into
//! [`Event`]s on an [`EventSink`]. The vendor's CLI stays the harness: the
//! model calls, the loop, its tools and its sign-in are its own.
//!
//! - [`event`]: what a driver reports.
//! - [`item`]: one message, reasoning block, tool call, file edit, plan,
//!   command output or binary output.
//! - [`error`]: the closed list of error kinds.
//! - [`driver`]: the adapter interface and its rules.
//! - [`brief`]: the identity brief, and command lines that may carry it,
//!   kept out of every debug print.
//!
//! **Whole objects for state, deltas for large text.** Each `item`,
//! `session`, turn and approval event carries the whole current object
//! under a stable id, so a replay is safe and a receiver may keep only the
//! newest object per id. A text field that streams travels as
//! [`ItemDelta`]s instead, and its item carries the field empty with
//! `streamed: true` and the true `size` once known.
//!
//! **Wire rules.** Enums that carry data are tagged with `kind` in
//! snake_case; enums that carry none are plain snake_case strings. Unknown
//! fields are ignored. Unknown variants are an error for the one value that
//! carries them, so a host decodes batches element by element. An absent
//! optional field means "none" and is never written as `null`.
//!
//! The adapter interface's shape and the whole-object event model are
//! re-expressed from T3 Code (MIT, Copyright (c) 2026 T3 Tools Inc.); no
//! code was copied. See `NOTICE`.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod brief;
pub mod driver;
pub mod error;
pub mod event;
pub mod item;

pub use brief::{ArgvSummary, IdentityBrief, OptArgvSummary};
pub use driver::{Driver, DriverError, DriverProfile, EventSink, OpenParams, ResumeKind, SignInCommand};
pub use error::ErrorKind;
pub use event::{cut_detail, cut_field, DETAIL_MAX_BYTES, FIELD_MAX_BYTES};
pub use event::{
    Answerer, ApprovalAsked, ApprovalClosed, ApprovalMode, ApprovalOption, ApprovalOptionKind,
    Capabilities, ErrorReport, Event, ItemDelta, ItemDeltaField, ModelInfo, OutcomeSource, RawOpen,
    RawPurpose, SessionInfo, SessionItem, TurnEnded, TurnItem, TurnOutcome, TurnStarted, Usage,
};
pub use item::{
    Binary, CommandOutput, FileChange, FileEdit, Item, ItemBody, ItemStatus, Plan, PlanEntry,
    PlanEntryStatus, Snippets, TextBody, ToolCall, UnifiedDiff,
};

/// For `skip_serializing_if`: a `false` flag is left off the wire.
pub(crate) fn is_false(b: &bool) -> bool {
    !*b
}

/// The README's example, compiled and run by `cargo test --doc`.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;

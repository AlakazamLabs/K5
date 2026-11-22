//! The contract between the k5-agent pane and `k2-daemon`
//! (§3.3, §6, §7, §9).
//!
//! The pane runs a vendor CLI in its protocol mode and speaks to the daemon
//! with short requests over the session's socket. Everything that crosses
//! between the two is defined here, once:
//!
//! - [`launch`]: the `k5-agent run` command line and the [`LaunchSpec`]
//!   the daemon hands the pane in hello.
//! - [`link`]: the `/pane/*` route bodies, [`Numbered`], [`PaneRunId`] and
//!   the link's limits.
//! - [`event`]: what the pane reports. Each event carries the whole current
//!   object, never a change to it, so a replay is safe.
//! - [`item`]: one message, tool call, file edit, plan or command output.
//! - [`command`]: what the daemon asks of the pane, and the pane's answer.
//! - [`delivery`]: the exact state of one delivery, stored as TEXT.
//! - [`error`]: the closed list of error kinds.
//! - [`driver`]: the pane's adapter interface, one adapter per protocol.
//!
//! **Wire rules.** Enums that carry data are tagged with `kind` in
//! snake_case; enums that carry none are plain snake_case strings. Unknown
//! fields are ignored, so either side may add one. Unknown variants are an
//! error, so neither side guesses at a kind it does not know. An absent
//! optional field means "none" and is never written as `null`.
//!
//! No I/O and no async runtime: the crate depends on `serde` and
//! `serde_json` only. Big text stays a plain `String`; the daemon, not this
//! crate, does the cutting.
//!
//! The adapter interface's shape and the whole-object event model are
//! re-expressed from T3 Code (MIT, Copyright (c) 2026 T3 Tools Inc.); no
//! code was copied. See `NOTICE.md`.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod command;
pub mod delivery;
pub mod driver;
pub mod error;
pub mod event;
pub mod item;
pub mod launch;
pub mod link;

pub use command::{AckResult, Command, DeliverySource};
pub use delivery::{DeliveryState, ParseDeliveryStateError};
pub use driver::{Driver, DriverError, EventSink, OpenParams};
pub use error::ErrorKind;
pub use event::{
    Answerer, ApprovalAsked, ApprovalClosed, ApprovalOption, Capabilities, Event, OutcomeSource,
    SessionInfo, TurnEnded, TurnOutcome, Usage,
};
pub use item::{FileChange, Item, ItemBody, ItemStatus, PlanEntry, PlanEntryStatus, ToolCall};
pub use launch::{LaunchArgs, LaunchArgsError, LaunchSpec};
pub use link::{
    AckRequest, ApprovalMode, CommandsResponse, EventsRequest, EventsResponse, HelloRequest,
    HelloResponse, Numbered, PaneRunId, SessionSettings,
};

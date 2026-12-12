//! What a Thread key names: a workspace's own conversation, or a Thread
//! that belongs to something else (a ticket, a project, a Grok Bot, an
//! import, a Voice & Chat only login). Read from the key's prefix alone.
//!
//! [`kind_of`] reads any prefix it doesn't know as [`KeyKind::Workspace`],
//! so code that builds a new kind of Thread conversation id adds a `KeyKind` variant here
//! and a read-back assert (its built key read back as that kind) in the
//! same change.

use super::{project, ticket, transfer, voice_chat};
use crate::external_agents::collect;

/// The kind of conversation a Thread key names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    /// A workspace's own conversation: its pinned chat, a tab's or a
    /// sidecar's, keyed by the vendor's session id or the pane's key.
    Workspace,
    /// A ticket's discussion (`ticket:<id>`).
    Ticket,
    /// A project's chat (`project:<group id>`).
    Project,
    /// A Grok Bot's collected Thread (`grokbot:<agent id>`).
    GrokBot,
    /// History an import brought in (`import:<id>`), read-only.
    Import,
    /// A Grok Bot's Thread by its address (`gb:<bot name or id>`; any
    /// case, as `collect::parse_addr` reads it).
    GrokBotAddress,
    /// A Voice & Chat only login's own conversation with an agent
    /// (`vc:<project id>:<login>`, its address `vc:<handle>:<login>`).
    VoiceChat,
}

impl KeyKind {
    /// Every kind.
    pub const ALL: [KeyKind; 7] = [
        KeyKind::Workspace,
        KeyKind::Ticket,
        KeyKind::Project,
        KeyKind::GrokBot,
        KeyKind::Import,
        KeyKind::GrokBotAddress,
        KeyKind::VoiceChat,
    ];
}

/// The kind of conversation `key` names, by its prefix (a bare prefix
/// counts as that kind).
pub fn kind_of(key: &str) -> KeyKind {
    let key = key.trim();
    if key.starts_with(ticket::TICKET_PREFIX) {
        KeyKind::Ticket
    } else if key.starts_with(project::PROJECT_PREFIX) {
        KeyKind::Project
    } else if key.starts_with(collect::GROKBOT_PREFIX) {
        KeyKind::GrokBot
    } else if key.starts_with(transfer::IMPORT_KEY_PREFIX) {
        KeyKind::Import
    } else if key.get(..collect::ADDR_PREFIX.len()).is_some_and(|p| p.eq_ignore_ascii_case(collect::ADDR_PREFIX)) {
        KeyKind::GrokBotAddress
    } else if key.starts_with(voice_chat::VC_PREFIX) {
        KeyKind::VoiceChat
    } else {
        KeyKind::Workspace
    }
}

//! A Voice & Chat only login's own conversation with an agent shared with
//! it, kept apart because such a login never reads or writes the agent's
//! own Thread: `vc:<project id>:<login>`. The daemon's routes
//! (`overlay_routes`, `shared_routes`) build and read it from here, so the
//! Thread key kinds (`overlay::key_kind`) can name it.

/// The prefix of a Voice & Chat only conversation's key and address.
pub const VC_PREFIX: &str = "vc:";

/// The conversation id of `login`'s conversation with workspace
/// `project_id`.
pub fn conversation_id(project_id: &str, login: &str) -> String {
    format!("{VC_PREFIX}{project_id}:{login}")
}

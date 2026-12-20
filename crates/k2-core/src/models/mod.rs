//! Custom models (0.47.7): the profile format and its checks
//! ([`profile`]), where profiles are kept ([`store`]), and what K2 does
//! with one when it starts or writes to a session ([`engine`]); the ones K2
//! ships as files ([`shipped`]), the model servers on this computer
//! ([`local`]), the words a profile is told in ([`settings`]), and what a
//! person's yes means ([`review`]).
//!
//! A model is Claude, Codex, Grok or a custom one; a version is the choice
//! inside it. In storage a model is an agent preset (`agent_presets`), and
//! a custom one may have a profile. **Built-in presets never come here**:
//! what they start with and how they are written to is
//! `workspace::provider_resume` and its neighbours, unchanged.

pub mod engine;
pub mod local;
pub mod profile;
pub mod review;
pub mod settings;
pub mod shipped;
pub mod store;

pub use engine::{CustomModel, Level};
pub use profile::{parse, Checked, Problem, Profile};

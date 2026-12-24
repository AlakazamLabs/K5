//! Sew 0.11.13, the pin for K2 0.47.7. 0.11.11 and the older entries stay:
//! upgrade sources and rollback targets; 0.11.12 was never pinned.
//!
//! What 0.11.13 changes: small fixes in the chat server. It is made from 0.11.11
//! and moves Sew's server alone, so everything else in this entry is 0.11.11's:
//! the voice engine, the recorder and the transcriber (below), the speech model,
//! the App kit and DeepFilterNet3 (found through
//! [`SewRelease::parts_version`]). One new feature flag, `recording_answers_v2`; no
//! new config, the same protocol, bundle format and systemd units.
//!
//! Provenance: sew-releases tag v0.11.13. Each row holds the sha256 of that release's
//! tarball for the processor and of the one `sew` program in it. The App kit,
//! the model and the sidecars' files keep v0.11.11's rows and download from there.
//!
//! Migrations: none over 0.11.11 (schema max 1100801, min 30001, 84
//! migrations), so the way back to 0.11.11 or 0.11.9 is the plain rollback. Going back to 0.11.7 or any
//! earlier release crosses 1100801 (`k2 hostchat rollback --accept-data-loss`).

use super::pin_0_11_11::SEW_0_11_11;
use super::{SewArtifact, SewRelease};

/// The Sew 0.11.13 entry of [`super::SEW_RELEASES`].
pub(super) const SEW_0_11_13: SewRelease = SewRelease {
    version: "0.11.13",
    artifacts: &[
        SewArtifact {
            arch: "aarch64",
            triple: "aarch64-unknown-linux-gnu",
            tarball_sha256: "c08684f3ca256438c194876c5c973a00adc4bbd94da752ec3a5a4b52b546ca01",
            binary_sha256: "2bc45166d2d4389cbcb46d8a2ed78b580ef263126d1512d0dc55d958e8050509",
        },
        SewArtifact {
            arch: "x86_64",
            triple: "x86_64-unknown-linux-gnu",
            tarball_sha256: "c66276208497bca40f719f094744b0c9e23ca66ff810ddbf7d0fb8fac071f04c",
            binary_sha256: "78ade756627171a979bf9f9b20ac9fb03f04a1b011e71e99e2064ddb554c268a",
        },
    ],
    ..SEW_0_11_11
};

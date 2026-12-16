//! The third-party notices this daemon carries: the licences of every
//! third-party crate in the Rust programs K2 ships
//! (`scripts/notices/third-party-notices.sh`). Compiled in, so every
//! install has them: the daemon prints them with `--third-party-notices`
//! and serves them at `GET /cli/third-party-notices` (Settings, General),
//! never from a file or the network. k2-ptyd, k2-export, k2-deskd and the
//! pane ship only inside the daemon, so this copy covers them too.
//!
//! The file is `resources/third-party-notices.txt`: k2-node and k5 embed
//! the same bytes, and the bash CLI's `k2 --third-party-notices` runs
//! `k2-daemon --third-party-notices`. Git holds a placeholder there; a
//! release writes the generated list first (Step 1.7), and its release
//! check refuses a daemon that still holds the placeholder. The list is
//! about 3 MB of text, so the binary carries it compressed
//! (scripts/notices/rust/) and decompresses it on first read.

// The notices, as built: the generated list in a release, the placeholder
// in any other build. Stored compressed, read as the file's exact text
// (`TEXT`; `compressed_len`).
include!("../../../scripts/notices/rust/embedded_text.rs");

/// What `GET /cli/third-party-notices` answers it as.
pub const CONTENT_TYPE: &str = "text/plain; charset=utf-8";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_is_plain_text_with_a_last_new_line() {
        assert_eq!(CONTENT_TYPE, "text/plain; charset=utf-8");
        assert!(TEXT.ends_with('\n'), "the file ends with a new line");
        assert!(!TEXT.trim().is_empty());
        assert!(compressed_len() > 31, "the blob has its header and a stream");
    }

    #[test]
    fn the_text_is_the_cli_file_byte_for_byte() {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/third-party-notices.txt");
        assert_eq!(std::fs::read(&file).expect("resources/third-party-notices.txt"), TEXT.as_bytes());
        // Stored compressed: smaller than the text once it is the list.
        if TEXT.len() > 100_000 {
            assert!(compressed_len() < TEXT.len() / 2, "{} compressed bytes for {}", compressed_len(), TEXT.len());
        }
    }

    #[test]
    fn the_route_answers_the_text_as_plain_text() {
        let r = crate::misc_routes::dispatch("/cli/third-party-notices", &std::collections::HashMap::new())
            .expect("GET /cli/third-party-notices is a route");
        assert_eq!((r.status, r.content_type), ("200 OK", CONTENT_TYPE));
        assert_eq!(r.body.as_bytes(), TEXT.as_bytes());
    }
}

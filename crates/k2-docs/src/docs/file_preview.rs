//! The preview of a file whose type is off, for a person ([`super::types`]):
//! a deck's slides, a drawing, a scene's pictures, drawn from the file as it
//! is on disk. No live doc is opened for it, so nobody is shown in one,
//! nothing is written to the file, no version is made, and what the docs
//! store holds of it stays as it is. The answers are the ones the live doc's
//! preview gives, so a client shows them the same way.

use std::sync::Arc;

use k2_daemon_ctx::CliResponse;

use super::caller::refusal;
use super::routes::Call;
use super::target::Target;

/// A file read for its preview.
pub(super) struct FileNow {
    pub bytes: Vec<u8>,
    pub sha256: [u8; 32],
    /// In the place of a doc's version: another number when the content is
    /// another one (48 bits: a client reads it as a plain number).
    pub rev: u64,
}

/// The file as it is now, at most the any-file cap (it may have grown since
/// it was resolved).
pub(super) fn read(c: &Call) -> Result<FileNow, CliResponse> {
    use sha2::{Digest, Sha256};
    let bytes = bytes_of(c.target, super::blob_max_bytes())?;
    let sha256: [u8; 32] = Sha256::digest(&bytes).into();
    let rev = sha256.iter().take(6).fold(0u64, |n, b| (n << 8) | u64::from(*b));
    Ok(FileNow { bytes, sha256, rev: rev.max(1) })
}

fn bytes_of(t: &Target, cap: u64) -> Result<Vec<u8>, CliResponse> {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    std::fs::File::open(&t.abs).and_then(|f| f.take(cap.saturating_add(1)).read_to_end(&mut bytes)).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => refusal("404 Not Found", "file_not_found", format!("no file {}", t.rel)),
        _ => refusal("403 Forbidden", "file_unreadable", format!("{} can't be read on this server: {e}", t.rel)),
    })?;
    match super::target::size_cap(&t.rel, bytes.len() as u64, cap) {
        Ok(()) => Ok(bytes),
        Err(r) => Err(refusal(r.status, r.code, r.message)),
    }
}

/// The two routes a person may ask for such a file ([`super::types::preview_only`]).
pub(super) fn handle(path: &str, rt: &Arc<super::Runtime>, c: &Call) -> CliResponse {
    if path == super::cad::DRAW {
        return super::cad::draw_file(c);
    }
    super::preview::route::handle_file(rt, c)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file that grew past the cap since it was resolved is refused, one
    /// that is gone or that this server may not read says which.
    #[test]
    fn a_preview_reads_no_more_than_the_cap_and_says_why_it_can_not() {
        crate::test_support::with_temp_home(|| {
            let dir = std::path::PathBuf::from(std::env::var_os("HOME").expect("the test's own home"));
            let t = |rel: &str| Target { project_id: "p1".into(), root: dir.clone(), rel: rel.into(), abs: dir.join(rel), tier: super::super::target::tier_now(rel) };
            std::fs::write(dir.join("a.dxf"), b"12345").expect("file");
            assert_eq!(bytes_of(&t("a.dxf"), 5).expect("as large as the cap"), b"12345");
            let refused = |r: Result<Vec<u8>, CliResponse>, code: &str| {
                let r = r.expect_err(code);
                assert!(r.body.contains(&format!("\"{code}\"")), "{code}: {}", r.body);
                r.status
            };
            refused(bytes_of(&t("a.dxf"), 4), "too_large");
            assert_eq!(refused(bytes_of(&t("gone.dxf"), 4), "file_not_found"), "404 Not Found");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(dir.join("a.dxf"), std::fs::Permissions::from_mode(0o000)).expect("closed");
                assert!(std::fs::File::open(dir.join("a.dxf")).is_err(), "the case needs a user who isn't root");
                assert_eq!(refused(bytes_of(&t("a.dxf"), 5), "file_unreadable"), "403 Forbidden");
            }
        });
    }
}

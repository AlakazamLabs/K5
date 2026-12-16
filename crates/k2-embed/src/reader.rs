//! Runtime reader for the Mach-O `__K2EMBED,__payload` section on macOS,
//! with a clean fallback hook for the `include_bytes!` path used on Linux
//! (and explicit fallback builds).

use std::sync::OnceLock;

use crate::format::{decode_helpers, EmbedKind, HelperSet};

/// Return the raw `__K2EMBED,__payload` section mapped into the current
/// macOS process, or `None` when absent (non-macOS, dev builds, or app
/// bundle daemons that run helpers beside the executable).
#[cfg(target_os = "macos")]
pub fn current_process_section() -> Option<&'static [u8]> {
    use std::ffi::{c_char, c_ulong, c_void};

    // Standard libSystem.B.dylib runtime interfaces (`<mach-o/dyld.h>` and
    // `<mach-o/getsect.h>`). `_dyld_get_image_header(0)` returns the main
    // executable's immutable `mach_header_64`, and `getsectiondata` returns
    // the ASLR-slid pointer into `__K2EMBED,__payload` (or null if absent),
    // which stays mapped read-only for the lifetime of the process.
    extern "C" {
        fn _dyld_get_image_header(image_index: u32) -> *const c_void;
        fn getsectiondata(
            mhp: *const c_void,
            segname: *const c_char,
            sectname: *const c_char,
            size: *mut c_ulong,
        ) -> *const u8;
    }

    // SAFETY: Both C symbols are standard macOS libSystem functions; pointers
    // are null-terminated static byte literals and `size` is a valid stack
    // local. When non-null and non-empty, the returned pointer refers to
    // immutable mapped executable segment memory for `'static`.
    unsafe {
        let mhp = _dyld_get_image_header(0);
        if mhp.is_null() {
            return None;
        }
        let mut size: c_ulong = 0;
        let ptr = getsectiondata(
            mhp,
            b"__K2EMBED\0".as_ptr().cast::<c_char>(),
            b"__payload\0".as_ptr().cast::<c_char>(),
            &mut size,
        );
        if ptr.is_null() || size == 0 {
            return None;
        }
        let len = usize::try_from(size).ok()?;
        Some(std::slice::from_raw_parts(ptr, len))
    }
}

/// Non-macOS targets never read a Mach-O `__K2EMBED` section; they keep the
/// existing `include_bytes!` path unchanged.
#[cfg(not(target_os = "macos"))]
pub fn current_process_section() -> Option<&'static [u8]> {
    None
}

/// Decode and SHA-256 verify the current process's `__K2EMBED,__payload`
/// section once (any known format version) and cache the result.
///
/// - `Ok(None)`: section is absent (fall back to `include_bytes!` or sibling).
/// - `Ok(Some(set))`: section is present and every helper verified cleanly.
/// - `Err(msg)`: section is present but corrupt, truncated, hash-mismatched or
///   of an unknown version (callers must fail loudly and never fall back).
pub fn current_process_helpers() -> Result<Option<&'static HelperSet<'static>>, String> {
    static CACHED: OnceLock<Result<Option<HelperSet<'static>>, String>> = OnceLock::new();
    match CACHED.get_or_init(|| match current_process_section() {
        None => Ok(None),
        Some(section) => decode_helpers(section).map(Some).map_err(|e| e.to_string()),
    }) {
        Ok(Some(set)) => Ok(Some(set)),
        Ok(None) => Ok(None),
        Err(err) => Err(err.clone()),
    }
}

/// The helper called `name` from a decoded set, as `(bytes, sha256_hex)`.
/// A present section without that helper is an error, never a fallback.
fn named(set: &HelperSet<'static>, name: &str) -> Result<(&'static [u8], &'static str), String> {
    let entry = set.require(name).map_err(|e| e.to_string())?;
    Ok((entry.bytes, entry.sha256_hex))
}

/// Resolve the helper called `name` from an optional Mach-O section slice,
/// with an `include_bytes!` fallback.
///
/// - When `section` is `Some(bytes)`, it is authoritative: a valid
///   `K2_EMBED_V1` or `K2_EMBED_V2` section holding `name` returns
///   `Ok(Some((payload, sha256_hex)))`; any corruption, hash mismatch, unknown
///   version or missing helper returns `Err(...)` without falling back.
/// - When `section` is `None`, returns `Ok(fallback)`.
pub fn resolve_named_from_section_or_fallback(
    section: Option<&'static [u8]>,
    fallback: Option<(&'static [u8], &'static str)>,
    name: &str,
) -> Result<Option<(&'static [u8], &'static str)>, String> {
    match section {
        Some(raw) => {
            let set = decode_helpers(raw).map_err(|e| e.to_string())?;
            named(&set, name).map(Some)
        }
        None => Ok(fallback),
    }
}

/// [`resolve_named_from_section_or_fallback`] for `k2-ptyd` or `k2-export`
/// (the pair's own signature).
pub fn resolve_from_section_or_fallback(
    section: Option<&'static [u8]>,
    fallback: Option<(&'static [u8], &'static str)>,
    kind: EmbedKind,
) -> Result<Option<(&'static [u8], &'static str)>, String> {
    resolve_named_from_section_or_fallback(section, fallback, kind.name())
}

/// Resolve the helper called `name` from the current process's Mach-O
/// `__K2EMBED,__payload` section (on macOS), falling back to
/// `compile_time_fallback` (`include_bytes!`) when the section is absent.
pub fn resolve_current_named_or_fallback(
    compile_time_fallback: Option<(&'static [u8], &'static str)>,
    name: &str,
) -> Result<Option<(&'static [u8], &'static str)>, String> {
    match current_process_helpers()? {
        Some(set) => named(set, name).map(Some),
        None => Ok(compile_time_fallback),
    }
}

/// [`resolve_current_named_or_fallback`] for `k2-ptyd` or `k2-export`
/// (the pair's own signature).
pub fn resolve_current_or_fallback(
    compile_time_fallback: Option<(&'static [u8], &'static str)>,
    kind: EmbedKind,
) -> Result<Option<(&'static [u8], &'static str)>, String> {
    resolve_current_named_or_fallback(compile_time_fallback, kind.name())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::{encode_v1, sha256_hex};

    #[test]
    fn section_wins_when_present_and_fallback_used_when_absent() {
        let ptyd: &'static [u8] = Box::leak(vec![0x12u8; 4200].into_boxed_slice());
        let export: &'static [u8] = Box::leak(vec![0x34u8; 4300].into_boxed_slice());
        let section: &'static [u8] = Box::leak(encode_v1(ptyd, export).expect("encode").into_boxed_slice());
        let fallback_bytes: &'static [u8] = b"fallback";
        let fallback = Some((fallback_bytes, "deadbeef"));

        let got_ptyd = resolve_from_section_or_fallback(Some(section), fallback, EmbedKind::Ptyd)
            .expect("valid section")
            .expect("present");
        assert_eq!(got_ptyd.0, ptyd);
        assert_eq!(got_ptyd.1, sha256_hex(ptyd));

        let got_export = resolve_from_section_or_fallback(Some(section), None, EmbedKind::Export)
            .expect("valid section")
            .expect("present");
        assert_eq!(got_export.0, export);
        assert_eq!(got_export.1, sha256_hex(export));

        // Section absent: falls back cleanly.
        assert_eq!(
            resolve_from_section_or_fallback(None, fallback, EmbedKind::Ptyd).expect("fallback"),
            fallback
        );
        assert_eq!(resolve_from_section_or_fallback(None, None, EmbedKind::Export).expect("none"), None);
    }

    #[test]
    fn corrupt_section_fails_loudly_without_falling_back() {
        let bad: &'static [u8] = b"K2_EMBED_V1\0corrupted";
        let fallback: Option<(&'static [u8], &'static str)> = Some((b"fallback", "abcd"));
        let err = resolve_from_section_or_fallback(Some(bad), fallback, EmbedKind::Ptyd)
            .expect_err("corrupt section must fail loudly");
        assert!(err.contains("truncated"), "unexpected error: {err}");
    }

    #[test]
    fn v2_section_serves_every_named_helper_and_old_callers() {
        use crate::format::{encode_helpers, NAME_EXPORT, NAME_PTYD};
        let ptyd: &'static [u8] = Box::leak(vec![0x12u8; 4200].into_boxed_slice());
        let export: &'static [u8] = Box::leak(vec![0x34u8; 4300].into_boxed_slice());
        let pane: &'static [u8] = Box::leak(vec![0x56u8; 4400].into_boxed_slice());
        let section: &'static [u8] = Box::leak(
            encode_helpers(&[(NAME_PTYD, ptyd), (NAME_EXPORT, export), ("k5-agent", pane)])
                .expect("encode v2")
                .into_boxed_slice(),
        );
        assert_eq!(&section[0..12], crate::format::MAGIC_V2);
        let fallback: Option<(&'static [u8], &'static str)> = Some((b"fallback", "deadbeef"));

        // By kind: the two-helper callers.
        let got = resolve_from_section_or_fallback(Some(section), fallback, EmbedKind::Ptyd).unwrap().unwrap();
        assert_eq!(got.0, ptyd);
        assert_eq!(got.1, sha256_hex(ptyd));
        let got = resolve_from_section_or_fallback(Some(section), fallback, EmbedKind::Export).unwrap().unwrap();
        assert_eq!(got.0, export);
        // The new helper, by name.
        let got = resolve_named_from_section_or_fallback(Some(section), fallback, "k5-agent").unwrap().unwrap();
        assert_eq!(got.0, pane);
        assert_eq!(got.1, sha256_hex(pane));
        // A present section without the helper fails loudly, never falls back.
        let err = resolve_named_from_section_or_fallback(Some(section), fallback, "k2-deskd")
            .expect_err("missing helper must fail loudly");
        assert!(err.contains("no k2-deskd helper"), "got: {err}");
        // A V1 section has no k5-agent: loud, not the fallback.
        let v1: &'static [u8] = Box::leak(encode_v1(ptyd, export).unwrap().into_boxed_slice());
        assert!(resolve_named_from_section_or_fallback(Some(v1), fallback, "k5-agent").is_err());
        assert_eq!(resolve_named_from_section_or_fallback(Some(v1), None, NAME_EXPORT).unwrap().unwrap().0, export);
        // Absent section: fallback.
        assert_eq!(resolve_named_from_section_or_fallback(None, fallback, "k5-agent").unwrap(), fallback);
        // A tampered V2 section fails loudly.
        let mut bad = section.to_vec();
        let n = bad.len();
        bad[n - 200] ^= 0x01;
        let bad: &'static [u8] = Box::leak(bad.into_boxed_slice());
        let err = resolve_from_section_or_fallback(Some(bad), fallback, EmbedKind::Ptyd).expect_err("tampered");
        assert!(err.contains("SHA-256 mismatch"), "got: {err}");
    }
}

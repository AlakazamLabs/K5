//! What a browser may do with a stored object's bytes.
//!
//! An App's users choose an object's type when they upload it, and the
//! object is served on the App's own address. So:
//!
//! - every storage answer says `X-Content-Type-Options: nosniff`
//!   (`storage_door::head_text`): the bytes are only ever what their type
//!   says;
//! - an object of a type a browser runs as a page ([`runs_as_a_page`]:
//!   HTML, SVG, any XML, or a type it can't read) also says
//!   [`SANDBOX`]: opened by itself, the page runs no scripts and is not the
//!   App's origin. The same SVG in an `<img>` shows as before;
//! - images, PDF, video, audio, fonts and downloads get no sandbox (it would
//!   stop a browser's PDF viewer).
//!
//! supabase-js labels an upload given as plain bytes `text/plain`, and with
//! `nosniff` a browser refuses such a script or stylesheet, and on another
//! origin such an image or sound. So an object stored as `text/plain` or
//! `application/octet-stream` is answered as ([`served_type`]):
//! - the image, sound or video its first bytes are, whatever its name: media
//!   never runs;
//! - a script or stylesheet when its name says so ([`CODE`]), and only when
//!   the bucket takes that type: a bucket for plain text only never serves
//!   code.
//!
//! None of them runs as a page.

/// The header for an object a browser would run as a page.
pub const SANDBOX: (&str, &str) = ("Content-Security-Policy", "sandbox");

/// How many leading bytes [`served_type`] looks at.
pub const PEEK: usize = 16;

/// A character an HTTP token (one half of a media type) may hold.
fn token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

/// `type/subtype` in lower case, without parameters; `None` when a browser
/// can't read one.
fn essence(v: &str) -> Option<String> {
    let e = v.split(';').next().unwrap_or("").trim_matches([' ', '\t']).to_ascii_lowercase();
    let (top, sub) = e.split_once('/')?;
    let token = |s: &str| !s.is_empty() && s.bytes().all(token_char);
    (token(top) && token(sub)).then_some(e)
}

/// Would a browser that opens this type by itself run it as a page? A type
/// it can't read (empty, misspelt, with control characters) counts: then
/// the browser guesses. So does a list that holds one, as browsers read a
/// `Content-Type` with commas in it.
pub fn runs_as_a_page(content_type: &str) -> bool {
    if content_type.bytes().any(|b| b != b'\t' && (b.is_ascii_control() || !b.is_ascii())) {
        return true;
    }
    let page = |e: &str| {
        let (top, sub) = e.split_once('/').unwrap_or((e, ""));
        sub == "html"
            || sub == "xhtml"
            || sub == "xml"
            || sub == "xsl"
            || sub.ends_with("+xml")
            || top == "multipart"
            || e == "message/rfc822"
            || matches!(e, "*/*" | "unknown/unknown" | "application/unknown")
    };
    let mut parts = content_type.split(',');
    let first = essence(parts.next().unwrap_or(""));
    first.is_none_or(|e| page(&e)) || parts.filter_map(essence).any(|e| page(&e))
}

/// The code a name's extension says it is: the type answered first, then
/// the other spellings a bucket may list it by.
const CODE: &[(&str, &[&str])] = &[
    ("js", &["text/javascript; charset=utf-8", "application/javascript"]),
    ("mjs", &["text/javascript; charset=utf-8", "application/javascript"]),
    ("css", &["text/css; charset=utf-8"]),
];

/// Was it stored with no real type (what an upload with none gets)? Only
/// such an object is ever answered as another type.
pub fn untyped(stored: &str) -> bool {
    essence(stored).is_some_and(|e| e == "text/plain" || e == "application/octet-stream")
}

/// The code `name` says it is, by its extension ([`CODE`]).
pub fn code_type(name: &str) -> Option<&'static [&'static str]> {
    let ext = name.rsplit('/').next()?.rsplit_once('.')?.1;
    CODE.iter().find(|(x, _)| x.eq_ignore_ascii_case(ext)).map(|(_, types)| *types)
}

/// The type to answer for the object `name`, stored as `stored`, whose bytes
/// start with `head`, in a bucket that `takes` a type or not: for an
/// [`untyped`] object the media its bytes are, else the code its name says
/// where the bucket takes one of its spellings; else `stored`.
pub fn served_type(stored: &str, name: &str, head: &[u8], takes: &dyn Fn(&str) -> bool) -> String {
    if !untyped(stored) {
        return stored.to_string();
    }
    if let Some(media) = media_type(head) {
        return media.to_string();
    }
    match code_type(name) {
        Some(types) if types.iter().any(|t| takes(t)) => types[0].to_string(),
        _ => stored.to_string(),
    }
}

/// A raster image, video or sound by its first bytes. Never a type that
/// runs: no SVG, HTML or anything else a browser executes.
pub fn media_type(b: &[u8]) -> Option<&'static str> {
    let at = |i: usize, s: &[u8]| b.get(i..i + s.len()) == Some(s);
    if at(0, b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if at(0, b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if at(0, b"GIF87a") || at(0, b"GIF89a") {
        Some("image/gif")
    } else if at(0, b"RIFF") && at(8, b"WEBP") {
        Some("image/webp")
    } else if at(0, b"RIFF") && at(8, b"WAVE") {
        Some("audio/wav")
    } else if at(4, b"ftypavif") || at(4, b"ftypavis") {
        Some("image/avif")
    } else if at(4, b"ftyp") && [b"isom", b"iso2", b"mp41", b"mp42", b"avc1", b"M4V ", b"dash"].iter().any(|brand| at(8, *brand)) {
        Some("video/mp4")
    } else if at(4, b"ftypM4A ") {
        Some("audio/mp4")
    } else if at(4, b"ftypqt  ") {
        Some("video/quicktime")
    } else if at(0, b"\x1a\x45\xdf\xa3") {
        Some("video/webm")
    } else if at(0, b"OggS\0") {
        Some("application/ogg")
    } else if at(0, b"ID3") || (b.first() == Some(&0xff) && matches!(b.get(1), Some(0xfb | 0xf3 | 0xf2))) {
        Some("audio/mpeg")
    } else if at(0, b"fLaC") && matches!(b.get(4), Some(0x00 | 0x80)) {
        Some("audio/flac")
    } else if at(0, b"\0\0\x01\0") {
        Some("image/x-icon")
    } else if at(0, b"BM") && at(6, b"\0\0\0\0") {
        Some("image/bmp")
    } else {
        None
    }
}

#[cfg(test)]
#[path = "storage_headers_tests.rs"]
mod tests;

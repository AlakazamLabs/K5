use super::*;

#[test]
fn what_a_browser_runs_as_a_page() {
    for t in [
        "text/html",
        "TEXT/HTML",
        " text/html ",
        "text/html; charset=utf-8",
        "Text/Html;charset=UTF-8",
        "application/xhtml+xml",
        "image/svg+xml",
        "image/SVG+xml; charset=utf-8",
        "text/xml",
        "application/xml",
        "application/rss+xml",
        "text/xsl",
        "multipart/x-mixed-replace; boundary=x",
        "message/rfc822",
        // What a browser can't read, it guesses.
        "",
        "   ",
        ";",
        "html",
        "text/",
        "/html",
        "text /html",
        "*/*",
        "unknown/unknown",
        "application/unknown",
        "text/html\u{b}",
        "image/png\r\nX: y",
        "image/png\u{e9}",
        // The last one a browser can read wins.
        "image/png, text/html",
        "image/png,image/svg+xml",
    ] {
        assert!(runs_as_a_page(t), "{t:?}");
    }
    for t in [
        "image/png",
        "image/jpeg",
        "image/webp",
        "image/gif",
        "image/avif",
        "image/vnd.microsoft.icon",
        "application/pdf",
        "video/mp4",
        "video/mp4; codecs=\"avc1.42E01E, mp4a.40.2\"",
        "audio/mpeg",
        "font/woff2",
        "application/octet-stream",
        "application/zip",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "application/json; charset=utf-8",
        "text/plain",
        "text/plain;charset=UTF-8",
        "text/csv",
        "text/css",
        "text/javascript",
    ] {
        assert!(!runs_as_a_page(t), "{t:?}");
    }
}

fn any(_: &str) -> bool {
    true
}

/// An object stored with no real type is answered as the media its bytes
/// are, whatever its name and its bucket; with a real type, as stored.
#[test]
fn media_stored_without_its_type_is_answered_by_its_bytes() {
    let media: &[(&[u8], &str)] = &[
        (b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR", "image/png"),
        (b"\xff\xd8\xff\xe0\0\x10JFIF\0", "image/jpeg"),
        (b"GIF89a\x01\0\x01\0", "image/gif"),
        (b"RIFF\x24\0\0\0WEBPVP8 ", "image/webp"),
        (b"RIFF\x24\0\0\0WAVEfmt ", "audio/wav"),
        (b"\0\0\0\x1cftypavif\0\0\0\0", "image/avif"),
        (b"BM\x36\0\0\0\0\0\0\0\x36\0", "image/bmp"),
        (b"\0\0\x01\0\x01\0\x10\x10", "image/x-icon"),
        (b"\0\0\0\x20ftypisom\0\0\x02\0", "video/mp4"),
        (b"\0\0\0\x14ftypqt  \0\0\0\0", "video/quicktime"),
        (b"\0\0\0\x20ftypM4A \0\0\0\0", "audio/mp4"),
        (b"\x1a\x45\xdf\xa3\x01\0\0\0", "video/webm"),
        (b"OggS\0\x02\0\0", "application/ogg"),
        (b"ID3\x04\0\0\0\0", "audio/mpeg"),
        (b"\xff\xfb\x90\x64\0\0\0\0", "audio/mpeg"),
        (b"\xff\xf3\x90\x64\0\0\0\0", "audio/mpeg"),
        (b"fLaC\0\0\0\x22", "audio/flac"),
    ];
    for (head, is) in media {
        assert!(head.len() <= PEEK, "{is}: the test looks no further than the door");
        for stored in ["text/plain", "text/plain;charset=UTF-8", "Text/Plain; charset=utf-8", "application/octet-stream"] {
            for name in ["a/b", "photo", "a.txt", "a.png", "a.js"] {
                assert_eq!(served_type(stored, name, head, &none), *is, "{stored} {name}");
            }
        }
        assert!(!runs_as_a_page(is), "{is}");
        for stored in ["image/heic", "text/html", "text/csv", ""] {
            assert_eq!(served_type(stored, "a.png", head, &any), stored, "only an object with no real type: {stored}");
        }
    }
    for text in [&b"hello"[..], b"", b"<html><script>", b"<svg xmlns=", b"%PDF-1.7", b"ID", b"RIFF", b"\0\0\0\x20ftypzzzz", b"BMW cars\nand more", b"fLaC is a format"] {
        assert_eq!(served_type("text/plain;charset=UTF-8", "a/b.txt", text, &any), "text/plain;charset=UTF-8", "{text:?}");
    }
}

fn none(_: &str) -> bool {
    false
}

/// A script or stylesheet stored with no real type is answered as one where
/// the bucket takes it; one stored with a type keeps it.
#[test]
fn a_script_or_stylesheet_with_no_real_type_is_answered_as_one() {
    for stored in ["text/plain;charset=UTF-8", "application/octet-stream"] {
        for (name, is) in [("widget.js", "text/javascript; charset=utf-8"), ("v2/widget.MJS", "text/javascript; charset=utf-8"), ("site.css", "text/css; charset=utf-8")] {
            let t = served_type(stored, name, b"", &any);
            assert_eq!(t, is, "{stored} {name}");
            assert!(!runs_as_a_page(&t));
            assert_eq!(served_type(stored, name, b"", &none), stored, "{name}: a bucket that doesn't take it");
        }
        for name in ["widget.txt", "js", "widget.js.map", "a.js/readme", "a.css.html"] {
            assert_eq!(served_type(stored, name, b"window.x=1", &any), stored, "{name}");
        }
    }
    assert_eq!(served_type("text/html", "a.js", b"<p>", &any), "text/html");
    assert_eq!(served_type("application/javascript", "a.js", b"x", &any), "application/javascript");
}

/// Code only from a bucket that takes it, by any spelling it lists.
#[test]
fn code_only_from_a_bucket_that_takes_it() {
    let bucket = |list: &'static [&'static str]| {
        move |t: &str| {
            let m = t.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
            list.iter().any(|a| a.strip_suffix("/*").map_or(*a == m, |top| m.split('/').next() == Some(top)))
        }
    };
    for list in [&["text/plain"][..], &["text/plain", "application/octet-stream"], &["image/*"]] {
        for name in ["payload.js", "payload.mjs", "a.css"] {
            assert_eq!(served_type("text/plain", name, b"", &bucket(list)), "text/plain", "{list:?} {name}");
        }
    }
    assert_eq!(served_type("text/plain", "a.js", b"", &bucket(&["application/javascript"])), "text/javascript; charset=utf-8");
    assert_eq!(served_type("text/plain", "a.js", b"", &bucket(&["text/javascript"])), "text/javascript; charset=utf-8");
    assert_eq!(served_type("text/plain", "a.css", b"", &bucket(&["text/*"])), "text/css; charset=utf-8");
    // Media needs no bucket.
    assert_eq!(served_type("text/plain", "a.js", b"\x89PNG\r\n\x1a\n", &bucket(&["text/plain"])), "image/png");
}

/// Answering a file as what it is never makes a page of it: HTML, SVG and
/// XML stored without their type stay as stored, whatever their name, and no
/// stored type that didn't run as a page is answered with one that does.
#[test]
fn a_file_stored_without_its_type_never_becomes_a_page() {
    let pages: [&[u8]; 6] = [
        b"<!doctype html><script>1</script>",
        b"<html><body>",
        b"\xef\xbb\xbf<html>",
        b"<svg xmlns='http://www.w3.org/2000/svg'>",
        b"<?xml version='1.0'?><svg>",
        b"GIF89a<script>1</script>",
    ];
    let names = ["page.html", "a.htm", "a.svg", "a.xhtml", "a.xml", "noname", "a.js", "a.png", "a.js.html"];
    for stored in ["text/plain", "text/plain;charset=UTF-8", "application/octet-stream", "image/png", "text/csv", "application/json"] {
        assert!(!runs_as_a_page(stored));
        for name in names {
            for bytes in pages {
                let t = served_type(stored, name, &bytes[..bytes.len().min(PEEK)], &any);
                assert!(!runs_as_a_page(&t), "{stored} {name}: {t}");
                let plain = stored.starts_with("text/plain") || stored == "application/octet-stream";
                let is_gif = bytes.starts_with(b"GIF89a") && plain;
                if !is_gif && !(name == "a.js" && plain) {
                    assert_eq!(t, stored, "{name}: as stored");
                }
            }
        }
    }
}

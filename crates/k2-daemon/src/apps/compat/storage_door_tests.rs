//! The door's parsing, without Postgres: routes, bodies (fixed, chunked,
//! multipart), ranges and heads. The real-Postgres tests drive whole
//! requests (`storage_real_pg.rs`).

use super::*;

fn r(m: &str, p: &str) -> Route {
    route(m, p).unwrap_or_else(|e| panic!("{m} {p}: {e}"))
}

#[test]
fn routes_match_supabase_js_calls() {
    assert_eq!(r("POST", "/object/photos/org1/sub1/p1.jpg"), Route::Object("photos".into(), "org1/sub1/p1.jpg".into()));
    assert_eq!(r("GET", "/object/authenticated/photos/a/b.png"), Route::Object("photos".into(), "a/b.png".into()));
    assert_eq!(r("DELETE", "/object/photos"), Route::Remove("photos".into()));
    assert_eq!(r("POST", "/object/list/photos"), Route::List("photos".into()));
    assert_eq!(r("POST", "/object/move"), Route::Move);
    assert_eq!(r("POST", "/object/copy"), Route::Copy);
    assert_eq!(r("POST", "/object/sign/photos/a/b.png"), Route::SignOne("photos".into(), "a/b.png".into()));
    assert_eq!(r("POST", "/object/sign/photos"), Route::SignMany("photos".into()));
    assert_eq!(r("GET", "/object/sign/photos/a/b.png"), Route::SignedGet("photos".into(), "a/b.png".into()));
    assert_eq!(r("POST", "/object/upload/sign/photos/a.png"), Route::UploadSign("photos".into(), "a.png".into()));
    assert_eq!(r("PUT", "/object/upload/sign/photos/a.png"), Route::UploadSigned("photos".into(), "a.png".into()));
    assert_eq!(r("GET", "/object/public/avatars/u/1.png"), Route::Public("avatars".into(), "u/1.png".into()));
    assert_eq!(r("GET", "/object/info/authenticated/photos/a.png"), Route::Info("photos".into(), "a.png".into()));
    assert_eq!(r("GET", "/object/info/photos/a.png"), Route::Info("photos".into(), "a.png".into()));
    assert_eq!(r("GET", "/bucket"), Route::BucketList);
    assert_eq!(r("POST", "/bucket"), Route::BucketCreate);
    assert_eq!(r("GET", "/bucket/photos"), Route::Bucket("photos".into()));
    assert_eq!(r("POST", "/bucket/photos/empty"), Route::BucketEmpty("photos".into()));
    assert_eq!(r("GET", "/object/photos/a%20b%2Fc.png"), Route::Object("photos".into(), "a b/c.png".into()));
}

#[test]
fn what_v1_doesnt_carry_is_named_never_guessed() {
    assert_eq!(r("POST", "/upload/resumable"), Route::Unsupported("resumable (TUS) upload"));
    assert_eq!(r("GET", "/s3/photos"), Route::Unsupported("the S3 protocol"));
    let e = StorageError::unsupported("the S3 protocol");
    assert_eq!(e.http_status(), 400);
    assert_eq!(e.error, "k2_unsupported");
    assert!(route("GET", "/nope").is_err());
    assert!(route("GET", "/object/photos").is_err(), "a bucket with no path is a remove (DELETE) only");
    assert!(route("GET", "/object/photos/%zz").is_err(), "bad escape");
}

#[test]
fn render_routes_are_supabase_js_transform_calls() {
    // download(path, {transform}), getPublicUrl(path, {transform}), and a
    // createSignedUrl(path, n, {transform}) link.
    assert_eq!(r("GET", "/render/image/authenticated/photos/org1/a.jpg"), Route::RenderAuth("photos".into(), "org1/a.jpg".into()));
    assert_eq!(r("HEAD", "/render/image/authenticated/photos/a.jpg"), Route::RenderAuth("photos".into(), "a.jpg".into()));
    assert_eq!(r("GET", "/render/image/public/avatars/u/1.png"), Route::RenderPublic("avatars".into(), "u/1.png".into()));
    assert_eq!(r("GET", "/render/image/sign/photos/a%20b.jpg"), Route::RenderSigned("photos".into(), "a b.jpg".into()));
    for bad in [("POST", "/render/image/authenticated/photos/a.jpg"), ("GET", "/render/image/other/photos/a.jpg"), ("GET", "/render/image/public/photos"), ("GET", "/render/video/public/v/a.mp4")] {
        let e = route(bad.0, bad.1).expect_err("not a render route");
        assert_eq!(e.body()["statusCode"], "404", "{bad:?}: storage-api's route-not-found, never the full image");
    }
}

#[test]
fn render_downloads_name_the_file_as_storage_api_does() {
    assert_eq!(render_disposition(""), "attachment;");
    assert_eq!(render_disposition("thumb.jpg"), "attachment; filename=thumb.jpg; filename*=UTF-8''thumb.jpg");
    assert_eq!(render_disposition("é \"x\".jpg"), "attachment; filename=_ _x_.jpg; filename*=UTF-8''%C3%A9%20%22x%22.jpg");
}

#[test]
fn heads_and_targets() {
    assert!(is_door("/storage/v1/object/x/y?download"));
    assert!(!is_door("/storage/v10/object"));
    assert!(!is_door("/api/storage/v1/"));
    let raw = "POST /storage/v1/object/b/k HTTP/1.1\r\nHost: a\r\nContent-Length: 4\r\n\r\nBODY";
    let (h, n) = door_head(raw.as_bytes()).expect("door head");
    assert_eq!(&raw.as_bytes()[n..], b"BODY");
    let req = Req::parse(&h).expect("parse");
    assert_eq!((req.method.as_str(), req.path.as_str(), req.h("content-length")), ("POST", "/object/b/k", Some("4")));
    let q = Req::parse("GET /storage/v1/object/sign/b/k?token=a.b.c&download=x%20y.png HTTP/1.1\r\n\r\n").expect("q");
    assert_eq!(q.query.get("token").map(String::as_str), Some("a.b.c"));
    assert_eq!(q.query.get("download").map(String::as_str), Some("x y.png"));
}

#[test]
fn an_answer_head_never_carries_a_line_break_from_a_value() {
    let h = head_text(200, &[("X-Evil".into(), "a\r\nSet-Cookie: x=y".into())], 2);
    assert!(!h.contains("Set-Cookie"), "{h}");
    assert!(h.ends_with("Content-Length: 2\r\nConnection: close\r\n\r\n"));
}

async fn read_body(raw: &[u8], head: &str) -> std::io::Result<Vec<u8>> {
    let req = Req::parse(head).expect("head");
    let mut src = BufReader::new(raw);
    let mut b = Body::new(&mut src, &req);
    let mut out = Vec::new();
    b.read_to_end(&mut out).await?;
    Ok(out)
}

#[tokio::test]
async fn fixed_and_chunked_bodies() {
    let fixed = read_body(b"hello world, and the next request", "PUT /storage/v1/x HTTP/1.1\r\nContent-Length: 11\r\n\r\n").await.expect("fixed");
    assert_eq!(fixed, b"hello world");
    let chunked =
        read_body(b"5\r\nhello\r\n6;ext=1\r\n world\r\n0\r\n\r\n", "PUT /storage/v1/x HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n").await.expect("chunked");
    assert_eq!(chunked, b"hello world");
    let short = read_body(b"abc", "PUT /storage/v1/x HTTP/1.1\r\nContent-Length: 10\r\n\r\n").await;
    assert!(short.is_err(), "a body shorter than its Content-Length is an error, not a short file");
    let cut = read_body(b"5\r\nhel", "PUT /storage/v1/x HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n").await;
    assert!(cut.is_err(), "a cut chunked body is an error");
}

#[tokio::test]
async fn a_chunk_line_split_across_reads_is_kept() {
    // A reader that hands out one byte per read.
    struct Trickle(Vec<u8>, usize);
    impl AsyncRead for Trickle {
        fn poll_read(self: Pin<&mut Self>, _cx: &mut Context<'_>, out: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
            let me = self.get_mut();
            if me.1 < me.0.len() {
                out.put_slice(&me.0[me.1..me.1 + 1]);
                me.1 += 1;
            }
            Poll::Ready(Ok(()))
        }
    }
    let req = Req::parse("PUT /storage/v1/x HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n").expect("head");
    let mut src = BufReader::with_capacity(1, Trickle(b"a\r\n0123456789\r\n0\r\n\r\n".to_vec(), 0));
    let mut b = Body::new(&mut src, &req);
    let mut out = Vec::new();
    b.read_to_end(&mut out).await.expect("trickled");
    assert_eq!(out, b"0123456789");
}

fn multipart(boundary: &str, file: &[u8]) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"cacheControl\"\r\n\r\n3600\r\n").as_bytes());
    v.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"metadata\"\r\n\r\n{{\"k\":\"v\"}}\r\n").as_bytes());
    v.extend_from_slice(
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"\"; filename=\"blob\"\r\nContent-Type: image/jpeg\r\n\r\n").as_bytes(),
    );
    v.extend_from_slice(file);
    v.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    v
}

#[tokio::test]
async fn multipart_like_supabase_js_and_dart() {
    let b = "----WebKitFormBoundary7MA4YWxkTrZu0gW";
    // A file whose bytes hold CRLFs and a near-boundary.
    let mut file = b"\xff\xd8 jpeg \r\n--not-the-boundary \r\n-".to_vec();
    file.extend(std::iter::repeat_n(0xabu8, 200_000));
    let body = multipart(b, &file);
    let mut src: &[u8] = &body;
    let mp = multipart_head(&mut src, b).await.expect("head");
    assert_eq!(mp.fields.get("cacheControl").map(String::as_str), Some("3600"));
    assert_eq!(mp.fields.get("metadata").map(String::as_str), Some("{\"k\":\"v\"}"));
    assert_eq!(mp.file_type.as_deref(), Some("image/jpeg"));
    let mut f = UntilDelim::new(&mut src, mp.delim, mp.carry);
    let mut got = Vec::new();
    f.read_to_end(&mut got).await.expect("file");
    assert_eq!(got.len(), file.len());
    assert_eq!(got, file);

    let mut none: &[u8] = b"--x\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\n1\r\n--x--\r\n";
    let e = multipart_head(&mut none, "x").await.err().expect("no file part");
    assert_eq!(e.code, "NoContentProvided");
    let mut cut: &[u8] = b"--x\r\nContent-Disposition: form-data; name=\"\"; filename=\"f\"\r\n\r\nabc";
    let mp = multipart_head(&mut cut, "x").await.expect("head");
    let mut f = UntilDelim::new(&mut cut, mp.delim, mp.carry);
    assert!(f.read_to_end(&mut Vec::new()).await.is_err(), "no closing boundary is an error, not a short file");
    assert_eq!(boundary("multipart/form-data; boundary=\"abc\"").as_deref(), Some("abc"));
    assert_eq!(boundary("multipart/form-data"), None);
}

#[test]
fn ranges() {
    assert!(matches!(parse_range("bytes=0-9", 100), RangeAsk::Part(0, 9)));
    assert!(matches!(parse_range("bytes=90-", 100), RangeAsk::Part(90, 99)));
    assert!(matches!(parse_range("bytes=-10", 100), RangeAsk::Part(90, 99)));
    assert!(matches!(parse_range("bytes=50-500", 100), RangeAsk::Part(50, 99)));
    assert!(matches!(parse_range("bytes=100-", 100), RangeAsk::Unsatisfiable));
    assert!(matches!(parse_range("bytes=0-1,5-6", 100), RangeAsk::Full));
    assert!(matches!(parse_range("items=0-1", 100), RangeAsk::Full));
    assert_eq!(http_date("2026-11-22T10:00:00.000Z").as_deref(), Some("Sun, 22 Nov 2026 10:00:00 GMT"));
}

/// One object on disk, as the door finds it: its answer's whole head and how
/// many bytes follow, for a request with `extra` header lines.
async fn answered(stored_type: &str, bytes: &[u8], target: &str, extra: &str) -> (String, u64) {
    answered_as(stored_type, "folder/name.bin", None, bytes, target, extra).await
}

/// [`answered`] for an object `name` in a bucket that takes `types`.
async fn answered_as(stored_type: &str, name: &str, types: Option<&[&str]>, bytes: &[u8], target: &str, extra: &str) -> (String, u64) {
    let dir = std::env::temp_dir().join(format!("k2-storage-head-{}", uuid::Uuid::new_v4()));
    let (id, version) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
    let store = ByteStore { root: dir.clone() };
    let path = store.object_path(&id, &version).expect("a path");
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
    std::fs::write(&path, bytes).expect("the bytes");
    let target_db = super::super::storage_pg::PgTarget { host: "127.0.0.1".into(), port: 1, user: "x".into(), password: "x".into(), dbname: "x".into(), most: 1 << 20 };
    let ctx = Ctx { app_id: "a".into(), target: target_db, bytes: store };
    let found = ops::Found {
        id,
        version: Some(version),
        metadata: json!({ "mimetype": stored_type, "eTag": "\"e1\"", "cacheControl": "max-age=60" }),
        updated_at: "2026-01-01T00:00:00Z".into(),
    };
    let req = Req::parse(&format!("GET /storage/v1{target} HTTP/1.1\r\nHost: a\r\n{extra}\r\n")).expect("a request");
    let bucket = ops::BucketInfo { id: "b".into(), public: true, file_size_limit: None, allowed_mime_types: types.map(|l| l.iter().map(|s| s.to_string()).collect()) };
    let out = match file_answer(&ctx, &req, Bucket::Known(&bucket), name, &found).await {
        Ok(Out::File(f)) => (head_text(f.status, &f.headers, f.len), f.len),
        Ok(Out::Answer(a)) => (head_text(a.status, &a.headers, a.body.len() as u64), a.body.len() as u64),
        Err(e) => panic!("{stored_type} {target}: {e}"),
    };
    std::fs::remove_dir_all(&dir).expect("clean up");
    out
}

const NOSNIFF: &str = "\r\nX-Content-Type-Options: nosniff\r\n";
const SANDBOXED: &str = "\r\nContent-Security-Policy: sandbox\r\n";

/// Whole, in part, unchanged or as a download: an object a browser would run
/// as a page is sandboxed on every answer, any other on none, and each says
/// its type is final.
#[tokio::test]
async fn every_answer_for_an_object_carries_its_headers() {
    let asks = [("200 OK", "/object/public/b/k", ""), ("206 Partial Content", "/object/public/b/k", "Range: bytes=0-3\r\n"), ("304 Not Modified", "/object/sign/b/k", "If-None-Match: \"e1\"\r\n"), ("200 OK", "/object/b/k?download=x", "")];
    let body = b"<svg xmlns='http://www.w3.org/2000/svg'><script>1</script></svg>";
    for (stored, page) in [
        ("text/html; charset=utf-8", true),
        ("TEXT/HTML", true),
        ("image/svg+xml", true),
        ("application/xhtml+xml", true),
        ("text/xml", true),
        ("", true),
        ("not a type", true),
        ("image/png", false),
        ("application/pdf", false),
        ("video/mp4", false),
        ("font/woff2", false),
        ("application/octet-stream", false),
        ("text/plain;charset=UTF-8", false),
    ] {
        for (status, target, extra) in asks {
            let (head, _) = answered(stored, body, target, extra).await;
            assert!(head.starts_with(&format!("HTTP/1.1 {status}\r\n")), "{stored}: {head}");
            assert_eq!(head.matches(NOSNIFF).count(), 1, "{stored} {status}: {head}");
            assert_eq!(head.contains(SANDBOXED), page, "{stored} {status}: {head}");
            assert!(head.contains(&format!("\r\nContent-Type: {stored}\r\n")), "the type is as stored: {head}");
            assert!(head.contains("Content-Security-Policy: frame-ancestors 'self'\r\n"), "the framing rule stays: {head}");
        }
    }
}

/// A PNG that was uploaded as plain text is answered as a PNG, whole or in
/// part, with or without a name that says so and whatever the bucket takes,
/// so a page on another origin still shows it.
#[tokio::test]
async fn a_picture_stored_as_plain_text_is_still_shown() {
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR and the rest";
    for (name, types) in [("a/k", None), ("a/k.png", None), ("a/k", Some(&["text/plain"][..]))] {
        for extra in ["", "Range: bytes=10-12\r\n", "If-None-Match: \"e1\"\r\n"] {
            let (head, _) = answered_as("text/plain;charset=UTF-8", name, types, png, "/object/public/b/k", extra).await;
            assert!(head.contains("\r\nContent-Type: image/png\r\n") && !head.contains(SANDBOXED), "{name}: {head}");
        }
    }
}

/// A script stored as plain text loads as one only from a bucket that takes
/// scripts, and a stylesheet stored so loads as one.
#[tokio::test]
async fn code_comes_only_from_a_bucket_that_takes_it() {
    let js = b"fetch('/x')";
    for types in [&["text/plain"][..], &["text/plain", "application/octet-stream"]] {
        let (head, _) = answered_as("text/plain", "u/payload.js", Some(types), js, "/object/public/b/k", "").await;
        assert!(head.contains("\r\nContent-Type: text/plain\r\n") && head.matches(NOSNIFF).count() == 1, "{types:?}: {head}");
    }
    for types in [None, Some(&[][..]), Some(&["text/javascript"][..])] {
        let (head, _) = answered_as("text/plain", "u/payload.js", types, js, "/object/public/b/k", "").await;
        assert!(head.contains("\r\nContent-Type: text/javascript; charset=utf-8\r\n"), "{types:?}: {head}");
    }
    let (head, _) = answered_as("text/plain;charset=UTF-8", "site/app.css", None, b"body{}", "/object/public/b/k", "").await;
    assert!(head.contains("\r\nContent-Type: text/css; charset=utf-8\r\n") && head.matches(NOSNIFF).count() == 1, "{head}");
}

/// The gate's own answers (a suspended App, a cookie) say it too.
#[test]
fn the_gate_s_answers_say_their_type_is_final() {
    let mut a = super::super::http::DoorAnswer::new(503);
    a.headers.push(("Content-Type".into(), "application/json".into()));
    let a = final_type(a);
    assert_eq!(a.headers.iter().filter(|(k, v)| k == "X-Content-Type-Options" && v == "nosniff").count(), 1);
    assert_eq!(final_type(a).headers.iter().filter(|(k, _)| k == "X-Content-Type-Options").count(), 1, "once");
}

#[test]
fn errors_and_json_say_their_type_is_final_too() {
    let a = Answer::err(&StorageError::not_found());
    assert_eq!(head_text(a.status, &a.headers, 0).matches(NOSNIFF).count(), 1);
}

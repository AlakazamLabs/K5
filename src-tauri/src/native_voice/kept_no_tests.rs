//! The desktop keeps a person's no to a recording: which answer
//! [`K2Provider`] sends with a join and a re-join.

use std::time::Duration;

use tauri_plugin_sew_voice::sew_call_client as engine;
use tauri_plugin_sew_voice::ConsentAnswer;

use super::*;

type Seen = tokio::sync::mpsc::UnboundedReceiver<String>;

/// The person's answer in the call, about recording 77.
fn in_call(consent: bool, notice_version: Option<u32>) -> ConsentAnswer {
    serde_json::from_value(json!({"target": "host-1", "room": "room-1", "recording_id": "77", "consent": consent, "notice_version": notice_version}))
        .expect("an answer")
}

fn notice(recording: &str, consent: bool, version: u32) -> Value {
    json!({"recording_id": recording, "consent": consent, "notice_version": version})
}

/// The engine's re-join with the answer it kept.
fn rejoin_with(n: Value) -> JoinRequest {
    request(Some(RejoinReason::AdmitLost)).with_recording_notice(serde_json::from_value(n).expect("Sew's RecordingNotice"))
}

fn confirmed() -> (u16, Value) {
    (200, json!({"ok": true, "recording": sew_recording()}))
}

fn joined() -> (u16, Value) {
    (200, daemon_answer())
}

fn asks() -> (u16, Value) {
    (
        409,
        json!({"error": {"code": "recording_consent_required", "hint": "answer it", "details": consent_details()}}),
    )
}

/// The next request the daemon saw is a join; its `recording_notice`.
async fn join_notice(seen: &mut Seen) -> Option<Value> {
    let got = seen.recv().await.expect("a request");
    assert!(got.starts_with("POST /cli/voice/join "), "{got}");
    sent_body(&got)["join"].get("recording_notice").cloned()
}

async fn consent_sent(seen: &mut Seen) -> Value {
    let got = seen.recv().await.expect("a request");
    assert!(got.starts_with("POST /cli/voice/recording/consent "), "{got}");
    sent_body(&got)["consent"].clone()
}

async fn joins(p: &K2Provider<Table>, req: JoinRequest) {
    p.join(req).await.unwrap_or_else(|e| panic!("the join: {e}"));
}

async fn is_asked(p: &K2Provider<Table>, req: JoinRequest) {
    let e = p.join(req).await.expect_err("the server asks");
    assert!(matches!(e, ProviderError::ConsentRequired(_)), "{e:?}");
}

/// The re-join carries the person's no, every time.
#[tokio::test]
async fn a_no_goes_with_the_rejoin_whether_or_not_it_got_through() {
    let refused = (500, json!({}));
    for (what, answer, arrives) in [
        ("it arrives", confirmed(), true),
        ("the server fails", refused, false),
        ("the reply is lost", (NO_ANSWER, json!(null)), false),
        ("no reply in time", (NEVER, json!(null)), false),
    ] {
        for version in [Some(3141), None] {
            let (base, mut seen) = fake_daemon(vec![answer.clone(), joined(), joined()]).await;
            let mut p = provider_for(&base);
            p.direct = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().expect("client");
            assert_eq!(p.consent(in_call(false, version)).await.is_ok(), arrives, "{what}");
            assert_eq!(consent_sent(&mut seen).await, json!(false), "{what}");
            for _ in 0..2 {
                joins(&p, rejoin_with(notice("77", true, 3141))).await;
                assert_eq!(join_notice(&mut seen).await, Some(notice("77", false, 3141)), "{what}, version {version:?}");
            }
        }
    }
}

/// The server can't be reached at all when the person says no.
#[tokio::test]
async fn a_no_said_while_the_server_is_away_goes_with_the_rejoin() {
    let closed = k2_core::test_env::ClosedPort::new();
    let (base, mut seen) = fake_daemon(vec![joined()]).await;
    let p = provider_for(&format!("http://127.0.0.1:{}", closed.port()));
    p.consent(in_call(false, Some(3141))).await.expect_err("nobody there");
    p.logins.0.lock().expect("table").insert("host-1".into(), login(&base));
    joins(&p, rejoin_with(notice("77", true, 3141))).await;
    assert_eq!(join_notice(&mut seen).await, Some(notice("77", false, 3141)));
}

/// Not surely the same question: the yes stays out and the server asks.
#[tokio::test]
async fn a_yes_to_another_notice_or_an_auto_room_is_left_out() {
    for (what, kept) in [
        ("auto", notice("auto", true, 3141)),
        ("a changed notice", notice("77", true, 3140)),
        ("another recording", notice("78", true, 3141)),
    ] {
        let (base, mut seen) = fake_daemon(vec![confirmed(), asks()]).await;
        let p = provider_for(&base);
        p.consent(in_call(false, Some(3141))).await.unwrap_or_else(|e| panic!("{e}"));
        consent_sent(&mut seen).await;
        is_asked(&p, rejoin_with(kept)).await;
        assert_eq!(join_notice(&mut seen).await, None, "{what}");
    }
}

/// Asked again on a join, the person's new yes goes out with it, and only once.
#[tokio::test]
async fn a_yes_after_the_notice_was_shown_again_counts() {
    let (base, mut seen) = fake_daemon(vec![confirmed(), asks(), joined(), joined()]).await;
    let p = provider_for(&base);
    p.consent(in_call(false, None)).await.unwrap_or_else(|e| panic!("{e}"));
    consent_sent(&mut seen).await;
    is_asked(&p, rejoin_with(notice("auto", true, 3141))).await;
    assert_eq!(join_notice(&mut seen).await, None);
    // The second is a re-join by itself: it carries no yes.
    for want in [Some(notice("77", true, 3141)), None] {
        joins(&p, rejoin_with(notice("77", true, 3141))).await;
        assert_eq!(join_notice(&mut seen).await, want);
    }
}

/// Asked again and answered no again: that no is the one that stands.
#[tokio::test]
async fn a_no_after_the_notice_was_shown_again_stands() {
    let (base, mut seen) = fake_daemon(vec![confirmed(), asks(), joined(), joined()]).await;
    let p = provider_for(&base);
    p.consent(in_call(false, None)).await.unwrap_or_else(|e| panic!("{e}"));
    consent_sent(&mut seen).await;
    is_asked(&p, rejoin_with(notice("auto", true, 3141))).await;
    assert_eq!(join_notice(&mut seen).await, None);
    joins(&p, rejoin_with(notice("77", false, 3141))).await;
    assert_eq!(join_notice(&mut seen).await, Some(notice("77", false, 3141)), "a no is sent as it is");
    joins(&p, rejoin_with(notice("77", true, 3141))).await;
    assert_eq!(join_notice(&mut seen).await, Some(notice("77", false, 3141)));
}

/// In the call, a no answered with a changed notice: the no stands.
#[tokio::test]
async fn a_no_stands_when_the_notice_changed_in_the_call() {
    let (base, mut seen) = fake_daemon(vec![asks(), asks()]).await;
    let p = provider_for(&base);
    p.consent(in_call(false, Some(3140))).await.expect_err("the notice changed");
    consent_sent(&mut seen).await;
    is_asked(&p, rejoin_with(notice("77", true, 3139))).await;
    assert_eq!(join_notice(&mut seen).await, None);
}

/// In the call, only a yes the server confirmed takes the no back.
#[tokio::test]
async fn only_a_confirmed_yes_in_the_call_lifts_the_no() {
    let (base, mut seen) = fake_daemon(vec![(500, json!({})), (500, json!({})), joined(), confirmed(), joined()]).await;
    let p = provider_for(&base);
    p.consent(in_call(false, Some(3141))).await.expect_err("500");
    p.consent(in_call(true, Some(3141))).await.expect_err("500");
    assert_eq!((consent_sent(&mut seen).await, consent_sent(&mut seen).await), (json!(false), json!(true)));
    joins(&p, rejoin_with(notice("77", true, 3141))).await;
    assert_eq!(join_notice(&mut seen).await, Some(notice("77", false, 3141)), "a yes that failed");
    p.consent(in_call(true, Some(3141))).await.unwrap_or_else(|e| panic!("{e}"));
    consent_sent(&mut seen).await;
    joins(&p, rejoin_with(notice("77", true, 3141))).await;
    // The no is lifted, and a re-join by itself carries no yes.
    assert_eq!(join_notice(&mut seen).await, None, "a confirmed yes");
}

/// A yes confirmed only after the person has said no is the older answer.
#[tokio::test]
async fn a_late_confirmation_of_an_earlier_yes_does_not_lift_the_no() {
    let (base, mut seen) = fake_daemon(vec![joined(), joined()]).await;
    let p = provider_for(&base);
    let yes = in_call(true, Some(3141));
    let before = p.answers.sending(&yes);
    p.answers.sending(&in_call(false, Some(3141)));
    p.answers.confirmed(&yes, before);
    joins(&p, rejoin_with(notice("77", true, 3141))).await;
    assert_eq!(join_notice(&mut seen).await, Some(notice("77", false, 3141)), "the no came after that yes");
    let after = p.answers.sending(&yes);
    p.answers.confirmed(&yes, after);
    joins(&p, rejoin_with(notice("77", true, 3141))).await;
    // The no is lifted, and a re-join by itself carries no yes.
    assert_eq!(join_notice(&mut seen).await, None);
}

/// A room that records by itself: a yes to `"auto"` is for the join it was
/// given for. On a later re-join the person is asked, and that answer goes
/// out once too.
#[tokio::test]
async fn a_yes_to_an_auto_room_goes_out_once() {
    let (base, mut seen) = fake_daemon(vec![asks(), joined(), asks(), joined(), joined()]).await;
    let p = provider_for(&base);
    is_asked(&p, request(None)).await;
    assert_eq!(join_notice(&mut seen).await, None);
    let mut first = rejoin_with(notice("auto", true, 3141));
    first.rejoin = None;
    joins(&p, first).await;
    assert_eq!(join_notice(&mut seen).await, Some(notice("auto", true, 3141)), "the answer just given");
    is_asked(&p, rejoin_with(notice("auto", true, 3141))).await;
    assert_eq!(join_notice(&mut seen).await, None, "the engine's own re-join");
    joins(&p, rejoin_with(notice("auto", true, 3141))).await;
    assert_eq!(join_notice(&mut seen).await, Some(notice("auto", true, 3141)), "answered again");
    joins(&p, rejoin_with(notice("auto", true, 3141))).await;
    assert_eq!(join_notice(&mut seen).await, None, "and only once");
}

/// In a room and in a direct call: a yes goes with the join it was given for
/// and with no re-join after it, so the person is asked again after a gap. A no
/// goes with every one.
#[tokio::test]
async fn a_yes_goes_with_the_join_it_was_given_for_and_a_no_with_every_one() {
    for (room, sent_as) in [("room-1", "room"), ("dm:900", "dm")] {
        for consent in [true, false] {
            let what = format!("{room}, {consent}");
            let (base, mut seen) = fake_daemon(vec![asks(), joined(), joined(), joined()]).await;
            let p = provider_for(&base);
            let at = |mut req: JoinRequest| {
                req.room = room.into();
                req
            };
            is_asked(&p, at(request(None))).await;
            let got = seen.recv().await.expect("a request");
            assert!(sent_body(&got).get(sent_as).is_some(), "{got}");
            let mut answered = at(rejoin_with(notice("77", consent, 3141)));
            answered.rejoin = None;
            joins(&p, answered).await;
            assert_eq!(join_notice(&mut seen).await, Some(notice("77", consent, 3141)), "just given: {what}");
            for _ in 0..2 {
                joins(&p, at(rejoin_with(notice("77", consent, 3141)))).await;
                let want = (!consent).then(|| notice("77", false, 3141));
                assert_eq!(join_notice(&mut seen).await, want, "after a gap: {what}");
            }
        }
    }
}

/// The same for a yes given in the call, not to a held join.
#[tokio::test]
async fn a_yes_given_in_the_call_goes_with_no_rejoin() {
    let (base, mut seen) = fake_daemon(vec![confirmed(), asks(), joined()]).await;
    let p = provider_for(&base);
    p.consent(in_call(true, Some(3141))).await.unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(consent_sent(&mut seen).await, json!(true));
    is_asked(&p, rejoin_with(notice("77", true, 3141))).await;
    assert_eq!(join_notice(&mut seen).await, None);
    joins(&p, rejoin_with(notice("77", true, 3141))).await;
    assert_eq!(join_notice(&mut seen).await, Some(notice("77", true, 3141)), "asked again, and answered");
}

/// Two servers: a no on one says nothing about the other.
#[tokio::test]
async fn a_no_is_for_its_own_server() {
    let (base, mut seen) = fake_daemon(vec![confirmed(), joined()]).await;
    let (other, mut other_seen) = fake_daemon(vec![joined()]).await;
    let p = provider_for(&base);
    p.logins.0.lock().expect("table").insert("host-2".into(), login(&other));
    p.consent(in_call(false, Some(3141))).await.unwrap_or_else(|e| panic!("{e}"));
    consent_sent(&mut seen).await;
    let mut there = rejoin_with(notice("77", true, 3141));
    there.target = "host-2".into();
    joins(&p, there).await;
    // The other server's no isn't sent there, and no yes by itself.
    assert_eq!(join_notice(&mut other_seen).await, None);
    joins(&p, rejoin_with(notice("77", true, 3141))).await;
    assert_eq!(join_notice(&mut seen).await, Some(notice("77", false, 3141)));
}

/// A re-join without an answer keeps the no; the person joining anew ends it.
#[tokio::test]
async fn joining_anew_forgets_the_no_and_a_rejoin_does_not() {
    let (base, mut seen) = fake_daemon(vec![confirmed(), joined(), joined(), joined(), joined()]).await;
    let p = provider_for(&base);
    p.consent(in_call(false, Some(3141))).await.unwrap_or_else(|e| panic!("{e}"));
    consent_sent(&mut seen).await;
    joins(&p, request(Some(RejoinReason::CredentialExpired))).await;
    assert_eq!(join_notice(&mut seen).await, None);
    joins(&p, rejoin_with(notice("77", true, 3141))).await;
    assert_eq!(join_notice(&mut seen).await, Some(notice("77", false, 3141)), "after a re-join");
    joins(&p, request(None)).await;
    assert_eq!(join_notice(&mut seen).await, None);
    joins(&p, rejoin_with(notice("77", true, 3141))).await;
    // The no is forgotten, and a re-join by itself carries no yes.
    assert_eq!(join_notice(&mut seen).await, None, "in the new call");
}

// ── the real engine, its connection lost ──

/// Call keys that never get ready: these calls carry no media.
struct NoKeys;

impl engine::e2ee::E2eeProvider for NoKeys {
    fn start(
        &self,
        _: engine::e2ee::E2eeContext,
        _: engine::e2ee::E2eeEvents,
    ) -> engine::BoxFuture<'_, Result<Arc<dyn engine::e2ee::KeySession>, engine::e2ee::E2eeError>> {
        Box::pin(std::future::pending())
    }
}

/// Sew's engine by itself: the person's last answer is no, the connection is
/// lost, and the engine's own re-join carries that no. Where a no means not
/// being in the call, the refusal ends the call, with no further join.
#[tokio::test]
async fn the_real_engines_rejoin_carries_the_no_and_a_refusal_ends_the_call() {
    let media = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let mut answer = daemon_answer();
    answer["join"]["url"] = json!(format!("ws://{}", media.local_addr().expect("addr")));
    answer["join"]["call_credential"]["expires_at"] = json!("2099-01-01T00:00:00Z");
    let mut recording = sew_recording();
    recording["id"] = json!("77");
    recording["channel_id"] = answer["join"]["state"]["channel_id"].clone();
    answer["join"]["recording"] = recording;
    let must_consent = json!({"error": {"code": "recording_consent_required_to_join", "hint": "h", "details": null}});
    let (base, mut seen) = fake_daemon(vec![
        asks(),
        (200, answer),
        (500, json!({})),
        (409, must_consent),
        (500, json!({})),
        (500, json!({})),
    ])
    .await;

    let dir = tempfile::tempdir().expect("temp dir");
    let client = engine::CallClient::new(engine::ClientConfig::new("dev.k2.kept-no-test", dir.path().to_path_buf()), Arc::new(NoKeys));
    let call = client
        .join(Arc::new(provider_for(&base)), request(None))
        .await
        .unwrap_or_else(|e| panic!("held: {e}"));
    assert_eq!(join_notice(&mut seen).await, None);
    call.consent(true, 3141).await.unwrap_or_else(|e| panic!("the yes: {e}"));
    assert_eq!(join_notice(&mut seen).await, Some(notice("77", true, 3141)));
    let (lost, _) = media.accept().await.expect("the engine connects");
    call.withdraw_consent().await.expect_err("the server fails");
    assert_eq!(consent_sent(&mut seen).await, json!(false));

    drop(lost);
    let (mut again, _) = media.accept().await.expect("the engine tries again");
    let mut buf = [0u8; 8192];
    assert!(again.read(&mut buf).await.expect("read") > 0);
    again
        .write_all(b"HTTP/1.1 401 X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        .await
        .expect("write");
    assert_eq!(join_notice(&mut seen).await, Some(notice("77", false, 3141)), "the engine's own re-join");

    let ended =
        || matches!(call.snapshot().state, engine::CallState::Ended { reason: engine::EndReason::Refused(ref c) } if c == "recording_consent_required_to_join");
    for _ in 0..500 {
        if ended() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(ended(), "{:?}", call.snapshot().state);
    tokio::time::sleep(Duration::from_secs(1)).await;
    while let Ok(more) = seen.try_recv() {
        assert!(!more.starts_with("POST /cli/voice/join "), "a join after the refusal: {more}");
    }
}

/// Sew's engine by itself: they agreed, and the connection is lost for good.
/// Its own re-join carries no answer; asked again, the call is held with the
/// notice for the window to show, and their new yes joins.
#[tokio::test]
async fn the_real_engine_asks_again_after_a_gap() {
    let media = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let mut answer = daemon_answer();
    answer["join"]["url"] = json!(format!("ws://{}", media.local_addr().expect("addr")));
    answer["join"]["call_credential"]["expires_at"] = json!("2099-01-01T00:00:00Z");
    let mut recording = sew_recording();
    recording["id"] = json!("77");
    recording["channel_id"] = answer["join"]["state"]["channel_id"].clone();
    answer["join"]["recording"] = recording;
    let (base, mut seen) = fake_daemon(vec![asks(), (200, answer.clone()), asks(), (200, answer)]).await;

    let dir = tempfile::tempdir().expect("temp dir");
    let client = engine::CallClient::new(engine::ClientConfig::new("dev.k2.asked-again-test", dir.path().to_path_buf()), Arc::new(NoKeys));
    let call = client
        .join(Arc::new(provider_for(&base)), request(None))
        .await
        .unwrap_or_else(|e| panic!("held: {e}"));
    assert_eq!(join_notice(&mut seen).await, None);
    call.consent(true, 3141).await.unwrap_or_else(|e| panic!("the yes: {e}"));
    assert_eq!(join_notice(&mut seen).await, Some(notice("77", true, 3141)));

    let (lost, _) = media.accept().await.expect("the engine connects");
    drop(lost);
    let (mut again, _) = media.accept().await.expect("the engine tries again");
    let mut buf = [0u8; 8192];
    assert!(again.read(&mut buf).await.expect("read") > 0);
    again
        .write_all(b"HTTP/1.1 401 X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        .await
        .expect("write");
    assert_eq!(join_notice(&mut seen).await, None, "the engine's own re-join");

    let held = || matches!(call.snapshot().state, engine::CallState::ConsentRequired { .. });
    for _ in 0..500 {
        if held() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(held(), "{:?}", call.snapshot().state);
    let shown = call.snapshot().recording.and_then(|r| r.consent_prompt).expect("the notice to show");
    assert_eq!(shown.notice_version, 3141);
    call.consent(true, 3141).await.unwrap_or_else(|e| panic!("the new yes: {e}"));
    assert_eq!(join_notice(&mut seen).await, Some(notice("77", true, 3141)), "the answer just given");
}

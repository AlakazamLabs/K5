//! The grid socket (`/cli/sessions/grid`) of a session on kessel-term
//! (the `terminal_engine` switch's new engine).
//!
//! `sessions_grid_ws::serve_session_grid_connection` checks the token,
//! finds the session and resolves who is connecting ([`ConnIdentity`]),
//! then hands a kessel-term session here. kessel-term runs the viewer:
//! the attach snapshot, the shared frame emitter, claimer arbitration,
//! k1 ack pacing, the settle fence, resyncs and pins. This adapter gives
//! it the same rights and policy as the classic socket and speaks the same
//! wire both ways:
//!
//! - **Rights** ([`GridAuth`]): a connection may type, claim, pin and get
//!   the clipboard when `connection_may_type` says so (the owner token, a
//!   stream token, a Connect login that may type in this session); the
//!   owner and a stream token start as claimers, a login as a viewer. The
//!   credential is asked again whenever the login store's generation
//!   moves (every frame, one atomic load while nothing moved) and every
//!   5 s; a login whose rights changed is let go (it reconnects with the
//!   new ones).
//! - **Inbound**: the same `{"action":…}` JSON. Before input: a stream
//!   token's input waits while a CLI's folder trust dialog shows
//!   (`trust_prompt`), a person's typing dismisses a finished OSC 7501
//!   hint, the write floor is asked, and input that went in counts as the
//!   client's (`activity_store::note_client_input`).
//! - **Outbound**: grid frames as k1 binary (`proto=k1`) or the same
//!   `{"event","payload"}` JSON; `label_initial`/`label_changed`,
//!   `pin_initial`/`pin_changed`, `mode`, `title`, `bell`, `clipboard`
//!   (1 MiB cap), `input_denied`, `resync_deferred`/`resync_refused`,
//!   then `child_exit` and a close when the program exits.
//! - **Closes**: 4003 when the 5 s check finds the credential gone, 4013
//!   when a frame's check does (or a client frame from a login that lost
//!   this socket's floor), and a plain close after two missed pongs.
//!
//! kessel-term's viewer handle lives on one thread of its own, which
//! waits for its next frame and takes the client's frames from a channel
//! (the socket's task wakes its wait for each one); the socket's task
//! writes what it hands over.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;

use k2_core::log_debug;
use k2_core::session::SessionId;
use k2_core::terminal::kessel_term::{
    AuthRevoked, Authorizer, InputDenyReason, ViewerCapabilities, ViewerHandle, ViewerInbound, ViewerOptions,
    ViewerOutbound, ViewerWaker, WireFormat,
};
use k2_core::terminal::DaemonPtySession;

use crate::sessions_grid_ws::{
    clipboard_frame, connection_may_type, credential_still_authorizes, pin_attribution, send_outbound,
    trust_dialog_holds_input, ConnIdentity, Outbound,
};

/// The liveness ping's period and the deadline for its pong (the classic
/// socket's).
const LIVENESS_PING: Duration = Duration::from_secs(10);
const LIVENESS_DEADLINE: Duration = Duration::from_secs(25);
/// How often the credential is asked again, idle or not.
const AUTH_TICK: Duration = Duration::from_secs(5);
/// The longest the viewer's thread waits for a frame: the socket's task
/// wakes it at once for each client frame and check (`ViewerWaker`), so
/// this only bounds a lost wake.
const VIEWER_POLL: Duration = Duration::from_secs(1);
/// Frames the thread may hand over before it waits for the socket.
const OUTBOUND_QUEUE: usize = 64;

/// What one connection may do in this session, and whether it still may.
pub(crate) struct GridAuth {
    token: String,
    owner_token: String,
    session_id: SessionId,
    identity: ConnIdentity,
    session: Arc<DaemonPtySession>,
    /// The rights at attach. kessel-term fixes a viewer's rights when it
    /// attaches: a change lets it go ([`Authorizer::still_authorized`]).
    caps: ViewerCapabilities,
}

/// The rights `identity` has in `session` now: everything when it may type
/// here (`connection_may_type`, the classic socket's gate for input,
/// claims, pins and the clipboard), nothing but watching otherwise. The
/// owner token and a stream token start as claimers; a login as a viewer.
pub(crate) fn capabilities_of(identity: &ConnIdentity, session: &DaemonPtySession) -> ViewerCapabilities {
    let may = connection_may_type(identity, session);
    ViewerCapabilities {
        initial_claimer: may && matches!(identity, ConnIdentity::Owner | ConnIdentity::StreamToken),
        can_claim: may,
        can_type: may,
        can_pin: may,
        can_clipboard: may,
    }
}

impl Authorizer for GridAuth {
    type Context = ();

    fn capabilities(&self, _: &()) -> ViewerCapabilities {
        self.caps
    }

    fn still_authorized(&self, _: &()) -> Result<(), AuthRevoked> {
        if !credential_still_authorizes(&self.token, &self.owner_token, &self.session_id) {
            return Err(AuthRevoked::new("the credential no longer opens this session"));
        }
        if capabilities_of(&self.identity, &self.session) != self.caps {
            return Err(AuthRevoked::new("this connection's rights in the session changed"));
        }
        Ok(())
    }

    fn auth_generation(&self) -> u64 {
        k2_core::connect_users::auth_generation()
    }
}

/// From the socket's task to the viewer's thread.
enum ToViewer {
    Inbound(ViewerInbound),
    /// The 5 s check.
    CheckAuth,
}

/// From the viewer's thread to the socket's task.
enum FromViewer {
    Frame(ViewerOutbound),
    /// A stream token's input held while a CLI's folder trust dialog shows
    /// (`input_denied` `trust_prompt`, the classic socket's answer).
    TrustPrompt,
    /// Close with this message and stop.
    Close(Message),
}

/// What the viewer's thread knows of the connection besides the handle.
struct ViewerSide {
    identity: ConnIdentity,
    session: Arc<DaemonPtySession>,
    /// The write floor, asked at accept on the request's task (where the
    /// request's login is known), as the classic socket's `try_write` asks
    /// it.
    floor_ok: bool,
    /// The viewer's stored mode, kept from kessel-term's own answers.
    mode_claimer: bool,
    caps: ViewerCapabilities,
}

impl ViewerSide {
    /// One client frame through the handle. Input first passes the checks
    /// the classic socket makes around its write.
    fn inbound(&mut self, h: &mut ViewerHandle<GridAuth>, msg: ViewerInbound) -> Result<Vec<FromViewer>, AuthRevoked> {
        let frames = |out: Vec<ViewerOutbound>| out.into_iter().map(FromViewer::Frame).collect::<Vec<_>>();
        let ViewerInbound::Input(bytes) = msg else {
            let out = h.handle_inbound(msg)?;
            for o in &out {
                if let ViewerOutbound::Mode { claimer, .. } = o {
                    self.mode_claimer = *claimer;
                }
            }
            return Ok(frames(out));
        };
        if !(self.mode_claimer && self.caps.can_type) {
            // kessel-term drops it, and says "viewer" once.
            return h.handle_inbound(ViewerInbound::Input(bytes)).map(frames);
        }
        // 0.46.20: a machine driver's input waits while the CLI's folder
        // trust dialog shows (a person answers it).
        if trust_dialog_holds_input(&self.identity, &self.session.visible_text_rows()) {
            log_debug!("[kessel_ws] input held: folder trust dialog (stream token) session={} viewer={}", self.session.session_id, h.id());
            return Ok(vec![FromViewer::TrustPrompt]);
        }
        if !self.floor_ok {
            log_debug!("[kessel_ws] write refused for session={}: the login may not type here", self.session.session_id);
            return Ok(Vec::new());
        }
        // OSC 7501: a person typed here, so a shown `done` / `error` hint has
        // been seen. Not a stream-token driver (a machine), not an empty frame.
        if !bytes.is_empty() && !matches!(self.identity, ConnIdentity::StreamToken) {
            self.session.osc_status().dismiss_finished(Instant::now());
        }
        let out = h.handle_inbound(ViewerInbound::Input(bytes.clone()))?;
        // Only input that went in counts as the client's: refused input
        // comes back as `input_denied` (busy), and an ended session takes none.
        let written = self.session.is_child_alive() && !out.iter().any(|o| matches!(o, ViewerOutbound::InputDenied(_)));
        if written {
            crate::activity_store::note_client_input(&self.session.session_id.to_string(), &bytes);
        }
        Ok(frames(out))
    }
}

/// The viewer's thread: kessel-term's next frame, and the client's frames,
/// until the socket goes, the session ends or access does.
fn run_viewer(mut h: ViewerHandle<GridAuth>, mut side: ViewerSide, rx: std::sync::mpsc::Receiver<ToViewer>, tx: tokio::sync::mpsc::Sender<FromViewer>) {
    let send = |m: FromViewer| tx.blocking_send(m).is_ok();
    loop {
        loop {
            let cmd = match rx.try_recv() {
                Ok(c) => c,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                // The socket's task is gone: the handle drops (the viewer
                // leaves) as this returns.
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
            };
            let close = match cmd {
                ToViewer::Inbound(msg) => match side.inbound(&mut h, msg) {
                    Ok(out) => {
                        for o in out {
                            if !send(o) {
                                return;
                            }
                        }
                        None
                    }
                    Err(e) => Some((e, crate::presence::access_lost_close_message())),
                },
                ToViewer::CheckAuth => h.check_auth().err().map(|e| (e, crate::presence::session_revoked_close_message())),
            };
            if let Some((e, msg)) = close {
                log_debug!("[kessel_ws] {e}: closing grid WS for session {} viewer {}", side.session.session_id, h.id());
                let _ = send(FromViewer::Close(msg));
                return;
            }
        }
        match h.next_outbound(VIEWER_POLL) {
            Ok(Some(o)) => {
                let last = matches!(o, ViewerOutbound::Exited(_) | ViewerOutbound::Detached);
                if !send(FromViewer::Frame(o)) || last {
                    return;
                }
            }
            Ok(None) => {}
            Err(e) => {
                log_debug!("[kessel_ws] {e}: closing grid WS for session {} viewer {}", side.session.session_id, h.id());
                let _ = send(FromViewer::Close(crate::presence::access_lost_close_message()));
                return;
            }
        }
    }
}

/// What the socket sends for one of kessel-term's frames, in the classic
/// socket's wire. `None`: nothing (a clipboard text over the cap, or a
/// frame this socket doesn't send). The end (`child_exit`, a let-go) is
/// [`Sent::End`].
enum Sent {
    Msg(Message),
    Nothing,
    End(Option<Message>),
}

fn outbound_json(o: &Outbound<'_>) -> Sent {
    match serde_json::to_string(o) {
        Ok(text) => Sent::Msg(Message::Text(text)),
        Err(e) => {
            log_debug!("[kessel_ws] serialize outbound failed: {e}");
            Sent::Nothing
        }
    }
}

/// kessel-term's frame in the classic socket's wire.
fn wire_of(o: ViewerOutbound, k1: bool) -> Sent {
    match o {
        ViewerOutbound::Grid(f) => {
            if k1 {
                Sent::Msg(Message::Binary(f.k1().to_vec()))
            } else {
                Sent::Msg(Message::Text(f.json().to_string()))
            }
        }
        ViewerOutbound::Label { label, initial: true } => outbound_json(&Outbound::LabelInitial { label }),
        ViewerOutbound::Label { label, initial: false } => outbound_json(&Outbound::LabelChanged { label }),
        ViewerOutbound::Pin { dims: Some((cols, rows)), set_by, initial: true } => outbound_json(&Outbound::PinInitial { cols, rows, set_by }),
        ViewerOutbound::Pin { dims: Some((cols, rows)), initial: false, .. } => {
            outbound_json(&Outbound::PinChanged { cols: Some(cols), rows: Some(rows), cleared: false })
        }
        // Unpinned: the classic socket says so only as a change.
        ViewerOutbound::Pin { dims: None, initial: true, .. } => Sent::Nothing,
        ViewerOutbound::Pin { dims: None, initial: false, .. } => outbound_json(&Outbound::PinChanged { cols: None, rows: None, cleared: true }),
        ViewerOutbound::Mode { claimer, capable } => outbound_json(&Outbound::Mode { mode: if claimer { "claimer" } else { "viewer" }, capable }),
        ViewerOutbound::Title(title) => outbound_json(&Outbound::Title { title }),
        ViewerOutbound::Bell => outbound_json(&Outbound::Bell),
        ViewerOutbound::Clipboard(text) => match clipboard_frame(&text) {
            Some(frame) => outbound_json(&frame),
            None => {
                log_debug!("[kessel_ws] OSC52 payload ({}B) over the cap: dropped", text.len());
                Sent::Nothing
            }
        },
        ViewerOutbound::InputDenied(InputDenyReason::Viewer) => outbound_json(&Outbound::InputDenied { reason: "viewer" }),
        ViewerOutbound::InputDenied(InputDenyReason::Busy) => outbound_json(&Outbound::InputDenied { reason: "busy" }),
        ViewerOutbound::ResyncDeferred { retry_after_ms } => outbound_json(&Outbound::ResyncDeferred { retry_after_ms }),
        ViewerOutbound::ResyncRefused => outbound_json(&Outbound::ResyncRefused { reason: "too_large" }),
        ViewerOutbound::Exited(st) => match outbound_json(&Outbound::ChildExit { exit_code: st.code }) {
            Sent::Msg(m) => Sent::End(Some(m)),
            _ => Sent::End(None),
        },
        ViewerOutbound::Detached => Sent::End(None),
        // A frame kind newer than this socket.
        _ => Sent::Nothing,
    }
}

/// Serve one grid socket of a kessel-term session. `token` opened it (the
/// dispatcher and `serve_session_grid_connection` checked it for this
/// session); `identity` is who it is.
pub(crate) async fn serve(
    stream: &mut TcpStream,
    params: &HashMap<String, String>,
    token: String,
    owner_token: String,
    session: Arc<DaemonPtySession>,
    identity: ConnIdentity,
) {
    let Some(kessel) = session.kessel_session().cloned() else {
        return;
    };
    let k1 = params.get("proto").is_some_and(|p| p == "k1");
    let caps = capabilities_of(&identity, &session);
    // On the request's task: the login the request runs for is known here.
    let floor_ok = session.may_write();
    let ws = match tokio_tungstenite::accept_async(stream).await {
        Ok(ws) => ws,
        Err(e) => {
            log_debug!("[kessel_ws] ws handshake failed: {e}");
            return;
        }
    };
    let (mut write, mut read) = ws.split();
    let auth = Arc::new(GridAuth {
        token: token.clone(),
        owner_token: owner_token.clone(),
        session_id: session.session_id,
        identity: identity.clone(),
        session: Arc::clone(&session),
        caps,
    });
    let opts = ViewerOptions {
        context: (),
        format: if k1 { WireFormat::K1 } else { WireFormat::Json },
        ack_pacing: None,
        cols: None,
        rows: None,
        pin_set_by: Some(pin_attribution(&identity)),
    };
    let handle = match kessel.attach_viewer(opts, auth) {
        Ok(h) => h,
        // Access already gone between the door and the attach.
        Err(k2_core::terminal::kessel_term::Error::Unauthorized(why)) => {
            log_debug!("[kessel_ws] attach refused session={}: {why}", session.session_id);
            let _ = write.send(crate::presence::access_lost_close_message()).await;
            return;
        }
        Err(e) => {
            // An ended session: its end, as the classic socket's last word.
            log_debug!("[kessel_ws] attach refused session={}: {e}", session.session_id);
            match kessel.exit_status() {
                Some(st) => {
                    let _ = send_outbound(&mut write, &Outbound::ChildExit { exit_code: st.code }).await;
                }
                None => {
                    let _ = send_outbound(&mut write, &Outbound::Error { message: format!("the session can't be watched: {e}") }).await;
                }
            }
            let _ = write.send(Message::Close(None)).await;
            return;
        }
    };
    let viewer_id = handle.id();
    let waker: ViewerWaker = handle.waker();
    log_debug!("[kessel_ws] viewer {viewer_id} attached to session {} k1={k1} claimer={}", session.session_id, caps.initial_claimer);
    let side = ViewerSide { identity: identity.clone(), session: Arc::clone(&session), floor_ok, mode_claimer: caps.initial_claimer, caps };
    // The request's login and credential, carried onto the viewer's thread
    // (the work it does there acts for this socket's request).
    let acting = k2_core::terminal::write_floor::acting();
    let credential = k2_core::terminal::write_floor::carried();
    let (to_viewer, from_socket) = std::sync::mpsc::channel::<ToViewer>();
    let (to_socket, mut from_viewer) = tokio::sync::mpsc::channel::<FromViewer>(OUTBOUND_QUEUE);
    let spawned = std::thread::Builder::new()
        .name(format!("k5-kt-viewer {viewer_id}"))
        .spawn(move || {
            k2_core::terminal::write_floor::with_acting(acting, || {
                k2_core::terminal::write_floor::with_credential(credential, || run_viewer(handle, side, from_socket, to_socket))
            })
        });
    if let Err(e) = spawned {
        log_debug!("[kessel_ws] viewer thread not started session={}: {e}", session.session_id);
        let _ = write.send(Message::Close(None)).await;
        return;
    }

    let mut auth_tick = tokio::time::interval_at(tokio::time::Instant::now() + AUTH_TICK, AUTH_TICK);
    let mut liveness_ping = tokio::time::interval_at(tokio::time::Instant::now() + LIVENESS_PING, LIVENESS_PING);
    let mut last_pong = Instant::now();
    let mut incoming = crate::socket_access::IncomingCheck::new(&token, &owner_token);
    loop {
        tokio::select! {
            out = from_viewer.recv() => {
                let Some(out) = out else { break };
                let sent = match out {
                    FromViewer::Frame(o) => wire_of(o, k1),
                    FromViewer::TrustPrompt => outbound_json(&Outbound::InputDenied { reason: "trust_prompt" }),
                    FromViewer::Close(msg) => {
                        let _ = write.send(msg).await;
                        break;
                    }
                };
                match sent {
                    Sent::Msg(m) => {
                        if let Err(e) = write.send(m).await {
                            log_debug!("[kessel_ws] send failed: {e}");
                            break;
                        }
                    }
                    Sent::Nothing => {}
                    Sent::End(last) => {
                        if let Some(m) = last {
                            let _ = write.send(m).await;
                        }
                        let _ = write.send(Message::Close(None)).await;
                        break;
                    }
                }
            }
            _ = auth_tick.tick() => {
                if to_viewer.send(ToViewer::CheckAuth).is_err() {
                    break;
                }
                waker.wake();
            }
            _ = liveness_ping.tick() => {
                if last_pong.elapsed() > LIVENESS_DEADLINE {
                    log_debug!("[grid-liveness] close session={} reason=missed-pongs viewer={viewer_id} last_pong_ms={}", session.session_id, last_pong.elapsed().as_millis());
                    let _ = write.send(Message::Close(None)).await;
                    break;
                }
                if write.send(Message::Ping(Vec::new())).await.is_err() {
                    break;
                }
            }
            msg = read.next() => {
                // A client frame from a login is acted on only while the
                // login still clears this socket's floor.
                if !incoming.frame_ok(&msg) {
                    let _ = write.send(crate::presence::access_lost_close_message()).await;
                    break;
                }
                match msg {
                    Some(Ok(Message::Text(text))) => match ViewerInbound::from_json(&text) {
                        Some(inbound) => {
                            if to_viewer.send(ToViewer::Inbound(inbound)).is_err() {
                                break;
                            }
                            waker.wake();
                        }
                        None => log_debug!("[kessel_ws] malformed inbound session={} viewer={viewer_id} ({}B)", session.session_id, text.len()),
                    },
                    Some(Ok(Message::Ping(p))) => {
                        // Answered here: with the socket split, the library's
                        // own pong waits for the next write.
                        if write.send(Message::Pong(p)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Pong(_))) => last_pong = Instant::now(),
                    Some(Ok(Message::Close(frame))) => {
                        // Echoed, so the client sees a clean close handshake
                        // (RFC 6455 §7). The library has already queued its
                        // own reply to a peer's close (a second send is
                        // refused), so the sink is flushed and closed: the
                        // reply goes out before the socket drops.
                        let _ = write.send(Message::Close(frame)).await;
                        let _ = write.flush().await;
                        let _ = write.close().await;
                        break;
                    }
                    None => break,
                    Some(Ok(_)) => {}
                    Some(Err(e)) => {
                        log_debug!("[kessel_ws] read failed session={} viewer={viewer_id}: {e}", session.session_id);
                        break;
                    }
                }
            }
        }
    }
    // The thread sees the closed channel at its next look: now.
    drop(to_viewer);
    waker.wake();
    log_debug!("[kessel_ws] viewer {viewer_id} left session {}", session.session_id);
}

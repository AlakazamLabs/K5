//! The connection's one loop. Everything reaches it through one channel, in
//! the order it happened: the `Driver` methods' commands, the agent's
//! notifications and requests (from the crate's dispatch loop), the replies
//! to the driver's own requests (ordered callbacks, so a reply is seen after
//! every update the agent sent before it), and the end of the agent's
//! output. Deadlines come from `async-io`'s timers.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agent_client_protocol::v1::schema::{
    PermissionOptionKind, RequestPermissionRequest, SessionNotification, SessionUpdate,
};
use agent_client_protocol::v1::{ConnectionTo, Responder};
use agent_client_protocol::{Agent, RequestCancellationHandle, UntypedMessage};
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender};
use futures::channel::oneshot;
use futures::future::Either;
use futures::StreamExt;
use k5_agent_proto::{
    cut_detail, ApprovalAsked, ApprovalClosed, ApprovalMode, ApprovalOption, ApprovalOptionKind, Answerer, Capabilities,
    DriverError, ErrorKind, ErrorReport, Event, EventSink, ModelInfo, OpenParams, OutcomeSource, ResumeKind,
    SessionInfo, SignInCommand, TurnEnded, TurnOutcome, TurnStarted,
};
use serde_json::{json, Value};

use crate::ids::Ids;
use crate::items::Items;
use crate::tail::{clean, Tail};
use crate::{Audit, AuditFn, AuditKind, Deadlines, LogFn, LogLevel, MAX_MODELS, MAX_MODEL_FIELD_BYTES, MAX_VERSION_BYTES, META_AGENT_VERSION, META_MODEL_STATE};

pub(crate) type Reply<T> = oneshot::Sender<Result<T, DriverError>>;

/// What the loop hears.
pub(crate) enum Msg {
    Cmd(Cmd),
    Notification(UntypedMessage),
    Request(UntypedMessage, Responder<Value>),
    Reply(u64, Result<Value, agent_client_protocol::Error>),
    /// The agent's output ended (it exited or closed stdout).
    Closed,
    /// The driver was dropped: stop at once.
    Shutdown,
}

pub(crate) enum Cmd {
    Init(Reply<SessionInfo>),
    NewSession(Reply<SessionInfo>),
    Resume(String, Reply<ResumeKind>),
    StartTurn { text: String, delivery_id: Option<String>, reply: Reply<String> },
    Interrupt(Reply<()>),
    Respond { request_id: String, option_id: Option<String>, text: Option<String>, reply: Reply<()> },
    SetModel(String, Reply<()>),
    Snapshot(Reply<Vec<Event>>),
    Close(Reply<()>),
}

/// What the driver shares with its loop outside the channel.
#[derive(Debug, Default)]
pub(crate) struct Shared {
    pub(crate) sign_in: Option<SignInCommand>,
}

/// What `initialize` said, kept (never the raw reply).
#[derive(Debug, Clone, Default)]
struct AgentFacts {
    load: bool,
    resume: bool,
    close: bool,
    images: bool,
    /// `sessionCapabilities.systemPrompt`: the agent takes a system prompt
    /// on the session bodies (one route for the identity brief).
    system_prompt: bool,
}

#[derive(Debug, Clone)]
struct ModelOption {
    config_id: String,
    current: Option<String>,
    models: Vec<ModelInfo>,
}

enum PendingKind {
    Init(Reply<SessionInfo>),
    NewSession(Reply<SessionInfo>),
    Resume { reply: Reply<ResumeKind>, id: String, kind: ResumeKind },
    Prompt { turn_id: String },
    /// After "the session is not loaded" on a prompt: resume it once, then
    /// send the prompt again.
    Recover { turn_id: String, id: String },
    SetModel { reply: Option<Reply<()>>, model: String },
    SessionClose(Reply<()>),
}

struct Pending {
    method: &'static str,
    deadline: Option<Instant>,
    /// A silence deadline (`session/load`): pushed back by each update.
    silence: Option<Duration>,
    handle: RequestCancellationHandle,
    kind: PendingKind,
}

struct Turn {
    id: String,
    delivery_id: Option<String>,
    text: String,
    accepted: bool,
    waiter: Option<Reply<String>>,
    no_response_at: Option<Instant>,
    /// No evidence came in time: the caller was told `no_response`; what
    /// the agent still sends for it is dropped until its prompt's reply.
    abandoned: bool,
    cancelled: bool,
    recovered: bool,
    items: Items,
}

struct WaitingStart {
    text: String,
    delivery_id: Option<String>,
    reply: Reply<String>,
    deadline: Instant,
}

struct OpenPermission {
    request_id: String,
    responder: Responder<Value>,
    asked: ApprovalAsked,
    /// The vendor's option ids by our option ids (the same strings).
    option_ids: Vec<String>,
}

pub(crate) struct Core {
    cx: ConnectionTo<Agent>,
    tx: UnboundedSender<Msg>,
    sink: Box<dyn EventSink>,
    params: OpenParams,
    harness: String,
    log: LogFn,
    audit: AuditFn,
    dl: Deadlines,
    shared: Arc<Mutex<Shared>>,
    tail: Arc<Mutex<Tail>>,
    ids: Ids,
    next_tag: u64,
    pending: HashMap<u64, Pending>,
    facts: AgentFacts,
    info: Option<SessionInfo>,
    session_id: Option<String>,
    model_option: Option<ModelOption>,
    turn: Option<Turn>,
    waiting: VecDeque<WaitingStart>,
    out_items: Items,
    permissions: Vec<OpenPermission>,
    unknown_kinds: BTreeMap<String, u64>,
    closed: bool,
    stop: bool,
}

fn err(kind: ErrorKind, message: impl Into<String>) -> DriverError {
    DriverError::new(kind, message)
}

/// A variable a sign-in method names comes from the vendor: never one of
/// our own (`K2_`, `K5_`, `K2SO_`, in any case), never one that changes
/// what a program loads or where its traffic goes (`LD_*`, `DYLD_*`,
/// `*_PROXY`), and never one the launch removes (`env_remove`), which it
/// would bring back.
pub(crate) fn sign_in_env_name_allowed(name: &str, env_remove: &[String]) -> bool {
    let upper = name.to_ascii_uppercase();
    !["K2_", "K5_", "K2SO_", "LD_", "DYLD_"].iter().any(|p| upper.starts_with(p))
        && !upper.ends_with("_PROXY")
        && !env_remove.iter().any(|r| r.eq_ignore_ascii_case(name))
}

/// The agent's error as words: its message, and its data when that is a
/// short string.
fn words(e: &agent_client_protocol::Error) -> String {
    let mut s = clean(&e.message);
    if let Some(Value::String(d)) = &e.data {
        if d.len() <= 200 {
            s.push_str(&format!(" ({})", clean(d)));
        }
    }
    s
}

/// ACP's error codes as the contract's kinds. `-32000` is the spec's
/// "authentication required".
fn kind_of(e: &agent_client_protocol::Error) -> ErrorKind {
    match e.code.value() {
        -32000 => ErrorKind::SignInRequired,
        -32601 => ErrorKind::Unsupported,
        _ => ErrorKind::VendorError,
    }
}

fn option_kind(k: &PermissionOptionKind) -> ApprovalOptionKind {
    match k {
        PermissionOptionKind::AllowOnce => ApprovalOptionKind::AllowOnce,
        PermissionOptionKind::AllowAlways => ApprovalOptionKind::AllowAlways,
        PermissionOptionKind::RejectOnce => ApprovalOptionKind::RejectOnce,
        PermissionOptionKind::RejectAlways => ApprovalOptionKind::RejectAlways,
        _ => ApprovalOptionKind::Other,
    }
}

fn update_kind(params: &Value) -> String {
    params.get("update").and_then(|u| u.get("sessionUpdate")).and_then(Value::as_str).unwrap_or("?").to_owned()
}

/// A model id from the agent, when it is a string within bounds.
fn bounded_id(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).filter(|s| !s.is_empty() && s.len() <= MAX_MODEL_FIELD_BYTES).map(str::to_owned)
}

/// A model name from the agent, cut to bounds (at a character boundary).
fn bounded_name(v: Option<&Value>) -> Option<String> {
    let s = v.and_then(Value::as_str)?;
    let mut end = s.len().min(MAX_MODEL_FIELD_BYTES);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    Some(clean(&s[..end]))
}

/// One model from the agent's list, or `None` when it has no usable id.
fn model_entry(x: &Value, id_key: &str) -> Option<ModelInfo> {
    Some(ModelInfo { id: bounded_id(x.get(id_key))?, name: bounded_name(x.get("name")) })
}

/// The model list and current model from the [`META_MODEL_STATE`] field
/// of `initialize`'s `_meta`. Untrusted: a missing field, a wrong type or
/// an unknown shape gives nothing; the list is capped at [`MAX_MODELS`].
pub(crate) fn models_from_meta(meta: Option<&Value>) -> (Vec<ModelInfo>, Option<String>) {
    let Some(state) = meta.and_then(|m| m.get("modelState")).filter(|s| s.is_object()) else { return (vec![], None) };
    let models: Vec<ModelInfo> = state
        .get("availableModels")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| model_entry(m, "modelId"))
        .take(MAX_MODELS)
        .collect();
    (models, bounded_id(state.get("currentModelId")))
}

/// The version from the [`META_AGENT_VERSION`] field of `initialize`'s
/// `_meta`: a string within [`MAX_VERSION_BYTES`], else nothing.
pub(crate) fn version_from_meta(meta: Option<&Value>) -> Option<String> {
    meta.and_then(|m| m.get("agentVersion")).and_then(Value::as_str).filter(|v| !v.is_empty() && v.len() <= MAX_VERSION_BYTES).map(clean)
}

/// Models and the current one from a session's `configOptions` (the spec's
/// model selector, `category: "model"`), bounded like the extension's.
fn model_option(v: &Value) -> Option<ModelOption> {
    let opts = v.get("configOptions")?.as_array()?;
    let o = opts.iter().find(|o| o.get("category").and_then(Value::as_str) == Some("model"))?;
    let config_id = o.get("id")?.as_str()?.to_owned();
    let current = bounded_id(o.get("currentValue"));
    let mut models = Vec::new();
    let mut push = |x: &Value| {
        if models.len() < MAX_MODELS {
            if let Some(m) = model_entry(x, "value") {
                models.push(m);
            }
        }
    };
    for x in o.get("options").and_then(Value::as_array).into_iter().flatten() {
        match x.get("options").and_then(Value::as_array) {
            // A group of options.
            Some(group) => group.iter().for_each(&mut push),
            None => push(x),
        }
    }
    Some(ModelOption { config_id, current, models })
}

impl Core {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        cx: ConnectionTo<Agent>,
        tx: UnboundedSender<Msg>,
        sink: Box<dyn EventSink>,
        params: OpenParams,
        harness: String,
        log: LogFn,
        audit: AuditFn,
        dl: Deadlines,
        shared: Arc<Mutex<Shared>>,
        tail: Arc<Mutex<Tail>>,
    ) -> Core {
        let ids = Ids::new();
        let scope = ids.session_scope();
        Core {
            cx,
            tx,
            sink,
            params,
            harness,
            log,
            audit,
            dl,
            shared,
            tail,
            ids,
            next_tag: 0,
            pending: HashMap::new(),
            facts: AgentFacts::default(),
            info: None,
            session_id: None,
            model_option: None,
            turn: None,
            waiting: VecDeque::new(),
            out_items: Items::new(None, scope),
            permissions: Vec::new(),
            unknown_kinds: BTreeMap::new(),
            closed: false,
            stop: false,
        }
    }

    pub(crate) async fn run(mut self, mut rx: UnboundedReceiver<Msg>) {
        while !self.stop {
            let msg = match self.next_deadline() {
                Some(at) => {
                    let timer = async_io::Timer::at(at);
                    match futures::future::select(rx.next(), timer).await {
                        Either::Left((m, _)) => m,
                        Either::Right(_) => {
                            self.on_timer();
                            continue;
                        }
                    }
                }
                None => rx.next().await,
            };
            match msg {
                None | Some(Msg::Shutdown) => break,
                Some(m) => self.handle(m),
            }
        }
    }

    fn emit(&mut self, e: Event) {
        self.sink.emit(e);
    }

    fn emit_all(&mut self, es: Vec<Event>) {
        for e in es {
            self.sink.emit(e);
        }
    }

    /// A log line: ids, kinds, methods and counts only, never content.
    fn log(&self, level: LogLevel, line: &str) {
        (self.log)(level, line);
    }

    fn audit(&self, kind: AuditKind, method: &str) {
        let at_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        let session_id = self.session_id.clone().unwrap_or_default();
        (self.audit)(&Audit { kind, session_id, method: method.to_owned(), at_ms });
    }

    fn stderr(&self) -> String {
        self.tail.lock().unwrap_or_else(|e| e.into_inner()).text()
    }

    fn next_deadline(&self) -> Option<Instant> {
        let mut at: Option<Instant> = None;
        let mut take = |d: Option<Instant>| {
            if let Some(d) = d {
                at = Some(at.map_or(d, |a| a.min(d)));
            }
        };
        for p in self.pending.values() {
            take(p.deadline);
        }
        if let Some(t) = &self.turn {
            take(t.no_response_at);
        }
        for w in &self.waiting {
            take(Some(w.deadline));
        }
        at
    }

    // ── requests out ───────────────────────────────────────────────────

    fn request(&mut self, method: &'static str, params: Value, deadline: Option<Duration>, kind: PendingKind) -> Result<u64, (PendingKind, DriverError)> {
        let msg = match UntypedMessage::new(method, params) {
            Ok(m) => m,
            Err(e) => return Err((kind, err(ErrorKind::ProtocolViolation, format!("could not write {method}: {}", e.message)))),
        };
        let tag = self.next_tag;
        self.next_tag += 1;
        let prepared = self.cx.prepare_request(msg);
        let handle = prepared.cancellation_handle();
        let tx = self.tx.clone();
        let sent = prepared.on_receiving_result(move |result| {
            let _ = tx.unbounded_send(Msg::Reply(tag, result));
            std::future::ready(Ok(()))
        });
        if let Err(e) = sent {
            return Err((kind, err(ErrorKind::ProcessExited, format!("could not send {method}: {}", e.message))));
        }
        let silence = if method == "session/load" { deadline } else { None };
        self.pending.insert(tag, Pending { method, deadline: deadline.map(|d| Instant::now() + d), silence, handle, kind });
        Ok(tag)
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<(), DriverError> {
        let msg = UntypedMessage::new(method, params).map_err(|e| err(ErrorKind::ProtocolViolation, e.message))?;
        self.cx.send_notification(msg).map_err(|e| err(ErrorKind::ProcessExited, format!("could not send {method}: {}", e.message)))
    }

    /// A request that could not be sent: its caller hears why.
    fn unsent(&mut self, kind: PendingKind, e: DriverError) {
        match kind {
            PendingKind::Init(r) | PendingKind::NewSession(r) => drop(r.send(Err(e))),
            PendingKind::Resume { reply, .. } => drop(reply.send(Err(e))),
            PendingKind::SetModel { reply, .. } => {
                if let Some(r) = reply {
                    let _ = r.send(Err(e));
                }
            }
            PendingKind::SessionClose(r) => {
                let _ = r.send(Ok(()));
                self.finish_close();
            }
            PendingKind::Prompt { turn_id } | PendingKind::Recover { turn_id, .. } => self.turn_failed_before_acceptance(&turn_id, e),
        }
    }

    // ── the loop ───────────────────────────────────────────────────────

    fn handle(&mut self, m: Msg) {
        match m {
            Msg::Cmd(c) => self.on_cmd(c),
            Msg::Notification(n) => self.on_notification(n),
            Msg::Request(r, responder) => self.on_request(r, responder),
            Msg::Reply(tag, result) => self.on_reply(tag, result),
            Msg::Closed => self.on_closed(),
            Msg::Shutdown => self.stop = true,
        }
    }

    fn on_cmd(&mut self, c: Cmd) {
        if self.closed {
            let words = self.exited_words();
            let gone = || err(ErrorKind::ProcessExited, words.clone());
            match c {
                Cmd::Init(r) => {
                    let _ = r.send(Err(err(ErrorKind::HandshakeFailed, words.clone())));
                }
                Cmd::NewSession(r) => drop(r.send(Err(gone()))),
                Cmd::Resume(_, r) => drop(r.send(Err(gone()))),
                Cmd::StartTurn { reply, .. } => drop(reply.send(Err(gone()))),
                Cmd::Interrupt(r) | Cmd::Respond { reply: r, .. } | Cmd::SetModel(_, r) => drop(r.send(Err(gone()))),
                Cmd::Snapshot(r) => drop(r.send(Ok(self.snapshot()))),
                Cmd::Close(r) => {
                    let _ = r.send(Ok(()));
                    self.stop = true;
                }
            }
            return;
        }
        match c {
            Cmd::Init(r) => self.initialize(r),
            Cmd::NewSession(r) => self.new_session(r),
            Cmd::Resume(id, r) => self.resume(id, r),
            Cmd::StartTurn { text, delivery_id, reply } => {
                let deadline = Instant::now() + self.no_response_timeout();
                self.start_turn(WaitingStart { text, delivery_id, reply, deadline });
            }
            Cmd::Interrupt(r) => {
                let res = self.interrupt();
                let _ = r.send(res);
            }
            Cmd::Respond { request_id, option_id, text, reply } => {
                let res = self.respond(&request_id, option_id, text);
                let _ = reply.send(res);
            }
            Cmd::SetModel(model, r) => self.set_model(model, Some(r)),
            Cmd::Snapshot(r) => {
                let s = self.snapshot();
                let _ = r.send(Ok(s));
            }
            Cmd::Close(r) => self.close(r),
        }
    }

    fn no_response_timeout(&self) -> Duration {
        self.params.profile.no_response_timeout.unwrap_or(self.dl.default_no_response)
    }

    fn exited_words(&self) -> String {
        let tail = self.stderr();
        if tail.is_empty() {
            "the agent's CLI exited".to_owned()
        } else {
            format!("the agent's CLI exited: {tail}")
        }
    }

    // ── handshake and sessions ────────────────────────────────────────

    fn initialize(&mut self, r: Reply<SessionInfo>) {
        let params = json!({
            "protocolVersion": 1,
            // No file system and no terminal: the vendor CLI does its own
            // work with its own tools. A terminal sign-in method is welcome.
            "clientCapabilities": {
                "fs": {"readTextFile": false, "writeTextFile": false},
                "terminal": false,
                "auth": {"terminal": true}
            },
            "clientInfo": {"name": crate::CLIENT_NAME, "version": env!("CARGO_PKG_VERSION")}
        });
        if let Err((k, e)) = self.request("initialize", params, Some(self.dl.initialize), PendingKind::Init(r)) {
            self.unsent(k, e);
        }
    }

    fn on_initialized(&mut self, v: Value, r: Reply<SessionInfo>) {
        let version = v.get("protocolVersion").and_then(Value::as_u64);
        if version != Some(1) {
            let _ = r.send(Err(err(ErrorKind::HandshakeFailed, format!("the agent speaks ACP version {version:?}; this client speaks 1"))));
            return;
        }
        let Some(caps) = v.get("agentCapabilities").filter(|c| c.is_object()) else {
            let _ = r.send(Err(err(ErrorKind::CapabilityMissing, "the agent's initialize reply reported no capabilities")));
            return;
        };
        let has = |path: &[&str]| {
            let mut x = caps;
            for p in path {
                match x.get(*p) {
                    Some(n) => x = n,
                    None => return false,
                }
            }
            !x.is_null() && x != &Value::Bool(false)
        };
        self.facts = AgentFacts {
            load: has(&["loadSession"]),
            resume: has(&["sessionCapabilities", "resume"]),
            close: has(&["sessionCapabilities", "close"]),
            images: has(&["promptCapabilities", "image"]),
            system_prompt: has(&["sessionCapabilities", "systemPrompt"]),
        };
        // The host sends the identity brief in the protocol's slot: an agent
        // that doesn't offer it fails the handshake, before any session is
        // asked for, so the host's fallback runs the raw CLI (whose line
        // carries the brief). A session never starts without it. The error
        // names the slot, never the brief.
        if self.params.identity_brief.is_some() && !self.facts.system_prompt {
            let _ = r.send(Err(err(
                ErrorKind::HandshakeFailed,
                "the launch sends the identity brief in the protocol's system-prompt slot, and this agent doesn't offer one (sessionCapabilities.systemPrompt)",
            )));
            return;
        }
        // A terminal sign-in method: the agent's command with its args.
        let terminal = v.get("authMethods").and_then(Value::as_array).and_then(|ms| {
            ms.iter().find(|m| m.get("type").and_then(Value::as_str) == Some("terminal"))
        });
        if let Some(m) = terminal {
            // The profile's sign-in line when it gave one: the protocol line
            // may carry what a sign-in must not (the identity brief).
            let mut argv = self.params.profile.sign_in_argv.clone().unwrap_or_else(|| self.params.argv.clone());
            argv.extend(m.get("args").and_then(Value::as_array).into_iter().flatten().filter_map(|a| a.as_str().map(str::to_owned)));
            let mut env: Vec<(String, String)> = m
                .get("env")
                .and_then(Value::as_object)
                .map(|o| o.iter().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_owned()))).collect())
                .unwrap_or_default();
            env.sort();
            env.retain(|(k, _)| sign_in_env_name_allowed(k, &self.params.env_remove));
            self.shared.lock().unwrap_or_else(|e| e.into_inner()).sign_in = Some(SignInCommand { argv, env });
        }
        let ext = |name: &str| self.params.profile.extensions.iter().any(|e| e == name);
        let mut cli_version = v
            .get("agentInfo")
            .and_then(|i| i.get("version"))
            .and_then(Value::as_str)
            .filter(|s| s.len() <= MAX_VERSION_BYTES)
            .map(str::to_owned);
        // The `_meta` extension fields only with the profile's leave.
        if cli_version.is_none() && ext(META_AGENT_VERSION) {
            cli_version = version_from_meta(v.get("_meta"));
        }
        let (models, model) = if ext(META_MODEL_STATE) { models_from_meta(v.get("_meta")) } else { (vec![], None) };
        // `v` (with whatever its `_meta` carries) is dropped here: only the
        // facts above are kept, and only they reach an event.
        let info = SessionInfo {
            harness: self.harness.clone(),
            cli_version: cli_version.map(|c| clean(&c)).unwrap_or_default(),
            protocol_name: "acp".into(),
            protocol_version: "1".into(),
            vendor_session_id: None,
            model,
            models,
            capabilities: self.capabilities(),
        };
        self.info = Some(info.clone());
        let _ = r.send(Ok(info));
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            load: self.facts.load,
            resume: self.facts.resume,
            // ACP v1 has no steer: a message during a turn waits for its end.
            steer: false,
            fork: false,
            images: self.facts.images,
            // session/request_permission is part of every ACP agent.
            approvals: true,
            reasoning: false,
        }
    }

    fn cwd(&self) -> String {
        self.params.cwd.display().to_string()
    }

    /// A session body (`session/new`, `session/load`, `session/resume`):
    /// `cwd`, no MCP servers, the session id when there is one, and the
    /// identity brief in the system-prompt slot when the host sends it there
    /// (checked against the agent's capability at initialize).
    fn session_body(&self, session_id: Option<&str>) -> Value {
        let mut v = match session_id {
            Some(id) => json!({"sessionId": id, "cwd": self.cwd(), "mcpServers": []}),
            None => json!({"cwd": self.cwd(), "mcpServers": []}),
        };
        if let Some(brief) = &self.params.identity_brief {
            v["systemPrompt"] = json!({"mode": "append", "content": [{"type": "text", "text": brief.expose()}]});
        }
        v
    }

    fn new_session(&mut self, r: Reply<SessionInfo>) {
        if self.info.is_none() {
            let _ = r.send(Err(err(ErrorKind::HandshakeFailed, "the handshake has not completed")));
            return;
        }
        let params = self.session_body(None);
        if let Err((k, e)) = self.request("session/new", params, Some(self.dl.new_session), PendingKind::NewSession(r)) {
            self.unsent(k, e);
        }
    }

    /// The session is set up: its id, models and model, one `session` event.
    fn session_ready(&mut self, id: String, reply: &Value) -> SessionInfo {
        self.session_id = Some(id.clone());
        if let Some(m) = model_option(reply) {
            self.model_option = Some(m);
        }
        let mut info = self.info.clone().expect("initialized");
        info.vendor_session_id = Some(id);
        if let Some(m) = &self.model_option {
            if !m.models.is_empty() {
                info.models = m.models.clone();
            }
            if m.current.is_some() {
                info.model = m.current.clone();
            }
        }
        self.info = Some(info.clone());
        self.emit(Event::Session(info.clone()));
        info
    }

    /// The model the launch named, once a session exists. Never fails the
    /// launch: a refusal is only logged.
    fn launch_model(&mut self) {
        let Some(want) = self.params.model.clone() else { return };
        let current = self.info.as_ref().and_then(|i| i.model.clone());
        if current.as_deref() == Some(want.as_str()) {
            return;
        }
        if self.model_option.is_some() {
            self.set_model(want, None);
        } else {
            let _ = current;
            self.log(LogLevel::Info, "the launch named a model, and this agent offers no model choice by protocol; using its own");
        }
    }

    fn resume(&mut self, id: String, r: Reply<ResumeKind>) {
        if self.info.is_none() {
            let _ = r.send(Err(err(ErrorKind::HandshakeFailed, "the handshake has not completed")));
            return;
        }
        let params = self.session_body(Some(&id));
        let res = if self.facts.resume {
            self.request("session/resume", params, Some(self.dl.resume), PendingKind::Resume { reply: r, id, kind: ResumeKind::Resumed })
        } else if self.facts.load {
            self.request("session/load", params, Some(self.dl.load_silence), PendingKind::Resume { reply: r, id, kind: ResumeKind::Loaded })
        } else {
            let _ = r.send(Err(err(ErrorKind::ResumeUnsupported, "the agent can neither resume nor load a session")));
            return;
        };
        if let Err((k, e)) = res {
            self.unsent(k, e);
        }
    }

    /// A load is replaying: nothing it replays is reported.
    fn loading(&self) -> bool {
        self.pending.values().any(|p| p.method == "session/load")
    }

    // ── turns ─────────────────────────────────────────────────────────

    fn start_turn(&mut self, w: WaitingStart) {
        if self.session_id.is_none() {
            let _ = w.reply.send(Err(err(ErrorKind::ProcessExited, "no session is open")));
            return;
        }
        if self.turn.is_some() {
            // One prompt at a time: after a cancel the next waits for the
            // old prompt's reply.
            self.waiting.push_back(w);
            return;
        }
        let turn_id = self.ids.turn();
        self.turn = Some(Turn {
            id: turn_id.clone(),
            delivery_id: w.delivery_id,
            text: w.text,
            accepted: false,
            waiter: Some(w.reply),
            no_response_at: Some(w.deadline),
            abandoned: false,
            cancelled: false,
            recovered: false,
            items: Items::new(Some(turn_id.clone()), turn_id.clone()),
        });
        self.send_prompt(&turn_id);
    }

    fn send_prompt(&mut self, turn_id: &str) {
        let (Some(sid), Some(t)) = (self.session_id.clone(), self.turn.as_ref()) else { return };
        let params = json!({"sessionId": sid, "prompt": [{"type": "text", "text": t.text}]});
        // No deadline on the reply: it comes at the turn's end. The
        // no-response timeout covers acceptance.
        if let Err((k, e)) = self.request("session/prompt", params, None, PendingKind::Prompt { turn_id: turn_id.to_owned() }) {
            self.unsent(k, e);
        }
    }

    fn next_waiting(&mut self) {
        if self.turn.is_none() {
            if let Some(w) = self.waiting.pop_front() {
                self.start_turn(w);
            }
        }
    }

    /// The agent showed it took the prompt: `turn_started`, and the caller
    /// hears the turn's id.
    fn accept(&mut self) {
        let Some(t) = self.turn.as_mut() else { return };
        if t.accepted || t.abandoned {
            return;
        }
        t.accepted = true;
        t.no_response_at = None;
        let (id, delivery_id) = (t.id.clone(), t.delivery_id.clone());
        let waiter = t.waiter.take();
        self.emit(Event::TurnStarted(TurnStarted { turn_id: id.clone(), delivery_id }));
        if let Some(w) = waiter {
            let _ = w.send(Ok(id));
        }
    }

    /// The prompt failed before the agent took it: the caller hears why
    /// ([`Core::fail_start`]).
    fn turn_failed_before_acceptance(&mut self, turn_id: &str, e: DriverError) {
        let Some(t) = self.turn.take_if(|t| t.id == turn_id) else { return };
        if !t.abandoned {
            // An abandoned start was already failed when it was given up.
            self.fail_start(t.id, t.delivery_id, t.waiter, e, TurnOutcome::Failed);
        }
        self.next_waiting();
    }

    /// A start that ended before the agent took the prompt. The caller of
    /// `start_turn` gets the error. When it stopped waiting (the host
    /// dropped the call), a `turn_ended` goes out instead, never preceded by
    /// a `turn_started`: it carries the message's delivery id, `outcome`,
    /// and in `stop_reason` the error as `<error_kind>: <words>`, so the host
    /// can settle the message.
    fn fail_start(&mut self, turn_id: String, delivery_id: Option<String>, waiter: Option<Reply<String>>, e: DriverError, outcome: TurnOutcome) {
        let e = match waiter {
            Some(w) => match w.send(Err(e)) {
                Ok(()) => return,
                Err(Err(e)) => e,
                Err(Ok(_)) => return,
            },
            None => e,
        };
        self.emit(Event::TurnEnded(TurnEnded {
            turn_id,
            delivery_id,
            outcome,
            outcome_source: OutcomeSource::Protocol,
            stop_reason: Some(format!("{}: {}", e.kind, e.message)),
            usage: None,
        }));
    }

    fn end_turn(&mut self, outcome: TurnOutcome, source: OutcomeSource, stop_reason: Option<String>) {
        let Some(mut t) = self.turn.take() else { return };
        let turn_id = t.id.clone();
        self.withdraw_permissions(Some(&turn_id));
        let mut out = Vec::new();
        t.items.settle(outcome == TurnOutcome::Interrupted, &mut out);
        self.emit_all(out);
        self.emit(Event::TurnEnded(TurnEnded {
            turn_id,
            delivery_id: t.delivery_id,
            outcome,
            outcome_source: source,
            stop_reason,
            // `usage_update` is the context window and its cost, not a
            // turn's tokens.
            usage: None,
        }));
        self.next_waiting();
    }

    fn on_prompt_reply(&mut self, turn_id: String, result: Result<Value, agent_client_protocol::Error>) {
        let Some(t) = self.turn.as_ref().filter(|t| t.id == turn_id) else { return };
        if t.abandoned {
            self.turn = None;
            self.next_waiting();
            return;
        }
        let accepted = t.accepted;
        match result {
            Ok(v) if !accepted && v.get("stopReason").and_then(Value::as_str) == Some("cancelled") => {
                // Cancelled before any sign the agent took it: not accepted.
                let t = self.turn.take().expect("checked above");
                let e = err(ErrorKind::VendorError, "interrupted before the agent took it");
                self.fail_start(t.id, t.delivery_id, t.waiter, e, TurnOutcome::Interrupted);
                self.next_waiting();
            }
            Ok(v) => {
                // A result counts as evidence.
                self.accept();
                let stop = v.get("stopReason").and_then(Value::as_str).unwrap_or("").to_owned();
                let (mut outcome, mut source) = match stop.as_str() {
                    "end_turn" => (TurnOutcome::Ok, OutcomeSource::Protocol),
                    "cancelled" => (TurnOutcome::Interrupted, OutcomeSource::Protocol),
                    "refusal" => (TurnOutcome::Refused, OutcomeSource::Protocol),
                    _ => (TurnOutcome::Failed, OutcomeSource::Protocol),
                };
                if outcome == TurnOutcome::Ok {
                    let text = self.turn.as_ref().map(|t| t.items.agent_text.as_str()).unwrap_or("");
                    if self.params.profile.failure_patterns.iter().any(|p| !p.is_empty() && text.contains(p.as_str())) {
                        outcome = TurnOutcome::Failed;
                        source = OutcomeSource::Profile;
                    }
                }
                self.end_turn(outcome, source, Some(stop).filter(|s| !s.is_empty()));
            }
            Err(e) if !accepted => {
                let recover = e.code.value() == -32602 && !t.recovered && (self.facts.resume || self.facts.load);
                if recover {
                    self.recover(&turn_id);
                } else {
                    let kind = kind_of(&e);
                    self.turn_failed_before_acceptance(&turn_id, err(kind, format!("the agent refused the message: {}", words(&e))));
                }
            }
            Err(e) => self.end_turn(TurnOutcome::Failed, OutcomeSource::Protocol, Some(words(&e))),
        }
    }

    /// The agent doesn't hold the session: resume it once and send the
    /// prompt again.
    fn recover(&mut self, turn_id: &str) {
        let Some(sid) = self.session_id.clone() else { return };
        if let Some(t) = self.turn.as_mut() {
            t.recovered = true;
        }
        self.log(LogLevel::Info, "the agent says the session is not loaded; resuming it once");
        let params = self.session_body(Some(&sid));
        let kind = PendingKind::Recover { turn_id: turn_id.to_owned(), id: sid };
        let res = if self.facts.resume {
            self.request("session/resume", params, Some(self.dl.resume), kind)
        } else {
            self.request("session/load", params, Some(self.dl.load_silence), kind)
        };
        if let Err((k, e)) = res {
            self.unsent(k, e);
        }
    }

    fn interrupt(&mut self) -> Result<(), DriverError> {
        let Some(t) = self.turn.as_mut() else { return Ok(()) };
        if t.abandoned {
            return Ok(());
        }
        t.cancelled = true;
        let turn_id = t.id.clone();
        let sid = self.session_id.clone().unwrap_or_default();
        // The spec's duty on cancel: every pending permission request of the
        // turn is answered `cancelled`.
        self.withdraw_permissions(Some(&turn_id));
        self.notify("session/cancel", json!({"sessionId": sid}))
    }

    /// Switch the model through the session's model selector (the spec's
    /// config option with `category: "model"`); `unsupported` when the
    /// session offers none.
    fn set_model(&mut self, model: String, reply: Option<Reply<()>>) {
        let (Some(sid), Some(m)) = (self.session_id.clone(), self.model_option.clone()) else {
            if let Some(r) = reply {
                let _ = r.send(Err(err(ErrorKind::Unsupported, "this agent offers no model choice by protocol")));
            }
            return;
        };
        let params = json!({"sessionId": sid, "configId": m.config_id, "value": model});
        if let Err((k, e)) = self.request("session/set_config_option", params, Some(self.dl.config), PendingKind::SetModel { reply, model }) {
            self.unsent(k, e);
        }
    }

    // ── updates ───────────────────────────────────────────────────────

    fn on_notification(&mut self, n: UntypedMessage) {
        if n.method != "session/update" {
            return;
        }
        if self.loading() {
            // A load replays the past: nothing is reported, and the silence
            // deadline starts again.
            for p in self.pending.values_mut() {
                if let (Some(s), "session/load") = (p.silence, p.method) {
                    p.deadline = Some(Instant::now() + s);
                }
            }
            return;
        }
        let parsed: Result<SessionNotification, _> = serde_json::from_value(n.params.clone());
        let note = match parsed {
            Ok(note) => note,
            Err(_) => {
                self.unknown(update_kind(&n.params));
                return;
            }
        };
        if Some(note.session_id.0.as_ref()) != self.session_id.as_deref() {
            return;
        }
        let turn_kind = matches!(
            note.update,
            SessionUpdate::AgentMessageChunk(_)
                | SessionUpdate::AgentThoughtChunk(_)
                | SessionUpdate::ToolCall(_)
                | SessionUpdate::ToolCallUpdate(_)
                | SessionUpdate::Plan(_)
        );
        if !turn_kind {
            if let SessionUpdate::ConfigOptionUpdate(_) = &note.update {
                self.config_update(&n.params["update"]);
            }
            // Commands, modes, usage, notices and the rest prove nothing
            // and carry nothing the item model holds.
            return;
        }
        match self.turn.as_ref() {
            Some(t) if t.abandoned => return,
            Some(t) if !t.accepted => self.accept(),
            _ => {}
        }
        let mut out = Vec::new();
        let items = match self.turn.as_mut() {
            Some(t) => &mut t.items,
            None => &mut self.out_items,
        };
        match &note.update {
            SessionUpdate::AgentMessageChunk(c) => items.message_chunk(c, &mut out),
            SessionUpdate::AgentThoughtChunk(c) => items.thought_chunk(c, &mut out),
            SessionUpdate::ToolCall(tc) => items.tool_call(tc, &mut out),
            SessionUpdate::ToolCallUpdate(u) => items.tool_update(u, &mut out),
            SessionUpdate::Plan(p) => items.plan(p, &mut out),
            _ => {}
        }
        self.emit_all(out);
    }

    /// An update of a kind this client does not know: no event (it is not a
    /// failure, and a host shows errors as failures), one log line the first
    /// time for each kind (the kind, never the content), and a count, which
    /// the session's end logs. It never ends the connection.
    fn unknown(&mut self, kind: String) {
        let n = self.unknown_kinds.entry(kind.clone()).or_insert(0);
        *n += 1;
        if *n == 1 {
            self.log(LogLevel::Info, &format!("the agent sent an update of a kind this client does not show: {} (not shown, counted)", clean(&kind)));
        }
    }

    /// At the session's end: how many updates of each unknown kind came.
    fn log_unknown_counts(&mut self) {
        for (k, n) in std::mem::take(&mut self.unknown_kinds) {
            self.log(LogLevel::Info, &format!("updates of a kind this client does not show: {} × {n}", clean(&k)));
        }
    }

    fn config_update(&mut self, update: &Value) {
        let Some(m) = model_option(update) else { return };
        let Some(mut info) = self.info.clone() else { return };
        let changed = info.model != m.current || (!m.models.is_empty() && info.models != m.models);
        if m.current.is_some() {
            info.model = m.current.clone();
        }
        if !m.models.is_empty() {
            info.models = m.models.clone();
        }
        self.model_option = Some(m);
        if changed {
            self.info = Some(info.clone());
            self.emit(Event::Session(info));
        }
    }

    // ── requests in ───────────────────────────────────────────────────

    fn on_request(&mut self, r: UntypedMessage, responder: Responder<Value>) {
        let method = r.method.clone();
        if method == "session/request_permission" {
            self.on_permission(r.params, responder);
            return;
        }
        let sid = self.session_id.clone().unwrap_or_else(|| "none".into());
        if method.starts_with("fs/") || method.starts_with("terminal/") {
            self.log(LogLevel::Warn, &format!("refused {} from the agent (session {sid}): this client offers no file system and no terminal", clean(&method)));
            self.audit(AuditKind::RefusedRequest, &clean(&method));
        } else {
            self.log(LogLevel::Warn, &format!("refused {} from the agent (session {sid}): not a method this client serves", clean(&method)));
        }
        let _ = responder.respond_with_error(agent_client_protocol::Error::method_not_found());
    }

    fn on_permission(&mut self, params: Value, responder: Responder<Value>) {
        let req: RequestPermissionRequest = match serde_json::from_value(params) {
            Ok(r) => r,
            Err(_) => {
                self.log(LogLevel::Warn, "refused an unreadable permission request from the agent");
                let _ = responder.respond_with_error(agent_client_protocol::Error::invalid_params());
                return;
            }
        };
        // Only for the open session.
        if Some(req.session_id.0.as_ref()) != self.session_id.as_deref() {
            self.log(LogLevel::Warn, "refused a permission request for a session this client does not hold");
            let _ = responder.respond_with_error(agent_client_protocol::Error::invalid_params());
            return;
        }
        // After a cancel, or for a prompt the driver gave up on: never
        // allowed, whatever the mode. The spec's answer is `cancelled`.
        if self.turn.as_ref().is_some_and(|t| t.cancelled || t.abandoned) {
            let sid = self.session_id.clone().unwrap_or_default();
            self.log(LogLevel::Info, &format!("answered a permission request cancelled: its turn was cancelled or given up (session {sid})"));
            let _ = responder.respond(json!({"outcome": {"outcome": "cancelled"}}));
            return;
        }
        // A permission request is about a tool call: evidence for an open
        // prompt.
        if self.turn.as_ref().is_some_and(|t| !t.accepted && !t.abandoned) {
            self.accept();
        }
        let tool_id = req.tool_call.tool_call_id.0.to_string();
        let mut out = Vec::new();
        let in_turn = self.turn.as_ref().is_some_and(|t| t.accepted && !t.abandoned);
        let items = match (in_turn, self.turn.as_mut()) {
            (true, Some(t)) => &mut t.items,
            _ => &mut self.out_items,
        };
        let known = items.has_tool(&tool_id);
        if !known || req.tool_call.fields.title.is_some() || req.tool_call.fields.raw_input.is_some() {
            items.tool_update(&req.tool_call, &mut out);
        }
        let label = items.tool_label(&tool_id).unwrap_or_else(|| "other".into());
        self.emit_all(out);
        let turn_id = if in_turn { self.turn.as_ref().map(|t| t.id.clone()) } else { None };
        let request_id = self.ids.request();
        let options: Vec<ApprovalOption> = req
            .options
            .iter()
            .map(|o| ApprovalOption { id: o.option_id.0.to_string(), label: clean(&o.name), kind: option_kind(&o.kind) })
            .collect();
        let title = req.tool_call.fields.title.clone().map(|t| clean(&t)).unwrap_or_else(|| "The agent asks for permission".into());
        let detail = req.tool_call.fields.raw_input.as_ref().map(|v| match v.get("command").and_then(Value::as_str) {
            Some(c) => c.to_owned(),
            None => v.to_string(),
        });
        let (detail, detail_cut) = match detail {
            Some(d) => {
                let (d, cut) = cut_detail(&d);
                (Some(d), cut)
            }
            None => (None, false),
        };
        let asked = ApprovalAsked {
            request_id: request_id.clone(),
            turn_id: turn_id.clone(),
            item_id: Some(tool_id),
            title,
            detail,
            detail_cut,
            options: options.clone(),
            true_stop: false,
        };
        self.emit(Event::ApprovalAsked(asked.clone()));
        if self.params.approval_mode == ApprovalMode::Never {
            let pick = options
                .iter()
                .find(|o| o.kind == ApprovalOptionKind::AllowOnce)
                .or_else(|| options.iter().find(|o| o.kind == ApprovalOptionKind::AllowAlways))
                .cloned();
            if let Some(o) = pick {
                let _ = responder.respond(json!({"outcome": {"outcome": "selected", "optionId": o.id}}));
                let sid = self.session_id.clone().unwrap_or_default();
                let kind = serde_json::to_value(o.kind).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
                self.log(LogLevel::Info, &format!("auto-answered a permission request (never-ask mode): session {sid}, request kind {}, option {kind}", clean(&label)));
                self.audit(AuditKind::AutoAnswer, "session/request_permission");
                self.emit(Event::ApprovalClosed(ApprovalClosed {
                    request_id,
                    turn_id,
                    option_id: Some(o.id),
                    text: None,
                    answered_by: Some(Answerer::Auto),
                }));
                return;
            }
        }
        let option_ids = options.iter().map(|o| o.id.clone()).collect();
        self.permissions.push(OpenPermission { request_id, responder, asked, option_ids });
    }

    fn respond(&mut self, request_id: &str, option_id: Option<String>, text: Option<String>) -> Result<(), DriverError> {
        let Some(i) = self.permissions.iter().position(|p| p.request_id == request_id) else {
            return Err(err(ErrorKind::Unsupported, format!("no open request {request_id}")));
        };
        let Some(option) = option_id else {
            let _ = text;
            return Err(err(ErrorKind::Unsupported, "an ACP permission request is answered with one of its options"));
        };
        if !self.permissions[i].option_ids.contains(&option) {
            return Err(err(ErrorKind::Unsupported, format!("{option} is not one of the request's options")));
        }
        let p = self.permissions.remove(i);
        p.responder
            .respond(json!({"outcome": {"outcome": "selected", "optionId": option}}))
            .map_err(|e| err(ErrorKind::ProcessExited, format!("the answer could not be sent: {}", e.message)))
    }

    /// Answer open permission requests `cancelled` and say they closed
    /// (withdrawn: no answerer): those of `turn`, or all with `None`.
    fn withdraw_permissions(&mut self, turn: Option<&str>) {
        let (gone, keep): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.permissions).into_iter().partition(|p| turn.is_none() || p.asked.turn_id.as_deref() == turn);
        self.permissions = keep;
        for p in gone {
            let _ = p.responder.respond(json!({"outcome": {"outcome": "cancelled"}}));
            self.emit(Event::ApprovalClosed(ApprovalClosed {
                request_id: p.request_id,
                turn_id: p.asked.turn_id,
                option_id: None,
                text: None,
                answered_by: None,
            }));
        }
    }

    // ── replies ───────────────────────────────────────────────────────

    fn on_reply(&mut self, tag: u64, result: Result<Value, agent_client_protocol::Error>) {
        if let Err(e) = &result {
            if agent_client_protocol::is_incoming_transport_closed(e) || agent_client_protocol::is_connection_terminated(e) {
                // The crate failed it because the agent's output ended: the
                // agent is gone, whatever reply was awaited.
                self.on_closed();
                return;
            }
        }
        let Some(p) = self.pending.remove(&tag) else { return };
        match p.kind {
            PendingKind::Init(r) => match result {
                Ok(v) => self.on_initialized(v, r),
                Err(e) => {
                    let tail = self.stderr();
                    let mut m = format!("initialize failed: {}", words(&e));
                    if !tail.is_empty() {
                        m.push_str(&format!("; the agent's stderr: {tail}"));
                    }
                    let _ = r.send(Err(err(ErrorKind::HandshakeFailed, m)));
                }
            },
            PendingKind::NewSession(r) => match result {
                Ok(v) => match v.get("sessionId").and_then(Value::as_str) {
                    Some(id) => {
                        let info = self.session_ready(id.to_owned(), &v);
                        let _ = r.send(Ok(info));
                        self.launch_model();
                    }
                    None => {
                        let _ = r.send(Err(err(ErrorKind::ProtocolViolation, "session/new answered with no sessionId")));
                    }
                },
                Err(e) => {
                    let kind = kind_of(&e);
                    let message = if kind == ErrorKind::SignInRequired {
                        // Never `authenticate` with a method the agent runs
                        // through a browser: the person signs in with the
                        // agent's own command, and the host opens again.
                        format!("the agent says you are not signed in ({}): sign in with the agent's own sign-in command, then open it again", words(&e))
                    } else {
                        format!("the agent refused a new session: {}", words(&e))
                    };
                    let _ = r.send(Err(err(kind, message)));
                }
            },
            PendingKind::Resume { reply, id, kind } => match result {
                Ok(v) => {
                    self.session_ready(id, &v);
                    let _ = reply.send(Ok(kind));
                }
                // A sign-in the agent needs is a sign-in, as at
                // `session/new`, never a failed resume (that would distrust
                // a good pin). Any other error from resume or load is a
                // failed resume; the vendor's own words go along.
                Err(e) if kind_of(&e) == ErrorKind::SignInRequired => {
                    let m = format!("the agent says you are not signed in ({}): sign in with the agent's own sign-in command, then open it again", words(&e));
                    let _ = reply.send(Err(err(ErrorKind::SignInRequired, m)));
                }
                Err(e) => {
                    let _ = reply.send(Err(err(ErrorKind::ResumeFailed, format!("the agent could not resume the session: {}", words(&e)))));
                }
            },
            PendingKind::Prompt { turn_id } => self.on_prompt_reply(turn_id, result),
            PendingKind::Recover { turn_id, id } => match result {
                Ok(v) => {
                    self.session_ready(id, &v);
                    if self.turn.as_ref().is_some_and(|t| t.id == turn_id) {
                        self.send_prompt(&turn_id);
                    }
                }
                Err(e) => self.turn_failed_before_acceptance(
                    &turn_id,
                    err(ErrorKind::ProcessExited, format!("the agent no longer holds the session and could not resume it: {}", words(&e))),
                ),
            },
            PendingKind::SetModel { reply, model } => match result {
                Ok(v) => {
                    if let Some(m) = model_option(&v) {
                        self.model_option = Some(m);
                    }
                    if let Some(mut info) = self.info.clone() {
                        info.model = Some(model);
                        if let Some(m) = self.model_option.as_ref().filter(|m| !m.models.is_empty()) {
                            info.models = m.models.clone();
                        }
                        self.info = Some(info.clone());
                        self.emit(Event::Session(info));
                    }
                    if let Some(r) = reply {
                        let _ = r.send(Ok(()));
                    }
                }
                Err(e) => {
                    let e = err(kind_of(&e), format!("the agent did not switch the model: {}", words(&e)));
                    match reply {
                        Some(r) => drop(r.send(Err(e))),
                        None => self.log(LogLevel::Warn, "the agent did not switch to the launch's model"),
                    }
                }
            },
            PendingKind::SessionClose(r) => {
                let _ = r.send(Ok(()));
                self.finish_close();
            }
        }
    }

    // ── deadlines ─────────────────────────────────────────────────────

    fn on_timer(&mut self) {
        let now = Instant::now();
        let due: Vec<u64> = self.pending.iter().filter(|(_, p)| p.deadline.is_some_and(|d| d <= now)).map(|(t, _)| *t).collect();
        for tag in due {
            let Some(p) = self.pending.remove(&tag) else { continue };
            // Ask the agent to drop it (`$/cancel_request`); a late answer is
            // ignored.
            let _ = p.handle.cancel();
            let words = match p.silence {
                Some(s) => format!("the agent went silent for {} s during {}", s.as_secs(), p.method),
                None => format!("the agent did not answer {} within its deadline", p.method),
            };
            self.log(LogLevel::Warn, &words);
            let e = err(ErrorKind::RequestTimeout, words);
            match p.kind {
                PendingKind::SessionClose(r) => {
                    let _ = r.send(Ok(()));
                    self.finish_close();
                }
                PendingKind::Init(r) | PendingKind::NewSession(r) => drop(r.send(Err(e))),
                PendingKind::Resume { reply, .. } => drop(reply.send(Err(e))),
                PendingKind::SetModel { reply, .. } => {
                    if let Some(r) = reply {
                        let _ = r.send(Err(e));
                    }
                }
                PendingKind::Prompt { turn_id } | PendingKind::Recover { turn_id, .. } => self.turn_failed_before_acceptance(&turn_id, e),
            }
        }
        // No evidence within the no-response timeout.
        if let Some(t) = self.turn.as_mut() {
            if !t.accepted && !t.abandoned && t.no_response_at.is_some_and(|d| d <= now) {
                t.abandoned = true;
                t.no_response_at = None;
                let waiter = t.waiter.take();
                let (id, delivery) = (t.id.clone(), t.delivery_id.clone());
                let secs = self.params.profile.no_response_timeout.unwrap_or(self.dl.default_no_response).as_secs();
                let e = err(ErrorKind::NoResponse, format!("the agent showed no sign of taking the message within {secs} s"));
                self.fail_start(id, delivery, waiter, e, TurnOutcome::Failed);
                let sid = self.session_id.clone().unwrap_or_default();
                let _ = self.notify("session/cancel", json!({"sessionId": sid}));
            }
        }
        let mut keep = VecDeque::new();
        for w in std::mem::take(&mut self.waiting) {
            if w.deadline <= now {
                let _ = w.reply.send(Err(err(ErrorKind::NoResponse, "the agent was still busy with an earlier message")));
            } else {
                keep.push_back(w);
            }
        }
        self.waiting = keep;
    }

    // ── snapshot, close, exit ─────────────────────────────────────────

    fn snapshot(&self) -> Vec<Event> {
        let mut out = Vec::new();
        if let Some(i) = &self.info {
            out.push(Event::Session(i.clone()));
        }
        if let Some(t) = self.turn.as_ref().filter(|t| t.accepted && !t.abandoned) {
            out.push(Event::TurnStarted(TurnStarted { turn_id: t.id.clone(), delivery_id: t.delivery_id.clone() }));
            out.extend(t.items.snapshot());
        }
        for p in &self.permissions {
            out.push(Event::ApprovalAsked(p.asked.clone()));
        }
        out
    }

    fn close(&mut self, r: Reply<()>) {
        match self.session_id.clone() {
            Some(sid) if self.facts.close => {
                if let Err((k, e)) = self.request("session/close", json!({"sessionId": sid}), Some(self.dl.close_session), PendingKind::SessionClose(r)) {
                    self.unsent(k, e);
                }
            }
            _ => {
                let _ = r.send(Ok(()));
                self.finish_close();
            }
        }
    }

    /// The session is closing: what is open settles, then the loop ends.
    fn finish_close(&mut self) {
        let waiting = std::mem::take(&mut self.waiting);
        self.withdraw_permissions(None);
        if self.turn.as_ref().is_some_and(|t| t.accepted && !t.abandoned) {
            self.end_turn(TurnOutcome::Interrupted, OutcomeSource::Protocol, Some("closed".into()));
        } else if let Some(t) = self.turn.take() {
            if !t.abandoned {
                let e = err(ErrorKind::ProcessExited, "the session closed before the agent took the message");
                self.fail_start(t.id, t.delivery_id, t.waiter, e, TurnOutcome::Failed);
            }
        }
        for w in waiting {
            let _ = w.reply.send(Err(err(ErrorKind::ProcessExited, "the session closed")));
        }
        self.log_unknown_counts();
        self.stop = true;
    }

    fn on_closed(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        let words = self.exited_words();
        let handshake_done = self.info.is_some();
        for (_, p) in std::mem::take(&mut self.pending) {
            match p.kind {
                PendingKind::Init(r) => drop(r.send(Err(err(ErrorKind::HandshakeFailed, words.clone())))),
                PendingKind::NewSession(r) => drop(r.send(Err(err(ErrorKind::ProcessExited, words.clone())))),
                PendingKind::Resume { reply, .. } => drop(reply.send(Err(err(ErrorKind::ResumeFailed, words.clone())))),
                PendingKind::SetModel { reply: Some(r), .. } => drop(r.send(Err(err(ErrorKind::ProcessExited, words.clone())))),
                PendingKind::SessionClose(r) => drop(r.send(Ok(()))),
                _ => {}
            }
        }
        let waiting = std::mem::take(&mut self.waiting);
        self.withdraw_permissions(None);
        if self.turn.as_ref().is_some_and(|t| t.accepted && !t.abandoned) {
            self.end_turn(TurnOutcome::Failed, OutcomeSource::Protocol, Some(format!("process_exited: {words}")));
        } else if let Some(t) = self.turn.take() {
            if !t.abandoned {
                self.fail_start(t.id, t.delivery_id, t.waiter, err(ErrorKind::ProcessExited, words.clone()), TurnOutcome::Failed);
            }
        }
        for w in waiting {
            let _ = w.reply.send(Err(err(ErrorKind::ProcessExited, words.clone())));
        }
        self.log_unknown_counts();
        if handshake_done && self.session_id.is_some() {
            self.emit(Event::Error(ErrorReport { error_kind: ErrorKind::ProcessExited, message: words }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sign-in method never sets a loader or proxy variable.
    #[test]
    fn a_sign_in_method_never_sets_a_loader_or_proxy_variable() {
        for n in ["LD_PRELOAD", "ld_library_path", "DYLD_INSERT_LIBRARIES", "HTTPS_PROXY", "all_proxy", "K5_EXAMPLE", "EXAMPLE_API_KEY"] {
            assert!(!sign_in_env_name_allowed(n, &["EXAMPLE_API_KEY".to_owned()]), "{n}");
        }
        assert!(sign_in_env_name_allowed("EXAMPLE_LOGIN_MODE", &[]));
    }

    fn meta(state: Value) -> Value {
        json!({"modelState": state})
    }

    #[test]
    fn an_oversized_model_list_is_capped_and_each_field_bounded() {
        let mut list: Vec<Value> = (0..MAX_MODELS + 50).map(|i| json!({"modelId": format!("model-{i}"), "name": "n"})).collect();
        list.insert(0, json!({"modelId": "x".repeat(MAX_MODEL_FIELD_BYTES + 1), "name": "too long an id"}));
        list.insert(1, json!({"modelId": "model-alpha", "name": "é".repeat(MAX_MODEL_FIELD_BYTES)}));
        let (models, current) = models_from_meta(Some(&meta(json!({"currentModelId": "model-alpha", "availableModels": list}))));
        assert_eq!(models.len(), MAX_MODELS);
        assert_eq!(models[0].id, "model-alpha", "a model with an oversized id is dropped");
        assert!(models[0].name.as_ref().unwrap().len() <= MAX_MODEL_FIELD_BYTES, "a long name is cut");
        assert_eq!(current.as_deref(), Some("model-alpha"));
        let (_, current) = models_from_meta(Some(&meta(json!({"currentModelId": "y".repeat(MAX_MODEL_FIELD_BYTES + 1)}))));
        assert_eq!(current, None);
    }

    #[test]
    fn a_wrong_type_or_garbage_is_ignored_never_a_panic() {
        for m in [
            json!(null),
            json!(5),
            json!("model-alpha"),
            json!({"modelState": 5}),
            json!({"modelState": []}),
            json!({"modelState": {"availableModels": "model-alpha", "currentModelId": 7}}),
            json!({"modelState": {"availableModels": [1, null, [], {"modelId": {}}, {"modelId": 3}, {"name": "no id"}]}}),
        ] {
            let (models, current) = models_from_meta(Some(&m));
            assert!(models.is_empty() && current.is_none(), "{m}");
            assert_eq!(version_from_meta(Some(&m)), None, "{m}");
        }
        assert_eq!(models_from_meta(None), (vec![], None));
        assert_eq!(version_from_meta(Some(&json!({"agentVersion": 123}))), None);
        assert_eq!(version_from_meta(Some(&json!({"agentVersion": "9".repeat(MAX_VERSION_BYTES + 1)}))), None);
        assert_eq!(version_from_meta(Some(&json!({"agentVersion": "9.9.9"}))).as_deref(), Some("9.9.9"));
        // A config option's list is bounded the same way.
        let opts = json!({"configOptions": [{"id": "model", "category": "model", "currentValue": 9, "options": [{"value": {}}, {"value": "model-beta"}, "garbage"]}]});
        let m = model_option(&opts).expect("the selector");
        assert_eq!((m.current, m.models.len()), (None, 1));
    }
}

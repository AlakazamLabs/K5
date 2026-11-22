//! The four `/pane/*` routes, typed, and what each answer means to the
//! pane. Paths, header and bodies are the contract's (`k5_agent_link`).

use std::path::PathBuf;
use std::time::Duration;

use k5_agent_link::{
    AckRequest, CommandsQuery, CommandsResponse, EventsRequest, EventsResponse, HelloRequest, HelloResponse, LinkError,
    LinkErrorKind, LinkItem, Numbered, PaneRunId, CONTRACT_VERSION, LINK_SECRET_HEADER, POLL_WAIT_SECS, ROUTE_ACK,
    ROUTE_COMMANDS, ROUTE_EVENTS, ROUTE_HELLO,
};
use serde::de::DeserializeOwned;

use super::http::{self, HttpError};

/// How long one short request (hello, events, ack) may take.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// How long the commands poll may take: well above the daemon's 20 s wait,
/// so a held poll is never given up early (a reply the daemon wrote and the
/// pane dropped would leave its commands sent and never acked), and below
/// `PANE_DEAD_AFTER_SECS` (45), leaving room to start the next poll.
pub const POLL_TIMEOUT: Duration = Duration::from_secs(30);

const _: () = assert!(POLL_TIMEOUT.as_secs() > POLL_WAIT_SECS + 5);
const _: () = assert!(POLL_TIMEOUT.as_secs() + 10 <= k5_agent_link::PANE_DEAD_AFTER_SECS);

/// What one request came to.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer<T> {
    /// 2xx, with the reply.
    Ok(T),
    /// 503: retry after this long (`not_ready`, or a store hiccup).
    Retry(Duration),
    /// 409 `stale_pane`: another pane run took over. Exit at once.
    Stale,
    /// 403 `ended`: the session was ended on purpose (the one refusal that
    /// ends the agent), with the daemon's words.
    Ended(String),
    /// Any other 403 (`claim_spent`, `peer_refused`, a kind this pane can't
    /// read), with the daemon's words: final at hello; after hello the link
    /// detaches instead.
    Refused(String),
    /// 500: a daemon fault waiting won't fix. Final, with its words.
    Fault(String),
    /// Any other refusal of this one request (400, 404, 405, 413, a 409
    /// that is not `stale_pane`): the request itself is wrong.
    Rejected { status: u16, message: String },
    /// No answer: the socket could not be reached, the connection broke, or
    /// the deadline passed.
    Down(String),
}

/// The pane's side of the link: the socket, its secret and its run id.
pub struct LinkClient {
    sock: PathBuf,
    secret: String,
    run: PaneRunId,
}

impl LinkClient {
    pub fn new(sock: PathBuf, secret: String, run: PaneRunId) -> LinkClient {
        LinkClient { sock, secret, run }
    }

    pub fn run(&self) -> &PaneRunId {
        &self.run
    }

    /// `POST /pane/hello`. `claim` on the first hello of this process only;
    /// later hellos present the same secret without it.
    pub fn hello(&self, claim: Option<&str>, last_event_seq: Option<u64>) -> Answer<HelloResponse> {
        let req = HelloRequest {
            contract_version: CONTRACT_VERSION,
            pane_version: env!("CARGO_PKG_VERSION").to_owned(),
            pane_run_id: self.run.clone(),
            last_event_seq,
            claim: claim.map(str::to_owned),
            link_secret: self.secret.clone(),
        };
        let body = match serde_json::to_vec(&req) {
            Ok(b) => b,
            Err(_) => return Answer::Rejected { status: 0, message: "hello did not encode".into() },
        };
        self.call(ROUTE_HELLO, "POST", ROUTE_HELLO, false, &body, REQUEST_TIMEOUT)
    }

    /// `POST /pane/events` with one batch.
    pub fn events(&self, events: Vec<Numbered<LinkItem>>) -> Answer<EventsResponse> {
        let req = EventsRequest { pane_run_id: self.run.clone(), events };
        match serde_json::to_vec(&req) {
            Ok(body) => self.call(ROUTE_EVENTS, "POST", ROUTE_EVENTS, true, &body, REQUEST_TIMEOUT),
            Err(_) => Answer::Rejected { status: 0, message: "a batch did not encode".into() },
        }
    }

    /// The JSON-encoded size of a batch request, for the byte cap.
    pub fn batch_body_len(&self, events: &[Numbered<LinkItem>]) -> usize {
        // The envelope around the elements, measured, plus each element.
        let envelope = serde_json::to_vec(&EventsRequest::<Numbered<LinkItem>> { pane_run_id: self.run.clone(), events: vec![] })
            .map(|v| v.len())
            .unwrap_or(64);
        envelope + events.iter().map(|e| k5_agent_link::encoded_len(e).unwrap_or(usize::MAX / 2) + 1).sum::<usize>()
    }

    /// `GET /pane/commands`, the long poll: the raw elements, decoded one
    /// by one by the caller.
    pub fn commands(&self, from: u64, wait: u64) -> Answer<Vec<serde_json::Value>> {
        let q = CommandsQuery { pane_run_id: self.run.clone(), from, wait };
        let target = format!("{ROUTE_COMMANDS}?{}", q.to_query());
        let timeout = if wait == 0 { REQUEST_TIMEOUT } else { POLL_TIMEOUT };
        match self.call::<CommandsResponse<serde_json::Value>>(ROUTE_COMMANDS, "GET", &target, true, b"", timeout) {
            Answer::Ok(r) => Answer::Ok(r.commands),
            other => other.map_never(),
        }
    }

    /// `POST /pane/ack`.
    pub fn ack(&self, ack: &AckRequest) -> Answer<()> {
        match serde_json::to_vec(ack) {
            Ok(body) => match self.call::<serde_json::Value>(ROUTE_ACK, "POST", ROUTE_ACK, true, &body, REQUEST_TIMEOUT) {
                Answer::Ok(_) => Answer::Ok(()),
                other => other.map_never(),
            },
            Err(_) => Answer::Rejected { status: 0, message: "an ack did not encode".into() },
        }
    }

    fn call<T: DeserializeOwned>(
        &self,
        route: &str,
        method: &str,
        target: &str,
        with_secret: bool,
        body: &[u8],
        timeout: Duration,
    ) -> Answer<T> {
        let headers: Vec<(&str, &str)> = if with_secret { vec![(LINK_SECRET_HEADER, self.secret.as_str())] } else { vec![] };
        match http::request(&self.sock, method, target, &headers, body, timeout) {
            Ok(resp) => classify(route, resp.status, &resp.body),
            Err(e @ (HttpError::Connect(_) | HttpError::Timeout | HttpError::Broken(_))) => Answer::Down(e.to_string()),
        }
    }
}

impl<T> Answer<T> {
    /// Every answer but `Ok`, re-typed.
    fn map_never<U>(self) -> Answer<U> {
        match self {
            Answer::Ok(_) => unreachable!("map_never on Ok"),
            Answer::Retry(d) => Answer::Retry(d),
            Answer::Stale => Answer::Stale,
            Answer::Ended(m) => Answer::Ended(m),
            Answer::Refused(m) => Answer::Refused(m),
            Answer::Fault(m) => Answer::Fault(m),
            Answer::Rejected { status, message } => Answer::Rejected { status, message },
            Answer::Down(m) => Answer::Down(m),
        }
    }
}

/// The most a 503 asks the pane to wait, and the wait when it names none.
const RETRY_CAP: Duration = Duration::from_secs(30);
const RETRY_DEFAULT: Duration = Duration::from_millis(500);

/// What a reply means. The status decides (a pane that cannot read a newer
/// `error_kind` still acts on the status); the body gives the words.
pub fn classify<T: DeserializeOwned>(route: &str, status: u16, body: &[u8]) -> Answer<T> {
    let link_error: Option<LinkError> = serde_json::from_slice(body).ok();
    let message = || {
        link_error
            .as_ref()
            .map(|e| e.message.clone())
            .or_else(|| {
                serde_json::from_slice::<serde_json::Value>(body)
                    .ok()
                    .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_owned))
            })
            .unwrap_or_else(|| format!("{route} answered {status}"))
    };
    match status {
        200..=299 => {
            let parsed = if body.is_empty() { serde_json::from_slice(b"null") } else { serde_json::from_slice(body) };
            match parsed {
                Ok(v) => Answer::Ok(v),
                Err(_) => Answer::Rejected { status, message: format!("{route}: the reply is not the route's body") },
            }
        }
        503 => {
            let ms = link_error.as_ref().and_then(|e| e.retry_after_ms);
            Answer::Retry(ms.map(Duration::from_millis).unwrap_or(RETRY_DEFAULT).min(RETRY_CAP))
        }
        409 if link_error.as_ref().is_some_and(|e| e.error_kind == LinkErrorKind::StalePane) => Answer::Stale,
        403 if link_error.as_ref().is_some_and(|e| e.error_kind == LinkErrorKind::Ended) => Answer::Ended(message()),
        403 => Answer::Refused(message()),
        500 => Answer::Fault(message()),
        _ => Answer::Rejected { status, message: message() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(kind: &str, msg: &str, retry: Option<u64>) -> Vec<u8> {
        let mut v = serde_json::json!({"error_kind": kind, "message": msg});
        if let Some(r) = retry {
            v["retry_after_ms"] = r.into();
        }
        v.to_string().into_bytes()
    }

    #[test]
    fn each_status_means_what_the_contract_says() {
        let c = |s: u16, b: Vec<u8>| classify::<serde_json::Value>("/pane/x", s, &b);
        assert_eq!(c(503, link("not_ready", "wait", Some(250))), Answer::Retry(Duration::from_millis(250)));
        assert_eq!(c(503, link("not_ready", "wait", Some(10_000_000))), Answer::Retry(RETRY_CAP));
        assert_eq!(c(409, link("stale_pane", "newer", None)), Answer::Stale);
        assert_eq!(c(403, link("claim_spent", "used", None)), Answer::Refused("used".into()));
        assert_eq!(c(403, link("peer_refused", "not you", None)), Answer::Refused("not you".into()));
        assert_eq!(c(403, link("ended", "the owner stopped it", None)), Answer::Ended("the owner stopped it".into()));
        assert_eq!(c(500, br#"{"error":"the stored launch does not parse"}"#.to_vec()), Answer::Fault("the stored launch does not parse".into()));
        assert_eq!(
            c(409, br#"{"error":"that command was never sent"}"#.to_vec()),
            Answer::Rejected { status: 409, message: "that command was never sent".into() }
        );
        assert!(matches!(c(413, link("too_large", "big", None)), Answer::Rejected { status: 413, .. }));
        assert_eq!(classify::<()>("/pane/ack", 204, b""), Answer::Ok(()));
        // A newer error kind the pane can't read: the status still decides.
        assert_eq!(c(503, br#"{"error_kind":"brand_new","message":"x"}"#.to_vec()), Answer::Retry(RETRY_DEFAULT));
    }
}

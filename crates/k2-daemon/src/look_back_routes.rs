//! `/cli/look-back*` — a person's own look back at their year
//! (`k2_core::look_back` counts it).
//!
//! | Method | Path | Query / body | Answer |
//! |---|---|---|---|
//! | GET  | `/cli/look-back` | `?year=&tz=` | the scenes, for the person who asks |
//! | GET  | `/cli/look-back/choice` | `?year=` | `{schema, year, who, show, choice}`; counts nothing |
//! | POST | `/cli/look-back/choice` | `{year, choice}` | the same |
//!
//! **Who.** A person, about themselves only: the login comes from the
//! credential, and there is no way to name another one, not for the Owner
//! either. A Voice & Chat only login, an agent or a terminal inside the app
//! (their passports), App passes and API keys are refused, before their body is
//! looked at. The scenes built on the message log and on usage go only to a
//! person who may see those here (Owner, Admin).
//!
//! **Load.** One count at a time on a server; whoever asks meanwhile gets 503
//! `busy` with the seconds to wait, and no worker waits for it.

use std::collections::HashMap;

use k2_core::connect_users::Role;
use k2_core::look_back::{self, choice, who, Asker, No, Person};
use serde_json::{json, Value};

use crate::caller_who::Who;
use crate::cli_response::CliResponse;

pub const LOOK_BACK: &str = "/cli/look-back";
pub const CHOICE: &str = "/cli/look-back/choice";

/// Largest body: a year and a word.
pub const MAX_BODY: usize = 1024;

pub fn is_route(p: &str) -> bool {
    p == LOOK_BACK || p == CHOICE
}

fn error(status: &'static str, code: &str, hint: &str) -> CliResponse {
    CliResponse {
        status,
        content_type: "application/json",
        body: json!({ "ok": false, "error": { "code": code, "hint": hint } }).to_string(),
    }
}

fn not_for_you() -> CliResponse {
    error("403 Forbidden", "not_for_you", "a look back is a person's own: sign in with your own login")
}

/// Anything that reaches these paths outside the dispatcher's own arm (an
/// agent's cell socket, the GET chain) is no person.
pub fn refuse_outside_person_arm(path: &str) -> Option<CliResponse> {
    is_route(path).then(not_for_you)
}

/// The person asking, or why there is none. The rights stand here, before any
/// work.
fn asker(who: &Who) -> Result<Asker, CliResponse> {
    match who {
        Who::Owner => Ok(Asker::OwnerToken),
        Who::Login { username, role } if *role >= Role::Member => Ok(Asker::Login(username.clone())),
        Who::Login { .. } | Who::Agent { .. } | Who::Shell { .. } | Who::Wrong => Err(not_for_you()),
        Who::Invalid => Err(CliResponse::forbidden()),
    }
}

fn person(who: &Who) -> Result<Person, CliResponse> {
    match who::person(&asker(who)?) {
        Ok(Some(p)) => Ok(p),
        Ok(None) => Err(not_for_you()),
        Err(e) => Err(store(e)),
    }
}

fn store(e: String) -> CliResponse {
    k2_core::log_debug!("[look-back] {e}");
    error("500 Internal Server Error", "store", "the server couldn't read or keep this; its log says why")
}

fn bad_year() -> CliResponse {
    error("400 Bad Request", "bad_year", "year: four digits, from 2026 to this year")
}

/// The dispatcher's arm for `p` (one of ours; `path` and `query` as sent).
/// `false`: the body wasn't read to its end, so the connection is over.
#[allow(clippy::too_many_arguments)]
pub async fn serve(
    stream: &mut tokio::net::TcpStream,
    buf: &mut [u8],
    p: &str,
    path: &str,
    query: &str,
    is_post: bool,
    bearer: Option<&str>,
    owner_token: &str,
) -> bool {
    use crate::routes::http;
    use tokio::io::AsyncReadExt;
    let who = crate::caller_who::who_from_tcp(query, bearer, owner_token);
    if let Err(r) = asker(&who) {
        if is_post {
            // Theirs is refused whatever it is or how long.
            if let Err(rest) = http::read_post_body_capped(stream, buf, MAX_BODY).await {
                http::refuse_body_too_large(stream, &rest, r.status, r.content_type, &r.body).await;
                return false;
            }
        } else {
            let _ = stream.read(buf).await;
        }
        send(stream, &r, "").await;
        return true;
    }
    let body = if is_post {
        match http::read_post_body_capped(stream, buf, MAX_BODY).await {
            Ok(b) => b,
            Err(rest) => {
                let r = error("413 Payload Too Large", "body_too_large", "a look back choice is a year and a word");
                http::refuse_body_too_large(stream, &rest, r.status, r.content_type, &r.body).await;
                return false;
            }
        }
    } else {
        let _ = stream.read(buf).await;
        Vec::new()
    };
    // Taken before a worker is, and kept until the count has ended, also when
    // whoever asked has gone.
    let permit = if p == LOOK_BACK && !is_post {
        match COUNTING.try_acquire() {
            Ok(permit) => Some(permit),
            Err(_) => {
                send_busy(stream, 2).await;
                return true;
            }
        }
    } else {
        None
    };
    let params = http::parse_params(path, query);
    let p = p.to_string();
    let r = crate::rt::spawn_blocking(move || {
        let _permit = permit;
        handle(&p, &who, is_post, &body, &params)
    })
    .await
    .unwrap_or_else(|e| Ok(CliResponse::internal_error(format!("worker join: {e}"))));
    match r {
        Ok(r) => send(stream, &r, "").await,
        Err(Busy(seconds)) => send_busy(stream, seconds).await,
    }
    true
}

/// One count at a time on this server.
static COUNTING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

/// Ask again in so many seconds.
#[derive(Debug, PartialEq, Eq)]
pub struct Busy(u64);

/// The seconds in the body, too: the app doesn't see the header.
async fn send_busy(stream: &mut tokio::net::TcpStream, seconds: u64) {
    let (r, seconds) = busy(seconds);
    send(stream, &r, &format!("Retry-After: {seconds}\r\n")).await;
}

fn busy(seconds: u64) -> (CliResponse, u64) {
    let seconds = seconds.clamp(1, 10);
    let hint = "a look back is being counted on this server; ask again in a moment";
    let r = CliResponse {
        status: "503 Service Unavailable",
        content_type: "application/json",
        body: json!({ "ok": false, "error": { "code": "busy", "hint": hint, "retryAfter": seconds } }).to_string(),
    };
    (r, seconds)
}

/// A person's own numbers and choice stay in no cache on the way.
async fn send(stream: &mut tokio::net::TcpStream, r: &CliResponse, extra: &str) {
    let headers = format!("Cache-Control: no-store\r\n{extra}");
    crate::routes::http::send_response_with_headers(stream, r.status, r.content_type, &r.body, &headers).await;
}

/// Answer one request (blocking).
pub fn handle(path: &str, who: &Who, is_post: bool, body: &[u8], params: &HashMap<String, String>) -> Result<CliResponse, Busy> {
    let now = chrono::Utc::now().timestamp();
    let person = match person(who) {
        Ok(p) => p,
        Err(r) => return Ok(r),
    };
    let param = |k: &str| params.get(k).map(String::as_str);
    Ok(match (path, is_post) {
        (LOOK_BACK, false) => {
            let Some(tz) = look_back::parse_zone(param("tz")) else {
                return Ok(error("400 Bad Request", "bad_tz", "tz: an IANA zone name like America/Los_Angeles"));
            };
            let Some(year) = look_back::parse_year(param("year"), tz, now) else { return Ok(bad_year()) };
            match look_back::answer(&person, year, tz, who.is_admin(), now) {
                Ok(v) => CliResponse::ok_json(v.to_string()),
                Err(No::Busy(seconds)) => return Err(Busy(seconds)),
                Err(No::Unread(e)) => store(e),
            }
        }
        (CHOICE, false) => match choice_year(param("year"), now) {
            Some(year) => choice_answer(&person, year, now),
            None => bad_year(),
        },
        (CHOICE, true) => {
            let body: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            let year = body["year"].as_i64().map(|y| y.to_string());
            let Some(year) = choice_year(year.as_deref(), now) else { return Ok(bad_year()) };
            let Some(word) = body["choice"].as_str().filter(|c| choice::CHOICES.contains(c)) else {
                return Ok(error("400 Bad Request", "bad_choice", "choice: \"seen\" or \"declined\""));
            };
            match keep(&person, year, word) {
                Ok(()) => choice_answer(&person, year, now),
                Err(e) => store(e),
            }
        }
        _ => CliResponse::method_not_allowed(),
    })
}

/// A choice's year goes by the server's clock, a day ahead of it at most (a
/// page east of it is in the new year first).
fn choice_year(raw: Option<&str>, now: i64) -> Option<i32> {
    look_back::parse_year(raw, chrono_tz::UTC, now + 86_400)
}

fn keep(person: &Person, year: i32, word: &str) -> Result<(), String> {
    let mut people: Vec<String> = k2_core::connect_users::login_facts()?.0.iter().map(|l| l.key()).collect();
    people.push(person.key.clone());
    choice::set(&person.key, year, word, &people)
}

fn choice_answer(person: &Person, year: i32, now: i64) -> CliResponse {
    match choice::get(&person.key, year) {
        Ok(c) => CliResponse::ok_json(json!({ "schema": 1, "year": year, "who": person.word(), "show": choice::offered(year, now), "choice": c }).to_string()),
        Err(e) => store(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login(role: Role) -> Who {
        Who::Login { username: "ada".into(), role }
    }

    fn passport(shell: bool) -> Who {
        let (project_id, session_id) = ("p".to_string(), "s".to_string());
        if shell { Who::Shell { project_id, session_id } } else { Who::Agent { project_id, session_id } }
    }

    #[test]
    fn only_a_person_asks_and_only_as_themselves() {
        assert_eq!(asker(&Who::Owner).ok(), Some(Asker::OwnerToken));
        for role in [Role::Member, Role::Admin, Role::Owner] {
            assert_eq!(asker(&login(role)).ok(), Some(Asker::Login("ada".into())), "{role:?}");
        }
        for who in [login(Role::VoiceChat), passport(false), passport(true), Who::Wrong, Who::Invalid] {
            let r = asker(&who).expect_err("refused");
            assert_eq!(r.status, "403 Forbidden", "{who:?}");
        }
    }

    #[test]
    fn busy_says_when_to_ask_again() {
        for (asked, told) in [(0, 1), (3, 3), (600, 10)] {
            let (r, header) = busy(asked);
            assert_eq!((r.status, header), ("503 Service Unavailable", told), "the header says the same");
            let v: Value = serde_json::from_str(&r.body).expect("json");
            assert_eq!((&v["error"]["code"], &v["error"]["retryAfter"]), (&"busy".into(), &told.into()));
        }
    }

    /// The refusal comes before anything is read: every path, every verb.
    #[test]
    fn a_refused_caller_gets_the_same_answer_everywhere() {
        for who in [login(Role::VoiceChat), passport(false), passport(true), Who::Wrong] {
            for (path, post) in [(LOOK_BACK, false), (LOOK_BACK, true), (CHOICE, false), (CHOICE, true)] {
                let r = handle(path, &who, post, br#"{"year":2026,"choice":"seen"}"#, &HashMap::new()).expect("refused at once");
                assert_eq!(r.status, "403 Forbidden", "{who:?} {path}");
                assert!(r.body.contains("not_for_you"), "{}", r.body);
            }
        }
        assert!(refuse_outside_person_arm(LOOK_BACK).is_some() && refuse_outside_person_arm(CHOICE).is_some());
        assert!(refuse_outside_person_arm("/cli/look-backs").is_none());
    }
}

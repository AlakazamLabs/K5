//! What a session read last: `Reader` before any byte of a delivery, its
//! person's words only for that delivery's own accepted text with nothing
//! else in between, and never an older post's left standing.

use super::*;
use crate::inject_steps::{self, StepsEnd, Terminal};
use k2_core::inject_flow::InjectAction;

const BODY: &[u8] = b"\x1b[200~hello\x1b[201~";

fn session() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn input(s: &str) -> Option<Input> {
    record(s).map(|r| r.input)
}

fn person(msg: &str) -> Option<Input> {
    Some(Input::Person { msg: msg.into() })
}

/// A terminal as the daemon's: each write first tells the record
/// (`LiveSession::write`), the text step confirms the delivery.
struct Term {
    session: String,
    delivery: Delivery,
}

impl Terminal for Term {
    fn write(&mut self, _: &[u8]) -> std::io::Result<()> {
        wrote(&self.session);
        Ok(())
    }
    fn prompt_open(&mut self) -> bool {
        false
    }
    fn alive(&mut self) -> bool {
        true
    }
    fn sleep(&mut self, _: u64) {}
    fn text_accepted(&mut self) {
        self.delivery.text_in();
    }
}

/// A whole delivery into `s`: `msg` marks it as its person's.
fn deliver(s: &str, msg: Option<&str>, actions: Vec<InjectAction>, text_at: Option<usize>) -> StepsEnd {
    let run = || {
        let mut t = Term { session: s.to_string(), delivery: Delivery::begin(s, false) };
        inject_steps::run(actions, text_at, false, 0, &mut t)
    };
    match msg {
        Some(m) => as_person(m, run),
        None => run(),
    }
}

fn flow() -> (Vec<InjectAction>, Option<usize>) {
    inject_steps::compile(&k2_core::inject_flow::default_inject_flow(), BODY)
}

/// Only a line typed in inside `as_person` (the compose arm's mark) is
/// the person's, its own Returns after it keep it; an untrusted line never
/// is. Bite: let `wrote` move the generation for the open delivery's own
/// bytes, and the person's Returns wipe their own words.
#[test]
fn a_line_is_the_persons_only_inside_as_person_and_never_untrusted() {
    let s = session();
    assert_eq!(person_line(&s), None, "nothing read");
    let (a, at) = flow();
    assert_eq!(deliver(&s, Some("m1"), a, at), StepsEnd::Delivered);
    assert_eq!(person_line(&s).as_deref(), Some("m1"), "its text and its Returns");
    let (a, at) = flow();
    deliver(&s, None, a, at);
    assert_eq!(person_line(&s), None, "a line outside as_person is reader content");
    as_person("m2", || {
        let d = Delivery::begin(&s, true);
        d.text_in();
    });
    assert_eq!(person_line(&s), None, "an untrusted line is never a person's");
    assert!(PERSON.with(|p| p.borrow().is_none()), "the mark ends with as_person");
    assert!(OPEN.with(|o| o.borrow().is_none()), "the delivery ends with its value");
}

/// A delivery whose text goes in as anything but its marked step (split,
/// wrapped, a flow with no text step at all) still says `Reader` from its
/// first byte: an older post's words never stay. Bite: in `begin`, keep
/// the record's input and only move the generation.
#[test]
fn a_delivery_whose_text_is_not_one_marked_write_still_updates_the_record() {
    let s = session();
    let (a, at) = flow();
    deliver(&s, Some("m1"), a, at);
    assert_eq!(input(&s), person("m1"));
    // The text in two writes, no step marked as the text.
    let split = vec![InjectAction::Write(b"hel".to_vec()), InjectAction::Write(b"lo".to_vec()), InjectAction::Write(b"\r".to_vec())];
    assert_eq!(deliver(&s, None, split.clone(), None), StepsEnd::Delivered);
    assert_eq!(input(&s), Some(Input::Reader), "reader content went in after the person's words");
    // Its own post, typed some other way: still never its person's.
    let (a, at) = flow();
    deliver(&s, Some("m2"), a, at);
    deliver(&s, Some("m2"), split, None);
    assert_eq!(input(&s), Some(Input::Reader), "no text step accepted, no person's words");
    // A delivery refused before any byte still recorded Reader first.
    let (a, at) = flow();
    deliver(&s, Some("m3"), a, at);
    as_person("m4", || drop(Delivery::begin(&s, false)));
    assert_eq!(input(&s), Some(Input::Reader));
}

/// Reader content after a person's post, by any writer, never leaves the
/// person standing; and a line that goes in between a person's delivery's
/// start and its text makes that text reader content too. Bite: drop the
/// generation check in `text_in`.
#[test]
fn reader_content_after_a_persons_post_never_leaves_the_person_standing() {
    let s = session();
    let (a, at) = flow();
    deliver(&s, Some("m1"), a, at);
    assert_eq!(person_line(&s).as_deref(), Some("m1"));
    wrote(&s);
    assert_eq!(input(&s), Some(Input::Reader), "a plain write after the person's words");
    // Another writer's line lands while the person's delivery is open.
    as_person("m2", || {
        let d = Delivery::begin(&s, false);
        let other = s.clone();
        std::thread::spawn(move || wrote(&other)).join().expect("the other writer");
        d.text_in();
    });
    assert_eq!(input(&s), Some(Input::Reader), "something else went in between its start and its text");
    // With nothing between, the same delivery is the person's.
    as_person("m3", || Delivery::begin(&s, false).text_in());
    assert_eq!(input(&s), person("m3"));
}

/// A retry that types no text (its Returns only) keeps its own post's
/// record while nothing went in since, and otherwise says `Reader`: it
/// never sets an older post's words, nor its own. Bite: in `resume`, keep
/// whatever stands instead of `begin`.
#[test]
fn a_retry_that_types_nothing_never_sets_the_person_for_an_older_post() {
    let s = session();
    as_person("m1", || Delivery::begin(&s, false).text_in());
    let enter = || {
        let mut t = Term { session: s.clone(), delivery: Delivery::resume(&s, false) };
        inject_steps::run(vec![InjectAction::Write(b"\r".to_vec())], None, true, 0, &mut t)
    };
    as_person("m1", enter);
    assert_eq!(input(&s), person("m1"), "its own text, then its Enter, nothing between");
    // Another post's record stands: its retry never keeps that one.
    as_person("m2", enter);
    assert_eq!(input(&s), Some(Input::Reader), "m2's Enter after m1's record");
    // Reader content went in after its text: its Enter never brings it back.
    as_person("m3", || Delivery::begin(&s, false).text_in());
    wrote(&s);
    as_person("m3", enter);
    assert_eq!(input(&s), Some(Input::Reader), "its Enter after reader content");
    // No person at all, or untrusted: never kept.
    as_person("m4", || Delivery::begin(&s, false).text_in());
    enter();
    assert_eq!(input(&s), Some(Input::Reader), "an Enter with no person's mark");
    as_person("m5", || Delivery::begin(&s, false).text_in());
    as_person("m5", || drop(Delivery::resume(&s, true)));
    assert_eq!(input(&s), Some(Input::Reader), "an untrusted retry");
}

/// A held line typed again later, whole, is its person's only under its
/// own post and only with nothing between its start and its text.
#[test]
fn a_held_line_typed_again_is_the_persons_only_with_its_own_post() {
    let s = session();
    as_person("m1", || Delivery::begin(&s, false).text_in());
    wrote(&s);
    // Typed again whole under its own post: its words, that post's id.
    let (a, at) = flow();
    deliver(&s, Some("m1"), a, at);
    assert_eq!(record(&s).map(|r| (r.input, r.post)), Some((Input::Person { msg: "m1".into() }, Some("m1".into()))));
    // Typed again with no person's mark: reader content.
    let (a, at) = flow();
    deliver(&s, None, a, at);
    assert_eq!(input(&s), Some(Input::Reader));
}

/// A write into a session nothing was ever typed into leaves no record.
#[test]
fn a_write_into_an_unrecorded_session_records_nothing() {
    let s = session();
    wrote(&s);
    assert_eq!(record(&s), None);
}

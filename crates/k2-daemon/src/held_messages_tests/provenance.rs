//! A held line typed in later, on a real terminal: what its session read
//! last is its person's words only under its own post, with nothing else
//! gone in since its text.

use super::rig::Rig;
use super::{assert_held, send};
use crate::admin_agent::provenance::{person_line, set_for_tests, Input};

/// The prompt opens after the person's text went in and before its Enter;
/// once answered, the held line gets its Enter alone. It keeps its own
/// post's words when nothing went in meanwhile, and never brings back, or
/// keeps, another post's; one byte of anyone else's text after it is
/// reader content. Bites: let `Delivery::resume` keep any person's record
/// whatever its post; drop the record from `LiveSession::write`.
#[test]
fn a_held_line_typed_later_is_the_persons_only_under_its_own_post() {
    let _db = k2_core::db::scoped_for_test();
    for other in [false, true] {
        let mut rig = Rig::start("claude");
        rig.scene("trap");
        let sid = rig.id();
        let answer = crate::admin_agent::provenance::as_person("m1", || send(&rig, "run the tests please"));
        assert_held(&answer);
        assert_eq!(person_line(&sid).as_deref(), Some("m1"), "other={other}: its text went in before the prompt opened");
        if other {
            // Another post's line went in while it waited.
            set_for_tests(&sid, Input::Person { msg: "m0".into() });
        }
        rig.scene("idle");
        assert_eq!(rig.wait_received(1), vec!["[from sales] run the tests please".to_string()], "other={other}");
        let want = if other { None } else { Some("m1") };
        assert_eq!(person_line(&sid).as_deref(), want, "other={other}: after its Enter alone");
        if !other {
            // One byte of anyone else's text after it: reader content.
            rig.live.write(b"x").expect("a byte from another writer");
            assert_eq!(person_line(&sid), None, "a write after the person's words");
        }
    }
}

/// A held line found sent from the terminal already is never typed again,
/// and what the session read is as for its Enter alone: its own post's
/// words stay only when nothing went in since, and another post's never.
/// Bite: return on `TextIs::Sent` without `Delivery::resume`.
#[test]
fn a_held_line_found_sent_keeps_only_its_own_posts_words() {
    use crate::admin_agent::provenance::as_person;
    use crate::held_messages::{Progress, Tried};
    let _db = k2_core::db::scoped_for_test();
    let line = "[from sales] run the tests please";
    for other in [false, true] {
        let mut rig = Rig::start("claude");
        rig.scene("idle");
        let sid = rig.id();
        as_person("m1", || send(&rig, "run the tests please"));
        assert_eq!(rig.wait_received(1), vec![line.to_string()], "other={other}");
        assert_eq!(person_line(&sid).as_deref(), Some("m1"), "other={other}: its own words");
        if other {
            set_for_tests(&sid, Input::Person { msg: "m0".into() });
        }
        let typed = Progress { typed: true, ..Progress::default() };
        let tried = as_person("m1", || crate::workspace_msg::type_held(&rig.live, line, false, typed, None));
        assert!(matches!(tried, Tried::Typed { .. }), "other={other}: found sent, so delivered");
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert_eq!(rig.received(), vec![line.to_string()], "other={other}: never typed twice");
        let want = if other { None } else { Some("m1") };
        assert_eq!(person_line(&sid).as_deref(), want, "other={other}");
    }
}

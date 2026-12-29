//! When a question that no event told of reaches the row, and when not.

use super::*;
use crate::held_messages_tests::rig::Rig;
use k2_core::activity::TitleSignal;

fn agent(typed_at: Option<i64>) -> Agent {
    Agent { session: "s".into(), harness: "codex".into(), typed_at, title_asks: false, waits: false, by_screen: false, output_at: None }
}

/// The agent of `rig`, as the watch finds it.
fn found(rig: &Rig) -> Agent {
    activity_store::to_look_at().into_iter().find(|a| a.session == rig.id()).expect("it is looked at")
}

fn display(rig: &Rig) -> String {
    activity_store::row_json(&rig.id()).expect("a row")["display"].as_str().expect("a display").to_string()
}

/// Looks at `rig` as the watch does, over `secs` of its clock.
fn over(looks: &mut Looks, rig: &Rig, from: i64, secs: i64) -> i64 {
    let step = LOOK_EVERY.as_millis() as i64;
    let mut at = from;
    while at <= from + secs * 1000 {
        let a = found(rig);
        pass(looks, &a, question_on(&a), at);
        at += step;
    }
    at
}

const T: i64 = 1_000_000;

/// Bite: tell it at the first look.
#[test]
fn a_question_is_told_once_after_it_has_stood_still() {
    let mut l = Looks::default();
    let a = agent(None);
    for at in [0, 2_000, STANDS_MS - 1] {
        assert_eq!(l.look(&a, Some(7), T + at), None, "{at}");
    }
    assert_eq!(l.look(&a, Some(7), T + STANDS_MS), Some(Says::Asks(T)));
    let told = Agent { waits: true, by_screen: true, ..a.clone() };
    assert_eq!(l.look(&told, Some(7), T + 60_000), None, "once");
    // The next one, right after it, is told anew.
    assert_eq!(l.look(&told, Some(8), T + 62_000), None);
    assert_eq!(l.look(&told, Some(8), T + 62_000 + STANDS_MS), Some(Says::Asks(T + 62_000)));
}

/// Bite: end it at the first look without it, or never.
#[test]
fn it_is_over_after_two_looks_without_it() {
    let mut l = Looks::default();
    let a = agent(None);
    l.look(&a, Some(7), T);
    assert_eq!(l.look(&a, Some(7), T + STANDS_MS), Some(Says::Asks(T)));
    let told = Agent { waits: true, by_screen: true, ..a.clone() };
    assert_eq!(l.look(&told, None, T + 7_000), None, "one look can fall between two pictures");
    assert_eq!(l.look(&told, Some(7), T + 9_000), None, "it was still there");
    assert_eq!((l.look(&told, None, T + 11_000), l.look(&told, None, T + 13_000)), (None, Some(Says::Over)));
    assert_eq!(l.look(&a, None, T + 15_000), None, "once");
    // One the row knew before this watch did.
    let mut l = Looks::default();
    assert_eq!((l.look(&told, None, T), l.look(&told, None, T + 2_000)), (None, Some(Says::Over)));
    // One an event told of ends by that way, never here.
    let hooks = Agent { waits: true, by_screen: false, ..a };
    let mut l = Looks::default();
    l.look(&hooks, Some(7), T);
    assert_eq!((l.look(&hooks, None, T + 2_000), l.look(&hooks, None, T + 4_000)), (None, None));
}

/// Bite: leave `waits` out: it is told a second time, and whoever answers for
/// the person hears it twice.
#[test]
fn a_row_that_waits_already_hears_nothing_new() {
    for by_screen in [true, false] {
        let mut l = Looks::default();
        let a = Agent { waits: true, by_screen, ..agent(None) };
        assert!((0..20).all(|i| l.look(&a, Some(7), T + i * 2_000).is_none()), "{by_screen}");
    }
}

/// The row knew of the question, by whatever way, and lost it while it stands.
/// Bite: take what was told for good.
#[test]
fn a_question_the_row_lost_is_told_again() {
    for by_screen in [true, false] {
        let mut l = Looks::default();
        let knew = Agent { waits: true, by_screen, ..agent(None) };
        assert_eq!((l.look(&knew, Some(7), T), l.look(&knew, Some(7), T + 2_000)), (None, None));
        let lost = agent(None);
        assert_eq!(l.look(&lost, Some(7), T + 4_000), None, "it may just have been answered");
        assert_eq!(l.due(&lost), Some(T + 4_000 + STANDS_MS));
        assert_eq!(l.look(&lost, Some(7), T + 4_000 + STANDS_MS), Some(Says::Asks(T + 4_000)), "{by_screen}");
    }
}

/// A row that loses it over and over: three times more, each later than the one
/// before, and then never. An answer that takes a moment to leave the screen
/// rings nobody. Bite: start with the first wait each time.
#[test]
fn one_question_rings_only_so_often() {
    let mut l = Looks::default();
    let step = LOOK_EVERY.as_millis() as i64;
    let (mut waits, mut rang) = (false, Vec::new());
    for i in 0..(24 * 60 * 60_000 / step) {
        let at = T + i * step;
        // Told, and at the next look something has taken it away again.
        let asks = l.look(&Agent { waits, by_screen: waits, ..agent(None) }, Some(7), at);
        waits = asks.is_some();
        rang.extend(asks.map(|_| at - T));
    }
    assert_eq!(rang.len(), 1 + AGAIN_MS.len(), "a day of it: {rang:?}");
    let gaps: Vec<i64> = rang.windows(2).map(|w| w[1] - w[0]).collect();
    assert!(gaps.iter().zip(AGAIN_MS).all(|(g, w)| (w..w + 4 * step).contains(g)), "{gaps:?}");

    let mut l = Looks::default();
    l.look(&Agent { waits: true, ..agent(None) }, Some(7), T);
    // Answered: the row goes on at once, the screen 4 seconds later.
    assert!((1..=2).all(|i| l.look(&agent(None), Some(7), T + i * step).is_none()));
    assert!((3..9).all(|i| l.look(&agent(None), None, T + i * step).is_none()));
}

/// The same on a real terminal, as Codex 0.177.3 did it: its title says that it
/// asks, and then its transcript is found, whose turn began before that.
#[test]
fn a_transcript_found_late_takes_no_question_away() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("codex");
    let mut l = Looks::default();
    rig.scene("rm");
    activity_store::apply_title(&rig.id(), TitleSignal::Permission);
    let at = over(&mut l, &rig, T, 2);
    assert_eq!(display(&rig), "waiting");
    activity_store::apply(&rig.id(), Evidence::Transcript(&k2_core::activity::TranscriptSignal::TurnStart { thread_addr: None }));
    assert_ne!(display(&rig), "waiting", "the row took the old turn for a new one");
    over(&mut l, &rig, at, 8);
    assert_eq!(display(&rig), "waiting", "it still asks:\n{}", rig.screen());
}

/// Bite: leave out `typed_at`.
#[test]
fn who_types_there_has_seen_it_until_they_leave() {
    let told_at = |typed_at: i64| {
        let mut l = Looks::default();
        (0..60).map(|i| T + i * 2_000).find(|at| l.look(&agent(Some(typed_at).filter(|t| t <= at)), Some(7), *at).is_some())
    };
    let looks = |ms: i64| T + (ms + 1_999) / 2_000 * 2_000;
    assert_eq!(told_at(T - TYPED_BEFORE_MS - 1), Some(looks(STANDS_MS)), "long before it");
    assert_eq!(told_at(T - 1_000), Some(looks(LEFT_MS)), "right before it: they may have opened it");
    assert_eq!(told_at(T + 3_000), Some(looks(3_000 + LEFT_MS)), "since");
}

/// The whole way on real terminals, with no event at all. Each CLI by its own
/// name. Bite: leave `to_look_at` empty.
#[test]
fn a_question_no_event_told_of_reaches_the_row_and_leaves_it() {
    let _db = k2_core::db::scoped_for_test();
    for (tool, ask) in [("codex", "rm"), ("claude", "rm"), ("claude", "trust"), ("cursor-agent", "tool")] {
        let mut rig = Rig::start(tool);
        let mut l = Looks::default();
        let at = over(&mut l, &rig, T, 10);
        assert_ne!(display(&rig), "waiting", "{tool}: nothing is asked");
        rig.scene(ask);
        let at = over(&mut l, &rig, at, 2);
        assert_ne!(display(&rig), "waiting", "{tool} {ask}: too early");
        let at = over(&mut l, &rig, at, 6);
        assert_eq!(display(&rig), "waiting", "{tool} {ask}:\n{}", rig.screen());
        rig.scene("idle");
        over(&mut l, &rig, at, 6);
        assert_ne!(display(&rig), "waiting", "{tool} {ask}: it was answered");
    }
}

/// Bite: take `asks_in_place` for `read`.
#[test]
fn a_picture_of_a_question_calls_nobody() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    let mut l = Looks::default();
    let mut at = T;
    for scene in ["quoted", "prose", "lookalike", "status", "unboxed", "idle"] {
        rig.scene(scene);
        if scene == "unboxed" {
            // Whoever sends it a message is careful all the same.
            let live = crate::session_lookup::lookup_by_session_id(&SessionId::parse(&rig.id()).expect("an id")).expect("its terminal");
            assert_eq!(prompt_screen::read("claude", &crate::workspace_msg::screen_as_last_drawn(&live)), prompt_screen::ScreenSays::Prompt, "{}", rig.screen());
        }
        at = over(&mut l, &rig, at, 90);
        assert_ne!(display(&rig), "waiting", "{scene}:\n{}", rig.screen());
    }
}

/// Grok's screen isn't always one K5 knows; its title says that it asks. Bite:
/// drop the title.
#[test]
fn groks_title_is_enough() {
    let _db = k2_core::db::scoped_for_test();
    let rig = Rig::start_as("grok", "codex");
    let mut l = Looks::default();
    let at = over(&mut l, &rig, T, 10);
    assert_ne!(display(&rig), "waiting");
    activity_store::apply_title(&rig.id(), TitleSignal::Permission);
    // Its log speaks, so the row itself takes no title any more.
    activity_store::apply(&rig.id(), Evidence::Transcript(&k2_core::activity::TranscriptSignal::TurnStart { thread_addr: None }));
    let at = over(&mut l, &rig, at, 8);
    assert_eq!(display(&rig), "waiting");
    activity_store::apply_title(&rig.id(), TitleSignal::Working);
    over(&mut l, &rig, at, 6);
    assert_ne!(display(&rig), "waiting");
}

/// A shell is a person's own: whatever runs in it, nobody is called.
#[test]
fn a_shell_and_an_unknown_program_are_not_looked_at() {
    let _db = k2_core::db::scoped_for_test();
    for name in ["bash", "my-own-tool", "pi"] {
        let rig = Rig::start_as(name, "claude");
        assert!(activity_store::to_look_at().iter().all(|a| a.session != rig.id()), "{name}");
    }
}

/// A person's keys count, a terminal's own reports don't, and a prompt's turn
/// makes them old. Bite: leave out `only_by_itself` or `begins_a_turn`.
#[test]
fn only_keys_count_and_a_prompts_turn_ends_them() {
    let _db = k2_core::db::scoped_for_test();
    let rig = Rig::start("codex");
    let typed = || found(&rig).typed_at;
    for own in ["\x1b[I", "\x1b[<35;10;10M", "\x1b[?62;4c\x1b[1;1R", ""] {
        activity_store::note_client_input(&rig.id(), own.as_bytes());
    }
    assert_eq!(typed(), None, "sent by the terminal itself");
    activity_store::note_client_input_by(&rig.id(), b"1", false);
    assert_eq!(typed(), None, "an admin agent is no person");
    activity_store::note_client_input(&rig.id(), b"/model");
    assert!(typed().is_some());
    activity_store::apply(&rig.id(), Evidence::Transcript(&k2_core::activity::TranscriptSignal::TurnStart { thread_addr: None }));
    assert_eq!(typed(), None);
}

/// A screen that hasn't changed isn't read again, and with nothing open the
/// thread has nothing to wake up for. Bite: read every screen each round.
#[test]
fn an_idle_agent_is_read_once_and_then_left_alone() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("codex");
    let mut w = Watch::default();
    let one = |rig: &Rig, output_at: i64| vec![Agent { output_at: Some(output_at), ..found(rig) }];
    assert_eq!(w.round(&one(&rig, T - 5_000), T), None, "nothing is due");
    assert_eq!((w.round(&one(&rig, T - 5_000), T + 60_000), w.reads), (None, 1));
    // It printed: read, and once more, for what came right after the note.
    rig.scene("rm");
    let next = w.round(&one(&rig, T + 61_000), T + 62_000);
    assert_eq!((next, w.reads), (Some(T + 61_000 + NOTED_LATE_MS), 2));
    let next = w.round(&one(&rig, T + 61_000), T + 64_000);
    assert_eq!((next, w.reads), (Some(T + 62_000 + STANDS_MS), 3), "then it only waits until the question has stood");
    assert_eq!((w.round(&one(&rig, T + 61_000), T + 62_000 + STANDS_MS), w.reads), (None, 3));
    assert_eq!(display(&rig), "waiting", "told without another read");
}

/// What it costs, on this thread's own processor clock: 30 agents that are
/// idle, and 30 that print all the time, ten minutes of each. Bite: read every
/// screen each round (the first number grows by a hundred).
#[cfg(target_os = "linux")]
#[test]
fn what_thirty_agents_cost() {
    let _db = k2_core::db::scoped_for_test();
    let cpu = || {
        let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        assert_eq!(unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) }, 0);
        Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
    };
    let rig = Rig::start("claude");
    let all = |output: Option<i64>| -> Vec<Agent> { (0..30).map(|_| Agent { output_at: output, ..found(&rig) }).collect() };
    // Thirty of one session would share a place in the watch: thirty watches.
    let mut watches: Vec<Watch> = (0..30).map(|_| Watch::default()).collect();
    let step = LOOK_EVERY.as_millis() as i64;
    let mut busy = Duration::ZERO;
    for i in 0..300 {
        let agents = all(Some(T + i * step));
        let from = cpu();
        for (w, a) in watches.iter_mut().zip(&agents) {
            w.round(std::slice::from_ref(a), T + i * step);
        }
        busy += cpu() - from;
    }
    let reads: usize = watches.iter().map(|w| w.reads).sum();
    let agents = all(Some(T));
    let from = cpu();
    let next = watches.iter_mut().zip(&agents).filter_map(|(w, a)| w.round(std::slice::from_ref(a), T + 300 * step + 10_000)).min();
    let idle = cpu() - from;
    println!("30 busy agents, 10 minutes: {busy:?} of processor ({:.3} %), {reads} screens read, 300 wake-ups", busy.as_secs_f64() / 6.0);
    println!("30 idle agents: {idle:?} once, then no wake-up at all ({next:?})");
    assert_eq!(next, None, "idle agents wake nobody");
    assert!(busy < Duration::from_secs(12), "under 2 %: {busy:?}");
}

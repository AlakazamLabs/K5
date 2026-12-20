//! `doing_bounds` (the agents-working contract r1, 4.8 and 6.3): a doing line is at most 120
//! characters (counted after cleaning, in characters, never bytes): 121 is refused
//! (`MPC-E119` `doing_too_long`, exit 2, its length in the details) and the line stays as it
//! was; control characters are dropped and it is trimmed; nothing left, or `None`, clears it;
//! and it ends with its connection (the row shows the line its pid's other connections set).
//!
//! Plant: `doing-not-trimmed` (the line is kept as given).

use super::holds_test_kit::*;
use super::*;

fn row_doing(f: &Fx) -> Option<String> {
    let rows = f.rows_of("a");
    assert_eq!(rows.len(), 1, "one row for a: {rows:?}");
    rows[0].doing.clone()
}

#[test]
fn doing_bounds() {
    let f = fx("doing");
    for d in [f.text("ws", "plan.md"), f.blob("ws", "deck.pdf")] {
        let eye = d.join(person("obs"), Stay::Held);
        let a = d.join(agent("a"), Stay::Held);
        // 120 characters (multi-byte ones among them) is kept whole
        let max = "é".repeat(DOING_MAX);
        assert_eq!(d.set_doing(a, Some(&max)).unwrap(), Some(max.clone()));
        assert_eq!(row_doing(&f), Some(max.clone()));
        // 121 is refused, with its length, and the line stays
        let long = "x".repeat(DOING_MAX + 1);
        let e = d.set_doing(a, Some(&long)).unwrap_err();
        assert!(
            matches!(
                e,
                SessionError::DoingTooLong {
                    chars: 121,
                    max: 120
                }
            ),
            "{e:?}"
        );
        let r = e.report();
        assert_eq!(
            (r.id(), r.exit()),
            ("MPC-E119", 2),
            "the refusal's id and exit"
        );
        assert!(
            r.to_json().contains("\"chars\":121"),
            "its length: {}",
            r.to_json()
        );
        assert_eq!(
            row_doing(&f),
            Some(max.clone()),
            "a refused line changed the row"
        );
        // control characters dropped, then trimmed (they don't count toward the length)
        let given = "  \u{1}writing\tthe\u{7f} intro\n ";
        assert_eq!(
            d.set_doing(a, Some(given)).unwrap(),
            Some("writingthe intro".to_owned()),
            "the line as kept"
        );
        assert_eq!(row_doing(&f).as_deref(), Some("writingthe intro"));
        // control characters don't count toward the length
        let padded = format!("{}{}", "y".repeat(DOING_MAX), "\u{1b}".repeat(10));
        assert_eq!(
            d.set_doing(a, Some(&padded)).unwrap(),
            Some("y".repeat(DOING_MAX)),
            "control characters counted"
        );
        d.set_doing(a, Some(given)).unwrap();
        let on_roster = d
            .roster(eye)
            .into_iter()
            .find(|e| e.participant.pid == "a")
            .and_then(|e| e.doing);
        assert_eq!(
            on_roster.as_deref(),
            Some("writingthe intro"),
            "the roster's line"
        );
        // nothing left clears it, as None does
        assert_eq!(d.set_doing(a, Some(" \u{2} ")).unwrap(), None);
        assert_eq!(row_doing(&f), None, "a blank line didn't clear it");
        d.set_doing(a, Some("again")).unwrap();
        assert_eq!(d.set_doing(a, None).unwrap(), None);
        assert_eq!(row_doing(&f), None, "None didn't clear it");
        // it ends with its connection: the other connection's line shows
        let b = d.join(agent("a"), Stay::Held);
        d.set_doing(b, Some("on b")).unwrap();
        f.advance(1);
        d.set_doing(a, Some("on a, set last")).unwrap();
        assert_eq!(
            row_doing(&f).as_deref(),
            Some("on a, set last"),
            "the last set shows"
        );
        d.leave(a);
        assert_eq!(
            row_doing(&f).as_deref(),
            Some("on b"),
            "the line outlived its connection"
        );
        d.leave(b);
        d.leave(eye);
    }
    println!("HOLDS-DOING max={DOING_MAX} tiers=2");
}

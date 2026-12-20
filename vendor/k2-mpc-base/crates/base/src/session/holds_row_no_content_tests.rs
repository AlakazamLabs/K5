//! `holds_row_no_content` (the agents-working contract r1, 5.3 and 6.3): a holds row says who,
//! where (the doc's key), how and since when, and the participant's own doing line; never doc
//! text, carets, line numbers, claim spans or notes, headings or bytes. Text is planted in the
//! doc, in an edit, a caret's line and a claim's note; the row's fields are pinned (a golden of
//! its JSON keys and every value but the times), and no field holds the planted text.

use super::holds_test_kit::*;
use super::*;

/// The fields of a row, in their JSON order: a field added or dropped is a change to the
/// contract, never a quiet one.
const FIELDS: &[&str] = &[
    "key",
    "pack",
    "tier",
    "pid",
    "name",
    "colour",
    "kind",
    "part_of",
    "on_behalf_of",
    "held",
    "watcher",
    "connections",
    "mode",
    "claims",
    "since_ms",
    "last_active_ms",
    "last_edit_ms",
    "doing",
];

const PLANTED: &str = "PLANTED-SECRET-7f3a";

#[test]
fn holds_row_no_content() {
    let f = fx("content");
    let k = key("ws", "notes.md");
    let d = Doc::Text(
        f.mgr
            .open(
                std::sync::Arc::new(MD),
                &k,
                Some(format!("# {PLANTED} heading\n\nbody {PLANTED}\n").as_bytes()),
            )
            .unwrap(),
    );
    let Doc::Text(s) = &d else {
        unreachable!("a text doc")
    };
    let t0 = f.now();
    let a = d.join(helper("a", "boss").on_behalf_of("p"), Stay::Held);
    s.edit_with(a, TextFilePack::ROOT, |t| {
        Ok::<_, ()>(format!("{t}{PLANTED} again\n"))
    })
    .unwrap();
    s.set_cursor(a, TextFilePack::ROOT, At::Byte(2), At::Byte(9))
        .unwrap();
    s.claim(
        a,
        LineRange {
            root: TextFilePack::ROOT.into(),
            first: 1,
            last: 3,
        },
        None,
        Some(format!("note {PLANTED}")),
        false,
    )
    .unwrap();
    d.set_doing(a, Some("tidying the notes")).unwrap();
    let rows = f.rows_of("a");
    assert_eq!(rows.len(), 1, "a's row in the index: {rows:?}");
    let json = rows[0].to_json();
    let crate::errors::Value::Obj(pairs) = &json else {
        panic!("a row is an object: {json:?}")
    };
    let keys: Vec<&str> = pairs.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, FIELDS, "a row's fields changed");
    let text = json.to_json();
    assert!(!text.contains(PLANTED), "a row holds doc text: {text}");
    for word in ["heading", "body", "again"] {
        assert!(
            !text.contains(word),
            "a row holds a doc word {word:?}: {text}"
        );
    }
    // every value but the times, pinned
    let mut r = sans_times(&rows[0]);
    r.since_ms = r.since_ms.saturating_sub(t0);
    let want = "{\"key\":{\"space\":\"ws\",\"path\":\"notes.md\"},\"pack\":\"markdown\",\
        \"tier\":\"text\",\"pid\":\"a\",\"name\":\"A\",\"colour\":\"#7c3aed\",\"kind\":\"agent\",\
        \"part_of\":\"boss\",\"on_behalf_of\":\"p\",\"held\":true,\"watcher\":false,\
        \"connections\":1,\"mode\":\"editing\",\"claims\":1,\"since_ms\":0,\
        \"last_active_ms\":0,\"last_edit_ms\":null,\"doing\":\"tidying the notes\"}";
    assert_eq!(r.to_json().to_json(), want, "the row's values");
    // and every event that carries a row or a patch
    let rx = f.mgr.subscribe_holds(HoldsFilter::all());
    d.set_doing(a, Some("still tidying")).unwrap();
    f.advance(f.mgr.config().activity_step_ms);
    s.edit_with(a, TextFilePack::ROOT, |t| {
        Ok::<_, ()>(format!("{t}{PLANTED}\n"))
    })
    .unwrap();
    f.flush();
    for e in drain(&rx) {
        let text = e.to_json().to_json();
        assert!(!text.contains(PLANTED), "an event holds doc text: {text}");
    }
    println!("HOLDS-NO-CONTENT fields={}", FIELDS.len());
}

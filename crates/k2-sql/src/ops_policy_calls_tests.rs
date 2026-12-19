//! Expressions as `pg_get_expr` prints them. That each printed statement
//! works and shows the same rows is proven on real servers:
//! `tests/real_pg_policy_fixes.rs`.

use super::*;

fn func(schema: &str, name: &str, call: &str, kind: Kind) -> Func {
    Func { schema: schema.into(), name: name.into(), call: call.into(), kind }
}

fn funcs() -> Vec<Func> {
    vec![
        func("k2", "skin_uid", "k2.skin_uid()", Kind::Plain),
        func("k2", "actor_kind", "k2.actor_kind()", Kind::Plain),
        func("auth", "jwt", "auth.jwt()", Kind::Plain),
        func("app", "my org", "app.\"my org\"()", Kind::Plain),
        func("app", "my()", "app.\"my()\"()", Kind::Plain),
        func("app", "now", "app.now()", Kind::Plain),
        func("app", "my_orgs", "app.my_orgs()", Kind::Plain),
        func("app", "orgs", "app.orgs()", Kind::Rows),
        func("app", "who", "app.who()", Kind::Record),
        func("speed", "least", "speed.\"least\"()", Kind::Plain),
    ]
}

fn policy(qual: Option<&str>, check: Option<&str>) -> Policy {
    Policy { table: "public.notes".into(), policy: "my rows".into(), qual: qual.map(Into::into), check: check.map(Into::into), functions: funcs() }
}

/// The USING clause of the statement printed for `expr`.
fn fixed(expr: &str) -> String {
    let f = finding(&policy(Some(expr), None)).expect(expr).expect(expr);
    assert_eq!(f.by_hand, None, "{expr}");
    let fix = f.fix.expect(expr);
    fix.strip_prefix("ALTER POLICY \"my rows\" ON public.notes USING (").and_then(|s| s.strip_suffix(");")).expect(&fix).to_string()
}

#[test]
fn a_bare_call_is_wrapped_and_the_result_has_none_left() {
    for (expr, wants) in [
        ("(owner = k2.skin_uid())", "(owner = (SELECT k2.skin_uid()))"),
        (
            "((owner = k2.skin_uid()) AND (k2.actor_kind() = 'guest'::text))",
            "((owner = (SELECT k2.skin_uid())) AND ((SELECT k2.actor_kind()) = 'guest'::text))",
        ),
        ("(org = app.\"my org\"())", "(org = (SELECT app.\"my org\"()))"),
        ("(owner = speed.\"least\"())", "(owner = (SELECT speed.\"least\"()))"),
        ("((note = 'h\u{e9}\u{e9} \u{1f600}'::text) OR (owner = k2.skin_uid()))", "((note = 'h\u{e9}\u{e9} \u{1f600}'::text) OR (owner = (SELECT k2.skin_uid())))"),
        ("(owner = COALESCE(k2.skin_uid(), other))", "(owner = COALESCE((SELECT k2.skin_uid()), other))"),
        // An element of the list, not the list itself.
        ("(owner = ANY (ARRAY[k2.skin_uid(), other]))", "(owner = ANY (ARRAY[(SELECT k2.skin_uid()), other]))"),
        // Postgres's own now() beside an App's.
        ("((at < now()) AND (at < app.now()))", "((at < now()) AND (at < (SELECT app.now())))"),
        // Inside a sub-select that reads a table: once per row of that table.
        (
            "(EXISTS ( SELECT 1\n   FROM members m\n  WHERE ((m.job = jobs.id) AND (m.person = k2.skin_uid()))))",
            "(EXISTS ( SELECT 1 FROM members m WHERE ((m.job = jobs.id) AND (m.person = (SELECT k2.skin_uid())))))",
        ),
        // A sub-select that reads the row's column is worked out per row too.
        ("( SELECT (k2.skin_uid() = jobs.owner))", "( SELECT ((SELECT k2.skin_uid()) = jobs.owner))"),
    ] {
        assert_eq!(fixed(expr), wants);
        assert_eq!(finding(&policy(Some(wants), None)), Some(None), "the fix has none left: {wants}");
    }
}

#[test]
fn a_policy_that_is_fine_is_not_named() {
    for fine in [
        "(owner = ( SELECT k2.skin_uid() AS skin_uid))",
        "((( SELECT (auth.jwt() ->> 'sub'::text)))::uuid = owner)",
        "(org IN ( SELECT app.orgs() AS orgs))",
        "(org IN ( SELECT o.o\n   FROM app.orgs() o(o)))",
        "(org = ANY ((( SELECT app.my_orgs() AS my_orgs))::integer[]))",
        "(created < now())",
        "app.can_see(id)",
        "(note = 'k2.skin_uid()'::text)",
        "true",
        // A name in another schema.
        "(owner = other.skin_uid())",
    ] {
        assert_eq!(finding(&policy(Some(fine), None)), Some(None), "{fine}");
    }
}

#[test]
fn no_statement_where_it_is_not_certain_to_mean_the_same() {
    for (expr, says) in [
        ("(org = ANY (app.my_orgs()))", "= ANY ((SELECT app.my_orgs())::uuid[])"),
        ("(org <> ALL (app.my_orgs()))", "= ANY ((SELECT app.my_orgs())::uuid[])"),
        ("(org = ANY ((app.my_orgs())::integer[]))", "= ANY ((SELECT app.my_orgs())::uuid[])"),
        ("(EXISTS ( SELECT 1\n   FROM app.orgs() o(o)\n  WHERE (o.o = notes.org)))", "app.orgs() returns rows"),
        ("(EXISTS ( SELECT 1\n   FROM app.my_orgs() WITH ORDINALITY o(o, n)\n  WHERE (o.o = notes.org)))", "returns rows"),
        ("(EXISTS ( SELECT 1\n   FROM ROWS FROM(app.orgs(), app.my_orgs()) o(a, b)\n  WHERE (o.a = notes.org)))", "returns rows"),
        ("(org IN ( SELECT app.orgs() AS orgs\n   FROM members m))", "returns rows"),
        ("((app.who()).org = org)", "app.who() returns a record"),
        ("(owner = app.\"my()\"())", "put app.\"my()\"() in a (SELECT …)"),
    ] {
        let f = finding(&policy(Some(expr), None)).expect(expr).expect(expr);
        assert_eq!(f.fix, None, "{expr}");
        assert!(f.by_hand.as_deref().is_some_and(|h| h.contains(says)), "{expr}: {:?}", f.by_hand);
    }
    // One such call is enough: no half of a statement either.
    let f = finding(&policy(Some("(owner = k2.skin_uid())"), Some("(org = ANY (app.my_orgs()))"))).unwrap().unwrap();
    assert_eq!((f.fix, f.calls), (None, vec!["k2.skin_uid()".to_string(), "app.my_orgs()".to_string()]));
}

#[test]
fn a_finding_names_each_call_once_and_changes_only_the_clause_that_needs_it() {
    let own = Some("(owner = k2.skin_uid())");
    let f = finding(&policy(own, own)).expect("readable").expect("found");
    assert_eq!(f.calls, vec!["k2.skin_uid()"]);
    assert_eq!(
        f.fix.as_deref(),
        Some("ALTER POLICY \"my rows\" ON public.notes USING ((owner = (SELECT k2.skin_uid()))) WITH CHECK ((owner = (SELECT k2.skin_uid())));")
    );
    let done = Some("(owner = ( SELECT k2.skin_uid() AS skin_uid))");
    assert_eq!(finding(&policy(own, done)).unwrap().unwrap().fix.as_deref(), Some("ALTER POLICY \"my rows\" ON public.notes USING ((owner = (SELECT k2.skin_uid())));"));
    assert_eq!(finding(&policy(None, done)), Some(None));
}

#[test]
fn nothing_printed_can_act_on_a_terminal() {
    let bad = ["\u{1b}]52;c;aGk=\u{7}", "a\rb", "a\nb", "a\tb", "\u{8}", "\u{7f}", "\u{9b}31m", "\u{202e}x", "\u{2066}x", "\u{200f}"];
    for text in bad {
        let expr = format!("((note = '{text}'::text) AND (owner = k2.skin_uid()))");
        let named = |table: String, policy_name: String, functions: Vec<Func>, qual: String| {
            finding(&Policy { table, policy: policy_name, qual: Some(qual), check: None, functions })
        };
        let own = "(owner = k2.skin_uid())".to_string();
        let call = format!("app.\"{text}\"()");
        for f in [
            named("public.notes".into(), "p".into(), funcs(), expr),
            named(format!("public.\"{text}\""), "p".into(), funcs(), own.clone()),
            named("public.notes".into(), text.into(), funcs(), own.clone()),
            named("public.notes".into(), "p".into(), vec![func("app", text, &call, Kind::Plain)], format!("(owner = {call})")),
        ] {
            let f = f.expect("readable").expect("found");
            assert_eq!(f.fix, None, "no statement to copy: {f:?}");
            let printed = format!("{} {} {} {}", f.table, f.policy, f.calls.join(" "), f.cure());
            assert!(!printed.chars().any(hidden_or_break), "{printed:?}");
        }
    }
    assert_eq!(shown("caf\u{e9} \u{65e5}\u{672c}"), "caf\u{e9} \u{65e5}\u{672c}", "letters stay");
}

/// Whatever the parser answers, the code says nothing rather than panic.
#[test]
fn unreadable_texts_and_odd_places_are_survived() {
    for odd in ["", "(owner = ", "\0", "'", "(a = $$x)", "/* k2.skin_uid() */", ")", "\u{e9}", "SELECT", "a; SELECT k2.skin_uid()"] {
        let _ = finding(&policy(Some(odd), None));
    }
    let f = &funcs()[0];
    let expr = "\u{e9}\u{e9}k2.skin_uid()";
    for at in [-1, 0, 3, 6, 7, 8, 9, 10, 12, 4000, i64::MIN, i64::MAX] {
        let _ = place(&serde_json::json!({ "location": at }), f, expr);
    }
    assert_eq!(place(&serde_json::json!({ "location": 11 }), f, expr), Some(4..17));
    assert_eq!(place(&serde_json::json!({}), f, expr), None);
    for places in [&[(1, 2)][..], &[(4, 17), (5, 6)], &[(4, 99)]] {
        let places: Vec<_> = places.iter().map(|(start, end)| *start..*end).collect();
        assert_eq!(wrapped(expr, &places), None, "{places:?}");
    }
    assert_eq!(one_line("(a =\n   'x\ny'::text)\n").as_deref(), Some("(a = 'x\ny'::text)"), "only the break between words goes");
}

/// A lock wait of 0 is no limit to Postgres: the read never asks for one.
#[test]
fn the_read_never_waits_for_a_lock_without_a_limit() {
    use std::time::Duration;
    assert_eq!(read_limits(Duration::ZERO).lock, Duration::from_millis(1));
    assert_eq!(read_limits(Duration::from_secs(120)).lock, READ_LOCK_WAIT);
    assert_eq!(read_limits(Duration::from_millis(50)).lock, Duration::from_millis(50), "never longer than the migration's own");
}

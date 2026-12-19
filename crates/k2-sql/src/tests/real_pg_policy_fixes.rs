//! Every `ALTER POLICY` that `db migrate` and `db doctor` print is run, and
//! the policy shows and takes the same rows after it as before, for each of
//! three callers; only how often the function runs changes. Where they print
//! a sentence instead, or nothing, that is checked too.

use super::*;

/// A policy's expression on its table `{t}`, and what is said about it.
enum Says {
    Fix,
    /// No statement; the sentence has this in it.
    ByHand(&'static str),
    Nothing,
}

fn cases() -> Vec<(&'static str, Says)> {
    use Says::*;
    vec![
        ("owner = app.me()", Fix),
        ("owner = public.me2()", Fix),
        ("owner = app.\"My Fn\"() AND note <> 'h\u{e9} \u{1f600} app.me()'", Fix),
        ("owner IN (app.me(), 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb'::uuid)", Fix),
        ("COALESCE(app.me(), owner) = owner", Fix),
        ("CASE WHEN id % 2 = 0 THEN owner = app.me() ELSE org = app.top() END", Fix),
        ("owner IS NOT DISTINCT FROM app.me()", Fix),
        ("owner::text LIKE app.me()::text", Fix),
        ("org BETWEEN 1 AND app.top()", Fix),
        ("(owner, org) = (app.me(), app.top())", Fix),
        ("owner = (app.boss()).person", Fix),
        ("at < now() AND at >= app.now() AND owner = app.me()", Fix),
        ("app.has(org, app.me())", Fix),
        ("(SELECT app.me() = {t}.owner)", Fix),
        ("EXISTS (SELECT 1 FROM app.staff s WHERE s.org = {t}.org AND s.person = app.me())", Fix),
        ("EXISTS (SELECT 1 FROM app.staff s JOIN app.staff b ON b.person = app.me() AND b.org = s.org WHERE s.org = {t}.org)", Fix),
        ("EXISTS (SELECT 1 FROM (SELECT s.org FROM app.staff s WHERE s.person = app.me()) x WHERE x.org = {t}.org)", Fix),
        ("org IN (SELECT s.org FROM app.staff s WHERE s.person = app.me())", Fix),
        ("(SELECT count(*) FROM app.staff s WHERE s.person = app.me()) > org", Fix),
        // The right side of ANY and ALL: the sub-select needs a cast.
        ("org = ANY (app.my_orgs())", ByHand("= ANY ((SELECT app.my_orgs())::uuid[])")),
        ("org <> ALL (app.my_orgs())", ByHand("= ANY ((SELECT app.my_orgs())::uuid[])")),
        ("owner = app.me() AND org = ANY (app.my_orgs())", ByHand("= ANY ((SELECT app.my_orgs())::uuid[])")),
        // Functions that return rows, in FROM and out of it.
        ("EXISTS (SELECT 1 FROM app.orgs() o(o) WHERE o.o = {t}.org)", ByHand("returns rows")),
        ("EXISTS (SELECT 1 FROM app.orgs() WITH ORDINALITY o(o, n) WHERE o.o = {t}.org)", ByHand("returns rows")),
        ("EXISTS (SELECT 1 FROM ROWS FROM (app.orgs(), app.orgs()) o(a, b) WHERE o.a = {t}.org)", ByHand("returns rows")),
        ("org IN (SELECT app.orgs() FROM app.staff)", ByHand("returns rows")),
        ("owner = (app.who()).person", ByHand("returns a record")),
        ("owner = app.\"fn()\"()", ByHand("app.\"fn()\"()")),
        // What can't be printed as it is.
        ("owner = app.me() AND note <> E'\\x1b]52;c;aGk=\\x07'", ByHand("can't be printed")),
        ("owner = app.me() AND note <> E'a\\nwarning: run this'", ByHand("can't be printed")),
        ("owner = app.me() AND note <> U&'\\202e'", ByHand("can't be printed")),
        ("owner = (SELECT app.me())", Nothing),
        ("org IN (SELECT o.o FROM app.orgs() o(o))", Nothing),
        ("org IN (SELECT app.orgs())", Nothing),
        ("org = ANY ((SELECT app.my_orgs())::int[])", Nothing),
        ("org < (SELECT app.n(*) FROM app.staff)", Nothing),
        // Meant to run per row: wrapping it would change what it does.
        ("app.tick() > 0", Nothing),
        ("org = app.one()", Nothing),
    ]
}

const FUNCTIONS: &str = "CREATE SCHEMA app; GRANT USAGE ON SCHEMA app TO PUBLIC;\n\
    CREATE SEQUENCE app.calls;\n\
    CREATE TABLE app.staff (person uuid, org int); GRANT SELECT ON app.staff TO PUBLIC;\n\
    INSERT INTO app.staff VALUES ('aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa', 1), ('aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa', 2), ('bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb', 3);\n\
    CREATE FUNCTION app.me() RETURNS uuid LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path = '' AS \
      $$ BEGIN PERFORM nextval('app.calls'); RETURN nullif(current_setting('app.me', true), '')::uuid; END $$;\n\
    CREATE FUNCTION public.me2() RETURNS uuid LANGUAGE plpgsql STABLE AS $$ BEGIN RETURN app.me(); END $$;\n\
    CREATE FUNCTION app.\"My Fn\"() RETURNS uuid LANGUAGE plpgsql STABLE AS $$ BEGIN RETURN app.me(); END $$;\n\
    CREATE FUNCTION app.\"fn()\"() RETURNS uuid LANGUAGE plpgsql STABLE AS $$ BEGIN RETURN app.me(); END $$;\n\
    CREATE FUNCTION app.top() RETURNS int LANGUAGE plpgsql STABLE AS $$ BEGIN PERFORM app.me(); RETURN 2; END $$;\n\
    CREATE FUNCTION app.now() RETURNS timestamptz LANGUAGE plpgsql STABLE AS $$ BEGIN PERFORM app.me(); RETURN '2020-01-01Z'; END $$;\n\
    CREATE FUNCTION app.boss() RETURNS app.staff LANGUAGE plpgsql STABLE AS $$ BEGIN RETURN ROW(app.me(), 1)::app.staff; END $$;\n\
    CREATE FUNCTION app.who(OUT person uuid, OUT org int) LANGUAGE plpgsql STABLE AS $$ BEGIN person := app.me(); org := 1; END $$;\n\
    CREATE FUNCTION app.has(o int, p uuid) RETURNS boolean LANGUAGE sql STABLE AS $$ SELECT EXISTS (SELECT 1 FROM app.staff s WHERE s.org = o AND s.person = p) $$;\n\
    CREATE FUNCTION app.my_orgs() RETURNS int[] LANGUAGE plpgsql STABLE AS \
      $$ BEGIN RETURN ARRAY(SELECT s.org FROM app.staff s WHERE s.person = (SELECT app.me())); END $$;\n\
    CREATE FUNCTION app.orgs() RETURNS SETOF int LANGUAGE plpgsql STABLE AS \
      $$ BEGIN RETURN QUERY SELECT s.org FROM app.staff s WHERE s.person = (SELECT app.me()); END $$;\n\
    CREATE FUNCTION app.tick() RETURNS bigint LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path = '' AS $$ BEGIN RETURN nextval('app.calls'); END $$;\n\
    CREATE FUNCTION app.one() RETURNS int LANGUAGE sql IMMUTABLE AS $$ SELECT 1 $$;\n\
    CREATE AGGREGATE app.n(*) (sfunc = int8inc, stype = int8, initcond = '0');\n";

/// The unpacked server packages of a compute job have no LLVM library, and
/// then the first query of a session that is dear enough for JIT fails.
const NO_JIT: &str = "SET jit = off;\n";

/// What each caller sees in `t`, and which of fifteen new rows it may add.
fn rows(r: &Rig, t: &str) -> Vec<String> {
    let mut sql = NO_JIT.to_string();
    for who in [A, B, ""] {
        sql.push_str(&format!("SET app.me = '{who}';\nSELECT '{who} sees ' || coalesce(string_agg(id::text, ',' ORDER BY id), 'none') FROM {t};\nBEGIN;\n"));
        for org in 0..5 {
            for owner in [format!("'{A}'"), format!("'{B}'"), "NULL".into()] {
                // A row that is refused ends only its own savepoint.
                sql.push_str(&format!(
                    "SAVEPOINT s;\nINSERT INTO {t} (id, org, owner, note, at) VALUES (1, {org}, {owner}, 'n', '2026-01-01Z') RETURNING '{who} adds ' || org || ' ' || coalesce(owner::text, 'none');\nROLLBACK TO s;\n"
                ));
            }
        }
        sql.push_str("ROLLBACK;\n");
    }
    session(r.srv, &r.agent, &r.db, &sql)
}

/// How often the functions ran for one look at the whole of `t`.
fn calls(r: &Rig, t: &str) -> i64 {
    let at = || r.srv.su(&r.db, "SELECT last_value FROM app.calls;")[0].parse::<i64>().expect("a number");
    let before = at();
    session(r.srv, &r.agent, &r.db, &format!("{NO_JIT}SET app.me = '{A}';\nSELECT count(*) FROM {t};"));
    at() - before
}

#[test]
#[ignore = "runs only with REALPG_HELPERS=1 and Postgres binaries (a Linux compute job)"]
fn real_pg_every_printed_fix_shows_the_same_rows() {
    let _g = sql_server_test_lock();
    let r = rig(5488, "rpf");
    let mut fails = Vec::new();
    let migs = Path::new(&r.path).join(".k2/db/migrations");
    let migrate = |file: &str, sql: &str| {
        std::fs::write(migs.join(file), sql).unwrap();
        ops::migrate(r.srv, &r.secrets, &r.pid, &r.path, None).unwrap_or_else(|e| panic!("{file}: {e:?}\n{sql}"))
    };
    let cases = cases();
    let table = |i: usize| format!("p{i:02}");
    let mut sql = FUNCTIONS.to_string();
    for (i, (expr, _)) in cases.iter().enumerate() {
        let t = table(i);
        let expr = expr.replace("{t}", &t);
        sql.push_str(&format!(
            "CREATE TABLE {t} (id int, org int, owner uuid, note text, at timestamptz);\n\
             INSERT INTO {t} SELECT i, i % 5, (ARRAY['{A}', '{B}', NULL]::uuid[])[1 + i % 3], 'n' || i, '2026-01-01Z' FROM generate_series(1, 240) i;\n\
             ALTER TABLE {t} ENABLE ROW LEVEL SECURITY;\n\
             CREATE POLICY \"rows of {t}\" ON {t} FOR ALL TO PUBLIC USING ({expr}) WITH CHECK ({expr});\n"
        ));
    }
    // A name that would write to the clipboard and start a line of its own.
    sql.push_str("CREATE TABLE named (owner uuid);\nCREATE POLICY U&\"x\\001b]52;c;aGk=\\0007\\000awarning: \\202e\" ON named USING (owner = app.me());\n");
    let warned: Vec<String> = migrate("0002_policies.sql", &sql)["warnings"].as_array().expect("warnings").iter().map(|w| w.as_str().unwrap().to_string()).collect();

    let doctor = supervisor::doctor_with(r.srv);
    let listed = doctor["policyCalls"].as_array().expect("the list").clone();
    let of = |t: &str| listed.iter().find(|f| f["table"] == format!("public.{t}"));
    let printed: Vec<&str> = warned.iter().map(String::as_str).chain(doctor["hint"].as_str()).chain(listed.iter().flat_map(|f| ["table", "policy", "fix", "byHand"].map(|k| f[k].as_str().unwrap_or("")))).collect();
    let acts: Vec<&&str> = printed.iter().filter(|l| l.chars().any(k2_core::inbox::hidden_or_break)).collect();
    check("nothing printed can act on a terminal", acts.is_empty(), &acts, &mut fails);
    check("the name that tries is there, escaped, without a statement", of("named").is_some_and(|f| f["fix"].is_null() && f["policy"].as_str().is_some_and(|p| p.contains("\\u{1b}]52"))), of("named"), &mut fails);
    check("migrate and the doctor name the same policies", warned.len() == listed.len() && doctor["policiesNotChecked"] == serde_json::json!([]), (warned.len(), listed.len(), &doctor["policiesNotChecked"]), &mut fails);

    let mut before = Vec::new();
    let mut fixes = String::new();
    for (i, (expr, says)) in cases.iter().enumerate() {
        let (t, f) = (table(i), of(&table(i)));
        let text = |k: &str| f.and_then(|f| f[k].as_str()).unwrap_or("").to_string();
        let ok = match says {
            Says::Fix => text("fix").starts_with("ALTER POLICY ") && text("byHand").is_empty(),
            Says::ByHand(s) => text("fix").is_empty() && text("byHand").contains(s),
            Says::Nothing => f.is_none(),
        };
        check(&format!("{t} {expr:?}: the right thing is said"), ok, f, &mut fails);
        let line = if text("fix").is_empty() { text("byHand") } else { text("fix") };
        check(
            &format!("{t}: migrate says what the doctor does"),
            f.is_none() || warned.iter().any(|w| w.contains(&format!(" on public.{t} ")) && w.contains(&line)),
            (&line, warned.iter().find(|w| w.contains(&format!("public.{t} ")))),
            &mut fails,
        );
        if matches!(says, Says::Fix) {
            let seen = rows(&r, &t);
            check(&format!("{t}: the policy is a real one (each caller is answered, and someone sees rows)"), seen.iter().filter(|l| l.contains(" sees ")).count() == 3 && seen.iter().any(|l| l.contains(" sees ") && !l.ends_with("none")), &seen, &mut fails);
            before.push((t.clone(), *expr, seen, calls(&r, &t)));
            fixes.push_str(&format!("{}\n", text("fix")));
        }
    }
    let v = migrate("0003_fixes.sql", &fixes);
    check("the fixes run, and nothing is left to say about them", v["applied"] == serde_json::json!(["0003_fixes"]) && v.get("warnings").is_none(), &v, &mut fails);
    for (t, expr, seen, ran) in &before {
        let after = rows(&r, t);
        check(&format!("{t} {expr:?}: the same rows, seen and added"), after == *seen, (seen, &after), &mut fails);
        let now = calls(&r, t);
        check(&format!("{t}: the function runs less often ({ran} times before)"), now < *ran && now <= 4, (ran, now), &mut fails);
    }

    // The sentence about ANY: its form works and shows the same rows; the one
    // without the cast, which is no fix, is refused.
    let i = cases.iter().position(|(e, _)| *e == "org = ANY (app.my_orgs())").expect("the case");
    let t = table(i);
    let (seen, ran) = (rows(&r, &t), calls(&r, &t));
    let alter = |expr: &str| format!("ALTER POLICY \"rows of {t}\" ON {t} USING ({expr}) WITH CHECK ({expr});");
    let refused = r.srv.script("postgres", &r.db, &alter("org = ANY ((SELECT app.my_orgs()))"));
    check("ANY ((SELECT …)) without a cast is refused", refused.as_ref().is_err_and(|e| e.contains("operator does not exist")), &refused, &mut fails);
    migrate("0004_any.sql", &alter("org = ANY ((SELECT app.my_orgs())::int[])"));
    let (after, now) = (rows(&r, &t), calls(&r, &t));
    check("with the cast it shows the same rows", seen.iter().any(|l| l.contains(" sees ") && !l.ends_with("none")) && after == seen, (&seen, &after), &mut fails);
    check("and runs less often", now < ran && now <= 4, (ran, now), &mut fails);
    assert!(fails.is_empty(), "{} check(s) failed:\n{}", fails.len(), fails.join("\n"));
}

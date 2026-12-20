use super::super::profile::{parse, tests::QWEN};
use super::*;

fn file() -> Value {
    new_file("x", "X", "x", &[])
}

fn read(v: &Value) -> Profile {
    parse(&v.to_string()).unwrap_or_else(|p| panic!("{v}: {p:?}")).profile
}

/// Every setting a person can type: what it says afterwards is what was
/// typed, so `show` can be copied back into `draft`.
#[test]
fn what_is_set_is_what_is_shown() {
    for (name, value) in [
        ("program", "/opt/x/run"),
        ("args", "--chat \"two words\""),
        ("auto-approve", "--yolo"),
        ("env.OLLAMA_API_BASE", "http://127.0.0.1:11434"),
        ("secret", "MISTRAL_API_KEY"),
        ("settings-folder", "~/.x ~/.config/x"),
        ("instructions-flag", "--system"),
        ("first-message-flag", "--prompt"),
        ("first-message-flag", "last"),
        ("llm-flag", "--model"),
        ("sign-in", "x login"),
        ("start-wait", "4s"),
        ("start-wait", "800ms"),
        ("start-wait", "auto"),
        ("send-keys", "paste return return"),
        ("stop-key", "esc"),
        ("stop-key", "esc esc"),
        ("name", "My Model"),
        ("docs", "https://example.com/x"),
    ] {
        let mut v = file();
        apply(&mut v, name, value).unwrap_or_else(|e| panic!("{name}: {e}"));
        let shown = list(&read(&v));
        assert!(shown.contains(&(name.to_string(), value.to_string())), "{name}={value}: {shown:?}");
        if !matches!(name, "program" | "name") {
            apply(&mut v, name, "").unwrap_or_else(|e| panic!("{name}: {e}"));
            let shown = list(&read(&v));
            assert!(!shown.iter().any(|(k, _)| k == name), "{name} taken away: {shown:?}");
        }
    }
    let mut v = file();
    apply(&mut v, "chat-id-flag", "--session-id").expect("id");
    apply(&mut v, "reopen", "--resume {id}").expect("reopen");
    let shown = list(&read(&v));
    assert!(shown.contains(&("reopen".into(), "--resume {id}".into())), "{shown:?}");
}

#[test]
fn a_wrong_setting_says_what_to_type() {
    let mut v = file();
    let before = v.clone();
    let mut e = |k: &str, val: &str| apply(&mut v, k, val).expect_err(k);
    assert!(e("start-wait", "3000").contains("4s or 800ms"), "a bare number has no unit");
    assert!(e("start-wait", "soon").contains("4s or 800ms"));
    assert!(e("start-wiat", "4s").contains("did you mean start-wait?"));
    assert!(e("send-keys", "paste tab").contains("not tab"));
    assert!(e("env", "A=b").contains("env.NAME=value"));
    assert!(e("program", "").contains("can't be empty"));
    assert_eq!(v, before, "nothing changed");
}

#[test]
fn a_change_of_what_runs_comes_first() {
    let was = read(&serde_json::from_str(QWEN).expect("json"));
    let mut v: Value = serde_json::from_str(QWEN).expect("json");
    apply(&mut v, "name", "Other").expect("name");
    apply(&mut v, "start-wait", "4s").expect("wait");
    apply(&mut v, "args", "--loud").expect("args");
    apply(&mut v, "auto-approve", "").expect("ask");
    let got: Vec<(String, bool)> = changes(&was, &read(&v)).into_iter().map(|c| (c.setting, c.runs)).collect();
    let want = [("args", true), ("auto-approve", true), ("start-wait", false), ("name", false)];
    let want: Vec<(String, bool)> = want.iter().map(|(a, b)| (a.to_string(), *b)).collect();
    let mut sorted = got.clone();
    sorted.sort();
    let mut want_sorted = want.clone();
    want_sorted.sort();
    assert_eq!(sorted, want_sorted);
    assert!(got[0].1 && got[1].1 && !got[2].1, "{got:?}");
    assert!(changes(&was, &was).is_empty());
}

#[test]
fn a_problem_is_told_by_its_setting() {
    let p = |at: &str| named(&Problem { at: at.into(), what: "is wrong".into() });
    assert_eq!(p("launch.args[0]"), "args is wrong");
    assert_eq!(p("ready.ms"), "start-wait is wrong");
    assert_eq!(p("launch.env.HOME"), "env.HOME is wrong");
    assert_eq!(p("reads[1]"), "settings-folder is wrong");
    assert_eq!(p("turns[0].use"), "turns[0].use is wrong", "a part no setting names keeps its own name");
}

use super::*;

fn r(line: &[&str]) -> Result<Cmd, String> {
    read(&line.iter().map(|s| s.to_string()).collect::<Vec<_>>())
}

#[test]
fn the_seven_commands() {
    assert_eq!(r(&[]), Ok(Cmd::List));
    assert_eq!(r(&["--json"]), Ok(Cmd::List));
    assert_eq!(r(&["list", "--json"]), Ok(Cmd::List));
    assert_eq!(r(&["find", "--server", "ollama"]), Ok(Cmd::Find { server: Some("ollama".into()) }));
    let want = Draft { id: "q".into(), from: Some("qwen-code".into()), llm: Some("qwen3:8b".into()), ..Draft::default() };
    assert_eq!(r(&["draft", "q", "--from", "qwen-code", "--llm=qwen3:8b"]), Ok(Cmd::Draft(want)));
    assert_eq!(r(&["test", "q"]), Ok(Cmd::Test { id: "q".into(), minutes: 5 }));
    assert_eq!(r(&["test", "q", "--minutes", "20"]), Ok(Cmd::Test { id: "q".into(), minutes: 20 }));
    assert_eq!(r(&["add", "q", "--why", "you asked"]), Ok(Cmd::Add { id: "q".into(), why: "you asked".into(), to: vec![], anyway: false }));
    assert_eq!(r(&["remove", "q", "--why", "unused", "--to", "sam"]), Ok(Cmd::Remove { id: "q".into(), why: "unused".into(), to: vec!["sam".into()] }));
    assert_eq!(r(&["show", "q", "--file"]), Ok(Cmd::Show { id: "q".into(), file: true }));
    assert_eq!(r(&["draft", "q", "--discard"]), Ok(Cmd::Discard { id: "q".into() }));
    assert_eq!(r(&["_wait", "r1", "3"]), Ok(Cmd::Wait { run: "r1".into(), seen: 3 }));
}

#[test]
fn settings_are_told_from_ids_and_flags() {
    let Ok(Cmd::Draft(d)) = r(&["draft", "q", "start-wait=4s", "auto-approve=--yolo", "env.A_B=x=y", "args="]) else { panic!() };
    let want = [("start-wait", "4s"), ("auto-approve", "--yolo"), ("env.A_B", "x=y"), ("args", "")];
    assert_eq!(d.settings, want.map(|(a, b)| (a.to_string(), b.to_string())));
}

/// A wrong word ends with what to type.
#[test]
fn a_wrong_word_names_the_right_one() {
    for (line, says) in [
        (&["submit", "q"][..], "it is k"),
        (&["validate", "q"], "model draft"),
        (&["status", "q"], "model show"),
        (&["frobnicate"], "The commands: list, find, draft, test, add, remove, show"),
        (&["draft"], "takes the model's id first"),
        (&["test", "q", "--minutes", "90"], "1 to 20"),
        (&["add", "q", "--command", "x"], "doesn't take --command"),
        (&["add", "q", "--why"], "the reason, in quotes"),
        (&["add", "q", "you", "asked"], "in quotes"),
        (&["draft", "q", "--from", "a", "--command", "b"], "give one of them"),
        (&["draft", "q", "--command", "b", "--llm", "c"], "instead of --llm"),
        (&["draft", "q", "--discard", "name=x"], "goes alone"),
        (&["list", "q"], "doesn't take q"),
    ] {
        let e = r(line).expect_err(&format!("{line:?}"));
        assert!(e.contains(says), "{line:?}: {e}");
    }
}

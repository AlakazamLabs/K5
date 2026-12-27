//! The rules on their own; real sessions are in `typing_rights_tests.rs`.

use super::*;

#[test]
fn what_reads_the_terminal() {
    let cases: &[(&[&str], Front)] = &[
        (&["bash -c claude;bash", "claude --resume x"], Front::Program),
        (&["sh", "vim notes"], Front::Program),
        (&["bash /opt/start.sh"], Front::Program),
        (&["bash /opt/bin/claude"], Front::Program),
        (&["-sh /opt/bin/claude --resume x"], Front::Program),
        (&["bash --rcfile /etc/x /opt/start.sh"], Front::Program),
        (&["bash"], Front::Prompt),
        (&["-zsh"], Front::Prompt),
        (&["/bin/bash -l"], Front::Prompt),
        (&["bash --norc -i"], Front::Prompt),
        (&["bash -o vi"], Front::Prompt),
        (&["zsh -is"], Front::Prompt),
        (&["busybox sh"], Front::Prompt),
        // The program has ended and isn't cleared away yet.
        (&["bash", ""], Front::Prompt),
        (&["bash -lc claude;bash"], Front::Between),
        (&["bash -c claude;bash", ""], Front::Between),
        (&["sh -c tmux", "tmux: client"], Front::CantTell),
        (&["bash", "/usr/bin/ssh host"], Front::CantTell),
        (&["/bin/sh /opt/bin/tmux"], Front::CantTell),
        (&[""], Front::CantTell),
        (&[], Front::CantTell),
    ];
    for (what, want) in cases {
        let lines: Vec<Vec<String>> = what.iter().map(|l| l.split(' ').filter(|w| !w.is_empty()).map(str::to_string).collect()).collect();
        assert_eq!(judge(&lines), *want, "{what:?}");
    }
}

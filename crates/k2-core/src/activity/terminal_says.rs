//! What a terminal sends by itself, beside what is typed into it.

/// Is `input` nothing a person typed? Focus and mouse reports, and the answers
/// a terminal gives to a program's questions (what it is, where the cursor
/// stands, its colours and modes). A key is never one of them.
pub fn only_by_itself(input: &[u8]) -> bool {
    let mut rest = input;
    while !rest.is_empty() {
        match one(rest) {
            Some(n) => rest = &rest[n..],
            None => return false,
        }
    }
    true
}

/// How long the report is that `s` starts with.
fn one(s: &[u8]) -> Option<usize> {
    match s {
        [0x1b, b'[', rest @ ..] => {
            let end = rest.iter().position(|b| (0x40..=0x7e).contains(b))?;
            let (said, last) = (&rest[..end], rest[end]);
            let asked = matches!(said.first(), Some(b'?' | b'>' | b'='));
            let pair = said.contains(&b';') && said.iter().all(|b| b.is_ascii_digit() || *b == b';');
            let report = match last {
                b'I' | b'O' => said.is_empty(),
                b'M' if said.is_empty() => return (rest.len() >= end + 4).then_some(2 + end + 4),
                b'M' | b'm' => said.first() == Some(&b'<') || (last == b'M' && pair),
                b'c' | b'u' => asked,
                b'n' => !said.is_empty(),
                b'R' => asked || pair,
                b'y' => said.last() == Some(&b'$'),
                b't' => pair,
                _ => false,
            };
            report.then_some(2 + end + 1)
        }
        // Texts, up to their end: a colour, a version, a picture's answer.
        [0x1b, b']' | b'P' | b'_', rest @ ..] => {
            let bell = rest.iter().position(|b| *b == 0x07).map(|i| i + 1);
            let end = rest.windows(2).position(|w| w == b"\x1b\\").map(|i| i + 2);
            Some(2 + bell.into_iter().chain(end).min()?)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::only_by_itself;

    #[test]
    fn a_terminals_own_reports_are_no_typing() {
        for own in [
            "", "\x1b[I", "\x1b[O", "\x1b[<35;10;10M", "\x1b[<0;1;1m", "\x1b[M !!", "\x1b[32;10;10M", "\x1b[?62;4c", "\x1b[>0;276;0c", "\x1b[0n", "\x1b[12;40R",
            "\x1b[?2004;1$y", "\x1b[?0u", "\x1b[8;40;120t", "\x1b]11;rgb:0000/0000/0000\x1b\\", "\x1b]10;rgb:ffff/ffff/ffff\x07", "\x1bP>|term 1.0\x1b\\", "\x1b_Gi=1;OK\x1b\\",
            "\x1b[?62;4c\x1b[1;1R\x1b]11;rgb:0/0/0\x07",
        ] {
            assert!(only_by_itself(own.as_bytes()), "{own:?}");
        }
    }

    #[test]
    fn a_key_or_a_text_is_typing() {
        for typed in [
            "a", "\r", "\x1b", "\x03", "\t", "\x1b[A", "\x1b[Z", "\x1b[3~", "\x1b[1;5C", "\x1bOP", "\x1ba", "\x1b[97;5u", "\x1b[13u", "\x1b[200~hello\x1b[201~", "/model", "\x1b[Ia", "\x1b[I\r",
            "\x1b[", "\x1b[M", "\x1b]11;rgb", "\x1b[1;1Ry",
        ] {
            assert!(!only_by_itself(typed.as_bytes()), "{typed:?}");
        }
    }
}

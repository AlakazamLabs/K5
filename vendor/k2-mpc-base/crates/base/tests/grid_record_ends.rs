//! A pack's `end_records` hook ([`Pack::end_records`]): the text `insert` and `append` add to a
//! table's file ends its records as the file's records end, so lines typed with `\n` into a
//! CRLF or an all-CR file keep it one kind of line ending; a line break inside a quoted value,
//! and a text that ends inside one, stay as typed. Without the hook (the line tests' own pack)
//! the same edits are refused `mixed_line_endings` as before (`tests/grid_lines.rs`).

#[path = "grid_pack/quote_lite.rs"]
mod quote_lite;

use std::sync::Arc;

use k2_mpc_base::doc::Neutral;
use k2_mpc_base::schema::Schema;
use k2_mpc_base::session::{Declined, Pack, PackContent, PackError};
use k2_mpc_base::table::Record;
use k2_mpc_base::tools::PackVerb;
use quote_lite::{fx, fx_pack, run, QuoteLite};

/// `quote-lite` with the hook: what its codec reads as a record's end, outside quotes,
/// becomes the doc's terminator (its codec settings' first byte).
struct Ends;

impl Pack for Ends {
    fn schema(&self) -> Schema {
        QuoteLite.schema()
    }
    fn decode(&self, b: &[u8]) -> Result<PackContent, Declined> {
        QuoteLite.decode(b)
    }
    fn encode(&self, c: &[(String, Neutral)], codec: &[u8]) -> Result<Vec<u8>, PackError> {
        QuoteLite.encode(c, codec)
    }
    fn decode_block(&self, b: &[u8], codec: &[u8]) -> Result<Vec<Record>, Declined> {
        QuoteLite.decode_block(b, codec)
    }
    fn verbs(&self) -> &'static [PackVerb] {
        QuoteLite.verbs()
    }
    fn end_records(&self, text: &str, codec: &[u8]) -> Option<String> {
        let eol = match codec.first() {
            Some(1) => "\r\n",
            Some(2) => "\r",
            _ => "\n",
        };
        let mut out = String::new();
        let mut quoted = false;
        let mut it = text.chars().peekable();
        while let Some(c) = it.next() {
            match c {
                '"' => {
                    quoted = !quoted;
                    out.push(c);
                }
                '\r' if !quoted => {
                    if it.peek() == Some(&'\n') {
                        it.next();
                    }
                    out.push_str(eol);
                }
                '\n' if !quoted => out.push_str(eol),
                c => out.push(c),
            }
        }
        Some(out)
    }
}

const CRLF: &str = "id,note\r\nk1,Oslo\r\nk2,Rome\r\n";
const ALL_CR: &str = "id,note\rk1,Oslo\rk2,Rome\r";

#[test]
fn inserted_records_end_as_the_files_records_end() {
    // (seed, verb, stdin, the file after)
    let cases: &[(&str, &str, &str, &str)] = &[
        (
            CRLF,
            "insert --line 2",
            "x,y\nz,w\n",
            "id,note\r\nx,y\r\nz,w\r\nk1,Oslo\r\nk2,Rome\r\n",
        ),
        (
            CRLF,
            "insert --after $",
            "x,y\n",
            "id,note\r\nk1,Oslo\r\nk2,Rome\r\nx,y\r\n",
        ),
        (
            CRLF,
            "insert --at 2:1",
            "x,y\n",
            "id,note\r\nx,y\r\nk1,Oslo\r\nk2,Rome\r\n",
        ),
        (
            CRLF,
            "append",
            "x,y\n",
            "id,note\r\nk1,Oslo\r\nk2,Rome\r\nx,y\r\n",
        ),
        // a line break inside a quoted value stays as typed
        (
            CRLF,
            "insert --line 2",
            "x,\"a\nb\"\n",
            "id,note\r\nx,\"a\nb\"\r\nk1,Oslo\r\nk2,Rome\r\n",
        ),
        (
            ALL_CR,
            "insert --line 1",
            "x,y\n",
            "x,y\rid,note\rk1,Oslo\rk2,Rome\r",
        ),
        (
            ALL_CR,
            "append",
            "x,y\r\n",
            "id,note\rk1,Oslo\rk2,Rome\rx,y\r",
        ),
        // past the end of a file whose last record ends in a lone CR, and a text typed without
        // a final newline: the line end the verb completes is the file's too
        (
            ALL_CR,
            "insert --after 1",
            "x,y",
            "id,note\rk1,Oslo\rk2,Rome\rx,y\r",
        ),
        (
            ALL_CR,
            "insert --line 2",
            "x,y\n",
            "id,note\rk1,Oslo\rk2,Rome\rx,y\r",
        ),
    ];
    let mut missed = Vec::new();
    for (seed, a, stdin, want) in cases {
        let f = fx_pack(Arc::new(Ends), seed);
        let (exit, out) = run(&f, a, stdin);
        if exit != 0 || f.file() != *want {
            missed.push(format!(
                "{a} {stdin:?} on {seed:?}: exit {exit} {out}; want {want:?}, the file {:?}",
                f.file()
            ));
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");
}

/// The hook's text goes in only where the verb adds text: an edit that replaces text, and a
/// pack without the hook, are refused for mixed line endings as before.
#[test]
fn only_adding_verbs_and_hooked_packs_end_records() {
    let f = fx_pack(Arc::new(Ends), CRLF);
    let (exit, out) = run(&f, "replace --lines 2,2", "x,y\n");
    assert_eq!(exit, 2, "{out}");
    assert!(out.contains("mixed_line_endings"), "{out}");
    let f = fx(CRLF);
    let (exit, out) = run(&f, "insert --line 2", "x,y\n");
    assert_eq!(exit, 2, "{out}");
    assert!(out.contains("mixed_line_endings"), "{out}");
}

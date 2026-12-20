//! An owner's purge by text reads the whole deck (`BlobPack::holds_text`): what the pack answers, a
//! row each.

mod common;

use common::text_rows;

#[test]
fn the_pack_says_whether_a_deck_holds_a_text() {
    text_rows::answers().unwrap_or_else(|e| panic!("{e}"));
}

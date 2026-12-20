//! An owner's purge by text reads the whole workbook (`BlobPack::holds_text`): what the pack
//! answers, a row each.

mod support;

use support::text_rows;

#[test]
fn the_pack_says_whether_a_workbook_holds_a_text() {
    text_rows::answers().unwrap_or_else(|e| panic!("{e}"));
}

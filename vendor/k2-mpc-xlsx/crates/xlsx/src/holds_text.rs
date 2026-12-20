//! Whether a workbook holds a text: the file type's own reading for an owner's purge by text
//! ([`BlobPack::holds_text`](k2_mpc_base::session::BlobPack::holds_text)). The shared package layer
//! gives every string a person could have put in the file ([`k2_mpc_opc::strings`], which lists the
//! places), joined as it reads, and says what it couldn't read; the kit's rule
//! ([`TextQuery::find_in`]) says what holds the text.

use std::io::Read;
use std::ops::ControlFlow;

use k2_mpc_base::session::TextRead;
use k2_mpc_base::store::{Spelling, TextQuery};
use k2_mpc_opc::strings::strings;
use k2_mpc_opc::{Limits, OpcPackage};

use crate::mutant;

/// Whether the file `src` gives (`size` bytes) holds `text`. One over the limits, encrypted,
/// damaged, or with something in it that can't be read (macros, a recording, another program's
/// object) is [`TextRead::NotSearched`], unless the text is found in the rest. Not found where a
/// cell's number may look like it, [`TextRead::AllButNumbers`].
pub fn holds_text(src: &mut dyn Read, size: u64, text: &TextQuery, limits: &Limits) -> TextRead {
    let max = limits.max_file as u64;
    let mut bytes = Vec::with_capacity(size.min(max) as usize);
    if size > max || src.take(max + 1).read_to_end(&mut bytes).is_err() {
        return TextRead::NotSearched;
    }
    let Ok(pkg) = OpcPackage::open(&bytes, limits) else {
        return TextRead::NotSearched;
    };
    let mut found = None;
    let read = strings(&pkg, limits, &mut |s| match text.find_in(s) {
        Some(Spelling::Same) => {
            found = Some(Spelling::Same);
            ControlFlow::Break(())
        }
        other => {
            found = found.or(other);
            ControlFlow::Continue(())
        }
    });
    let pictures = read.pictures;
    if found == Some(Spelling::Same) {
        return TextRead::All(found);
    }
    if !read.unread.is_empty() && !mutant::active("text_unread_unsaid") {
        return TextRead::NotSearched;
    }
    if read.could_hide(text.as_str()) && !mutant::active("text_numbers_unsaid") {
        return TextRead::AllButNumbers { found, pictures };
    }
    match pictures {
        true => TextRead::AllButPictures(found),
        false => TextRead::All(found),
    }
}

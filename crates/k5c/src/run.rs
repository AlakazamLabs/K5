//! How a failure and a run that has ended are told.

use crate::api::{Error, Run};
use crate::out;

pub fn tell(e: &Error) {
    for l in e.lines() {
        out::say_last(&l);
    }
}

/// The last line of a run that has ended, and its exit code.
pub fn ended(run: &Run, json: bool) -> i32 {
    out::say_last(&if json { out::json(&run.raw) } else { run.summary() });
    run.code()
}

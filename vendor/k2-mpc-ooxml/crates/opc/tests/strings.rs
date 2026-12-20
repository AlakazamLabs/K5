//! Every string a person could have put in a package (`k2_mpc_opc::strings`), each leg on its own:
//! a text joined from its pieces, every place it can be in, what can't be read, a package in a
//! package, and the end where the caller has enough.

mod common;

use common::texts;

fn run(f: fn() -> Result<(), String>) {
    if let Err(e) = f() {
        panic!("{e}");
    }
}

#[test]
fn a_text_is_joined_from_its_pieces() {
    run(texts::joined);
}

#[test]
fn every_place_a_person_can_write_in_is_read() {
    run(texts::places);
}

#[test]
fn what_cant_be_read_is_said() {
    run(texts::said);
}

#[test]
fn a_package_in_a_package_is_read() {
    run(texts::inside);
}

#[test]
fn the_reading_ends_where_the_caller_has_enough() {
    run(texts::stops);
}

#[test]
fn numbers_are_found_by_their_digits_and_their_look_is_said() {
    run(texts::numbers);
}

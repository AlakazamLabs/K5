//! The XMP reader on any bytes: it reads or refuses, never panics, and a packet that reads
//! round-trips byte-exact and reads to the same model twice.
#![no_main]

use k2_mpc_xmp::model::Model;
use k2_mpc_xmp::xmp::{Limits, Packet};
use libfuzzer_sys::fuzz_target;

fn limits() -> Limits {
    Limits::new(1 << 20, 50_000, 64, 5_000, 5_000, 1 << 16)
}

fuzz_target!(|data: &[u8]| {
    let Ok(p) = Packet::parse(data, &limits()) else {
        return;
    };
    assert_eq!(p.to_bytes(), data, "a packet that reads round-trips");
    for prop in &p.props {
        assert!(!p.source(prop).is_empty());
        assert!(prop.desc < p.descriptions.len());
    }
    let m = Model::of(&p);
    let again = Packet::parse(&p.to_bytes(), &limits()).expect("it reads again");
    assert_eq!(Model::of(&again), m, "the same bytes, the same model");
});

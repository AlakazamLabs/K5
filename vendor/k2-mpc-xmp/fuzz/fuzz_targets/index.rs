//! The index on any bytes: a draft or a refusal, never a panic; a draft's parents come before
//! their children and its native keys are unique.
#![no_main]

use k2_mpc_base::index::IndexLimits;
use k2_mpc_xmp::index::index_file;
use k2_mpc_xmp::xmp::Limits;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let reader = Limits::new(1 << 20, 50_000, 64, 5_000, 5_000, 1 << 16);
    let limits = IndexLimits::new(10_000, 64, 1 << 20, 4096);
    let Ok(d) = index_file(data, &reader, &limits) else {
        return;
    };
    let mut keys = Vec::new();
    for (i, n) in d.nodes.iter().enumerate() {
        if let Some(p) = n.parent {
            assert!((p as usize) < i, "a parent before its child");
        }
        if let Some(k) = &n.key {
            assert!(!keys.contains(k), "a native key twice");
            keys.push(k.clone());
        }
    }
});

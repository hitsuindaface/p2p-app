//! T7: `crypto::envelope::open`, the seven receive checks on raw envelope bytes.
#![no_main]

use std::collections::HashSet;

use libfuzzer_sys::fuzz_target;
use p2p_app::crypto::envelope;

#[path = "common.rs"]
mod common;

fuzz_target!(|data: &[u8]| {
    let (sender, me) = common::peers();
    let mut seen = HashSet::new();
    // Twice: an accepted envelope takes the replay path the second time.
    for _ in 0..2 {
        let _ = envelope::open(data, &sender, &me, &mut seen);
    }
});

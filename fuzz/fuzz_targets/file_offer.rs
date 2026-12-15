//! T7, T8: `networking::protocol::open_offer`, a signed file offer: the envelope
//! checks, then the CBOR `FileOffer` inside and its limits.
#![no_main]

use std::collections::HashSet;

use libfuzzer_sys::fuzz_target;
use p2p_app::networking::protocol::open_offer;

#[path = "common.rs"]
mod common;

fuzz_target!(|data: &[u8]| {
    let (sender, me) = common::peers();
    let _ = open_offer(data, &sender, &me, &mut HashSet::new());
});

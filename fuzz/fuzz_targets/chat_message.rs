//! T7: `networking::protocol::open_message`, a received chat blob: unpadding,
//! then the envelope checks.
#![no_main]

use std::collections::HashSet;

use libfuzzer_sys::fuzz_target;
use p2p_app::networking::protocol::open_message;

#[path = "common.rs"]
mod common;

fuzz_target!(|data: &[u8]| {
    let (sender, me) = common::peers();
    let _ = open_message(data, &sender, &me, &mut HashSet::new());
});

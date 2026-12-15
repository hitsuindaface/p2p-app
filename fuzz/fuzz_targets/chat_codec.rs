//! T7: the bytes of a chat stream, decoded the way the node decodes them (libp2p's
//! CBOR request-response codec with its size limits), then handled like the node
//! handles a decoded request. Also the acknowledgement a sender reads back.
#![no_main]

use std::collections::HashSet;

use futures::executor::block_on;
use futures::io::Cursor;
use libfuzzer_sys::fuzz_target;
use libp2p::request_response::Codec;
use libp2p::request_response::cbor::codec::Codec as Cbor;
use p2p_app::networking::identity::valid_username;
use p2p_app::networking::protocol::{CHAT_PROTOCOL, ChatRequest, ChatResponse, open_message};

#[path = "common.rs"]
mod common;

fuzz_target!(|data: &[u8]| {
    let mut codec = Cbor::<ChatRequest, ChatResponse>::default();
    if let Ok(request) = block_on(codec.read_request(&CHAT_PROTOCOL, &mut Cursor::new(data))) {
        let (sender, me) = common::peers();
        let _ = valid_username(&request.username);
        let _ = open_message(&request.blob, &sender, &me, &mut HashSet::new());
    }
    let _ = block_on(codec.read_response(&CHAT_PROTOCOL, &mut Cursor::new(data)));
});

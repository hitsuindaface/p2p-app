//! T7, T8: the bytes of a file stream, decoded the way the node decodes them
//! (libp2p's CBOR request-response codec), then handled like the node handles
//! them: an offer goes through `open_offer`, a chunk list through
//! `check_chunk_list`, a chunk through `check_chunk`.
#![no_main]

use std::collections::HashSet;

use futures::executor::block_on;
use futures::io::Cursor;
use libfuzzer_sys::fuzz_target;
use libp2p::request_response::Codec;
use libp2p::request_response::cbor::codec::Codec as Cbor;
use p2p_app::crypto::file;
use p2p_app::networking::protocol::{FILE_PROTOCOL, FileRequest, FileResponse, open_offer};

#[path = "common.rs"]
mod common;

fuzz_target!(|data: &[u8]| {
    let (sender, me) = common::peers();
    let mut codec = Cbor::<FileRequest, FileResponse>::default();
    if let Ok(FileRequest::Offer { envelope, .. }) =
        block_on(codec.read_request(&FILE_PROTOCOL, &mut Cursor::new(data)))
    {
        let _ = open_offer(&envelope, &sender, &me, &mut HashSet::new());
    }
    match block_on(codec.read_response(&FILE_PROTOCOL, &mut Cursor::new(data))) {
        Ok(FileResponse::Chunks(list)) => {
            let size = (list.len() / file::HASH_LEN) as u64 * file::CHUNK_SIZE as u64;
            let _ = file::check_chunk_list(&list, size, &[0; 32]);
        }
        Ok(FileResponse::Chunk(chunk)) => {
            let _ = file::check_chunk(&chunk, chunk.len() as u64, 0, &[0; 32]);
        }
        _ => {}
    }
});

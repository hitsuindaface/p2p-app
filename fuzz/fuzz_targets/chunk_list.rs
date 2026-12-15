//! T7, T8: the chunk list and chunk checks of `crypto::file`, with a size, a file
//! id, a chunk index and the list or chunk all chosen by the input.
//! Layout: size (u64 BE), index (u64 BE), id (32 bytes), then the list/chunk bytes.
#![no_main]

use libfuzzer_sys::fuzz_target;
use p2p_app::crypto::file;

fuzz_target!(|data: &[u8]| {
    if data.len() < 48 {
        return;
    }
    let size = u64::from_be_bytes(data[0..8].try_into().unwrap());
    let index = u64::from_be_bytes(data[8..16].try_into().unwrap());
    let id: [u8; 32] = data[16..48].try_into().unwrap();
    let rest = &data[48..];
    let _ = file::chunk_count(size);
    let _ = file::chunk_len(size, index);
    if let Some(hashes) = file::check_chunk_list(rest, size, &id) {
        assert_eq!(hashes.len() as u64, file::chunk_count(size));
        assert_eq!(file::file_id(&hashes), id);
    }
    let _ = file::check_chunk(rest, size, index, &id);
});

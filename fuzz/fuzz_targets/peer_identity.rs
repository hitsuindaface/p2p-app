//! T7: decoding of peer and identity bytes: the saved key file layout
//! (`networking::identity::Identity::decode`), the stored key pair
//! (`crypto::identity::Identity::from_bytes`), PeerIds, and the public keys an
//! envelope carries, up to a safety number.
#![no_main]

use libfuzzer_sys::fuzz_target;
use libp2p::PeerId;
use libp2p::identity::PublicKey;
use p2p_app::crypto::identity::Identity as CryptoIdentity;
use p2p_app::crypto::safety_number::safety_number;
use p2p_app::networking::identity::Identity as KeyFile;

#[path = "common.rs"]
mod common;

fuzz_target!(|data: &[u8]| {
    let _ = KeyFile::decode(data);
    if let Ok(id) = CryptoIdentity::from_bytes(data) {
        let _ = id.peer_id();
    }
    if let Ok(peer) = PeerId::from_bytes(data) {
        let _ = peer.to_base58();
    }
    if let Ok(key) = PublicKey::try_decode_protobuf(data) {
        let _ = safety_number(&key, &common::receiver_key().public());
    }
});

// Shared by the fuzz targets (included with #[path]). The keys are fixed, so the
// seeds made by examples/make_seeds.rs are valid for these targets and the fuzzer
// starts from inputs that pass every check.

#![allow(dead_code)]

use libp2p::PeerId;
use libp2p::identity::Keypair;

/// The peer the input claims to come from (the Noise-authenticated remote).
pub fn sender_key() -> Keypair {
    Keypair::ed25519_from_bytes([1u8; 32]).unwrap()
}

/// The node that receives the input.
pub fn receiver_key() -> Keypair {
    Keypair::ed25519_from_bytes([2u8; 32]).unwrap()
}

pub fn peers() -> (PeerId, PeerId) {
    (
        sender_key().public().to_peer_id(),
        receiver_key().public().to_peer_id(),
    )
}

use std::collections::HashSet;
use std::io;

use libp2p::{PeerId, StreamProtocol};
use serde::{Deserialize, Serialize};

use crate::crypto::envelope::{self, Kind, MAX_OVERHEAD, Payload, Rejected};
use crate::crypto::error::RejectReason;
use crate::crypto::identity::Identity;

// Version 2: the blob holds a signed envelope (spec §6). Version 1 peers carried plain text,
// so the two cannot talk to each other; a new ID makes that a clean "unsupported protocol".
pub const CHAT_PROTOCOL: StreamProtocol = StreamProtocol::new("/p2penis/chat/2");

/// Every chat message is exactly this many bytes on the wire, however long its text,
/// so someone watching the encrypted connection cannot tell short messages from long ones.
pub const BLOB_SIZE: usize = 4096;
/// Most bytes a blob can carry: `BLOB_SIZE` minus the u16 length header.
pub const MAX_BLOB_CONTENT: usize = BLOB_SIZE - 2;
/// Longest message text: what is left of a blob after the signed envelope around it.
pub const MAX_PAYLOAD: usize = MAX_BLOB_CONTENT - MAX_OVERHEAD;

// Version 2: offers are signed envelopes (spec §7).
pub const FILE_PROTOCOL: StreamProtocol = StreamProtocol::new("/p2penis/file/2");
pub use crate::crypto::file::CHUNK_SIZE;
pub const MAX_FILE_NAME: usize = 255;
pub const MAX_CAPTION: usize = MAX_PAYLOAD;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatRequest {
    // Unsigned display hint only; the sender's identity is the envelope's key.
    pub username: Option<String>,
    pub blob: Vec<u8>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AckStatus {
    Delivered,
    Rejected,
}

/// The Ack of spec §6. `msg_id` is `None` when the envelope could not be read at all.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatResponse {
    pub msg_id: Option<[u8; 16]>,
    pub status: AckStatus,
}

/// Signs `text` for `to` and pads it into a blob of exactly `BLOB_SIZE` bytes.
pub fn seal_message(me: &Identity, to: &PeerId, text: &[u8]) -> io::Result<Vec<u8>> {
    if text.len() > MAX_PAYLOAD {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("message is longer than {MAX_PAYLOAD} bytes"),
        ));
    }
    let wire = envelope::seal(me, to, Kind::Text, text.to_vec()).map_err(io::Error::other)?;
    encode_blob(&wire)
}

/// Unpads a received blob and runs the seven receive checks on the envelope inside.
/// `remote` must be the PeerId Noise authenticated for this connection.
pub fn open_message(
    blob: &[u8],
    remote: &PeerId,
    me: &PeerId,
    seen: &mut HashSet<(PeerId, [u8; 16])>,
) -> Result<Payload, Rejected> {
    // Check 1 (size) happens here, on the blob, before anything is parsed.
    if blob.len() > BLOB_SIZE {
        return Err(RejectReason::TooLarge.into());
    }
    let wire = decode_blob(blob).map_err(|_| Rejected::from(RejectReason::Malformed))?;
    envelope::open(wire, remote, me, seen)
}

// A file is split into CHUNK_SIZE chunks and known by the hash of its chunk hashes
// (crypto::file). The receiver accepts an offer by fetching the chunk hashes, then the chunks,
// checking each; the sender serves only files it offered to that peer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum FileRequest {
    Offer {
        // Unsigned display hint only, as in ChatRequest.
        username: Option<String>,
        // A signed `Kind::FileOffer` envelope whose body is a CBOR `FileOffer`.
        #[serde(with = "serde_bytes")]
        envelope: Vec<u8>,
    },
    Chunks {
        hash: [u8; 32],
    },
    Chunk {
        hash: [u8; 32],
        index: u64,
    },
    Decline {
        hash: [u8; 32],
    },
    // The receiver has the whole file and checked it.
    Done {
        hash: [u8; 32],
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum FileResponse {
    Ok,
    Chunk(#[serde(with = "serde_bytes")] Vec<u8>),
    // The chunk hashes, 32 bytes each, back to back.
    Chunks(#[serde(with = "serde_bytes")] Vec<u8>),
    Refused,
}

/// What an offer says. Signed by the sender, so the hash, name and size the receiver is
/// shown provably come from the peer on the connection (spec §7).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileOffer {
    pub hash: [u8; 32],
    // From the peer: only a suggestion, see `safe_file_name` before using it as a path.
    pub name: String,
    pub size: u64,
    pub caption: String,
}

impl FileOffer {
    fn within_limits(&self) -> bool {
        self.name.len() <= MAX_FILE_NAME && self.caption.len() <= MAX_CAPTION
    }
}

/// Signs an offer for `to`. Returns the envelope to put in `FileRequest::Offer`.
pub fn seal_offer(me: &Identity, to: &PeerId, offer: &FileOffer) -> io::Result<Vec<u8>> {
    if !offer.within_limits() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "file name or caption too long",
        ));
    }
    let mut body = Vec::new();
    ciborium::into_writer(offer, &mut body).map_err(io::Error::other)?;
    envelope::seal(me, to, Kind::FileOffer, body).map_err(io::Error::other)
}

/// Runs the seven receive checks on an offer envelope, then reads the offer inside.
/// Shares `seen` with chat, so an offer cannot be replayed either.
pub fn open_offer(
    wire: &[u8],
    remote: &PeerId,
    me: &PeerId,
    seen: &mut HashSet<(PeerId, [u8; 16])>,
) -> Result<FileOffer, Rejected> {
    let payload = envelope::open(wire, remote, me, seen)?;
    let malformed = Rejected {
        reason: RejectReason::Malformed,
        msg_id: Some(payload.msg_id),
    };
    if payload.kind != Kind::FileOffer {
        return Err(malformed);
    }
    let offer: FileOffer = ciborium::from_reader(payload.body.as_slice()).map_err(|_| malformed)?;
    if !offer.within_limits() {
        return Err(Rejected {
            reason: RejectReason::TooLarge,
            ..malformed
        });
    }
    Ok(offer)
}

// Blob layout: u16 payload length, payload, zero padding up to BLOB_SIZE.
pub fn encode_blob(payload: &[u8]) -> io::Result<Vec<u8>> {
    if payload.len() > MAX_BLOB_CONTENT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "message too long",
        ));
    }
    let mut blob = vec![0u8; BLOB_SIZE];
    blob[..2].copy_from_slice(&(payload.len() as u16).to_be_bytes());
    blob[2..2 + payload.len()].copy_from_slice(payload);
    Ok(blob)
}

pub fn decode_blob(blob: &[u8]) -> io::Result<&[u8]> {
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "bad blob");
    if blob.len() != BLOB_SIZE {
        return Err(bad());
    }
    let len = u16::from_be_bytes([blob[0], blob[1]]) as usize;
    if len > MAX_BLOB_CONTENT {
        return Err(bad());
    }
    Ok(&blob[2..2 + len])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (Identity, Identity) {
        (Identity::generate(), Identity::generate())
    }

    fn reason(r: Result<Payload, Rejected>) -> RejectReason {
        r.unwrap_err().reason
    }

    #[test]
    fn blob_roundtrip() {
        let blob = encode_blob(b"hello").unwrap();
        assert_eq!(decode_blob(&blob).unwrap(), b"hello");
        assert!(encode_blob(&[0; MAX_BLOB_CONTENT + 1]).is_err());
        assert!(decode_blob(&blob[1..]).is_err());
    }

    #[test]
    fn signed_message_roundtrip() {
        let (alice, bob) = pair();
        let blob = seal_message(&alice, &bob.peer_id(), b"hello").unwrap();
        let p = open_message(&blob, &alice.peer_id(), &bob.peer_id(), &mut HashSet::new()).unwrap();
        assert_eq!(p.body, b"hello");
        assert_eq!(p.kind, Kind::Text);
    }

    #[test]
    fn every_message_has_the_same_size() {
        // Hides message length from anyone watching the connection.
        let (alice, bob) = pair();
        for text in [&b""[..], b"hi", &[b'x'; 1000], &[0xff; MAX_PAYLOAD]] {
            let blob = seal_message(&alice, &bob.peer_id(), text).unwrap();
            assert_eq!(blob.len(), BLOB_SIZE);
        }
    }

    #[test]
    fn longest_text_fits_and_one_more_byte_is_refused() {
        let (alice, bob) = pair();
        let blob = seal_message(&alice, &bob.peer_id(), &[0xff; MAX_PAYLOAD]).unwrap();
        let p = open_message(&blob, &alice.peer_id(), &bob.peer_id(), &mut HashSet::new());
        assert_eq!(p.unwrap().body.len(), MAX_PAYLOAD);
        let err = seal_message(&alice, &bob.peer_id(), &[0; MAX_PAYLOAD + 1]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn blob_from_another_peer_is_rejected() {
        // T3: Carol relays a message Alice signed; the connection says Carol.
        let (alice, bob) = pair();
        let carol = Identity::generate();
        let blob = seal_message(&alice, &bob.peer_id(), b"hi").unwrap();
        let r = open_message(&blob, &carol.peer_id(), &bob.peer_id(), &mut HashSet::new());
        assert_eq!(reason(r), RejectReason::WrongSender);
    }

    #[test]
    fn blob_for_someone_else_is_rejected() {
        let (alice, bob) = pair();
        let carol = Identity::generate();
        let blob = seal_message(&alice, &carol.peer_id(), b"hi").unwrap();
        let r = open_message(&blob, &alice.peer_id(), &bob.peer_id(), &mut HashSet::new());
        assert_eq!(reason(r), RejectReason::WrongRecipient);
    }

    #[test]
    fn tampered_text_is_rejected() {
        // T4: change the text inside the signed envelope.
        let (alice, bob) = pair();
        let mut blob = seal_message(&alice, &bob.peer_id(), b"pay alice 10").unwrap();
        let at = blob.windows(12).position(|w| w == b"pay alice 10").unwrap();
        blob[at + 10] = b'9'; // "pay alice 90"
        let r = open_message(&blob, &alice.peer_id(), &bob.peer_id(), &mut HashSet::new());
        assert_eq!(reason(r), RejectReason::BadSignature);
    }

    #[test]
    fn replayed_blob_is_rejected_with_its_msg_id() {
        // T5
        let (alice, bob) = pair();
        let mut seen = HashSet::new();
        let blob = seal_message(&alice, &bob.peer_id(), b"hi").unwrap();
        let first = open_message(&blob, &alice.peer_id(), &bob.peer_id(), &mut seen).unwrap();
        let again = open_message(&blob, &alice.peer_id(), &bob.peer_id(), &mut seen).unwrap_err();
        assert_eq!(again.reason, RejectReason::Replay);
        assert_eq!(again.msg_id, Some(first.msg_id));
    }

    fn offer() -> FileOffer {
        FileOffer {
            hash: [7; 32],
            name: "report.pdf".into(),
            size: 123_456,
            caption: "the draft".into(),
        }
    }

    #[test]
    fn signed_offer_roundtrip() {
        let (alice, bob) = pair();
        let wire = seal_offer(&alice, &bob.peer_id(), &offer()).unwrap();
        let got = open_offer(&wire, &alice.peer_id(), &bob.peer_id(), &mut HashSet::new());
        assert_eq!(got.unwrap(), offer());
    }

    #[test]
    fn offer_from_another_peer_or_for_someone_else_is_rejected() {
        let (alice, bob) = pair();
        let carol = Identity::generate();
        let wire = seal_offer(&alice, &bob.peer_id(), &offer()).unwrap();
        let forwarded = open_offer(&wire, &carol.peer_id(), &bob.peer_id(), &mut HashSet::new());
        assert_eq!(forwarded.unwrap_err().reason, RejectReason::WrongSender);
        let misdirected = open_offer(
            &wire,
            &alice.peer_id(),
            &carol.peer_id(),
            &mut HashSet::new(),
        );
        assert_eq!(
            misdirected.unwrap_err().reason,
            RejectReason::WrongRecipient
        );
    }

    #[test]
    fn tampered_offer_is_rejected() {
        // T4/T8: a changed name, size or hash breaks the signature.
        let (alice, bob) = pair();
        let mut wire = seal_offer(&alice, &bob.peer_id(), &offer()).unwrap();
        let at = wire.windows(10).position(|w| w == b"report.pdf").unwrap();
        wire[at + 7] = b'e'; // "report.exe"
        let r = open_offer(&wire, &alice.peer_id(), &bob.peer_id(), &mut HashSet::new());
        assert_eq!(r.unwrap_err().reason, RejectReason::BadSignature);
    }

    #[test]
    fn replayed_offer_is_rejected() {
        let (alice, bob) = pair();
        let mut seen = HashSet::new();
        let wire = seal_offer(&alice, &bob.peer_id(), &offer()).unwrap();
        assert!(open_offer(&wire, &alice.peer_id(), &bob.peer_id(), &mut seen).is_ok());
        let again = open_offer(&wire, &alice.peer_id(), &bob.peer_id(), &mut seen);
        assert_eq!(again.unwrap_err().reason, RejectReason::Replay);
    }

    #[test]
    fn chat_message_is_not_an_offer_and_limits_hold() {
        let (alice, bob) = pair();
        let text = envelope::seal(&alice, &bob.peer_id(), Kind::Text, b"hi".to_vec()).unwrap();
        let r = open_offer(&text, &alice.peer_id(), &bob.peer_id(), &mut HashSet::new());
        assert_eq!(r.unwrap_err().reason, RejectReason::Malformed);

        let long_name = FileOffer {
            name: "x".repeat(MAX_FILE_NAME + 1),
            ..offer()
        };
        assert!(seal_offer(&alice, &bob.peer_id(), &long_name).is_err());
        // A peer that skips its own check is still refused by the receiver.
        let mut body = Vec::new();
        ciborium::into_writer(&long_name, &mut body).unwrap();
        let wire = envelope::seal(&alice, &bob.peer_id(), Kind::FileOffer, body).unwrap();
        let r = open_offer(&wire, &alice.peer_id(), &bob.peer_id(), &mut HashSet::new());
        assert_eq!(r.unwrap_err().reason, RejectReason::TooLarge);
    }

    #[test]
    fn wrong_size_or_garbage_blob_is_rejected() {
        let (alice, bob) = pair();
        let check = |blob: &[u8]| {
            reason(open_message(
                blob,
                &alice.peer_id(),
                &bob.peer_id(),
                &mut HashSet::new(),
            ))
        };
        assert_eq!(check(&vec![0; BLOB_SIZE + 1]), RejectReason::TooLarge);
        assert_eq!(check(&vec![0; BLOB_SIZE - 1]), RejectReason::Malformed);
        assert_eq!(
            check(&encode_blob(b"not cbor").unwrap()),
            RejectReason::Malformed
        );
    }
}

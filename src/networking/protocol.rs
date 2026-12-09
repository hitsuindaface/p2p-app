use std::io;

use libp2p::StreamProtocol;
use serde::{Deserialize, Serialize};

pub const CHAT_PROTOCOL: StreamProtocol = StreamProtocol::new("/p2penis/chat/1");
pub const BLOB_SIZE: usize = 1024;
pub const MAX_PAYLOAD: usize = BLOB_SIZE - 2;
pub const FILE_PROTOCOL: StreamProtocol = StreamProtocol::new("/p2penis/file/1");
// Small enough that a relay with default limits (128 KiB per circuit) still carries a chunk.
pub const CHUNK_SIZE: usize = 64 * 1024;
pub const MAX_FILE_NAME: usize = 255;
pub const MAX_CAPTION: usize = MAX_PAYLOAD;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatRequest {
    pub username: Option<String>,
    pub blob: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatResponse;

// A file is split into CHUNK_SIZE chunks (always size / CHUNK_SIZE + 1, the last one possibly
// empty) and known by the blake3 hash of its chunk hashes. The receiver accepts an offer by
// fetching the chunk hashes, then the chunks, checking each; the sender serves only files it
// offered to that peer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum FileRequest {
    Offer {
        username: Option<String>,
        hash: [u8; 32],
        name: String,
        size: u64,
        caption: String,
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

// Blob layout: u16 payload length, payload, zero padding up to BLOB_SIZE.
pub fn encode_blob(payload: &[u8]) -> io::Result<Vec<u8>> {
    if payload.len() > MAX_PAYLOAD {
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
    if len > MAX_PAYLOAD {
        return Err(bad());
    }
    Ok(&blob[2..2 + len])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blob_roundtrip() {
        let blob = encode_blob(b"dick").unwrap();
        assert_eq!(decode_blob(&blob).unwrap(), b"dick");
        assert!(encode_blob(&[0; MAX_PAYLOAD + 1]).is_err());
        assert!(decode_blob(&blob[1..]).is_err());
    }
}

//! Writes valid example inputs for every fuzz target to fuzz/seeds/<target>/.
//! The fuzzer starts from these, so it reaches the checks behind the parsers.
//!
//!     cd fuzz && cargo +nightly run --example make_seeds
//!
//! Envelopes hold a random msg_id and the current time, so the files change
//! each time this runs; any valid example is as good as another.

use std::fs;
use std::path::Path;

use futures::executor::block_on;
use futures::io::Cursor;
use libp2p::identity::Keypair;
use libp2p::request_response::Codec;
use libp2p::request_response::cbor::codec::Codec as Cbor;
use p2p_app::crypto::envelope::{self, Kind};
use p2p_app::crypto::file;
use p2p_app::crypto::identity::Identity;
use p2p_app::networking::protocol::{
    AckStatus, CHAT_PROTOCOL, ChatRequest, ChatResponse, FILE_PROTOCOL, FileOffer, FileRequest,
    FileResponse, MAX_PAYLOAD, seal_message, seal_offer,
};

#[path = "../fuzz_targets/common.rs"]
mod common;

fn write(target: &str, name: &str, bytes: &[u8]) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("seeds").join(target);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(name), bytes).unwrap();
}

fn encode_request<Req, Resp>(protocol: &libp2p::StreamProtocol, request: Req) -> Vec<u8>
where
    Req: serde::Serialize + serde::de::DeserializeOwned + Send,
    Resp: serde::Serialize + serde::de::DeserializeOwned + Send,
{
    let mut out = Cursor::new(Vec::new());
    block_on(Cbor::<Req, Resp>::default().write_request(protocol, &mut out, request)).unwrap();
    out.into_inner()
}

fn encode_response<Req, Resp>(protocol: &libp2p::StreamProtocol, response: Resp) -> Vec<u8>
where
    Req: serde::Serialize + serde::de::DeserializeOwned + Send,
    Resp: serde::Serialize + serde::de::DeserializeOwned + Send,
{
    let mut out = Cursor::new(Vec::new());
    block_on(Cbor::<Req, Resp>::default().write_response(protocol, &mut out, response)).unwrap();
    out.into_inner()
}

fn main() {
    let sender = Identity::from_keypair(common::sender_key()).unwrap();
    let (_, me) = common::peers();
    let other = Keypair::generate_ed25519().public().to_peer_id();

    // envelope_open
    for (name, kind, body) in [
        ("text", Kind::Text, b"hello".to_vec()),
        ("receipt", Kind::Receipt, vec![0; 16]),
        ("empty", Kind::Text, Vec::new()),
    ] {
        write("envelope_open", name, &envelope::seal(&sender, &me, kind, body).unwrap());
    }
    write(
        "envelope_open",
        "other-recipient",
        &envelope::seal(&sender, &other, Kind::Text, b"hi".to_vec()).unwrap(),
    );

    // chat_message
    let blob = seal_message(&sender, &me, b"hello").unwrap();
    write("chat_message", "hello", &blob);
    write(
        "chat_message",
        "longest",
        &seal_message(&sender, &me, &vec![b'x'; MAX_PAYLOAD]).unwrap(),
    );

    // chat_codec
    let request = ChatRequest {
        username: Some("alice".into()),
        blob: blob.clone(),
    };
    write(
        "chat_codec",
        "request",
        &encode_request::<ChatRequest, ChatResponse>(&CHAT_PROTOCOL, request),
    );
    let ack = ChatResponse {
        msg_id: Some([7; 16]),
        status: AckStatus::Delivered,
    };
    write(
        "chat_codec",
        "ack",
        &encode_response::<ChatRequest, ChatResponse>(&CHAT_PROTOCOL, ack),
    );

    // file_offer and file_codec
    let data: Vec<u8> = (0..3 * file::CHUNK_SIZE as u32 / 2).map(|i| i as u8).collect();
    let (hash, size, chunks) = file::hash_file(&data[..]).unwrap();
    let offer = FileOffer {
        hash,
        name: "report.pdf".into(),
        size,
        caption: "the draft".into(),
    };
    let wire = seal_offer(&sender, &me, &offer).unwrap();
    write("file_offer", "offer", &wire);
    let requests = [
        (
            "offer",
            FileRequest::Offer {
                username: Some("alice".into()),
                envelope: wire,
            },
        ),
        ("chunks", FileRequest::Chunks { hash }),
        ("chunk", FileRequest::Chunk { hash, index: 1 }),
        ("decline", FileRequest::Decline { hash }),
        ("done", FileRequest::Done { hash }),
    ];
    for (name, request) in requests {
        write(
            "file_codec",
            &format!("request-{name}"),
            &encode_request::<FileRequest, FileResponse>(&FILE_PROTOCOL, request),
        );
    }
    let responses = [
        ("ok", FileResponse::Ok),
        ("refused", FileResponse::Refused),
        ("chunks", FileResponse::Chunks(chunks.concat())),
        (
            "chunk",
            FileResponse::Chunk(data[..file::CHUNK_SIZE].to_vec()),
        ),
    ];
    for (name, response) in responses {
        write(
            "file_codec",
            &format!("response-{name}"),
            &encode_response::<FileRequest, FileResponse>(&FILE_PROTOCOL, response),
        );
    }

    // chunk_list: size, index, id, then the list (or a chunk)
    let mut input = Vec::new();
    input.extend_from_slice(&size.to_be_bytes());
    input.extend_from_slice(&1u64.to_be_bytes());
    input.extend_from_slice(&hash);
    input.extend_from_slice(&chunks.concat());
    write("chunk_list", "list", &input);
    let mut input = Vec::new();
    input.extend_from_slice(&size.to_be_bytes());
    input.extend_from_slice(&1u64.to_be_bytes());
    input.extend_from_slice(&chunks[1]);
    input.extend_from_slice(&data[file::CHUNK_SIZE..]);
    write("chunk_list", "chunk", &input);

    // peer_identity
    let keypair = common::sender_key();
    write("peer_identity", "keypair", &sender.to_bytes().unwrap());
    write("peer_identity", "peer-id", &keypair.public().to_peer_id().to_bytes());
    write("peer_identity", "public-key", &keypair.public().encode_protobuf());
    let ed = keypair.clone().try_into_ed25519().unwrap();
    let mut key_file = ed.public().to_bytes().to_vec();
    key_file.push(5);
    key_file.extend_from_slice(b"alice");
    key_file.extend_from_slice(ed.secret().as_ref());
    write("peer_identity", "key-file", &key_file);

    println!("seeds written to fuzz/seeds/");
}

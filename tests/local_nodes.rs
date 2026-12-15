//! Real nodes on localhost: threats T2-T6 and T8, and criterion C2 at small scale.
//!
//! Nothing here needs mDNS or the internet, so these tests run in CI on all three
//! systems. Nodes reach each other through a relay on 127.0.0.1 (`LocalRelay`), and
//! the attacker is a plain libp2p swarm (`RawPeer`) that sends whatever bytes the test
//! chooses through the real network stack into the node's real receive path.
//! See `tests/common/local.rs`.

mod common;

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::local::{
    FileServer, LocalNode, LocalRelay, RawPeer, delivered, next_event, refuse_files,
    send_until_delivered, start_local_node, start_local_node_with,
};
use libp2p::identity::Keypair;
use libp2p::swarm::DialError;
use p2p_app::Event;
use p2p_app::crypto::file;
use p2p_app::crypto::identity::Identity as SigningKey;
use p2p_app::crypto::safety_number::safety_number;
use p2p_app::networking::protocol::{
    AckStatus, ChatRequest, FileOffer, FileRequest, FileResponse, decode_blob, seal_message,
    seal_offer,
};
use sha2::{Digest, Sha256};

const CONNECT_LIMIT: Duration = Duration::from_secs(15);
const EVENT_LIMIT: Duration = Duration::from_secs(5);
// How long to watch for an event that must not come. The node emits it before it sends
// the acknowledgement, so by the time the sender has the ack it would already be queued.
const QUIET: Duration = Duration::from_millis(300);

fn signing_key(keypair: &Keypair) -> SigningKey {
    SigningKey::from_keypair(keypair.clone()).unwrap()
}

/// Returns the chat messages that arrive within `QUIET`, as (sender, text).
async fn messages_within_quiet(node: &mut LocalNode) -> Vec<(libp2p::PeerId, Vec<u8>)> {
    let mut got = Vec::new();
    let deadline = tokio::time::Instant::now() + QUIET;
    while let Ok(Some(ev)) = tokio::time::timeout_at(deadline, node.events.recv()).await {
        if let Event::Message { from, data } = ev {
            got.push((from.id, data));
        }
    }
    got
}

fn chat(username: &str, blob: Vec<u8>) -> ChatRequest {
    ChatRequest {
        username: Some(username.into()),
        blob,
    }
}

// ---------------------------------------------------------------- T2, T3: man in the middle

const MITM_TRIES: usize = 20;

/// T2 and T3. Mallory has her own key and tries to pass as Bob, 20 times with fresh keys.
/// A try counts as detected only if all three hold:
/// (a) dialing Bob's PeerId at Mallory's address fails, because Noise proves which key
///     answered (and dialing Bob's PeerId at Bob's address works, as a control);
/// (b) Alice's safety number with Mallory differs from the one with Bob;
/// (c) nothing Mallory sends arrives as coming from Bob: a message Bob signed and Mallory
///     forwards is rejected, and Mallory's own message, sent under the name "bob",
///     arrives with Mallory's PeerId.
#[tokio::test(flavor = "multi_thread")]
async fn t2_mitm_with_another_key_is_detected_20_of_20() {
    let mut detected = 0;
    let mut failures = Vec::new();
    for attempt in 1..=MITM_TRIES {
        let (alice_key, bob_key, mallory_key) = (
            Keypair::generate_ed25519(),
            Keypair::generate_ed25519(),
            Keypair::generate_ed25519(),
        );
        let mut alice = start_local_node_with(alice_key.clone(), Some("alice"), None);
        let bob = start_local_node_with(bob_key.clone(), Some("bob"), None);
        let mallory_port = common::local::free_port();
        let mallory = RawPeer::start(
            mallory_key.clone(),
            Some(common::local::localhost(mallory_port)),
            refuse_files(),
        );
        // Alice's key in a plain swarm, because the node has no "dial this address" call.
        let alice_dialer = RawPeer::start(alice_key.clone(), None, refuse_files());

        // (a)
        let control = alice_dialer.dial(bob.addr(), Some(bob.id)).await;
        let impostor = alice_dialer
            .dial(common::local::localhost(mallory_port), Some(bob.id))
            .await;
        let a = matches!(control, Ok(id) if id == bob.id)
            && matches!(&impostor, Err(DialError::WrongPeerId { obtained, .. }) if *obtained == mallory.id);

        // (b)
        let with_bob = safety_number(&alice_key.public(), &bob_key.public()).unwrap();
        let with_mallory = safety_number(&alice_key.public(), &mallory_key.public()).unwrap();
        let b = with_bob != with_mallory;

        // (c)
        let forwarded = seal_message(&signing_key(&bob_key), &alice.id, b"from bob").unwrap();
        let own = seal_message(&signing_key(&mallory_key), &alice.id, b"i am bob").unwrap();
        let reached = mallory.dial(alice.addr(), Some(alice.id)).await;
        let forwarded_ack = mallory.chat(alice.id, chat("bob", forwarded)).await;
        let own_ack = mallory.chat(alice.id, chat("bob", own)).await;
        let got = messages_within_quiet(&mut alice).await;
        let c = reached.is_ok()
            && matches!(&forwarded_ack, Ok(r) if r.status == AckStatus::Rejected)
            && delivered(&own_ack)
            && got == vec![(mallory.id, b"i am bob".to_vec())]
            && !got.iter().any(|(from, _)| *from == bob.id);

        if a && b && c {
            detected += 1;
        } else {
            failures.push(format!(
                "try {attempt}: (a) {a} control={control:?} impostor={impostor:?}; (b) {b}; \
                 (c) {c} reached={reached:?} forwarded={forwarded_ack:?} own={own_ack:?} got={got:?}"
            ));
        }
    }
    println!("t2: man in the middle detected in {detected} of {MITM_TRIES} tries");
    assert_eq!(detected, MITM_TRIES, "{failures:#?}");
}

/// T3, pinned key. Alice verified Bob by his PeerId (the desktop app keeps verified
/// contacts keyed by PeerId, see app/src-tauri/src/trust.rs). A new node that uses the
/// name "bob" with another key shows up as a different, unverified peer, gets a different
/// safety number, and is refused once Alice's contact list holds only the real Bob.
///
/// The app is a binary crate without a library target, so trust.rs cannot be called from
/// a test without changing the app; this test checks the same rule at the node level.
#[tokio::test(flavor = "multi_thread")]
async fn t3_same_username_with_another_key_is_a_different_unverified_peer() {
    let relay = LocalRelay::start();
    let (alice_key, bob_key, mallory_key) = (
        Keypair::generate_ed25519(),
        Keypair::generate_ed25519(),
        Keypair::generate_ed25519(),
    );
    let mut alice = start_local_node_with(alice_key.clone(), Some("alice"), Some(&relay));
    let bob = start_local_node_with(bob_key.clone(), Some("bob"), Some(&relay));
    let mallory = start_local_node_with(mallory_key.clone(), Some("bob"), Some(&relay));

    send_until_delivered(&bob.node, alice.id, b"hi, bob here", CONNECT_LIMIT)
        .await
        .expect("bob could not reach alice");
    let from_bob = next_event(&mut alice.events, EVENT_LIMIT, |e| match e {
        Event::Message { from, .. } => Some(from.clone()),
        _ => None,
    })
    .await
    .expect("alice got nothing from bob");
    assert_eq!(
        (from_bob.id, from_bob.username.as_deref()),
        (bob.id, Some("bob"))
    );
    // Alice compares safety numbers with Bob and marks his PeerId as verified.
    let verified: HashMap<libp2p::PeerId, String> = [(from_bob.id, "bob".into())].into();

    send_until_delivered(&mallory.node, alice.id, b"hi, bob here", CONNECT_LIMIT)
        .await
        .expect("mallory could not reach alice");
    let from_mallory = next_event(&mut alice.events, EVENT_LIMIT, |e| match e {
        Event::Message { from, .. } => Some(from.clone()),
        _ => None,
    })
    .await
    .expect("alice got nothing from mallory");
    assert_eq!(from_mallory.username.as_deref(), Some("bob"));
    assert_eq!(from_mallory.id, mallory.id);
    assert_ne!(from_mallory.id, bob.id, "the impostor got Bob's PeerId");
    assert!(
        !verified.contains_key(&from_mallory.id),
        "the impostor counts as verified"
    );
    assert_ne!(
        safety_number(&alice_key.public(), &bob_key.public()).unwrap(),
        safety_number(&alice_key.public(), &mallory_key.public()).unwrap(),
    );

    // With Bob as her only contact, Alice refuses the impostor and still accepts Bob.
    alice.node.set_contacts([bob.id]).unwrap();
    assert!(mallory.node.send(alice.id, b"still bob").await.is_err());
    bob.node.send(alice.id, b"real bob").await.unwrap();
    let got = messages_within_quiet(&mut alice).await;
    assert_eq!(got, vec![(bob.id, b"real bob".to_vec())]);
}

// ------------------------------------------------------------------ T4, T5: wire bytes

/// The node gives no way to inject raw bytes, so Carol is a plain libp2p swarm that sends
/// a `ChatRequest` with exactly the blob the test built. It goes through TCP, Noise, yamux
/// and the CBOR codec into the node's real receive path (gate, `open_message`, events).
fn carol_and_alice() -> (Keypair, RawPeer, LocalNode) {
    let carol_key = Keypair::generate_ed25519();
    let carol = RawPeer::start(carol_key.clone(), None, refuse_files());
    let alice = start_local_node_with(Keypair::generate_ed25519(), Some("alice"), None);
    (carol_key, carol, alice)
}

/// T5: the same wire bytes delivered twice give one message. The second copy is
/// acknowledged (so a sender that lost the first ack stops retrying) but not shown again.
#[tokio::test(flavor = "multi_thread")]
async fn t5_same_wire_bytes_twice_give_one_message() {
    let (carol_key, carol, mut alice) = carol_and_alice();
    carol.dial(alice.addr(), Some(alice.id)).await.unwrap();
    let blob = seal_message(&signing_key(&carol_key), &alice.id, b"only once").unwrap();
    for _ in 0..2 {
        let ack = carol.chat(alice.id, chat("carol", blob.clone())).await;
        assert!(delivered(&ack), "{ack:?}");
    }
    let got = messages_within_quiet(&mut alice).await;
    assert_eq!(got, vec![(carol.id, b"only once".to_vec())]);
}

/// T5 across a restart: wire bytes Alice accepted before she restarted must not be
/// shown again after it. The node keeps the msg_ids it has seen in memory only
/// (`runner::Runner::seen`), so a restart forgets them; storage already keeps them
/// across restarts (`storage::messages::tests::replay_protection_survives_restart`), but
/// the node does not use storage yet.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "replay protection is lost when the node restarts: Runner::seen is in memory only until the node uses storage (spec 11); Miro (networking) with Emil (storage)"]
async fn t5_replay_after_restart_gives_no_message() {
    let alice_key = Keypair::generate_ed25519();
    let carol_key = Keypair::generate_ed25519();
    let blob = {
        let alice = start_local_node_with(alice_key.clone(), Some("alice"), None);
        seal_message(&signing_key(&carol_key), &alice.id, b"only once").unwrap()
    };
    for round in ["before the restart", "after the restart"] {
        let mut alice = start_local_node_with(alice_key.clone(), Some("alice"), None);
        let carol = RawPeer::start(carol_key.clone(), None, refuse_files());
        carol.dial(alice.addr(), Some(alice.id)).await.unwrap();
        let ack = carol.chat(alice.id, chat("carol", blob.clone())).await;
        assert!(delivered(&ack), "{round}: {ack:?}");
        let got = messages_within_quiet(&mut alice).await;
        let expected = if round == "before the restart" { 1 } else { 0 };
        assert_eq!(got.len(), expected, "{round}: messages shown: {got:?}");
    }
}

/// T4: changing any single byte of the signed envelope gives no message. Every byte of the
/// envelope is tried, each in a fresh message. The blob's 2-byte length header and its
/// zero padding are not part of the envelope: changing them can only cut the envelope
/// short (rejected as malformed) or leave the signed bytes as they were.
#[tokio::test(flavor = "multi_thread")]
async fn t4_any_changed_byte_gives_no_message() {
    let (carol_key, carol, mut alice) = carol_and_alice();
    carol.dial(alice.addr(), Some(alice.id)).await.unwrap();
    let key = signing_key(&carol_key);
    // Envelopes differ a little in length (CBOR stores small numbers in fewer bytes), so
    // offset k is tried in the first fresh message that is longer than k.
    let (mut tried, mut accepted) = (0, Vec::new());
    for k in 0.. {
        let mut blob = seal_message(&key, &alice.id, b"pay carol 10").unwrap();
        let len = decode_blob(&blob).unwrap().len();
        if k >= len {
            let longer = (0..50).find_map(|_| {
                let b = seal_message(&key, &alice.id, b"pay carol 10").unwrap();
                (decode_blob(&b).unwrap().len() > k).then_some(b)
            });
            match longer {
                Some(b) => blob = b,
                None => break,
            }
        }
        blob[2 + k] ^= 0x01;
        tried += 1;
        let ack = carol.chat(alice.id, chat("carol", blob)).await;
        if delivered(&ack) {
            accepted.push(k);
        }
    }
    let got = messages_within_quiet(&mut alice).await;
    println!(
        "t4: {} of {tried} single-byte changes rejected",
        tried - accepted.len()
    );
    assert!(
        accepted.is_empty(),
        "changed bytes accepted at envelope offsets {accepted:?}"
    );
    assert!(got.is_empty(), "changed messages shown: {got:?}");

    // Control: the same message unchanged is delivered.
    let ack = carol
        .chat(
            alice.id,
            chat(
                "carol",
                seal_message(&key, &alice.id, b"pay carol 10").unwrap(),
            ),
        )
        .await;
    assert!(delivered(&ack));
    let got = messages_within_quiet(&mut alice).await;
    assert_eq!(got, vec![(carol.id, b"pay carol 10".to_vec())]);
}

// ------------------------------------------------------------------------ T6: the gate

/// T6: with a contact list that does not hold the sender, a chat message and a file offer
/// from that stranger are both refused, and nothing reaches the app. Contacts get through.
#[tokio::test(flavor = "multi_thread")]
async fn t6_stranger_chat_and_file_offer_are_refused() {
    let relay = LocalRelay::start();
    let mut alice = start_local_node(&relay);
    let bob = start_local_node(&relay);
    // Make sure the two nodes can reach each other before the gate closes.
    send_until_delivered(&bob.node, alice.id, b"before the gate", CONNECT_LIMIT)
        .await
        .expect("bob could not reach alice");
    messages_within_quiet(&mut alice).await;

    alice.node.set_contacts([]).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("offer.bin");
    std::fs::write(&src, b"unsolicited").unwrap();
    let chat = bob.node.send(alice.id, b"hello stranger").await;
    let offer = bob
        .node
        .offer_file(alice.id, &src, "")
        .await
        .map(|(h, _)| h);
    let mut seen = Vec::new();
    while let Ok(Some(ev)) = tokio::time::timeout(QUIET, alice.events.recv()).await {
        if matches!(ev, Event::Message { .. } | Event::FileOffer { .. }) {
            seen.push(format!("{ev:?}"));
        }
    }
    assert!(chat.is_err(), "alice accepted chat from a stranger");
    assert!(
        offer.is_err(),
        "alice accepted a file offer from a stranger"
    );
    assert!(
        seen.is_empty(),
        "events from a stranger reached the app: {seen:?}"
    );

    // Once Bob is a contact, both go through.
    alice.node.set_contacts([bob.id]).unwrap();
    bob.node.send(alice.id, b"hello contact").await.unwrap();
    assert!(bob.node.offer_file(alice.id, &src, "").await.is_ok());
}

// ------------------------------------------------------------------ T8: file chunks

/// Deterministic bytes that do not repeat within a chunk.
fn test_data(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

fn part_path(dest: &Path) -> std::path::PathBuf {
    let mut p = dest.as_os_str().to_owned();
    p.push(".part");
    p.into()
}

/// Nothing but the source file may be in `dir`: no complete and no partial download.
fn assert_nothing_written(dir: &Path, dest: &Path) {
    assert!(!dest.exists(), "a damaged file reached the target path");
    assert!(!part_path(dest).exists(), "a partial file was left behind");
    let left: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert!(left.is_empty(), "files left in the target folder: {left:?}");
}

const FILE_LEN: usize = 4 * file::CHUNK_SIZE + 1000; // 5 chunks, the last one short

/// T8: Bob offers a file, then the file changes on his disk before Alice downloads it.
/// Bob's node refuses to serve the changed chunk, Alice's download fails, and nothing is
/// left at the target path, not even the chunks that arrived before the changed one.
#[tokio::test(flavor = "multi_thread")]
async fn t8_file_changed_on_senders_disk_is_never_written() {
    let relay = LocalRelay::start();
    let mut alice = start_local_node(&relay);
    let bob = start_local_node(&relay);
    send_until_delivered(&bob.node, alice.id, b"hi", CONNECT_LIMIT)
        .await
        .expect("bob could not reach alice");

    let (src_dir, dest_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let src = src_dir.path().join("report.bin");
    let mut data = test_data(FILE_LEN, 1);
    std::fs::write(&src, &data).unwrap();
    let (hash, _done) = bob.node.offer_file(alice.id, &src, "").await.unwrap();
    next_event(&mut alice.events, EVENT_LIMIT, |e| {
        matches!(e, Event::FileOffer { .. }).then_some(())
    })
    .await
    .expect("alice got no offer");

    // Change one byte in chunk 3; the length stays the same.
    data[3 * file::CHUNK_SIZE + 10] ^= 0xff;
    std::fs::write(&src, &data).unwrap();
    let dest = dest_dir.path().join("report.bin");
    let result = alice.node.accept_file(bob.id, hash, &dest, |_, _| {}).await;
    assert!(result.is_err(), "the changed file was accepted");
    assert_nothing_written(dest_dir.path(), &dest);
}

#[derive(Clone, Copy, Debug)]
enum Attack {
    // Chunk 2 has one changed byte the first time it is asked for, then it is right.
    CorruptOnce,
    // Chunk 2 is changed twice, then the sender refuses.
    CorruptAlways,
    // Chunks 0-1 and 2-3 come in swapped order the first time each is asked for.
    SwapOnce,
    // Chunk 0 is answered with chunk 1 twice, then the sender refuses.
    SwapAlways,
}

/// A malicious sender: offers a real file with a correct, signed chunk list, then serves
/// chunks according to `attack`. Returns how often each chunk was asked for.
async fn malicious_transfer(attack: Attack) -> (Result<(), String>, Vec<u8>, HashMap<u64, u32>) {
    let data = test_data(FILE_LEN, 2);
    let chunks: Vec<Vec<u8>> = data
        .chunks(file::CHUNK_SIZE)
        .map(<[u8]>::to_vec)
        .chain(std::iter::once(Vec::new()).filter(|_| FILE_LEN.is_multiple_of(file::CHUNK_SIZE)))
        .collect();
    let (hash, size, hashes) = file::hash_file(&data[..]).unwrap();
    assert_eq!(hashes.len(), chunks.len());

    let asked: Arc<Mutex<HashMap<u64, u32>>> = Arc::default();
    let counts = asked.clone();
    let list = hashes.concat();
    let server: FileServer = Box::new(move |_, request| match request {
        FileRequest::Chunks { .. } => FileResponse::Chunks(list.clone()),
        FileRequest::Chunk { index, .. } => {
            let n = {
                let mut c = counts.lock().unwrap();
                let n = c.entry(index).or_default();
                *n += 1;
                *n
            };
            let i = index as usize;
            let right = chunks[i].clone();
            let mut bad = right.clone();
            bad[10] ^= 0xff;
            let swapped = || chunks[i ^ 1].clone();
            match (attack, i, n) {
                (Attack::CorruptOnce, 2, 1) => FileResponse::Chunk(bad),
                (Attack::CorruptAlways, 2, 1..=2) => FileResponse::Chunk(bad),
                (Attack::CorruptAlways, 2, _) => FileResponse::Refused,
                (Attack::SwapOnce, 0..=3, 1) => FileResponse::Chunk(swapped()),
                (Attack::SwapAlways, 0, 1..=2) => FileResponse::Chunk(swapped()),
                (Attack::SwapAlways, 0, _) => FileResponse::Refused,
                _ => FileResponse::Chunk(right),
            }
        }
        FileRequest::Done { .. } | FileRequest::Decline { .. } => FileResponse::Ok,
        FileRequest::Offer { .. } => FileResponse::Refused,
    });

    let mallory_key = Keypair::generate_ed25519();
    let mallory = RawPeer::start(mallory_key.clone(), None, server);
    let mut alice = start_local_node_with(Keypair::generate_ed25519(), None, None);
    mallory.dial(alice.addr(), Some(alice.id)).await.unwrap();
    let offer = FileOffer {
        hash,
        name: "data.bin".into(),
        size,
        caption: String::new(),
    };
    let envelope = seal_offer(&signing_key(&mallory_key), &alice.id, &offer).unwrap();
    let response = mallory
        .file(
            alice.id,
            FileRequest::Offer {
                username: None,
                envelope,
            },
        )
        .await;
    assert!(matches!(response, Ok(FileResponse::Ok)), "{response:?}");
    next_event(&mut alice.events, EVENT_LIMIT, |e| {
        matches!(e, Event::FileOffer { .. }).then_some(())
    })
    .await
    .expect("alice got no offer");

    let dest_dir = tempfile::tempdir().unwrap();
    let dest = dest_dir.path().join("data.bin");
    let result = alice
        .node
        .accept_file(mallory.id, hash, &dest, |_, _| {})
        .await
        .map_err(|e| e.to_string());
    let written = match &result {
        Ok(()) => std::fs::read(&dest).unwrap(),
        Err(_) => {
            assert_nothing_written(dest_dir.path(), &dest);
            Vec::new()
        }
    };
    let asked = asked.lock().unwrap().clone();
    assert_eq!(written.is_empty(), result.is_err());
    if result.is_ok() {
        assert_eq!(
            written, data,
            "{attack:?}: the saved file differs from the original"
        );
    }
    (result, written, asked)
}

/// T8: a corrupted chunk is rejected and asked for again; the file that ends up on disk is
/// exactly the original. If the sender never sends the right chunk, nothing is written.
#[tokio::test(flavor = "multi_thread")]
async fn t8_corrupted_chunk_is_rejected() {
    let (result, _, asked) = malicious_transfer(Attack::CorruptOnce).await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(
        asked.get(&2),
        Some(&2),
        "the bad chunk was not asked for again: {asked:?}"
    );

    let (result, _, _) = malicious_transfer(Attack::CorruptAlways).await;
    assert!(result.is_err(), "a download with a bad chunk succeeded");
}

/// T8: chunks served in the wrong order are rejected and asked for again; the file that
/// ends up on disk is exactly the original. If the order is never right, nothing is written.
#[tokio::test(flavor = "multi_thread")]
async fn t8_swapped_chunks_are_rejected() {
    let (result, _, asked) = malicious_transfer(Attack::SwapOnce).await;
    assert!(result.is_ok(), "{result:?}");
    for i in 0..4 {
        assert_eq!(
            asked.get(&i),
            Some(&2),
            "swapped chunk {i} was not asked again: {asked:?}"
        );
    }

    let (result, _, _) = malicious_transfer(Attack::SwapAlways).await;
    assert!(result.is_err(), "a download with swapped chunks succeeded");
}

// ------------------------------------------------------------------- C2 at unit scale

const C2_SIZE: usize = 20 * 1024 * 1024;

/// C2 at small scale: a 20 MB file between two local nodes arrives with the same SHA-256.
/// The full criterion (1 GB, speed against iperf3, resume) is measured in testlab/c2.py.
#[tokio::test(flavor = "multi_thread")]
async fn c2_20_mb_file_arrives_with_the_same_sha256() {
    let relay = LocalRelay::start();
    let mut alice = start_local_node(&relay);
    let bob = start_local_node(&relay);
    send_until_delivered(&bob.node, alice.id, b"hi", CONNECT_LIMIT)
        .await
        .expect("bob could not reach alice");

    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("big.bin");
    let data = test_data(C2_SIZE, 3);
    std::fs::write(&src, &data).unwrap();
    let sent_hash = Sha256::digest(&data);

    let started = Instant::now();
    let (hash, done) = bob.node.offer_file(alice.id, &src, "").await.unwrap();
    next_event(&mut alice.events, EVENT_LIMIT, |e| {
        matches!(e, Event::FileOffer { .. }).then_some(())
    })
    .await
    .expect("alice got no offer");
    let dest = dir.path().join("received.bin");
    alice
        .node
        .accept_file(bob.id, hash, &dest, |_, _| {})
        .await
        .expect("download failed");
    let secs = started.elapsed().as_secs_f64();
    done.await.expect("bob did not see the download finish");

    let received = std::fs::read(&dest).unwrap();
    assert_eq!(received.len(), C2_SIZE);
    assert_eq!(Sha256::digest(&received), sent_hash, "SHA-256 differs");
    println!(
        "c2: 20 MB in {secs:.1} s ({:.1} MB/s), SHA-256 matches",
        C2_SIZE as f64 / 1e6 / secs
    );
}

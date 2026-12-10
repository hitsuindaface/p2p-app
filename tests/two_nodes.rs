//! Two real nodes in one test process.
//!
//! The node always joins the public IPFS DHT, so these tests are ignored in CI.
//! Run them by hand on a machine whose network allows mDNS:
//!
//! ```text
//! cargo test --test two_nodes -- --ignored --nocapture
//! ```

mod common;

use std::time::{Duration, Instant};

// Generous limits for one run. The C1 limits (5 s discovery, 200 ms median
// latency, 19 of 20 runs) are judged over many runs in the lab.
const FIND_LIMIT: Duration = Duration::from_secs(10);
const MESSAGE_LIMIT: Duration = Duration::from_secs(10);

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a LAN-only mode in networking::Config (no DHT bootstrap, no relays)"]
async fn c1_two_nodes_find_each_other_and_chat() {
    let (a, mut a_events) = common::start_node();
    let (b, mut b_events) = common::start_node();
    let (a_id, b_id) = (a.me().id, b.me().id);

    let started = Instant::now();
    let (b_seen_by_a, a_seen_by_b) = tokio::join!(
        common::find_lan_peer(&a, &mut a_events, b_id, FIND_LIMIT),
        common::find_lan_peer(&b, &mut b_events, a_id, FIND_LIMIT),
    );
    let discovery = started.elapsed();
    assert!(
        b_seen_by_a.is_some(),
        "A did not find B on the LAN within {FIND_LIMIT:?}"
    );
    assert!(
        a_seen_by_b.is_some(),
        "B did not find A on the LAN within {FIND_LIMIT:?}"
    );

    let sent = Instant::now();
    tokio::time::timeout(MESSAGE_LIMIT, a.send(b_id, b"hello"))
        .await
        .expect("no acknowledgement from B in time")
        .expect("send from A to B failed");
    let acked = sent.elapsed();

    let left = MESSAGE_LIMIT.saturating_sub(sent.elapsed());
    let data = common::wait_for_message(&mut b_events, a_id, left).await;
    assert_eq!(
        data.as_deref(),
        Some(&b"hello"[..]),
        "B did not get \"hello\" from A within {MESSAGE_LIMIT:?} of sending"
    );

    println!(
        "c1: both found each other in {} ms, send to acknowledgement {} ms",
        discovery.as_millis(),
        acked.as_millis()
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a LAN-only mode in networking::Config (no DHT bootstrap, no relays)"]
async fn file_offer_then_accept() {
    use p2p_app::Event;

    let (a, mut a_events) = common::start_node();
    let (b, mut b_events) = common::start_node();
    let (a_id, b_id) = (a.me().id, b.me().id);
    let found = common::find_lan_peer(&a, &mut a_events, b_id, FIND_LIMIT).await;
    assert!(found.is_some(), "A did not find B on the LAN");

    let dir = tempfile::tempdir().unwrap();
    // More chunks than fit in the window plus a partial one, and an empty file.
    let data: Vec<u8> = (0..1_000_000u32).map(|i| i as u8).collect();
    for (name, bytes) in [("in.bin", &data[..]), ("empty.bin", &[][..])] {
        let src = dir.path().join(name);
        std::fs::write(&src, bytes).unwrap();
        let (hash, done) = a.offer_file(b_id, &src, "hi").await.expect("offer failed");
        let offer = common::wait_for(&mut b_events, MESSAGE_LIMIT, |e| match e {
            Event::FileOffer {
                from,
                hash,
                name,
                size,
                caption,
            } if from.id == a_id => Some((*hash, name.clone(), *size, caption.clone())),
            _ => None,
        })
        .await
        .expect("B got no offer");
        assert_eq!(offer, (hash, name.into(), bytes.len() as u64, "hi".into()));

        let dest = dir.path().join(format!("out-{name}"));
        let mut received = 0;
        b.accept_file(a_id, hash, &dest, |n, _| received = n)
            .await
            .expect("download failed");
        assert_eq!(received, bytes.len() as u64);
        assert_eq!(std::fs::read(&dest).unwrap(), bytes);
        done.await.expect("sender did not see the download finish");
        let sent = common::wait_for(&mut a_events, MESSAGE_LIMIT, |e| match e {
            Event::FileProgress {
                to, sent, total, ..
            } if *to == b_id && sent == total => Some(*sent),
            _ => None,
        })
        .await;
        assert_eq!(sent, Some(bytes.len() as u64));
    }

    // Only the peer the file was offered to may fetch it.
    let src = dir.path().join("in.bin");
    let (hash, done) = a.offer_file(b_id, &src, "").await.unwrap();
    let other = dir.path().join("other.bin");
    assert!(a.accept_file(b_id, hash, &other, |_, _| {}).await.is_err());
    assert!(!other.exists());

    // Declining ends the sender's wait with an error.
    common::wait_for(&mut b_events, MESSAGE_LIMIT, |e| {
        matches!(e, Event::FileOffer { .. }).then_some(())
    })
    .await
    .expect("B got no offer");
    b.decline_file(a_id, hash).await.unwrap();
    assert!(done.await.is_err());

    // A file changed after it was offered is not sent.
    let (hash, _done) = a.offer_file(b_id, &src, "").await.unwrap();
    common::wait_for(&mut b_events, MESSAGE_LIMIT, |e| {
        matches!(e, Event::FileOffer { .. }).then_some(())
    })
    .await
    .expect("B got no offer");
    std::fs::write(&src, b"something private").unwrap();
    let dest = dir.path().join("changed.bin");
    assert!(b.accept_file(a_id, hash, &dest, |_, _| {}).await.is_err());
    assert!(!dest.exists());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a LAN-only mode in networking::Config (no DHT bootstrap, no relays)"]
async fn t6_gate_refuses_peers_that_are_not_contacts() {
    let (a, mut a_events) = common::start_node();
    let (b, mut b_events) = common::start_node();
    let (a_id, b_id) = (a.me().id, b.me().id);
    let found = common::find_lan_peer(&a, &mut a_events, b_id, FIND_LIMIT).await;
    assert!(found.is_some(), "A did not find B on the LAN");

    // B turns the gate on with an empty contact list: A is a stranger.
    b.set_contacts([]).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("in.bin");
    std::fs::write(&src, b"secret").unwrap();
    assert!(
        a.send(b_id, b"hello").await.is_err(),
        "B accepted chat from a stranger"
    );
    assert!(
        a.offer_file(b_id, &src, "").await.is_err(),
        "B accepted a file offer from a stranger"
    );

    // Once A is a contact, both go through.
    b.set_contacts([a_id]).unwrap();
    a.send(b_id, b"hello")
        .await
        .expect("chat from a contact failed");
    let data = common::wait_for_message(&mut b_events, a_id, MESSAGE_LIMIT).await;
    assert_eq!(data.as_deref(), Some(&b"hello"[..]));
    assert!(a.offer_file(b_id, &src, "").await.is_ok());
}

//! T9 and T10 on disk: a profile folder filled the way the desktop app fills it holds none
//! of its secrets in plain text: not the messages, the names, the passphrase, nor the
//! identity's secret key in either of the forms the app has it in memory.
//!
//! Since PR #18 the app keeps its whole profile in the encrypted store. The app is a binary
//! crate, so this test makes the same storage calls as `app/src-tauri/src/commands.rs`:
//! `unlock` (`Store::open`, `import_identity`), `set_name` (`set_username`), `set_verified`
//! (`upsert_contact`, `set_verified`), the import of old verified records (`add_contact`),
//! `set_save_history`, and `remember` (`save`, in both directions). It then closes and opens
//! the store again, as the next app start does, and searches every file in the folder.
//!
//! The command-line chat keeps no profile, so the lab cannot check this.

use std::path::Path;

use libp2p::identity::Keypair;
use p2p_app::crypto::envelope::Kind;
use p2p_app::crypto::identity::Identity;
use p2p_app::networking::protocol::seal_message;
use p2p_app::storage::{Direction, NewMessage, Store};

const PASSPHRASE: &str = "canary-passphrase-correct-horse-9d2e";
const FIRST_NAME: &str = "canary-first-name-9d2e";
const USERNAME: &str = "canary-user-9d2e";
const CONTACT: &str = "canary-contact-9d2e";
const OLD_CONTACT: &str = "canary-old-contact-9d2e";

/// Every byte of every file under `dir`, with the file's name.
fn all_files(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(all_files(&path));
        } else {
            out.push((path.display().to_string(), std::fs::read(&path).unwrap()));
        }
    }
    out
}

fn found(files: &[(String, Vec<u8>)], needle: &[u8]) -> Vec<String> {
    files
        .iter()
        .filter(|(_, bytes)| bytes.windows(needle.len()).any(|w| w == needle))
        .map(|(name, _)| name.clone())
        .collect()
}

#[test]
fn t9_t10_profile_folder_holds_no_plaintext_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path(), PASSPHRASE.as_bytes()).unwrap();
    // unlock on first launch, then set_name.
    let me = store
        .import_identity(Identity::generate(), Some(FIRST_NAME))
        .unwrap();
    store.set_username(Some(USERNAME)).unwrap();
    let secret_protobuf = me.identity.to_bytes().unwrap();
    let secret_raw = me
        .identity
        .swarm_keypair()
        .try_into_ed25519()
        .unwrap()
        .secret()
        .as_ref()
        .to_vec();

    // set_verified, then an old verified record moved in from verified.json.
    let bob_key = Keypair::generate_ed25519();
    let bob = store.upsert_contact(&bob_key.public(), CONTACT).unwrap();
    store.set_verified(&bob, Some(1)).unwrap();
    let old = store
        .add_contact(&Keypair::generate_ed25519().public(), OLD_CONTACT)
        .unwrap();
    store.set_verified(&old, Some(1)).unwrap();

    // set_save_history, then remember: half received with their signed envelopes, half sent
    // without one (the app does not have the envelope of a sent message).
    store.set_save_history(&bob, true).unwrap();
    let bob_signs = Identity::from_keypair(bob_key).unwrap();
    let canaries: Vec<String> = (0..100).map(|i| format!("canary-9d2e-{i:03}")).collect();
    for (i, text) in canaries.iter().enumerate() {
        let (direction, envelope) = if i % 2 == 0 {
            let sealed = seal_message(&bob_signs, &me.identity.peer_id(), text.as_bytes()).unwrap();
            (Direction::In, sealed)
        } else {
            (Direction::Out, Vec::new())
        };
        let msg = NewMessage {
            peer: bob,
            msg_id: [i as u8; 16],
            kind: Kind::Text,
            body: text.clone().into_bytes(),
            sent_at: 0,
            envelope,
        };
        assert!(
            store.save(&msg, direction).unwrap().is_some(),
            "{text} not saved"
        );
    }
    drop(store);

    // The next app start opens the same folder again.
    let store = Store::open(dir.path(), PASSPHRASE.as_bytes()).unwrap();
    assert_eq!(
        store.identity().unwrap().unwrap().username.as_deref(),
        Some(USERNAME)
    );
    drop(store);

    let files = all_files(dir.path());
    assert!(
        files.len() >= 2,
        "expected the config and the database: {files:?}"
    );
    let mut leaks = Vec::new();
    let mut check = |what: &str, needle: &[u8]| {
        let hits = found(&files, needle);
        if !hits.is_empty() {
            leaks.push(format!("{what} in {hits:?}"));
        }
    };
    for c in &canaries {
        check(c, c.as_bytes());
    }
    check("the first username", FIRST_NAME.as_bytes());
    check("the username", USERNAME.as_bytes());
    check("the contact's name", CONTACT.as_bytes());
    check("the old contact's name", OLD_CONTACT.as_bytes());
    check("the passphrase", PASSPHRASE.as_bytes());
    check("the secret key (protobuf)", &secret_protobuf);
    check("the secret key (raw 32 bytes)", &secret_raw);
    check("an unencrypted SQLite header", b"SQLite format 3");
    assert!(leaks.is_empty(), "found in plain text on disk: {leaks:#?}");

    // Positive control: the same search finds a canary that is written in plain text.
    std::fs::write(dir.path().join("control.txt"), &canaries[0]).unwrap();
    assert_eq!(
        found(&all_files(dir.path()), canaries[0].as_bytes()).len(),
        1,
        "the search missed a canary written in plain text"
    );
}

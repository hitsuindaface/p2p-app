# Test strategy

**Owner:** testing and DevOps lead · **Last updated:** 14 December 2026

This page says who tests what, where each kind of test runs, when a pull request
is done, and which test proves each success criterion (C1-C4) and each threat
(T1-T12 in [crypto/threat-model.md](crypto/threat-model.md)).

## 1. Test layers

Every module owner writes unit tests for their own code. The testing lead writes
the tests that cross modules and the tests that run in the lab. The whole team
runs the trials on real machines.

| Layer | What it checks | Who writes it | Where it runs | How to run it |
| --- | --- | --- | --- | --- |
| Unit tests | One function or module, in a `#[cfg(test)] mod tests` inside the source file | Module owner | Every PR, on Windows, Linux and macOS | `cargo test` |
| Property tests | A rule that must hold for any input, with random inputs from `proptest` | Module owner, testing lead | Every PR | `cargo test` |
| Integration tests | Real nodes in one test process, files in `tests/`. `tests/local_nodes.rs` connects them through a relay on 127.0.0.1 and plays the attacker with a plain libp2p swarm, so it needs no mDNS and no internet | Testing lead | Every PR, on Windows, Linux and macOS. Tests that need mDNS or the internet, and tests that show a known bug, are `#[ignore]`d with the reason and the owner | `cargo test` and `cargo test -- --ignored` |
| Desktop app checks | The app in `app/` builds: TypeScript type check and Vite build, then format, lint and tests of `app/src-tauri` | App owner | Every PR, on Windows, Linux and macOS | `cargo xtask check-app` (also part of `cargo xtask check`) |
| Lab tests | Fresh nodes in Docker containers on a private network, with `tc netem` to limit the link | Testing lead | Nightly on GitHub Actions, and by hand | `bash testlab/smoke.sh`, `python3 testlab/c1.py`, `python3 testlab/c2.py`, `python3 testlab/leak.py` (see [testlab/README.md](../testlab/README.md)) |
| Fuzzing | Random bytes into every parser of network input; the only rule is "no crash" | Testing lead, with Alexander | 1 hour nightly, split across the targets ([`fuzz.yml`](../.github/workflows/fuzz.yml)). Not on pull requests yet | `bash fuzz/run.sh` (see [fuzz/README.md](../fuzz/README.md)) |
| Manual real-world tests | Three laptops (Windows, macOS, Linux) on one LAN, peers in two different homes, and the user test | Whole team | Planned dates: 5-7 Dec, 23 Dec-3 Jan, 4-8 Jan | The protocols and result tables: [results/c1-laptops.md](results/c1-laptops.md) (with `testlab/c1_laptop.py`), [results/c4-homes.md](results/c4-homes.md), [user-test.md](user-test.md) (with `testlab/sus.py`) |

`cargo xtask check` runs format, lint and all tests that are not ignored, first
for the root workspace and then for the desktop app (`npm ci`, `npm run build`,
and format, lint and tests in `app/src-tauri`). The app is its own Cargo
project, so plain `cargo test` in the repo root does not test it. CI runs
the same command ([`.github/workflows/ci.yml`](../.github/workflows/ci.yml)).
The nightly lab is [`.github/workflows/lab.yml`](../.github/workflows/lab.yml)
and the nightly fuzzing is [`.github/workflows/fuzz.yml`](../.github/workflows/fuzz.yml).
Scheduled runs only use `main`, so they always test reviewed code. All results
so far are collected in [results.md](results.md).

## 2. When a pull request is done

- New code has tests. A bug fix has a test that failed before the fix.
- `cargo xtask check` passes on your machine. It covers the desktop app too, so
  it needs Node.js; `cargo xtask doctor` tells you if it is missing.
- CI is green on all three systems.
- One teammate has approved it.

## 3. Test names

A test that proves a success criterion or a threat starts with its ID in lower
case: `c1_two_nodes_find_each_other_and_chat`, `t7_decode_blob_never_panics`.
Then `cargo test c1_` runs everything for criterion 1, and a search for `t7_`
finds the evidence for threat T7. Older tests that match a row in the table
below by meaning keep their names; the table lists them.

## 4. How each criterion is read

A run is one try. A criterion passes when enough runs pass.

- **C1.** A run passes when both nodes start from empty data, each finds the
  other within 5 s, and the median send-to-acknowledgement time of 50 messages
  is under 200 ms. At least 19 of 20 runs must pass.
- **C2.** A run passes when a 1 GB file arrives with the same hash, at least half
  as fast as `iperf3` measured on the same link. 10 of 10 runs. Resume: kill the
  receiver at a random moment; the first chunk asked for after the restart is the
  one after the last verified chunk, and the final hash matches. 10 of 10 runs.
  The lab limits the link speed with `netem rate`; the report states which speed.
- **C3.** 0 of 100 canary strings found in the packet capture or the files on
  disk. A positive control in the same capture, the same 100 canaries sent in
  plain text with `nc`, must find 100 of 100; it replaces a plain-text build of
  the app, so no product code has to change for the test. A
  man-in-the-middle with another key is detected in 20 of 20 tries. One hour of
  fuzzing without a crash.
- **C4.** Two peers in two different homes connect within 30 s in at least 8 of
  10 tries. Direct and relayed connections are counted separately. Five users
  each add a contact, verify it and send a file in under 3 minutes, and their
  average SUS score is 68 or higher.

## 5. Traceability

Status: **covered** means an automated test proves it today. **partly** means
some of it is tested. **missing** means no test yet. **manual** means only a
person can test it.

Note: since pull request #16 the chat sends signed envelopes (a 4096-byte blob
from `networking::protocol`), and file transfer exists with signed offers and
checked chunks. So T4, T5, T6 and T8 are now tested end to end with real nodes
in `tests/local_nodes.rs`. Since pull request #18 the desktop app keeps its
whole profile (identity, contacts, verified peers, history) in the encrypted
database; the command-line chat used in the lab still keeps no profile. **covered (unit)** means only unit tests prove it;
**covered (lab)** means a lab script proves it every night.

| ID | What proves it | Tests that exist today | Status |
| --- | --- | --- | --- |
| C1 | Lab script: 20 fresh container pairs, discovery time and median latency of 50 messages. Then three real laptops. | `testlab/c1.py` (20 fresh runs in the lab, nightly), `testlab/smoke.sh` (one run, nightly), `two_nodes::c1_two_nodes_find_each_other_and_chat` (ignored: needs mDNS and joins the public DHT). Laptops: `testlab/c1_laptop.py` and the protocol in [results/c1-laptops.md](results/c1-laptops.md), not done yet. | partly |
| C2 | Lab script: 10 transfers of 1 GB under `netem rate`, hash check, `iperf3` baseline, random kill and resume. | `local_nodes::c2_20_mb_file_arrives_with_the_same_sha256` (every PR), `testlab/c2.py` (256 MB x 3 nightly, 1 GB x 10 by hand). Resume after a restart is not supported yet, so the resume part fails (see [results.md](results.md)). | partly |
| C3 | Leak test (canaries, see T1, T11, T9), man-in-the-middle (T2, T3), 1 hour `cargo-fuzz` (T7). | See T1, T2, T3, T7, T9, T11. | partly |
| C4 | Home-to-home trials (10 tries per pair, direct and relay counted apart), user test with SUS. | Protocols: [results/c4-homes.md](results/c4-homes.md), [user-test.md](user-test.md), scoring with `testlab/sus.py`. Lab NAT simulation is optional and is not evidence for C4. | manual |
| T1 | Packet capture during a session holds none of 100 canary strings; a plain-text control in the same capture finds all 100. | `testlab/leak.py` (nightly): 100 canary messages and a canary file, every TCP stream and UDP packet searched. | covered (lab) |
| T2 | MiM peer with a substituted key is detected in 20 of 20 tries. Users compare safety numbers. | `local_nodes::t2_mitm_with_another_key_is_detected_20_of_20` (dialing Bob's PeerId at Mallory's address fails, safety numbers differ, nothing arrives as Bob), `safety_number::tests::symmetric`, `safety_number::tests::differs_for_different_peers`, `safety_number::tests::matches_reference_vector`, `safety_number::tests::rsa_key_is_an_error_not_a_panic`. Comparing safety numbers is part of the user test. | covered |
| T3 | Node refuses a known contact whose key changed. Envelope sender must match the connection's PeerId. | `local_nodes::t3_same_username_with_another_key_is_a_different_unverified_peer`, `local_nodes::t2_mitm_with_another_key_is_detected_20_of_20` (a message Bob signed, forwarded by Mallory, is rejected), `networking::protocol::tests::blob_from_another_peer_is_rejected`, `envelope::tests::check4_rejects_wrong_sender`, `envelope::tests::check4_rejects_garbage_sender_key`, `envelope::tests::check4_rejects_rsa_sender`, `crypto::identity::tests::peer_id_matches_public_key`. The desktop app's warning for a look-alike name (`app/src-tauri/src/trust.rs`) is not tested: the app has no library target, so its code cannot be called from a test. | partly |
| T4 | A changed envelope is rejected. | `local_nodes::t4_any_changed_byte_gives_no_message` (every byte of a real message changed in turn, sent to a real node), `envelope::tests::check6_rejects_tampered_body`, `envelope::tests::check6_rejects_tampered_signature`, `envelope::tests::check6_rejects_signature_by_another_key`, `envelope::tests::check6_rejects_signature_without_domain_separator`, `envelope::tests::any_single_byte_change_is_rejected`, `networking::protocol::tests::tampered_text_is_rejected`, `networking::protocol::tests::tampered_offer_is_rejected` | covered |
| T5 | A replayed envelope is rejected. | `local_nodes::t5_same_wire_bytes_twice_give_one_message`, `envelope::tests::check7_rejects_replay_with_its_msg_id`, `envelope::tests::rejected_message_does_not_mark_msg_id_as_seen`, `envelope::tests::same_msg_id_from_different_senders_is_not_a_replay`, `envelope::tests::msg_ids_are_unique`, `networking::protocol::tests::replayed_offer_is_rejected`, `storage::messages::tests::replay_protection_survives_restart`, `storage::messages::tests::replay_is_detected_even_when_not_saving`, `storage::messages::tests::delete_history_keeps_replay_protection`. `local_nodes::t5_replay_after_restart_gives_no_message` is ignored: the node forgets seen messages when it restarts. | partly |
| T6 | Unknown peers can only send contact requests. | `local_nodes::t6_stranger_chat_and_file_offer_are_refused`, `gate::tests::unknown_peers_can_only_send_contact_requests`, `gate::tests::blocked_peers_can_use_nothing`, `gate::tests::trusted_peers_can_use_everything`. The contact request protocol is not built yet, so nothing tests that strangers can still send one. The gate is tested at node level only: the app never calls `set_contacts`, so the gate is off in the app (neither the desktop app nor the command-line chat calls `Node::set_contacts`, so in the real app strangers can still send messages and files); Viktor and Emil. | partly |
| T7 | Malformed input is rejected without a crash; 1 hour of fuzzing. | 7 `cargo-fuzz` targets in `fuzz/` (nightly, 1 hour), `envelope::tests::check1_rejects_wire_over_limit`, `envelope::tests::check2_*` (3 tests), `envelope::tests::check3_rejects_wrong_version`, `envelope::tests::check5_*` (2 tests), `envelope::tests::checks_run_in_spec_order`, `envelope::tests::open_never_panics`, `protocol_props::t7_*` (3 tests), `networking::protocol::tests::wrong_size_or_garbage_blob_is_rejected`, `crypto::identity::tests::garbage_bytes_are_rejected`, `networking::identity::tests::decode`. Covered once the first nightly hour has passed without a crash. | partly |
| T8 | A corrupted or swapped chunk is never written to disk. | `local_nodes::t8_corrupted_chunk_is_rejected`, `local_nodes::t8_swapped_chunks_are_rejected`, `local_nodes::t8_file_changed_on_senders_disk_is_never_written`, the unit tests in `crypto::file::tests` | covered |
| T9 | Canary strings are not found in the database file. | `storage::messages::tests::database_file_contains_no_plaintext` (100 canary messages, the username and a contact name are not on disk in plain text), `storage::tests::wrong_key_is_refused`, `kdf::tests::matches_reference_vector` (the database key), `profile_on_disk::t9_t10_profile_folder_holds_no_plaintext_secrets` (a profile folder filled with the same storage calls the desktop app makes: 100 canary messages in both directions, two usernames, two contact names; the folder is opened a second time and then searched, with a positive control). `testlab/leak.py` also searches the node's profile folder, but skips it while the command-line chat keeps no profile. | covered (unit) |
| T10 | The identity key is stored only inside the encrypted database and wiped after use. | `crypto::identity::tests::save_and_load_gives_same_identity`, `crypto::identity::tests::loaded_identity_can_still_sign`, `crypto::identity::tests::garbage_bytes_are_rejected`, `storage::identity::tests::identity_is_created_once_and_then_reused` (the key is stored in the encrypted database), `profile_on_disk::t9_t10_profile_folder_holds_no_plaintext_secrets` (neither encoding of the secret key, nor the passphrase, is in the profile folder). Since pull request #18 the app moves an old plain key file into the database and deletes it. Wiping from memory uses `zeroize` (passphrase, database key, stored key bytes) but no test proves it. | partly |
| T11 | No secrets or message bodies in logs. | `testlab/leak.py` (nightly) searches both nodes' logs for the 101 canaries. It finds none, but the node logs almost nothing yet (a few `[node]` lines, no tracing output), so this passes only partly and code review still matters. | partly |
| T12 | Argon2id with expensive parameters; minimum passphrase length. | `kdf::tests::matches_reference_vector` pins Argon2id with m = 64 MiB, t = 3, p = 1. The desktop app refuses a new passphrase shorter than 8 characters (pull request #18): `commands::tests::new_passphrases_have_a_minimum_length` in `app/src-tauri`, run by `cargo xtask check`. | covered (unit) |

Test paths are relative to the crate: `envelope::tests::...` is
`crypto::envelope::tests::...`, and `two_nodes::` and `protocol_props::` are
files in `tests/`. List every test with `cargo test -- --list`.

# Protocol Specification

**Owner:** Alexander Liberman · **Version:** 0.1 (draft) · **Last updated:** 18 November 2026
Status: Describes the Meeting 3 scope (LAN only). Threat IDs (T1-T12) refer to `threat-model.md`.

## 1. Overview

Each user has a long-term Ed25519 identity key. Peers find each other on the LAN with mDNS, connect over TCP, and authenticate and encrypt the connection with Noise (via libp2p). On top of that channel, three application protocols carry contact requests, chat messages and file transfers. Every chat message is wrapped in a signed envelope.

| Layer | Choice |
| --- | --- |
| Identity | Ed25519 key pair; PeerId = libp2p identity derived from the public key |
| Discovery | mDNS (`libp2p-mdns`) |
| Transport | TCP |
| Secure channel | Noise XX (`/noise`), X255119 + ChaCha20-Poly1305 + SHA-256 |
| Multiplexing | Yamux |
| Application protocols | `/p2pmsg/contact/1.0.0`, `/p2pmsg/chat/1.0.0`, `p2pmsg/file/1.0.0` |
| Serialization | CBOR (`serde` + `ciborium`), canonical encoding |

QUIC is not used in v0.1 (libp2p QUIC uses TLS 1.3 instead of Noise, which would change the analysis). (TODO: Ask)

## 2. Identity

- Generated on first launch with the OS random number generator.
- The private key never leaves the device and is stored encrypted (Section 7).
- A contact is identified by their PeerId. A new key is therefore a new, unknown peer, never a silent update to an existing contact.

## 3. Connection gating (T3, T6)

After the Noise hanshake, the receiving node looks up the remote PeerId:

| Remote peer | Allowed protocols |
| --- | --- |
| Trusted contact | contact, chat, file |
| Unknown | contact only |
| Blocked | none; connection closed |

Implemented as `Node::set_contacts`: once the app passes its contact list, chat and file requests from anyone else are refused (`Ack Rejected` / `Refused`). Until it is first called the gate is open. The contact protocol and a separate blocked list are not implemented yet, so an unknown peer currently gets nothing rather than "contact only".

If an unknown peer's contact request uses the display name of an existing contact, the client shows a warning ("this may be someone pretending to be Alice").

## 4. Contact requests: `/p2pmsg/contact/1.0.0`

Request: `{ version: 1, display_name: string (≤ 64 bytes), note: string (≤ 256 bytes) }`
Response: `{ accepted: bool }`

The user must accept a request manually. Accepting stores the PeerId as a contact with `verified = false` until safety numbers are compared.

## 5. Safety numbers (T2)

For each party:
    `fp = SHA-512("p2pmsg-fingerprint-v1" || public_key_bytes)[0..30]`
Split `fp` into six 5-byte chunks; each chunk, read as a big-endian integer mod 100000, gives a 5-digit group, so each party has 30 digits. The safety number is the two 30-digit strings contatenated, the one from the lexicographically smaller public key first, so both sides display the same 60 digits. The QR code encodes `0x01 || fp_a || fp_b`.

Marking a contact verified sets `verified = true` locally.

## 6. Chat messages: `/p2pmsg/chat/1.0.0`

Request/response protocol: the sender sends one `Envelope`, the receiver replies with an `Ack`.

### Envelope

| Field | Type | Notes |
| --- | --- | --- |
| `version` | u8 | 1 |
| `msg_id` | 16 bytes | random |
| `sender` | PeerId bytes | |
| `recipient` | PeerId bytes | prevents a message being forwarded to someone else |
| `timestamp` | u64 | Unix milliseconds; for display only, not trusted |
| `kind` | enum | `Text`, `FileOffer`, `Receipt` |
| `body` | bytes | ≤ 64 KiB |
| `signature` | 64 bytes | Ed25519 |

Signature input: `"p2pmsg-envelope-v1" || CBOR(all fields except signature)`.

### On the wire

The CBOR-encoded `Envelope` is padded into a blob of exactly 4096 bytes (u16 length, envelope, zero padding), so every chat message has the same size on the wire and its length is hidden from anyone watching the connection. The envelope adds at most 300 bytes (`MAX_OVERHEAD`, worst case measured at 283), which leaves 3794 bytes of text (`networking::protocol::MAX_PAYLOAD`). The blob protocol is `/p2penis/chat/2`; the `Ack` is `{ msg_id: optional 16 bytes, status: Delivered | Rejected }`.

Signing is extra to Noise: it gives proof of authorship that survives storage and export (verifiable abuse reports) and prepares for later relayed or offline delivery.

### Receiver checks, in order (T4, T5, T7)

1. Raw message ≤ 72 KiB, otherwise drop before encoding
2. Decodes as a valid CBOR `Envelope`.
3. `version == 1`.
4. `sender` equals the authenticated remote PeerId of this connection.
5. `recipient` equals our own PeerId.
6. Signature verifies against `sender`'s public key.
7. `msg_id` not seen before from this sender.

Failure at any step: drop the message, log the step number (never the content), and reply `Ack { msg_id, status: Rejected }` if a `msg_id` could be read. Success: store, then reply `Ack { msg_id, status: Delivered }`.

Exception: a duplicate `msg_id` (check 7) means the sender retried after a lost Ack. Reply `Ack { msg_id, status: Delivered }` and do not store the message again. This is safe because check 7 runs after the signature check, so the `msg_id` is authenticated.

## 7. File transfer: `/p2penis/file/2` (T8)

Code: `crypto::file` (hashing and checks), `networking::protocol` (offer envelope), `networking::node` (download).

**File id.** A file is split into 64 KiB chunks, always `size / 65536 + 1` of them (the last may be empty). Its id is `BLAKE3(h_0 || h_1 || … || h_n)` with `h_i = BLAKE3(chunk_i)`. The id pins the content and order of every chunk, so the receiver can check each chunk on arrival without trusting anything the sender says later.

1. **Offer.** The sender sends `FileRequest::Offer { username, envelope }`. The envelope is a signed `Kind::FileOffer` envelope (§6) whose body is CBOR `{ hash: file id, name, size, caption }`. The receiver runs all seven receive checks (sharing the replay set with chat), then checks name ≤ 255 bytes and caption ≤ the chat text limit. Failure: `Refused`, and the failed check number is logged.
2. **Accept or decline** in the UI. On accept, the receiver asks for the chunk list: `Chunks { hash }` → 32 bytes per chunk. It must have exactly `chunk_count(size)` entries and hash to the offered id, otherwise it is asked again until the transfer gives up.
3. **Chunks.** `Chunk { hash, index }` → data, up to 8 in flight. A chunk is written only if its length is exactly what `size` gives for that index and its BLAKE3 hash equals entry `index` of the verified list (`file::check_chunk`). Anything else is discarded and asked for again.
4. **Finish.** Chunks are written to `<dest>.part`; it is renamed to the destination only once every chunk passed step 3, and deleted on failure. The receiver then sends `Done { hash }`.
5. **Sender side.** A file is only served to the peer it was offered to, and a chunk whose content changed on disk since the offer is never sent.
6. **Retries.** Each request is retried until 180 s pass with no progress. There is no resume after the app restarts.

File names come from the peer and are only a suggestion: `safe_file_name` keeps the last path part, removes control and text-direction characters, and avoids names Windows rejects or that hide the file.

## 8. Local storage keys (T9, T10, T12)

    `db_key = Argon2id(passphrase, salt, m = 64 MiB, t = 3, p = 1, output = 32 bytes)`

- The salt (16 random bytes) and parameters are stored unencrypted in `config.json`.
- `db_key` is the raw SQLCipher key. The identity private key is stored inside the encrypted database.
- Keys are wiped from memory with `zeroize` when no longer needed.

## 9. Limits

| Item | Limit |
| --- | --- |
| Envelope body | 64 KiB (chat text: 3794 bytes, see §6 "On the wire") |
| Chat blob on the wire | exactly 4096 bytes |
| Raw message before decoding | 72 KiB |
| Display name / note | 64 / 256 bytes |
| File chunk | 64 KiB |
| Chunk requests in flight | 8 |
| Pending contact requests per peer | 1 |

## 10. Versioning

Protocol IDs carry a version (`/1.0.0`). A breaking change gets a new ID; both versions can run side by side during a transition. Envelopes with an unknown version are rejected.

## 11. Open questions

- Should `Receipt` messages be signed envelopes or plain acks?
- Do we need clock-skew limits on `timestamp`, or is display-only enough?
- The replay set (check 7) is kept in memory, so it is lost on restart and grows without bound. Proposal: a `UNIQUE (sender, msg_id)` constraint on the messages table, with the in-memory set as a cache.
- ~~Chunk hashes come from the sender at transfer time~~ Resolved: the file id is the hash of the full chunk list, which is fetched and checked before any chunk (§7).

-- Schema version 1. Never edit this file after it has shipped:
-- add schema_v2.sql to MIGRATIONS in schema.rs instead.
-- Spec references (§n) point to docs/crypto/protocol-spec.md.

-- One row: this device's identity
CREATE TABLE identity (
    id          INTEGER PRIMARY KEY CHECK (id = 1),
    keypair     BLOB NOT NULL,
    username    TEXT, 
    created_at  INTEGER NOT NULL 
);

CREATE TABLE contacts (
    peer_id      BLOB PRIMARY KEY,
    public_key   BLOB NOT NULL,
    display_name TEXT NOT NULL,
    verified     INTEGER NOT NULL DEFAULT 0,
    save_history INTEGER CHECK (save_history IN (0, 1)),
    added_at     INTEGER NOT NULL,
    verified_at  INTEGER
);

-- Pending contact requests, max one per peer 
CREATE TABLE contact_requests (
    peer_id      BLOB PRIMARY KEY,
    direction    TEXT NOT NULL CHECK (direction IN ('in', 'out')),
    display_name TEXT NOT NULL,
    note         TEXT NOT NULL,
    created_at   INTEGER NOT NULL
);

-- Chat history, both directions. Only for contacts with save_history = 1.
CREATE TABLE messages (
    id           INTEGER PRIMARY KEY,
    peer_id      BLOB NOT NULL REFERENCES contacts(peer_id) ON DELETE CASCADE,
    direction    TEXT NOT NULL CHECK (direction IN ('in', 'out')),
    msg_id       BLOB NOT NULL,
    kind         TEXT NOT NULL CHECK (kind IN ('text', 'file_offer', 'receipt')),
    body         BLOB NOT NULL,
    sent_at      INTEGER NOT NULL,
    stored_at    INTEGER NOT NULL,
    status       TEXT NOT NULL CHECK (status IN ('received', 'sending', 'delivered', 'rejected', 'failed')),
    envelope     BLOB NOT NULL,
    UNIQUE (peer_id, direction, msg_id)
);
CREATE INDEX messages_by_chat ON messages (peer_id, stored_at);

CREATE TABLE seen_msg_ids (
    peer_id  BLOB NOT NULL,
    msg_id   BLOB NOT NULL,
    seen_at  INTEGER NOT NULL,
    PRIMARY KEY (peer_id, msg_id)
) WITHOUT ROWID;

CREATE TABLE file_transfers (
    file_id      BLOB PRIMARY KEY,
    peer_id      BLOB NOT NULL REFERENCES contacts(peer_id) ON DELETE CASCADE,
    direction    TEXT NOT NULL CHECK (direction IN ('in', 'out')),
    offer_msg_id BLOB NOT NULL,
    name         TEXT NOT NULL,
    size         INTEGER NOT NULL,
    chunk_size   INTEGER NOT NULL,   
    file_hash    BLOB NOT NULL,      
    status       TEXT NOT NULL CHECK (status IN ('offered', 'accepted', 'declined', 'complete', 'failed')),
    local_path   TEXT,               
    created_at   INTEGER NOT NULL
);

CREATE TABLE file_chunks (
    file_id  BLOB NOT NULL REFERENCES file_transfers(file_id) ON DELETE CASCADE,
    idx      INTEGER NOT NULL,
    PRIMARY KEY (file_id, idx)
);

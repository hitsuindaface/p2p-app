-- Schema version 2. Never edit this file after it has shipped.

-- Relays the node registers with, as multiaddrs without /p2p. Seeded with the default relay;
-- users add and remove their own.
CREATE TABLE relays (
    addr      TEXT PRIMARY KEY,
    added_at  INTEGER NOT NULL
);
INSERT INTO relays (addr, added_at) VALUES ('/dns4/p2p.luddes.dev/tcp/47802', 0);

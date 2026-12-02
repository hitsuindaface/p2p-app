use libp2p::PeerId;
use rusqlite::{Row, params};

use super::error::StorageError;
use super::{Store, now_ms};
use crate::crypto::envelope::Kind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    In,
    Out,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Received,
    Sending,
    Delivered,
    Rejected,
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NewMessage {
    /// The other side of the chat.
    pub peer: PeerId,
    pub msg_id: [u8; 16],
    pub kind: Kind,
    pub body: Vec<u8>,
    /// Display only, not trusted.
    pub sent_at: u64,
    pub envelope: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub id: i64,
    pub peer: PeerId,
    pub direction: Direction,
    pub msg_id: [u8; 16],
    pub kind: Kind,
    pub body: Vec<u8>,
    pub sent_at: u64,
    pub stored_at: i64,
    pub status: Status,
    pub envelope: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Received {
    Saved(i64),
    NotSaved,
    Duplicate,
}

const COLUMNS: &str =
    "id, peer_id, direction, msg_id, kind, body, sent_at, stored_at, status, envelope";

impl Store {
    pub fn receive(&self, msg: &NewMessage) -> Result<Received, StorageError> {
        let tx = self.conn.unchecked_transaction()?;
        let new = tx.execute(
            "INSERT INTO seen_msg_ids (peer_id, msg_id, seen_at) VALUES (?1, ?2, ?3)
             ON CONFLICT DO NOTHING",
            params![msg.peer.to_bytes(), msg.msg_id, now_ms()],
        )? == 1;
        let result = if !new {
            Received::Duplicate
        } else {
            match self.save(msg, Direction::In)? {
                Some(id) => Received::Saved(id),
                None => Received::NotSaved,
            }
        };
        tx.commit()?;
        Ok(result)
    }

    /// Writes nothing and returns `None` unless the user said yes.
    pub fn save(
        &self,
        msg: &NewMessage,
        direction: Direction,
    ) -> Result<Option<i64>, StorageError> {
        if self.save_history(&msg.peer)? != Some(true) {
            return Ok(None);
        }
        let status = match direction {
            Direction::In => Status::Received,
            Direction::Out => Status::Sending,
        };
        let peer = msg.peer.to_bytes();
        self.conn.execute(
            "INSERT INTO messages
                 (peer_id, direction, msg_id, kind, body, sent_at, stored_at, status, envelope)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT (peer_id, direction, msg_id) DO NOTHING",
            params![
                peer,
                direction_str(direction),
                msg.msg_id,
                kind_str(msg.kind),
                msg.body,
                i64::try_from(msg.sent_at).unwrap_or(i64::MAX),
                now_ms(),
                status_str(status),
                msg.envelope,
            ],
        )?;
        let id = self.conn.query_row(
            "SELECT id FROM messages WHERE peer_id = ?1 AND direction = ?2 AND msg_id = ?3",
            params![peer, direction_str(direction), msg.msg_id],
            |r| r.get(0),
        )?;
        Ok(Some(id))
    }

    pub fn set_status(
        &self,
        peer: &PeerId,
        msg_id: &[u8; 16],
        status: Status,
    ) -> Result<bool, StorageError> {
        let n = self.conn.execute(
            "UPDATE messages SET status = ?1
             WHERE peer_id = ?2 AND direction = 'out' AND msg_id = ?3",
            params![status_str(status), peer.to_bytes(), msg_id],
        )?;
        Ok(n > 0)
    }

    /// Oldest first. Pass the first message of a page as `before` to get the page before it.
    pub fn history(
        &self,
        peer: &PeerId,
        before: Option<&Message>,
        limit: u32,
    ) -> Result<Vec<Message>, StorageError> {
        let (stored_at, id) = before.map_or((i64::MAX, i64::MAX), |m| (m.stored_at, m.id));
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM messages
             WHERE peer_id = ?1 AND (stored_at, id) < (?2, ?3)
             ORDER BY stored_at DESC, id DESC
             LIMIT ?4"
        ))?;
        let rows = stmt.query_map(
            params![peer.to_bytes(), stored_at, id, limit],
            RawMessage::from_row,
        )?;
        let mut out = rows
            .map(|r| RawMessage::decode(r?))
            .collect::<Result<Vec<_>, _>>()?;
        out.reverse();
        Ok(out)
    }

    pub fn delete_history(&self, peer: &PeerId) -> Result<usize, StorageError> {
        Ok(self
            .conn
            .execute("DELETE FROM messages WHERE peer_id = ?1", [peer.to_bytes()])?)
    }
}

fn direction_str(d: Direction) -> &'static str {
    match d {
        Direction::In => "in",
        Direction::Out => "out",
    }
}

fn kind_str(k: Kind) -> &'static str {
    match k {
        Kind::Text => "text",
        Kind::FileOffer => "file_offer",
        Kind::Receipt => "receipt",
    }
}

fn status_str(s: Status) -> &'static str {
    match s {
        Status::Received => "received",
        Status::Sending => "sending",
        Status::Delivered => "delivered",
        Status::Rejected => "rejected",
        Status::Failed => "failed",
    }
}

struct RawMessage {
    id: i64,
    peer_id: Vec<u8>,
    direction: String,
    msg_id: Vec<u8>,
    kind: String,
    body: Vec<u8>,
    sent_at: i64,
    stored_at: i64,
    status: String,
    envelope: Vec<u8>,
}

impl RawMessage {
    fn from_row(r: &Row) -> rusqlite::Result<Self> {
        Ok(RawMessage {
            id: r.get(0)?,
            peer_id: r.get(1)?,
            direction: r.get(2)?,
            msg_id: r.get(3)?,
            kind: r.get(4)?,
            body: r.get(5)?,
            sent_at: r.get(6)?,
            stored_at: r.get(7)?,
            status: r.get(8)?,
            envelope: r.get(9)?,
        })
    }

    fn decode(self) -> Result<Message, StorageError> {
        let bad = || StorageError::Corrupt("message");
        Ok(Message {
            id: self.id,
            peer: PeerId::from_bytes(&self.peer_id).map_err(|_| bad())?,
            direction: match self.direction.as_str() {
                "in" => Direction::In,
                "out" => Direction::Out,
                _ => return Err(bad()),
            },
            msg_id: self.msg_id.try_into().map_err(|_| bad())?,
            kind: match self.kind.as_str() {
                "text" => Kind::Text,
                "file_offer" => Kind::FileOffer,
                "receipt" => Kind::Receipt,
                _ => return Err(bad()),
            },
            body: self.body,
            sent_at: u64::try_from(self.sent_at).unwrap_or(0),
            stored_at: self.stored_at,
            status: match self.status.as_str() {
                "received" => Status::Received,
                "sending" => Status::Sending,
                "delivered" => Status::Delivered,
                "rejected" => Status::Rejected,
                "failed" => Status::Failed,
                _ => return Err(bad()),
            },
            envelope: self.envelope,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::DB_FILE;
    use super::super::contacts::tests::key;
    use super::super::test_util;
    use super::*;

    fn contact(store: &Store, save: Option<bool>) -> PeerId {
        let id = store.upsert_contact(&key(), "Bob").unwrap();
        if let Some(s) = save {
            store.set_save_history(&id, s).unwrap();
        }
        id
    }

    fn msg(peer: PeerId, text: &str) -> NewMessage {
        NewMessage {
            peer,
            msg_id: rand::random(),
            kind: Kind::Text,
            body: text.as_bytes().to_vec(),
            sent_at: 1_700_000_000_000,
            envelope: vec![1, 2, 3],
        }
    }

    #[test]
    fn saved_when_user_said_yes() {
        let (_dir, store) = test_util::store();
        let bob = contact(&store, Some(true));
        let m = msg(bob, "hi");
        let Received::Saved(id) = store.receive(&m).unwrap() else {
            panic!("not saved")
        };
        let [stored] = &store.history(&bob, None, 10).unwrap()[..] else {
            panic!("expected one message")
        };
        assert_eq!(stored.id, id);
        assert_eq!(stored.body, b"hi");
        assert_eq!(stored.msg_id, m.msg_id);
        assert_eq!(stored.direction, Direction::In);
        assert_eq!(stored.status, Status::Received);
        assert_eq!(stored.envelope, m.envelope);
    }

    #[test]
    fn nothing_saved_when_user_said_no_or_has_not_answered() {
        let (_dir, store) = test_util::store();
        for answer in [Some(false), None] {
            let bob = contact(&store, answer);
            assert_eq!(
                store.receive(&msg(bob, "secret")).unwrap(),
                Received::NotSaved
            );
            assert_eq!(
                store.save(&msg(bob, "reply"), Direction::Out).unwrap(),
                None
            );
            assert!(store.history(&bob, None, 100).unwrap().is_empty());
        }
    }

    #[test]
    fn each_side_chooses_independently() {
        let (_a, alice) = test_util::store();
        let (_b, bob) = test_util::store();
        let alice_key = alice.load_or_create_identity(Some("alice")).unwrap();
        let bob_key = bob.load_or_create_identity(Some("bob")).unwrap();
        let bob_in_alice = alice
            .upsert_contact(&bob_key.identity.public(), "Bob")
            .unwrap();
        let alice_in_bob = bob
            .upsert_contact(&alice_key.identity.public(), "Alice")
            .unwrap();
        alice.set_save_history(&bob_in_alice, true).unwrap();
        bob.set_save_history(&alice_in_bob, false).unwrap();

        let sent = msg(bob_in_alice, "hi bob");
        alice.save(&sent, Direction::Out).unwrap();
        let received = NewMessage {
            peer: alice_in_bob,
            ..sent
        };
        assert_eq!(bob.receive(&received).unwrap(), Received::NotSaved);

        assert_eq!(alice.history(&bob_in_alice, None, 10).unwrap().len(), 1);
        assert!(bob.history(&alice_in_bob, None, 10).unwrap().is_empty());
    }

    #[test]
    fn replay_is_detected_even_when_not_saving() {
        let (_dir, store) = test_util::store();
        for answer in [Some(true), Some(false), None] {
            let bob = contact(&store, answer);
            let m = msg(bob, "once");
            assert_ne!(store.receive(&m).unwrap(), Received::Duplicate);
            assert_eq!(store.receive(&m).unwrap(), Received::Duplicate);
        }
        let bob = contact(&store, Some(true));
        let m = msg(bob, "once");
        store.receive(&m).unwrap();
        store.receive(&m).unwrap();
        assert_eq!(store.history(&bob, None, 100).unwrap().len(), 1);
    }

    #[test]
    fn replay_protection_survives_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(DB_FILE);
        let store = Store::open_with_key(&path, &[3; 32]).unwrap();
        let bob = contact(&store, Some(false));
        let m = msg(bob, "x");
        store.receive(&m).unwrap();
        drop(store);
        let store = Store::open_with_key(&path, &[3; 32]).unwrap();
        assert_eq!(store.receive(&m).unwrap(), Received::Duplicate);
    }

    #[test]
    fn messages_kept_in_memory_can_be_saved_after_yes() {
        let (_dir, store) = test_util::store();
        let bob = contact(&store, None);
        let early = msg(bob, "before answer");
        assert_eq!(store.receive(&early).unwrap(), Received::NotSaved);
        store.set_save_history(&bob, true).unwrap();
        let id = store.save(&early, Direction::In).unwrap().unwrap();
        assert_eq!(store.save(&early, Direction::In).unwrap(), Some(id));
        assert_eq!(store.history(&bob, None, 100).unwrap().len(), 1);
    }

    #[test]
    fn outgoing_status_updates() {
        let (_dir, store) = test_util::store();
        let bob = contact(&store, Some(true));
        let m = msg(bob, "hello");
        store.save(&m, Direction::Out).unwrap().unwrap();
        let status = || store.history(&bob, None, 1).unwrap()[0].status;
        assert_eq!(status(), Status::Sending);
        assert!(
            store
                .set_status(&bob, &m.msg_id, Status::Delivered)
                .unwrap()
        );
        assert_eq!(status(), Status::Delivered);
    }

    #[test]
    fn history_pages_oldest_first() {
        let (_dir, store) = test_util::store();
        let bob = contact(&store, Some(true));
        for i in 0..5 {
            store
                .save(&msg(bob, &i.to_string()), Direction::Out)
                .unwrap();
        }
        let text = |page: &[Message]| -> Vec<String> {
            page.iter()
                .map(|m| String::from_utf8(m.body.clone()).unwrap())
                .collect()
        };
        let last = store.history(&bob, None, 2).unwrap();
        assert_eq!(text(&last), ["3", "4"]);
        let before = store.history(&bob, Some(&last[0]), 2).unwrap();
        assert_eq!(text(&before), ["1", "2"]);
        let first = store.history(&bob, Some(&before[0]), 2).unwrap();
        assert_eq!(text(&first), ["0"]);
    }

    #[test]
    fn delete_history_keeps_replay_protection() {
        let (_dir, store) = test_util::store();
        let bob = contact(&store, Some(true));
        let m = msg(bob, "a");
        store.receive(&m).unwrap();
        store.save(&msg(bob, "b"), Direction::Out).unwrap();
        assert_eq!(store.delete_history(&bob).unwrap(), 2);
        assert!(store.history(&bob, None, 10).unwrap().is_empty());
        assert_eq!(store.receive(&m).unwrap(), Received::Duplicate);
    }

    #[test]
    fn messages_from_strangers_are_refused() {
        let (_dir, store) = test_util::store();
        let stranger = key().to_peer_id();
        assert!(matches!(
            store.receive(&msg(stranger, "spam")),
            Err(StorageError::UnknownContact)
        ));
    }

    /// T9.
    #[test]
    fn database_file_contains_no_plaintext() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(DB_FILE);
        let store = Store::open_with_key(&path, &[9; 32]).unwrap();
        store
            .load_or_create_identity(Some("canary-user-7f3a"))
            .unwrap();
        let bob = store.upsert_contact(&key(), "canary-contact-7f3a").unwrap();
        store.set_save_history(&bob, true).unwrap();
        let canaries: Vec<String> = (0..100)
            .map(|i| format!("canary-message-7f3a-{i}"))
            .collect();
        for c in &canaries {
            store.receive(&msg(bob, c)).unwrap();
        }
        drop(store);

        let mut on_disk = Vec::new();
        for entry in std::fs::read_dir(dir.path()).unwrap() {
            on_disk.extend(std::fs::read(entry.unwrap().path()).unwrap());
        }
        assert!(!on_disk.is_empty());
        for needle in canaries.iter().map(String::as_str).chain([
            "canary-user-7f3a",
            "canary-contact-7f3a",
            "SQLite format 3",
        ]) {
            assert!(
                !on_disk
                    .windows(needle.len())
                    .any(|w| w == needle.as_bytes()),
                "found {needle:?} in plain text on disk"
            );
        }
    }
}

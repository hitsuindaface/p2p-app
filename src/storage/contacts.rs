use libp2p::PeerId;
use libp2p::identity::PublicKey;
use rusqlite::{OptionalExtension, Row, params};

use super::error::StorageError;
use super::{Store, now_ms};

pub const MAX_DISPLAY_NAME: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub struct Contact {
    pub peer_id: PeerId,
    pub public_key: PublicKey,
    pub display_name: String,
    pub verified: bool,
    /// `None` = not asked yet.
    pub save_history: Option<bool>,
    pub added_at: i64,
    pub verified_at: Option<i64>,
}

const COLUMNS: &str =
    "peer_id, public_key, display_name, verified, save_history, added_at, verified_at";

impl Store {
    pub fn upsert_contact(
        &self,
        public_key: &PublicKey,
        display_name: &str,
    ) -> Result<PeerId, StorageError> {
        if display_name.len() > MAX_DISPLAY_NAME {
            return Err(StorageError::TooLong("display name"));
        }
        let peer_id = public_key.to_peer_id();
        self.conn.execute(
            "INSERT INTO contacts (peer_id, public_key, display_name, added_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (peer_id) DO UPDATE SET display_name = excluded.display_name",
            params![
                peer_id.to_bytes(),
                public_key.encode_protobuf(),
                display_name,
                now_ms()
            ],
        )?;
        Ok(peer_id)
    }

    pub fn contact(&self, peer: &PeerId) -> Result<Option<Contact>, StorageError> {
        let row = self
            .conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM contacts WHERE peer_id = ?1"),
                [peer.to_bytes()],
                RawContact::from_row,
            )
            .optional()?;
        row.map(RawContact::decode).transpose()
    }

    pub fn contacts(&self) -> Result<Vec<Contact>, StorageError> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM contacts ORDER BY display_name COLLATE NOCASE"
        ))?;
        let rows = stmt.query_map([], RawContact::from_row)?;
        rows.map(|r| RawContact::decode(r?)).collect()
    }

    /// `None` = not asked yet; the UI should ask when the chat starts.
    pub fn save_history(&self, peer: &PeerId) -> Result<Option<bool>, StorageError> {
        self.conn
            .query_row(
                "SELECT save_history FROM contacts WHERE peer_id = ?1",
                [peer.to_bytes()],
                |r| r.get::<_, Option<bool>>(0),
            )
            .optional()?
            .ok_or(StorageError::UnknownContact)
    }

    pub fn set_save_history(&self, peer: &PeerId, save: bool) -> Result<(), StorageError> {
        let n = self.conn.execute(
            "UPDATE contacts SET save_history = ?1 WHERE peer_id = ?2",
            params![save, peer.to_bytes()],
        )?;
        if n == 0 {
            return Err(StorageError::UnknownContact);
        }
        Ok(())
    }
}

struct RawContact {
    peer_id: Vec<u8>,
    public_key: Vec<u8>,
    display_name: String,
    verified: bool,
    save_history: Option<bool>,
    added_at: i64,
    verified_at: Option<i64>,
}

impl RawContact {
    fn from_row(r: &Row) -> rusqlite::Result<Self> {
        Ok(RawContact {
            peer_id: r.get(0)?,
            public_key: r.get(1)?,
            display_name: r.get(2)?,
            verified: r.get(3)?,
            save_history: r.get(4)?,
            added_at: r.get(5)?,
            verified_at: r.get(6)?,
        })
    }

    fn decode(self) -> Result<Contact, StorageError> {
        let bad = || StorageError::Corrupt("contact");
        Ok(Contact {
            peer_id: PeerId::from_bytes(&self.peer_id).map_err(|_| bad())?,
            public_key: PublicKey::try_decode_protobuf(&self.public_key).map_err(|_| bad())?,
            display_name: self.display_name,
            verified: self.verified,
            save_history: self.save_history,
            added_at: self.added_at,
            verified_at: self.verified_at,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::test_util;
    use super::*;
    use libp2p::identity::Keypair;

    pub fn key() -> PublicKey {
        Keypair::generate_ed25519().public()
    }

    #[test]
    fn add_rename_and_list() {
        let (_dir, store) = test_util::store();
        let k = key();
        let id = store.upsert_contact(&k, "Bob").unwrap();
        let c = store.contact(&id).unwrap().unwrap();
        assert_eq!(c.public_key, k);
        assert!(!c.verified);

        store.upsert_contact(&k, "Bobby").unwrap();
        let all = store.contacts().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].display_name, "Bobby");
    }

    #[test]
    fn save_history_starts_unanswered() {
        let (_dir, store) = test_util::store();
        let k = key();
        let id = store.upsert_contact(&k, "Bob").unwrap();
        assert_eq!(store.save_history(&id).unwrap(), None);
        store.set_save_history(&id, true).unwrap();
        assert_eq!(store.save_history(&id).unwrap(), Some(true));
        store.set_save_history(&id, false).unwrap();
        assert_eq!(store.save_history(&id).unwrap(), Some(false));
        store.upsert_contact(&k, "B").unwrap();
        assert_eq!(store.save_history(&id).unwrap(), Some(false));
    }

    #[test]
    fn save_history_for_unknown_peer_is_an_error() {
        let (_dir, store) = test_util::store();
        let stranger = key().to_peer_id();
        assert!(matches!(
            store.save_history(&stranger),
            Err(StorageError::UnknownContact)
        ));
        assert!(matches!(
            store.set_save_history(&stranger, true),
            Err(StorageError::UnknownContact)
        ));
    }

    #[test]
    fn long_display_name_is_refused() {
        let (_dir, store) = test_util::store();
        let long = "x".repeat(MAX_DISPLAY_NAME + 1);
        assert!(matches!(
            store.upsert_contact(&key(), &long),
            Err(StorageError::TooLong(_))
        ));
    }
}

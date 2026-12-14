use rusqlite::{OptionalExtension, params};
use zeroize::Zeroizing;

use super::error::StorageError;
use super::{Store, now_ms};
use crate::crypto::identity::Identity;
use crate::networking::identity::MAX_USERNAME;

pub struct StoredIdentity {
    pub identity: Identity,
    pub username: Option<String>,
    pub created_at: i64,
}

impl Store {
    /// `username` is only used on first launch.
    pub fn load_or_create_identity(
        &self,
        username: Option<&str>,
    ) -> Result<StoredIdentity, StorageError> {
        if let Some(found) = self.identity()? {
            return Ok(found);
        }
        self.import_identity(Identity::generate(), username)
    }

    /// Stores a key pair made elsewhere, for example one from an older key file.
    /// Fails if this database already has an identity.
    pub fn import_identity(
        &self,
        identity: Identity,
        username: Option<&str>,
    ) -> Result<StoredIdentity, StorageError> {
        check_username(username)?;
        let created_at = now_ms();
        self.conn.execute(
            "INSERT INTO identity (id, keypair, username, created_at) VALUES (1, ?1, ?2, ?3)",
            params![identity.to_bytes()?.as_slice(), username, created_at],
        )?;
        Ok(StoredIdentity {
            identity,
            username: username.map(str::to_owned),
            created_at,
        })
    }

    /// Takes effect for others the next time the node starts.
    pub fn set_username(&self, username: Option<&str>) -> Result<(), StorageError> {
        check_username(username)?;
        let n = self.conn.execute(
            "UPDATE identity SET username = ?1 WHERE id = 1",
            params![username],
        )?;
        if n == 0 {
            return Err(StorageError::Corrupt("identity"));
        }
        Ok(())
    }

    pub fn identity(&self) -> Result<Option<StoredIdentity>, StorageError> {
        let row = self
            .conn
            .query_row(
                "SELECT keypair, username, created_at FROM identity WHERE id = 1",
                [],
                |r| {
                    Ok((
                        Zeroizing::new(r.get::<_, Vec<u8>>(0)?),
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((keypair, username, created_at)) = row else {
            return Ok(None);
        };
        let identity =
            Identity::from_bytes(&keypair).map_err(|_| StorageError::Corrupt("identity"))?;
        Ok(Some(StoredIdentity {
            identity,
            username,
            created_at,
        }))
    }
}

fn check_username(username: Option<&str>) -> Result<(), StorageError> {
    match username {
        Some(n) if n.len() > MAX_USERNAME => Err(StorageError::TooLong("username")),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_util;
    use super::*;

    #[test]
    fn identity_is_created_once_and_then_reused() {
        let (_dir, store) = test_util::store();
        assert!(store.identity().unwrap().is_none());
        let first = store.load_or_create_identity(Some("alice")).unwrap();
        let second = store.load_or_create_identity(Some("ignored")).unwrap();
        assert_eq!(first.identity.peer_id(), second.identity.peer_id());
        assert_eq!(second.username.as_deref(), Some("alice"));
    }

    #[test]
    fn imported_identity_keeps_its_key_and_can_be_renamed() {
        let (_dir, store) = test_util::store();
        let id = Identity::generate();
        let peer = id.peer_id();
        store.import_identity(id, Some("bob")).unwrap();
        assert!(store.import_identity(Identity::generate(), None).is_err());
        store.set_username(Some("robert")).unwrap();
        let loaded = store.load_or_create_identity(None).unwrap();
        assert_eq!(loaded.identity.peer_id(), peer);
        assert_eq!(loaded.username.as_deref(), Some("robert"));
    }

    #[test]
    fn username_over_limit_is_refused() {
        let (_dir, store) = test_util::store();
        let long = "x".repeat(MAX_USERNAME + 1);
        assert!(matches!(
            store.load_or_create_identity(Some(&long)),
            Err(StorageError::TooLong(_))
        ));
    }
}

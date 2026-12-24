mod config;
mod contacts;
mod error;
mod identity;
mod messages;
mod relays;
mod schema;

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, ErrorCode};
use zeroize::Zeroizing;

use crate::crypto::kdf::derive_db_key;
use config::Config;

pub use contacts::{Contact, MAX_DISPLAY_NAME};
pub use error::StorageError;
pub use identity::StoredIdentity;
pub use messages::{Direction, Message, NewMessage, Received, Status};

pub const CONFIG_FILE: &str = "config.json";
pub const DB_FILE: &str = "p2p.db";

pub struct Store {
    conn: Connection,
}

impl Store {
    /// Slow on purpose: Argon2id (T12).
    pub fn open(dir: &Path, passphrase: &[u8]) -> Result<Store, StorageError> {
        std::fs::create_dir_all(dir)?;
        let config_path = dir.join(CONFIG_FILE);
        let db_path = dir.join(DB_FILE);
        let config = if config_path.exists() {
            Config::load(&config_path)?
        } else if db_path.exists() {
            // A new salt would silently make the existing database unreadable.
            return Err(StorageError::MissingConfig);
        } else {
            let cfg = Config::new();
            cfg.save(&config_path)?;
            cfg
        };
        let key = derive_db_key(passphrase, &config.salt()?)?;
        Store::open_with_key(&db_path, &key)
    }

    pub(crate) fn open_with_key(path: &Path, key: &[u8; 32]) -> Result<Store, StorageError> {
        let conn = Connection::open(path)?;

        let pragma = Zeroizing::new(format!(
            "PRAGMA key = \"x'{}'\";",
            Zeroizing::new(config::hex(key)).as_str()
        ));
        conn.execute_batch(&pragma)?;

        // Without SQLCipher, PRAGMA key is silently ignored and everything is stored in plain text.
        let cipher: Option<String> = conn
            .query_row("PRAGMA cipher_version", [], |r| r.get(0))
            .ok();
        if cipher.is_none() {
            return Err(StorageError::NoEncryption);
        }

        match conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
            r.get::<_, i64>(0)
        }) {
            Ok(_) => {}
            Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == ErrorCode::NotADatabase => {
                return Err(StorageError::WrongPassphrase);
            }
            Err(e) => return Err(e.into()),
        }

        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL;")?;
        let mut store = Store { conn };
        schema::migrate(&mut store.conn)?;
        Ok(store)
    }
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
pub(crate) mod test_util {
    use super::*;

    pub fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_with_key(&dir.path().join(DB_FILE), &[7; 32]).unwrap();
        (dir, store)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrong_key_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(DB_FILE);
        drop(Store::open_with_key(&path, &[1; 32]).unwrap());
        assert!(matches!(
            Store::open_with_key(&path, &[2; 32]),
            Err(StorageError::WrongPassphrase)
        ));
        assert!(Store::open_with_key(&path, &[1; 32]).is_ok());
    }

    #[test]
    fn database_without_config_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        drop(Store::open_with_key(&dir.path().join(DB_FILE), &[1; 32]).unwrap());
        assert!(matches!(
            Store::open(dir.path(), b"pass"),
            Err(StorageError::MissingConfig)
        ));
    }

    #[test]
    fn passphrase_open_and_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let first = Store::open(dir.path(), b"correct horse").unwrap();
        let me = first.load_or_create_identity(Some("alice")).unwrap();
        drop(first);

        assert!(matches!(
            Store::open(dir.path(), b"wrong horse"),
            Err(StorageError::WrongPassphrase)
        ));
        let again = Store::open(dir.path(), b"correct horse").unwrap();
        let loaded = again.load_or_create_identity(None).unwrap();
        assert_eq!(loaded.identity.peer_id(), me.identity.peer_id());
        assert_eq!(loaded.username.as_deref(), Some("alice"));
    }
}

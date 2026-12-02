use thiserror::Error;

use crate::crypto::error::CryptoError;

// Messages never include message content, names or keys (T11).
#[derive(Debug, Error)]
pub enum StorageError {
    #[error("wrong passphrase, or the file is not a p2p-app database")]
    WrongPassphrase,
    #[error("p2p.db exists but config.json is missing, so the database key cannot be derived")]
    MissingConfig,
    #[error("config.json is not valid")]
    BadConfig,
    #[error("config.json asks for key derivation settings this version does not support")]
    UnsupportedKdf,
    #[error("SQLite was built without SQLCipher, so the database would not be encrypted")]
    NoEncryption,
    #[error("database schema {found} is newer than this app supports ({supported})")]
    SchemaTooNew { found: i64, supported: i64 },
    #[error("peer is not a contact")]
    UnknownContact,
    #[error("{0} is too long")]
    TooLong(&'static str),
    #[error("stored {0} could not be decoded")]
    Corrupt(&'static str),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

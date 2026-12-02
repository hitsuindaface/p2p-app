use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::error::StorageError;
use crate::crypto::kdf::SALT_LEN;

const CONFIG_VERSION: u32 = 1;

// Must match crypto::kdf::derive_db_key.
const KDF_ALG: &str = "argon2id";
const KDF_M_KIB: u32 = 64 * 1024;
const KDF_T: u32 = 3;
const KDF_P: u32 = 1;

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
pub(super) struct Config {
    version: u32,
    kdf: Kdf,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
struct Kdf {
    alg: String,
    m_kib: u32,
    t: u32,
    p: u32,
    salt: String, // hex
}

impl Config {
    pub(super) fn new() -> Self {
        let salt: [u8; SALT_LEN] = rand::random();
        Config {
            version: CONFIG_VERSION,
            kdf: Kdf {
                alg: KDF_ALG.into(),
                m_kib: KDF_M_KIB,
                t: KDF_T,
                p: KDF_P,
                salt: hex(&salt),
            },
        }
    }

    pub(super) fn load(path: &Path) -> Result<Self, StorageError> {
        let text = fs::read_to_string(path)?;
        let cfg: Config = serde_json::from_str(&text).map_err(|_| StorageError::BadConfig)?;
        if cfg.version != CONFIG_VERSION {
            return Err(StorageError::BadConfig);
        }
        let k = &cfg.kdf;
        if k.alg != KDF_ALG || k.m_kib != KDF_M_KIB || k.t != KDF_T || k.p != KDF_P {
            return Err(StorageError::UnsupportedKdf);
        }
        cfg.salt()?;
        Ok(cfg)
    }

    pub(super) fn save(&self, path: &Path) -> Result<(), StorageError> {
        let text = serde_json::to_string_pretty(self).map_err(|_| StorageError::BadConfig)?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, text)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    pub(super) fn salt(&self) -> Result<[u8; SALT_LEN], StorageError> {
        let s = self.kdf.salt.as_bytes();
        if s.len() != SALT_LEN * 2 {
            return Err(StorageError::BadConfig);
        }
        let mut out = [0u8; SALT_LEN];
        for (i, pair) in s.as_chunks::<2>().0.iter().enumerate() {
            let pair = std::str::from_utf8(pair).map_err(|_| StorageError::BadConfig)?;
            out[i] = u8::from_str_radix(pair, 16).map_err(|_| StorageError::BadConfig)?;
        }
        Ok(out)
    }
}

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_and_load_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let cfg = Config::new();
        cfg.save(&path).unwrap();
        let loaded = Config::load(&path).unwrap();
        assert_eq!(cfg, loaded);
        assert_eq!(cfg.salt().unwrap(), loaded.salt().unwrap());
    }

    #[test]
    fn each_config_gets_a_new_salt() {
        assert_ne!(Config::new().salt().unwrap(), Config::new().salt().unwrap());
    }

    #[test]
    fn rejects_unknown_kdf_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut cfg = Config::new();
        cfg.kdf.t = 1;
        cfg.save(&path).unwrap();
        assert!(matches!(
            Config::load(&path),
            Err(StorageError::UnsupportedKdf)
        ));
    }

    #[test]
    fn rejects_bad_salt() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut cfg = Config::new();
        cfg.kdf.salt = "zz".repeat(SALT_LEN);
        cfg.save(&path).unwrap();
        assert!(matches!(Config::load(&path), Err(StorageError::BadConfig)));
    }
}

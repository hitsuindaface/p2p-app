// Where one user's files live. Run two copies side by side with different profiles:
//   p2p-desktop --profile alice
//   P2P_PROFILE=bob p2p-desktop
// A plain name goes under the app data folder; a path is used as it is.

// The key and contacts live in the encrypted database (p2p_app::storage). Older versions kept
// the key here in a plain file; load_identity only reads it, so unlock can move it into the
// database, after which remove_legacy deletes it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use p2p_app::Identity;
use p2p_app::storage::DB_FILE;
use tauri::{AppHandle, Manager};

use crate::trust;

const DEFAULT: &str = "default";
const IDENTITY_FILE: &str = "identity.key";

pub struct Profile {
    pub name: String,
    pub dir: PathBuf,
}

impl Profile {
    pub fn from_args(app: &AppHandle) -> Result<Self, Box<dyn std::error::Error>> {
        let name = profile_arg().unwrap_or_else(|| DEFAULT.to_string());
        let path = Path::new(&name);
        let dir = if path.is_absolute() || name.contains(['/', '\\']) {
            path.to_path_buf()
        } else {
            app.path().app_data_dir()?.join("profiles").join(&name)
        };
        fs::create_dir_all(&dir)?;
        Ok(Profile { name, dir })
    }

    pub fn window_title(&self) -> String {
        if self.name == DEFAULT {
            "p2p-app".into()
        } else {
            format!("p2p-app ({})", self.name)
        }
    }

    // False on first launch: the user then creates a passphrase instead of entering one.
    pub fn exists(&self) -> bool {
        self.dir.join(DB_FILE).exists()
    }

    // The key from an older version's key file; None if there is none.
    pub fn load_identity(&self) -> io::Result<Option<Identity>> {
        match fs::read(self.dir.join(IDENTITY_FILE)) {
            Ok(buf) => Identity::decode(&buf).map(Some).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{IDENTITY_FILE} in {} is damaged", self.dir.display()),
                )
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    // Only once the database holds this same key. The file holds the secret key in plain text.
    pub fn remove_legacy_key(&self) -> io::Result<()> {
        remove_if_present(&self.dir.join(IDENTITY_FILE))
    }

    // Only once every record in it is in the database.
    pub fn remove_legacy_verified(&self) -> io::Result<()> {
        remove_if_present(&self.dir.join(trust::FILE))
    }
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn profile_arg() -> Option<String> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if let Some(v) = arg.strip_prefix("--profile=") {
            return Some(v.to_string());
        }
        if arg == "--profile" {
            return args.next();
        }
    }
    std::env::var("P2P_PROFILE").ok().filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use libp2p::identity::ed25519;

    #[test]
    fn reads_and_removes_old_key_file() {
        let dir = std::env::temp_dir().join(format!("p2p-legacy-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let profile = Profile {
            name: "t".into(),
            dir: dir.clone(),
        };
        assert!(profile.load_identity().unwrap().is_none());

        // Old layout: public key, u8 name length, name, secret key.
        let pair = ed25519::Keypair::generate();
        let mut key = pair.public().to_bytes().to_vec();
        key.push(3);
        key.extend_from_slice(b"bob");
        key.extend_from_slice(pair.secret().as_ref());
        fs::write(dir.join(IDENTITY_FILE), key).unwrap();
        let loaded = profile.load_identity().unwrap().unwrap();
        assert_eq!(loaded.username.as_deref(), Some("bob"));

        fs::write(dir.join(trust::FILE), "{}").unwrap();
        profile.remove_legacy_key().unwrap();
        assert!(dir.join(trust::FILE).exists());
        profile.remove_legacy_verified().unwrap();
        assert!(!dir.join(trust::FILE).exists());
        profile.remove_legacy_key().unwrap();
        assert!(profile.load_identity().unwrap().is_none());
        fs::remove_dir_all(dir).unwrap();
    }
}

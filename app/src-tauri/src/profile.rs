// Where one user's files live. Run two copies side by side with different profiles:
//   p2p-desktop --profile alice
//   P2P_PROFILE=bob p2p-desktop
// A plain name goes under the app data folder; a path is used as it is.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use p2p_app::Identity;
use p2p_app::networking::identity::KEY_LEN;
use tauri::{AppHandle, Manager};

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

    // None if this profile has never been started.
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

    pub fn save_identity(&self, identity: &Identity) -> io::Result<()> {
        let buf = encode(identity)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "cannot save this key"))?;
        // Write a temporary file first so a crash never leaves a half-written key behind.
        let tmp = self.dir.join(format!("{IDENTITY_FILE}.tmp"));
        write_private(&tmp, &buf)?;
        fs::rename(&tmp, self.dir.join(IDENTITY_FILE))
    }
}

// The inverse of the library's Identity::decode, which defines the key file layout:
// public key, u8 username length, username, secret key.
// TODO(crypto): replace with the crypto module's key storage once it is merged.
fn encode(identity: &Identity) -> Option<Vec<u8>> {
    let name = identity.username.as_deref().unwrap_or("").as_bytes();
    let len = u8::try_from(name.len()).ok()?;
    let pair = identity.keypair.clone().try_into_ed25519().ok()?;
    let mut buf = Vec::with_capacity(2 * KEY_LEN + 1 + name.len());
    buf.extend_from_slice(&pair.public().to_bytes());
    buf.push(len);
    buf.extend_from_slice(name);
    buf.extend_from_slice(pair.secret().as_ref());
    Some(buf)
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

// The key file holds the secret key: readable by the owner only where the OS supports it.
fn write_private(path: &Path, buf: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(buf)?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use libp2p::identity::Keypair;

    #[test]
    fn key_file_roundtrip() {
        for username in [None, Some("alice".to_string())] {
            let id = Identity {
                keypair: Keypair::generate_ed25519(),
                username: username.clone(),
            };
            let back = Identity::decode(&encode(&id).unwrap()).unwrap();
            assert_eq!(back.username, username);
            assert_eq!(back.keypair.public(), id.keypair.public());
        }
    }
}

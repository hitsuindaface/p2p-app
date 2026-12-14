// Safety numbers and which contacts the user has verified.
//
// A PeerId is derived from the peer's public key, and every connection proves the peer holds
// that key, so marking a PeerId as verified pins that key. Someone else claiming the same name
// has a different PeerId, a different safety number, and shows up as unverified.
//
// The number itself comes from the crypto module (p2p_app::crypto::safety_number).
//
// TODO(storage): move to the contacts table's verified/verified_at columns once the app opens
// the encrypted Store. Until then the records live next to the key file in the profile folder.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use libp2p::PeerId;
use libp2p::identity::PublicKey;
use p2p_app::crypto::safety_number::safety_number;
use serde::{Deserialize, Serialize};

const FILE: &str = "verified.json";

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Verified {
    // The name the peer had when verified, to spot others reusing it.
    pub name: String,
    // Unix milliseconds.
    pub verified_at: u64,
}

pub struct Trust {
    path: PathBuf,
}

impl Trust {
    pub fn new(profile_dir: &Path) -> Self {
        Trust {
            path: profile_dir.join(FILE),
        }
    }

    // Keyed by PeerId string.
    pub fn load(&self) -> io::Result<BTreeMap<String, Verified>> {
        match fs::read(&self.path) {
            Ok(buf) => serde_json::from_slice(&buf).map_err(|e| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{} is damaged: {e}", self.path.display()),
                )
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(e),
        }
    }

    pub fn set(&self, peer: &PeerId, record: Option<Verified>) -> io::Result<()> {
        let mut all = self.load()?;
        match record {
            Some(r) => all.insert(peer.to_string(), r),
            None => all.remove(&peer.to_string()),
        };
        let buf = serde_json::to_vec_pretty(&all).map_err(io::Error::other)?;
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, buf)?;
        fs::rename(&tmp, &self.path)
    }
}

// Ed25519 PeerIds carry the public key inline (identity multihash), so no lookup is needed.
pub fn public_key(peer: &PeerId) -> Result<PublicKey, String> {
    let hash: &libp2p::multihash::Multihash<64> = peer.as_ref();
    if hash.code() != 0 {
        return Err(
            "this peer's key is not part of its id, so no safety number can be made".into(),
        );
    }
    PublicKey::try_decode_protobuf(hash.digest())
        .map_err(|_| "this peer id holds no valid key".into())
}

// The 60-digit number both sides see, as twelve groups of five.
pub fn number(me: &PeerId, them: &PeerId) -> Result<String, String> {
    if me == them {
        return Err("that is your own id".into());
    }
    safety_number(&public_key(me)?, &public_key(them)?).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use libp2p::identity::Keypair;

    #[test]
    fn key_from_peer_id_and_symmetric_number() {
        let (a, b) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
        let (ia, ib) = (a.public().to_peer_id(), b.public().to_peer_id());
        assert_eq!(public_key(&ia).unwrap(), a.public());
        let n = number(&ia, &ib).unwrap();
        assert_eq!(n, number(&ib, &ia).unwrap());
        assert_eq!(n.split(' ').count(), 12);
        assert!(number(&ia, &ia).is_err());
    }

    #[test]
    fn hashed_peer_id_is_an_error() {
        assert!(public_key(&PeerId::random()).is_err());
    }

    #[test]
    fn records_roundtrip() {
        let dir = std::env::temp_dir().join(format!("p2p-trust-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let t = Trust::new(&dir);
        let p = Keypair::generate_ed25519().public().to_peer_id();
        assert!(t.load().unwrap().is_empty());
        t.set(
            &p,
            Some(Verified {
                name: "alice".into(),
                verified_at: 1,
            }),
        )
        .unwrap();
        assert_eq!(t.load().unwrap()[&p.to_string()].name, "alice");
        t.set(&p, None).unwrap();
        assert!(t.load().unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}

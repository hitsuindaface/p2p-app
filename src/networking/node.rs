use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use libp2p::{Multiaddr, PeerId};
use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, oneshot};

use crate::networking::identity::{Identity, display_name, valid_username};
use crate::networking::protocol::{CHUNK_SIZE, FileRequest, FileResponse, MAX_CAPTION};
use crate::networking::{runner, swarm};

// How long accept_file waits for a hole-punched connection before trying over the relay.
const DIRECT_WAIT: Duration = Duration::from_secs(10);

// Relays the app uses unless told otherwise. Add, remove or move relays here.
const DEFAULT_RELAYS: &[&str] = &["/dns4/p2p.miro.zip/tcp/47802"];

pub fn default_relays() -> Vec<Multiaddr> {
    DEFAULT_RELAYS
        .iter()
        .filter_map(|a| a.parse().ok())
        .collect()
}

pub struct Config {
    // TODO(crypto): signed envelopes on top of Noise.
    pub identity: Identity,
    pub tcp_port: u16,
    pub lan_discovery: bool,
    // Relay addresses without /p2p; the relay's PeerId is learned on connect.
    pub relays: Vec<Multiaddr>,
}

#[derive(Clone, Debug)]
pub struct Peer {
    pub id: PeerId,
    pub username: Option<String>,
    // Found on the local network (mDNS) rather than only through the DHT.
    pub lan: bool,
}

impl Peer {
    pub fn name(&self) -> String {
        display_name(&self.username, &self.id)
    }
}

#[derive(Clone, Debug)]
pub enum Event {
    Message {
        from: Peer,
        data: Vec<u8>,
    },
    // Accept with Node::accept_file. `name` comes from the peer: never use it as a path unchecked.
    FileOffer {
        from: Peer,
        hash: [u8; 32],
        name: String,
        size: u64,
        caption: String,
    },
    // Sending side: `to` has downloaded `sent` of `total` bytes of an offered file.
    FileProgress {
        to: PeerId,
        hash: [u8; 32],
        sent: u64,
        total: u64,
    },
    // A peer found by the current search: LAN peers come first, DHT peers as they arrive.
    PeerFound(Peer),
    SearchDone,
}

pub(super) enum Command {
    Search,
    Send {
        to: PeerId,
        data: Vec<u8>,
        reply: oneshot::Sender<io::Result<()>>,
    },
    OfferFile {
        to: PeerId,
        path: PathBuf,
        hash: [u8; 32],
        name: String,
        size: u64,
        caption: String,
        reply: oneshot::Sender<io::Result<FileResponse>>,
        done: oneshot::Sender<io::Result<()>>,
    },
    // `size` gets the offered size at once (None if there is no such offer); `direct` fires
    // once there is a direct connection to the peer, after closing relayed ones.
    Accept {
        peer: PeerId,
        hash: [u8; 32],
        size: oneshot::Sender<Option<u64>>,
        direct: oneshot::Sender<()>,
    },
    File {
        peer: PeerId,
        request: FileRequest,
        reply: oneshot::Sender<io::Result<FileResponse>>,
    },
}

// Handle to a running node. Cheap to clone; all clones talk to the same background task.
#[derive(Clone)]
pub struct Node {
    me: Peer,
    commands: mpsc::UnboundedSender<Command>,
}

impl Node {
    pub fn start(cfg: Config) -> io::Result<(Node, mpsc::UnboundedReceiver<Event>)> {
        let Identity { keypair, username } = cfg.identity;
        if !valid_username(&username) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "username longer than 32 bytes",
            ));
        }
        let swarm = swarm::build(keypair, cfg.tcp_port, cfg.lan_discovery)?;
        let me = Peer {
            id: *swarm.local_peer_id(),
            username: username.clone(),
            lan: true,
        };
        let (commands, events) = runner::spawn(swarm, username, cfg.relays);
        Ok((Node { me, commands }, events))
    }

    pub fn me(&self) -> &Peer {
        &self.me
    }

    // Starts a search and returns at once. Results arrive as Event::PeerFound, then
    // Event::SearchDone after at most about 10 seconds. A new search replaces a running one.
    pub fn search(&self) -> io::Result<()> {
        self.command(Command::Search)
    }

    pub async fn send(&self, to: PeerId, data: &[u8]) -> io::Result<()> {
        let (reply, rx) = oneshot::channel();
        self.command(Command::Send {
            to,
            data: data.to_vec(),
            reply,
        })?;
        rx.await.map_err(io::Error::other)?
    }

    // Hashes the file and offers it to `to`. Returns the hash once the peer has the offer,
    // and a future that resolves once the peer has downloaded all of it or declined.
    // Progress arrives as Event::FileProgress.
    pub async fn offer_file(
        &self,
        to: PeerId,
        path: &Path,
        caption: &str,
    ) -> io::Result<([u8; 32], impl Future<Output = io::Result<()>> + use<>)> {
        if caption.len() > MAX_CAPTION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "caption too long",
            ));
        }
        let path = path.to_path_buf();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a file"))?;
        let (hash, size) = tokio::task::spawn_blocking({
            let path = path.clone();
            move || -> io::Result<_> {
                let mut hasher = blake3::Hasher::new();
                hasher.update_reader(std::fs::File::open(&path)?)?;
                Ok((
                    *hasher.finalize().as_bytes(),
                    std::fs::metadata(&path)?.len(),
                ))
            }
        })
        .await
        .map_err(io::Error::other)??;
        let (reply, rx) = oneshot::channel();
        let (done, done_rx) = oneshot::channel();
        self.command(Command::OfferFile {
            to,
            path,
            hash,
            name,
            size,
            caption: caption.to_string(),
            reply,
            done,
        })?;
        match rx.await.map_err(io::Error::other)?? {
            FileResponse::Ok => Ok((hash, async move {
                done_rx
                    .await
                    .map_err(|_| io::Error::other("offer replaced or node stopped"))?
            })),
            _ => Err(io::Error::other("offer refused")),
        }
    }

    // Downloads a file offered by `from` to `dest`, calling `progress` with the bytes received
    // so far and the total. It is written next to `dest` as `<name>.part` and only replaces
    // `dest` once it matches the hash.
    pub async fn accept_file(
        &self,
        from: PeerId,
        hash: [u8; 32],
        dest: &Path,
        progress: impl FnMut(u64, u64),
    ) -> io::Result<()> {
        let (size, size_rx) = oneshot::channel();
        let (direct, direct_rx) = oneshot::channel();
        self.command(Command::Accept {
            peer: from,
            hash,
            size,
            direct,
        })?;
        let size = size_rx
            .await
            .map_err(io::Error::other)?
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such offer"))?;
        // The relay cuts connections after 128 KiB, so only small files get through without one.
        let _ = tokio::time::timeout(DIRECT_WAIT, direct_rx).await;
        let mut part = dest.as_os_str().to_owned();
        part.push(".part");
        let file = tokio::fs::File::create_new(&part).await?;
        let mut result = self.download(from, hash, size, file, progress).await;
        if result.is_ok() {
            result = tokio::fs::rename(&part, dest).await;
        }
        if result.is_err() {
            let _ = tokio::fs::remove_file(&part).await;
        }
        result
    }

    async fn download(
        &self,
        from: PeerId,
        hash: [u8; 32],
        size: u64,
        mut file: tokio::fs::File,
        mut progress: impl FnMut(u64, u64),
    ) -> io::Result<()> {
        let bad = |msg| io::Error::new(io::ErrorKind::InvalidData, msg);
        let mut hasher = blake3::Hasher::new();
        let mut offset = 0;
        // At least one fetch, so the sender also hears about an empty file.
        loop {
            let (reply, rx) = oneshot::channel();
            self.command(Command::File {
                peer: from,
                request: FileRequest::Chunk { hash, offset },
                reply,
            })?;
            let FileResponse::Chunk(data) = rx.await.map_err(io::Error::other)?? else {
                return Err(io::Error::other("peer refused the file"));
            };
            if (data.is_empty() && offset < size)
                || data.len() > CHUNK_SIZE
                || offset + data.len() as u64 > size
            {
                return Err(bad("bad chunk"));
            }
            hasher.update(&data);
            file.write_all(&data).await?;
            offset += data.len() as u64;
            progress(offset, size);
            if offset == size {
                break;
            }
        }
        file.flush().await?;
        if *hasher.finalize().as_bytes() != hash {
            return Err(bad("file does not match its hash"));
        }
        Ok(())
    }

    pub async fn decline_file(&self, from: PeerId, hash: [u8; 32]) -> io::Result<()> {
        let (reply, rx) = oneshot::channel();
        self.command(Command::File {
            peer: from,
            request: FileRequest::Decline { hash },
            reply,
        })?;
        rx.await.map_err(io::Error::other)?.map(drop)
    }

    fn command(&self, c: Command) -> io::Result<()> {
        self.commands
            .send(c)
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "node stopped"))
    }
}

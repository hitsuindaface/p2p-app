use std::future::Future;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::stream::FuturesUnordered;
use libp2p::{Multiaddr, PeerId};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

use crate::crypto::identity::Identity as SigningKey;
use crate::networking::identity::{Identity, display_name, valid_username};
use crate::networking::protocol::{CHUNK_SIZE, FileRequest, FileResponse, MAX_CAPTION};
use crate::networking::{runner, swarm};

// Chunks requested at once while downloading; keeps the connection busy between round trips.
const WINDOW: usize = 8;
// Failed requests are asked again, waiting RETRY_WAIT longer each time up to MAX_RETRY_WAIT.
// A download only gives up after GIVE_UP without any chunk arriving: longer than the relay
// takes to allow new circuits again (about 2 minutes), so any size gets through, if slowly.
const RETRY_WAIT: Duration = Duration::from_secs(1);
const MAX_RETRY_WAIT: Duration = Duration::from_secs(10);
const GIVE_UP: Duration = Duration::from_secs(180);

// Relays the app uses unless told otherwise. Add, remove or move relays here.
const DEFAULT_RELAYS: &[&str] = &["/dns4/p2p.miro.zip/tcp/47802"];

pub fn default_relays() -> Vec<Multiaddr> {
    DEFAULT_RELAYS
        .iter()
        .filter_map(|a| a.parse().ok())
        .collect()
}

pub struct Config {
    // Must be Ed25519. The key authenticates connections (Noise) and signs every message.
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
        // Hash of each chunk as offered; a chunk that changed since is never sent.
        chunks: Vec<[u8; 32]>,
        caption: String,
        reply: oneshot::Sender<io::Result<FileResponse>>,
        done: oneshot::Sender<io::Result<()>>,
    },
    // Replies with the offered size, or None if there is no such offer.
    Accept {
        peer: PeerId,
        hash: [u8; 32],
        size: oneshot::Sender<Option<u64>>,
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
        let key = SigningKey::from_keypair(keypair).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "the identity key must be Ed25519",
            )
        })?;
        let swarm = swarm::build(key.swarm_keypair(), cfg.tcp_port, cfg.lan_discovery)?;
        let me = Peer {
            id: *swarm.local_peer_id(),
            username: username.clone(),
            lan: true,
        };
        let (commands, events) = runner::spawn(swarm, key, username, cfg.relays);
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
        let (hash, size, chunks) = tokio::task::spawn_blocking({
            let path = path.clone();
            move || -> io::Result<_> {
                let mut file = std::fs::File::open(&path)?;
                let (mut size, mut chunks, mut buf) = (0, Vec::<[u8; 32]>::new(), Vec::new());
                loop {
                    buf.clear();
                    let n = (&mut file).take(CHUNK_SIZE as u64).read_to_end(&mut buf)?;
                    chunks.push(*blake3::hash(&buf).as_bytes());
                    size += n as u64;
                    if n < CHUNK_SIZE {
                        break;
                    }
                }
                Ok((
                    *blake3::hash(chunks.as_flattened()).as_bytes(),
                    size,
                    chunks,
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
            chunks,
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
    // `dest` once every chunk arrived and matched its hash.
    pub async fn accept_file(
        &self,
        from: PeerId,
        hash: [u8; 32],
        dest: &Path,
        progress: impl FnMut(u64, u64),
    ) -> io::Result<()> {
        let (size, size_rx) = oneshot::channel();
        self.command(Command::Accept {
            peer: from,
            hash,
            size,
        })?;
        let size = size_rx
            .await
            .map_err(io::Error::other)?
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such offer"))?;
        let mut part = dest.as_os_str().to_owned();
        part.push(".part");
        let file = tokio::fs::File::create_new(&part).await?;
        let mut result = self.download(from, hash, size, file, progress).await;
        if result.is_ok() {
            result = tokio::fs::rename(&part, dest).await;
        }
        if result.is_ok() {
            // In the background: the file is ours even if the sender is unreachable by now.
            let node = self.clone();
            tokio::spawn(async move {
                let started = Instant::now();
                let stalled = || started.elapsed() > GIVE_UP;
                let ok = |r| matches!(r, FileResponse::Ok).then_some(());
                let _ = node
                    .ask_until(from, FileRequest::Done { hash }, &stalled, ok)
                    .await;
            });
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
        let count = size / CHUNK_SIZE as u64 + 1;
        // Time of the last progress; Mutex rather than Cell so the future stays Send.
        let last = Mutex::new(Instant::now());
        let stalled = || last.lock().map_or(true, |t| t.elapsed() > GIVE_UP);
        let list = self
            .ask_until(from, FileRequest::Chunks { hash }, &stalled, |r| match r {
                FileResponse::Chunks(list)
                    if list.len() as u64 == count * 32
                        && *blake3::hash(&list).as_bytes() == hash =>
                {
                    Some(list)
                }
                _ => None,
            })
            .await?;
        let (chunks, _) = list.as_chunks::<32>();

        // Sliding window: up to WINDOW chunks in flight, a new one asked as each arrives.
        let mut in_flight = FuturesUnordered::new();
        let (mut next, mut received) = (0, 0);
        loop {
            while in_flight.len() < WINDOW && next < chunks.len() {
                let (index, expected) = (next as u64, chunks[next]);
                let offset = index * CHUNK_SIZE as u64;
                let len = (size - offset).min(CHUNK_SIZE as u64) as usize;
                let request = FileRequest::Chunk { hash, index };
                in_flight.push(async move {
                    let data = self
                        .ask_until(from, request, &stalled, |r| match r {
                            FileResponse::Chunk(d)
                                if d.len() == len && blake3::hash(&d).as_bytes() == &expected =>
                            {
                                Some(d)
                            }
                            _ => None,
                        })
                        .await?;
                    io::Result::Ok((offset, data))
                });
                next += 1;
            }
            let Some(chunk) = in_flight.next().await else {
                break;
            };
            let (offset, data) = chunk?;
            file.seek(io::SeekFrom::Start(offset)).await?;
            file.write_all(&data).await?;
            if let Ok(mut t) = last.lock() {
                *t = Instant::now();
            }
            received += data.len() as u64;
            progress(received, size);
        }
        file.flush().await
    }

    // Asks again, waiting a little longer each time, while the request fails or `accept`
    // rejects the answer (a lost or damaged chunk), until `stalled`. A refusal ends it at once.
    async fn ask_until<T>(
        &self,
        peer: PeerId,
        request: FileRequest,
        stalled: &impl Fn() -> bool,
        accept: impl Fn(FileResponse) -> Option<T>,
    ) -> io::Result<T> {
        let mut wait = Duration::ZERO;
        loop {
            let last = match self.ask(peer, request.clone()).await {
                Ok(FileResponse::Refused) => {
                    return Err(io::Error::other(
                        "peer refused the file, it may have changed since it was offered",
                    ));
                }
                Ok(response) => match accept(response) {
                    Some(v) => return Ok(v),
                    None => io::Error::new(io::ErrorKind::InvalidData, "damaged data"),
                },
                Err(e) => e,
            };
            if stalled() {
                return Err(last);
            }
            wait = (wait + RETRY_WAIT).min(MAX_RETRY_WAIT);
            tokio::time::sleep(wait).await;
        }
    }

    async fn ask(&self, peer: PeerId, request: FileRequest) -> io::Result<FileResponse> {
        let (reply, rx) = oneshot::channel();
        self.command(Command::File {
            peer,
            request,
            reply,
        })?;
        rx.await.map_err(io::Error::other)?
    }

    pub async fn decline_file(&self, from: PeerId, hash: [u8; 32]) -> io::Result<()> {
        self.ask(from, FileRequest::Decline { hash })
            .await
            .map(drop)
    }

    fn command(&self, c: Command) -> io::Result<()> {
        self.commands
            .send(c)
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "node stopped"))
    }
}

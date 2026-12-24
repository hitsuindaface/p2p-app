use std::collections::HashSet;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::stream::FuturesUnordered;
use libp2p::multiaddr::Protocol;
use libp2p::{Multiaddr, PeerId};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

use crate::crypto::file;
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

pub const RELAY_PORT: u16 = 47802;

// A relay as a user types it: a multiaddr, or host[:port] with RELAY_PORT by default.
pub fn parse_relay(s: &str) -> io::Result<Multiaddr> {
    let bad = |why: &str| io::Error::new(io::ErrorKind::InvalidInput, format!("{s:?}: {why}"));
    let s = s.trim();
    let addr: Multiaddr = if s.starts_with('/') {
        s.parse().map_err(|_| bad("not a multiaddr"))?
    } else {
        let (host, port) = match s.split_once(':') {
            Some((host, port)) => (host, port.parse().map_err(|_| bad("not a port"))?),
            None => (s, RELAY_PORT),
        };
        if host.is_empty() || host.contains(|c: char| c == '/' || c.is_whitespace()) {
            return Err(bad("not a host name"));
        }
        let kind = if host.parse::<std::net::Ipv4Addr>().is_ok() {
            "ip4"
        } else {
            "dns4"
        };
        format!("/{kind}/{host}/tcp/{port}")
            .parse()
            .map_err(|_| bad("not a host name"))?
    };
    if !addr.iter().any(|p| matches!(p, Protocol::Tcp(_))) {
        return Err(bad("needs a TCP port"));
    }
    if addr.iter().any(|p| matches!(p, Protocol::P2p(_))) {
        return Err(bad(
            "leave out /p2p/..., the relay's id is learned on connect",
        ));
    }
    Ok(addr)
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

// How data with a peer travels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Relay,
    HolePunched,
    Lan,
    // Straight to a public address, without hole punching.
    Direct,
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
    // Data with `peer` now travels this way: sent once per change.
    Route {
        peer: PeerId,
        route: Route,
    },
    // A peer found by the current search: LAN peers come first, DHT peers as they arrive.
    PeerFound(Peer),
    SearchDone,
}

pub(super) enum Command {
    Search,
    SetContacts(HashSet<PeerId>),
    SetRelays(Vec<Multiaddr>),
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

    // Turns on the connection gate (spec §3, T6): from now on only these peers may send chat
    // messages or files; anyone else is refused. Call it again whenever the contact list
    // changes. Until it is first called the gate is open, so every peer is allowed.
    pub fn set_contacts(&self, contacts: impl IntoIterator<Item = PeerId>) -> io::Result<()> {
        self.command(Command::SetContacts(contacts.into_iter().collect()))
    }

    // Registers with relays that are new and leaves the ones no longer listed.
    pub fn set_relays(&self, relays: Vec<Multiaddr>) -> io::Result<()> {
        self.command(Command::SetRelays(relays))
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
            move || file::hash_file(std::fs::File::open(&path)?)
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
        // Time of the last progress; Mutex rather than Cell so the future stays Send.
        let last = Mutex::new(Instant::now());
        let stalled = || last.lock().map_or(true, |t| t.elapsed() > GIVE_UP);
        let list = self
            .ask_until(from, FileRequest::Chunks { hash }, &stalled, |r| match r {
                FileResponse::Chunks(list) => file::check_chunk_list(&list, size, &hash),
                _ => None,
            })
            .await?;
        let chunks = list;

        // Sliding window: up to WINDOW chunks in flight, a new one asked as each arrives.
        let mut in_flight = FuturesUnordered::new();
        let (mut next, mut received) = (0, 0);
        loop {
            while in_flight.len() < WINDOW && next < chunks.len() {
                let (index, expected) = (next as u64, chunks[next]);
                let offset = index * CHUNK_SIZE as u64;
                let request = FileRequest::Chunk { hash, index };
                in_flight.push(async move {
                    let data = self
                        .ask_until(from, request, &stalled, |r| match r {
                            // T8: only the exact chunk the verified list promised is written.
                            FileResponse::Chunk(d)
                                if file::check_chunk(&d, size, index, &expected) =>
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_addresses() {
        for (typed, addr) in [
            ("p2p.luddes.dev", "/dns4/p2p.luddes.dev/tcp/47802"),
            (
                " relay.example.com:4001 ",
                "/dns4/relay.example.com/tcp/4001",
            ),
            ("203.0.113.5", "/ip4/203.0.113.5/tcp/47802"),
            ("/ip6/2001:db8::1/tcp/47802", "/ip6/2001:db8::1/tcp/47802"),
        ] {
            assert_eq!(parse_relay(typed).unwrap().to_string(), addr, "{typed}");
        }
        for bad in [
            "",
            "host:port",
            "a b",
            "/dns4/x.example",
            "/garbage",
            "/dns4/x.example/tcp/1/p2p/12D3KooWLEtrWbkXoYiHbXykuKFGMsxmbJ8cEs6XLTzJDdr89CJq",
        ] {
            assert!(parse_relay(bad).is_err(), "{bad:?}");
        }
    }
}

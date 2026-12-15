//! Real nodes that reach each other on localhost only: no mDNS, no internet needed.
//!
//! The node has no API to dial an address, so nodes find each other the way the app
//! does across the internet: through a relay. `LocalRelay` is a relay server on
//! 127.0.0.1 with no rate limits; every node started with `start_local_node` reserves
//! a circuit there, and `Node::send` to another node then goes through it.
//!
//! `RawPeer` is a plain libp2p swarm that speaks the chat and file protocols with any
//! bytes a test chooses. It plays the attacker (Mallory) or a malicious sender. It
//! dials a node directly, at the TCP port the test gave that node.
//!
//! The nodes still try to join the public DHT in the background. Without internet
//! those dials fail quickly and do not affect the tests.

use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;
use std::time::Duration;

use futures::StreamExt;
use libp2p::identity::Keypair;
use libp2p::request_response::{self, OutboundRequestId, ProtocolSupport};
use libp2p::swarm::dial_opts::{DialOpts, PeerCondition};
use libp2p::swarm::{DialError, NetworkBehaviour, SwarmEvent};
use libp2p::{Multiaddr, PeerId, Swarm, identify, noise, ping, relay, tcp, yamux};
use p2p_app::networking::protocol::{
    AckStatus, CHAT_PROTOCOL, ChatRequest, ChatResponse, FILE_PROTOCOL, FileRequest, FileResponse,
};
use p2p_app::{Config, Identity, Node};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep};

use super::Events;

// The derive expands to code rustc flags as unreachable (libp2p handlers with Infallible events).
#[allow(unreachable_code)]
mod behaviours {
    use super::*;

    #[derive(NetworkBehaviour)]
    pub struct RelayBehaviour {
        pub relay: relay::Behaviour,
        pub identify: identify::Behaviour,
        pub ping: ping::Behaviour,
    }

    #[derive(NetworkBehaviour)]
    pub struct RawBehaviour {
        pub chat: request_response::cbor::Behaviour<ChatRequest, ChatResponse>,
        pub file: request_response::cbor::Behaviour<FileRequest, FileResponse>,
    }
}
use behaviours::{RawBehaviour, RawBehaviourEvent, RelayBehaviour};

/// A TCP port that was free a moment ago and that no other test in this process got.
///
/// libp2p sets SO_REUSEPORT on its listeners, so two nodes given the same port would
/// both bind it and share its connections at random. The operating system can hand out
/// a just-released port again, so the ports given out are remembered.
pub fn free_port() -> u16 {
    static GIVEN: Mutex<BTreeSet<u16>> = Mutex::new(BTreeSet::new());
    loop {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .expect("no free TCP port")
            .port();
        if GIVEN.lock().unwrap().insert(port) {
            return port;
        }
    }
}

pub fn localhost(port: u16) -> Multiaddr {
    format!("/ip4/127.0.0.1/tcp/{port}").parse().unwrap()
}

/// A relay server on 127.0.0.1. Stops when dropped.
pub struct LocalRelay {
    pub addr: Multiaddr,
    task: JoinHandle<()>,
}

impl Drop for LocalRelay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl LocalRelay {
    pub fn start() -> LocalRelay {
        let addr = localhost(free_port());
        let mut swarm = libp2p::SwarmBuilder::with_new_identity()
            .with_tokio()
            .with_tcp(
                tcp::Config::default(),
                noise::Config::new,
                yamux::Config::default,
            )
            .unwrap()
            .with_behaviour(|key| {
                // No rate limits and no small circuit limits: all clients share 127.0.0.1,
                // and the C2 test sends 20 MB through one circuit.
                let mut cfg = relay::Config {
                    max_circuit_bytes: 1 << 30,
                    max_circuit_duration: Duration::from_secs(30 * 60),
                    max_reservations: 1024,
                    max_circuits: 1024,
                    max_circuits_per_peer: 64,
                    ..Default::default()
                };
                cfg.reservation_rate_limiters.clear();
                cfg.circuit_src_rate_limiters.clear();
                RelayBehaviour {
                    relay: relay::Behaviour::new(key.public().to_peer_id(), cfg),
                    identify: identify::Behaviour::new(identify::Config::new(
                        "/test-relay/1".into(),
                        key.public(),
                    )),
                    ping: ping::Behaviour::default(),
                }
            })
            .unwrap()
            .build();
        swarm.listen_on(addr.clone()).expect("relay cannot listen");
        // libp2p only offers the relay protocol once it has an external address.
        swarm.add_external_address(addr.clone());
        let task = tokio::spawn(async move {
            loop {
                swarm.select_next_some().await;
            }
        });
        LocalRelay { addr, task }
    }
}

/// A node started by a test, with the TCP port it listens on.
pub struct LocalNode {
    pub node: Node,
    pub events: Events,
    pub id: PeerId,
    pub port: u16,
}

impl LocalNode {
    pub fn addr(&self) -> Multiaddr {
        localhost(self.port)
    }
}

/// Starts a node with this key and username, LAN discovery off, and `relay` as its only relay.
pub fn start_local_node_with(
    keypair: Keypair,
    username: Option<&str>,
    relay: Option<&LocalRelay>,
) -> LocalNode {
    let port = free_port();
    let cfg = Config {
        identity: Identity {
            keypair,
            username: username.map(str::to_owned),
        },
        tcp_port: port,
        lan_discovery: false,
        relays: relay.map(|r| vec![r.addr.clone()]).unwrap_or_default(),
    };
    let (node, events) = Node::start(cfg).expect("node should start");
    let id = node.me().id;
    LocalNode {
        node,
        events,
        id,
        port,
    }
}

/// Starts a node with a fresh key and no username that uses `relay`.
pub fn start_local_node(relay: &LocalRelay) -> LocalNode {
    start_local_node_with(Keypair::generate_ed25519(), None, Some(relay))
}

/// Sends `text` from `from` to `to` until it is acknowledged; the first tries fail while
/// the nodes are still making their relay reservations. Returns the last error on timeout.
pub async fn send_until_delivered(
    from: &Node,
    to: PeerId,
    text: &[u8],
    limit: Duration,
) -> Result<(), String> {
    let deadline = Instant::now() + limit;
    loop {
        match from.send(to, text).await {
            Ok(()) => return Ok(()),
            Err(e) if Instant::now() >= deadline => return Err(e.to_string()),
            Err(_) => sleep(Duration::from_millis(200)).await,
        }
    }
}

/// Waits until `pick` finds a matching event, skipping others.
pub async fn next_event<T>(
    events: &mut Events,
    limit: Duration,
    pick: impl FnMut(&p2p_app::Event) -> Option<T>,
) -> Option<T> {
    super::wait_for(events, limit, pick).await
}

/// Answers the file requests a `RawPeer` receives.
pub type FileServer = Box<dyn FnMut(PeerId, FileRequest) -> FileResponse + Send>;

enum RawCommand {
    Dial(
        Multiaddr,
        Option<PeerId>,
        oneshot::Sender<Result<PeerId, DialError>>,
    ),
    Chat(
        PeerId,
        ChatRequest,
        oneshot::Sender<Result<ChatResponse, String>>,
    ),
    File(
        PeerId,
        FileRequest,
        oneshot::Sender<Result<FileResponse, String>>,
    ),
}

/// A plain libp2p swarm that speaks the app's protocols with whatever bytes a test gives it.
/// It answers incoming chat messages with Delivered and incoming file requests with
/// `server`. Stops when dropped.
pub struct RawPeer {
    pub id: PeerId,
    commands: mpsc::UnboundedSender<RawCommand>,
    task: JoinHandle<()>,
}

impl Drop for RawPeer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl RawPeer {
    /// `listen`: also listen on this address (for a peer others should dial).
    pub fn start(keypair: Keypair, listen: Option<Multiaddr>, server: FileServer) -> RawPeer {
        let mut swarm = libp2p::SwarmBuilder::with_existing_identity(keypair)
            .with_tokio()
            .with_tcp(
                tcp::Config::default(),
                noise::Config::new,
                yamux::Config::default,
            )
            .unwrap()
            .with_behaviour(|_| RawBehaviour {
                chat: request_response::cbor::Behaviour::new(
                    [(CHAT_PROTOCOL, ProtocolSupport::Full)],
                    request_response::Config::default(),
                ),
                file: request_response::cbor::Behaviour::new(
                    [(FILE_PROTOCOL, ProtocolSupport::Full)],
                    request_response::Config::default(),
                ),
            })
            .unwrap()
            .with_swarm_config(|c| c.with_idle_connection_timeout(Duration::from_secs(60)))
            .build();
        if let Some(addr) = listen {
            swarm.listen_on(addr).expect("raw peer cannot listen");
        }
        let id = *swarm.local_peer_id();
        let (commands, rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(drive(swarm, rx, server));
        RawPeer { id, commands, task }
    }

    /// Dials `addr`, expecting `peer` there if given. Returns who answered, or the dial error.
    pub async fn dial(&self, addr: Multiaddr, peer: Option<PeerId>) -> Result<PeerId, DialError> {
        let (tx, rx) = oneshot::channel();
        let _ = self.commands.send(RawCommand::Dial(addr, peer, tx));
        rx.await.expect("raw peer stopped")
    }

    pub async fn chat(&self, to: PeerId, request: ChatRequest) -> Result<ChatResponse, String> {
        let (tx, rx) = oneshot::channel();
        let _ = self.commands.send(RawCommand::Chat(to, request, tx));
        rx.await.expect("raw peer stopped")
    }

    pub async fn file(&self, to: PeerId, request: FileRequest) -> Result<FileResponse, String> {
        let (tx, rx) = oneshot::channel();
        let _ = self.commands.send(RawCommand::File(to, request, tx));
        rx.await.expect("raw peer stopped")
    }
}

/// Answers every file request with Refused.
pub fn refuse_files() -> FileServer {
    Box::new(|_, _| FileResponse::Refused)
}

pub fn delivered(response: &Result<ChatResponse, String>) -> bool {
    matches!(response, Ok(r) if r.status == AckStatus::Delivered)
}

async fn drive(
    mut swarm: Swarm<RawBehaviour>,
    mut commands: mpsc::UnboundedReceiver<RawCommand>,
    mut server: FileServer,
) {
    type Dials = Vec<(
        libp2p::swarm::ConnectionId,
        oneshot::Sender<Result<PeerId, DialError>>,
    )>;
    let mut dials: Dials = Vec::new();
    let mut chats: HashMap<OutboundRequestId, oneshot::Sender<Result<ChatResponse, String>>> =
        HashMap::new();
    let mut files: HashMap<OutboundRequestId, oneshot::Sender<Result<FileResponse, String>>> =
        HashMap::new();
    loop {
        tokio::select! {
            cmd = commands.recv() => match cmd {
                None => return,
                Some(RawCommand::Dial(addr, peer, reply)) => {
                    let opts = match peer {
                        // Always: a test may dial a peer it is already connected to, at another address.
                        Some(p) => DialOpts::peer_id(p)
                            .condition(PeerCondition::Always)
                            .addresses(vec![addr])
                            .build(),
                        None => DialOpts::unknown_peer_id().address(addr).build(),
                    };
                    let id = opts.connection_id();
                    match swarm.dial(opts) {
                        Ok(()) => dials.push((id, reply)),
                        Err(e) => { let _ = reply.send(Err(e)); }
                    }
                }
                Some(RawCommand::Chat(to, request, reply)) => {
                    let id = swarm.behaviour_mut().chat.send_request(&to, request);
                    chats.insert(id, reply);
                }
                Some(RawCommand::File(to, request, reply)) => {
                    let id = swarm.behaviour_mut().file.send_request(&to, request);
                    files.insert(id, reply);
                }
            },
            ev = swarm.select_next_some() => match ev {
                SwarmEvent::ConnectionEstablished { peer_id, connection_id, .. } => {
                    if let Some(i) = dials.iter().position(|(c, _)| *c == connection_id) {
                        let _ = dials.swap_remove(i).1.send(Ok(peer_id));
                    }
                }
                SwarmEvent::OutgoingConnectionError { connection_id, error, .. } => {
                    if let Some(i) = dials.iter().position(|(c, _)| *c == connection_id) {
                        let _ = dials.swap_remove(i).1.send(Err(error));
                    }
                }
                SwarmEvent::Behaviour(RawBehaviourEvent::Chat(ev)) => match ev {
                    request_response::Event::Message { message, .. } => match message {
                        request_response::Message::Request { channel, .. } => {
                            let ack = ChatResponse { msg_id: None, status: AckStatus::Delivered };
                            let _ = swarm.behaviour_mut().chat.send_response(channel, ack);
                        }
                        request_response::Message::Response { request_id, response } => {
                            if let Some(r) = chats.remove(&request_id) {
                                let _ = r.send(Ok(response));
                            }
                        }
                    },
                    request_response::Event::OutboundFailure { request_id, error, .. } => {
                        if let Some(r) = chats.remove(&request_id) {
                            let _ = r.send(Err(error.to_string()));
                        }
                    }
                    _ => {}
                },
                SwarmEvent::Behaviour(RawBehaviourEvent::File(ev)) => match ev {
                    request_response::Event::Message { peer, message, .. } => match message {
                        request_response::Message::Request { request, channel, .. } => {
                            let response = server(peer, request);
                            let _ = swarm.behaviour_mut().file.send_response(channel, response);
                        }
                        request_response::Message::Response { request_id, response } => {
                            if let Some(r) = files.remove(&request_id) {
                                let _ = r.send(Ok(response));
                            }
                        }
                    },
                    request_response::Event::OutboundFailure { request_id, error, .. } => {
                        if let Some(r) = files.remove(&request_id) {
                            let _ = r.send(Err(error.to_string()));
                        }
                    }
                    _ => {}
                },
                _ => {}
            },
        }
    }
}

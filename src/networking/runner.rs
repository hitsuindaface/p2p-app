use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Seek, SeekFrom};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::StreamExt;
use libp2p::kad::{self, GetProvidersOk, QueryResult};
use libp2p::multiaddr::Protocol;
use libp2p::request_response::{self, OutboundRequestId};
use libp2p::swarm::dial_opts::DialOpts;
use libp2p::swarm::{ConnectionId, SwarmEvent};
use libp2p::{Multiaddr, PeerId, Swarm, dcutr, identify, mdns, ping};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use crate::crypto::envelope::{Kind, Rejected};
use crate::crypto::error::RejectReason;
use crate::crypto::file;
use crate::crypto::gate::{self, PeerStatus, Protocol as GateProtocol};
use crate::crypto::identity::Identity as SigningKey;
use crate::networking::identity::valid_username;
use crate::networking::node::{Command, Event, Peer, Route};
use crate::networking::protocol::{
    AckStatus, CHUNK_SIZE, ChatRequest, ChatResponse, FileOffer, FileRequest, FileResponse,
    open_message, open_offer, seal_message, seal_offer,
};
use crate::networking::swarm::{Behaviour, BehaviourEvent, current_hour, provider_key};

// A search ends after this even if DHT queries are still running.
const SEARCH_WAIT: Duration = Duration::from_secs(10);
// A peer that publishes its relay addresses is usually found within a second or two.
const LOOKUP_WAIT: Duration = Duration::from_secs(5);
const RELAY_RETRY: Duration = Duration::from_secs(30);
// A started transfer fails on the sending side if the receiver asks for nothing for this long;
// as long as the receiver's own give-up time, which outlasts the relay's circuit rate limit.
const TRANSFER_STALL: Duration = Duration::from_secs(180);

pub(super) fn spawn(
    swarm: Swarm<Behaviour>,
    key: SigningKey,
    username: Option<String>,
    relays: Vec<Multiaddr>,
) -> (
    mpsc::UnboundedSender<Command>,
    mpsc::UnboundedReceiver<Event>,
) {
    let (events, events_rx) = mpsc::unbounded_channel();
    let (commands, commands_rx) = mpsc::unbounded_channel();
    let runner = Runner {
        swarm,
        me: key.peer_id(),
        key,
        seen: HashSet::new(),
        contacts: None,
        username,
        events,
        relays,
        relay_dials: HashMap::new(),
        relays_up: HashMap::new(),
        names: HashMap::new(),
        lan: HashSet::new(),
        hour: current_hour(),
        search: None,
        sends: HashMap::new(),
        file_sends: HashMap::new(),
        lookups: HashMap::new(),
        offers: HashMap::new(),
        incoming: HashMap::new(),
        conns: HashMap::new(),
        routes: HashMap::new(),
        dial_errors: HashMap::new(),
    };
    tokio::spawn(runner.run(commands_rx));
    (commands, events_rx)
}

struct Offer {
    path: PathBuf,
    size: u64,
    chunks: Vec<[u8; 32]>,
    // Chunks the receiver has fetched at least once, and their bytes.
    served: HashSet<u64>,
    sent: u64,
    // When the receiver last fetched something; None until they accept.
    last_fetch: Option<Instant>,
    // Resolved once the receiver reports the whole file arrived, or declined.
    done: Option<oneshot::Sender<io::Result<()>>>,
}

type Pending<Req, Res> = (PeerId, Option<Req>, oneshot::Sender<io::Result<Res>>);

// Requests that could not reach a peer, waiting for a DHT lookup of the relay addresses it
// published: peers on different relays only learn each other's that way.
struct Lookup {
    queries: HashSet<kad::QueryId>,
    deadline: Instant,
    chat: Vec<(ChatRequest, oneshot::Sender<io::Result<()>>)>,
    file: Vec<(FileRequest, oneshot::Sender<io::Result<FileResponse>>)>,
}

struct Search {
    queries: HashSet<kad::QueryId>,
    seen: HashSet<PeerId>,
    deadline: Instant,
}

// Owns the swarm and drives it; Node talks to it through commands.
struct Runner {
    swarm: Swarm<Behaviour>,
    // Signs outgoing envelopes; the same key the swarm authenticates with.
    key: SigningKey,
    me: PeerId,
    // (sender, msg_id) pairs already accepted, for check 7. In memory only for now:
    // lost on restart and never pruned until storage takes over (spec §11).
    seen: HashSet<(PeerId, [u8; 16])>,
    // The gate's contact list; None until the app sets one, which leaves the gate open.
    contacts: Option<HashSet<PeerId>>,
    username: Option<String>,
    events: mpsc::UnboundedSender<Event>,
    relays: Vec<Multiaddr>,
    relay_dials: HashMap<ConnectionId, Multiaddr>,
    relays_up: HashMap<PeerId, Multiaddr>,
    names: HashMap<PeerId, String>,
    lan: HashSet<PeerId>,
    hour: u64,
    search: Option<Search>,
    // With the request while it may still be retried after a lookup.
    sends: HashMap<OutboundRequestId, Pending<ChatRequest, ()>>,
    file_sends: HashMap<OutboundRequestId, Pending<FileRequest, FileResponse>>,
    lookups: HashMap<PeerId, Lookup>,
    // Files offered, by receiver and hash; only that receiver may fetch them.
    offers: HashMap<(PeerId, [u8; 32]), Offer>,
    // Sizes of files peers offered us, by sender and hash.
    incoming: HashMap<(PeerId, [u8; 32]), u64>,
    // Open connections per peer, with whether each goes through a relay.
    conns: HashMap<PeerId, Vec<(ConnectionId, Route)>>,
    // The route last reported per peer.
    routes: HashMap<PeerId, Route>,
    // Last reason a dial to a peer failed; request_response only reports "failed to dial".
    dial_errors: HashMap<PeerId, String>,
}

impl Runner {
    async fn run(mut self, mut commands: mpsc::UnboundedReceiver<Command>) {
        let mut relay_tick = tokio::time::interval(RELAY_RETRY);
        let mut search_tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                _ = relay_tick.tick() => self.dial_relays(),
                _ = search_tick.tick() => {
                    self.end_search_if_done();
                    self.rotate_key();
                    self.fail_stalled();
                    let overdue: Vec<_> = self
                        .lookups
                        .iter()
                        .filter(|(_, l)| l.deadline <= Instant::now())
                        .map(|(peer, _)| *peer)
                        .collect();
                    for peer in overdue {
                        self.retry(peer);
                    }
                }
                cmd = commands.recv() => match cmd {
                    Some(cmd) => self.command(cmd),
                    None => {
                        // Local only: DHT servers keep our announcement until it expires.
                        self.swarm.behaviour_mut().kad.stop_providing(&provider_key(self.hour));
                        return;
                    }
                },
                ev = self.swarm.select_next_some() => self.swarm_event(ev),
            }
        }
    }

    fn dial_relays(&mut self) {
        for addr in &self.relays {
            if self
                .relays_up
                .values()
                .chain(self.relay_dials.values())
                .any(|a| a == addr)
            {
                continue;
            }
            let opts = DialOpts::unknown_peer_id().address(addr.clone()).build();
            let id = opts.connection_id();
            if self.swarm.dial(opts).is_ok() {
                self.relay_dials.insert(id, addr.clone());
            }
        }
    }

    fn rotate_key(&mut self) {
        let hour = current_hour();
        if hour == self.hour {
            return;
        }
        let kad = &mut self.swarm.behaviour_mut().kad;
        kad.stop_providing(&provider_key(self.hour));
        let _ = kad.start_providing(provider_key(hour));
        self.hour = hour;
    }

    fn command(&mut self, cmd: Command) {
        match cmd {
            Command::SetContacts(contacts) => self.contacts = Some(contacts),
            Command::SetRelays(relays) => {
                for (peer, addr) in &self.relays_up {
                    if !relays.contains(addr) {
                        let _ = self.swarm.disconnect_peer_id(*peer);
                    }
                }
                self.relays = relays;
                self.dial_relays();
            }
            Command::Search => {
                let kad = &mut self.swarm.behaviour_mut().kad;
                if let Some(old) = self.search.take() {
                    for id in old.queries {
                        if let Some(mut q) = kad.query_mut(&id) {
                            q.finish();
                        }
                    }
                }
                let queries = [self.hour, self.hour - 1]
                    .into_iter()
                    .map(|hour| kad.get_providers(provider_key(hour)))
                    .collect();
                self.search = Some(Search {
                    queries,
                    seen: HashSet::new(),
                    deadline: Instant::now() + SEARCH_WAIT,
                });
                let lan: Vec<_> = self.lan.iter().copied().collect();
                self.found(lan);
            }
            Command::Send { to, data, reply } => {
                // Noise encrypts the connection; the envelope adds proof of authorship.
                let blob = match seal_message(&self.key, &to, &data) {
                    Ok(b) => b,
                    Err(e) => return drop(reply.send(Err(e))),
                };
                let request = ChatRequest {
                    username: self.username.clone(),
                    blob,
                };
                self.send_chat(to, request, true, reply);
            }
            Command::OfferFile {
                to,
                path,
                hash,
                name,
                size,
                chunks,
                caption,
                reply,
                done,
            } => {
                let offer = Offer {
                    path,
                    size,
                    chunks,
                    served: HashSet::new(),
                    sent: 0,
                    last_fetch: None,
                    done: Some(done),
                };
                self.offers.insert((to, hash), offer);
                let offer = FileOffer {
                    hash,
                    name,
                    size,
                    caption,
                };
                let envelope = match seal_offer(&self.key, &to, &offer) {
                    Ok(e) => e,
                    Err(e) => {
                        self.offers.remove(&(to, hash));
                        return drop(reply.send(Err(e)));
                    }
                };
                let request = FileRequest::Offer {
                    username: self.username.clone(),
                    envelope,
                };
                self.send_file(to, request, true, reply);
            }
            Command::Accept { peer, hash, size } => {
                let _ = size.send(self.incoming.get(&(peer, hash)).copied());
            }
            Command::File {
                peer,
                request,
                reply,
            } => {
                if let FileRequest::Decline { hash } = &request {
                    self.incoming.remove(&(peer, *hash));
                }
                self.send_file(peer, request, true, reply);
            }
        }
    }

    fn send_chat(
        &mut self,
        to: PeerId,
        request: ChatRequest,
        may_retry: bool,
        reply: oneshot::Sender<io::Result<()>>,
    ) {
        self.add_relay_addresses(to);
        let id = self
            .swarm
            .behaviour_mut()
            .chat
            .send_request(&to, request.clone());
        self.sends
            .insert(id, (to, may_retry.then_some(request), reply));
    }

    fn send_file(
        &mut self,
        to: PeerId,
        request: FileRequest,
        may_retry: bool,
        reply: oneshot::Sender<io::Result<FileResponse>>,
    ) {
        self.add_relay_addresses(to);
        let id = self
            .swarm
            .behaviour_mut()
            .file
            .send_request(&to, request.clone());
        self.file_sends
            .insert(id, (to, may_retry.then_some(request), reply));
    }

    fn look_up(&mut self, peer: PeerId) -> &mut Lookup {
        let hours = [self.hour, self.hour - 1];
        let kad = &mut self.swarm.behaviour_mut().kad;
        self.lookups.entry(peer).or_insert_with(|| Lookup {
            queries: hours
                .into_iter()
                .map(|hour| kad.get_providers(provider_key(hour)))
                .collect(),
            deadline: Instant::now() + LOOKUP_WAIT,
            chat: Vec::new(),
            file: Vec::new(),
        })
    }

    // Sends what waited for the lookup once more. Kad only knows the addresses it found while
    // its queries run, so they are left to finish on their own.
    fn retry(&mut self, peer: PeerId) {
        let Some(lookup) = self.lookups.remove(&peer) else {
            return;
        };
        for (request, reply) in lookup.chat {
            self.send_chat(peer, request, false, reply);
        }
        for (request, reply) in lookup.file {
            self.send_file(peer, request, false, reply);
        }
    }

    // Requests are spread over all connections to a peer, so once one got through a direct
    // connection, drop the relayed ones. Only then: a hole-punched connection can come up and
    // still carry nothing.
    fn direct_works<Req, Res>(&mut self, event: &request_response::Event<Req, Res>) {
        let request_response::Event::Message {
            peer,
            connection_id,
            ..
        } = event
        else {
            return;
        };
        let Some(conns) = self.conns.get(peer) else {
            return;
        };
        if conns
            .iter()
            .any(|(id, route)| id == connection_id && *route != Route::Relay)
        {
            for (id, _) in conns.iter().filter(|(_, route)| *route == Route::Relay) {
                self.swarm.close_connection(*id);
            }
        }
    }

    fn route_used<Req, Res>(&mut self, event: &request_response::Event<Req, Res>) {
        let request_response::Event::Message {
            peer,
            connection_id,
            ..
        } = event
        else {
            return;
        };
        let route = self
            .conns
            .get(peer)
            .and_then(|c| c.iter().find(|(id, _)| id == connection_id))
            .map(|(_, route)| *route);
        if let Some(route) = route
            && self.routes.insert(*peer, route) != Some(route)
        {
            let _ = self.events.send(Event::Route { peer: *peer, route });
        }
    }

    // Peers behind NAT are reachable through any relay we share; DCUtR then upgrades to direct.
    fn add_relay_addresses(&mut self, peer: PeerId) {
        for (relay, addr) in &self.relays_up {
            let circuit = addr
                .clone()
                .with(Protocol::P2p(*relay))
                .with(Protocol::P2pCircuit);
            self.swarm.add_peer_address(peer, circuit);
        }
    }

    fn swarm_event(&mut self, event: SwarmEvent<BehaviourEvent>) {
        match event {
            SwarmEvent::ConnectionEstablished {
                peer_id,
                connection_id,
                endpoint,
                ..
            } => {
                let route = if endpoint.is_relayed() {
                    Route::Relay
                } else if is_public(endpoint.get_remote_address()) {
                    Route::Direct
                } else {
                    Route::Lan
                };
                self.conns
                    .entry(peer_id)
                    .or_default()
                    .push((connection_id, route));
                if let Some(addr) = self.relay_dials.remove(&connection_id) {
                    // Removed while the dial was under way.
                    if !self.relays.contains(&addr) {
                        self.swarm.close_connection(connection_id);
                    } else {
                        let circuit = addr
                            .clone()
                            .with(Protocol::P2p(peer_id))
                            .with(Protocol::P2pCircuit);
                        if let Err(e) = self.swarm.listen_on(circuit) {
                            eprintln!("[node] relay reservation at {addr} failed: {e}");
                        }
                        self.relays_up.insert(peer_id, addr);
                    }
                }
            }
            SwarmEvent::NewListenAddr { address, .. }
                if address.iter().any(|p| p == Protocol::P2pCircuit) =>
            {
                // DHT servers drop provider records without addresses, so announce the relay circuit and provide again.
                self.swarm.add_external_address(address);
                let _ = self
                    .swarm
                    .behaviour_mut()
                    .kad
                    .start_providing(provider_key(self.hour));
            }
            SwarmEvent::OutgoingConnectionError {
                connection_id,
                peer_id,
                error,
            } => {
                if let Some(addr) = self.relay_dials.remove(&connection_id) {
                    eprintln!("[node] relay {addr} unreachable: {error}");
                } else if let Some(peer) = peer_id
                    // Only peers we are sending to; DHT lookups dial many peers that fail.
                    && (self.sends.values().any(|(to, ..)| *to == peer)
                        || self.file_sends.values().any(|(to, ..)| *to == peer))
                {
                    self.dial_errors
                        .insert(peer, dial_reason(&error.to_string()));
                }
            }
            SwarmEvent::ListenerClosed {
                addresses, reason, ..
            } => {
                // A lost or refused relay reservation: forget the relay so the retry tick dials it again.
                for addr in addresses
                    .iter()
                    .filter(|a| a.iter().any(|p| p == Protocol::P2pCircuit))
                {
                    if let Err(e) = &reason {
                        eprintln!("[node] relay reservation {addr} closed: {e}");
                    }
                    self.swarm.remove_external_address(addr);
                    let relay = addr.iter().find_map(|p| match p {
                        Protocol::P2p(id) => Some(id),
                        _ => None,
                    });
                    if let Some(relay) = relay {
                        self.relays_up.remove(&relay);
                    }
                }
            }
            SwarmEvent::ConnectionClosed {
                peer_id,
                connection_id,
                num_established,
                ..
            } => {
                if let Some(c) = self.conns.get_mut(&peer_id) {
                    c.retain(|(id, _)| *id != connection_id);
                }
                if num_established == 0 {
                    self.conns.remove(&peer_id);
                    self.routes.remove(&peer_id);
                    self.relays_up.remove(&peer_id);
                }
            }
            SwarmEvent::Behaviour(BehaviourEvent::Mdns(mdns::Event::Discovered(found))) => {
                for (peer, addr) in found {
                    self.swarm.add_peer_address(peer, addr);
                    if self.lan.insert(peer) {
                        self.found([peer]);
                    }
                }
            }
            SwarmEvent::Behaviour(BehaviourEvent::Mdns(mdns::Event::Expired(gone))) => {
                for (peer, _) in gone {
                    self.lan.remove(&peer);
                }
            }
            SwarmEvent::Behaviour(BehaviourEvent::Identify(identify::Event::Received {
                peer_id,
                info,
                ..
            })) => {
                // Feed DHT servers we meet into the routing table. Only public addresses, so a peer
                // cannot make us dial hosts on our own network; a few per peer is plenty.
                if info.protocols.contains(&kad::PROTOCOL_NAME) {
                    for addr in info.listen_addrs.into_iter().filter(is_public).take(8) {
                        self.swarm.behaviour_mut().kad.add_address(&peer_id, addr);
                    }
                }
            }
            SwarmEvent::Behaviour(BehaviourEvent::Kad(kad::Event::OutboundQueryProgressed {
                id,
                result,
                step,
                ..
            })) => {
                let ready: Vec<PeerId> = self
                    .lookups
                    .iter_mut()
                    .filter(|(_, l)| l.queries.contains(&id))
                    .filter_map(|(peer, l)| {
                        if step.last {
                            l.queries.remove(&id);
                        }
                        let found = matches!(&result, QueryResult::GetProviders(Ok(
                            GetProvidersOk::FoundProviders { providers, .. }
                        )) if providers.contains(peer));
                        (found || l.queries.is_empty()).then_some(*peer)
                    })
                    .collect();
                for peer in ready {
                    self.retry(peer);
                }
                if let QueryResult::GetProviders(Ok(GetProvidersOk::FoundProviders {
                    providers,
                    ..
                })) = result
                    && self
                        .search
                        .as_ref()
                        .is_some_and(|s| s.queries.contains(&id))
                {
                    self.found(providers);
                }
                if step.last
                    && let Some(search) = &mut self.search
                {
                    search.queries.remove(&id);
                }
                self.end_search_if_done();
            }
            SwarmEvent::Behaviour(BehaviourEvent::Ping(ping::Event {
                connection,
                result: Err(e),
                ..
            })) if !matches!(e, ping::Failure::Unsupported) => {
                self.swarm.close_connection(connection);
            }
            SwarmEvent::Behaviour(BehaviourEvent::Dcutr(dcutr::Event {
                remote_peer_id,
                result: Ok(connection),
            })) => {
                if let Some(c) = self.conns.get_mut(&remote_peer_id) {
                    for (id, route) in c.iter_mut() {
                        if *id == connection && *route == Route::Direct {
                            *route = Route::HolePunched;
                        }
                    }
                }
            }
            SwarmEvent::Behaviour(BehaviourEvent::Chat(event)) => {
                self.route_used(&event);
                self.direct_works(&event);
                self.chat_event(event)
            }
            SwarmEvent::Behaviour(BehaviourEvent::File(event)) => {
                self.route_used(&event);
                self.direct_works(&event);
                self.file_event(event)
            }
            _ => {}
        }
    }

    // Reports peers of the running search that were not reported yet.
    fn found(&mut self, peers: impl IntoIterator<Item = PeerId>) {
        let own = *self.swarm.local_peer_id();
        let Some(search) = &mut self.search else {
            return;
        };
        for id in peers {
            if id == own || self.relays_up.contains_key(&id) || !search.seen.insert(id) {
                continue;
            }
            let _ = self.events.send(Event::PeerFound(Peer {
                id,
                username: self.names.get(&id).cloned(),
                lan: self.lan.contains(&id),
            }));
        }
    }

    fn end_search_if_done(&mut self) {
        if self
            .search
            .as_ref()
            .is_some_and(|s| s.queries.is_empty() || s.deadline <= Instant::now())
        {
            self.search = None;
            let _ = self.events.send(Event::SearchDone);
        }
    }

    fn chat_event(&mut self, event: request_response::Event<ChatRequest, ChatResponse>) {
        match event {
            request_response::Event::Message { peer, message, .. } => match message {
                request_response::Message::Request {
                    request, channel, ..
                } => {
                    // `peer` is the PeerId Noise authenticated for this connection.
                    let (status, msg_id, payload) = if !self.allowed(&peer, GateProtocol::Chat) {
                        (AckStatus::Rejected, None, None)
                    } else {
                        match open_message(&request.blob, &peer, &self.me, &mut self.seen) {
                            Ok(p) => (AckStatus::Delivered, Some(p.msg_id), Some(p)),
                            // The sender retried after losing our Ack: confirm, don't show twice.
                            Err(Rejected {
                                reason: RejectReason::Replay,
                                msg_id,
                            }) => (AckStatus::Delivered, msg_id, None),
                            Err(r) => {
                                // Log the check that failed, never the content (T11).
                                eprintln!(
                                    "[node] message from {peer} rejected at check {}",
                                    r.reason
                                );
                                (AckStatus::Rejected, r.msg_id, None)
                            }
                        }
                    };
                    let _ = self
                        .swarm
                        .behaviour_mut()
                        .chat
                        .send_response(channel, ChatResponse { msg_id, status });
                    // File offers and receipts are not handled yet.
                    let Some(payload) = payload.filter(|p| p.kind == Kind::Text) else {
                        return;
                    };
                    let username = Some(request.username).filter(valid_username).flatten();
                    if let Some(name) = &username {
                        self.names.insert(peer, name.clone());
                    }
                    let from = Peer {
                        id: peer,
                        username,
                        lan: self.lan.contains(&peer),
                    };
                    let _ = self.events.send(Event::Message {
                        from,
                        data: payload.body,
                    });
                }
                request_response::Message::Response {
                    request_id,
                    response,
                } => {
                    self.dial_errors.remove(&peer);
                    if let Some((.., reply)) = self.sends.remove(&request_id) {
                        let result = match response.status {
                            AckStatus::Delivered => Ok(()),
                            AckStatus::Rejected => {
                                Err(io::Error::other("the peer rejected the message"))
                            }
                        };
                        let _ = reply.send(result);
                    }
                }
            },
            request_response::Event::OutboundFailure {
                peer,
                request_id,
                error,
                ..
            } => {
                if let Some((_, request, reply)) = self.sends.remove(&request_id) {
                    if let (request_response::OutboundFailure::DialFailure, Some(request)) =
                        (&error, request)
                    {
                        self.look_up(peer).chat.push((request, reply));
                        return;
                    }
                    let reason = match (&error, self.dial_errors.remove(&peer)) {
                        (request_response::OutboundFailure::DialFailure, Some(r)) => r,
                        _ => error.to_string(),
                    };
                    let _ = reply.send(Err(io::Error::other(reason)));
                }
            }
            _ => {}
        }
    }

    fn serve_chunk(&mut self, peer: PeerId, hash: [u8; 32], index: u64) -> FileResponse {
        let Some(offer) = self.offers.get_mut(&(peer, hash)) else {
            return FileResponse::Refused;
        };
        let Some(data) = offer.chunks.get(index as usize).and_then(|p| {
            read_chunk(&offer.path, index)
                .ok()
                .filter(|d| file::chunk_hash(d) == *p)
        }) else {
            return FileResponse::Refused;
        };
        offer.last_fetch = Some(Instant::now());
        if offer.served.insert(index) {
            offer.sent += data.len() as u64;
            let _ = self.events.send(Event::FileProgress {
                to: peer,
                hash,
                sent: offer.sent,
                total: offer.size,
            });
        }
        FileResponse::Chunk(data)
    }

    fn fail_stalled(&mut self) {
        for offer in self.offers.values_mut() {
            if offer
                .last_fetch
                .is_some_and(|t| t.elapsed() > TRANSFER_STALL)
                && let Some(done) = offer.done.take()
            {
                let _ = done.send(Err(io::Error::other("transfer stalled, peer unreachable")));
            }
        }
    }

    // Spec §3: with a contact list set, only contacts may use chat and file; everyone else,
    // including blocked peers, gets nothing. Refusals are logged without content (T11).
    fn allowed(&self, peer: &PeerId, protocol: GateProtocol) -> bool {
        let status = match &self.contacts {
            None => PeerStatus::Trusted,
            Some(c) if c.contains(peer) => PeerStatus::Trusted,
            Some(_) => PeerStatus::Unknown,
        };
        let ok = gate::is_allowed(status, protocol);
        if !ok {
            eprintln!("[node] {protocol:?} request from {peer} refused: not a contact");
        }
        ok
    }

    fn file_event(&mut self, event: request_response::Event<FileRequest, FileResponse>) {
        match event {
            request_response::Event::Message { peer, message, .. } => match message {
                request_response::Message::Request {
                    request, channel, ..
                } => {
                    let response = if !self.allowed(&peer, GateProtocol::File) {
                        FileResponse::Refused
                    } else {
                        match request {
                            FileRequest::Offer { username, envelope } => {
                                match open_offer(&envelope, &peer, &self.me, &mut self.seen) {
                                    Err(r) => {
                                        // Log the check that failed, never the content (T11).
                                        eprintln!(
                                            "[node] file offer from {peer} rejected at check {}",
                                            r.reason
                                        );
                                        FileResponse::Refused
                                    }
                                    Ok(FileOffer {
                                        hash,
                                        name,
                                        size,
                                        caption,
                                    }) => {
                                        let name = safe_file_name(&name);
                                        self.incoming.insert((peer, hash), size);
                                        let username =
                                            Some(username).filter(valid_username).flatten();
                                        if let Some(name) = &username {
                                            self.names.insert(peer, name.clone());
                                        }
                                        let from = Peer {
                                            id: peer,
                                            username,
                                            lan: self.lan.contains(&peer),
                                        };
                                        let _ = self.events.send(Event::FileOffer {
                                            from,
                                            hash,
                                            name,
                                            size,
                                            caption,
                                        });
                                        FileResponse::Ok
                                    }
                                }
                            }
                            FileRequest::Chunks { hash } => {
                                match self.offers.get_mut(&(peer, hash)) {
                                    Some(offer) => {
                                        offer.last_fetch = Some(Instant::now());
                                        FileResponse::Chunks(offer.chunks.concat())
                                    }
                                    None => FileResponse::Refused,
                                }
                            }
                            FileRequest::Chunk { hash, index } => {
                                self.serve_chunk(peer, hash, index)
                            }
                            FileRequest::Decline { hash } => {
                                if let Some(done) =
                                    self.offers.remove(&(peer, hash)).and_then(|o| o.done)
                                {
                                    let _ = done.send(Err(io::Error::other("declined")));
                                }
                                FileResponse::Ok
                            }
                            FileRequest::Done { hash } => {
                                if let Some(done) = self
                                    .offers
                                    .get_mut(&(peer, hash))
                                    .and_then(|o| o.done.take())
                                {
                                    let _ = done.send(Ok(()));
                                }
                                FileResponse::Ok
                            }
                        }
                    };
                    let _ = self
                        .swarm
                        .behaviour_mut()
                        .file
                        .send_response(channel, response);
                }
                request_response::Message::Response {
                    request_id,
                    response,
                } => {
                    self.dial_errors.remove(&peer);
                    if let Some((.., reply)) = self.file_sends.remove(&request_id) {
                        let _ = reply.send(Ok(response));
                    }
                }
            },
            request_response::Event::OutboundFailure {
                peer,
                request_id,
                error,
                ..
            } => {
                if let Some((_, request, reply)) = self.file_sends.remove(&request_id) {
                    if let (request_response::OutboundFailure::DialFailure, Some(request)) =
                        (&error, request)
                    {
                        self.look_up(peer).file.push((request, reply));
                        return;
                    }
                    let reason = match (&error, self.dial_errors.remove(&peer)) {
                        (request_response::OutboundFailure::DialFailure, Some(r)) => r,
                        _ => error.to_string(),
                    };
                    let _ = reply.send(Err(io::Error::other(reason)));
                }
            }
            _ => {}
        }
    }
}

// Blocks the runner for one small read; fine for local disks.
fn read_chunk(path: &Path, index: u64) -> io::Result<Vec<u8>> {
    let mut file = std::fs::File::open(path)?;
    file.seek(SeekFrom::Start(index * CHUNK_SIZE as u64))?;
    let mut buf = Vec::with_capacity(CHUNK_SIZE);
    file.take(CHUNK_SIZE as u64).read_to_end(&mut buf)?;
    Ok(buf)
}

// The name is only a suggestion from the peer: keep the last path part, drop characters that
// hide or reorder text, and avoid names Windows rejects or that hide the file.
fn safe_file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let clean: String = base
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
        })
        .map(|c| if ":*?\"<>|".contains(c) { '_' } else { c })
        .collect();
    let clean = clean
        .trim()
        .trim_start_matches('.')
        .trim_end_matches(['.', ' ']);
    if clean.is_empty() {
        "file".into()
    } else {
        clean.into()
    }
}

fn dial_reason(error: &str) -> String {
    if error.contains("no reservation") {
        "peer is offline or not connected to our relay".into()
    } else {
        format!("could not connect: {error}")
    }
}

// Only plain public IPs: DNS names could resolve to a private address.
fn is_public(addr: &Multiaddr) -> bool {
    match addr.iter().next() {
        Some(Protocol::Ip4(ip)) => is_public_v4(ip),
        Some(Protocol::Ip6(ip)) => match ip.to_ipv4() {
            // IPv4-mapped or -compatible addresses are checked as IPv4.
            Some(v4) => is_public_v4(v4),
            None => {
                let first = ip.segments()[0];
                !(ip.is_loopback()
                    || ip.is_unspecified()
                    || ip.is_multicast()
                    || ip.is_unique_local()
                    || ip.is_unicast_link_local()
                    || first & 0xffc0 == 0xfec0 // site-local
                    || first == 0x2002 // 6to4 embeds IPv4
                    || ip.segments()[..6] == [0x64, 0xff9b, 0, 0, 0, 0]) // NAT64 embeds IPv4
            }
        },
        _ => false,
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_multicast()
        || a == 0
        || a >= 240
        || a == 100 && (b & 0xc0) == 64 // shared/CGNAT, also Tailscale
        || a == 198 && (b & 0xfe) == 18) // benchmarking
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names() {
        for (name, safe) in [
            ("photo.jpg", "photo.jpg"),
            ("../../.bashrc", "bashrc"),
            ("/home/x/.ssh/authorized_keys", "authorized_keys"),
            ("..\\..\\evil.exe", "evil.exe"),
            ("invoice\u{202E}fdp.exe", "invoicefdp.exe"),
            ("a:b?.txt", "a_b_.txt"),
            ("..", "file"),
            ("", "file"),
            ("name. ", "name"),
        ] {
            assert_eq!(safe_file_name(name), safe, "{name:?}");
        }
    }

    #[test]
    fn public_addresses() {
        for (addr, public) in [
            ("/ip4/8.8.8.8/tcp/4001", true),
            ("/ip6/2001:4860:4860::8888/tcp/4001", true),
            ("/dns4/example.com/tcp/4001", false),
            ("/ip6/::ffff:192.168.0.1/tcp/4001", false),
            ("/ip6/2002:c0a8:1::1/tcp/4001", false),
            ("/ip4/198.18.0.1/tcp/4001", false),
            ("/ip4/240.0.0.1/tcp/4001", false),
            ("/ip4/192.168.0.1/tcp/4001", false),
            ("/ip4/127.0.0.1/tcp/4001", false),
            ("/ip4/100.64.0.1/tcp/4001", false),
            ("/ip6/::1/tcp/4001", false),
            ("/ip6/fd00::1/tcp/4001", false),
        ] {
            assert_eq!(is_public(&addr.parse().unwrap()), public, "{addr}");
        }
    }
}

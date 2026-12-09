use std::collections::HashSet;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use libp2p::multiaddr::Protocol;
use libp2p::swarm::{NetworkBehaviour, SwarmEvent};
use libp2p::{Multiaddr, PeerId, identify, noise, ping, relay, tcp, yamux};

use behaviour::{Behaviour, BehaviourEvent};

// The derive expands to code rustc flags as unreachable (libp2p handlers with Infallible events).
#[allow(unreachable_code)]
mod behaviour {
    use super::*;

    #[derive(NetworkBehaviour)]
    pub(super) struct Behaviour {
        pub(super) relay: relay::Behaviour,
        pub(super) identify: identify::Behaviour,
        pub(super) ping: ping::Behaviour,
    }
}

// Usage: relay-server <public multiaddr, e.g. /dns4/relay.example.com/tcp/47802> [listen port]
// The listen port defaults to the port in the public multiaddr.
#[tokio::main]
async fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    // libp2p only offers the relay protocol once the node has an external address.
    let external: Multiaddr = args
        .next()
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "usage: relay-server <public multiaddr> [port]",
            )
        })?
        .parse()
        .map_err(io::Error::other)?;
    let port: u16 = match args.next() {
        Some(p) => p.parse().map_err(io::Error::other)?,
        None => external
            .iter()
            .find_map(|p| {
                if let Protocol::Tcp(port) = p {
                    Some(port)
                } else {
                    None
                }
            })
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "public multiaddr has no /tcp port",
                )
            })?,
    };

    let ours: Arc<Mutex<HashSet<PeerId>>> = Arc::default();
    let is_ours = |ours: &Arc<Mutex<HashSet<PeerId>>>| {
        let ours = ours.clone();
        Box::new(move |peer, _: &Multiaddr, _| ours.lock().unwrap().contains(&peer))
    };
    let mut config = relay::Config {
        // The defaults (128 KiB, 2 min per circuit) only fit chat; files need more.
        max_circuit_bytes: 256 * 1024 * 1024,
        max_circuit_duration: Duration::from_secs(30 * 60),
        ..Default::default()
    };
    config.reservation_rate_limiters.push(is_ours(&ours));
    config.circuit_src_rate_limiters.push(is_ours(&ours));

    // A fresh key each start is fine: clients learn the relay's PeerId when they connect.
    let mut swarm = libp2p::SwarmBuilder::with_new_identity()
        .with_tokio()
        .with_tcp(
            tcp::Config::default(),
            noise::Config::new,
            yamux::Config::default,
        )
        .map_err(io::Error::other)?
        .with_behaviour(|key| Behaviour {
            relay: relay::Behaviour::new(key.public().to_peer_id(), config),
            identify: identify::Behaviour::new(identify::Config::new(
                "/p2penis-relay/1".into(),
                key.public(),
            )),
            ping: ping::Behaviour::default(),
        })
        .map_err(io::Error::other)?
        .build();

    swarm
        .listen_on(
            format!("/ip4/0.0.0.0/tcp/{port}")
                .parse()
                .map_err(io::Error::other)?,
        )
        .map_err(io::Error::other)?;
    swarm.add_external_address(external);
    println!("relay {} on tcp {port}", swarm.local_peer_id());

    let stop = shutdown();
    tokio::pin!(stop);
    loop {
        tokio::select! {
            ev = swarm.select_next_some() => {
                match ev {
                    SwarmEvent::Behaviour(BehaviourEvent::Relay(e)) => println!("{e:?}"),
                    SwarmEvent::Behaviour(BehaviourEvent::Identify(identify::Event::Received {
                        peer_id,
                        info,
                        ..
                    })) if info.protocol_version == "/p2penis/1" => {
                        ours.lock().unwrap().insert(peer_id);
                    }
                    SwarmEvent::ConnectionClosed { peer_id, num_established: 0, .. } => {
                        ours.lock().unwrap().remove(&peer_id);
                    }
                    _ => {}
                }
            }
            _ = &mut stop => return Ok(()),
        }
    }
}

// As PID 1 in a container nothing handles SIGTERM unless we do.
async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = term.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

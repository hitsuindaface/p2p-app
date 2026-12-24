// Temporary terminal frontend for testing the networking library; replaced by the real UI later.

use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use libp2p::identity::Keypair;
use p2p_app::storage::Store;
use p2p_app::{Config, Event, Identity, Node, Peer, parse_relay};
use tokio::io::{AsyncBufReadExt, BufReader};

const HELP: &str = "commands: list | send <index> <text> | sendfile <index or peer id> <path> | \
relays | addrelay <address> | removerelay <address> | quit (or Ctrl+C)";

// Usage: p2p-app [relay]...  (no arguments: the saved relays)
// Relays are saved in an encrypted database in P2P_DATA_DIR (default ~/.p2p-cli), opened with
// P2P_PASSPHRASE (default empty).
// With P2P_ACCEPT_DIR set, every file offered is accepted and saved in that folder.
pub async fn run() -> io::Result<()> {
    let dir = std::env::var_os("P2P_DATA_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|h| h.join(".p2p-cli")))
        .unwrap_or_else(|| PathBuf::from(".p2p-cli"));
    let passphrase = std::env::var("P2P_PASSPHRASE").unwrap_or_default();
    let store = Store::open(&dir, passphrase.as_bytes()).map_err(io::Error::other)?;
    let mut relays = std::env::args()
        .skip(1)
        .map(|a| parse_relay(&a))
        .collect::<io::Result<Vec<_>>>()?;
    if relays.is_empty() {
        relays = saved_relays(&store)?;
    }
    let cfg = Config {
        identity: placeholder_identity(),
        // Any free port: several copies on one machine would otherwise share a port.
        tcp_port: 0,
        lan_discovery: true,
        relays,
    };
    let (node, mut events) = Node::start(cfg)?;
    println!("{} ({})\n{HELP}", node.me().name(), node.me().id);

    // Filled by the event task as search results arrive; send looks up indexes here.
    let peers: Arc<Mutex<Vec<Peer>>> = Arc::default();
    let found = peers.clone();
    let accept_dir = std::env::var_os("P2P_ACCEPT_DIR").map(PathBuf::from);
    let receiver = node.clone();
    tokio::spawn(async move {
        while let Some(ev) = events.recv().await {
            if let (
                Some(dir),
                Event::FileOffer {
                    from, hash, name, ..
                },
            ) = (&accept_dir, &ev)
            {
                let dest = dir.join(format!("{}-{}", hex8(hash), name));
                tokio::spawn(receive(receiver.clone(), from.id, *hash, dest));
            }
            print_event(ev, &found);
        }
    });

    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    loop {
        // Ctrl+C and quit end the program the same way.
        let line = tokio::select! {
            line = lines.next_line() => line?,
            _ = tokio::signal::ctrl_c() => None,
        };
        let Some(line) = line else { break };
        let line = line.trim();
        let (cmd, rest) = line.split_once(' ').unwrap_or((line, ""));
        match cmd {
            "" => {}
            "list" => list(&node, &peers),
            "send" => {
                let peer = rest
                    .split_once(' ')
                    .unwrap_or((rest, ""))
                    .0
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| peers.lock().unwrap().get(i).cloned());
                send(&node, peer, rest).await
            }
            "sendfile" => {
                let (to, path) = rest.split_once(' ').unwrap_or((rest, ""));
                let to = match to.parse::<usize>() {
                    Ok(i) => peers.lock().unwrap().get(i).map(|p| p.id),
                    Err(_) => to.parse().ok(),
                };
                match to {
                    Some(to) if !path.is_empty() => {
                        tokio::spawn(send_file(node.clone(), to, PathBuf::from(path)));
                    }
                    _ => println!("usage: sendfile <index or peer id> <path>"),
                }
            }
            "relays" => match store.relays() {
                Ok(relays) => relays.iter().for_each(|r| println!("  {r}")),
                Err(e) => println!("could not read relays: {e}"),
            },
            "addrelay" | "removerelay" => match change_relays(&node, &store, cmd, rest) {
                Ok(()) => println!("relays saved"),
                Err(e) => println!("relays not changed: {e}"),
            },
            "quit" => break,
            _ => println!("{HELP}"),
        }
    }
    Ok(())
}

fn saved_relays(store: &Store) -> io::Result<Vec<libp2p::Multiaddr>> {
    let saved = store.relays().map_err(io::Error::other)?;
    Ok(saved.iter().filter_map(|r| parse_relay(r).ok()).collect())
}

fn change_relays(node: &Node, store: &Store, cmd: &str, addr: &str) -> io::Result<()> {
    let addr = parse_relay(addr)?.to_string();
    if cmd == "addrelay" {
        store.add_relay(&addr)
    } else {
        store.remove_relay(&addr)
    }
    .map_err(io::Error::other)?;
    node.set_relays(saved_relays(store)?)
}

fn list(node: &Node, peers: &Mutex<Vec<Peer>>) {
    peers.lock().unwrap().clear();
    match node.search() {
        Ok(()) => println!("searching..."),
        Err(e) => println!("list failed: {e}"),
    }
}

async fn send(node: &Node, peer: Option<Peer>, args: &str) {
    let text = args.split_once(' ').map_or("", |(_, t)| t);
    let Some(peer) = peer else {
        return println!("usage: send <index> <text>, index from list");
    };
    match node.send(peer.id, text.as_bytes()).await {
        Ok(()) => println!(
            "{} (you) -> {}: {text}",
            node.me().name(),
            clean(&peer.name())
        ),
        Err(e) => println!("not sent: {e}"),
    }
}

async fn send_file(node: Node, to: libp2p::PeerId, path: PathBuf) {
    let started = Instant::now();
    let done = match node.offer_file(to, &path, "").await {
        Ok((hash, done)) => {
            println!("offered {} as {}", path.display(), hex8(&hash));
            done.await
        }
        Err(e) => Err(e),
    };
    match done {
        Ok(()) => println!(
            "file sent: {} in {:.1}s",
            path.display(),
            started.elapsed().as_secs_f64()
        ),
        Err(e) => println!("file not sent: {}: {e}", path.display()),
    }
}

async fn receive(node: Node, from: libp2p::PeerId, hash: [u8; 32], dest: PathBuf) {
    let started = Instant::now();
    let mut total = 0;
    match node.accept_file(from, hash, &dest, |_, t| total = t).await {
        Ok(()) => {
            let secs = started.elapsed().as_secs_f64();
            println!(
                "file received: {} ({total} bytes) in {secs:.1}s, {:.0} KB/s",
                dest.display(),
                total as f64 / 1024.0 / secs.max(0.001)
            )
        }
        Err(e) => println!("file not received: {}: {e}", dest.display()),
    }
}

fn hex8(hash: &[u8; 32]) -> String {
    hash[..4].iter().map(|b| format!("{b:02x}")).collect()
}

fn print_event(ev: Event, peers: &Mutex<Vec<Peer>>) {
    match ev {
        Event::PeerFound(p) => {
            let mut peers = peers.lock().unwrap();
            let place = if p.lan { "lan" } else { "internet" };
            println!(
                "  [{}] {} ({place}) {}",
                peers.len(),
                clean(&p.name()),
                p.id
            );
            peers.push(p);
        }
        Event::SearchDone => match peers.lock().unwrap().len() {
            0 => println!("nobody found"),
            n => println!("search done, {n} found"),
        },
        Event::FileOffer {
            from, name, size, ..
        } => println!(
            "{} offers file {} ({size} bytes)",
            clean(&from.name()),
            clean(&name)
        ),
        Event::FileProgress { .. } => {}
        Event::Route { peer, route } => println!("route to {peer}: {route:?}"),
        Event::Message { from, data } => {
            println!(
                "{}: {}",
                clean(&from.name()),
                clean(&String::from_utf8_lossy(&data))
            )
        }
    }
}

// Peers control these strings; drop control characters so they cannot send terminal escapes.
fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

// TODO(crypto): load the saved key file with Identity::decode instead.
fn placeholder_identity() -> Identity {
    Identity {
        keypair: Keypair::generate_ed25519(),
        username: None,
    }
}

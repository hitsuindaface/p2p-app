// The bridge between the UI and the networking library.
//
// UI -> Rust (invoke):  get_profile, start_node, search, send_message,
//                       safety_number, get_verified, set_verified, file_info, send_file,
//                       accept_file, decline_file
// Rust -> UI (events):  "peer-found" Peer, "search-done", "message" Message,
//                       "file-offer" FileOffer, "file-progress" FileProgress
//
// The TypeScript side of this contract is app/src/api.ts. Change both together.
//
// Commands are async so they run on Tauri's tokio runtime: Node::start spawns tokio tasks
// and would panic on the main thread, where sync commands run.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use libp2p::PeerId;
use libp2p::identity::Keypair;
use p2p_app::networking::identity::MAX_USERNAME;
use p2p_app::networking::protocol::MAX_PAYLOAD;
use p2p_app::{Config, Event, Identity, Node, Peer, Route};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::profile::Profile;
use crate::trust::{self, Trust, Verified};

pub struct AppState {
    pub profile: Profile,
    pub trust: Trust,
    // None until the user has picked a name and start_node has run.
    pub node: Mutex<Option<Node>>,
    // The UI's transferId for each file being sent, by receiver and hash.
    pub transfers: Mutex<HashMap<(PeerId, [u8; 32]), String>>,
}

impl AppState {
    fn node(&self) -> Result<Node, String> {
        self.node
            .lock()
            .map_err(|_| "app state is broken, restart the app".to_string())?
            .clone()
            .ok_or_else(|| "not started yet".to_string())
    }
}

#[derive(Clone, Serialize)]
pub struct PeerDto {
    id: String,
    // The username, or the end of the PeerId for peers without one.
    name: String,
    // Found on the local network rather than only over the internet.
    lan: bool,
}

impl From<&Peer> for PeerDto {
    fn from(p: &Peer) -> Self {
        PeerDto {
            id: p.id.to_string(),
            name: p.name(),
            lan: p.lan,
        }
    }
}

#[derive(Clone, Serialize)]
pub struct MessageDto {
    from: PeerDto,
    text: String,
    // Unix milliseconds, local receive time.
    at: u64,
}

#[derive(Clone, Serialize)]
pub struct FileOfferDto {
    from: PeerDto,
    // Hex; pass it back to accept_file or decline_file.
    hash: String,
    // From the peer: show it, but only save where the user picked.
    name: String,
    size: u64,
    caption: String,
    at: u64,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileProgressDto {
    transfer_id: String,
    sent: u64,
    total: u64,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteDto {
    peer_id: String,
    route: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileDto {
    profile: String,
    // From the saved identity, to fill in the name field.
    saved_name: Option<String>,
    // Set when the node is already running (for example after a page reload).
    me: Option<PeerDto>,
    max_name_bytes: usize,
    max_message_bytes: usize,
}

#[tauri::command]
pub async fn get_profile(state: State<'_, AppState>) -> Result<ProfileDto, String> {
    let saved_name = state
        .profile
        .load_identity()
        .map_err(|e| e.to_string())?
        .and_then(|id| id.username);
    let me = state.node().ok().map(|n| PeerDto::from(n.me()));
    Ok(ProfileDto {
        profile: state.profile.name.clone(),
        saved_name,
        me,
        max_name_bytes: MAX_USERNAME,
        max_message_bytes: MAX_PAYLOAD,
    })
}

// Loads this profile's key (or makes one on first start), saves the chosen name and
// starts the node. Calling it again once the node runs returns the running node.
#[tauri::command]
pub async fn start_node(
    app: AppHandle,
    state: State<'_, AppState>,
    username: String,
) -> Result<PeerDto, String> {
    let mut slot = state
        .node
        .lock()
        .map_err(|_| "app state is broken, restart the app".to_string())?;
    if let Some(node) = slot.as_ref() {
        return Ok(PeerDto::from(node.me()));
    }

    let username = check_username(&username)?;
    let identity = match state.profile.load_identity().map_err(|e| e.to_string())? {
        Some(saved) => Identity {
            keypair: saved.keypair,
            username: Some(username),
        },
        None => Identity {
            keypair: Keypair::generate_ed25519(),
            username: Some(username),
        },
    };
    state
        .profile
        .save_identity(&identity)
        .map_err(|e| format!("could not save your key: {e}"))?;

    let cfg = Config {
        identity,
        // Any free port, so several copies can run on one machine.
        tcp_port: 0,
        lan_discovery: true,
        relays: p2p_app::default_relays(),
    };
    let (node, mut events) = Node::start(cfg).map_err(|e| e.to_string())?;
    let me = PeerDto::from(node.me());
    *slot = Some(node);
    drop(slot);

    tauri::async_runtime::spawn(async move {
        while let Some(ev) = events.recv().await {
            let sent = match ev {
                Event::PeerFound(p) => app.emit("peer-found", PeerDto::from(&p)),
                Event::SearchDone => app.emit("search-done", ()),
                Event::FileOffer {
                    from,
                    hash,
                    name,
                    size,
                    caption,
                } => app.emit(
                    "file-offer",
                    FileOfferDto {
                        from: PeerDto::from(&from),
                        hash: blake3::Hash::from(hash).to_hex().to_string(),
                        name,
                        size,
                        caption,
                        at: now_ms(),
                    },
                ),
                Event::FileProgress {
                    to,
                    hash,
                    sent,
                    total,
                } => {
                    let state = app.state::<AppState>();
                    let id = state
                        .transfers
                        .lock()
                        .ok()
                        .and_then(|t| t.get(&(to, hash)).cloned());
                    let Some(transfer_id) = id else { continue };
                    app.emit(
                        "file-progress",
                        FileProgressDto {
                            transfer_id,
                            sent,
                            total,
                        },
                    )
                }
                Event::Route { peer, route } => app.emit(
                    "peer-route",
                    RouteDto {
                        peer_id: peer.to_string(),
                        route: match route {
                            Route::Relay => "relay",
                            Route::HolePunched => "holePunched",
                            Route::Lan => "lan",
                            Route::Direct => "direct",
                        },
                    },
                ),
                Event::Message { from, data } => app.emit(
                    "message",
                    MessageDto {
                        from: PeerDto::from(&from),
                        text: String::from_utf8_lossy(&data).into_owned(),
                        at: now_ms(),
                    },
                ),
            };
            if let Err(e) = sent {
                eprintln!("[app] could not pass an event to the UI: {e}");
            }
        }
    });
    Ok(me)
}

// Results arrive as "peer-found" events, then one "search-done" within about 10 seconds.
#[tauri::command]
pub async fn search(state: State<'_, AppState>) -> Result<(), String> {
    state.node()?.search().map_err(|e| e.to_string())
}

// Resolves once the peer has confirmed it got the message.
#[tauri::command]
pub async fn send_message(
    state: State<'_, AppState>,
    peer_id: String,
    text: String,
) -> Result<(), String> {
    let node = state.node()?;
    let to: PeerId = peer_id.parse().map_err(|_| "not a valid peer id")?;
    if text.trim().is_empty() {
        return Err("message is empty".into());
    }
    if text.len() > MAX_PAYLOAD {
        return Err(format!("message is longer than {MAX_PAYLOAD} bytes"));
    }
    node.send(to, text.as_bytes())
        .await
        .map_err(|e| e.to_string())
}

// The 60-digit number both users compare to make sure nobody sits in between.
#[tauri::command]
pub async fn safety_number(state: State<'_, AppState>, peer_id: String) -> Result<String, String> {
    let node = state.node()?;
    trust::number(&node.me().id, &parse_peer(&peer_id)?)
}

// Every contact the user has marked as verified, keyed by PeerId.
#[tauri::command]
pub async fn get_verified(
    state: State<'_, AppState>,
) -> Result<BTreeMap<String, Verified>, String> {
    state.trust.load().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn set_verified(
    state: State<'_, AppState>,
    peer_id: String,
    name: String,
    verified: bool,
) -> Result<(), String> {
    let peer = parse_peer(&peer_id)?;
    // Only keys that have a safety number can be verified.
    trust::public_key(&peer)?;
    let record = verified.then(|| Verified {
        name,
        verified_at: now_ms(),
    });
    state
        .trust
        .set(&peer, record)
        .map_err(|e| format!("could not save: {e}"))
}

#[derive(Serialize)]
pub struct FileInfoDto {
    path: String,
    name: String,
    size: u64,
}

// Name and size of files picked or dropped, so the UI can show them before sending.
// Folders and unreadable paths are left out.
#[tauri::command]
pub async fn file_info(paths: Vec<String>) -> Result<Vec<FileInfoDto>, String> {
    Ok(paths
        .into_iter()
        .filter_map(|path| {
            let meta = std::fs::metadata(&path).ok().filter(|m| m.is_file())?;
            let name = Path::new(&path).file_name()?.to_string_lossy().into_owned();
            Some(FileInfoDto {
                path,
                name,
                size: meta.len(),
            })
        })
        .collect())
}

// Offers one file, with an optional caption shown along with it. While the peer downloads it
// the backend emits "file-progress" { transferId, sent, total } (bytes); the call resolves once
// the peer has the whole file, and fails if they decline.
#[tauri::command]
pub async fn send_file(
    state: State<'_, AppState>,
    peer_id: String,
    path: String,
    transfer_id: String,
    caption: Option<String>,
) -> Result<(), String> {
    let node = state.node()?;
    let to = parse_peer(&peer_id)?;
    let (hash, done) = node
        .offer_file(to, Path::new(&path), caption.as_deref().unwrap_or(""))
        .await
        .map_err(|e| e.to_string())?;
    if let Ok(mut t) = state.transfers.lock() {
        t.insert((to, hash), transfer_id);
    }
    let result = done.await.map_err(|e| e.to_string());
    if let Ok(mut t) = state.transfers.lock() {
        t.remove(&(to, hash));
    }
    result
}

// Downloads a file from a "file-offer" to `path`, a new file the user picked. Progress arrives
// as "file-progress" with this transferId; resolves once the whole file is saved and checked.
#[tauri::command]
pub async fn accept_file(
    app: AppHandle,
    state: State<'_, AppState>,
    peer_id: String,
    hash: String,
    path: String,
    transfer_id: String,
) -> Result<(), String> {
    let node = state.node()?;
    node.accept_file(
        parse_peer(&peer_id)?,
        parse_hash(&hash)?,
        Path::new(&path),
        |sent, total| {
            let progress = FileProgressDto {
                transfer_id: transfer_id.clone(),
                sent,
                total,
            };
            let _ = app.emit("file-progress", progress);
        },
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn decline_file(
    state: State<'_, AppState>,
    peer_id: String,
    hash: String,
) -> Result<(), String> {
    state
        .node()?
        .decline_file(parse_peer(&peer_id)?, parse_hash(&hash)?)
        .await
        .map_err(|e| e.to_string())
}

fn parse_hash(hex: &str) -> Result<[u8; 32], String> {
    blake3::Hash::from_hex(hex)
        .map(|h| *h.as_bytes())
        .map_err(|_| "not a valid file hash".to_string())
}

fn parse_peer(id: &str) -> Result<PeerId, String> {
    id.parse().map_err(|_| "not a valid peer id".to_string())
}

fn check_username(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("pick a name".into());
    }
    if name.len() > MAX_USERNAME {
        return Err(format!("name is longer than {MAX_USERNAME} bytes"));
    }
    if name.chars().any(char::is_control) {
        return Err("name contains control characters".into());
    }
    Ok(name.to_string())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usernames() {
        assert_eq!(check_username("  bob ").unwrap(), "bob");
        assert!(check_username("   ").is_err());
        assert!(check_username("a\nb").is_err());
        assert!(check_username(&"x".repeat(MAX_USERNAME + 1)).is_err());
        assert!(check_username(&"x".repeat(MAX_USERNAME)).is_ok());
    }
}

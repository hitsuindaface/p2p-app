// The bridge between the UI and the networking library.
//
// UI -> Rust (invoke):  get_profile, unlock, search, send_message,
//                       safety_number, get_verified, set_verified, file_info, send_file,
//                       accept_file, decline_file, get_history_chats, get_history,
//                       get_save_history, set_save_history, add_contact, set_name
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
use p2p_app::crypto::envelope::Kind;
use p2p_app::crypto::identity::Identity as SigningKey;
use p2p_app::networking::identity::{MAX_USERNAME, display_name};
use p2p_app::networking::protocol::MAX_PAYLOAD;
use p2p_app::storage::{Direction, NewMessage, Status, StorageError, Store, StoredIdentity};
use p2p_app::{Config, Event, Identity, Node, Peer, Route};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use zeroize::Zeroize;

use crate::profile::Profile;
use crate::trust::{self, Trust, Verified};

// Shortest passphrase accepted when a profile is created.
const MIN_PASSPHRASE_CHARS: usize = 8;
// Messages loaded per chat when the app starts.
const HISTORY_LIMIT: u32 = 500;

pub struct AppState {
    pub profile: Profile,
    // None until the user has entered the passphrase and `unlock` has run.
    pub store: Mutex<Option<Store>>,
    // Held for a whole unlock, so two at once cannot both create the database.
    pub unlocking: tokio::sync::Mutex<()>,
    pub node: Mutex<Option<Node>>,
    // The UI's transferId for each file being sent, by receiver and hash.
    pub transfers: Mutex<HashMap<(PeerId, [u8; 32]), String>>,
}

impl AppState {
    fn with_store<T>(
        &self,
        f: impl FnOnce(&Store) -> Result<T, StorageError>,
    ) -> Result<T, String> {
        let guard = lock(&self.store)?;
        let store = guard
            .as_ref()
            .ok_or("locked: enter your passphrase first")?;
        f(store).map_err(|e| e.to_string())
    }

    fn is_unlocked(&self) -> Result<bool, String> {
        Ok(lock(&self.store)?.is_some())
    }

    // Writes a chat message to the history if the user chose to keep history with this peer;
    // a message already saved under this id is left as it is. Returns whether it is saved.
    // Never fails the caller; the log line has no message content (T11).
    fn remember(&self, peer: &PeerId, direction: Direction, msg_id: [u8; 16], text: &str) -> bool {
        let msg = NewMessage {
            peer: *peer,
            msg_id,
            kind: Kind::Text,
            body: text.as_bytes().to_vec(),
            sent_at: now_ms(),
            // The node does not hand over the signed envelope yet.
            envelope: Vec::new(),
        };
        // Only contacts have a history setting; messages with anyone else are never saved.
        let saved = self.with_store(|s| match s.save(&msg, direction) {
            Err(StorageError::UnknownContact) => Ok(None),
            other => other,
        });
        saved
            .unwrap_or_else(|e| {
                eprintln!("[app] could not save a message to the history: {e}");
                None
            })
            .is_some()
    }

    // Keeps a contact's saved name up to date with the one that came with their message. Like
    // remember, it never fails the caller.
    fn learn_name(&self, peer: &Peer) {
        let Some(name) = &peer.username else { return };
        let result = self.with_store(|s| {
            if let Some(c) = s.contact(&peer.id)?
                && takes_new_name(&c.display_name, c.verified, &placeholder(&peer.id), name)
            {
                s.upsert_contact(&c.public_key, name)?;
            }
            Ok(())
        });
        if let Err(e) = result {
            eprintln!("[app] could not update a contact's name: {e}");
        }
    }

    fn node(&self) -> Result<Node, String> {
        lock(&self.node)?
            .clone()
            .ok_or_else(|| "not started yet".to_string())
    }
}

#[derive(Clone, Serialize)]
pub struct PeerDto {
    id: String,
    // The username, or the end of the PeerId for peers without one.
    name: String,
    // False when `name` is only the end of the PeerId. The node learns a name from the peer's
    // first message, so after a restart a search finds everyone without one.
    named: bool,
    // Found on the local network rather than only over the internet.
    lan: bool,
}

impl From<&Peer> for PeerDto {
    fn from(p: &Peer) -> Self {
        PeerDto {
            id: p.id.to_string(),
            name: p.name(),
            named: p.username.is_some(),
            lan: p.lan,
        }
    }
}

#[derive(Clone, Serialize)]
pub struct MessageDto {
    // Matches the key of the same message in get_history.
    key: String,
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
    // False on first launch: the UI asks for a name and a new passphrase instead of the old one.
    exists: bool,
    // On first launch after an older version that kept the key in a plain file: the name from
    // that file, to fill in the name field. The key itself is moved into the database.
    saved_name: Option<String>,
    // Set when the node is already running (for example after a page reload).
    me: Option<PeerDto>,
    max_name_bytes: usize,
    max_message_bytes: usize,
}

#[tauri::command]
pub async fn get_profile(state: State<'_, AppState>) -> Result<ProfileDto, String> {
    let me = state.node().ok().map(|n| PeerDto::from(n.me()));
    let exists = state.profile.exists();
    let saved_name = if exists {
        None
    } else {
        state
            .profile
            .load_identity()
            .map_err(|e| e.to_string())?
            .and_then(|id| id.username)
    };
    Ok(ProfileDto {
        profile: state.profile.name.clone(),
        exists,
        saved_name,
        me,
        max_name_bytes: MAX_USERNAME,
        max_message_bytes: MAX_PAYLOAD,
    })
}

// Opens the encrypted database with the passphrase (creating it on first launch) and starts the
// node. Returns None when the database has no identity yet and no `username` was given: the UI
// then asks for a name and calls again. That happens if the first launch was cut short.
// Calling it again once the node runs returns the running node.
#[tauri::command]
pub async fn unlock(
    app: AppHandle,
    state: State<'_, AppState>,
    mut passphrase: String,
    username: Option<String>,
) -> Result<Option<PeerDto>, String> {
    let secret = zeroize::Zeroizing::new(passphrase.as_bytes().to_vec());
    passphrase.zeroize();
    let _one_at_a_time = state.unlocking.lock().await;
    if let Ok(node) = state.node() {
        return Ok(Some(PeerDto::from(node.me())));
    }
    let username = username.as_deref().map(check_username).transpose()?;

    if !state.is_unlocked()? {
        if !state.profile.exists() {
            check_new_passphrase(&secret)?;
            if username.is_none() {
                return Err("pick a name".into());
            }
        }
        // Argon2 takes a second or so: keep it off the runtime's worker threads.
        let dir = state.profile.dir.clone();
        let store = tauri::async_runtime::spawn_blocking(move || Store::open(&dir, &secret))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        *lock(&state.store)? = Some(store);
    }

    let stored = match state.with_store(|s| s.identity())? {
        Some(found) => found,
        None => match username {
            Some(name) => create_identity(&state, &name)?,
            None => return Ok(None),
        },
    };
    finish_legacy_import(&state, &stored);

    let mut slot = lock(&state.node)?;
    let cfg = Config {
        identity: Identity {
            keypair: stored.identity.swarm_keypair(),
            username: stored.username,
        },
        // Any free port, so several copies can run on one machine.
        tcp_port: 0,
        lan_discovery: true,
        relays: saved_relays(&state)?,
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
                } => {
                    app.state::<AppState>().learn_name(&from);
                    app.emit(
                        "file-offer",
                        FileOfferDto {
                            from: PeerDto::from(&from),
                            hash: blake3::Hash::from(hash).to_hex().to_string(),
                            name,
                            size,
                            caption,
                            at: now_ms(),
                        },
                    )
                }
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
                Event::Message { from, data } => {
                    let text = String::from_utf8_lossy(&data).into_owned();
                    let msg_id: [u8; 16] = rand::random();
                    let state = app.state::<AppState>();
                    state.learn_name(&from);
                    state.remember(&from.id, Direction::In, msg_id, &text);
                    app.emit(
                        "message",
                        MessageDto {
                            key: in_key(&msg_id),
                            from: PeerDto::from(&from),
                            text,
                            at: now_ms(),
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
            };
            if let Err(e) = sent {
                eprintln!("[app] could not pass an event to the UI: {e}");
            }
        }
    });
    Ok(Some(me))
}

// A new identity named `name`. If an older version left a key file, that key is kept, so the
// PeerId stays the same.
fn create_identity(state: &AppState, name: &str) -> Result<StoredIdentity, String> {
    let old = state.profile.load_identity().map_err(|e| e.to_string())?;
    state.with_store(|s| {
        let key = match old {
            Some(old) => SigningKey::from_keypair(old.keypair)?,
            None => SigningKey::generate(),
        };
        s.import_identity(key, Some(name))
    })
}

// Moves what an older version kept in plain files into the database, and deletes each file only
// once everything in it is safely stored. Runs on every unlock, so a move that was cut short or
// failed is finished next time. Best effort: problems are logged and never block unlocking.
fn finish_legacy_import(state: &AppState, me: &StoredIdentity) {
    match state.profile.load_identity() {
        Ok(None) => {}
        // The database identity was made from this key, so the plain copy can go.
        Ok(Some(old)) if old.keypair.public().to_peer_id() == me.identity.peer_id() => {
            if let Err(e) = state.profile.remove_legacy_key() {
                eprintln!("[app] could not delete the old key file: {e}");
            }
        }
        // Never delete a secret key that is not the one in use. The verified list belongs with
        // that key, so it stays too.
        Ok(Some(_)) => {
            return eprintln!("[app] the old key file holds a different key; it was left in place");
        }
        Err(e) => {
            return eprintln!("[app] could not read the old key file; it was left in place: {e}");
        }
    }

    let verified = match Trust::new(&state.profile.dir).load() {
        Ok(v) => v,
        Err(e) => {
            return eprintln!(
                "[app] could not read the old verified list; it was left in place: {e}"
            );
        }
    };
    let mut all_stored = true;
    for (id, v) in &verified {
        // An entry without a usable key can never be imported, so keeping the file for it
        // would not help.
        let Ok(key) = parse_peer(id).and_then(|peer| trust::public_key(&peer)) else {
            eprintln!("[app] skipped a verified contact with an unusable peer id");
            continue;
        };
        let peer = key.to_peer_id();
        let stored = state.with_store(|s| {
            // Already moved by an earlier unlock, or changed by the user since: theirs wins.
            if s.contact(&peer)?.is_some() {
                return Ok(());
            }
            s.add_contact(&key, &v.name)?;
            s.set_verified(&peer, Some(v.verified_at as i64))
        });
        if let Err(e) = stored {
            eprintln!("[app] could not import a verified contact: {e}");
            all_stored = false;
        }
    }
    if all_stored && let Err(e) = state.profile.remove_legacy_verified() {
        eprintln!("[app] could not delete the old verified list: {e}");
    }
}

// Stores a new name. The running node keeps announcing the old one until the app restarts.
#[tauri::command]
pub async fn set_name(state: State<'_, AppState>, name: String) -> Result<(), String> {
    let name = check_username(&name)?;
    state.with_store(|s| s.set_username(Some(&name)))
}

// Results arrive as "peer-found" events, then one "search-done" within about 10 seconds.
#[tauri::command]
pub async fn search(state: State<'_, AppState>) -> Result<(), String> {
    state.node()?.search().map_err(|e| e.to_string())
}

// Resolves once the peer has confirmed it got the message. `msg_id` (32 hex digits) names the
// message in the history: a retry passes the same one, so it updates the saved copy. Without it
// a new id is made, so a retry is saved as a new message.
#[tauri::command]
pub async fn send_message(
    state: State<'_, AppState>,
    peer_id: String,
    text: String,
    msg_id: Option<String>,
) -> Result<(), String> {
    let msg_id = match msg_id {
        Some(hex) => parse_msg_id(&hex)?,
        None => rand::random(),
    };
    let node = state.node()?;
    let to: PeerId = peer_id.parse().map_err(|_| "not a valid peer id")?;
    if text.trim().is_empty() {
        return Err("message is empty".into());
    }
    if text.len() > MAX_PAYLOAD {
        return Err(format!("message is longer than {MAX_PAYLOAD} bytes"));
    }
    let saved = state.remember(&to, Direction::Out, msg_id, &text);
    let result = node.send(to, text.as_bytes()).await;
    if saved {
        let status = if result.is_ok() {
            Status::Delivered
        } else {
            Status::Failed
        };
        let _ = state.with_store(|s| s.set_status(&to, &msg_id, status));
    }
    result.map_err(|e| e.to_string())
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
    state.with_store(|s| {
        Ok(s.contacts()?
            .into_iter()
            .filter(|c| c.verified)
            .map(|c| {
                let record = Verified {
                    name: c.display_name,
                    verified_at: c.verified_at.unwrap_or(c.added_at) as u64,
                };
                (c.peer_id.to_string(), record)
            })
            .collect())
    })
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
    let key = trust::public_key(&peer)?;
    state.with_store(|s| {
        if !verified {
            // Nothing to clear for a peer that is not a contact.
            return match s.set_verified(&peer, None) {
                Err(StorageError::UnknownContact) => Ok(()),
                other => other,
            };
        }
        // The name at verification time is what lookalike warnings compare against.
        s.upsert_contact(&key, &name)?;
        s.set_verified(&peer, Some(now_ms() as i64))
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryDto {
    key: String,
    mine: bool,
    text: String,
    at: u64,
    // "sent" or "failed", like the UI's ChatMessage.status.
    status: &'static str,
}

// Contacts whose history is kept, so their chats can be listed before they are online.
#[tauri::command]
pub async fn get_history_chats(state: State<'_, AppState>) -> Result<Vec<PeerDto>, String> {
    state.with_store(|s| {
        Ok(s.contacts()?
            .into_iter()
            .filter(|c| c.save_history == Some(true))
            .map(|c| PeerDto {
                id: c.peer_id.to_string(),
                named: c.display_name != placeholder(&c.peer_id),
                name: c.display_name,
                lan: false,
            })
            .collect())
    })
}

// Saved text messages with a peer, oldest first.
#[tauri::command]
pub async fn get_history(
    state: State<'_, AppState>,
    peer_id: String,
) -> Result<Vec<HistoryDto>, String> {
    let peer = parse_peer(&peer_id)?;
    state.with_store(|s| {
        Ok(s.history(&peer, None, HISTORY_LIMIT)?
            .into_iter()
            .filter(|m| m.kind == Kind::Text)
            .map(|m| HistoryDto {
                // Outgoing keys are the msg_id, which a retry passes back to send_message.
                key: match m.direction {
                    Direction::Out => hex(&m.msg_id),
                    Direction::In => in_key(&m.msg_id),
                },
                mine: m.direction == Direction::Out,
                text: String::from_utf8_lossy(&m.body).into_owned(),
                at: m.sent_at,
                status: match m.status {
                    Status::Received | Status::Delivered => "sent",
                    // Still "sending" after a restart means it never got confirmed.
                    _ => "failed",
                },
            })
            .collect())
    })
}

// None: the user has not been asked yet, or the peer is not a contact (then history cannot be
// saved; set_save_history says so).
#[tauri::command]
pub async fn get_save_history(
    state: State<'_, AppState>,
    peer_id: String,
) -> Result<Option<bool>, String> {
    let peer = parse_peer(&peer_id)?;
    state.with_store(|s| match s.save_history(&peer) {
        Err(StorageError::UnknownContact) => Ok(None),
        other => other,
    })
}

// Adds the peer as a contact, unverified; an existing contact is left as it is. Only call it when
// the user asked for it, since the contact list decides who gets through the gate.
#[tauri::command]
pub async fn add_contact(
    state: State<'_, AppState>,
    peer_id: String,
    name: String,
) -> Result<(), String> {
    let key = trust::public_key(&parse_peer(&peer_id)?)?;
    state.with_store(|s| s.add_contact(&key, &name).map(|_| ()))
}

// Only for contacts: it never adds the peer as one, since the contact list decides who gets
// through the gate. Turning it off deletes what was saved.
#[tauri::command]
pub async fn set_save_history(
    state: State<'_, AppState>,
    peer_id: String,
    save: bool,
) -> Result<(), String> {
    let peer = parse_peer(&peer_id)?;
    let is_contact = state.with_store(|s| {
        if s.contact(&peer)?.is_none() {
            return Ok(false);
        }
        s.set_save_history(&peer, save)?;
        if !save {
            s.delete_history(&peer)?;
        }
        Ok(true)
    })?;
    if !is_contact {
        return Err("history can only be saved with contacts: add them as a contact first".into());
    }
    Ok(())
}

fn saved_relays(state: &AppState) -> Result<Vec<libp2p::Multiaddr>, String> {
    let saved = state.with_store(|s| s.relays())?;
    Ok(saved
        .iter()
        .filter_map(|r| p2p_app::parse_relay(r).ok())
        .collect())
}

// Saves the change, then has the running node use the new list. Returns the saved relays.
fn change_relays(
    state: &AppState,
    change: impl FnOnce(&Store) -> Result<(), StorageError>,
) -> Result<Vec<String>, String> {
    state.with_store(change)?;
    if let Ok(node) = state.node() {
        node.set_relays(saved_relays(state)?)
            .map_err(|e| e.to_string())?;
    }
    state.with_store(|s| s.relays())
}

#[tauri::command]
pub async fn get_relays(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    state.with_store(|s| s.relays())
}

// Takes a multiaddr or host[:port].
#[tauri::command]
pub async fn add_relay(state: State<'_, AppState>, address: String) -> Result<Vec<String>, String> {
    let addr = p2p_app::parse_relay(&address)
        .map_err(|e| e.to_string())?
        .to_string();
    change_relays(&state, |s| s.add_relay(&addr))
}

#[tauri::command]
pub async fn remove_relay(
    state: State<'_, AppState>,
    address: String,
) -> Result<Vec<String>, String> {
    change_relays(&state, |s| s.remove_relay(&address))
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

// What the app shows for a peer whose name is not known: the end of the PeerId.
fn placeholder(peer: &PeerId) -> String {
    display_name(&None, peer)
}

// A placeholder always gives way to a real name. Otherwise a contact may rename themselves,
// except when verified: that name is what lookalike warnings compare against.
fn takes_new_name(stored: &str, verified: bool, placeholder: &str, new: &str) -> bool {
    !new.trim().is_empty() && new != stored && (stored == placeholder || !verified)
}

fn parse_hash(hex: &str) -> Result<[u8; 32], String> {
    blake3::Hash::from_hex(hex)
        .map(|h| *h.as_bytes())
        .map_err(|_| "not a valid file hash".to_string())
}

fn lock<T>(m: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>, String> {
    m.lock()
        .map_err(|_| "app state is broken, restart the app".to_string())
}

fn parse_msg_id(hex: &str) -> Result<[u8; 16], String> {
    let bad = || "not a valid message id".to_string();
    if hex.len() != 32 || !hex.is_ascii() {
        return Err(bad());
    }
    let mut out = [0u8; 16];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|_| bad())?;
    }
    Ok(out)
}

// Incoming and outgoing messages may share a msg_id, so incoming keys get a prefix.
fn in_key(msg_id: &[u8; 16]) -> String {
    format!("in-{}", hex(msg_id))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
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

fn check_new_passphrase(passphrase: &[u8]) -> Result<(), String> {
    match std::str::from_utf8(passphrase) {
        Ok(p) if p.chars().count() >= MIN_PASSPHRASE_CHARS => Ok(()),
        _ => Err(format!(
            "passphrase must be at least {MIN_PASSPHRASE_CHARS} characters"
        )),
    }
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
    fn new_passphrases_have_a_minimum_length() {
        assert!(check_new_passphrase(b"short").is_err());
        assert!(check_new_passphrase(b"long enough").is_ok());
        assert!(check_new_passphrase(&[0xff; 20]).is_err());
    }

    #[test]
    fn saved_names_follow_real_names() {
        assert!(takes_new_name("0000x7Kp9", false, "0000x7Kp9", "bob"));
        assert!(takes_new_name("0000x7Kp9", true, "0000x7Kp9", "bob"));
        assert!(takes_new_name("bob", false, "0000x7Kp9", "bobby"));
        assert!(!takes_new_name("bob", true, "0000x7Kp9", "bobby"));
        assert!(!takes_new_name("bob", false, "0000x7Kp9", "bob"));
        assert!(!takes_new_name("bob", false, "0000x7Kp9", " "));
    }

    #[test]
    fn msg_ids_round_trip_through_hex() {
        let id: [u8; 16] = rand::random();
        assert_eq!(parse_msg_id(&hex(&id)).unwrap(), id);
        assert!(parse_msg_id("abc").is_err());
        assert!(parse_msg_id(&"zz".repeat(16)).is_err());
        assert!(parse_msg_id(&"é".repeat(16)).is_err());
    }

    #[test]
    fn usernames() {
        assert_eq!(check_username("  bob ").unwrap(), "bob");
        assert!(check_username("   ").is_err());
        assert!(check_username("a\nb").is_err());
        assert!(check_username(&"x".repeat(MAX_USERNAME + 1)).is_err());
        assert!(check_username(&"x".repeat(MAX_USERNAME)).is_ok());
    }
}

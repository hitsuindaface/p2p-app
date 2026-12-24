// The UI's only way to talk to the Rust side. Mirrors app/src-tauri/src/commands.rs:
// change both together.
//
// Outside Tauri (plain `npm run dev` in a browser) a mock backend is used instead, so the
// UI can be worked on without building Rust.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { downloadDir, join } from "@tauri-apps/api/path";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open, save } from "@tauri-apps/plugin-dialog";

export interface Peer {
  id: string;
  // Username, or the end of the PeerId for peers without one.
  name: string;
  // False when name is only the end of the PeerId. A search finds peers without their name
  // until they have sent us something.
  named: boolean;
  // Found on the local network rather than only over the internet.
  lan: boolean;
}

export interface IncomingMessage {
  // The same key the message has in getHistory.
  key: string;
  from: Peer;
  text: string;
  // Unix milliseconds, local receive time.
  at: number;
}

// A message saved in the encrypted database.
export interface SavedMessage {
  // For our own messages this is the id to pass to sendMessage again on a retry.
  key: string;
  mine: boolean;
  text: string;
  at: number;
  status: "sent" | "failed";
}

export interface Profile {
  profile: string;
  // False on first launch: ask for a name and a new passphrase instead of the existing one.
  exists: boolean;
  // Only on first launch after an older version that kept the key in a plain file.
  savedName: string | null;
  // Set when the node already runs (for example after a reload).
  me: Peer | null;
  maxNameBytes: number;
  maxMessageBytes: number;
}

// A contact the user compared safety numbers with.
export interface VerifiedRecord {
  // Their name at the time, to warn about others using it.
  name: string;
  verifiedAt: number;
}

// A file picked or dropped, ready to send. In Tauri it is a path on disk; in the mock a
// browser File.
export interface OutgoingFile {
  name: string;
  size: number;
  path?: string;
  blob?: File;
}

// A peer wants to send us a file; nothing is downloaded until we accept.
export interface FileOffer {
  from: Peer;
  // Identifies the file; pass it back to acceptFile or declineFile.
  hash: string;
  name: string;
  size: number;
  caption: string;
  at: number;
}

export interface FileProgress {
  transferId: string;
  sent: number;
  total: number;
}

export type Route = "relay" | "holePunched" | "lan" | "direct";

// Data with the peer now travels this way.
export interface PeerRoute {
  peerId: string;
  route: Route;
}

export interface Handlers {
  peerFound(peer: Peer): void;
  searchDone(): void;
  message(msg: IncomingMessage): void;
  fileOffer(offer: FileOffer): void;
  fileProgress(p: FileProgress): void;
  route(r: PeerRoute): void;
}

export interface DropHandlers {
  // Files are being dragged over the window.
  enter(): void;
  leave(): void;
  drop(files: OutgoingFile[]): void;
}

export interface Api {
  getProfile(): Promise<Profile>;
  // Opens the encrypted database and starts the node. On first launch (profile.exists is false)
  // this creates the database with the passphrase and an identity named `username`. Resolves
  // null if the database has no identity yet (an interrupted first launch): call again with a
  // username.
  unlock(passphrase: string, username?: string): Promise<Peer | null>;
  // Results arrive through Handlers.peerFound, then one searchDone within about 10 s.
  search(): Promise<void>;
  // Resolves once the peer confirmed it got the message. msgId comes from newMsgId; a retry
  // passes the same one, so the saved copy is updated instead of saved twice.
  sendMessage(peerId: string, text: string, msgId: string): Promise<void>;
  subscribe(h: Handlers): () => void;

  // Twelve groups of five digits; the same on both sides.
  safetyNumber(peerId: string): Promise<string>;
  getVerified(): Promise<Record<string, VerifiedRecord>>;
  setVerified(peerId: string, name: string, verified: boolean): Promise<void>;

  // Peers whose chat is saved on this device.
  getSavedChats(): Promise<Peer[]>;
  // Saved text messages, oldest first. Files are not saved.
  getHistory(peerId: string): Promise<SavedMessage[]>;
  // On: adds the peer as a contact (only those can be saved) and saves messages from now on.
  // Off: deletes what was saved.
  setSaveHistory(peer: Peer, save: boolean): Promise<void>;

  // Saved relays; add and remove return the list after the change, which the node uses at once.
  getRelays(): Promise<string[]>;
  // Takes host, host:port or a multiaddr.
  addRelay(address: string): Promise<string[]>;
  removeRelay(address: string): Promise<string[]>;

  // Empty when the user cancels.
  pickFiles(): Promise<OutgoingFile[]>;
  // Offers the file with the caption. Progress arrives through Handlers.fileProgress with this
  // transferId once the peer accepts. Resolves once the peer has the whole file; fails if
  // they decline.
  sendFile(peerId: string, file: OutgoingFile, transferId: string, caption: string): Promise<void>;
  // Asks where to save, then downloads with progress under transferId. Resolves false if the
  // user cancelled the save dialog.
  acceptFile(offer: FileOffer, transferId: string): Promise<boolean>;
  declineFile(offer: FileOffer): Promise<void>;
  onFileDrop(h: DropHandlers): () => void;
}

const fileInfo = (paths: string[]): Promise<OutgoingFile[]> =>
  paths.length ? invoke("file_info", { paths }) : Promise.resolve([]);

const tauriApi: Api = {
  getProfile: () => invoke("get_profile"),
  unlock: (passphrase, username) => invoke("unlock", { passphrase, username }),
  search: () => invoke("search"),
  sendMessage: (peerId, text, msgId) => invoke("send_message", { peerId, text, msgId }),
  subscribe(h) {
    const pending: Promise<UnlistenFn>[] = [
      listen<Peer>("peer-found", (e) => h.peerFound(e.payload)),
      listen("search-done", () => h.searchDone()),
      listen<IncomingMessage>("message", (e) => h.message(e.payload)),
      listen<FileOffer>("file-offer", (e) => h.fileOffer(e.payload)),
      listen<FileProgress>("file-progress", (e) => h.fileProgress(e.payload)),
      listen<PeerRoute>("peer-route", (e) => h.route(e.payload)),
    ];
    return () => pending.forEach((p) => p.then((off) => off()));
  },

  safetyNumber: (peerId) => invoke("safety_number", { peerId }),
  getVerified: () => invoke("get_verified"),
  setVerified: (peerId, name, verified) => invoke("set_verified", { peerId, name, verified }),

  getSavedChats: () => invoke("get_history_chats"),
  getHistory: (peerId) => invoke("get_history", { peerId }),
  getRelays: () => invoke("get_relays"),
  addRelay: (address) => invoke("add_relay", { address }),
  removeRelay: (address) => invoke("remove_relay", { address }),
  async setSaveHistory(peer, save) {
    if (save) await invoke("add_contact", { peerId: peer.id, name: peer.name });
    await invoke("set_save_history", { peerId: peer.id, save });
  },

  async pickFiles() {
    const picked = await open({ multiple: true, directory: false });
    if (!picked) return [];
    return fileInfo(Array.isArray(picked) ? picked : [picked]);
  },
  sendFile: (peerId, file, transferId, caption) =>
    invoke("send_file", { peerId, path: file.path, transferId, caption }),
  async acceptFile(offer, transferId) {
    // The backend already reduced the name to a plain file name.
    const path = await save({ defaultPath: await join(await downloadDir(), offer.name) });
    if (!path) return false;
    await invoke("accept_file", { peerId: offer.from.id, hash: offer.hash, path, transferId });
    return true;
  },
  declineFile: (offer) => invoke("decline_file", { peerId: offer.from.id, hash: offer.hash }),
  // Tauri's native drop handler, which gives real paths (HTML5 drop events never fire).
  onFileDrop(h) {
    const pending = getCurrentWebview().onDragDropEvent((e) => {
      const p = e.payload;
      if (p.type === "enter") h.enter();
      else if (p.type === "leave") h.leave();
      else if (p.type === "drop") {
        h.leave();
        fileInfo(p.paths).then((files) => files.length && h.drop(files));
      }
    });
    return () => void pending.then((off) => off());
  },
};

// ---------------------------------------------------------------- mock

function mockApi(): Api {
  const peers: Peer[] = [
    { id: "12D3KooWMockAlice000000000000000000000000000aLiCe1", name: "alice", named: true, lan: true },
    { id: "12D3KooWMockBob00000000000000000000000000000000b0b2", name: "bob", named: true, lan: false },
    { id: "12D3KooWMockNoName000000000000000000000000000x7Kp9", name: "0000x7Kp9", named: false, lan: true },
    // Same name as alice, different key: shows the lookalike warning once alice is verified.
    { id: "12D3KooWMockFakeAlice0000000000000000000000000evil", name: "alice", named: true, lan: false },
  ];
  let handlers: Handlers | null = null;
  const relays = new Set(["/dns4/p2p.luddes.dev/tcp/47802"]);
  let me: Peer | null = null;
  const verified: Record<string, VerifiedRecord> = {};
  // Saved chats survive a page reload, like the real database survives a restart.
  const SAVED_KEY = "mock-saved-chats";
  const saved: Record<string, { peer: Peer; messages: SavedMessage[] }> = JSON.parse(
    localStorage.getItem(SAVED_KEY) ?? "{}",
  );
  const storeSaved = () => localStorage.setItem(SAVED_KEY, JSON.stringify(saved));
  const remember = (peerId: string, msg: SavedMessage) => {
    const chat = saved[peerId];
    if (!chat) return;
    const i = chat.messages.findIndex((m) => m.key === msg.key);
    if (i < 0) chat.messages.push(msg);
    else chat.messages[i] = { ...chat.messages[i], status: msg.status };
    storeSaved();
  };
  const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
  return {
    async getProfile() {
      return {
        profile: "mock",
        exists: false,
        savedName: null,
        me,
        maxNameBytes: 32,
        maxMessageBytes: 1022,
      };
    },
    async unlock(_passphrase, username) {
      me = { id: "12D3KooWMockMe0000000000000000000000000000000000me", name: username ?? "me", named: true, lan: true };
      return me;
    },
    async search() {
      // Like the real node after a restart: saved peers are found without their name.
      const found = peers.map((p) => (saved[p.id] ? { ...p, name: p.id.slice(-8), named: false } : p));
      found.forEach((p, i) => setTimeout(() => handlers?.peerFound(p), 300 + i * 700));
      setTimeout(() => handlers?.searchDone(), 300 + peers.length * 700);
    },
    async sendMessage(peerId, text, msgId) {
      const mine = { key: msgId, mine: true, text, at: Date.now() };
      remember(peerId, { ...mine, status: "failed" });
      await wait(250);
      const peer = peers.find((p) => p.id === peerId);
      if (!peer || peer.name === "bob") throw new Error("peer is offline or not connected to our relay");
      handlers?.route({ peerId, route: peer.lan ? "lan" : "holePunched" });
      remember(peerId, { ...mine, status: "sent" });
      setTimeout(() => {
        const echo = { key: `in-${newMsgId()}`, text: `echo: ${text}`, at: Date.now() };
        remember(peerId, { ...echo, mine: false, status: "sent" });
        handlers?.message({ ...echo, from: peer });
      }, 900);
    },
    subscribe(h) {
      handlers = h;
      return () => {
        if (handlers === h) handlers = null;
      };
    },

    async safetyNumber(peerId) {
      // Not the real algorithm; only stable per pair so the UI can be tried out.
      const pair = [me?.id ?? "", peerId].sort().join("|");
      let h = 2166136261;
      const groups: string[] = [];
      for (let g = 0; g < 12; g++) {
        for (const c of `${g}${pair}`) h = Math.imul(h ^ c.charCodeAt(0), 16777619) >>> 0;
        groups.push(String(h % 100000).padStart(5, "0"));
      }
      return groups.join(" ");
    },
    async getVerified() {
      return { ...verified };
    },
    async setVerified(peerId, name, on) {
      if (on) verified[peerId] = { name, verifiedAt: Date.now() };
      else delete verified[peerId];
    },

    async getSavedChats() {
      return Object.values(saved).map((c) => ({ ...c.peer, lan: false }));
    },
    async getHistory(peerId) {
      return [...(saved[peerId]?.messages ?? [])];
    },
    async setSaveHistory(peer, save) {
      if (save) saved[peer.id] ??= { peer, messages: [] };
      else delete saved[peer.id];
      storeSaved();
    },

    async getRelays() {
      return [...relays];
    },
    async addRelay(address) {
      relays.add(address.trim());
      return [...relays];
    },
    async removeRelay(address) {
      relays.delete(address);
      return [...relays];
    },

    pickFiles: () =>
      new Promise((resolve) => {
        const input = document.createElement("input");
        input.type = "file";
        input.multiple = true;
        input.onchange = () => resolve(fromFileList(input.files));
        input.oncancel = () => resolve([]);
        input.click();
      }),
    async sendFile(peerId, file, transferId, caption) {
      const peer = peers.find((p) => p.id === peerId);
      const steps = 20;
      for (let i = 1; i <= steps; i++) {
        await wait(100);
        if (peer?.name === "bob" && i === 8) throw new Error("connection lost during transfer");
        handlers?.fileProgress({ transferId, sent: Math.round((file.size * i) / steps), total: file.size });
      }
      // The peer offers the file back, so the receiving side can be tried too.
      if (peer) {
        const offer = { from: peer, hash: transferId, name: file.name, size: file.size, caption, at: Date.now() };
        setTimeout(() => handlers?.fileOffer(offer), 900);
      }
    },
    async acceptFile(offer, transferId) {
      const steps = 20;
      for (let i = 1; i <= steps; i++) {
        await wait(100);
        handlers?.fileProgress({ transferId, sent: Math.round((offer.size * i) / steps), total: offer.size });
      }
      return true;
    },
    async declineFile() {},
    onFileDrop(h) {
      // HTML5 events fire for every child element; count them to know when the drag really left.
      let depth = 0;
      const hasFiles = (e: DragEvent) => e.dataTransfer?.types.includes("Files") ?? false;
      const enter = (e: DragEvent) => {
        if (!hasFiles(e)) return;
        e.preventDefault();
        if (depth++ === 0) h.enter();
      };
      const over = (e: DragEvent) => hasFiles(e) && e.preventDefault();
      const leave = (e: DragEvent) => {
        if (!hasFiles(e)) return;
        if (--depth <= 0) {
          depth = 0;
          h.leave();
        }
      };
      const drop = (e: DragEvent) => {
        if (!hasFiles(e)) return;
        e.preventDefault();
        depth = 0;
        h.leave();
        const files = fromFileList(e.dataTransfer?.files ?? null);
        if (files.length) h.drop(files);
      };
      window.addEventListener("dragenter", enter);
      window.addEventListener("dragover", over);
      window.addEventListener("dragleave", leave);
      window.addEventListener("drop", drop);
      return () => {
        window.removeEventListener("dragenter", enter);
        window.removeEventListener("dragover", over);
        window.removeEventListener("dragleave", leave);
        window.removeEventListener("drop", drop);
      };
    },
  };
}

function fromFileList(list: FileList | null): OutgoingFile[] {
  // Folders show up as zero-byte entries without a type; leave those out.
  return [...(list ?? [])]
    .filter((f) => f.size > 0 || f.type !== "")
    .map((f) => ({ name: f.name, size: f.size, blob: f }));
}

const inTauri = "__TAURI_INTERNALS__" in window;
export const api: Api = inTauri ? tauriApi : mockApi();
export const isMock = !inTauri;

// A message id as the backend wants it: 16 random bytes in hex.
export const newMsgId = () =>
  [...crypto.getRandomValues(new Uint8Array(16))].map((b) => b.toString(16).padStart(2, "0")).join("");

export const byteLength = (s: string) => new TextEncoder().encode(s).length;

export function errorText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return String(e);
}

export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v < 10 ? v.toFixed(1) : Math.round(v)} ${units[i]}`;
}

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
  // Found on the local network rather than only over the internet.
  lan: boolean;
}

export interface IncomingMessage {
  // Same as the key of this message in history().
  key: string;
  from: Peer;
  text: string;
  // Unix milliseconds, local receive time.
  at: number;
}

export interface Profile {
  profile: string;
  // False on first launch: ask for a name and a new passphrase instead of the existing one.
  exists: boolean;
  // First launch after an older version that kept the key in a plain file: that key is moved
  // into the database, so the peer id stays the same. legacyName pre-fills the name field.
  hasLegacyIdentity: boolean;
  legacyName: string | null;
  minPassphraseChars: number;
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

// A saved message, loaded from the encrypted database.
export interface HistoryMessage {
  // For own messages, the msgId to pass back to sendMessage on a retry.
  key: string;
  mine: boolean;
  text: string;
  at: number;
  // A message still unconfirmed when the app closed comes back as failed.
  status: "sent" | "failed";
}

export interface Handlers {
  peerFound(peer: Peer): void;
  searchDone(): void;
  message(msg: IncomingMessage): void;
  fileOffer(offer: FileOffer): void;
  fileProgress(p: FileProgress): void;
}

export interface DropHandlers {
  // Files are being dragged over the window.
  enter(): void;
  leave(): void;
  drop(files: OutgoingFile[]): void;
}

export interface Api {
  getProfile(): Promise<Profile>;
  // Opens the encrypted database and starts the node. On first launch (profile.exists is
  // false) this creates the database with the passphrase and an identity named `username`.
  // Resolves null if the database has no identity yet (an interrupted first launch): call
  // again with a username.
  unlock(passphrase: string, username?: string): Promise<Peer | null>;
  // Saved now; others see it after the app restarts.
  setName(name: string): Promise<void>;
  // Results arrive through Handlers.peerFound, then one searchDone within about 10 s.
  search(): Promise<void>;
  // Resolves once the peer confirmed it got the message. msgId comes from newMsgId(); a retry
  // passes the same one so the saved copy is updated rather than duplicated.
  sendMessage(peerId: string, text: string, msgId: string): Promise<void>;
  subscribe(h: Handlers): () => void;

  // Twelve groups of five digits; the same on both sides.
  safetyNumber(peerId: string): Promise<string>;
  getVerified(): Promise<Record<string, VerifiedRecord>>;
  setVerified(peerId: string, name: string, verified: boolean): Promise<void>;

  // Chat history. Only kept for peers the user said yes to (saveHistory true); null = not asked.
  // Turning it off deletes what was saved.
  historyChats(): Promise<Peer[]>;
  history(peerId: string): Promise<HistoryMessage[]>;
  getSaveHistory(peerId: string): Promise<boolean | null>;
  setSaveHistory(peerId: string, name: string, save: boolean): Promise<void>;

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
  setName: (name) => invoke("set_name", { name }),
  search: () => invoke("search"),
  sendMessage: (peerId, text, msgId) => invoke("send_message", { peerId, text, msgId }),
  subscribe(h) {
    const pending: Promise<UnlistenFn>[] = [
      listen<Peer>("peer-found", (e) => h.peerFound(e.payload)),
      listen("search-done", () => h.searchDone()),
      listen<IncomingMessage>("message", (e) => h.message(e.payload)),
      listen<FileOffer>("file-offer", (e) => h.fileOffer(e.payload)),
      listen<FileProgress>("file-progress", (e) => h.fileProgress(e.payload)),
    ];
    return () => pending.forEach((p) => p.then((off) => off()));
  },

  safetyNumber: (peerId) => invoke("safety_number", { peerId }),
  getVerified: () => invoke("get_verified"),
  setVerified: (peerId, name, verified) => invoke("set_verified", { peerId, name, verified }),

  historyChats: () => invoke("get_history_chats"),
  history: (peerId) => invoke("get_history", { peerId }),
  getSaveHistory: (peerId) => invoke("get_save_history", { peerId }),
  setSaveHistory: (peerId, name, save) => invoke("set_save_history", { peerId, name, save }),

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
    { id: "12D3KooWMockAlice000000000000000000000000000aLiCe1", name: "alice", lan: true },
    { id: "12D3KooWMockBob00000000000000000000000000000000b0b2", name: "bob", lan: false },
    { id: "12D3KooWMockNoName000000000000000000000000000x7Kp9", name: "0000x7Kp9", lan: true },
    // Same name as alice, different key: shows the lookalike warning once alice is verified.
    { id: "12D3KooWMockFakeAlice0000000000000000000000000evil", name: "alice", lan: false },
  ];
  let handlers: Handlers | null = null;
  let me: Peer | null = null;
  const verified: Record<string, VerifiedRecord> = {};
  const saveHistory: Record<string, boolean> = {};
  const history: Record<string, HistoryMessage[]> = {};
  const remember = (peerId: string, key: string, mine: boolean, text: string) => {
    const list = (history[peerId] ??= []);
    if (saveHistory[peerId] && !list.some((m) => m.key === key)) {
      list.push({ key, mine, text, at: Date.now(), status: "sent" });
    }
  };
  const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
  return {
    async getProfile() {
      return {
        profile: "mock",
        exists: false,
        hasLegacyIdentity: false,
        legacyName: null,
        minPassphraseChars: 8,
        me,
        maxNameBytes: 32,
        maxMessageBytes: 1022,
      };
    },
    async unlock(_passphrase, username) {
      await wait(400);
      me ??= { id: "12D3KooWMockMe0000000000000000000000000000000000me", name: username ?? "me", lan: true };
      return me;
    },
    async setName() {},
    async search() {
      peers.forEach((p, i) => setTimeout(() => handlers?.peerFound(p), 300 + i * 700));
      setTimeout(() => handlers?.searchDone(), 300 + peers.length * 700);
    },
    async sendMessage(peerId, text, msgId) {
      await wait(250);
      const peer = peers.find((p) => p.id === peerId);
      if (!peer || peer.name === "bob") throw new Error("peer is offline or not connected to our relay");
      remember(peerId, msgId, true, text);
      setTimeout(() => {
        const key = `in-${newMsgId()}`;
        remember(peerId, key, false, `echo: ${text}`);
        handlers?.message({ key, from: peer, text: `echo: ${text}`, at: Date.now() });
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

    async historyChats() {
      return peers.filter((p) => saveHistory[p.id] && history[p.id]?.length);
    },
    async history(peerId) {
      return [...(history[peerId] ?? [])];
    },
    async getSaveHistory(peerId) {
      return peerId in saveHistory ? saveHistory[peerId] : null;
    },
    async setSaveHistory(peerId, _name, save) {
      saveHistory[peerId] = save;
      if (!save) delete history[peerId];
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

// 16 random bytes as hex: the id of an outgoing message.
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

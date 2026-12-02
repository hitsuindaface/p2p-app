// The UI's only way to talk to the Rust side. Mirrors app/src-tauri/src/commands.rs:
// change both together.
//
// Outside Tauri (plain `npm run dev` in a browser) a mock backend is used instead, so the
// UI can be worked on without building Rust.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export interface Peer {
  id: string;
  // Username, or the end of the PeerId for peers without one.
  name: string;
  // Found on the local network rather than only over the internet.
  lan: boolean;
}

export interface IncomingMessage {
  from: Peer;
  text: string;
  // Unix milliseconds, local receive time.
  at: number;
}

export interface Profile {
  profile: string;
  savedName: string | null;
  // Set when the node already runs (for example after a reload).
  me: Peer | null;
  maxNameBytes: number;
  maxMessageBytes: number;
}

export interface Handlers {
  peerFound(peer: Peer): void;
  searchDone(): void;
  message(msg: IncomingMessage): void;
}

export interface Api {
  getProfile(): Promise<Profile>;
  startNode(username: string): Promise<Peer>;
  // Results arrive through Handlers.peerFound, then one searchDone within about 10 s.
  search(): Promise<void>;
  // Resolves once the peer confirmed it got the message.
  sendMessage(peerId: string, text: string): Promise<void>;
  subscribe(h: Handlers): () => void;
}

const tauriApi: Api = {
  getProfile: () => invoke("get_profile"),
  startNode: (username) => invoke("start_node", { username }),
  search: () => invoke("search"),
  sendMessage: (peerId, text) => invoke("send_message", { peerId, text }),
  subscribe(h) {
    const pending: Promise<UnlistenFn>[] = [
      listen<Peer>("peer-found", (e) => h.peerFound(e.payload)),
      listen("search-done", () => h.searchDone()),
      listen<IncomingMessage>("message", (e) => h.message(e.payload)),
    ];
    return () => pending.forEach((p) => p.then((off) => off()));
  },
};

// ---------------------------------------------------------------- mock

function mockApi(): Api {
  const peers: Peer[] = [
    { id: "12D3KooWMockAlice000000000000000000000000000aLiCe1", name: "alice", lan: true },
    { id: "12D3KooWMockBob00000000000000000000000000000000b0b2", name: "bob", lan: false },
    { id: "12D3KooWMockNoName000000000000000000000000000x7Kp9", name: "0000x7Kp9", lan: true },
  ];
  let handlers: Handlers | null = null;
  let me: Peer | null = null;
  const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
  return {
    async getProfile() {
      return { profile: "mock", savedName: null, me, maxNameBytes: 32, maxMessageBytes: 1022 };
    },
    async startNode(username) {
      me = { id: "12D3KooWMockMe0000000000000000000000000000000000me", name: username, lan: true };
      return me;
    },
    async search() {
      peers.forEach((p, i) => setTimeout(() => handlers?.peerFound(p), 300 + i * 700));
      setTimeout(() => handlers?.searchDone(), 300 + peers.length * 700);
    },
    async sendMessage(peerId, text) {
      await wait(250);
      const peer = peers.find((p) => p.id === peerId);
      if (!peer || peer.name === "bob") throw new Error("peer is offline or not connected to our relay");
      setTimeout(() => handlers?.message({ from: peer, text: `echo: ${text}`, at: Date.now() }), 900);
    },
    subscribe(h) {
      handlers = h;
      return () => {
        if (handlers === h) handlers = null;
      };
    },
  };
}

const inTauri = "__TAURI_INTERNALS__" in window;
export const api: Api = inTauri ? tauriApi : mockApi();
export const isMock = !inTauri;

export const byteLength = (s: string) => new TextEncoder().encode(s).length;

export function errorText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return String(e);
}

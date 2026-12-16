# p2p-app desktop (Tauri)

The desktop app on top of the `p2p-app` library. React + TypeScript in `src/`,
the Rust side (Tauri) in `src-tauri/`.

## Run it

Needs everything from the root README (`cargo xtask setup`) plus Node.js 22.12 or newer
(20.19 or a newer 20.x also works; Vite needs it).

```bash
cd app
npm install          # once
npm run tauri dev    # builds the Rust side and opens the app; the first build is slow
```

### Two users on one computer

Each profile has its own key and name. With `npm run tauri dev` running, start a
second copy from another terminal:

```bash
# Windows
..\target\debug\p2p-desktop.exe --profile bob
# Linux / macOS
../target/debug/p2p-desktop --profile bob
```

They find each other on the local network (mDNS). A profile is a plain name (stored in
the app data folder under `profiles/`) or a folder path. `P2P_PROFILE=bob` works too.

### Work on the UI without Rust

```bash
npm run dev          # open http://localhost:1420 in a browser
```

Outside Tauri the UI uses a mock backend (see `src/api.ts`): fake peers, echo replies,
and "bob" always fails to receive so the error state can be seen.

## How it fits together

| UI calls (`invoke`) | Rust (`src-tauri/src/commands.rs`) |
|---|---|
| `get_profile` | saved name, limits, node if already running |
| `start_node(username)` | load or create the key, start the libp2p node |
| `search` | look for peers on the LAN and over the DHT |
| `send_message(peerId, text)` | resolves when the peer confirms it got it |

| Event (Rust to UI) | Payload |
|---|---|
| `peer-found` | `{ id, name, lan }` |
| `search-done` | none |
| `message` | `{ from: { id, name, lan }, text, at }` |

`src/api.ts` is the TypeScript side of this contract. Change both together.

## Notes

- The Rust side (`src-tauri`, crate `p2p-desktop`) is a member of the root Cargo workspace,
  so there is one `Cargo.lock` and one `target` folder.
- The key, name, contacts and saved chats are in a database encrypted with the passphrase.
- A chat is only kept after the app closes if the user presses "Save chat". That adds the
  peer as a contact and saves text messages from then on; files are not saved.
- Message limit: 1022 bytes (the library's padded 1 KiB blob).

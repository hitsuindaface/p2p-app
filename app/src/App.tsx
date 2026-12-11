import { useCallback, useEffect, useRef, useState } from "react";
import {
  api,
  errorText,
  isMock,
  newMsgId,
  type FileOffer,
  type OutgoingFile,
  type Peer,
  type Profile,
  type VerifiedRecord,
} from "./api";
import { Onboarding } from "./components/Onboarding";
import { lookalikeOf, Sidebar, type ChatSummary } from "./components/Sidebar";
import { ChatView, type ChatMessage } from "./components/ChatView";
import { FindPeople } from "./components/FindPeople";
import { SafetyNumber } from "./components/SafetyNumber";

// Peers we already offered the safety number to on first contact. The web view's storage is
// per profile, so this is too.
const PROMPTED_KEY = "safety-prompted";
const prompted = new Set<string>(JSON.parse(localStorage.getItem(PROMPTED_KEY) ?? "[]"));
const markPrompted = (id: string) => {
  prompted.add(id);
  localStorage.setItem(PROMPTED_KEY, JSON.stringify([...prompted]));
};

const newKey = (prefix: string) => `${prefix}-${Date.now()}-${Math.random().toString(36).slice(2)}`;

export default function App() {
  const [profile, setProfile] = useState<Profile | null>(null);
  const [me, setMe] = useState<Peer | null>(null);
  const [fatal, setFatal] = useState<string | null>(null);

  // Everyone seen this session: found by a search or written to us.
  const [peers, setPeers] = useState<Peer[]>([]);
  const [searching, setSearching] = useState(false);
  const [chats, setChats] = useState<Record<string, ChatMessage[]>>({});
  const [unread, setUnread] = useState<Record<string, number>>({});
  const [selected, setSelected] = useState<string | null>(null);
  const [verified, setVerified] = useState<Record<string, VerifiedRecord>>({});
  // Whether chat history is kept per peer: absent = not loaded, null = not asked yet.
  const [saveHistory, setSaveHistory] = useState<Record<string, boolean | null>>({});
  // Why the history setting of a chat could not be read, shown in that chat.
  const [historyErrors, setHistoryErrors] = useState<Record<string, string>>({});
  const [finding, setFinding] = useState(false);
  const [safety, setSafety] = useState<{ peerId: string; firstContact: boolean } | null>(null);

  const selectedRef = useRef(selected);
  selectedRef.current = selected;
  // Which chat each running file transfer belongs to.
  const transfers = useRef(new Map<string, string>());

  // Adds a peer or updates its name and LAN flag, keeping its place in the list.
  const upsertPeer = useCallback((p: Peer) => {
    setPeers((list) => {
      const i = list.findIndex((x) => x.id === p.id);
      if (i < 0) return [...list, p];
      const next = list.slice();
      next[i] = { ...p, lan: p.lan || list[i].lan };
      return next;
    });
  }, []);

  const addMessage = useCallback((peerId: string, msg: ChatMessage) => {
    setChats((c) => ({ ...c, [peerId]: [...(c[peerId] ?? []), msg] }));
  }, []);

  const updateMessage = useCallback(
    (peerId: string, key: string, patch: (m: ChatMessage) => Partial<ChatMessage>) => {
      setChats((c) => ({
        ...c,
        [peerId]: (c[peerId] ?? []).map((m) => (m.key === key ? { ...m, ...patch(m) } : m)),
      }));
    },
    [],
  );

  useEffect(() => {
    api
      .getProfile()
      .then((p) => {
        setProfile(p);
        if (p.me) setMe(p.me);
      })
      .catch((e) => setFatal(errorText(e)));
  }, []);

  useEffect(() => {
    if (!me) return;
    api
      .getVerified()
      .then(setVerified)
      .catch((e) => setFatal(`Could not load verified contacts: ${errorText(e)}`));
  }, [me]);

  // Saved chats come back as soon as the database is unlocked, even before their peers are online.
  // Keyed on the id, not `me`, so a rename does not load everything again.
  const meId = me?.id;
  useEffect(() => {
    if (!meId) return;
    let cancelled = false;
    (async () => {
      const list = await api.historyChats();
      const loaded = await Promise.all(list.map((p) => api.history(p.id)));
      if (cancelled) return;
      // Peers already seen this session keep their live name and LAN flag.
      setPeers((known) => [...known, ...list.filter((p) => !known.some((k) => k.id === p.id))]);
      setSaveHistory((s) => ({ ...s, ...Object.fromEntries(list.map((p) => [p.id, true])) }));
      setChats((c) => {
        const next = { ...c };
        list.forEach((p, i) => {
          // Messages that arrived meanwhile are also saved; keep the live copy of those.
          const live = new Map((c[p.id] ?? []).map((m) => [m.key, m]));
          const saved = loaded[i].map((m) => live.get(m.key) ?? m);
          const keys = new Set(saved.map((m) => m.key));
          next[p.id] = [...saved, ...(c[p.id] ?? []).filter((m) => !keys.has(m.key))].sort(
            (a, b) => a.at - b.at,
          );
        });
        return next;
      });
    })().catch((e) => !cancelled && setFatal(`Could not load saved messages: ${errorText(e)}`));
    return () => {
      cancelled = true;
    };
  }, [meId]);

  useEffect(
    () =>
      api.subscribe({
        peerFound: upsertPeer,
        searchDone: () => setSearching(false),
        message: (m) => {
          upsertPeer(m.from);
          addMessage(m.from.id, {
            key: m.key,
            mine: false,
            text: m.text,
            at: m.at,
            status: "sent",
          });
          if (selectedRef.current !== m.from.id) {
            setUnread((u) => ({ ...u, [m.from.id]: (u[m.from.id] ?? 0) + 1 }));
          }
        },
        fileOffer: (o) => {
          upsertPeer(o.from);
          addMessage(o.from.id, {
            key: newKey("in"),
            mine: false,
            text: o.caption,
            file: { name: o.name, size: o.size, sent: 0, offer: o },
            at: o.at,
            status: "sent",
          });
          if (selectedRef.current !== o.from.id) {
            setUnread((u) => ({ ...u, [o.from.id]: (u[o.from.id] ?? 0) + 1 }));
          }
        },
        fileProgress: (p) => {
          const peerId = transfers.current.get(p.transferId);
          if (!peerId) return;
          updateMessage(peerId, p.transferId, (m) =>
            m.file ? { file: { ...m.file, sent: Math.max(m.file.sent, p.sent) } } : {},
          );
        },
      }),
    [upsertPeer, addMessage, updateMessage],
  );

  const search = useCallback(() => {
    setSearching(true);
    api.search().catch((e) => {
      setSearching(false);
      setFatal(errorText(e));
    });
  }, []);

  // Look around as soon as the node runs.
  useEffect(() => {
    if (me) search();
  }, [me, search]);

  const select = (id: string) => {
    setSelected(id);
    setUnread((u) => ({ ...u, [id]: 0 }));
    if (!(id in saveHistory)) {
      api
        .getSaveHistory(id)
        .then((v) => setSaveHistory((s) => (id in s ? s : { ...s, [id]: v })))
        .catch((e) => setHistoryErrors((h) => ({ ...h, [id]: errorText(e) })));
    }
    // First contact: offer to compare safety numbers once, unless already verified.
    if (!verified[id] && !prompted.has(id)) {
      markPrompted(id);
      setSafety({ peerId: id, firstContact: true });
    }
  };

  // The key doubles as the message id in the saved history, so a retry updates the saved copy.
  const send = async (peerId: string, text: string, key = newMsgId()) => {
    if (!chats[peerId]?.some((m) => m.key === key)) {
      addMessage(peerId, { key, mine: true, text, at: Date.now(), status: "sending" });
    } else {
      updateMessage(peerId, key, () => ({ status: "sending", error: undefined }));
    }
    try {
      await api.sendMessage(peerId, text, key);
      updateMessage(peerId, key, () => ({ status: "sent" }));
    } catch (e) {
      updateMessage(peerId, key, () => ({ status: "failed", error: errorText(e) }));
    }
  };

  // Offers the file with its caption; resolves once the peer has downloaded it.
  const sendFile = async (peerId: string, file: OutgoingFile, caption = "", key = newKey("file")) => {
    if (!chats[peerId]?.some((m) => m.key === key)) {
      addMessage(peerId, {
        key,
        mine: true,
        text: caption,
        file: { name: file.name, size: file.size, sent: 0, source: file },
        at: Date.now(),
        status: "sending",
      });
    } else {
      updateMessage(peerId, key, (m) => ({
        status: "sending",
        error: undefined,
        file: m.file && { ...m.file, sent: 0 },
      }));
    }
    transfers.current.set(key, peerId);
    try {
      await api.sendFile(peerId, file, key, caption);
      updateMessage(peerId, key, (m) => ({
        status: "sent",
        // Everything is with the peer now; no need to keep the file for a retry.
        file: m.file && { ...m.file, sent: m.file.size, source: undefined },
      }));
    } catch (e) {
      updateMessage(peerId, key, () => ({ status: "failed", error: errorText(e) }));
    } finally {
      transfers.current.delete(key);
    }
  };

  // All files are offered at once, so the peer sees them together; the caption rides on the last one.
  const sendFiles = (peerId: string, files: OutgoingFile[], caption: string) => {
    files.forEach((f, i) => sendFile(peerId, f, i === files.length - 1 ? caption : ""));
  };

  const accept = async (peerId: string, m: ChatMessage, offer: FileOffer) => {
    updateMessage(peerId, m.key, (x) => ({
      status: "sending",
      error: undefined,
      file: x.file && { ...x.file, sent: 0, offer: undefined },
    }));
    transfers.current.set(m.key, peerId);
    try {
      const saved = await api.acceptFile(offer, m.key);
      updateMessage(peerId, m.key, (x) =>
        saved
          ? { status: "sent", file: x.file && { ...x.file, sent: x.file.size } }
          : { status: "sent", file: x.file && { ...x.file, offer } },
      );
    } catch (e) {
      // Keep the offer so the user can try again.
      updateMessage(peerId, m.key, (x) => ({
        status: "failed",
        error: errorText(e),
        file: x.file && { ...x.file, offer },
      }));
    } finally {
      transfers.current.delete(m.key);
    }
  };

  const decline = async (peerId: string, m: ChatMessage, offer: FileOffer) => {
    updateMessage(peerId, m.key, (x) => ({ file: x.file && { ...x.file, offer: undefined, declined: true } }));
    // The sender may be gone; declined stays declined here either way.
    await api.declineFile(offer).catch(() => {});
  };

  const retry = (peerId: string, m: ChatMessage) => {
    if (m.file?.source) sendFile(peerId, m.file.source, m.text, m.key);
    else if (!m.file) send(peerId, m.text, m.key);
  };

  const changeSaveHistory = async (peer: Peer, save: boolean) => {
    await api.setSaveHistory(peer.id, peer.name, save);
    setSaveHistory((s) => ({ ...s, [peer.id]: save }));
  };

  const rename = async (name: string) => {
    await api.setName(name);
    setMe((m) => m && { ...m, name: name.trim() });
  };

  const changeVerified = async (peer: Peer, on: boolean) => {
    await api.setVerified(peer.id, peer.name, on);
    setVerified((v) => {
      const next = { ...v };
      if (on) next[peer.id] = { name: peer.name, verifiedAt: Date.now() };
      else delete next[peer.id];
      return next;
    });
  };

  if (fatal) {
    return (
      <div className="center">
        <div className="card">
          <h1>Something went wrong</h1>
          <p className="error">{fatal}</p>
          <button onClick={() => location.reload()}>Reload</button>
        </div>
      </div>
    );
  }
  if (!profile) return <div className="center muted">Loading…</div>;
  if (!me) return <Onboarding profile={profile} onStarted={setMe} />;

  const byId = new Map(peers.map((p) => [p.id, p]));
  // Chats: anyone a message went to or came from, plus the one being started right now.
  const chatIds = new Set(Object.keys(chats).filter((id) => chats[id].length > 0));
  const activeIds = new Set(chatIds);
  if (selected) activeIds.add(selected);
  const summaries: ChatSummary[] = [...activeIds]
    .map((id) => byId.get(id))
    .filter((p): p is Peer => p !== undefined)
    .map((p) => ({ peer: p, last: chats[p.id]?.at(-1) }))
    .sort((a, b) => (b.last?.at ?? Infinity) - (a.last?.at ?? Infinity));

  const peer = (selected && byId.get(selected)) || null;
  const safetyPeer = safety ? byId.get(safety.peerId) : undefined;

  return (
    <div className="layout">
      {isMock && <div className="mock-banner">Mock backend: running outside Tauri</div>}
      <Sidebar
        me={me}
        chats={summaries}
        verified={verified}
        unread={unread}
        selected={selected}
        onSelect={select}
        onFind={() => setFinding(true)}
        maxNameBytes={profile.maxNameBytes}
        onRename={rename}
      />
      <ChatView
        peer={peer}
        messages={peer ? (chats[peer.id] ?? []) : []}
        maxBytes={profile.maxMessageBytes}
        verified={peer ? verified[peer.id] : undefined}
        saveHistory={peer ? saveHistory[peer.id] : undefined}
        historyLoadError={peer ? historyErrors[peer.id] : undefined}
        onSetSaveHistory={(save) => (peer ? changeSaveHistory(peer, save) : Promise.resolve())}
        lookalike={peer ? lookalikeOf(peer, verified) : null}
        onSend={(text) => peer && send(peer.id, text)}
        onSendFiles={(files, caption) => peer && sendFiles(peer.id, files, caption)}
        onRetry={(m) => peer && retry(peer.id, m)}
        onAccept={(m) => peer && m.file?.offer && accept(peer.id, m, m.file.offer)}
        onDecline={(m) => peer && m.file?.offer && decline(peer.id, m, m.file.offer)}
        onShowSafety={() => peer && setSafety({ peerId: peer.id, firstContact: false })}
        onFind={() => setFinding(true)}
      />

      {finding && (
        <FindPeople
          peers={peers}
          chatIds={chatIds}
          verified={verified}
          searching={searching}
          onSearch={search}
          onPick={(id) => {
            setFinding(false);
            select(id);
          }}
          onClose={() => setFinding(false)}
        />
      )}
      {safety && safetyPeer && (
        <SafetyNumber
          me={me}
          peer={safetyPeer}
          record={verified[safetyPeer.id]}
          firstContact={safety.firstContact}
          onChange={(on) => changeVerified(safetyPeer, on)}
          onClose={() => setSafety(null)}
        />
      )}
    </div>
  );
}

import { useCallback, useEffect, useRef, useState } from "react";
import { api, errorText, isMock, type Peer, type Profile } from "./api";
import { Onboarding } from "./components/Onboarding";
import { Sidebar } from "./components/Sidebar";
import { ChatView, type ChatMessage } from "./components/ChatView";

export default function App() {
  const [profile, setProfile] = useState<Profile | null>(null);
  const [me, setMe] = useState<Peer | null>(null);
  const [fatal, setFatal] = useState<string | null>(null);

  const [peers, setPeers] = useState<Peer[]>([]);
  const [searching, setSearching] = useState(false);
  const [chats, setChats] = useState<Record<string, ChatMessage[]>>({});
  const [unread, setUnread] = useState<Record<string, number>>({});
  const [selected, setSelected] = useState<string | null>(null);
  const selectedRef = useRef(selected);
  selectedRef.current = selected;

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

  const updateMessage = useCallback((peerId: string, key: string, patch: Partial<ChatMessage>) => {
    setChats((c) => ({
      ...c,
      [peerId]: (c[peerId] ?? []).map((m) => (m.key === key ? { ...m, ...patch } : m)),
    }));
  }, []);

  useEffect(() => {
    api
      .getProfile()
      .then((p) => {
        setProfile(p);
        if (p.me) setMe(p.me);
      })
      .catch((e) => setFatal(errorText(e)));
  }, []);

  useEffect(
    () =>
      api.subscribe({
        peerFound: upsertPeer,
        searchDone: () => setSearching(false),
        message: (m) => {
          upsertPeer(m.from);
          addMessage(m.from.id, {
            key: `in-${m.at}-${Math.random()}`,
            mine: false,
            text: m.text,
            at: m.at,
            status: "sent",
          });
          if (selectedRef.current !== m.from.id) {
            setUnread((u) => ({ ...u, [m.from.id]: (u[m.from.id] ?? 0) + 1 }));
          }
        },
      }),
    [upsertPeer, addMessage],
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
  };

  const send = async (peerId: string, text: string, key = `out-${Date.now()}-${Math.random()}`) => {
    if (!chats[peerId]?.some((m) => m.key === key)) {
      addMessage(peerId, { key, mine: true, text, at: Date.now(), status: "sending" });
    } else {
      updateMessage(peerId, key, { status: "sending", error: undefined });
    }
    try {
      await api.sendMessage(peerId, text);
      updateMessage(peerId, key, { status: "sent" });
    } catch (e) {
      updateMessage(peerId, key, { status: "failed", error: errorText(e) });
    }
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

  const peer = peers.find((p) => p.id === selected) ?? null;
  return (
    <div className="layout">
      {isMock && <div className="mock-banner">Mock backend: running outside Tauri</div>}
      <Sidebar
        me={me}
        peers={peers}
        unread={unread}
        selected={selected}
        searching={searching}
        onSearch={search}
        onSelect={select}
      />
      <ChatView
        peer={peer}
        messages={peer ? (chats[peer.id] ?? []) : []}
        maxBytes={profile.maxMessageBytes}
        onSend={(text) => peer && send(peer.id, text)}
        onRetry={(m) => peer && send(peer.id, m.text, m.key)}
      />
    </div>
  );
}

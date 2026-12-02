import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { byteLength, type Peer } from "../api";
import { Avatar } from "./Avatar";

export interface ChatMessage {
  key: string;
  mine: boolean;
  text: string;
  at: number;
  status: "sending" | "sent" | "failed";
  error?: string;
}

interface Props {
  peer: Peer | null;
  messages: ChatMessage[];
  maxBytes: number;
  onSend(text: string): void;
  onRetry(m: ChatMessage): void;
}

export function ChatView({ peer, messages, maxBytes, onSend, onRetry }: Props) {
  const [draft, setDraft] = useState("");
  const end = useRef<HTMLDivElement>(null);

  // Block body on purpose: an effect must return nothing or a cleanup function, and in
  // current WebView2 scrollIntoView returns a value, which React then calls as cleanup.
  useEffect(() => {
    end.current?.scrollIntoView({ block: "end" });
  }, [messages.length, peer?.id]);

  if (!peer) {
    return (
      <main className="chat center muted">
        <div>
          <p>Pick a peer on the left to start chatting.</p>
          <p className="small">Peers on your local network show up first, others as the search finds them.</p>
        </div>
      </main>
    );
  }

  const bytes = byteLength(draft);
  const tooLong = bytes > maxBytes;
  const canSend = draft.trim() !== "" && !tooLong;

  const send = () => {
    if (!canSend) return;
    onSend(draft);
    setDraft("");
  };
  const onKey = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      send();
    }
  };

  return (
    <main className="chat">
      <header className="chat-head">
        <Avatar peer={peer} />
        <div>
          <div className="name">{peer.name}</div>
          <div className="mono small muted" title="Peer id">{peer.id}</div>
        </div>
        <span className={`badge ${peer.lan ? "lan" : "net"}`}>{peer.lan ? "LAN" : "Internet"}</span>
      </header>

      <div className="messages">
        {messages.length === 0 && (
          <p className="muted small center-text">No messages yet. Say hi; it goes straight to {peer.name}.</p>
        )}
        {messages.map((m) => (
          <div key={m.key} className={`bubble ${m.mine ? "mine" : "theirs"} ${m.status}`}>
            <div className="text">{m.text}</div>
            <div className="meta small">
              {time(m.at)}
              {m.mine && m.status === "sending" && " · sending"}
              {m.mine && m.status === "sent" && " · delivered"}
            </div>
            {m.status === "failed" && (
              <div className="failed small">
                Not delivered: {m.error}{" "}
                <button className="link" onClick={() => onRetry(m)}>
                  Retry
                </button>
              </div>
            )}
          </div>
        ))}
        <div ref={end} />
      </div>

      <footer className="composer">
        <textarea
          value={draft}
          rows={2}
          placeholder={`Message ${peer.name}`}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={onKey}
        />
        <div className="composer-side">
          {bytes > maxBytes * 0.8 && (
            <span className={`small ${tooLong ? "error" : "muted"}`}>
              {bytes}/{maxBytes}
            </span>
          )}
          <button onClick={send} disabled={!canSend}>
            Send
          </button>
        </div>
      </footer>
    </main>
  );
}

function time(ms: number) {
  return new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

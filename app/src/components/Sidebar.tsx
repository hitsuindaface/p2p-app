import { useState } from "react";
import type { Peer, VerifiedRecord } from "../api";
import { Avatar } from "./Avatar";
import type { ChatMessage } from "./ChatView";
import { ShieldIcon } from "./FindPeople";

export interface ChatSummary {
  peer: Peer;
  last: ChatMessage | undefined;
}

interface Props {
  me: Peer;
  chats: ChatSummary[];
  verified: Record<string, VerifiedRecord>;
  unread: Record<string, number>;
  selected: string | null;
  // Shown above the chats, for example when saved ones could not be loaded.
  error: string | null;
  onSelect(id: string): void;
  onFind(): void;
  onRelays(): void;
}

export function Sidebar({ me, chats, verified, unread, selected, error, onSelect, onFind, onRelays }: Props) {
  const [copied, setCopied] = useState(false);
  const copyId = () => {
    navigator.clipboard.writeText(me.id).then(() => {
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    });
  };

  return (
    <aside className="sidebar">
      <div className="me">
        <Avatar peer={me} />
        <div className="me-text">
          <div className="name">{me.name}</div>
          <button className="link mono small" title="Copy your peer id" onClick={copyId}>
            {copied ? "copied" : short(me.id)}
          </button>
        </div>
        <button className="link small" onClick={onRelays} title="Relays this app uses">
          Relays
        </button>
      </div>

      <div className="peers-head">
        <span>Chats</span>
        <button className="icon add" onClick={onFind} title="Find people" aria-label="Find people">
          +
        </button>
      </div>

      {error && <p className="error small sidebar-error">{error}</p>}
      <ul className="peers">
        {chats.length === 0 && (
          <li className="empty muted small">
            No chats yet. Press <b>+</b> to find people on your network or the internet.
          </li>
        )}
        {chats.map(({ peer: p, last }) => {
          const lookalike = lookalikeOf(p, verified);
          return (
            <li key={p.id}>
              <button
                className={`peer ${p.id === selected ? "active" : ""}`}
                onClick={() => onSelect(p.id)}
              >
                <Avatar peer={p} />
                <span className="peer-text">
                  <span className="name">
                    {p.name}
                    {verified[p.id] && <ShieldIcon />}
                  </span>
                  {lookalike ? (
                    <span className="small error">Not the {lookalike} you verified</span>
                  ) : (
                    <span className="small muted preview">{preview(last)}</span>
                  )}
                </span>
                {(unread[p.id] ?? 0) > 0 && <span className="unread">{unread[p.id]}</span>}
              </button>
            </li>
          );
        })}
      </ul>
    </aside>
  );
}

function preview(m: ChatMessage | undefined) {
  if (!m) return "No messages yet";
  const body = m.file ? `📎 ${m.file.name}` : m.text;
  return m.mine ? `You: ${body}` : body;
}

// The name of a verified contact this unverified peer shares a name with, if any:
// possibly someone pretending to be them.
export function lookalikeOf(p: Peer, verified: Record<string, VerifiedRecord>): string | null {
  if (verified[p.id]) return null;
  const name = p.name.trim().toLowerCase();
  for (const [id, v] of Object.entries(verified)) {
    if (id !== p.id && v.name.trim().toLowerCase() === name) return v.name;
  }
  return null;
}

export function short(id: string) {
  return `${id.slice(0, 8)}…${id.slice(-6)}`;
}

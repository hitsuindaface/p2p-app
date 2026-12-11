import { useState, type FormEvent } from "react";
import { byteLength, errorText, type Peer, type VerifiedRecord } from "../api";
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
  onSelect(id: string): void;
  onFind(): void;
  maxNameBytes: number;
  onRename(name: string): Promise<void>;
}

export function Sidebar(props: Props) {
  const { me, chats, verified, unread, selected, onSelect, onFind, maxNameBytes, onRename } = props;
  const [copied, setCopied] = useState(false);
  // The name being typed while renaming; null when not renaming.
  const [draft, setDraft] = useState<string | null>(null);
  const [renamed, setRenamed] = useState(false);
  const [renameError, setRenameError] = useState<string | null>(null);
  const draftOk = draft !== null && draft.trim() !== "" && byteLength(draft.trim()) <= maxNameBytes;

  const rename = async (e: FormEvent) => {
    e.preventDefault();
    if (!draftOk) return;
    setRenameError(null);
    try {
      await onRename(draft);
      setDraft(null);
      setRenamed(true);
    } catch (err) {
      setRenameError(errorText(err));
    }
  };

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
          {draft === null ? (
            <button className="link name" title="Change your name" onClick={() => setDraft(me.name)}>
              {me.name}
            </button>
          ) : (
            <form className="rename" onSubmit={rename}>
              <input
                autoFocus
                value={draft}
                aria-label="Your name"
                onChange={(e) => setDraft(e.target.value)}
                onKeyDown={(e) => e.key === "Escape" && setDraft(null)}
              />
              <button type="submit" className="small" disabled={!draftOk}>
                Save
              </button>
            </form>
          )}
          {renameError && <div className="small error">{renameError}</div>}
          {renamed && <div className="small muted">Others see the new name after a restart.</div>}
          <button className="link mono small" title="Copy your peer id" onClick={copyId}>
            {copied ? "copied" : short(me.id)}
          </button>
        </div>
      </div>

      <div className="peers-head">
        <span>Chats</span>
        <button className="icon add" onClick={onFind} title="Find people" aria-label="Find people">
          +
        </button>
      </div>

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

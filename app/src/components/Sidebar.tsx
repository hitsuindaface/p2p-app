import { useState } from "react";
import type { Peer } from "../api";
import { Avatar } from "./Avatar";

interface Props {
  me: Peer;
  peers: Peer[];
  unread: Record<string, number>;
  selected: string | null;
  searching: boolean;
  onSearch(): void;
  onSelect(id: string): void;
}

export function Sidebar({ me, peers, unread, selected, searching, onSearch, onSelect }: Props) {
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
      </div>

      <div className="peers-head">
        <span>Peers</span>
        <button className="small" onClick={onSearch} disabled={searching}>
          {searching ? <span className="spinner" /> : null}
          {searching ? "Searching" : "Search"}
        </button>
      </div>

      <ul className="peers">
        {peers.length === 0 && (
          <li className="empty muted small">
            {searching ? "Looking on the local network and the internet…" : "Nobody found yet."}
          </li>
        )}
        {peers.map((p) => (
          <li key={p.id}>
            <button
              className={`peer ${p.id === selected ? "active" : ""}`}
              onClick={() => onSelect(p.id)}
            >
              <Avatar peer={p} />
              <span className="peer-text">
                <span className="name">{p.name}</span>
                <span className="mono small muted">{short(p.id)}</span>
              </span>
              <span className={`badge ${p.lan ? "lan" : "net"}`}>{p.lan ? "LAN" : "Internet"}</span>
              {(unread[p.id] ?? 0) > 0 && <span className="unread">{unread[p.id]}</span>}
            </button>
          </li>
        ))}
      </ul>
    </aside>
  );
}

export function short(id: string) {
  return `${id.slice(0, 8)}…${id.slice(-6)}`;
}

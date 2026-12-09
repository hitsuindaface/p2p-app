import { useState } from "react";
import type { Peer, VerifiedRecord } from "../api";
import { Avatar } from "./Avatar";
import { Modal } from "./Modal";
import { lookalikeOf, short } from "./Sidebar";

interface Props {
  peers: Peer[];
  // Peers that already have a chat.
  chatIds: Set<string>;
  verified: Record<string, VerifiedRecord>;
  searching: boolean;
  onSearch(): void;
  onPick(id: string): void;
  onClose(): void;
}

export function FindPeople({ peers, chatIds, verified, searching, onSearch, onPick, onClose }: Props) {
  const [filter, setFilter] = useState("");
  const q = filter.trim().toLowerCase();
  const shown = q
    ? peers.filter((p) => p.name.toLowerCase().includes(q) || p.id.toLowerCase().includes(q))
    : peers;

  return (
    <Modal title="Find people" onClose={onClose}>
      <div className="find-bar">
        <input
          autoFocus
          value={filter}
          placeholder="Filter by name or peer id"
          onChange={(e) => setFilter(e.target.value)}
        />
        <button onClick={onSearch} disabled={searching}>
          {searching && <span className="spinner" />}
          {searching ? "Searching" : "Search"}
        </button>
      </div>

      <ul className="peers find-list">
        {shown.length === 0 && (
          <li className="empty muted small">
            {searching
              ? "Looking on the local network and the internet…"
              : peers.length
                ? "Nobody matches that filter."
                : "Nobody found yet. Press Search to look again."}
          </li>
        )}
        {shown.map((p) => {
          const lookalike = lookalikeOf(p, verified);
          return (
            <li key={p.id}>
              <button className="peer" onClick={() => onPick(p.id)}>
                <Avatar peer={p} />
                <span className="peer-text">
                  <span className="name">
                    {p.name}
                    {verified[p.id] && <ShieldIcon />}
                  </span>
                  <span className="mono small muted">{short(p.id)}</span>
                  {lookalike && (
                    <span className="small error">Not the {lookalike} you verified</span>
                  )}
                </span>
                {chatIds.has(p.id) && <span className="small muted">In chats</span>}
                <span className={`badge ${p.lan ? "lan" : "net"}`}>{p.lan ? "LAN" : "Internet"}</span>
              </button>
            </li>
          );
        })}
      </ul>
    </Modal>
  );
}

export function ShieldIcon({ title = "Verified" }: { title?: string }) {
  return (
    <svg className="shield" viewBox="0 0 16 16" width="13" height="13" aria-label={title} role="img">
      <title>{title}</title>
      <path
        fill="currentColor"
        d="M8 1 2.5 3v4.2c0 3.4 2.3 6.4 5.5 7.8 3.2-1.4 5.5-4.4 5.5-7.8V3L8 1Zm-1 10L4.3 8.3l1.1-1.1L7 8.8l3.6-3.6 1.1 1.1L7 11Z"
      />
    </svg>
  );
}

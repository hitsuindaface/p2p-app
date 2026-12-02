import type { Peer } from "../api";

// A colour from the peer id, so the same peer always looks the same.
export function Avatar({ peer }: { peer: Peer }) {
  let h = 0;
  for (const c of peer.id) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  const initial = [...peer.name][0]?.toUpperCase() ?? "?";
  return (
    <span className="avatar" style={{ background: `hsl(${h % 360} 45% 38%)` }} aria-hidden>
      {initial}
    </span>
  );
}

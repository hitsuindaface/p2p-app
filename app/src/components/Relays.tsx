import { useEffect, useState } from "react";
import { api, errorText } from "../api";
import { Modal } from "./Modal";

interface Props {
  onClose(): void;
}

// Saved relays: the app registers with all of them so peers behind NAT can reach it.
export function Relays({ onClose }: Props) {
  const [relays, setRelays] = useState<string[]>([]);
  const [address, setAddress] = useState("");
  const [error, setError] = useState<string | null>(null);

  const run = (p: Promise<string[]>) =>
    p.then(
      (list) => {
        setRelays(list);
        setError(null);
        return true;
      },
      (e) => {
        setError(errorText(e));
        return false;
      },
    );

  useEffect(() => void run(api.getRelays()), []);

  const add = async () => {
    if (address.trim() && (await run(api.addRelay(address)))) setAddress("");
  };

  return (
    <Modal title="Relays" onClose={onClose}>
      <form
        className="find-bar"
        onSubmit={(e) => {
          e.preventDefault();
          add();
        }}
      >
        <input
          autoFocus
          value={address}
          placeholder="relay.example.com, host:port or a multiaddr"
          onChange={(e) => setAddress(e.target.value)}
        />
        <button type="submit" disabled={!address.trim()}>
          Add
        </button>
      </form>
      {error && <p className="error small relays-note">{error}</p>}
      <ul className="peers find-list">
        {relays.length === 0 && (
          <li className="empty muted small">
            No relays. Peers outside your network can only reach you if you add one.
          </li>
        )}
        {relays.map((r) => (
          <li key={r} className="relay">
            <span className="mono small">{r}</span>
            <button className="link small" onClick={() => run(api.removeRelay(r))}>
              Remove
            </button>
          </li>
        ))}
      </ul>
    </Modal>
  );
}

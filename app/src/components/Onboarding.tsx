import { useState, type FormEvent } from "react";
import { api, byteLength, errorText, type Peer, type Profile } from "../api";

interface Props {
  profile: Profile;
  onStarted(me: Peer): void;
}

export function Onboarding({ profile, onStarted }: Props) {
  const [name, setName] = useState(profile.savedName ?? "");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const bytes = byteLength(name.trim());
  const tooLong = bytes > profile.maxNameBytes;

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      onStarted(await api.startNode(name));
    } catch (err) {
      setError(errorText(err));
      setBusy(false);
    }
  };

  return (
    <div className="center">
      <form className="card onboarding" onSubmit={submit}>
        <h1>p2p-app</h1>
        <p className="muted">
          Encrypted messaging with no server in between. Your identity is a key pair made on
          this device; no account, no phone number.
        </p>
        <label htmlFor="name">Your name</label>
        <input
          id="name"
          autoFocus
          value={name}
          maxLength={64}
          placeholder="What others see"
          onChange={(e) => setName(e.target.value)}
        />
        {tooLong && <p className="error">At most {profile.maxNameBytes} bytes.</p>}
        {error && <p className="error">{error}</p>}
        <button type="submit" disabled={busy || !name.trim() || tooLong}>
          {busy ? "Starting…" : profile.savedName ? "Continue" : "Create identity"}
        </button>
        {profile.profile !== "default" && <p className="muted small">Profile: {profile.profile}</p>}
      </form>
    </div>
  );
}

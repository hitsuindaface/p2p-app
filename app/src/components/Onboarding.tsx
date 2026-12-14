import { useState, type FormEvent } from "react";
import { api, byteLength, errorText, type Peer, type Profile } from "../api";

interface Props {
  profile: Profile;
  onStarted(me: Peer): void;
}

// First launch: a name and a new passphrase. Later launches: only the passphrase, which unlocks
// the encrypted database. If the first launch was cut short, the name is asked for after unlocking.
export function Onboarding({ profile, onStarted }: Props) {
  const [needsName, setNeedsName] = useState(false);
  const askName = !profile.exists || needsName;
  const [name, setName] = useState(profile.savedName ?? "");
  const [passphrase, setPassphrase] = useState("");
  const [repeat, setRepeat] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const bytes = byteLength(name.trim());
  const tooLong = bytes > profile.maxNameBytes;
  const nameOk = !askName || (name.trim() !== "" && !tooLong);
  const passphraseOk = passphrase !== "" && (profile.exists || repeat === passphrase);

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const me = await api.unlock(passphrase, askName ? name : undefined);
      if (me) return onStarted(me);
      setNeedsName(true);
    } catch (err) {
      setError(errorText(err));
    }
    setBusy(false);
  };

  return (
    <div className="center">
      <form className="card onboarding" onSubmit={submit}>
        <h1>p2p-app</h1>
        <p className="muted">
          Encrypted messaging with no server in between. Your identity is a key pair made on
          this device; no account, no phone number.
        </p>
        {askName && (
          <>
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
          </>
        )}
        <label htmlFor="passphrase">Passphrase</label>
        <input
          id="passphrase"
          type="password"
          autoFocus={!askName}
          disabled={needsName}
          value={passphrase}
          onChange={(e) => setPassphrase(e.target.value)}
        />
        {!profile.exists && (
          <>
            <label htmlFor="repeat">Repeat passphrase</label>
            <input
              id="repeat"
              type="password"
              value={repeat}
              onChange={(e) => setRepeat(e.target.value)}
            />
            {repeat !== "" && repeat !== passphrase && (
              <p className="error">The passphrases differ.</p>
            )}
          </>
        )}
        {error && <p className="error">{error}</p>}
        <button type="submit" disabled={busy || !nameOk || !passphraseOk}>
          {busy ? "Starting…" : askName ? "Create identity" : "Unlock"}
        </button>
        {profile.profile !== "default" && <p className="muted small">Profile: {profile.profile}</p>}
      </form>
    </div>
  );
}

import { useState, type FormEvent } from "react";
import { api, byteLength, errorText, type Peer, type Profile } from "../api";

interface Props {
  profile: Profile;
  onStarted(me: Peer): void;
}

// First launch: pick a name and a passphrase. Later launches: enter the passphrase. If the first
// launch was cut short, the database opens without an identity and the name is asked for then.
// The passphrase protects the database with your key, contacts and messages; it is not stored
// anywhere, so a forgotten one cannot be recovered.
export function Onboarding({ profile, onStarted }: Props) {
  const creating = !profile.exists;
  // Unlocked, but the database has no identity yet.
  const [needsName, setNeedsName] = useState(false);
  const askName = creating || needsName;
  const [name, setName] = useState(profile.legacyName ?? "");
  const [passphrase, setPassphrase] = useState("");
  const [confirm, setConfirm] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const bytes = byteLength(name.trim());
  const tooLong = bytes > profile.maxNameBytes;
  const tooShort = creating && [...passphrase].length < profile.minPassphraseChars;
  const mismatch = creating && confirm !== "" && confirm !== passphrase;
  const nameOk = !askName || (name.trim() !== "" && !tooLong);
  const ready = nameOk && (creating ? !tooShort && confirm === passphrase : passphrase !== "");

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
          {creating
            ? "Encrypted messaging with no server in between. Your passphrase encrypts everything stored on this device and cannot be recovered if you forget it."
            : needsName
              ? "Setting up this profile was not finished. Pick a name to finish it."
              : "Enter your passphrase to unlock your identity and messages."}
        </p>
        {creating && profile.hasLegacyIdentity && (
          <p className="muted small">
            Your existing identity will be moved into the encrypted database, so your contacts
            still recognise you. The old unencrypted key file is deleted.
          </p>
        )}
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
          autoComplete={creating ? "new-password" : "current-password"}
          value={passphrase}
          onChange={(e) => setPassphrase(e.target.value)}
        />
        {creating && passphrase !== "" && tooShort && (
          <p className="error">At least {profile.minPassphraseChars} characters.</p>
        )}
        {creating && (
          <>
            <label htmlFor="confirm">Repeat passphrase</label>
            <input
              id="confirm"
              type="password"
              autoComplete="new-password"
              value={confirm}
              onChange={(e) => setConfirm(e.target.value)}
            />
            {mismatch && <p className="error">The passphrases differ.</p>}
          </>
        )}
        {error && <p className="error">{error}</p>}
        <button type="submit" disabled={busy || !ready}>
          {busy ? (askName ? "Creating…" : "Unlocking…") : askName ? "Create identity" : "Unlock"}
        </button>
        {profile.profile !== "default" && <p className="muted small">Profile: {profile.profile}</p>}
      </form>
    </div>
  );
}

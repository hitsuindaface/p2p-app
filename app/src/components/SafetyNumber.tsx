import { useEffect, useState } from "react";
import { api, errorText, type Peer, type VerifiedRecord } from "../api";
import { Modal } from "./Modal";
import { ShieldIcon } from "./FindPeople";

interface Props {
  me: Peer;
  peer: Peer;
  record: VerifiedRecord | undefined;
  // Shown on first contact rather than opened by the user.
  firstContact: boolean;
  onChange(verified: boolean): Promise<void>;
  onClose(): void;
}

export function SafetyNumber({ me, peer, record, firstContact, onChange, onClose }: Props) {
  const [digits, setDigits] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let live = true;
    api
      .safetyNumber(peer.id)
      .then((d) => live && setDigits(d))
      .catch((e) => live && setError(errorText(e)));
    return () => {
      live = false;
    };
  }, [peer.id]);

  const set = async (on: boolean) => {
    setBusy(true);
    setError(null);
    try {
      await onChange(on);
      if (on) onClose();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal title={firstContact ? `New contact: ${peer.name}` : "Safety number"} onClose={onClose}>
      <div className="safety">
        {record ? (
          <p className="verified-note">
            <ShieldIcon /> You verified {peer.name} on {new Date(record.verifiedAt).toLocaleDateString()}.
          </p>
        ) : (
          <p>
            To make sure you are really talking to <b>{peer.name}</b> and nobody sits in between,
            compare this number with theirs. Do it in person, or over a call where you recognise
            their voice. Their app shows the same number for you.
          </p>
        )}

        <div className="digits mono" aria-label="Safety number">
          {digits
            ? digits.split(" ").map((g, i) => <span key={i}>{g}</span>)
            : !error && <span className="muted small">Working it out…</span>}
        </div>

        <p className="small muted">
          Between you ({me.name}) and {peer.name}. If the numbers differ, do not trust this chat:
          someone may be pretending to be {peer.name}.
        </p>
        {error && <p className="error small">{error}</p>}

        <div className="modal-actions">
          {record ? (
            <>
              <button className="ghost" onClick={() => set(false)} disabled={busy}>
                Remove verification
              </button>
              <button onClick={onClose}>Done</button>
            </>
          ) : (
            <>
              <button className="ghost" onClick={onClose}>
                {firstContact ? "Later" : "Cancel"}
              </button>
              <button onClick={() => set(true)} disabled={busy || !digits}>
                The numbers match
              </button>
            </>
          )}
        </div>
      </div>
    </Modal>
  );
}

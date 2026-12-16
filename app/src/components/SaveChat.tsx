import { useState } from "react";
import { errorText, type Peer } from "../api";
import { Modal } from "./Modal";

interface Props {
  peer: Peer;
  saved: boolean;
  onChange(save: boolean): Promise<void>;
  onClose(): void;
}

// Asks before a chat is saved on this device, and before the saved copy is deleted.
export function SaveChat({ peer, saved, onChange, onClose }: Props) {
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const confirm = async () => {
    setBusy(true);
    setError(null);
    try {
      await onChange(!saved);
      onClose();
    } catch (e) {
      setError(errorText(e));
      setBusy(false);
    }
  };

  return (
    <Modal title={saved ? "Stop saving this chat?" : "Save this chat?"} onClose={onClose}>
      <div className="dialog-body">
        {saved ? (
          <p>
            The saved messages with <b>{peer.name}</b> are deleted from this device. You can still read
            this chat until you close the app. {peer.name} keeps their own copy, if they saved one.
          </p>
        ) : (
          <>
            <p>
              Text messages with <b>{peer.name}</b> are saved from now on, encrypted with your
              passphrase, and are here again the next time you open the app.
            </p>
            <p className="small muted">
              This adds {peer.name} to your contacts. Messages already in this chat and files are not saved.
            </p>
          </>
        )}
        {error && <p className="error small">{error}</p>}
        <div className="modal-actions">
          <button className="ghost" onClick={onClose}>
            Cancel
          </button>
          <button onClick={confirm} disabled={busy}>
            {saved ? "Delete and stop saving" : "Save chat"}
          </button>
        </div>
      </div>
    </Modal>
  );
}

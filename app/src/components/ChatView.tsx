import { useCallback, useEffect, useRef, useState, type KeyboardEvent } from "react";
import {
  api,
  byteLength,
  errorText,
  formatBytes,
  type FileOffer,
  type OutgoingFile,
  type Peer,
  type VerifiedRecord,
} from "../api";
import { Avatar } from "./Avatar";
import { ShieldIcon } from "./FindPeople";

export interface ChatFile {
  name: string;
  size: number;
  // Bytes sent or received so far.
  sent: number;
  // Kept so a failed send can be retried.
  source?: OutgoingFile;
  // Incoming file the user has not accepted or declined yet.
  offer?: FileOffer;
  declined?: boolean;
}

export interface ChatMessage {
  key: string;
  mine: boolean;
  // For file messages: the caption, possibly empty.
  text: string;
  file?: ChatFile;
  at: number;
  status: "sending" | "sent" | "failed";
  error?: string;
}

interface Props {
  peer: Peer | null;
  messages: ChatMessage[];
  maxBytes: number;
  verified: VerifiedRecord | undefined;
  // Whether messages with this peer are saved on this device; null = not asked yet,
  // undefined = not loaded yet. Turning it off deletes the saved messages.
  saveHistory: boolean | null | undefined;
  onSetSaveHistory(save: boolean): Promise<void>;
  // Set when the history setting could not be read.
  historyLoadError: string | undefined;
  // Name of a verified contact this peer shares a name with.
  lookalike: string | null;
  onSend(text: string): void;
  // Sends the files, with the text as a caption on the last one.
  onSendFiles(files: OutgoingFile[], caption: string): void;
  onRetry(m: ChatMessage): void;
  onAccept(m: ChatMessage): void;
  onDecline(m: ChatMessage): void;
  onShowSafety(): void;
  onFind(): void;
}

export function ChatView(props: Props) {
  const {
    peer,
    messages,
    maxBytes,
    verified,
    saveHistory,
    onSetSaveHistory,
    historyLoadError,
    lookalike,
    onSend,
    onSendFiles,
    onRetry,
    onAccept,
    onDecline,
    onShowSafety,
    onFind,
  } = props;
  const [draft, setDraft] = useState("");
  const [dragging, setDragging] = useState(false);
  const [pickError, setPickError] = useState<string | null>(null);
  const [confirmOff, setConfirmOff] = useState(false);
  const [historyError, setHistoryError] = useState<string | null>(null);
  // Files waiting in the composer, per chat, until the user presses Send.
  const [staged, setStaged] = useState<Record<string, OutgoingFile[]>>({});
  const end = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  const peerId = peer?.id ?? null;

  const stage = useCallback(
    (files: OutgoingFile[]) => {
      if (!peerId) return;
      setStaged((s) => {
        const have = s[peerId] ?? [];
        const fresh = files.filter((f) => !have.some((h) => sameFile(h, f)));
        return { ...s, [peerId]: [...have, ...fresh] };
      });
      input.current?.focus();
    },
    [peerId],
  );
  const stageRef = useRef(stage);
  stageRef.current = stage;

  // These belong to one chat; the view itself stays mounted when the chat changes.
  useEffect(() => {
    setConfirmOff(false);
    setHistoryError(null);
  }, [peerId]);

  // Block body on purpose: an effect must return nothing or a cleanup function, and in
  // current WebView2 scrollIntoView returns a value, which React then calls as cleanup.
  useEffect(() => {
    end.current?.scrollIntoView({ block: "end" });
  }, [messages.length, peer?.id]);

  // Files can be dropped anywhere in the window while a chat is open.
  const hasPeer = peer !== null;
  useEffect(() => {
    if (!hasPeer) return;
    const off = api.onFileDrop({
      enter: () => setDragging(true),
      leave: () => setDragging(false),
      drop: (files) => stageRef.current(files),
    });
    return () => {
      off();
      setDragging(false);
    };
  }, [hasPeer]);

  if (!peer) {
    return (
      <main className="chat center muted">
        <div>
          <p>Pick a chat on the left, or start a new one.</p>
          <button onClick={onFind}>Find people</button>
        </div>
      </main>
    );
  }

  const files = staged[peer.id] ?? [];
  const bytes = byteLength(draft);
  const tooLong = bytes > maxBytes;
  const canSend = (draft.trim() !== "" || files.length > 0) && !tooLong;

  const send = () => {
    if (!canSend) return;
    if (files.length) {
      onSendFiles(files, draft.trim() === "" ? "" : draft);
      setStaged((s) => ({ ...s, [peer.id]: [] }));
    } else {
      onSend(draft);
    }
    setDraft("");
  };
  const unstage = (f: OutgoingFile) =>
    setStaged((s) => ({ ...s, [peer.id]: (s[peer.id] ?? []).filter((x) => x !== f) }));
  const onKey = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      send();
    }
  };
  const historyAction = async (action: () => Promise<void>) => {
    setHistoryError(null);
    try {
      await action();
    } catch (e) {
      setHistoryError(errorText(e));
    }
  };
  const attach = async () => {
    setPickError(null);
    try {
      const picked = await api.pickFiles();
      if (picked.length) stage(picked);
    } catch (e) {
      setPickError(errorText(e));
    }
  };

  return (
    <main className="chat">
      <header className="chat-head">
        <Avatar peer={peer} />
        <div>
          <div className="name">
            {peer.name}
            {verified && <ShieldIcon />}
          </div>
          <div className="mono small muted" title="Peer id">{peer.id}</div>
        </div>
        {typeof saveHistory === "boolean" && (
          <button
            className="ghost small"
            title="Keep this chat on this device, encrypted with your passphrase"
            onBlur={() => setConfirmOff(false)}
            onClick={() => {
              // Turning it off deletes the saved messages. window.confirm is not reliable in
              // the web view, so ask with a second click.
              if (saveHistory && !confirmOff) return setConfirmOff(true);
              setConfirmOff(false);
              historyAction(() => onSetSaveHistory(!saveHistory));
            }}
          >
            {confirmOff ? "Delete saved messages?" : `History ${saveHistory ? "on" : "off"}`}
          </button>
        )}
        <button className="ghost small" onClick={onShowSafety} title="Compare safety numbers">
          Safety number
        </button>
        <span className={`badge ${peer.lan ? "lan" : "net"}`}>{peer.lan ? "LAN" : "Internet"}</span>
      </header>

      {lookalike ? (
        <div className="trust-banner danger small">
          <span>
            This is <b>not</b> the {lookalike} you verified. It uses the same name with a different key.
            Be careful what you share.
          </span>
          <button className="link" onClick={onShowSafety}>
            Details
          </button>
        </div>
      ) : (
        !verified && (
          <div className="trust-banner small">
            <span>Not verified yet. Compare safety numbers to be sure this is really {peer.name}.</span>
            <button className="link" onClick={onShowSafety}>
              Verify
            </button>
          </div>
        )
      )}

      {saveHistory === null && (
        <div className="trust-banner small">
          <span>Save your messages with {peer.name} on this device? They are stored encrypted.</span>
          <span className="banner-actions">
            <button className="link" onClick={() => historyAction(() => onSetSaveHistory(true))}>
              Save
            </button>
            <button className="link" onClick={() => historyAction(() => onSetSaveHistory(false))}>
              Don't save
            </button>
          </span>
        </div>
      )}
      {(historyError ?? historyLoadError) && (
        <div className="trust-banner danger small">{historyError ?? historyLoadError}</div>
      )}

      <div className="messages">
        {messages.length === 0 && (
          <p className="muted small center-text">
            No messages yet. Say hi or attach a file; it goes straight to {peer.name}.
          </p>
        )}
        {messages.map((m) => (
          <div key={m.key} className={`bubble ${m.mine ? "mine" : "theirs"} ${m.status}`}>
            {m.file && <FileCard file={m.file} status={m.status} mine={m.mine} />}
            {m.file?.offer && (
              <div className="small">
                <button className="small" onClick={() => onAccept(m)}>
                  Accept
                </button>{" "}
                <button className="ghost small" onClick={() => onDecline(m)}>
                  Decline
                </button>
              </div>
            )}
            {m.file?.declined && <div className="small muted">Declined</div>}
            {m.text && <div className={`text ${m.file ? "caption" : ""}`}>{m.text}</div>}
            <div className="meta small">
              {time(m.at)}
              {m.mine && m.status === "sending" && (m.file ? "" : " · sending")}
              {m.mine && m.status === "sent" && " · delivered"}
            </div>
            {m.status === "failed" && (
              <div className="failed small">
                Not delivered: {m.error}{" "}
                {(!m.file || m.file.source) && (
                  <button className="link" onClick={() => onRetry(m)}>
                    Retry
                  </button>
                )}
              </div>
            )}
          </div>
        ))}
        <div ref={end} />
      </div>

      <footer className="composer">
        {files.length > 0 && (
          <ul className="staged" aria-label="Files to send">
            {files.map((f) => (
              <li key={f.path ?? `${f.name}-${f.size}`} className="chip">
                <span className="file-icon small-icon" aria-hidden>
                  {extension(f.name)}
                </span>
                <span className="file-text">
                  <span className="file-name" title={f.name}>
                    {f.name}
                  </span>
                  <span className="small muted">{formatBytes(f.size)}</span>
                </span>
                <button className="icon" onClick={() => unstage(f)} title="Remove" aria-label={`Remove ${f.name}`}>
                  ×
                </button>
              </li>
            ))}
          </ul>
        )}
        <div className="composer-row">
        <button className="icon attach" onClick={attach} title="Attach files" aria-label="Attach files">
          <PaperclipIcon />
        </button>
        <textarea
          ref={input}
          value={draft}
          rows={2}
          placeholder={files.length ? "Add a message (optional)" : `Message ${peer.name}`}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={onKey}
        />
        <div className="composer-side">
          {pickError && <span className="small error">{pickError}</span>}
          {bytes > maxBytes * 0.8 && (
            <span className={`small ${tooLong ? "error" : "muted"}`}>
              {bytes}/{maxBytes}
            </span>
          )}
          <button onClick={send} disabled={!canSend}>
            Send
          </button>
        </div>
        </div>
      </footer>

      {dragging && (
        <div className="drop-overlay" aria-hidden>
          <div className="drop-target">
            <PaperclipIcon size={28} />
            <div className="name">Drop to attach</div>
            <div className="small muted">You can add a message before sending to {peer.name}</div>
          </div>
        </div>
      )}
    </main>
  );
}

function FileCard({ file, status, mine }: { file: ChatFile; status: ChatMessage["status"]; mine: boolean }) {
  const pct = file.size > 0 ? Math.min(100, Math.round((file.sent / file.size) * 100)) : 0;
  return (
    <div className="file-card">
      <span className="file-icon" aria-hidden>
        {extension(file.name)}
      </span>
      <span className="file-text">
        <span className="file-name" title={file.name}>
          {file.name}
        </span>
        <span className="small muted">
          {status !== "sending"
            ? formatBytes(file.size)
            : mine && file.sent === 0
              ? `${formatBytes(file.size)} · waiting for them to accept`
              : `${formatBytes(file.sent)} of ${formatBytes(file.size)}`}
        </span>
        {status === "sending" && (
          <span className="progress" role="progressbar" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}>
            <span style={{ width: `${pct}%` }} />
          </span>
        )}
      </span>
    </div>
  );
}

function sameFile(a: OutgoingFile, b: OutgoingFile) {
  if (a.path || b.path) return a.path === b.path;
  return a.name === b.name && a.size === b.size;
}

function PaperclipIcon({ size = 18 }: { size?: number }) {
  return (
    <svg viewBox="0 0 24 24" width={size} height={size} aria-hidden fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <path d="m21.4 11.6-9.2 9.2a6 6 0 0 1-8.5-8.5l9.2-9.2a4 4 0 0 1 5.7 5.7l-9.2 9.2a2 2 0 0 1-2.8-2.8l8.5-8.5" />
    </svg>
  );
}

function extension(name: string) {
  const dot = name.lastIndexOf(".");
  const ext = dot > 0 ? name.slice(dot + 1) : "";
  return ext && ext.length <= 4 ? ext.toUpperCase() : "FILE";
}

function time(ms: number) {
  return new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

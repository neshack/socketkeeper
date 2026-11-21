import { useState } from "react";
import { copyText, errorText } from "../lib/api";
import type { BridgeSnapshot, KeySummary, Profile } from "../lib/types";
import { Icon } from "./Icon";
import { LockChamber } from "./LockChamber";

interface BridgeDetailProps {
  profile: Profile;
  keyRecord: KeySummary | null;
  bridge: BridgeSnapshot;
  busy: boolean;
  error: string | null;
  onOpen: () => void;
  onClose: () => void;
  onEdit: () => void;
}

const stamp = new Intl.DateTimeFormat(undefined, {
  dateStyle: "medium",
  timeStyle: "short",
});

const stateWords: Record<BridgeSnapshot["phase"], string> = {
  closed: "Closed",
  opening: "Opening",
  open: "Open",
  stale: "Lost",
  failed: "Failed",
};

function authLabel(profile: Profile, record: KeySummary | null): string {
  switch (profile.auth.kind) {
    case "key": {
      const base = record ? `Key · ${record.label}` : "Key · missing from vault";
      return profile.hasPassword ? `${base} · password stored` : base;
    }
    case "password":
      return "Password · stored in the vault";
    case "agent":
      return "Your SSH agent";
  }
}

export function BridgeDetail({
  profile,
  keyRecord,
  bridge,
  busy,
  error,
  onOpen,
  onClose,
  onEdit,
}: BridgeDetailProps) {
  const [copied, setCopied] = useState<string | null>(null);
  const [copyError, setCopyError] = useState<string | null>(null);
  const isOpen = bridge.phase === "open";

  async function copy(label: string, value: string) {
    const ok = await copyText(value);
    if (ok) {
      setCopied(label);
      setCopyError(null);
      window.setTimeout(() => setCopied((current) => (current === label ? null : current)), 1800);
    } else {
      setCopyError("Could not reach the clipboard. Select the text and copy it by hand.");
    }
  }

  const problem = error ?? (bridge.phase === "failed" ? bridge.detail : null);

  return (
    <section>
      <div className="detail-head">
        <div>
          <h1>{profile.label}</h1>
          <div className="addr selectable">
            {profile.user}@{profile.host}:{profile.port}
          </div>
        </div>
        <div className="detail-actions">
          <button type="button" className="btn btn-quiet" onClick={onEdit}>
            Edit
          </button>
          {isOpen ? (
            <button
              type="button"
              className="btn btn-secondary"
              onClick={onClose}
              disabled={busy}
            >
              {busy && <Icon name="loader" />}
              {busy ? "Closing" : "Close bridge"}
            </button>
          ) : (
            <button type="button" className="btn btn-primary" onClick={onOpen} disabled={busy}>
              {busy && <Icon name="loader" />}
              {busy ? "Opening" : bridge.phase === "stale" ? "Reopen bridge" : "Open bridge"}
            </button>
          )}
        </div>
      </div>

      <div className="chamber">
        <LockChamber phase={bridge.phase} />
        <div className="caption">
          <div className="caption-line">
            <span className="state-word" data-phase={bridge.phase}>
              {stateWords[bridge.phase]}
            </span>
            <span>
              {bridge.openedAt
                ? bridge.phase === "open"
                  ? `since ${stamp.format(new Date(bridge.openedAt))}`
                  : `opened ${stamp.format(new Date(bridge.openedAt))}`
                : "no socket on this profile"}
            </span>
          </div>
          {bridge.socketPath && (
            <div className="caption-path mono selectable">{bridge.socketPath}</div>
          )}
        </div>

        {problem && (
          <div className="chamber-note" data-tone="danger">
            <span>{problem}</span>
          </div>
        )}

        {bridge.phase === "stale" && !problem && (
          <div className="chamber-note" data-tone="warn">
            <span>
              The master stopped answering. The socket may be gone; reopen the bridge to restore
              access.
            </span>
          </div>
        )}
      </div>

      <div className="panels">
        <div className="panel">
          <div className="section-head">
            <h3>Agent access</h3>
            {isOpen && bridge.agentCommand && (
              <button
                type="button"
                className="btn btn-quiet"
                onClick={() => copy("agent", bridge.agentCommand!)}
              >
                <Icon name={copied === "agent" ? "check" : "copy"} size={14} />
                {copied === "agent" ? "Copied" : "Copy"}
              </button>
            )}
          </div>

          <p className="lede">
            Give this command to an agent. It rides the existing authenticated session, so it
            carries no key, no password and no passphrase.
          </p>

          <pre className={`code${bridge.agentCommand ? "" : " is-placeholder"}`}>
            {bridge.agentCommand ??
              "Open the bridge to generate the command. Until then there is no socket to hand over."}
          </pre>

          {copyError && <div className="alert" style={{ marginTop: 10 }}>{copyError}</div>}

          <p className="note">
            <strong>Closing is revocation.</strong> Close the bridge and the master process exits,
            its socket is deleted, and that command stops working for anyone holding it.
          </p>
        </div>

        <div className="panel">
          <div className="section-head">
            <h3>Details</h3>
          </div>

          <dl className="facts">
            <dt>Host</dt>
            <dd>{profile.host}</dd>
            <dt>Port</dt>
            <dd>{profile.port}</dd>
            <dt>User</dt>
            <dd>{profile.user}</dd>
            <dt>Auth</dt>
            <dd className="plain">{authLabel(profile, keyRecord)}</dd>
            {keyRecord && (
              <>
                <dt>Fingerprint</dt>
                <dd className="selectable">{keyRecord.fingerprint}</dd>
                <dt>Algorithm</dt>
                <dd>{keyRecord.algorithm}</dd>
              </>
            )}
            <dt>Last opened</dt>
            <dd className="plain">
              {profile.lastOpenedAt ? stamp.format(new Date(profile.lastOpenedAt)) : "Never"}
            </dd>
          </dl>

          <p className="note">
            <strong>The socket is the credential.</strong> While it exists, anything that can read
            that path on this machine can reach the server as <span className="mono">{profile.user}</span>.
          </p>
        </div>
      </div>
    </section>
  );
}

export function BridgeError({ message }: { message: unknown }) {
  return <div className="alert">{errorText(message)}</div>;
}

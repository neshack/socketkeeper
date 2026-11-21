import { useEffect, useState } from "react";
import type { AuthRef, KeySummary, Profile, ProfileInput } from "../lib/types";
import { Icon } from "./Icon";

interface ProfileDialogProps {
  profile: Profile | null;
  keys: KeySummary[];
  busy: boolean;
  error: string | null;
  onCancel: () => void;
  onSave: (input: ProfileInput) => void;
}

type AuthKind = AuthRef["kind"];

export function ProfileDialog({
  profile,
  keys,
  busy,
  error,
  onCancel,
  onSave,
}: ProfileDialogProps) {
  const [label, setLabel] = useState(profile?.label ?? "");
  const [host, setHost] = useState(profile?.host ?? "");
  const [port, setPort] = useState(String(profile?.port ?? 22));
  const [user, setUser] = useState(profile?.user ?? "");
  const [kind, setKind] = useState<AuthKind>(profile?.auth.kind ?? (keys.length ? "key" : "agent"));
  const [keyId, setKeyId] = useState(
    profile?.auth.kind === "key" ? profile.auth.keyId : (keys[0]?.id ?? ""),
  );
  const [password, setPassword] = useState("");
  const [clearPassword, setClearPassword] = useState(false);

  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (event.key === "Escape" && !busy) onCancel();
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onCancel]);

  const portNumber = Number(port);
  const portValid = Number.isInteger(portNumber) && portNumber > 0 && portNumber < 65536;
  const needsKey = kind === "key" && keys.length === 0;
  const keepsStoredPassword = Boolean(profile?.hasPassword) && !clearPassword;
  const needsPassword = kind === "password" && !password && !keepsStoredPassword;
  const canSave =
    host.trim().length > 0 &&
    user.trim().length > 0 &&
    portValid &&
    !needsKey &&
    !needsPassword &&
    !(kind === "key" && !keyId) &&
    !busy;

  function submit(event: React.FormEvent) {
    event.preventDefault();
    if (!canSave) return;
    const auth: AuthRef =
      kind === "key"
        ? { kind: "key", keyId }
        : kind === "password"
          ? { kind: "password" }
          : { kind: "agent" };
    onSave({
      id: profile?.id,
      label: label.trim(),
      host: host.trim(),
      port: portNumber,
      user: user.trim(),
      auth,
      // A blank field means "keep whatever the vault holds": the stored secret
      // never travels back to the UI, so there is nothing to prefill.
      password: password || null,
      clearPassword: kind === "agent" ? false : clearPassword,
    });
  }

  return (
    <div className="overlay" role="presentation" onMouseDown={onCancel}>
      <div
        className="dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="profile-dialog-title"
        onMouseDown={(e) => e.stopPropagation()}
      >
        <h2 id="profile-dialog-title">{profile ? "Edit profile" : "New profile"}</h2>
        <p className="sub">
          A profile is a server you already have access to. The vault keeps whatever it needs to
          open the bridge; the agent never gets a copy.
        </p>

        {error && (
          <div className="alert" role="alert">
            <span>{error}</span>
          </div>
        )}

        <form onSubmit={submit}>
          <div className="field">
            <label htmlFor="p-label">Label</label>
            <input
              id="p-label"
              className="input"
              value={label}
              onChange={(e) => setLabel(e.target.value)}
              placeholder="Roadmap staging"
            />
          </div>

          <div className="row">
            <div className="field" style={{ flex: 2 }}>
              <label htmlFor="p-host">Host or subdomain</label>
              <input
                id="p-host"
                className="input mono"
                value={host}
                onChange={(e) => setHost(e.target.value)}
                placeholder="roadmap2.example.edu.mx"
                autoCapitalize="none"
                spellCheck={false}
              />
            </div>
            <div className="field" style={{ flex: 1 }}>
              <label htmlFor="p-port">Port</label>
              <input
                id="p-port"
                className="input mono"
                value={port}
                onChange={(e) => setPort(e.target.value.replace(/[^0-9]/g, ""))}
                inputMode="numeric"
              />
            </div>
          </div>

          <div className="field">
            <label htmlFor="p-user">User</label>
            <input
              id="p-user"
              className="input mono"
              value={user}
              onChange={(e) => setUser(e.target.value)}
              placeholder="deploy"
              autoCapitalize="none"
              spellCheck={false}
            />
          </div>

          <div className="field">
            <label>Authentication</label>
            <div className="segmented">
              <button
                type="button"
                aria-pressed={kind === "key"}
                onClick={() => setKind("key")}
              >
                Key
              </button>
              <button
                type="button"
                aria-pressed={kind === "password"}
                onClick={() => setKind("password")}
              >
                Password
              </button>
              <button
                type="button"
                aria-pressed={kind === "agent"}
                onClick={() => setKind("agent")}
              >
                SSH agent
              </button>
            </div>
          </div>

          {kind === "key" && (
            <div className="field">
              <label htmlFor="p-key">Stored key</label>
              {keys.length === 0 ? (
                <span className="hint">
                  No keys in the vault yet. Import a .ppk or an OpenSSH key first.
                </span>
              ) : (
                <select
                  id="p-key"
                  className="input"
                  value={keyId}
                  onChange={(e) => setKeyId(e.target.value)}
                >
                  {keys.map((key) => (
                    <option key={key.id} value={key.id}>
                      {key.label} · {key.algorithm}
                    </option>
                  ))}
                </select>
              )}
            </div>
          )}

          {kind !== "agent" && (
            <div className="field">
              <label htmlFor="p-password">
                {kind === "password" ? "Password" : "Server password (optional)"}
              </label>
              <input
                id="p-password"
                className="input"
                type="password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                disabled={clearPassword}
                autoComplete="new-password"
                placeholder={
                  profile?.hasPassword && !clearPassword ? "Leave blank to keep the stored one" : ""
                }
              />
              <span className="hint">
                {kind === "password"
                  ? "Stored sealed in the vault and handed to ssh through a temporary helper that is deleted right after the handshake."
                  : "Used only if the server asks for a password after the key. Stored sealed in the vault, deleted from disk right after the handshake, and never handed to the agent."}
              </span>
              {profile?.hasPassword && (
                <span className="hint">
                  {clearPassword ? (
                    <>
                      The stored password will be removed when you save.{" "}
                      <button
                        type="button"
                        className="link"
                        onClick={() => setClearPassword(false)}
                      >
                        Keep it
                      </button>
                    </>
                  ) : (
                    <>
                      A password is stored.{" "}
                      <button
                        type="button"
                        className="link"
                        onClick={() => setClearPassword(true)}
                      >
                        Clear it
                      </button>
                    </>
                  )}
                </span>
              )}
            </div>
          )}

          <div className="dialog-foot">
            <button type="button" className="btn btn-secondary" onClick={onCancel} disabled={busy}>
              Cancel
            </button>
            <button type="submit" className="btn btn-primary" disabled={!canSave}>
              {busy && <Icon name="loader" />}
              {busy ? "Saving" : profile ? "Save changes" : "Add profile"}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}

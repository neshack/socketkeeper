import { useState } from "react";
import { Icon } from "./Icon";
import { LockChamber } from "./LockChamber";

interface LockScreenProps {
  absent: boolean;
  busy: boolean;
  error: string | null;
  vaultPath: string;
  onCreate: (password: string) => void;
  onUnlock: (password: string) => void;
}

export function LockScreen({
  absent,
  busy,
  error,
  vaultPath,
  onCreate,
  onUnlock,
}: LockScreenProps) {
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");

  const mismatch = absent && confirm.length > 0 && password !== confirm;
  const longEnough = absent ? password.length >= 8 : password.length > 0;
  const canSubmit = longEnough && !mismatch && !busy;

  function submit(event: React.FormEvent) {
    event.preventDefault();
    if (!canSubmit) return;
    if (absent) onCreate(password);
    else onUnlock(password);
  }

  return (
    <div className="lock-shell">
      <div className="drag-strip" data-tauri-drag-region />
      <div className="lock">
        <div className="lock-card">
          <div className="drawing">
            <LockChamber phase="closed" compact />
          </div>

          <h1>{absent ? "Create the vault" : "Unlock the vault"}</h1>
          <p className="sub">
            {absent
              ? "Profiles, keys and passphrases are sealed with a key derived from this password. It never leaves this machine, and losing it means losing the vault."
              : "Your master password opens the local vault. Nothing is sent anywhere."}
          </p>

          <form onSubmit={submit}>
            {error && (
              <div className="alert" role="alert">
                <span>{error}</span>
              </div>
            )}

            <div className="field">
              <label htmlFor="master">
                {absent ? "Master password" : "Password"}
              </label>
              <input
                id="master"
                className="input"
                type="password"
                autoFocus
                autoComplete={absent ? "new-password" : "current-password"}
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                placeholder={absent ? "At least 8 characters" : ""}
              />
            </div>

            {absent && (
              <div className="field">
                <label htmlFor="confirm">Repeat it</label>
                <input
                  id="confirm"
                  className="input"
                  type="password"
                  autoComplete="new-password"
                  value={confirm}
                  onChange={(e) => setConfirm(e.target.value)}
                />
                <span className="hint">
                  {mismatch ? "The two entries do not match." : "Both entries must match."}
                </span>
              </div>
            )}

            <button className="btn btn-primary btn-block" type="submit" disabled={!canSubmit}>
              {busy && <Icon name="loader" />}
              {busy ? "Working" : absent ? "Create vault" : "Unlock"}
            </button>
          </form>

          <div className="lock-meta">{vaultPath}</div>
        </div>
      </div>
    </div>
  );
}

import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { Icon } from "./Icon";

interface KeyDialogProps {
  busy: boolean;
  error: string | null;
  onCancel: () => void;
  onImport: (path: string, label: string, passphrase: string | null) => void;
}

function baseName(path: string): string {
  const clean = path.replace(/\\/g, "/");
  const file = clean.slice(clean.lastIndexOf("/") + 1);
  return file.replace(/\.(ppk|pem|key)$/i, "");
}

export function KeyDialog({ busy, error, onCancel, onImport }: KeyDialogProps) {
  const [path, setPath] = useState("");
  const [label, setLabel] = useState("");
  const [passphrase, setPassphrase] = useState("");

  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (event.key === "Escape" && !busy) onCancel();
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onCancel]);

  const canImport = path.length > 0 && label.trim().length > 0 && !busy;

  async function pick() {
    const picked = await open({
      multiple: false,
      directory: false,
      title: "Choose a private key",
    });
    if (typeof picked === "string") {
      setPath(picked);
      if (!label) setLabel(baseName(picked));
    }
  }

  function submit(event: React.FormEvent) {
    event.preventDefault();
    if (!canImport) return;
    onImport(path, label.trim(), passphrase.length ? passphrase : null);
  }

  return (
    <div className="overlay" role="presentation" onMouseDown={onCancel}>
      <div
        className="dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="key-dialog-title"
        onMouseDown={(e) => e.stopPropagation()}
      >
        <h2 id="key-dialog-title">Import a key</h2>
        <p className="sub">
          PuTTY <span className="mono">.ppk</span> files are converted to OpenSSH right here, in
          this process, with no external tool. The key lives sealed in the vault; while a bridge
          opens, it is written to a private temporary file for the handshake and deleted as soon as
          the session is up.
        </p>

        {error && (
          <div className="alert" role="alert">
            <span>{error}</span>
          </div>
        )}

        <form onSubmit={submit}>
          <div className="field">
            <label>Key file</label>
            {path ? (
              <div className="picked">
                <span className="selectable">{path}</span>
                <button type="button" className="btn btn-quiet" onClick={pick} disabled={busy}>
                  Change
                </button>
              </div>
            ) : (
              <button type="button" className="btn btn-secondary btn-block" onClick={pick} disabled={busy}>
                <Icon name="key" />
                Choose a .ppk, .pem or OpenSSH key
              </button>
            )}
          </div>

          <div className="field">
            <label htmlFor="k-label">Label</label>
            <input
              id="k-label"
              className="input"
              value={label}
              onChange={(e) => setLabel(e.target.value)}
              placeholder="Cedim deploy key"
            />
          </div>

          <div className="field">
            <label htmlFor="k-pass">Key passphrase</label>
            <input
              id="k-pass"
              className="input"
              type="password"
              value={passphrase}
              onChange={(e) => setPassphrase(e.target.value)}
              autoComplete="off"
              placeholder="Leave empty if the key has none"
            />
            <span className="hint">
              Used to unseal the key once. The key is re-sealed under your master password, not
              this one.
            </span>
          </div>

          <div className="dialog-foot">
            <button type="button" className="btn btn-secondary" onClick={onCancel} disabled={busy}>
              Cancel
            </button>
            <button type="submit" className="btn btn-primary" disabled={!canImport}>
              {busy && <Icon name="loader" />}
              {busy ? "Converting" : "Import key"}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}

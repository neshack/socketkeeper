import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { errorText } from "../lib/api";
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
  const [pickError, setPickError] = useState<string | null>(null);

  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (event.key === "Escape" && !busy) onCancel();
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onCancel]);

  const canImport = path.length > 0 && label.trim().length > 0 && !busy;

  async function pick() {
    setPickError(null);
    try {
      const picked = await open({
        multiple: false,
        directory: false,
        title: "Elegir una llave privada",
      });
      if (typeof picked === "string") {
        setPath(picked);
        if (!label) setLabel(baseName(picked));
      }
    } catch (err) {
      setPickError(errorText(err));
    }
  }

  function submit(event: React.FormEvent) {
    event.preventDefault();
    if (!canImport) return;
    onImport(path, label.trim(), passphrase.length ? passphrase : null);
  }

  const displayError = error ?? pickError;

  return (
    <div
      className="overlay"
      role="presentation"
      onMouseDown={(event) => {
        if (!busy && event.target === event.currentTarget) onCancel();
      }}
    >
      <div
        className="dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="key-dialog-title"
        onMouseDown={(e) => e.stopPropagation()}
      >
        <h2 id="key-dialog-title">Importar llave privada</h2>
        <p className="sub">
          Los archivos PuTTY <span className="mono">.ppk</span> se convierten a OpenSSH aquí mismo,
          sin binarios externos. La llave se guarda cifrada en tu bóveda y solo se materializa en un
          archivo privado durante el handshake.
        </p>

        {displayError && (
          <div className="alert" role="alert">
            <span>{displayError}</span>
          </div>
        )}

        <form onSubmit={submit}>
          <div className="field">
            <label>Archivo de llave</label>
            {path ? (
              <div className="picked">
                <span className="selectable">{path}</span>
                <button type="button" className="btn btn-quiet" onClick={pick} disabled={busy}>
                  Cambiar
                </button>
              </div>
            ) : (
              <button
                type="button"
                className="btn btn-secondary btn-block"
                onClick={pick}
                disabled={busy}
              >
                <Icon name="key" />
                Elegir archivo .ppk o OpenSSH
              </button>
            )}
          </div>

          <div className="field">
            <label htmlFor="k-label">Etiqueta</label>
            <input
              id="k-label"
              className="input"
              value={label}
              onChange={(e) => setLabel(e.target.value)}
              placeholder="Llave deploy producción"
            />
          </div>

          <div className="field">
            <label htmlFor="k-pass">Passphrase de la llave</label>
            <input
              id="k-pass"
              className="input"
              type="password"
              value={passphrase}
              onChange={(e) => setPassphrase(e.target.value)}
              autoComplete="off"
              placeholder="Déjalo vacío si la llave no tiene passphrase"
            />
            <span className="hint">
              Se usa una sola vez para descifrar la llave al importarla; después queda sellada bajo tu
              contraseña maestra.
            </span>
          </div>

          <div className="dialog-foot">
            <button type="button" className="btn btn-secondary" onClick={onCancel} disabled={busy}>
              Cancelar
            </button>
            <button type="submit" className="btn btn-primary" disabled={!canImport}>
              {busy && <Icon name="loader" />}
              {busy ? "Convirtiendo…" : "Importar llave"}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}

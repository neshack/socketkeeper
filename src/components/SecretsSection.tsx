import { useEffect, useRef, useState } from "react";
import { readBoolPref, saveBoolPref } from "../lib/prefs";
import type { SecretSummary } from "../lib/types";
import { CollapsiblePanel } from "./CollapsiblePanel";
import { Icon } from "./Icon";

/**
 * Superficie de secretos reutilizables: la sección del rail, el detalle y el
 * diálogo de alta. El valor de un secreto jamás se muestra después de guardarlo.
 */

const stampFull = new Intl.DateTimeFormat("es-MX", {
  dateStyle: "medium",
  timeStyle: "short",
});

/* ---------- rail ---------- */

interface SecretsSectionProps {
  secrets: SecretSummary[];
  selectedId: string | null;
  error: string | null;
  onSelect: (id: string) => void;
  onNew: () => void;
  onDelete: (secret: SecretSummary) => void;
}

export function SecretsSection({
  secrets,
  selectedId,
  error,
  onSelect,
  onNew,
  onDelete,
}: SecretsSectionProps) {
  const [open, setOpen] = useState(() => readBoolPref("sk.panel.railSecrets", true));

  return (
    <CollapsiblePanel
      title="Secretos"
      meta={String(secrets.length)}
      open={open}
      onToggle={() => {
        const next = !open;
        setOpen(next);
        saveBoolPref("sk.panel.railSecrets", next);
      }}
      actions={
        <button type="button" className="rail-action rail-action-warn" onClick={onNew}>
          Nuevo
        </button>
      }
    >
      <div className="rail-cards">
        {error && (
          <div className="alert rail-alert" role="alert">
            <span>{error}</span>
          </div>
        )}
        {secrets.length === 0 ? (
          <p className="rail-empty">
            No hay secretos guardados. Agrega uno para reutilizarlo al aprobar solicitudes.
          </p>
        ) : (
          secrets.map((secret) => (
            <div className="secret-row" key={secret.id} data-selected={secret.id === selectedId}>
              <button
                type="button"
                className="secret-row-main"
                aria-current={secret.id === selectedId}
                title={`${secret.label} · ${stampFull.format(new Date(secret.createdAt))}`}
                onClick={() => onSelect(secret.id)}
              >
                <span className="secret-row-icon" aria-hidden="true">
                  <Icon name="lock" size={13} />
                </span>
                <span className="name">{secret.label}</span>
              </button>
              <span className="secret-hidden-mark" title="Valor protegido en la bóveda" aria-hidden="true">
                <Icon name="eyeOff" size={13} />
              </span>
              <button
                type="button"
                className="row-delete-btn"
                aria-label={`Eliminar secreto ${secret.label}`}
                title="Eliminar secreto"
                onClick={() => onDelete(secret)}
              >
                <Icon name="close" size={12} />
              </button>
            </div>
          ))
        )}
      </div>
    </CollapsiblePanel>
  );
}

/* ---------- detalle ---------- */

interface SecretDetailProps {
  secret: SecretSummary;
  busy: boolean;
  error: string | null;
  onDelete: (secret: SecretSummary) => void;
}

export function SecretDetail({ secret, busy, error, onDelete }: SecretDetailProps) {
  return (
    <section className="bridge-detail">
      <div className="detail-head">
        <div className="detail-identity">
          <div className="detail-title-row">
            <h1>{secret.label}</h1>
          </div>
          <div className="detail-subline">
            <span className="addr">Guardado el {stampFull.format(new Date(secret.createdAt))}</span>
          </div>
        </div>
        <div className="detail-actions">
          <button
            type="button"
            className="btn btn-danger-solid"
            disabled={busy}
            onClick={() => onDelete(secret)}
          >
            {busy ? <Icon name="loader" size={14} /> : <Icon name="trash" size={14} />}
            {busy ? "Eliminando…" : "Eliminar secreto"}
          </button>
        </div>
      </div>

      {error && (
        <div className="alert" role="alert" style={{ marginTop: 18 }}>
          <span>{error}</span>
        </div>
      )}

      <div className="secret-detail-card">
        <dl className="facts">
          <dt>Etiqueta</dt>
          <dd className="plain">{secret.label}</dd>
          <dt>Creado</dt>
          <dd className="plain">{stampFull.format(new Date(secret.createdAt))}</dd>
          <dt>Valor</dt>
          <dd className="plain">Protegido en la bóveda (no se muestra)</dd>
        </dl>

        <p className="note">
          <strong>El secreto no se vuelve a mostrar.</strong> Solo puedes usarlo al aprobar una
          solicitud del agente en un puente abierto, o eliminarlo si ya no lo necesitas.
        </p>
      </div>
    </section>
  );
}

/* ---------- diálogo ---------- */

interface SecretDialogProps {
  busy: boolean;
  error: string | null;
  onCancel: () => void;
  onSave: (label: string, value: string) => void;
}

export function SecretDialog({ busy, error, onCancel, onSave }: SecretDialogProps) {
  const [label, setLabel] = useState("");
  const [value, setValue] = useState("");
  const [confirm, setConfirm] = useState("");
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    inputRef.current?.focus();
    function onKey(event: KeyboardEvent) {
      if (event.key === "Escape" && !busy) onCancel();
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onCancel]);

  const trimmedLabel = label.trim();
  const mismatch = confirm.length > 0 && value !== confirm;
  const canSave = trimmedLabel.length > 0 && value.length > 0 && value === confirm && !busy;

  function submit(event: React.FormEvent) {
    event.preventDefault();
    if (!canSave) return;
    onSave(trimmedLabel, value);
  }

  return (
    <div
      className="overlay"
      role="presentation"
      onMouseDown={(event) => {
        if (!busy && event.target === event.currentTarget) onCancel();
      }}
    >
      <form
        className="dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="secret-crud-dialog-title"
        onMouseDown={(e) => e.stopPropagation()}
        onSubmit={submit}
      >
        <div className="dialog-head">
          <div>
            <h2 id="secret-crud-dialog-title">Nuevo secreto reutilizable</h2>
            <p className="sub">
              Guarda una contraseña o token con nombre en la bóveda cifrada para inyectarlo solo
              cuando tú apruebes una solicitud del agente.
            </p>
          </div>
          <button
            type="button"
            className="icon-btn"
            aria-label="Cerrar"
            onClick={onCancel}
            disabled={busy}
          >
            <Icon name="close" size={14} />
          </button>
        </div>

        {error && (
          <div className="alert" role="alert">
            <span>{error}</span>
          </div>
        )}

        <div className="field">
          <label htmlFor="sec-label">Nombre del secreto</label>
          <input
            ref={inputRef}
            id="sec-label"
            className="input"
            value={label}
            onChange={(e) => setLabel(e.target.value)}
            placeholder="sudo producción"
            disabled={busy}
          />
          <span className="hint">
            La etiqueta identifica el secreto en la lista y en los diálogos de aprobación.
          </span>
        </div>

        <div className="field">
          <label htmlFor="sec-value">Valor del secreto</label>
          <input
            id="sec-value"
            className="input"
            type="password"
            autoComplete="new-password"
            value={value}
            onChange={(e) => setValue(e.target.value)}
            disabled={busy}
          />
        </div>

        <div className="field">
          <label htmlFor="sec-confirm">Repetir valor</label>
          <input
            id="sec-confirm"
            className="input"
            type="password"
            autoComplete="new-password"
            value={confirm}
            onChange={(e) => setConfirm(e.target.value)}
            disabled={busy}
          />
          <span className="hint">
            {mismatch
              ? "Los valores no coinciden."
              : "Una vez guardado, el valor no se volverá a mostrar."}
          </span>
        </div>

        <div className="dialog-foot">
          <button type="button" className="btn btn-secondary" onClick={onCancel} disabled={busy}>
            Cancelar
          </button>
          <button type="submit" className="btn btn-primary" disabled={!canSave}>
            {busy && <Icon name="loader" />}
            {busy ? "Guardando…" : "Guardar secreto"}
          </button>
        </div>
      </form>
    </div>
  );
}

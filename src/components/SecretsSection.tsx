import { useEffect, useRef, useState } from "react";
import type { SecretSummary } from "../lib/types";
import { CollapsiblePanel } from "./CollapsiblePanel";
import { Icon } from "./Icon";

/**
 * Superficie de secretos reutilizables: la sección del rail, el detalle y el
 * diálogo de alta. El valor de un secreto jamás se muestra después de guardarlo.
 */

const stamp = new Intl.DateTimeFormat("es-MX", { dateStyle: "medium" });
const stampFull = new Intl.DateTimeFormat("es-MX", {
  dateStyle: "medium",
  timeStyle: "short",
});

function readBoolPref(key: string, fallback: boolean): boolean {
  try {
    const raw = localStorage.getItem(key);
    return raw === null ? fallback : raw === "true";
  } catch {
    return fallback;
  }
}

function saveBoolPref(key: string, value: boolean) {
  try {
    localStorage.setItem(key, String(value));
  } catch {
    // ignorar si storage no está disponible
  }
}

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
        <button type="button" className="btn btn-quiet" onClick={onNew}>
          <Icon name="plus" size={13} />
          Nuevo secreto
        </button>
      }
    >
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
          <div className="secret-row" key={secret.id}>
            <button
              type="button"
              className="secret-row-main"
              aria-current={secret.id === selectedId}
              title={`${secret.label} · ${stampFull.format(new Date(secret.createdAt))}`}
              onClick={() => onSelect(secret.id)}
            >
              <span className="name">{secret.label}</span>
              <span className="date">{stamp.format(new Date(secret.createdAt))}</span>
            </button>
            <button
              type="button"
              className="btn btn-quiet"
              aria-label={`Eliminar secreto ${secret.label}`}
              title="Eliminar secreto"
              onClick={() => onDelete(secret)}
            >
              <Icon name="close" size={13} />
            </button>
          </div>
        ))
      )}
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
    <section>
      <div className="detail-head">
        <div>
          <h1>{secret.label}</h1>
          <div className="detail-subline">
            <span className="addr">Guardado el {stampFull.format(new Date(secret.createdAt))}</span>
          </div>
        </div>
        <div className="detail-actions">
          <button
            type="button"
            className="btn btn-secondary"
            data-tone="danger"
            disabled={busy}
            onClick={() => onDelete(secret)}
          >
            {busy ? <Icon name="loader" /> : <Icon name="trash" size={14} />}
            {busy ? "Eliminando…" : "Eliminar secreto"}
          </button>
        </div>
      </div>

      {error && (
        <div className="alert" role="alert">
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
          <dd className="plain">Sellado en la bóveda</dd>
        </dl>
        <p className="note">
          <strong>El valor nunca vuelve a mostrarse.</strong> Se escribe directamente en el canal
          SSH cuando lo apruebas desde el diálogo de solicitud; ni el agente ni esta pantalla lo
          reciben.
        </p>
      </div>
    </section>
  );
}

/* ---------- alta ---------- */

interface SecretDialogProps {
  busy: boolean;
  error: string | null;
  onCancel: () => void;
  onSave: (label: string, value: string) => void;
}

export function SecretDialog({ busy, error, onCancel, onSave }: SecretDialogProps) {
  const [label, setLabel] = useState("");
  const [value, setValue] = useState("");
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const labelRef = useRef<HTMLInputElement | null>(null);

  // Devuelve el foco a donde estaba cuando el diálogo se va.
  useEffect(() => {
    const previous = document.activeElement;
    labelRef.current?.focus();
    return () => {
      if (previous instanceof HTMLElement) previous.focus();
    };
  }, []);

  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (event.key === "Escape" && !busy) onCancel();
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onCancel]);

  // El backend también rechaza un valor en blanco; aquí solo se evita el envío.
  const canSave = label.trim().length > 0 && value.trim().length > 0 && !busy;

  function submit(event: React.FormEvent) {
    event.preventDefault();
    if (!canSave) return;
    onSave(label.trim(), value);
  }

  // Trampa de foco: Tab y Shift+Tab se quedan dentro del modal.
  function trapFocus(event: React.KeyboardEvent<HTMLDivElement>) {
    if (event.key !== "Tab") return;
    const root = dialogRef.current;
    if (!root) return;
    const focusable = Array.from(
      root.querySelectorAll<HTMLElement>(
        'button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [href], [tabindex]:not([tabindex="-1"])',
      ),
    );
    if (focusable.length === 0) {
      event.preventDefault();
      return;
    }
    const first = focusable[0];
    const last = focusable[focusable.length - 1];
    const active = document.activeElement;
    if (event.shiftKey && (active === root || active === first)) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && active === last) {
      event.preventDefault();
      first.focus();
    }
  }

  return (
    <div className="overlay" role="presentation" onMouseDown={onCancel}>
      <div
        className="dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="secret-new-title"
        aria-describedby="secret-new-sub"
        tabIndex={-1}
        ref={dialogRef}
        onMouseDown={(event) => event.stopPropagation()}
        onKeyDown={trapFocus}
      >
        <h2 id="secret-new-title">Nuevo secreto</h2>
        <p className="sub" id="secret-new-sub">
          Se guarda cifrado en la bóveda y se reutiliza desde el diálogo de aprobación. Después de
          guardarlo, el valor no se vuelve a mostrar.
        </p>

        {error && (
          <div className="alert" role="alert">
            <span>{error}</span>
          </div>
        )}

        <form onSubmit={submit}>
          <div className="field">
            <label htmlFor="s-label">Etiqueta</label>
            <input
              id="s-label"
              ref={labelRef}
              className="input"
              value={label}
              onChange={(event) => setLabel(event.target.value)}
              placeholder="sudo producción"
            />
          </div>

          <div className="field">
            <label htmlFor="s-value">Valor del secreto</label>
            <input
              id="s-value"
              className="input"
              type="password"
              value={value}
              onChange={(event) => setValue(event.target.value)}
              autoComplete="new-password"
              autoCapitalize="none"
              spellCheck={false}
              placeholder="Escríbelo aquí: no se muestra ni se guarda en claro"
            />
            <span className="hint">
              Solo se escribe en el canal SSH al aprobarlo; el agente nunca lo ve.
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
    </div>
  );
}

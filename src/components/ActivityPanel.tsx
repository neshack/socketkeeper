import { useCallback, useEffect, useState } from "react";
import { api, errorText } from "../lib/api";
import type { CommandLogEntry, CommandLogKind } from "../lib/types";
import { Icon } from "./Icon";

const KIND_LABELS: Record<CommandLogKind, string> = {
  exec: "Comando",
  shell: "Shell",
  "secret-approved": "Secreto aprobado",
  "secret-denied": "Secreto denegado",
};

const timeFormat = new Intl.DateTimeFormat("es", {
  day: "2-digit",
  month: "short",
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
});

function formatDuration(durationMs: number): string {
  if (durationMs < 1000) return `${durationMs} ms`;
  return `${(durationMs / 1000).toFixed(1)} s`;
}

interface ActivityPanelProps {
  open: boolean;
  onClose: () => void;
}

export function ActivityPanel({ open, onClose }: ActivityPanelProps) {
  const [entries, setEntries] = useState<CommandLogEntry[]>([]);
  // The parent mounts this panel only while it is open, so the first load
  // starts busy and only promise callbacks update state after that.
  const [busy, setBusy] = useState(true);
  const [clearBusy, setClearBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [loaded, setLoaded] = useState(false);

  const fetchEntries = useCallback(() => {
    return api
      .listCommandLog()
      .then((next) => {
        setEntries(next);
        setLoaded(true);
        setError(null);
      })
      .catch((cause: unknown) => {
        setEntries([]);
        setError(errorText(cause));
      })
      .finally(() => setBusy(false));
  }, []);

  useEffect(() => {
    void fetchEntries();
  }, [fetchEntries]);

  const refresh = useCallback(() => {
    setBusy(true);
    setError(null);
    void fetchEntries();
  }, [fetchEntries]);

  useEffect(() => {
    if (!open) return;
    function onKey(event: KeyboardEvent) {
      if (event.key === "Escape") onClose();
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, onClose]);

  async function handleClear() {
    if (!window.confirm("¿Limpiar el registro de actividad? Esta acción no se puede deshacer.")) {
      return;
    }
    setClearBusy(true);
    setError(null);
    try {
      await api.clearCommandLog();
      setEntries([]);
      setLoaded(true);
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setClearBusy(false);
    }
  }

  if (!open) return null;

  return (
    <>
      <div className="activity-scrim" onClick={onClose} aria-hidden="true" />
      <aside className="activity-panel" role="dialog" aria-label="Actividad">
        <div className="activity-head">
          <h2>Actividad</h2>
          <button
            type="button"
            className="icon-btn"
            aria-label="Cerrar actividad"
            title="Cerrar"
            onClick={onClose}
          >
            <Icon name="close" size={14} />
          </button>
        </div>

        <div className="activity-actions">
          <button
            type="button"
            className="btn btn-secondary"
            disabled={busy}
            onClick={refresh}
          >
            <Icon name={busy ? "loader" : "refresh"} size={13} />
            Actualizar
          </button>
          <button
            type="button"
            className="btn btn-quiet"
            data-tone="danger"
            disabled={clearBusy || entries.length === 0}
            onClick={() => void handleClear()}
          >
            <Icon name="trash" size={13} />
            Limpiar
          </button>
        </div>

        {error ? (
          <div className="activity-body">
            <div className="alert" role="alert">
              {error}
            </div>
          </div>
        ) : busy && !loaded ? (
          <p className="activity-empty">Cargando actividad…</p>
        ) : entries.length === 0 ? (
          <p className="activity-empty">
            Todavía no hay actividad registrada. Los comandos ejecutados sobre puentes abiertos
            aparecerán aquí.
          </p>
        ) : (
          <ul className="activity-list">
            {entries.map((entry, index) => (
              <li className="activity-row" key={`${entry.ts}-${entry.profileId}-${index}`}>
                <div className="activity-row-head">
                  <span className="activity-time">{timeFormat.format(entry.ts)}</span>
                  <span className="activity-badge" data-kind={entry.kind}>
                    {KIND_LABELS[entry.kind] ?? entry.kind}
                  </span>
                  {entry.exitCode !== null && (
                    <span
                      className="activity-exit"
                      data-bad={entry.exitCode !== 0}
                      title="Código de salida"
                    >
                      salida {entry.exitCode}
                    </span>
                  )}
                </div>
                <div className="activity-row-meta">
                  <span className="activity-label">{entry.label}</span>
                  {entry.durationMs !== null && (
                    <span className="activity-duration">{formatDuration(entry.durationMs)}</span>
                  )}
                </div>
                {entry.command !== null && (
                  <p className="activity-command mono" title={entry.command}>
                    {entry.command}
                  </p>
                )}
              </li>
            ))}
          </ul>
        )}
      </aside>
    </>
  );
}

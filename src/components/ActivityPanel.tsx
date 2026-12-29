import { useCallback, useEffect, useRef, useState } from "react";
import { api, errorText } from "../lib/api";
import type { CommandLogEntry, CommandLogKind } from "../lib/types";
import { Icon, type IconName } from "./Icon";

const KIND_LABELS: Record<CommandLogKind, string> = {
  exec: "Comando",
  shell: "Shell",
  "secret-approved": "Secreto aprobado",
  "secret-denied": "Secreto denegado",
};

const KIND_ICONS: Record<CommandLogKind, IconName> = {
  exec: "terminal",
  shell: "hub",
  "secret-approved": "shield",
  "secret-denied": "warning",
};

function formatDuration(durationMs: number): string {
  if (durationMs < 1000) return `${durationMs} ms`;
  return `${(durationMs / 1000).toFixed(1)} s`;
}

function formatRelative(ts: number): string {
  const diffSec = Math.max(0, Math.floor((Date.now() - ts) / 1000));
  if (diffSec < 60) return "ahora";
  const mins = Math.floor(diffSec / 60);
  if (mins < 60) return `hace ${mins}m`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `hace ${hours}h`;
  return `${Math.floor(hours / 24)}d`;
}

interface ActivityPanelProps {
  open: boolean;
  onClose: () => void;
}

export function ActivityPanel({ open, onClose }: ActivityPanelProps) {
  const [entries, setEntries] = useState<CommandLogEntry[]>([]);
  const [busy, setBusy] = useState(true);
  const [clearBusy, setClearBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [loaded, setLoaded] = useState(false);
  const seqRef = useRef(0);

  const fetchEntries = useCallback(() => {
    const seq = ++seqRef.current;
    return api
      .listCommandLog()
      .then((next) => {
        if (seq !== seqRef.current) return;
        setEntries(next);
        setLoaded(true);
        setError(null);
      })
      .catch((cause: unknown) => {
        if (seq !== seqRef.current) return;
        setEntries([]);
        setError(errorText(cause));
      })
      .finally(() => {
        if (seq === seqRef.current) setBusy(false);
      });
  }, []);

  useEffect(() => {
    if (!open) return;
    void fetchEntries();
    const timer = window.setInterval(() => {
      if (!document.hidden) void fetchEntries();
    }, 3000);
    return () => window.clearInterval(timer);
  }, [open, fetchEntries]);

  useEffect(() => {
    if (!open) return;
    function onKey(event: KeyboardEvent) {
      if (event.key === "Escape" && !document.querySelector(".overlay")) {
        onClose();
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, onClose]);

  const refresh = useCallback(() => {
    setBusy(true);
    setError(null);
    void fetchEntries();
  }, [fetchEntries]);

  async function handleClear() {
    if (!window.confirm("¿Limpiar el registro de actividad? Esta acción no se puede deshacer.")) {
      return;
    }
    const seq = ++seqRef.current;
    setClearBusy(true);
    setError(null);
    try {
      await api.clearCommandLog();
      if (seq === seqRef.current) {
        setEntries([]);
        setLoaded(true);
      }
    } catch (cause) {
      if (seq === seqRef.current) setError(errorText(cause));
    } finally {
      if (seq === seqRef.current) setClearBusy(false);
    }
  }

  if (!open) return null;

  return (
    <>
      <div className="activity-scrim" onClick={onClose} aria-hidden="true" />
      <aside className="activity-dock" aria-label="Actividad en vivo">
        <div className="activity-head">
          <div className="activity-head-title">
            <span className="activity-head-icon" aria-hidden="true">
              <Icon name="activity" size={15} />
            </span>
            <h2>Actividad</h2>
          </div>
          <div className="activity-head-tools">
            <span className="activity-live-tag mono">En vivo</span>
            <button
              type="button"
              className="icon-btn icon-btn-compact"
              aria-label="Actualizar actividad"
              title="Actualizar"
              disabled={busy}
              onClick={refresh}
            >
              <Icon name={busy ? "loader" : "refresh"} size={13} />
            </button>
            <button
              type="button"
              className="icon-btn icon-btn-compact"
              aria-label="Limpiar registro de actividad"
              title="Limpiar registro"
              disabled={clearBusy || entries.length === 0}
              onClick={() => void handleClear()}
            >
              <Icon name="trash" size={13} />
            </button>
            <button
              type="button"
              className="icon-btn icon-btn-compact"
              aria-label="Ocultar panel de actividad"
              title="Ocultar actividad"
              onClick={onClose}
            >
              <Icon name="close" size={13} />
            </button>
          </div>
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
            {entries.map((entry, index) => {
              const badExit = entry.exitCode !== null && entry.exitCode !== 0;
              return (
                <li
                  className="activity-card"
                  key={`${entry.ts}-${entry.profileId}-${index}`}
                  data-kind={entry.kind}
                  data-bad={badExit}
                >
                  <div className="activity-card-head">
                    <span className="activity-kind" data-kind={entry.kind} data-bad={badExit}>
                      <Icon name={KIND_ICONS[entry.kind] ?? "activity"} size={13} />
                      <span>
                        {KIND_LABELS[entry.kind] ?? entry.kind}
                        {entry.exitCode !== null ? ` · salida ${entry.exitCode}` : ""}
                      </span>
                    </span>
                    <span className="activity-meta-time mono">
                      {entry.durationMs !== null
                        ? formatDuration(entry.durationMs)
                        : formatRelative(entry.ts)}
                    </span>
                  </div>
                  {entry.command !== null ? (
                    <code className="activity-command mono" title={entry.command}>
                      {entry.command}
                    </code>
                  ) : (
                    <span className="activity-label">{entry.label}</span>
                  )}
                </li>
              );
            })}
          </ul>
        )}

        <div
          className="activity-foot"
          title="Solo metadatos de sesión y códigos de salida; nunca se guardan contraseñas ni llaves."
        >
          <span className="activity-foot-icon" aria-hidden="true">
            <Icon name="shield" size={14} />
          </span>
          <p>Registro sin secretos.</p>
        </div>
      </aside>
    </>
  );
}

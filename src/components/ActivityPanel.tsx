import { useCallback, useEffect, useRef, useState } from "react";
import { save } from "@tauri-apps/plugin-dialog";
import { api, errorText, isMockTransport } from "../lib/api";
import type { CommandLogEntry, CommandLogKind, Profile } from "../lib/types";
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

const ALL_SCOPE = "__all__";

function pad2(value: number): string {
  return String(value).padStart(2, "0");
}

function formatDateTime(ts: number): string {
  const date = new Date(ts);
  return `${pad2(date.getDate())}/${pad2(date.getMonth() + 1)}/${date.getFullYear()} ${pad2(date.getHours())}:${pad2(date.getMinutes())}:${pad2(date.getSeconds())}`;
}

function formatFileStamp(date: Date): string {
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())}_${pad2(date.getHours())}${pad2(date.getMinutes())}`;
}

function slugify(value: string): string {
  const slug = value
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 48);
  return slug || "perfil";
}

function formatDuration(durationMs: number): string {
  if (durationMs < 1000) return `${durationMs} ms`;
  return `${(durationMs / 1000).toFixed(1)} s`;
}

function describeEntry(entry: CommandLogEntry): string | null {
  if (entry.command !== null) return null;
  switch (entry.kind) {
    case "shell":
      return "Sesión interactiva (shell)";
    case "secret-approved":
      return "Solicitud aprobada por el operador";
    case "secret-denied":
      return "Solicitud denegada por el operador";
    default:
      return null;
  }
}

interface ActivityPanelProps {
  open: boolean;
  onClose: () => void;
  profiles: Profile[];
  selectedProfileId: string | null;
}

export function ActivityPanel({
  open,
  onClose,
  profiles,
  selectedProfileId,
}: ActivityPanelProps) {
  const [scope, setScope] = useState<string>(() => selectedProfileId ?? ALL_SCOPE);
  const [entries, setEntries] = useState<CommandLogEntry[]>([]);
  const [loadedScope, setLoadedScope] = useState<string | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [clearBusy, setClearBusy] = useState(false);
  const [exportBusy, setExportBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const seqRef = useRef(0);

  const activeScope =
    scope === ALL_SCOPE || profiles.some((profile) => profile.id === scope)
      ? scope
      : ALL_SCOPE;
  const scopeProfile = profiles.find((profile) => profile.id === activeScope) ?? null;
  const profileId = activeScope === ALL_SCOPE ? null : activeScope;
  const scopeKey = profileId ?? ALL_SCOPE;
  const loaded = loadedScope === scopeKey;

  const fetchEntries = useCallback(() => {
    const seq = ++seqRef.current;
    const key = profileId ?? ALL_SCOPE;
    return api
      .listCommandLog(profileId)
      .then((next) => {
        if (seq !== seqRef.current) return;
        setEntries(next);
        setLoadedScope(key);
        setError(null);
      })
      .catch((cause: unknown) => {
        if (seq !== seqRef.current) return;
        setEntries([]);
        setLoadedScope(null);
        setError(errorText(cause));
      });
  }, [profileId]);

  useEffect(() => {
    if (!open) return;
    void fetchEntries();
    const timer = window.setInterval(() => {
      if (!document.hidden) void fetchEntries();
    }, 3000);
    return () => {
      window.clearInterval(timer);
      seqRef.current += 1;
    };
  }, [open, fetchEntries]);

  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => setNotice(null), 4000);
    return () => window.clearTimeout(timer);
  }, [notice]);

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
    setRefreshing(true);
    setError(null);
    void fetchEntries().finally(() => setRefreshing(false));
  }, [fetchEntries]);

  async function handleClear() {
    const scopeLabel = scopeProfile ? `«${scopeProfile.label}»` : "todos los perfiles";
    if (
      !window.confirm(
        `¿Limpiar la actividad de ${scopeLabel}? Esta acción no se puede deshacer.`,
      )
    ) {
      return;
    }
    const seq = ++seqRef.current;
    setClearBusy(true);
    setError(null);
    setNotice(null);
    try {
      await api.clearCommandLog(profileId);
      if (seq === seqRef.current) {
        setEntries([]);
        setLoadedScope(scopeKey);
      }
    } catch (cause) {
      if (seq === seqRef.current) setError(errorText(cause));
    } finally {
      setClearBusy(false);
    }
  }

  async function handleExport() {
    if (exportBusy || entries.length === 0) return;
    setExportBusy(true);
    setError(null);
    setNotice(null);
    const stamp = formatFileStamp(new Date());
    const filename = `socketkeeper-actividad-${slugify(scopeProfile?.label ?? "todos")}-${stamp}.md`;
    try {
      if (isMockTransport) {
        await api.exportCommandReport(profileId, filename);
      } else {
        const picked = await save({
          title: "Guardar reporte de actividad",
          defaultPath: filename,
          filters: [{ name: "Reporte Markdown", extensions: ["md"] }],
        });
        if (picked === null) return;
        await api.exportCommandReport(profileId, picked);
      }
      setNotice("Reporte exportado.");
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setExportBusy(false);
    }
  }

  if (!open) return null;

  return (
    <>
      <div className="activity-scrim" onClick={onClose} aria-hidden="true" />
      <aside className="activity-dock" aria-label="Actividad por perfil">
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
              disabled={refreshing}
              onClick={refresh}
            >
              <Icon name={refreshing ? "loader" : "refresh"} size={13} />
            </button>
            <button
              type="button"
              className="icon-btn icon-btn-compact"
              aria-label="Exportar reporte de actividad"
              title="Exportar reporte (.md)"
              disabled={exportBusy || !loaded || entries.length === 0}
              onClick={() => void handleExport()}
            >
              <Icon name={exportBusy ? "loader" : "download"} size={13} />
            </button>
            <button
              type="button"
              className="icon-btn icon-btn-compact"
              aria-label="Limpiar registro de actividad"
              title="Limpiar registro"
              disabled={clearBusy || !loaded || entries.length === 0}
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

        <div className="activity-scope">
          <label className="activity-scope-label" htmlFor="activity-scope-select">
            Perfil
          </label>
          <select
            id="activity-scope-select"
            className="activity-scope-select mono"
            aria-label="Filtrar actividad por perfil"
            value={activeScope}
            onChange={(event) => {
              setScope(event.target.value);
              setError(null);
              setNotice(null);
            }}
          >
            <option value={ALL_SCOPE}>Todos los perfiles</option>
            {profiles.map((profile) => (
              <option key={profile.id} value={profile.id}>
                {profile.label}
              </option>
            ))}
          </select>
        </div>

        {notice ? (
          <p className="activity-notice" role="status">
            {notice}
          </p>
        ) : null}

        {error ? (
          <div className="activity-body">
            <div className="alert" role="alert">
              {error}
            </div>
          </div>
        ) : !loaded ? (
          <p className="activity-empty">Cargando actividad…</p>
        ) : entries.length === 0 ? (
          <p className="activity-empty">
            {scopeProfile
              ? `Todavía no hay actividad registrada para «${scopeProfile.label}». Los comandos ejecutados sobre su puente aparecerán aquí.`
              : "Todavía no hay actividad registrada. Los comandos ejecutados sobre puentes abiertos aparecerán aquí."}
          </p>
        ) : (
          <ul className="activity-list">
            {entries.map((entry, index) => {
              const badExit = entry.exitCode !== null && entry.exitCode !== 0;
              const detail = describeEntry(entry);
              return (
                <li
                  className="activity-card"
                  key={`${entry.ts}-${entry.profileId}-${index}`}
                  data-kind={entry.kind}
                  data-bad={badExit}
                >
                  <div className="activity-kind" data-kind={entry.kind} data-bad={badExit}>
                    <Icon name={KIND_ICONS[entry.kind] ?? "activity"} size={13} />
                    <span>
                      {KIND_LABELS[entry.kind] ?? entry.kind}
                      {entry.exitCode !== null ? ` · salida ${entry.exitCode}` : ""}
                      {entry.durationMs !== null
                        ? ` · ${formatDuration(entry.durationMs)}`
                        : ""}
                    </span>
                  </div>
                  <div className="activity-meta-row">
                    <span className="activity-profile" title={entry.label}>
                      {entry.label}
                    </span>
                    <span className="activity-meta-time mono">{formatDateTime(entry.ts)}</span>
                  </div>
                  {entry.command !== null ? (
                    <code className="activity-command mono" title={entry.command}>
                      {entry.command}
                    </code>
                  ) : detail ? (
                    <span className="activity-label">{detail}</span>
                  ) : null}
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

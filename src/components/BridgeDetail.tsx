import { useEffect, useRef, useState } from "react";
import { copyText, errorText } from "../lib/api";
import { isWindows } from "../lib/platform";
import { readBoolPref, saveBoolPref } from "../lib/prefs";
import type { BridgeSnapshot, KeySummary, McpInfo, Profile } from "../lib/types";
import { CollapsiblePanel } from "./CollapsiblePanel";
import { Icon } from "./Icon";
import { LockChamber } from "./LockChamber";

interface BridgeDetailProps {
  profile: Profile;
  keyRecord: KeySummary | null;
  bridge: BridgeSnapshot;
  mcpInfo: McpInfo | null;
  busy: boolean;
  error: string | null;
  onOpen: () => void;
  onClose: () => void;
  onEdit: () => void;
  onDelete: () => void;
}

const stamp = new Intl.DateTimeFormat("es-MX", {
  dateStyle: "medium",
  timeStyle: "short",
});

const stateWords: Record<BridgeSnapshot["phase"], string> = {
  closed: "Cerrado",
  opening: "Abriendo",
  open: "Abierto",
  stale: "Perdido",
  failed: "Error",
};

function formatDuration(openedAt: number, nowMs: number): string {
  const totalSecs = Math.max(0, Math.floor((nowMs - openedAt) / 1000));
  const hours = Math.floor(totalSecs / 3600);
  const mins = Math.floor((totalSecs % 3600) / 60);
  const secs = totalSecs % 60;
  if (hours > 0) {
    return `${hours}h ${String(mins).padStart(2, "0")}m`;
  }
  if (mins > 0) {
    return `${mins}m ${String(secs).padStart(2, "0")}s`;
  }
  return `${secs}s`;
}

function authLabel(profile: Profile, record: KeySummary | null): string {
  switch (profile.auth.kind) {
    case "key": {
      const base = record ? `Llave · ${record.label}` : "Llave · falta en la bóveda";
      return profile.hasPassword ? `${base} · contraseña de respaldo` : base;
    }
    case "password":
      return "Contraseña · guardada en la bóveda";
    case "agent":
      return "Agente SSH del sistema";
  }
}

export function BridgeDetail({
  profile,
  keyRecord,
  bridge,
  mcpInfo,
  busy,
  error,
  onOpen,
  onClose,
  onEdit,
  onDelete,
}: BridgeDetailProps) {
  const [copied, setCopied] = useState<string | null>(null);
  const [copyError, setCopyError] = useState<string | null>(null);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const copyTimerRef = useRef<number | null>(null);

  const [agentOpen, setAgentOpen] = useState(() => readBoolPref("sk.panel.agent", true));
  const [detailsOpen, setDetailsOpen] = useState(() => readBoolPref("sk.panel.details", false));
  const [mcpOpen, setMcpOpen] = useState(() => readBoolPref("sk.panel.mcp", false));
  const [dangerOpen, setDangerOpen] = useState(() => readBoolPref("sk.panel.danger", false));

  const isOpen = bridge.phase === "open";
  const transportLabel = isWindows ? "russh · Named pipe" : "ControlMaster · Socket Unix";

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  useEffect(() => {
    if (!isOpen || !bridge.openedAt) return;
    const immediate = window.setTimeout(() => setNowMs(Date.now()), 0);
    const id = window.setInterval(() => setNowMs(Date.now()), 1000);
    return () => {
      window.clearTimeout(immediate);
      window.clearInterval(id);
    };
  }, [isOpen, bridge.openedAt]);

  async function copy(label: string, value: string) {
    const ok = await copyText(value);
    if (ok) {
      setCopied(label);
      setCopyError(null);
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
      copyTimerRef.current = window.setTimeout(() => {
        setCopied((current) => (current === label ? null : current));
        copyTimerRef.current = null;
      }, 1800);
    } else {
      setCopyError("No se pudo acceder al portapapeles. Selecciona el texto y cópialo manualmente.");
    }
  }

  const problem = error ?? (bridge.phase === "failed" && bridge.detail ? errorText(bridge.detail) : null);

  const mcpSnippet = mcpInfo
    ? JSON.stringify(
        {
          mcpServers: {
            socketkeeper: {
              command: mcpInfo.binaryPath,
              env: {
                SOCKETKEEPER_REGISTRY: mcpInfo.registryPath,
              },
            },
          },
        },
        null,
        2,
      )
    : null;

  return (
    <section className="bridge-detail">
      <div className="detail-head">
        <div className="detail-identity">
          <div className="detail-title-row">
            <h1>{profile.label}</h1>
            {isOpen && bridge.openedAt && (
              <span className="uptime-pill" role="status">
                <span className="uptime-dot" aria-hidden="true" />
                Activo · {formatDuration(bridge.openedAt, nowMs)}
              </span>
            )}
          </div>
          <div className="detail-subline">
            <span className="addr selectable">
              {profile.user}@{profile.host}:{profile.port}
            </span>
          </div>
        </div>

        <div className="detail-actions">
          <button type="button" className="btn btn-secondary" onClick={onEdit}>
            <Icon name="edit" size={14} />
            Editar
          </button>
          {isOpen ? (
            <button
              type="button"
              className="btn btn-danger-solid"
              onClick={onClose}
              disabled={busy}
            >
              {busy ? <Icon name="loader" size={14} /> : <Icon name="power" size={14} />}
              {busy ? "Revocando…" : "Revocar puente"}
            </button>
          ) : (
            <button type="button" className="btn btn-primary" onClick={onOpen} disabled={busy}>
              {busy ? <Icon name="loader" size={14} /> : <Icon name="bolt" size={14} />}
              {busy
                ? "Conectando…"
                : bridge.phase === "stale"
                  ? "Reabrir puente"
                  : "Abrir puente"}
            </button>
          )}
        </div>
      </div>

      <div className="chamber" data-phase={bridge.phase}>
        <div className="chamber-head">
          <div className="chamber-head-meta">
            <span className="chamber-eyebrow">Cámara de esclusa cifrada</span>
            <span className="chamber-transport mono">{transportLabel}</span>
          </div>
          <span className="phase-pill" data-phase={bridge.phase} role="status">
            <span className="phase-pill-dot" aria-hidden="true" />
            {stateWords[bridge.phase]}
          </span>
        </div>

        <div className="chamber-stage">
          <LockChamber phase={bridge.phase} host={profile.host} port={profile.port} />
        </div>

        <div className="chamber-socket-bar">
          <div className="chamber-socket-info">
            <span className="socket-label">{isWindows ? "PIPE" : "SOCKET"}</span>
            {bridge.socketPath ? (
              <code className="socket-path mono selectable" title={bridge.socketPath}>
                {bridge.socketPath}
              </code>
            ) : (
              <span className="socket-placeholder">
                {bridge.openedAt
                  ? `Última apertura ${stamp.format(new Date(bridge.openedAt))} · sin socket activo`
                  : "Sin socket activo en este perfil"}
              </span>
            )}
          </div>
          {bridge.socketPath && (
            <button
              type="button"
              className="btn btn-telemetry"
              onClick={() => copy("socket", bridge.socketPath!)}
            >
              <Icon name={copied === "socket" ? "check" : "copy"} size={14} />
              {copied === "socket" ? "Ruta copiada" : "Copiar socket"}
            </button>
          )}
        </div>

        {problem && (
          <div className="chamber-note" data-tone="danger" role="alert">
            <span>{problem}</span>
          </div>
        )}

        {bridge.phase === "stale" && !problem && (
          <div className="chamber-note" data-tone="warn" role="status">
            <span>
              El proceso maestro dejó de responder. Es posible que el socket haya desaparecido;
              reabre el puente para restaurar el acceso.
            </span>
          </div>
        )}
      </div>

      {copyError && (
        <div className="alert" role="alert">
          <span>{copyError}</span>
        </div>
      )}

      <div className="panels-stack">
        <CollapsiblePanel
          className="panel panel-glass"
          title="Acceso para agentes"
          icon={<Icon name="bot" size={16} />}
          open={agentOpen}
          onToggle={() => {
            const next = !agentOpen;
            setAgentOpen(next);
            saveBoolPref("sk.panel.agent", next);
          }}
        >
          <div className="panel-body">
            <div className="command-bar">
              <pre className={`code code-inline${bridge.agentCommand ? "" : " is-placeholder"}`}>
                {bridge.agentCommand ??
                  "Abre el puente para generar el comando. Mientras esté cerrado no existe ningún socket."}
              </pre>
              {isOpen && bridge.agentCommand && (
                <button
                  type="button"
                  className="btn btn-primary btn-sm"
                  onClick={() => copy("agent", bridge.agentCommand!)}
                >
                  <Icon name={copied === "agent" ? "check" : "copy"} size={14} />
                  {copied === "agent" ? "Copiado" : "Copiar"}
                </button>
              )}
            </div>

            <p
              className="panel-caption"
              title="Al revocar el puente se termina el proceso maestro y se borra el socket; cualquier comando copiado deja de funcionar al instante."
            >
              <strong>Cerrar es revocar:</strong> borra el socket al instante.
            </p>
          </div>
        </CollapsiblePanel>

        <CollapsiblePanel
          className="panel panel-glass"
          title="Detalles técnicos"
          icon={<Icon name="fingerprint" size={16} />}
          open={detailsOpen}
          onToggle={() => {
            const next = !detailsOpen;
            setDetailsOpen(next);
            saveBoolPref("sk.panel.details", next);
          }}
        >
          <div className="panel-body">
            <dl className="facts-grid">
              <div className="fact-item">
                <dt>Host y puerto</dt>
                <dd className="selectable">
                  {profile.host} : {profile.port}
                </dd>
              </div>
              <div className="fact-item">
                <dt>Usuario{keyRecord ? " y algoritmo" : ""}</dt>
                <dd className="selectable">
                  {profile.user}
                  {keyRecord ? ` · ${keyRecord.algorithm}` : ""}
                </dd>
              </div>
              <div className="fact-item fact-span">
                <dt>Autenticación</dt>
                <dd className="plain">{authLabel(profile, keyRecord)}</dd>
              </div>
              {keyRecord && (
                <div className="fact-item fact-span">
                  <dt>Huella SHA-256</dt>
                  <dd className="selectable fact-telemetry">{keyRecord.fingerprint}</dd>
                </div>
              )}
              <div className="fact-item fact-span">
                <dt>Última apertura</dt>
                <dd className="plain">
                  {profile.lastOpenedAt ? stamp.format(new Date(profile.lastOpenedAt)) : "Nunca"}
                </dd>
              </div>
            </dl>

            <p className="note">
              <strong>El socket es la credencial.</strong> Mientras permanezca abierto, cualquier
              proceso local con permiso sobre esa ruta podrá alcanzar el servidor como{" "}
              <span className="mono">{profile.user}</span>.
            </p>
          </div>
        </CollapsiblePanel>

        <CollapsiblePanel
          className="panel panel-glass"
          title="Integración MCP"
          icon={<Icon name="hub" size={16} />}
          meta={mcpInfo ? `${mcpInfo.liveBridges} en línea` : undefined}
          metaTone={mcpInfo && mcpInfo.liveBridges > 0 ? "live" : "default"}
          open={mcpOpen}
          onToggle={() => {
            const next = !mcpOpen;
            setMcpOpen(next);
            saveBoolPref("sk.panel.mcp", next);
          }}
          actions={
            mcpSnippet ? (
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                onClick={() => copy("mcp", mcpSnippet)}
              >
                <Icon name={copied === "mcp" ? "check" : "copy"} size={13} />
                {copied === "mcp" ? "JSON copiado" : "Copiar JSON"}
              </button>
            ) : null
          }
        >
          <div className="panel-body">
            <p className="lede">
              Conecta tu agente directamente al servidor MCP stdio. Solo expone{" "}
              <span className="mono">list_bridges</span> y <span className="mono">run_command</span>{" "}
              sobre los puentes que tú ya hayas abierto; nunca lee la bóveda ni abre puentes por sí
              mismo.
            </p>

            {mcpInfo ? (
              <>
                <dl className="facts" style={{ marginBottom: 12 }}>
                  <dt>Binario MCP</dt>
                  <dd className="plain">
                    {mcpInfo.binaryExists ? (
                      <span className="status-ok">Detectado</span>
                    ) : (
                      <span className="status-warn">Compila con npm run mcp:build</span>
                    )}
                  </dd>
                  <dt>Registro</dt>
                  <dd className="selectable fact-telemetry">{mcpInfo.registryPath}</dd>
                </dl>
                <pre className="code">{mcpSnippet}</pre>
              </>
            ) : (
              <p className="hint">Cargando configuración MCP…</p>
            )}
          </div>
        </CollapsiblePanel>

        <CollapsiblePanel
          className="panel panel-glass"
          title="Zona de peligro"
          icon={<Icon name="warning" size={16} />}
          tone="danger"
          open={dangerOpen}
          onToggle={() => {
            const next = !dangerOpen;
            setDangerOpen(next);
            saveBoolPref("sk.panel.danger", next);
          }}
        >
          <div className="panel-body">
            <div className="danger-zone-body">
              <p>
                Eliminar este perfil cierra su puente si está activo y borra su configuración y
                contraseña guardada de la bóveda. Las llaves importadas se conservan.
              </p>
              <button
                type="button"
                className="btn btn-danger-solid btn-sm"
                onClick={onDelete}
              >
                <Icon name="trash" size={14} />
                Eliminar perfil
              </button>
            </div>
          </div>
        </CollapsiblePanel>
      </div>
    </section>
  );
}

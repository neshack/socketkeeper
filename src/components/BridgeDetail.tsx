import { useEffect, useState } from "react";
import { copyText, errorText } from "../lib/api";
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

  const [agentOpen, setAgentOpen] = useState(() => readBoolPref("sk.panel.agent", true));
  const [detailsOpen, setDetailsOpen] = useState(() => readBoolPref("sk.panel.details", true));
  const [mcpOpen, setMcpOpen] = useState(() => readBoolPref("sk.panel.mcp", false));
  const [dangerOpen, setDangerOpen] = useState(() => readBoolPref("sk.panel.danger", false));

  const isOpen = bridge.phase === "open";

  useEffect(() => {
    if (!isOpen || !bridge.openedAt) return;
    const id = window.setInterval(() => setNowMs(Date.now()), 1000);
    return () => window.clearInterval(id);
  }, [isOpen, bridge.openedAt]);

  async function copy(label: string, value: string) {
    const ok = await copyText(value);
    if (ok) {
      setCopied(label);
      setCopyError(null);
      window.setTimeout(() => setCopied((current) => (current === label ? null : current)), 1800);
    } else {
      setCopyError("No se pudo acceder al portapapeles. Selecciona el texto y cópialo manualmente.");
    }
  }

  const problem = error ?? (bridge.phase === "failed" ? bridge.detail : null);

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
    <section>
      <div className="detail-head">
        <div>
          <h1>{profile.label}</h1>
          <div className="detail-subline">
            <span className="addr selectable">
              {profile.user}@{profile.host}:{profile.port}
            </span>
            {isOpen && bridge.openedAt && (
              <span className="uptime-pill">
                <span className="uptime-dot" aria-hidden="true" />
                Activo · {formatDuration(bridge.openedAt, nowMs)}
              </span>
            )}
          </div>
        </div>
        <div className="detail-actions">
          <button type="button" className="btn btn-quiet" onClick={onEdit}>
            Editar
          </button>
          {isOpen ? (
            <button
              type="button"
              className="btn btn-secondary"
              onClick={onClose}
              disabled={busy}
            >
              {busy ? <Icon name="loader" /> : <Icon name="power" size={14} />}
              {busy ? "Revocando…" : "Revocar puente"}
            </button>
          ) : (
            <button type="button" className="btn btn-primary" onClick={onOpen} disabled={busy}>
              {busy ? <Icon name="loader" /> : <Icon name="bolt" size={14} />}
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
        <LockChamber phase={bridge.phase} />
        <div className="caption">
          <div className="caption-line">
            <div className="caption-status">
              <span className="state-word" data-phase={bridge.phase}>
                {stateWords[bridge.phase]}
              </span>
              <span>
                {bridge.openedAt
                  ? bridge.phase === "open"
                    ? `desde ${stamp.format(new Date(bridge.openedAt))}`
                    : `abierto ${stamp.format(new Date(bridge.openedAt))}`
                  : "sin socket activo en este perfil"}
              </span>
            </div>
            {bridge.socketPath && (
              <button
                type="button"
                className="btn btn-quiet"
                onClick={() => copy("socket", bridge.socketPath!)}
              >
                <Icon name={copied === "socket" ? "check" : "copy"} size={13} />
                {copied === "socket" ? "Ruta copiada" : "Copiar socket"}
              </button>
            )}
          </div>
          {bridge.socketPath && (
            <div className="caption-path mono selectable">{bridge.socketPath}</div>
          )}
        </div>

        {problem && (
          <div className="chamber-note" data-tone="danger">
            <span>{errorText(problem)}</span>
          </div>
        )}

        {bridge.phase === "stale" && !problem && (
          <div className="chamber-note" data-tone="warn">
            <span>
              El proceso maestro dejó de responder. Es posible que el socket haya desaparecido;
              reabre el puente para restaurar el acceso.
            </span>
          </div>
        )}
      </div>

      <div className="panels-stack">
        <div className="panels">
          <CollapsiblePanel
            className="panel"
            title="Acceso para agentes"
            open={agentOpen}
            onToggle={() => {
              const next = !agentOpen;
              setAgentOpen(next);
              saveBoolPref("sk.panel.agent", next);
            }}
            actions={
              isOpen && bridge.agentCommand ? (
                <button
                  type="button"
                  className="btn btn-quiet"
                  onClick={() => copy("agent", bridge.agentCommand!)}
                >
                  <Icon name={copied === "agent" ? "check" : "copy"} size={14} />
                  {copied === "agent" ? "Copiado" : "Copiar"}
                </button>
              ) : null
            }
          >
            <p className="lede">
              Entrega este comando a tu agente. Reutiliza la sesión ya autenticada, por lo que no
              contiene llaves, contraseñas ni passphrases.
            </p>

            <pre className={`code${bridge.agentCommand ? "" : " is-placeholder"}`}>
              {bridge.agentCommand ??
                "Abre el puente para generar el comando. Mientras esté cerrado no existe ningún socket."}
            </pre>

            {copyError && (
              <div className="alert" style={{ marginTop: 10 }}>
                {copyError}
              </div>
            )}

            <p className="note">
              <strong>Cerrar es revocar.</strong> Al revocar el puente se termina el proceso maestro
              y se borra el socket; cualquier comando copiado deja de funcionar al instante.
            </p>
          </CollapsiblePanel>

          <CollapsiblePanel
            className="panel"
            title="Detalles técnicos"
            open={detailsOpen}
            onToggle={() => {
              const next = !detailsOpen;
              setDetailsOpen(next);
              saveBoolPref("sk.panel.details", next);
            }}
          >
            <dl className="facts">
              <dt>Host</dt>
              <dd className="selectable">{profile.host}</dd>
              <dt>Puerto</dt>
              <dd>{profile.port}</dd>
              <dt>Usuario</dt>
              <dd className="selectable">{profile.user}</dd>
              <dt>Autenticación</dt>
              <dd className="plain">{authLabel(profile, keyRecord)}</dd>
              {keyRecord && (
                <>
                  <dt>Huella SHA-256</dt>
                  <dd className="selectable">{keyRecord.fingerprint}</dd>
                  <dt>Algoritmo</dt>
                  <dd>{keyRecord.algorithm}</dd>
                </>
              )}
              <dt>Última apertura</dt>
              <dd className="plain">
                {profile.lastOpenedAt ? stamp.format(new Date(profile.lastOpenedAt)) : "Nunca"}
              </dd>
            </dl>

            <p className="note">
              <strong>El socket es la credencial.</strong> Mientras permanezca abierto, cualquier
              proceso local con permiso sobre esa ruta podrá alcanzar el servidor como{" "}
              <span className="mono">{profile.user}</span>.
            </p>
          </CollapsiblePanel>
        </div>

        <CollapsiblePanel
          className="panel"
          title="Integración MCP"
          meta={mcpInfo ? `${mcpInfo.liveBridges} en línea` : undefined}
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
                className="btn btn-quiet"
                onClick={() => copy("mcp", mcpSnippet)}
              >
                <Icon name={copied === "mcp" ? "check" : "copy"} size={14} />
                {copied === "mcp" ? "JSON copiado" : "Copiar JSON"}
              </button>
            ) : null
          }
        >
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
                <dd className="selectable">{mcpInfo.registryPath}</dd>
              </dl>
              <pre className="code">{mcpSnippet}</pre>
            </>
          ) : (
            <p className="hint">Cargando configuración MCP…</p>
          )}
        </CollapsiblePanel>

        <CollapsiblePanel
          className="panel"
          title="Zona de peligro"
          open={dangerOpen}
          onToggle={() => {
            const next = !dangerOpen;
            setDangerOpen(next);
            saveBoolPref("sk.panel.danger", next);
          }}
        >
          <div className="danger-zone-body">
            <p>
              Eliminar este perfil cierra su puente si está activo y borra su configuración y
              contraseña guardada de la bóveda. Las llaves importadas se conservan.
            </p>
            <button
              type="button"
              className="btn btn-secondary"
              data-tone="danger"
              onClick={onDelete}
            >
              <Icon name="trash" size={14} />
              Eliminar perfil
            </button>
          </div>
        </CollapsiblePanel>
      </div>
    </section>
  );
}

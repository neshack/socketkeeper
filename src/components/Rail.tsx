import { useState, type RefObject } from "react";
import { modKey } from "../lib/platform";
import { readBoolPref, saveBoolPref } from "../lib/prefs";
import type { BridgePhase, KeySummary, Profile, SecretSummary } from "../lib/types";
import { CollapsiblePanel } from "./CollapsiblePanel";
import { Icon } from "./Icon";
import { SecretsSection } from "./SecretsSection";

interface RailProps {
  profiles: Profile[];
  keys: KeySummary[];
  secrets: SecretSummary[];
  selectedId: string | null;
  selectedSecretId: string | null;
  secretError: string | null;
  phases: Record<string, BridgePhase>;
  liveCount: number;
  keyUsage: Record<string, number>;
  collapsed: boolean;
  searchQuery: string;
  searchInputRef: RefObject<HTMLInputElement | null>;
  onSearchChange: (q: string) => void;
  onSelect: (id: string) => void;
  onNewProfile: () => void;
  onImportKey: () => void;
  onDeleteKey: (id: string) => void;
  onSelectSecret: (id: string) => void;
  onNewSecret: () => void;
  onDeleteSecret: (secret: SecretSummary) => void;
}

const phaseShortLabel: Record<BridgePhase, string> = {
  open: "Abierto",
  opening: "Abriendo",
  closed: "Cerrado",
  stale: "Perdido",
  failed: "Error",
};

function initials(label: string): string {
  const parts = label.trim().split(/\s+/).filter(Boolean);
  if (parts.length >= 2) {
    return `${parts[0][0]}${parts[1][0]}`.toUpperCase();
  }
  return label.trim().slice(0, 2).toUpperCase() || "SK";
}

function sourceBadge(source: KeySummary["source"]): string {
  return source === "ppk" ? "PPK" : "OpenSSH";
}

export function Rail({
  profiles,
  keys,
  secrets,
  selectedId,
  selectedSecretId,
  secretError,
  phases,
  liveCount,
  keyUsage,
  collapsed,
  searchQuery,
  searchInputRef,
  onSearchChange,
  onSelect,
  onNewProfile,
  onImportKey,
  onDeleteKey,
  onSelectSecret,
  onNewSecret,
  onDeleteSecret,
}: RailProps) {
  const [profilesOpen, setProfilesOpen] = useState(() =>
    readBoolPref("sk.panel.railProfiles", true),
  );
  const [keysOpen, setKeysOpen] = useState(() => readBoolPref("sk.panel.railKeys", true));

  const query = searchQuery.trim().toLowerCase();
  const filteredProfiles = query
    ? profiles.filter(
        (p) =>
          p.label.toLowerCase().includes(query) ||
          p.host.toLowerCase().includes(query) ||
          p.user.toLowerCase().includes(query),
      )
    : profiles;

  if (collapsed) {
    return (
      <aside className="rail" aria-label="Barra lateral compacta">
        <div className="rail-compact">
          {profiles.map((profile) => {
            const phase = phases[profile.id] ?? "closed";
            return (
              <button
                key={profile.id}
                type="button"
                className="rail-compact-item"
                aria-current={profile.id === selectedId}
                title={`${profile.label} (${profile.user}@${profile.host}:${profile.port})`}
                onClick={() => onSelect(profile.id)}
              >
                <span>{initials(profile.label)}</span>
                <span className="dot" data-phase={phase} aria-hidden="true" />
              </button>
            );
          })}

          <div className="rail-compact-foot">
            <button
              type="button"
              className="icon-btn"
              title="Nuevo perfil"
              aria-label="Nuevo perfil"
              onClick={onNewProfile}
            >
              <Icon name="plus" size={16} />
            </button>
            <button
              type="button"
              className="icon-btn"
              title="Importar llave"
              aria-label="Importar llave"
              onClick={onImportKey}
            >
              <Icon name="key" size={15} />
            </button>
          </div>
        </div>
      </aside>
    );
  }

  return (
    <aside className="rail" aria-label="Perfiles, llaves y secretos">
      <div className="rail-search-wrap">
        <div className="rail-search">
          <Icon name="search" size={14} />
          <input
            ref={searchInputRef}
            type="text"
            value={searchQuery}
            onChange={(e) => onSearchChange(e.target.value)}
            placeholder={`Filtrar perfil o host… (${modKey}K)`}
            aria-label="Filtrar perfiles"
          />
          {searchQuery && (
            <button
              type="button"
              className="rail-search-clear"
              aria-label="Limpiar filtro"
              onClick={() => onSearchChange("")}
            >
              <Icon name="close" size={12} />
            </button>
          )}
        </div>
      </div>

      <div className="rail-scroll">
        <div className="rail-section">
          <CollapsiblePanel
            title="Perfiles"
            meta={String(filteredProfiles.length)}
            open={profilesOpen}
            onToggle={() => {
              const next = !profilesOpen;
              setProfilesOpen(next);
              saveBoolPref("sk.panel.railProfiles", next);
            }}
            actions={
              <button type="button" className="rail-action rail-action-primary" onClick={onNewProfile}>
                Nuevo
              </button>
            }
          >
            <div className="rail-cards">
              {profiles.length === 0 ? (
                <p className="rail-empty">Aún no hay perfiles. Agrega uno para abrir tu primer puente.</p>
              ) : filteredProfiles.length === 0 ? (
                <p className="rail-empty">Sin coincidencias para «{searchQuery}».</p>
              ) : (
                filteredProfiles.map((profile) => {
                  const phase = phases[profile.id] ?? "closed";
                  return (
                    <button
                      key={profile.id}
                      type="button"
                      className="profile-row"
                      data-phase={phase}
                      aria-current={profile.id === selectedId}
                      onClick={() => onSelect(profile.id)}
                    >
                      <div className="profile-row-top">
                        <span className="name">{profile.label}</span>
                        <span className="profile-phase" data-phase={phase}>
                          {phase === "open" && <span className="profile-phase-dot" aria-hidden="true" />}
                          {phaseShortLabel[phase]}
                        </span>
                      </div>
                      <span className="addr">
                        {profile.user}@{profile.host}:{profile.port}
                      </span>
                    </button>
                  );
                })
              )}
            </div>
          </CollapsiblePanel>
        </div>

        <div className="rail-section">
          <CollapsiblePanel
            title="Llaves"
            meta={String(keys.length)}
            open={keysOpen}
            onToggle={() => {
              const next = !keysOpen;
              setKeysOpen(next);
              saveBoolPref("sk.panel.railKeys", next);
            }}
            actions={
              <button type="button" className="rail-action rail-action-telemetry" onClick={onImportKey}>
                Importar
              </button>
            }
          >
            <div className="rail-cards">
              {keys.length === 0 && <p className="rail-empty">No hay llaves almacenadas.</p>}
              {keys.map((key) => {
                const used = keyUsage[key.id] ?? 0;
                return (
                  <div className="key-row" key={key.id} data-used={used > 0}>
                    <div className="key-row-top">
                      <div className="key-row-left">
                        <span className="key-row-icon" aria-hidden="true">
                          <Icon name="key" size={14} />
                        </span>
                        <span className="name" title={`${key.label} · ${key.fingerprint}`}>
                          {key.label}
                        </span>
                      </div>
                      <button
                        type="button"
                        className="row-delete-btn"
                        aria-label={`Eliminar llave ${key.label}`}
                        title={used > 0 ? "En uso por un perfil" : "Eliminar llave"}
                        disabled={used > 0}
                        onClick={() => onDeleteKey(key.id)}
                      >
                        <Icon name="close" size={12} />
                      </button>
                    </div>
                    <span className="key-algo mono" title={key.fingerprint}>
                      {key.algorithm} · {sourceBadge(key.source)}
                    </span>
                  </div>
                );
              })}
            </div>
          </CollapsiblePanel>
        </div>

        <div className="rail-section">
          <SecretsSection
            secrets={secrets}
            selectedId={selectedSecretId}
            error={secretError}
            onSelect={onSelectSecret}
            onNew={onNewSecret}
            onDelete={onDeleteSecret}
          />
        </div>
      </div>

      <div className="rail-foot">
        <p className="rail-note" data-live={liveCount > 0}>
          <span>
            {liveCount > 0
              ? `${liveCount} ${liveCount === 1 ? "puente activo" : "puentes activos"}`
              : "Ningún puente abierto"}
          </span>
          <span>{modKey}B</span>
        </p>
      </div>
    </aside>
  );
}

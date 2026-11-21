import type { BridgePhase, KeySummary, Profile } from "../lib/types";
import { Icon } from "./Icon";

interface RailProps {
  profiles: Profile[];
  keys: KeySummary[];
  selectedId: string | null;
  phases: Record<string, BridgePhase>;
  liveCount: number;
  keyUsage: Record<string, number>;
  onSelect: (id: string) => void;
  onNewProfile: () => void;
  onImportKey: () => void;
  onDeleteKey: (id: string) => void;
}

function shortFingerprint(fingerprint: string): string {
  const body = fingerprint.replace(/^SHA256:/, "");
  return body.length > 18 ? `${body.slice(0, 16)}…` : body;
}

export function Rail({
  profiles,
  keys,
  selectedId,
  phases,
  liveCount,
  keyUsage,
  onSelect,
  onNewProfile,
  onImportKey,
  onDeleteKey,
}: RailProps) {
  return (
    <aside className="rail">
      <div className="rail-head">
        <h2>Profiles</h2>
        <span className="count">{profiles.length}</span>
      </div>

      <div className="rail-list">
        {profiles.length === 0 && (
          <p className="rail-empty">No profiles yet. Add one to open your first bridge.</p>
        )}
        {profiles.map((profile) => {
          const phase = phases[profile.id] ?? "closed";
          return (
            <button
              key={profile.id}
              type="button"
              className="profile-row"
              aria-current={profile.id === selectedId}
              onClick={() => onSelect(profile.id)}
            >
              <span className="fix" aria-hidden="true" />
              <span className="name">{profile.label}</span>
              <span className="dot" data-phase={phase} aria-hidden="true" />
              <span className="addr">
                {profile.user}@{profile.host}:{profile.port}
              </span>
            </button>
          );
        })}
      </div>

      <div className="rail-foot">
        <button type="button" className="btn btn-secondary btn-block" onClick={onNewProfile}>
          <Icon name="plus" />
          New profile
        </button>

        <div className="section-head rail-subhead">
          <h3>Keys</h3>
          <button type="button" className="btn btn-quiet" onClick={onImportKey}>
            <Icon name="key" size={14} />
            Import
          </button>
        </div>

        <div className="keys-list">
          {keys.length === 0 && <p className="rail-empty">No keys stored.</p>}
          {keys.map((key) => {
            const used = keyUsage[key.id] ?? 0;
            return (
              <div className="key-row" key={key.id}>
                <span className="name" title={key.label}>
                  {key.label}
                </span>
                <span className="meta">
                  <span
                    className="magnitude"
                    title={`${used} ${used === 1 ? "profile uses" : "profiles use"} this key`}
                  >
                    {[0, 1, 2, 3, 4].map((slot) => (
                      <i key={slot} data-on={slot < Math.min(used, 5)} />
                    ))}
                  </span>
                  <button
                    type="button"
                    className="btn btn-quiet"
                    aria-label={`Delete key ${key.label}`}
                    title={used > 0 ? "Still used by a profile" : "Delete key"}
                    disabled={used > 0}
                    onClick={() => onDeleteKey(key.id)}
                  >
                    <Icon name="close" size={13} />
                  </button>
                </span>
                <span className="fp">{shortFingerprint(key.fingerprint)}</span>
              </div>
            );
          })}
        </div>

        <p className="rail-note">
          {liveCount > 0
            ? `${liveCount} ${liveCount === 1 ? "bridge" : "bridges"} live`
            : "No bridge is open"}
        </p>
      </div>
    </aside>
  );
}

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, errorText } from "./lib/api";
import type {
  BridgePhase,
  BridgeSnapshot,
  KeySummary,
  Profile,
  ProfileInput,
  VaultStatus,
} from "./lib/types";
import { BridgeDetail } from "./components/BridgeDetail";
import { Icon } from "./components/Icon";
import { KeyDialog } from "./components/KeyDialog";
import { LockChamber } from "./components/LockChamber";
import { LockScreen } from "./components/LockScreen";
import { ProfileDialog } from "./components/ProfileDialog";
import { Rail } from "./components/Rail";

const IDLE_LOCK_MS = 15 * 60 * 1000;
const POLL_MS = 5000;

type Dialog = { kind: "profile"; profile: Profile | null } | { kind: "key" } | null;

function closedSnapshot(profileId: string): BridgeSnapshot {
  return {
    profileId,
    phase: "closed",
    socketPath: null,
    agentCommand: null,
    detail: null,
    openedAt: null,
  };
}

export default function App() {
  const [status, setStatus] = useState<VaultStatus | null>(null);
  const [profiles, setProfiles] = useState<Profile[]>([]);
  const [keys, setKeys] = useState<KeySummary[]>([]);
  const [bridges, setBridges] = useState<Record<string, BridgeSnapshot>>({});
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [dialog, setDialog] = useState<Dialog>(null);

  const [authBusy, setAuthBusy] = useState(false);
  const [authError, setAuthError] = useState<string | null>(null);
  const [dialogBusy, setDialogBusy] = useState(false);
  const [dialogError, setDialogError] = useState<string | null>(null);
  const [bridgeBusy, setBridgeBusy] = useState<string | null>(null);
  const [bridgeError, setBridgeError] = useState<string | null>(null);

  const idleRef = useRef<number>(Date.now());

  const unlocked = status?.state === "unlocked";

  const loadWorkspace = useCallback(async () => {
    const [nextProfiles, nextKeys, nextBridges] = await Promise.all([
      api.listProfiles(),
      api.listKeys(),
      api.bridgeStates(),
    ]);
    setProfiles(nextProfiles);
    setKeys(nextKeys);
    setBridges(
      Object.fromEntries(nextBridges.map((bridge) => [bridge.profileId, bridge])),
    );
    setSelectedId((current) => {
      if (current && nextProfiles.some((p) => p.id === current)) return current;
      return nextProfiles[0]?.id ?? null;
    });
  }, []);

  useEffect(() => {
    api
      .vaultStatus()
      .then(setStatus)
      .catch(() => setStatus(null));
  }, []);

  useEffect(() => {
    if (!unlocked) return;
    loadWorkspace().catch((error) => setBridgeError(errorText(error)));
  }, [unlocked, loadWorkspace]);

  useEffect(() => {
    if (!unlocked) return;
    const timer = window.setInterval(() => {
      api
        .bridgeStates()
        .then((states) =>
          setBridges(Object.fromEntries(states.map((state) => [state.profileId, state]))),
        )
        .catch(() => undefined);
    }, POLL_MS);
    return () => window.clearInterval(timer);
  }, [unlocked]);

  useEffect(() => {
    if (!unlocked) return;
    const bump = () => {
      idleRef.current = Date.now();
    };
    const events = ["pointerdown", "keydown", "wheel", "focus"] as const;
    events.forEach((event) => window.addEventListener(event, bump));
    const timer = window.setInterval(() => {
      if (Date.now() - idleRef.current > IDLE_LOCK_MS) {
        api
          .vaultLock()
          .then((next) => {
            setStatus(next);
            setProfiles([]);
            setKeys([]);
            setBridges({});
          })
          .catch(() => undefined);
      }
    }, 20000);
    return () => {
      events.forEach((event) => window.removeEventListener(event, bump));
      window.clearInterval(timer);
    };
  }, [unlocked]);

  async function handleCreate(password: string) {
    setAuthBusy(true);
    setAuthError(null);
    try {
      setStatus(await api.vaultCreate(password));
    } catch (error) {
      setAuthError(errorText(error));
    } finally {
      setAuthBusy(false);
    }
  }

  async function handleUnlock(password: string) {
    setAuthBusy(true);
    setAuthError(null);
    try {
      setStatus(await api.vaultUnlock(password));
      idleRef.current = Date.now();
    } catch (error) {
      setAuthError(errorText(error));
    } finally {
      setAuthBusy(false);
    }
  }

  async function handleLock() {
    try {
      setStatus(await api.vaultLock());
      setProfiles([]);
      setKeys([]);
      setBridges({});
      setDialog(null);
    } catch (error) {
      setBridgeError(errorText(error));
    }
  }

  async function handleOpenBridge(profileId: string) {
    setBridgeBusy(profileId);
    setBridgeError(null);
    setBridges((current) => ({
      ...current,
      [profileId]: { ...closedSnapshot(profileId), phase: "opening" as BridgePhase },
    }));
    try {
      const snapshot = await api.openBridge(profileId);
      setBridges((current) => ({ ...current, [profileId]: snapshot }));
      const refreshed = await api.listProfiles();
      setProfiles(refreshed);
    } catch (error) {
      setBridges((current) => ({
        ...current,
        [profileId]: {
          ...closedSnapshot(profileId),
          phase: "failed",
          detail: errorText(error),
        },
      }));
      setBridgeError(errorText(error));
    } finally {
      setBridgeBusy(null);
    }
  }

  async function handleCloseBridge(profileId: string) {
    setBridgeBusy(profileId);
    setBridgeError(null);
    try {
      const snapshot = await api.closeBridge(profileId);
      setBridges((current) => ({ ...current, [profileId]: snapshot }));
    } catch (error) {
      setBridgeError(errorText(error));
    } finally {
      setBridgeBusy(null);
    }
  }

  async function handleSaveProfile(input: ProfileInput) {
    setDialogBusy(true);
    setDialogError(null);
    try {
      const saved = await api.saveProfile(input);
      await loadWorkspace();
      setSelectedId(saved.id);
      setDialog(null);
    } catch (error) {
      setDialogError(errorText(error));
    } finally {
      setDialogBusy(false);
    }
  }

  async function handleDeleteProfile(profile: Profile) {
    const confirmed = window.confirm(
      `Delete "${profile.label}"? The bridge is closed first, and the vault forgets the profile.`,
    );
    if (!confirmed) return;
    try {
      if (bridges[profile.id]?.phase === "open") {
        await api.closeBridge(profile.id);
      }
      await api.deleteProfile(profile.id);
      await loadWorkspace();
    } catch (error) {
      setBridgeError(errorText(error));
    }
  }

  async function handleImportKey(path: string, label: string, passphrase: string | null) {
    setDialogBusy(true);
    setDialogError(null);
    try {
      await api.importKey(path, label, passphrase);
      await loadWorkspace();
      setDialog(null);
    } catch (error) {
      setDialogError(errorText(error));
    } finally {
      setDialogBusy(false);
    }
  }

  async function handleDeleteKey(id: string) {
    const key = keys.find((candidate) => candidate.id === id);
    if (!key) return;
    if (!window.confirm(`Delete the key "${key.label}" from the vault?`)) return;
    try {
      await api.deleteKey(id);
      await loadWorkspace();
    } catch (error) {
      setBridgeError(errorText(error));
    }
  }

  const selected = useMemo(
    () => profiles.find((profile) => profile.id === selectedId) ?? null,
    [profiles, selectedId],
  );

  const phases = useMemo(() => {
    const map: Record<string, BridgePhase> = {};
    for (const profile of profiles) {
      map[profile.id] = bridges[profile.id]?.phase ?? "closed";
    }
    return map;
  }, [profiles, bridges]);

  const usage = useMemo(() => {
    return Object.values(phases).filter((phase) => phase === "open").length;
  }, [phases]);

  const keyUsage = useMemo(() => {
    const map: Record<string, number> = {};
    for (const profile of profiles) {
      const auth = profile.auth;
      if (auth.kind === "key") {
        map[auth.keyId] = (map[auth.keyId] ?? 0) + 1;
      }
    }
    return map;
  }, [profiles]);

  const selectedKey = useMemo(() => {
    if (!selected) return null;
    const auth = selected.auth;
    if (auth.kind !== "key") return null;
    return keys.find((candidate) => candidate.id === auth.keyId) ?? null;
  }, [selected, keys]);

  const selectedBridge = selected
    ? (bridges[selected.id] ?? closedSnapshot(selected.id))
    : null;

  if (!status) {
    return <div className="lock-shell"><div className="drag-strip" data-tauri-drag-region /></div>;
  }

  if (status.state !== "unlocked") {
    return (
      <LockScreen
        absent={status.state === "absent"}
        busy={authBusy}
        error={authError}
        vaultPath={status.path}
        onCreate={handleCreate}
        onUnlock={handleUnlock}
      />
    );
  }

  return (
    <div className="app">
      <header className="titlebar" data-tauri-drag-region>
        <div className="brand">
          <strong>Socketkeeper</strong>
          <span>
            {profiles.length} {profiles.length === 1 ? "profile" : "profiles"} · {keys.length}{" "}
            {keys.length === 1 ? "key" : "keys"}
          </span>
        </div>
        <div className="tools">
          <button type="button" className="btn btn-quiet" onClick={handleLock}>
            <Icon name="lock" size={14} />
            Lock
          </button>
        </div>
      </header>

      <div className="body">
        <Rail
          profiles={profiles}
          keys={keys}
          selectedId={selectedId}
          phases={phases}
          liveCount={usage}
          keyUsage={keyUsage}
          onSelect={setSelectedId}
          onNewProfile={() => {
            setDialogError(null);
            setDialog({ kind: "profile", profile: null });
          }}
          onImportKey={() => {
            setDialogError(null);
            setDialog({ kind: "key" });
          }}
          onDeleteKey={handleDeleteKey}
        />

        <main className="chart">
          {selected && selectedBridge ? (
            <>
              <BridgeDetail
                profile={selected}
                keyRecord={selectedKey}
                bridge={selectedBridge}
                busy={bridgeBusy === selected.id}
                error={bridgeError}
                onOpen={() => handleOpenBridge(selected.id)}
                onClose={() => handleCloseBridge(selected.id)}
                onEdit={() => {
                  setDialogError(null);
                  setDialog({ kind: "profile", profile: selected });
                }}
              />
              <div style={{ marginTop: 22, display: "flex", gap: 8 }}>
                <button
                  type="button"
                  className="btn btn-quiet"
                  data-tone="danger"
                  onClick={() => handleDeleteProfile(selected)}
                >
                  Delete profile
                </button>
              </div>
            </>
          ) : (
            <div className="empty">
              <div style={{ width: 420, maxWidth: "100%", marginBottom: 18 }}>
                <div className="drawing" style={{ border: "1px solid var(--rule)", background: "var(--paper-raised)" }}>
                  <LockChamber phase="closed" compact />
                </div>
              </div>
              <h2>No bridge yet</h2>
              <p>
                Add a server you already reach over SSH. Socketkeeper opens the master session and
                hands your agent a socket instead of a secret.
              </p>
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => setDialog({ kind: "profile", profile: null })}
              >
                <Icon name="plus" />
                Add your first profile
              </button>
            </div>
          )}
        </main>
      </div>

      {dialog?.kind === "profile" && (
        <ProfileDialog
          profile={dialog.profile}
          keys={keys}
          busy={dialogBusy}
          error={dialogError}
          onCancel={() => setDialog(null)}
          onSave={handleSaveProfile}
        />
      )}

      {dialog?.kind === "key" && (
        <KeyDialog
          busy={dialogBusy}
          error={dialogError}
          onCancel={() => setDialog(null)}
          onImport={handleImportKey}
        />
      )}
    </div>
  );
}

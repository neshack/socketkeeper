import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, errorText } from "./lib/api";
import { modKey } from "./lib/platform";
import type {
  AutoLockMinutes,
  BridgePhase,
  BridgeSnapshot,
  KeySummary,
  McpInfo,
  Profile,
  ProfileInput,
  ThemePreference,
  VaultStatus,
} from "./lib/types";
import { BridgeDetail } from "./components/BridgeDetail";
import { Icon } from "./components/Icon";
import { KeyDialog } from "./components/KeyDialog";
import { LockChamber } from "./components/LockChamber";
import { LockScreen } from "./components/LockScreen";
import { ProfileDialog } from "./components/ProfileDialog";
import { Rail } from "./components/Rail";
import { SettingsDialog } from "./components/SettingsDialog";

const POLL_MS = 5000;

type Dialog =
  | { kind: "profile"; profile: Profile | null }
  | { kind: "key" }
  | { kind: "settings" }
  | null;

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

function readThemePref(): ThemePreference {
  if (import.meta.env.DEV && typeof window !== "undefined") {
    const queryTheme = new URLSearchParams(window.location.search).get("theme");
    if (queryTheme === "light" || queryTheme === "dark" || queryTheme === "system") {
      return queryTheme;
    }
  }
  try {
    const stored = localStorage.getItem("sk.theme");
    if (stored === "light" || stored === "dark" || stored === "system") {
      return stored;
    }
  } catch {
    // ignorar
  }
  return "system";
}

function readAutoLockPref(): AutoLockMinutes {
  try {
    const raw = localStorage.getItem("sk.autoLockMinutes");
    if (raw === "5") return 5;
    if (raw === "15") return 15;
    if (raw === "30") return 30;
    if (raw === "0") return 0;
  } catch {
    // ignorar
  }
  return 15;
}

function readRailCollapsedPref(): boolean {
  try {
    return localStorage.getItem("sk.railCollapsed") === "true";
  } catch {
    return false;
  }
}

export default function App() {
  const [status, setStatus] = useState<VaultStatus | null>(null);
  const [pendingRecoveryKey, setPendingRecoveryKey] = useState<string | null>(null);
  const [profiles, setProfiles] = useState<Profile[]>([]);
  const [keys, setKeys] = useState<KeySummary[]>([]);
  const [bridges, setBridges] = useState<Record<string, BridgeSnapshot>>({});
  const [mcpInfo, setMcpInfo] = useState<McpInfo | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [dialog, setDialog] = useState<Dialog>(null);

  const [theme, setTheme] = useState<ThemePreference>(readThemePref);
  const [autoLockMinutes, setAutoLockMinutes] = useState<AutoLockMinutes>(readAutoLockPref);
  const [railCollapsed, setRailCollapsed] = useState<boolean>(readRailCollapsedPref);
  const [searchQuery, setSearchQuery] = useState("");

  const [authBusy, setAuthBusy] = useState(false);
  const [authError, setAuthError] = useState<string | null>(null);
  const [dialogBusy, setDialogBusy] = useState(false);
  const [dialogError, setDialogError] = useState<string | null>(null);
  const [bridgeBusy, setBridgeBusy] = useState<string | null>(null);
  const [killAllBusy, setKillAllBusy] = useState(false);
  const [bridgeError, setBridgeError] = useState<string | null>(null);

  const idleRef = useRef<number>(0);
  const searchInputRef = useRef<HTMLInputElement | null>(null);

  const unlocked = status?.state === "unlocked" && pendingRecoveryKey === null;

  // Aplicar tema efectivo al documento raíz
  useEffect(() => {
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    const apply = () => {
      const resolved = theme === "system" ? (mq.matches ? "dark" : "light") : theme;
      document.documentElement.dataset.theme = resolved;
    };
    apply();
    try {
      localStorage.setItem("sk.theme", theme);
    } catch {
      // ignorar
    }
    mq.addEventListener("change", apply);
    return () => mq.removeEventListener("change", apply);
  }, [theme]);

  useEffect(() => {
    try {
      localStorage.setItem("sk.autoLockMinutes", String(autoLockMinutes));
    } catch {
      // ignorar
    }
  }, [autoLockMinutes]);

  useEffect(() => {
    try {
      localStorage.setItem("sk.railCollapsed", String(railCollapsed));
    } catch {
      // ignorar
    }
  }, [railCollapsed]);

  const loadWorkspace = useCallback(async () => {
    const [nextProfiles, nextKeys, nextBridges, nextMcp] = await Promise.all([
      api.listProfiles(),
      api.listKeys(),
      api.bridgeStates(),
      api.mcpConfig(),
    ]);
    setProfiles(nextProfiles);
    setKeys(nextKeys);
    setBridges(Object.fromEntries(nextBridges.map((bridge) => [bridge.profileId, bridge])));
    setMcpInfo(nextMcp);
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
    let cancelled = false;
    Promise.all([
      api.listProfiles(),
      api.listKeys(),
      api.bridgeStates(),
      api.mcpConfig(),
    ])
      .then(([nextProfiles, nextKeys, nextBridges, nextMcp]) => {
        if (cancelled) return;
        setProfiles(nextProfiles);
        setKeys(nextKeys);
        setBridges(Object.fromEntries(nextBridges.map((bridge) => [bridge.profileId, bridge])));
        setMcpInfo(nextMcp);
        setSelectedId((current) => {
          if (current && nextProfiles.some((p) => p.id === current)) return current;
          return nextProfiles[0]?.id ?? null;
        });
      })
      .catch((error) => {
        if (!cancelled) setBridgeError(errorText(error));
      });
    return () => {
      cancelled = true;
    };
  }, [unlocked]);

  useEffect(() => {
    if (!unlocked) return;
    const timer = window.setInterval(() => {
      Promise.all([api.bridgeStates(), api.mcpConfig()])
        .then(([states, nextMcp]) => {
          setBridges(Object.fromEntries(states.map((state) => [state.profileId, state])));
          setMcpInfo(nextMcp);
        })
        .catch(() => undefined);
    }, POLL_MS);
    return () => window.clearInterval(timer);
  }, [unlocked]);

  useEffect(() => {
    if (!unlocked || autoLockMinutes === 0) return;
    const idleLimitMs = autoLockMinutes * 60 * 1000;
    const bump = () => {
      idleRef.current = Date.now();
    };
    bump();
    const events = ["pointerdown", "keydown", "wheel", "focus"] as const;
    events.forEach((event) => window.addEventListener(event, bump));
    const timer = window.setInterval(() => {
      if (Date.now() - idleRef.current > idleLimitMs) {
        api
          .vaultLock()
          .then((next) => {
            setStatus(next);
            setPendingRecoveryKey(null);
            setProfiles([]);
            setKeys([]);
            setBridges({});
            setMcpInfo(null);
            setDialog(null);
          })
          .catch(() => undefined);
      }
    }, 20000);
    return () => {
      events.forEach((event) => window.removeEventListener(event, bump));
      window.clearInterval(timer);
    };
  }, [unlocked, autoLockMinutes]);

  const handleLock = useCallback(async () => {
    try {
      setStatus(await api.vaultLock());
      setPendingRecoveryKey(null);
      setProfiles([]);
      setKeys([]);
      setBridges({});
      setMcpInfo(null);
      setDialog(null);
    } catch (error) {
      setBridgeError(errorText(error));
    }
  }, []);

  // Atajos globales: ⌘B barra lateral, ⌘K buscar perfil, ⌘L bloquear bóveda
  useEffect(() => {
    if (!unlocked) return;
    function onKey(event: KeyboardEvent) {
      if (!(event.metaKey || event.ctrlKey)) return;
      const key = event.key.toLowerCase();
      if (key === "b") {
        event.preventDefault();
        setRailCollapsed((prev) => !prev);
      } else if (key === "k") {
        event.preventDefault();
        setRailCollapsed(false);
        window.setTimeout(() => searchInputRef.current?.focus(), 40);
      } else if (key === "l") {
        event.preventDefault();
        void handleLock();
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [unlocked, handleLock]);

  function cycleTheme() {
    setTheme((prev) => (prev === "system" ? "light" : prev === "light" ? "dark" : "system"));
  }

  async function handleCreate(password: string) {
    setAuthBusy(true);
    setAuthError(null);
    try {
      const created = await api.vaultCreate(password);
      setStatus(created.status);
      setPendingRecoveryKey(created.recoveryKey);
      idleRef.current = Date.now();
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

  async function handleRecover(recoveryKey: string, newPassword: string) {
    setAuthBusy(true);
    setAuthError(null);
    try {
      setStatus(await api.vaultRecover(recoveryKey, newPassword));
      idleRef.current = Date.now();
    } catch (error) {
      setAuthError(errorText(error));
    } finally {
      setAuthBusy(false);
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
      const [refreshed, nextMcp] = await Promise.all([api.listProfiles(), api.mcpConfig()]);
      setProfiles(refreshed);
      setMcpInfo(nextMcp);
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
      setMcpInfo(await api.mcpConfig());
    } catch (error) {
      setBridgeError(errorText(error));
    } finally {
      setBridgeBusy(null);
    }
  }

  async function handleCloseAllBridges() {
    setKillAllBusy(true);
    setBridgeError(null);
    try {
      const states = await api.closeAllBridges();
      setBridges(Object.fromEntries(states.map((s) => [s.profileId, s])));
      setMcpInfo(await api.mcpConfig());
    } catch (error) {
      setBridgeError(errorText(error));
    } finally {
      setKillAllBusy(false);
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
      `¿Eliminar «${profile.label}»? Se cerrará primero su puente y la bóveda olvidará este perfil.`,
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
    if (!window.confirm(`¿Eliminar la llave «${key.label}» de la bóveda?`)) return;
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
    return (
      <div className="lock-shell">
        <div className="drag-strip" data-tauri-drag-region />
      </div>
    );
  }

  if (!unlocked) {
    return (
      <LockScreen
        absent={status.state === "absent"}
        hasRecoveryKey={status.hasRecoveryKey}
        pendingRecoveryKey={pendingRecoveryKey}
        busy={authBusy}
        error={authError}
        vaultPath={status.path}
        theme={theme}
        onCycleTheme={cycleTheme}
        onCreate={handleCreate}
        onConfirmRecoverySaved={() => setPendingRecoveryKey(null)}
        onUnlock={handleUnlock}
        onRecover={handleRecover}
      />
    );
  }

  const themeIcon = theme === "dark" ? "moon" : theme === "light" ? "sun" : "monitor";
  const themeTitle =
    theme === "dark" ? "Tema: Oscuro" : theme === "light" ? "Tema: Claro" : "Tema: Sistema";

  return (
    <div className="app" data-rail-collapsed={railCollapsed}>
      <header className="titlebar" data-tauri-drag-region>
        <div className="brand">
          <button
            type="button"
            className="icon-btn"
            aria-label={railCollapsed ? "Mostrar barra lateral" : "Colapsar barra lateral"}
            title={
              railCollapsed
                ? `Mostrar barra lateral (${modKey}B)`
                : `Colapsar barra lateral (${modKey}B)`
            }
            onClick={() => setRailCollapsed((prev) => !prev)}
          >
            <Icon name="sidebar" size={15} />
          </button>
          <strong>Socketkeeper</strong>
          <span className="brand-meta">
            {profiles.length} {profiles.length === 1 ? "perfil" : "perfiles"} · {keys.length}{" "}
            {keys.length === 1 ? "llave" : "llaves"}
          </span>
        </div>

        <div className="tools">
          {usage > 0 && (
            <button
              type="button"
              className="btn-kill"
              disabled={killAllBusy}
              onClick={handleCloseAllBridges}
              title="Cerrar todos los puentes y destruir sus sockets"
            >
              {killAllBusy ? <Icon name="loader" size={13} /> : <Icon name="power" size={13} />}
              Revocar todos ({usage})
            </button>
          )}
          <button type="button" className="icon-btn" title={themeTitle} onClick={cycleTheme}>
            <Icon name={themeIcon} size={14} />
          </button>
          <button
            type="button"
            className="icon-btn"
            title={
              status.hasRecoveryKey
                ? "Ajustes de bóveda e interfaz"
                : "Ajustes (recomendado: configura tu clave de recuperación)"
            }
            onClick={() => {
              setDialogError(null);
              setDialog({ kind: "settings" });
            }}
          >
            <Icon name="settings" size={14} />
            <span>Ajustes</span>
            {!status.hasRecoveryKey && <span className="warn-dot" aria-hidden="true" />}
          </button>
          <button
            type="button"
            className="icon-btn"
            title={`Bloquear bóveda (${modKey}L)`}
            onClick={handleLock}
          >
            <Icon name="lock" size={14} />
            <span>Bloquear</span>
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
          collapsed={railCollapsed}
          searchQuery={searchQuery}
          searchInputRef={searchInputRef}
          onSearchChange={setSearchQuery}
          onSelect={(id) => {
            setBridgeError(null);
            setSelectedId(id);
          }}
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
            <BridgeDetail
              profile={selected}
              keyRecord={selectedKey}
              bridge={selectedBridge}
              mcpInfo={mcpInfo}
              busy={bridgeBusy === selected.id}
              error={bridgeError}
              onOpen={() => handleOpenBridge(selected.id)}
              onClose={() => handleCloseBridge(selected.id)}
              onEdit={() => {
                setDialogError(null);
                setDialog({ kind: "profile", profile: selected });
              }}
              onDelete={() => handleDeleteProfile(selected)}
            />
          ) : (
            <div className="empty">
              <div style={{ width: 440, maxWidth: "100%", marginBottom: 18 }}>
                <div
                  className="drawing"
                  style={{
                    border: "1px solid var(--rule)",
                    borderRadius: "var(--radius)",
                    background: "var(--paper-raised)",
                    overflow: "hidden",
                  }}
                >
                  <LockChamber phase="closed" compact />
                </div>
              </div>
              <h2>Aún no hay ningún puente</h2>
              <p>
                Agrega un servidor al que ya te conectas por SSH. Socketkeeper abre la sesión
                maestra y entrega al agente un socket sin exponer secretos.
              </p>
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => {
                  setDialogError(null);
                  setDialog({ kind: "profile", profile: null });
                }}
              >
                <Icon name="plus" />
                Agregar tu primer perfil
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

      {dialog?.kind === "settings" && (
        <SettingsDialog
          status={status}
          theme={theme}
          autoLockMinutes={autoLockMinutes}
          onThemeChange={setTheme}
          onAutoLockChange={setAutoLockMinutes}
          onChangePassword={async (currentPassword, newPassword) => {
            const next = await api.vaultChangePassword(currentPassword, newPassword);
            setStatus(next);
          }}
          onRegenerateRecoveryKey={async (currentPassword) => {
            const key = await api.vaultRegenerateRecoveryKey(currentPassword);
            setStatus(await api.vaultStatus());
            return key;
          }}
          onClose={() => setDialog(null)}
        />
      )}
    </div>
  );
}

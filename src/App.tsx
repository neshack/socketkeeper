import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, errorText, isMockTransport, SECRET_REQUEST_EVENT } from "./lib/api";
import { modKey } from "./lib/platform";
import type {
  AutoLockMinutes,
  BridgePhase,
  BridgeSnapshot,
  KeySummary,
  McpInfo,
  Profile,
  ProfileInput,
  SecretRequest,
  SecretRequestAction,
  SecretSource,
  SecretSummary,
  ThemePreference,
  VaultStatus,
} from "./lib/types";
import { ActivityPanel } from "./components/ActivityPanel";
import { BridgeDetail } from "./components/BridgeDetail";
import { Icon } from "./components/Icon";
import { KeyDialog } from "./components/KeyDialog";
import { LockChamber } from "./components/LockChamber";
import { LockScreen } from "./components/LockScreen";
import { ProfileDialog } from "./components/ProfileDialog";
import { Rail } from "./components/Rail";
import { SecretDialog, SecretDetail } from "./components/SecretsSection";
import { SecretPromptDialog } from "./components/SecretPromptDialog";
import { SettingsDialog } from "./components/SettingsDialog";

const POLL_MS = 5000;

type Dialog =
  | { kind: "profile"; profile: Profile | null }
  | { kind: "key" }
  | { kind: "secret" }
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
  return "dark";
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

function readActivityOpenPref(): boolean {
  try {
    const raw = localStorage.getItem("sk.panel.activity");
    if (raw !== null) return raw === "true";
  } catch {
    // ignorar
  }
  return typeof window === "undefined" ? true : window.innerWidth >= 1080;
}

export default function App() {
  const [status, setStatus] = useState<VaultStatus | null>(null);
  const [pendingRecoveryKey, setPendingRecoveryKey] = useState<string | null>(null);
  const [profiles, setProfiles] = useState<Profile[]>([]);
  const [keys, setKeys] = useState<KeySummary[]>([]);
  const [secrets, setSecrets] = useState<SecretSummary[]>([]);
  const [bridges, setBridges] = useState<Record<string, BridgeSnapshot>>({});
  const [mcpInfo, setMcpInfo] = useState<McpInfo | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [selectedSecretId, setSelectedSecretId] = useState<string | null>(null);
  const [dialog, setDialog] = useState<Dialog>(null);

  const [theme, setTheme] = useState<ThemePreference>(readThemePref);
  const [autoLockMinutes, setAutoLockMinutes] = useState<AutoLockMinutes>(readAutoLockPref);
  const [railCollapsed, setRailCollapsed] = useState<boolean>(readRailCollapsedPref);
  const [searchQuery, setSearchQuery] = useState("");

  const [authBusy, setAuthBusy] = useState(false);
  const [authError, setAuthError] = useState<string | null>(null);
  const [dialogBusy, setDialogBusy] = useState(false);
  const [dialogError, setDialogError] = useState<string | null>(null);
  const [bridgeBusy, setBridgeBusy] = useState<Set<string>>(() => new Set());
  const [killAllBusy, setKillAllBusy] = useState(false);
  const [bridgeError, setBridgeError] = useState<string | null>(null);
  const [secretListBusy, setSecretListBusy] = useState(false);
  const [secretListError, setSecretListError] = useState<string | null>(null);
  const [activityOpen, setActivityOpen] = useState<boolean>(readActivityOpenPref);
  const [secretRequest, setSecretRequest] = useState<SecretRequest | null>(null);
  const [secretBusy, setSecretBusy] = useState(false);
  const [secretError, setSecretError] = useState<string | null>(null);

  const idleRef = useRef<number>(0);
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const secretIdRef = useRef<string | null>(null);
  const bridgeBusyRef = useRef<Set<string>>(new Set());

  const unlocked = status?.state === "unlocked" && pendingRecoveryKey === null;

  const addBridgeBusy = useCallback((profileId: string) => {
    const next = new Set(bridgeBusyRef.current);
    next.add(profileId);
    bridgeBusyRef.current = next;
    setBridgeBusy(next);
  }, []);

  const removeBridgeBusy = useCallback((profileId: string) => {
    const next = new Set(bridgeBusyRef.current);
    next.delete(profileId);
    bridgeBusyRef.current = next;
    setBridgeBusy(next);
  }, []);

  const resetLockedState = useCallback((nextStatus: VaultStatus) => {
    setStatus(nextStatus);
    setPendingRecoveryKey(null);
    setProfiles([]);
    setKeys([]);
    setSecrets([]);
    setSelectedId(null);
    setSelectedSecretId(null);
    setSecretListError(null);
    setBridges({});
    bridgeBusyRef.current = new Set();
    setBridgeBusy(new Set());
    setMcpInfo(null);
    setDialog(null);
    setSecretRequest(null);
    setSecretError(null);
    setBridgeError(null);
    setSearchQuery("");
    setDialogError(null);
    setAuthError(null);
  }, []);

  useEffect(() => {
    secretIdRef.current = secretRequest?.id ?? null;
  }, [secretRequest]);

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

  useEffect(() => {
    if (!unlocked) return;
    try {
      localStorage.setItem("sk.panel.activity", String(activityOpen));
    } catch {
      // ignorar
    }
  }, [activityOpen, unlocked]);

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

  const refreshSecrets = useCallback(async () => {
    try {
      setSecrets(await api.listSecrets());
      setSecretListError(null);
    } catch (error) {
      setSecrets([]);
      setSecretListError(errorText(error));
    }
  }, []);

  useEffect(() => {
    api
      .vaultStatus()
      .then(setStatus)
      .catch(() => setStatus(null));
  }, []);

  // Una sola suscripción al evento de secretos. Si llegan varias solicitudes,
  // la más reciente reemplaza a la anterior: el diálogo solo muestra una.
  useEffect(() => {
    if (isMockTransport) return;
    let cancelled = false;
    let unlisten: (() => void) | null = null;
    listen<SecretRequest>(SECRET_REQUEST_EVENT, (event) => {
      if (cancelled) return;
      setSecretRequest(event.payload);
      setSecretError(null);
      setSecretBusy(false);
    })
      .then((dispose) => {
        if (cancelled) dispose();
        else unlisten = dispose;
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
      unlisten?.();
    };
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

  // Los secretos reutilizables viven aparte: si la lista falla (bóveda
  // bloqueada en una carrera), el resto del espacio de trabajo sigue cargando.
  useEffect(() => {
    if (!unlocked) return;
    let cancelled = false;
    api
      .listSecrets()
      .then((list) => {
        if (cancelled) return;
        setSecrets(list);
        setSecretListError(null);
      })
      .catch((error) => {
        if (cancelled) return;
        setSecrets([]);
        setSecretListError(errorText(error));
      });
    return () => {
      cancelled = true;
    };
  }, [unlocked]);

  useEffect(() => {
    if (!unlocked) return;
    let cancelled = false;
    const timer = window.setInterval(() => {
      Promise.all([api.bridgeStates(), api.mcpConfig()])
        .then(([states, nextMcp]) => {
          if (cancelled) return;
          setBridges((current) => {
            const next: Record<string, BridgeSnapshot> = {};
            const busyIds = bridgeBusyRef.current;
            for (const state of states) {
              const prev = current[state.profileId];
              if (
                busyIds.has(state.profileId) &&
                prev?.phase === "opening" &&
                state.phase === "closed"
              ) {
                next[state.profileId] = prev;
              } else if (
                prev?.phase === "failed" &&
                state.phase !== "open" &&
                state.phase !== "stale"
              ) {
                next[state.profileId] = prev;
              } else {
                next[state.profileId] = state;
              }
            }
            for (const [id, prev] of Object.entries(current)) {
              if (
                !next[id] &&
                ((busyIds.has(id) && prev.phase === "opening") || prev.phase === "failed")
              ) {
                next[id] = prev;
              }
            }
            return next;
          });
          setMcpInfo(nextMcp);
        })
        .catch(() => undefined);
    }, POLL_MS);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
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
            resetLockedState(next);
          })
          .catch(() => undefined);
      }
    }, 20000);
    return () => {
      events.forEach((event) => window.removeEventListener(event, bump));
      window.clearInterval(timer);
    };
  }, [unlocked, autoLockMinutes, resetLockedState]);

  const handleLock = useCallback(async () => {
    try {
      resetLockedState(await api.vaultLock());
    } catch (error) {
      setBridgeError(errorText(error));
    }
  }, [resetLockedState]);

  // Atajos globales: ⌘B barra lateral, ⌘K buscar perfil, ⌘L bloquear bóveda
  useEffect(() => {
    if (!unlocked || dialog !== null || secretRequest !== null) return;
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
  }, [unlocked, dialog, secretRequest, handleLock]);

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
    if (bridgeBusyRef.current.has(profileId)) return;
    addBridgeBusy(profileId);
    setBridgeError(null);
    setBridges((current) => ({
      ...current,
      [profileId]: { ...closedSnapshot(profileId), phase: "opening" as BridgePhase },
    }));
    try {
      const snapshot = await api.openBridge(profileId);
      setBridges((current) => ({ ...current, [profileId]: snapshot }));
      try {
        const [refreshed, nextMcp] = await Promise.all([api.listProfiles(), api.mcpConfig()]);
        setProfiles(refreshed);
        setMcpInfo(nextMcp);
      } catch {
        // Un error al refrescar metadatos no debe marcar como fallido un puente activo.
      }
    } catch (error) {
      const rawDetail =
        typeof error === "string"
          ? error
          : error instanceof Error
            ? error.message
            : "Algo salió mal. Intenta de nuevo.";
      setBridges((current) => ({
        ...current,
        [profileId]: {
          ...closedSnapshot(profileId),
          phase: "failed",
          detail: rawDetail,
        },
      }));
      setBridgeError(errorText(error));
    } finally {
      removeBridgeBusy(profileId);
    }
  }

  async function handleCloseBridge(profileId: string) {
    if (bridgeBusyRef.current.has(profileId)) return;
    addBridgeBusy(profileId);
    setBridgeError(null);
    try {
      const snapshot = await api.closeBridge(profileId);
      setBridges((current) => ({ ...current, [profileId]: snapshot }));
      setMcpInfo(await api.mcpConfig());
    } catch (error) {
      setBridgeError(errorText(error));
    } finally {
      removeBridgeBusy(profileId);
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
      const phase = bridges[profile.id]?.phase;
      if (phase === "open" || phase === "stale" || phase === "opening") {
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

  async function handleSaveSecret(label: string, value: string) {
    setDialogBusy(true);
    setDialogError(null);
    try {
      const saved = await api.saveSecret(label, value);
      await refreshSecrets();
      setSelectedSecretId(saved.id);
      setDialog(null);
    } catch (error) {
      setDialogError(errorText(error));
    } finally {
      setDialogBusy(false);
    }
  }

  async function handleDeleteSecret(secret: SecretSummary) {
    if (
      !window.confirm(
        `¿Eliminar el secreto «${secret.label}»? Se borrará de la bóveda y no se puede deshacer.`,
      )
    ) {
      return;
    }
    setSecretListBusy(true);
    setSecretListError(null);
    try {
      await api.deleteSecret(secret.id);
      setSelectedSecretId((current) => (current === secret.id ? null : current));
      await refreshSecrets();
    } catch (error) {
      setSecretListError(errorText(error));
    } finally {
      setSecretListBusy(false);
    }
  }

  async function handleAnswerSecret(
    action: SecretRequestAction,
    source: SecretSource,
    value?: string,
  ) {
    if (!secretRequest || secretBusy) return;
    const requestId = secretRequest.id;
    setSecretBusy(true);
    setSecretError(null);
    try {
      await api.answerSecretRequest(requestId, action, source, value);
      setSecretRequest((current) => (current?.id === requestId ? null : current));
    } catch (error) {
      // Si la solicitud ya expiró o fue reemplazada, el error no le pertenece.
      if (secretIdRef.current === requestId) setSecretError(errorText(error));
    } finally {
      setSecretBusy(false);
    }
  }

  const handleSecretExpired = useCallback(() => {
    setSecretRequest(null);
    setSecretBusy(false);
    setSecretError(null);
  }, []);

  const selected = useMemo(
    () => profiles.find((profile) => profile.id === selectedId) ?? null,
    [profiles, selectedId],
  );

  const selectedSecret = useMemo(
    () => secrets.find((secret) => secret.id === selectedSecretId) ?? null,
    [secrets, selectedSecretId],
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
        onClearError={() => setAuthError(null)}
      />
    );
  }

  const themeIcon = theme === "dark" ? "moon" : theme === "light" ? "sun" : "monitor";
  const themeTitle =
    theme === "dark" ? "Tema: Oscuro" : theme === "light" ? "Tema: Claro" : "Tema: Sistema";

  return (
    <div
      className="app"
      data-rail-collapsed={railCollapsed}
      data-activity-open={activityOpen}
    >
      <header className="titlebar" data-tauri-drag-region>
        <div className="brand">
          <div className="brand-mark">
            <span className="brand-badge" data-tone={usage > 0 ? "live" : "sealed"} aria-hidden="true">
              <Icon name="shieldLock" size={16} />
            </span>
            <strong>Socketkeeper</strong>
          </div>
          <button
            type="button"
            className="icon-btn icon-btn-glass"
            aria-label={railCollapsed ? "Mostrar barra lateral" : "Colapsar barra lateral"}
            title={
              railCollapsed
                ? `Mostrar barra lateral (${modKey}B)`
                : `Colapsar barra lateral (${modKey}B)`
            }
            onClick={() => setRailCollapsed((prev) => !prev)}
          >
            <Icon name="sidebar" size={15} />
            <span className="kbd-hint mono">{modKey}B</span>
          </button>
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
              {killAllBusy ? <Icon name="loader" size={13} /> : <Icon name="warning" size={13} />}
              Revocar todos ({usage})
            </button>
          )}
          <button
            type="button"
            className="icon-btn icon-btn-telemetry"
            title="Mostrar u ocultar panel de actividad"
            aria-pressed={activityOpen}
            onClick={() => setActivityOpen((prev) => !prev)}
          >
            <Icon name="terminal" size={14} />
            <span>Actividad</span>
          </button>
          <button
            type="button"
            className="icon-btn icon-btn-glass icon-btn-square"
            aria-label={themeTitle}
            title={themeTitle}
            onClick={cycleTheme}
          >
            <Icon name={themeIcon} size={15} />
          </button>
          <button
            type="button"
            className="icon-btn icon-btn-glass"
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
            className="icon-btn icon-btn-glass icon-btn-lock"
            title={`Bloquear bóveda (${modKey}L)`}
            onClick={handleLock}
          >
            <Icon name="lock" size={14} />
            <span>Bloquear</span>
            <span className="kbd-hint mono">{modKey}L</span>
          </button>
        </div>
      </header>

      <div className="body">
        <Rail
          profiles={profiles}
          keys={keys}
          secrets={secrets}
          selectedId={selectedId}
          selectedSecretId={selectedSecretId}
          secretError={secretListError}
          phases={phases}
          liveCount={usage}
          keyUsage={keyUsage}
          collapsed={railCollapsed}
          searchQuery={searchQuery}
          searchInputRef={searchInputRef}
          onSearchChange={setSearchQuery}
          onSelect={(id) => {
            setBridgeError(null);
            setSecretListError(null);
            setSelectedSecretId(null);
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
          onSelectSecret={(id) => {
            setBridgeError(null);
            setSecretListError(null);
            setSelectedSecretId(id);
          }}
          onNewSecret={() => {
            setDialogError(null);
            setDialog({ kind: "secret" });
          }}
          onDeleteSecret={handleDeleteSecret}
        />

        <main className="chart">
          {selectedSecret ? (
            <SecretDetail
              key={selectedSecret.id}
              secret={selectedSecret}
              busy={secretListBusy}
              error={secretListError}
              onDelete={handleDeleteSecret}
            />
          ) : selected && selectedBridge ? (
            <BridgeDetail
              key={selected.id}
              profile={selected}
              keyRecord={selectedKey}
              bridge={selectedBridge}
              mcpInfo={mcpInfo}
              busy={bridgeBusy.has(selected.id)}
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
              <div className="empty-chamber">
                <LockChamber phase="closed" compact />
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

        <ActivityPanel
          key={selectedSecret ? "all" : (selectedId ?? "all")}
          open={activityOpen}
          onClose={() => setActivityOpen(false)}
          profiles={profiles}
          selectedProfileId={selectedSecret ? null : selectedId}
        />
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

      {dialog?.kind === "secret" && (
        <SecretDialog
          busy={dialogBusy}
          error={dialogError}
          onCancel={() => setDialog(null)}
          onSave={handleSaveSecret}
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

      {secretRequest && (
        <SecretPromptDialog
          key={secretRequest.id}
          request={secretRequest}
          busy={secretBusy}
          error={secretError}
          onAnswer={handleAnswerSecret}
          onExpire={handleSecretExpired}
        />
      )}
    </div>
  );
}

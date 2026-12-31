import { isLinux, isWindows } from "./platform";
import type {
  BridgeSnapshot,
  CommandLogEntry,
  ImportedKey,
  KeySummary,
  McpInfo,
  Profile,
  ProfileInput,
  SecretSummary,
  VaultCreated,
  VaultStatus,
} from "./types";

/**
 * Sustituto de transporte solo para desarrollo (`?mock=1`). Reemplaza IPC, nunca
 * el árbol real de UI ni los tokens de diseño.
 */

const now = Date.now();

const keys: KeySummary[] = [
  {
    id: "key-cedim",
    label: "Cedim deploy",
    algorithm: "ssh-ed25519",
    fingerprint: "SHA256:91fZrgVFi0wgJXhJ/Ma/b/U+Ja2xSY+6JqZCwZSZZug",
    source: "ppk",
    createdAt: now - 86_400_000 * 12,
  },
  {
    id: "key-ops",
    label: "Ops fallback",
    algorithm: "ssh-rsa",
    fingerprint: "SHA256:q3XmT0pR2sVbWcYdEfGhIjKlMnOpQrStUvWxYz01234",
    source: "openssh",
    createdAt: now - 86_400_000 * 40,
  },
];

const profiles: Profile[] = [
  {
    id: "p-roadmap",
    label: "Roadmap staging",
    host: "staging.example.edu",
    port: 2222,
    user: "deploy",
    auth: { kind: "key", keyId: "key-cedim" },
    createdAt: now - 86_400_000 * 9,
    lastOpenedAt: now - 1000 * 60 * 24,
    hasPassword: true,
  },
  {
    id: "p-billing",
    label: "API Facturación",
    host: "api.pagos.example.mx",
    port: 22,
    user: "deploy",
    auth: { kind: "agent" },
    createdAt: now - 86_400_000 * 30,
    lastOpenedAt: now - 86_400_000 * 3,
    hasPassword: false,
  },
  {
    id: "p-archive",
    label: "Archivo legado",
    host: "10.0.0.14",
    port: 2222,
    user: "root",
    auth: { kind: "password" },
    createdAt: now - 86_400_000 * 60,
    lastOpenedAt: null,
    hasPassword: true,
  },
];

const socketPath = "/var/folders/sk/socketkeeper/70726f66696c6531.sock";

/** Newest first, like the backend list. No secret values, ever. */
let commandLog: CommandLogEntry[] = [
  {
    ts: now - 1000 * 60 * 4,
    profileId: "p-roadmap",
    label: "Roadmap staging",
    kind: "secret-approved",
    command: null,
    exitCode: null,
    durationMs: null,
  },
  {
    ts: now - 1000 * 60 * 5,
    profileId: "p-roadmap",
    label: "Roadmap staging",
    kind: "exec",
    command: "uptime && df -h /",
    exitCode: 0,
    durationMs: 842,
  },
  {
    ts: now - 1000 * 60 * 9,
    profileId: "p-billing",
    label: "API Facturación",
    kind: "exec",
    command: "systemctl status nginx --no-pager",
    exitCode: 0,
    durationMs: 1280,
  },
  {
    ts: now - 1000 * 60 * 18,
    profileId: "p-roadmap",
    label: "Roadmap staging",
    kind: "shell",
    command: null,
    exitCode: 0,
    durationMs: 47_300,
  },
];

/** Solo resúmenes: el valor de un secreto nunca llega a la UI ni al mock. */
const secrets: SecretSummary[] = [
  { id: "sec-sudo", label: "sudo producción", createdAt: now - 86_400_000 * 5 },
  { id: "sec-db", label: "Base de datos facturación", createdAt: now - 86_400_000 * 21 },
];

const bridges: Record<string, BridgeSnapshot> = {
  "p-roadmap": {
    profileId: "p-roadmap",
    phase: "open",
    socketPath,
    agentCommand: `ssh -S "${socketPath}" -p 2222 "deploy@staging.example.edu"`,
    detail: null,
    openedAt: now - 1000 * 60 * 24,
  },
  "p-billing": {
    profileId: "p-billing",
    phase: "closed",
    socketPath: null,
    agentCommand: null,
    detail: null,
    openedAt: null,
  },
  "p-archive": {
    profileId: "p-archive",
    phase: "closed",
    socketPath: null,
    agentCommand: null,
    detail: null,
    openedAt: null,
  },
};

const params = new URLSearchParams(window.location.search);
const scenario = params.get("mock");
if (scenario === "empty") {
  profiles.length = 0;
  keys.length = 0;
  secrets.length = 0;
  commandLog = [];
  Object.keys(bridges).forEach((id) => delete bridges[id]);
}
if (scenario === "stale" && bridges["p-roadmap"]) {
  bridges["p-roadmap"] = {
    ...bridges["p-roadmap"],
    phase: "stale",
    agentCommand: null,
    detail: "the socket is gone or the master stopped answering",
  };
}

let vaultState: VaultStatus["state"] =
  scenario === "absent" ? "absent" : scenario === "locked" ? "locked" : "unlocked";
let hasRecoveryKey = scenario !== "absent";

/** Mismo rechazo que el backend real: los comandos de la bóveda exigen desbloqueo. */
function requireUnlocked() {
  if (vaultState !== "unlocked") throw "the vault is locked";
}

const snapshotPath = (profileId: string) =>
  `/var/folders/sk/socketkeeper/${profileId.replace(/[^a-zA-Z0-9]/g, "").slice(0, 16)}.sock`;

export const mockApi = {
  vaultStatus: async (): Promise<VaultStatus> => ({
    state: vaultState,
    path: "/Users/mac/Library/Application Support/com.socketkeeper.app/vault.json",
    profileCount: profiles.length,
    keyCount: keys.length,
    hasRecoveryKey,
  }),

  vaultCreate: async (): Promise<VaultCreated> => {
    vaultState = "unlocked";
    hasRecoveryKey = true;
    return {
      status: await mockApi.vaultStatus(),
      recoveryKey: "SK-7K9M-2P4Q-8R3T-5W6X-9Y2Z-4A8B-6C7D-3E5F",
    };
  },

  vaultUnlock: async (): Promise<VaultStatus> => {
    vaultState = "unlocked";
    return mockApi.vaultStatus();
  },

  vaultRecover: async (): Promise<VaultStatus> => {
    vaultState = "unlocked";
    return mockApi.vaultStatus();
  },

  vaultChangePassword: async (): Promise<VaultStatus> => mockApi.vaultStatus(),

  vaultRegenerateRecoveryKey: async (): Promise<string> => {
    hasRecoveryKey = true;
    return "SK-9A4C-7E2G-5H8J-3K6M-8N2P-4Q7R-6S9T-2W5X";
  },

  vaultLock: async (): Promise<VaultStatus> => {
    vaultState = "locked";
    Object.values(bridges).forEach((bridge) => {
      bridge.phase = "closed";
      bridge.socketPath = null;
      bridge.agentCommand = null;
    });
    return mockApi.vaultStatus();
  },

  listProfiles: async (): Promise<Profile[]> => [...profiles],

  listKeys: async (): Promise<KeySummary[]> => [...keys],

  saveProfile: async (input: ProfileInput): Promise<Profile> => {
    const id = input.id ?? `p-${Math.random().toString(36).slice(2, 8)}`;
    const existing = profiles.find((candidate) => candidate.id === id);
    const switchedToAgent = input.auth.kind === "agent";
    const hasPassword = switchedToAgent
      ? false
      : input.clearPassword
        ? false
        : Boolean(input.password) || Boolean(existing?.hasPassword);
    const profile: Profile = {
      id,
      label: input.label || input.host,
      host: input.host,
      port: input.port,
      user: input.user,
      auth: input.auth,
      createdAt: existing?.createdAt ?? now,
      lastOpenedAt: existing?.lastOpenedAt ?? null,
      hasPassword,
    };
    const index = profiles.findIndex((candidate) => candidate.id === id);
    if (index >= 0) profiles[index] = profile;
    else profiles.push(profile);
    return profile;
  },

  deleteProfile: async (id: string): Promise<void> => {
    const index = profiles.findIndex((profile) => profile.id === id);
    if (index >= 0) profiles.splice(index, 1);
    delete bridges[id];
  },

  importKey: async (_path: string, label: string): Promise<ImportedKey> => {
    const key: KeySummary = {
      id: `key-${Math.random().toString(36).slice(2, 8)}`,
      label,
      algorithm: "ssh-ed25519",
      fingerprint: "SHA256:newlyConvertedFixture0ABCDEFGHIJKLMNOPQRST",
      source: "ppk",
      createdAt: now,
    };
    keys.push(key);
    return { key, converted: true, sourceFormat: "ppk" };
  },

  deleteKey: async (id: string): Promise<void> => {
    const index = keys.findIndex((key) => key.id === id);
    if (index >= 0) keys.splice(index, 1);
  },

  listSecrets: async (): Promise<SecretSummary[]> => {
    requireUnlocked();
    return [...secrets];
  },

  saveSecret: async (label: string, value: string): Promise<SecretSummary> => {
    requireUnlocked();
    if (!label.trim()) throw "the secret label is required";
    if (!value.trim()) throw "the secret value is required";
    // El valor se descarta a propósito: la UI nunca lo vuelve a ver.
    const secret: SecretSummary = {
      id: `sec-${Math.random().toString(36).slice(2, 8)}`,
      label: label.trim(),
      createdAt: Date.now(),
    };
    secrets.push(secret);
    return secret;
  },

  deleteSecret: async (id: string): Promise<void> => {
    requireUnlocked();
    const index = secrets.findIndex((secret) => secret.id === id);
    if (index < 0) throw "the secret is no longer stored";
    secrets.splice(index, 1);
  },

  openBridge: async (profileId: string): Promise<BridgeSnapshot> => {
    const socket = snapshotPath(profileId);
    const profile = profiles.find((candidate) => candidate.id === profileId);
    const opened: BridgeSnapshot = {
      profileId,
      phase: "open",
      socketPath: socket,
      agentCommand: `ssh -S "${socket}" -p ${profile?.port ?? 22} "${profile?.user ?? "user"}@${profile?.host ?? "host"}"`,
      detail: null,
      openedAt: Date.now(),
    };
    bridges[profileId] = opened;
    return opened;
  },

  closeBridge: async (profileId: string): Promise<BridgeSnapshot> => {
    const closed: BridgeSnapshot = {
      profileId,
      phase: "closed",
      socketPath: null,
      agentCommand: null,
      detail: null,
      openedAt: null,
    };
    bridges[profileId] = closed;
    return closed;
  },

  closeAllBridges: async (): Promise<BridgeSnapshot[]> => {
    Object.keys(bridges).forEach((id) => {
      bridges[id] = {
        profileId: id,
        phase: "closed",
        socketPath: null,
        agentCommand: null,
        detail: null,
        openedAt: null,
      };
    });
    return mockApi.bridgeStates();
  },

  bridgeStates: async (): Promise<BridgeSnapshot[]> =>
    profiles.map(
      (profile) =>
        bridges[profile.id] ?? {
          profileId: profile.id,
          phase: "closed",
          socketPath: null,
          agentCommand: null,
          detail: null,
          openedAt: null,
        },
    ),

  mcpConfig: async (): Promise<McpInfo> => ({
    registryPath: isWindows
      ? "C:\\Users\\you\\AppData\\Roaming\\com.socketkeeper.app\\bridges.json"
      : isLinux
        ? "/home/you/.local/share/com.socketkeeper.app/bridges.json"
        : "/Users/mac/Library/Application Support/com.socketkeeper.app/bridges.json",
    binaryPath: isWindows
      ? "D:\\Proyectos\\socketkeeper\\mcp\\target\\release\\socketkeeper-mcp.exe"
      : isLinux
        ? "/home/you/Proyectos/socketkeeper/mcp/target/release/socketkeeper-mcp"
        : "/Users/mac/Proyectos/socketkeeper/mcp/target/release/socketkeeper-mcp",
    binaryExists: true,
    liveBridges: Object.values(bridges).filter((b) => b.phase === "open").length,
  }),

  listCommandLog: async (profileId: string | null): Promise<CommandLogEntry[]> =>
    profileId === null ? [...commandLog] : commandLog.filter((entry) => entry.profileId === profileId),

  clearCommandLog: async (profileId: string | null): Promise<void> => {
    commandLog =
      profileId === null ? [] : commandLog.filter((entry) => entry.profileId !== profileId);
  },

  exportCommandReport: async (profileId: string | null, path: string): Promise<void> => {
    const entries = commandLog
      .filter((entry) => profileId === null || entry.profileId === profileId)
      .slice()
      .reverse();
    const scope =
      profileId === null ? "Todos los perfiles" : (entries[entries.length - 1]?.label ?? profileId);
    const lines = [
      "# Reporte de actividad — Socketkeeper",
      "",
      `- **Alcance:** ${scope}`,
      `- **Generado:** ${new Date().toLocaleString("es")}`,
      `- **Entradas:** ${entries.length}`,
      "",
      "## Actividad",
      "",
    ];
    for (const entry of entries) {
      lines.push(
        `### ${new Date(entry.ts).toLocaleString("es")} · ${entry.kind}`,
        "",
        `- **Perfil:** ${entry.label}`,
      );
      if (entry.command !== null) lines.push(`- **Comando:** \`${entry.command}\``);
      if (entry.exitCode !== null) lines.push(`- **Salida:** ${entry.exitCode}`);
      if (entry.durationMs !== null) lines.push(`- **Duración:** ${entry.durationMs} ms`);
      lines.push("");
    }
    const blob = new Blob([lines.join("\n")], { type: "text/markdown;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = path.split(/[\\/]/).pop() || "socketkeeper-actividad.md";
    document.body.appendChild(link);
    link.click();
    document.body.removeChild(link);
    window.setTimeout(() => URL.revokeObjectURL(url), 10_000);
  },

  /** Las solicitudes de secreto nacen de la sesión russh; el mock no las emite. */
  answerSecretRequest: async (): Promise<void> => undefined,
};

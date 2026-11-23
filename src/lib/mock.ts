import type {
  BridgeSnapshot,
  ImportedKey,
  KeySummary,
  Profile,
  ProfileInput,
  VaultStatus,
} from "./types";

/**
 * Development-only stand-in for the Tauri IPC layer. The React tree, design
 * tokens and states are the real ones; only the transport is replaced, so a
 * browser can render and screenshot the interface without a Rust build.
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
    port: 3232,
    user: "deploy",
    auth: { kind: "key", keyId: "key-cedim" },
    createdAt: now - 86_400_000 * 9,
    lastOpenedAt: now - 1000 * 60 * 24,
    hasPassword: true,
  },
  {
    id: "p-billing",
    label: "Billing API",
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
    label: "Legacy archive",
    host: "10.0.0.14",
    port: 2222,
    user: "root",
    auth: { kind: "password" },
    createdAt: now - 86_400_000 * 60,
    lastOpenedAt: null,
    hasPassword: true,
  },
];

const socketPath =
  "/Users/mac/Library/Application Support/com.socketkeeper.app/bridges/p-roadmap/control.sock";

const bridges: Record<string, BridgeSnapshot> = {
  "p-roadmap": {
    profileId: "p-roadmap",
    phase: "open",
    socketPath,
    agentCommand: `ssh -S "${socketPath}" -p 3232 deploy@staging.example.edu`,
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

const scenario = new URLSearchParams(window.location.search).get("mock");
if (scenario === "empty") {
  profiles.length = 0;
  keys.length = 0;
  Object.keys(bridges).forEach((id) => delete bridges[id]);
}
if (scenario === "stale" && bridges["p-roadmap"]) {
  bridges["p-roadmap"] = {
    ...bridges["p-roadmap"],
    phase: "stale",
    agentCommand: null,
    detail: null,
  };
}

let vaultState: VaultStatus["state"] = scenario === "absent" ? "absent" : "unlocked";

const snapshotPath = (profileId: string) =>
  `/Users/mac/Library/Application Support/com.socketkeeper.app/bridges/${profileId}/control.sock`;

export const mockApi = {
  vaultStatus: async (): Promise<VaultStatus> => ({
    state: vaultState,
    path: "/Users/mac/Library/Application Support/com.socketkeeper.app/vault.json",
    profileCount: profiles.length,
    keyCount: keys.length,
  }),

  vaultCreate: async (): Promise<VaultStatus> => {
    vaultState = "unlocked";
    return mockApi.vaultStatus();
  },

  vaultUnlock: async (): Promise<VaultStatus> => {
    vaultState = "unlocked";
    return mockApi.vaultStatus();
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

  openBridge: async (profileId: string): Promise<BridgeSnapshot> => {
    const socket = snapshotPath(profileId);
    const profile = profiles.find((candidate) => candidate.id === profileId);
    const opened: BridgeSnapshot = {
      profileId,
      phase: "open",
      socketPath: socket,
      agentCommand: `ssh -S "${socket}" -p ${profile?.port ?? 22} ${profile?.user ?? "user"}@${profile?.host ?? "host"}`,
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
};

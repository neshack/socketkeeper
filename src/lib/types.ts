export type VaultState = "absent" | "locked" | "unlocked";

export interface VaultStatus {
  state: VaultState;
  path: string;
  profileCount: number;
  keyCount: number;
  hasRecoveryKey: boolean;
}

export interface VaultCreated {
  status: VaultStatus;
  recoveryKey: string;
}

export interface McpInfo {
  registryPath: string;
  binaryPath: string;
  binaryExists: boolean;
  liveBridges: number;
}

export type ThemePreference = "system" | "light" | "dark";
export type AutoLockMinutes = 5 | 15 | 30 | 0;

export type AuthRef =
  | { kind: "key"; keyId: string }
  | { kind: "password" }
  | { kind: "agent" };

export interface Profile {
  id: string;
  label: string;
  host: string;
  port: number;
  user: string;
  auth: AuthRef;
  createdAt: number;
  lastOpenedAt: number | null;
  /** The password never crosses the IPC boundary; only its presence does. */
  hasPassword: boolean;
}

export interface ProfileInput {
  id?: string;
  label: string;
  host: string;
  port: number;
  user: string;
  auth: AuthRef;
  /** Omit to keep the stored one; a value replaces it. */
  password?: string | null;
  clearPassword?: boolean;
}

export interface KeySummary {
  id: string;
  label: string;
  algorithm: string;
  fingerprint: string;
  source: string;
  createdAt: number;
}

export interface ImportedKey {
  key: KeySummary;
  converted: boolean;
  sourceFormat: string;
}

export type BridgePhase = "closed" | "opening" | "open" | "stale" | "failed";

export interface BridgeSnapshot {
  profileId: string;
  phase: BridgePhase;
  socketPath: string | null;
  agentCommand: string | null;
  detail: string | null;
  openedAt: number | null;
}

/**
 * Emitted as `socketkeeper://secret-request` when an interactive session hits
 * a password prompt. `expiresAt` is milliseconds since the Unix epoch, like
 * every other timestamp in this model.
 */
export interface SecretRequest {
  id: string;
  profileId: string;
  label: string;
  prompt: string;
  preview: string;
  expiresAt: number;
}

export type SecretRequestAction = "approve" | "deny";
/**
 * `stored-secret` carries the stored secret's id in the `value` argument; the
 * secret itself never crosses the IPC boundary.
 */
export type SecretSource = "profile-password" | "typed" | "stored-secret";

export type CommandLogKind = "exec" | "shell" | "secret-approved" | "secret-denied";

/** One audit entry: what ran over an open bridge, never any secret value. */
export interface CommandLogEntry {
  ts: number;
  profileId: string;
  label: string;
  kind: CommandLogKind;
  command: string | null;
  exitCode: number | null;
  durationMs: number | null;
}

/** A reusable secret as the UI sees it: the value never leaves the vault. */
export interface SecretSummary {
  id: string;
  label: string;
  createdAt: number;
}

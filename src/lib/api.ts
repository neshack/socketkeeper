import { invoke } from "@tauri-apps/api/core";
import { translateError } from "./i18n";
import { mockApi } from "./mock";
import type {
  BridgeSnapshot,
  CommandLogEntry,
  ImportedKey,
  KeySummary,
  McpInfo,
  Profile,
  ProfileInput,
  SecretRequestAction,
  SecretSource,
  SecretSummary,
  VaultCreated,
  VaultStatus,
} from "./types";

/** Evento que anuncia un prompt de contraseña dentro de una sesión del agente. */
export const SECRET_REQUEST_EVENT = "socketkeeper://secret-request";

const realApi = {
  vaultStatus: () => invoke<VaultStatus>("vault_status"),
  vaultCreate: (password: string) => invoke<VaultCreated>("vault_create", { password }),
  vaultUnlock: (password: string) => invoke<VaultStatus>("vault_unlock", { password }),
  vaultRecover: (recoveryKey: string, newPassword: string) =>
    invoke<VaultStatus>("vault_recover", { recoveryKey, newPassword }),
  vaultChangePassword: (currentPassword: string, newPassword: string) =>
    invoke<VaultStatus>("vault_change_password", { currentPassword, newPassword }),
  vaultRegenerateRecoveryKey: (currentPassword: string) =>
    invoke<string>("vault_regenerate_recovery_key", { currentPassword }),
  vaultLock: () => invoke<VaultStatus>("vault_lock"),

  listProfiles: () => invoke<Profile[]>("list_profiles"),
  listKeys: () => invoke<KeySummary[]>("list_keys"),
  saveProfile: (input: ProfileInput) => invoke<Profile>("save_profile", { input }),
  deleteProfile: (id: string) => invoke<void>("delete_profile", { id }),

  importKey: (path: string, label: string, passphrase: string | null) =>
    invoke<ImportedKey>("import_key_from_path", { path, label, passphrase }),
  deleteKey: (id: string) => invoke<void>("delete_key", { id }),

  /** Reusable secrets: only summaries cross the IPC boundary, never values. */
  listSecrets: () => invoke<SecretSummary[]>("list_secrets"),
  saveSecret: (label: string, value: string) =>
    invoke<SecretSummary>("save_secret", { label, value }),
  deleteSecret: (id: string) => invoke<void>("delete_secret", { id }),

  openBridge: (profileId: string) => invoke<BridgeSnapshot>("open_bridge", { profileId }),
  closeBridge: (profileId: string) => invoke<BridgeSnapshot>("close_bridge", { profileId }),
  closeAllBridges: () => invoke<BridgeSnapshot[]>("close_all_bridges"),
  bridgeStates: () => invoke<BridgeSnapshot[]>("bridge_states"),
  mcpConfig: () => invoke<McpInfo>("mcp_config"),

  listCommandLog: (profileId: string | null) =>
    invoke<CommandLogEntry[]>("list_command_log", { profileId }),
  clearCommandLog: (profileId: string | null) =>
    invoke<void>("clear_command_log", { profileId }),
  exportCommandReport: (profileId: string | null, path: string) =>
    invoke<void>("export_command_report", { profileId, path }),

  /** `value` solo viaja para el origen `typed`; la bóveda nunca lo recibe. */
  answerSecretRequest: (
    id: string,
    action: SecretRequestAction,
    source: SecretSource,
    value?: string,
  ) =>
    invoke<void>(
      "answer_secret_request",
      value === undefined ? { id, action, source } : { id, action, source, value },
    ),
};

/**
 * En desarrollo la interfaz puede renderizarse sin proceso Rust:
 * `http://localhost:5173/?mock=1`. En producción siempre usa IPC real.
 */
const useMock =
  import.meta.env.DEV &&
  typeof window !== "undefined" &&
  new URLSearchParams(window.location.search).has("mock");

export const api: typeof realApi = useMock ? mockApi : realApi;

/** El transporte simulado no emite eventos de Tauri: la UI debe saltarlos. */
export const isMockTransport = useMock;

/** Tauri rechaza con un string plano; normaliza y traduce para mostrar en UI. */
export function errorText(error: unknown): string {
  if (typeof error === "string") return translateError(error);
  if (error instanceof Error) return translateError(error.message);
  return "Algo salió mal. Intenta de nuevo.";
}

export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    try {
      const area = document.createElement("textarea");
      area.value = text;
      area.setAttribute("readonly", "");
      area.style.position = "fixed";
      area.style.opacity = "0";
      document.body.appendChild(area);
      area.select();
      const ok = document.execCommand("copy");
      document.body.removeChild(area);
      return ok;
    } catch {
      return false;
    }
  }
}

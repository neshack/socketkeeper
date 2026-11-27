import { invoke } from "@tauri-apps/api/core";
import { translateError } from "./i18n";
import { mockApi } from "./mock";
import type {
  BridgeSnapshot,
  ImportedKey,
  KeySummary,
  McpInfo,
  Profile,
  ProfileInput,
  VaultCreated,
  VaultStatus,
} from "./types";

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

  openBridge: (profileId: string) => invoke<BridgeSnapshot>("open_bridge", { profileId }),
  closeBridge: (profileId: string) => invoke<BridgeSnapshot>("close_bridge", { profileId }),
  closeAllBridges: () => invoke<BridgeSnapshot[]>("close_all_bridges"),
  bridgeStates: () => invoke<BridgeSnapshot[]>("bridge_states"),
  mcpConfig: () => invoke<McpInfo>("mcp_config"),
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

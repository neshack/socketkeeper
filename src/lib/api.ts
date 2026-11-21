import { invoke } from "@tauri-apps/api/core";
import type {
  BridgeSnapshot,
  ImportedKey,
  KeySummary,
  Profile,
  ProfileInput,
  VaultStatus,
} from "./types";
import { mockApi } from "./mock";

const realApi = {
  vaultStatus: () => invoke<VaultStatus>("vault_status"),
  vaultCreate: (password: string) => invoke<VaultStatus>("vault_create", { password }),
  vaultUnlock: (password: string) => invoke<VaultStatus>("vault_unlock", { password }),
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
  bridgeStates: () => invoke<BridgeSnapshot[]>("bridge_states"),
};

/**
 * In development the interface can render without the Rust process:
 * `http://localhost:5173/?mock=1`. Production always uses IPC.
 */
const useMock =
  import.meta.env.DEV &&
  typeof window !== "undefined" &&
  new URLSearchParams(window.location.search).has("mock");

export const api: typeof realApi = useMock ? mockApi : realApi;

/** Tauri rejects with a plain string; normalize it for display. */
export function errorText(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  return "Something went wrong. Try again.";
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

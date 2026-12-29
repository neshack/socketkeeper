mod bridge;
pub mod bridge_ipc;
mod command_log;
mod commands;
mod crypto;
mod error;
mod keys;
mod model;
mod private_fs;
#[cfg(windows)]
pub mod russh_bridge;
mod vault;
#[cfg(test)]
mod verifier_regressions;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tauri::Manager;

use bridge::BridgeManager;
#[cfg(windows)]
use bridge::SecretRequests;
use commands::AppState;
#[cfg(windows)]
use model::SecretRequestPayload;
use vault::Vault;

/// Delivers a secret-approval request to the webview. The shell session that
/// raises it runs on the bridge runtime thread; `AppHandle` is the
/// thread-safe door back into Tauri, and the payload never carries a secret.
#[cfg(windows)]
struct TauriSecretRequests {
    app: tauri::AppHandle,
}

#[cfg(windows)]
impl SecretRequests for TauriSecretRequests {
    fn ask(&self, payload: &SecretRequestPayload) {
        use tauri::Emitter;
        if self
            .app
            .emit("socketkeeper://secret-request", payload)
            .is_err()
        {
            log::warn!("could not deliver a secret request to the window");
        }
    }
}

/// Resolves the app data directory. A non-empty (after trimming)
/// `SOCKETKEEPER_DATA_DIR` value is used as-is (trimmed) — never joined with the
/// platform bundle directory — so a portable copy can carry its vault and
/// bridge registry with it. Unset, empty, or whitespace-only values keep
/// the platform `app_data_dir()` fallback unchanged.
fn data_dir_from_env(value: Option<&str>, fallback: &Path) -> PathBuf {
    match value.map(str::trim) {
        Some(trimmed) if !trimmed.is_empty() => PathBuf::from(trimmed),
        _ => fallback.to_path_buf(),
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            if cfg!(debug_assertions) {
                app.handle().plugin(
                    tauri_plugin_log::Builder::default()
                        .level(log::LevelFilter::Info)
                        .build(),
                )?;
            }

            let fallback_data_dir = app.path().app_data_dir()?;
            let env_data_dir = std::env::var("SOCKETKEEPER_DATA_DIR").ok();
            let data_dir = data_dir_from_env(env_data_dir.as_deref(), &fallback_data_dir);
            crate::private_fs::ensure_private_dir(&data_dir)?;
            let bridges_dir = data_dir.join("bridges");
            #[cfg(windows)]
            let bridges = {
                let requests: Option<Arc<dyn SecretRequests>> =
                    Some(Arc::new(TauriSecretRequests {
                        app: app.handle().clone(),
                    }));
                Arc::new(BridgeManager::new(
                    bridges_dir,
                    data_dir.join("bridges.json"),
                    requests,
                ))
            };
            #[cfg(not(windows))]
            let bridges = Arc::new(BridgeManager::new(
                bridges_dir,
                data_dir.join("bridges.json"),
            ));
            if let Err(err) = bridges.purge_stale() {
                log::warn!("could not purge stale bridge state: {err}");
            }

            app.manage(AppState {
                vault: Arc::new(Vault::new(data_dir)),
                bridges,
            });

            // The window is created hidden. Windows and Linux get no native
            // frame: the design is a custom titlebar, mirroring the hidden
            // title on macOS. The shared config cannot express this per
            // platform, so the decoration is switched here before showing.
            if let Some(window) = app.get_webview_window("main") {
                #[cfg(not(target_os = "macos"))]
                let _ = window.set_decorations(false);
                let _ = window.show();
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { .. } = event {
                // Never leave an orphaned master socket behind after the window
                // closes: the bridge is a granted capability, and closing the app
                // must revoke it.
                if let Some(state) = window.try_state::<AppState>() {
                    state.bridges.close_all();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::vault_status,
            commands::vault_create,
            commands::vault_unlock,
            commands::vault_recover,
            commands::vault_change_password,
            commands::vault_regenerate_recovery_key,
            commands::vault_lock,
            commands::list_profiles,
            commands::list_keys,
            commands::save_profile,
            commands::delete_profile,
            commands::import_key_from_path,
            commands::delete_key,
            commands::list_secrets,
            commands::save_secret,
            commands::delete_secret,
            commands::open_bridge,
            commands::close_bridge,
            commands::close_all_bridges,
            commands::answer_secret_request,
            commands::bridge_states,
            commands::mcp_config,
            commands::list_command_log,
            commands::clear_command_log,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Socketkeeper");

    app.run(|app_handle, event| {
        if matches!(
            event,
            tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit
        ) {
            if let Some(state) = app_handle.try_state::<AppState>() {
                state.bridges.close_all();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::data_dir_from_env;
    use std::path::{Path, PathBuf};

    fn fallback() -> PathBuf {
        Path::new("platform").join("com.socketkeeper.app")
    }

    #[test]
    fn data_dir_from_env_uses_value_as_is() {
        let value = Path::new("portable").join("socketkeeper-data");
        let resolved = data_dir_from_env(Some(value.to_str().unwrap()), &fallback());
        assert_eq!(resolved, value);
    }

    #[test]
    fn data_dir_from_env_falls_back_when_unset() {
        assert_eq!(data_dir_from_env(None, &fallback()), fallback());
    }

    #[test]
    fn data_dir_from_env_falls_back_when_empty_or_whitespace() {
        assert_eq!(data_dir_from_env(Some(""), &fallback()), fallback());
        assert_eq!(data_dir_from_env(Some("   \t  "), &fallback()), fallback());
    }

    #[test]
    fn data_dir_from_env_trims_surrounding_whitespace() {
        let value = Path::new("portable").join("socketkeeper-data");
        let padded = format!("  {} \n", value.to_str().unwrap());
        assert_eq!(data_dir_from_env(Some(&padded), &fallback()), value);
    }
}

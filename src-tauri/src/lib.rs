mod bridge;
mod commands;
mod crypto;
mod error;
mod keys;
mod model;
mod private_fs;
mod vault;
#[cfg(test)]
mod verifier_regressions;

use std::sync::Arc;

use tauri::Manager;

use bridge::BridgeManager;
use commands::AppState;
use vault::Vault;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            if cfg!(debug_assertions) {
                app.handle().plugin(
                    tauri_plugin_log::Builder::default()
                        .level(log::LevelFilter::Info)
                        .build(),
                )?;
            }

            let data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            let bridges_dir = data_dir.join("bridges");
            let bridges = Arc::new(BridgeManager::new(
                bridges_dir,
                data_dir.join("bridges.json"),
            ));
            let _ = bridges.purge_stale();

            app.manage(AppState {
                vault: Arc::new(Vault::new(data_dir)),
                bridges,
            });

            // The window is created hidden. Windows gets no native frame: the
            // design is a custom titlebar, mirroring the hidden title on macOS.
            // The shared config cannot express this per platform, so the
            // decoration is switched here before the window is shown.
            if let Some(window) = app.get_webview_window("main") {
                #[cfg(windows)]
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
            commands::open_bridge,
            commands::close_bridge,
            commands::close_all_bridges,
            commands::bridge_states,
            commands::mcp_config,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Socketkeeper");
}

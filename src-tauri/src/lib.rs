mod commands;
mod db;
mod error;
mod hardware;
mod logging;
mod ollama;
mod paths;
mod state;

use std::sync::RwLock;

use tauri::Manager;

use crate::paths::AppPaths;
use crate::state::AppState;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let data_dir = app.path().app_local_data_dir()?;
            let paths = AppPaths::new(data_dir);
            paths.ensure()?;

            // Keep the guard alive for the whole process so buffered logs are flushed.
            if let Some(guard) = logging::init(&paths.logs_dir) {
                app.manage(guard);
            }
            tracing::info!(version = env!("CARGO_PKG_VERSION"), "starting");

            let db = db::Db::open(&paths.database).map_err(|e| {
                tracing::error!(code = e.code(), "database open failed: {e:?}");
                Box::<dyn std::error::Error>::from(e.to_string())
            })?;

            app.manage(AppState { paths, db, hardware: RwLock::new(None) });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_info,
            commands::hardware_detect,
            commands::hardware_usage,
            commands::settings_get_all,
            commands::settings_set,
            commands::ollama_status,
            commands::overview_stats,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

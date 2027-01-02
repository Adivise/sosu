use serde_json::{json, Value};
use std::io::ErrorKind;
use std::path::Path;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;

use crate::state::AppState;

#[tauri::command]
pub fn window_set_title(app: AppHandle, title: Option<String>) -> Value {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_title(&title.unwrap_or_else(|| "sosu".to_string()));
    }
    json!({ "success": true })
}

#[tauri::command]
pub fn app_minimize_to_tray(app: AppHandle) -> Value {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.hide();
    }
    json!({ "success": true })
}

#[tauri::command]
pub fn app_quit(app: AppHandle, state: State<'_, AppState>) -> Value {
    state.is_quitting.store(true, Ordering::SeqCst);
    if let Ok(mut d) = state.discord.lock() {
        d.destroy();
    }
    app.exit(0);
    json!({ "success": true })
}

#[tauri::command]
pub async fn app_full_reset(app: AppHandle, state: State<'_, AppState>) -> Result<Value, String> {
    let paths = state.paths.clone();

    for (label, w) in app.webview_windows() {
        if label.starts_with("module-") {
            let _ = w.close();
        }
    }

    state.module_server.lock().await.stop_all_services();
    state
        .folder_watcher
        .lock()
        .map_err(|e| format!("Failed to stop folder watcher: {}", e))?
        .unwatch();
    state
        .discord
        .lock()
        .map_err(|e| format!("Failed to stop Discord Rich Presence: {}", e))?
        .destroy();
    state.module_server.lock().await.clear_playback_state();
    state.cache_db.clear_all()?;

    for path in [
        &paths.user_data_file,
        &paths.logs_file,
        &paths.desktop_shortcuts_marker_file,
    ] {
        remove_file_if_exists(path)?;
    }
    for path in [
        &paths.thumbs_dir,
        &paths.modules_dir,
        &paths.module_data_dir,
        &paths.profiles_dir,
        &paths.playlists_dir,
    ] {
        remove_dir_if_exists(path)?;
    }

    Ok(json!({ "success": true }))
}

fn remove_file_if_exists(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Failed to remove {}: {}", path.display(), e)),
    }
}

fn remove_dir_if_exists(path: &Path) -> Result<(), String> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Failed to remove {}: {}", path.display(), e)),
    }
}

#[tauri::command]
pub fn open_path(app: AppHandle, target_path: String) -> Value {
    match app.opener().open_path(target_path, None::<&str>) {
        Ok(_) => json!({ "success": true }),
        Err(e) => json!({ "success": false, "error": e.to_string() }),
    }
}

#[tauri::command]
pub fn open_external(app: AppHandle, url: String) -> Value {
    match app.opener().open_url(url, None::<&str>) {
        Ok(_) => json!({ "success": true }),
        Err(e) => json!({ "success": false, "error": e.to_string() }),
    }
}

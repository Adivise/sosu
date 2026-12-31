use serde_json::{json, Value};
use std::io::ErrorKind;
use std::path::Path;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;

use crate::state::AppState;

#[tauri::command]
pub fn window_minimize(app: AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.minimize();
    }
}

#[tauri::command]
pub fn window_maximize(app: AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        if w.is_maximized().unwrap_or(false) {
            let _ = w.unmaximize();
        } else {
            let _ = w.maximize();
        }
    }
}

#[tauri::command]
pub fn window_close(app: AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.close();
    }
}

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
pub fn app_restart(app: AppHandle, state: State<'_, AppState>) -> Value {
    state.is_quitting.store(true, Ordering::SeqCst);
    app.restart();
}

#[tauri::command]
pub async fn app_full_reset(app: AppHandle, state: State<'_, AppState>) -> Result<Value, String> {
    let paths = state.paths.clone();

    for label in ["mini-player", "beatmap-player"] {
        if let Some(w) = app.get_webview_window(label) {
            let _ = w.close();
        }
    }

    state.widget_server.lock().await.stop().await;
    state.overlay_server.lock().await.stop().await;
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
    if let Ok(mut d) = state.beatmap_data.write() {
        *d = None;
    }
    if let Ok(mut t) = state.beatmap_theme.write() {
        *t = None;
    }
    if let Ok(mut m) = state.mini_player_state.write() {
        *m = None;
    }
    state.cache_db.clear_all()?;

    for path in [
        &paths.user_data_file,
        &paths.songs_cache_file,
        &paths.preview_data_file,
        &paths.logs_file,
        &paths.desktop_shortcuts_marker_file,
    ] {
        remove_file_if_exists(path)?;
    }
    for path in [
        &paths.thumbs_dir,
        &paths.widget_themes_dir,
        &paths.overlays_dir,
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

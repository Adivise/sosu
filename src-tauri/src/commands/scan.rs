use serde_json::{json, Value};
use std::path::Path;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use crate::services::scanner;
use crate::state::AppState;

#[tauri::command]
pub fn detect_osu_folders() -> Value {
    scanner::detect_osu_folders()
}

#[tauri::command]
pub async fn select_osu_folder(app: AppHandle) -> Option<String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_title("Select osu! Songs Folder")
        .pick_folder(move |folder| {
            let path = folder.and_then(|fp| fp.into_path().ok()).map(|p| p.to_string_lossy().to_string());
            let _ = tx.send(path);
        });
    rx.await.ok().flatten()
}

#[tauri::command]
pub async fn scan_osu_folder(
    app: AppHandle,
    state: State<'_, AppState>,
    folder_path: String,
    force_rescan: Option<bool>,
    scan_all_maps: Option<bool>,
) -> Result<Value, String> {
    let force = force_rescan.unwrap_or(false);
    let scan_all = scan_all_maps.unwrap_or(false);
    let cache_db = state.cache_db.clone();

    // Automatically start watching this Songs folder for real-time beatmap additions
    if let Ok(mut watcher) = state.folder_watcher.lock() {
        let _ = watcher.watch(app.clone(), std::path::PathBuf::from(&folder_path));
    }

    tokio::task::spawn_blocking(move || {
        let folder = Path::new(&folder_path);
        if !folder.exists() {
            return json!({ "success": false, "error": "Folder does not exist" });
        }

        let existing_cache = if !force {
            cache_db.get_folder_cache(&folder_path).filter(|cf| {
                cf.get("songs")
                    .and_then(|s| s.as_array())
                    .and_then(|arr| arr.first())
                    .and_then(|first| first.get("folderPath"))
                    .and_then(|p| p.as_str())
                    .map(|p| Path::new(p).exists())
                    .unwrap_or(false)
            })
        } else {
            None
        };

        let result = scanner::scan_osu_folder(&app, folder, existing_cache.as_ref(), scan_all);

        let is_ok = result.get("success").and_then(|v| v.as_bool()).unwrap_or(false);
        if is_ok {
            let new_count = result
                .get("stats")
                .and_then(|s| s.get("new"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let deleted_count = result
                .get("stats")
                .and_then(|s| s.get("deleted"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let should_save = force || existing_cache.is_none() || new_count > 0 || deleted_count > 0;
            if should_save {
                let songs_slice = result
                    .get("songs")
                    .and_then(|v| v.as_array())
                    .map(|a| a.as_slice())
                    .unwrap_or(&[]);
                let _ = cache_db.save_folder_cache(&folder_path, songs_slice, None, None);
            }
        }

        result
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn watch_osu_folder(
    app: AppHandle,
    state: State<'_, AppState>,
    folder_path: String,
) -> Value {
    match state.folder_watcher.lock() {
        Ok(mut watcher) => match watcher.watch(app, std::path::PathBuf::from(&folder_path)) {
            Ok(_) => json!({ "success": true }),
            Err(e) => json!({ "success": false, "error": e }),
        },
        Err(e) => json!({ "success": false, "error": e.to_string() }),
    }
}

#[tauri::command]
pub fn unwatch_osu_folder(state: State<'_, AppState>) -> Value {
    match state.folder_watcher.lock() {
        Ok(mut watcher) => {
            watcher.unwatch();
            json!({ "success": true })
        }
        Err(e) => json!({ "success": false, "error": e.to_string() }),
    }
}

use serde_json::{json, Value};
use std::path::Path;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};

use crate::services::osu_parser::{
    find_audio_filename, parse_beatmap_content, parse_beatmap_folder, parse_osu_file,
};
use crate::state::AppState;

#[tauri::command]
pub async fn open_beatmap_player(
    app: AppHandle,
    state: State<'_, AppState>,
    folder_path: String,
) -> Result<Value, String> {
    if folder_path.is_empty() {
        return Ok(json!({ "success": false, "error": "Missing folder path" }));
    }
    let folder = Path::new(&folder_path);
    if !folder.exists() {
        return Ok(json!({ "success": false, "error": "Folder does not exist" }));
    }

    let folder_owned = folder_path.clone();
    let parsed = tokio::task::spawn_blocking(move || parse_beatmap_folder(Path::new(&folder_owned)))
        .await
        .map_err(|e| e.to_string())?;

    let beatmap_data = match parsed {
        Ok(data) => data,
        Err(e) => return Ok(json!({ "success": false, "error": e })),
    };

    if let Ok(mut guard) = state.beatmap_data.write() {
        *guard = Some(beatmap_data.clone());
    }

    // Close existing preview window if open
    if let Some(existing) = app.get_webview_window("beatmap-player") {
        let _ = existing.close();
    }

    let builder = WebviewWindowBuilder::new(
        &app,
        "beatmap-player",
        WebviewUrl::App("beatmap-player.html".into()),
    )
    .title("Preview")
    .inner_size(1280.0, 800.0)
    .min_inner_size(1200.0, 800.0);

    match builder.build() {
        Ok(win) => {
            let app_for_close = app.clone();
            win.on_window_event(move |event| {
                if let tauri::WindowEvent::Destroyed = event {
                    if let Some(main_win) = app_for_close.get_webview_window("main") {
                        let _ = main_win.emit("beatmap-player-closed", ());
                    }
                }
            });
            let _ = win.emit("beatmap-data", beatmap_data);
            Ok(json!({ "success": true }))
        }
        Err(e) => Ok(json!({ "success": false, "error": e.to_string() })),
    }
}

#[tauri::command]
pub fn get_beatmap_data(state: State<'_, AppState>) -> Value {
    state
        .beatmap_data
        .read()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or(Value::Null)
}

#[tauri::command]
pub fn update_beatmap_player_theme(
    app: AppHandle,
    state: State<'_, AppState>,
    theme_vars: Value,
) {
    if let Ok(mut guard) = state.beatmap_theme.write() {
        *guard = Some(theme_vars.clone());
    }
    if let Some(bpw) = app.get_webview_window("beatmap-player") {
        let _ = bpw.emit("update-theme", theme_vars);
    }
}

#[tauri::command]
pub fn get_beatmap_player_theme(state: State<'_, AppState>) -> Value {
    state
        .beatmap_theme
        .read()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or(Value::Null)
}

#[tauri::command]
pub async fn preview_load_difficulty(
    app: AppHandle,
    state: State<'_, AppState>,
    folder_path: String,
    osu_filename: String,
) -> Result<Value, String> {
    if folder_path.is_empty() || osu_filename.is_empty() {
        return Ok(json!({ "success": false, "error": "missing args" }));
    }

    let current = state
        .beatmap_data
        .read()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_else(|| json!({}));

    let folder_owned = folder_path.clone();
    let osu_owned = osu_filename.clone();
    let new_beatmap_res = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let folder = Path::new(&folder_owned);
        let osu_path = folder.join(&osu_owned);
        let content = std::fs::read_to_string(&osu_path).map_err(|e| e.to_string())?;
        let parsed_meta = parse_beatmap_content(&content);
        let parsed_osu = parse_osu_file(&content);

        let mut audio_filename = current
            .get("audioFilename")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let mut audio_file_path = current
            .get("audioFilePath")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        if let Ok(rd) = std::fs::read_dir(folder) {
            let files: Vec<String> = rd
                .flatten()
                .filter_map(|e| e.file_name().to_str().map(|s| s.to_string()))
                .collect();
            if let Some(ref wanted) = parsed_osu.audio_filename {
                if let Some(found) = find_audio_filename(&files, Some(wanted)) {
                    let full = folder.join(&found);
                    if full.exists() {
                        audio_filename = Some(found);
                        audio_file_path = Some(full.to_string_lossy().to_string());
                    }
                }
            }
        }

        Ok(json!({
            "metadata": parsed_meta,
            "audioBase64": Value::Null,
            "audioFilename": audio_filename,
            "audioFilePath": audio_file_path,
            "backgroundBase64": Value::Null,
            "backgroundFilename": current.get("backgroundFilename").cloned().unwrap_or(Value::Null),
            "backgroundFilePath": current.get("backgroundFilePath").cloned().unwrap_or(Value::Null),
            "folderPath": folder_owned,
            "osuContent": content,
            "availableDifficulties": current.get("availableDifficulties").cloned().unwrap_or_else(|| json!([])),
        }))
    })
    .await
    .map_err(|e| e.to_string())?;

    match new_beatmap_res {
        Ok(new_bm) => {
            let audio_filename = new_bm.get("audioFilename").cloned().unwrap_or(Value::Null);
            if let Ok(mut guard) = state.beatmap_data.write() {
                *guard = Some(new_bm.clone());
            }
            if let Some(bpw) = app.get_webview_window("beatmap-player") {
                let _ = bpw.emit("beatmap-data", new_bm);
            }
            Ok(json!({ "success": true, "audioFilename": audio_filename }))
        }
        Err(e) => Ok(json!({ "success": false, "error": e })),
    }
}

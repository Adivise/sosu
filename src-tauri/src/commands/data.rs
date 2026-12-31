use base64::Engine;
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use crate::services::collection_importer::import_collections_to_playlists;
use crate::services::osu_parser::{find_audio_filename, parse_osu_file};
use crate::state::AppState;

#[tauri::command]
pub async fn append_log(state: State<'_, AppState>, msg: String) -> Result<Value, String> {
    let logs_file = state.paths.logs_file.clone();
    let res = tokio::task::spawn_blocking(move || {
        let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let line = format!("[{}] [renderer] {}\n", ts, msg);
        match std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&logs_file)
            .and_then(|mut f| f.write_all(line.as_bytes()))
        {
            Ok(_) => json!({ "success": true }),
            Err(e) => json!({ "success": false, "error": e.to_string() }),
        }
    })
    .await
    .unwrap_or_else(|e| json!({ "success": false, "error": e.to_string() }));
    Ok(res)
}

#[tauri::command]
pub async fn get_user_data(state: State<'_, AppState>) -> Result<Value, String> {
    let path = state.paths.user_data_file.clone();
    let res = tokio::task::spawn_blocking(move || {
        if !path.exists() {
            return Value::Null;
        }
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return Value::Null;
        };
        if raw.trim().is_empty() {
            return Value::Null;
        }
        match serde_json::from_str::<Value>(&raw) {
            Ok(v) => v,
            Err(_) => {
                let bak = format!("{}.{}.bak", path.display(), chrono::Utc::now().timestamp_millis());
                if std::fs::rename(&path, bak).is_err() {
                    let _ = std::fs::remove_file(&path);
                }
                Value::Null
            }
        }
    })
    .await
    .unwrap_or(Value::Null);
    Ok(res)
}

#[tauri::command]
pub async fn save_user_data(state: State<'_, AppState>, data: Value) -> Result<Value, String> {
    let path = state.paths.user_data_file.clone();
    let res = tokio::task::spawn_blocking(move || {
        // Merge incoming partial fields into existing userData on disk in Rust
        let merged = if let Some(incoming) = data.as_object() {
            let mut current = std::fs::read_to_string(&path)
                .ok()
                .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default();
            for (k, v) in incoming {
                current.insert(k.clone(), v.clone());
            }
            Value::Object(current)
        } else {
            data
        };

        let tmp = path.with_extension(format!("json.tmp.{}", chrono::Utc::now().timestamp_millis()));
        let Ok(serialized) = serde_json::to_string_pretty(&merged) else {
            return json!({ "success": false, "error": "Serialization failed" });
        };
        if let Err(e) = std::fs::write(&tmp, serialized) {
            return json!({ "success": false, "error": e.to_string() });
        }
        if let Err(e) = std::fs::rename(&tmp, &path) {
            let _ = std::fs::remove_file(&tmp);
            return json!({ "success": false, "error": e.to_string() });
        }
        json!({ "success": true })
    })
    .await
    .unwrap_or_else(|e| json!({ "success": false, "error": e.to_string() }));
    Ok(res)
}

#[tauri::command]
pub async fn get_preview_data(state: State<'_, AppState>) -> Result<Value, String> {
    let path = state.paths.preview_data_file.clone();
    let res = tokio::task::spawn_blocking(move || {
        if !path.exists() {
            return Value::Null;
        }
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return Value::Null;
        };
        if raw.trim().is_empty() {
            return Value::Null;
        }
        match serde_json::from_str::<Value>(&raw) {
            Ok(v) => v,
            Err(_) => {
                let _ = std::fs::remove_file(&path);
                Value::Null
            }
        }
    })
    .await
    .unwrap_or(Value::Null);
    Ok(res)
}

#[tauri::command]
pub async fn save_preview_data(state: State<'_, AppState>, data: Value) -> Result<Value, String> {
    let path = state.paths.preview_data_file.clone();
    let res = tokio::task::spawn_blocking(move || {
        let mut current = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();

        if let Some(incoming) = data.as_object() {
            for (k, v) in incoming {
                current.insert(k.clone(), v.clone());
            }
        }

        match serde_json::to_string_pretty(&Value::Object(current))
            .map_err(|e| e.to_string())
            .and_then(|s| std::fs::write(&path, s).map_err(|e| e.to_string()))
        {
            Ok(_) => json!({ "success": true }),
            Err(e) => json!({ "success": false, "error": e }),
        }
    })
    .await
    .unwrap_or_else(|e| json!({ "success": false, "error": e.to_string() }));
    Ok(res)
}

#[tauri::command]
pub async fn get_songs_cache(state: State<'_, AppState>) -> Result<Value, String> {
    let cache_db = state.cache_db.clone();
    let res = tokio::task::spawn_blocking(move || cache_db.get_all_caches())
        .await
        .unwrap_or(Value::Null);
    Ok(res)
}

#[tauri::command]
pub async fn save_songs_cache(state: State<'_, AppState>, cache: Value) -> Result<Value, String> {
    let cache_db = state.cache_db.clone();
    let res = tokio::task::spawn_blocking(move || match cache_db.save_all_caches(&cache) {
        Ok(_) => json!({ "success": true }),
        Err(e) => json!({ "success": false, "error": e }),
    })
    .await
    .unwrap_or_else(|e| json!({ "success": false, "error": e.to_string() }));
    Ok(res)
}

#[tauri::command]
pub async fn search_songs_cache(
    state: State<'_, AppState>,
    folder_path: String,
    query: String,
    limit: Option<usize>,
) -> Result<Value, String> {
    let cache_db = state.cache_db.clone();
    let res = tokio::task::spawn_blocking(move || {
        cache_db.search_songs(&folder_path, &query, limit.unwrap_or(200))
    })
    .await
    .unwrap_or_else(|_| json!([]));
    Ok(res)
}

#[tauri::command]
pub async fn get_all_artists(
    state: State<'_, AppState>,
    folder_path: String,
) -> Result<Vec<String>, String> {
    let cache_db = state.cache_db.clone();
    let res = tokio::task::spawn_blocking(move || cache_db.get_all_artists(&folder_path))
        .await
        .unwrap_or_default();
    Ok(res)
}

#[tauri::command]
pub async fn get_filter_stats(
    state: State<'_, AppState>,
    folder_path: String,
    min_duration: f64,
    hidden_artists: Vec<String>,
    name_filter: String,
    name_filter_mode: String,
    dedupe_titles: bool,
) -> Result<Value, String> {
    let cache_db = state.cache_db.clone();
    let res = tokio::task::spawn_blocking(move || {
        cache_db.get_filter_stats(
            &folder_path,
            min_duration,
            &hidden_artists,
            &name_filter,
            &name_filter_mode,
            dedupe_titles,
        )
    })
    .await
    .unwrap_or_else(|_| {
        json!({
            "total": 0, "hidden": 0,
            "hiddenBy": { "duration": 0, "artist": 0, "title": 0 },
            "visible": 0, "duplicate": 0
        })
    });
    Ok(res)
}

#[tauri::command]
pub async fn get_playlists(state: State<'_, AppState>) -> Result<Vec<Value>, String> {
    let dir = state.paths.playlists_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            return Vec::new();
        };
        let mut playlists = Vec::new();
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("json") {
                if let Ok(raw) = std::fs::read_to_string(&p) {
                    if let Ok(parsed) = serde_json::from_str::<Value>(&raw) {
                        playlists.push(parsed);
                    }
                }
            }
        }
        playlists
    })
    .await
    .unwrap_or_default();
    Ok(res)
}

#[tauri::command]
pub async fn save_playlist(state: State<'_, AppState>, playlist: Value) -> Result<Value, String> {
    let dir = state.paths.playlists_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        let Some(id) = playlist.get("id").and_then(|v| v.as_str()) else {
            return json!({ "success": false, "error": "Missing playlist id" });
        };
        let file_name = match playlist_file_name(id) {
            Ok(file_name) => file_name,
            Err(error) => return json!({ "success": false, "error": error }),
        };
        let _ = std::fs::create_dir_all(&dir);
        let file_path = dir.join(file_name);
        match serde_json::to_string_pretty(&playlist)
            .map_err(|e| e.to_string())
            .and_then(|s| std::fs::write(&file_path, s).map_err(|e| e.to_string()))
        {
            Ok(_) => json!({ "success": true }),
            Err(e) => json!({ "success": false, "error": e }),
        }
    })
    .await
    .unwrap_or_else(|e| json!({ "success": false, "error": e.to_string() }));
    Ok(res)
}

#[tauri::command]
pub async fn delete_playlist(
    state: State<'_, AppState>,
    playlist_id: String,
) -> Result<Value, String> {
    let file_name = match playlist_file_name(&playlist_id) {
        Ok(file_name) => file_name,
        Err(error) => return Ok(json!({ "success": false, "error": error })),
    };
    let file_path = state.paths.playlists_dir.join(file_name);
    let res = tokio::task::spawn_blocking(move || {
        if file_path.exists() {
            if let Err(e) = std::fs::remove_file(&file_path) {
                return json!({ "success": false, "error": e.to_string() });
            }
        }
        json!({ "success": true })
    })
    .await
    .unwrap_or_else(|e| json!({ "success": false, "error": e.to_string() }));
    Ok(res)
}

fn playlist_file_name(id: &str) -> Result<String, String> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err("Invalid playlist id".to_string());
    }
    Ok(format!("{}.json", id))
}

#[cfg(test)]
mod playlist_id_tests {
    use super::playlist_file_name;

    #[test]
    fn playlist_file_name_accepts_generated_ids_and_rejects_path_syntax() {
        assert_eq!(
            playlist_file_name("1700000000000"),
            Ok("1700000000000.json".to_string())
        );
        assert_eq!(
            playlist_file_name("playlist_a-1"),
            Ok("playlist_a-1.json".to_string())
        );
        assert!(playlist_file_name("../outside").is_err());
        assert!(playlist_file_name(r"..\outside").is_err());
        assert!(playlist_file_name("nested/name").is_err());
        assert!(playlist_file_name(&"a".repeat(129)).is_err());
        assert!(playlist_file_name("").is_err());
    }
}

#[tauri::command]
pub async fn import_osu_collections(
    app: AppHandle,
    state: State<'_, AppState>,
    folder_path: Option<String>,
) -> Result<Value, String> {
    // Let user pick collection.db (auto-hinting parent of osu! Songs folder if available)
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut dialog = app
        .dialog()
        .file()
        .set_title("Select osu! collection.db")
        .add_filter("osu! Collection DB", &["db"]);
    if let Some(ref fp) = folder_path {
        if let Some(parent) = Path::new(fp).parent() {
            if parent.exists() {
                dialog = dialog.set_directory(parent);
            }
        }
    }
    dialog.pick_file(move |file| {
        let path = file.and_then(|f| f.into_path().ok());
        let _ = tx.send(path);
    });

    let Some(collection_path) = rx.await.ok().flatten() else {
        return Ok(json!({ "success": false, "cancelled": true }));
    };

    let cache_db = state.cache_db.clone();
    let playlists_dir = state.paths.playlists_dir.clone();
    let fp_clone = folder_path.unwrap_or_default();

    let res = tokio::task::spawn_blocking(move || {
        let cached_songs: Vec<Value> = if !fp_clone.is_empty() {
            cache_db
                .get_folder_cache(&fp_clone)
                .and_then(|v| v.get("songs").and_then(|s| s.as_array()).cloned())
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        match import_collections_to_playlists(&collection_path, &cached_songs, &playlists_dir) {
            Ok(val) => val,
            Err(e) => json!({ "success": false, "error": e }),
        }
    })
    .await
    .unwrap_or_else(|e| json!({ "success": false, "error": e.to_string() }));

    Ok(res)
}

#[tauri::command]
pub async fn get_song_difficulties(folder_path: String, osu_files: Vec<Value>) -> Value {
    tokio::task::spawn_blocking(move || {
        if folder_path.is_empty() || osu_files.is_empty() {
            return json!({ "success": false, "error": "Invalid parameters" });
        }
        let folder = Path::new(&folder_path);
        let Ok(rd) = std::fs::read_dir(folder) else {
            return json!({ "success": false, "error": "Cannot read folder" });
        };
        let files: Vec<String> = rd
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(|s| s.to_string()))
            .collect();

        let mut difficulties = Vec::new();
        for item in osu_files {
            let (fname, fpath) = if let Some(s) = item.as_str() {
                (s.to_string(), folder.join(s))
            } else {
                let name = item
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let path = item
                    .get("path")
                    .and_then(|v| v.as_str())
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|| folder.join(&name));
                (name, path)
            };

            if let Ok(content) = std::fs::read_to_string(&fpath) {
                let meta = parse_osu_file(&content);
                let audio_filename = find_audio_filename(&files, meta.audio_filename.as_deref());
                let audio_file_path = audio_filename
                    .as_ref()
                    .map(|af| folder.join(af).to_string_lossy().to_string());
                let fallback_ver = fpath
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&fname)
                    .to_string();

                difficulties.push(json!({
                    "filename": fname,
                    "version": meta.version.or(meta.difficulty).unwrap_or(fallback_ver),
                    "audioFilename": meta.audio_filename,
                    "audioFilePath": audio_file_path,
                    "beatmapId": meta.beatmap_id,
                    "beatmapSetId": meta.beatmap_set_id,
                    "mode": meta.mode,
                }));
            }
        }

        json!({ "success": true, "difficulties": difficulties })
    })
    .await
    .unwrap_or_else(|e| json!({ "success": false, "error": e.to_string() }))
}

#[tauri::command]
pub async fn read_file(file_path: String) -> Value {
    tokio::task::spawn_blocking(move || match std::fs::read(&file_path) {
        Ok(bytes) => {
            let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
            json!({ "success": true, "data": encoded })
        }
        Err(e) => json!({ "success": false, "error": e.to_string() }),
    })
    .await
    .unwrap_or_else(|e| json!({ "success": false, "error": e.to_string() }))
}

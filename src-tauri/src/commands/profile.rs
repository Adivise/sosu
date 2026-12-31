use serde_json::{json, Value};
use tauri::State;

use crate::state::AppState;

fn sanitize_profile_name(name: &str) -> String {
    name.trim()
        .chars()
        .filter(|c| !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        .collect()
}

#[tauri::command]
pub fn profile_save(state: State<'_, AppState>, profile_name: String, mut profile_data: Value) -> Value {
    let safe_name = sanitize_profile_name(&profile_name);
    if safe_name.is_empty() {
        return json!({ "success": false, "error": "Invalid profile name" });
    }
    if let Some(obj) = profile_data.as_object_mut() {
        obj.entry("savedDate".to_string())
            .or_insert_with(|| Value::String(chrono::Utc::now().to_rfc3339()));
        obj.entry("version".to_string())
            .or_insert_with(|| Value::String(env!("CARGO_PKG_VERSION").to_string()));
    }
    let _ = std::fs::create_dir_all(&state.paths.profiles_dir);
    let file_path = state.paths.profiles_dir.join(format!("{}.json", safe_name));
    match serde_json::to_string_pretty(&profile_data)
        .map_err(|e| e.to_string())
        .and_then(|s| std::fs::write(&file_path, s).map_err(|e| e.to_string()))
    {
        Ok(_) => json!({ "success": true }),
        Err(e) => json!({ "success": false, "error": e }),
    }
}

#[tauri::command]
pub fn profile_load(state: State<'_, AppState>, profile_name: String) -> Value {
    let safe_name = sanitize_profile_name(&profile_name);
    let file_path = state.paths.profiles_dir.join(format!("{}.json", safe_name));
    match std::fs::read_to_string(&file_path)
        .map_err(|e| e.to_string())
        .and_then(|s| serde_json::from_str::<Value>(&s).map_err(|e| e.to_string()))
    {
        Ok(data) => json!({ "success": true, "data": data }),
        Err(e) => json!({ "success": false, "error": e }),
    }
}

#[tauri::command]
pub fn profile_delete(state: State<'_, AppState>, profile_name: String) -> Value {
    let safe_name = sanitize_profile_name(&profile_name);
    let file_path = state.paths.profiles_dir.join(format!("{}.json", safe_name));
    match std::fs::remove_file(&file_path) {
        Ok(_) => json!({ "success": true }),
        Err(e) => json!({ "success": false, "error": e.to_string() }),
    }
}

#[tauri::command]
pub fn profile_list(state: State<'_, AppState>) -> Value {
    let _ = std::fs::create_dir_all(&state.paths.profiles_dir);
    let Ok(rd) = std::fs::read_dir(&state.paths.profiles_dir) else {
        return json!({ "success": false, "error": "Cannot read profiles dir", "profiles": [] });
    };
    let mut profiles: Vec<(String, String, String)> = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) == Some("json") {
            if let Ok(raw) = std::fs::read_to_string(&p) {
                if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                    let name = p
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Unknown")
                        .to_string();
                    let saved_date = val
                        .get("savedDate")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Unknown")
                        .to_string();
                    let version = val
                        .get("version")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Unknown")
                        .to_string();
                    profiles.push((name, saved_date, version));
                }
            }
        }
    }

    // Sort descending by savedDate (ISO strings sort lexicographically)
    profiles.sort_by(|a, b| b.1.cmp(&a.1));

    let out: Vec<Value> = profiles
        .into_iter()
        .map(|(name, saved_date, version)| {
            json!({
                "name": name,
                "savedDate": saved_date,
                "version": version,
            })
        })
        .collect();

    json!({ "success": true, "profiles": out })
}

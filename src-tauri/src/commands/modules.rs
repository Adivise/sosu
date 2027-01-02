use serde_json::{json, Value};
use std::net::Ipv4Addr;
use std::path::PathBuf;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};

use crate::state::AppState;

#[tauri::command]
pub async fn modules_list(state: State<'_, AppState>) -> Result<Value, String> {
    let modules = state.module_manager.list_statuses();
    Ok(json!({ "success": true, "modules": modules }))
}

#[tauri::command]
pub async fn module_install(
    app: AppHandle,
    state: State<'_, AppState>,
    module_id: String,
    version: Option<String>,
) -> Result<Value, String> {
    match state
        .module_manager
        .install_version(&app, &module_id, version.as_deref())
        .await
    {
        Ok(status) => Ok(json!({ "success": true, "status": status })),
        Err(e) => Ok(json!({ "success": false, "error": e })),
    }
}

#[tauri::command]
pub async fn module_list_releases(
    state: State<'_, AppState>,
    module_id: String,
    force_refresh: Option<bool>,
) -> Result<Value, String> {
    match state
        .module_manager
        .list_releases(&module_id, force_refresh.unwrap_or(false))
        .await
    {
        Ok(releases) => Ok(json!({ "success": true, "releases": releases })),
        Err(e) => Ok(json!({ "success": false, "error": e })),
    }
}

#[tauri::command]
pub async fn module_check_updates(
    state: State<'_, AppState>,
    module_id: Option<String>,
) -> Result<Value, String> {
    let modules = state
        .module_manager
        .check_updates_only(module_id.as_deref())
        .await;
    let updates_available: Vec<String> = modules
        .iter()
        .filter(|m| m.update_available)
        .map(|m| m.id.clone())
        .collect();
    Ok(json!({
        "success": true,
        "updatesAvailable": updates_available,
        "modules": modules,
    }))
}

#[tauri::command]
pub async fn module_install_repo(
    app: AppHandle,
    state: State<'_, AppState>,
    repo: String,
    version: Option<String>,
) -> Result<Value, String> {
    match state
        .module_manager
        .install_from_repo(&app, &repo, version.as_deref())
        .await
    {
        Ok(status) => Ok(json!({ "success": true, "status": status })),
        Err(e) => Ok(json!({ "success": false, "error": e })),
    }
}

#[tauri::command]
pub async fn module_open_dir(state: State<'_, AppState>) -> Result<Value, String> {
    let dir = state.module_manager.modules_dir().to_path_buf();
    let _ = std::fs::create_dir_all(&dir);
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer").arg(&dir).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(&dir).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("xdg-open").arg(&dir).spawn();
    }
    Ok(json!({ "success": true, "path": dir.to_string_lossy() }))
}

/// Generic action invoker for ANY installed module (official or community).
/// Modules declare their actions and window config in their own `manifest.json`.
#[tauri::command]
pub async fn module_invoke_action(
    app: AppHandle,
    state: State<'_, AppState>,
    module_id: String,
    action_id: String,
    context: Option<Value>,
) -> Result<Value, String> {
    let static_root = match state.module_manager.require_installed(&module_id) {
        Ok(dir) => dir,
        Err(err) => return Ok(json!({ "success": false, "error": err })),
    };

    let status = match state.module_manager.status(&module_id) {
        Ok(s) => s,
        Err(err) => return Ok(json!({ "success": false, "error": err })),
    };

    let action = status.actions.iter().find(|a| a.id == action_id).cloned();
    let command = action
        .as_ref()
        .and_then(|a| a.command.as_deref())
        .unwrap_or("open-window");

    if command != "open-window" {
        return Ok(json!({
            "success": false,
            "error": format!("Unsupported module command: {command}")
        }));
    }

    let ctx_val = context.unwrap_or_else(|| json!({}));
    let folder_opt = ctx_val
        .get("folderPath")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);

    if action.as_ref().and_then(|a| a.requires_folder).unwrap_or(false) {
        match &folder_opt {
            Some(f) if f.exists() => {}
            _ => return Ok(json!({ "success": false, "error": "Missing or invalid beatmap folder path" })),
        }
    }

    let port = {
        let mut mgr = state.module_server.lock().await;
        mgr.set_app_handle(app.clone());
        mgr.set_active_window_module(module_id.clone());
        mgr.set_static_root(static_root);
        if let Some(folder) = folder_opt {
            mgr.set_active_beatmap_dir(folder);
        }
        let port = match mgr.ensure_server_running().await {
            Ok(p) => p,
            Err(err) => return Ok(json!({ "success": false, "error": err })),
        };
        mgr.set_active_context(Some(json!({
            "moduleId": module_id,
            "actionId": action_id,
            "context": ctx_val,
            "apiUrl": format!("http://{}:{port}", Ipv4Addr::LOCALHOST),
            "gatewayUrl": format!("ws://{}:{port}/ws/gateway", Ipv4Addr::LOCALHOST),
            "intents": status.intents,
        })));
        port
    };

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let rel_url = action
        .as_ref()
        .and_then(|a| a.url.as_deref())
        .unwrap_or("/");
    let rel_url = if rel_url.starts_with('/') { rel_url } else { "/" };
    let sep = if rel_url.contains('?') { '&' } else { '?' };
    let url_str = format!(
        "http://{}:{port}{rel_url}{sep}t={nonce}",
        Ipv4Addr::LOCALHOST
    );
    let url: tauri::Url = match url_str.parse() {
        Ok(u) => u,
        Err(e) => return Ok(json!({ "success": false, "error": e.to_string() })),
    };

    let win_cfg = status.window.as_ref();
    let hide_main = win_cfg.and_then(|w| w.hide_main).unwrap_or(false);
    let win_label = format!("module-{module_id}");

    if let Some(existing) = app.get_webview_window(&win_label) {
        if hide_main {
            if let Some(main_win) = app.get_webview_window("main") {
                let _ = main_win.hide();
            }
            let _ = existing.show();
            let _ = existing.set_focus();
            return Ok(json!({ "success": true, "port": port }));
        }
        let _ = existing.close();
    }

    let base_title = win_cfg
        .and_then(|w| w.title.as_deref())
        .unwrap_or(&status.name);
    let window_title = match status.version.as_deref() {
        Some(ver) if !ver.trim().is_empty() && !hide_main => format!("{base_title} ({})", ver.trim()),
        _ => base_title.to_string(),
    };
    let width = win_cfg.and_then(|w| w.width).unwrap_or(1280.0);
    let height = win_cfg.and_then(|w| w.height).unwrap_or(800.0);
    let resizable = win_cfg.and_then(|w| w.resizable).unwrap_or(true);
    let decorations = win_cfg.and_then(|w| w.decorations).unwrap_or(true);
    let always_on_top = win_cfg.and_then(|w| w.always_on_top).unwrap_or(false);
    let skip_taskbar = win_cfg.and_then(|w| w.skip_taskbar).unwrap_or(false);

    let mut builder = WebviewWindowBuilder::new(&app, &win_label, WebviewUrl::External(url))
        .title(&window_title)
        .inner_size(width, height)
        .resizable(resizable)
        .decorations(decorations)
        .always_on_top(always_on_top)
        .skip_taskbar(skip_taskbar);

    if resizable {
        let min_width = win_cfg.and_then(|w| w.min_width).unwrap_or(800.0);
        let min_height = win_cfg.and_then(|w| w.min_height).unwrap_or(600.0);
        builder = builder.min_inner_size(min_width, min_height);
    }

    match builder.build() {
        Ok(win) => {
            if hide_main {
                if let Some(main_win) = app.get_webview_window("main") {
                    let _ = main_win.hide();
                }
            }
            let app_for_close = app.clone();
            let closed_module_id = module_id.clone();
            win.on_window_event(move |event| {
                if let tauri::WindowEvent::Destroyed = event {
                    if let Some(main_win) = app_for_close.get_webview_window("main") {
                        if hide_main {
                            let _ = main_win.show();
                            let _ = main_win.unminimize();
                            let _ = main_win.set_focus();
                        }
                        let _ = main_win.emit("module-window-closed", json!({ "moduleId": closed_module_id }));
                    }
                }
            });
            Ok(json!({ "success": true, "port": port }))
        }
        Err(e) => Ok(json!({ "success": false, "error": e.to_string() })),
    }
}

#[tauri::command]
pub async fn module_update_playback_state(
    state: State<'_, AppState>,
    payload: Value,
) -> Result<(), String> {
    state.module_server.lock().await.update_playback_state(payload);
    Ok(())
}

#[tauri::command]
pub async fn module_uninstall(
    app: AppHandle,
    state: State<'_, AppState>,
    module_id: String,
) -> Result<Value, String> {
    if let Some(win) = app.get_webview_window(&format!("module-{module_id}")) {
        let _ = win.close();
    }
    state.module_server.lock().await.stop_sidecar_service(&module_id);
    match state.module_manager.uninstall(&module_id) {
        Ok(()) => {
            let status = state.module_manager.status(&module_id).ok();
            Ok(json!({ "success": true, "status": status }))
        }
        Err(e) => Ok(json!({ "success": false, "error": e })),
    }
}

// ============================================================================
// Modules API v1: Core API Hub & Generic Sidecar Services
// ============================================================================

#[tauri::command]
pub async fn module_service_start(
    app: AppHandle,
    state: State<'_, AppState>,
    module_id: String,
    port: Option<u16>,
) -> Result<Value, String> {
    if let Err(err) = state.module_manager.require_installed(&module_id) {
        return Ok(json!({ "success": false, "error": err }));
    }
    let status = match state.module_manager.status(&module_id) {
        Ok(s) => s,
        Err(err) => return Ok(json!({ "success": false, "error": err })),
    };
    let Some(service_cfg) = status.service.as_ref() else {
        return Ok(json!({
            "success": false,
            "error": format!("Module '{module_id}' does not declare a sidecar service in manifest.json"),
        }));
    };
    let mut mgr = state.module_server.lock().await;
    mgr.set_app_handle(app);
    match mgr
        .start_sidecar_service(&module_id, service_cfg, port)
        .await
    {
        Ok(info) => Ok(info),
        Err(e) => Ok(json!({ "success": false, "error": e })),
    }
}

#[tauri::command]
pub async fn module_service_stop(
    state: State<'_, AppState>,
    module_id: String,
) -> Result<Value, String> {
    let mut mgr = state.module_server.lock().await;
    mgr.stop_sidecar_service(&module_id);
    Ok(json!({ "success": true }))
}

#[tauri::command]
pub async fn module_service_status(
    state: State<'_, AppState>,
    module_id: String,
) -> Result<Value, String> {
    let mut mgr = state.module_server.lock().await;
    Ok(mgr.sidecar_service_status(&module_id))
}

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};

use crate::state::AppState;

fn restore_main_window(app: &AppHandle) {
    if let Some(main_win) = app.get_webview_window("main") {
        let _ = main_win.show();
        let _ = main_win.unminimize();
        let _ = main_win.set_focus();
    }
}

#[tauri::command]
pub async fn open_mini_player(app: AppHandle, state: State<'_, AppState>) -> Result<Value, String> {
    if let Some(existing) = app.get_webview_window("mini-player") {
        if let Some(main_win) = app.get_webview_window("main") {
            let _ = main_win.hide();
        }
        let _ = existing.show();
        let _ = existing.set_focus();
        return Ok(json!({ "success": true, "opened": true }));
    }

    let builder = WebviewWindowBuilder::new(
        &app,
        "mini-player",
        WebviewUrl::App("mini-player.html".into()),
    )
    .title("sosu Mini Player")
    .inner_size(340.0, 112.0)
    .resizable(false)
    .decorations(false)
    .always_on_top(true)
    .skip_taskbar(true);

    match builder.build() {
        Ok(win) => {
            if let Some(main_win) = app.get_webview_window("main") {
                let _ = main_win.hide();
            }
            if let Ok(guard) = state.mini_player_state.read() {
                if let Some(snapshot) = guard.as_ref() {
                    let _ = app.emit_to("mini-player", "mini-player-state", snapshot);
                }
            }
            let app_clone = app.clone();
            win.on_window_event(move |event| {
                if let tauri::WindowEvent::Destroyed = event {
                    restore_main_window(&app_clone);
                    let _ = app_clone.emit_to("main", "mini-player-closed", ());
                }
            });
            Ok(json!({ "success": true, "opened": true }))
        }
        Err(e) => Ok(json!({ "success": false, "error": e.to_string() })),
    }
}

#[tauri::command]
pub fn close_mini_player(app: AppHandle) -> Value {
    if let Some(win) = app.get_webview_window("mini-player") {
        let _ = win.close();
    }
    restore_main_window(&app);
    json!({ "success": true })
}

#[tauri::command]
pub fn update_mini_player_state(
    app: AppHandle,
    state: State<'_, AppState>,
    payload: Value,
) {
    if let Ok(mut guard) = state.mini_player_state.write() {
        *guard = Some(payload.clone());
    }
    if app.get_webview_window("mini-player").is_some() {
        let _ = app.emit_to("mini-player", "mini-player-state", payload);
    }
}

#[tauri::command]
pub fn get_mini_player_state(state: State<'_, AppState>) -> Value {
    state
        .mini_player_state
        .read()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or(Value::Null)
}

#[tauri::command]
pub fn mini_player_control(app: AppHandle, action: String) {
    if action == "restore-main" {
        if let Some(main_win) = app.get_webview_window("main") {
            let _ = main_win.show();
            let _ = main_win.unminimize();
            let _ = main_win.set_focus();
        }
        return;
    }
    let _ = app.emit_to("main", "mini-player-control", action);
}

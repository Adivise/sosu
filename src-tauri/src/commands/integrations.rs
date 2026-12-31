use serde_json::{json, Value};
use std::path::Path;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::path::PathBuf;
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;
use tauri_plugin_updater::UpdaterExt;

use crate::services::overlay_server::{
    fetch_remote_tosu_overlays, install_tosu_overlay_from_github, is_overlay_port_active,
    DEFAULT_OVERLAY_PORT,
};
use crate::state::AppState;

#[tauri::command]
pub async fn set_rich_presence(
    state: State<'_, AppState>,
    enabled: bool,
    presence_data: Option<Value>,
) -> Result<Value, String> {
    let discord = state.discord.clone();
    let res = tokio::task::spawn_blocking(move || match discord.lock() {
        Ok(mut svc) => svc.set_rich_presence(enabled, presence_data),
        Err(e) => json!({ "success": false, "error": e.to_string() }),
    })
    .await
    .unwrap_or_else(|e| json!({ "success": false, "error": e.to_string() }));
    Ok(res)
}

#[tauri::command]
pub async fn widget_start_server(
    app: AppHandle,
    state: State<'_, AppState>,
    port: Option<u16>,
) -> Result<Value, String> {
    let p = port.unwrap_or(3737);
    let mut mgr = state.widget_server.lock().await;
    match mgr.start(p).await {
        Ok(info) => {
            let _ = app
                .opener()
                .open_url(format!("http://localhost:{}/widgets", p), None::<&str>);
            Ok(json!({
                "success": true,
                "port": info.get("port"),
                "url": info.get("url"),
            }))
        }
        Err(e) => Ok(json!({ "success": false, "error": e })),
    }
}

#[tauri::command]
pub async fn widget_stop_server(state: State<'_, AppState>) -> Result<Value, String> {
    let mut mgr = state.widget_server.lock().await;
    mgr.stop().await;
    Ok(json!({ "success": true }))
}

#[tauri::command]
pub async fn widget_is_running(state: State<'_, AppState>) -> Result<bool, String> {
    let mgr = state.widget_server.lock().await;
    Ok(mgr.is_running())
}

#[tauri::command]
pub async fn widget_get_url(state: State<'_, AppState>) -> Result<Option<String>, String> {
    let mgr = state.widget_server.lock().await;
    Ok(mgr.server_url())
}

#[tauri::command]
pub async fn widget_update_now_playing(
    state: State<'_, AppState>,
    data: Value,
) -> Result<(), String> {
    let mgr = state.widget_server.lock().await;
    mgr.update_now_playing(data);
    Ok(())
}

#[tauri::command]
pub async fn widget_set_version(
    state: State<'_, AppState>,
    version: String,
) -> Result<Value, String> {
    let mgr = state.widget_server.lock().await;
    mgr.set_app_version(version);
    Ok(json!({ "success": true }))
}

#[tauri::command]
pub async fn clear_all_widgets(state: State<'_, AppState>) -> Result<Value, String> {
    let dir = state.paths.widget_themes_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        if dir.exists() {
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for entry in rd.flatten() {
                    if let Some(name) = entry.file_name().to_str() {
                        if name != "default" {
                            let _ = std::fs::remove_dir_all(entry.path());
                        }
                    }
                }
            }
        }
        json!({ "success": true, "message": "All custom widgets deleted" })
    })
    .await
    .unwrap_or_else(|e| json!({ "success": false, "error": e.to_string() }));
    Ok(res)
}

// ============================================================================
// osu! Overlay Server (tosu!-compatible, independent from Music Widget Server)
// ============================================================================

#[tauri::command]
pub async fn overlay_start_server(
    app: AppHandle,
    state: State<'_, AppState>,
    port: Option<u16>,
) -> Result<Value, String> {
    let p = port.unwrap_or(DEFAULT_OVERLAY_PORT);
    let mut mgr = state.overlay_server.lock().await;
    if mgr.is_running() || is_overlay_port_active(p).await {
        return Ok(json!({
            "success": false,
            "alreadyRunning": true,
            "error": format!("Overlay server is already running on port {}.", p),
        }));
    }
    match mgr.start(p).await {
        Ok(info) => {
            let _ = app
                .opener()
                .open_url(format!("http://localhost:{}/overlays", p), None::<&str>);
            Ok(info)
        }
        Err(e) => Ok(json!({ "success": false, "error": e })),
    }
}

#[tauri::command]
pub async fn overlay_stop_server(state: State<'_, AppState>) -> Result<Value, String> {
    let mut mgr = state.overlay_server.lock().await;
    mgr.stop().await;
    Ok(json!({ "success": true }))
}

#[tauri::command]
pub async fn overlay_get_status(state: State<'_, AppState>) -> Result<Value, String> {
    let (in_app_running, osu_attached, osu_client, port, overlays_dir) = {
        let mgr = state.overlay_server.lock().await;
        (
            mgr.is_running(),
            mgr.is_osu_attached(),
            mgr.attached_client(),
            mgr.port(),
            mgr.overlays_dir().to_string_lossy().to_string(),
        )
    };
    let external_running = if in_app_running {
        false
    } else {
        is_overlay_port_active(port).await
    };
    let running = in_app_running || external_running;
    let url = if running {
        Some(format!("http://localhost:{}", port))
    } else {
        None
    };
    Ok(json!({
        "running": running,
        "managedByApp": in_app_running,
        "externalRunning": external_running,
        "osuAttached": osu_attached,
        "osuClient": osu_client,
        "port": port,
        "url": url,
        "managerUrl": url.as_ref().map(|u| format!("{}/overlays", u)),
        "dashboardUrl": url.as_ref().map(|u| format!("{}/overlays/", u)),
        "overlaysDir": overlays_dir,
    }))
}

#[tauri::command]
pub async fn overlay_list_installed(state: State<'_, AppState>) -> Result<Value, String> {
    let mgr = state.overlay_server.lock().await;
    Ok(json!({
        "success": true,
        "overlays": mgr.list_installed(),
        "overlaysDir": mgr.overlays_dir().to_string_lossy(),
    }))
}

#[tauri::command]
pub async fn overlay_list_remote(state: State<'_, AppState>) -> Result<Value, String> {
    let dir = state.paths.overlays_dir.clone();
    match fetch_remote_tosu_overlays(&dir).await {
        Ok(list) => Ok(json!({ "success": true, "overlays": list })),
        Err(e) => Ok(json!({ "success": false, "error": e })),
    }
}

#[tauri::command]
pub async fn overlay_install_remote(
    state: State<'_, AppState>,
    slug: String,
) -> Result<Value, String> {
    let dir = state.paths.overlays_dir.clone();
    match install_tosu_overlay_from_github(&dir, &slug).await {
        Ok(res) => Ok(res),
        Err(e) => Ok(json!({ "success": false, "error": e })),
    }
}

#[tauri::command]
pub async fn overlay_delete(state: State<'_, AppState>, slug: String) -> Result<Value, String> {
    let mgr = state.overlay_server.lock().await;
    match mgr.delete_overlay(&slug) {
        Ok(()) => Ok(json!({ "success": true })),
        Err(e) => Ok(json!({ "success": false, "error": e })),
    }
}

#[tauri::command]
pub async fn clear_all_overlays(state: State<'_, AppState>) -> Result<Value, String> {
    let dir = state.paths.overlays_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        if dir.exists() {
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for entry in rd.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        let _ = std::fs::remove_dir_all(&path);
                    } else {
                        let _ = std::fs::remove_file(&path);
                    }
                }
            }
        }
        json!({ "success": true, "message": "All overlays deleted" })
    })
    .await
    .unwrap_or_else(|e| json!({ "success": false, "error": e.to_string() }));
    Ok(res)
}

#[tauri::command]
pub fn create_overlay_shortcut() -> Result<Value, String> {
    let exe_path =
        std::env::current_exe().map_err(|e| format!("Failed to locate executable: {}", e))?;
    create_platform_overlay_shortcut(&exe_path)?;
    Ok(json!({ "success": true }))
}

fn create_platform_overlay_shortcut(exe_path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;

        const CREATE_NO_WINDOW: u32 = 0x08000000;
        let exe_str = exe_path.to_string_lossy().replace('\'', "''");
        let dir_str = exe_path
            .parent()
            .ok_or_else(|| "Failed to resolve executable directory".to_string())?
            .to_string_lossy()
            .replace('\'', "''");
        let script = format!(
            "$ErrorActionPreference = 'Stop'; \
             $desk = [Environment]::GetFolderPath('Desktop'); \
             if ([string]::IsNullOrWhiteSpace($desk)) {{ throw 'Desktop folder is unavailable' }}; \
             $ws = New-Object -ComObject WScript.Shell; \
             $overlay = $ws.CreateShortcut((Join-Path $desk 'sosu! overlay.lnk')); \
             $overlay.TargetPath = '{}'; $overlay.Arguments = '--overlay-only'; \
             $overlay.WorkingDirectory = '{}'; $overlay.IconLocation = '{},0'; \
             $overlay.Description = 'sosu! overlay'; $overlay.Save()",
            exe_str, dir_str, exe_str
        );
        let output = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("Failed to run PowerShell: {}", e))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(format!(
                "Failed to create overlay shortcut: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ))
        }
    }
    #[cfg(target_os = "linux")]
    {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| "Could not locate the user's home directory".to_string())?;
        let appimage = std::env::var_os("APPIMAGE").map(PathBuf::from);
        let target = appimage.as_deref().unwrap_or(exe_path);
        let desktop_dir = linux_desktop_dir(&home)
            .ok_or_else(|| "Could not locate the Desktop directory".to_string())?;
        std::fs::create_dir_all(&desktop_dir)
            .map_err(|e| format!("Failed to create Desktop directory: {}", e))?;
        write_linux_launcher(
            &desktop_dir.join("sosu! overlay.desktop"),
            "sosu! overlay",
            target,
            true,
        )
    }
    #[cfg(target_os = "macos")]
    {
        let app_path = exe_path
            .ancestors()
            .find(|path| path.extension().and_then(|ext| ext.to_str()) == Some("app"))
            .ok_or_else(|| "Could not locate the sosu! application bundle".to_string())?;
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| "Could not locate the user's home directory".to_string())?;
        let desktop = home.join("Desktop");
        std::fs::create_dir_all(&desktop)
            .map_err(|e| format!("Failed to create Desktop directory: {}", e))?;
        let destination = desktop.join("sosu! overlay.app");
        if destination.exists() {
            let _ = std::fs::remove_dir_all(&destination);
        }
        create_macos_launcher(&destination, app_path, true)
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        let _ = exe_path;
        Err("Desktop shortcuts are not supported on this platform.".to_string())
    }
}

#[tauri::command]
pub fn ensure_desktop_shortcuts(state: State<'_, AppState>) -> Result<Value, String> {
    if cfg!(debug_assertions) {
        return Ok(json!({ "success": true, "skipped": true }));
    }

    let marker = &state.paths.desktop_shortcuts_marker_file;
    let marker_contents = match std::fs::read_to_string(marker) {
        Ok(contents) => Some(contents),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(format!("Failed to read shortcut status: {}", error)),
    };
    if marker_contents.as_deref() == Some("v2") {
        return Ok(json!({ "success": true, "alreadyCreated": true }));
    }

    let exe_path =
        std::env::current_exe().map_err(|e| format!("Failed to locate executable: {}", e))?;
    create_platform_shortcuts(&exe_path, marker_contents.is_some())?;
    std::fs::write(marker, "v2")
        .map_err(|e| format!("Failed to save shortcut status: {}", e))?;
    Ok(json!({ "success": true }))
}

fn create_platform_shortcuts(exe_path: &Path, migrate_legacy_names: bool) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        create_windows_desktop_shortcuts(exe_path, migrate_legacy_names)
    }
    #[cfg(target_os = "linux")]
    {
        create_linux_desktop_shortcuts(exe_path, migrate_legacy_names)
    }
    #[cfg(target_os = "macos")]
    {
        create_macos_desktop_shortcuts(exe_path, migrate_legacy_names)
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        let _ = exe_path;
        let _ = migrate_legacy_names;
        Err("Desktop shortcuts are not supported on this platform.".to_string())
    }
}

#[cfg(target_os = "windows")]
fn create_windows_desktop_shortcuts(
    exe_path: &Path,
    migrate_legacy_names: bool,
) -> Result<(), String> {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x08000000;
    let exe_str = exe_path.to_string_lossy().replace('\'', "''");
    let dir_str = exe_path
        .parent()
        .ok_or_else(|| "Failed to resolve executable directory".to_string())?
        .to_string_lossy()
        .replace('\'', "''");
    let legacy_cleanup = if migrate_legacy_names {
        "Remove-Item (Join-Path $desk 'SoSu.lnk') -Force -ErrorAction SilentlyContinue; \
         Remove-Item (Join-Path $desk 'SoSu overlay.lnk') -Force -ErrorAction SilentlyContinue; "
    } else {
        ""
    };
    let script = format!(
        "$ErrorActionPreference = 'Stop'; \
         $desk = [Environment]::GetFolderPath('Desktop'); \
         if ([string]::IsNullOrWhiteSpace($desk)) {{ throw 'Desktop folder is unavailable' }}; \
         {} \
         $ws = New-Object -ComObject WScript.Shell; \
         $main = $ws.CreateShortcut((Join-Path $desk 'sosu!.lnk')); \
         $main.TargetPath = '{}'; $main.WorkingDirectory = '{}'; \
         $main.IconLocation = '{},0'; $main.Description = 'sosu!'; $main.Save(); \
         $overlay = $ws.CreateShortcut((Join-Path $desk 'sosu! overlay.lnk')); \
         $overlay.TargetPath = '{}'; $overlay.Arguments = '--overlay-only'; \
         $overlay.WorkingDirectory = '{}'; $overlay.IconLocation = '{},0'; \
         $overlay.Description = 'sosu! overlay'; $overlay.Save()",
        legacy_cleanup, exe_str, dir_str, exe_str, exe_str, dir_str, exe_str
    );
    let output = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Failed to run PowerShell: {}", e))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "Failed to create desktop shortcuts: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

#[cfg(target_os = "linux")]
fn create_linux_desktop_shortcuts(
    exe_path: &Path,
    migrate_legacy_names: bool,
) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "Could not locate the user's home directory".to_string())?;
    let appimage = std::env::var_os("APPIMAGE").map(PathBuf::from);
    let target = appimage.as_deref().unwrap_or(exe_path);
    let applications_dir = home.join(".local").join("share").join("applications");
    std::fs::create_dir_all(&applications_dir)
        .map_err(|e| format!("Failed to create applications menu directory: {}", e))?;

    if migrate_legacy_names {
        for old_launcher in [
            applications_dir.join("SoSu.desktop"),
            applications_dir.join("SoSu overlay.desktop"),
        ] {
            if old_launcher.exists() {
                std::fs::remove_file(&old_launcher).map_err(|e| {
                    format!(
                        "Failed to remove legacy launcher {}: {}",
                        old_launcher.display(),
                        e
                    )
                })?;
            }
        }
    }

    if appimage.is_some() {
        write_linux_launcher(
            &applications_dir.join("sosu.desktop"),
            "sosu!",
            target,
            false,
        )?;
    }
    write_linux_launcher(
        &applications_dir.join("sosu-overlay.desktop"),
        "sosu! overlay",
        target,
        true,
    )?;

    if let Some(desktop_dir) = linux_desktop_dir(&home) {
        std::fs::create_dir_all(&desktop_dir)
            .map_err(|e| format!("Failed to create Desktop directory: {}", e))?;
        if migrate_legacy_names {
            for old_launcher in [
                desktop_dir.join("SoSu.desktop"),
                desktop_dir.join("SoSu overlay.desktop"),
            ] {
                if old_launcher.exists() {
                    std::fs::remove_file(&old_launcher).map_err(|e| {
                        format!(
                            "Failed to remove legacy launcher {}: {}",
                            old_launcher.display(),
                            e
                        )
                    })?;
                }
            }
        }
        write_linux_launcher(&desktop_dir.join("sosu!.desktop"), "sosu!", target, false)?;
        write_linux_launcher(
            &desktop_dir.join("sosu! overlay.desktop"),
            "sosu! overlay",
            target,
            true,
        )?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn linux_desktop_dir(home: &Path) -> Option<PathBuf> {
    if let Ok(output) = std::process::Command::new("xdg-user-dir")
        .arg("DESKTOP")
        .output()
    {
        if output.status.success() {
            let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !path.is_empty() {
                return Some(PathBuf::from(path));
            }
        }
    }
    let fallback = home.join("Desktop");
    fallback.is_dir().then_some(fallback)
}

#[cfg(target_os = "linux")]
fn write_linux_launcher(
    path: &Path,
    name: &str,
    target: &Path,
    overlay: bool,
) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    let mut exec = linux_exec_path(target);
    if overlay {
        exec.push_str(" --overlay-only");
    }
    let contents = format!(
        "[Desktop Entry]\nType=Application\nName={}\nComment=Launch {}\nExec={}\nIcon=com.adivise.sosu\nTerminal=false\nCategories=AudioVideo;Player;Audio;\n",
        name, name, exec
    );
    std::fs::write(path, contents)
        .map_err(|e| format!("Failed to write {}: {}", path.display(), e))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("Failed to set permissions on {}: {}", path.display(), e))
}

#[cfg(target_os = "linux")]
fn linux_exec_path(path: &Path) -> String {
    let escaped = path
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('`', "\\`")
        .replace('$', "\\$")
        .replace('%', "%%");
    format!("\"{}\"", escaped)
}

#[cfg(target_os = "macos")]
fn create_macos_desktop_shortcuts(
    exe_path: &Path,
    migrate_legacy_names: bool,
) -> Result<(), String> {
    let app_path = exe_path
        .ancestors()
        .find(|path| path.extension().and_then(|ext| ext.to_str()) == Some("app"))
        .ok_or_else(|| "Could not locate the sosu! application bundle".to_string())?;
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "Could not locate the user's home directory".to_string())?;
    let desktop = home.join("Desktop");
    std::fs::create_dir_all(&desktop)
        .map_err(|e| format!("Failed to create Desktop directory: {}", e))?;

    if migrate_legacy_names {
        for old_launcher in [
            desktop.join("SoSu.app"),
            desktop.join("SoSu overlay.app"),
        ] {
            if old_launcher.exists() {
                std::fs::remove_dir_all(&old_launcher).map_err(|e| {
                    format!(
                        "Failed to remove legacy launcher {}: {}",
                        old_launcher.display(),
                        e
                    )
                })?;
            }
        }
    }

    create_macos_launcher(&desktop.join("sosu!.app"), app_path, false)?;
    create_macos_launcher(&desktop.join("sosu! overlay.app"), app_path, true)
}

#[cfg(target_os = "macos")]
fn create_macos_launcher(destination: &Path, app_path: &Path, overlay: bool) -> Result<(), String> {
    if destination.exists() {
        return Ok(());
    }
    let source = std::env::temp_dir().join(format!(
        "sosu-shortcut-{}-{}.applescript",
        std::process::id(),
        if overlay { "overlay" } else { "main" }
    ));
    let app_path = app_path
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    let args = if overlay {
        " & \" --args --overlay-only\""
    } else {
        ""
    };
    let script = format!(
        "on run\n  do shell script \"open -a \" & quoted form of \"{}\"{}\nend run\n",
        app_path, args
    );
    std::fs::write(&source, script)
        .map_err(|e| format!("Failed to prepare macOS launcher: {}", e))?;
    let output = std::process::Command::new("osacompile")
        .arg("-o")
        .arg(destination)
        .arg(&source)
        .output()
        .map_err(|e| format!("Failed to build macOS launcher: {}", e));
    let _ = std::fs::remove_file(&source);
    let output = output?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "Failed to build macOS launcher: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

#[tauri::command]
pub fn update_media_controls(state: State<'_, AppState>, payload: Value) -> Value {
    let title = payload.get("title").and_then(|v| v.as_str());
    let artist = payload.get("artist").and_then(|v| v.as_str());
    let album = payload.get("album").and_then(|v| v.as_str());
    let cover_url = payload.get("coverUrl").and_then(|v| v.as_str());
    let duration = payload.get("duration").and_then(|v| v.as_f64());
    let position = payload.get("position").and_then(|v| v.as_f64());
    let is_playing = payload
        .get("isPlaying")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    match state.media_controls.lock() {
        Ok(mut mc) => {
            mc.update(title, artist, album, cover_url, duration, position, is_playing);
            json!({ "success": true })
        }
        Err(e) => json!({ "success": false, "error": e.to_string() }),
    }
}

#[tauri::command]
pub async fn check_for_updates(app: AppHandle) -> Value {
    let updater = match app.updater() {
        Ok(u) => u,
        Err(e) => return json!({ "available": false, "error": e.to_string() }),
    };
    match updater.check().await {
        Ok(Some(update)) => json!({
            "available": true,
            "version": update.version,
            "currentVersion": update.current_version,
            "body": update.body,
        }),
        Ok(None) => json!({ "available": false }),
        Err(e) => json!({ "available": false, "error": e.to_string() }),
    }
}

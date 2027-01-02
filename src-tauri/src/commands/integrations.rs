use serde_json::{json, Value};
use std::path::Path;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::path::PathBuf;
use tauri::State;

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
pub fn ensure_desktop_shortcuts(state: State<'_, AppState>) -> Result<Value, String> {
    if cfg!(debug_assertions) {
        return Ok(json!({ "success": true, "skipped": true }));
    }

    let marker = &state.paths.desktop_shortcuts_marker_file;
    if marker.exists() {
        return Ok(json!({ "success": true, "alreadyCreated": true }));
    }

    let exe_path =
        std::env::current_exe().map_err(|e| format!("Failed to locate executable: {}", e))?;
    create_platform_shortcuts(&exe_path)?;
    std::fs::write(marker, "created")
        .map_err(|e| format!("Failed to save shortcut status: {}", e))?;
    Ok(json!({ "success": true }))
}

fn create_platform_shortcuts(exe_path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        create_windows_desktop_shortcuts(exe_path)
    }
    #[cfg(target_os = "linux")]
    {
        create_linux_desktop_shortcuts(exe_path)
    }
    #[cfg(target_os = "macos")]
    {
        create_macos_desktop_shortcuts(exe_path)
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        let _ = exe_path;
        Err("Desktop shortcuts are not supported on this platform.".to_string())
    }
}

#[cfg(target_os = "windows")]
fn create_windows_desktop_shortcuts(exe_path: &Path) -> Result<(), String> {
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
         $main = $ws.CreateShortcut((Join-Path $desk 'sosu!.lnk')); \
         $main.TargetPath = '{}'; $main.WorkingDirectory = '{}'; \
         $main.IconLocation = '{},0'; $main.Description = 'sosu!'; $main.Save()",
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
            "Failed to create desktop shortcuts: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

#[cfg(target_os = "linux")]
fn create_linux_desktop_shortcuts(exe_path: &Path) -> Result<(), String> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "Could not locate the user's home directory".to_string())?;
    let appimage = std::env::var_os("APPIMAGE").map(PathBuf::from);
    let target = appimage.as_deref().unwrap_or(exe_path);

    if appimage.is_some() {
        let applications_dir = home.join(".local").join("share").join("applications");
        std::fs::create_dir_all(&applications_dir)
            .map_err(|e| format!("Failed to create applications menu directory: {}", e))?;
        write_linux_launcher(&applications_dir.join("sosu.desktop"), "sosu!", target)?;
    }

    if let Some(desktop_dir) = linux_desktop_dir(&home) {
        std::fs::create_dir_all(&desktop_dir)
            .map_err(|e| format!("Failed to create Desktop directory: {}", e))?;
        write_linux_launcher(&desktop_dir.join("sosu!.desktop"), "sosu!", target)?;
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
fn write_linux_launcher(path: &Path, name: &str, target: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    let exec = linux_exec_path(target);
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
fn create_macos_desktop_shortcuts(exe_path: &Path) -> Result<(), String> {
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

    create_macos_launcher(&desktop.join("sosu!.app"), app_path)
}

#[cfg(target_os = "macos")]
fn create_macos_launcher(destination: &Path, app_path: &Path) -> Result<(), String> {
    if destination.exists() {
        return Ok(());
    }
    let source = std::env::temp_dir().join(format!(
        "sosu-shortcut-{}-main.applescript",
        std::process::id()
    ));
    let app_path = app_path
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    let script = format!(
        "on run\n  do shell script \"open -a \" & quoted form of \"{}\"\nend run\n",
        app_path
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

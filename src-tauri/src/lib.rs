mod commands;
mod protocol;
mod services;
mod state;

use std::sync::atomic::Ordering;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager};

use crate::state::AppState;

fn setup_tray(app: &tauri::App) -> tauri::Result<()> {
    let show_item = MenuItem::with_id(app, "show", "Show App", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show_item, &quit_item])?;

    let mut builder = TrayIconBuilder::new()
        .tooltip("sosu!")
        .menu(&menu)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.set_focus();
                }
            }
            "quit" => {
                let state = app.state::<AppState>();
                state.is_quitting.store(true, Ordering::SeqCst);
                if let Ok(mut d) = state.discord.lock() {
                    d.destroy();
                }
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                if let Some(w) = app.get_webview_window("main") {
                    if w.is_visible().unwrap_or(false) {
                        let _ = w.hide();
                    } else {
                        let _ = w.show();
                        let _ = w.set_focus();
                    }
                }
            }
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }
    builder.build(app)?;
    Ok(())
}

fn resolve_writable_data_dir(base_dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let data_dir = base_dir.join("data");
    std::fs::create_dir_all(&data_dir).ok()?;
    let probe = data_dir.join(".write_test");
    std::fs::write(&probe, b"ok").ok()?;
    let _ = std::fs::remove_file(&probe);
    Some(data_dir)
}

fn resolve_install_data_dir() -> Option<std::path::PathBuf> {
    let exe_path = std::env::current_exe().ok()?;
    let exe_dir = exe_path.parent()?;
    resolve_writable_data_dir(exe_dir)
}

fn resolve_app_data_dir(app: &tauri::App) -> std::path::PathBuf {
    if let Some(install_dir) = resolve_install_data_dir() {
        return install_dir;
    }
    app.path()
        .app_data_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("sosu"))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .register_asynchronous_uri_scheme_protocol("osu", |ctx, request, responder| {
            let thumbs_dir = ctx
                .app_handle()
                .state::<AppState>()
                .paths
                .thumbs_dir
                .clone();
            tauri::async_runtime::spawn_blocking(move || {
                let resp = protocol::handle_osu_protocol(request, &thumbs_dir);
                responder.respond(resp);
            });
        })
        .setup(|app| {
            let app_data_dir = resolve_app_data_dir(app);
            app.manage(AppState::new(app_data_dir));

            // Initialize OS media keys & SMTC/Now Playing overlay
            if let Ok(mut mc) = app.state::<AppState>().media_controls.lock() {
                mc.init(app.handle());
            }

            let _ = setup_tray(app);

            // Silently check for module update availability in the background (without auto-installing)
            let app_handle_modules = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let state = app_handle_modules.state::<AppState>();
                let _ = state.module_manager.check_updates_only(None).await;
            });

            // Check for app updates on startup and ask the user before downloading/installing
            if !cfg!(debug_assertions) {
                let app_handle_updater = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
                    use tauri_plugin_updater::UpdaterExt;
                    if let Ok(updater) = app_handle_updater.updater() {
                        if let Ok(Some(update)) = updater.check().await {
                            let msg = format!(
                                "A new version of sosu! (v{}) is available (current: v{}).\n\nDownload and install now?",
                                update.version, update.current_version
                            );
                            let (tx, rx) = tokio::sync::oneshot::channel();
                            app_handle_updater
                                .dialog()
                                .message(msg)
                                .title("Update Available")
                                .kind(MessageDialogKind::Info)
                                .buttons(MessageDialogButtons::OkCancelCustom(
                                    "Update".to_string(),
                                    "Cancel".to_string(),
                                ))
                                .show(move |confirmed| {
                                    let _ = tx.send(confirmed);
                                });
                            if rx.await.unwrap_or(false)
                                && update.download_and_install(|_, _| {}, || {}).await.is_ok()
                            {
                                app_handle_updater
                                    .state::<AppState>()
                                    .is_quitting
                                    .store(true, Ordering::SeqCst);
                                app_handle_updater.restart();
                            }
                        }
                    }
                });
            }

            if let Some(main_win) = app.get_webview_window("main") {
                let app_handle = app.handle().clone();
                main_win.on_window_event(move |event| {
                    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                        let state = app_handle.state::<AppState>();
                        if !state.is_quitting.load(Ordering::SeqCst) {
                            api.prevent_close();
                            if let Some(w) = app_handle.get_webview_window("main") {
                                let _ = w.emit("app-close-requested", ());
                            }
                        }
                    }
                });
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            // Scan & Folder Watcher
            commands::scan::detect_osu_folders,
            commands::scan::select_osu_folder,
            commands::scan::scan_osu_folder,
            commands::scan::watch_osu_folder,
            // Data & Persistence
            commands::data::append_log,
            commands::data::get_user_data,
            commands::data::save_user_data,
            commands::data::get_songs_cache,
            commands::data::save_songs_cache,
            commands::data::search_songs_cache,
            commands::data::get_all_artists,
            commands::data::get_filter_stats,
            commands::data::get_playlists,
            commands::data::save_playlist,
            commands::data::delete_playlist,
            commands::data::import_osu_collections,
            commands::data::get_song_difficulties,
            // Profiles
            commands::profile::profile_save,
            commands::profile::profile_load,
            commands::profile::profile_delete,
            commands::profile::profile_list,
            // Window & App
            commands::window::window_set_title,
            commands::window::app_minimize_to_tray,
            commands::window::app_quit,
            commands::window::app_full_reset,
            commands::window::open_path,
            commands::window::open_external,
            // Modules
            commands::modules::modules_list,
            commands::modules::module_install,
            commands::modules::module_install_repo,
            commands::modules::module_list_releases,
            commands::modules::module_check_updates,
            commands::modules::module_invoke_action,
            commands::modules::module_update_playback_state,
            commands::modules::module_open_dir,
            commands::modules::module_uninstall,
            commands::modules::module_service_start,
            commands::modules::module_service_stop,
            commands::modules::module_service_status,
            // Integrations (Discord + Media Controls + Updater + Shortcuts)
            commands::integrations::set_rich_presence,
            commands::integrations::update_media_controls,
            commands::integrations::ensure_desktop_shortcuts,
        ])
        .run(tauri::generate_context!())
        .expect("error while running sosu tauri application");
}

#[cfg(test)]
mod data_dir_tests {
    use super::resolve_writable_data_dir;

    #[test]
    fn creates_data_directory_next_to_install_path() {
        let base = std::env::temp_dir().join(format!(
            "sosu-data-dir-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let resolved = resolve_writable_data_dir(&base).expect("install dir should be writable");
        assert_eq!(resolved, base.join("data"));
        assert!(resolved.is_dir());
        assert!(!resolved.join(".write_test").exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}

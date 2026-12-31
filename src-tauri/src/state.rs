use serde_json::Value;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, RwLock};

use crate::services::cache_db::CacheDb;
use crate::services::discord::DiscordService;
use crate::services::folder_watcher::FolderWatcherService;
use crate::services::media_controls::MediaControlsService;
use crate::services::overlay_server::OverlayServerManager;
use crate::services::widget_server::WidgetServerManager;

#[derive(Clone, Debug)]
pub struct AppPaths {
    pub user_data_file: PathBuf,
    pub songs_cache_file: PathBuf,
    pub songs_cache_db_file: PathBuf,
    pub thumbs_dir: PathBuf,
    pub widget_themes_dir: PathBuf,
    pub overlays_dir: PathBuf,
    pub profiles_dir: PathBuf,
    pub preview_data_file: PathBuf,
    pub playlists_dir: PathBuf,
    pub logs_file: PathBuf,
    pub desktop_shortcuts_marker_file: PathBuf,
}

impl AppPaths {
    pub fn new(user_data_dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&user_data_dir);
        let playlists_dir = user_data_dir.join("sosu-playlists");
        let _ = std::fs::create_dir_all(&playlists_dir);
        let thumbs_dir = user_data_dir.join("sosu-thumbs");
        let _ = std::fs::create_dir_all(&thumbs_dir);
        Self {
            user_data_file: user_data_dir.join("sosu-player-datas.json"),
            songs_cache_file: user_data_dir.join("sosu-caches.json"),
            songs_cache_db_file: user_data_dir.join("sosu-cache.db"),
            thumbs_dir,
            widget_themes_dir: user_data_dir.join("sosu-widgets"),
            overlays_dir: user_data_dir.join("sosu-overlays"),
            profiles_dir: user_data_dir.join("sosu-profiles"),
            preview_data_file: user_data_dir.join("sosu-preview-datas.json"),
            playlists_dir,
            logs_file: user_data_dir.join("sosu-logs.txt"),
            desktop_shortcuts_marker_file: user_data_dir.join("desktop-shortcuts-created"),
        }
    }
}

pub struct AppState {
    pub paths: AppPaths,
    pub is_quitting: AtomicBool,
    pub beatmap_data: RwLock<Option<Value>>,
    pub beatmap_theme: RwLock<Option<Value>>,
    pub mini_player_state: RwLock<Option<Value>>,
    pub cache_db: Arc<CacheDb>,
    pub discord: Arc<Mutex<DiscordService>>,
    pub media_controls: Mutex<MediaControlsService>,
    pub folder_watcher: Mutex<FolderWatcherService>,
    pub widget_server: tokio::sync::Mutex<WidgetServerManager>,
    pub overlay_server: tokio::sync::Mutex<OverlayServerManager>,
}

impl AppState {
    pub fn new(user_data_dir: PathBuf) -> Self {
        let paths = AppPaths::new(user_data_dir);
        // Start fresh log file each run, matching Electron behavior
        let _ = std::fs::write(&paths.logs_file, "");
        let widget_themes_dir = paths.widget_themes_dir.clone();
        let overlays_dir = paths.overlays_dir.clone();
        let cache_db = Arc::new(CacheDb::new(
            paths.songs_cache_db_file.clone(),
            &paths.songs_cache_file,
        ));
        Self {
            paths,
            is_quitting: AtomicBool::new(false),
            beatmap_data: RwLock::new(None),
            beatmap_theme: RwLock::new(None),
            mini_player_state: RwLock::new(None),
            cache_db,
            discord: Arc::new(Mutex::new(DiscordService::new())),
            media_controls: Mutex::new(MediaControlsService::new()),
            folder_watcher: Mutex::new(FolderWatcherService::new()),
            widget_server: tokio::sync::Mutex::new(WidgetServerManager::new(widget_themes_dir)),
            overlay_server: tokio::sync::Mutex::new(OverlayServerManager::new(overlays_dir)),
        }
    }
}

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use crate::services::cache_db::CacheDb;
use crate::services::discord::DiscordService;
use crate::services::folder_watcher::FolderWatcherService;
use crate::services::media_controls::MediaControlsService;
use crate::services::module_manager::ModuleManager;
use crate::services::module_server::ModuleServerManager;

#[derive(Clone, Debug)]
pub struct AppPaths {
    pub user_data_file: PathBuf,
    pub songs_cache_db_file: PathBuf,
    pub thumbs_dir: PathBuf,
    pub modules_dir: PathBuf,
    pub module_data_dir: PathBuf,
    pub profiles_dir: PathBuf,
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
        let modules_dir = user_data_dir.join("modules");
        let _ = std::fs::create_dir_all(&modules_dir);
        let module_data_dir = user_data_dir.join("module-data");
        let _ = std::fs::create_dir_all(&module_data_dir);
        Self {
            user_data_file: user_data_dir.join("sosu-player-datas.json"),
            songs_cache_db_file: user_data_dir.join("sosu-cache.db"),
            thumbs_dir,
            modules_dir,
            module_data_dir,
            profiles_dir: user_data_dir.join("sosu-profiles"),
            playlists_dir,
            logs_file: user_data_dir.join("sosu-logs.txt"),
            desktop_shortcuts_marker_file: user_data_dir.join("desktop-shortcuts-created"),
        }
    }
}

pub struct AppState {
    pub paths: AppPaths,
    pub is_quitting: AtomicBool,
    pub cache_db: Arc<CacheDb>,
    pub discord: Arc<Mutex<DiscordService>>,
    pub media_controls: Mutex<MediaControlsService>,
    pub folder_watcher: Mutex<FolderWatcherService>,
    pub module_manager: Arc<ModuleManager>,
    pub module_server: tokio::sync::Mutex<ModuleServerManager>,
}

impl AppState {
    pub fn new(user_data_dir: PathBuf) -> Self {
        let paths = AppPaths::new(user_data_dir);
        // Start a fresh log file each run.
        let _ = std::fs::write(&paths.logs_file, "");
        let module_manager = Arc::new(ModuleManager::new(paths.modules_dir.clone()));
        let preview_dir = module_manager.install_dir("sosu-preview");
        let modules_dir = paths.modules_dir.clone();
        let module_data_dir = paths.module_data_dir.clone();
        let cache_db = Arc::new(CacheDb::new(paths.songs_cache_db_file.clone()));
        Self {
            paths,
            is_quitting: AtomicBool::new(false),
            cache_db,
            discord: Arc::new(Mutex::new(DiscordService::new())),
            media_controls: Mutex::new(MediaControlsService::new()),
            folder_watcher: Mutex::new(FolderWatcherService::new()),
            module_manager: module_manager.clone(),
            module_server: tokio::sync::Mutex::new(ModuleServerManager::new(
                preview_dir,
                modules_dir,
                module_data_dir,
                module_manager,
            )),
        }
    }
}

import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';

const isTauri = () => typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

function createEventTracker() {
  const registry = new Map();

  const subscribe = (eventName, callback) => {
    if (!registry.has(eventName)) {
      registry.set(eventName, []);
    }
    const entry = { cancelled: false, unlisten: null };
    registry.get(eventName).push(entry);

    listen(eventName, (event) => {
      if (!entry.cancelled) {
        callback(event.payload);
      }
    }).then((unlistenFn) => {
      if (entry.cancelled) {
        unlistenFn();
      } else {
        entry.unlisten = unlistenFn;
      }
    }).catch(() => {});
  };

  const removeAll = (eventName) => {
    const entries = registry.get(eventName);
    if (!entries) return;
    for (const entry of entries) {
      entry.cancelled = true;
      if (entry.unlisten) {
        try { entry.unlisten(); } catch (_) {}
      }
    }
    registry.delete(eventName);
  };

  return { subscribe, removeAll };
}

export function installTauriBridge() {
  if (typeof window === 'undefined') return;
  if (window.electronAPI) return;
  if (!isTauri()) return;

  const events = createEventTracker();

  window.electronAPI = {
    // Folder & Scanning
    detectOsuFolders: () => invoke('detect_osu_folders'),
    selectOsuFolder: () => invoke('select_osu_folder'),
    scanOsuFolder: (folderPath, forceRescan = false, scanAllMaps = false) =>
      invoke('scan_osu_folder', { folderPath, forceRescan, scanAllMaps }),
    watchOsuFolder: (folderPath) => invoke('watch_osu_folder', { folderPath }),
    onSongsFolderChanged: (callback) => events.subscribe('songs-folder-changed', callback),
    removeSongsFolderChangedListener: () => events.removeAll('songs-folder-changed'),

    // Modules
    modulesList: () => invoke('modules_list'),
    moduleInstall: (moduleId, version = null) => invoke('module_install', { moduleId, version }),
    moduleInstallRepo: (repo, version = null) => invoke('module_install_repo', { repo, version }),
    moduleListReleases: (moduleId, forceRefresh = false) =>
      invoke('module_list_releases', { moduleId, forceRefresh }),
    moduleCheckUpdates: (moduleId = null) => invoke('module_check_updates', { moduleId }),
    moduleInvokeAction: (moduleId, actionId, context = null) =>
      invoke('module_invoke_action', { moduleId, actionId, context }),
    moduleUpdatePlaybackState: (payload) =>
      invoke('module_update_playback_state', { payload: payload ?? {} }).catch(() => {}),
    moduleOpenDir: () => invoke('module_open_dir'),
    moduleUninstall: (moduleId) => invoke('module_uninstall', { moduleId }),
    moduleServiceStart: (moduleId, port = null) => invoke('module_service_start', { moduleId, port }),
    moduleServiceStop: (moduleId) => invoke('module_service_stop', { moduleId }),
    moduleServiceStatus: (moduleId) => invoke('module_service_status', { moduleId }),
    onModuleProgress: (callback) => events.subscribe('sosu-module-progress', callback),
    removeModuleProgressListener: () => events.removeAll('sosu-module-progress'),
    onModuleWindowClosed: (callback) => events.subscribe('module-window-closed', callback),
    removeModuleWindowClosedListener: () => events.removeAll('module-window-closed'),
    onModulePlaybackControl: (callback) => events.subscribe('module-playback-control', callback),
    removeModulePlaybackControlListener: () => events.removeAll('module-playback-control'),

    // Song Difficulties
    getSongDifficulties: (folderPath, osuFiles) =>
      invoke('get_song_difficulties', { folderPath, osuFiles }),

    // Window & App Controls
    windowSetTitle: (title) => invoke('window_set_title', { title }),
    appMinimizeToTray: () => invoke('app_minimize_to_tray'),
    appQuit: () => invoke('app_quit'),
    appFullReset: () => invoke('app_full_reset'),
    ensureDesktopShortcuts: () => invoke('ensure_desktop_shortcuts'),
    onAppCloseRequested: (callback) => events.subscribe('app-close-requested', callback),
    removeAppCloseRequestedListener: () => events.removeAll('app-close-requested'),
    onScanProgress: (callback) => events.subscribe('scan-progress', callback),
    removeScanProgressListener: () => events.removeAll('scan-progress'),

    // Persistence
    getUserData: () => invoke('get_user_data'),
    saveUserData: (data) => invoke('save_user_data', { data }),
    getSongsCache: () => invoke('get_songs_cache'),
    saveSongsCache: (cache) => invoke('save_songs_cache', { cache }),
    searchSongsCache: (folderPath, query, limit = 200) =>
      invoke('search_songs_cache', { folderPath, query, limit }),
    getAllArtists: (folderPath) => invoke('get_all_artists', { folderPath }),
    getFilterStats: ({
      folderPath,
      minDuration = 0,
      hiddenArtists = [],
      nameFilter = '',
      nameFilterMode = 'contains',
      dedupeTitles = false,
    }) =>
      invoke('get_filter_stats', {
        folderPath,
        minDuration,
        hiddenArtists,
        nameFilter,
        nameFilterMode,
        dedupeTitles,
      }),

    // Playlists
    getPlaylists: () => invoke('get_playlists'),
    savePlaylist: (playlist) => invoke('save_playlist', { playlist }),
    deletePlaylist: (playlistId) => invoke('delete_playlist', { playlistId }),
    importOsuCollections: (folderPath) =>
      invoke('import_osu_collections', { folderPath: folderPath ?? null }),

    // Profiles
    profileSave: (profileName, profileData) =>
      invoke('profile_save', { profileName, profileData }),
    profileLoad: (profileName) => invoke('profile_load', { profileName }),
    profileDelete: (profileName) => invoke('profile_delete', { profileName }),
    profileList: () => invoke('profile_list'),

    // Integrations
    setDiscordRichPresence: (enabled, presenceData) =>
      invoke('set_rich_presence', { enabled, presenceData: presenceData ?? null }),
    updateMediaControls: (payload) =>
      invoke('update_media_controls', { payload: payload ?? {} }).catch(() => {}),
    onMediaControl: (callback) => events.subscribe('media-control', callback),
    removeMediaControlListener: () => events.removeAll('media-control'),
    openExternal: (url) => invoke('open_external', { url }),
    openPath: (targetPath) => invoke('open_path', { targetPath }),

    // Logging
    appendLog: (msg) => invoke('append_log', { msg }),
  };

  // Mirror renderer console output to sosu-logs.txt.
  try {
    const origLog = console.log.bind(console);
    const origWarn = console.warn.bind(console);
    const origError = console.error.bind(console);
    const send = (level, args) => {
      try {
        const text = args
          .map((a) => {
            if (typeof a === 'object' && a !== null) {
              try {
                return JSON.stringify(a);
              } catch {
                return String(a);
              }
            }
            return String(a);
          })
          .join(' ');
        invoke('append_log', { msg: `[${level}] ${text}` }).catch(() => {});
      } catch (_) {}
    };
    console.log = (...args) => { origLog(...args); send('LOG', args); };
    console.warn = (...args) => { origWarn(...args); send('WARN', args); };
    console.error = (...args) => { origError(...args); send('ERROR', args); };
  } catch (_) {}
}

installTauriBridge();

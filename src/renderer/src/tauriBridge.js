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
    unwatchOsuFolder: () => invoke('unwatch_osu_folder'),
    onSongsFolderChanged: (callback) => events.subscribe('songs-folder-changed', callback),
    removeSongsFolderChangedListener: () => events.removeAll('songs-folder-changed'),
    readFile: (filePath) => invoke('read_file', { filePath }),

    // Beatmap Preview Window
    openBeatmapPlayer: (folderPath) => invoke('open_beatmap_player', { folderPath }),
    requestBeatmapData: () => invoke('get_beatmap_data'),
    onBeatmapData: (callback) => events.subscribe('beatmap-data', callback),
    previewLoadDifficulty: (folderPath, osuFilename) =>
      invoke('preview_load_difficulty', { folderPath, osuFilename }),
    getSongDifficulties: (folderPath, osuFiles) =>
      invoke('get_song_difficulties', { folderPath, osuFiles }),
    updateBeatmapPlayerTheme: (themeVars) => {
      invoke('update_beatmap_player_theme', { themeVars }).catch(() => {});
    },
    getBeatmapPlayerTheme: () => invoke('get_beatmap_player_theme'),
    onThemeUpdate: (callback) => events.subscribe('update-theme', callback),
    onBeatmapPlayerClosed: (callback) => events.subscribe('beatmap-player-closed', callback),
    removeBeatmapPlayerClosedListener: () => events.removeAll('beatmap-player-closed'),

    // Window & App Controls
    windowMinimize: () => invoke('window_minimize'),
    windowMaximize: () => invoke('window_maximize'),
    windowClose: () => invoke('window_close'),
    windowSetTitle: (title) => invoke('window_set_title', { title }),
    appMinimizeToTray: () => invoke('app_minimize_to_tray'),
    appQuit: () => invoke('app_quit'),
    appRestart: () => invoke('app_restart'),
    appFullReset: () => invoke('app_full_reset'),
    ensureDesktopShortcuts: () => invoke('ensure_desktop_shortcuts'),
    createOverlayShortcut: () => invoke('create_overlay_shortcut'),
    onAppCloseRequested: (callback) => events.subscribe('app-close-requested', callback),
    removeAppCloseRequestedListener: () => events.removeAll('app-close-requested'),
    onScanProgress: (callback) => events.subscribe('scan-progress', callback),
    removeScanProgressListener: () => events.removeAll('scan-progress'),

    // Persistence
    getUserData: () => invoke('get_user_data'),
    saveUserData: (data) => invoke('save_user_data', { data }),
    getPreviewData: () => invoke('get_preview_data'),
    savePreviewData: (data) => invoke('save_preview_data', { data }),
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

    // Mini Player (Always-on-Top)
    openMiniPlayer: () => invoke('open_mini_player'),
    closeMiniPlayer: () => invoke('close_mini_player'),
    updateMiniPlayerState: (payload) =>
      invoke('update_mini_player_state', { payload: payload ?? {} }).catch(() => {}),
    getMiniPlayerState: () => invoke('get_mini_player_state'),
    miniPlayerControl: (action) => invoke('mini_player_control', { action }).catch(() => {}),
    onMiniPlayerState: (callback) => events.subscribe('mini-player-state', callback),
    removeMiniPlayerStateListener: () => events.removeAll('mini-player-state'),
    onMiniPlayerControl: (callback) => events.subscribe('mini-player-control', callback),
    removeMiniPlayerControlListener: () => events.removeAll('mini-player-control'),
    onMiniPlayerClosed: (callback) => events.subscribe('mini-player-closed', callback),
    removeMiniPlayerClosedListener: () => events.removeAll('mini-player-closed'),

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
    checkForUpdates: () => invoke('check_for_updates'),
    openExternal: (url) => invoke('open_external', { url }),
    openPath: (targetPath) => invoke('open_path', { targetPath }),

    // Widget Server
    widgetStartServer: (port = 3737) => invoke('widget_start_server', { port }),
    widgetStopServer: () => invoke('widget_stop_server'),
    widgetIsRunning: () => invoke('widget_is_running'),
    widgetGetUrl: () => invoke('widget_get_url'),
    widgetUpdateNowPlaying: (data) => {
      invoke('widget_update_now_playing', { data: data ?? null }).catch(() => {});
    },
    widgetSetVersion: (version) => invoke('widget_set_version', { version }),
    clearAllWidgets: () => invoke('clear_all_widgets'),

    // osu! Overlay Server (tosu!-compatible, independent from Widget Server)
    overlayStartServer: (port = 24050) => invoke('overlay_start_server', { port }),
    overlayStopServer: () => invoke('overlay_stop_server'),
    overlayGetStatus: () => invoke('overlay_get_status'),
    overlayListInstalled: () => invoke('overlay_list_installed'),
    overlayListRemote: () => invoke('overlay_list_remote'),
    overlayInstallRemote: (slug) => invoke('overlay_install_remote', { slug }),
    overlayDelete: (slug) => invoke('overlay_delete', { slug }),
    clearAllOverlays: () => invoke('clear_all_overlays'),

    // Logging
    appendLog: (msg) => invoke('append_log', { msg }),
  };

  // Mirror renderer console output to sosu-logs.txt, matching preload.js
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

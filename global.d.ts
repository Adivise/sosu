declare global {
  interface Window {
    electronAPI: {
      // Folder and Cache APIs
      selectOsuFolder: () => Promise<string | null>;
      scanOsuFolder: (folderPath: string, forceScan: boolean, scanAllMaps: boolean) => Promise<any>;
      getSongsCache: () => Promise<any>;
      saveSongsCache: (cache: any) => Promise<void>;
      
      // Preview / beatmap player APIs
      openBeatmapPlayer: (folderPath: string) => Promise<{ success: boolean; error?: string }>;
      requestBeatmapData: () => Promise<any>;
      onBeatmapData: (callback: (data: any) => void) => void;
      onBeatmapPlayerClosed: (callback: () => void) => void;
      removeBeatmapPlayerClosedListener: () => void;
      updateBeatmapPlayerTheme: (themeVars: any) => void;
      onThemeUpdate: (callback: (vars: any) => void) => void;
      getBeatmapPlayerTheme: () => Promise<any>;

      // User Data APIs
      getUserData: () => Promise<any>;
      saveUserData: (data: any) => Promise<void>;
      // Playlist persistence (one file per playlist inside sosu-playlists folder)
      getPlaylists: () => Promise<any[]>;
      savePlaylist: (playlist: any) => Promise<any>;
      deletePlaylist: (playlistId: string) => Promise<any>;
      // logging API (renderer -> main)
      appendLog: (msg: string) => Promise<any>;
      // Preview-specific persistence (beatmap preview settings)
      getPreviewData: () => Promise<any>;
      savePreviewData: (data: any) => Promise<any>;
      // Preview difficulty switching
      previewLoadDifficulty: (folderPath: string, osuFilename: string) => Promise<any>;
      // Get all difficulties from a song folder
      getSongDifficulties: (folderPath: string, osuFiles: Array<{name: string, path: string}>) => Promise<{success: boolean, difficulties?: Array<any>, error?: string}>;
      
      // Window Control APIs
      windowMinimize: () => void;
      windowMaximize: () => void;
      windowClose: () => void;
      windowSetTitle: (title: string) => Promise<{ success: boolean }>;
      appRestart: () => void;
      
      // Discord and Rich Presence APIs
      setDiscordRichPresence: (enabled: boolean, presenceData: any) => Promise<void>;
      
      // Widget Server APIs
      widgetStartServer: (port: number) => Promise<any>;
      widgetStopServer: () => Promise<void>;
      widgetIsRunning: () => Promise<boolean>;
      widgetGetUrl: () => Promise<string>;
      widgetUpdateNowPlaying: (data: any) => void;
      widgetSetVersion: (version: string) => Promise<any>;
      clearAllWidgets: () => Promise<{ success: boolean; message?: string; error?: string }>;
      
      // osu! Overlay Server APIs (tosu!-compatible)
      overlayStartServer: (port?: number) => Promise<any>;
      overlayStopServer: () => Promise<any>;
      overlayGetStatus: () => Promise<{ running: boolean; osuAttached: boolean; port: number; url: string | null; dashboardUrl: string | null; overlaysDir: string }>;
      overlayListInstalled: () => Promise<{ success: boolean; overlays: any[]; overlaysDir: string }>;
      overlayListRemote: () => Promise<{ success: boolean; overlays?: any[]; error?: string }>;
      overlayInstallRemote: (slug: string) => Promise<{ success: boolean; slug?: string; files?: number; error?: string }>;
      overlayDelete: (slug: string) => Promise<{ success: boolean; error?: string }>;
      
      // External APIs
      openExternal: (url: string) => Promise<void>;
      openPath: (path: string) => Promise<void>;
      
      // Profile Management APIs
      profileSave: (profileName: string, profileData: any) => Promise<any>;
      profileLoad: (profileName: string) => Promise<any>;
      profileDelete: (profileName: string) => Promise<any>;
      profileList: () => Promise<string[]>;
      
      // Event Listeners
      onScanProgress: (callback: (progress: any) => void) => void;
      removeScanProgressListener: () => void;
      onAppCloseRequested: (callback: (event: any) => void) => void;
      removeAppCloseRequestedListener: () => void;
    };
  }
}

export {};

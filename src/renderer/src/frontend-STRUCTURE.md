## sosu renderer structure

- **Entry points**
  - `src/renderer/src/index.jsx`: bootstraps the main app window and renders `App`.

- **Core composition**
  - `src/renderer/src/App.jsx`: main orchestrator; wires IPC, scanning, playback, playlists, settings, installed module actions, and passes state/handlers down to UI components.
  - Layout components live under `src/renderer/src/components/`:
    - High-level layout: `Sidebar`, `MainContent`, `PlayerBar`, `LoadingScreen`.
    - Song list & item UI: `SongList`, `SongItem`, `ContextMenu`, `SongDetailsModal`.
    - Playlists & menus: `PlaylistMenu`, `CreatePlaylistModal`.
    - Settings: `SettingsModal` plus tabs in `components/settings/` (`GeneralSettingsTab`, `AppearanceSettingsTab`, `FiltersSettingsTab`, `DataSettingsTab`, `IntegrationsSettingsTab`, `ModulesSettingsTab`, `ResetSettingsTab`).
    - Misc UI: `SearchBar`/`SearchSuggestions`, `CloseConfirmDialog`, `EQModal`, `MiniVUWaveform`, `VUPanel`.

- **Modules**
  - Optional features (such as `sosu-preview`) are installed on demand into `<data>/modules/<id>/` and managed from `components/settings/ModulesSettingsTab.jsx`.
  - `utils/moduleApi.js`: frontend helpers (`getSurfaceActions`, `notifyModulesChanged`) for resolving module-declared UI actions.
  - See `MODULES_API.md` at the repository root for the full Modules API specification.

- **State and logic helpers**
  - Hooks:
    - `hooks/useSongs.js`: manages library scanning, caching, and playback-related song state.
    - `hooks/useLocalStorageState.js`: persistent state backed by `localStorage`.
    - `components/useAudioEqualizer.js`: audio EQ setup and control for `PlayerBar`.
  - Handlers (imperative logic grouped by concern) under `src/renderer/src/handlers/`:
    - `playbackHandlers.js`: play/pause/seek, queue and now-playing behavior.
    - `playlistHandlers.js`: playlist CRUD and interactions.
    - `viewHandlers.js`: UI view switching, filters, and layout-related actions.
    - `windowHandlers.js`: window-level actions (close, minimize, etc.).
    - `eventHandlers.js`: global/event wiring helpers.
    - `saveHandlers.js`: saving user data and settings.
    - `profileHandlers.js`: profile-related flows.
    - `resetAppToDefaults.js`: reset/clear app data.
    - `discordWidgetHandlers.js`: Discord/OBS widget-related actions.

- **Shared utilities**
  - `utils/songFilters.js`: song filtering logic (search, duration, etc.).
  - `utils/mediaUrl.js`: local `osu://` protocol URL helpers.
  - `utils/colorUtils.js`: color math and helpers (e.g., `adjustBrightness`, `getContrastColor`).
  - `utils/userDataSave.js`: persistence helpers for user data.
  - `utils/playbackHelpers.js`: small helpers around playback state.
  - `version.js`: central place for app/version info used in the UI.

- **Conventions**
  - **Components**: place UI pieces under `components/`; prefer small, focused components and colocate CSS next to them.
  - **Shared logic**: when you find yourself reusing the same logic in more than one place, extract it into:
    - `hooks/` if it manages React state/side effects.
    - `utils/` if it is pure data/formatting/math logic.
    - `handlers/` if it is imperative logic that wires UI events to IPC or global behavior.


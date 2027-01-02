# sosu! Modules API (v1)

sosu! supports on-demand, self-contained **Modules** (official or community-built) that extend the app with extra windows, services, widgets, overlays, or asset packs. **sosu! Core** acts as a local **Host API Hub** (REST + Gateway WebSocket + On-Demand Capability Providers) while each installed module declares the `intents` (permissions) it needs in `manifest.json` — no tokens required.

- **Current Host API Version:** `1` (`HOST_API_VERSION = 1`)
- **Host Runtime:**
  - `src-tauri/src/services/module_manager.rs` (registry, install, update, manifest & intent parsing)
  - `src-tauri/src/services/module_api.rs` (Permission/Intent checks, Gateway WS, On-Demand `osu.memory` Hub, Isolated Storage, Generic Sidecar Service Runner)
  - `src-tauri/src/services/module_server.rs` (`ModuleServerManager` — unified Axum host)
- **Install Directory:** `<sosu-data-dir>/modules/<module-id>/`
- **Module Data Directory:** `<sosu-data-dir>/module-data/<module-id>/`
- **Window Label Format:** `module-<module-id>`

### Official Modules Registry

| Module ID | Repository | Kind | Description |
|---|---|---|---|
| `sosu-preview` | `Adivise/sosu-preview` | `window` | Interactive osu! beatmap previewer (`beatmap-context-menu` surface) |
| `sosu-miniplayer` | `Adivise/sosu-miniplayer` | `window` | Compact always-on-top mini player (`player-bar` surface) |
| `sosu-widgets` | `Adivise/sosu-widgets` | `widget` | OBS / StreamLabs now-playing widget gallery, themes, and API docs (declarative hosted service) |
| `sosu-overlays` | `Adivise/sosu-overlays` | `overlay` | tosu! / gosumemory compatible osu! overlay manager UI, API docs, and counter installer — Windows only (declarative hosted service) |

---

## 1. Module Manifest (`manifest.json`)

Every module declares its metadata, OS compatibility, window configuration, and UI actions in `manifest.json` at the root of its release archive (and as a standalone asset on GitHub Releases for update checks).

### Example `manifest.json`

```json
{
  "id": "sosu-preview",
  "name": "sosu! Preview",
  "description": "Interactive osu! beatmap previewer powered by PixiJS",
  "version": "v1.0.2",
  "repo": "Adivise/sosu-preview",
  "zipAssetName": "sosu-preview.zip",
  "sha256": "<optional-lowercase-hex-sha256>",
  "kind": "window",
  "entry": "index.html",
  "apiVersion": 1,
  "supportedOs": ["windows", "macos", "linux"],
  "apis": ["http:context", "http:beatmap"],
  "window": {
    "title": "sosu! Preview",
    "width": 1280,
    "height": 800,
    "minWidth": 1024,
    "minHeight": 700
  },
  "actions": [
    {
      "id": "open-beatmap-preview",
      "surface": "beatmap-context-menu",
      "label": "sosu! Preview",
      "icon": "play-circle",
      "command": "open-window",
      "url": "/",
      "requiresFolder": true
    }
  ]
}
```

### Manifest Fields

| Field | Type | Required | Default | Description |
|---|---|---|---|---|
| `id` | `string` | Yes | Repo slug | Unique module ID (`1–64` chars, ASCII `[a-zA-Z0-9_-]`). |
| `name` | `string` | No | `id` | Human-readable display name shown in Settings and window titles. |
| `description` | `string` | No | `""` | Short summary shown in **Settings → Modules**. |
| `version` | `string` | No | Release tag | Installed/latest version tag (e.g. `v1.0.2`). Used for update checks. |
| `repo` | `string` | No | — | GitHub repository (`owner/repo`) used for checking updates and listing releases. |
| `zipAssetName` | `string` | No | `<id>.zip` | Preferred `.zip` release asset filename. Falls back to the first `.zip` asset in a release. |
| `sha256` | `string` | No | — | Optional SHA-256 hex digest of the `.zip` archive for integrity verification and update detection. |
| `kind` | `string` | No | `"window"` | Module type: `"window"`, `"service"`, `"widget"`, `"overlay"`, or `"asset-pack"`. |
| `entry` | `string` | No | `"index.html"` | Entry file checked to verify installation. |
| `apiVersion` | `number` | No | `1` | Minimum required host API version. Installation is rejected if `apiVersion > 1`. |
| `supportedOs` | `string[]` | No | `[]` (all) | Allowed OS targets: `"windows"`, `"macos"`, `"linux"`. Empty means all platforms. |
| `apis` | `string[]` | No | `[]` | Informational list of APIs (automatically mapped to `intents` if `intents` is omitted). |
| `intents` | `string[]` | No | Inferred from `apis` | Permission scopes declared by the module: `"playback.read"`, `"playback.control"`, `"beatmap.read"`, `"osu.memory"`, `"storage.read"`, `"storage.write"`, `"window.control"`. |
| `window` | `object` | No | See below | Window options: `title`, `width`, `height`, `minWidth`, `minHeight`, `resizable`, `decorations`, `alwaysOnTop`, `skipTaskbar`, `hideMain`, `blockMainUi`. Defaults: `1280×800`, min `800×600`, `resizable: true`, `decorations: true`, `alwaysOnTop: false`, `skipTaskbar: false`, `hideMain: false`, `blockMainUi: true`. |
| `service` | `ModuleServiceConfig` | No | — | Hosted HTTP/WS server or sidecar executable configuration. Modules declaring `service` automatically get a Start/Stop/Port/Open UI/Copy Docs panel in **Settings → Modules**. |
| `actions` | `ModuleAction[]` | No | `[]` | UI actions registered into host surfaces when the module is installed. |

### `ModuleServiceConfig` Object (Hosted HTTP/WS Server or Sidecar)

`service` supports two modes automatically — both get a Start/Stop/Port/Open UI/Copy Docs panel in **Settings → Modules**:

1. **Declarative Hosted Mode (Pure HTML/CSS/JS — omit `entry`)**
   sosu! Core (`hosted_server.rs`) binds `defaultPort` and serves your module's static routes, WebSocket streams, JSON snapshots, media, pub/sub channels, and a jailed per-module filesystem API (`/_sosu/fs/*` + `/_sosu/broadcast`) with zero compiled binaries in the module repo:

```json
{
  "defaultPort": 24050,
  "browsePath": "/overlays",
  "docsPath": "/docs",
  "routes": {
    "/overlays": "index.html",
    "/docs": "docs.html",
    "/*": "$DATA_DIR/overlays/*"
  },
  "streams": {
    "/": "osu.memory",
    "/ws": "osu.memory",
    "/websocket/v2": "osu.memory"
  },
  "json": {
    "/json": "osu.memory",
    "/json/v2": "osu.memory"
  },
  "media": {
    "/image": "playback.cover"
  },
  "channels": ["/websocket/v2/commands"],
  "seed": {
    "overlays": "$DATA_DIR/overlays"
  }
}
```

Built-in generic endpoints on every Hosted server:
- `GET /status` — server status (`running`, `mode: "hosted"`, `port`, `clients`, `uptimeSecs`, `osuAttached`)
- `GET /_sosu/fs/list?path=<rel>&recursive=<bool>` (`storage.read`)
- `GET /_sosu/fs/read?path=<rel>` (`storage.read`)
- `PUT /_sosu/fs/write?path=<rel>` (`storage.write`)
- `DELETE /_sosu/fs?path=<rel>` (`storage.write`)
- `POST /_sosu/fs/open` `{ "path": "<rel>" }` (`storage.read`)
- `POST /_sosu/fs/seed` `{ "src": "<mod_rel>", "dst": "<data_rel>", "overwrite": true }` (`storage.write`)
- `POST /_sosu/broadcast` `{ "channel": "/websocket/v2/commands", "payload": ... }`

2. **Sidecar Executable Mode (provide `entry`)**

```json
{
  "entry": "my-service.exe",
  "args": ["--port", "{port}", "--sosu-api", "{apiUrl}", "--data-dir", "{dataDir}"],
  "defaultPort": 3737,
  "browsePath": "/",
  "docsPath": "/docs"
}
```

Supported placeholders in `args`: `{port}`, `{apiUrl}`, `{wsUrl}`, `{moduleId}`, `{dataDir}`, `{moduleDir}`. The same values are also injected as environment variables (`SOSU_PORT`, `SOSU_API_URL`, `SOSU_GATEWAY_URL`, `SOSU_MODULE_ID`, `SOSU_DATA_DIR`, `SOSU_MODULE_DIR`).

### `ModuleAction` Object

| Field | Type | Required | Default | Description |
|---|---|---|---|---|
| `id` | `string` | Yes | — | Action identifier passed to `module_invoke_action`. |
| `surface` | `string` | Yes | — | Host UI surface where the action appears. Supported: `"beatmap-context-menu"`, `"player-bar"`. |
| `label` | `string` | Yes | — | Text label rendered in the host UI. |
| `icon` | `string` | No | — | Optional icon hint. |
| `command` | `string` | No | `"open-window"` | Host execution mode. Currently supported: `"open-window"`. |
| `url` | `string` | No | `"/"` | Relative URL path on the local module HTTP server (must start with `/`). A cache-busting `?t=<timestamp>` query parameter is appended automatically. |
| `requiresFolder` | `boolean` | No | `false` | If `true`, the host validates that `context.folderPath` exists on disk and hides the action for songs without a local folder (e.g. `osu-lazer` entries). |

---

## 2. Core API (`module_api.rs`) — Permissions (Intents), Gateway & Storage

All endpoints are served directly on the local Core API Hub (`http://127.0.0.1:<port>`). Installed modules identify themselves via `X-Sosu-Module: <module-id>` header, `?module=<module-id>` query param, or the active module window context — no tokens are required. Access to protected capabilities is checked directly against the `intents` declared in the module's `manifest.json`.

### 2.0 Core Capability Endpoints

| Endpoint | Method | Required Intent | Description |
|---|---|---|---|
| `/api/info` | `GET` | *(public)* | Returns `apiVersion`, `availableIntents`, `osuMemorySupported`, `osuMemorySubscribers`, and endpoint map. |
| `/api/playback/control` | `POST` | `playback.control` | Dispatches `{ "action": "play-pause" \| "next" \| "previous" \| "restore-main" }`. |
| `/api/osu/memory` | `GET` | `osu.memory` | Latest osu! memory snapshot (`supported`, `attached`, `client`, `packet`). |
| `/api/storage` | `GET` | `storage.read` | Lists keys stored in `<sosu-data-dir>/module-data/<module-id>/`. |
| `/api/storage/{*key}` | `GET` / `PUT` / `DELETE` | `storage.read` / `storage.write` | Reads, writes (up to 10 MiB), or deletes an isolated file for the module. |

### 2.0.1 Gateway WebSocket (`WS /ws/gateway`)

1. **Server → Client (`HELLO`)**:
   ```json
   { "op": "HELLO", "d": { "apiVersion": 1, "heartbeatInterval": 30000, "availableIntents": [...] } }
   ```
2. **Client → Server (`IDENTIFY`)**:
   ```json
   { "op": "IDENTIFY", "d": { "moduleId": "sosu-miniplayer", "intents": ["playback.read", "playback.control"] } }
   ```
3. **Server → Client (`READY`)**: returns `moduleId` and `grantedIntents` (intersected with the intents declared in the module's `manifest.json`).
4. **Server → Client (`DISPATCH`)**:
   - `t: "PLAYBACK_UPDATE"` (when `playback.read` is granted)
   - `t: "OSU_MEMORY_UPDATE"` (when `osu.memory` is granted — **on-demand**: polling starts only while >= 1 subscriber is connected and stops automatically when all subscribers disconnect)
5. **Client → Server (`PING` / `COMMAND`)**:
   - `{ "op": "PING" }` → `{ "op": "PONG", "d": { "ts": ... } }`
   - `{ "op": "COMMAND", "t": "PLAYBACK_CONTROL", "d": { "action": "play-pause" } }` (requires `playback.control`)

---

## 2B. Module Server (`module_server.rs`) Runtime API

`ModuleServerManager` (`src-tauri/src/services/module_server.rs`) is the unified Axum HTTP/WebSocket host for all modules. It contains no hardcoded module-specific servers — every service module runs as its own self-contained sidecar executable via `manifest.service` and connects to sosu! Core API v1:

1. **Internal Window & Core API Host (`localhost:<ephemeral-port>`)** — started on demand when a `"command": "open-window"` action or sidecar service is started (with permissive CORS and `Cache-Control: no-cache`).
2. **Generic Sidecar Service Runner (`ServiceRunner`)** — starts/stops any module declaring `service` in `manifest.json` (`module_service_start` / `module_service_stop` / `module_service_status`) and injects `SOSU_API_URL`, `SOSU_GATEWAY_URL`, `SOSU_PORT`, `SOSU_MODULE_ID`, `SOSU_DATA_DIR`, and `SOSU_MODULE_DIR`. Uninstalling a module automatically stops its running service.

### 2.1 Internal Window Host Endpoints (Inside a Module Window)

When a module action with `"command": "open-window"` is invoked, sosu! starts a local Axum HTTP server on `http://127.0.0.1:<port>` (with permissive CORS and `Cache-Control: no-cache`) and opens a Tauri Webview window pointing to it.

| Endpoint | Method | Response | Description |
|---|---|---|---|
| `/` | `GET` | `text/html` | Serves `<module-dir>/index.html` of the active static root. |
| `/{*path}` | `GET` | Static file | Serves static assets from the active static root (with path-traversal protection). |
| `/modules/{id}/` | `GET` | `text/html` | Serves `<modules-dir>/<id>/index.html` directly by module ID. |
| `/modules/{id}/{*path}` | `GET` | Static file | Serves static assets from `<modules-dir>/<id>/` directly by module ID. |
| `/api/context` | `GET` | `application/json` | Returns the invocation payload: `{ "moduleId": string, "actionId": string, "context": object }`. |
| `/api/beatmap` | `GET` | `application/json` | Returns `{ "folderPath": string, "files": string[] }` listing relative forward-slash file paths (up to depth 6) in the active beatmap folder, or `404` if none is loaded. |
| `/beatmap/{*path}` | `GET` | File bytes | Serves any file from the active beatmap folder (`.osu`, audio, images, video, storyboards, etc.) with appropriate MIME type. |
| `/api/playback` | `GET` | `application/json` | Returns current playback snapshot (`title`, `artist`, `imageFile`, `isPlaying`, `currentTime`, `duration`, `accentColor`). |
| `/ws/playback` | `GET` (WS) | WebSocket JSON | Pushes the initial playback snapshot on connect and streams live updates whenever playback state changes. |
| `/api/playback/cover` | `GET` | Image bytes | Serves the cover image for the currently playing track, or `404` if unavailable. |
| `/api/playback/control` | `POST` | `application/json` | Sends a playback action (`{ "action": "play-pause" \| "next" \| "previous" \| "restore-main" }`) to the main window. |
| `/api/window/close` | `POST` | `application/json` | Closes the module window (optional `{ "moduleId": string }`). Restores `main` if `hideMain` was enabled. |
| `/api/window/start-dragging` | `POST` | `application/json` | Begins native OS window dragging for frameless (`decorations: false`) module windows (optional `{ "moduleId": string }`). |

### `/api/context` Payload for `beatmap-context-menu`

```json
{
  "moduleId": "sosu-preview",
  "actionId": "open-beatmap-preview",
  "context": {
    "folderPath": "D:\\osu!\\Songs\\12345 Artist - Title",
    "song": {
      "id": "...",
      "title": "...",
      "artist": "...",
      "creator": "...",
      "version": "...",
      "audioFile": "...",
      "folderPath": "D:\\osu!\\Songs\\12345 Artist - Title",
      "source": "osu-stable"
    }
  }
}
```

---

## 3. Tauri Backend Commands & Frontend Bridge (`window.electronAPI`)

All module commands are registered in `src-tauri/src/commands/modules.rs` and exposed to the React renderer via `src/renderer/src/tauriBridge.js`.

| Tauri Command | `window.electronAPI` Method | Parameters | Return Shape |
|---|---|---|---|
| `modules_list` | `modulesList()` | — | `{ success, modules: ModuleStatus[] }` |
| `module_install` | `moduleInstall(moduleId, version?)` | `moduleId: string`, `version?: string \| null` | `{ success, status?, error? }` |
| `module_install_repo` | `moduleInstallRepo(repo, version?)` | `repo: string` (`owner/repo` or GitHub URL), `version?: string \| null` | `{ success, status?, error? }` |
| `module_list_releases` | `moduleListReleases(moduleId, forceRefresh?)` | `moduleId: string`, `forceRefresh?: boolean` | `{ success, releases?: ModuleRelease[], error? }` |
| `module_check_updates` | `moduleCheckUpdates(moduleId?)` | `moduleId?: string \| null` | `{ success, updatesAvailable: string[], modules: ModuleStatus[] }` |
| `module_invoke_action` | `moduleInvokeAction(moduleId, actionId, context?)` | `moduleId: string`, `actionId: string`, `context?: object \| null` | `{ success, port?, error? }` |
| `module_update_playback_state` | `moduleUpdatePlaybackState(payload)` | `payload: object` | `void` (broadcasts to `/api/playback` and `/ws/playback`) |
| `module_open_dir` | `moduleOpenDir()` | — | `{ success, path: string }` |
| `module_uninstall` | `moduleUninstall(moduleId)` | `moduleId: string` | `{ success, status?, error? }` |
| `module_service_start` | `moduleServiceStart(moduleId, port?)` | `moduleId: string`, `port?: number \| null` | `{ success, moduleId, running, port, pid, url, browseUrl, docsUrl }` |
| `module_service_stop` | `moduleServiceStop(moduleId)` | `moduleId: string` | `{ success: boolean }` |
| `module_service_status` | `moduleServiceStatus(moduleId)` | `moduleId: string` | `{ success, moduleId, running, port, url, browseUrl, docsUrl }` |

---

## 4. Events

### Tauri Events (Backend → Renderer)

| Event Name | Bridge Subscription | Payload | Description |
|---|---|---|---|
| `sosu-module-progress` | `onModuleProgress(cb)` / `removeModuleProgressListener()` | `{ moduleId, stage, percent, downloaded, total, message }` | Emitted during module download/install. `stage` values: `"checking"`, `"downloading"`, `"installing"`, `"ready"`, `"error"`. |
| `module-window-closed` | `onModuleWindowClosed(cb)` / `removeModuleWindowClosedListener()` | `{ moduleId }` | Emitted to the `main` window when a `module-<id>` window is destroyed. |
| `module-playback-control` | `onModulePlaybackControl(cb)` / `removeModulePlaybackControlListener()` | `string` (`"play-pause"` \| `"next"` \| `"previous"`) | Emitted to the `main` window when a module calls `POST /api/playback/control`. |

### Renderer DOM Events & Helpers (`src/renderer/src/utils/moduleApi.js`)

| Export | Description |
|---|---|
| `MODULES_CHANGED_EVENT` | CustomEvent name (`"sosu-modules-changed"`) dispatched whenever a module is installed, updated, or uninstalled so UI surfaces refresh immediately. |
| `notifyModulesChanged()` | Dispatches `MODULES_CHANGED_EVENT` on `window`. |
| `getSurfaceActions(modules, surface)` | Collects all actions declared by currently installed modules matching `action.surface === surface`, enriched with `moduleId` and `moduleName`. |

---

## 5. Publishing a Community Module

1. Build your web app so its entry point (default `index.html`) and assets are at the root of a `.zip` archive (e.g. `my-module.zip`).
2. Include `manifest.json` inside the `.zip` archive **and** upload `manifest.json` as a separate GitHub Release asset alongside the `.zip`.
3. Create a GitHub Release with a version tag (e.g. `v1.0.0`).
4. Users can install it in sosu! via **Settings → Modules → Install from GitHub** by entering `owner/repo` (or by extracting directly into `<sosu-data-dir>/modules/<module-id>/`).

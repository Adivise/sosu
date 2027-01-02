use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as AxumPath, State as AxumState};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock};
use tauri::{AppHandle, Emitter, Manager};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, oneshot};
use tower_http::cors::{Any, CorsLayer};

use crate::services::hosted_server::{start_hosted_server, HostedServerDeps, RunningHostedServer};
use crate::services::module_api::{
    build_core_api_router, check_module_intent, resolve_module_id, CoreApiState, OsuMemoryHub,
    ServiceRunner,
};
use crate::services::module_manager::{ModuleManager, ModuleServiceConfig};
use std::collections::HashMap;

#[derive(Clone)]
struct ModuleHttpState {
    static_root: Arc<RwLock<PathBuf>>,
    modules_dir: PathBuf,
    module_manager: Arc<ModuleManager>,
    active_beatmap_dir: Arc<RwLock<Option<PathBuf>>>,
    active_context: Arc<RwLock<Option<Value>>>,
    app_handle: Arc<RwLock<Option<AppHandle>>>,
    active_window_module_id: Arc<RwLock<Option<String>>>,
    playback_state: Arc<RwLock<Option<Value>>>,
    playback_tx: broadcast::Sender<Value>,
}

pub struct ModuleServerManager {
    static_root: Arc<RwLock<PathBuf>>,
    modules_dir: PathBuf,
    module_data_dir: PathBuf,
    module_manager: Arc<ModuleManager>,
    active_beatmap_dir: Arc<RwLock<Option<PathBuf>>>,
    active_context: Arc<RwLock<Option<Value>>>,
    app_handle: Arc<RwLock<Option<AppHandle>>>,
    active_window_module_id: Arc<RwLock<Option<String>>>,
    playback_state: Arc<RwLock<Option<Value>>>,
    playback_tx: broadcast::Sender<Value>,
    osu_memory: Arc<OsuMemoryHub>,
    service_runner: ServiceRunner,
    hosted_servers: HashMap<String, RunningHostedServer>,
    port: Option<u16>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl ModuleServerManager {
    pub fn new(
        initial_root: PathBuf,
        modules_dir: PathBuf,
        module_data_dir: PathBuf,
        module_manager: Arc<ModuleManager>,
    ) -> Self {
        let (playback_tx, _) = broadcast::channel(32);
        let offsets_cache_dir = module_data_dir
            .parent()
            .unwrap_or(&module_data_dir)
            .join("lazer-offsets");
        let osu_memory = Arc::new(OsuMemoryHub::new(offsets_cache_dir));
        let service_runner = ServiceRunner::new(modules_dir.clone(), module_data_dir.clone());
        Self {
            static_root: Arc::new(RwLock::new(initial_root)),
            modules_dir,
            module_data_dir,
            module_manager,
            active_beatmap_dir: Arc::new(RwLock::new(None)),
            active_context: Arc::new(RwLock::new(None)),
            app_handle: Arc::new(RwLock::new(None)),
            active_window_module_id: Arc::new(RwLock::new(None)),
            playback_state: Arc::new(RwLock::new(None)),
            playback_tx,
            osu_memory,
            service_runner,
            hosted_servers: HashMap::new(),
            port: None,
            shutdown_tx: None,
        }
    }

    pub async fn start_sidecar_service(
        &mut self,
        module_id: &str,
        cfg: &ModuleServiceConfig,
        port_override: Option<u16>,
    ) -> Result<Value, String> {
        let has_entry = cfg
            .entry
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_some();
        if has_entry {
            let api_port = self.ensure_server_running().await?;
            return self
                .service_runner
                .start(module_id, cfg, port_override, api_port);
        }

        if let Some(existing) = self.hosted_servers.get(module_id) {
            return Ok(existing.status_json(module_id));
        }

        let status = self.module_manager.status(module_id)?;
        let deps = HostedServerDeps {
            module_id: module_id.to_string(),
            module_dir: self.modules_dir.join(module_id),
            data_dir: self.module_data_dir.join(module_id),
            intents: status.intents,
            playback_state: self.playback_state.clone(),
            playback_tx: self.playback_tx.clone(),
            osu_memory: self.osu_memory.clone(),
        };
        let running = start_hosted_server(deps, cfg, port_override).await?;
        let info = running.status_json(module_id);
        self.hosted_servers.insert(module_id.to_string(), running);
        Ok(info)
    }

    pub fn stop_sidecar_service(&mut self, module_id: &str) {
        self.service_runner.stop(module_id);
        if let Some(hosted) = self.hosted_servers.remove(module_id) {
            hosted.stop();
        }
    }

    pub fn sidecar_service_status(&mut self, module_id: &str) -> Value {
        if let Some(hosted) = self.hosted_servers.get(module_id) {
            return hosted.status_json(module_id);
        }
        self.service_runner.status(module_id)
    }

    pub fn stop_all_services(&mut self) {
        self.service_runner.stop_all();
        for (_, hosted) in self.hosted_servers.drain() {
            hosted.stop();
        }
        self.osu_memory.stop_polling();
    }

    pub fn set_app_handle(&self, app: AppHandle) {
        if let Ok(mut guard) = self.app_handle.write() {
            *guard = Some(app);
        }
    }

    pub fn set_active_window_module(&self, module_id: String) {
        if let Ok(mut guard) = self.active_window_module_id.write() {
            *guard = Some(module_id);
        }
    }

    pub fn update_playback_state(&self, payload: Value) {
        if let Ok(mut guard) = self.playback_state.write() {
            *guard = Some(payload.clone());
        }
        let _ = self.playback_tx.send(payload);
    }

    pub fn clear_playback_state(&self) {
        if let Ok(mut guard) = self.playback_state.write() {
            *guard = None;
        }
    }

    pub fn set_active_beatmap_dir(&self, folder: PathBuf) {
        if let Ok(mut guard) = self.active_beatmap_dir.write() {
            *guard = Some(folder);
        }
    }

    pub fn set_active_context(&self, context: Option<Value>) {
        if let Ok(mut guard) = self.active_context.write() {
            *guard = context;
        }
    }

    pub fn set_static_root(&self, root: PathBuf) {
        if let Ok(mut guard) = self.static_root.write() {
            *guard = root;
        }
    }

    pub async fn ensure_server_running(&mut self) -> Result<u16, String> {
        if let Some(p) = self.port {
            return Ok(p);
        }

        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(|e| format!("Failed to bind module server: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("Failed to read module server port: {e}"))?
            .port();

        let http_state = ModuleHttpState {
            static_root: self.static_root.clone(),
            modules_dir: self.modules_dir.clone(),
            module_manager: self.module_manager.clone(),
            active_beatmap_dir: self.active_beatmap_dir.clone(),
            active_context: self.active_context.clone(),
            app_handle: self.app_handle.clone(),
            active_window_module_id: self.active_window_module_id.clone(),
            playback_state: self.playback_state.clone(),
            playback_tx: self.playback_tx.clone(),
        };

        let core_api_state = CoreApiState {
            module_manager: self.module_manager.clone(),
            module_data_dir: self.module_data_dir.clone(),
            active_window_module_id: self.active_window_module_id.clone(),
            app_handle: self.app_handle.clone(),
            playback_state: self.playback_state.clone(),
            playback_tx: self.playback_tx.clone(),
            osu_memory: self.osu_memory.clone(),
        };
        let core_api_router = build_core_api_router(core_api_state);

        let cors = CorsLayer::new()
            .allow_origin(Any)
            .allow_methods(Any)
            .allow_headers(Any);

        let router = Router::new()
            .route("/api/context", get(handle_api_context))
            .route("/api/beatmap", get(handle_api_beatmap))
            .route("/api/playback", get(handle_api_playback))
            .route("/api/playback/cover", get(handle_api_playback_cover))
            .route("/api/playback/control", post(handle_api_playback_control))
            .route("/api/window/close", post(handle_api_window_close))
            .route("/api/window/start-dragging", post(handle_api_window_start_dragging))
            .route("/ws/playback", get(handle_ws_playback))
            .route("/beatmap/{*path}", get(handle_beatmap_file))
            .route("/modules/{module_id}", get(handle_module_index))
            .route("/modules/{module_id}/", get(handle_module_index))
            .route("/modules/{module_id}/{*path}", get(handle_module_file))
            .route("/", get(handle_static_index))
            .route("/{*path}", get(handle_static_file))
            .with_state(http_state)
            .merge(core_api_router)
            .layer(cors);

        let (tx, rx) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let _ = axum::serve(listener, router)
                .with_graceful_shutdown(async {
                    let _ = rx.await;
                })
                .await;
        });

        self.port = Some(port);
        self.shutdown_tx = Some(tx);
        Ok(port)
    }
}

async fn handle_api_playback(AxumState(state): AxumState<ModuleHttpState>) -> impl IntoResponse {
    let pb = state
        .playback_state
        .read()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_else(|| json!({}));
    Json(pb).into_response()
}

async fn handle_api_playback_cover(
    AxumState(state): AxumState<ModuleHttpState>,
) -> impl IntoResponse {
    let image_path = state
        .playback_state
        .read()
        .ok()
        .and_then(|g| {
            g.as_ref().and_then(|v| {
                v.get("imageFile")
                    .and_then(|s| s.as_str())
                    .map(|s| s.to_string())
            })
        });
    let Some(img_str) = image_path else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let path = PathBuf::from(&img_str);
    if !path.is_file() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mime = guess_mime(&path);
    match tokio::fs::read(&path).await {
        Ok(bytes) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, mime),
                (header::CACHE_CONTROL, "no-cache"),
            ],
            bytes,
        )
            .into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn handle_api_playback_control(
    AxumState(state): AxumState<ModuleHttpState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let body_mod = body.get("moduleId").and_then(|v| v.as_str());
    let mod_id = resolve_module_id(&headers, body_mod, &state.active_window_module_id);
    if let Err((code, msg)) = check_module_intent(&state.module_manager, mod_id.as_deref(), "playback.control") {
        return (code, Json(json!({ "success": false, "error": msg, "requiredIntent": "playback.control" }))).into_response();
    }
    let Some(action) = body.get("action").and_then(|v| v.as_str()) else {
        return (StatusCode::BAD_REQUEST, Json(json!({ "success": false, "error": "Missing action" }))).into_response();
    };
    let app = state.app_handle.read().ok().and_then(|g| g.clone());
    let Some(app) = app else {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "success": false }))).into_response();
    };
    if action == "restore-main" {
        if let Some(main_win) = app.get_webview_window("main") {
            let _ = main_win.show();
            let _ = main_win.unminimize();
            let _ = main_win.set_focus();
        }
        return Json(json!({ "success": true })).into_response();
    }
    let _ = app.emit_to("main", "module-playback-control", action.to_string());
    Json(json!({ "success": true })).into_response()
}

async fn handle_api_window_close(
    AxumState(state): AxumState<ModuleHttpState>,
    body: Option<Json<Value>>,
) -> impl IntoResponse {
    let requested_id = body
        .and_then(|Json(v)| v.get("moduleId").and_then(|s| s.as_str()).map(|s| s.to_string()))
        .or_else(|| state.active_window_module_id.read().ok().and_then(|g| g.clone()));
    let app = state.app_handle.read().ok().and_then(|g| g.clone());
    if let (Some(app), Some(mod_id)) = (app, requested_id) {
        if let Some(win) = app.get_webview_window(&format!("module-{mod_id}")) {
            let _ = win.close();
        }
    }
    Json(json!({ "success": true })).into_response()
}

async fn handle_api_window_start_dragging(
    AxumState(state): AxumState<ModuleHttpState>,
    body: Option<Json<Value>>,
) -> impl IntoResponse {
    let requested_id = body
        .and_then(|Json(v)| v.get("moduleId").and_then(|s| s.as_str()).map(|s| s.to_string()))
        .or_else(|| state.active_window_module_id.read().ok().and_then(|g| g.clone()));
    let app = state.app_handle.read().ok().and_then(|g| g.clone());
    if let (Some(app), Some(mod_id)) = (app, requested_id) {
        if let Some(win) = app.get_webview_window(&format!("module-{mod_id}")) {
            let _ = win.start_dragging();
        }
    }
    Json(json!({ "success": true })).into_response()
}

async fn handle_ws_playback(
    ws: WebSocketUpgrade,
    AxumState(state): AxumState<ModuleHttpState>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| serve_ws_playback(socket, state))
}

async fn serve_ws_playback(mut socket: WebSocket, state: ModuleHttpState) {
    let initial = state.playback_state.read().ok().and_then(|g| g.clone());
    if let Some(pb) = initial {
        if let Ok(text) = serde_json::to_string(&pb) {
            if socket.send(Message::Text(text.into())).await.is_err() {
                return;
            }
        }
    }
    let mut rx = state.playback_tx.subscribe();
    loop {
        tokio::select! {
            res = rx.recv() => {
                match res {
                    Ok(pb) => {
                        if let Ok(text) = serde_json::to_string(&pb) {
                            if socket.send(Message::Text(text.into())).await.is_err() {
                                break;
                            }
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            msg = socket.recv() => {
                match msg {
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(_)) => break,
                    _ => {}
                }
            }
        }
    }
}

fn is_safe_module_segment(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

async fn handle_module_index(
    AxumState(state): AxumState<ModuleHttpState>,
    AxumPath(module_id): AxumPath<String>,
) -> impl IntoResponse {
    if !is_safe_module_segment(&module_id) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let root = state.modules_dir.join(&module_id);
    serve_safe_file(&root, "index.html").await
}

async fn handle_module_file(
    AxumState(state): AxumState<ModuleHttpState>,
    AxumPath((module_id, rel_path)): AxumPath<(String, String)>,
) -> impl IntoResponse {
    if !is_safe_module_segment(&module_id) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let root = state.modules_dir.join(&module_id);
    serve_safe_file(&root, &rel_path).await
}

async fn handle_api_context(AxumState(state): AxumState<ModuleHttpState>) -> impl IntoResponse {
    let ctx = state
        .active_context
        .read()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_else(|| json!({}));
    Json(ctx).into_response()
}

async fn handle_api_beatmap(AxumState(state): AxumState<ModuleHttpState>) -> impl IntoResponse {
    let folder = state
        .active_beatmap_dir
        .read()
        .ok()
        .and_then(|g| g.clone());
    let Some(folder_path) = folder else {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "No beatmap loaded" }))).into_response();
    };

    let folder_str = folder_path.to_string_lossy().to_string();
    let files = tokio::task::spawn_blocking(move || {
        let mut list: Vec<String> = Vec::new();
        for entry in walkdir::WalkDir::new(&folder_path)
            .max_depth(6)
            .into_iter()
            .flatten()
        {
            if !entry.file_type().is_file() {
                continue;
            }
            if let Ok(rel) = entry.path().strip_prefix(&folder_path) {
                let norm = rel.to_string_lossy().replace('\\', "/");
                if !norm.is_empty() {
                    list.push(norm);
                }
            }
        }
        list.sort();
        list
    })
    .await
    .unwrap_or_default();

    (
        StatusCode::OK,
        Json(json!({
            "folderPath": folder_str,
            "files": files,
        })),
    )
        .into_response()
}

async fn handle_beatmap_file(
    AxumState(state): AxumState<ModuleHttpState>,
    AxumPath(rel_path): AxumPath<String>,
) -> impl IntoResponse {
    let folder = state
        .active_beatmap_dir
        .read()
        .ok()
        .and_then(|g| g.clone());
    let Some(folder_path) = folder else {
        return StatusCode::NOT_FOUND.into_response();
    };
    serve_safe_file(&folder_path, &rel_path).await
}

async fn handle_static_index(AxumState(state): AxumState<ModuleHttpState>) -> impl IntoResponse {
    let root = state
        .static_root
        .read()
        .map(|g| g.clone())
        .unwrap_or_default();
    serve_safe_file(&root, "index.html").await
}

async fn handle_static_file(
    AxumState(state): AxumState<ModuleHttpState>,
    AxumPath(rel_path): AxumPath<String>,
) -> impl IntoResponse {
    let root = state
        .static_root
        .read()
        .map(|g| g.clone())
        .unwrap_or_default();
    serve_safe_file(&root, &rel_path).await
}

fn safe_join(root: &Path, rel: &str) -> Option<PathBuf> {
    let decoded = urlencoding::decode(rel).ok()?;
    let trimmed = decoded.trim_start_matches('/');
    let rel_path = Path::new(trimmed);
    let mut clean = PathBuf::new();
    for comp in rel_path.components() {
        match comp {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(root.join(clean))
}

async fn serve_safe_file(root: &Path, rel: &str) -> axum::response::Response {
    let Some(full_path) = safe_join(root, rel) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let mime = guess_mime(&full_path);
    match tokio::fs::read(&full_path).await {
        Ok(bytes) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, mime),
                (header::CACHE_CONTROL, "no-cache"),
            ],
            bytes,
        )
            .into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

fn guess_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html") => "text/html; charset=utf-8",
        Some("js") | Some("mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("eot") => "application/vnd.ms-fontobject",
        Some("mp3") => "audio/mpeg",
        Some("ogg") => "audio/ogg",
        Some("wav") => "audio/wav",
        Some("flac") => "audio/flac",
        Some("mp4") | Some("m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("avi") => "video/x-msvideo",
        Some("osu") | Some("osb") | Some("ini") | Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

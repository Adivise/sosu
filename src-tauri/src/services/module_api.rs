use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as AxumPath, Query, State as AxumState};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{broadcast, watch};

use crate::services::module_manager::{ModuleManager, ModuleServiceConfig, HOST_API_VERSION};

const MAX_STORAGE_FILE_BYTES: usize = 10 * 1024 * 1024; // 10 MiB
const HEARTBEAT_INTERVAL_MS: u64 = 30_000;

pub const ALL_INTENTS: &[&str] = &[
    "playback.read",
    "playback.control",
    "beatmap.read",
    "osu.memory",
    "storage.read",
    "storage.write",
    "window.control",
];

// ============================================================================
// Manifest-Based Permission / Intent Checker (No Tokens Required)
// ============================================================================

pub fn check_module_intent(
    module_manager: &ModuleManager,
    module_id: Option<&str>,
    required_intent: &str,
) -> Result<String, (StatusCode, String)> {
    let Some(id) = module_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return Err((
            StatusCode::BAD_REQUEST,
            "Missing module identifier (pass X-Sosu-Module header or ?module=<id>)".to_string(),
        ));
    };
    let status = module_manager.status(id).map_err(|_| {
        (
            StatusCode::NOT_FOUND,
            format!("Unknown module '{id}'"),
        )
    })?;
    if !status.installed {
        return Err((
            StatusCode::FORBIDDEN,
            format!("Module '{id}' is not installed"),
        ));
    }
    let allowed = status
        .intents
        .iter()
        .any(|i| i == "*" || i == required_intent);
    if !allowed {
        return Err((
            StatusCode::FORBIDDEN,
            format!("Module '{id}' does not declare intent '{required_intent}' in manifest.json"),
        ));
    }
    Ok(id.to_string())
}

// ============================================================================
// On-Demand osu! Memory Hub (Starts polling only when >= 1 subscriber connects)
// ============================================================================

pub struct OsuMemoryHub {
    subscribers: Arc<AtomicUsize>,
    snapshot_tx: watch::Sender<Value>,
    snapshot_rx: watch::Receiver<Value>,
    poll_stop: Mutex<Option<Arc<AtomicBool>>>,
    offsets_cache_dir: PathBuf,
}

impl OsuMemoryHub {
    pub fn new(offsets_cache_dir: PathBuf) -> Self {
        let initial = json!({
            "supported": cfg!(target_os = "windows"),
            "attached": false,
            "client": "",
            "packet": null,
        });
        let (snapshot_tx, snapshot_rx) = watch::channel(initial);
        Self {
            subscribers: Arc::new(AtomicUsize::new(0)),
            snapshot_tx,
            snapshot_rx,
            poll_stop: Mutex::new(None),
            offsets_cache_dir,
        }
    }

    pub fn latest_snapshot(&self) -> Value {
        self.snapshot_rx.borrow().clone()
    }

    pub fn subscriber_count(&self) -> usize {
        self.subscribers.load(Ordering::Relaxed)
    }

    pub fn subscribe(self: &Arc<Self>) -> OsuMemorySubscription {
        let prev = self.subscribers.fetch_add(1, Ordering::SeqCst);
        if prev == 0 {
            self.start_polling();
        }
        OsuMemorySubscription {
            hub: self.clone(),
            rx: self.snapshot_rx.clone(),
        }
    }

    fn release_subscriber(&self) {
        let prev = self.subscribers.fetch_sub(1, Ordering::SeqCst);
        if prev <= 1 {
            self.stop_polling();
        }
    }

    fn start_polling(&self) {
        #[cfg(not(target_os = "windows"))]
        {
            let _ = &self.offsets_cache_dir;
            return;
        }
        #[cfg(target_os = "windows")]
        {
            let Ok(mut guard) = self.poll_stop.lock() else {
                return;
            };
            if guard.is_some() {
                return;
            }
            let stop_flag = Arc::new(AtomicBool::new(false));
            *guard = Some(stop_flag.clone());
            let tx = self.snapshot_tx.clone();
            let cache_dir = self.offsets_cache_dir.clone();

            let _ = std::thread::Builder::new()
                .name("sosu-api-osu-memory".to_string())
                .spawn(move || {
                    use crate::services::lazer_reader::{
                        detect_osu_process, DetectedOsuProcess, LazerReader,
                    };
                    use sosu_provider::{OsuReader, OsuReaderMode};

                    let interval = Duration::from_millis(16); // ~60 Hz
                    let mut stable_reader = OsuReader::builder()
                        .mode(OsuReaderMode::Auto)
                        .enable_pp(true)
                        .enable_hit_errors(true)
                        .enable_chat(true)
                        .poll_interval(interval)
                        .build()
                        .ok();
                    let mut lazer_reader: Option<LazerReader> = None;
                    let mut stable_active = false;
                    let mut last_probe = Instant::now() - Duration::from_secs(10);
                    let mut last_lazer_fail = Instant::now() - Duration::from_secs(30);
                    let mut last_json = String::new();

                    while !stop_flag.load(Ordering::Relaxed) {
                        if let Some(lr) = lazer_reader.as_mut() {
                            if let Some(res) = lr.poll() {
                                let mut packet_val =
                                    serde_json::to_value(&res.packet).unwrap_or(Value::Null);
                                if let Some(obj) = packet_val
                                    .pointer_mut("/play/mods")
                                    .and_then(|v| v.as_object_mut())
                                {
                                    obj.insert(
                                        "array".to_string(),
                                        Value::Array(res.play_mods_array),
                                    );
                                }
                                if let Some(obj) = packet_val
                                    .pointer_mut("/resultsScreen/mods")
                                    .and_then(|v| v.as_object_mut())
                                {
                                    obj.insert(
                                        "array".to_string(),
                                        Value::Array(res.results_mods_array),
                                    );
                                }
                                let payload = json!({
                                    "supported": true,
                                    "attached": true,
                                    "client": "lazer",
                                    "packet": packet_val,
                                });
                                let serialized = payload.to_string();
                                if serialized != last_json {
                                    let _ = tx.send(payload);
                                    last_json = serialized;
                                }
                                std::thread::sleep(interval);
                                continue;
                            } else {
                                lazer_reader = None;
                                last_lazer_fail = Instant::now();
                                let detached = json!({ "supported": true, "attached": false, "client": "", "packet": null });
                                let _ = tx.send(detached);
                                last_json.clear();
                            }
                        }

                        if stable_active {
                            if let Some(reader) = stable_reader.as_mut() {
                                if let Ok(packet) = reader.poll() {
                                    let packet_val =
                                        serde_json::to_value(&packet).unwrap_or(Value::Null);
                                    let payload = json!({
                                        "supported": true,
                                        "attached": true,
                                        "client": "stable",
                                        "packet": packet_val,
                                    });
                                    let serialized = payload.to_string();
                                    if serialized != last_json {
                                        let _ = tx.send(payload);
                                        last_json = serialized;
                                    }
                                    std::thread::sleep(interval);
                                    continue;
                                } else {
                                    stable_active = false;
                                    let detached = json!({ "supported": true, "attached": false, "client": "", "packet": null });
                                    let _ = tx.send(detached);
                                    last_json.clear();
                                }
                            }
                        }

                        if last_probe.elapsed() >= Duration::from_millis(1000) {
                            last_probe = Instant::now();
                            match detect_osu_process() {
                                Some(DetectedOsuProcess::Lazer(info)) => {
                                    if last_lazer_fail.elapsed() >= Duration::from_secs(5) {
                                        match LazerReader::attach(info, &cache_dir) {
                                            Ok(lr) => {
                                                lazer_reader = Some(lr);
                                                continue;
                                            }
                                            Err(_) => {
                                                last_lazer_fail = Instant::now();
                                            }
                                        }
                                    }
                                }
                                Some(DetectedOsuProcess::Stable) => {
                                    if let Some(reader) = stable_reader.as_mut() {
                                        if reader.poll().is_ok() {
                                            stable_active = true;
                                            continue;
                                        }
                                    }
                                }
                                None => {}
                            }
                        }

                        std::thread::sleep(Duration::from_millis(250));
                    }
                });
        }
    }

    pub fn stop_polling(&self) {
        if let Ok(mut guard) = self.poll_stop.lock() {
            if let Some(flag) = guard.take() {
                flag.store(true, Ordering::SeqCst);
            }
        }
    }
}

pub struct OsuMemorySubscription {
    hub: Arc<OsuMemoryHub>,
    pub rx: watch::Receiver<Value>,
}

impl Drop for OsuMemorySubscription {
    fn drop(&mut self) {
        self.hub.release_subscriber();
    }
}

// ============================================================================
// Generic Sidecar Service Runner (Manages manifest.service executables)
// ============================================================================

struct RunningService {
    child: Child,
    port: u16,
    browse_path: String,
    docs_path: String,
    started_at: Instant,
}

pub struct ServiceRunner {
    modules_dir: PathBuf,
    module_data_dir: PathBuf,
    running: HashMap<String, RunningService>,
}

impl ServiceRunner {
    pub fn new(modules_dir: PathBuf, module_data_dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&module_data_dir);
        Self {
            modules_dir,
            module_data_dir,
            running: HashMap::new(),
        }
    }

    fn reap_dead(&mut self) {
        let dead: Vec<String> = self
            .running
            .iter_mut()
            .filter_map(|(id, svc)| match svc.child.try_wait() {
                Ok(Some(_)) | Err(_) => Some(id.clone()),
                Ok(None) => None,
            })
            .collect();
        for id in dead {
            self.running.remove(&id);
        }
    }

    pub fn start(
        &mut self,
        module_id: &str,
        cfg: &ModuleServiceConfig,
        port_override: Option<u16>,
        api_port: u16,
    ) -> Result<Value, String> {
        self.reap_dead();
        if let Some(existing) = self.running.get(module_id) {
            return Ok(service_status_json(module_id, existing));
        }

        let entry = cfg
            .entry
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("Module '{module_id}' has no sidecar entry executable"))?;

        let module_dir = self.modules_dir.join(module_id);
        let entry_path = {
            let direct = safe_join_inside(&module_dir, entry)
                .ok_or_else(|| format!("Invalid service entry path: {entry}"))?;
            if direct.is_file() {
                direct
            } else if cfg!(target_os = "windows") && !entry.to_ascii_lowercase().ends_with(".exe") {
                let with_exe = safe_join_inside(&module_dir, &format!("{entry}.exe"))
                    .ok_or_else(|| format!("Invalid service entry path: {entry}"))?;
                if with_exe.is_file() {
                    with_exe
                } else {
                    return Err(format!(
                        "Service executable not found: {}",
                        with_exe.display()
                    ));
                }
            } else {
                return Err(format!(
                    "Service executable not found: {}",
                    direct.display()
                ));
            }
        };

        let port = port_override.or(cfg.default_port).unwrap_or(3737);
        let data_dir = self.module_data_dir.join(module_id);
        let _ = std::fs::create_dir_all(&data_dir);

        let api_url = format!("http://127.0.0.1:{api_port}");
        let ws_url = format!("ws://127.0.0.1:{api_port}/ws/gateway");
        let data_dir_str = data_dir.to_string_lossy().to_string();
        let module_dir_str = module_dir.to_string_lossy().to_string();
        let port_str = port.to_string();

        let resolved_args: Vec<String> = cfg
            .args
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .map(|a| {
                a.replace("{port}", &port_str)
                    .replace("{apiUrl}", &api_url)
                    .replace("{wsUrl}", &ws_url)
                    .replace("{moduleId}", module_id)
                    .replace("{dataDir}", &data_dir_str)
                    .replace("{moduleDir}", &module_dir_str)
            })
            .collect();

        let mut cmd = Command::new(&entry_path);
        cmd.current_dir(&module_dir)
            .args(&resolved_args)
            .env("SOSU_API_URL", &api_url)
            .env("SOSU_GATEWAY_URL", &ws_url)
            .env("SOSU_PORT", &port_str)
            .env("SOSU_MODULE_ID", module_id)
            .env("SOSU_DATA_DIR", &data_dir_str)
            .env("SOSU_MODULE_DIR", &module_dir_str)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let child = cmd
            .spawn()
            .map_err(|e| format!("Failed to launch service '{entry}': {e}"))?;

        let svc = RunningService {
            child,
            port,
            browse_path: cfg.browse_path.clone().unwrap_or_else(|| "/".to_string()),
            docs_path: cfg.docs_path.clone().unwrap_or_else(|| "/docs".to_string()),
            started_at: Instant::now(),
        };
        let info = service_status_json(module_id, &svc);
        self.running.insert(module_id.to_string(), svc);
        Ok(info)
    }

    pub fn stop(&mut self, module_id: &str) {
        if let Some(mut svc) = self.running.remove(module_id) {
            let _ = svc.child.kill();
            let _ = svc.child.wait();
        }
    }

    pub fn stop_all(&mut self) {
        let ids: Vec<String> = self.running.keys().cloned().collect();
        for id in ids {
            self.stop(&id);
        }
    }

    pub fn status(&mut self, module_id: &str) -> Value {
        self.reap_dead();
        if let Some(svc) = self.running.get(module_id) {
            service_status_json(module_id, svc)
        } else {
            json!({
                "success": true,
                "moduleId": module_id,
                "running": false,
                "port": null,
                "url": null,
                "browseUrl": null,
                "docsUrl": null,
            })
        }
    }
}

fn service_status_json(module_id: &str, svc: &RunningService) -> Value {
    let base = format!("http://localhost:{}", svc.port);
    let browse = if svc.browse_path.starts_with('/') {
        format!("{base}{}", svc.browse_path)
    } else {
        format!("{base}/{}", svc.browse_path)
    };
    let docs = if svc.docs_path.starts_with('/') {
        format!("{base}{}", svc.docs_path)
    } else {
        format!("{base}/{}", svc.docs_path)
    };
    json!({
        "success": true,
        "moduleId": module_id,
        "running": true,
        "port": svc.port,
        "pid": svc.child.id(),
        "uptimeSecs": svc.started_at.elapsed().as_secs(),
        "url": base,
        "browseUrl": browse,
        "docsUrl": docs,
    })
}

// ============================================================================
// Core API v1 Router (Gateway WS, On-Demand osu! Memory, Per-Module Storage)
// ============================================================================

#[derive(Clone)]
pub struct CoreApiState {
    pub module_manager: Arc<ModuleManager>,
    pub module_data_dir: PathBuf,
    pub active_window_module_id: Arc<RwLock<Option<String>>>,
    pub app_handle: Arc<RwLock<Option<AppHandle>>>,
    pub playback_state: Arc<RwLock<Option<Value>>>,
    pub playback_tx: broadcast::Sender<Value>,
    pub osu_memory: Arc<OsuMemoryHub>,
}

#[derive(Deserialize)]
struct ModuleQuery {
    module: Option<String>,
}

#[derive(Deserialize)]
struct GatewayIncoming {
    op: String,
    #[serde(default)]
    t: Option<String>,
    #[serde(default)]
    d: Value,
}

#[derive(Serialize)]
struct GatewayOutgoing {
    op: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    t: Option<&'static str>,
    d: Value,
}

pub fn build_core_api_router(state: CoreApiState) -> Router {
    Router::new()
        .route("/api/info", get(handle_api_info))
        .route("/api/osu/memory", get(handle_api_osu_memory))
        .route("/api/storage", get(handle_storage_list))
        .route(
            "/api/storage/{*key}",
            get(handle_storage_get)
                .put(handle_storage_put)
                .delete(handle_storage_delete),
        )
        .route("/ws/gateway", get(handle_ws_gateway))
        .with_state(state)
}

pub fn resolve_module_id(
    headers: &HeaderMap,
    query_module: Option<&str>,
    active_window_module_id: &Arc<RwLock<Option<String>>>,
) -> Option<String> {
    if let Some(val) = headers.get("x-sosu-module").and_then(|v| v.to_str().ok()) {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    if let Some(m) = query_module.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(m.to_string());
    }
    active_window_module_id.read().ok().and_then(|g| g.clone())
}

fn perm_error_response(status: StatusCode, msg: String, required_intent: &str) -> axum::response::Response {
    (
        status,
        Json(json!({
            "success": false,
            "error": msg,
            "requiredIntent": required_intent,
        })),
    )
        .into_response()
}

async fn handle_api_info(AxumState(state): AxumState<CoreApiState>) -> impl IntoResponse {
    Json(json!({
        "apiVersion": HOST_API_VERSION,
        "availableIntents": ALL_INTENTS,
        "osuMemorySupported": cfg!(target_os = "windows"),
        "osuMemorySubscribers": state.osu_memory.subscriber_count(),
        "endpoints": {
            "gateway": "/ws/gateway",
            "playback": "/api/playback",
            "playbackWs": "/ws/playback",
            "playbackCover": "/api/playback/cover",
            "playbackControl": "/api/playback/control",
            "beatmap": "/api/beatmap",
            "osuMemory": "/api/osu/memory",
            "storage": "/api/storage",
        }
    }))
}

async fn handle_api_osu_memory(
    AxumState(state): AxumState<CoreApiState>,
    headers: HeaderMap,
    Query(q): Query<ModuleQuery>,
) -> impl IntoResponse {
    let mod_id = resolve_module_id(&headers, q.module.as_deref(), &state.active_window_module_id);
    if let Err((code, msg)) = check_module_intent(&state.module_manager, mod_id.as_deref(), "osu.memory") {
        return perm_error_response(code, msg, "osu.memory");
    }
    Json(state.osu_memory.latest_snapshot()).into_response()
}

// ============================================================================
// Isolated Per-Module Storage API (/api/storage)
// ============================================================================

async fn handle_storage_list(
    AxumState(state): AxumState<CoreApiState>,
    headers: HeaderMap,
    Query(q): Query<ModuleQuery>,
) -> impl IntoResponse {
    let mod_id = resolve_module_id(&headers, q.module.as_deref(), &state.active_window_module_id);
    let id = match check_module_intent(&state.module_manager, mod_id.as_deref(), "storage.read") {
        Ok(id) => id,
        Err((code, msg)) => return perm_error_response(code, msg, "storage.read"),
    };
    let root = state.module_data_dir.join(&id);
    let mut keys = Vec::new();
    if root.is_dir() {
        for entry in walkdir::WalkDir::new(&root).max_depth(6).into_iter().flatten() {
            if entry.file_type().is_file() {
                if let Ok(rel) = entry.path().strip_prefix(&root) {
                    keys.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
    keys.sort();
    Json(json!({ "success": true, "moduleId": id, "keys": keys })).into_response()
}

async fn handle_storage_get(
    AxumState(state): AxumState<CoreApiState>,
    headers: HeaderMap,
    Query(q): Query<ModuleQuery>,
    AxumPath(key): AxumPath<String>,
) -> impl IntoResponse {
    let mod_id = resolve_module_id(&headers, q.module.as_deref(), &state.active_window_module_id);
    let id = match check_module_intent(&state.module_manager, mod_id.as_deref(), "storage.read") {
        Ok(id) => id,
        Err((code, msg)) => return perm_error_response(code, msg, "storage.read"),
    };
    let root = state.module_data_dir.join(&id);
    let Some(target) = safe_join_inside(&root, &key) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let mime = guess_mime(&target);
    match tokio::fs::read(&target).await {
        Ok(bytes) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "no-cache")],
            bytes,
        )
            .into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn handle_storage_put(
    AxumState(state): AxumState<CoreApiState>,
    headers: HeaderMap,
    Query(q): Query<ModuleQuery>,
    AxumPath(key): AxumPath<String>,
    body: Bytes,
) -> impl IntoResponse {
    let mod_id = resolve_module_id(&headers, q.module.as_deref(), &state.active_window_module_id);
    let id = match check_module_intent(&state.module_manager, mod_id.as_deref(), "storage.write") {
        Ok(id) => id,
        Err((code, msg)) => return perm_error_response(code, msg, "storage.write"),
    };
    if body.len() > MAX_STORAGE_FILE_BYTES {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(json!({ "success": false, "error": "File exceeds 10 MiB limit" })),
        )
            .into_response();
    }
    let root = state.module_data_dir.join(&id);
    let Some(target) = safe_join_inside(&root, &key) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if let Some(parent) = target.parent() {
        if let Err(e) = tokio::fs::create_dir_all(parent).await {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "success": false, "error": e.to_string() })),
            )
                .into_response();
        }
    }
    match tokio::fs::write(&target, &body).await {
        Ok(()) => Json(json!({ "success": true, "key": key, "bytes": body.len() })).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "success": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn handle_storage_delete(
    AxumState(state): AxumState<CoreApiState>,
    headers: HeaderMap,
    Query(q): Query<ModuleQuery>,
    AxumPath(key): AxumPath<String>,
) -> impl IntoResponse {
    let mod_id = resolve_module_id(&headers, q.module.as_deref(), &state.active_window_module_id);
    let id = match check_module_intent(&state.module_manager, mod_id.as_deref(), "storage.write") {
        Ok(id) => id,
        Err((code, msg)) => return perm_error_response(code, msg, "storage.write"),
    };
    let root = state.module_data_dir.join(&id);
    let Some(target) = safe_join_inside(&root, &key) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if target.is_file() {
        let _ = tokio::fs::remove_file(&target).await;
        Json(json!({ "success": true, "deleted": key })).into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

// ============================================================================
// Gateway WebSocket (/ws/gateway) — Manifest Intent-Based, No Tokens
// ============================================================================

async fn handle_ws_gateway(
    ws: WebSocketUpgrade,
    AxumState(state): AxumState<CoreApiState>,
    headers: HeaderMap,
    Query(q): Query<ModuleQuery>,
) -> impl IntoResponse {
    let pre_module = resolve_module_id(&headers, q.module.as_deref(), &state.active_window_module_id);
    ws.on_upgrade(move |socket| serve_ws_gateway(socket, state, pre_module))
}

async fn send_gw(socket: &mut WebSocket, msg: &GatewayOutgoing) -> bool {
    if let Ok(text) = serde_json::to_string(msg) {
        return socket.send(Message::Text(text.into())).await.is_ok();
    }
    false
}

async fn serve_ws_gateway(
    mut socket: WebSocket,
    state: CoreApiState,
    pre_module: Option<String>,
) {
    let hello = GatewayOutgoing {
        op: "HELLO",
        t: None,
        d: json!({
            "apiVersion": HOST_API_VERSION,
            "heartbeatInterval": HEARTBEAT_INTERVAL_MS,
            "availableIntents": ALL_INTENTS,
        }),
    };
    if !send_gw(&mut socket, &hello).await {
        return;
    }

    let (module_id, allowed_intents, subscribed_intents) = loop {
        let Some(Ok(frame)) = socket.recv().await else {
            return;
        };
        let text = match frame {
            Message::Text(t) => t.to_string(),
            Message::Close(_) => return,
            _ => continue,
        };
        let Ok(incoming) = serde_json::from_str::<GatewayIncoming>(&text) else {
            let _ = send_gw(
                &mut socket,
                &GatewayOutgoing {
                    op: "ERROR",
                    t: None,
                    d: json!({ "code": 4000, "message": "Malformed JSON frame" }),
                },
            )
            .await;
            continue;
        };
        if incoming.op == "PING" {
            let ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let _ = send_gw(&mut socket, &GatewayOutgoing { op: "PONG", t: None, d: json!({ "ts": ts }) }).await;
            continue;
        }
        if incoming.op != "IDENTIFY" {
            let _ = send_gw(
                &mut socket,
                &GatewayOutgoing {
                    op: "ERROR",
                    t: None,
                    d: json!({ "code": 4002, "message": "Expected IDENTIFY frame first" }),
                },
            )
            .await;
            continue;
        }

        let mod_id = incoming
            .d
            .get("moduleId")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| pre_module.clone());

        let Some(id) = mod_id else {
            let _ = send_gw(
                &mut socket,
                &GatewayOutgoing {
                    op: "ERROR",
                    t: None,
                    d: json!({ "code": 4001, "message": "Missing moduleId" }),
                },
            )
            .await;
            return;
        };

        let Ok(status) = state.module_manager.status(&id) else {
            let _ = send_gw(
                &mut socket,
                &GatewayOutgoing {
                    op: "ERROR",
                    t: None,
                    d: json!({ "code": 4001, "message": format!("Unknown module '{id}'") }),
                },
            )
            .await;
            return;
        };
        if !status.installed {
            let _ = send_gw(
                &mut socket,
                &GatewayOutgoing {
                    op: "ERROR",
                    t: None,
                    d: json!({ "code": 4003, "message": format!("Module '{id}' is not installed") }),
                },
            )
            .await;
            return;
        }

        let allowed: HashSet<String> = status.intents.into_iter().collect();
        let requested: Vec<String> = incoming
            .d
            .get("intents")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_else(|| allowed.iter().cloned().collect());

        let mut granted: HashSet<String> = HashSet::new();
        for intent in requested {
            if allowed.contains("*") || allowed.contains(&intent) {
                granted.insert(intent);
            }
        }

        let mut granted_list: Vec<&String> = granted.iter().collect();
        granted_list.sort();
        let ready = GatewayOutgoing {
            op: "READY",
            t: None,
            d: json!({
                "moduleId": id,
                "grantedIntents": granted_list,
            }),
        };
        if !send_gw(&mut socket, &ready).await {
            return;
        }
        break (id, allowed, granted);
    };

    let _ = &module_id;
    let want_playback = subscribed_intents.contains("playback.read") || subscribed_intents.contains("*");
    let want_osu_memory = subscribed_intents.contains("osu.memory") || subscribed_intents.contains("*");

    let mut playback_rx = state.playback_tx.subscribe();
    if want_playback {
        if let Some(pb) = state.playback_state.read().ok().and_then(|g| g.clone()) {
            if !send_gw(
                &mut socket,
                &GatewayOutgoing {
                    op: "DISPATCH",
                    t: Some("PLAYBACK_UPDATE"),
                    d: pb,
                },
            )
            .await
            {
                return;
            }
        }
    }

    let mut osu_sub = if want_osu_memory {
        let sub = state.osu_memory.subscribe();
        let snap = sub.rx.borrow().clone();
        if !send_gw(
            &mut socket,
            &GatewayOutgoing {
                op: "DISPATCH",
                t: Some("OSU_MEMORY_UPDATE"),
                d: snap,
            },
        )
        .await
        {
            return;
        }
        Some(sub)
    } else {
        None
    };

    loop {
        tokio::select! {
            res = playback_rx.recv(), if want_playback => {
                match res {
                    Ok(pb) => {
                        if !send_gw(&mut socket, &GatewayOutgoing {
                            op: "DISPATCH",
                            t: Some("PLAYBACK_UPDATE"),
                            d: pb,
                        }).await {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            res = async {
                match osu_sub.as_mut() {
                    Some(sub) => sub.rx.changed().await,
                    None => std::future::pending().await,
                }
            } => {
                if res.is_err() {
                    break;
                }
                if let Some(sub) = osu_sub.as_ref() {
                    let snap = sub.rx.borrow().clone();
                    if !send_gw(&mut socket, &GatewayOutgoing {
                        op: "DISPATCH",
                        t: Some("OSU_MEMORY_UPDATE"),
                        d: snap,
                    }).await {
                        break;
                    }
                }
            }
            msg = socket.recv() => {
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        let Ok(incoming) = serde_json::from_str::<GatewayIncoming>(&text) else {
                            continue;
                        };
                        match incoming.op.as_str() {
                            "PING" => {
                                let ts = SystemTime::now()
                                    .duration_since(UNIX_EPOCH)
                                    .map(|d| d.as_millis() as u64)
                                    .unwrap_or(0);
                                if !send_gw(&mut socket, &GatewayOutgoing { op: "PONG", t: None, d: json!({ "ts": ts }) }).await {
                                    break;
                                }
                            }
                            "COMMAND" => {
                                if incoming.t.as_deref() == Some("PLAYBACK_CONTROL") {
                                    let can_control = allowed_intents.contains("*")
                                        || allowed_intents.contains("playback.control");
                                    if !can_control {
                                        let _ = send_gw(&mut socket, &GatewayOutgoing {
                                            op: "ERROR",
                                            t: None,
                                            d: json!({ "code": 4003, "message": "Missing intent: playback.control" }),
                                        }).await;
                                    } else if let Some(action) = incoming.d.get("action").and_then(|v| v.as_str()) {
                                        dispatch_playback_action(&state, action);
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                }
            }
        }
    }
}

fn dispatch_playback_action(state: &CoreApiState, action: &str) {
    let app = state.app_handle.read().ok().and_then(|g| g.clone());
    let Some(app) = app else {
        return;
    };
    if action == "restore-main" {
        if let Some(main_win) = app.get_webview_window("main") {
            let _ = main_win.show();
            let _ = main_win.unminimize();
            let _ = main_win.set_focus();
        }
        return;
    }
    let _ = app.emit_to("main", "module-playback-control", action.to_string());
}

// ============================================================================
// Helpers
// ============================================================================

pub fn safe_join_inside(root: &Path, rel: &str) -> Option<PathBuf> {
    let decoded = urlencoding::decode(rel).ok()?;
    let trimmed = decoded.trim_start_matches(['/', '\\']);
    if trimmed.is_empty() {
        return None;
    }
    let rel_path = Path::new(trimmed);
    let mut clean = PathBuf::new();
    for comp in rel_path.components() {
        match comp {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            _ => return None,
        }
    }
    if clean.as_os_str().is_empty() {
        return None;
    }
    Some(root.join(clean))
}

fn guess_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("json") => "application/json; charset=utf-8",
        Some("html") | Some("htm") => "text/html; charset=utf-8",
        Some("js") | Some("mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("txt") | Some("osu") | Some("osb") | Some("ini") => "text/plain; charset=utf-8",
        Some("mp3") => "audio/mpeg",
        Some("ogg") => "audio/ogg",
        Some("wav") => "audio/wav",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intent_check_enforces_manifest_permissions() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("sosu-intent-test-{nonce}"));
        let mod_dir = root.join("test-mod");
        std::fs::create_dir_all(&mod_dir).unwrap();
        std::fs::write(mod_dir.join("index.html"), b"<html></html>").unwrap();
        std::fs::write(
            mod_dir.join("manifest.json"),
            serde_json::to_vec(&json!({
                "id": "test-mod",
                "name": "Test Mod",
                "intents": ["playback.read", "window.control"]
            }))
            .unwrap(),
        )
        .unwrap();

        let mgr = ModuleManager::new(root.clone());
        assert!(check_module_intent(&mgr, Some("test-mod"), "playback.read").is_ok());
        assert!(check_module_intent(&mgr, Some("test-mod"), "window.control").is_ok());
        assert_eq!(
            check_module_intent(&mgr, Some("test-mod"), "playback.control")
                .unwrap_err()
                .0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            check_module_intent(&mgr, Some("unknown-mod"), "playback.read")
                .unwrap_err()
                .0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            check_module_intent(&mgr, None, "playback.read")
                .unwrap_err()
                .0,
            StatusCode::BAD_REQUEST
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn safe_join_inside_blocks_path_traversal() {
        let root = PathBuf::from("C:\\data");
        assert!(safe_join_inside(&root, "../secret.txt").is_none());
        assert!(safe_join_inside(&root, "a/../../b").is_none());
        assert!(safe_join_inside(&root, "").is_none());
        assert_eq!(
            safe_join_inside(&root, "themes/default/config.json").unwrap(),
            root.join("themes").join("default").join("config.json")
        );
    }
}

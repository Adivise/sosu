use axum::body::Bytes;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Instant;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, oneshot};
use tower_http::cors::{Any, CorsLayer};

use crate::services::module_api::{safe_join_inside, OsuMemoryHub, OsuMemorySubscription};
use crate::services::module_manager::ModuleServiceConfig;

const MAX_WRITE_BYTES: usize = 10 * 1024 * 1024;

pub struct RunningHostedServer {
    pub port: u16,
    pub browse_path: String,
    pub docs_path: String,
    pub started_at: Instant,
    pub clients: Arc<AtomicUsize>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl RunningHostedServer {
    pub fn stop(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }

    pub fn status_json(&self, module_id: &str) -> Value {
        let base = format!("http://localhost:{}", self.port);
        let browse = join_url(&base, &self.browse_path);
        let docs = join_url(&base, &self.docs_path);
        json!({
            "success": true,
            "moduleId": module_id,
            "mode": "hosted",
            "running": true,
            "port": self.port,
            "clients": self.clients.load(Ordering::Relaxed),
            "uptimeSecs": self.started_at.elapsed().as_secs(),
            "url": base,
            "browseUrl": browse,
            "docsUrl": docs,
        })
    }
}

fn join_url(base: &str, path: &str) -> String {
    if path.starts_with('/') {
        format!("{base}{path}")
    } else {
        format!("{base}/{path}")
    }
}

#[derive(Clone)]
struct HostedState {
    module_id: String,
    module_dir: PathBuf,
    data_dir: PathBuf,
    port: u16,
    started_at: Instant,
    cfg: Arc<ModuleServiceConfig>,
    intents: Arc<HashSet<String>>,
    playback_state: Arc<RwLock<Option<Value>>>,
    playback_tx: broadcast::Sender<Value>,
    osu_memory: Arc<OsuMemoryHub>,
    clients: Arc<AtomicUsize>,
    channels: Arc<HashMap<String, broadcast::Sender<String>>>,
}

impl HostedState {
    fn has_intent(&self, intent: &str) -> bool {
        self.intents.contains("*") || self.intents.contains(intent)
    }

    fn resolve_target(&self, spec: &str) -> Option<PathBuf> {
        if let Some(rest) = spec.strip_prefix("$DATA_DIR/") {
            safe_join_inside(&self.data_dir, rest)
        } else if spec == "$DATA_DIR" {
            Some(self.data_dir.clone())
        } else if let Some(rest) = spec.strip_prefix("$MODULE_DIR/") {
            safe_join_inside(&self.module_dir, rest)
        } else if spec == "$MODULE_DIR" {
            Some(self.module_dir.clone())
        } else {
            safe_join_inside(&self.module_dir, spec)
        }
    }
}

#[derive(Deserialize)]
struct FsQuery {
    #[serde(default)]
    path: String,
    #[serde(default)]
    recursive: bool,
}

#[derive(Deserialize)]
struct OpenFolderBody {
    #[serde(default)]
    path: String,
}

#[derive(Deserialize)]
struct SeedBody {
    src: String,
    dst: String,
    #[serde(default)]
    overwrite: bool,
}

#[derive(Deserialize)]
struct BroadcastBody {
    channel: String,
    payload: Value,
}

pub struct HostedServerDeps {
    pub module_id: String,
    pub module_dir: PathBuf,
    pub data_dir: PathBuf,
    pub intents: Vec<String>,
    pub playback_state: Arc<RwLock<Option<Value>>>,
    pub playback_tx: broadcast::Sender<Value>,
    pub osu_memory: Arc<OsuMemoryHub>,
}

pub async fn start_hosted_server(
    deps: HostedServerDeps,
    cfg: &ModuleServiceConfig,
    port_override: Option<u16>,
) -> Result<RunningHostedServer, String> {
    let intents_set: HashSet<String> = deps.intents.into_iter().collect();
    let has = |intent: &str| intents_set.contains("*") || intents_set.contains(intent);

    // Validate that all declared streams/json/media match the module's declared intents.
    for intent in cfg.streams.values().chain(cfg.json.values()) {
        if !has(intent) {
            return Err(format!(
                "Module '{}' declares endpoint requiring intent '{}' without requesting it in intents",
                deps.module_id, intent
            ));
        }
    }
    for media_kind in cfg.media.values() {
        if media_kind == "playback.cover" && !has("playback.read") {
            return Err(format!(
                "Module '{}' declares media 'playback.cover' without 'playback.read' intent",
                deps.module_id
            ));
        }
    }

    let _ = std::fs::create_dir_all(&deps.data_dir);

    // Move/seed bundled files into $DATA_DIR if missing and remove seed source from $MODULE_DIR
    apply_module_seeds(&deps.module_dir, &deps.data_dir, &cfg.seed);

    let port = port_override.or(cfg.default_port).unwrap_or(3737);
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .map_err(|e| format!("Failed to bind hosted server on port {port}: {e}"))?;

    let mut channel_map = HashMap::new();
    for ch in &cfg.channels {
        let (tx, _) = broadcast::channel::<String>(64);
        channel_map.insert(ch.clone(), tx);
    }

    let needs_osu_memory = cfg.streams.values().any(|s| s == "osu.memory")
        || cfg.json.values().any(|s| s == "osu.memory");
    let osu_hold: Option<OsuMemorySubscription> = if needs_osu_memory && has("osu.memory") {
        Some(deps.osu_memory.subscribe())
    } else {
        None
    };

    let clients = Arc::new(AtomicUsize::new(0));
    let started_at = Instant::now();

    let state = HostedState {
        module_id: deps.module_id.clone(),
        module_dir: deps.module_dir,
        data_dir: deps.data_dir,
        port,
        started_at,
        cfg: Arc::new(cfg.clone()),
        intents: Arc::new(intents_set),
        playback_state: deps.playback_state,
        playback_tx: deps.playback_tx,
        osu_memory: deps.osu_memory,
        clients: clients.clone(),
        channels: Arc::new(channel_map),
    };

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    let router = Router::new()
        .route("/status", get(handle_status))
        .route("/_sosu/fs/list", get(handle_fs_list))
        .route("/_sosu/fs/read", get(handle_fs_read))
        .route("/_sosu/fs/write", put(handle_fs_write))
        .route("/_sosu/fs", delete(handle_fs_delete))
        .route("/_sosu/fs/open", post(handle_fs_open))
        .route("/_sosu/fs/seed", post(handle_fs_seed))
        .route("/_sosu/broadcast", post(handle_broadcast))
        .fallback(handle_fallback)
        .with_state(state)
        .layer(cors);

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        let _hold = osu_hold;
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async {
                let _ = shutdown_rx.await;
            })
            .await;
        drop(_hold);
    });

    Ok(RunningHostedServer {
        port,
        browse_path: cfg.browse_path.clone().unwrap_or_else(|| "/".to_string()),
        docs_path: cfg.docs_path.clone().unwrap_or_else(|| "/docs".to_string()),
        started_at,
        clients,
        shutdown_tx: Some(shutdown_tx),
    })
}

/// Seed bundled files from `$MODULE_DIR/<src>` into `$DATA_DIR/<dst>` (preserving any existing
/// user files), then remove the seed source from `$MODULE_DIR` (and any empty parent directories
/// inside `$MODULE_DIR`) so seed assets only live under `module-data/<id>`.
pub fn apply_module_seeds(
    module_dir: &Path,
    data_dir: &Path,
    seed: &HashMap<String, String>,
) {
    if seed.is_empty() {
        return;
    }
    let _ = std::fs::create_dir_all(data_dir);
    for (src_rel, dst_spec) in seed {
        let dst_rel = dst_spec.strip_prefix("$DATA_DIR/").unwrap_or(dst_spec);
        let (Some(src), Some(dst)) = (
            safe_join_inside(module_dir, src_rel),
            safe_join_inside(data_dir, dst_rel),
        ) else {
            continue;
        };
        if !src.exists() {
            continue;
        }
        seed_copy_missing(&src, &dst);
        if src.is_dir() {
            let _ = std::fs::remove_dir_all(&src);
        } else {
            let _ = std::fs::remove_file(&src);
        }
        // Clean up empty parent directories inside module_dir (e.g. `widgets/` or `overlays/`)
        let mut cur = src.parent().map(|p| p.to_path_buf());
        while let Some(dir) = cur {
            if dir == module_dir || !dir.starts_with(module_dir) {
                break;
            }
            let is_empty = std::fs::read_dir(&dir)
                .map(|mut it| it.next().is_none())
                .unwrap_or(false);
            if is_empty {
                let _ = std::fs::remove_dir(&dir);
                cur = dir.parent().map(|p| p.to_path_buf());
            } else {
                break;
            }
        }
    }
}

fn seed_copy_missing(src: &Path, dst: &Path) {
    if src.is_file() {
        if !dst.exists() {
            if let Some(p) = dst.parent() {
                let _ = std::fs::create_dir_all(p);
            }
            let _ = std::fs::copy(src, dst);
        }
        return;
    }
    if src.is_dir() {
        let _ = std::fs::create_dir_all(dst);
        if let Ok(entries) = std::fs::read_dir(src) {
            for entry in entries.flatten() {
                let p = entry.path();
                let target = dst.join(entry.file_name());
                seed_copy_missing(&p, &target);
            }
        }
    }
}

fn copy_dir_overwrite(src: &Path, dst: &Path) {
    if src.is_file() {
        if let Some(p) = dst.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        let _ = std::fs::copy(src, dst);
        return;
    }
    if src.is_dir() {
        let _ = std::fs::create_dir_all(dst);
        if let Ok(entries) = std::fs::read_dir(src) {
            for entry in entries.flatten() {
                let p = entry.path();
                let target = dst.join(entry.file_name());
                copy_dir_overwrite(&p, &target);
            }
        }
    }
}

async fn handle_status(State(state): State<HostedState>) -> impl IntoResponse {
    let snap = state.osu_memory.latest_snapshot();
    let osu_attached = snap.get("attached").and_then(|v| v.as_bool()).unwrap_or(false);
    Json(json!({
        "success": true,
        "running": true,
        "mode": "hosted",
        "moduleId": state.module_id,
        "port": state.port,
        "clients": state.clients.load(Ordering::Relaxed),
        "uptimeSecs": state.started_at.elapsed().as_secs(),
        "osuAttached": osu_attached,
    }))
}

// ============================================================================
// Generic Per-Module Filesystem API (/_sosu/fs/*) jailed inside $DATA_DIR
// ============================================================================

async fn handle_fs_list(
    State(state): State<HostedState>,
    Query(q): Query<FsQuery>,
) -> impl IntoResponse {
    if !state.has_intent("storage.read") {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "success": false, "error": "Missing intent 'storage.read'" })),
        )
            .into_response();
    }
    let root = if q.path.trim().is_empty() {
        state.data_dir.clone()
    } else {
        match safe_join_inside(&state.data_dir, &q.path) {
            Some(p) => p,
            None => return StatusCode::BAD_REQUEST.into_response(),
        }
    };
    if !root.is_dir() {
        return Json(json!({ "success": true, "entries": [] })).into_response();
    }
    let mut entries = Vec::new();
    if q.recursive {
        for entry in walkdir::WalkDir::new(&root).max_depth(8).into_iter().flatten() {
            if entry.path() == root {
                continue;
            }
            if let Ok(rel) = entry.path().strip_prefix(&root) {
                let meta = entry.metadata().ok();
                entries.push(json!({
                    "name": entry.file_name().to_string_lossy(),
                    "path": rel.to_string_lossy().replace('\\', "/"),
                    "isDir": entry.file_type().is_dir(),
                    "size": meta.map(|m| m.len()).unwrap_or(0),
                }));
            }
        }
    } else if let Ok(rd) = std::fs::read_dir(&root) {
        for entry in rd.flatten() {
            let p = entry.path();
            let meta = entry.metadata().ok();
            entries.push(json!({
                "name": entry.file_name().to_string_lossy(),
                "path": entry.file_name().to_string_lossy(),
                "isDir": p.is_dir(),
                "size": meta.map(|m| m.len()).unwrap_or(0),
            }));
        }
    }
    entries.sort_by(|a, b| {
        a.get("path")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .cmp(b.get("path").and_then(|v| v.as_str()).unwrap_or(""))
    });
    Json(json!({ "success": true, "entries": entries })).into_response()
}

async fn handle_fs_read(
    State(state): State<HostedState>,
    Query(q): Query<FsQuery>,
) -> impl IntoResponse {
    if !state.has_intent("storage.read") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(target) = safe_join_inside(&state.data_dir, &q.path) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    serve_file_path(&target).await
}

async fn handle_fs_write(
    State(state): State<HostedState>,
    Query(q): Query<FsQuery>,
    body: Bytes,
) -> impl IntoResponse {
    if !state.has_intent("storage.write") {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "success": false, "error": "Missing intent 'storage.write'" })),
        )
            .into_response();
    }
    if body.len() > MAX_WRITE_BYTES {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(json!({ "success": false, "error": "File exceeds 10 MiB limit" })),
        )
            .into_response();
    }
    let Some(target) = safe_join_inside(&state.data_dir, &q.path) else {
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
        Ok(()) => Json(json!({ "success": true, "path": q.path, "bytes": body.len() })).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "success": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn handle_fs_delete(
    State(state): State<HostedState>,
    Query(q): Query<FsQuery>,
) -> impl IntoResponse {
    if !state.has_intent("storage.write") {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "success": false, "error": "Missing intent 'storage.write'" })),
        )
            .into_response();
    }
    if q.path.trim().is_empty() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let Some(target) = safe_join_inside(&state.data_dir, &q.path) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let res = if target.is_dir() {
        tokio::fs::remove_dir_all(&target).await
    } else if target.is_file() {
        tokio::fs::remove_file(&target).await
    } else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "success": false, "error": "Not found" })),
        )
            .into_response();
    };
    match res {
        Ok(()) => Json(json!({ "success": true })).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "success": false, "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn handle_fs_open(
    State(state): State<HostedState>,
    Json(body): Json<OpenFolderBody>,
) -> impl IntoResponse {
    if !state.has_intent("storage.read") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let target = if body.path.trim().is_empty() {
        state.data_dir.clone()
    } else {
        match safe_join_inside(&state.data_dir, &body.path) {
            Some(p) => p,
            None => return StatusCode::BAD_REQUEST.into_response(),
        }
    };
    let dir = if target.is_dir() {
        target
    } else {
        state.data_dir.clone()
    };
    let _ = std::fs::create_dir_all(&dir);
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer").arg(&dir).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(&dir).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("xdg-open").arg(&dir).spawn();
    }
    Json(json!({ "success": true })).into_response()
}

async fn handle_fs_seed(
    State(state): State<HostedState>,
    Json(body): Json<SeedBody>,
) -> impl IntoResponse {
    if !state.has_intent("storage.write") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(src) = safe_join_inside(&state.module_dir, &body.src) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Some(dst) = safe_join_inside(&state.data_dir, &body.dst) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if !src.exists() {
        return StatusCode::NOT_FOUND.into_response();
    }
    if body.overwrite {
        copy_dir_overwrite(&src, &dst);
    } else {
        seed_copy_missing(&src, &dst);
    }
    Json(json!({ "success": true })).into_response()
}

async fn handle_broadcast(
    State(state): State<HostedState>,
    Json(body): Json<BroadcastBody>,
) -> impl IntoResponse {
    if let Some(tx) = state.channels.get(&body.channel) {
        let _ = tx.send(body.payload.to_string());
        Json(json!({ "success": true })).into_response()
    } else {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "success": false, "error": "Unknown channel" })),
        )
            .into_response()
    }
}

// ============================================================================
// Universal Declarative Router (Streams, Channels, JSON, Media, Static Routes)
// ============================================================================

async fn handle_fallback(
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
    State(state): State<HostedState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let raw_path = uri.path();
    let path = if raw_path.len() > 1 {
        raw_path.trim_end_matches('/')
    } else {
        raw_path
    };

    // 1. WebSocket upgrades (declared streams & pub/sub channels)
    if let Ok(ws) = ws {
        if let Some(stream_kind) = state.cfg.streams.get(path).or_else(|| state.cfg.streams.get(raw_path)) {
            let kind = stream_kind.clone();
            return ws
                .on_upgrade(move |socket| serve_stream_ws(socket, state, kind))
                .into_response();
        }
        if let Some(tx) = state.channels.get(path).or_else(|| state.channels.get(raw_path)).cloned() {
            let referer = headers
                .get(header::REFERER)
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string());
            return ws
                .on_upgrade(move |socket| serve_channel_ws(socket, state, tx, referer))
                .into_response();
        }
        return StatusCode::NOT_FOUND.into_response();
    }

    // 2. Declared JSON snapshot endpoints
    if let Some(kind) = state.cfg.json.get(path).or_else(|| state.cfg.json.get(raw_path)) {
        return serve_json_snapshot(&state, kind);
    }

    // 3. Declared Media endpoints
    if let Some(kind) = state.cfg.media.get(path).or_else(|| state.cfg.media.get(raw_path)) {
        return serve_media(&state, kind).await;
    }

    // 4. Exact route match
    if let Some(target_spec) = state.cfg.routes.get(path).or_else(|| state.cfg.routes.get(raw_path)) {
        if let Some(target) = state.resolve_target(target_spec) {
            return serve_file_or_index(&target).await;
        }
    }

    // 5. Root redirect to browsePath if "/" wasn't mapped explicitly
    if raw_path == "/" {
        if let Some(browse) = state.cfg.browse_path.as_deref() {
            if !browse.is_empty() && browse != "/" {
                return Redirect::temporary(browse).into_response();
            }
        }
    }

    // 6. Prefix wildcard routes (longest prefix wins), e.g. "/widget/*" -> "$DATA_DIR/themes/*"
    let mut best_match: Option<(&str, &str)> = None;
    for (pattern, target_spec) in &state.cfg.routes {
        let Some(prefix) = pattern.strip_suffix("/*") else {
            continue;
        };
        let matched = if prefix.is_empty() {
            raw_path.starts_with('/')
        } else {
            raw_path == prefix || raw_path.starts_with(&format!("{prefix}/"))
        };
        if matched {
            let better = best_match
                .map(|(best_p, _)| prefix.len() > best_p.len())
                .unwrap_or(true);
            if better {
                best_match = Some((prefix, target_spec.as_str()));
            }
        }
    }

    if let Some((prefix, target_spec)) = best_match {
        let base_spec = target_spec.strip_suffix("/*").unwrap_or(target_spec);
        let rel = raw_path
            .strip_prefix(prefix)
            .unwrap_or("")
            .trim_start_matches('/');
        if let Some(base_dir) = state.resolve_target(base_spec) {
            let target = if rel.is_empty() {
                base_dir
            } else {
                match safe_join_inside(&base_dir, rel) {
                    Some(p) => p,
                    None => return StatusCode::BAD_REQUEST.into_response(),
                }
            };
            return serve_file_or_index(&target).await;
        }
    }

    StatusCode::NOT_FOUND.into_response()
}

fn serve_json_snapshot(state: &HostedState, kind: &str) -> Response {
    match kind {
        "playback.read" => {
            let pb = state
                .playback_state
                .read()
                .ok()
                .and_then(|g| g.clone())
                .unwrap_or_else(|| json!({}));
            Json(pb).into_response()
        }
        "osu.memory" => {
            let snap = state.osu_memory.latest_snapshot();
            let pkt = snap.get("packet").filter(|v| !v.is_null()).cloned().unwrap_or_else(default_osu_packet);
            Json(pkt).into_response()
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn serve_media(state: &HostedState, kind: &str) -> Response {
    if kind != "playback.cover" {
        return StatusCode::NOT_FOUND.into_response();
    }
    let img_path = state.playback_state.read().ok().and_then(|g| {
        g.as_ref()
            .and_then(|v| v.get("imageFile").and_then(|s| s.as_str()).map(|s| s.to_string()))
    });
    let Some(img_str) = img_path else {
        return StatusCode::NOT_FOUND.into_response();
    };
    serve_file_path(Path::new(&img_str)).await
}

async fn serve_file_or_index(target: &Path) -> Response {
    if target.is_dir() {
        serve_file_path(&target.join("index.html")).await
    } else {
        serve_file_path(target).await
    }
}

async fn serve_file_path(path: &Path) -> Response {
    if !path.is_file() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mime = guess_mime(path);
    match tokio::fs::read(path).await {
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

async fn serve_stream_ws(mut socket: WebSocket, state: HostedState, kind: String) {
    state.clients.fetch_add(1, Ordering::Relaxed);
    match kind.as_str() {
        "playback.read" => {
            let mut rx = state.playback_tx.subscribe();
            let initial = state
                .playback_state
                .read()
                .ok()
                .and_then(|g| g.clone())
                .unwrap_or_else(|| json!({}));
            if socket.send(Message::Text(initial.to_string().into())).await.is_err() {
                state.clients.fetch_sub(1, Ordering::Relaxed);
                return;
            }
            loop {
                tokio::select! {
                    res = rx.recv() => {
                        match res {
                            Ok(val) => {
                                if socket.send(Message::Text(val.to_string().into())).await.is_err() {
                                    break;
                                }
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                    }
                    msg = socket.recv() => {
                        match msg {
                            Some(Ok(Message::Ping(p))) => {
                                let _ = socket.send(Message::Pong(p)).await;
                            }
                            Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                            _ => {}
                        }
                    }
                }
            }
        }
        "osu.memory" => {
            let mut sub = state.osu_memory.subscribe();
            let initial = {
                let snap = sub.rx.borrow();
                snap.get("packet")
                    .filter(|v| !v.is_null())
                    .cloned()
                    .unwrap_or_else(default_osu_packet)
                    .to_string()
            };
            if socket.send(Message::Text(initial.into())).await.is_err() {
                state.clients.fetch_sub(1, Ordering::Relaxed);
                return;
            }
            loop {
                tokio::select! {
                    res = sub.rx.changed() => {
                        if res.is_err() {
                            break;
                        }
                        let text = {
                            let snap = sub.rx.borrow();
                            snap.get("packet")
                                .filter(|v| !v.is_null())
                                .cloned()
                                .unwrap_or_else(default_osu_packet)
                                .to_string()
                        };
                        if socket.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    msg = socket.recv() => {
                        match msg {
                            Some(Ok(Message::Ping(p))) => {
                                let _ = socket.send(Message::Pong(p)).await;
                            }
                            Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                            _ => {}
                        }
                    }
                }
            }
        }
        _ => {}
    }
    state.clients.fetch_sub(1, Ordering::Relaxed);
}

async fn serve_channel_ws(
    mut socket: WebSocket,
    state: HostedState,
    tx: broadcast::Sender<String>,
    referer: Option<String>,
) {
    state.clients.fetch_add(1, Ordering::Relaxed);
    let mut rx = tx.subscribe();
    loop {
        tokio::select! {
            res = rx.recv() => {
                match res {
                    Ok(text) => {
                        if socket.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            msg = socket.recv() => {
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        let raw = text.as_str();
                        if let Some(arg) = raw.strip_prefix("getSettings:") {
                            let reply = build_overlay_settings_reply(
                                &state.data_dir,
                                arg,
                                referer.as_deref(),
                            );
                            if socket.send(Message::Text(reply.into())).await.is_err() {
                                break;
                            }
                        } else if serde_json::from_str::<Value>(raw).is_ok() {
                            let _ = tx.send(raw.to_string());
                        }
                    }
                    Some(Ok(Message::Ping(p))) => {
                        let _ = socket.send(Message::Pong(p)).await;
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                }
            }
        }
    }
    state.clients.fetch_sub(1, Ordering::Relaxed);
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn extract_slug_from_referer(referer: &str) -> Option<String> {
    let after_scheme = referer.split_once("://").map(|(_, rest)| rest).unwrap_or(referer);
    let (_, path_part) = after_scheme.split_once('/')?;
    let path_only = path_part.split(['?', '#']).next().unwrap_or("");
    let first = path_only.split('/').find(|s| !s.is_empty())?;
    Some(percent_decode(first))
}

fn build_overlay_settings_reply(data_dir: &Path, arg: &str, referer: Option<&str>) -> String {
    let decoded = percent_decode(arg.trim().trim_matches('/'));
    let slug = if !decoded.is_empty() && decoded != "undefined" && decoded != "null" {
        Some(decoded)
    } else {
        referer.and_then(extract_slug_from_referer)
    };

    let mut map = serde_json::Map::new();
    if let Some(slug) = slug {
        let candidates = [
            format!("overlays/{slug}/settings.json"),
            format!("{slug}/settings.json"),
        ];
        for rel in &candidates {
            if let Some(path) = safe_join_inside(data_dir, rel) {
                if let Ok(content) = std::fs::read_to_string(&path) {
                    if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&content) {
                        for item in items {
                            if let (Some(id), Some(val)) = (
                                item.get("uniqueID").and_then(|v| v.as_str()),
                                item.get("value"),
                            ) {
                                map.insert(id.to_string(), val.clone());
                            }
                        }
                        break;
                    }
                }
            }
        }
    }

    json!({
        "command": "getSettings",
        "message": Value::Object(map)
    })
    .to_string()
}

fn default_osu_packet() -> Value {
    json!({
        "state": { "number": 0, "name": "menu" },
        "client": "none",
        "settings": {},
        "beatmap": {},
        "play": {},
        "resultsScreen": {}
    })
}

fn guess_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html") | Some("htm") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") | Some("mjs") => "application/javascript; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("txt") => "text/plain; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("mp3") => "audio/mpeg",
        Some("ogg") => "audio/ogg",
        Some("wav") => "audio/wav",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn hosted_server_serves_declarative_routes_seeds_and_fs_api() {
        let tmp = std::env::temp_dir().join(format!(
            "sosu_hosted_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mod_dir = tmp.join("mod");
        let data_dir = tmp.join("data");
        std::fs::create_dir_all(mod_dir.join("widgets/default")).unwrap();
        std::fs::write(mod_dir.join("index.html"), "<h1>Gallery</h1>").unwrap();
        std::fs::write(mod_dir.join("widgets/default/index.html"), "<h1>Default</h1>").unwrap();

        let (pb_tx, _) = broadcast::channel(8);
        let pb_state = Arc::new(RwLock::new(Some(json!({ "title": "Test Track" }))));
        let osu_hub = Arc::new(OsuMemoryHub::new(tmp.join("offsets")));

        let mut routes = HashMap::new();
        routes.insert("/widgets".to_string(), "index.html".to_string());
        routes.insert("/widget/*".to_string(), "$DATA_DIR/themes/*".to_string());
        let mut json_eps = HashMap::new();
        json_eps.insert("/json".to_string(), "playback.read".to_string());
        let mut seed = HashMap::new();
        seed.insert("widgets/default".to_string(), "$DATA_DIR/themes/default".to_string());

        let cfg = ModuleServiceConfig {
            entry: None,
            args: None,
            default_port: Some(0),
            browse_path: Some("/widgets".to_string()),
            docs_path: Some("/docs".to_string()),
            routes,
            streams: HashMap::new(),
            json: json_eps,
            media: HashMap::new(),
            channels: Vec::new(),
            seed,
        };

        // Pick a free ephemeral port
        let probe = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);

        let deps = HostedServerDeps {
            module_id: "test-widgets".to_string(),
            module_dir: mod_dir,
            data_dir: data_dir.clone(),
            intents: vec![
                "playback.read".to_string(),
                "storage.read".to_string(),
                "storage.write".to_string(),
            ],
            playback_state: pb_state,
            playback_tx: pb_tx,
            osu_memory: osu_hub,
        };

        let running = start_hosted_server(deps, &cfg, Some(port)).await.unwrap();
        let client = reqwest::Client::new();
        let base = format!("http://127.0.0.1:{port}");

        let status_json: Value = client.get(format!("{base}/status")).send().await.unwrap().json().await.unwrap();
        assert_eq!(status_json["mode"], "hosted");
        assert_eq!(status_json["running"], true);

        let gallery = client.get(format!("{base}/widgets")).send().await.unwrap().text().await.unwrap();
        assert_eq!(gallery, "<h1>Gallery</h1>");

        let seeded = client.get(format!("{base}/widget/default/")).send().await.unwrap().text().await.unwrap();
        assert_eq!(seeded, "<h1>Default</h1>");

        let pb_json: Value = client.get(format!("{base}/json")).send().await.unwrap().json().await.unwrap();
        assert_eq!(pb_json["title"], "Test Track");

        let wr = client
            .put(format!("{base}/_sosu/fs/write?path=themes/custom/index.html"))
            .body("<h1>Custom</h1>")
            .send()
            .await
            .unwrap();
        assert!(wr.status().is_success());
        let custom = client.get(format!("{base}/widget/custom/")).send().await.unwrap().text().await.unwrap();
        assert_eq!(custom, "<h1>Custom</h1>");

        let del = client
            .delete(format!("{base}/_sosu/fs?path=themes/custom"))
            .send()
            .await
            .unwrap();
        assert!(del.status().is_success());
        assert!(!data_dir.join("themes/custom").exists());

        running.stop();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn hosted_server_rejects_undeclared_stream_intent() {
        let tmp = std::env::temp_dir().join("sosu_hosted_intent_reject");
        let (pb_tx, _) = broadcast::channel(4);
        let mut streams = HashMap::new();
        streams.insert("/ws".to_string(), "osu.memory".to_string());
        let cfg = ModuleServiceConfig {
            streams,
            ..Default::default()
        };
        let deps = HostedServerDeps {
            module_id: "bad-mod".to_string(),
            module_dir: tmp.clone(),
            data_dir: tmp.clone(),
            intents: vec!["playback.read".to_string()],
            playback_state: Arc::new(RwLock::new(None)),
            playback_tx: pb_tx,
            osu_memory: Arc::new(OsuMemoryHub::new(tmp.clone())),
        };
        let res = start_hosted_server(deps, &cfg, Some(0)).await;
        assert!(res.is_err());
    }

    #[test]
    fn build_overlay_settings_reply_reads_settings_from_referer_when_undefined() {
        let tmp = std::env::temp_dir().join(format!(
            "sosu_settings_reply_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(tmp.join("overlays/SunLite")).unwrap();
        std::fs::write(
            tmp.join("overlays/SunLite/settings.json"),
            r#"[
                {"uniqueID": "header_theme", "type": "header"},
                {"uniqueID": "Theme", "type": "options", "value": "Holo"},
                {"uniqueID": "ShowPP", "type": "checkbox", "value": true}
            ]"#,
        )
        .unwrap();

        let reply = build_overlay_settings_reply(
            &tmp,
            "undefined",
            Some("http://localhost:24050/SunLite/"),
        );
        let parsed: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(parsed["command"], "getSettings");
        assert_eq!(parsed["message"]["Theme"], "Holo");
        assert_eq!(parsed["message"]["ShowPP"], true);
        assert!(parsed["message"].get("header_theme").is_none());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}

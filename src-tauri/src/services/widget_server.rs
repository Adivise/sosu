use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::{Json, Router};
use futures_util::future::join_all;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, oneshot, RwLock as AsyncRwLock};
use tower_http::cors::CorsLayer;

const GITHUB_CACHE_TTL: Duration = Duration::from_secs(300);

#[derive(Clone)]
struct ServerShared {
    themes_dir: PathBuf,
    now_playing: Arc<RwLock<Option<Value>>>,
    tx: broadcast::Sender<String>,
    clients: Arc<AtomicUsize>,
    app_version: Arc<RwLock<String>>,
    github_cache: Arc<AsyncRwLock<Option<(Instant, Vec<Value>)>>>,
    remote_html_cache: Arc<AsyncRwLock<std::collections::HashMap<String, String>>>,
    port: u16,
    started_at: Instant,
}

pub struct WidgetServerManager {
    themes_dir: PathBuf,
    now_playing: Arc<RwLock<Option<Value>>>,
    app_version: Arc<RwLock<String>>,
    tx: broadcast::Sender<String>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    current_port: Option<u16>,
}

impl WidgetServerManager {
    pub fn new(themes_dir: PathBuf) -> Self {
        let (tx, _) = broadcast::channel(64);
        Self {
            themes_dir,
            now_playing: Arc::new(RwLock::new(None)),
            app_version: Arc::new(RwLock::new("3.0.0".to_string())),
            tx,
            shutdown_tx: None,
            current_port: None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.shutdown_tx.is_some()
    }

    pub fn server_url(&self) -> Option<String> {
        self.current_port.map(|p| format!("http://localhost:{}", p))
    }

    pub fn set_app_version(&self, version: String) {
        if let Ok(mut v) = self.app_version.write() {
            *v = version;
        }
    }

    pub fn update_now_playing(&self, data: Value) {
        let merged = if data.is_null() {
            if let Ok(mut np) = self.now_playing.write() {
                *np = None;
            }
            Value::Null
        } else {
            let mut np = match self.now_playing.write() {
                Ok(g) => g,
                Err(_) => return,
            };
            let mut base = np
                .as_ref()
                .and_then(|v| v.as_object())
                .cloned()
                .unwrap_or_default();
            if let Some(incoming) = data.as_object() {
                for (k, v) in incoming {
                    base.insert(k.clone(), v.clone());
                }
            }
            let val = Value::Object(base);
            *np = Some(val.clone());
            val
        };

        if let Ok(msg) = serde_json::to_string(&merged) {
            let _ = self.tx.send(msg);
        }
    }

    pub async fn start(&mut self, port: u16) -> Result<Value, String> {
        if self.shutdown_tx.is_some() {
            return Err("Server is already running".to_string());
        }

        ensure_default_theme(&self.themes_dir).await;

        let listener = tokio::net::TcpListener::bind(format!("127.0.0.1:{}", port))
            .await
            .map_err(|e| e.to_string())?;

        let shared = ServerShared {
            themes_dir: self.themes_dir.clone(),
            now_playing: self.now_playing.clone(),
            tx: self.tx.clone(),
            clients: Arc::new(AtomicUsize::new(0)),
            app_version: self.app_version.clone(),
            github_cache: Arc::new(AsyncRwLock::new(None)),
            remote_html_cache: Arc::new(AsyncRwLock::new(std::collections::HashMap::new())),
            port,
            started_at: Instant::now(),
        };

        let app = Router::new()
            .route("/", get(ws_handler))
            .route("/ws", get(ws_handler))
            .route("/widget", get(widget_handler))
            .route("/widget-remote", get(remote_widget_preview_handler))
            .route("/widgets", get(widgets_list_handler))
            .route("/theme/{*rest}", get(theme_asset_handler))
            .route("/json", get(json_handler))
            .route("/status", get(status_handler))
            .route("/docs", get(docs_handler))
            .route("/image", get(image_handler))
            .route("/api/refresh", get(refresh_handler))
            .layer(CorsLayer::permissive())
            .with_state(shared);

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = shutdown_rx.await;
                })
                .await;
        });

        self.shutdown_tx = Some(shutdown_tx);
        self.current_port = Some(port);
        Ok(json!({ "port": port, "url": format!("http://localhost:{}", port) }))
    }

    pub async fn stop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        self.current_port = None;
    }
}

async fn ensure_default_theme(themes_dir: &Path) {
    let _ = std::fs::create_dir_all(themes_dir);
    let default_dir = themes_dir.join("default");
    let index_path = default_dir.join("index.html");
    if index_path.exists() {
        return;
    }
    if download_theme_from_github(themes_dir, "default").await.is_ok() {
        return;
    }
    let _ = std::fs::create_dir_all(&default_dir);
    let fallback = r#"<!DOCTYPE html>
<html><head><meta charset="UTF-8"><title>sosu! Widgets</title></head>
<body style="margin:0;padding:16px;font-family:sans-serif;background:rgba(18,18,18,0.85);color:#fff;">
<div id="title" style="font-weight:700;font-size:18px;">Idle</div>
<div id="artist" style="opacity:0.75;font-size:14px;"></div>
<script>
const ws = new WebSocket((location.protocol==='https:'?'wss://':'ws://')+location.host+'/');
ws.onmessage = (e) => {
  try {
    const d = JSON.parse(e.data);
    document.getElementById('title').textContent = d && d.title ? d.title : 'Idle';
    document.getElementById('artist').textContent = d && d.artist ? d.artist : '';
  } catch {}
};
</script></body></html>"#;
    let _ = std::fs::write(&index_path, fallback);
    let meta = json!({
        "name": "Default (Offline)",
        "version": "1.0",
        "author": "sosu",
        "resolution": "500x150"
    });
    let _ = std::fs::write(
        default_dir.join("metadata.json"),
        serde_json::to_string_pretty(&meta).unwrap_or_default(),
    );
}

async fn download_theme_from_github(themes_dir: &Path, theme_name: &str) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .user_agent("sosu-app")
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;

    let dest_dir = themes_dir.join(theme_name);
    let _ = std::fs::create_dir_all(&dest_dir);

    let mut queue = vec![(format!("widgets/{}", theme_name), dest_dir.clone())];
    let mut downloaded = 0usize;

    while let Some((repo_path, local_dir)) = queue.pop() {
        let api_url = format!(
            "https://api.github.com/repos/Adivise/sosu-widgets/contents/{}",
            repo_path
        );
        let resp = client.get(&api_url).send().await.map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("GitHub API returned {}", resp.status()));
        }
        let items: Vec<Value> = resp.json().await.map_err(|e| e.to_string())?;
        let _ = std::fs::create_dir_all(&local_dir);

        for item in items {
            let item_type = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let Some(name) = item.get("name").and_then(|v| v.as_str()) else {
                continue;
            };
            if name.contains("..") || name.contains('/') || name.contains('\\') {
                continue;
            }
            if item_type == "dir" {
                if let Some(sub_path) = item.get("path").and_then(|v| v.as_str()) {
                    queue.push((sub_path.to_string(), local_dir.join(name)));
                }
            } else if item_type == "file" {
                if let Some(dl) = item.get("download_url").and_then(|v| v.as_str()) {
                    if let Ok(file_resp) = client.get(dl).send().await {
                        if file_resp.status().is_success() {
                            if let Ok(bytes) = file_resp.bytes().await {
                                if std::fs::write(local_dir.join(name), bytes).is_ok() {
                                    downloaded += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if downloaded == 0 {
        return Err(format!("No files downloaded for theme '{}'", theme_name));
    }
    Ok(())
}

fn is_safe_theme_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains("..")
        && !name.contains('/')
        && !name.contains('\\')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

fn read_theme_metadata(themes_dir: &Path, name: &str) -> Value {
    let meta_path = themes_dir.join(name).join("metadata.json");
    let raw = std::fs::read_to_string(&meta_path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .unwrap_or_else(|| json!({}));
    json!({
        "name": name,
        "displayName": raw.get("name").and_then(|v| v.as_str()).unwrap_or(name),
        "version": raw.get("version").and_then(|v| v.as_str()).unwrap_or("1.0.0"),
        "author": raw.get("author").and_then(|v| v.as_str()).unwrap_or("Unknown"),
        "resolution": raw.get("resolution").and_then(|v| v.as_str()).unwrap_or("1920x1080"),
        "authorLinks": raw.get("authorLinks").and_then(|v| v.as_str()).unwrap_or(""),
    })
}

fn list_installed_themes(themes_dir: &Path) -> Vec<Value> {
    let mut names = Vec::new();
    if let Ok(rd) = std::fs::read_dir(themes_dir) {
        for entry in rd.flatten() {
            if entry.path().is_dir() && entry.path().join("index.html").exists() {
                if let Some(name) = entry.file_name().to_str() {
                    names.push(name.to_string());
                }
            }
        }
    }
    names.sort();
    names
        .into_iter()
        .map(|n| read_theme_metadata(themes_dir, &n))
        .collect()
}

async fn fetch_github_themes(
    cache: &Arc<AsyncRwLock<Option<(Instant, Vec<Value>)>>>,
) -> Result<Vec<Value>, (StatusCode, String)> {
    {
        let guard = cache.read().await;
        if let Some((cached_at, themes)) = guard.as_ref() {
            if cached_at.elapsed() < GITHUB_CACHE_TTL {
                return Ok(themes.clone());
            }
        }
    }

    let client = reqwest::Client::builder()
        .user_agent("sosu-app")
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let resp = client
        .get("https://api.github.com/repos/Adivise/sosu-widgets/contents/widgets")
        .send()
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, format!("Network error: {}", e)))?;

    let status = resp.status();
    if !status.is_success() {
        let remaining = resp
            .headers()
            .get("x-ratelimit-remaining")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        if (status == reqwest::StatusCode::FORBIDDEN && remaining.as_deref() == Some("0"))
            || status == reqwest::StatusCode::TOO_MANY_REQUESTS
        {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "GitHub API rate limit reached. Please try again later.".to_string(),
            ));
        }
        return Err((
            StatusCode::BAD_GATEWAY,
            format!("GitHub API returned {}", status),
        ));
    }

    let items: Vec<Value> = resp
        .json()
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;

    let dir_names: Vec<String> = items
        .into_iter()
        .filter(|it| it.get("type").and_then(|v| v.as_str()) == Some("dir"))
        .filter_map(|it| it.get("name").and_then(|v| v.as_str()).map(|s| s.to_string()))
        .filter(|n| is_safe_theme_name(n))
        .collect();

    let futs = dir_names.into_iter().map(|name| {
        let client = client.clone();
        async move {
            let meta_url = format!(
                "https://raw.githubusercontent.com/Adivise/sosu-widgets/main/widgets/{}/metadata.json",
                name
            );
            let meta = match client.get(&meta_url).send().await {
                Ok(r) if r.status().is_success() => {
                    r.json::<Value>().await.unwrap_or_else(|_| json!({}))
                }
                _ => json!({}),
            };
            json!({
                "name": name,
                "displayName": meta.get("name").and_then(|v| v.as_str()).unwrap_or(&name),
                "version": meta.get("version").and_then(|v| v.as_str()).unwrap_or("1.0.0"),
                "author": meta.get("author").and_then(|v| v.as_str()).unwrap_or("Unknown"),
                "resolution": meta.get("resolution").and_then(|v| v.as_str()).unwrap_or("1920x1080"),
                "authorLinks": meta.get("authorLinks").and_then(|v| v.as_str()).unwrap_or(""),
                "repoUrl": format!("https://github.com/Adivise/sosu-widgets/tree/main/widgets/{}", name),
            })
        }
    });

    let themes: Vec<Value> = join_all(futs).await;
    {
        let mut guard = cache.write().await;
        *guard = Some((Instant::now(), themes.clone()));
    }
    Ok(themes)
}

fn open_folder_in_explorer(dir: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(dir)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(dir)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(dir)
            .spawn()
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[derive(Deserialize)]
struct ThemeQuery {
    theme: Option<String>,
    install: Option<String>,
    api: Option<String>,
    action: Option<String>,
    name: Option<String>,
}

async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<ServerShared>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

async fn handle_socket(socket: WebSocket, state: ServerShared) {
    state.clients.fetch_add(1, Ordering::Relaxed);
    let (mut sender, mut receiver) = socket.split();
    let mut rx = state.tx.subscribe();

    // Send current state immediately
    let initial = state
        .now_playing
        .read()
        .ok()
        .and_then(|g| g.clone())
        .and_then(|v| serde_json::to_string(&v).ok());
    if let Some(msg) = initial {
        let _ = sender.send(Message::Text(msg.into())).await;
    }

    let send_task = tokio::spawn(async move {
        while let Ok(msg) = rx.recv().await {
            if sender.send(Message::Text(msg.into())).await.is_err() {
                break;
            }
        }
    });

    while let Some(Ok(msg)) = receiver.next().await {
        if matches!(msg, Message::Close(_)) {
            break;
        }
    }

    send_task.abort();
    state.clients.fetch_sub(1, Ordering::Relaxed);
}

fn rewrite_relative_theme_urls(html: &str, theme: &str) -> String {
    let bytes = html.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len + 128);
    let mut i = 0;
    let mut in_script = false;

    while i < len {
        if !in_script
            && bytes
                .get(i..i + 7)
                .is_some_and(|s| s.eq_ignore_ascii_case(b"<script"))
            && bytes
                .get(i + 7)
                .is_some_and(|&b| b == b'>' || b.is_ascii_whitespace())
        {
            if let Some(tag_end_rel) = bytes[i..].iter().position(|&b| b == b'>') {
                let tag_end = i + tag_end_rel + 1;
                out.push_str(&rewrite_script_open_tag(&html[i..tag_end], theme));
                i = tag_end;
                in_script = true;
                continue;
            }
        }
        if in_script {
            if bytes
                .get(i..i + 9)
                .is_some_and(|s| s.eq_ignore_ascii_case(b"</script>"))
            {
                out.push_str(&html[i..i + 9]);
                i += 9;
                in_script = false;
                continue;
            }
            let ch = html[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }

        let prev_is_boundary = i == 0 || bytes[i - 1].is_ascii_whitespace();
        let attr_len = if prev_is_boundary
            && bytes
                .get(i..i + 5)
                .is_some_and(|s| s.eq_ignore_ascii_case(b"href="))
        {
            5
        } else if prev_is_boundary
            && bytes
                .get(i..i + 4)
                .is_some_and(|s| s.eq_ignore_ascii_case(b"src="))
        {
            4
        } else {
            0
        };

        if attr_len > 0 {
            let quote_pos = i + attr_len;
            if quote_pos < len && (bytes[quote_pos] == b'"' || bytes[quote_pos] == b'\'') {
                let quote = bytes[quote_pos];
                if let Some(rel_end) = bytes[quote_pos + 1..].iter().position(|&b| b == quote) {
                    let val_start = quote_pos + 1;
                    let val_end = val_start + rel_end;
                    let val = &html[val_start..val_end];
                    let lower = val.to_ascii_lowercase();
                    let is_relative = !val.is_empty()
                        && !lower.starts_with("http://")
                        && !lower.starts_with("https://")
                        && !lower.starts_with("//")
                        && !lower.starts_with('/')
                        && !lower.starts_with("data:")
                        && !lower.starts_with('#')
                        && !lower.starts_with("javascript:")
                        && !lower.starts_with("mailto:");
                    if is_relative {
                        let clean = val.strip_prefix("./").unwrap_or(val);
                        out.push_str(&html[i..val_start]);
                        out.push_str("/theme/");
                        out.push_str(theme);
                        out.push('/');
                        out.push_str(clean);
                        out.push(quote as char);
                        i = val_end + 1;
                        continue;
                    }
                }
            }
        }

        let ch = html[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn rewrite_script_open_tag(tag: &str, theme: &str) -> String {
    let bytes = tag.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len + 32);
    let mut i = 0;
    while i < len {
        let prev_is_boundary = i == 0 || bytes[i - 1].is_ascii_whitespace();
        if prev_is_boundary
            && bytes
                .get(i..i + 4)
                .is_some_and(|s| s.eq_ignore_ascii_case(b"src="))
        {
            let quote_pos = i + 4;
            if quote_pos < len && (bytes[quote_pos] == b'"' || bytes[quote_pos] == b'\'') {
                let quote = bytes[quote_pos];
                if let Some(rel_end) = bytes[quote_pos + 1..].iter().position(|&b| b == quote) {
                    let val_start = quote_pos + 1;
                    let val_end = val_start + rel_end;
                    let val = &tag[val_start..val_end];
                    let lower = val.to_ascii_lowercase();
                    let is_relative = !val.is_empty()
                        && !lower.starts_with("http://")
                        && !lower.starts_with("https://")
                        && !lower.starts_with("//")
                        && !lower.starts_with('/')
                        && !lower.starts_with("data:");
                    if is_relative {
                        let clean = val.strip_prefix("./").unwrap_or(val);
                        out.push_str(&tag[i..val_start]);
                        out.push_str("/theme/");
                        out.push_str(theme);
                        out.push('/');
                        out.push_str(clean);
                        out.push(quote as char);
                        i = val_end + 1;
                        continue;
                    }
                }
            }
        }
        let ch = tag[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

async fn widget_handler(
    Query(q): Query<ThemeQuery>,
    State(state): State<ServerShared>,
) -> Response {
    let Some(theme) = q.theme.filter(|s| !s.is_empty()) else {
        return Redirect::temporary("/widgets").into_response();
    };
    if !is_safe_theme_name(&theme) {
        return (StatusCode::BAD_REQUEST, "Invalid theme").into_response();
    }
    let index_path = state.themes_dir.join(&theme).join("index.html");
    match std::fs::read_to_string(&index_path) {
        Ok(html) => Html(rewrite_relative_theme_urls(&html, &theme)).into_response(),
        Err(_) => (StatusCode::NOT_FOUND, "Theme not found").into_response(),
    }
}

async fn widgets_list_handler(
    Query(q): Query<ThemeQuery>,
    State(state): State<ServerShared>,
) -> Response {
    // JSON API: list available GitHub themes
    if q.api.as_deref() == Some("github") {
        return match fetch_github_themes(&state.github_cache).await {
            Ok(themes) => Json(json!({ "success": true, "themes": themes })).into_response(),
            Err((code, msg)) => {
                (code, Json(json!({ "success": false, "error": msg }))).into_response()
            }
        };
    }

    // JSON API: list installed themes with metadata
    if q.api.as_deref() == Some("installed") {
        let installed = list_installed_themes(&state.themes_dir);
        return Json(json!({ "success": true, "themes": installed })).into_response();
    }

    // Actions: download / delete / open
    if let (Some(action), Some(name)) = (q.action.as_deref(), q.name.as_deref()) {
        if !is_safe_theme_name(name) {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "success": false, "error": "Invalid theme name" })),
            )
                .into_response();
        }
        let theme_dir = state.themes_dir.join(name);
        match action {
            "download" => {
                return match download_theme_from_github(&state.themes_dir, name).await {
                    Ok(()) => {
                        let meta = read_theme_metadata(&state.themes_dir, name);
                        Json(json!({
                            "success": true,
                            "message": format!("Installed theme '{}'", name),
                            "theme": meta,
                        }))
                        .into_response()
                    }
                    Err(e) => (
                        StatusCode::BAD_GATEWAY,
                        Json(json!({ "success": false, "error": e })),
                    )
                        .into_response(),
                };
            }
            "open" => {
                let target = if theme_dir.exists() {
                    &theme_dir
                } else {
                    &state.themes_dir
                };
                return match open_folder_in_explorer(target) {
                    Ok(()) => Json(json!({ "success": true })).into_response(),
                    Err(e) => (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({ "success": false, "error": e })),
                    )
                        .into_response(),
                };
            }
            "delete" => {
                if !theme_dir.exists() {
                    return (
                        StatusCode::NOT_FOUND,
                        Json(json!({ "success": false, "error": "Theme not found" })),
                    )
                        .into_response();
                }
                if let Err(e) = std::fs::remove_dir_all(&theme_dir) {
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({ "success": false, "error": e.to_string() })),
                    )
                        .into_response();
                }
                if name == "default" {
                    ensure_default_theme(&state.themes_dir).await;
                }
                return Json(json!({ "success": true, "name": name })).into_response();
            }
            _ => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "success": false, "error": "Unknown action" })),
                )
                    .into_response();
            }
        }
    }

    // Legacy ?install=<name>
    if let Some(theme_to_install) = q.install.as_deref().filter(|s| is_safe_theme_name(s)) {
        let _ = download_theme_from_github(&state.themes_dir, theme_to_install).await;
    }

    let installed = list_installed_themes(&state.themes_dir);
    let installed_json = serde_json::to_string(&installed).unwrap_or_else(|_| "[]".to_string());

    Html(render_widgets_page(state.port, &installed_json)).into_response()
}

#[derive(Deserialize)]
struct RemotePreviewQuery {
    name: Option<String>,
}

async fn remote_widget_preview_handler(
    Query(q): Query<RemotePreviewQuery>,
    State(state): State<ServerShared>,
) -> impl IntoResponse {
    let Some(name) = q.name.as_deref() else {
        return (StatusCode::BAD_REQUEST, Html("Missing theme name".to_string())).into_response();
    };
    if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains("..") {
        return (StatusCode::BAD_REQUEST, Html("Invalid theme name".to_string())).into_response();
    }
    {
        let cache = state.remote_html_cache.read().await;
        if let Some(html) = cache.get(name) {
            return Html(html.clone()).into_response();
        }
    }
    let url = format!(
        "https://raw.githubusercontent.com/Adivise/sosu-widgets/main/widgets/{}/index.html",
        urlencoding::encode(name)
    );
    let client = reqwest::Client::builder()
        .user_agent("SOSU-Widget-Server")
        .timeout(Duration::from_secs(12))
        .build();
    let Ok(client) = client else {
        return (StatusCode::INTERNAL_SERVER_ERROR, Html("HTTP client error".to_string())).into_response();
    };
    match client.get(&url).send().await {
        Ok(resp) if resp.status().is_success() => match resp.text().await {
            Ok(html) => {
                let mut cache = state.remote_html_cache.write().await;
                cache.insert(name.to_string(), html.clone());
                Html(html).into_response()
            }
            Err(_) => (StatusCode::BAD_GATEWAY, Html("Failed to read widget HTML".to_string())).into_response(),
        },
        _ => (StatusCode::NOT_FOUND, Html("Preview unavailable".to_string())).into_response(),
    }
}

fn render_widgets_page(port: u16, installed_json: &str) -> String {
    let html = r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="UTF-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>sosu! Widgets</title>
<style>
:root{--bg:#0f0f12;--card:#18181d;--card-hover:#202028;--border:#2a2a35;--text:#f3f3f7;--muted:#9a9aa8;--accent:#1db954;--accent-hover:#1ed760;--danger:#e5484d;--blue:#4ea1ff}
*{box-sizing:border-box}
body{margin:0;background:var(--bg);color:var(--text);font-family:system-ui,-apple-system,Segoe UI,Roboto,sans-serif;line-height:1.5}
.wrap{max-width:1100px;margin:0 auto;padding:32px 20px 64px}
header{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:16px;margin-bottom:28px;border-bottom:1px solid var(--border);padding-bottom:18px}
h1{margin:0;font-size:24px;letter-spacing:-0.02em}
.sub{color:var(--muted);font-size:14px;margin:4px 0 0}
.nav{display:flex;gap:10px;flex-wrap:wrap}
.nav a{color:var(--blue);text-decoration:none;font-size:13px;padding:6px 12px;border:1px solid var(--border);border-radius:8px;background:var(--card)}
.nav a:hover{background:var(--card-hover)}
.section-head{display:flex;align-items:center;justify-content:space-between;gap:12px;margin:28px 0 14px}
.section-head h2{margin:0;font-size:18px}
.grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(300px,1fr));gap:16px}
.card{background:var(--card);border:1px solid var(--border);border-radius:12px;padding:18px;display:flex;flex-direction:column;gap:12px;transition:border-color .15s}
.card:hover{border-color:#3d3d4d}
.card-top{display:flex;align-items:flex-start;justify-content:space-between;gap:10px}
.card-title{font-size:17px;font-weight:700;margin:0}
.badge{font-size:11px;font-weight:600;padding:3px 8px;border-radius:999px;background:#262632;color:var(--muted);white-space:nowrap}
.badge.installed{background:rgba(29,185,84,.18);color:var(--accent)}
.meta{font-size:13px;color:var(--muted);display:flex;align-items:center;flex-wrap:nowrap;gap:12px;white-space:nowrap;overflow:hidden}
.meta span{overflow:hidden;text-overflow:ellipsis}
.thumb-wrap{position:relative;width:100%;aspect-ratio:16/9;background:#111116;border:1px solid var(--border);border-radius:9px;overflow:hidden;display:flex;align-items:center;justify-content:center;cursor:pointer}
.live-tag{position:absolute;top:8px;right:8px;font-size:10px;font-weight:700;padding:2px 8px;border-radius:999px;background:rgba(15,15,18,.85);border:1px solid rgba(29,185,84,.45);color:var(--accent);display:inline-flex;align-items:center;gap:5px;pointer-events:none;z-index:2}
.live-tag::before{content:'';width:6px;height:6px;border-radius:50%;background:var(--accent)}
.live-frame{position:absolute;left:50%;top:50%;border:0;pointer-events:none;transform-origin:center center;background:transparent}
.modal-backdrop{position:fixed;inset:0;background:rgba(0,0,0,.78);backdrop-filter:blur(6px);display:none;align-items:center;justify-content:center;padding:20px;z-index:120}
.modal-backdrop.open{display:flex}
.modal{background:var(--card);border:1px solid var(--border);border-radius:14px;max-width:920px;width:100%;max-height:90vh;display:flex;flex-direction:column;overflow:hidden;box-shadow:0 20px 60px rgba(0,0,0,.6)}
.modal-head{display:flex;align-items:center;justify-content:space-between;gap:12px;padding:14px 18px;border-bottom:1px solid var(--border)}
.modal-head h3{margin:0;font-size:16px}
.modal-body{padding:16px;background:#0b0b0e;display:flex;align-items:center;justify-content:center;min-height:260px;max-height:68vh;overflow:auto}
.modal-live-wrap{position:relative;width:100%;aspect-ratio:16/9;max-height:64vh;background:#111116;border:1px solid var(--border);border-radius:8px;overflow:hidden}
.modal-foot{display:flex;flex-wrap:wrap;align-items:center;justify-content:flex-end;gap:10px;padding:12px 18px;border-top:1px solid var(--border)}
.url-box{font-family:ui-monospace,Consolas,monospace;font-size:12px;background:#111116;border:1px solid var(--border);padding:8px 10px;border-radius:8px;color:#cfd0dc;word-break:break-all}
.actions{display:flex;flex-wrap:wrap;gap:8px;margin-top:auto}
.actions-stack{display:flex;flex-direction:column;gap:8px;margin-top:auto}
.actions-row{display:flex;gap:8px;width:100%}
.actions-row > *{flex:1;justify-content:center}
.actions-row-3{display:grid;grid-template-columns:repeat(3,1fr);gap:8px;width:100%}
.actions-row-3 > *{justify-content:center}
button,.btn{appearance:none;border:1px solid var(--border);background:#23232e;color:var(--text);font-size:13px;font-weight:600;padding:8px 12px;border-radius:8px;cursor:pointer;text-decoration:none;display:inline-flex;align-items:center;gap:6px;transition:background .15s,opacity .15s}
button:hover,.btn:hover{background:#2d2d3a}
button:disabled{opacity:.55;cursor:not-allowed}
.btn-primary{background:var(--accent);border-color:var(--accent);color:#08160d}
.btn-primary:hover{background:var(--accent-hover)}
.btn-danger{color:#ff8b8f;border-color:rgba(229,72,77,.35);background:rgba(229,72,77,.1)}
.btn-danger:hover{background:rgba(229,72,77,.2)}
.empty{color:var(--muted);padding:24px;text-align:center;border:1px dashed var(--border);border-radius:12px}
.toast{position:fixed;right:20px;bottom:20px;background:#22222c;border:1px solid var(--border);color:var(--text);padding:12px 16px;border-radius:10px;font-size:14px;box-shadow:0 8px 30px rgba(0,0,0,.45);opacity:0;transform:translateY(10px);transition:all .2s;pointer-events:none;z-index:99}
.toast.show{opacity:1;transform:translateY(0)}
</style>
</head>
<body>
<div class="wrap">
  <header>
    <div>
      <h1>sosu! Widgets</h1>
      <p class="sub">Browse, install, and manage now-playing widgets from GitHub</p>
    </div>
    <nav class="nav">
      <a href="/docs">API Docs</a>
      <a href="/status">Status</a>
      <a href="/json">Now Playing JSON</a>
      <a href="https://github.com/Adivise/sosu-widgets" target="_blank" rel="noreferrer">GitHub Repo</a>
    </nav>
  </header>

  <div class="section-head">
    <h2>Installed Widgets</h2>
    <button id="openRootBtn">Open Widgets Folder</button>
  </div>
  <div id="installedGrid" class="grid"></div>

  <div class="section-head">
    <h2>Available on GitHub (Adivise/sosu-widgets)</h2>
    <button id="refreshBtn">Refresh GitHub List</button>
  </div>
  <div id="githubGrid" class="grid"><div class="empty">Loading widgets from GitHub...</div></div>
</div>
<div id="previewModal" class="modal-backdrop" onclick="if(event.target===this)closePreview()">
  <div class="modal">
    <div class="modal-head">
      <h3 id="modalTitle">Widget Preview</h3>
      <button onclick="closePreview()">Close</button>
    </div>
    <div id="modalBody" class="modal-body"></div>
    <div class="modal-foot">
      <div id="modalActions" class="actions" style="margin-top:0"></div>
    </div>
  </div>
</div>
<div id="toast" class="toast"></div>
<script>
const PORT = __PORT__;
const BASE = `http://localhost:${PORT}`;
let installedThemes = __INSTALLED_JSON__;
let githubThemes = [];

function showToast(msg) {
  const el = document.getElementById('toast');
  el.textContent = msg;
  el.classList.add('show');
  clearTimeout(window.__toastTimer);
  window.__toastTimer = setTimeout(() => el.classList.remove('show'), 2800);
}

function esc(s) {
  return String(s ?? '').replace(/[&<>"']/g, c => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
}

async function reloadInstalled() {
  const res = await fetch('/widgets?api=installed');
  const data = await res.json();
  if (data.success) {
    installedThemes = data.themes || [];
    renderInstalled();
    renderGithub();
  }
}

function parseRes(resStr, fbW, fbH) {
  const m = String(resStr || '').match(/(\d+)\s*[xX×]\s*(\d+)/);
  if (m) {
    const w = parseInt(m[1], 10), h = parseInt(m[2], 10);
    if (w > 0 && h > 0) return [w, h];
  }
  return [fbW, fbH];
}

function scaleLiveFrames() {
  document.querySelectorAll('.live-thumb, .modal-live-wrap').forEach(wrap => {
    const iframe = wrap.querySelector('.live-frame');
    if (!iframe) return;
    const w = Number(iframe.dataset.w) || 480;
    const h = Number(iframe.dataset.h) || 180;
    const cw = wrap.clientWidth;
    const ch = wrap.clientHeight;
    if (!cw || !ch) return;
    const pad = wrap.classList.contains('modal-live-wrap') ? 28 : 12;
    const scale = Math.min((cw - pad) / w, (ch - pad) / h, 1.4);
    iframe.style.width = w + 'px';
    iframe.style.height = h + 'px';
    iframe.style.transform = `translate(-50%, -50%) scale(${scale})`;
  });
}
window.addEventListener('resize', scaleLiveFrames);

function openLivePreview(url, name, resolution, isRemote, themeName, repoUrl) {
  const [w, h] = parseRes(resolution, 480, 180);
  document.getElementById('modalTitle').textContent = `Live Preview · ${name}`;
  document.getElementById('modalBody').innerHTML = `
    <div class="modal-live-wrap">
      <iframe class="live-frame" src="${esc(url)}" data-w="${w}" data-h="${h}" tabindex="-1"></iframe>
      <span class="live-tag">LIVE</span>
    </div>`;
  document.getElementById('modalActions').innerHTML = isRemote
    ? `<button class="btn-primary" onclick="installTheme('${esc(themeName)}', this)">Install</button>
       <a class="btn" href="${esc(repoUrl)}" target="_blank" rel="noreferrer">Source</a>`
    : `<button class="btn-primary" onclick="copyUrl('${esc(url)}')">Copy URL</button>
       <a class="btn" href="${esc(url)}" target="_blank" rel="noreferrer">Open in New Tab</a>`;
  document.getElementById('previewModal').classList.add('open');
  requestAnimationFrame(scaleLiveFrames);
}

function closePreview() {
  document.getElementById('previewModal').classList.remove('open');
  document.getElementById('modalBody').innerHTML = '';
}
document.addEventListener('keydown', e => { if (e.key === 'Escape') closePreview(); });

function renderInstalled() {
  const grid = document.getElementById('installedGrid');
  if (!installedThemes.length) {
    grid.innerHTML = '<div class="empty">No widgets installed yet.</div>';
    return;
  }
  grid.innerHTML = installedThemes.map(t => {
    const url = `${BASE}/widget?theme=${encodeURIComponent(t.name)}`;
    const [w, h] = parseRes(t.resolution, 480, 180);
    const displayName = t.displayName || t.name;
    return `
      <div class="card">
        <div class="thumb-wrap live-thumb" onclick="openLivePreview('${esc(url)}', '${esc(displayName)}', '${esc(t.resolution || '')}', false, '${esc(t.name)}', '')">
          <iframe class="live-frame" src="${esc(url)}" data-w="${w}" data-h="${h}" loading="lazy" tabindex="-1"></iframe>
          <span class="live-tag">LIVE</span>
        </div>
        <div class="card-top">
          <h3 class="card-title">${esc(displayName)}</h3>
          <span class="badge installed">v${esc(t.version || '1.0.0')}</span>
        </div>
        <div class="meta">
          <span>By: ${esc(t.author || 'Unknown')}</span>
          <span>Size: ${esc(t.resolution || '1920x1080')}</span>
        </div>
        <div class="actions-stack">
          <div class="actions-row">
            <button class="btn-primary" onclick="copyUrl('${esc(url)}')">Copy URL</button>
          </div>
          <div class="actions-row-3">
            <a class="btn" href="/widget?theme=${encodeURIComponent(t.name)}" target="_blank">Preview</a>
            <button onclick="openFolder('${esc(t.name)}')">Folder</button>
            <button class="btn-danger" onclick="deleteTheme('${esc(t.name)}')">${t.name === 'default' ? 'Reset' : 'Delete'}</button>
          </div>
        </div>
      </div>`;
  }).join('');
  requestAnimationFrame(scaleLiveFrames);
}

function renderGithub() {
  const grid = document.getElementById('githubGrid');
  if (!githubThemes.length) {
    grid.innerHTML = '<div class="empty">No widgets found on GitHub.</div>';
    return;
  }
  const installedSet = new Set(installedThemes.map(t => t.name));
  const available = githubThemes.filter(t => !installedSet.has(t.name));
  if (!available.length) {
    grid.innerHTML = '<div class="empty">All available widgets are already installed.</div>';
    return;
  }
  grid.innerHTML = available.map(t => {
    const previewUrl = `/widget-remote?name=${encodeURIComponent(t.name)}`;
    const [w, h] = parseRes(t.resolution, 480, 180);
    const displayName = t.displayName || t.name;
    return `
      <div class="card">
        <div class="thumb-wrap live-thumb" onclick="openLivePreview('${esc(previewUrl)}', '${esc(displayName)}', '${esc(t.resolution || '')}', true, '${esc(t.name)}', '${esc(t.repoUrl)}')">
          <iframe class="live-frame" src="${esc(previewUrl)}" data-w="${w}" data-h="${h}" loading="lazy" tabindex="-1"></iframe>
          <span class="live-tag">LIVE</span>
        </div>
        <div class="card-top">
          <h3 class="card-title">${esc(displayName)}</h3>
          <span class="badge">v${esc(t.version || '1.0.0')}</span>
        </div>
        <div class="meta">
          <span>By: ${esc(t.author || 'Unknown')}</span>
          <span>Size: ${esc(t.resolution || '1920x1080')}</span>
        </div>
        <div class="actions">
          <button class="btn-primary" id="dl-${esc(t.name)}" onclick="installTheme('${esc(t.name)}', this)">Install</button>
          <button onclick="openLivePreview('${esc(previewUrl)}', '${esc(displayName)}', '${esc(t.resolution || '')}', true, '${esc(t.name)}', '${esc(t.repoUrl)}')">Preview</button>
          <a class="btn" href="${esc(t.repoUrl)}" target="_blank" rel="noreferrer">Source</a>
        </div>
      </div>`;
  }).join('');
  requestAnimationFrame(scaleLiveFrames);
}

async function loadGithubThemes(clearCache = false) {
  const grid = document.getElementById('githubGrid');
  grid.innerHTML = '<div class="empty">Loading widgets from GitHub...</div>';
  try {
    if (clearCache) await fetch('/api/refresh');
    const res = await fetch('/widgets?api=github');
    const data = await res.json();
    if (!data.success) throw new Error(data.error || 'Failed to fetch');
    githubThemes = data.themes || [];
    renderGithub();
  } catch (err) {
    grid.innerHTML = `<div class="empty">Failed to load GitHub widgets: ${esc(err.message)}</div>`;
  }
}

async function installTheme(name, btn) {
  const oldText = btn.textContent;
  btn.disabled = true;
  btn.textContent = 'Installing...';
  try {
    const res = await fetch(`/widgets?action=download&name=${encodeURIComponent(name)}`);
    const data = await res.json();
    if (!data.success) throw new Error(data.error || 'Download failed');
    showToast(`Installed widget "${name}"`);
    closePreview();
    await reloadInstalled();
  } catch (err) {
    showToast(`Error: ${err.message}`);
    btn.disabled = false;
    btn.textContent = oldText;
  }
}

async function deleteTheme(name) {
  const msg = name === 'default' ? 'Reset default widget to latest from GitHub?' : `Delete widget "${name}"?`;
  if (!confirm(msg)) return;
  try {
    const res = await fetch(`/widgets?action=delete&name=${encodeURIComponent(name)}`);
    const data = await res.json();
    if (!data.success) throw new Error(data.error || 'Delete failed');
    showToast(name === 'default' ? 'Reset default widget' : `Deleted "${name}"`);
    await reloadInstalled();
  } catch (err) {
    showToast(`Error: ${err.message}`);
  }
}

async function openFolder(name) {
  await fetch(`/widgets?action=open&name=${encodeURIComponent(name)}`);
}

async function copyUrl(url) {
  try {
    await navigator.clipboard.writeText(url);
    showToast('Copied URL to clipboard');
  } catch {
    prompt('Copy URL:', url);
  }
}

document.getElementById('refreshBtn').addEventListener('click', () => loadGithubThemes(true));
document.getElementById('openRootBtn').addEventListener('click', () => openFolder('default'));

renderInstalled();
loadGithubThemes(false);
</script>
</body>
</html>"##;

    html.replace("__PORT__", &port.to_string())
        .replace("__INSTALLED_JSON__", installed_json)
}

async fn theme_asset_handler(
    AxumPath(rest): AxumPath<String>,
    State(state): State<ServerShared>,
) -> Response {
    if rest.contains("..") {
        return (StatusCode::BAD_REQUEST, "Invalid path").into_response();
    }
    let full = state.themes_dir.join(&rest);
    let Ok(bytes) = std::fs::read(&full) else {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    };
    let mime = match full
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("css") => "text/css",
        Some("js") => "application/javascript",
        Some("html") => "text/html",
        Some("json") => "application/json",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    };
    ([(header::CONTENT_TYPE, mime)], bytes).into_response()
}

async fn json_handler(State(state): State<ServerShared>) -> Json<Value> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let np = state.now_playing.read().ok().and_then(|g| g.clone());
    if let Some(d) = np {
        if d.get("title").and_then(|v| v.as_str()).is_some() {
            let is_paused = d.get("paused").and_then(|v| v.as_bool()).unwrap_or(false);
            let current = d.get("currentTime").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let duration = d.get("duration").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let pct = if duration > 0.0 {
                ((current / duration) * 100.0).round() as i64
            } else {
                0
            };
            return Json(json!({
                "status": if is_paused { "paused" } else { "playing" },
                "song": {
                    "title": d.get("title").and_then(|v| v.as_str()).unwrap_or("Unknown Song"),
                    "titleUnicode": d.get("titleUnicode"),
                    "artist": d.get("artist").and_then(|v| v.as_str()).unwrap_or("Unknown Artist"),
                    "artistUnicode": d.get("artistUnicode"),
                    "creator": d.get("creator"),
                    "audioFilename": d.get("audioFilename"),
                    "bpm": d.get("bpm"),
                    "difficulty": d.get("difficulty"),
                    "version": d.get("version"),
                    "mode": d.get("mode"),
                    "beatmapSetId": d.get("beatmapSetId"),
                    "beatmapId": d.get("beatmapId"),
                    "album": d.get("album").and_then(|v| v.as_str()).unwrap_or(""),
                    "currentTime": current,
                    "duration": duration,
                    "paused": is_paused,
                    "imageFile": d.get("imageFile"),
                },
                "progress": {
                    "current": current,
                    "total": duration,
                    "percentage": pct,
                },
                "timestamp": now_ms,
            }));
        }
    }
    Json(json!({
        "status": "idle",
        "song": null,
        "progress": null,
        "timestamp": now_ms,
    }))
}

async fn status_handler(State(state): State<ServerShared>) -> Json<Value> {
    let version = state
        .app_version
        .read()
        .map(|v| v.clone())
        .unwrap_or_else(|_| "3.0.0".to_string());
    let has_active = state
        .now_playing
        .read()
        .ok()
        .and_then(|g| g.as_ref().and_then(|d| d.get("title").and_then(|v| v.as_str()).map(|_| true)))
        .unwrap_or(false);

    Json(json!({
        "server": "sosu-widget-server",
        "version": version,
        "status": "online",
        "port": state.port,
        "uptime": state.started_at.elapsed().as_secs_f64(),
        "connectedClients": state.clients.load(Ordering::Relaxed),
        "hasActiveSong": has_active,
        "timestamp": chrono::Utc::now().timestamp_millis(),
    }))
}

async fn docs_handler(State(state): State<ServerShared>) -> Html<String> {
    Html(format!(
        "<!DOCTYPE html><html><head><meta charset='UTF-8'><title>API Docs</title></head><body style='background:#121212;color:#eee;font-family:sans-serif;padding:32px;'><h1>sosu! Widgets - API</h1><ul><li><code>GET http://localhost:{0}/json</code> — Current playing song JSON</li><li><code>GET http://localhost:{0}/status</code> — Server status</li><li><code>GET http://localhost:{0}/image</code> — Current song cover image</li><li><code>GET http://localhost:{0}/widget?theme=default</code> — OBS browser source widget</li><li><code>WS ws://localhost:{0}/</code> — Live now-playing WebSocket stream</li></ul></body></html>",
        state.port
    ))
}

async fn image_handler(State(state): State<ServerShared>) -> Response {
    let img_path = state.now_playing.read().ok().and_then(|g| {
        g.as_ref()
            .and_then(|d| d.get("imageFile").and_then(|v| v.as_str()).map(|s| s.to_string()))
    });
    let Some(p) = img_path else {
        return (StatusCode::NOT_FOUND, "No image").into_response();
    };
    let Ok(bytes) = std::fs::read(&p) else {
        return (StatusCode::NOT_FOUND, "Image not found").into_response();
    };
    let lower = p.to_ascii_lowercase();
    let mime = if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".gif") {
        "image/gif"
    } else {
        "image/jpeg"
    };
    ([(header::CONTENT_TYPE, mime)], bytes).into_response()
}

async fn refresh_handler(State(state): State<ServerShared>) -> Json<Value> {
    let mut guard = state.github_cache.write().await;
    *guard = None;
    Json(json!({ "success": true, "message": "Cache cleared successfully" }))
}

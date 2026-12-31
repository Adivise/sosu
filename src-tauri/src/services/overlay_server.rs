use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use crate::services::lazer_reader::{
    detect_osu_process, DetectedOsuProcess, LazerPollResult, LazerReader,
};

use axum::body::Body;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Json, Redirect, Response};
use axum::routing::{get, post};
use axum::Router;
use futures_util::stream::{self, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::{broadcast, oneshot, watch, RwLock as AsyncRwLock};

use rtosu_dataprovider::overlays::OverlayMetadata;
use rtosu_dataprovider::server::{
    create_router_with, AppState as RtosuAppState, JsonPayload, PublishedPacket,
};
use rtosu_dataprovider::{OsuReader, OsuReaderMode};

pub const DEFAULT_OVERLAY_PORT: u16 = 24050;
const DEFAULT_POLL_RATE_HZ: u64 = 60;
const TOSU_COUNTERS_REPO: &str = "tosuapp/counters";
const TOSU_COUNTERS_BRANCH: &str = "master";
const SOSU_OVERLAYS_REPO: &str = "Adivise/sosu-overlays";
const SOSU_OVERLAYS_BRANCH: &str = "main";
const DEFAULT_OVERLAY_SLUG: &str = "SunLite";
const DEFAULT_OVERLAY_MARKER: &str = ".sosu-default-overlay-seeded";
const GITHUB_CACHE_TTL_SECS: u64 = 300;

#[derive(Clone)]
struct ManagerWebState {
    overlays_dir: PathBuf,
    port: u16,
    attached: Arc<AtomicBool>,
    remote_cache: Arc<AsyncRwLock<Option<(Instant, Vec<Value>)>>>,
    settings_tx: broadcast::Sender<(String, Value)>,
}

#[derive(Deserialize)]
struct CommandsQuery {
    l: Option<String>,
}

#[derive(Deserialize)]
struct SaveSettingsPayload {
    settings: Value,
}

#[derive(Deserialize)]
struct SlugPayload {
    slug: String,
}

fn default_v2_settings(packet: &rtosu_dataprovider::v2::TosuV2Packet) -> Value {
    json!({
        "interfaceVisible": true,
        "replayUIVisible": true,
        "chatVisibilityStatus": { "number": 0, "name": "hidden" },
        "leaderboard": {
            "visible": false,
            "type": { "number": 0, "name": "local" }
        },
        "progressBar": { "number": 0, "name": "off" },
        "bassDensity": 0.0,
        "resolution": {
            "fullscreen": false,
            "width": 1920,
            "height": 1080,
            "widthFullscreen": 1920,
            "heightFullscreen": 1080
        },
        "client": {
            "updateAvailable": false,
            "branch": 0,
            "version": ""
        },
        "scoreMeter": {
            "type": { "number": 0, "name": "none" },
            "size": 1.0
        },
        "cursor": {
            "useSkinCursor": true,
            "autoSize": false,
            "size": 1.0,
            "menuSize": 1.0
        },
        "mouse": {
            "rawInput": false,
            "disableButtons": false,
            "disableWheel": false,
            "sensitivity": 1.0
        },
        "mania": {
            "speedBPMScale": true,
            "usePerBeatmapSpeedScale": true
        },
        "sort": { "number": 0, "name": "artist" },
        "group": { "number": 0, "name": "none" },
        "skin": {
            "useDefaultSkinInEditor": false,
            "ignoreBeatmapSkins": false,
            "tintSliderBall": true,
            "useTaikoSkin": false,
            "name": packet.folders.skin
        },
        "mode": {
            "number": packet.play.mode.number,
            "name": packet.play.mode.name
        },
        "audio": {
            "ignoreBeatmapSounds": false,
            "useSkinSamples": false,
            "volume": {
                "master": 100,
                "music": 100,
                "effect": 100
            },
            "offset": {
                "universal": 0
            }
        },
        "background": {
            "dim": 0,
            "video": true,
            "storyboard": true
        },
        "keybinds": {
            "osu": {
                "k1": "Z",
                "k2": "X",
                "smokeKey": "C"
            },
            "fruits": {
                "k1": "Left",
                "k2": "Right",
                "Dash": "Shift"
            },
            "taiko": {
                "innerLeft": "X",
                "innerRight": "C",
                "outerLeft": "Z",
                "outerRight": "V"
            },
            "quickRetry": "OemTilde"
        }
    })
}

fn build_enriched_published_packet(
    packet: rtosu_dataprovider::v2::TosuV2Packet,
    play_mods_array: Option<Vec<Value>>,
    results_mods_array: Option<Vec<Value>>,
    attached: bool,
) -> Option<PublishedPacket> {
    let mut val = serde_json::to_value(&packet).ok()?;
    if let Some(root) = val.as_object_mut() {
        root.entry("settings".to_string())
            .or_insert_with(|| default_v2_settings(&packet));
    }
    if let Some(arr) = play_mods_array {
        if let Some(obj) = val.pointer_mut("/play/mods").and_then(|v| v.as_object_mut()) {
            obj.insert("array".to_string(), Value::Array(arr));
        }
    }
    if let Some(arr) = results_mods_array {
        if let Some(obj) = val
            .pointer_mut("/resultsScreen/mods")
            .and_then(|v| v.as_object_mut())
        {
            obj.insert("array".to_string(), Value::Array(arr));
        }
    }
    let bytes = serde_json::to_vec(&val).ok()?;
    Some(PublishedPacket {
        packet: Arc::new(packet),
        json: axum::body::Bytes::from(bytes),
        attached,
    })
}

fn build_lazer_published_packet(res: LazerPollResult) -> Option<PublishedPacket> {
    build_enriched_published_packet(
        res.packet,
        Some(res.play_mods_array),
        Some(res.results_mods_array),
        true,
    )
}

pub struct OverlayServerManager {
    overlays_dir: PathBuf,
    port: u16,
    running: bool,
    attached: Arc<AtomicBool>,
    attached_client: Arc<RwLock<String>>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    poll_stop: Option<Arc<AtomicBool>>,
}

impl OverlayServerManager {
    pub fn new(overlays_dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&overlays_dir);
        Self {
            overlays_dir,
            port: DEFAULT_OVERLAY_PORT,
            running: false,
            attached: Arc::new(AtomicBool::new(false)),
            attached_client: Arc::new(RwLock::new(String::new())),
            shutdown_tx: None,
            poll_stop: None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn is_osu_attached(&self) -> bool {
        self.running && self.attached.load(Ordering::Relaxed)
    }

    pub fn attached_client(&self) -> String {
        if !self.is_osu_attached() {
            return String::new();
        }
        self.attached_client
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn overlays_dir(&self) -> &PathBuf {
        &self.overlays_dir
    }

    pub async fn start(&mut self, port: u16) -> Result<Value, String> {
        if self.running {
            return Ok(json!({
                "success": true,
                "port": self.port,
                "url": format!("http://localhost:{}", self.port),
                "managerUrl": format!("http://localhost:{}/overlays", self.port),
                "dashboardUrl": format!("http://localhost:{}/overlays/", self.port),
                "overlaysDir": self.overlays_dir.to_string_lossy(),
            }));
        }

        let _ = std::fs::create_dir_all(&self.overlays_dir);
        let default_overlays_dir = self.overlays_dir.clone();
        tokio::spawn(async move {
            ensure_default_overlay(default_overlays_dir).await;
        });

        let addr = format!("127.0.0.1:{}", port);
        let listener = tokio::net::TcpListener::bind(&addr).await.map_err(|e| {
            if e.kind() == std::io::ErrorKind::AddrInUse {
                format!(
                    "Port {} is already in use (is tosu or another overlay server running?)",
                    port
                )
            } else {
                format!("Failed to bind overlay server on {}: {}", addr, e)
            }
        })?;

        let initial_packet = build_enriched_published_packet(
            rtosu_dataprovider::v2::TosuV2Packet::default(),
            None,
            None,
            false,
        )
        .unwrap_or_else(|| PublishedPacket::default_packet().detached());
        let (packet_tx, packet_rx) = watch::channel(initial_packet);

        let rtosu_state =
            RtosuAppState::with_overlays(packet_rx, self.overlays_dir.clone());
        let rtosu_router = create_router_with(rtosu_state, true, true, true, JsonPayload::V1);

        let (settings_tx, _) = broadcast::channel::<(String, Value)>(64);
        let manager_state = ManagerWebState {
            overlays_dir: self.overlays_dir.clone(),
            port,
            attached: self.attached.clone(),
            remote_cache: Arc::new(AsyncRwLock::new(None)),
            settings_tx,
        };
        let manager_router = Router::new()
            .route("/overlays", get(handle_manager_page))
            .route("/overlays/", get(handle_manager_page))
            .route("/overlay", get(handle_manager_page))
            .route("/manager", get(handle_manager_page))
            .route("/docs", get(handle_docs_page))
            .route("/websocket/commands", get(handle_ws_commands))
            .route(
                "/overlays/__rtosu/overlay-shim.js",
                get(handle_enhanced_overlay_shim),
            )
            .route("/overlays/{slug}", get(handle_direct_overlay_redirect))
            .route("/overlays/{slug}/", get(handle_direct_overlay_entry))
            .route("/overlays/{slug}/{*path}", get(handle_direct_overlay_asset))
            .route("/api/sosu-overlays/installed", get(handle_api_installed))
            .route("/api/sosu-overlays/remote", get(handle_api_remote))
            .route("/api/sosu-overlays/install", post(handle_api_install))
            .route("/api/sosu-overlays/delete", post(handle_api_delete))
            .route("/api/sosu-overlays/open-folder", post(handle_api_open_folder))
            .route(
                "/api/sosu-overlays/settings/{slug}",
                get(handle_api_get_settings).post(handle_api_save_settings),
            )
            .with_state(manager_state);
        let app = manager_router.fallback_service(rtosu_router);

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let poll_stop = Arc::new(AtomicBool::new(false));
        let poll_stop_bg = poll_stop.clone();
        let attached_bg = self.attached.clone();
        let attached_client_bg = self.attached_client.clone();
        let offsets_cache_dir = self
            .overlays_dir
            .parent()
            .unwrap_or(&self.overlays_dir)
            .join("lazer-offsets");
        attached_bg.store(false, Ordering::Relaxed);
        if let Ok(mut g) = attached_client_bg.write() {
            g.clear();
        }

        // Spawn dedicated blocking thread for osu! (stable + lazer) memory polling + rosu-pp
        std::thread::Builder::new()
            .name("sosu-osu-overlay-poll".to_string())
            .spawn(move || {
                let interval = Duration::from_millis(1000 / DEFAULT_POLL_RATE_HZ);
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
                let mut last_published: Option<PublishedPacket> = None;

                while !poll_stop_bg.load(Ordering::Relaxed) {
                    // 1) Active osu!lazer (64-bit) session
                    if let Some(lr) = lazer_reader.as_mut() {
                        if let Some(res) = lr.poll() {
                            attached_bg.store(true, Ordering::Relaxed);
                            if let Some(published) = build_lazer_published_packet(res) {
                                let unchanged = last_published
                                    .as_ref()
                                    .map(|last| {
                                        last.attached
                                            && last.json == published.json
                                            && last.packet.play.key_overlay
                                                == published.packet.play.key_overlay
                                    })
                                    .unwrap_or(false);
                                if !unchanged {
                                    let _ = packet_tx.send(published.clone());
                                    last_published = Some(published);
                                }
                            }
                            std::thread::sleep(interval);
                            continue;
                        } else if !lr.is_alive() {
                            lazer_reader = None;
                            attached_bg.store(false, Ordering::Relaxed);
                            if let Ok(mut g) = attached_client_bg.write() {
                                g.clear();
                            }
                            if let Some(prev) = last_published.as_ref() {
                                if prev.attached {
                                    let detached = prev.clone().detached();
                                    let _ = packet_tx.send(detached.clone());
                                    last_published = Some(detached);
                                }
                            }
                        } else {
                            // Process alive, waiting for GameBase scan to resolve
                            std::thread::sleep(interval);
                            continue;
                        }
                    }

                    // 2) Active osu!stable (32-bit) session
                    if stable_active {
                        if let Some(reader) = stable_reader.as_mut() {
                            if let Ok(packet) = reader.poll() {
                                let stable_attached = reader.is_attached();
                                if stable_attached {
                                    if !attached_bg.swap(true, Ordering::Relaxed) {
                                        if let Ok(mut g) = attached_client_bg.write() {
                                            *g = "osu!stable".to_string();
                                        }
                                    }
                                } else {
                                    stable_active = false;
                                    if attached_bg.swap(false, Ordering::Relaxed) {
                                        if let Ok(mut g) = attached_client_bg.write() {
                                            g.clear();
                                        }
                                    }
                                }

                                let unchanged = last_published
                                    .as_ref()
                                    .map(|last| {
                                        last.attached == stable_attached && *last.packet == packet
                                    })
                                    .unwrap_or(false);

                                if !unchanged {
                                    if let Some(published) = build_enriched_published_packet(
                                        packet,
                                        None,
                                        None,
                                        stable_attached,
                                    ) {
                                        let _ = packet_tx.send(published.clone());
                                        last_published = Some(published);
                                    }
                                }
                            }
                        }
                        std::thread::sleep(interval);
                        continue;
                    }

                    // 3) Detached: probe process architecture FIRST so 64-bit osu!lazer is never misidentified as osu!stable
                    if last_probe.elapsed() >= Duration::from_millis(500) {
                        last_probe = Instant::now();
                        match detect_osu_process() {
                            Some(DetectedOsuProcess::Lazer(info)) => {
                                if last_lazer_fail.elapsed() >= Duration::from_secs(10) {
                                    match LazerReader::attach(info.clone(), &offsets_cache_dir) {
                                        Ok(lr) => {
                                            let label = if info.version.is_empty() {
                                                "osu!lazer".to_string()
                                            } else {
                                                format!("osu!lazer (v{})", info.version)
                                            };
                                            if let Ok(mut g) = attached_client_bg.write() {
                                                *g = label;
                                            }
                                            lazer_reader = Some(lr);
                                            continue;
                                        }
                                        Err(e) => {
                                            eprintln!("[Overlay] osu!lazer attach failed: {}", e);
                                            last_lazer_fail = Instant::now();
                                        }
                                    }
                                }
                            }
                            Some(DetectedOsuProcess::Stable) => {
                                stable_active = true;
                                continue;
                            }
                            None => {}
                        }
                    }

                    std::thread::sleep(interval);
                }
                attached_bg.store(false, Ordering::Relaxed);
                if let Ok(mut g) = attached_client_bg.write() {
                    g.clear();
                }
            })
            .map_err(|e| format!("Failed to spawn osu! reader thread: {}", e))?;

        // Spawn axum HTTP + WebSocket server with graceful shutdown
        tokio::spawn(async move {
            let svc = app.into_make_service_with_connect_info::<SocketAddr>();
            let _ = axum::serve(listener, svc)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                })
                .await;
        });

        self.port = port;
        self.running = true;
        self.shutdown_tx = Some(shutdown_tx);
        self.poll_stop = Some(poll_stop);

        Ok(json!({
            "success": true,
            "port": port,
            "url": format!("http://localhost:{}", port),
            "managerUrl": format!("http://localhost:{}/overlays", port),
            "dashboardUrl": format!("http://localhost:{}/overlays/", port),
            "overlaysDir": self.overlays_dir.to_string_lossy(),
        }))
    }

    pub async fn stop(&mut self) {
        if let Some(flag) = self.poll_stop.take() {
            flag.store(true, Ordering::SeqCst);
        }
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        self.attached.store(false, Ordering::Relaxed);
        self.running = false;
    }

    pub fn list_installed(&self) -> Vec<Value> {
        list_installed_overlays(&self.overlays_dir, self.port)
    }

    pub fn delete_overlay(&self, slug: &str) -> Result<(), String> {
        delete_overlay_dir(&self.overlays_dir, slug)
    }
}

pub async fn is_overlay_port_active(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    matches!(
        tokio::time::timeout(
            Duration::from_millis(150),
            tokio::net::TcpStream::connect(addr)
        )
        .await,
        Ok(Ok(_))
    )
}

pub fn run_standalone_overlay(overlays_dir: PathBuf, port: u16) {
    #[cfg(target_os = "windows")]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetConsoleWindow() -> *mut std::ffi::c_void;
            fn AllocConsole() -> i32;
            fn SetConsoleTitleW(lpConsoleTitle: *const u16) -> i32;
        }
        unsafe {
            if GetConsoleWindow().is_null() {
                AllocConsole();
            }
            let title: Vec<u16> = "sosu! Overlays\0".encode_utf16().collect();
            SetConsoleTitleW(title.as_ptr());
        }
    }

    let ts = || chrono::Local::now().format("%H:%M:%S").to_string();

    println!("[{}] [INFO] Overlays folder: {}", ts(), overlays_dir.display());

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("[{}] [ERROR] Failed to start async runtime: {}", ts(), e);
            wait_for_exit();
            return;
        }
    };

    rt.block_on(async move {
        if is_overlay_port_active(port).await {
            eprintln!(
                "[{}] [ERROR] Overlay server is already running on port {} (either started in sosu! Settings or another shortcut instance).",
                ts(),
                port
            );
            eprintln!(
                "[{}] [INFO] Stop the existing overlay server before launching a new one.",
                ts()
            );
            wait_for_exit();
            return;
        }

        let mut mgr = OverlayServerManager::new(overlays_dir);
        let installed = mgr.list_installed();
        println!(
            "[{}] [OK] Found {} installed overlay(s)",
            ts(),
            installed.len()
        );
        for ov in &installed {
            if let Some(name) = ov.get("name").and_then(|v| v.as_str()) {
                let ver = ov.get("version").and_then(|v| v.as_str()).unwrap_or("");
                if ver.is_empty() {
                    println!("       - {}", name);
                } else {
                    println!("       - {} (v{})", name, ver.trim_start_matches(['v', 'V']));
                }
            }
        }

        println!(
            "[{}] [INFO] Starting overlay server on http://localhost:{} ...",
            ts(),
            port
        );
        match mgr.start(port).await {
            Ok(_) => {
                let manager_url = format!("http://localhost:{}/overlays", port);
                println!("[{}] [OK] Server ready!", ts());
                println!("[{}] [OK] Web Manager: {}", ts(), manager_url);
                println!("[{}] [OK] API Docs:    http://localhost:{}/docs", ts(), port);
                println!(
                    "[{}] [OK] WebSocket:   ws://localhost:{}/websocket/v2",
                    ts(),
                    port
                );
                println!("[{}] [INFO] Opening Web Manager in browser...", ts());

                #[cfg(target_os = "windows")]
                {
                    let _ = std::process::Command::new("cmd")
                        .args(["/C", "start", "", &manager_url])
                        .spawn();
                }
                #[cfg(target_os = "macos")]
                {
                    let _ = std::process::Command::new("open").arg(&manager_url).spawn();
                }
                #[cfg(all(unix, not(target_os = "macos")))]
                {
                    let _ = std::process::Command::new("xdg-open")
                        .arg(&manager_url)
                        .spawn();
                }

                println!(
                    "[{}] [INFO] Waiting for osu! (stable / lazer) ...",
                    ts()
                );

                let mut was_attached = false;
                let mut tick = tokio::time::interval(Duration::from_millis(500));
                loop {
                    tokio::select! {
                        _ = tokio::signal::ctrl_c() => {
                            println!("\n[{}] [INFO] Shutting down overlay server...", ts());
                            break;
                        }
                        _ = tick.tick() => {
                            let attached = mgr.is_osu_attached();
                            if attached && !was_attached {
                                let client = mgr.attached_client();
                                let label = if client.is_empty() { "osu!.exe" } else { &client };
                                println!("[{}] [OK] Attached to {} — streaming live data!", ts(), label);
                                was_attached = true;
                            } else if !attached && was_attached {
                                println!("[{}] [WARN] osu! closed — waiting for reconnect...", ts());
                                was_attached = false;
                            }
                        }
                    }
                }
                mgr.stop().await;
            }
            Err(e) => {
                eprintln!("[{}] [ERROR] {}", ts(), e);
                wait_for_exit();
            }
        }
    });
}

fn wait_for_exit() {
    println!("\nPress Enter to close...");
    let mut buf = String::new();
    let _ = std::io::stdin().read_line(&mut buf);
}

fn list_installed_overlays(dir: &PathBuf, port: u16) -> Vec<Value> {
    let mut items = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return items;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() || !path.join("index.html").is_file() {
            continue;
        }
        let slug = entry.file_name().to_string_lossy().to_string();
        if slug.starts_with('.') {
            continue;
        }
        let meta = OverlayMetadata::load(&path);
        let display_name = meta.display_name(&slug);
        let encoded = urlencoding::encode(&slug);
        let has_settings = path.join("settings.json").is_file();
        items.push(json!({
            "slug": slug,
            "name": display_name,
            "author": meta.author,
            "version": meta.version,
            "resolution": meta.resolution,
            "usecase": meta.usecase,
            "hasSettings": has_settings,
            "url": format!("http://localhost:{}/overlays/{}/", port, encoded),
        }));
    }
    items.sort_by(|a, b| {
        a.get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_lowercase()
            .cmp(
                &b.get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_lowercase(),
            )
    });
    items
}

fn delete_overlay_dir(dir: &PathBuf, slug: &str) -> Result<(), String> {
    if slug.is_empty() || slug.contains('/') || slug.contains('\\') || slug.contains("..") {
        return Err("Invalid overlay name".to_string());
    }
    let target = dir.join(slug);
    if !target.exists() {
        return Err("Overlay not found".to_string());
    }
    std::fs::remove_dir_all(&target).map_err(|e| format!("Failed to delete overlay: {}", e))?;
    bump_overlays_dir_mtime(dir);
    Ok(())
}

/// Auto-download the default SOSU overlay (`SunLite`) from `Adivise/sosu-overlays`
/// on first startup if it is not already installed and has not been seeded before.
async fn ensure_default_overlay(overlays_dir: PathBuf) {
    let _ = std::fs::create_dir_all(&overlays_dir);
    let marker = overlays_dir.join(DEFAULT_OVERLAY_MARKER);
    let default_index = overlays_dir.join(DEFAULT_OVERLAY_SLUG).join("index.html");
    if default_index.is_file() || marker.exists() {
        return;
    }
    match download_overlay_from_repo_tree(
        &overlays_dir,
        SOSU_OVERLAYS_REPO,
        SOSU_OVERLAYS_BRANCH,
        "overlays",
        DEFAULT_OVERLAY_SLUG,
    )
    .await
    {
        Ok(files) => {
            let _ = std::fs::write(&marker, b"1");
            eprintln!(
                "[sosu-overlay] Auto-installed default overlay '{}' ({} files)",
                DEFAULT_OVERLAY_SLUG, files
            );
        }
        Err(err) => {
            eprintln!(
                "[sosu-overlay] Skipped auto-install of default overlay '{}': {}",
                DEFAULT_OVERLAY_SLUG, err
            );
        }
    }
}

/// Fast 1-API-call recursive overlay download using GitHub Git Trees + parallel raw fetches.
async fn download_overlay_from_repo_tree(
    installed_dir: &PathBuf,
    repo: &str,
    branch: &str,
    base_path: &str,
    slug: &str,
) -> Result<usize, String> {
    if !is_safe_slug(slug) {
        return Err("Invalid overlay name".to_string());
    }
    let client = github_client()?;
    let tree_url = format!(
        "https://api.github.com/repos/{}/git/trees/{}?recursive=1",
        repo, branch
    );
    let resp = client
        .get(&tree_url)
        .send()
        .await
        .map_err(|e| format!("GitHub tree fetch error: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("GitHub tree API returned {}", resp.status()));
    }
    let body: Value = resp
        .json()
        .await
        .map_err(|e| format!("Invalid GitHub tree JSON: {}", e))?;
    let prefix = format!("{}/{}/", base_path.trim_matches('/'), slug);
    let mut file_paths: Vec<(String, String)> = Vec::new();
    if let Some(entries) = body.get("tree").and_then(|v| v.as_array()) {
        for entry in entries {
            if entry.get("type").and_then(|v| v.as_str()) != Some("blob") {
                continue;
            }
            let Some(full_path) = entry.get("path").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(rel_path) = full_path.strip_prefix(&prefix) else {
                continue;
            };
            if rel_path.is_empty()
                || rel_path.contains("..")
                || rel_path.starts_with('/')
                || rel_path.starts_with('\\')
            {
                continue;
            }
            file_paths.push((full_path.to_string(), rel_path.to_string()));
        }
    }
    if file_paths.is_empty() {
        return Err(format!("Overlay '{}' not found in {}", slug, repo));
    }

    std::fs::create_dir_all(installed_dir)
        .map_err(|e| format!("Failed to create overlays root directory: {}", e))?;

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let staging_root = installed_dir
        .parent()
        .unwrap_or(installed_dir.as_path())
        .join(".sosu-overlay-staging");
    let stage_dir = staging_root.join(format!("stage-{}", nonce));
    let target_dir = installed_dir.join(slug);
    std::fs::create_dir_all(&stage_dir)
        .map_err(|e| format!("Failed to create staging directory: {}", e))?;

    let repo_owned = repo.to_string();
    let branch_owned = branch.to_string();
    let results: Vec<Result<(), String>> = stream::iter(file_paths.into_iter().map(|(full_path, rel_path)| {
        let client = client.clone();
        let stage_dir = stage_dir.clone();
        let repo = repo_owned.clone();
        let branch = branch_owned.clone();
        async move {
            let encoded_path = full_path
                .split('/')
                .map(|seg| urlencoding::encode(seg).into_owned())
                .collect::<Vec<_>>()
                .join("/");
            let raw_url = format!(
                "https://raw.githubusercontent.com/{}/{}/{}",
                repo, branch, encoded_path
            );
            let resp = client
                .get(&raw_url)
                .send()
                .await
                .map_err(|e| format!("Download failed for {}: {}", rel_path, e))?;
            if !resp.status().is_success() {
                return Err(format!("HTTP {} for {}", resp.status(), rel_path));
            }
            let bytes = resp
                .bytes()
                .await
                .map_err(|e| format!("Read failed for {}: {}", rel_path, e))?;
            let dest = stage_dir.join(&rel_path);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("Mkdir failed for {}: {}", rel_path, e))?;
            }
            std::fs::write(&dest, &bytes)
                .map_err(|e| format!("Write failed for {}: {}", rel_path, e))?;
            Ok(())
        }
    }))
    .buffer_unordered(12)
    .collect()
    .await;

    let downloaded = results.len();
    for res in results {
        if let Err(err) = res {
            let _ = std::fs::remove_dir_all(&stage_dir);
            return Err(err);
        }
    }

    if target_dir.exists() {
        let _ = std::fs::remove_dir_all(&target_dir);
    }
    if let Err(e) = std::fs::rename(&stage_dir, &target_dir) {
        let _ = std::fs::remove_dir_all(&stage_dir);
        return Err(format!("Failed to finalize overlay directory: {}", e));
    }
    let _ = std::fs::remove_dir(&staging_root);
    bump_overlays_dir_mtime(installed_dir);
    Ok(downloaded)
}

fn github_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent("sosu-overlay-manager/3.0")
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| format!("HTTP client error: {}", e))
}

async fn fetch_github_dir_entries(client: &reqwest::Client, path: &str) -> Vec<Value> {
    let url = format!(
        "https://api.github.com/repos/{}/contents/{}?ref={}",
        TOSU_COUNTERS_REPO, path, TOSU_COUNTERS_BRANCH
    );
    let Ok(resp) = client.get(&url).send().await else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    resp.json::<Vec<Value>>().await.unwrap_or_default()
}

fn strip_ext_lower(filename: &str) -> String {
    match filename.rfind('.') {
        Some(idx) => filename[..idx].to_lowercase(),
        None => filename.to_lowercase(),
    }
}

/// List available tosu overlays from `tosuapp/counters` on GitHub, including preview images/GIFs.
pub async fn fetch_remote_tosu_overlays(installed_dir: &PathBuf) -> Result<Vec<Value>, String> {
    let client = github_client()?;
    let counters_url = format!(
        "https://api.github.com/repos/{}/contents/counters?ref={}",
        TOSU_COUNTERS_REPO, TOSU_COUNTERS_BRANCH
    );

    let (counters_res, image_entries, gif_entries) = tokio::join!(
        client.get(&counters_url).send(),
        fetch_github_dir_entries(&client, ".github/images"),
        fetch_github_dir_entries(&client, ".github/gifs"),
    );

    let resp = counters_res.map_err(|e| format!("Failed to fetch tosu counters catalog: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("GitHub API returned status {}", resp.status()));
    }
    let entries: Vec<Value> = resp
        .json()
        .await
        .map_err(|e| format!("Invalid GitHub API response: {}", e))?;

    let mut images_map: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
    for entry in image_entries {
        if entry.get("type").and_then(|v| v.as_str()) != Some("file") {
            continue;
        }
        let (Some(fname), Some(dl)) = (
            entry.get("name").and_then(|v| v.as_str()),
            entry.get("download_url").and_then(|v| v.as_str()),
        ) else {
            continue;
        };
        let stem = strip_ext_lower(fname);
        let base_stem = stem.trim_end_matches(|c: char| c.is_ascii_digit()).trim().to_string();
        images_map.entry(stem.clone()).or_default().push(dl.to_string());
        if base_stem != stem && !base_stem.is_empty() {
            images_map.entry(base_stem).or_default().push(dl.to_string());
        }
    }

    let mut gifs_map: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for entry in gif_entries {
        if entry.get("type").and_then(|v| v.as_str()) != Some("file") {
            continue;
        }
        let (Some(fname), Some(dl)) = (
            entry.get("name").and_then(|v| v.as_str()),
            entry.get("download_url").and_then(|v| v.as_str()),
        ) else {
            continue;
        };
        let stem = strip_ext_lower(fname);
        gifs_map.entry(stem).or_insert_with(|| dl.to_string());
    }

    let dir_entries: Vec<(String, String)> = entries
        .into_iter()
        .filter(|e| e.get("type").and_then(|v| v.as_str()) == Some("dir"))
        .filter_map(|e| {
            let name = e.get("name").and_then(|v| v.as_str())?.to_string();
            let html_url = e
                .get("html_url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            Some((name, html_url))
        })
        .collect();

    let fetched: Vec<(String, String, OverlayMetadata)> = stream::iter(dir_entries)
        .map(|(name, html_url)| {
            let client = client.clone();
            async move {
                let meta_url = format!(
                    "https://raw.githubusercontent.com/{}/{}/counters/{}/metadata.txt",
                    TOSU_COUNTERS_REPO,
                    TOSU_COUNTERS_BRANCH,
                    urlencoding::encode(&name)
                );
                let meta = match client.get(&meta_url).send().await {
                    Ok(r) if r.status().is_success() => r
                        .text()
                        .await
                        .map(|t| OverlayMetadata::parse(&t))
                        .unwrap_or_default(),
                    _ => OverlayMetadata::default(),
                };
                (name, html_url, meta)
            }
        })
        .buffer_unordered(16)
        .collect()
        .await;

    let mut out = Vec::with_capacity(fetched.len());
    for (name, html_url, meta) in fetched {
        let key = name.to_lowercase();
        let imgs = images_map.get(&key).cloned().unwrap_or_default();
        let gif = gifs_map.get(&key).cloned();
        let preview_image = imgs.first().cloned().or_else(|| gif.clone());
        let mut previews: Vec<String> = Vec::new();
        if let Some(ref g) = gif {
            previews.push(g.clone());
        }
        for img in &imgs {
            if !previews.contains(img) {
                previews.push(img.clone());
            }
        }
        let installed = installed_dir.join(&name).join("index.html").is_file();
        let (fallback_name, fallback_author) = match name.to_lowercase().rfind(" by ") {
            Some(pos) => (
                name[..pos].trim().to_string(),
                name[pos + 4..].trim().to_string(),
            ),
            None => (name.clone(), String::new()),
        };
        let display_name = if meta.name.is_empty() {
            fallback_name
        } else {
            meta.name
        };
        let author = if meta.author.is_empty() {
            fallback_author
        } else {
            meta.author
        };
        let version = meta.version.trim_start_matches(['v', 'V']).to_string();
        out.push(json!({
            "slug": name,
            "name": name,
            "displayName": display_name,
            "author": author,
            "version": version,
            "resolution": meta.resolution,
            "installed": installed,
            "htmlUrl": html_url,
            "previewImage": preview_image,
            "previewGif": gif,
            "previews": previews,
        }));
    }
    out.sort_by(|a, b| {
        a.get("displayName")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_lowercase()
            .cmp(
                &b.get("displayName")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_lowercase(),
            )
    });

    // Prepend official overlays from `Adivise/sosu-overlays` (e.g. `SunLite`)
    // so users can always browse or re-install the default SOSU overlay.
    let sosu_url = format!(
        "https://api.github.com/repos/{}/contents/overlays?ref={}",
        SOSU_OVERLAYS_REPO, SOSU_OVERLAYS_BRANCH
    );
    if let Ok(sosu_resp) = client.get(&sosu_url).send().await {
        if sosu_resp.status().is_success() {
            if let Ok(sosu_entries) = sosu_resp.json::<Vec<Value>>().await {
                let mut official = Vec::new();
                for entry in sosu_entries {
                    if entry.get("type").and_then(|v| v.as_str()) != Some("dir") {
                        continue;
                    }
                    let Some(name) = entry.get("name").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    if !is_safe_slug(name) {
                        continue;
                    }
                    let html_url = entry
                        .get("html_url")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let installed = installed_dir.join(name).join("index.html").is_file();
                    let meta_url = format!(
                        "https://raw.githubusercontent.com/{}/{}/overlays/{}/metadata.txt",
                        SOSU_OVERLAYS_REPO,
                        SOSU_OVERLAYS_BRANCH,
                        urlencoding::encode(name)
                    );
                    let meta = match client.get(&meta_url).send().await {
                        Ok(r) if r.status().is_success() => r
                            .text()
                            .await
                            .ok()
                            .map(|t| OverlayMetadata::parse(&t))
                            .unwrap_or_default(),
                        _ => OverlayMetadata::default(),
                    };
                    let display_name = if meta.name.is_empty() {
                        name.to_string()
                    } else {
                        meta.name
                    };
                    let version = meta.version.trim_start_matches(['v', 'V']).to_string();
                    official.push(json!({
                        "slug": name,
                        "name": name,
                        "displayName": display_name,
                        "author": meta.author,
                        "version": version,
                        "resolution": meta.resolution,
                        "installed": installed,
                        "htmlUrl": html_url,
                        "previewImage": "",
                        "previewGif": "",
                        "previews": [],
                    }));
                }
                if !official.is_empty() {
                    official.extend(out);
                    out = official;
                }
            }
        }
    }

    Ok(out)
}

/// Force the overlays root directory's modification timestamp to advance so
/// `rtosu_dataprovider::overlays::OverlayStore` immediately invalidates its
/// cache and serves newly installed or deleted overlays without a restart.
fn bump_overlays_dir_mtime(overlays_dir: &PathBuf) {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let marker = overlays_dir.join(format!(".sosu-refresh-{}", stamp));
    std::thread::sleep(Duration::from_millis(20));
    if std::fs::write(&marker, b"").is_ok() {
        let _ = std::fs::remove_file(&marker);
    }
}

/// Download a tosu overlay folder recursively from `tosuapp/counters/counters/<slug>`.
pub async fn install_tosu_overlay_from_github(
    installed_dir: &PathBuf,
    slug: &str,
) -> Result<Value, String> {
    if !is_safe_slug(slug) {
        return Err("Invalid overlay name".to_string());
    }

    // Try official `Adivise/sosu-overlays` first (e.g. `SunLite`).
    if let Ok(files) = download_overlay_from_repo_tree(
        installed_dir,
        SOSU_OVERLAYS_REPO,
        SOSU_OVERLAYS_BRANCH,
        "overlays",
        slug,
    )
    .await
    {
        return Ok(json!({
            "success": true,
            "slug": slug,
            "files": files,
        }));
    }

    let client = github_client()?;
    std::fs::create_dir_all(installed_dir)
        .map_err(|e| format!("Failed to create overlays root directory: {}", e))?;

    // Stage completely outside `installed_dir` (under `<data>/.sosu-overlay-staging/`)
    // on the same filesystem so `std::fs::rename` is atomic AND no temporary folder
    // can ever appear inside `data/sosu-overlays/` while downloading.
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let staging_root = installed_dir
        .parent()
        .unwrap_or(installed_dir.as_path())
        .join(".sosu-overlay-staging");
    let stage_dir = staging_root.join(format!("stage-{}", nonce));
    let target_dir = installed_dir.join(slug);
    std::fs::create_dir_all(&stage_dir)
        .map_err(|e| format!("Failed to create staging directory: {}", e))?;

    let root_api = format!(
        "https://api.github.com/repos/{}/contents/counters/{}?ref={}",
        TOSU_COUNTERS_REPO,
        urlencoding::encode(slug),
        TOSU_COUNTERS_BRANCH
    );

    let mut queue: Vec<(String, PathBuf)> = vec![(root_api, stage_dir.clone())];
    let mut downloaded_files: usize = 0;

    let download_result: Result<(), String> = async {
        while let Some((api_url, local_dir)) = queue.pop() {
            let resp = client
                .get(&api_url)
                .send()
                .await
                .map_err(|e| format!("GitHub fetch error: {}", e))?;
            if !resp.status().is_success() {
                return Err(format!("GitHub API error {} for {}", resp.status(), slug));
            }
            let entries: Vec<Value> = resp
                .json()
                .await
                .map_err(|e| format!("Invalid JSON from GitHub: {}", e))?;

            for entry in entries {
                let kind = entry.get("type").and_then(|v| v.as_str()).unwrap_or("");
                let Some(name) = entry.get("name").and_then(|v| v.as_str()) else {
                    continue;
                };
                if name.contains('/') || name.contains('\\') || name == ".." || name == "." {
                    continue;
                }
                if kind == "dir" {
                    if let Some(sub_url) = entry.get("url").and_then(|v| v.as_str()) {
                        let sub_dir = local_dir.join(name);
                        let _ = std::fs::create_dir_all(&sub_dir);
                        queue.push((sub_url.to_string(), sub_dir));
                    }
                } else if kind == "file" {
                    if let Some(dl_url) = entry.get("download_url").and_then(|v| v.as_str()) {
                        let bytes = client
                            .get(dl_url)
                            .send()
                            .await
                            .map_err(|e| format!("Download failed for {}: {}", name, e))?
                            .bytes()
                            .await
                            .map_err(|e| format!("Read failed for {}: {}", name, e))?;
                        std::fs::write(local_dir.join(name), &bytes)
                            .map_err(|e| format!("Write failed for {}: {}", name, e))?;
                        downloaded_files += 1;
                    }
                }
            }
        }
        Ok(())
    }
    .await;

    if let Err(err) = download_result {
        let _ = std::fs::remove_dir_all(&stage_dir);
        return Err(err);
    }

    if target_dir.exists() {
        let _ = std::fs::remove_dir_all(&target_dir);
    }
    if let Err(e) = std::fs::rename(&stage_dir, &target_dir) {
        let _ = std::fs::remove_dir_all(&stage_dir);
        return Err(format!("Failed to finalize overlay directory: {}", e));
    }
    let _ = std::fs::remove_dir(&staging_root);

    bump_overlays_dir_mtime(installed_dir);

    Ok(json!({
        "success": true,
        "slug": slug,
        "files": downloaded_files,
    }))
}

// ============================================================================
// Web Overlay Manager (/manager + /api/sosu-overlays/*)
// ============================================================================

async fn handle_api_installed(State(state): State<ManagerWebState>) -> impl IntoResponse {
    let overlays = list_installed_overlays(&state.overlays_dir, state.port);
    Json(json!({
        "success": true,
        "osuAttached": state.attached.load(Ordering::Relaxed),
        "port": state.port,
        "overlaysDir": state.overlays_dir.to_string_lossy(),
        "overlays": overlays,
    }))
}

async fn handle_api_remote(State(state): State<ManagerWebState>) -> impl IntoResponse {
    {
        let guard = state.remote_cache.read().await;
        if let Some((ts, cached)) = guard.as_ref() {
            if ts.elapsed() < Duration::from_secs(GITHUB_CACHE_TTL_SECS) {
                let refreshed: Vec<Value> = cached
                    .iter()
                    .map(|item| {
                        let slug = item.get("slug").and_then(|v| v.as_str()).unwrap_or("");
                        let installed = state.overlays_dir.join(slug).join("index.html").is_file();
                        let mut obj = item.clone();
                        if let Some(m) = obj.as_object_mut() {
                            m.insert("installed".to_string(), json!(installed));
                        }
                        obj
                    })
                    .collect();
                return Json(json!({ "success": true, "overlays": refreshed }));
            }
        }
    }

    match fetch_remote_tosu_overlays(&state.overlays_dir).await {
        Ok(list) => {
            let mut guard = state.remote_cache.write().await;
            *guard = Some((Instant::now(), list.clone()));
            Json(json!({ "success": true, "overlays": list }))
        }
        Err(e) => Json(json!({ "success": false, "error": e })),
    }
}

async fn handle_api_install(
    State(state): State<ManagerWebState>,
    Json(payload): Json<SlugPayload>,
) -> impl IntoResponse {
    match install_tosu_overlay_from_github(&state.overlays_dir, &payload.slug).await {
        Ok(res) => Json(res),
        Err(e) => Json(json!({ "success": false, "error": e })),
    }
}

async fn handle_api_delete(
    State(state): State<ManagerWebState>,
    Json(payload): Json<SlugPayload>,
) -> impl IntoResponse {
    match delete_overlay_dir(&state.overlays_dir, &payload.slug) {
        Ok(()) => Json(json!({ "success": true })),
        Err(e) => Json(json!({ "success": false, "error": e })),
    }
}

#[derive(Deserialize)]
struct OpenFolderPayload {
    slug: Option<String>,
}

async fn handle_api_open_folder(
    State(state): State<ManagerWebState>,
    Json(payload): Json<OpenFolderPayload>,
) -> impl IntoResponse {
    let target = match payload.slug.as_deref() {
        Some(s) if !s.is_empty() && !s.contains('/') && !s.contains('\\') && !s.contains("..") => {
            let p = state.overlays_dir.join(s);
            if p.exists() { p } else { state.overlays_dir.clone() }
        }
        _ => state.overlays_dir.clone(),
    };
    #[cfg(target_os = "windows")]
    let res = std::process::Command::new("explorer").arg(&target).spawn();
    #[cfg(target_os = "macos")]
    let res = std::process::Command::new("open").arg(&target).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let res = std::process::Command::new("xdg-open").arg(&target).spawn();

    match res {
        Ok(_) => Json(json!({ "success": true })),
        Err(e) => Json(json!({ "success": false, "error": e.to_string() })),
    }
}

fn is_safe_slug(slug: &str) -> bool {
    !slug.is_empty()
        && !slug.starts_with('.')
        && !slug.contains('/')
        && !slug.contains('\\')
        && !slug.contains("..")
}

/// Returns the tosu-compatible settings values path: `<data>/settings/<slug>.values.json`.
fn overlay_values_path(overlays_dir: &PathBuf, slug: &str) -> PathBuf {
    overlays_dir
        .parent()
        .unwrap_or(overlays_dir)
        .join("settings")
        .join(format!("{}.values.json", slug))
}

/// Reads saved key-value overrides from `<data>/settings/<slug>.values.json`
/// (with fallback to `<overlays_dir>/<slug>/<slug>.values.json` or `settings.values.json`).
fn read_overlay_values_file(overlays_dir: &PathBuf, slug: &str) -> serde_json::Map<String, Value> {
    let candidates = [
        overlay_values_path(overlays_dir, slug),
        overlays_dir.join(slug).join(format!("{}.values.json", slug)),
        overlays_dir.join(slug).join("settings.values.json"),
    ];
    for path in candidates {
        if let Ok(content) = std::fs::read_to_string(&path) {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&content) {
                return map;
            }
        }
    }
    serde_json::Map::new()
}

fn coerce_setting_value(setting_type: &str, val: Value) -> Value {
    match setting_type {
        "number" => match &val {
            Value::Number(_) => val,
            Value::String(s) => s
                .trim()
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .unwrap_or_else(|| json!(0)),
            _ => json!(0),
        },
        "checkbox" => match &val {
            Value::Bool(_) => val,
            Value::String(s) => Value::Bool(s.eq_ignore_ascii_case("true")),
            _ => val,
        },
        _ => val,
    }
}

fn load_overlay_settings_map(overlays_dir: &PathBuf, slug: &str) -> Option<Value> {
    if !is_safe_slug(slug) {
        return None;
    }
    let path = overlays_dir.join(slug).join("settings.json");
    let content = std::fs::read_to_string(&path).ok()?;
    let items: Vec<Value> = serde_json::from_str(&content).ok()?;
    let saved = read_overlay_values_file(overlays_dir, slug);

    let mut map = serde_json::Map::new();
    for item in items {
        let stype = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if stype == "header" {
            continue;
        }
        if let Some(id) = item.get("uniqueID").and_then(|v| v.as_str()) {
            let raw_val = saved
                .get(id)
                .cloned()
                .or_else(|| item.get("value").cloned());
            if let Some(val) = raw_val {
                map.insert(id.to_string(), coerce_setting_value(stype, val));
            }
        }
    }
    // Include any extra keys present in .values.json that aren't in settings.json
    for (k, v) in saved {
        map.entry(k).or_insert(v);
    }
    Some(Value::Object(map))
}

fn resolve_slug_from_counter_path(raw: &str) -> String {
    let decoded = urlencoding::decode(raw)
        .map(|s| s.into_owned())
        .unwrap_or_else(|_| raw.to_string());
    let trimmed = decoded.trim().trim_matches('/');
    if let Some(rest) = trimmed.strip_prefix("overlays/") {
        rest.split('/').next().unwrap_or("").to_string()
    } else {
        trimmed.split('/').next().unwrap_or("").to_string()
    }
}

async fn handle_direct_overlay_redirect(
    State(state): State<ManagerWebState>,
    AxumPath(slug): AxumPath<String>,
) -> Response {
    let decoded = rtosu_dataprovider::overlays::percent_decode(&slug);
    if !is_safe_slug(&decoded) || !state.overlays_dir.join(&decoded).join("index.html").is_file() {
        return (StatusCode::NOT_FOUND, "overlay not found").into_response();
    }
    let target = format!(
        "/overlays/{}/",
        rtosu_dataprovider::overlays::percent_encode(&decoded)
    );
    Redirect::temporary(&target).into_response()
}

async fn handle_direct_overlay_entry(
    State(state): State<ManagerWebState>,
    AxumPath(slug): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    serve_direct_overlay_file(&state.overlays_dir, &slug, "index.html", &headers).await
}

async fn handle_direct_overlay_asset(
    State(state): State<ManagerWebState>,
    AxumPath((slug, path)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Response {
    serve_direct_overlay_file(&state.overlays_dir, &slug, &path, &headers).await
}

async fn serve_direct_overlay_file(
    overlays_dir: &PathBuf,
    raw_slug: &str,
    rel_path: &str,
    headers: &HeaderMap,
) -> Response {
    let slug = rtosu_dataprovider::overlays::percent_decode(raw_slug);
    if !is_safe_slug(&slug) {
        return (StatusCode::NOT_FOUND, "overlay not found").into_response();
    }
    let overlay_dir = overlays_dir.join(&slug);
    let index_path = overlay_dir.join("index.html");
    if !index_path.is_file() {
        return (StatusCode::NOT_FOUND, "overlay not found").into_response();
    }

    let requested = if rel_path.is_empty() || rel_path == "/" {
        index_path
    } else {
        match rtosu_dataprovider::overlays::resolve_within(&overlay_dir, rel_path) {
            Some(resolved) => resolved,
            None => return (StatusCode::NOT_FOUND, "overlay file not found").into_response(),
        }
    };

    match rtosu_dataprovider::overlays::read_file(&requested).await {
        Ok(bytes) => {
            let content_type = rtosu_dataprovider::overlays::content_type_for(&requested);
            let is_html = requested
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"))
                .unwrap_or(false);
            if is_html {
                let html = String::from_utf8_lossy(&bytes);
                let shim = match headers.get(header::HOST) {
                    Some(host) => rtosu_dataprovider::overlays::shim_url_for_host(
                        host.to_str().unwrap_or_default(),
                    ),
                    None => rtosu_dataprovider::overlays::shim_url(),
                };
                let body = rtosu_dataprovider::overlays::inject_shim(&html, &shim);
                return (
                    [
                        (header::CONTENT_TYPE, content_type),
                        (header::CACHE_CONTROL, "no-cache"),
                        (header::VARY, "Host"),
                    ],
                    Body::from(body),
                )
                    .into_response();
            }
            (
                [
                    (header::CONTENT_TYPE, content_type),
                    (header::CACHE_CONTROL, "no-cache"),
                ],
                Body::from(bytes),
            )
                .into_response()
        }
        Err(_) => (StatusCode::NOT_FOUND, "overlay file not found").into_response(),
    }
}

async fn handle_enhanced_overlay_shim() -> impl IntoResponse {
    let mut js = rtosu_dataprovider::overlays::overlay_shim_js();
    js.push_str(
        r#"
;(function () {
  try {
    if (!window.COUNTER_PATH) {
      var parts = window.location.pathname.split('/').filter(Boolean);
      if (parts.length >= 2 && parts[0] === 'overlays') {
        window.COUNTER_PATH = decodeURIComponent(parts[1]);
      } else if (parts.length >= 1) {
        window.COUNTER_PATH = decodeURIComponent(parts[0]);
      }
    }
  } catch (e) {}
})();
"#,
    );
    (
        [(header::CONTENT_TYPE, "application/javascript; charset=utf-8")],
        js,
    )
}

async fn handle_ws_commands(
    ws: WebSocketUpgrade,
    Query(query): Query<CommandsQuery>,
    State(state): State<ManagerWebState>,
) -> impl IntoResponse {
    let initial_slug = query
        .l
        .as_deref()
        .map(resolve_slug_from_counter_path)
        .unwrap_or_default();
    ws.on_upgrade(move |socket| serve_ws_commands(socket, state, initial_slug))
}

async fn serve_ws_commands(mut socket: WebSocket, state: ManagerWebState, mut active_slug: String) {
    let mut rx = state.settings_tx.subscribe();
    loop {
        tokio::select! {
            maybe_msg = socket.recv() => {
                let Some(Ok(msg)) = maybe_msg else { break; };
                match msg {
                    Message::Text(text) => {
                        let s = text.as_str();
                        if let Some(payload) = s.strip_prefix("getSettings:") {
                            let slug = resolve_slug_from_counter_path(payload);
                            if !slug.is_empty() {
                                active_slug = slug;
                            }
                            let settings_val = load_overlay_settings_map(&state.overlays_dir, &active_slug)
                                .unwrap_or_else(|| json!({}));
                            let reply = json!({
                                "command": "getSettings",
                                "message": settings_val,
                            });
                            if socket.send(Message::Text(reply.to_string().into())).await.is_err() {
                                break;
                            }
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            Ok((updated_slug, settings_map)) = rx.recv() => {
                if !active_slug.is_empty() && updated_slug == active_slug {
                    let reply = json!({
                        "command": "getSettings",
                        "message": settings_map,
                    });
                    if socket.send(Message::Text(reply.to_string().into())).await.is_err() {
                        break;
                    }
                }
            }
        }
    }
}

async fn handle_api_get_settings(
    AxumPath(slug): AxumPath<String>,
    State(state): State<ManagerWebState>,
) -> impl IntoResponse {
    if !is_safe_slug(&slug) {
        return Json(json!({ "success": false, "error": "Invalid overlay name" }));
    }
    let path = state.overlays_dir.join(&slug).join("settings.json");
    match std::fs::read_to_string(&path) {
        Ok(content) => match serde_json::from_str::<Value>(&content) {
            Ok(mut val) => {
                let saved = read_overlay_values_file(&state.overlays_dir, &slug);
                if let Some(items) = val.as_array_mut() {
                    for item in items {
                        let stype = item
                            .get("type")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        if stype == "header" {
                            continue;
                        }
                        if let Some(id) = item.get("uniqueID").and_then(|v| v.as_str()) {
                            if let Some(saved_val) = saved.get(id) {
                                item["value"] = coerce_setting_value(&stype, saved_val.clone());
                            }
                        }
                    }
                }
                let values_path = overlay_values_path(&state.overlays_dir, &slug);
                Json(json!({
                    "success": true,
                    "slug": slug,
                    "settings": val,
                    "valuesPath": values_path.to_string_lossy(),
                }))
            }
            Err(e) => Json(json!({ "success": false, "error": format!("Invalid settings.json: {}", e) })),
        },
        Err(_) => Json(json!({ "success": false, "error": "No settings.json found" })),
    }
}

async fn handle_api_save_settings(
    AxumPath(slug): AxumPath<String>,
    State(state): State<ManagerWebState>,
    Json(payload): Json<SaveSettingsPayload>,
) -> impl IntoResponse {
    if !is_safe_slug(&slug) {
        return Json(json!({ "success": false, "error": "Invalid overlay name" }));
    }
    let values_path = overlay_values_path(&state.overlays_dir, &slug);
    if let Some(parent) = values_path.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            return Json(json!({ "success": false, "error": format!("Failed to create settings folder: {}", e) }));
        }
    }

    // Build compact `{ uniqueID: value }` map matching tosu's `<slug>.values.json` format
    let mut values_map = read_overlay_values_file(&state.overlays_dir, &slug);
    if let Some(items) = payload.settings.as_array() {
        for item in items {
            let stype = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
            if stype == "header" {
                continue;
            }
            if let Some(id) = item.get("uniqueID").and_then(|v| v.as_str()) {
                if let Some(val) = item.get("value") {
                    values_map.insert(id.to_string(), coerce_setting_value(stype, val.clone()));
                }
            }
        }
    } else if let Some(obj) = payload.settings.as_object() {
        for (k, v) in obj {
            values_map.insert(k.clone(), v.clone());
        }
    }

    let Ok(pretty) = serde_json::to_string_pretty(&Value::Object(values_map)) else {
        return Json(json!({ "success": false, "error": "Failed to serialize settings" }));
    };
    if let Err(e) = std::fs::write(&values_path, pretty) {
        return Json(json!({ "success": false, "error": format!("Failed to write {}.values.json: {}", slug, e) }));
    }
    if let Some(map) = load_overlay_settings_map(&state.overlays_dir, &slug) {
        let _ = state.settings_tx.send((slug.clone(), map));
    }
    Json(json!({ "success": true, "valuesPath": values_path.to_string_lossy() }))
}

async fn handle_docs_page(State(state): State<ManagerWebState>) -> impl IntoResponse {
    Html(format!(
        "<!DOCTYPE html><html><head><meta charset='UTF-8'><title>API Docs</title></head><body style='background:#121212;color:#eee;font-family:sans-serif;padding:32px;line-height:1.7;'><h1>sosu! Overlays - API</h1><ul><li><code>WS ws://localhost:{0}/websocket/v2</code> — tosu! v2 live WebSocket stream</li><li><code>WS ws://localhost:{0}/websocket/v2/precise</code> — tosu! v2 precise WebSocket stream</li><li><code>WS ws://localhost:{0}/ws</code> — gosumemory v1 compatible WebSocket stream</li><li><code>GET http://localhost:{0}/json/v2</code> — tosu! v2 JSON snapshot</li><li><code>GET http://localhost:{0}/json</code> — gosumemory v1 JSON snapshot</li><li><code>GET http://localhost:{0}/overlays/&lt;name&gt;/</code> — Installed overlay browser source</li><li><code>GET http://localhost:{0}/files/beatmap/&lt;path&gt;</code> — Current beatmap files (background, audio, etc.)</li></ul></body></html>",
        state.port
    ))
}

async fn handle_manager_page(State(state): State<ManagerWebState>) -> impl IntoResponse {
    Html(render_overlay_manager_page(state.port))
}

fn render_overlay_manager_page(_port: u16) -> String {
    r##"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="UTF-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>sosu! Overlays</title>
<style>
:root{{--bg:#0f0f12;--card:#18181d;--card-hover:#202028;--border:#2a2a35;--text:#f3f3f7;--muted:#9a9aa8;--accent:#1db954;--accent-hover:#1ed760;--danger:#e5484d;--blue:#4ea1ff}}
*{{box-sizing:border-box}}
body{{margin:0;background:var(--bg);color:var(--text);font-family:system-ui,-apple-system,Segoe UI,Roboto,sans-serif;line-height:1.5}}
.wrap{{max-width:1100px;margin:0 auto;padding:32px 20px 64px}}
header{{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:16px;margin-bottom:24px;border-bottom:1px solid var(--border);padding-bottom:18px}}
.title-row{{display:flex;align-items:center;gap:10px;flex-wrap:wrap}}
h1{{margin:0;font-size:24px;letter-spacing:-0.02em}}
.sub{{color:var(--muted);font-size:14px;margin:4px 0 0}}
.nav{{display:flex;gap:10px;flex-wrap:wrap}}
.nav a{{color:var(--blue);text-decoration:none;font-size:13px;padding:6px 12px;border:1px solid var(--border);border-radius:8px;background:var(--card)}}
.nav a:hover{{background:var(--card-hover)}}
.status-pill{{display:inline-flex;align-items:center;gap:6px;font-size:11px;font-weight:600;padding:3px 10px;border-radius:999px;background:#262632;color:var(--muted)}}
.status-pill.attached{{background:rgba(29,185,84,.18);color:var(--accent)}}
.status-dot{{width:7px;height:7px;border-radius:50%;background:currentColor}}
.endpoints{{display:flex;flex-wrap:wrap;gap:10px 18px;font-size:12px;color:var(--muted);background:var(--card);border:1px solid var(--border);border-radius:10px;padding:10px 14px;margin-bottom:8px}}
.endpoints code{{font-family:ui-monospace,Consolas,monospace;color:#cfd0dc;background:#111116;padding:2px 6px;border-radius:5px;border:1px solid var(--border)}}
.section-head{{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:12px;margin:28px 0 14px}}
.section-head h2{{margin:0;font-size:18px}}
.section-controls{{display:flex;align-items:center;gap:10px;flex-wrap:wrap}}
.search-input{{background:var(--card);border:1px solid var(--border);color:var(--text);font-size:13px;padding:7px 12px;border-radius:8px;width:230px;outline:none}}
.search-input:focus{{border-color:var(--accent)}}
.grid{{display:grid;grid-template-columns:repeat(auto-fill,minmax(300px,1fr));gap:16px}}
.card{{background:var(--card);border:1px solid var(--border);border-radius:12px;padding:18px;display:flex;flex-direction:column;gap:12px;transition:border-color .15s}}
.card:hover{{border-color:#3d3d4d}}
.card-top{{display:flex;align-items:flex-start;justify-content:space-between;gap:10px}}
.card-title{{font-size:17px;font-weight:700;margin:0;word-break:break-word}}
.badge{{font-size:11px;font-weight:600;padding:3px 8px;border-radius:999px;background:#262632;color:var(--muted);white-space:nowrap}}
.badge.installed{{background:rgba(29,185,84,.18);color:var(--accent)}}
.meta{{font-size:13px;color:var(--muted);display:flex;align-items:center;flex-wrap:nowrap;gap:12px;white-space:nowrap;overflow:hidden}}
.meta span{{overflow:hidden;text-overflow:ellipsis}}
.url-box{{font-family:ui-monospace,Consolas,monospace;font-size:12px;background:#111116;border:1px solid var(--border);padding:8px 10px;border-radius:8px;color:#cfd0dc;word-break:break-all}}
.actions{{display:flex;flex-wrap:wrap;gap:8px;margin-top:auto}}
.actions-stack{{display:flex;flex-direction:column;gap:8px;margin-top:auto}}
.actions-row{{display:flex;gap:8px;width:100%}}
.actions-row > *{{flex:1;justify-content:center}}
.actions-row-3{{display:grid;grid-template-columns:repeat(3,1fr);gap:8px;width:100%}}
.actions-row-3 > *{{justify-content:center}}
.settings-list{{display:flex;flex-direction:column;gap:14px;width:100%}}
.setting-header{{font-size:13px;font-weight:700;text-transform:uppercase;letter-spacing:.05em;color:var(--accent);border-bottom:1px solid var(--border);padding-bottom:6px;margin-top:6px}}
.setting-row{{display:flex;align-items:center;justify-content:space-between;gap:16px;padding:12px 14px;background:var(--card);border:1px solid var(--border);border-radius:10px}}
.setting-row.col{{flex-direction:column;align-items:stretch}}
.setting-info{{flex:1;min-width:0}}
.setting-title{{font-size:14px;font-weight:600;color:var(--text)}}
.setting-desc{{font-size:12px;color:var(--muted);margin-top:3px;white-space:pre-line}}
.setting-control{{display:flex;align-items:center;gap:8px;flex-shrink:0}}
.setting-input,.setting-select,.setting-textarea{{background:#111116;border:1px solid var(--border);color:var(--text);font-size:13px;padding:7px 10px;border-radius:8px;outline:none;font-family:inherit}}
.setting-input:focus,.setting-select:focus,.setting-textarea:focus{{border-color:var(--accent)}}
.setting-select{{min-width:170px}}
.setting-textarea{{width:100%;min-height:76px;resize:vertical}}
.setting-color{{width:38px;height:34px;padding:2px;border-radius:8px;border:1px solid var(--border);background:#111116;cursor:pointer}}
.setting-color-hex{{width:92px;font-family:ui-monospace,Consolas,monospace;text-transform:uppercase}}
.setting-check{{width:18px;height:18px;accent-color:var(--accent);cursor:pointer}}
.settings-body{{padding:18px;background:#0b0b0e;display:flex;flex-direction:column;align-items:stretch;min-height:200px;max-height:68vh;overflow-y:auto}}
button,.btn{{appearance:none;border:1px solid var(--border);background:#23232e;color:var(--text);font-size:13px;font-weight:600;padding:8px 12px;border-radius:8px;cursor:pointer;text-decoration:none;display:inline-flex;align-items:center;gap:6px;transition:background .15s,opacity .15s}}
button:hover,.btn:hover{{background:#2d2d3a}}
button:disabled{{opacity:.55;cursor:not-allowed}}
.btn-primary{{background:var(--accent);border-color:var(--accent);color:#08160d}}
.btn-primary:hover{{background:var(--accent-hover)}}
.btn-danger{{color:#ff8b8f;border-color:rgba(229,72,77,.35);background:rgba(229,72,77,.1)}}
.btn-danger:hover{{background:rgba(229,72,77,.2)}}
.empty{{color:var(--muted);padding:24px;text-align:center;border:1px dashed var(--border);border-radius:12px;grid-column:1/-1}}
.thumb-wrap{{position:relative;width:100%;aspect-ratio:16/9;background:#111116;border:1px solid var(--border);border-radius:9px;overflow:hidden;display:flex;align-items:center;justify-content:center;cursor:pointer}}
.thumb-wrap img{{width:100%;height:100%;object-fit:contain;display:block;transition:transform .2s}}
.thumb-wrap:hover img{{transform:scale(1.02)}}
.thumb-empty{{font-size:12px;color:var(--muted);cursor:default}}
.gif-tag{{position:absolute;top:8px;right:8px;font-size:10px;font-weight:700;padding:2px 7px;border-radius:999px;background:rgba(15,15,18,.82);border:1px solid var(--border);color:#f3f3f7;pointer-events:none;z-index:2}}
.live-tag{{position:absolute;top:8px;right:8px;font-size:10px;font-weight:700;padding:2px 8px;border-radius:999px;background:rgba(15,15,18,.85);border:1px solid rgba(29,185,84,.45);color:var(--accent);display:inline-flex;align-items:center;gap:5px;pointer-events:none;z-index:2}}
.live-tag::before{{content:'';width:6px;height:6px;border-radius:50%;background:var(--accent)}}
.live-frame{{position:absolute;left:50%;top:50%;border:0;pointer-events:none;transform-origin:center center;background:transparent}}
.modal-live-wrap{{position:relative;width:100%;aspect-ratio:16/9;max-height:64vh;background:#111116;border:1px solid var(--border);border-radius:8px;overflow:hidden}}
.modal-backdrop{{position:fixed;inset:0;background:rgba(0,0,0,.78);backdrop-filter:blur(6px);display:none;align-items:center;justify-content:center;padding:20px;z-index:120}}
.modal-backdrop.open{{display:flex}}
.modal{{background:var(--card);border:1px solid var(--border);border-radius:14px;max-width:920px;width:100%;max-height:90vh;display:flex;flex-direction:column;overflow:hidden;box-shadow:0 20px 60px rgba(0,0,0,.6)}}
.modal-head{{display:flex;align-items:center;justify-content:space-between;gap:12px;padding:14px 18px;border-bottom:1px solid var(--border)}}
.modal-head h3{{margin:0;font-size:16px}}
.modal-body{{padding:16px;background:#0b0b0e;display:flex;align-items:center;justify-content:center;min-height:280px;max-height:68vh;overflow:auto}}
.modal-body img{{max-width:100%;max-height:64vh;border-radius:8px;object-fit:contain}}
.modal-foot{{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:10px;padding:12px 18px;border-top:1px solid var(--border)}}
.modal-thumbs{{display:flex;gap:8px;flex-wrap:wrap}}
.modal-thumbs button{{padding:5px 10px;font-size:12px}}
.modal-thumbs button.active{{border-color:var(--accent);color:var(--accent)}}
.toast{{position:fixed;right:20px;bottom:20px;background:#22222c;border:1px solid var(--border);color:var(--text);padding:12px 16px;border-radius:10px;font-size:14px;box-shadow:0 8px 30px rgba(0,0,0,.45);opacity:0;transform:translateY(10px);transition:all .2s;pointer-events:none;z-index:130}}
.toast.show{{opacity:1;transform:translateY(0)}}
</style>
</head>
<body>
<div class="wrap">
  <header>
    <div>
      <div class="title-row">
        <h1>sosu! Overlays</h1>
        <span id="osuBadge" class="status-pill"><span class="status-dot"></span>Waiting for osu!</span>
      </div>
      <p class="sub">Browse, install, and manage tosu!-compatible overlays</p>
    </div>
    <nav class="nav">
      <a href="/docs">API Docs</a>
      <a href="/json/v2" target="_blank" rel="noreferrer">JSON v2</a>
      <a href="/json" target="_blank" rel="noreferrer">JSON v1</a>
      <a href="https://github.com/tosuapp/counters" target="_blank" rel="noreferrer">GitHub Repo</a>
    </nav>
  </header>

  <div class="section-head">
    <h2 id="installedTitle">Installed Overlays</h2>
    <button onclick="openFolder(null)">Open Overlays Folder</button>
  </div>
  <div id="installedGrid" class="grid"><div class="empty">Loading installed overlays...</div></div>

  <div class="section-head">
    <h2 id="remoteTitle">Available on GitHub (tosuapp/counters)</h2>
    <button onclick="loadRemote()">Refresh GitHub List</button>
  </div>
  <div id="remoteGrid" class="grid"><div class="empty">Loading overlays from GitHub...</div></div>
</div>
<div id="previewModal" class="modal-backdrop" onclick="if(event.target===this)closePreview()">
  <div class="modal">
    <div class="modal-head">
      <h3 id="modalTitle">Overlay Preview</h3>
      <button onclick="closePreview()">Close</button>
    </div>
    <div class="modal-body" id="modalBody">
      <img id="modalImg" src="" alt="Overlay preview">
    </div>
    <div class="modal-foot">
      <div id="modalThumbs" class="modal-thumbs"></div>
      <div id="modalActions" class="actions"></div>
    </div>
  </div>
</div>
<div id="settingsModal" class="modal-backdrop" onclick="if(event.target===this)closeSettings()">
  <div class="modal" style="max-width:680px">
    <div class="modal-head">
      <h3 id="settingsModalTitle">Overlay Settings</h3>
      <button onclick="closeSettings()">Close</button>
    </div>
    <div id="settingsModalBody" class="settings-body"></div>
    <div class="modal-foot">
      <span id="settingsHint" style="font-size:12px;color:var(--muted)">Changes apply live to running overlays</span>
      <div class="actions" style="margin-top:0">
        <button onclick="closeSettings()">Cancel</button>
        <button id="saveSettingsBtn" class="btn-primary" onclick="saveSettings()">Save Settings</button>
      </div>
    </div>
  </div>
</div>
<div id="toast" class="toast"></div>
<script>
let installedList = [];
let remoteList = [];

function showToast(msg) {{
  const el = document.getElementById('toast');
  el.textContent = msg;
  el.classList.add('show');
  clearTimeout(window.__toastTimer);
  window.__toastTimer = setTimeout(() => el.classList.remove('show'), 2800);
}}

function esc(s) {{
  return String(s ?? '').replace(/[&<>"']/g, c => ({{'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}}[c]));
}}

function copyUrl(url) {{
  navigator.clipboard.writeText(url).then(() => showToast('Copied URL to clipboard!'));
}}

function updateStatus(attached) {{
  const b = document.getElementById('osuBadge');
  if (attached) {{
    b.classList.add('attached');
    b.innerHTML = '<span class="status-dot"></span>osu! Attached';
  }} else {{
    b.classList.remove('attached');
    b.innerHTML = '<span class="status-dot"></span>Waiting for osu!';
  }}
}}

let lastInstalledSig = null;

function parseRes(resStr, fbW, fbH) {{
  const m = String(resStr || '').match(/(\d+)\s*[xX×]\s*(\d+)/);
  if (m) {{
    const w = parseInt(m[1], 10), h = parseInt(m[2], 10);
    if (w > 0 && h > 0) return [w, h];
  }}
  return [fbW, fbH];
}}

function scaleLiveFrames() {{
  document.querySelectorAll('.live-thumb, .modal-live-wrap').forEach(wrap => {{
    const iframe = wrap.querySelector('.live-frame');
    if (!iframe) return;
    const w = Number(iframe.dataset.w) || 800;
    const h = Number(iframe.dataset.h) || 450;
    const cw = wrap.clientWidth;
    const ch = wrap.clientHeight;
    if (!cw || !ch) return;
    const pad = wrap.classList.contains('modal-live-wrap') ? 24 : 8;
    const scale = Math.min((cw - pad) / w, (ch - pad) / h);
    iframe.style.width = w + 'px';
    iframe.style.height = h + 'px';
    iframe.style.transform = `translate(-50%, -50%) scale(${{scale}})`;
  }});
}}
window.addEventListener('resize', scaleLiveFrames);

function renderInstalled() {{
  const grid = document.getElementById('installedGrid');
  document.getElementById('installedTitle').textContent = `Installed Overlays (${{installedList.length}})`;
  if (!installedList.length) {{
    grid.innerHTML = '<div class="empty">No overlays installed yet. Install one from GitHub below or drop any tosu! overlay folder into your overlays folder.</div>';
    return;
  }}
  grid.innerHTML = installedList.map(ov => {{
    const [w, h] = parseRes(ov.resolution, 800, 450);
    const metaParts = [
      ov.author ? `<span>By: ${{esc(ov.author)}}</span>` : '',
      ov.resolution ? `<span>Size: ${{esc(ov.resolution)}}</span>` : ''
    ].filter(Boolean).join('');
    return `
    <div class="card">
      <div class="thumb-wrap live-thumb" onclick="openLivePreview('${{esc(ov.url)}}', '${{esc(ov.name)}}', '${{esc(ov.resolution || '')}}')">
        <iframe class="live-frame" src="${{esc(ov.url)}}" data-w="${{w}}" data-h="${{h}}" loading="lazy" tabindex="-1"></iframe>
        <span class="live-tag">LIVE</span>
      </div>
      <div class="card-top">
        <h3 class="card-title">${{esc(ov.name)}}</h3>
        <span class="badge installed">v${{esc((ov.version || '1.0.0').replace(/^[vV]/, ''))}}</span>
      </div>
      ${{metaParts ? `<div class="meta">${{metaParts}}</div>` : ''}}
      <div class="actions-stack">
        <div class="actions-row">
          <button class="btn-primary" onclick="copyUrl('${{esc(ov.url)}}')">Copy URL</button>
          ${{ov.hasSettings ? `<button onclick="openSettings('${{esc(ov.slug)}}', '${{esc(ov.name)}}')">Settings</button>` : ''}}
        </div>
        <div class="actions-row-3">
          <a class="btn" href="${{esc(ov.url)}}" target="_blank" rel="noreferrer">Preview</a>
          <button onclick="openFolder('${{esc(ov.slug)}}')">Folder</button>
          <button class="btn-danger" onclick="deleteOverlay('${{esc(ov.slug)}}')">Delete</button>
        </div>
      </div>
    </div>`;
  }}).join('');
  requestAnimationFrame(scaleLiveFrames);
}}

function renderRemote() {{
  const grid = document.getElementById('remoteGrid');
  const installedSet = new Set(installedList.map(o => o.slug));
  const available = remoteList.filter(ov => !installedSet.has(ov.slug));
  document.getElementById('remoteTitle').textContent = `Available on GitHub (tosuapp/counters) · ${{available.length}}`;
  if (!available.length) {{
    grid.innerHTML = '<div class="empty">All available overlays are already installed.</div>';
    return;
  }}
  grid.innerHTML = available.map(ov => {{
    const hasPreview = Boolean(ov.previewImage || ov.previewGif);
    const thumbSrc = ov.previewImage || ov.previewGif || '';
    const gifAttr = ov.previewGif ? `data-gif="${{esc(ov.previewGif)}}" data-static="${{esc(thumbSrc)}}"` : '';
    const thumbHtml = hasPreview
      ? `<div class="thumb-wrap" onclick="openPreview('${{esc(ov.slug)}}')" onmouseenter="swapGif(this, true)" onmouseleave="swapGif(this, false)">
           <img src="${{esc(thumbSrc)}}" ${{gifAttr}} alt="${{esc(ov.displayName || ov.name)}}" loading="lazy">
           ${{ov.previewGif ? '<span class="gif-tag">GIF</span>' : ''}}
         </div>`
      : `<div class="thumb-wrap thumb-empty">No preview available</div>`;
    const metaParts = [
      ov.author ? `<span>By: ${{esc(ov.author)}}</span>` : '',
      ov.resolution ? `<span>Size: ${{esc(ov.resolution)}}</span>` : ''
    ].filter(Boolean).join('');
    return `
      <div class="card">
        ${{thumbHtml}}
        <div class="card-top">
          <h3 class="card-title">${{esc(ov.displayName || ov.name)}}</h3>
          <span class="badge">v${{esc((ov.version || '1.0.0').replace(/^[vV]/, ''))}}</span>
        </div>
        ${{metaParts ? `<div class="meta">${{metaParts}}</div>` : ''}}
        <div class="actions">
          <button class="btn-primary" onclick="installOverlay('${{esc(ov.slug)}}', this)">Install</button>
          ${{hasPreview ? `<button onclick="openPreview('${{esc(ov.slug)}}')">Preview</button>` : ''}}
          <a class="btn" href="${{esc(ov.htmlUrl)}}" target="_blank" rel="noreferrer">Source</a>
        </div>
      </div>`;
  }}).join('');
}}

async function loadInstalled(force = false) {{
  try {{
    const res = await fetch('/api/sosu-overlays/installed', {{ cache: 'no-store' }});
    const data = await res.json();
    if (data.success) {{
      const next = data.overlays || [];
      updateStatus(data.osuAttached);
      const sig = JSON.stringify(next.map(o => [o.slug, o.version, o.hasSettings, o.resolution]));
      if (force || sig !== lastInstalledSig) {{
        lastInstalledSig = sig;
        installedList = next;
        renderInstalled();
        if (remoteList.length) renderRemote();
      }}
    }}
  }} catch (e) {{}}
}}

async function loadRemote() {{
  const grid = document.getElementById('remoteGrid');
  grid.innerHTML = '<div class="empty">Loading overlays from GitHub...</div>';
  try {{
    const res = await fetch('/api/sosu-overlays/remote');
    const data = await res.json();
    if (!data.success) throw new Error(data.error || 'Failed to fetch');
    remoteList = data.overlays || [];
    renderRemote();
  }} catch (err) {{
    grid.innerHTML = `<div class="empty">Failed to load GitHub overlays: ${{esc(err.message)}}</div>`;
  }}
}}

async function installOverlay(slug, btn) {{
  const oldText = btn.textContent;
  btn.disabled = true;
  btn.textContent = 'Installing...';
  try {{
    const res = await fetch('/api/sosu-overlays/install', {{
      method: 'POST',
      headers: {{ 'Content-Type': 'application/json' }},
      body: JSON.stringify({{ slug }})
    }});
    const data = await res.json();
    if (!data.success) throw new Error(data.error || 'Download failed');
    showToast(`Installed overlay "${{slug}}" (${{data.files}} files)`);
    closePreview();
    await loadInstalled(true);
  }} catch (err) {{
    showToast(`Error: ${{err.message}}`);
    btn.disabled = false;
    btn.textContent = oldText;
  }}
}}

async function deleteOverlay(slug) {{
  if (!confirm(`Delete overlay "${{slug}}"?`)) return;
  try {{
    const res = await fetch('/api/sosu-overlays/delete', {{
      method: 'POST',
      headers: {{ 'Content-Type': 'application/json' }},
      body: JSON.stringify({{ slug }})
    }});
    const data = await res.json();
    if (!data.success) throw new Error(data.error || 'Delete failed');
    showToast(`Deleted "${{slug}}"`);
    await loadInstalled(true);
  }} catch (err) {{
    showToast(`Error: ${{err.message}}`);
  }}
}}

function swapGif(wrap, hover) {{
  const img = wrap.querySelector('img');
  if (!img || !img.dataset.gif) return;
  img.src = hover ? img.dataset.gif : img.dataset.static;
}}

function openLivePreview(url, name, resolution) {{
  const [w, h] = parseRes(resolution, 800, 450);
  document.getElementById('modalTitle').textContent = `Live Preview · ${{name}}`;
  document.getElementById('modalBody').innerHTML = `
    <div class="modal-live-wrap">
      <iframe class="live-frame" src="${{esc(url)}}" data-w="${{w}}" data-h="${{h}}" tabindex="-1"></iframe>
      <span class="live-tag">LIVE</span>
    </div>`;
  document.getElementById('modalThumbs').innerHTML = '';
  document.getElementById('modalActions').innerHTML = `
    <button class="btn-primary" onclick="copyUrl('${{esc(url)}}')">Copy URL</button>
    <a class="btn" href="${{esc(url)}}" target="_blank" rel="noreferrer">Open in New Tab</a>`;
  document.getElementById('previewModal').classList.add('open');
  requestAnimationFrame(scaleLiveFrames);
}}

function openPreview(slug) {{
  const ov = remoteList.find(o => o.slug === slug);
  if (!ov) return;
  const list = (ov.previews && ov.previews.length) ? ov.previews : [ov.previewGif || ov.previewImage].filter(Boolean);
  if (!list.length) return;
  document.getElementById('modalTitle').textContent = ov.displayName || ov.name;
  document.getElementById('modalBody').innerHTML = `<img id="modalImg" src="${{esc(list[0])}}" alt="Overlay preview">`;
  const thumbsEl = document.getElementById('modalThumbs');
  thumbsEl.innerHTML = list.length > 1
    ? list.map((u, i) => `<button class="${{i === 0 ? 'active' : ''}}" onclick="selectModalMedia('${{esc(u)}}', this)">${{u.toLowerCase().endsWith('.gif') ? 'GIF' : 'Image ' + (i + 1)}}</button>`).join('')
    : '';
  const isInstalled = installedList.some(o => o.slug === slug) || ov.installed;
  document.getElementById('modalActions').innerHTML = `
    <button class="${{isInstalled ? '' : 'btn-primary'}}" onclick="installOverlay('${{esc(ov.slug)}}', this)">${{isInstalled ? 'Reinstall' : 'Install'}}</button>
    <a class="btn" href="${{esc(ov.htmlUrl)}}" target="_blank" rel="noreferrer">Source</a>`;
  document.getElementById('previewModal').classList.add('open');
}}

function selectModalMedia(url, btn) {{
  const img = document.getElementById('modalImg');
  if (img) img.src = url;
  document.querySelectorAll('#modalThumbs button').forEach(b => b.classList.remove('active'));
  btn.classList.add('active');
}}

function closePreview() {{
  document.getElementById('previewModal').classList.remove('open');
  document.getElementById('modalBody').innerHTML = '';
}}

document.addEventListener('keydown', e => {{ if (e.key === 'Escape') {{ closePreview(); closeSettings(); }} }});

let activeSettingsSlug = null;
let activeSettingsData = [];

async function openSettings(slug, name) {{
  activeSettingsSlug = slug;
  activeSettingsData = [];
  document.getElementById('settingsModalTitle').textContent = `Settings · ${{name || slug}}`;
  const body = document.getElementById('settingsModalBody');
  body.innerHTML = '<div class="empty">Loading settings...</div>';
  document.getElementById('settingsModal').classList.add('open');
  try {{
    const res = await fetch(`/api/sosu-overlays/settings/${{encodeURIComponent(slug)}}`);
    const data = await res.json();
    if (!data.success || !Array.isArray(data.settings)) {{
      throw new Error(data.error || 'No settings available');
    }}
    activeSettingsData = data.settings;
    renderSettingsForm();
  }} catch (err) {{
    body.innerHTML = `<div class="empty">Failed to load settings: ${{esc(err.message)}}</div>`;
  }}
}}

function renderSettingsForm() {{
  const body = document.getElementById('settingsModalBody');
  if (!activeSettingsData.length) {{
    body.innerHTML = '<div class="empty">This overlay has no configurable settings.</div>';
    return;
  }}
  body.innerHTML = '<div class="settings-list">' + activeSettingsData.map((item, idx) => {{
    const type = String(item.type || 'text').toLowerCase();
    const title = esc(item.title || item.uniqueID || `Setting ${{idx + 1}}`);
    const desc = item.description ? `<div class="setting-desc">${{esc(item.description)}}</div>` : '';
    if (type === 'header') {{
      return `<div class="setting-header">${{title}}${{desc}}</div>`;
    }}
    if (type === 'checkbox') {{
      const checked = Boolean(item.value) ? 'checked' : '';
      return `
        <div class="setting-row">
          <div class="setting-info"><div class="setting-title">${{title}}</div>${{desc}}</div>
          <div class="setting-control">
            <input class="setting-check" type="checkbox" ${{checked}} onchange="updateSettingValue(${{idx}}, this.checked)">
          </div>
        </div>`;
    }}
    if (type === 'options') {{
      const opts = Array.isArray(item.options)
        ? item.options
        : String(item.options || '').split(',').map(s => s.trim()).filter(Boolean);
      const optionsHtml = opts.map(o => `<option value="${{esc(o)}}" ${{String(item.value) === String(o) ? 'selected' : ''}}>${{esc(o)}}</option>`).join('');
      return `
        <div class="setting-row">
          <div class="setting-info"><div class="setting-title">${{title}}</div>${{desc}}</div>
          <div class="setting-control">
            <select class="setting-select" onchange="updateSettingValue(${{idx}}, this.value)">${{optionsHtml}}</select>
          </div>
        </div>`;
    }}
    if (type === 'color') {{
      const val = String(item.value || '#ffffff');
      const pickerVal = /^#[0-9a-fA-F]{{6}}$/.test(val) ? val : '#ffffff';
      return `
        <div class="setting-row">
          <div class="setting-info"><div class="setting-title">${{title}}</div>${{desc}}</div>
          <div class="setting-control">
            <input class="setting-color" type="color" value="${{esc(pickerVal)}}" oninput="syncColor(${{idx}}, this.value, this.nextElementSibling)">
            <input class="setting-input setting-color-hex" type="text" value="${{esc(val)}}" oninput="syncColorHex(${{idx}}, this.value, this.previousElementSibling)">
          </div>
        </div>`;
    }}
    if (type === 'number') {{
      return `
        <div class="setting-row">
          <div class="setting-info"><div class="setting-title">${{title}}</div>${{desc}}</div>
          <div class="setting-control">
            <input class="setting-input" style="width:120px" type="number" value="${{esc(item.value ?? 0)}}" oninput="updateSettingValue(${{idx}}, this.value === '' ? 0 : Number(this.value))">
          </div>
        </div>`;
    }}
    if (type === 'textarea') {{
      return `
        <div class="setting-row col">
          <div class="setting-info"><div class="setting-title">${{title}}</div>${{desc}}</div>
          <textarea class="setting-textarea" oninput="updateSettingValue(${{idx}}, this.value)">${{esc(item.value ?? '')}}</textarea>
        </div>`;
    }}
    return `
      <div class="setting-row">
        <div class="setting-info"><div class="setting-title">${{title}}</div>${{desc}}</div>
        <div class="setting-control">
          <input class="setting-input" type="${{type === 'password' ? 'password' : 'text'}}" value="${{esc(item.value ?? '')}}" oninput="updateSettingValue(${{idx}}, this.value)">
        </div>
      </div>`;
  }}).join('') + '</div>';
}}

function updateSettingValue(idx, val) {{
  if (activeSettingsData[idx]) activeSettingsData[idx].value = val;
}}

function syncColor(idx, hex, textEl) {{
  updateSettingValue(idx, hex);
  if (textEl) textEl.value = hex;
}}

function syncColorHex(idx, val, pickerEl) {{
  updateSettingValue(idx, val);
  if (pickerEl && /^#[0-9a-fA-F]{{6}}$/.test(val)) pickerEl.value = val;
}}

async function saveSettings() {{
  if (!activeSettingsSlug) return;
  const btn = document.getElementById('saveSettingsBtn');
  const old = btn.textContent;
  btn.disabled = true;
  btn.textContent = 'Saving...';
  try {{
    const res = await fetch(`/api/sosu-overlays/settings/${{encodeURIComponent(activeSettingsSlug)}}`, {{
      method: 'POST',
      headers: {{ 'Content-Type': 'application/json' }},
      body: JSON.stringify({{ settings: activeSettingsData }})
    }});
    const data = await res.json();
    if (!data.success) throw new Error(data.error || 'Save failed');
    showToast('Settings saved & applied!');
    closeSettings();
  }} catch (err) {{
    showToast(`Error: ${{err.message}}`);
  }} finally {{
    btn.disabled = false;
    btn.textContent = old;
  }}
}}

function closeSettings() {{
  document.getElementById('settingsModal').classList.remove('open');
  activeSettingsSlug = null;
}}

async function openFolder(slug) {{
  try {{
    await fetch('/api/sosu-overlays/open-folder', {{
      method: 'POST',
      headers: {{ 'Content-Type': 'application/json' }},
      body: JSON.stringify({{ slug }})
    }});
  }} catch (e) {{}}
}}

loadInstalled();
loadRemote();
setInterval(loadInstalled, 3000);
</script>
</body>
</html>"##.replace("{{", "{").replace("}}", "}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rtosu_dataprovider::overlays::OverlayStore;

    #[test]
    fn enriched_packet_always_includes_settings_keybinds() {
        let published = build_enriched_published_packet(
            rtosu_dataprovider::v2::TosuV2Packet::default(),
            Some(vec![json!({"acronym": "DT", "settings": {"speed_change": 1.25}})]),
            None,
            true,
        )
        .expect("enriched packet should serialize");

        let parsed: Value = serde_json::from_slice(&published.json).expect("valid json");
        assert_eq!(parsed["settings"]["keybinds"]["osu"]["k1"], "Z");
        assert_eq!(parsed["settings"]["keybinds"]["osu"]["k2"], "X");
        assert_eq!(parsed["play"]["mods"]["array"][0]["settings"]["speed_change"], 1.25);
    }

    #[tokio::test]
    async fn overlay_store_sees_newly_installed_overlay_after_mtime_bump() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("sosu-overlay-store-test-{}", nonce));
        std::fs::create_dir_all(&root).unwrap();

        let store = OverlayStore::new(root.clone());
        assert!(store.list().await.is_empty());

        let stage = root.join(".sosu-stage-test");
        std::fs::create_dir_all(&stage).unwrap();
        std::fs::write(stage.join("index.html"), b"<html></html>").unwrap();
        assert!(store.list().await.is_empty());

        std::fs::rename(&stage, root.join("NewOverlay")).unwrap();
        bump_overlays_dir_mtime(&root);

        let found = store.find("NewOverlay").await;
        assert!(found.is_some(), "OverlayStore must discover newly installed overlay immediately");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn list_installed_overlays_skips_dot_prefixed_staging_dirs() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("sosu-overlay-list-test-{}", nonce));
        std::fs::create_dir_all(root.join(".sosu-stage-12345")).unwrap();
        std::fs::write(root.join(".sosu-stage-12345").join("index.html"), b"<html></html>").unwrap();
        std::fs::create_dir_all(root.join("Real Overlay")).unwrap();
        std::fs::write(root.join("Real Overlay").join("index.html"), b"<html></html>").unwrap();

        let listed = list_installed_overlays(&root, 24050);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["slug"], "Real Overlay");
        assert!(!is_safe_slug(".sosu-stage-12345"));
        assert!(is_safe_slug("Real Overlay"));

        let _ = std::fs::remove_dir_all(&root);
    }
}

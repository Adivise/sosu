use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tokio::sync::Mutex as AsyncMutex;

pub const HOST_API_VERSION: u32 = 1;
const MANIFEST_FETCH_TIMEOUT: Duration = Duration::from_secs(5);

pub fn current_os_name() -> &'static str {
    match std::env::consts::OS {
        "windows" => "windows",
        "macos" => "macos",
        "linux" => "linux",
        other => other,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModuleKind {
    Window,
    Widget,
    Overlay,
    Service,
    AssetPack,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleServiceConfig {
    /// Optional sidecar executable relative to module dir.
    /// If omitted, sosu! Core hosts the module directly as an HTTP/WS server
    /// using the declarative routes, streams, json, media, channels, and seed fields.
    #[serde(default)]
    pub entry: Option<String>,
    pub args: Option<Vec<String>>,
    pub default_port: Option<u16>,
    pub browse_path: Option<String>,
    pub docs_path: Option<String>,
    #[serde(default)]
    pub routes: HashMap<String, String>,
    #[serde(default)]
    pub streams: HashMap<String, String>,
    #[serde(default)]
    pub json: HashMap<String, String>,
    #[serde(default)]
    pub media: HashMap<String, String>,
    #[serde(default)]
    pub channels: Vec<String>,
    #[serde(default)]
    pub seed: HashMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleWindowConfig {
    pub title: Option<String>,
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub min_width: Option<f64>,
    pub min_height: Option<f64>,
    pub resizable: Option<bool>,
    pub decorations: Option<bool>,
    pub always_on_top: Option<bool>,
    pub skip_taskbar: Option<bool>,
    pub hide_main: Option<bool>,
    pub block_main_ui: Option<bool>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleAction {
    pub id: String,
    pub surface: String,
    pub label: String,
    pub icon: Option<String>,
    pub command: Option<String>,
    pub url: Option<String>,
    pub requires_folder: Option<bool>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleRelease {
    pub tag: String,
    pub name: String,
    pub published_at: Option<String>,
    pub prerelease: bool,
    pub zip_url: Option<String>,
    pub manifest_url: Option<String>,
}

/// Minimal entry in the host's official catalog. All module metadata, APIs, OS support,
/// window sizing, and UI actions are declared by the module itself in its `manifest.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficialModuleEntry {
    pub id: String,
    pub repo: String,
    pub zip_asset_name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleStatus {
    pub id: String,
    pub official: bool,
    pub name: String,
    pub description: String,
    pub repo: String,
    pub kind: ModuleKind,
    pub entry: String,
    pub api_version: u32,
    pub supported_os: Vec<String>,
    pub current_os: String,
    pub os_supported: bool,
    pub apis: Vec<String>,
    pub intents: Vec<String>,
    pub window: Option<ModuleWindowConfig>,
    pub service: Option<ModuleServiceConfig>,
    pub actions: Vec<ModuleAction>,
    pub installed: bool,
    pub version: Option<String>,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub path: String,
    pub size_bytes: u64,
}

struct ModuleRuntimeState {
    last_update_check: RwLock<Option<Instant>>,
    latest_remote_manifest: RwLock<Option<Value>>,
    cached_releases: RwLock<Option<Vec<ModuleRelease>>>,
    update_lock: AsyncMutex<()>,
}

impl ModuleRuntimeState {
    fn new() -> Self {
        Self {
            last_update_check: RwLock::new(None),
            latest_remote_manifest: RwLock::new(None),
            cached_releases: RwLock::new(None),
            update_lock: AsyncMutex::new(()),
        }
    }

    fn mark_checked(&self) {
        if let Ok(mut g) = self.last_update_check.write() {
            *g = Some(Instant::now());
        }
    }

    fn reset_check(&self) {
        if let Ok(mut g) = self.last_update_check.write() {
            *g = None;
        }
    }

    fn set_remote_manifest(&self, manifest: Option<Value>) {
        if let Ok(mut g) = self.latest_remote_manifest.write() {
            *g = manifest;
        }
    }

    fn remote_manifest(&self) -> Option<Value> {
        self.latest_remote_manifest.read().ok().and_then(|g| g.clone())
    }

    fn cached_releases(&self) -> Option<Vec<ModuleRelease>> {
        self.cached_releases.read().ok().and_then(|g| g.clone())
    }

    fn set_cached_releases(&self, releases: Option<Vec<ModuleRelease>>) {
        if let Ok(mut g) = self.cached_releases.write() {
            *g = releases;
        }
    }
}

pub fn official_modules() -> Vec<OfficialModuleEntry> {
    vec![
        OfficialModuleEntry {
            id: "sosu-preview".to_string(),
            repo: "Adivise/sosu-preview".to_string(),
            zip_asset_name: "sosu-preview.zip".to_string(),
        },
        OfficialModuleEntry {
            id: "sosu-miniplayer".to_string(),
            repo: "Adivise/sosu-miniplayer".to_string(),
            zip_asset_name: "sosu-miniplayer.zip".to_string(),
        },
        OfficialModuleEntry {
            id: "sosu-widgets".to_string(),
            repo: "Adivise/sosu-widgets".to_string(),
            zip_asset_name: "sosu-widgets.zip".to_string(),
        },
        OfficialModuleEntry {
            id: "sosu-overlays".to_string(),
            repo: "Adivise/sosu-overlays".to_string(),
            zip_asset_name: "sosu-overlays.zip".to_string(),
        },
    ]
}

pub struct ModuleManager {
    modules_dir: PathBuf,
    official: Vec<OfficialModuleEntry>,
    states: RwLock<HashMap<String, Arc<ModuleRuntimeState>>>,
}

impl ModuleManager {
    pub fn new(modules_dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&modules_dir);

        let official = official_modules();
        let mut states = HashMap::new();
        for entry in &official {
            states.insert(entry.id.clone(), Arc::new(ModuleRuntimeState::new()));
        }

        Self {
            modules_dir,
            official,
            states: RwLock::new(states),
        }
    }

    pub fn modules_dir(&self) -> &Path {
        &self.modules_dir
    }

    pub fn official_entry(&self, id: &str) -> Option<&OfficialModuleEntry> {
        self.official.iter().find(|m| m.id == id)
    }

    fn runtime_state(&self, id: &str) -> Arc<ModuleRuntimeState> {
        if let Ok(map) = self.states.read() {
            if let Some(rt) = map.get(id) {
                return rt.clone();
            }
        }
        let rt = Arc::new(ModuleRuntimeState::new());
        if let Ok(mut map) = self.states.write() {
            return map.entry(id.to_string()).or_insert_with(|| rt.clone()).clone();
        }
        rt
    }

    pub fn install_dir(&self, id: &str) -> PathBuf {
        self.modules_dir.join(id)
    }

    fn entry_file_for(&self, local_manifest: Option<&Value>, remote_manifest: Option<&Value>) -> String {
        extract_string(local_manifest, "entry")
            .or_else(|| extract_string(remote_manifest, "entry"))
            .unwrap_or_else(|| "index.html".to_string())
    }

    pub fn is_installed(&self, id: &str) -> bool {
        let install_dir = self.install_dir(id);
        if !install_dir.is_dir() {
            return false;
        }
        let local_manifest = read_local_manifest(&install_dir);
        let entry = self.entry_file_for(local_manifest.as_ref(), None);
        install_dir.join(&entry).is_file()
    }

    fn resolve_repo_and_asset(&self, id: &str) -> Option<(String, String)> {
        if let Some(entry) = self.official_entry(id) {
            return Some((entry.repo.clone(), entry.zip_asset_name.clone()));
        }
        let local = read_local_manifest(&self.install_dir(id))?;
        let repo = extract_string(Some(&local), "repo")?;
        let zip_asset = extract_string(Some(&local), "zipAssetName")
            .unwrap_or_else(|| format!("{id}.zip"));
        Some((repo, zip_asset))
    }

    pub fn status(&self, id: &str) -> Result<ModuleStatus, String> {
        let official_entry = self.official_entry(id);
        let install_dir = self.install_dir(id);
        let local_manifest = read_local_manifest(&install_dir);
        let rt = self.runtime_state(id);
        let remote_manifest = rt.remote_manifest();

        if official_entry.is_none() && !install_dir.is_dir() {
            return Err(format!("Unknown module: {id}"));
        }

        let entry = self.entry_file_for(local_manifest.as_ref(), remote_manifest.as_ref());
        let installed = install_dir.join(&entry).is_file();
        let size_bytes = if installed { dir_size(&install_dir) } else { 0 };

        // All metadata comes from the module's own manifest.json (local installed first, then remote)
        let name = extract_string(local_manifest.as_ref(), "name")
            .or_else(|| extract_string(remote_manifest.as_ref(), "name"))
            .unwrap_or_else(|| id.to_string());
        let description = extract_string(local_manifest.as_ref(), "description")
            .or_else(|| extract_string(remote_manifest.as_ref(), "description"))
            .unwrap_or_default();
        let repo = official_entry
            .map(|e| e.repo.clone())
            .or_else(|| extract_string(local_manifest.as_ref(), "repo"))
            .or_else(|| extract_string(remote_manifest.as_ref(), "repo"))
            .unwrap_or_default();
        let kind = extract_kind(local_manifest.as_ref())
            .or_else(|| extract_kind(remote_manifest.as_ref()))
            .unwrap_or(ModuleKind::Window);
        let api_version = local_manifest
            .as_ref()
            .and_then(|m| m.get("apiVersion").and_then(|v| v.as_u64()))
            .or_else(|| {
                remote_manifest
                    .as_ref()
                    .and_then(|m| m.get("apiVersion").and_then(|v| v.as_u64()))
            })
            .map(|v| v as u32)
            .unwrap_or(HOST_API_VERSION);
        let supported_os = extract_string_list(local_manifest.as_ref(), "supportedOs")
            .or_else(|| extract_string_list(remote_manifest.as_ref(), "supportedOs"))
            .unwrap_or_default();
        let apis = extract_string_list(local_manifest.as_ref(), "apis")
            .or_else(|| extract_string_list(remote_manifest.as_ref(), "apis"))
            .unwrap_or_default();
        let intents = extract_string_list(local_manifest.as_ref(), "intents")
            .or_else(|| extract_string_list(remote_manifest.as_ref(), "intents"))
            .unwrap_or_else(|| infer_intents_from_apis(&apis));
        let window = extract_window_config(local_manifest.as_ref())
            .or_else(|| extract_window_config(remote_manifest.as_ref()));
        let service = extract_service(local_manifest.as_ref())
            .or_else(|| extract_service(remote_manifest.as_ref()));
        let actions = extract_actions(local_manifest.as_ref())
            .or_else(|| extract_actions(remote_manifest.as_ref()))
            .unwrap_or_default();

        let version = local_manifest
            .as_ref()
            .and_then(|m| m.get("version").and_then(|v| v.as_str()))
            .map(|s| s.to_string());
        let latest_version = remote_manifest
            .as_ref()
            .and_then(|m| m.get("version").and_then(|v| v.as_str()))
            .map(|s| s.to_string());
        let update_available = match (installed, remote_manifest.as_ref()) {
            (true, Some(remote)) => manifest_needs_update(local_manifest.as_ref(), remote),
            _ => false,
        };
        let current_os = current_os_name().to_string();
        let os_supported = supported_os.is_empty()
            || supported_os
                .iter()
                .any(|os| os.eq_ignore_ascii_case(&current_os));

        Ok(ModuleStatus {
            id: id.to_string(),
            official: official_entry.is_some(),
            name,
            description,
            repo,
            kind,
            entry,
            api_version,
            supported_os,
            current_os,
            os_supported,
            apis,
            intents,
            window,
            service,
            actions,
            installed,
            version,
            latest_version,
            update_available,
            path: install_dir.to_string_lossy().to_string(),
            size_bytes,
        })
    }

    /// Lists all official modules plus any community/custom modules discovered under `<data>/modules/*`.
    pub fn list_statuses(&self) -> Vec<ModuleStatus> {
        let mut ids: Vec<String> = self.official.iter().map(|e| e.id.clone()).collect();

        if let Ok(entries) = std::fs::read_dir(&self.modules_dir) {
            let mut discovered: Vec<String> = Vec::new();
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let Some(name) = entry.file_name().to_str().map(|s| s.to_string()) else {
                    continue;
                };
                if name.starts_with('.') || ids.contains(&name) {
                    continue;
                }
                if path.join("manifest.json").is_file() || path.join("index.html").is_file() {
                    discovered.push(name);
                }
            }
            discovered.sort();
            ids.extend(discovered);
        }

        ids.into_iter()
            .filter_map(|id| self.status(&id).ok())
            .collect()
    }

    /// Checks remote manifest(s) without downloading or overwriting installed modules.
    /// Resets the cached release list so the next fetch pulls fresh versions from GitHub.
    pub async fn check_updates_only(&self, target_id: Option<&str>) -> Vec<ModuleStatus> {
        let all_ids: Vec<String> = self.list_statuses().into_iter().map(|m| m.id).collect();
        for id in all_ids {
            if let Some(tid) = target_id {
                if id != tid {
                    continue;
                }
            }
            let rt = self.runtime_state(&id);
            rt.set_cached_releases(None);
            if let Some((repo, _)) = self.resolve_repo_and_asset(&id) {
                let manifest_url = format!(
                    "https://github.com/{repo}/releases/latest/download/manifest.json"
                );
                if let Some(m) = fetch_remote_manifest(&manifest_url, MANIFEST_FETCH_TIMEOUT).await {
                    rt.mark_checked();
                    rt.set_remote_manifest(Some(m));
                }
            }
        }
        self.list_statuses()
    }

    /// Lists GitHub Releases for a module (cached in memory until `force_refresh` is true).
    pub async fn list_releases(
        &self,
        id: &str,
        force_refresh: bool,
    ) -> Result<Vec<ModuleRelease>, String> {
        let (repo, zip_asset_name) = self
            .resolve_repo_and_asset(id)
            .ok_or_else(|| format!("Module {id} has no GitHub repository configured"))?;
        let rt = self.runtime_state(id);
        if !force_refresh {
            if let Some(cached) = rt.cached_releases() {
                return Ok(cached);
            }
        }
        let api_url = format!("https://api.github.com/repos/{repo}/releases?per_page=20");
        let client = reqwest::Client::builder()
            .user_agent("sosu-app")
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| format!("Failed to initialize HTTP client: {e}"))?;

        let resp = client
            .get(&api_url)
            .send()
            .await
            .map_err(|e| format!("Failed to fetch releases for {id}: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!(
                "GitHub API returned HTTP {} while listing releases for {id}",
                resp.status()
            ));
        }

        let raw_list: Vec<Value> = resp
            .json()
            .await
            .map_err(|e| format!("Invalid releases response: {e}"))?;

        let mut releases = Vec::new();
        for item in raw_list {
            if item.get("draft").and_then(|v| v.as_bool()).unwrap_or(false) {
                continue;
            }
            let Some(tag) = item.get("tag_name").and_then(|v| v.as_str()).map(|s| s.to_string()) else {
                continue;
            };
            let name = item
                .get("name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&tag)
                .to_string();
            let published_at = item
                .get("published_at")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let prerelease = item
                .get("prerelease")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            let mut zip_url = None;
            let mut manifest_url = None;
            if let Some(assets) = item.get("assets").and_then(|v| v.as_array()) {
                for asset in assets {
                    let asset_name = asset.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let dl = asset
                        .get("browser_download_url")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string());
                    if asset_name == zip_asset_name || (zip_url.is_none() && asset_name.ends_with(".zip")) {
                        zip_url = dl;
                    } else if asset_name == "manifest.json" {
                        manifest_url = dl;
                    }
                }
            }
            if zip_url.is_some() {
                releases.push(ModuleRelease {
                    tag,
                    name,
                    published_at,
                    prerelease,
                    zip_url,
                    manifest_url,
                });
            }
        }

        rt.set_cached_releases(Some(releases.clone()));
        Ok(releases)
    }

    pub async fn install_version(
        &self,
        app: &AppHandle,
        id: &str,
        version: Option<&str>,
    ) -> Result<ModuleStatus, String> {
        let (repo, zip_asset_name) = self
            .resolve_repo_and_asset(id)
            .ok_or_else(|| format!("Module {id} has no GitHub repository configured"))?;
        self.install_from_repo_internal(app, id, &repo, &zip_asset_name, version)
            .await
    }

    /// Installs ANY module (official or community) directly from a GitHub `owner/repo`.
    pub async fn install_from_repo(
        &self,
        app: &AppHandle,
        raw_repo: &str,
        version: Option<&str>,
    ) -> Result<ModuleStatus, String> {
        let repo = normalize_github_repo(raw_repo)
            .ok_or_else(|| "Invalid GitHub repository. Use format: owner/repo".to_string())?;
        let target_tag = version
            .map(str::trim)
            .filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("latest"));

        let manifest_url = match target_tag {
            Some(tag) => format!("https://github.com/{repo}/releases/download/{tag}/manifest.json"),
            None => format!("https://github.com/{repo}/releases/latest/download/manifest.json"),
        };
        let remote_manifest = fetch_remote_manifest(&manifest_url, MANIFEST_FETCH_TIMEOUT).await;
        let repo_slug = repo.split('/').nth(1).unwrap_or(&repo).to_string();
        let id = extract_string(remote_manifest.as_ref(), "id")
            .filter(|s| is_valid_module_id(s))
            .unwrap_or_else(|| repo_slug.clone());
        let zip_asset = extract_string(remote_manifest.as_ref(), "zipAssetName")
            .unwrap_or_else(|| format!("{id}.zip"));

        self.install_from_repo_internal(app, &id, &repo, &zip_asset, version)
            .await
    }

    async fn install_from_repo_internal(
        &self,
        app: &AppHandle,
        id: &str,
        repo: &str,
        zip_asset_name: &str,
        version: Option<&str>,
    ) -> Result<ModuleStatus, String> {
        let rt = self.runtime_state(id);
        let install_dir = self.install_dir(id);

        let target_tag = version
            .map(str::trim)
            .filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("latest"));

        let (mut zip_url, manifest_url) = match target_tag {
            Some(tag) => (
                format!("https://github.com/{repo}/releases/download/{tag}/{zip_asset_name}"),
                format!("https://github.com/{repo}/releases/download/{tag}/manifest.json"),
            ),
            None => (
                format!("https://github.com/{repo}/releases/latest/download/{zip_asset_name}"),
                format!("https://github.com/{repo}/releases/latest/download/manifest.json"),
            ),
        };

        let _guard = rt.update_lock.lock().await;
        let mut remote_manifest = fetch_remote_manifest(&manifest_url, MANIFEST_FETCH_TIMEOUT).await;
        if let Some(ref m) = remote_manifest {
            if !is_manifest_compatible(m) {
                return Err(format!(
                    "{id} requires a newer version of sosu! (incompatible apiVersion)"
                ));
            }
            if let Some(supported_os) = extract_string_list(Some(m), "supportedOs") {
                let current_os = current_os_name();
                if !supported_os.iter().any(|os| os.eq_ignore_ascii_case(current_os)) {
                    return Err(format!(
                        "{id} is not supported on {current_os} (supported: {})",
                        supported_os.join(", ")
                    ));
                }
            }
            if target_tag.is_none() {
                rt.set_remote_manifest(Some(m.clone()));
            }
        }

        // If asset URL isn't the default `<id>.zip`, discover the actual `.zip` asset from GitHub Releases
        if let Ok(releases) = self.list_releases_for_repo(repo, zip_asset_name).await {
            let matched = match target_tag {
                Some(tag) => releases.iter().find(|r| r.tag == tag),
                None => releases.first(),
            };
            if let Some(rel) = matched {
                if let Some(ref dl) = rel.zip_url {
                    zip_url = dl.clone();
                }
            }
        }

        // Ensure local manifest preserves repo & version for community/older releases
        let mut manifest_obj = match remote_manifest.take() {
            Some(Value::Object(map)) => map,
            _ => serde_json::Map::new(),
        };
        manifest_obj
            .entry("id".to_string())
            .or_insert_with(|| json!(id));
        manifest_obj
            .entry("repo".to_string())
            .or_insert_with(|| json!(repo));
        if let Some(tag) = target_tag {
            manifest_obj
                .entry("version".to_string())
                .or_insert_with(|| json!(tag));
        }
        let merged_manifest = Value::Object(manifest_obj);
        let display_name = extract_string(Some(&merged_manifest), "name")
            .unwrap_or_else(|| id.to_string());
        let entry_file = extract_string(Some(&merged_manifest), "entry")
            .unwrap_or_else(|| "index.html".to_string());

        download_and_install_module(
            app,
            id,
            &display_name,
            &entry_file,
            &install_dir,
            &zip_url,
            &manifest_url,
            Some(merged_manifest),
            true,
            target_tag,
        )
        .await?;
        rt.mark_checked();
        self.status(id)
    }

    async fn list_releases_for_repo(
        &self,
        repo: &str,
        zip_asset_name: &str,
    ) -> Result<Vec<ModuleRelease>, String> {
        let api_url = format!("https://api.github.com/repos/{repo}/releases?per_page=10");
        let client = reqwest::Client::builder()
            .user_agent("sosu-app")
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| e.to_string())?;
        let resp = client.get(&api_url).send().await.map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("HTTP {}", resp.status()));
        }
        let raw_list: Vec<Value> = resp.json().await.map_err(|e| e.to_string())?;
        let mut releases = Vec::new();
        for item in raw_list {
            if item.get("draft").and_then(|v| v.as_bool()).unwrap_or(false) {
                continue;
            }
            let Some(tag) = item.get("tag_name").and_then(|v| v.as_str()).map(|s| s.to_string()) else {
                continue;
            };
            let name = item
                .get("name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&tag)
                .to_string();
            let published_at = item.get("published_at").and_then(|v| v.as_str()).map(|s| s.to_string());
            let prerelease = item.get("prerelease").and_then(|v| v.as_bool()).unwrap_or(false);
            let mut zip_url = None;
            let mut manifest_url = None;
            if let Some(assets) = item.get("assets").and_then(|v| v.as_array()) {
                for asset in assets {
                    let asset_name = asset.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let dl = asset.get("browser_download_url").and_then(|v| v.as_str()).map(|s| s.to_string());
                    if asset_name == zip_asset_name || (zip_url.is_none() && asset_name.ends_with(".zip")) {
                        zip_url = dl;
                    } else if asset_name == "manifest.json" {
                        manifest_url = dl;
                    }
                }
            }
            if zip_url.is_some() {
                releases.push(ModuleRelease { tag, name, published_at, prerelease, zip_url, manifest_url });
            }
        }
        Ok(releases)
    }

    /// Returns the installed module root directory, or an error if the module is not installed.
    /// Does NOT auto-download missing modules.
    pub fn require_installed(&self, id: &str) -> Result<PathBuf, String> {
        if self.is_installed(id) {
            Ok(self.install_dir(id))
        } else {
            Err(format!(
                "Module '{id}' is not installed. Please install it from Settings → Modules."
            ))
        }
    }

    pub fn uninstall(&self, id: &str) -> Result<(), String> {
        let rt = self.runtime_state(id);
        let install_dir = self.install_dir(id);
        if install_dir.exists() {
            std::fs::remove_dir_all(&install_dir).map_err(|e| e.to_string())?;
        }
        rt.reset_check();
        Ok(())
    }
}

fn extract_string(manifest: Option<&Value>, key: &str) -> Option<String> {
    manifest?
        .get(key)?
        .as_str()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn extract_kind(manifest: Option<&Value>) -> Option<ModuleKind> {
    let val = manifest?.get("kind")?;
    serde_json::from_value(val.clone()).ok()
}

fn extract_window_config(manifest: Option<&Value>) -> Option<ModuleWindowConfig> {
    let val = manifest?.get("window")?;
    serde_json::from_value(val.clone()).ok()
}

fn is_valid_module_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn normalize_github_repo(input: &str) -> Option<String> {
    let trimmed = input
        .trim()
        .trim_start_matches("https://github.com/")
        .trim_start_matches("http://github.com/")
        .trim_start_matches("github.com/")
        .trim_end_matches('/')
        .trim_end_matches(".git");
    let parts: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() < 2 {
        return None;
    }
    let owner = parts[0];
    let repo = parts[1];
    if owner.is_empty() || repo.is_empty() {
        return None;
    }
    Some(format!("{owner}/{repo}"))
}

fn extract_string_list(manifest: Option<&Value>, key: &str) -> Option<Vec<String>> {
    let arr = manifest?.get(key)?.as_array()?;
    let items: Vec<String> = arr
        .iter()
        .filter_map(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if items.is_empty() {
        None
    } else {
        Some(items)
    }
}

fn extract_service(manifest: Option<&Value>) -> Option<ModuleServiceConfig> {
    let val = manifest?.get("service")?;
    serde_json::from_value(val.clone()).ok()
}

fn infer_intents_from_apis(apis: &[String]) -> Vec<String> {
    let mut intents = Vec::new();
    let mut push = |intent: &str| {
        if !intents.iter().any(|x| x == intent) {
            intents.push(intent.to_string());
        }
    };
    for api in apis {
        match api.as_str() {
            "playback" => {
                push("playback.read");
                push("playback.control");
            }
            "http:playback" | "ws:playback" => push("playback.read"),
            "http:playback-control" => push("playback.control"),
            "http:beatmap" | "beatmap" => push("beatmap.read"),
            "ws:osu-memory" | "http:osu-memory" | "ws:tosu-v2" | "ws:gosumemory-v1" => {
                push("osu.memory")
            }
            "http:window" | "window" => push("window.control"),
            "http:storage" | "storage" => {
                push("storage.read");
                push("storage.write");
            }
            _ => {}
        }
    }
    intents
}

fn extract_actions(manifest: Option<&Value>) -> Option<Vec<ModuleAction>> {
    let val = manifest?.get("actions")?;
    let actions: Vec<ModuleAction> = serde_json::from_value(val.clone()).ok()?;
    if actions.is_empty() {
        None
    } else {
        Some(actions)
    }
}

fn read_local_manifest(install_dir: &Path) -> Option<Value> {
    let raw = std::fs::read_to_string(install_dir.join("manifest.json")).ok()?;
    serde_json::from_str::<Value>(&raw).ok()
}

async fn fetch_remote_manifest(url: &str, timeout: Duration) -> Option<Value> {
    let client = reqwest::Client::builder()
        .user_agent("sosu-app")
        .timeout(timeout)
        .build()
        .ok()?;
    let resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<Value>().await.ok()
}

pub fn is_manifest_compatible(remote: &Value) -> bool {
    match remote.get("apiVersion").and_then(|v| v.as_u64()) {
        Some(v) => v <= HOST_API_VERSION as u64,
        None => true, // Backward-compatible with manifests that omit apiVersion
    }
}

pub fn manifest_needs_update(local: Option<&Value>, remote: &Value) -> bool {
    let Some(local) = local else {
        return true;
    };
    let remote_ver = remote.get("version").and_then(|v| v.as_str()).map(str::trim);
    let local_ver = local.get("version").and_then(|v| v.as_str()).map(str::trim);
    if let (Some(rv), Some(lv)) = (remote_ver, local_ver) {
        if !rv.is_empty() && rv != lv {
            return true;
        }
    }
    let remote_sha = remote
        .get("sha256")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_lowercase());
    let local_sha = local
        .get("sha256")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_lowercase());
    if let (Some(rs), Some(ls)) = (remote_sha, local_sha) {
        if !rs.is_empty() && rs != ls {
            return true;
        }
    }
    false
}

fn emit_module_progress(
    app: &AppHandle,
    module_id: &str,
    stage: &str,
    percent: u8,
    downloaded: u64,
    total: u64,
    message: &str,
) {
    let payload = json!({
        "moduleId": module_id,
        "stage": stage,
        "percent": percent,
        "downloaded": downloaded,
        "total": total,
        "message": message,
    });
    let _ = app.emit("sosu-module-progress", payload);
}

async fn download_and_install_module(
    app: &AppHandle,
    module_id_str: &str,
    display_name: &str,
    entry_file_str: &str,
    install_dir: &Path,
    zip_url: &str,
    manifest_url: &str,
    prefetched_manifest: Option<Value>,
    emit_events: bool,
    target_version: Option<&str>,
) -> Result<(), String> {
    let emit_progress = |stage: &str, percent: u8, downloaded: u64, total: u64, message: &str| {
        if !emit_events {
            return;
        }
        emit_module_progress(app, module_id_str, stage, percent, downloaded, total, message);
    };

    let download_msg = match target_version {
        Some(ver) => format!("Downloading {display_name} {ver}..."),
        None => format!("Downloading {display_name}..."),
    };
    let install_msg = match target_version {
        Some(ver) => format!("Installing {display_name} {ver}..."),
        None => format!("Installing {display_name}..."),
    };

    emit_progress(
        "checking",
        0,
        0,
        0,
        &format!("Preparing {display_name} release..."),
    );

    let client = reqwest::Client::builder()
        .user_agent("sosu-app")
        .build()
        .map_err(|e| format!("Failed to initialize HTTP client: {e}"))?;

    let manifest: Option<Value> = match prefetched_manifest {
        Some(m) => Some(m),
        None => match client.get(manifest_url).send().await {
            Ok(resp) if resp.status().is_success() => resp.json::<Value>().await.ok(),
            _ => None,
        },
    };
    let expected_sha = manifest
        .as_ref()
        .and_then(|m| m.get("sha256"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_ascii_lowercase());

    emit_progress("downloading", 5, 0, 0, &download_msg);

    let mut resp = client
        .get(zip_url)
        .send()
        .await
        .map_err(|e| format!("Failed to download {display_name}: {e}"))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let msg = format!("Failed to download {display_name} (HTTP {status})");
        emit_progress("error", 0, 0, 0, &msg);
        return Err(msg);
    }

    let total = resp.content_length().unwrap_or(0);
    let mut bytes: Vec<u8> = if total > 0 && total < 200 * 1024 * 1024 {
        Vec::with_capacity(total as usize)
    } else {
        Vec::new()
    };

    let mut downloaded: u64 = 0;
    let mut last_pct: u8 = 5;
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("Download interrupted: {e}"))?
    {
        bytes.extend_from_slice(&chunk);
        downloaded += chunk.len() as u64;
        if total > 0 {
            let pct = (5 + ((downloaded.saturating_mul(75)) / total).min(75)) as u8;
            if pct >= last_pct + 2 || pct == 80 {
                last_pct = pct;
                emit_progress("downloading", pct, downloaded, total, &download_msg);
            }
        }
    }

    if let Some(expected) = expected_sha {
        let mut hasher = Sha256::new();
        hasher.update(&bytes);
        let actual = format!("{:x}", hasher.finalize());
        if actual != expected {
            let msg = format!(
                "Checksum mismatch for {module_id_str} (expected {expected}, got {actual})"
            );
            emit_progress("error", 0, downloaded, total, &msg);
            return Err(msg);
        }
    }

    emit_progress("extracting", 85, downloaded, total, &install_msg);

    let install_dir_owned = install_dir.to_path_buf();
    let entry_file = entry_file_str.to_string();
    let module_id = module_id_str.to_string();
    let manifest_clone = manifest.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let parent = install_dir_owned
            .parent()
            .ok_or_else(|| "Invalid install directory".to_string())?;
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;

        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let staging_dir = parent.join(format!(".{module_id}-staging-{ts}"));
        if staging_dir.exists() {
            let _ = std::fs::remove_dir_all(&staging_dir);
        }
        std::fs::create_dir_all(&staging_dir).map_err(|e| e.to_string())?;

        let cursor = Cursor::new(bytes);
        let mut archive = zip::ZipArchive::new(cursor)
            .map_err(|e| format!("Invalid {module_id} zip archive: {e}"))?;

        for i in 0..archive.len() {
            let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
            let Some(enclosed) = file.enclosed_name().map(|p| p.to_path_buf()) else {
                continue;
            };
            let out_path = staging_dir.join(enclosed);
            if file.is_dir() {
                std::fs::create_dir_all(&out_path).map_err(|e| e.to_string())?;
            } else {
                if let Some(p) = out_path.parent() {
                    std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
                }
                let mut outfile = std::fs::File::create(&out_path).map_err(|e| e.to_string())?;
                std::io::copy(&mut file, &mut outfile).map_err(|e| e.to_string())?;
            }
        }

        if !staging_dir.join(&entry_file).is_file() {
            let _ = std::fs::remove_dir_all(&staging_dir);
            return Err(format!(
                "Downloaded {module_id} archive is missing {entry_file}"
            ));
        }

        if let Some(ref m) = manifest_clone {
            if let Ok(s) = serde_json::to_string_pretty(&m) {
                let _ = std::fs::write(staging_dir.join("manifest.json"), s);
            }
        }

        if install_dir_owned.exists() {
            std::fs::remove_dir_all(&install_dir_owned).map_err(|e| e.to_string())?;
        }
        std::fs::rename(&staging_dir, &install_dir_owned).map_err(|e| e.to_string())?;

        // Immediately move any declared `service.seed` assets from `modules/<id>` into
        // `module-data/<id>` so seed folders (e.g. `widgets/`, `overlays/`) never remain in `modules/`.
        if let Some(seed_map) = manifest_clone
            .as_ref()
            .and_then(|m| m.get("service"))
            .and_then(|s| s.get("seed"))
            .and_then(|v| serde_json::from_value::<HashMap<String, String>>(v.clone()).ok())
        {
            if !seed_map.is_empty() {
                if let Some(data_root) = parent.parent() {
                    let mod_data_dir = data_root.join("module-data").join(&module_id);
                    crate::services::hosted_server::apply_module_seeds(
                        &install_dir_owned,
                        &mod_data_dir,
                        &seed_map,
                    );
                }
            }
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())??;

    emit_progress(
        "ready",
        100,
        downloaded,
        total,
        &format!("{display_name} is ready"),
    );
    Ok(())
}

fn dir_size(path: &Path) -> u64 {
    walkdir::WalkDir::new(path)
        .into_iter()
        .flatten()
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::{is_manifest_compatible, manifest_needs_update, HOST_API_VERSION};
    use serde_json::json;

    #[test]
    fn updates_when_local_manifest_missing() {
        let remote = json!({ "version": "v1.0.1", "sha256": "abc" });
        assert!(manifest_needs_update(None, &remote));
    }

    #[test]
    fn updates_when_version_differs() {
        let local = json!({ "version": "v1.0.0", "sha256": "abc" });
        let remote = json!({ "version": "v1.0.1", "sha256": "abc" });
        assert!(manifest_needs_update(Some(&local), &remote));
    }

    #[test]
    fn updates_when_sha_differs() {
        let local = json!({ "version": "v1.0.1", "sha256": "aaa" });
        let remote = json!({ "version": "v1.0.1", "sha256": "bbb" });
        assert!(manifest_needs_update(Some(&local), &remote));
    }

    #[test]
    fn skips_when_version_and_sha_match() {
        let local = json!({ "version": "v1.0.1", "sha256": "ABC123" });
        let remote = json!({ "version": "v1.0.1", "sha256": "abc123" });
        assert!(!manifest_needs_update(Some(&local), &remote));
    }

    #[test]
    fn checks_api_version_compatibility() {
        assert!(is_manifest_compatible(&json!({ "version": "v1.0.0" })));
        assert!(is_manifest_compatible(&json!({ "apiVersion": HOST_API_VERSION })));
        assert!(!is_manifest_compatible(&json!({ "apiVersion": HOST_API_VERSION + 1 })));
    }
}

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::json;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

pub struct FolderWatcherService {
    watcher: Option<RecommendedWatcher>,
    watched_path: Option<PathBuf>,
    stop_flag: Option<Arc<AtomicBool>>,
}

impl FolderWatcherService {
    pub fn new() -> Self {
        Self {
            watcher: None,
            watched_path: None,
            stop_flag: None,
        }
    }

    pub fn watch(&mut self, app: AppHandle, folder_path: PathBuf) -> Result<(), String> {
        if self.watched_path.as_ref() == Some(&folder_path) && self.watcher.is_some() {
            return Ok(());
        }

        self.unwatch();

        if !folder_path.exists() {
            return Err("Folder does not exist".to_string());
        }

        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            if let Ok(event) = res {
                match event.kind {
                    EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(_) => {
                        let _ = tx.send(());
                    }
                    _ => {}
                }
            }
        })
        .map_err(|e| e.to_string())?;

        // Watch top-level Songs directory for new/removed beatmap folders
        watcher
            .watch(&folder_path, RecursiveMode::NonRecursive)
            .map_err(|e| e.to_string())?;

        let stop = Arc::new(AtomicBool::new(false));
        let stop_clone = stop.clone();
        let watched_str = folder_path.to_string_lossy().to_string();

        // Debounce thread: wait 2.5s of quiet after filesystem activity before notifying frontend
        std::thread::spawn(move || {
            let debounce = Duration::from_millis(2500);
            let mut pending_since: Option<Instant> = None;

            loop {
                if stop_clone.load(Ordering::SeqCst) {
                    break;
                }
                match rx.recv_timeout(Duration::from_millis(400)) {
                    Ok(()) => {
                        pending_since = Some(Instant::now());
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        if let Some(t) = pending_since {
                            if t.elapsed() >= debounce {
                                pending_since = None;
                                if let Some(w) = app.get_webview_window("main") {
                                    let _ = w.emit(
                                        "songs-folder-changed",
                                        json!({ "folderPath": watched_str }),
                                    );
                                }
                            }
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        });

        self.watcher = Some(watcher);
        self.watched_path = Some(folder_path);
        self.stop_flag = Some(stop);
        Ok(())
    }

    pub fn unwatch(&mut self) {
        if let Some(flag) = self.stop_flag.take() {
            flag.store(true, Ordering::SeqCst);
        }
        self.watcher = None;
        self.watched_path = None;
    }
}

impl Drop for FolderWatcherService {
    fn drop(&mut self) {
        self.unwatch();
    }
}

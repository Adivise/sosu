use serde_json::json;
use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

pub struct MediaControlsService {
    controls: Option<MediaControls>,
}

impl MediaControlsService {
    pub fn new() -> Self {
        Self { controls: None }
    }

    pub fn init(&mut self, app: &AppHandle) {
        if self.controls.is_some() {
            return;
        }

        #[cfg(target_os = "windows")]
        let hwnd = {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            app.get_webview_window("main").and_then(|win| {
                win.window_handle().ok().and_then(|handle| match handle.as_raw() {
                    RawWindowHandle::Win32(h) => Some(h.hwnd.get() as *mut std::ffi::c_void),
                    _ => None,
                })
            })
        };

        #[cfg(not(target_os = "windows"))]
        let hwnd: Option<*mut std::ffi::c_void> = None;

        let config = PlatformConfig {
            dbus_name: "sosu_player",
            display_name: "sosu!",
            hwnd,
        };

        let Ok(mut controls) = MediaControls::new(config) else {
            return;
        };

        let app_handle = app.clone();
        let attach_res = controls.attach(move |event: MediaControlEvent| {
            let action = match event {
                MediaControlEvent::Play => Some("play"),
                MediaControlEvent::Pause => Some("pause"),
                MediaControlEvent::Toggle => Some("toggle"),
                MediaControlEvent::Next => Some("next"),
                MediaControlEvent::Previous => Some("previous"),
                MediaControlEvent::Stop => Some("stop"),
                _ => None,
            };
            if let Some(act) = action {
                if let Some(w) = app_handle.get_webview_window("main") {
                    let _ = w.emit("media-control", json!({ "action": act }));
                }
            }
        });

        if attach_res.is_ok() {
            self.controls = Some(controls);
        }
    }

    pub fn update(
        &mut self,
        title: Option<&str>,
        artist: Option<&str>,
        album: Option<&str>,
        cover_url: Option<&str>,
        duration_secs: Option<f64>,
        position_secs: Option<f64>,
        is_playing: bool,
    ) {
        let Some(controls) = self.controls.as_mut() else {
            return;
        };

        if let Some(t) = title {
            let duration = duration_secs
                .filter(|d| d.is_finite() && *d > 0.0)
                .map(Duration::from_secs_f64);
            let _ = controls.set_metadata(MediaMetadata {
                title: Some(t),
                artist,
                album,
                cover_url,
                duration,
            });
        }

        let progress = position_secs
            .filter(|p| p.is_finite() && *p >= 0.0)
            .map(|p| MediaPosition(Duration::from_secs_f64(p)));

        let playback = if title.is_none() {
            MediaPlayback::Stopped
        } else if is_playing {
            MediaPlayback::Playing { progress }
        } else {
            MediaPlayback::Paused { progress }
        };
        let _ = controls.set_playback(playback);
    }
}

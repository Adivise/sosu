use discord_rich_presence::{activity, DiscordIpc, DiscordIpcClient};
use serde_json::{json, Value};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// Set via SOSU_DISCORD_CLIENT_ID env var at compile-time or runtime
const DEFAULT_CLIENT_ID: &str = match option_env!("SOSU_DISCORD_CLIENT_ID") {
    Some(id) => id,
    None => "1449446045892481297",
};

const RECONNECT_COOLDOWN: Duration = Duration::from_secs(15);

/// Discord IPC requires text fields to be 2..=128 characters.
fn clamp_rpc_str(input: &str, fallback: &str) -> String {
    let trimmed = input.trim();
    let base = if trimmed.is_empty() { fallback } else { trimmed };
    let mut s: String = base.chars().take(128).collect();
    while s.chars().count() < 2 {
        s.push(' ');
    }
    s
}

pub struct DiscordService {
    client: Option<DiscordIpcClient>,
    last_connect_attempt: Option<Instant>,
}

impl DiscordService {
    pub fn new() -> Self {
        Self {
            client: None,
            last_connect_attempt: None,
        }
    }

    fn client_id() -> Option<String> {
        if let Ok(id) = std::env::var("SOSU_DISCORD_CLIENT_ID") {
            if !id.trim().is_empty() {
                return Some(id);
            }
        }
        if !DEFAULT_CLIENT_ID.is_empty() {
            return Some(DEFAULT_CLIENT_ID.to_string());
        }
        None
    }

    pub fn set_rich_presence(&mut self, enabled: bool, presence_data: Option<Value>) -> Value {
        if !enabled {
            self.destroy();
            return json!({ "success": true });
        }

        if self.client.is_none() {
            if let Some(last) = self.last_connect_attempt {
                if last.elapsed() < RECONNECT_COOLDOWN {
                    return json!({ "success": false, "error": "Discord reconnect cooldown" });
                }
            }
            self.last_connect_attempt = Some(Instant::now());

            let Some(cid) = Self::client_id() else {
                return json!({ "success": false, "error": "SOSU_DISCORD_CLIENT_ID not configured" });
            };
            match DiscordIpcClient::new(&cid) {
                Ok(mut c) => {
                    if let Err(e) = c.connect() {
                        return json!({ "success": false, "error": e.to_string() });
                    }
                    self.client = Some(c);
                }
                Err(e) => return json!({ "success": false, "error": e.to_string() }),
            }
        }

        if let (Some(client), Some(data)) = (self.client.as_mut(), presence_data) {
            let title = data
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("Unknown Song");
            let artist = data
                .get("artist")
                .and_then(|v| v.as_str())
                .unwrap_or("Unknown Artist");
            let album = data
                .get("album")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty());
            let creator = data
                .get("creator")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty());
            let bpm = data
                .get("bpm")
                .and_then(|v| v.as_f64())
                .filter(|&b| b.is_finite() && b > 0.0)
                .map(|b| b.round() as u64);

            let details = clamp_rpc_str(title, "Unknown Song");
            let state = clamp_rpc_str(&format!("by {}", artist), "Unknown Artist");

            let large_text_raw = match (creator, bpm) {
                (Some(c), Some(b)) => format!("Mapped by {} • {} BPM", c, b),
                (Some(c), None) => format!("Mapped by {}", c),
                (None, Some(b)) => format!("{} • {} BPM", album.unwrap_or("sosu!"), b),
                (None, None) => album.unwrap_or("sosu! Music Player").to_string(),
            };
            let large_text = clamp_rpc_str(&large_text_raw, "sosu!");

            let duration_sec = data
                .get("duration")
                .and_then(|v| v.as_f64())
                .filter(|&d| d.is_finite() && d > 0.0);
            let current_sec = data
                .get("currentTime")
                .and_then(|v| v.as_f64())
                .filter(|&t| t.is_finite() && t >= 0.0)
                .unwrap_or(0.0);

            let duration_text = duration_sec
                .map(|dur| {
                    let m = (dur / 60.0).floor() as u64;
                    let s = (dur % 60.0).floor() as u64;
                    format!("{}:{:02}", m, s)
                })
                .unwrap_or_default();

            let paused = data.get("paused").and_then(|v| v.as_bool()).unwrap_or(false);
            let (small_key, small_text) = if !paused {
                (
                    "play",
                    if duration_text.is_empty() {
                        "Playing".to_string()
                    } else {
                        format!("Playing • {}", duration_text)
                    },
                )
            } else {
                ("pause", "Paused".to_string())
            };

            let beatmap_set_id = data
                .get("beatmapSetId")
                .and_then(|v| v.as_i64())
                .filter(|&id| id > 0);
            let beatmap_id = data
                .get("beatmapId")
                .and_then(|v| v.as_i64())
                .filter(|&id| id > 0);

            let large_image_url = beatmap_set_id
                .map(|id| format!("https://assets.ppy.sh/beatmaps/{}/covers/list@2x.jpg", id));
            let large_image_ref = large_image_url.as_deref().unwrap_or("osu_icon");

            let assets = activity::Assets::new()
                .large_image(large_image_ref)
                .large_text(&large_text)
                .small_image(small_key)
                .small_text(&small_text);

            let beatmap_url = beatmap_set_id.map(|set_id| {
                if let Some(bm_id) = beatmap_id {
                    format!("https://osu.ppy.sh/beatmapsets/{}#osu/{}", set_id, bm_id)
                } else {
                    format!("https://osu.ppy.sh/beatmapsets/{}", set_id)
                }
            });

            let mut act = activity::Activity::new()
                .activity_type(activity::ActivityType::Listening)
                .details(&details)
                .state(&state)
                .assets(assets);

            if !paused {
                if let (Some(dur), Ok(now_dur)) = (duration_sec, SystemTime::now().duration_since(UNIX_EPOCH)) {
                    let now_sec = now_dur.as_secs() as i64;
                    let clamped_cur = current_sec.min(dur);
                    let start = now_sec - clamped_cur.round() as i64;
                    let end = start + dur.round() as i64;
                    act = act.timestamps(activity::Timestamps::new().start(start).end(end));
                }
            }

            let mut buttons_vec: Vec<activity::Button> = Vec::new();
            if let Some(ref url) = beatmap_url {
                buttons_vec.push(activity::Button::new("View Beatmap", url));
            }
            buttons_vec.push(activity::Button::new("Get sosu!", "https://github.com/Adivise/sosu"));
            act = act.buttons(buttons_vec);

            if let Err(e) = client.set_activity(act) {
                self.client = None;
                self.last_connect_attempt = Some(Instant::now());
                return json!({ "success": false, "error": e.to_string() });
            }
        }

        json!({ "success": true })
    }

    pub fn destroy(&mut self) {
        self.last_connect_attempt = None;
        if let Some(mut c) = self.client.take() {
            let _ = c.clear_activity();
            let _ = c.close();
        }
    }
}

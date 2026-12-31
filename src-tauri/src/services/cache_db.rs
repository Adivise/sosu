use rusqlite::{params, Connection};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct CacheDb {
    db_path: PathBuf,
    conn: Mutex<Option<Connection>>,
}

impl CacheDb {
    pub fn new(db_path: PathBuf, legacy_json_path: &Path) -> Self {
        let db = Self {
            db_path,
            conn: Mutex::new(None),
        };
        if let Ok(mut guard) = db.conn.lock() {
            if let Ok(conn) = db.open_fresh() {
                let _ = Self::init_schema(&conn);
                let count: i64 = conn
                    .query_row("SELECT COUNT(*) FROM folders", [], |r| r.get(0))
                    .unwrap_or(0);
                *guard = Some(conn);
                drop(guard);

                // One-time migration from legacy sosu-caches.json if DB is empty
                if count == 0 && legacy_json_path.exists() {
                    if let Ok(raw) = std::fs::read_to_string(legacy_json_path) {
                        if let Ok(parsed) = serde_json::from_str::<Value>(&raw) {
                            let _ = db.save_all_caches(&parsed);
                        }
                    }
                }
            }
        }
        db
    }

    fn open_fresh(&self) -> rusqlite::Result<Connection> {
        let conn = Connection::open(&self.db_path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "cache_size", -2000)?;
        conn.pragma_update(None, "temp_store", "FILE")?;
        Ok(conn)
    }

    fn with_conn<F, R>(&self, f: F) -> Result<R, String>
    where
        F: FnOnce(&mut Connection) -> Result<R, String>,
    {
        let mut guard = self.conn.lock().map_err(|e| e.to_string())?;
        if guard.is_none() {
            let conn = self.open_fresh().map_err(|e| e.to_string())?;
            let _ = Self::init_schema(&conn);
            *guard = Some(conn);
        }
        f(guard.as_mut().unwrap())
    }

    pub fn clear_all(&self) -> Result<(), String> {
        self.with_conn(|conn| {
            conn.execute_batch(
                "DELETE FROM songs; DELETE FROM songs_fts; DELETE FROM folders;",
            )
            .map_err(|e| e.to_string())
        })
    }

    fn init_schema(conn: &Connection) -> rusqlite::Result<()> {
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS folders (
                folder_path TEXT PRIMARY KEY,
                updated_at TEXT NOT NULL,
                durations_json TEXT
            );
            CREATE TABLE IF NOT EXISTS songs (
                folder_path TEXT NOT NULL,
                song_id TEXT NOT NULL,
                sort_index INTEGER NOT NULL,
                title TEXT NOT NULL DEFAULT '',
                artist TEXT NOT NULL DEFAULT '',
                creator TEXT NOT NULL DEFAULT '',
                data_json TEXT NOT NULL,
                PRIMARY KEY (folder_path, song_id)
            );
            CREATE INDEX IF NOT EXISTS idx_songs_folder_order ON songs(folder_path, sort_index);
            CREATE VIRTUAL TABLE IF NOT EXISTS songs_fts USING fts5(
                folder_path UNINDEXED,
                song_id UNINDEXED,
                title,
                artist,
                creator
            );
            ",
        )
    }

    fn get_folder_cache_with_conn(conn: &Connection, folder_path: &str) -> Option<Value> {
        let (updated_at, durations_json): (String, Option<String>) = conn
            .query_row(
                "SELECT updated_at, durations_json FROM folders WHERE folder_path = ?1",
                params![folder_path],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()?;

        let mut stmt = conn
            .prepare(
                "SELECT data_json FROM songs WHERE folder_path = ?1 ORDER BY sort_index ASC",
            )
            .ok()?;
        let songs: Vec<Value> = stmt
            .query_map(params![folder_path], |r| r.get::<_, String>(0))
            .ok()?
            .filter_map(|res| res.ok())
            .filter_map(|raw| serde_json::from_str::<Value>(&raw).ok())
            .collect();

        if songs.is_empty() {
            return None;
        }

        let mut obj = Map::new();
        obj.insert("songs".to_string(), Value::Array(songs));
        obj.insert("date".to_string(), Value::String(updated_at));
        if let Some(dj) = durations_json {
            if let Ok(dv) = serde_json::from_str::<Value>(&dj) {
                obj.insert("durations".to_string(), dv);
            }
        }
        Some(Value::Object(obj))
    }

    pub fn get_folder_cache(&self, folder_path: &str) -> Option<Value> {
        self.with_conn(|conn| Ok(Self::get_folder_cache_with_conn(conn, folder_path)))
            .ok()
            .flatten()
    }

    pub fn get_all_caches(&self) -> Value {
        self.with_conn(|conn| {
            let Ok(mut stmt) = conn.prepare("SELECT folder_path FROM folders") else {
                return Ok(Value::Null);
            };
            let folders: Vec<String> = stmt
                .query_map([], |r| r.get(0))
                .ok()
                .map(|rows| rows.filter_map(|r| r.ok()).collect())
                .unwrap_or_default();
            drop(stmt);

            if folders.is_empty() {
                return Ok(Value::Null);
            }

            let mut root = Map::new();
            for fp in folders {
                if let Some(entry) = Self::get_folder_cache_with_conn(conn, &fp) {
                    root.insert(fp, entry);
                }
            }
            if root.is_empty() {
                Ok(Value::Null)
            } else {
                Ok(Value::Object(root))
            }
        })
        .unwrap_or(Value::Null)
    }

    pub fn save_folder_cache(
        &self,
        folder_path: &str,
        songs: &[Value],
        durations: Option<&Value>,
        date: Option<&str>,
    ) -> Result<(), String> {
        self.with_conn(|conn| {
            let tx = conn.transaction().map_err(|e| e.to_string())?;

            tx.execute("DELETE FROM songs WHERE folder_path = ?1", params![folder_path])
                .map_err(|e| e.to_string())?;
            tx.execute("DELETE FROM songs_fts WHERE folder_path = ?1", params![folder_path])
                .map_err(|e| e.to_string())?;

            if songs.is_empty() {
                tx.execute("DELETE FROM folders WHERE folder_path = ?1", params![folder_path])
                    .map_err(|e| e.to_string())?;
                tx.commit().map_err(|e| e.to_string())?;
                return Ok(());
            }

            let now = date
                .map(|s| s.to_string())
                .unwrap_or_else(|| chrono::Utc::now().to_rfc3339());
            let durations_str = durations.and_then(|d| serde_json::to_string(d).ok());

            tx.execute(
                "INSERT OR REPLACE INTO folders (folder_path, updated_at, durations_json) VALUES (?1, ?2, ?3)",
                params![folder_path, now, durations_str],
            )
            .map_err(|e| e.to_string())?;

            {
                let mut insert_song = tx
                    .prepare(
                        "INSERT OR REPLACE INTO songs (folder_path, song_id, sort_index, title, artist, creator, data_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    )
                    .map_err(|e| e.to_string())?;
                let mut insert_fts = tx
                    .prepare(
                        "INSERT INTO songs_fts (folder_path, song_id, title, artist, creator) VALUES (?1, ?2, ?3, ?4, ?5)",
                    )
                    .map_err(|e| e.to_string())?;

                for (idx, song) in songs.iter().enumerate() {
                    let song_id = song
                        .get("id")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| format!("song-{}", idx));
                    let title = song.get("title").and_then(|v| v.as_str()).unwrap_or("");
                    let artist = song.get("artist").and_then(|v| v.as_str()).unwrap_or("");
                    let creator = song.get("creator").and_then(|v| v.as_str()).unwrap_or("");
                    let raw = serde_json::to_string(song).unwrap_or_else(|_| "{}".to_string());

                    insert_song
                        .execute(params![folder_path, song_id, idx as i64, title, artist, creator, raw])
                        .map_err(|e| e.to_string())?;
                    insert_fts
                        .execute(params![folder_path, song_id, title, artist, creator])
                        .map_err(|e| e.to_string())?;
                }
            }

            tx.commit().map_err(|e| e.to_string())?;
            Ok(())
        })
    }

    pub fn save_all_caches(&self, cache: &Value) -> Result<(), String> {
        let Some(map) = cache.as_object() else {
            return Ok(());
        };
        for (folder_path, entry) in map {
            let songs = entry
                .get("songs")
                .and_then(|v| v.as_array())
                .map(|a| a.as_slice())
                .unwrap_or(&[]);
            let durations = entry.get("durations");
            let date = entry.get("date").and_then(|v| v.as_str());
            self.save_folder_cache(folder_path, songs, durations, date)?;
        }
        Ok(())
    }

    pub fn search_songs(&self, folder_path: &str, query: &str, limit: usize) -> Value {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return json!([]);
        }

        // Build safe FTS5 prefix query: "word1"* "word2"*
        let fts_query: String = trimmed
            .split_whitespace()
            .map(|tok| format!("\"{}\"*", tok.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" ");

        self.with_conn(|conn| {
            let Ok(mut stmt) = conn.prepare(
                "SELECT s.data_json
                 FROM songs_fts f
                 JOIN songs s ON s.folder_path = f.folder_path AND s.song_id = f.song_id
                 WHERE f.folder_path = ?1 AND songs_fts MATCH ?2
                 ORDER BY bm25(songs_fts)
                 LIMIT ?3",
            ) else {
                return Ok(json!([]));
            };

            let results: Vec<Value> = stmt
                .query_map(params![folder_path, fts_query, limit as i64], |r| r.get::<_, String>(0))
                .ok()
                .map(|rows| {
                    rows.filter_map(|r| r.ok())
                        .filter_map(|raw| serde_json::from_str::<Value>(&raw).ok())
                        .collect()
                })
                .unwrap_or_default();

            Ok(Value::Array(results))
        })
        .unwrap_or_else(|_| json!([]))
    }

    pub fn get_all_artists(&self, folder_path: &str) -> Vec<String> {
        if folder_path.trim().is_empty() {
            return Vec::new();
        }
        self.with_conn(|conn| {
            let Ok(mut stmt) = conn.prepare(
                "SELECT DISTINCT artist FROM songs WHERE folder_path = ?1 AND TRIM(artist) != '' ORDER BY artist COLLATE NOCASE ASC",
            ) else {
                return Ok(Vec::new());
            };
            let artists: Vec<String> = stmt
                .query_map(params![folder_path], |r| r.get::<_, String>(0))
                .ok()
                .map(|rows| rows.filter_map(|r| r.ok()).collect())
                .unwrap_or_default();
            Ok(artists)
        })
        .unwrap_or_default()
    }

    pub fn get_filter_stats(
        &self,
        folder_path: &str,
        min_duration: f64,
        hidden_artists: &[String],
        name_filter: &str,
        name_filter_mode: &str,
        dedupe_titles: bool,
    ) -> Value {
        if folder_path.trim().is_empty() {
            return json!({
                "total": 0,
                "hidden": 0,
                "hiddenBy": { "duration": 0, "artist": 0, "title": 0 },
                "visible": 0,
                "duplicate": 0
            });
        }

        let hidden_set: std::collections::HashSet<String> = hidden_artists
            .iter()
            .map(|a| a.trim().to_ascii_lowercase())
            .filter(|a| !a.is_empty())
            .collect();

        let title_rules: Vec<(String, String)> = if name_filter.trim().is_empty() {
            Vec::new()
        } else {
            name_filter
                .split(',')
                .filter_map(|raw| {
                    let item = raw.trim();
                    if item.is_empty() {
                        return None;
                    }
                    let (mode, term) = if let Some(idx) = item.find("::") {
                        (item[..idx].to_ascii_lowercase(), item[idx + 2..].trim().to_ascii_lowercase())
                    } else {
                        (name_filter_mode.to_ascii_lowercase(), item.to_ascii_lowercase())
                    };
                    if term.is_empty() { None } else { Some((mode, term)) }
                })
                .collect()
        };

        self.with_conn(|conn| {
            let durations_map: std::collections::HashMap<String, f64> = conn
                .query_row(
                    "SELECT durations_json FROM folders WHERE folder_path = ?1",
                    params![folder_path],
                    |r| r.get::<_, Option<String>>(0),
                )
                .ok()
                .flatten()
                .and_then(|s| serde_json::from_str::<std::collections::HashMap<String, f64>>(&s).ok())
                .unwrap_or_default();

            let Ok(mut stmt) = conn.prepare(
                "SELECT song_id, title, artist, data_json FROM songs WHERE folder_path = ?1",
            ) else {
                return Ok(json!({
                    "total": 0, "hidden": 0,
                    "hiddenBy": { "duration": 0, "artist": 0, "title": 0 },
                    "visible": 0, "duplicate": 0
                }));
            };

            let mut total: usize = 0;
            let mut hidden_count: usize = 0;
            let mut hidden_by_duration: usize = 0;
            let mut hidden_by_artist: usize = 0;
            let mut hidden_by_title: usize = 0;
            let mut duplicate_count: usize = 0;
            let mut seen_titles: std::collections::HashSet<String> = std::collections::HashSet::new();

            let rows = stmt.query_map(params![folder_path], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            });

            if let Ok(rows) = rows {
                for row in rows.flatten() {
                    total += 1;
                    let (song_id, title, artist, data_json) = row;

                    let dur = durations_map.get(&song_id).copied().or_else(|| {
                        serde_json::from_str::<Value>(&data_json)
                            .ok()
                            .and_then(|v| v.get("duration").and_then(|d| d.as_f64()))
                    });
                    if let Some(d) = dur {
                        if d > 0.0 && d < min_duration {
                            hidden_count += 1;
                            hidden_by_duration += 1;
                            continue;
                        }
                    }

                    if !hidden_set.is_empty() && !artist.is_empty() {
                        if hidden_set.contains(&artist.trim().to_ascii_lowercase()) {
                            hidden_count += 1;
                            hidden_by_artist += 1;
                            continue;
                        }
                    }

                    if !title_rules.is_empty() {
                        let title_lower = title.to_ascii_lowercase();
                        let hit = title_rules.iter().any(|(mode, term)| match mode.as_str() {
                            "startswith" => title_lower.starts_with(term.as_str()),
                            "endswith" => title_lower.ends_with(term.as_str()),
                            _ => title_lower.contains(term.as_str()),
                        });
                        if hit {
                            hidden_count += 1;
                            hidden_by_title += 1;
                            continue;
                        }
                    }

                    let norm = title.trim().to_ascii_lowercase();
                    if !norm.is_empty() && !seen_titles.insert(norm) {
                        duplicate_count += 1;
                    }
                }
            }

            let visible_before_dedupe = total.saturating_sub(hidden_count);
            let visible_after_dedupe = if dedupe_titles {
                visible_before_dedupe.saturating_sub(duplicate_count)
            } else {
                visible_before_dedupe
            };
            let hidden_total = total.saturating_sub(visible_after_dedupe);

            Ok(json!({
                "total": total,
                "hidden": hidden_total,
                "hiddenBy": {
                    "duration": hidden_by_duration,
                    "artist": hidden_by_artist,
                    "title": hidden_by_title
                },
                "visible": visible_after_dedupe,
                "duplicate": if dedupe_titles { duplicate_count } else { 0 }
            }))
        })
        .unwrap_or_else(|_| {
            json!({
                "total": 0, "hidden": 0,
                "hiddenBy": { "duration": 0, "artist": 0, "title": 0 },
                "visible": 0, "duplicate": 0
            })
        })
    }
}

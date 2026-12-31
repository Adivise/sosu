//! Native Rust osu! `collection.db` & `osu!.db` binary importer.
//!
//! Reads osu!stable's `collection.db` (and sibling `osu!.db` to resolve beatmap MD5 hashes
//! to folder names / beatmap IDs / beatmapset IDs) and converts each non-empty osu! collection
//! into a sosu playlist JSON file.

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn read_u8(&mut self) -> Option<u8> {
        let b = *self.buf.get(self.pos)?;
        self.pos += 1;
        Some(b)
    }

    fn read_u32(&mut self) -> Option<u32> {
        let bytes = self.buf.get(self.pos..self.pos + 4)?;
        self.pos += 4;
        Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn read_i32(&mut self) -> Option<i32> {
        self.read_u32().map(|v| v as i32)
    }

    fn skip(&mut self, n: usize) -> Option<()> {
        if self.pos.checked_add(n)? > self.buf.len() {
            return None;
        }
        self.pos += n;
        Some(())
    }

    fn read_uleb128(&mut self) -> Option<usize> {
        let mut result: usize = 0;
        let mut shift: u32 = 0;
        loop {
            let byte = self.read_u8()?;
            result |= ((byte & 0x7F) as usize) << shift;
            if (byte & 0x80) == 0 {
                break;
            }
            shift += 7;
            if shift >= 35 {
                return None;
            }
        }
        Some(result)
    }

    fn read_osu_string(&mut self) -> Option<String> {
        let tag = self.read_u8()?;
        if tag == 0x00 {
            return Some(String::new());
        }
        if tag != 0x0b {
            return None;
        }
        let len = self.read_uleb128()?;
        let bytes = self.buf.get(self.pos..self.pos + len)?;
        self.pos += len;
        Some(String::from_utf8_lossy(bytes).into_owned())
    }
}

#[derive(Debug, Clone)]
pub struct OsuCollection {
    pub name: String,
    pub hashes: Vec<String>,
}

#[derive(Debug, Clone)]
struct OsuDbEntry {
    folder_name: String,
    beatmap_id: i32,
    beatmap_set_id: i32,
    title: String,
    artist: String,
}

pub fn parse_collection_db(path: &Path) -> Result<Vec<OsuCollection>, String> {
    let raw = std::fs::read(path).map_err(|e| format!("Failed to read collection.db: {}", e))?;
    let mut cur = Cursor::new(&raw);

    let _version = cur.read_i32().ok_or("Invalid collection.db header")?;
    let count = cur.read_i32().ok_or("Invalid collection count")?;
    if count < 0 || count > 100_000 {
        return Err("Corrupt collection count".to_string());
    }

    let mut collections = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let name = cur
            .read_osu_string()
            .ok_or("Unexpected EOF reading collection name")?;
        let bm_count = cur
            .read_i32()
            .ok_or("Unexpected EOF reading beatmap count")?;
        if bm_count < 0 || bm_count > 1_000_000 {
            return Err("Corrupt beatmap count in collection".to_string());
        }
        let mut hashes = Vec::with_capacity(bm_count as usize);
        for _ in 0..bm_count {
            let h = cur
                .read_osu_string()
                .ok_or("Unexpected EOF reading beatmap hash")?;
            if !h.is_empty() {
                hashes.push(h.to_ascii_lowercase());
            }
        }
        collections.push(OsuCollection { name, hashes });
    }
    Ok(collections)
}

fn parse_osu_db_md5_map(path: &Path) -> HashMap<String, OsuDbEntry> {
    let mut map = HashMap::new();
    let Ok(raw) = std::fs::read(path) else {
        return map;
    };
    let mut cur = Cursor::new(&raw);

    let Some(version) = cur.read_i32() else { return map; };
    if cur.skip(4 + 1 + 8).is_none() { return map; }
    if cur.read_osu_string().is_none() { return map; }
    let Some(num_beatmaps) = cur.read_i32() else { return map; };
    if num_beatmaps <= 0 || num_beatmaps > 2_000_000 {
        return map;
    }

    for _ in 0..num_beatmaps {
        let entry_size = if version < 20191106 {
            cur.read_i32()
        } else {
            None
        };
        let start_pos = cur.pos;

        let Some(artist) = cur.read_osu_string() else { break; };
        let Some(_artist_unicode) = cur.read_osu_string() else { break; };
        let Some(title) = cur.read_osu_string() else { break; };
        let Some(_title_unicode) = cur.read_osu_string() else { break; };
        let Some(_creator) = cur.read_osu_string() else { break; };
        let Some(_difficulty) = cur.read_osu_string() else { break; };
        let Some(_audio_file) = cur.read_osu_string() else { break; };
        let Some(md5) = cur.read_osu_string() else { break; };
        let Some(_osu_file) = cur.read_osu_string() else { break; };

        if cur.skip(1 + 2 + 2 + 2 + 8).is_none() { break; }
        let stat_bytes = if version < 20140609 { 4 } else { 16 };
        if cur.skip(stat_bytes).is_none() { break; }
        if cur.skip(8).is_none() { break; }

        if version >= 20140609 {
            let pair_val_size = if version >= 20250107 { 4 } else { 8 };
            for _ in 0..4 {
                let Some(pair_count) = cur.read_i32() else { return map; };
                if pair_count < 0 || pair_count > 10_000 { return map; }
                if cur.skip(pair_count as usize * (1 + 4 + 1 + pair_val_size)).is_none() {
                    return map;
                }
            }
        }

        if cur.skip(12).is_none() { break; }
        let Some(tp_count) = cur.read_i32() else { break; };
        if tp_count < 0 || tp_count > 500_000 { break; }
        if cur.skip(tp_count as usize * 17).is_none() { break; }

        let Some(beatmap_id) = cur.read_i32() else { break; };
        let Some(beatmap_set_id) = cur.read_i32() else { break; };
        if cur.skip(4 + 4 + 2 + 4 + 1).is_none() { break; }

        let Some(_source) = cur.read_osu_string() else { break; };
        let Some(_tags) = cur.read_osu_string() else { break; };
        if cur.skip(2).is_none() { break; }
        let Some(_font) = cur.read_osu_string() else { break; };
        if cur.skip(1 + 8 + 1).is_none() { break; }
        let Some(folder_name) = cur.read_osu_string() else { break; };
        if cur.skip(8 + 5).is_none() { break; }
        if version < 20140609 && cur.skip(2).is_none() { break; }
        if cur.skip(5).is_none() { break; }

        if let Some(sz) = entry_size {
            if sz > 0 {
                let expected = start_pos + sz as usize;
                if expected <= cur.buf.len() {
                    cur.pos = expected;
                }
            }
        }

        if !md5.is_empty() {
            map.insert(
                md5.to_ascii_lowercase(),
                OsuDbEntry {
                    folder_name,
                    beatmap_id,
                    beatmap_set_id,
                    title,
                    artist,
                },
            );
        }
    }

    map
}

pub fn import_collections_to_playlists(
    collection_db_path: &Path,
    cached_songs: &[Value],
    playlists_dir: &Path,
) -> Result<Value, String> {
    let collections = parse_collection_db(collection_db_path)?;
    if collections.is_empty() {
        return Ok(json!({
            "success": true,
            "importedCount": 0,
            "totalCollections": 0,
            "playlists": []
        }));
    }

    let osu_db_path = collection_db_path.parent().map(|p| p.join("osu!.db"));
    let md5_map = osu_db_path
        .as_deref()
        .filter(|p| p.exists())
        .map(parse_osu_db_md5_map)
        .unwrap_or_default();

    let mut by_folder: HashMap<String, &Value> = HashMap::new();
    let mut by_set_id: HashMap<i64, &Value> = HashMap::new();
    let mut by_beatmap_id: HashMap<i64, &Value> = HashMap::new();
    let mut by_title_artist: HashMap<(String, String), &Value> = HashMap::new();

    for song in cached_songs {
        if let Some(fnm) = song.get("folderName").and_then(|v| v.as_str()) {
            by_folder.insert(fnm.to_ascii_lowercase(), song);
        }
        if let Some(sid) = song.get("beatmapSetId").and_then(|v| v.as_i64()) {
            if sid > 0 {
                by_set_id.entry(sid).or_insert(song);
            }
        }
        if let Some(bid) = song.get("beatmapId").and_then(|v| v.as_i64()) {
            if bid > 0 {
                by_beatmap_id.entry(bid).or_insert(song);
            }
        }
        let t = song.get("title").and_then(|v| v.as_str()).unwrap_or("").trim().to_ascii_lowercase();
        let a = song.get("artist").and_then(|v| v.as_str()).unwrap_or("").trim().to_ascii_lowercase();
        if !t.is_empty() {
            by_title_artist.entry((t, a)).or_insert(song);
        }
    }

    let _ = std::fs::create_dir_all(playlists_dir);
    let now_ts = chrono::Utc::now().timestamp_millis();
    let mut imported_playlists = Vec::new();

    for (idx, col) in collections.iter().enumerate() {
        let mut seen_ids = HashSet::new();
        let mut matched_songs = Vec::new();

        for hash in &col.hashes {
            if let Some(entry) = md5_map.get(hash) {
                let song_opt = by_folder
                    .get(&entry.folder_name.to_ascii_lowercase())
                    .copied()
                    .or_else(|| {
                        if entry.beatmap_id > 0 {
                            by_beatmap_id.get(&(entry.beatmap_id as i64)).copied()
                        } else {
                            None
                        }
                    })
                    .or_else(|| {
                        if entry.beatmap_set_id > 0 {
                            by_set_id.get(&(entry.beatmap_set_id as i64)).copied()
                        } else {
                            None
                        }
                    })
                    .or_else(|| {
                        by_title_artist
                            .get(&(
                                entry.title.trim().to_ascii_lowercase(),
                                entry.artist.trim().to_ascii_lowercase(),
                            ))
                            .copied()
                    });

                if let Some(song) = song_opt {
                    let sid = song
                        .get("id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    if !sid.is_empty() && seen_ids.insert(sid) {
                        matched_songs.push(song.clone());
                    }
                }
            }
        }

        if matched_songs.is_empty() {
            continue;
        }

        let safe_slug: String = col
            .name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .take(32)
            .collect();
        let pl_id = format!(
            "osu-col-{}-{}-{}",
            if safe_slug.is_empty() { "collection" } else { &safe_slug },
            now_ts,
            idx
        );
        let playlist_obj = json!({
            "id": pl_id,
            "name": col.name,
            "songs": matched_songs,
            "createdAt": chrono::Utc::now().to_rfc3339(),
            "source": "osu-collection",
        });

        let file_path = playlists_dir.join(format!("{}.json", pl_id));
        if let Ok(serialized) = serde_json::to_string_pretty(&playlist_obj) {
            let _ = std::fs::write(&file_path, serialized);
        }
        imported_playlists.push(playlist_obj);
    }

    Ok(json!({
        "success": true,
        "importedCount": imported_playlists.len(),
        "totalCollections": collections.len(),
        "usedOsuDb": !md5_map.is_empty(),
        "playlists": imported_playlists
    }))
}

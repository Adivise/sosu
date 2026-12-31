use lofty::config::{ParseOptions, ParsingMode};
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::picture::MimeType;
use lofty::probe::Probe;
use lofty::tag::Accessor;
use rayon::prelude::*;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::UNIX_EPOCH;
use tauri::{AppHandle, Emitter};

use crate::services::osu_parser::{find_audio_filename, parse_osu_file_from_path};

fn compute_star_rating(osu_path: &Path) -> Option<f64> {
    let map = rosu_pp::Beatmap::from_path(osu_path).ok()?;
    let attrs = rosu_pp::Difficulty::new().calculate(&map);
    let stars = attrs.stars();
    if stars.is_finite() && stars > 0.0 {
        Some((stars * 100.0).round() / 100.0)
    } else {
        None
    }
}

pub fn is_lazer_storage(folder_path: &Path) -> Option<PathBuf> {
    let files_sub = folder_path.join("files");
    if folder_path.join("client.realm").exists() && files_sub.is_dir() {
        return Some(files_sub);
    }
    if folder_path.file_name().and_then(|n| n.to_str()) == Some("files")
        && folder_path.join("0").is_dir()
        && folder_path.join("a").is_dir()
    {
        return Some(folder_path.to_path_buf());
    }
    None
}

fn read_stable_cfg_songs_dir(osu_root: &Path) -> Option<PathBuf> {
    if let Ok(rd) = std::fs::read_dir(osu_root) {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("osu!.") && name.ends_with(".cfg") {
                if let Ok(content) = std::fs::read_to_string(entry.path()) {
                    for line in content.lines() {
                        let trimmed = line.trim();
                        if let Some(rest) = trimmed.strip_prefix("BeatmapDirectory") {
                            if let Some(val) = rest.trim_start().strip_prefix('=') {
                                let raw = val.trim();
                                if !raw.is_empty() {
                                    let p = PathBuf::from(raw);
                                    let resolved = if p.is_absolute() { p } else { osu_root.join(p) };
                                    if resolved.is_dir() {
                                        return Some(resolved);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    let default_songs = osu_root.join("Songs");
    if default_songs.is_dir() {
        return Some(default_songs);
    }
    None
}

pub fn detect_stable_songs_folder() -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        if let Ok(out) = std::process::Command::new("reg")
            .args(["query", "HKCR\\osu\\shell\\open\\command", "/ve"])
            .creation_flags(0x08000000)
            .output()
        {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                if let Some(idx) = text.find("osu!.exe") {
                    let prefix = &text[..idx + "osu!.exe".len()];
                    let start = prefix.rfind('"').map(|i| i + 1).unwrap_or(0);
                    let exe_path = PathBuf::from(prefix[start..].trim());
                    if let Some(parent) = exe_path.parent() {
                        if parent.is_dir() {
                            roots.push(parent.to_path_buf());
                        }
                    }
                }
            }
        }
    }

    if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
        roots.push(PathBuf::from(local_app).join("osu!"));
    }
    if let Ok(user_profile) = std::env::var("USERPROFILE") {
        roots.push(PathBuf::from(&user_profile).join("AppData").join("Local").join("osu!"));
    }
    for drive in ["C:", "D:", "E:", "F:", "G:"] {
        roots.push(PathBuf::from(format!("{}\\osu!", drive)));
        roots.push(PathBuf::from(format!("{}\\Games\\osu!", drive)));
    }

    for root in roots {
        if root.is_dir() {
            if let Some(found) = read_stable_cfg_songs_dir(&root) {
                return Some(found);
            }
        }
    }

    None
}

pub fn detect_lazer_storage_folder() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    #[cfg(target_os = "windows")]
    if let Ok(appdata) = std::env::var("APPDATA") {
        let default_dir = PathBuf::from(appdata).join("osu");
        let storage_ini = default_dir.join("storage.ini");
        if let Ok(content) = std::fs::read_to_string(&storage_ini) {
            for line in content.lines() {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix("FullPath") {
                    if let Some(val) = rest.trim_start().strip_prefix('=') {
                        let custom = PathBuf::from(val.trim());
                        if custom.is_dir() {
                            candidates.push(custom);
                        }
                    }
                }
            }
        }
        candidates.push(default_dir);
    }

    #[cfg(target_os = "macos")]
    if let Ok(home) = std::env::var("HOME") {
        candidates.push(PathBuf::from(home).join("Library/Application Support/osu"));
    }

    #[cfg(target_os = "linux")]
    if let Ok(home) = std::env::var("HOME") {
        candidates.push(PathBuf::from(home).join(".local/share/osu"));
    }

    for dir in candidates {
        if is_lazer_storage(&dir).is_some() {
            return Some(dir);
        }
    }

    None
}

pub fn detect_osu_folders() -> Value {
    let stable = detect_stable_songs_folder().map(|p| p.to_string_lossy().to_string());
    let lazer = detect_lazer_storage_folder().map(|p| p.to_string_lossy().to_string());
    let primary = stable.clone().or_else(|| lazer.clone());
    json!({
        "stable": stable,
        "lazer": lazer,
        "primary": primary,
    })
}

fn is_audio_magic(header: &[u8]) -> bool {
    if header.len() < 4 {
        return false;
    }
    header.starts_with(b"ID3")
        || header.starts_with(b"OggS")
        || header.starts_with(b"RIFF")
        || header.starts_with(b"fLaC")
        || (header[0] == 0xFF && (header[1] & 0xE0) == 0xE0)
}

fn normalize_title_key(s: &str) -> String {
    let mut trimmed = s.trim();
    if let Some(rest) = trimmed
        .strip_prefix(|c: char| c.is_ascii_digit())
        .map(|r| r.trim_start_matches(|c: char| c.is_ascii_digit()))
    {
        if let Some(after) = rest.strip_prefix('.').or_else(|| rest.strip_prefix('-')) {
            trimmed = after.trim();
        }
    }
    let base = trimmed
        .split('(')
        .next()
        .unwrap_or(trimmed)
        .split('[')
        .next()
        .unwrap_or(trimmed);
    base.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn scan_lazer_folder(
    app: &AppHandle,
    files_root: &Path,
    _scan_all_maps: bool,
    emit_progress: bool,
    pct_start: f64,
    pct_end: f64,
    skip_set_ids: Option<&HashSet<i64>>,
) -> Value {
    // Fast, 100%-complete path: read osu!lazer's client.realm directly (~40ms, all songs + local covers)
    if let Some(lazer_dir) = files_root.parent() {
        if lazer_dir.join("client.realm").is_file() {
            match crate::services::realm_reader::scan_lazer_realm(lazer_dir, files_root) {
                Ok(mut realm_songs) if !realm_songs.is_empty() => {
                    if let Some(skip_ids) = skip_set_ids {
                        realm_songs.retain(|s| {
                            let sid = s.get("beatmapSetId").and_then(|v| v.as_i64()).unwrap_or(0);
                            !(sid > 0 && skip_ids.contains(&sid))
                        });
                    }
                    let count = realm_songs.len();
                    if emit_progress {
                        let _ = app.emit(
                            "scan-progress",
                            json!({ "current": count, "total": count, "stage": "osu!lazer", "unit": "songs", "percent": pct_end.round() as u64 }),
                        );
                    }
                    return json!({
                        "success": true,
                        "songs": realm_songs,
                        "stats": {
                            "total": count,
                            "cached": 0,
                            "new": count,
                            "deleted": 0,
                            "source": "osu-lazer-realm",
                        }
                    });
                }
                Ok(_) => {}
                Err(e) => {
                    eprintln!("[scanner] client.realm reader fallback: {}", e);
                }
            }
        }
    }
    use std::io::Read;
    use walkdir::WalkDir;

    let all_files: Vec<(PathBuf, u64)> = WalkDir::new(files_root)
        .min_depth(2)
        .max_depth(3)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| {
            let len = e.metadata().ok()?.len();
            if len < 200 {
                return None;
            }
            Some((e.into_path(), len))
        })
        .collect();

    enum LazerEntry {
        Osu(PathBuf),
        Audio {
            path: PathBuf,
            title: Option<String>,
            artist: Option<String>,
            duration: Option<f64>,
        },
        Other,
    }

    let pct_span = (pct_end - pct_start).max(1.0);
    let pct_mid = pct_start + pct_span * 0.75;
    let total_files = all_files.len();
    let classify_done = AtomicUsize::new(0);
    let classify_step = (total_files / 40).max(1);
    if emit_progress && total_files > 0 {
        let _ = app.emit(
            "scan-progress",
            json!({ "current": 0, "total": total_files, "stage": "osu!lazer", "unit": "files", "percent": pct_start.round() as u64 }),
        );
    }

    let classified: Vec<LazerEntry> = all_files
        .par_iter()
        .map(|(p, file_len)| {
            let entry = (|| {
                let Ok(mut f) = std::fs::File::open(p) else {
                    return LazerEntry::Other;
                };
                let mut hdr = [0u8; 32];
                let Ok(n) = f.read(&mut hdr) else {
                    return LazerEntry::Other;
                };
                let slice = &hdr[..n];
                if *file_len <= 5_000_000
                    && (slice.starts_with(b"osu file format v")
                        || (slice.len() > 3 && slice[3..].starts_with(b"osu file format v")))
                {
                    return LazerEntry::Osu(p.clone());
                }
                // Skip small files (< 200 KB) and small WAV hitsounds (< 1.5 MB) to avoid probing tens of thousands of hitsounds
                let is_wav = slice.starts_with(b"RIFF");
                let min_audio_size = if is_wav { 1_500_000 } else { 200_000 };
                if *file_len >= min_audio_size && is_audio_magic(slice) {
                    let parse_opts = ParseOptions::new()
                        .read_properties(true)
                        .read_tags(true)
                        .parsing_mode(ParsingMode::Relaxed);
                    let mut title = None;
                    let mut artist = None;
                    let mut duration = None;
                    if let Ok(probe) = Probe::open(p) {
                        if let Ok(probe) = probe.guess_file_type() {
                            if let Ok(tagged) = probe.options(parse_opts).read() {
                                let d = tagged.properties().duration().as_secs_f64();
                                if d > 5.0 {
                                    duration = Some(d);
                                }
                                if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
                                    title = tag.title().map(|s| s.into_owned());
                                    artist = tag.artist().map(|s| s.into_owned());
                                }
                            }
                        }
                    }
                    if duration.is_some() {
                        return LazerEntry::Audio {
                            path: p.clone(),
                            title,
                            artist,
                            duration,
                        };
                    }
                }
                LazerEntry::Other
            })();
            if emit_progress {
                let done = classify_done.fetch_add(1, Ordering::Relaxed) + 1;
                if done % classify_step == 0 || done == total_files {
                    let pct = pct_start + (done as f64 / total_files.max(1) as f64) * (pct_mid - pct_start);
                    let _ = app.emit(
                        "scan-progress",
                        json!({ "current": done, "total": total_files, "stage": "osu!lazer", "unit": "files", "percent": pct.round() as u64 }),
                    );
                }
            }
            entry
        })
        .collect();

    let mut audio_by_title: HashMap<String, (PathBuf, Option<f64>)> = HashMap::new();
    let mut audio_by_norm: HashMap<String, (PathBuf, Option<f64>)> = HashMap::new();
    let mut audio_list: Vec<(PathBuf, Option<String>, Option<String>, Option<f64>)> = Vec::new();
    let mut osu_paths: Vec<PathBuf> = Vec::new();

    for item in classified {
        match item {
            LazerEntry::Osu(p) => osu_paths.push(p),
            LazerEntry::Audio { path, title, artist, duration } => {
                if let Some(ref t) = title {
                    let key = t.trim().to_lowercase();
                    if !key.is_empty() {
                        audio_by_title.entry(key).or_insert((path.clone(), duration));
                    }
                    let norm = normalize_title_key(t);
                    if norm.len() >= 3 {
                        audio_by_norm.entry(norm).or_insert((path.clone(), duration));
                    }
                }
                audio_list.push((path, title, artist, duration));
            }
            LazerEntry::Other => {}
        }
    }

    // Parse .osu metadata in parallel across all CPU cores
    let total_osu = osu_paths.len();
    let osu_done = AtomicUsize::new(0);
    let osu_step = (total_osu / 30).max(1);
    let parsed_osu: Vec<(PathBuf, crate::services::osu_parser::OsuMetadata)> = osu_paths
        .par_iter()
        .filter_map(|osu_path| {
            let res = parse_osu_file_from_path(osu_path).ok().map(|m| (osu_path.clone(), m));
            if emit_progress {
                let done = osu_done.fetch_add(1, Ordering::Relaxed) + 1;
                if done % osu_step == 0 || done == total_osu {
                    let pct = pct_mid + (done as f64 / total_osu.max(1) as f64) * (pct_end - pct_mid);
                    let _ = app.emit(
                        "scan-progress",
                        json!({ "current": done, "total": total_osu, "stage": "osu!lazer", "unit": "beatmaps", "percent": pct.round() as u64 }),
                    );
                }
            }
            res
        })
        .collect();

    // Deduplicate sets & match audio before computing star ratings
    let mut seen_sets: HashSet<String> = HashSet::new();
    let mut matched_candidates: Vec<(PathBuf, crate::services::osu_parser::OsuMetadata, String, String, String, PathBuf, Option<f64>)> = Vec::new();

    for (osu_path, meta) in parsed_osu {
        if let (Some(skip_ids), Some(sid)) = (skip_set_ids, meta.beatmap_set_id.filter(|&id| id > 0)) {
            if skip_ids.contains(&sid) {
                continue;
            }
        }
        let title = meta
            .title
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| meta.title_unicode.clone().filter(|s| !s.trim().is_empty()))
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let artist = meta
            .artist
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| meta.artist_unicode.clone().filter(|s| !s.trim().is_empty()))
            .unwrap_or_else(|| "Unknown Artist".to_string());
        let set_key = meta
            .beatmap_set_id
            .filter(|&id| id > 0)
            .map(|id| format!("set:{}", id))
            .unwrap_or_else(|| {
                format!(
                    "ta:{}:{}",
                    title.to_ascii_lowercase(),
                    artist.to_ascii_lowercase()
                )
            });
        if !seen_sets.insert(set_key.clone()) {
            continue;
        }
        let title_norm = normalize_title_key(&title);
        let audio_match = audio_by_title
            .get(&title.trim().to_lowercase())
            .or_else(|| {
                meta.title_unicode
                    .as_deref()
                    .and_then(|tu| audio_by_title.get(&tu.trim().to_lowercase()))
            })
            .or_else(|| {
                if title_norm.len() >= 3 {
                    audio_by_norm.get(&title_norm)
                } else {
                    None
                }
            })
            .or_else(|| {
                meta.title_unicode.as_deref().and_then(|tu| {
                    let n = normalize_title_key(tu);
                    if n.len() >= 3 { audio_by_norm.get(&n) } else { None }
                })
            });
        let Some((audio_path, duration)) = audio_match else {
            continue;
        };
        matched_candidates.push((osu_path, meta, title, artist, set_key, audio_path.clone(), *duration));
    }

    // Compute star ratings in parallel ONLY for the surviving unique osu!lazer songs
    let songs: Vec<Value> = matched_candidates
        .into_par_iter()
        .map(|(osu_path, meta, title, artist, set_key, audio_path, duration)| {
            let star_rating = compute_star_rating(&osu_path);
            let bpm = meta.bpm_max.or(meta.bpm);
            let fname = audio_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("audio")
                .to_string();
            let cover_url = meta
                .beatmap_set_id
                .filter(|&sid| sid > 0)
                .map(|sid| format!("https://assets.ppy.sh/beatmaps/{}/covers/cover.jpg", sid));
            json!({
                "id": format!("lazer::{}::{}", set_key, fname),
                "folderName": format!("lazer-{}", set_key),
                "folderPath": audio_path.parent().unwrap_or(files_root).to_string_lossy().to_string(),
                "title": title,
                "titleUnicode": meta.title_unicode,
                "artist": artist,
                "artistUnicode": meta.artist_unicode,
                "creator": meta.creator,
                "audioFilename": meta.audio_filename,
                "version": meta.version.clone().or(meta.difficulty.clone()),
                "mode": meta.mode,
                "audioFile": audio_path.to_string_lossy().to_string(),
                "audioFileName": fname,
                "imageFile": cover_url,
                "imageFileName": if cover_url.is_some() { Value::String("cover.jpg".to_string()) } else { Value::Null },
                "duration": duration,
                "bpmMin": meta.bpm_min,
                "bpmMax": bpm,
                "bpm": bpm,
                "starRating": star_rating,
                "difficulty": meta.difficulty,
                "beatmapSetId": meta.beatmap_set_id,
                "beatmapId": meta.beatmap_id,
                "osuFiles": [{ "name": osu_path.file_name().and_then(|s| s.to_str()).unwrap_or("map.osu"), "path": osu_path.to_string_lossy().to_string() }],
                "source": "osu-lazer",
            })
        })
        .collect();
    let _ = audio_list;

    let count = songs.len();
    json!({
        "success": true,
        "songs": songs,
        "totalScanned": count,
        "stats": {
            "total": count,
            "new": count,
            "cached": 0,
            "deleted": 0,
            "lazer": true
        }
    })
}

fn is_audio_file(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    l.ends_with(".mp3") || l.ends_with(".ogg") || l.ends_with(".wav") || l.ends_with(".flac")
}

fn is_image_file(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    l.ends_with(".jpg")
        || l.ends_with(".jpeg")
        || l.ends_with(".png")
        || l.ends_with(".gif")
        || l.ends_with(".bmp")
}

fn infer_beatmap_set_id(folder_name: &str) -> Option<i64> {
    let first = folder_name.split_whitespace().next()?;
    if first.chars().all(|c| c.is_ascii_digit()) {
        first.parse::<i64>().ok()
    } else {
        None
    }
}

struct FolderEntry {
    name: String,
    path: PathBuf,
    mtime: Option<u64>,
}

enum FolderOutcome {
    Reused(Value),
    New(Value),
    Skipped,
}

fn process_folder(
    entry: &FolderEntry,
    cache_map: &HashMap<String, Value>,
    cache_mtimes: &HashMap<String, u64>,
    scan_all_maps: bool,
) -> FolderOutcome {
    // Fast path: check incremental cache BEFORE opening/listing the subfolder
    if let Some(cached) = cache_map.get(&entry.name) {
        if let (Some(curr_m), Some(&cached_m)) = (entry.mtime, cache_mtimes.get(&entry.name)) {
            if curr_m == cached_m {
                let mut updated = cached.clone();
                if let Some(obj) = updated.as_object_mut() {
                    if !obj.contains_key("mode") || obj.get("mode").map(|v| v.is_null()).unwrap_or(false) {
                        obj.insert("mode".to_string(), json!(0));
                    }
                    obj.insert("_folderMtime".to_string(), json!(curr_m));
                }
                return FolderOutcome::Reused(updated);
            }
        }
        // Mtime changed or missing: verify audio file still exists before rescanning
        if let Some(audio_str) = cached.get("audioFile").and_then(|v| v.as_str()) {
            if Path::new(audio_str).exists() {
                let mut updated = cached.clone();
                if let Some(obj) = updated.as_object_mut() {
                    if !obj.contains_key("mode") || obj.get("mode").map(|v| v.is_null()).unwrap_or(false) {
                        obj.insert("mode".to_string(), json!(0));
                    }
                    if let Some(m) = entry.mtime {
                        obj.insert("_folderMtime".to_string(), json!(m));
                    }
                }
                return FolderOutcome::Reused(updated);
            }
        }
    }

    let Ok(rd) = std::fs::read_dir(&entry.path) else {
        return FolderOutcome::Skipped;
    };
    let files: Vec<String> = rd
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(|s| s.to_string()))
        .collect();

    let osu_files: Vec<String> = files
        .iter()
        .filter(|f| f.ends_with(".osu"))
        .cloned()
        .collect();
    if osu_files.is_empty() || !files.iter().any(|f| is_audio_file(f)) {
        return FolderOutcome::Skipped;
    }

    let image_files: Vec<String> = files
        .iter()
        .filter(|f| is_image_file(f))
        .cloned()
        .collect();

    let osu_file_path = entry.path.join(&osu_files[0]);
    let Ok(osu_meta) = parse_osu_file_from_path(&osu_file_path) else {
        return FolderOutcome::Skipped;
    };

    if !scan_all_maps && osu_meta.beatmap_id.unwrap_or(0) == 0 {
        return FolderOutcome::Skipped;
    }

    let Some(audio_file_name) = find_audio_filename(&files, osu_meta.audio_filename.as_deref()) else {
        return FolderOutcome::Skipped;
    };
    let audio_file_path = entry.path.join(&audio_file_name);

    // Only parse audio tags (which may include large embedded pictures) if needed
    let has_osu_title = osu_meta.title.as_deref().map_or(false, |s| !s.is_empty());
    let has_osu_artist = osu_meta.artist.as_deref().map_or(false, |s| !s.is_empty());
    let need_tags = image_files.is_empty() || !has_osu_title || !has_osu_artist;

    let mut duration: Option<f64> = None;
    let mut tag_title: Option<String> = None;
    let mut tag_artist: Option<String> = None;
    let mut tag_album: Option<String> = None;
    let mut tag_year: Option<u32> = None;
    let mut tag_genre: Option<String> = None;
    let mut embedded_pic: Option<(Vec<u8>, &'static str)> = None;

    let parse_opts = ParseOptions::new()
        .read_properties(true)
        .read_tags(need_tags)
        .parsing_mode(ParsingMode::Relaxed);

    if let Ok(probe) = Probe::open(&audio_file_path) {
        if let Ok(tagged) = probe.options(parse_opts).read() {
            let dur = tagged.properties().duration().as_secs_f64();
            if dur > 0.0 {
                duration = Some(dur);
            }
            if need_tags {
                if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
                    tag_title = tag.title().map(|s| s.into_owned());
                    tag_artist = tag.artist().map(|s| s.into_owned());
                    tag_album = tag.album().map(|s| s.into_owned());
                    tag_year = tag.year();
                    tag_genre = tag.genre().map(|s| s.into_owned());
                    if image_files.is_empty() {
                        if let Some(pic) = tag.pictures().first() {
                            let ext = match pic.mime_type() {
                                Some(MimeType::Png) => "png",
                                _ => "jpg",
                            };
                            embedded_pic = Some((pic.data().to_vec(), ext));
                        }
                    }
                }
            }
        }
    }

    let mut image_file: Option<String> = None;
    let mut image_file_name: Option<String> = None;
    if let Some(first_img) = image_files.first() {
        image_file = Some(entry.path.join(first_img).to_string_lossy().to_string());
        image_file_name = Some(first_img.clone());
    } else if let Some((pic_bytes, ext)) = embedded_pic {
        let fname = format!("embedded_cover.{}", ext);
        let dest = entry.path.join(&fname);
        if std::fs::write(&dest, pic_bytes).is_ok() {
            image_file = Some(dest.to_string_lossy().to_string());
            image_file_name = Some(fname);
        }
    }

    let beatmap_set_id = osu_meta
        .beatmap_set_id
        .or_else(|| infer_beatmap_set_id(&entry.name));
    let stable_id = format!("{}::{}", entry.name, audio_file_name);
    let osu_file_entries: Vec<Value> = osu_files
        .iter()
        .map(|name| {
            json!({
                "name": name,
                "path": entry.path.join(name).to_string_lossy().to_string(),
            })
        })
        .collect();

    let title = osu_meta
        .title
        .filter(|s| !s.is_empty())
        .or(tag_title)
        .unwrap_or_else(|| entry.name.clone());
    let artist = osu_meta
        .artist
        .filter(|s| !s.is_empty())
        .or(tag_artist)
        .unwrap_or_else(|| "Unknown Artist".to_string());
    let bpm = osu_meta.bpm_max.or(osu_meta.bpm);
    let star_rating = compute_star_rating(&osu_file_path);

    FolderOutcome::New(json!({
        "id": stable_id,
        "folderName": entry.name,
        "folderPath": entry.path.to_string_lossy().to_string(),
        "title": title,
        "titleUnicode": osu_meta.title_unicode,
        "artist": artist,
        "artistUnicode": osu_meta.artist_unicode,
        "creator": osu_meta.creator,
        "audioFilename": osu_meta.audio_filename,
        "version": osu_meta.version.clone().or(osu_meta.difficulty.clone()),
        "mode": osu_meta.mode,
        "album": tag_album,
        "audioFile": audio_file_path.to_string_lossy().to_string(),
        "audioFileName": audio_file_name,
        "imageFile": image_file,
        "imageFileName": image_file_name,
        "duration": duration,
        "bpmMin": osu_meta.bpm_min,
        "bpmMax": bpm,
        "bpm": bpm,
        "starRating": star_rating,
        "difficulty": osu_meta.difficulty,
        "year": tag_year,
        "genre": tag_genre,
        "beatmapSetId": beatmap_set_id,
        "beatmapId": osu_meta.beatmap_id,
        "osuFiles": osu_file_entries,
        "_folderMtime": entry.mtime,
    }))
}

pub fn scan_osu_folder(
    app: &AppHandle,
    folder_path: &Path,
    existing_cache: Option<&Value>,
    scan_all_maps: bool,
) -> Value {
    // Auto-detect osu!lazer storage directory (contains client.realm + files/)
    if let Some(lazer_files) = is_lazer_storage(folder_path) {
        return scan_lazer_folder(app, &lazer_files, scan_all_maps, true, 0.0, 100.0, None);
    }

    let read_dir = match std::fs::read_dir(folder_path) {
        Ok(rd) => rd,
        Err(e) => return json!({ "success": false, "error": e.to_string() }),
    };

    let mut cache_map: HashMap<String, Value> = HashMap::new();
    let mut cache_mtimes: HashMap<String, u64> = HashMap::new();
    if let Some(songs_arr) = existing_cache
        .and_then(|c| c.get("songs"))
        .and_then(|s| s.as_array())
    {
        for song in songs_arr {
            if let Some(fname) = song.get("folderName").and_then(|v| v.as_str()) {
                cache_map.insert(fname.to_string(), song.clone());
                if let Some(m) = song.get("_folderMtime").and_then(|v| v.as_u64()) {
                    cache_mtimes.insert(fname.to_string(), m);
                }
            }
        }
    }

    // Use DirEntry::file_type() and metadata() directly (avoids extra stat syscalls on Windows)
    let folder_entries: Vec<FolderEntry> = read_dir
        .flatten()
        .filter_map(|e| {
            let is_dir = e.file_type().map(|ft| ft.is_dir()).unwrap_or(false);
            if !is_dir {
                return None;
            }
            let name = e.file_name().to_string_lossy().to_string();
            if name == "Failed" {
                return None;
            }
            let mtime = e
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64);
            Some(FolderEntry {
                name,
                path: e.path(),
                mtime,
            })
        })
        .collect();

    let current_folder_names: HashSet<&str> = folder_entries.iter().map(|f| f.name.as_str()).collect();
    let deleted_count = cache_map
        .keys()
        .filter(|k| !k.starts_with("lazer-") && !current_folder_names.contains(k.as_str()))
        .count();

    // Pre-check whether osu!lazer needs a fresh scan so we can drive ONE smooth 0-100% progress bar
    let detected_lazer = detect_lazer_storage_folder().and_then(|dir| {
        is_lazer_storage(&dir).map(|files| {
            let realm_mtime = std::fs::metadata(dir.join("client.realm"))
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64);
            (files, realm_mtime)
        })
    });
    let cached_lazer: Vec<Value> = cache_map
        .iter()
        .filter(|(k, _)| k.starts_with("lazer-"))
        .map(|(_, v)| v.clone())
        .collect();
    let cached_lazer_valid = !cached_lazer.is_empty()
        && detected_lazer.as_ref().and_then(|(_, mt)| *mt).is_some()
        && cached_lazer
            .first()
            .and_then(|s| s.get("_lazerCacheVer").and_then(|v| v.as_u64()))
            == Some(5)
        && cached_lazer
            .first()
            .and_then(|s| s.get("_lazerMtime").and_then(|v| v.as_u64()))
            == detected_lazer.as_ref().and_then(|(_, mt)| *mt);
    let needs_lazer_scan = detected_lazer.is_some() && !cached_lazer_valid;
    let stable_pct_end: f64 = if needs_lazer_scan { 90.0 } else { 100.0 };

    let total_folders = folder_entries.len();
    let processed = AtomicUsize::new(0);
    let emit_step = (total_folders / 50).max(1);

    let outcomes: Vec<FolderOutcome> = folder_entries
        .par_iter()
        .map(|entry| {
            let out = process_folder(entry, &cache_map, &cache_mtimes, scan_all_maps);
            let done = processed.fetch_add(1, Ordering::Relaxed) + 1;
            if done % emit_step == 0 || done == total_folders {
                let pct = (done as f64 / total_folders.max(1) as f64) * stable_pct_end;
                let _ = app.emit(
                    "scan-progress",
                    json!({ "current": done, "total": total_folders, "percent": pct.round() as u64 }),
                );
            }
            out
        })
        .collect();

    let mut songs = Vec::with_capacity(total_folders);
    let mut reused_count = 0usize;
    let mut new_count = 0usize;

    for outcome in outcomes {
        match outcome {
            FolderOutcome::Reused(s) => {
                reused_count += 1;
                songs.push(s);
            }
            FolderOutcome::New(s) => {
                new_count += 1;
                songs.push(s);
            }
            FolderOutcome::Skipped => {}
        }
    }

    // Merge osu!lazer songs that are NOT already present in osu!stable
    let mut lazer_added = 0usize;
    if let Some((lazer_files, realm_mtime)) = detected_lazer {
        {
            let mut stable_set_ids: HashSet<i64> = HashSet::new();
            let mut stable_ta_idx: HashMap<String, usize> = HashMap::new();
            for (idx, s) in songs.iter().enumerate() {
                if let Some(sid) = s.get("beatmapSetId").and_then(|v| v.as_i64()) {
                    if sid > 0 {
                        stable_set_ids.insert(sid);
                    }
                }
                let t = s.get("title").and_then(|v| v.as_str()).unwrap_or("").trim().to_ascii_lowercase();
                let a = s.get("artist").and_then(|v| v.as_str()).unwrap_or("").trim().to_ascii_lowercase();
                if !t.is_empty() {
                    stable_ta_idx.entry(format!("{}|{}", t, a)).or_insert(idx);
                }
            }

            // If a stable song is a local map (no online beatmapSetId) and lazer has the online version,
            // enrich the stable entry with lazer's online beatmapSetId/beatmapId (and cover art if missing).
            let try_upgrade_local_stable = |songs: &mut Vec<Value>, idx: usize, ls: &Value, sid: i64| {
                if sid <= 0 {
                    return;
                }
                if let Some(obj) = songs.get_mut(idx).and_then(|v| v.as_object_mut()) {
                    let existing_sid = obj.get("beatmapSetId").and_then(|v| v.as_i64()).unwrap_or(0);
                    if existing_sid <= 0 {
                        obj.insert("beatmapSetId".to_string(), json!(sid));
                        if let Some(bid) = ls.get("beatmapId").and_then(|v| v.as_i64()).filter(|&b| b > 0) {
                            obj.insert("beatmapId".to_string(), json!(bid));
                        }
                        if obj.get("imageFile").map(|v| v.is_null()).unwrap_or(true) {
                            if let Some(img) = ls.get("imageFile").filter(|v| !v.is_null()) {
                                obj.insert("imageFile".to_string(), img.clone());
                                obj.insert("imageFileName".to_string(), json!("cover.jpg"));
                            }
                        }
                    }
                }
            };

            if cached_lazer_valid {
                for ls in cached_lazer {
                    let sid = ls.get("beatmapSetId").and_then(|v| v.as_i64()).unwrap_or(0);
                    if sid > 0 && stable_set_ids.contains(&sid) {
                        continue;
                    }
                    let t = ls.get("title").and_then(|v| v.as_str()).unwrap_or("").trim().to_ascii_lowercase();
                    let a = ls.get("artist").and_then(|v| v.as_str()).unwrap_or("").trim().to_ascii_lowercase();
                    if !t.is_empty() {
                        if let Some(&idx) = stable_ta_idx.get(&format!("{}|{}", t, a)) {
                            try_upgrade_local_stable(&mut songs, idx, &ls, sid);
                            continue;
                        }
                    }
                    songs.push(ls);
                    reused_count += 1;
                }
            } else {
                let lazer_res = scan_lazer_folder(app, &lazer_files, scan_all_maps, true, stable_pct_end, 100.0, Some(&stable_set_ids));
                if let Some(lazer_songs) = lazer_res.get("songs").and_then(|v| v.as_array()) {
                    for ls in lazer_songs {
                        let sid = ls.get("beatmapSetId").and_then(|v| v.as_i64()).unwrap_or(0);
                        if sid > 0 && stable_set_ids.contains(&sid) {
                            continue;
                        }
                        let t = ls.get("title").and_then(|v| v.as_str()).unwrap_or("").trim().to_ascii_lowercase();
                        let a = ls.get("artist").and_then(|v| v.as_str()).unwrap_or("").trim().to_ascii_lowercase();
                        if !t.is_empty() {
                            if let Some(&idx) = stable_ta_idx.get(&format!("{}|{}", t, a)) {
                                try_upgrade_local_stable(&mut songs, idx, &ls, sid);
                                continue;
                            }
                        }
                        let mut cloned = ls.clone();
                        if let (Some(obj), Some(mt)) = (cloned.as_object_mut(), realm_mtime) {
                            obj.insert("_lazerMtime".to_string(), json!(mt));
                            obj.insert("_lazerCacheVer".to_string(), json!(5));
                        }
                        songs.push(cloned);
                        lazer_added += 1;
                    }
                }
            }
        }
    }

    let _ = app.emit(
        "scan-progress",
        json!({ "current": total_folders, "total": total_folders, "percent": 100 }),
    );

    json!({
        "success": true,
        "songs": songs,
        "stats": {
            "total": songs.len(),
            "reused": reused_count,
            "new": new_count + lazer_added,
            "deleted": deleted_count,
            "lazerMerged": lazer_added,
        }
    })
}

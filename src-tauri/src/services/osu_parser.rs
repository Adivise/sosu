use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OsuMetadata {
    pub title: Option<String>,
    pub title_unicode: Option<String>,
    pub artist: Option<String>,
    pub artist_unicode: Option<String>,
    pub creator: Option<String>,
    pub audio_filename: Option<String>,
    pub bpm: Option<f64>,
    pub bpm_min: Option<f64>,
    pub bpm_max: Option<f64>,
    pub difficulty: Option<String>,
    pub version: Option<String>,
    pub mode: i32,
    pub beatmap_set_id: Option<i64>,
    pub beatmap_id: Option<i64>,
}

pub fn find_audio_filename(files: &[String], preferred: Option<&str>) -> Option<String> {
    if files.is_empty() {
        return None;
    }
    const SUPPORTED_EXTS: &[&str] = &[".mp3", ".ogg", ".wav", ".flac"];

    if let Some(pref) = preferred {
        let pref_lower = pref.to_ascii_lowercase();
        if let Some(found) = files.iter().find(|f| f.to_ascii_lowercase() == pref_lower) {
            return Some(found.clone());
        }
    }

    files
        .iter()
        .find(|f| {
            let fl = f.to_ascii_lowercase();
            SUPPORTED_EXTS.iter().any(|ext| fl.ends_with(ext))
        })
        .cloned()
}

pub fn parse_osu_file_from_reader<R: std::io::BufRead>(mut reader: R) -> OsuMetadata {
    let mut meta = OsuMetadata::default();
    let mut in_metadata = false;
    let mut in_timing_points = false;

    let mut min_bpm = f64::INFINITY;
    let mut max_bpm = f64::NEG_INFINITY;
    let mut first_tp_time = f64::INFINITY;
    let mut first_bpm: Option<f64> = None;

    let mut line = String::with_capacity(256);
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }

        if trimmed.starts_with('[') {
            // Stop early once we reach heavy trailing sections we don't need for metadata
            if trimmed == "[HitObjects]" || trimmed == "[Colours]" {
                break;
            }
            in_metadata = trimmed == "[Metadata]";
            in_timing_points = trimmed == "[TimingPoints]";
            continue;
        }

        if in_timing_points {
            let mut parts = trimmed.split(',');
            let Some(time_str) = parts.next() else { continue };
            let Some(bl_str) = parts.next() else { continue };
            let Ok(time) = time_str.trim().parse::<f64>() else { continue };
            let Ok(beat_length) = bl_str.trim().parse::<f64>() else { continue };
            if !time.is_finite() || !beat_length.is_finite() || beat_length <= 0.0 {
                continue;
            }
            // Field index 6 is `uninherited` (default true if omitted)
            let uninherited = parts
                .nth(4)
                .and_then(|s| s.trim().parse::<i32>().ok())
                .map(|v| v == 1)
                .unwrap_or(true);
            if uninherited {
                let bpm = 60000.0 / beat_length;
                if bpm < min_bpm {
                    min_bpm = bpm;
                }
                if bpm > max_bpm {
                    max_bpm = bpm;
                }
                if time < first_tp_time {
                    first_tp_time = time;
                    first_bpm = Some(bpm);
                }
            }
            continue;
        }

        if let Some(val) = trimmed.strip_prefix("Mode:") {
            meta.mode = val.trim().parse::<i32>().unwrap_or(0);
            continue;
        }

        if let Some(val) = trimmed.strip_prefix("AudioFilename:") {
            let v = val.trim();
            if !v.is_empty() {
                meta.audio_filename = Some(v.to_string());
            }
            continue;
        }

        if in_metadata {
            if let Some(val) = trimmed.strip_prefix("Title:") {
                meta.title = Some(val.trim().to_string());
            } else if let Some(val) = trimmed.strip_prefix("TitleUnicode:") {
                meta.title_unicode = Some(val.trim().to_string());
            } else if let Some(val) = trimmed.strip_prefix("Artist:") {
                meta.artist = Some(val.trim().to_string());
            } else if let Some(val) = trimmed.strip_prefix("ArtistUnicode:") {
                meta.artist_unicode = Some(val.trim().to_string());
            } else if let Some(val) = trimmed.strip_prefix("Creator:") {
                meta.creator = Some(val.trim().to_string());
            } else if let Some(val) = trimmed.strip_prefix("Version:") {
                let v = val.trim().to_string();
                meta.difficulty = Some(v.clone());
                meta.version = Some(v);
            } else if let Some(val) = trimmed.strip_prefix("BeatmapSetID:") {
                let parsed = val.trim().parse::<i64>().ok().filter(|&v| v != 0);
                meta.beatmap_set_id = parsed;
            } else if let Some(val) = trimmed.strip_prefix("BeatmapID:") {
                let parsed = val.trim().parse::<i64>().ok().filter(|&v| v != 0);
                meta.beatmap_id = parsed;
            }
        } else if meta.difficulty.is_none() {
            if let Some(val) = trimmed
                .strip_prefix("ApproachRate:")
                .or_else(|| trimmed.strip_prefix("OverallDifficulty:"))
            {
                let v = val.trim();
                if !v.is_empty() {
                    meta.difficulty = Some(v.to_string());
                }
            }
        }
    }

    if let Some(bpm) = first_bpm {
        meta.bpm_min = Some(min_bpm);
        meta.bpm_max = Some(max_bpm);
        meta.bpm = Some(bpm);
    }

    meta
}

pub fn parse_osu_file_from_path(path: &Path) -> std::io::Result<OsuMetadata> {
    let file = std::fs::File::open(path)?;
    let reader = std::io::BufReader::with_capacity(8192, file);
    Ok(parse_osu_file_from_reader(reader))
}

pub fn parse_osu_file(content: &str) -> OsuMetadata {
    parse_osu_file_from_reader(std::io::Cursor::new(content.as_bytes()))
}

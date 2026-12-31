use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimingPoint {
    pub time: f64,
    pub beat_length: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meters: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_set: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_index: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_volume: Option<i32>,
    pub uninherited: bool,
    pub effects: i32,
    pub kiai: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DifficultyPoint {
    pub time: f64,
    pub slider_velocity: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeRange {
    pub start_time: f64,
    pub end_time: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Point2D {
    pub x: f64,
    pub y: f64,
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

pub fn parse_timing_points(content: &str) -> Vec<TimingPoint> {
    let mut timing_points = Vec::new();
    let mut in_timing_points = false;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        if trimmed.starts_with('[') {
            in_timing_points = trimmed == "[TimingPoints]";
            if !in_timing_points && !timing_points.is_empty() {
                break;
            }
            continue;
        }
        if !in_timing_points {
            continue;
        }

        let parts: Vec<&str> = trimmed.split(',').map(|p| p.trim()).collect();
        if parts.len() < 2 {
            continue;
        }

        let Ok(time) = parts[0].parse::<f64>() else {
            continue;
        };
        let Ok(beat_length) = parts[1].parse::<f64>() else {
            continue;
        };
        if !time.is_finite() || !beat_length.is_finite() {
            continue;
        }

        let meters = parts.get(2).and_then(|s| s.parse::<i32>().ok());
        let sample_set = parts.get(3).and_then(|s| s.parse::<i32>().ok());
        let sample_index = parts.get(4).and_then(|s| s.parse::<i32>().ok());
        let sample_volume = parts.get(5).and_then(|s| s.parse::<i32>().ok());
        let uninherited = parts
            .get(6)
            .and_then(|s| s.parse::<i32>().ok())
            .map(|v| v == 1)
            .unwrap_or(true);
        let effects = parts
            .get(7)
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(0);

        timing_points.push(TimingPoint {
            time,
            beat_length,
            meters,
            sample_set,
            sample_index,
            sample_volume,
            uninherited,
            effects,
            kiai: (effects & 1) == 1,
        });
    }

    timing_points
}

pub fn parse_break_sections(content: &str) -> Vec<TimeRange> {
    let mut breaks = Vec::new();
    let mut in_events = false;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        if trimmed.starts_with('[') {
            in_events = trimmed == "[Events]";
            if !in_events && !breaks.is_empty() {
                break;
            }
            continue;
        }
        if !in_events {
            continue;
        }
        let parts: Vec<&str> = trimmed.split(',').map(|p| p.trim()).collect();
        if parts.len() < 3 {
            continue;
        }
        let event_type = parts[0].parse::<i32>().ok().or_else(|| {
            if parts[0].eq_ignore_ascii_case("break") {
                Some(2)
            } else {
                None
            }
        });
        if event_type != Some(2) {
            continue;
        }
        if let (Ok(start), Ok(end)) = (parts[1].parse::<f64>(), parts[2].parse::<f64>()) {
            if start.is_finite() && end.is_finite() && end > start {
                breaks.push(TimeRange {
                    start_time: start,
                    end_time: end,
                });
            }
        }
    }
    breaks
}

pub fn build_difficulty_points(points: &[TimingPoint]) -> Vec<DifficultyPoint> {
    points
        .iter()
        .filter(|tp| !tp.uninherited && tp.beat_length < 0.0)
        .map(|tp| DifficultyPoint {
            time: tp.time,
            slider_velocity: (-100.0 / tp.beat_length).clamp(0.1, 10.0),
        })
        .collect()
}

pub fn compute_kiai_sections(timing_points: &[TimingPoint], last_object_end_time: f64) -> Vec<TimeRange> {
    let mut sections = Vec::new();
    if timing_points.is_empty() {
        return sections;
    }
    let mut sorted: Vec<&TimingPoint> = timing_points.iter().collect();
    sorted.sort_by(|a, b| a.time.partial_cmp(&b.time).unwrap_or(std::cmp::Ordering::Equal));

    let mut kiai_on = false;
    let mut kiai_start = 0.0;

    for tp in sorted {
        if tp.kiai == kiai_on {
            continue;
        }
        if tp.kiai {
            kiai_start = tp.time;
        } else if tp.time > kiai_start {
            sections.push(TimeRange {
                start_time: kiai_start,
                end_time: tp.time,
            });
        }
        kiai_on = tp.kiai;
    }

    if kiai_on {
        let end_time = kiai_start.max(last_object_end_time);
        if end_time > kiai_start {
            sections.push(TimeRange {
                start_time: kiai_start,
                end_time,
            });
        }
    }

    sections
}

pub fn parse_combo_colors(content: &str) -> Vec<String> {
    let mut colors = Vec::new();
    let mut in_colours = false;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('[') {
            in_colours = trimmed == "[Colours]";
            if !in_colours && !colors.is_empty() {
                break;
            }
            continue;
        }
        if !in_colours {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("Combo") {
            if let Some((_, rgb_part)) = rest.split_once(':') {
                let nums: Vec<&str> = rgb_part.split(',').map(|s| s.trim()).collect();
                if nums.len() >= 3 {
                    if let (Ok(r), Ok(g), Ok(b)) = (
                        nums[0].parse::<u8>(),
                        nums[1].parse::<u8>(),
                        nums[2].parse::<u8>(),
                    ) {
                        colors.push(format!("rgb({},{},{})", r, g, b));
                    }
                }
            }
        }
    }
    colors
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

// --- Slider curve approximation for Beatmap Preview ---

fn eval_bezier(points: &[Point2D], t: f64) -> Point2D {
    let mut pts = points.to_vec();
    while pts.len() > 1 {
        let mut next = Vec::with_capacity(pts.len() - 1);
        for i in 0..pts.len() - 1 {
            next.push(Point2D {
                x: pts[i].x + (pts[i + 1].x - pts[i].x) * t,
                y: pts[i].y + (pts[i + 1].y - pts[i].y) * t,
            });
        }
        pts = next;
    }
    pts[0]
}

fn approximate_bezier_segment(points: &[Point2D]) -> Vec<Point2D> {
    if points.len() <= 2 {
        return points.to_vec();
    }
    let steps = (points.len() * 8).clamp(12, 64);
    let mut out = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        out.push(eval_bezier(points, t));
    }
    out
}

fn approximate_perfect_circle(p1: Point2D, p2: Point2D, p3: Point2D) -> Option<Vec<Point2D>> {
    let a = p2.x - p1.x;
    let b = p2.y - p1.y;
    let c = p3.x - p1.x;
    let d = p3.y - p1.y;
    let e = a * (p1.x + p2.x) + b * (p1.y + p2.y);
    let f = c * (p1.x + p3.x) + d * (p1.y + p3.y);
    let g = 2.0 * (a * (p3.y - p2.y) - b * (p3.x - p2.x));
    if g.abs() < 1e-4 {
        return None;
    }
    let cx = (d * e - b * f) / g;
    let cy = (a * f - c * e) / g;
    let r = ((p1.x - cx).powi(2) + (p1.y - cy).powi(2)).sqrt();
    if !r.is_finite() || r < 1.0 || r > 50000.0 {
        return None;
    }

    let start_angle = (p1.y - cy).atan2(p1.x - cx);
    let mid_angle = (p2.y - cy).atan2(p2.x - cx);
    let mut end_angle = (p3.y - cy).atan2(p3.x - cx);

    // Determine direction via cross product
    let cross = (p2.x - p1.x) * (p3.y - p1.y) - (p2.y - p1.y) * (p3.x - p1.x);
    if cross > 0.0 {
        while end_angle < start_angle {
            end_angle += std::f64::consts::TAU;
        }
    } else {
        while end_angle > start_angle {
            end_angle -= std::f64::consts::TAU;
        }
    }
    let _ = mid_angle;

    let arc_len = (end_angle - start_angle).abs() * r;
    let steps = ((arc_len / 6.0).ceil() as usize).clamp(8, 128);
    let mut out = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        let ang = start_angle + (end_angle - start_angle) * t;
        out.push(Point2D {
            x: cx + r * ang.cos(),
            y: cy + r * ang.sin(),
        });
    }
    Some(out)
}

fn compute_slider_path(
    start: Point2D,
    curve_type: &str,
    curve_points: &[Point2D],
    target_length: f64,
) -> (Vec<Point2D>, Vec<f64>) {
    let mut abs_points = Vec::with_capacity(curve_points.len() + 1);
    abs_points.push(start);
    abs_points.extend_from_slice(curve_points);

    let raw_abs = match curve_type {
        "L" => abs_points,
        "P" if abs_points.len() == 3 => {
            approximate_perfect_circle(abs_points[0], abs_points[1], abs_points[2])
                .unwrap_or_else(|| approximate_bezier_segment(&abs_points))
        }
        _ => {
            // Bezier (B) or Catmull fallback: split on repeated anchor points
            let mut full = Vec::new();
            let mut seg_start = 0usize;
            for i in 1..abs_points.len() {
                let is_last = i == abs_points.len() - 1;
                let is_red_anchor = !is_last
                    && (abs_points[i].x - abs_points[i + 1].x).abs() < 1e-3
                    && (abs_points[i].y - abs_points[i + 1].y).abs() < 1e-3;
                if is_red_anchor || is_last {
                    let seg = approximate_bezier_segment(&abs_points[seg_start..=i]);
                    if !full.is_empty() && !seg.is_empty() {
                        full.extend_from_slice(&seg[1..]);
                    } else {
                        full.extend(seg);
                    }
                    seg_start = i + 1;
                }
            }
            if full.is_empty() {
                abs_points
            } else {
                full
            }
        }
    };

    // Convert to relative points (relative to start) & trim to target_length
    let mut rel_path: Vec<Point2D> = Vec::with_capacity(raw_abs.len());
    let mut cum_len: Vec<f64> = Vec::with_capacity(raw_abs.len());
    let mut total = 0.0;

    for (idx, pt) in raw_abs.iter().enumerate() {
        let rel = Point2D {
            x: pt.x - start.x,
            y: pt.y - start.y,
        };
        if idx == 0 {
            rel_path.push(rel);
            cum_len.push(0.0);
            continue;
        }
        let prev = rel_path[rel_path.len() - 1];
        let seg_len = ((rel.x - prev.x).powi(2) + (rel.y - prev.y).powi(2)).sqrt();
        if seg_len < 1e-6 {
            continue;
        }
        if target_length > 0.0 && total + seg_len >= target_length {
            let remain = target_length - total;
            let ratio = remain / seg_len;
            rel_path.push(Point2D {
                x: prev.x + (rel.x - prev.x) * ratio,
                y: prev.y + (rel.y - prev.y) * ratio,
            });
            cum_len.push(target_length);
            break;
        }
        total += seg_len;
        rel_path.push(rel);
        cum_len.push(total);
    }

    (rel_path, cum_len)
}

pub fn parse_beatmap_content(osu_content: &str) -> Value {
    let parsed_tps = parse_timing_points(osu_content);
    let break_sections = parse_break_sections(osu_content);
    let difficulty_points = build_difficulty_points(&parsed_tps);
    let combo_colors = parse_combo_colors(osu_content);

    let mut title = String::new();
    let mut artist = String::new();
    let mut creator = String::new();
    let mut version = String::new();
    let mut mode: i32 = 0;
    let mut cs: f64 = 4.0;
    let mut ar: Option<f64> = None;
    let mut od: f64 = 5.0;
    let mut hp: f64 = 5.0;
    let mut slider_multiplier: f64 = 1.4;
    let mut slider_tick_rate: f64 = 1.0;

    let mut section = String::new();
    let mut objects: Vec<Value> = Vec::new();
    let mut last_object_end_time: f64 = 0.0;

    // Precompute uninherited timing points for slider duration
    let mut uninherited_tps: Vec<&TimingPoint> = parsed_tps
        .iter()
        .filter(|tp| tp.uninherited && tp.beat_length > 0.0)
        .collect();
    uninherited_tps.sort_by(|a, b| a.time.partial_cmp(&b.time).unwrap_or(std::cmp::Ordering::Equal));

    for line in osu_content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = trimmed[1..trimmed.len() - 1].to_string();
            continue;
        }

        match section.as_str() {
            "General" => {
                if let Some(v) = trimmed.strip_prefix("Mode:") {
                    mode = v.trim().parse::<i32>().unwrap_or(0);
                }
            }
            "Metadata" => {
                if let Some(v) = trimmed.strip_prefix("Title:") {
                    title = v.trim().to_string();
                } else if let Some(v) = trimmed.strip_prefix("Artist:") {
                    artist = v.trim().to_string();
                } else if let Some(v) = trimmed.strip_prefix("Creator:") {
                    creator = v.trim().to_string();
                } else if let Some(v) = trimmed.strip_prefix("Version:") {
                    version = v.trim().to_string();
                }
            }
            "Difficulty" => {
                if let Some(v) = trimmed.strip_prefix("CircleSize:") {
                    cs = v.trim().parse().unwrap_or(4.0);
                } else if let Some(v) = trimmed.strip_prefix("ApproachRate:") {
                    ar = v.trim().parse().ok();
                } else if let Some(v) = trimmed.strip_prefix("OverallDifficulty:") {
                    od = v.trim().parse().unwrap_or(5.0);
                } else if let Some(v) = trimmed.strip_prefix("HPDrainRate:") {
                    hp = v.trim().parse().unwrap_or(5.0);
                } else if let Some(v) = trimmed.strip_prefix("SliderMultiplier:") {
                    slider_multiplier = v.trim().parse().unwrap_or(1.4);
                } else if let Some(v) = trimmed.strip_prefix("SliderTickRate:") {
                    slider_tick_rate = v.trim().parse().unwrap_or(1.0);
                }
            }
            "HitObjects" => {
                let parts: Vec<&str> = trimmed.split(',').collect();
                if parts.len() < 5 {
                    continue;
                }
                let Ok(x) = parts[0].trim().parse::<f64>() else {
                    continue;
                };
                let Ok(y) = parts[1].trim().parse::<f64>() else {
                    continue;
                };
                let Ok(time) = parts[2].trim().parse::<f64>() else {
                    continue;
                };
                let Ok(obj_type) = parts[3].trim().parse::<i32>() else {
                    continue;
                };
                let hit_sound = parts[4].trim().parse::<i32>().ok();

                if (obj_type & 2) != 0 && parts.len() >= 8 {
                    let curve_parts: Vec<&str> = parts[5].split('|').collect();
                    let curve_type = curve_parts.first().copied().unwrap_or("L");
                    let mut curve_points = Vec::new();
                    for cp_str in curve_parts.iter().skip(1) {
                        if let Some((cx, cy)) = cp_str.split_once(':') {
                            if let (Ok(px), Ok(py)) = (cx.trim().parse::<f64>(), cy.trim().parse::<f64>()) {
                                curve_points.push(Point2D { x: px, y: py });
                            }
                        }
                    }
                    let slides = parts[6].trim().parse::<i32>().unwrap_or(1).max(1);
                    let length = parts[7].trim().parse::<f64>().unwrap_or(0.0).max(0.0);

                    // Active beat length & slider velocity
                    let mut beat_length = uninherited_tps
                        .first()
                        .map(|tp| tp.beat_length)
                        .unwrap_or(500.0);
                    for tp in &uninherited_tps {
                        if tp.time <= time {
                            beat_length = tp.beat_length;
                        } else {
                            break;
                        }
                    }
                    let mut current_sv = 1.0;
                    for dp in &difficulty_points {
                        if dp.time <= time && dp.slider_velocity.is_finite() {
                            current_sv = dp.slider_velocity;
                        } else if dp.time > time {
                            break;
                        }
                    }

                    let px_per_beat = (slider_multiplier * 100.0 * current_sv).max(1.0);
                    let slide_duration = (length / px_per_beat) * beat_length;
                    let full_duration = slide_duration * (slides as f64);
                    let end_time = time + full_duration;
                    last_object_end_time = last_object_end_time.max(end_time);

                    let (calc_path, cum_len) = compute_slider_path(
                        Point2D { x, y },
                        curve_type,
                        &curve_points,
                        length,
                    );
                    let end_pos = if let Some(last) = calc_path.last() {
                        Point2D {
                            x: x + last.x,
                            y: y + last.y,
                        }
                    } else if let Some(last) = curve_points.last() {
                        *last
                    } else {
                        Point2D { x, y }
                    };

                    // Slider ticks
                    let tick_distance_px = (slider_multiplier * 100.0 * current_sv) / slider_tick_rate.max(1.0);
                    let mut tick_set: BTreeSet<i64> = BTreeSet::new();
                    if tick_distance_px > 0.0 && length > 0.0 {
                        let mut distances = Vec::new();
                        let mut d = tick_distance_px;
                        while d < length - 0.0001 {
                            distances.push(d);
                            d += tick_distance_px;
                        }
                        for rep in 0..slides {
                            let slide_start = time + (rep as f64) * slide_duration;
                            for &dist in &distances {
                                let prop = (dist / length).clamp(0.0, 1.0);
                                let t = slide_start + prop * slide_duration;
                                tick_set.insert(t.round() as i64);
                            }
                        }
                    }
                    let tick_times: Vec<i64> = tick_set.into_iter().collect();

                    // Include start point in curvePoints to match osu-parsers layout
                    let mut full_curve_points = Vec::with_capacity(curve_points.len() + 1);
                    full_curve_points.push(Point2D { x, y });
                    full_curve_points.extend_from_slice(&curve_points);

                    objects.push(json!({
                        "x": x,
                        "y": y,
                        "time": time,
                        "type": obj_type,
                        "hitSound": hit_sound,
                        "curveType": curve_type,
                        "slides": slides,
                        "length": length,
                        "endTime": end_time,
                        "curvePoints": full_curve_points,
                        "calculatedPath": calc_path,
                        "cumulativeLength": cum_len,
                        "endPos": end_pos,
                        "tickTimes": tick_times,
                    }));
                } else if (obj_type & 8) != 0 {
                    let end_time = parts
                        .get(5)
                        .and_then(|s| s.trim().parse::<f64>().ok())
                        .unwrap_or(time);
                    last_object_end_time = last_object_end_time.max(end_time);
                    objects.push(json!({
                        "x": x,
                        "y": y,
                        "time": time,
                        "type": obj_type,
                        "hitSound": hit_sound,
                        "endTime": end_time,
                    }));
                } else {
                    last_object_end_time = last_object_end_time.max(time);
                    objects.push(json!({
                        "x": x,
                        "y": y,
                        "time": time,
                        "type": obj_type,
                        "hitSound": hit_sound,
                    }));
                }
            }
            _ => {}
        }
    }

    let kiai_sections = compute_kiai_sections(&parsed_tps, last_object_end_time);
    let timing_points_json: Vec<Value> = parsed_tps
        .iter()
        .map(|tp| {
            json!({
                "time": tp.time,
                "beatLength": tp.beat_length,
                "uninherited": tp.uninherited,
                "effects": tp.effects,
                "kiai": tp.kiai,
            })
        })
        .collect();

    json!({
        "title": title,
        "artist": artist,
        "creator": creator,
        "version": version,
        "mode": mode,
        "difficulty": od,
        "cs": cs,
        "ar": ar.unwrap_or(od),
        "od": od,
        "hp": hp,
        "sliderMultiplier": slider_multiplier,
        "sliderTickRate": slider_tick_rate,
        "objects": objects,
        "timingPoints": timing_points_json,
        "difficultyPoints": difficulty_points,
        "kiaiSections": kiai_sections,
        "breakSections": break_sections,
        "comboColors": combo_colors,
    })
}

pub fn parse_beatmap_folder(folder_path: &Path) -> Result<Value, String> {
    let read_dir = std::fs::read_dir(folder_path).map_err(|e| e.to_string())?;
    let mut files: Vec<String> = Vec::new();
    for entry in read_dir.flatten() {
        if entry.path().is_file() {
            if let Some(name) = entry.file_name().to_str() {
                files.push(name.to_string());
            }
        }
    }
    files.sort();

    let mut primary_osu_content: Option<String> = None;
    let mut primary_audio_filename: Option<String> = None;
    let mut first_audio_filename: Option<String> = None;
    let mut background_filename: Option<String> = None;
    let mut background_file_path: Option<String> = None;
    let mut available_difficulties: Vec<Value> = Vec::new();

    for filename in &files {
        let filepath = folder_path.join(filename);
        let lower = filename.to_ascii_lowercase();

        if lower.ends_with(".osu") {
            if let Ok(content) = std::fs::read_to_string(&filepath) {
                let parsed = parse_osu_file(&content);
                let version = parsed
                    .version
                    .clone()
                    .unwrap_or_else(|| filename.trim_end_matches(".osu").to_string());
                if primary_osu_content.is_none() {
                    primary_audio_filename = parsed.audio_filename.clone();
                    primary_osu_content = Some(content);
                }
                available_difficulties.push(json!({
                    "filename": filename,
                    "version": version,
                    "audioFilename": parsed.audio_filename,
                    "mode": parsed.mode,
                }));
            }
            continue;
        }

        if lower.ends_with(".mp3")
            || lower.ends_with(".wav")
            || lower.ends_with(".ogg")
            || lower.ends_with(".flac")
            || lower.ends_with(".m4a")
            || lower.ends_with(".aac")
        {
            if first_audio_filename.is_none() {
                first_audio_filename = Some(filename.clone());
            }
            continue;
        }

        if (lower.ends_with(".png") || lower.ends_with(".jpg") || lower.ends_with(".jpeg"))
            && background_filename.is_none()
        {
            if let Ok(meta) = std::fs::metadata(&filepath) {
                if meta.len() > 50_000 {
                    background_filename = Some(filename.clone());
                    background_file_path = Some(filepath.to_string_lossy().to_string());
                }
            }
        }
    }

    let osu_content = primary_osu_content.ok_or_else(|| "No .osu file found in folder".to_string())?;

    let audio_to_load = find_audio_filename(&files, primary_audio_filename.as_deref())
        .or(first_audio_filename);
    let mut audio_filename: Option<String> = None;
    let mut audio_file_path: Option<String> = None;
    if let Some(af) = audio_to_load {
        let full = folder_path.join(&af);
        if full.exists() {
            audio_filename = Some(af);
            audio_file_path = Some(full.to_string_lossy().to_string());
        }
    }

    let metadata = parse_beatmap_content(&osu_content);

    Ok(json!({
        "metadata": metadata,
        "audioBase64": Value::Null,
        "audioFilename": audio_filename,
        "audioFilePath": audio_file_path,
        "backgroundBase64": Value::Null,
        "backgroundFilename": background_filename,
        "backgroundFilePath": background_file_path,
        "availableDifficulties": available_difficulties,
        "folderPath": folder_path.to_string_lossy().to_string(),
    }))
}

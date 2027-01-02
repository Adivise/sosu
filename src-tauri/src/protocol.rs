use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, OnceLock};
use tauri::http::{header, Request, Response, StatusCode};

const MAX_CONCURRENT_THUMB_DECODES: usize = 4;

struct ThumbPermit;

fn thumb_limiter() -> &'static (Mutex<usize>, Condvar) {
    static LIMITER: OnceLock<(Mutex<usize>, Condvar)> = OnceLock::new();
    LIMITER.get_or_init(|| (Mutex::new(0), Condvar::new()))
}

fn acquire_thumb_permit() -> ThumbPermit {
    let (lock, cvar) = thumb_limiter();
    let mut active = lock.lock().unwrap_or_else(|e| e.into_inner());
    while *active >= MAX_CONCURRENT_THUMB_DECODES {
        active = cvar.wait(active).unwrap_or_else(|e| e.into_inner());
    }
    *active += 1;
    ThumbPermit
}

impl Drop for ThumbPermit {
    fn drop(&mut self) {
        let (lock, cvar) = thumb_limiter();
        let mut active = lock.lock().unwrap_or_else(|e| e.into_inner());
        *active = active.saturating_sub(1);
        cvar.notify_one();
    }
}

fn guess_mime(path: &std::path::Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("mp3") => "audio/mpeg",
        Some("ogg") => "audio/ogg",
        Some("wav") => "audio/wav",
        Some("flac") => "audio/flac",
        Some("m4a") => "audio/mp4",
        Some("aac") => "audio/aac",
        Some("mp4") | Some("m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("ogv") => "video/ogg",
        Some("avi") => "video/x-msvideo",
        Some("mkv") => "video/x-matroska",
        Some("mov") => "video/quicktime",
        Some("flv") => "video/x-flv",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("gif") => "image/gif",
        Some("bmp") => "image/bmp",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        _ => sniff_mime_from_header(path),
    }
}

fn sniff_mime_from_header(path: &std::path::Path) -> &'static str {
    let Ok(mut f) = std::fs::File::open(path) else {
        return "application/octet-stream";
    };
    let mut buf = [0u8; 16];
    let Ok(n) = std::io::Read::read(&mut f, &mut buf) else {
        return "application/octet-stream";
    };
    if n >= 3 && buf[0] == 0xFF && buf[1] == 0xD8 && buf[2] == 0xFF {
        return "image/jpeg";
    }
    if n >= 8 && &buf[0..8] == b"\x89PNG\r\n\x1a\n" {
        return "image/png";
    }
    if n >= 12 && &buf[0..4] == b"RIFF" && &buf[8..12] == b"WEBP" {
        return "image/webp";
    }
    if n >= 4 && (&buf[0..4] == b"GIF8") {
        return "image/gif";
    }
    if n >= 2 && &buf[0..2] == b"BM" {
        return "image/bmp";
    }
    if n >= 4 && &buf[0..4] == b"OggS" {
        return "audio/ogg";
    }
    if n >= 4 && &buf[0..4] == b"fLaC" {
        return "audio/flac";
    }
    if n >= 12 && &buf[0..4] == b"RIFF" && &buf[8..12] == b"WAVE" {
        return "audio/wav";
    }
    if n >= 3 && &buf[0..3] == b"ID3" {
        return "audio/mpeg";
    }
    if n >= 2 && buf[0] == 0xFF && (buf[1] & 0xE0) == 0xE0 {
        return "audio/mpeg";
    }
    if n >= 8 && &buf[4..8] == b"ftyp" {
        return "audio/mp4";
    }
    "application/octet-stream"
}

fn extract_file_path(uri_str: &str) -> Option<PathBuf> {
    // Handle:
    // - http://osu.localhost/<encoded_path> (Tauri v2 WebView2 on Windows)
    // - https://osu.localhost/<encoded_path>
    // - osu://localhost/<encoded_path> (Tauri v2 WebKit on macOS/Linux)
    // - osu://<encoded_path> (fallback)
    let raw = if let Some(rest) = uri_str.strip_prefix("http://osu.localhost/") {
        rest
    } else if let Some(rest) = uri_str.strip_prefix("https://osu.localhost/") {
        rest
    } else if let Some(rest) = uri_str.strip_prefix("osu://localhost/") {
        rest
    } else if let Some(rest) = uri_str.strip_prefix("osu://") {
        rest
    } else if let Some(rest) = uri_str.strip_prefix("http://osu.localhost") {
        rest.trim_start_matches('/')
    } else {
        return None;
    };

    // Strip query string and trailing slash if any
    let raw = raw.split('?').next().unwrap_or(raw);
    let decoded = urlencoding::decode(raw).ok()?.into_owned();
    let decoded = decoded.trim_end_matches('/').to_string();

    // On Windows WebView2, osu://C%3A%5C... may have a leading slash before drive letter
    #[cfg(target_os = "windows")]
    let cleaned = {
        let trimmed = decoded.trim_start_matches('/');
        if trimmed.len() >= 2 && trimmed.as_bytes()[1] == b':' {
            trimmed.to_string()
        } else {
            decoded
        }
    };
    #[cfg(not(target_os = "windows"))]
    let cleaned = decoded;

    Some(PathBuf::from(cleaned))
}

fn error_response(status: StatusCode, msg: &str) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(msg.as_bytes().to_vec())
        .unwrap_or_else(|_| Response::new(Vec::new()))
}

fn is_thumb_request(uri_str: &str) -> bool {
    uri_str
        .split('?')
        .nth(1)
        .map(|q| q.split('&').any(|p| p == "thumb=1" || p == "thumb=true"))
        .unwrap_or(false)
}

fn is_image_path(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("jpg" | "jpeg" | "png" | "webp" | "bmp" | "gif")
    )
}

fn get_or_create_thumbnail(file_path: &Path, thumbs_dir: &Path) -> Option<Vec<u8>> {
    let meta = std::fs::metadata(file_path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut hasher = DefaultHasher::new();
    file_path.to_string_lossy().hash(&mut hasher);
    meta.len().hash(&mut hasher);
    mtime.hash(&mut hasher);
    let cache_path = thumbs_dir.join(format!("{:016x}.jpg", hasher.finish()));

    if let Ok(cached) = std::fs::read(&cache_path) {
        if !cached.is_empty() {
            return Some(cached);
        }
    }

    let _permit = acquire_thumb_permit();
    // Re-check cache after acquiring permit in case another worker just wrote it
    if let Ok(cached) = std::fs::read(&cache_path) {
        if !cached.is_empty() {
            return Some(cached);
        }
    }

    let img = image::open(file_path).ok()?;
    let thumb = img.thumbnail(128, 128);
    let mut out = Vec::new();
    let mut cursor = Cursor::new(&mut out);
    thumb
        .to_rgb8()
        .write_to(&mut cursor, image::ImageFormat::Jpeg)
        .ok()?;

    let _ = std::fs::create_dir_all(thumbs_dir);
    let _ = std::fs::write(&cache_path, &out);
    Some(out)
}

pub fn handle_osu_protocol(request: Request<Vec<u8>>, thumbs_dir: &Path) -> Response<Vec<u8>> {
    let uri = request.uri().to_string();
    let Some(file_path) = extract_file_path(&uri) else {
        return error_response(StatusCode::BAD_REQUEST, "Invalid osu:// path");
    };

    if is_thumb_request(&uri) && is_image_path(&file_path) {
        if let Some(thumb_bytes) = get_or_create_thumbnail(&file_path, thumbs_dir) {
            return Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "image/jpeg")
                .header(header::CONTENT_LENGTH, thumb_bytes.len().to_string())
                .header(header::CACHE_CONTROL, "public, max-age=86400")
                .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                .body(thumb_bytes)
                .unwrap_or_else(|_| Response::new(Vec::new()));
        }
    }

    let mut file = match std::fs::File::open(&file_path) {
        Ok(f) => f,
        Err(_) => return error_response(StatusCode::NOT_FOUND, "File not found"),
    };

    let file_size = match file.metadata() {
        Ok(m) => m.len(),
        Err(_) => return error_response(StatusCode::INTERNAL_SERVER_ERROR, "Metadata error"),
    };

    let mime = guess_mime(&file_path);

    // Support HTTP Range requests so <audio> seeking works smoothly
    if let Some(range_val) = request.headers().get(header::RANGE).and_then(|v| v.to_str().ok()) {
        if let Some(range_spec) = range_val.strip_prefix("bytes=") {
            let mut parts = range_spec.split('-');
            let start_str = parts.next().unwrap_or("");
            let end_str = parts.next().unwrap_or("");

            let start: u64 = start_str.parse().unwrap_or(0);
            let mut end: u64 = if end_str.is_empty() {
                // Cap single chunk to 1MB to keep streaming responsive and peak RAM low
                std::cmp::min(start.saturating_add(1024 * 1024 - 1), file_size.saturating_sub(1))
            } else {
                end_str.parse().unwrap_or(file_size.saturating_sub(1))
            };

            if start >= file_size {
                return Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{}", file_size))
                    .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                    .body(Vec::new())
                    .unwrap_or_else(|_| Response::new(Vec::new()));
            }

            if end >= file_size {
                end = file_size - 1;
            }

            let length = (end - start + 1) as usize;
            let mut buf = vec![0u8; length];
            if file.seek(SeekFrom::Start(start)).is_ok() && file.read_exact(&mut buf).is_ok() {
                return Response::builder()
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header(header::CONTENT_TYPE, mime)
                    .header(header::ACCEPT_RANGES, "bytes")
                    .header(header::CONTENT_LENGTH, length.to_string())
                    .header(
                        header::CONTENT_RANGE,
                        format!("bytes {}-{}/{}", start, end, file_size),
                    )
                    .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                    .body(buf)
                    .unwrap_or_else(|_| Response::new(Vec::new()));
            }
        }
    }

    let mut buf = Vec::with_capacity(file_size as usize);
    if file.read_to_end(&mut buf).is_err() {
        return error_response(StatusCode::INTERNAL_SERVER_ERROR, "Read error");
    }

    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, buf.len().to_string())
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*");
    if mime.starts_with("image/") {
        builder = builder.header(header::CACHE_CONTROL, "public, max-age=3600");
    }
    builder
        .body(buf)
        .unwrap_or_else(|_| Response::new(Vec::new()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn csp_allows_the_osu_protocol_for_images_and_audio() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let csp = config["app"]["security"]["csp"].as_str().unwrap();

        for directive in ["img-src", "media-src"] {
            let sources = csp
                .split(';')
                .find_map(|part| {
                    let mut tokens = part.split_whitespace();
                    (tokens.next() == Some(directive)).then(|| tokens.collect::<Vec<_>>())
                })
                .unwrap_or_else(|| panic!("Missing {directive} CSP directive"));

            assert!(
                sources.contains(&"http://osu.localhost"),
                "{directive} must allow the Windows osu protocol origin"
            );
            assert!(
                sources.contains(&"osu:"),
                "{directive} must allow the macOS and Linux osu protocol scheme"
            );
        }
    }
}

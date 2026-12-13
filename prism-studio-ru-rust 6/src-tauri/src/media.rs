// Локальное чтение и генерация изображений и видео (без дополнительных крейтов).
// Изображения: Gemini generateContent (Nano Banana / Gemini Image) + fallback OpenAI Images API.
// Видео: Gemini Interactions API (gemini-omni-1.2-flash) + fallback Vertex Express Veo GA.
use crate::api::GEMINI_HOSTS;
use crate::config::load_config;
use crate::oauth::redact_secrets;
use reqwest::Client;
use serde_json::{json, Value};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_IMAGE_BYTES: u64 = 15 * 1024 * 1024; // 15 MiB
const MAX_VIDEO_BYTES: u64 = 35 * 1024 * 1024; // 35 MiB

const GEMINI_IMAGE_MODELS: &[&str] = &[
    "gemini-3.1-flash-image-preview",
    "gemini-2.5-flash-image",
    "gemini-3-pro-image-preview",
];

const OPENAI_IMAGE_MODELS: &[&str] = &["gpt-image-2", "gpt-image-1"];

const B64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn b64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0usize;
    while i < input.len() {
        let b0 = input[i] as u32;
        let b1 = if i + 1 < input.len() { input[i + 1] as u32 } else { 0 };
        let b2 = if i + 2 < input.len() { input[i + 2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(B64_TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if i + 1 < input.len() {
            out.push(B64_TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if i + 2 < input.len() {
            out.push(B64_TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        i += 3;
    }
    out
}

fn b64_val(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    }
}

pub fn b64_decode(input: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity((input.len() * 3) / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for b in input.bytes() {
        if b == b'=' {
            break;
        }
        if b.is_ascii_whitespace() {
            continue;
        }
        let v = b64_val(b).ok_or_else(|| "Некорректный символ в base64-данных медиа".to_string())?;
        buf = (buf << 6) | (v as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Ok(out)
}

fn now_unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

pub fn default_media_dir() -> Result<PathBuf, String> {
    let base = dirs::data_local_dir()
        .or_else(dirs::config_dir)
        .ok_or_else(|| "Cannot resolve local data directory".to_string())?;
    let dir = base.join("PrismBlackRU").join("media");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

pub fn media_dir(workspace: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(ws) = workspace.filter(|p| p.is_dir()) {
        let dir = ws.join("generated");
        if fs::create_dir_all(&dir).is_ok() {
            return Ok(dir);
        }
    }
    default_media_dir()
}

pub fn default_projects_dir() -> Result<PathBuf, String> {
    let home = dirs::home_dir().ok_or_else(|| "Home directory not found".to_string())?;
    let dir = home.join("PrismProjects");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn expand_user_path(raw: &str, workspace: Option<&Path>) -> PathBuf {
    let cleaned = raw.trim().trim_matches('"').trim_matches('\'');
    if let Some(rest) = cleaned.strip_prefix("~/").or_else(|| cleaned.strip_prefix("~\\")) {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    let p = PathBuf::from(cleaned);
    if p.is_absolute() {
        p
    } else if let Some(ws) = workspace {
        ws.join(p)
    } else if let Some(home) = dirs::home_dir() {
        home.join(p)
    } else {
        p
    }
}

pub fn is_safe_user_path(path: &Path, workspace: Option<&Path>) -> bool {
    let Ok(canon) = path.canonicalize() else {
        return false;
    };
    for comp in canon.components() {
        if let Component::Normal(seg) = comp {
            let low = seg.to_string_lossy().to_ascii_lowercase();
            if matches!(low.as_str(), ".ssh" | ".gnupg" | ".aws" | "keychains") {
                return false;
            }
        }
    }
    let low_full = canon.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
    for bad in [
        "/system/",
        "/etc/",
        "/private/etc/",
        "/usr/",
        "/bin/",
        "/sbin/",
        "/dev/",
        "c:/windows/",
        "c:/program files/",
        "c:/programdata/",
    ] {
        if low_full.starts_with(bad) {
            return false;
        }
    }
    if let Some(ws) = workspace.and_then(|w| w.canonicalize().ok()) {
        if canon.starts_with(&ws) {
            return true;
        }
    }
    if let Ok(md) = default_media_dir().and_then(|d| d.canonicalize().map_err(|e| e.to_string())) {
        if canon.starts_with(&md) {
            return true;
        }
    }
    if let Some(home) = dirs::home_dir().and_then(|h| h.canonicalize().ok()) {
        if canon.starts_with(&home) {
            return true;
        }
    }
    let tmp = std::env::temp_dir().canonicalize().unwrap_or_else(|_| std::env::temp_dir());
    canon.starts_with(&tmp)
}

fn detect_media_kind(path: &Path) -> Option<(&'static str, &'static str, u64)> {
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some(("image", "image/png", MAX_IMAGE_BYTES)),
        "jpg" | "jpeg" => Some(("image", "image/jpeg", MAX_IMAGE_BYTES)),
        "webp" => Some(("image", "image/webp", MAX_IMAGE_BYTES)),
        "gif" => Some(("image", "image/gif", MAX_IMAGE_BYTES)),
        "svg" => Some(("image", "image/svg+xml", MAX_IMAGE_BYTES)),
        "mp4" | "m4v" => Some(("video", "video/mp4", MAX_VIDEO_BYTES)),
        "webm" => Some(("video", "video/webm", MAX_VIDEO_BYTES)),
        "mov" => Some(("video", "video/quicktime", MAX_VIDEO_BYTES)),
        _ => None,
    }
}

fn ext_for_mime(mime: &str, fallback: &str) -> &'static str {
    let m = mime.to_ascii_lowercase();
    if m.contains("jpeg") || m.contains("jpg") {
        "jpg"
    } else if m.contains("webp") {
        "webp"
    } else if m.contains("gif") {
        "gif"
    } else if m.contains("svg") {
        "svg"
    } else if m.contains("webm") {
        "webm"
    } else if m.contains("quicktime") || m.contains("mov") {
        "mov"
    } else if m.contains("mp4") {
        "mp4"
    } else if fallback == "mp4" {
        "mp4"
    } else {
        "png"
    }
}

pub fn read_local_media(path_str: &str, workspace: Option<&Path>) -> Result<Value, String> {
    let raw_path = expand_user_path(path_str, workspace);
    if !raw_path.is_file() {
        return Err(format!("Media file not found: {}", raw_path.display()));
    }
    if !is_safe_user_path(&raw_path, workspace) {
        return Err("Access to this file path is blocked by security policy.".to_string());
    }
    let Some((media_type, mime, max_bytes)) = detect_media_kind(&raw_path) else {
        return Err("Unsupported media format. Supported: png, jpg, webp, gif, svg, mp4, webm, mov.".to_string());
    };
    let meta = fs::metadata(&raw_path).map_err(|e| e.to_string())?;
    let size = meta.len();
    if size == 0 {
        return Err("Media file is empty.".to_string());
    }
    if size > max_bytes {
        let mb = max_bytes / (1024 * 1024);
        return Err(format!("Media file is too large for inline preview (limit: {mb} MB)."));
    }
    let bytes = fs::read(&raw_path).map_err(|e| e.to_string())?;
    let b64 = b64_encode(&bytes);
    let canon = raw_path.canonicalize().unwrap_or(raw_path);
    let filename = canon
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "media".to_string());
    Ok(json!({
        "status": 0,
        "media_type": media_type,
        "mime": mime,
        "path": canon.to_string_lossy().to_string(),
        "filename": filename,
        "size_bytes": size,
        "data_url": format!("data:{mime};base64,{b64}"),
        "stdout": format!("Preview ready: {filename}")
    }))
}

pub fn reveal_in_os(path_str: &str, workspace: Option<&Path>) -> Result<Value, String> {
    let raw_path = expand_user_path(path_str, workspace);
    if !raw_path.exists() {
        return Err(format!("Path not found: {}", raw_path.display()));
    }
    if !is_safe_user_path(&raw_path, workspace) {
        return Err("Access to this file path is blocked by security policy.".to_string());
    }
    let canon = raw_path.canonicalize().unwrap_or(raw_path);
    let s = canon.to_string_lossy().to_string();
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .args(["-R", &s])
            .spawn()
            .map_err(|e| format!("Failed to open Finder: {e}"))?;
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(format!("/select,{s}"))
            .spawn()
            .map_err(|e| format!("Failed to open Explorer: {e}"))?;
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        let parent = canon.parent().unwrap_or(&canon).to_string_lossy().to_string();
        std::process::Command::new("xdg-open")
            .arg(&parent)
            .spawn()
            .map_err(|e| format!("Failed to open file manager: {e}"))?;
    }
    Ok(json!({ "status": 0, "path": s, "stdout": format!("Revealed: {s}") }))
}

pub fn open_in_os(path_str: &str, workspace: Option<&Path>) -> Result<Value, String> {
    let raw_path = expand_user_path(path_str, workspace);
    if !raw_path.exists() {
        return Err(format!("Path not found: {}", raw_path.display()));
    }
    if !is_safe_user_path(&raw_path, workspace) {
        return Err("Access to this file path is blocked by security policy.".to_string());
    }
    let canon = raw_path.canonicalize().unwrap_or(raw_path);
    let s = canon.to_string_lossy().to_string();
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&s)
            .spawn()
            .map_err(|e| format!("Failed to open path: {e}"))?;
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("cmd")
            .args(["/C", "start", "", &s])
            .spawn()
            .map_err(|e| format!("Failed to open path: {e}"))?;
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        std::process::Command::new("xdg-open")
            .arg(&s)
            .spawn()
            .map_err(|e| format!("Failed to open path: {e}"))?;
    }
    Ok(json!({ "status": 0, "path": s, "stdout": format!("Opened: {s}") }))
}

fn resolve_gemini_media_key() -> Option<String> {
    let cfg = load_config();
    cfg.gemini_key
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| cfg.prompter_key.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()))
        .or_else(|| std::env::var("GEMINI_API_KEY").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()))
}

fn short_api_err(v: &Value) -> String {
    let raw = v
        .pointer("/error/message")
        .or_else(|| v.pointer("/error"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if raw.is_empty() {
        String::new()
    } else {
        let clipped: String = raw.chars().take(240).collect();
        format!(": {}", redact_secrets(&clipped))
    }
}

pub async fn generate_image(
    client: &Client,
    prompt: &str,
    options: &str,
    workspace: Option<&Path>,
) -> Result<Value, String> {
    let clean_prompt = prompt.trim();
    if clean_prompt.is_empty() {
        return Err("Image prompt cannot be empty.".to_string());
    }
    let aspect = serde_json::from_str::<Value>(options)
        .ok()
        .and_then(|v| v.get("aspect_ratio").or_else(|| v.get("aspectRatio")).and_then(Value::as_str).map(str::to_string))
        .filter(|s| matches!(s.as_str(), "1:1" | "16:9" | "9:16" | "4:3" | "3:4" | "3:2" | "2:3"));

    let mut last_err = String::new();
    let dir = media_dir(workspace)?;

    if let Some(key) = resolve_gemini_media_key() {
        let mut gen_cfg = json!({ "responseModalities": ["TEXT", "IMAGE"] });
        if let Some(ar) = aspect.as_deref() {
            gen_cfg["imageConfig"] = json!({ "aspectRatio": ar });
        }
        let body = json!({
            "contents": [{ "role": "user", "parts": [{ "text": clean_prompt }] }],
            "generationConfig": gen_cfg
        });

        for &model_id in GEMINI_IMAGE_MODELS {
            for &(host_label, base_url) in GEMINI_HOSTS {
                let url = format!("{base_url}/{model_id}:generateContent");
                let resp = match client
                    .post(&url)
                    .header("x-goog-api-key", &key)
                    .timeout(Duration::from_secs(75))
                    .json(&body)
                    .send()
                    .await
                {
                    Ok(r) => r,
                    Err(e) => {
                        last_err = format!("Network error ({host_label}): {}", redact_secrets(&e.to_string()));
                        continue;
                    }
                };
                let status = resp.status().as_u16();
                let raw_txt = resp.text().await.unwrap_or_default();
                let v: Value = serde_json::from_str(&raw_txt).unwrap_or(Value::Null);
                if !(200..300).contains(&status) {
                    last_err = format!("Gemini image ({model_id} · {host_label}) HTTP {status}{}", short_api_err(&v));
                    if matches!(status, 401 | 403 | 404 | 429 | 500 | 502 | 503) {
                        continue;
                    }
                    break;
                }
                if let Some(parts) = v.pointer("/candidates/0/content/parts").and_then(Value::as_array) {
                    let mut caption_parts: Vec<String> = Vec::new();
                    let mut found_img: Option<(String, String)> = None;
                    for p in parts {
                        if p.get("thought").and_then(Value::as_bool) == Some(true) {
                            continue;
                        }
                        if let Some(t) = p.get("text").and_then(Value::as_str) {
                            if !t.trim().is_empty() {
                                caption_parts.push(t.trim().to_string());
                            }
                        }
                        let inl = p.get("inlineData").or_else(|| p.get("inline_data"));
                        if let Some(obj) = inl {
                            let mime = obj
                                .get("mimeType")
                                .or_else(|| obj.get("mime_type"))
                                .and_then(Value::as_str)
                                .unwrap_or("image/png");
                            if let Some(data) = obj.get("data").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                                found_img = Some((mime.to_string(), data.to_string()));
                            }
                        }
                    }
                    if let Some((mime, b64)) = found_img {
                        let bytes = b64_decode(&b64)?;
                        let ext = ext_for_mime(&mime, "png");
                        let filename = format!("prism_img_{}.{ext}", now_unix_ms());
                        let out_path = dir.join(&filename);
                        fs::write(&out_path, &bytes).map_err(|e| e.to_string())?;
                        let caption = caption_parts.join("\n");
                        let clean_b64 = b64_encode(&bytes);
                        return Ok(json!({
                            "status": 0,
                            "media_type": "image",
                            "mime": mime,
                            "path": out_path.to_string_lossy().to_string(),
                            "filename": filename,
                            "size_bytes": bytes.len(),
                            "data_url": format!("data:{mime};base64,{clean_b64}"),
                            "caption": caption,
                            "model": model_id,
                            "stdout": format!("Saved image: {}", out_path.display())
                        }));
                    }
                }
                last_err = format!("Model {model_id} returned no image payload.");
            }
        }
    }

    let cfg = load_config();
    if let Some(okey) = cfg.openai_key.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        for &omodel in OPENAI_IMAGE_MODELS {
            let body = json!({
                "model": omodel,
                "prompt": clean_prompt,
                "n": 1
            });
            let resp = match client
                .post("https://api.openai.com/v1/images/generations")
                .bearer_auth(&okey)
                .timeout(Duration::from_secs(75))
                .json(&body)
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    last_err = format!("OpenAI image network error: {}", redact_secrets(&e.to_string()));
                    continue;
                }
            };
            let status = resp.status().as_u16();
            let raw_txt = resp.text().await.unwrap_or_default();
            let v: Value = serde_json::from_str(&raw_txt).unwrap_or(Value::Null);
            if !(200..300).contains(&status) {
                last_err = format!("OpenAI image ({omodel}) HTTP {status}{}", short_api_err(&v));
                continue;
            }
            if let Some(b64) = v.pointer("/data/0/b64_json").and_then(Value::as_str) {
                let bytes = b64_decode(b64)?;
                let filename = format!("prism_img_{}.png", now_unix_ms());
                let out_path = dir.join(&filename);
                fs::write(&out_path, &bytes).map_err(|e| e.to_string())?;
                let caption = v
                    .pointer("/data/0/revised_prompt")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let clean_b64 = b64_encode(&bytes);
                return Ok(json!({
                    "status": 0,
                    "media_type": "image",
                    "mime": "image/png",
                    "path": out_path.to_string_lossy().to_string(),
                    "filename": filename,
                    "size_bytes": bytes.len(),
                    "data_url": format!("data:image/png;base64,{clean_b64}"),
                    "caption": caption,
                    "model": omodel,
                    "stdout": format!("Saved image: {}", out_path.display())
                }));
            }
        }
    }

    if last_err.is_empty() {
        Err("To generate images directly, add a Gemini API key (via the ✨ button or Settings → Providers) or an OpenAI API key. You can also ask the agent to render SVG/PNG charts locally via Python and preview them here.".to_string())
    } else {
        Err(last_err)
    }
}

fn extract_interaction_video(v: &Value) -> (Option<(String, String)>, Option<(String, String)>, String) {
    let mut inline_vid: Option<(String, String)> = None;
    let mut uri_vid: Option<(String, String)> = None;
    let mut text_parts: Vec<String> = Vec::new();
    if let Some(steps) = v.get("steps").and_then(Value::as_array) {
        for step in steps {
            if step.get("type").and_then(Value::as_str) != Some("model_output") {
                continue;
            }
            if let Some(items) = step.get("content").and_then(Value::as_array) {
                for it in items {
                    let kind = it.get("type").and_then(Value::as_str).unwrap_or("");
                    if kind == "text" {
                        if let Some(t) = it.get("text").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
                            text_parts.push(t.trim().to_string());
                        }
                    } else if kind == "video" {
                        let mime = it
                            .get("mime_type")
                            .or_else(|| it.get("mimeType"))
                            .and_then(Value::as_str)
                            .unwrap_or("video/mp4")
                            .to_string();
                        if let Some(d) = it.get("data").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                            inline_vid = Some((mime, d.to_string()));
                        } else if let Some(u) = it.get("uri").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                            uri_vid = Some((mime, u.to_string()));
                        }
                    }
                }
            }
        }
    }
    (inline_vid, uri_vid, text_parts.join("\n"))
}

pub async fn generate_video(
    client: &Client,
    prompt: &str,
    _options: &str,
    workspace: Option<&Path>,
) -> Result<Value, String> {
    let clean_prompt = prompt.trim();
    if clean_prompt.is_empty() {
        return Err("Video prompt cannot be empty.".to_string());
    }
    let Some(key) = resolve_gemini_media_key() else {
        return Err("To generate AI videos, add a Gemini API key with video access (Gemini Omni 1.2 Flash on Paid Tier 1) in Settings → Providers. You can also ask the agent to render local MP4 animations with Python/FFmpeg and preview them inline.".to_string());
    };
    let dir = media_dir(workspace)?;

    let url = "https://generativelanguage.googleapis.com/v1beta/interactions";
    let body = json!({
        "model": "gemini-omni-1.2-flash",
        "input": clean_prompt
    });
    let resp = client
        .post(url)
        .header("x-goog-api-key", &key)
        .timeout(Duration::from_secs(180))
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("Video API network error: {}", redact_secrets(&e.to_string())))?;

    let status = resp.status().as_u16();
    let raw_txt = resp.text().await.unwrap_or_default();
    let mut v: Value = serde_json::from_str(&raw_txt).unwrap_or(Value::Null);
    if !(200..300).contains(&status) {
        return Err(format!(
            "Gemini video API (gemini-omni-1.2-flash) returned HTTP {status}{}. (AI video generation requires a Paid Tier 1 Gemini API key; local MP4/WebM files generated with FFmpeg still preview inline.)",
            short_api_err(&v)
        ));
    }

    if let Some(inter_id) = v.get("id").and_then(Value::as_str).map(str::to_string) {
        let mut polls = 0u8;
        while v.get("status").and_then(Value::as_str) == Some("in_progress") && polls < 30 {
            polls += 1;
            tokio::time::sleep(Duration::from_secs(5)).await;
            let poll_url = format!("{url}/{inter_id}");
            if let Ok(pr) = client.get(&poll_url).header("x-goog-api-key", &key).timeout(Duration::from_secs(60)).send().await {
                if pr.status().is_success() {
                    if let Ok(pt) = pr.text().await {
                        if let Ok(pv) = serde_json::from_str::<Value>(&pt) {
                            v = pv;
                        }
                    }
                }
            }
        }
    }

    let (inline_vid, uri_vid, caption) = extract_interaction_video(&v);
    let (mime, bytes) = if let Some((m, b64)) = inline_vid {
        (m, b64_decode(&b64)?)
    } else if let Some((m, dl_uri)) = uri_vid {
        let dr = client
            .get(&dl_uri)
            .header("x-goog-api-key", &key)
            .timeout(Duration::from_secs(120))
            .send()
            .await
            .map_err(|e| format!("Video download error: {}", redact_secrets(&e.to_string())))?;
        if !dr.status().is_success() {
            return Err(format!("Failed to download generated video (HTTP {}).", dr.status().as_u16()));
        }
        let raw_b = dr.bytes().await.map_err(|e| e.to_string())?.to_vec();
        (m, raw_b)
    } else {
        return Err("Video API finished without returning video bytes.".to_string());
    };

    let ext = ext_for_mime(&mime, "mp4");
    let filename = format!("prism_vid_{}.{ext}", now_unix_ms());
    let out_path = dir.join(&filename);
    fs::write(&out_path, &bytes).map_err(|e| e.to_string())?;
    let data_url = if (bytes.len() as u64) <= MAX_VIDEO_BYTES {
        format!("data:{mime};base64,{}", b64_encode(&bytes))
    } else {
        String::new()
    };
    Ok(json!({
        "status": 0,
        "media_type": "video",
        "mime": mime,
        "path": out_path.to_string_lossy().to_string(),
        "filename": filename,
        "size_bytes": bytes.len(),
        "data_url": data_url,
        "caption": caption,
        "model": "gemini-omni-1.2-flash",
        "stdout": format!("Saved video: {}", out_path.display())
    }))
}

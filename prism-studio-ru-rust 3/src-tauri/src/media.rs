// Локальное чтение и генерация изображений и видео (без дополнительных крейтов).
// Изображения: Gemini generateContent (Nano Banana / Gemini Image) + fallback OpenAI Images API.
// Видео: Gemini Interactions API (gemini-omni-1.2-flash) + fallback Vertex Express Veo GA.
use crate::api::GEMINI_HOSTS;
use crate::config::load_config;
use crate::oauth::redact_secrets;
use reqwest::Client;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_IMAGE_BYTES: u64 = 15 * 1024 * 1024; // 15 MiB
const MAX_VIDEO_BYTES: u64 = 35 * 1024 * 1024; // 35 MiB
const MAX_AUDIO_BYTES: u64 = 30 * 1024 * 1024; // 30 MiB
const MAX_TEXT_PREVIEW_BYTES: u64 = 192 * 1024; // 192 KiB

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
        let def_proj = home.join("PrismProjects");
        let cand = def_proj.join(&p);
        if cand.exists() {
            return cand;
        }
        home.join(p)
    } else {
        p
    }
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode_utf8(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                let val = (hi << 4) | lo;
                if val != 0 {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

pub fn normalize_raw_file_ref(raw: &str) -> String {
    let mut s = raw.trim();
    if s.starts_with('<') && s.ends_with('>') && s.len() >= 2 {
        s = &s[1..s.len() - 1];
    }
    s = s.trim().trim_matches('"').trim_matches('\'');
    if let Some(rest) = s.strip_prefix("file://localhost/") {
        let decoded = percent_decode_utf8(rest);
        if decoded.len() >= 2 && decoded.as_bytes()[1] == b':' {
            return decoded;
        }
        return format!("/{decoded}");
    }
    if let Some(rest) = s.strip_prefix("file:///") {
        let decoded = percent_decode_utf8(rest);
        if decoded.len() >= 2 && decoded.as_bytes()[1] == b':' {
            return decoded;
        }
        return format!("/{decoded}");
    }
    if let Some(rest) = s.strip_prefix("file://") {
        return percent_decode_utf8(rest);
    }
    percent_decode_utf8(s)
}

fn strip_line_col_suffix(raw: &str) -> Option<&str> {
    let (prefix, last) = raw.rsplit_once(':')?;
    if prefix.len() <= 1 || last.is_empty() || !last.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if let Some((prefix2, prev)) = prefix.rsplit_once(':') {
        if prefix2.len() > 1 && !prev.is_empty() && prev.bytes().all(|b| b.is_ascii_digit()) {
            return Some(prefix2);
        }
    }
    Some(prefix)
}

fn is_single_folder_name(name: &str) -> bool {
    let n = name.trim();
    !n.is_empty()
        && n != "."
        && n != ".."
        && !n.contains('/')
        && !n.contains('\\')
        && !n.contains('\0')
        && !n.contains(':')
}

fn display_short_path(canon: &Path) -> String {
    let norm = canon.to_string_lossy().replace('\\', "/");
    let clean = norm.strip_prefix("//?/").unwrap_or(&norm);
    if let Some(home) = dirs::home_dir().and_then(|h| h.canonicalize().ok()) {
        let h_norm = home.to_string_lossy().replace('\\', "/");
        let h_clean = h_norm.strip_prefix("//?/").unwrap_or(&h_norm).trim_end_matches('/');
        if let Some(rest) = clean.strip_prefix(h_clean) {
            if rest.is_empty() {
                return "~".to_string();
            }
            if rest.starts_with('/') {
                return format!("~{rest}");
            }
        }
    }
    clean.to_string()
}

fn should_skip_scan_dir(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.starts_with('.') {
        return true;
    }
    matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "node_modules"
            | "target"
            | "dist"
            | "build"
            | "out"
            | "__pycache__"
            | "venv"
            | "library"
            | "applications"
            | "movies"
            | "music"
            | "pictures"
            | "photos library.photoslibrary"
            | "system"
            | "windows"
            | "appdata"
            | "program files"
            | "program files (x86)"
            | "programdata"
            | "pods"
            | "deriveddata"
            | "go"
            | "cargo"
            | "rustup"
    )
}

fn is_generic_filename(low_name: &str) -> bool {
    matches!(
        low_name,
        "readme.md"
            | "license"
            | "license.md"
            | "index.html"
            | "index.js"
            | "index.ts"
            | "main.rs"
            | "main.py"
            | "main.js"
            | "main.ts"
            | "app.js"
            | "app.ts"
            | "app.tsx"
            | "style.css"
            | "styles.css"
            | "package.json"
            | "package-lock.json"
            | "cargo.toml"
            | "cargo.lock"
            | "tsconfig.json"
            | "dockerfile"
            | "makefile"
    )
}

fn path_mtime_secs(p: &Path) -> u64 {
    fs::metadata(p)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn find_file_bounded(rel_raw: &str, roots: &[PathBuf], workspace: Option<&Path>) -> Option<PathBuf> {
    const MAX_VISITED: usize = 2400;
    let norm = rel_raw.replace('\\', "/");
    let segs: Vec<String> = norm
        .split('/')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
        .map(|s| s.to_ascii_lowercase())
        .collect();
    if segs.is_empty() {
        return None;
    }
    let want_name = segs.last()?.as_str();
    let suffix_pat = if segs.len() >= 2 {
        Some(format!("/{}", segs.join("/")))
    } else {
        None
    };
    let allow_name_only = want_name.len() >= 4
        && want_name.contains('.')
        && !is_generic_filename(want_name);

    let home_canon = dirs::home_dir().and_then(|h| h.canonicalize().ok());
    let mut queue: VecDeque<(PathBuf, u8, u8)> = VecDeque::new();
    let mut seen_dirs: Vec<PathBuf> = Vec::new();
    for root in roots {
        if !root.is_dir() {
            continue;
        }
        let canon = root.canonicalize().unwrap_or_else(|_| root.clone());
        if seen_dirs.iter().any(|d| d == &canon) {
            continue;
        }
        let max_depth = if home_canon.as_ref().map(|h| h == &canon).unwrap_or(false) {
            1
        } else {
            3
        };
        seen_dirs.push(canon.clone());
        queue.push_back((canon, 0, max_depth));
    }

    let mut visited: usize = 0;
    let mut best_suffix: Option<(u64, PathBuf)> = None;
    let mut best_name: Option<(u64, PathBuf)> = None;

    while let Some((dir, depth, max_depth)) = queue.pop_front() {
        if visited >= MAX_VISITED {
            break;
        }
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry_res in rd {
            visited += 1;
            if visited > MAX_VISITED {
                break;
            }
            let Ok(entry) = entry_res else {
                continue;
            };
            let Ok(ftype) = entry.file_type() else {
                continue;
            };
            if ftype.is_symlink() {
                continue;
            }
            let fname = entry.file_name().to_string_lossy().to_string();
            let fname_low = fname.to_ascii_lowercase();
            let full = entry.path();
            if fname_low == want_name && is_safe_user_path(&full, workspace) {
                let full_low = full.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
                let mtime = path_mtime_secs(&full);
                if let Some(ref suf) = suffix_pat {
                    if full_low.ends_with(suf.as_str()) {
                        if best_suffix.as_ref().map(|(t, _)| mtime >= *t).unwrap_or(true) {
                            best_suffix = Some((mtime, full.clone()));
                        }
                    } else if allow_name_only
                        && best_name.as_ref().map(|(t, _)| mtime >= *t).unwrap_or(true)
                    {
                        best_name = Some((mtime, full.clone()));
                    }
                } else if best_suffix.as_ref().map(|(t, _)| mtime >= *t).unwrap_or(true) {
                    best_suffix = Some((mtime, full.clone()));
                }
            }
            if ftype.is_dir() && depth < max_depth && !should_skip_scan_dir(&fname) {
                queue.push_back((full, depth + 1, max_depth));
            }
        }
    }

    best_suffix
        .or(best_name)
        .map(|(_, p)| p.canonicalize().unwrap_or(p))
}

fn detect_text_preview_lang(path: &Path) -> Option<&'static str> {
    let fname = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    if fname == ".env"
        || fname.starts_with(".env.")
        || matches!(
            fname.as_str(),
            "id_rsa" | "id_ed25519" | "id_dsa" | "id_ecdsa" | "credentials.json" | "secrets.json"
        )
        || fname.ends_with(".pem")
        || fname.ends_with(".key")
        || fname.ends_with(".p12")
        || fname.ends_with(".pfx")
    {
        return None;
    }
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    match ext.as_str() {
        "lua" => Some("lua"),
        "luau" => Some("luau"),
        "rs" => Some("rust"),
        "py" => Some("python"),
        "js" | "mjs" | "cjs" => Some("js"),
        "jsx" => Some("jsx"),
        "ts" => Some("ts"),
        "tsx" => Some("tsx"),
        "json" | "jsonc" => Some("json"),
        "html" | "htm" => Some("html"),
        "css" => Some("css"),
        "scss" | "less" => Some("scss"),
        "xml" | "rbxlx" | "rbxmx" | "plist" => Some("xml"),
        "toml" => Some("toml"),
        "yaml" | "yml" => Some("yaml"),
        "ini" | "cfg" | "conf" => Some("ini"),
        "csv" | "tsv" => Some("csv"),
        "sh" | "bash" | "zsh" | "fish" | "command" => Some("bash"),
        "bat" | "cmd" | "ps1" => Some("bash"),
        "sql" => Some("sql"),
        "c" | "h" => Some("c"),
        "cpp" | "hpp" | "cc" => Some("cpp"),
        "cs" => Some("cs"),
        "java" => Some("java"),
        "kt" => Some("kotlin"),
        "swift" => Some("swift"),
        "go" => Some("go"),
        "rb" => Some("ruby"),
        "php" => Some("php"),
        "md" | "markdown" => Some("md"),
        "txt" | "log" => Some("text"),
        _ => None,
    }
}

pub fn read_local_text_preview(
    raw: &str,
    workspace: Option<&Path>,
    base_dirs: &[String],
    project_names: &[String],
) -> Result<Value, String> {
    let canon = resolve_user_file(raw, workspace, base_dirs, project_names)?;
    if !canon.is_file() {
        return Err("Предпросмотр доступен только для файлов.".to_string());
    }
    if !is_safe_user_path(&canon, workspace) {
        return Err("Доступ к этому пути запрещён политикой безопасности.".to_string());
    }
    let Some(lang) = detect_text_preview_lang(&canon) else {
        return Err("Текстовый предпросмотр для этого формата недоступен.".to_string());
    };
    let total_bytes = fs::metadata(&canon).map(|m| m.len()).unwrap_or(0);
    let mut buf = Vec::new();
    let file = fs::File::open(&canon).map_err(|e| format!("Не удалось открыть файл: {e}"))?;
    file.take(MAX_TEXT_PREVIEW_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("Не удалось прочитать файл: {e}"))?;
    let truncated = (buf.len() as u64) > MAX_TEXT_PREVIEW_BYTES;
    if truncated {
        buf.truncate(MAX_TEXT_PREVIEW_BYTES as usize);
    }
    if buf.contains(&0) {
        return Err("Файл бинарный — откройте его в родном приложении.".to_string());
    }
    let content = String::from_utf8_lossy(&buf).into_owned();
    let line_count = content.lines().count();
    let filename = canon
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    Ok(json!({
        "ok": true,
        "path": canon.to_string_lossy().to_string(),
        "display_path": display_short_path(&canon),
        "filename": filename,
        "lang": lang,
        "content": content,
        "truncated": truncated,
        "total_bytes": total_bytes,
        "shown_bytes": buf.len(),
        "line_count": line_count
    }))
}

fn unique_dest_path(dir: &Path, filename: &str, is_dir: bool) -> PathBuf {
    let clean: String = filename
        .trim()
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | '\0') { '_' } else { c })
        .collect();
    let base_name = if clean.is_empty() || clean == "." || clean == ".." {
        "file".to_string()
    } else {
        clean
    };
    let first = dir.join(&base_name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = if is_dir {
        (base_name.as_str(), "")
    } else if let Some(dot) = base_name.rfind('.') {
        if dot > 0 && dot + 1 < base_name.len() {
            (&base_name[..dot], &base_name[dot..])
        } else {
            (base_name.as_str(), "")
        }
    } else {
        (base_name.as_str(), "")
    };
    for idx in 2..=999u32 {
        let cand = dir.join(format!("{stem} ({idx}){ext}"));
        if !cand.exists() {
            return cand;
        }
    }
    dir.join(format!("{stem}_{}{ext}", now_unix_ms()))
}

pub fn copy_to_downloads(
    raw: &str,
    workspace: Option<&Path>,
    base_dirs: &[String],
    project_names: &[String],
) -> Result<Value, String> {
    let src = resolve_user_file(raw, workspace, base_dirs, project_names)?;
    let dl_dir = dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
        .ok_or_else(|| "Не удалось определить папку «Загрузки».".to_string())?;
    fs::create_dir_all(&dl_dir).map_err(|e| format!("Не удалось создать папку «Загрузки»: {e}"))?;
    let is_dir = src.is_dir();
    let default_name = src
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "file".to_string());

    let src_canon = src.canonicalize().unwrap_or_else(|_| src.clone());
    let dl_canon = dl_dir.canonicalize().unwrap_or_else(|_| dl_dir.clone());
    if src_canon.parent().map(|p| p == dl_canon).unwrap_or(false) {
        let size_bytes = if is_dir {
            0
        } else {
            fs::metadata(&src_canon).map(|m| m.len()).unwrap_or(0)
        };
        return Ok(json!({
            "ok": true,
            "saved": true,
            "already_in_downloads": true,
            "path": src_canon.to_string_lossy().to_string(),
            "display_path": display_short_path(&src_canon),
            "filename": default_name,
            "size_bytes": size_bytes
        }));
    }

    let dest = unique_dest_path(&dl_canon, &default_name, is_dir);
    let copied = copy_resolved_to(&src_canon, &dest)?;
    let dest_canon = dest.canonicalize().unwrap_or(dest);
    let dest_name = dest_canon
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or(default_name);
    Ok(json!({
        "ok": true,
        "saved": true,
        "already_in_downloads": false,
        "path": dest_canon.to_string_lossy().to_string(),
        "display_path": display_short_path(&dest_canon),
        "filename": dest_name,
        "size_bytes": copied
    }))
}

pub fn open_external_url(raw_url: &str) -> Result<Value, String> {
    let url = raw_url.trim();
    let low = url.to_ascii_lowercase();
    if url.is_empty()
        || url.len() > 4096
        || !(low.starts_with("http://") || low.starts_with("https://"))
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("Поддерживаются только корректные ссылки http:// и https://.".to_string());
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(url)
            .spawn()
            .map_err(|e| format!("Не удалось открыть ссылку: {e}"))?;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("powershell.exe")
            .env("PRISM_URL", url)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Process -FilePath $env:PRISM_URL",
            ])
            .creation_flags(0x0800_0000)
            .spawn()
            .map_err(|e| format!("Не удалось открыть ссылку: {e}"))?;
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        std::process::Command::new("xdg-open")
            .arg(url)
            .spawn()
            .map_err(|e| format!("Не удалось открыть ссылку: {e}"))?;
    }
    Ok(json!({ "ok": true, "url": url }))
}

fn push_unique_dir(bases: &mut Vec<PathBuf>, dir: PathBuf) {
    if !dir.is_dir() {
        return;
    }
    let key = dir.canonicalize().unwrap_or(dir);
    if !bases.iter().any(|b| b == &key) {
        bases.push(key);
    }
}

pub fn resolve_user_file(
    raw: &str,
    workspace: Option<&Path>,
    base_dirs: &[String],
    project_names: &[String],
) -> Result<PathBuf, String> {
    let cleaned = normalize_raw_file_ref(raw);
    if cleaned.is_empty() || cleaned.contains('\0') {
        return Err("Пустой или некорректный путь к файлу.".to_string());
    }
    let mut variants: Vec<String> = vec![cleaned.clone()];
    if let Some(stripped) = strip_line_col_suffix(&cleaned) {
        variants.push(stripped.to_string());
    }

    let mut bases: Vec<PathBuf> = Vec::new();
    if let Some(ws) = workspace {
        push_unique_dir(&mut bases, ws.to_path_buf());
    }
    let home_opt = dirs::home_dir();
    for raw_base in base_dirs.iter().take(16) {
        let b = normalize_raw_file_ref(raw_base);
        if b.is_empty() {
            continue;
        }
        let pb = if let Some(rest) = b.strip_prefix("~/").or_else(|| b.strip_prefix("~\\")) {
            match home_opt {
                Some(ref h) => h.join(rest),
                None => continue,
            }
        } else {
            PathBuf::from(&b)
        };
        if pb.is_absolute() && is_safe_user_path(&pb, workspace) {
            push_unique_dir(&mut bases, pb);
        }
    }
    if let Some(ref home) = home_opt {
        push_unique_dir(&mut bases, home.join("PrismProjects"));
        let roots = [
            home.clone(),
            home.join("Desktop"),
            home.join("Documents"),
            home.join("Downloads"),
            home.join("Projects"),
            home.join("PrismProjects"),
            home.join("Developer"),
        ];
        for raw_name in project_names.iter().take(16) {
            let name = raw_name.trim();
            if !is_single_folder_name(name) {
                continue;
            }
            for r in &roots {
                let cand = r.join(name);
                if cand.is_dir() && is_safe_user_path(&cand, workspace) {
                    push_unique_dir(&mut bases, cand);
                }
            }
        }
        for r in &roots {
            if r != home {
                push_unique_dir(&mut bases, r.clone());
            }
        }
        if let Ok(md) = default_media_dir() {
            push_unique_dir(&mut bases, md);
        }
        push_unique_dir(&mut bases, home.clone());
    }

    let mut saw_blocked = false;
    for var in &variants {
        if let Some(rest) = var.strip_prefix("~/").or_else(|| var.strip_prefix("~\\")) {
            if let Some(ref home) = home_opt {
                let cand = home.join(rest);
                if cand.exists() {
                    if is_safe_user_path(&cand, workspace) {
                        return Ok(cand.canonicalize().unwrap_or(cand));
                    }
                    saw_blocked = true;
                }
            }
            continue;
        }
        let p = PathBuf::from(var);
        if p.is_absolute() {
            if p.exists() {
                if is_safe_user_path(&p, workspace) {
                    return Ok(p.canonicalize().unwrap_or(p));
                }
                saw_blocked = true;
            }
            continue;
        }
        let mut rel = var.as_str();
        while let Some(next) = rel.strip_prefix("./").or_else(|| rel.strip_prefix(".\\")) {
            rel = next;
        }
        for base in &bases {
            let cand = base.join(rel);
            if cand.exists() {
                if is_safe_user_path(&cand, workspace) {
                    return Ok(cand.canonicalize().unwrap_or(cand));
                }
                saw_blocked = true;
            }
        }
    }
    if !saw_blocked {
        for var in &variants {
            let p = PathBuf::from(var);
            if var.starts_with("~/") || var.starts_with("~\\") || p.is_absolute() {
                continue;
            }
            if let Some(found) = find_file_bounded(var, &bases, workspace) {
                return Ok(found);
            }
        }
    }
    if saw_blocked {
        return Err("Доступ к этому пути запрещён политикой безопасности.".to_string());
    }
    Err(format!("Файл не найден: {cleaned}"))
}

pub fn read_local_media_with_hints(
    path_str: &str,
    workspace: Option<&Path>,
    base_dirs: &[String],
    project_names: &[String],
) -> Result<Value, String> {
    let resolved = resolve_user_file(path_str, workspace, base_dirs, project_names)?;
    read_local_media(&resolved.to_string_lossy(), workspace)
}

pub fn stat_local_files(
    paths: &[String],
    workspace: Option<&Path>,
    base_dirs: &[String],
    project_names: &[String],
) -> Value {
    let mut items = Vec::new();
    for raw in paths.iter().take(32) {
        let cleaned = normalize_raw_file_ref(raw);
        let fallback_name = Path::new(&cleaned)
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| cleaned.clone());
        let fallback_ext = Path::new(&cleaned)
            .extension()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        match resolve_user_file(raw, workspace, base_dirs, project_names) {
            Ok(canon) => {
                let meta = fs::metadata(&canon).ok();
                let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
                let size_bytes = if is_dir {
                    0
                } else {
                    meta.as_ref().map(|m| m.len()).unwrap_or(0)
                };
                let filename = canon
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or(fallback_name);
                let ext = canon
                    .extension()
                    .map(|s| s.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or(fallback_ext);
                let media_type = if is_dir {
                    None
                } else {
                    detect_media_kind(&canon).map(|(k, _, _)| k)
                };
                let text_preview = !is_dir && media_type.is_none() && detect_text_preview_lang(&canon).is_some();
                items.push(json!({
                    "raw": raw,
                    "exists": true,
                    "is_dir": is_dir,
                    "path": canon.to_string_lossy().to_string(),
                    "display_path": display_short_path(&canon),
                    "filename": filename,
                    "ext": ext,
                    "size_bytes": size_bytes,
                    "media_type": media_type,
                    "text_preview": text_preview
                }));
            }
            Err(_) => {
                items.push(json!({
                    "raw": raw,
                    "exists": false,
                    "is_dir": false,
                    "path": Value::Null,
                    "display_path": cleaned,
                    "filename": fallback_name,
                    "ext": fallback_ext,
                    "size_bytes": 0,
                    "media_type": Value::Null
                }));
            }
        }
    }
    json!({ "items": items })
}

fn copy_dir_recursive(src: &Path, dst: &Path, depth: u8) -> Result<u64, String> {
    if depth > 24 {
        return Err("Слишком глубокая вложенность папок при копировании.".to_string());
    }
    fs::create_dir_all(dst).map_err(|e| format!("Не удалось создать папку: {e}"))?;
    let mut total: u64 = 0;
    let entries = fs::read_dir(src).map_err(|e| format!("Не удалось прочитать папку: {e}"))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Ошибка чтения элемента папки: {e}"))?;
        let ftype = entry.file_type().map_err(|e| format!("Ошибка типа файла: {e}"))?;
        if ftype.is_symlink() {
            continue;
        }
        let target = dst.join(entry.file_name());
        if ftype.is_dir() {
            total = total.saturating_add(copy_dir_recursive(&entry.path(), &target, depth + 1)?);
        } else if ftype.is_file() {
            let n = fs::copy(entry.path(), &target).map_err(|e| format!("Не удалось скопировать файл: {e}"))?;
            total = total.saturating_add(n);
        }
    }
    Ok(total)
}

pub fn copy_resolved_to(src: &Path, dst: &Path) -> Result<u64, String> {
    let src_canon = src.canonicalize().unwrap_or_else(|_| src.to_path_buf());
    if src_canon.is_file() {
        if let Some(parent) = dst.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| format!("Не удалось создать папку назначения: {e}"))?;
            }
        }
        if dst.exists() {
            if let Ok(dst_canon) = dst.canonicalize() {
                if dst_canon == src_canon {
                    return Ok(fs::metadata(&src_canon).map(|m| m.len()).unwrap_or(0));
                }
            }
        }
        fs::copy(&src_canon, dst).map_err(|e| format!("Не удалось сохранить файл: {e}"))
    } else if src_canon.is_dir() {
        if let Some(parent) = dst.parent().and_then(|p| p.canonicalize().ok()) {
            if parent.starts_with(&src_canon) {
                return Err("Нельзя скопировать папку внутрь самой себя.".to_string());
            }
        }
        copy_dir_recursive(&src_canon, dst, 0)
    } else {
        Err("Исходный файл недоступен.".to_string())
    }
}

pub fn is_safe_user_path(path: &Path, workspace: Option<&Path>) -> bool {
    let Ok(canon) = path.canonicalize() else {
        return false;
    };
    for comp in canon.components() {
        if let Component::Normal(seg) = comp {
            let low = seg.to_string_lossy().to_ascii_lowercase();
            let is_secret_env = (low == ".env" || low.starts_with(".env."))
                && !matches!(low.as_str(), ".env.example" | ".env.sample" | ".env.template");
            if is_secret_env
                || matches!(
                    low.as_str(),
                    ".ssh"
                        | ".gnupg"
                        | ".aws"
                        | "keychains"
                        | ".codex"
                        | ".claude"
                        | ".gemini"
                        | ".kube"
                        | ".docker"
                        | ".npmrc"
                        | ".netrc"
                        | ".git-credentials"
                        | ".pypirc"
                )
            {
                return false;
            }
        }
    }
    let low_full = canon.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
    if low_full.contains("/prismblackru/") && !low_full.contains("/prismblackru/media/") {
        return false;
    }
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
        "wav" => Some(("audio", "audio/wav", MAX_AUDIO_BYTES)),
        "mp3" => Some(("audio", "audio/mpeg", MAX_AUDIO_BYTES)),
        "ogg" | "oga" => Some(("audio", "audio/ogg", MAX_AUDIO_BYTES)),
        "m4a" | "mp4a" => Some(("audio", "audio/mp4", MAX_AUDIO_BYTES)),
        "flac" => Some(("audio", "audio/flac", MAX_AUDIO_BYTES)),
        "aac" => Some(("audio", "audio/aac", MAX_AUDIO_BYTES)),
        "opus" => Some(("audio", "audio/opus", MAX_AUDIO_BYTES)),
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
        return Err("Неподдерживаемый формат предпросмотра. Поддерживаются: png, jpg, webp, gif, svg, mp4, webm, mov, wav, mp3, ogg, m4a, flac, aac, opus.".to_string());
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
        use std::os::windows::process::CommandExt;
        std::process::Command::new("powershell.exe")
            .env("PRISM_OPEN_PATH", &s)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Process -FilePath $env:PRISM_OPEN_PATH",
            ])
            .creation_flags(0x0800_0000)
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

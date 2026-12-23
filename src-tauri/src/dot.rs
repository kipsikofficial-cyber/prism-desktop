use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use reqwest::Client;
use serde_json::{json, Value};
use tokio::process::Command as TokioCommand;
use tokio::time::timeout;

use crate::{config, models, oauth};

const MAX_STATE_BYTES: usize = 2 * 1024 * 1024;
const MAX_TTS_INPUT_CHARS: usize = 2000;
const MAX_DOT_PROBE_BYTES: u64 = 128 * 1024;
const MAX_DOT_NAME_CHARS: usize = 32;

fn sanitize_detected_dot_name(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '`'))
        .trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | '{' | '}' | '[' | ']')) {
        return None;
    }
    let collapsed = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() || collapsed.chars().count() > MAX_DOT_NAME_CHARS {
        return None;
    }
    let low = collapsed.to_ascii_lowercase();
    if low.contains("http://") || low.contains("https://") {
        return None;
    }
    if matches!(
        low.as_str(),
        "dot" | "chatgpt" | "openai" | "codex" | "assistant" | "default" | "none" | "null"
    ) {
        return None;
    }
    Some(collapsed)
}

fn strip_toml_inline_comment(val: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (idx, ch) in val.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && in_double {
            escaped = true;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
        } else if ch == '\'' && !in_double {
            in_single = !in_single;
        } else if ch == '#' && !in_single && !in_double {
            return &val[..idx];
        }
    }
    val
}

fn probe_toml_dot_name(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_DOT_PROBE_BYTES {
        return None;
    }
    let content = fs::read_to_string(path).ok()?;
    let mut section = String::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && !line.starts_with("[[") {
            if let Some(end_idx) = line.find(']') {
                section = line[1..end_idx].trim().to_ascii_lowercase();
            }
            continue;
        }
        let Some((k_raw, v_raw)) = line.split_once('=') else {
            continue;
        };
        let key = k_raw.trim().to_ascii_lowercase();
        let in_dot_sec = matches!(
            section.as_str(),
            "dot" | "dots" | "companion" | "features.dot" | "assistant.dot"
        );
        let key_matches = matches!(
            key.as_str(),
            "dot_name"
                | "companion_name"
                | "assistant_dot_name"
                | "dot.name"
                | "dot.display_name"
                | "dots.name"
                | "dots.display_name"
        ) || (in_dot_sec
            && matches!(key.as_str(), "name" | "display_name" | "nickname" | "custom_name"));
        if !key_matches {
            continue;
        }
        let scalar = strip_toml_inline_comment(v_raw).trim();
        if let Some(clean) = sanitize_detected_dot_name(scalar) {
            return Some(clean);
        }
    }
    None
}

fn find_json_dot_name(val: &Value, depth: usize, in_dot_scope: bool, allow_profile_scope: bool) -> Option<String> {
    if depth > 6 {
        return None;
    }
    let map = val.as_object()?;
    for key in [
        "dotName",
        "dot_name",
        "companionName",
        "companion_name",
        "customDotName",
        "userDotName",
        "assistantDotName",
        "assistant_dot_name",
    ] {
        if let Some(s) = map.get(key).and_then(Value::as_str) {
            if let Some(clean) = sanitize_detected_dot_name(s) {
                return Some(clean);
            }
        }
    }
    if in_dot_scope {
        for key in ["name", "displayName", "display_name", "nickname", "customName", "custom_name"] {
            if let Some(s) = map.get(key).and_then(Value::as_str) {
                if let Some(clean) = sanitize_detected_dot_name(s) {
                    return Some(clean);
                }
            }
        }
    }
    for (k, child) in map {
        if !child.is_object() {
            continue;
        }
        let kl = k.to_ascii_lowercase();
        let child_scope = in_dot_scope
            || matches!(kl.as_str(), "dot" | "dots" | "companion" | "dot_profile" | "dotprofile")
            || (allow_profile_scope && kl == "profile");
        if let Some(clean) = find_json_dot_name(child, depth + 1, child_scope, allow_profile_scope) {
            return Some(clean);
        }
    }
    None
}

fn probe_json_dot_name(path: &Path, allow_profile_scope: bool) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_DOT_PROBE_BYTES {
        return None;
    }
    let content = fs::read_to_string(path).ok()?;
    let val: Value = serde_json::from_str(&content).ok()?;
    find_json_dot_name(&val, 0, allow_profile_scope, allow_profile_scope)
}

#[cfg(target_os = "macos")]
fn find_plist_dot_name_exact(val: &Value, depth: usize) -> Option<String> {
    if depth > 4 {
        return None;
    }
    let map = val.as_object()?;
    for key in [
        "dotName",
        "dot_name",
        "companionName",
        "companion_name",
        "customDotName",
        "userDotName",
    ] {
        if let Some(s) = map.get(key).and_then(Value::as_str) {
            if let Some(clean) = sanitize_detected_dot_name(s) {
                return Some(clean);
            }
        }
    }
    for (k, child) in map {
        if child.is_object() {
            let kl = k.to_ascii_lowercase();
            if matches!(kl.as_str(), "dot" | "dots" | "companion" | "dotprofile" | "dot_profile") {
                if let Some(clean) = find_json_dot_name(child, depth + 1, true, false) {
                    return Some(clean);
                }
            } else if let Some(clean) = find_plist_dot_name_exact(child, depth + 1) {
                return Some(clean);
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn probe_macos_chatgpt_dot_name() -> Option<String> {
    use std::process::Command as StdCommand;
    let plist_path = dirs::home_dir()?.join("Library/Preferences/com.openai.chat.plist");
    let meta = fs::metadata(&plist_path).ok()?;
    if !meta.is_file() || meta.len() > 256 * 1024 {
        return None;
    }
    let out = StdCommand::new("/usr/bin/plutil")
        .args(["-convert", "json", "-o", "-"])
        .arg(&plist_path)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() || out.stdout.len() > 512 * 1024 {
        return None;
    }
    let val: Value = serde_json::from_slice(&out.stdout).ok()?;
    find_plist_dot_name_exact(&val, 0)
}

#[cfg(not(target_os = "macos"))]
fn probe_macos_chatgpt_dot_name() -> Option<String> {
    None
}

fn detect_dot_name_with_source() -> Option<(String, &'static str)> {
    let home = dirs::home_dir()?;
    let codex_dir = home.join(".codex");
    if let Some(name) = probe_json_dot_name(&codex_dir.join("dot_profile.json"), true) {
        return Some((name, "codex_dot_profile"));
    }
    if let Some(name) = probe_json_dot_name(&codex_dir.join("dot.json"), true) {
        return Some((name, "codex_dot_json"));
    }
    if let Some(name) = probe_toml_dot_name(&codex_dir.join("config.toml")) {
        return Some((name, "codex_config"));
    }
    if let Some(name) = probe_macos_chatgpt_dot_name() {
        return Some((name, "chatgpt_prefs"));
    }
    None
}

pub fn detect_dot_name_only() -> Option<String> {
    detect_dot_name_with_source().map(|(name, _)| name)
}

pub fn detect_dot_name() -> Value {
    match detect_dot_name_with_source() {
        Some((name, source)) => json!({
            "ok": true,
            "found": true,
            "name": name,
            "source": source
        }),
        None => json!({
            "ok": true,
            "found": false,
            "name": Value::Null,
            "source": Value::Null,
            "reason": "not_found"
        }),
    }
}
const MAX_TTS_AUDIO_BYTES: usize = 8 * 1024 * 1024;

const ELIGIBLE_PLANS: &[&str] = &[
    "plus",
    "pro",
    "team",
    "business",
    "business_standard",
    "business_premium",
    "enterprise",
    "edu",
];

const DOTMAIL_READY_PLANS: &[&str] = &[
    "pro",
    "business",
    "business_standard",
    "business_premium",
    "enterprise",
];

const ALLOWED_TTS_VOICES: &[&str] = &[
    "coral",
    "verse",
    "sage",
    "alloy",
    "shimmer",
    "nova",
    "echo",
    "onyx",
];

fn normalize_plan_key(raw: &str) -> String {
    let mut s = raw
        .trim()
        .to_ascii_lowercase()
        .replace(['-', ' '], "_");
    while s.contains("__") {
        s = s.replace("__", "_");
    }
    if let Some(rest) = s.strip_prefix("chatgpt_") {
        rest.to_string()
    } else {
        s
    }
}

fn is_plan_eligible(plan_key: &str) -> bool {
    ELIGIBLE_PLANS.contains(&plan_key)
}

fn is_dotmail_ready(plan_key: &str) -> bool {
    DOTMAIL_READY_PLANS.contains(&plan_key)
}

fn pretty_plan_label(plan_key: &str) -> String {
    match plan_key {
        "business_standard" => "Business Standard".to_string(),
        "business_premium" => "Business Premium".to_string(),
        other => models::format_plan_label(other),
    }
}

fn read_codex_usage_url_safe(home: &Path) -> String {
    let default_url = "https://chatgpt.com/backend-api/wham/usage".to_string();
    let Ok(raw) = fs::read_to_string(home.join("config.toml")) else {
        return default_url;
    };
    for line in raw.lines() {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        if k.trim() != "chatgpt_base_url" {
            continue;
        }
        let cleaned = v.trim().trim_matches('"').trim_matches('\'').trim_end_matches('/');
        let allowed_host = cleaned == "https://chatgpt.com"
            || cleaned.starts_with("https://chatgpt.com/")
            || cleaned == "https://chat.openai.com"
            || cleaned.starts_with("https://chat.openai.com/");
        if !allowed_host {
            continue;
        }
        if cleaned.ends_with("/wham/usage") {
            return cleaned.to_string();
        }
        if cleaned.ends_with("/backend-api") {
            return format!("{cleaned}/wham/usage");
        }
        return format!("{cleaned}/backend-api/wham/usage");
    }
    default_url
}

fn has_codex_oauth_tokens(home: &Path) -> bool {
    let Ok(bytes) = fs::read(home.join("auth.json")) else {
        return false;
    };
    let Ok(v) = serde_json::from_slice::<Value>(&bytes) else {
        return false;
    };
    ["/tokens/id_token", "/tokens/access_token", "/id_token", "/access_token"]
        .iter()
        .any(|ptr| {
            v.pointer(ptr)
                .and_then(Value::as_str)
                .map(|s| { let t = s.trim(); t.starts_with("sk-") && t.len() >= 20 })
                .unwrap_or(false)
        })
}

/// Читает только поле `plan_type` из официального endpoint использования Codex, если в JWT claim отсутствует.
/// Токен авторизации не сохраняется, не возвращается и не попадает в ошибки.
async fn probe_plan_from_codex_usage(http: &Client) -> Option<String> {
    let home = models::codex_home_dir()?;
    let bytes = fs::read(home.join("auth.json")).ok()?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    let token = v
        .pointer("/tokens/access_token")
        .or_else(|| v.get("access_token"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let acct_id = v
        .pointer("/tokens/account_id")
        .or_else(|| v.get("account_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let url = read_codex_usage_url_safe(&home);
    let mut req = http
        .get(&url)
        .timeout(Duration::from_secs(8))
        .bearer_auth(token)
        .header("Accept", "application/json");
    if let Some(aid) = acct_id {
        req = req.header("ChatGPT-Account-Id", aid);
    }
    let resp = req.send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body = resp.json::<Value>().await.ok()?;
    body.get("plan_type")
        .and_then(Value::as_str)
        .map(normalize_plan_key)
        .filter(|s| !s.is_empty())
}

fn read_tui_dots_config_flag() -> bool {
    let Some(home) = models::codex_home_dir() else {
        return false;
    };
    let Ok(raw) = fs::read_to_string(home.join("config.toml")) else {
        return false;
    };
    for line in raw.lines() {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        if k.trim() == "tui_dots" && v.trim().eq_ignore_ascii_case("true") {
            return true;
        }
    }
    false
}

pub(crate) fn parse_semver_triple(raw: &str) -> Option<(u32, u32, u32)> {
    for tok in raw.split(|c: char| c.is_whitespace() || c == ',' || c == ';' || c == '(' || c == ')') {
        let cleaned = tok.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.' && c != '-' && c != '+');
        let body = cleaned.strip_prefix('v').or_else(|| cleaned.strip_prefix('V')).unwrap_or(cleaned);
        let mut parts = body.split('.');
        let (Some(maj_s), Some(min_s), Some(pat_raw)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let pat_s = pat_raw.split(['-', '+']).next().unwrap_or("");
        if maj_s.is_empty() || min_s.is_empty() || pat_s.is_empty() {
            continue;
        }
        if let (Ok(maj), Ok(min), Ok(pat)) = (maj_s.parse::<u32>(), min_s.parse::<u32>(), pat_s.parse::<u32>()) {
            return Some((maj, min, pat));
        }
    }
    None
}

pub(crate) async fn read_codex_version(bin: &Path) -> Option<String> {
    let path_env = oauth::extended_path_env(Some(bin));
    let mut cmd = TokioCommand::new(bin);
    cmd.arg("--version")
        .env("PATH", &path_env)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    oauth::configure_hidden_window(&mut cmd);
    let out = timeout(Duration::from_millis(1800), cmd.output())
        .await
        .ok()?
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    if line.is_empty() {
        None
    } else {
        Some(line.chars().take(64).collect())
    }
}

pub async fn check_dot_availability(http: &Client, plan_hint: Option<String>) -> Value {
    let st = oauth::check_cli_auth_status("openai").await;
    let authed = st.get("authenticated").and_then(Value::as_bool).unwrap_or(false);
    let method = st
        .get("auth_method")
        .and_then(Value::as_str)
        .unwrap_or("none")
        .to_string();
    let account_label = st
        .get("account_label")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let codex_bin = oauth::find_cli_binary("codex");
    let codex_installed = codex_bin.is_some();
    let tui_dots_enabled = read_tui_dots_config_flag();
    let stored_cfg = config::load_config();
    let has_openai_api_key = stored_cfg
        .openai_key
        .as_deref()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);

    if !authed {
        return json!({
            "available": false,
            "connected": false,
            "reason": "not_connected",
            "auth_method": method,
            "account_label": Value::Null,
            "plan": Value::Null,
            "plan_label": Value::Null,
            "has_openai_api_key": has_openai_api_key,
            "codex_installed": codex_installed,
            "codex_version": Value::Null,
            "codex_tui_dots_enabled": tui_dots_enabled,
            "features": {
                "chat": false,
                "voice_call": false,
                "activity": false,
                "memory": false,
                "chatgpt_web": { "status": "unavailable", "url": "https://chatgpt.com/" },
                "codex_cli_dot": { "status": "unavailable", "command": "codex --enable tui_dots" },
                "dotmail": { "status": "unavailable", "plan_ready": false, "public_api": false },
                "phone_calls": { "status": "external_limited_test", "public_api": false }
            }
        });
    }

    let is_oauth = method == "chatgpt_oauth"
        || (method != "api_key"
            && models::codex_home_dir()
                .map(|h| has_codex_oauth_tokens(&h))
                .unwrap_or(false));

    if !is_oauth {
        return json!({
            "available": false,
            "connected": true,
            "reason": "api_key_only",
            "auth_method": method,
            "account_label": account_label,
            "plan": "api",
            "plan_label": "API",
            "has_openai_api_key": has_openai_api_key,
            "codex_installed": codex_installed,
            "codex_version": Value::Null,
            "codex_tui_dots_enabled": tui_dots_enabled,
            "features": {
                "chat": false,
                "voice_call": false,
                "activity": false,
                "memory": false,
                "chatgpt_web": { "status": "requires_chatgpt_plan", "url": "https://chatgpt.com/" },
                "codex_cli_dot": { "status": "requires_chatgpt_plan", "command": "codex --enable tui_dots" },
                "dotmail": { "status": "unavailable", "plan_ready": false, "public_api": false },
                "phone_calls": { "status": "external_limited_test", "public_api": false }
            }
        });
    }

    let mut plan_key = models::detect_codex_plan_tier()
        .map(|p| normalize_plan_key(&p))
        .filter(|s| !s.is_empty());

    if plan_key.is_none() {
        plan_key = plan_hint
            .as_deref()
            .map(normalize_plan_key)
            .filter(|s| !s.is_empty() && s != "api");
    }

    if plan_key.is_none() {
        plan_key = probe_plan_from_codex_usage(http).await;
    }

    let codex_version = match codex_bin.as_deref() {
        Some(bin) => read_codex_version(bin).await,
        None => None,
    };

    let (available, reason) = match plan_key.as_deref() {
        Some(p) if is_plan_eligible(p) => (true, "eligible"),
        // Excludes free, go, and any unrecognized tier
        Some(_) => (false, "plan_ineligible"),
        None => (false, "plan_unknown"),
    };

    let plan_label = plan_key.as_deref().map(pretty_plan_label);
    let dotmail_ready = plan_key.as_deref().map(is_dotmail_ready).unwrap_or(false);
    let dotmail_status = if !available {
        "unavailable"
    } else if dotmail_ready {
        "web_available"
    } else {
        "coming_soon_plus"
    };
    let cli_dot_status = if !codex_installed {
        "missing"
    } else if tui_dots_enabled {
        "experimental_enabled"
    } else {
        "experimental_available"
    };

    json!({
        "available": available,
        "connected": true,
        "reason": reason,
        "auth_method": "chatgpt_oauth",
        "account_label": account_label,
        "plan": plan_key,
        "plan_label": plan_label,
        "has_openai_api_key": has_openai_api_key,
        "codex_installed": codex_installed,
        "codex_version": codex_version,
        "codex_tui_dots_enabled": tui_dots_enabled,
        "detected_name": detect_dot_name_only(),
        "features": {
            "chat": available,
            "voice_call": available,
            "activity": available,
            "memory": available,
            "chatgpt_web": {
                "status": if available { "available" } else { "unavailable" },
                "url": "https://chatgpt.com/"
            },
            "codex_cli_dot": {
                "status": cli_dot_status,
                "command": "codex --enable tui_dots"
            },
            "dotmail": {
                "status": dotmail_status,
                "plan_ready": dotmail_ready,
                "public_api": false,
                "url": "https://chatgpt.com/"
            },
            "phone_calls": {
                "status": "external_limited_test",
                "public_api": false
            }
        }
    })
}

fn dot_state_path() -> Result<PathBuf, String> {
    let cfg = config::config_path()?;
    let dir = cfg
        .parent()
        .ok_or_else(|| "Не найден каталог конфигурации PrismBlackRU".to_string())?;
    Ok(dir.join("dot_state.json"))
}

pub fn load_dot_state() -> Result<Value, String> {
    let path = dot_state_path()?;
    if !path.exists() {
        return Ok(json!({}));
    }
    let meta = fs::metadata(&path).map_err(|e| format!("Ошибка чтения dot_state.json: {e}"))?;
    if meta.len() as usize > MAX_STATE_BYTES {
        return Err("Файл dot_state.json превышает лимит 2 МБ".to_string());
    }
    let bytes = fs::read(&path).map_err(|e| format!("Ошибка чтения dot_state.json: {e}"))?;
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(val) if val.is_object() => Ok(val),
        _ => Ok(json!({})),
    }
}

pub fn save_dot_state(state: Value) -> Result<Value, String> {
    if !state.is_object() {
        return Err("Ожидался JSON-объект состояния Dot".to_string());
    }
    let data = serde_json::to_vec(&state).map_err(|e| format!("Ошибка сериализации состояния Dot: {e}"))?;
    if data.len() > MAX_STATE_BYTES {
        return Err("Состояние Dot превышает допустимый размер 2 МБ".to_string());
    }
    let path = dot_state_path()?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, &data).map_err(|e| format!("Ошибка записи временного файла Dot: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    #[cfg(windows)]
    {
        if path.exists() {
            let _ = fs::remove_file(&path);
        }
    }
    fs::rename(&tmp, &path).map_err(|e| format!("Ошибка сохранения dot_state.json: {e}"))?;
    Ok(json!({ "ok": true, "bytes": data.len() }))
}

fn b64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i < input.len() {
        let b0 = input[i];
        let b1 = if i + 1 < input.len() { input[i + 1] } else { 0 };
        let b2 = if i + 2 < input.len() { input[i + 2] } else { 0 };
        let triple = ((b0 as u32) << 16) | ((b1 as u32) << 8) | (b2 as u32);
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        out.push(if i + 1 < input.len() {
            TABLE[((triple >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if i + 2 < input.len() {
            TABLE[(triple & 0x3f) as usize] as char
        } else {
            '='
        });
        i += 3;
    }
    out
}

pub async fn dot_tts_openai(
    http: &Client,
    raw_text: &str,
    raw_voice: Option<&str>,
    raw_speed: Option<f64>,
) -> Result<Value, String> {
    let cfg = config::load_config();
    let api_key = cfg
        .openai_key
        .as_deref()
        .map(str::trim)
        .filter(|s| s.starts_with("sk-") && s.len() >= 20)
        .ok_or_else(|| "OpenAI API-ключ не задан в настройках — используется системный голос ОС.".to_string())?;

    let text: String = raw_text.trim().chars().take(MAX_TTS_INPUT_CHARS).collect();
    if text.is_empty() {
        return Err("Пустой текст для озвучивания.".to_string());
    }

    let voice_candidate = raw_voice.unwrap_or("coral").trim().to_ascii_lowercase();
    let voice = if ALLOWED_TTS_VOICES.contains(&voice_candidate.as_str()) {
        voice_candidate
    } else {
        "coral".to_string()
    };

    let speed = raw_speed
        .filter(|v| v.is_finite())
        .unwrap_or(1.0)
        .clamp(0.7, 1.5);

    let body = json!({
        "model": "gpt-4o-mini-tts",
        "input": text,
        "voice": voice,
        "speed": speed,
        "response_format": "mp3"
    });

    let resp = http
        .post("https://api.openai.com/v1/audio/speech")
        .timeout(Duration::from_secs(25))
        .bearer_auth(api_key)
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("Ошибка сети OpenAI TTS: {}", oauth::redact_secrets(&e.to_string())))?;

    let status = resp.status();
    if !status.is_success() {
        let err_txt = resp.text().await.unwrap_or_default();
        let brief: String = oauth::redact_secrets(&err_txt).chars().take(220).collect();
        return Err(format!("OpenAI TTS вернул HTTP {}: {}", status.as_u16(), brief));
    }

    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("Ошибка чтения аудио OpenAI TTS: {}", oauth::redact_secrets(&e.to_string())))?;
    if bytes.is_empty() {
        return Err("OpenAI TTS вернул пустой аудиопоток.".to_string());
    }
    if bytes.len() > MAX_TTS_AUDIO_BYTES {
        return Err("Аудиофайл OpenAI TTS превышает лимит 8 МБ.".to_string());
    }

    Ok(json!({
        "ok": true,
        "mime": "audio/mpeg",
        "audio_base64": b64_encode(&bytes),
        "voice": voice,
        "speed": speed
    }))
}

const MAX_STT_AUDIO_BYTES: usize = 6 * 1024 * 1024;
const MAX_STT_B64_CHARS: usize = 8_400_000;

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn random_hex_16() -> String {
    let mut buf = [0u8; 16];
    if getrandom::getrandom(&mut buf).is_err() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let pid = std::process::id() as u128;
        let mix = nanos ^ (pid.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        buf = mix.to_le_bytes();
    }
    let mut out = String::with_capacity(32);
    for b in buf {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn b64_val(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn b64_decode(raw: &str) -> Result<Vec<u8>, String> {
    if raw.len() > MAX_STT_B64_CHARS {
        return Err("Аудиозапись слишком большая (максимум 6 МБ).".to_string());
    }
    let clean: Vec<u8> = raw
        .bytes()
        .filter(|b| !matches!(b, b' ' | b'\n' | b'\r' | b'\t'))
        .collect();
    if clean.is_empty() || clean.len() % 4 == 1 {
        return Err("Некорректный формат base64 аудиоданных.".to_string());
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3 + 3);
    let mut i = 0usize;
    while i < clean.len() {
        let b0 = clean[i];
        let b1 = *clean.get(i + 1).ok_or_else(|| "Обрезанный блок base64.".to_string())?;
        let b2 = clean.get(i + 2).copied().unwrap_or(b'=');
        let b3 = clean.get(i + 3).copied().unwrap_or(b'=');
        let v0 = b64_val(b0).ok_or_else(|| "Недопустимый символ в base64.".to_string())?;
        let v1 = b64_val(b1).ok_or_else(|| "Недопустимый символ в base64.".to_string())?;
        out.push((v0 << 2) | (v1 >> 4));
        if b2 != b'=' {
            let v2 = b64_val(b2).ok_or_else(|| "Недопустимый символ в base64.".to_string())?;
            out.push(((v1 & 0x0f) << 4) | (v2 >> 2));
            if b3 != b'=' {
                let v3 = b64_val(b3).ok_or_else(|| "Недопустимый символ в base64.".to_string())?;
                out.push(((v2 & 0x03) << 6) | v3);
            }
        }
        if out.len() > MAX_STT_AUDIO_BYTES {
            return Err("Аудиозапись превышает лимит 6 МБ.".to_string());
        }
        i += 4;
    }
    Ok(out)
}

fn build_wav_multipart(boundary: &str, model: &str, lang_short: &str, wav: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(wav.len() + 512);
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n{model}\r\n\
             --{boundary}\r\nContent-Disposition: form-data; name=\"language\"\r\n\r\n{lang_short}\r\n\
             --{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"dot.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(wav);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

#[cfg(target_os = "macos")]
const MACOS_SWIFT_STT_SCRIPT: &str = r#"import Foundation
import Speech

let args = CommandLine.arguments
guard args.count >= 2 else {
    fputs("MISSING_ARGS\n", stderr)
    exit(2)
}
let wavPath = args[1]
let localeId = args.count >= 3 ? args[2] : "ru-RU"
let url = URL(fileURLWithPath: wavPath)

let authSem = DispatchSemaphore(value: 0)
var authStatus = SFSpeechRecognizer.authorizationStatus()
if authStatus == .notDetermined {
    SFSpeechRecognizer.requestAuthorization { st in
        authStatus = st
        authSem.signal()
    }
    _ = authSem.wait(timeout: .now() + 15)
}
if authStatus == .denied || authStatus == .restricted {
    fputs("PERMISSION_DENIED\n", stderr)
    exit(3)
}
guard authStatus == .authorized else {
    fputs("AUTH_NOT_READY\n", stderr)
    exit(4)
}
guard let recognizer = SFSpeechRecognizer(locale: Locale(identifier: localeId)) ?? SFSpeechRecognizer() else {
    fputs("NO_RECOGNIZER\n", stderr)
    exit(5)
}
guard recognizer.isAvailable else {
    fputs("RECOGNIZER_UNAVAILABLE\n", stderr)
    exit(6)
}
let sttQueue = OperationQueue()
sttQueue.maxConcurrentOperationCount = 1
recognizer.queue = sttQueue
let req = SFSpeechURLRecognitionRequest(url: url)
req.shouldReportPartialResults = false
if #available(macOS 13.0, *) {
    req.addsPunctuation = true
}
let recSem = DispatchSemaphore(value: 0)
var bestText = ""
var recErr: String? = nil
var finished = false
let task = recognizer.recognitionTask(with: req) { result, error in
    if finished { return }
    if let r = result {
        bestText = r.bestTranscription.formattedString
        if r.isFinal {
            finished = true
            recSem.signal()
            return
        }
    }
    if let e = error {
        recErr = e.localizedDescription
        finished = true
        recSem.signal()
    }
}
let waitRes = recSem.wait(timeout: .now() + 18)
if waitRes == .timedOut {
    task.cancel()
    if bestText.isEmpty {
        fputs("TIMEOUT\n", stderr)
        exit(7)
    }
}
if !bestText.isEmpty {
    print(bestText)
    exit(0)
}
if let err = recErr {
    let low = err.lowercased()
    if low.contains("no speech detected") || low.contains("1110") {
        exit(0)
    }
    fputs("REC_ERR: \(err)\n", stderr)
    exit(8)
}
exit(0)
"#;

#[cfg(target_os = "macos")]
async fn transcribe_via_apple_speech(wav_path: &Path, locale: &str) -> Result<Value, String> {
    let swift_bin = Path::new("/usr/bin/swift");
    if !swift_bin.exists() {
        return Err("Системный /usr/bin/swift не найден.".to_string());
    }
    let cache_dir = dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("PrismBlackRU");
    fs::create_dir_all(&cache_dir).map_err(|e| format!("Не удалось создать кеш STT: {e}"))?;
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&cache_dir, fs::Permissions::from_mode(0o700));
    }
    let script_path = cache_dir.join("dot_stt_v2.swift");
    let need_write = fs::read_to_string(&script_path)
        .map(|s| s != MACOS_SWIFT_STT_SCRIPT)
        .unwrap_or(true);
    if need_write {
        fs::write(&script_path, MACOS_SWIFT_STT_SCRIPT)
            .map_err(|e| format!("Не удалось записать скрипт Apple Speech: {e}"))?;
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&script_path, fs::Permissions::from_mode(0o600));
    }
    let mut cmd = TokioCommand::new(swift_bin);
    cmd.arg(&script_path)
        .arg(wav_path)
        .arg(locale)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    oauth::configure_hidden_window(&mut cmd);
    let output = timeout(Duration::from_secs(24), cmd.output())
        .await
        .map_err(|_| "Тайм-аут распознавания речи Apple Speech (24 с).".to_string())?
        .map_err(|e| format!("Не удалось запустить Apple Speech: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let code = output.status.code().unwrap_or(-1);
    if code == 3 || stderr.contains("PERMISSION_DENIED") {
        return Ok(json!({
            "ok": false,
            "text": "",
            "engine": "apple_speech",
            "permission_denied": true,
            "error": "Доступ к «Распознаванию речи» macOS запрещён. Включи Prism Black RU в Системных настройках."
        }));
    }
    if output.status.success() {
        return Ok(json!({
            "ok": true,
            "text": stdout,
            "engine": "apple_speech",
            "permission_denied": false
        }));
    }
    let brief: String = oauth::redact_secrets(&stderr).chars().take(180).collect();
    Err(if brief.is_empty() {
        format!("Apple Speech завершился с кодом {code}.")
    } else {
        format!("Apple Speech: {brief}")
    })
}

async fn transcribe_via_local_whisper(wav_path: &Path, lang_short: &str) -> Option<String> {
    if let Some(bin) = oauth::find_cli_binary("whisper-cli") {
        let mut cmd = TokioCommand::new(bin);
        cmd.args(["-f"])
            .arg(wav_path)
            .args(["-l", lang_short, "-nt"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        oauth::configure_hidden_window(&mut cmd);
        if let Ok(Ok(out)) = timeout(Duration::from_secs(25), cmd.output()).await {
            if out.status.success() {
                let txt = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !txt.is_empty() {
                    return Some(txt);
                }
            }
        }
    }
    None
}

pub async fn dot_transcribe_audio(
    http: &Client,
    raw_audio_b64: &str,
    raw_lang: Option<&str>,
) -> Result<Value, String> {
    let wav_bytes = b64_decode(raw_audio_b64)?;
    if wav_bytes.len() < 44
        || wav_bytes.get(0..4) != Some(b"RIFF")
        || wav_bytes.get(8..12) != Some(b"WAVE")
    {
        return Err("Ожидалась корректная WAV PCM аудиозапись.".to_string());
    }
    let locale = if raw_lang
        .unwrap_or("ru-RU")
        .trim()
        .to_ascii_lowercase()
        .starts_with("en")
    {
        "en-US"
    } else {
        "ru-RU"
    };
    let lang_short = if locale == "en-US" { "en" } else { "ru" };

    #[allow(unused_mut)]
    let mut last_err = String::new();

    // Tier 1: OpenAI Audio Transcriptions API when user configured an OpenAI API key
    let cfg = config::load_config();
    if let Some(api_key) = cfg
        .openai_key
        .as_deref()
        .map(str::trim)
        .filter(|s| s.starts_with("sk-") && s.len() >= 20)
    {
        for model in ["gpt-4o-mini-transcribe", "whisper-1"] {
            let boundary = format!("----PrismSttBoundary{}", random_hex_16());
            let body = build_wav_multipart(&boundary, model, lang_short, &wav_bytes);
            match http
                .post("https://api.openai.com/v1/audio/transcriptions")
                .timeout(Duration::from_secs(28))
                .bearer_auth(api_key)
                .header(
                    "Content-Type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(body)
                .send()
                .await
            {
                Ok(resp) => {
                    let st = resp.status();
                    let raw = resp.text().await.unwrap_or_default();
                    if st.is_success() {
                        let txt = serde_json::from_str::<Value>(&raw)
                            .ok()
                            .and_then(|v| v.get("text").and_then(Value::as_str).map(str::to_string))
                            .unwrap_or_default()
                            .trim()
                            .to_string();
                        return Ok(json!({
                            "ok": true,
                            "text": txt,
                            "engine": model,
                            "permission_denied": false
                        }));
                    }
                    let code = st.as_u16();
                    let brief: String = oauth::redact_secrets(&raw).chars().take(160).collect();
                    last_err = format!("OpenAI STT HTTP {code}: {brief}");
                    if code != 400 && code != 404 {
                        break;
                    }
                }
                Err(e) => {
                    last_err = format!("OpenAI STT сеть: {}", oauth::redact_secrets(&e.to_string()));
                    break;
                }
            }
        }
    }

    // Write temporary private 0o600 WAV removed deterministically via RAII guard
    let wav_path = std::env::temp_dir().join(format!("prism-dot-{}.wav", random_hex_16()));
    fs::write(&wav_path, &wav_bytes)
        .map_err(|e| format!("Не удалось записать временный WAV: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&wav_path, fs::Permissions::from_mode(0o600));
    }
    let _guard = TempFileGuard(wav_path.clone());

    // Tier 2: macOS native Apple Speech (SFSpeechRecognizer)
    #[cfg(target_os = "macos")]
    {
        match transcribe_via_apple_speech(&wav_path, locale).await {
            Ok(val) => return Ok(val),
            Err(e) => {
                if last_err.is_empty() {
                    last_err = e;
                } else {
                    last_err = format!("{last_err}; {e}");
                }
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = locale;

    // Tier 3: Optional local whisper-cli if installed on PATH
    if let Some(txt) = transcribe_via_local_whisper(&wav_path, lang_short).await {
        return Ok(json!({
            "ok": true,
            "text": txt,
            "engine": "whisper-cli",
            "permission_denied": false
        }));
    }

    Ok(json!({
        "ok": false,
        "text": "",
        "engine": "none",
        "permission_denied": false,
        "error": if last_err.is_empty() {
            "Не найден движок распознавания речи. Разреши «Распознавание речи» в настройках ОС или добавь OpenAI API-ключ в настройках провайдеров.".to_string()
        } else {
            last_err
        }
    }))
}

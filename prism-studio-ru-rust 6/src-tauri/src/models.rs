// Обнаружение реально доступных моделей для каждого подключённого аккаунта/ключа.
// Секретные токены и содержимое учётных записей никогда не возвращаются в UI и не логируются.
use crate::config::load_config;
use crate::oauth::{
    check_cli_auth_status, classify_cli_error, configure_hidden_window,
    effective_google_cloud_project, extended_path_env, find_cli_binary, gemini_home_dir,
    redact_secrets, strip_provider_api_key_envs,
};
use reqwest::Client;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::process::Command as TokioCommand;
use tokio::time::timeout;

const MODEL_CACHE_TTL: Duration = Duration::from_secs(300);
const MODEL_LIST_TIMEOUT: Duration = Duration::from_secs(12);
const MODEL_PROBE_TIMEOUT: Duration = Duration::from_secs(24);
const HTTP_MODELS_TIMEOUT: Duration = Duration::from_secs(10);

struct CachedProviderModels {
    fetched_at: Instant,
    data: Value,
}

static MODEL_CACHE: OnceLock<Mutex<HashMap<String, CachedProviderModels>>> = OnceLock::new();

fn cache_map() -> &'static Mutex<HashMap<String, CachedProviderModels>> {
    MODEL_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn invalidate_model_cache(provider: Option<&str>) {
    if let Ok(mut g) = cache_map().lock() {
        match provider {
            Some(p) => {
                g.remove(p);
            }
            None => g.clear(),
        }
    }
}

fn get_cached(provider: &str) -> Option<Value> {
    let g = cache_map().lock().ok()?;
    let entry = g.get(provider)?;
    if entry.fetched_at.elapsed() < MODEL_CACHE_TTL {
        Some(entry.data.clone())
    } else {
        None
    }
}

fn put_cached(provider: &str, data: &Value) {
    if let Ok(mut g) = cache_map().lock() {
        g.insert(
            provider.to_string(),
            CachedProviderModels {
                fetched_at: Instant::now(),
                data: data.clone(),
            },
        );
    }
}

fn b64url_decode(input: &str) -> Option<Vec<u8>> {
    let mut vals = Vec::with_capacity(input.len());
    for b in input.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            b'=' => continue,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        vals.push(v);
    }
    let mut out = Vec::with_capacity((vals.len() * 3) / 4);
    let mut i = 0;
    while i + 1 < vals.len() {
        let a = vals[i];
        let b = vals[i + 1];
        out.push((a << 2) | (b >> 4));
        if i + 2 < vals.len() {
            let c = vals[i + 2];
            out.push((b << 4) | (c >> 2));
            if i + 3 < vals.len() {
                let d = vals[i + 3];
                out.push((c << 6) | d);
            }
        }
        i += 4;
    }
    Some(out)
}

fn extract_plan_from_jwt_payload(jwt: &str) -> Option<String> {
    let payload_b64 = jwt.split('.').nth(1)?;
    let raw = b64url_decode(payload_b64)?;
    let v: Value = serde_json::from_slice(&raw).ok()?;
    let plan = v
        .pointer("/https:~1~1api.openai.com~1auth/chatgpt_plan_type")
        .or_else(|| v.get("chatgpt_plan_type"))
        .or_else(|| v.get("plan_type"))
        .and_then(Value::as_str)?
        .trim()
        .to_ascii_lowercase();
    if plan.is_empty() || plan.len() > 32 {
        None
    } else {
        Some(plan)
    }
}

fn codex_home_dir() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("CODEX_HOME") {
        let t = custom.trim();
        if !t.is_empty() {
            return Some(PathBuf::from(t));
        }
    }
    dirs::home_dir().map(|h| h.join(".codex"))
}

/// Читает только несекретный идентификатор тарифа ChatGPT (free/go/plus/pro/team/business/enterprise/edu).
/// Сам токен из функции не выходит, не копируется и не логируется.
fn detect_codex_plan_tier() -> Option<String> {
    let dir = codex_home_dir()?;
    let bytes = std::fs::read(dir.join("auth.json")).ok()?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    for ptr in ["/tokens/id_token", "/tokens/access_token", "/id_token", "/access_token"] {
        if let Some(tok) = v.pointer(ptr).and_then(Value::as_str) {
            if let Some(plan) = extract_plan_from_jwt_payload(tok) {
                return Some(plan);
            }
        }
    }
    None
}

fn format_plan_label(plan: &str) -> String {
    match plan.to_ascii_lowercase().as_str() {
        "free" => "Free".to_string(),
        "go" => "Go".to_string(),
        "plus" => "Plus".to_string(),
        "pro" => "Pro".to_string(),
        "max" => "Max".to_string(),
        "team" => "Team".to_string(),
        "business" => "Business".to_string(),
        "enterprise" => "Enterprise".to_string(),
        "edu" => "Edu".to_string(),
        other => other.to_string(),
    }
}

fn style_for_model(provider: &str, slug: &str) -> (&'static str, &'static str, &'static str, &'static str, String) {
    let low = slug.to_ascii_lowercase();
    let (family, color, rgb) = if low.starts_with("claude") {
        ("claude", "#dba085", "219, 160, 133")
    } else if provider == "openai" || low.starts_with("gpt") || low.starts_with("o1") || low.starts_with("o3") || low.starts_with("o4") || low.starts_with("codex") {
        ("openai", "#8ec9b9", "142, 201, 185")
    } else if low.contains("neon") || low.contains("pro") || low.contains("orchestrator") {
        ("gemini", "#9db8ec", "157, 184, 236")
    } else if low.contains("carbon") || low.contains("argon") {
        ("gemini", "#a89cf2", "168, 156, 242")
    } else {
        ("gemini", "#b4c6e7", "180, 198, 231")
    };

    let tag = if low.contains("orchestrator") {
        "Агент"
    } else if low.contains("mini") || low.contains("flash") || low.contains("haiku") || low.contains("luna") || low.contains("hydrogen") || low.contains("nano") {
        "Быстрая"
    } else if low.contains("opus") || low.contains("astra") || low.contains("neon") || low.contains("ultra") {
        "Флагман"
    } else if low.contains("codex") || low.contains("sonnet") || low.contains("sol") || low.contains("carbon") {
        "Код"
    } else if low.contains("pro") {
        "Pro"
    } else if low.contains("argon") || low.contains("terra") {
        "Баланс"
    } else if low.starts_with("o3") || low.starts_with("o4") || low.starts_with("o1") {
        "Анализ"
    } else {
        "Доступна"
    };

    let code = make_short_code(&low);
    (family, color, rgb, tag, code)
}

fn make_short_code(low: &str) -> String {
    if low.contains("orchestrator") {
        return "Orc".to_string();
    }
    if low.contains("neon") {
        return "4N".to_string();
    }
    if low.contains("carbon") {
        return "4C".to_string();
    }
    if low.contains("argon") {
        return "4A".to_string();
    }
    if low.contains("hydrogen") {
        return "4H".to_string();
    }
    if low.contains("opus") {
        return "Op".to_string();
    }
    if low.contains("sonnet") {
        return "Sn".to_string();
    }
    if low.contains("haiku") {
        return "Hk".to_string();
    }
    if low.contains("astra") {
        return "Ast".to_string();
    }
    if low.contains("sol") {
        return "Sol".to_string();
    }
    if low.contains("luna") {
        return "Lun".to_string();
    }
    if low.contains("terra") {
        return "Ter".to_string();
    }
    if low.starts_with("gpt-") {
        let rest = low.trim_start_matches("gpt-");
        let short: String = rest.chars().take(3).collect();
        return format!("G{short}").chars().take(4).collect();
    }
    if low.starts_with("gemini-") {
        let rest = low.trim_start_matches("gemini-");
        let parts: Vec<&str> = rest.split('-').collect();
        if parts.len() >= 2 {
            let ch = parts[1].chars().next().unwrap_or('G').to_ascii_uppercase();
            return format!("{}{}", parts[0], ch).chars().take(4).collect();
        }
    }
    if low == "agy-default" {
        return "AGY".to_string();
    }
    if low == "codex-default" {
        return "CDX".to_string();
    }
    if low == "claude-default" {
        return "CLD".to_string();
    }
    if low == "gemini-cli-default" {
        return "GEM".to_string();
    }
    low.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(3)
        .collect::<String>()
        .to_ascii_uppercase()
}

fn prettify_model_name(slug: &str) -> String {
    let cleaned = slug.trim().trim_start_matches("models/");
    let parts: Vec<String> = cleaned
        .split('-')
        .filter(|p| !p.is_empty())
        .map(|p| match p.to_ascii_lowercase().as_str() {
            "gpt" => "GPT".to_string(),
            "ai" => "AI".to_string(),
            "oss" => "OSS".to_string(),
            "pro" => "Pro".to_string(),
            "flash" => "Flash".to_string(),
            "lite" => "Lite".to_string(),
            "mini" => "mini".to_string(),
            "nano" => "nano".to_string(),
            "gemini" => "Gemini".to_string(),
            "claude" => "Claude".to_string(),
            "opus" => "Opus".to_string(),
            "sonnet" => "Sonnet".to_string(),
            "haiku" => "Haiku".to_string(),
            "codex" => "Codex".to_string(),
            "orchestrator" => "Orchestrator".to_string(),
            "preview" | "latest" => String::new(),
            _ => {
                let mut cs = p.chars();
                match cs.next() {
                    Some(first) if first.is_ascii_alphabetic() => {
                        format!("{}{}", first.to_ascii_uppercase(), cs.as_str())
                    }
                    _ => p.to_string(),
                }
            }
        })
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        cleaned.to_string()
    } else {
        // Склеиваем версии Claude вида "5" "5" -> "5.5"
        let mut merged: Vec<String> = Vec::with_capacity(parts.len());
        let mut i = 0;
        while i < parts.len() {
            if i + 1 < parts.len()
                && parts[i].len() == 1
                && parts[i].chars().all(|c| c.is_ascii_digit())
                && parts[i + 1].len() == 1
                && parts[i + 1].chars().all(|c| c.is_ascii_digit())
            {
                merged.push(format!("{}.{}", parts[i], parts[i + 1]));
                i += 2;
            } else {
                merged.push(parts[i].clone());
                i += 1;
            }
        }
        merged.join(" ")
    }
}

fn split_effort_suffix(slug: &str) -> (String, Option<&'static str>) {
    for (suf, norm) in [
        ("-xhigh", "xhigh"),
        ("-extra", "xhigh"),
        ("-medium", "medium"),
        ("-med", "medium"),
        ("-high", "high"),
        ("-low", "low"),
    ] {
        if let Some(base) = slug.strip_suffix(suf) {
            if !base.is_empty() {
                return (base.to_string(), Some(norm));
            }
        }
    }
    (slug.to_string(), None)
}

fn clean_display_label(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    for tail in [
        "(Extra High)",
        "(Extra)",
        "(XHigh)",
        "(High)",
        "(Medium)",
        "(Low)",
        "(default)",
        "(recommended)",
    ] {
        if let Some(idx) = s.to_ascii_lowercase().find(&tail.to_ascii_lowercase()) {
            s = format!("{} {}", s[..idx].trim(), s[idx + tail.len()..].trim())
                .trim()
                .to_string();
        }
    }
    s.trim_matches(['-', ':', '•', '·', '—', ' ']).to_string()
}

fn is_valid_model_slug(tok: &str) -> bool {
    if tok.len() < 3 || tok.len() > 80 || tok.starts_with('-') {
        return false;
    }
    let low = tok.to_ascii_lowercase();
    let known_prefix = low.starts_with("gemini")
        || low.starts_with("claude")
        || low.starts_with("gpt")
        || low.starts_with("o1")
        || low.starts_with("o3")
        || low.starts_with("o4")
        || low.starts_with("codex")
        || low.starts_with("orchestrator")
        || low.starts_with("gemma")
        || low.starts_with("learnlm");
    known_prefix
        && tok
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | ':'))
}

fn strip_ansi_simple(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            i += 2;
            while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                i += 1;
            }
            if i < bytes.len() {
                i += 1;
            }
            continue;
        }
        let ch = raw[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn make_model_entry(
    provider: &str,
    engine: &str,
    id: &str,
    api: &str,
    name: &str,
    efforts: Vec<&str>,
    effort_slugs: BTreeMap<String, String>,
    supports_effort: bool,
) -> Value {
    let (family, color, rgb, tag, code) = style_for_model(provider, id);
    let mut slug_map = Map::new();
    for (k, v) in effort_slugs {
        slug_map.insert(k, Value::String(v));
    }
    json!({
        "id": id,
        "api": api,
        "name": name,
        "provider": provider,
        "engine": engine,
        "family": family,
        "code": code,
        "tag": tag,
        "color": color,
        "rgb": rgb,
        "efforts": efforts,
        "effort_slugs": slug_map,
        "supports_effort": supports_effort
    })
}

/// Разбирает вывод `agy models` (JSON или текстовый список) и группирует варианты `-low/-medium/-high/-xhigh`.
pub fn parse_agy_models_output(raw: &str) -> Vec<Value> {
    let clean = strip_ansi_simple(raw);
    let mut raw_pairs: Vec<(String, Option<String>)> = Vec::new();

    if let Some(jstart) = clean.find(|c| c == '[' || c == '{') {
        if let Some(val) = serde_json::Deserializer::from_str(&clean[jstart..])
            .into_iter::<Value>()
            .next()
            .and_then(Result::ok)
        {
            let arr = val
                .as_array()
                .or_else(|| val.get("models").and_then(Value::as_array))
                .or_else(|| val.get("data").and_then(Value::as_array));
            if let Some(items) = arr {
                for it in items {
                    if let Some(s) = it.as_str() {
                        if is_valid_model_slug(s) {
                            raw_pairs.push((s.to_string(), None));
                        }
                    } else if let Some(obj) = it.as_object() {
                        if obj.get("available").and_then(Value::as_bool) == Some(false)
                            || obj.get("enabled").and_then(Value::as_bool) == Some(false)
                        {
                            continue;
                        }
                        if let Some(slug) = obj
                            .get("id")
                            .or_else(|| obj.get("slug"))
                            .or_else(|| obj.get("model"))
                            .and_then(Value::as_str)
                        {
                            if is_valid_model_slug(slug) {
                                let label = obj
                                    .get("displayName")
                                    .or_else(|| obj.get("display_name"))
                                    .or_else(|| obj.get("name"))
                                    .and_then(Value::as_str)
                                    .map(clean_display_label)
                                    .filter(|s| !s.is_empty());
                                raw_pairs.push((slug.to_string(), label));
                            }
                        }
                    }
                }
            }
        }
    }

    if raw_pairs.is_empty() {
        for line in clean.lines() {
            let t = line.trim().trim_start_matches(['*', '-', '•', '▸', '>', '✓', ' ']).trim();
            if t.is_empty() {
                continue;
            }
            let low_line = t.to_ascii_lowercase();
            if low_line.contains("not included") || low_line.contains("unavailable") || low_line.contains("upgrade") {
                continue;
            }
            let tokens: Vec<&str> = t.split_whitespace().collect();
            let mut found_on_line: Vec<(usize, String)> = Vec::new();
            let mut last_base: Option<String> = None;
            for (idx, tok) in tokens.iter().enumerate() {
                let cand = tok.trim_matches(['`', ',', ';', '(', ')', '[', ']', ':']);
                if is_valid_model_slug(cand) {
                    let (b, eff) = split_effort_suffix(cand);
                    last_base = if eff.is_some() { Some(b) } else { Some(cand.to_string()) };
                    found_on_line.push((idx, cand.to_string()));
                } else if let Some(ref b) = last_base {
                    let lc = cand.to_ascii_lowercase();
                    if matches!(lc.as_str(), "-low" | "-medium" | "-high" | "-xhigh" | "low" | "medium" | "high" | "xhigh") {
                        let suf = lc.trim_start_matches('-');
                        found_on_line.push((idx, format!("{b}-{suf}")));
                    }
                }
            }
            if found_on_line.len() == 1 {
                let (idx, slug) = found_on_line.remove(0);
                let rest = if idx + 1 < tokens.len() {
                    clean_display_label(&tokens[idx + 1..].join(" "))
                } else {
                    String::new()
                };
                let lbl = if rest.len() >= 3 && rest.len() <= 48 && !rest.contains("http") && !rest.starts_with("--") {
                    Some(rest)
                } else {
                    None
                };
                raw_pairs.push((slug, lbl));
            } else {
                for (_, slug) in found_on_line {
                    raw_pairs.push((slug, None));
                }
            }
        }
    }

    let mut order: Vec<String> = Vec::new();
    let mut labels: HashMap<String, String> = HashMap::new();
    let mut slug_groups: HashMap<String, BTreeMap<String, String>> = HashMap::new();
    let mut bare_slug: HashMap<String, String> = HashMap::new();

    for (slug, lbl) in raw_pairs {
        let (base, eff) = split_effort_suffix(&slug);
        if !order.contains(&base) {
            order.push(base.clone());
        }
        if let Some(l) = lbl {
            labels.entry(base.clone()).or_insert(l);
        }
        if let Some(e) = eff {
            slug_groups.entry(base).or_default().insert(e.to_string(), slug);
        } else {
            bare_slug.entry(base).or_insert(slug);
        }
    }

    let mut out = Vec::new();
    for base in order {
        let map = slug_groups.remove(&base).unwrap_or_default();
        let is_orch = base.to_ascii_lowercase().contains("orchestrator");
        let mut efforts: Vec<&str> = Vec::new();
        for key in ["low", "medium", "high", "xhigh"] {
            if map.contains_key(key) {
                efforts.push(key);
            }
        }
        let default_api = if let Some(b) = bare_slug.get(&base) {
            b.clone()
        } else if let Some(m) = map.get("medium").or_else(|| map.get("high")).or_else(|| map.get("low")).or_else(|| map.get("xhigh")) {
            m.clone()
        } else {
            base.clone()
        };
        let supports_effort = !is_orch;
        let final_efforts = if is_orch {
            Vec::new()
        } else if efforts.is_empty() {
            vec!["low", "medium", "high"]
        } else {
            efforts
        };
        let display = labels
            .remove(&base)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| prettify_model_name(&base));
        out.push(make_model_entry(
            "gemini",
            "agy",
            &base,
            &default_api,
            &display,
            final_efforts,
            map,
            supports_effort,
        ));
    }
    sort_models_vec(&mut out);
    out
}

pub fn parse_codex_models_cache(raw: &str) -> Vec<Value> {
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(arr) = v.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut ranked: Vec<(i64, Value)> = Vec::new();
    for item in arr {
        let Some(slug) = item.get("slug").or_else(|| item.get("id")).and_then(Value::as_str) else {
            continue;
        };
        let low = slug.to_ascii_lowercase();
        if low.is_empty()
            || low.contains("auto-review")
            || low.contains("reserve")
            || low.contains("embedding")
            || low.contains("moderation")
        {
            continue;
        }
        let vis = item.get("visibility").and_then(Value::as_str).unwrap_or("list");
        if vis != "list" && vis != "visible" {
            continue;
        }
        if item.get("supported_in_api").and_then(Value::as_bool) == Some(false) {
            continue;
        }
        let prio = item.get("priority").and_then(Value::as_i64).unwrap_or(50);
        let display = item
            .get("display_name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| prettify_model_name(slug));

        let mut efforts: Vec<&str> = Vec::new();
        if let Some(levels) = item
            .get("supported_reasoning_levels")
            .or_else(|| item.get("reasoning_levels"))
            .and_then(Value::as_array)
        {
            for lv in levels {
                let s = lv
                    .as_str()
                    .or_else(|| lv.get("effort").and_then(Value::as_str))
                    .unwrap_or("");
                match s {
                    "low" if !efforts.contains(&"low") => efforts.push("low"),
                    "medium" if !efforts.contains(&"medium") => efforts.push("medium"),
                    "high" if !efforts.contains(&"high") => efforts.push("high"),
                    "xhigh" | "max" if !efforts.contains(&"xhigh") => efforts.push("xhigh"),
                    _ => {}
                }
            }
        }
        if efforts.is_empty() {
            efforts = vec!["low", "medium", "high", "xhigh"];
        }
        ranked.push((
            prio,
            make_model_entry("openai", "codex", slug, slug, &display, efforts, BTreeMap::new(), true),
        ));
    }
    ranked.sort_by_key(|(p, _)| *p);
    ranked.into_iter().map(|(_, v)| v).collect()
}

fn read_codex_cache_models() -> Vec<Value> {
    let Some(dir) = codex_home_dir() else {
        return Vec::new();
    };
    let Ok(raw) = std::fs::read_to_string(dir.join("models_cache.json")) else {
        return Vec::new();
    };
    parse_codex_models_cache(&raw)
}

fn extract_codex_banner_model(stderr: &str) -> Option<String> {
    for line in stderr.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("model:").or_else(|| t.strip_prefix("Model:")) {
            let slug = rest.split_whitespace().next().unwrap_or("").trim();
            if is_valid_model_slug(slug) {
                return Some(slug.to_string());
            }
        }
    }
    None
}

async fn probe_cli_command(
    provider: &str,
    bin: &Path,
    args: &[&str],
    work_dir: Option<&Path>,
    include_gcp: bool,
) -> Result<(bool, Option<i32>, String, String), String> {
    let path_env = extended_path_env(Some(bin));
    let mut cmd = TokioCommand::new(bin);
    cmd.args(args)
        .env("PATH", &path_env)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    strip_provider_api_key_envs(&mut cmd, provider);
    if include_gcp {
        if let Some(proj) = effective_google_cloud_project() {
            cmd.env("GOOGLE_CLOUD_PROJECT", proj);
        }
    }
    configure_hidden_window(&mut cmd);
    if let Some(wd) = work_dir.filter(|p| p.is_dir()) {
        cmd.current_dir(wd);
    } else if let Some(home) = dirs::home_dir() {
        cmd.current_dir(home);
    }
    let out = timeout(MODEL_PROBE_TIMEOUT, cmd.output())
        .await
        .map_err(|_| "Тайм-аут проверки доступа к моделям".to_string())?
        .map_err(|e| redact_secrets(&e.to_string()))?;
    Ok((
        out.status.success(),
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

async fn fetch_gemini_api_models(http: &Client, key: &str) -> Result<Vec<Value>, String> {
    let resp = http
        .get("https://generativelanguage.googleapis.com/v1beta/models")
        .header("x-goog-api-key", key)
        .timeout(HTTP_MODELS_TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("Сетевая ошибка проверки моделей Gemini API: {e}"))?;
    let status = resp.status().as_u16();
    let v: Value = resp.json().await.map_err(|_| format!("Gemini API вернул HTTP {status}"))?;
    if !(200..300).contains(&status) {
        let msg = v.pointer("/error/message").and_then(Value::as_str).unwrap_or("проверь API-ключ");
        return Err(format!("Gemini API ({status}): {}", redact_secrets(msg).chars().take(160).collect::<String>()));
    }
    let mut models = Vec::new();
    if let Some(arr) = v.get("models").and_then(Value::as_array) {
        for it in arr {
            let supports_gen = it
                .get("supportedGenerationMethods")
                .and_then(Value::as_array)
                .is_some_and(|m| m.iter().any(|x| x.as_str() == Some("generateContent")));
            if !supports_gen {
                continue;
            }
            let raw_name = it.get("name").and_then(Value::as_str).unwrap_or("");
            let slug = raw_name.trim_start_matches("models/");
            let low = slug.to_ascii_lowercase();
            if !low.starts_with("gemini-") || low.contains("embedding") || low.contains("imagen") || low.contains("veo") || low.contains("tts") || low.contains("audio") {
                continue;
            }
            let display = it
                .get("displayName")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| prettify_model_name(slug));
            models.push(make_model_entry("gemini", "api", slug, slug, &display, vec!["low", "medium", "high"], BTreeMap::new(), false));
        }
    }
    models.reverse();
    models.truncate(16);
    Ok(models)
}

async fn fetch_openai_api_models(http: &Client, key: &str) -> Result<Vec<Value>, String> {
    let resp = http
        .get("https://api.openai.com/v1/models")
        .header("Authorization", format!("Bearer {key}"))
        .timeout(HTTP_MODELS_TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("Сетевая ошибка проверки моделей OpenAI API: {e}"))?;
    let status = resp.status().as_u16();
    let v: Value = resp.json().await.map_err(|_| format!("OpenAI API вернул HTTP {status}"))?;
    if !(200..300).contains(&status) {
        let msg = v.pointer("/error/message").and_then(Value::as_str).unwrap_or("проверь API-ключ");
        return Err(format!("OpenAI API ({status}): {}", redact_secrets(msg).chars().take(160).collect::<String>()));
    }
    let mut ids: Vec<(i64, String)> = Vec::new();
    if let Some(arr) = v.get("data").and_then(Value::as_array) {
        for it in arr {
            let Some(id) = it.get("id").and_then(Value::as_str) else {
                continue;
            };
            let low = id.to_ascii_lowercase();
            let is_chat = low.starts_with("gpt-") || low.starts_with("o1") || low.starts_with("o3") || low.starts_with("o4");
            let excluded = ["audio", "realtime", "transcribe", "tts", "image", "embedding", "whisper", "dall-e", "moderation", "instruct", "search", "diarize"]
                .iter()
                .any(|x| low.contains(x));
            if !is_chat || excluded || low.starts_with("gpt-3.5") {
                continue;
            }
            let created = it.get("created").and_then(Value::as_i64).unwrap_or(0);
            ids.push((created, id.to_string()));
        }
    }
    ids.sort_by(|a, b| b.0.cmp(&a.0));
    ids.truncate(16);
    Ok(ids
        .into_iter()
        .map(|(_, id)| {
            let name = prettify_model_name(&id);
            make_model_entry("openai", "api", &id, &id, &name, vec!["low", "medium", "high"], BTreeMap::new(), false)
        })
        .collect())
}

async fn fetch_anthropic_api_models(http: &Client, key: &str) -> Result<Vec<Value>, String> {
    let resp = http
        .get("https://api.anthropic.com/v1/models")
        .header("x-api-key", key)
        .header("anthropic-version", "2023-06-01")
        .timeout(HTTP_MODELS_TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("Сетевая ошибка проверки моделей Anthropic API: {e}"))?;
    let status = resp.status().as_u16();
    let v: Value = resp.json().await.map_err(|_| format!("Anthropic API вернул HTTP {status}"))?;
    if !(200..300).contains(&status) {
        let msg = v.pointer("/error/message").and_then(Value::as_str).unwrap_or("проверь API-ключ");
        return Err(format!("Anthropic API ({status}): {}", redact_secrets(msg).chars().take(160).collect::<String>()));
    }
    let mut models = Vec::new();
    if let Some(arr) = v.get("data").and_then(Value::as_array) {
        for it in arr {
            let Some(id) = it.get("id").and_then(Value::as_str) else {
                continue;
            };
            let display = it
                .get("display_name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| prettify_model_name(id));
            models.push(make_model_entry("anthropic", "api", id, id, &display, vec!["low", "medium", "high"], BTreeMap::new(), false));
        }
    }
    models.truncate(16);
    Ok(models)
}

async fn discover_google(http: &Client, work_dir: Option<&Path>) -> Value {
    let cfg = load_config();
    let has_api_key = cfg.gemini_key.as_deref().is_some_and(|k| !k.is_empty());
    let st = check_cli_auth_status("gemini").await;
    let authed = st.get("authenticated").and_then(Value::as_bool).unwrap_or(false);
    let engine = st.get("engine").and_then(Value::as_str).unwrap_or("");

    // 1. Приоритет — официальный Antigravity CLI (`agy`) для личных аккаунтов и подписок Google AI Pro / Ultra.
    if authed && engine == "agy" {
        if let Some(bin) = find_cli_binary("agy") {
            let path_env = extended_path_env(Some(&bin));
            let mut cmd = TokioCommand::new(&bin);
            cmd.arg("models")
                .env("PATH", &path_env)
                .env("NO_COLOR", "1")
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            strip_provider_api_key_envs(&mut cmd, "gemini");
            configure_hidden_window(&mut cmd);
            match timeout(MODEL_LIST_TIMEOUT, cmd.output()).await {
                Ok(Ok(out)) if out.status.success() => {
                    let so = String::from_utf8_lossy(&out.stdout);
                    let parsed = parse_agy_models_output(&so);
                    if !parsed.is_empty() {
                        return json!({
                            "provider": "gemini",
                            "engine": "agy",
                            "group_label": "Google · Gemini",
                            "authenticated": true,
                            "plan": Value::Null,
                            "reason": Value::Null,
                            "needs_agy": false,
                            "models": parsed
                        });
                    }
                    if !so.trim().is_empty() {
                        let fallback = vec![make_model_entry(
                            "gemini",
                            "agy",
                            "agy-default",
                            "",
                            "Antigravity (по умолчанию)",
                            vec!["low", "medium", "high", "xhigh"],
                            BTreeMap::new(),
                            true,
                        )];
                        return json!({
                            "provider": "gemini",
                            "engine": "agy",
                            "group_label": "Google · Gemini",
                            "authenticated": true,
                            "plan": Value::Null,
                            "reason": Value::Null,
                            "needs_agy": false,
                            "models": fallback
                        });
                    }
                    if !has_api_key {
                        return json!({
                            "provider": "gemini",
                            "engine": "agy",
                            "group_label": "Google · Gemini",
                            "authenticated": true,
                            "plan": Value::Null,
                            "reason": "Модуль входа Google (agy) вернул пустой список моделей для этого аккаунта (можно добавить API-ключ AI Studio).",
                            "needs_agy": false,
                            "models": []
                        });
                    }
                }
                Ok(Ok(out)) if !has_api_key => {
                    let so = String::from_utf8_lossy(&out.stdout);
                    let se = String::from_utf8_lossy(&out.stderr);
                    let (msg, _) = classify_cli_error("gemini", out.status.code(), &se, &so);
                    return json!({
                        "provider": "gemini",
                        "engine": "agy",
                        "group_label": "Google · Gemini",
                        "authenticated": true,
                        "plan": Value::Null,
                        "reason": msg,
                        "needs_agy": false,
                        "models": []
                    });
                }
                Ok(Err(e)) if !has_api_key => {
                    return json!({
                        "provider": "gemini",
                        "engine": "agy",
                        "group_label": "Google · Gemini",
                        "authenticated": true,
                        "plan": Value::Null,
                        "reason": format!("Не удалось запустить `agy models`: {}", redact_secrets(&e.to_string())),
                        "needs_agy": false,
                        "models": []
                    });
                }
                Err(_) if !has_api_key => {
                    return json!({
                        "provider": "gemini",
                        "engine": "agy",
                        "group_label": "Google · Gemini",
                        "authenticated": true,
                        "plan": Value::Null,
                        "reason": "Тайм-аут команды `agy models` (12 с).",
                        "needs_agy": false,
                        "models": []
                    });
                }
                _ => {}
            }
        }
    }

    // 2. Устаревший для consumer-подписок Gemini CLI (Cloud / Code Assist). Проверяем реальным пробным вызовом.
    if authed && engine == "gemini" {
        if let Some(bin) = find_cli_binary("gemini") {
            match probe_cli_command("gemini", &bin, &["-p", "Reply with OK"], work_dir, true).await {
                Ok((true, _, so, _)) if !so.trim().is_empty() => {
                    let cfg_model = gemini_home_dir()
                        .and_then(|d| std::fs::read(d.join("settings.json")).ok())
                        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                        .and_then(|v| v.pointer("/model/name").or_else(|| v.get("model")).and_then(Value::as_str).map(str::to_string))
                        .filter(|m| is_valid_model_slug(m));
                    let (id, api, name) = match cfg_model {
                        Some(m) => {
                            let n = prettify_model_name(&m);
                            (m.clone(), m, n)
                        }
                        None => (
                            "gemini-cli-default".to_string(),
                            String::new(),
                            "Gemini CLI (аккаунт)".to_string(),
                        ),
                    };
                    return json!({
                        "provider": "gemini",
                        "engine": "gemini",
                        "group_label": "Google · Gemini CLI",
                        "authenticated": true,
                        "plan": "Cloud / Code Assist",
                        "reason": Value::Null,
                        "needs_agy": false,
                        "models": [make_model_entry("gemini", "gemini", &id, &api, &name, vec!["low", "medium", "high"], BTreeMap::new(), false)]
                    });
                }
                Ok((_, code, so, se)) if !has_api_key => {
                    let (msg, kind) = classify_cli_error("gemini", code, &se, &so);
                    let reason = if kind == "needs_agy" || find_cli_binary("agy").is_none() {
                        format!("{msg} Можно войти через API-ключ Google AI Studio (без Antigravity) или подключить консольный модуль agy.")
                    } else {
                        msg
                    };
                    return json!({
                        "provider": "gemini",
                        "engine": "gemini",
                        "group_label": "Google · Gemini CLI",
                        "authenticated": true,
                        "plan": Value::Null,
                        "reason": reason,
                        "needs_agy": find_cli_binary("agy").is_none(),
                        "models": []
                    });
                }
                Err(e) if !has_api_key => {
                    return json!({
                        "provider": "gemini",
                        "engine": "gemini",
                        "group_label": "Google · Gemini CLI",
                        "authenticated": true,
                        "plan": Value::Null,
                        "reason": format!("Gemini CLI: {e}. Можно использовать API-ключ AI Studio (без Antigravity) или модуль agy."),
                        "needs_agy": find_cli_binary("agy").is_none(),
                        "models": []
                    });
                }
                _ => {}
            }
        }
    }

    // 3. Прямой API-ключ Gemini (работает без Antigravity и без CLI)
    if let Some(key) = cfg.gemini_key.as_deref().filter(|k| !k.is_empty()) {
        return match fetch_gemini_api_models(http, key).await {
            Ok(models) => json!({
                "provider": "gemini",
                "engine": "api",
                "group_label": "Google · API",
                "authenticated": true,
                "plan": "API key",
                "reason": if models.is_empty() { json!("По этому ключу не найдено доступных моделей.") } else { Value::Null },
                "needs_agy": false,
                "models": models
            }),
            Err(e) => json!({
                "provider": "gemini",
                "engine": "api",
                "group_label": "Google · API",
                "authenticated": false,
                "plan": "API key",
                "reason": e,
                "needs_agy": false,
                "models": []
            }),
        };
    }

    let need_agy = find_cli_binary("agy").is_none();
    json!({
        "provider": "gemini",
        "engine": if need_agy { "none" } else { "agy" },
        "group_label": "Google",
        "authenticated": false,
        "plan": Value::Null,
        "reason": if need_agy { "Войди через аккаунт Google или добавь API-ключ AI Studio" } else { "Не выполнен вход через Google" },
        "needs_agy": need_agy,
        "models": []
    })
}

async fn discover_openai(http: &Client, work_dir: Option<&Path>) -> Value {
    let cfg = load_config();
    let has_api_key = cfg.openai_key.as_deref().is_some_and(|k| !k.is_empty());
    let st = check_cli_auth_status("openai").await;
    let authed = st.get("authenticated").and_then(Value::as_bool).unwrap_or(false);
    let method = st.get("auth_method").and_then(Value::as_str).unwrap_or("none");

    if authed {
        if let Some(bin) = find_cli_binary("codex") {
            let plan_raw = if method == "chatgpt_oauth" {
                detect_codex_plan_tier()
            } else {
                Some("api".to_string())
            };
            let plan_lbl = plan_raw.as_deref().map(format_plan_label);
            let is_paid = matches!(
                plan_raw.as_deref(),
                Some("plus" | "pro" | "team" | "business" | "enterprise" | "edu" | "api")
            );
            let is_free_or_go = matches!(plan_raw.as_deref(), Some("free" | "go"));
            let cached_models = read_codex_cache_models();

            // На подтверждённом платном тарифе доверяем официальному каталогу ~/.codex/models_cache.json.
            if is_paid && !cached_models.is_empty() {
                return json!({
                    "provider": "openai",
                    "engine": "codex",
                    "group_label": "OpenAI · Codex",
                    "authenticated": true,
                    "plan": plan_lbl,
                    "reason": Value::Null,
                    "models": cached_models
                });
            }

            // Для Free/Go, неизвестного тарифа (Keychain) или пустого кэша выполняем однократную живую проверку,
            // чтобы никогда не показывать платные/недоступные модели без подписки.
            match probe_cli_command("openai", &bin, &["exec", "--skip-git-repo-check", "Reply with OK"], work_dir, false).await {
                Ok((true, _, so, se)) if !so.trim().is_empty() => {
                    let banner_slug = extract_codex_banner_model(&se);
                    let fresh_cache = if is_free_or_go { Vec::new() } else { read_codex_cache_models() };
                    let models = if !fresh_cache.is_empty() {
                        fresh_cache
                    } else if let Some(slug) = banner_slug {
                        let name = prettify_model_name(&slug);
                        vec![make_model_entry("openai", "codex", &slug, &slug, &name, vec!["low", "medium", "high"], BTreeMap::new(), true)]
                    } else {
                        vec![make_model_entry("openai", "codex", "codex-default", "", "Codex (по умолчанию)", vec!["low", "medium", "high"], BTreeMap::new(), true)]
                    };
                    return json!({
                        "provider": "openai",
                        "engine": "codex",
                        "group_label": "OpenAI · Codex",
                        "authenticated": true,
                        "plan": plan_lbl,
                        "reason": Value::Null,
                        "models": models
                    });
                }
                Ok((_, code, so, se)) if !has_api_key => {
                    let (msg, _) = classify_cli_error("openai", code, &se, &so);
                    let reason = if is_free_or_go {
                        format!(
                            "Тариф ChatGPT {} — без подписки Plus/Pro модели в Codex CLI недоступны (можно добавить OpenAI API-ключ).",
                            plan_lbl.as_deref().unwrap_or("Free")
                        )
                    } else {
                        msg
                    };
                    return json!({
                        "provider": "openai",
                        "engine": "codex",
                        "group_label": "OpenAI · Codex",
                        "authenticated": true,
                        "plan": plan_lbl,
                        "reason": reason,
                        "models": []
                    });
                }
                Err(e) if !has_api_key => {
                    return json!({
                        "provider": "openai",
                        "engine": "codex",
                        "group_label": "OpenAI · Codex",
                        "authenticated": true,
                        "plan": plan_lbl,
                        "reason": if is_free_or_go {
                            "Тариф ChatGPT Free — доступ к Codex CLI не подтверждён.".to_string()
                        } else {
                            format!("Codex CLI: {e}")
                        },
                        "models": []
                    });
                }
                _ => {}
            }
        }
    }
    if let Some(key) = cfg.openai_key.as_deref().filter(|k| !k.is_empty()) {
        return match fetch_openai_api_models(http, key).await {
            Ok(models) => json!({
                "provider": "openai",
                "engine": "api",
                "group_label": "OpenAI · API",
                "authenticated": true,
                "plan": "API key",
                "reason": if models.is_empty() { json!("По этому ключу не найдено доступных чат-моделей.") } else { Value::Null },
                "models": models
            }),
            Err(e) => json!({
                "provider": "openai",
                "engine": "api",
                "group_label": "OpenAI · API",
                "authenticated": false,
                "plan": "API key",
                "reason": e,
                "models": []
            }),
        };
    }

    json!({
        "provider": "openai",
        "engine": "none",
        "group_label": "OpenAI",
        "authenticated": false,
        "plan": Value::Null,
        "reason": "Не выполнен вход через ChatGPT",
        "models": []
    })
}

async fn discover_anthropic(http: &Client, work_dir: Option<&Path>) -> Value {
    let cfg = load_config();
    let has_api_key = cfg.anthropic_key.as_deref().is_some_and(|k| !k.is_empty());
    let st = check_cli_auth_status("anthropic").await;
    let authed = st.get("authenticated").and_then(Value::as_bool).unwrap_or(false);
    let sub_raw = st
        .get("subscription_type")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let plan_lbl = sub_raw.as_deref().map(format_plan_label);

    if authed {
        if !has_api_key && matches!(sub_raw.as_deref(), Some("free" | "none")) {
            return json!({
                "provider": "anthropic",
                "engine": "claude",
                "group_label": "Anthropic · Claude",
                "authenticated": true,
                "plan": plan_lbl,
                "reason": "Аккаунт Claude без подписки Pro/Max — модели Claude Code недоступны.",
                "models": []
            });
        }
        if let Some(bin) = find_cli_binary("claude") {
            match probe_cli_command(
                "anthropic",
                &bin,
                &["-p", "Reply with OK", "--max-turns", "1", "--output-format", "json"],
                work_dir,
                false,
            )
            .await
            {
                Ok((true, _, so, _)) => {
                    let mut models = Vec::new();
                    if let Some(jstart) = so.find('{') {
                        if let Some(v) = serde_json::Deserializer::from_str(&so[jstart..])
                            .into_iter::<Value>()
                            .next()
                            .and_then(Result::ok)
                        {
                            if v.get("is_error").and_then(Value::as_bool) == Some(true) {
                                let emsg = v.get("result").and_then(Value::as_str).unwrap_or("нет доступа к моделям Claude Code");
                                return json!({
                                    "provider": "anthropic",
                                    "engine": "claude",
                                    "group_label": "Anthropic · Claude",
                                    "authenticated": true,
                                    "plan": plan_lbl,
                                    "reason": redact_secrets(emsg).chars().take(200).collect::<String>(),
                                    "models": []
                                });
                            }
                            if let Some(usage) = v.get("modelUsage").and_then(Value::as_object) {
                                for slug in usage.keys() {
                                    if is_valid_model_slug(slug) {
                                        let name = prettify_model_name(slug);
                                        models.push(make_model_entry("anthropic", "claude", slug, slug, &name, vec!["low", "medium", "high"], BTreeMap::new(), false));
                                    }
                                }
                            }
                        }
                    }
                    if models.is_empty() {
                        models.push(make_model_entry("anthropic", "claude", "claude-default", "", "Claude Code (по умолчанию)", vec!["low", "medium", "high"], BTreeMap::new(), false));
                    }
                    return json!({
                        "provider": "anthropic",
                        "engine": "claude",
                        "group_label": "Anthropic · Claude",
                        "authenticated": true,
                        "plan": plan_lbl,
                        "reason": Value::Null,
                        "models": models
                    });
                }
                Ok((_, code, so, se)) if !has_api_key => {
                    let (msg, _) = classify_cli_error("anthropic", code, &se, &so);
                    return json!({
                        "provider": "anthropic",
                        "engine": "claude",
                        "group_label": "Anthropic · Claude",
                        "authenticated": true,
                        "plan": plan_lbl,
                        "reason": msg,
                        "models": []
                    });
                }
                Err(e) if !has_api_key => {
                    return json!({
                        "provider": "anthropic",
                        "engine": "claude",
                        "group_label": "Anthropic · Claude",
                        "authenticated": true,
                        "plan": plan_lbl,
                        "reason": format!("Claude Code: {e}"),
                        "models": []
                    });
                }
                _ => {}
            }
        }
    }
    if let Some(key) = cfg.anthropic_key.as_deref().filter(|k| !k.is_empty()) {
        return match fetch_anthropic_api_models(http, key).await {
            Ok(models) => json!({
                "provider": "anthropic",
                "engine": "api",
                "group_label": "Anthropic · API",
                "authenticated": true,
                "plan": "API key",
                "reason": if models.is_empty() { json!("По этому ключу не найдено доступных моделей.") } else { Value::Null },
                "models": models
            }),
            Err(e) => json!({
                "provider": "anthropic",
                "engine": "api",
                "group_label": "Anthropic · API",
                "authenticated": false,
                "plan": "API key",
                "reason": e,
                "models": []
            }),
        };
    }

    json!({
        "provider": "anthropic",
        "engine": "none",
        "group_label": "Anthropic",
        "authenticated": false,
        "plan": Value::Null,
        "reason": "Не выполнен вход через Claude",
        "models": []
    })
}


fn extract_model_version(raw: &str) -> (i32, i32) {
    let bytes = raw.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut best: (i32, i32) = (0, 0);
    while i < len {
        let prev_ok = i == 0 || !bytes[i - 1].is_ascii_digit();
        if prev_ok && bytes[i].is_ascii_digit() {
            let s1 = i;
            while i < len && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let d1_len = i - s1;
            if d1_len >= 1 && d1_len <= 2 {
                let maj: i32 = raw[s1..i].parse().unwrap_or(0);
                let mut min: i32 = 0;
                if i + 1 < len && (bytes[i] == b'.' || bytes[i] == b'-') && bytes[i + 1].is_ascii_digit() {
                    let s2 = i + 1;
                    let mut j = s2;
                    while j < len && bytes[j].is_ascii_digit() {
                        j += 1;
                    }
                    let d2_len = j - s2;
                    if d2_len >= 1 && d2_len <= 2 && !(j < len && bytes[j].eq_ignore_ascii_case(&b'b')) {
                        min = raw[s2..j].parse().unwrap_or(0);
                        i = j;
                    }
                }
                if maj > 0 && maj <= 20 && (maj, min) > best {
                    best = (maj, min);
                }
            }
        } else {
            i += 1;
        }
    }
    best
}

fn model_sort_key(v: &Value) -> (u8, u8, i32, i32, u8, String) {
    let id = v.get("id").and_then(Value::as_str).unwrap_or("");
    let api = v.get("api").and_then(Value::as_str).unwrap_or("");
    let name = v.get("name").and_then(Value::as_str).unwrap_or(id);
    let fam = v.get("family").and_then(Value::as_str).unwrap_or("");
    let raw = format!("{id} {api} {name}").to_ascii_lowercase();

    let is_agent = raw.contains("orchestrator");
    let fam_ord: u8 = if is_agent {
        3
    } else if fam == "claude" || raw.contains("claude") || raw.contains("opus") || raw.contains("sonnet") || raw.contains("haiku") {
        1
    } else if fam == "openai" || raw.contains("gpt") || raw.contains("codex") || raw.starts_with("o1") || raw.starts_with("o3") || raw.starts_with("o4") || raw.contains(" o1") || raw.contains(" o3") || raw.contains(" o4") {
        2
    } else {
        0
    };

    let has_mini = raw.contains("mini");
    let has_nano = raw.contains("nano");
    let has_lite = raw.contains("lite");
    let is_legacy = raw.contains("legacy")
        || raw.contains("deprecat")
        || raw.contains("leaving")
        || raw.contains("gemini-1.0")
        || raw.contains("gemini-1.5")
        || raw.contains("gpt-3.5")
        || raw.contains("claude-2")
        || raw.contains("claude-3-opus")
        || raw.contains("claude-3-sonnet");

    let tier: u8 = if is_agent {
        90
    } else if is_legacy {
        55
    } else if raw.contains("ultra") {
        6
    } else if raw.contains("neon") || raw.contains("opus") || (raw.contains("gpt-5") && !has_mini && !has_nano && !raw.contains("codex")) {
        8
    } else if raw.contains("astra") {
        9
    } else if raw.contains("pro") && !has_lite && !has_mini && !raw.contains("flash") {
        12
    } else if raw.contains("codex") {
        14
    } else if raw.contains("carbon") || raw.contains("sonnet") {
        16
    } else if raw.contains("sol") && !raw.contains("solution") {
        17
    } else if (raw.contains("gpt-4.1") || raw.contains("gpt-4o")) && !has_mini && !has_nano {
        18
    } else if raw.contains("argon") {
        20
    } else if raw.contains("terra") {
        21
    } else if raw.contains("o4") || raw.contains("o3") || raw.contains("o1") {
        if has_mini { 26 } else { 22 }
    } else if raw.contains("hydrogen") {
        28
    } else if (raw.contains("flash") && !has_lite) || raw.contains("haiku") || has_mini {
        30
    } else if raw.contains("luna") {
        31
    } else if has_lite || has_nano {
        35
    } else if raw.contains("gpt-oss") || raw.contains("gemma") || raw.contains("-oss") {
        38
    } else {
        24
    };

    let (maj, min) = extract_model_version(&raw);
    let preview_pen: u8 = if raw.contains("preview") || raw.contains("-exp") || raw.contains("beta") || raw.contains("alpha") {
        1
    } else {
        0
    };
    (fam_ord, tier, -maj, -min, preview_pen, name.to_ascii_lowercase())
}

fn sort_models_vec(list: &mut [Value]) {
    list.sort_by(|a, b| model_sort_key(a).cmp(&model_sort_key(b)));
}

pub async fn discover_all_models(http: &Client, workspace_cwd: Option<&Path>, force_refresh: bool) -> Value {
    if force_refresh {
        invalidate_model_cache(None);
    }
    let wd = workspace_cwd.map(Path::to_path_buf);

    let hg = {
        let h = http.clone();
        let w = wd.clone();
        tokio::spawn(async move {
            if let Some(c) = get_cached("gemini") {
                return c;
            }
            let d = discover_google(&h, w.as_deref()).await;
            put_cached("gemini", &d);
            d
        })
    };
    let ho = {
        let h = http.clone();
        let w = wd.clone();
        tokio::spawn(async move {
            if let Some(c) = get_cached("openai") {
                return c;
            }
            let d = discover_openai(&h, w.as_deref()).await;
            put_cached("openai", &d);
            d
        })
    };
    let ha = {
        let h = http.clone();
        let w = wd;
        tokio::spawn(async move {
            if let Some(c) = get_cached("anthropic") {
                return c;
            }
            let d = discover_anthropic(&h, w.as_deref()).await;
            put_cached("anthropic", &d);
            d
        })
    };

    let g = hg.await.unwrap_or_else(|_| json!({ "provider": "gemini", "models": [], "reason": "Ошибка проверки Google" }));
    let o = ho.await.unwrap_or_else(|_| json!({ "provider": "openai", "models": [], "reason": "Ошибка проверки OpenAI" }));
    let a = ha.await.unwrap_or_else(|_| json!({ "provider": "anthropic", "models": [], "reason": "Ошибка проверки Anthropic" }));

    let mut all_models: Vec<Value> = Vec::new();
    for prov in [&g, &o, &a] {
        if let Some(arr) = prov.get("models").and_then(Value::as_array) {
            all_models.extend(arr.iter().cloned());
        }
    }
    sort_models_vec(&mut all_models);

    json!({
        "verified": true,
        "models": all_models,
        "providers": {
            "gemini": g,
            "openai": o,
            "anthropic": a
        }
    })
}

#[cfg(test)]
mod model_discovery_tests {
    use super::*;

    #[test]
    fn decodes_jwt_plan_claim() {
        // {"https://api.openai.com/auth":{"chatgpt_plan_type":"free"}}
        let jwt = "eyJhbGciOiJub25lIn0.eyJodHRwczovL2FwaS5vcGVuYWkuY29tL2F1dGgiOnsiY2hhdGdwdF9wbGFuX3R5cGUiOiJmcmVlIn19.sig";
        assert_eq!(extract_plan_from_jwt_payload(jwt).as_deref(), Some("free"));
    }

    #[test]
    fn groups_agy_models_by_effort_suffix() {
        let sample = "\
gemini-4-neon-low       Gemini 4 Neon (Low)
gemini-4-neon-medium    Gemini 4 Neon (Medium)
gemini-4-neon-high      Gemini 4 Neon (High)
gemini-4-neon-xhigh     Gemini 4 Neon (Extra High)
gemini-pro-orchestrator Orchestrator
claude-sonnet-5-5-high  Claude Sonnet 5.5 (High)
";
        let list = parse_agy_models_output(sample);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0]["id"], "gemini-4-neon");
        assert_eq!(list[0]["effort_slugs"]["xhigh"], "gemini-4-neon-xhigh");
        assert_eq!(list[1]["supports_effort"], false);
        assert_eq!(list[2]["family"], "claude");
    }

    #[test]
    fn filters_codex_models_cache_visibility() {
        let raw = r#"{"models":[
            {"slug":"codex-auto-review","display_name":"Auto Review","visibility":"list","priority":1},
            {"slug":"gpt-6.1-sol","display_name":"GPT-6.1 Sol","visibility":"list","priority":2,"supported_in_api":true},
            {"slug":"hidden-exp","display_name":"Hidden","visibility":"hide","priority":0}
        ]}"#;
        let list = parse_codex_models_cache(raw);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["id"], "gpt-6.1-sol");
    }
}

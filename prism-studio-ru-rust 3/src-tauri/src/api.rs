// Клиент официальных API Gemini, OpenAI (ChatGPT) и Anthropic (строго один ключ на провайдера, без ротации).
use crate::config::load_config;
use reqwest::Client;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tokio::io::AsyncReadExt;

static ACTIVE_REQ_GEN: AtomicU64 = AtomicU64::new(0);
static CANCEL_REQ_GEN: AtomicU64 = AtomicU64::new(0);
static CANCELLED_REQ_IDS: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
const CANCELLED_REQ_TTL_SECS: u64 = 1800;

fn cancelled_req_map() -> &'static Mutex<HashMap<String, Instant>> {
    CANCELLED_REQ_IDS.get_or_init(|| Mutex::new(HashMap::new()))
}
const MAX_CLI_OUTPUT_BYTES: u64 = 8 * 1024 * 1024; // 8 MiB per pipe
pub const MAX_AI_REQUEST_TIMEOUT_SECS: u64 = 0; // 0 = без общего жёсткого лимита по умолчанию
pub const MAX_CONFIGURABLE_TIMEOUT_SECS: u64 = 86_400; // до 24 часов, если лимит включён вручную
pub const DEFAULT_AI_STALL_TIMEOUT_SECS: u64 = 300; // защита от зависаний: 5 мин полной тишины
pub const MIN_AI_STALL_TIMEOUT_SECS: u64 = 30;
static ACTIVE_STALL_TIMEOUT_SECS: AtomicU64 = AtomicU64::new(DEFAULT_AI_STALL_TIMEOUT_SECS);

pub fn effective_timeout_secs(timeout_secs: Option<u64>) -> u64 {
    effective_total_timeout_secs(timeout_secs).unwrap_or(0)
}

/// Общий лимит времени на запрос (`None` = без лимита, пока есть активность).
pub fn effective_total_timeout_secs(timeout_secs: Option<u64>) -> Option<u64> {
    match timeout_secs {
        Some(secs) if secs > 0 => Some(secs.clamp(30, MAX_CONFIGURABLE_TIMEOUT_SECS)),
        _ => None,
    }
}

/// Лимит полной тишины (без вывода в stdout/stderr). `Some(0)` отключает защиту от зависаний.
pub fn effective_stall_timeout_secs(stall_secs: Option<u64>) -> Option<u64> {
    match stall_secs {
        Some(0) => None,
        Some(secs) => Some(secs.clamp(MIN_AI_STALL_TIMEOUT_SECS, MAX_CONFIGURABLE_TIMEOUT_SECS)),
        None => {
            let cur = ACTIVE_STALL_TIMEOUT_SECS.load(Ordering::Relaxed);
            if cur == 0 {
                None
            } else {
                Some(cur.clamp(MIN_AI_STALL_TIMEOUT_SECS, MAX_CONFIGURABLE_TIMEOUT_SECS))
            }
        }
    }
}

pub fn set_active_stall_timeout_secs(stall_secs: Option<u64>) {
    let val = match stall_secs {
        Some(0) => 0,
        Some(secs) => secs.clamp(MIN_AI_STALL_TIMEOUT_SECS, MAX_CONFIGURABLE_TIMEOUT_SECS),
        None => DEFAULT_AI_STALL_TIMEOUT_SECS,
    };
    ACTIVE_STALL_TIMEOUT_SECS.store(val, Ordering::Relaxed);
}

fn header_retry_after_secs(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&n| n > 0)
        .map(|n| n.clamp(5, 600))
}

pub fn begin_request() -> u64 {
    ACTIVE_REQ_GEN.fetch_add(1, Ordering::SeqCst) + 1
}

pub fn cancel_active_request() -> Value {
    let cur = ACTIVE_REQ_GEN.load(Ordering::SeqCst);
    CANCEL_REQ_GEN.store(cur, Ordering::SeqCst);
    json!({ "ok": true, "cancelled_gen": cur })
}

pub fn cancel_request_by_id(req_id: &str) -> Value {
    let trimmed = req_id.trim();
    if trimmed.is_empty() {
        return cancel_active_request();
    }
    let now = Instant::now();
    let ttl = Duration::from_secs(CANCELLED_REQ_TTL_SECS);
    let mut map = cancelled_req_map().lock().unwrap_or_else(|e| e.into_inner());
    map.retain(|_, ts| now.saturating_duration_since(*ts) <= ttl);
    map.insert(trimmed.to_string(), now);
    json!({ "ok": true, "cancelled_req_id": trimmed })
}

pub fn is_cancel_requested(gen: u64) -> bool {
    gen > 0 && CANCEL_REQ_GEN.load(Ordering::SeqCst) >= gen
}

pub fn is_req_cancelled(gen: u64, req_id: Option<&str>) -> bool {
    if is_cancel_requested(gen) {
        return true;
    }
    if let Some(rid) = req_id.map(str::trim).filter(|s| !s.is_empty()) {
        let map = cancelled_req_map().lock().unwrap_or_else(|e| e.into_inner());
        return map.contains_key(rid);
    }
    false
}

pub fn clear_cancelled_req(req_id: Option<&str>) {
    if let Some(rid) = req_id.map(str::trim).filter(|s| !s.is_empty()) {
        let mut map = cancelled_req_map().lock().unwrap_or_else(|e| e.into_inner());
        map.remove(rid);
    }
}

pub fn default_clean_work_dir() -> Option<std::path::PathBuf> {
    dirs::home_dir().map(|h| {
        let d = h.join("PrismProjects");
        let _ = std::fs::create_dir_all(&d);
        d
    })
}

async fn send_http_cancelable(
    mut req: reqwest::RequestBuilder,
    timeout_secs: Option<u64>,
    provider: &str,
    model: Option<&str>,
    err_prefix: &str,
) -> Result<reqwest::Response, String> {
    let total_limit = effective_total_timeout_secs(timeout_secs);
    let stall_limit = effective_stall_timeout_secs(None);
    let applied_limit = match (total_limit, stall_limit) {
        (Some(t), Some(s)) => Some(t.min(s)),
        (Some(t), None) => Some(t),
        (None, Some(s)) => Some(s),
        (None, None) => None,
    };
    let is_stall_cap = match (total_limit, stall_limit) {
        (None, Some(_)) => true,
        (Some(t), Some(s)) => s < t,
        _ => false,
    };
    if let Some(secs) = applied_limit {
        req = req.timeout(Duration::from_secs(secs));
    }
    let req_gen = begin_request();
    let started = tokio::time::Instant::now();
    let task = tokio::spawn(async move { req.send().await });
    while !task.is_finished() {
        if is_cancel_requested(req_gen) {
            task.abort();
            return Err("Запрос отменён пользователем.".to_string());
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    match task.await {
        Ok(Ok(resp)) => Ok(resp),
        Ok(Err(e)) => {
            let detail = format!("{err_prefix}: {}", crate::oauth::redact_secrets(&e.to_string()));
            let se = if e.is_timeout() {
                let elapsed_s = started.elapsed().as_secs();
                let secs = applied_limit.unwrap_or(elapsed_s);
                if is_stall_cap {
                    crate::oauth::StructuredError::stall_timeout(provider, model, secs, elapsed_s, &detail)
                } else {
                    crate::oauth::StructuredError::timeout(provider, model, secs, &detail)
                }
            } else {
                crate::oauth::StructuredError::network(provider, model, &detail)
            };
            Err(crate::oauth::format_structured_error(&se))
        }
        Err(_) => Err("Запрос отменён пользователем.".to_string()),
    }
}

pub fn build_client_with_proxy(proxy_cfg: &crate::config::ProxyConfig) -> Result<Client, String> {
    let builder = Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .user_agent("PrismBlackRU/4.0.0")
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 4 {
                return attempt.stop();
            }
            let next = attempt.url();
            if next.scheme() != "https" || !crate::policy::validate_public_url(next.as_str()).allowed {
                return attempt.error("Небезопасный редирект заблокирован политикой безопасности");
            }
            attempt.follow()
        }));
    let builder = crate::config::apply_proxy_to_client_builder(builder, proxy_cfg)?;
    builder
        .build()
        .map_err(|e| format!("Не удалось инициализировать HTTP-клиент с прокси: {}", crate::oauth::redact_secrets(&e.to_string())))
}

pub fn build_client() -> Client {
    let cfg = crate::config::active_proxy();
    build_client_with_proxy(&cfg).unwrap_or_else(|_| Client::new())
}

fn scrub_draft_secret(raw: &str, password: &str) -> String {
    let mut s = crate::oauth::redact_secrets(raw);
    if password.len() >= 3 {
        s = s.replace(password, "[redacted]");
        let encoded = crate::config::percent_encode_userinfo(password);
        if encoded.len() >= 3 {
            s = s.replace(&encoded, "[redacted]");
        }
    }
    s
}

pub async fn test_proxy_connection(draft: &crate::config::ProxyConfig) -> Value {
    let mut probe = draft.normalized();
    probe.enabled = true;
    if let Err(err) = probe.validate() {
        return json!({
            "ok": false,
            "error": err,
            "endpoint": probe.display_endpoint()
        });
    }
    let endpoint = probe.display_endpoint();
    let proxy_opt = match probe.build_reqwest_proxy(false) {
        Ok(p) => p,
        Err(err) => {
            return json!({
                "ok": false,
                "error": scrub_draft_secret(&err, &probe.password),
                "endpoint": endpoint
            });
        }
    };
    let mut builder = Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(12))
        .user_agent("PrismBlackRU/4.0.0")
        .redirect(reqwest::redirect::Policy::none());
    if let Some(proxy) = proxy_opt {
        builder = builder.proxy(proxy);
    }
    let client = match builder.build() {
        Ok(c) => c,
        Err(err) => {
            return json!({
                "ok": false,
                "error": format!("Ошибка конфигурации прокси: {}", scrub_draft_secret(&err.to_string(), &probe.password)),
                "endpoint": endpoint
            });
        }
    };

    let targets = [
        ("https://clients3.google.com/generate_204", "Google"),
        ("https://api.openai.com/v1/models", "OpenAI"),
    ];
    let mut last_err = String::new();
    let mut last_ms: u64 = 0;

    for (url, label) in targets {
        let started = std::time::Instant::now();
        match client.head(url).send().await {
            Ok(resp) => {
                let ms = started.elapsed().as_millis() as u64;
                let status = resp.status().as_u16();
                if status == 407 {
                    return json!({
                        "ok": false,
                        "status": status,
                        "latency_ms": ms,
                        "target": label,
                        "endpoint": endpoint,
                        "error": "Прокси требует авторизацию (HTTP 407): проверь логин и пароль."
                    });
                }
                if status < 500 {
                    return json!({
                        "ok": true,
                        "status": status,
                        "latency_ms": ms,
                        "target": label,
                        "endpoint": endpoint
                    });
                }
                last_ms = ms;
                last_err = format!("Прокси вернул HTTP {status} при обращении к {label}.");
            }
            Err(err) => {
                last_ms = started.elapsed().as_millis() as u64;
                let clean = scrub_draft_secret(&err.to_string(), &probe.password);
                let low = clean.to_ascii_lowercase();
                if low.contains("407") || low.contains("unsuccessful tunnel") && low.contains("auth") {
                    return json!({
                        "ok": false,
                        "status": 407,
                        "latency_ms": last_ms,
                        "target": label,
                        "endpoint": endpoint,
                        "error": "Прокси отклонил авторизацию (HTTP 407): проверь логин и пароль."
                    });
                }
                if err.is_timeout() {
                    last_err = format!("Превышено время ожидания ответа от прокси ({last_ms} мс).");
                } else if low.contains("connection refused") || low.contains("actively refused") {
                    last_err = "Прокси отклонил подключение — проверь, запущен ли клиент/сервер и совпадает ли порт.".to_string();
                } else if low.contains("socks") {
                    last_err = format!("Ошибка SOCKS5-соединения: {clean}");
                } else {
                    last_err = format!("Не удалось подключиться через прокси: {clean}");
                }
            }
        }
    }

    json!({
        "ok": false,
        "latency_ms": last_ms,
        "endpoint": endpoint,
        "error": if last_err.is_empty() { "Не удалось связаться через указанный прокси.".to_string() } else { last_err }
    })
}

pub(crate) fn sanitize_model(raw: &str) -> String {
    let s: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | ':'))
        .take(80)
        .collect();
    if s.starts_with('-') {
        String::new()
    } else {
        s
    }
}

pub(crate) fn sanitize_effort(raw: Option<&str>) -> Option<&'static str> {
    match raw.map(str::trim).unwrap_or("") {
        "low" => Some("low"),
        "medium" => Some("medium"),
        "high" => Some("high"),
        "xhigh" | "extra" => Some("xhigh"),
        _ => None,
    }
}

#[allow(dead_code)]
fn short_err_detail(v: &Value, pointer: &str) -> String {
    v.pointer(pointer)
        .and_then(Value::as_str)
        .map(|s| {
            let trimmed: String = s.trim().chars().take(160).collect();
            if trimmed.is_empty() {
                String::new()
            } else {
                format!(": {trimmed}")
            }
        })
        .unwrap_or_default()
}


pub const GEMINI_HOSTS: &[(&str, &str)] = &[
    ("AI Studio", "https://generativelanguage.googleapis.com/v1beta/models"),
    ("Vertex Express", "https://aiplatform.googleapis.com/v1/publishers/google/models"),
    ("Vertex Express v1beta1", "https://aiplatform.googleapis.com/v1beta1/publishers/google/models"),
];

fn extract_gemini_text_and_thought(v: &Value) -> (Option<String>, String) {
    let mut thought = String::new();
    if let Some(parts) = v.pointer("/candidates/0/content/parts").and_then(Value::as_array) {
        let thought_parts: Vec<&str> = parts
            .iter()
            .filter(|p| p.get("thought").and_then(Value::as_bool) == Some(true))
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .filter(|t| !t.trim().is_empty())
            .collect();
        if !thought_parts.is_empty() {
            thought = thought_parts.join("\n").trim().to_string();
        }
        let joined: String = parts
            .iter()
            .filter(|p| p.get("thought").and_then(Value::as_bool) != Some(true))
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<&str>>()
            .join("");
        if !joined.trim().is_empty() {
            return (Some(joined), thought);
        }
    }
    let first_is_thought = v
        .pointer("/candidates/0/content/parts/0/thought")
        .and_then(Value::as_bool)
        == Some(true);
    let fallback = if first_is_thought {
        None
    } else {
        v.pointer("/candidates/0/content/parts/0/text")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
    };
    (fallback, thought)
}

fn extract_gemini_text(v: &Value) -> Option<String> {
    extract_gemini_text_and_thought(v).0
}

pub async fn call_gemini_generate_content(
    client: &Client,
    key: &str,
    model: &str,
    body: &Value,
    preferred_host: Option<usize>,
) -> Result<(String, usize, &'static str), (u16, String)> {
    call_gemini_generate_content_opts(client, key, model, body, preferred_host, Some(30)).await
}

async fn call_gemini_generate_content_opts(
    client: &Client,
    key: &str,
    model: &str,
    body: &Value,
    preferred_host: Option<usize>,
    timeout_secs: Option<u64>,
) -> Result<(String, usize, &'static str), (u16, String)> {
    call_gemini_generate_content_opts_thought(client, key, model, body, preferred_host, timeout_secs)
        .await
        .map(|(text, _, idx, host_label)| (text, idx, host_label))
}

async fn call_gemini_generate_content_opts_thought(
    client: &Client,
    key: &str,
    model: &str,
    body: &Value,
    preferred_host: Option<usize>,
    timeout_secs: Option<u64>,
) -> Result<(String, String, usize, &'static str), (u16, String)> {
    let mut order: Vec<usize> = Vec::with_capacity(GEMINI_HOSTS.len());
    if let Some(idx) = preferred_host.filter(|i| *i < GEMINI_HOSTS.len()) {
        order.push(idx);
    }
    for idx in 0..GEMINI_HOSTS.len() {
        if !order.contains(&idx) {
            order.push(idx);
        }
    }
    let mut last_err: (u16, String) = (0, "Не удалось связаться с Gemini API".to_string());
    for idx in order {
        let (host_label, base_url) = GEMINI_HOSTS[idx];
        let url = format!("{base_url}/{model}:generateContent");
        let req = client
            .post(&url)
            .header("x-goog-api-key", key)
            .json(body);
        let prefix = format!("Сетевая ошибка Gemini ({host_label})");
        let resp = match send_http_cancelable(req, timeout_secs, "gemini", Some(model), &prefix).await {
            Ok(r) => r,
            Err(msg) => return Err((0, msg)),
        };
        let retry_after = header_retry_after_secs(resp.headers());
        let status = resp.status().as_u16();
        let raw_text = resp.text().await.unwrap_or_default();
        let v: Value = serde_json::from_str(&raw_text).unwrap_or(Value::Null);
        if (200..300).contains(&status) {
            let (text_opt, thought) = extract_gemini_text_and_thought(&v);
            if let Some(text) = text_opt {
                return Ok((text, thought, idx, host_label));
            }
            return Err((status, "Пустой ответ от Gemini API".to_string()));
        }
        let se = crate::oauth::classify_http_error("gemini", status, &raw_text, Some(model), retry_after);
        last_err = (status, crate::oauth::format_structured_error(&se));
        if matches!(status, 401 | 403 | 404) {
            continue;
        }
        return Err(last_err);
    }
    Err(last_err)
}

pub async fn call_provider(
    client: &Client,
    provider: &str,
    model: &str,
    system: &str,
    prompt: &str,
    max_tokens: u32,
    temperature: Option<f32>,
) -> Result<String, String> {
    call_provider_with_context(
        client,
        provider,
        model,
        system,
        prompt,
        None,
        None,
        max_tokens,
        temperature,
        None,
        None,
        None,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn call_provider_with_image(
    client: &Client,
    provider: &str,
    model: &str,
    system: &str,
    prompt: &str,
    image_base64: Option<&str>,
    image_mime: Option<&str>,
    max_tokens: u32,
    temperature: Option<f32>,
) -> Result<String, String> {
    call_provider_with_options(
        client, provider, model, system, prompt, image_base64, image_mime, max_tokens, temperature, None, None,
    )
    .await
}

async fn call_provider_with_options(
    client: &Client,
    provider: &str,
    model: &str,
    system: &str,
    prompt: &str,
    image_base64: Option<&str>,
    image_mime: Option<&str>,
    max_tokens: u32,
    temperature: Option<f32>,
    effort: Option<&str>,
    timeout_secs: Option<u64>,
) -> Result<String, String> {
    call_provider_with_options_thought(
        client, provider, model, system, prompt, image_base64, image_mime, max_tokens, temperature, effort, timeout_secs,
    )
    .await
    .map(|(text, _)| text)
}

async fn call_provider_with_options_thought(
    client: &Client,
    provider: &str,
    model: &str,
    system: &str,
    prompt: &str,
    image_base64: Option<&str>,
    image_mime: Option<&str>,
    max_tokens: u32,
    temperature: Option<f32>,
    effort: Option<&str>,
    timeout_secs: Option<u64>,
) -> Result<(String, String), String> {
    let cfg = load_config();
    let safe_model = sanitize_model(model);
    let mime = match image_mime.unwrap_or("image/png") {
        "image/jpeg" | "image/webp" | "image/png" => image_mime.unwrap_or("image/png"),
        _ => "image/png",
    };

    match provider {
        "gemini" => {
            let has_img = image_base64.is_some_and(|s| !s.is_empty());
            let key_opt = cfg
                .gemini_key
                .filter(|k| !k.is_empty())
                .or_else(|| if has_img { cfg.prompter_key.filter(|k| !k.is_empty()) } else { None });
            let Some(key) = key_opt else {
                if has_img {
                    return Err("Для анализа экрана нужен Gemini API-ключ — добавь его в настройках промптера (кнопка ✨) или в «Аккаунты».".to_string());
                }
                return call_via_official_cli_inner("gemini", &safe_model, system, prompt, None, effort, None, false, timeout_secs, None, None, None).await.map(|(t, _, th)| (t, th));
            };
            let model_id = if safe_model.starts_with("gemini") {
                safe_model
            } else {
                "gemini-3.8-flash".to_string()
            };
            let mut gen_cfg = json!({ "maxOutputTokens": max_tokens });
            if let Some(t) = temperature {
                gen_cfg["temperature"] = json!(t);
            }
            if let Some(eff) = effort {
                let low_m = model_id.to_ascii_lowercase();
                let is_thinking = low_m.contains("2.5") || low_m.contains("gemini-3") || low_m.contains("gemini-4") || low_m.contains("thinking");
                if is_thinking {
                    let is_fast = low_m.contains("flash") || low_m.contains("lite") || low_m.contains("hydrogen") || low_m.contains("luna");
                    let budget: u32 = match eff {
                        "low" => if low_m.contains("2.5") && is_fast { 0 } else if is_fast { 512 } else { 1024 },
                        "medium" => 4096,
                        "high" => 12288,
                        "xhigh" => 24576,
                        _ => 4096,
                    };
                    gen_cfg["thinkingConfig"] = if budget > 0 {
                        json!({ "thinkingBudget": budget, "includeThoughts": true })
                    } else {
                        json!({ "thinkingBudget": budget })
                    };
                }
            }
            let mut parts = vec![json!({ "text": prompt })];
            if let Some(b64) = image_base64.filter(|s| !s.is_empty()) {
                parts.push(json!({ "inline_data": { "mime_type": mime, "data": b64 } }));
            }
            let body = json!({
                "systemInstruction": { "parts": [{ "text": system }] },
                "contents": [{ "role": "user", "parts": parts }],
                "generationConfig": gen_cfg
            });
            call_gemini_generate_content_opts_thought(client, &key, &model_id, &body, None, timeout_secs)
                .await
                .map(|(text, thought, _, _)| (text, thought))
                .map_err(|(_, msg)| msg)
        }
        "openai" => {
            let Some(key) = cfg.openai_key.filter(|k| !k.is_empty()) else {
                if image_base64.is_some_and(|s| !s.is_empty()) {
                    return Err("Анализ скриншотов через CLI-сессию пока не поддерживается — используй текстовый запрос.".to_string());
                }
                return call_via_official_cli_inner("openai", &safe_model, system, prompt, None, effort, None, false, timeout_secs, None, None, None).await.map(|(t, _, th)| (t, th));
            };
            let model_id = if safe_model.starts_with("gpt-")
                || safe_model.starts_with("o1")
                || safe_model.starts_with("o3")
                || safe_model.starts_with("o4")
            {
                safe_model
            } else {
                "gpt-4.1".to_string()
            };
            let is_reasoning = model_id.starts_with("gpt-6")
                || model_id.starts_with("gpt-5")
                || model_id.starts_with("o1")
                || model_id.starts_with("o3")
                || model_id.starts_with("o4");
            let user_content = if let Some(b64) = image_base64.filter(|s| !s.is_empty()) {
                let data_url = format!("data:{mime};base64,{b64}");
                json!([
                    { "type": "text", "text": prompt },
                    { "type": "image_url", "image_url": { "url": data_url } }
                ])
            } else {
                json!(prompt)
            };
            let mut messages = Vec::new();
            if !system.trim().is_empty() {
                messages.push(json!({ "role": "system", "content": system }));
            }
            messages.push(json!({ "role": "user", "content": user_content }));
            let mut body = json!({
                "model": model_id,
                "messages": messages,
                "max_completion_tokens": max_tokens
            });
            if is_reasoning {
                if let Some(eff) = effort {
                    let api_eff = match eff {
                        "low" => "low",
                        "medium" => "medium",
                        _ => "high",
                    };
                    body["reasoning_effort"] = json!(api_eff);
                }
            } else if let Some(t) = temperature {
                body["temperature"] = json!(t);
            }
            let req = client
                .post("https://api.openai.com/v1/chat/completions")
                .header("Authorization", format!("Bearer {key}"))
                .json(&body);
            let resp = send_http_cancelable(req, timeout_secs, "openai", Some(&model_id), "Сетевая ошибка OpenAI").await?;
            crate::quotas::record_http_headers("openai", resp.headers());
            let retry_after = header_retry_after_secs(resp.headers());
            let status = resp.status().as_u16();
            let raw_text = resp.text().await.unwrap_or_default();
            if !(200..300).contains(&status) {
                let se = crate::oauth::classify_http_error("openai", status, &raw_text, Some(&model_id), retry_after);
                return Err(crate::oauth::format_structured_error(&se));
            }
            let v: Value = serde_json::from_str(&raw_text)
                .map_err(|e| format!("HTTP {status}: ошибка JSON ({e})"))?;
            let thought = v
                .pointer("/choices/0/message/reasoning_content")
                .or_else(|| v.pointer("/choices/0/message/reasoning"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let msg_content = v.pointer("/choices/0/message/content");
            if let Some(text) = msg_content.and_then(Value::as_str) {
                return Ok((text.to_string(), thought));
            }
            if let Some(arr) = msg_content.and_then(Value::as_array) {
                let joined: String = arr
                    .iter()
                    .filter_map(|part| part.get("text").and_then(Value::as_str))
                    .collect::<Vec<&str>>()
                    .join("\n");
                if !joined.trim().is_empty() {
                    return Ok((joined, thought));
                }
            }
            Err("Пустой ответ от OpenAI API".to_string())
        }
        "anthropic" => {
            let Some(key) = cfg.anthropic_key.filter(|k| !k.is_empty()) else {
                if image_base64.is_some_and(|s| !s.is_empty()) {
                    return Err("Анализ скриншотов через CLI-сессию пока не поддерживается — используй текстовый запрос.".to_string());
                }
                return call_via_official_cli_inner("anthropic", &safe_model, system, prompt, None, effort, None, false, timeout_secs, None, None, None).await.map(|(t, _, th)| (t, th));
            };
            let model_id = if safe_model.starts_with("claude") {
                safe_model
            } else {
                "claude-sonnet-4-5".to_string()
            };
            let content = if let Some(b64) = image_base64.filter(|s| !s.is_empty()) {
                json!([
                    { "type": "image", "source": { "type": "base64", "media_type": mime, "data": b64 } },
                    { "type": "text", "text": prompt }
                ])
            } else {
                json!(prompt)
            };
            let mut body = json!({
                "model": model_id,
                "max_tokens": max_tokens,
                "system": system,
                "messages": [{ "role": "user", "content": content }]
            });
            if let Some(t) = temperature {
                body["temperature"] = json!(t);
            }
            let req = client
                .post("https://api.anthropic.com/v1/messages")
                .header("x-api-key", key)
                .header("anthropic-version", "2023-06-01")
                .json(&body);
            let resp = send_http_cancelable(req, timeout_secs, "anthropic", Some(&model_id), "Сетевая ошибка Anthropic").await?;
            crate::quotas::record_http_headers("anthropic", resp.headers());
            let retry_after = header_retry_after_secs(resp.headers());
            let status = resp.status().as_u16();
            let raw_text = resp.text().await.unwrap_or_default();
            if !(200..300).contains(&status) {
                let se = crate::oauth::classify_http_error("anthropic", status, &raw_text, Some(&model_id), retry_after);
                return Err(crate::oauth::format_structured_error(&se));
            }
            let v: Value = serde_json::from_str(&raw_text)
                .map_err(|e| format!("HTTP {status}: ошибка JSON ({e})"))?;
            let mut text_parts: Vec<&str> = Vec::new();
            let mut thought_parts: Vec<&str> = Vec::new();
            if let Some(arr) = v.get("content").and_then(Value::as_array) {
                for block in arr {
                    let btype = block.get("type").and_then(Value::as_str).unwrap_or("");
                    if btype == "thinking" {
                        if let Some(th) = block.get("thinking").and_then(Value::as_str) {
                            if !th.trim().is_empty() {
                                thought_parts.push(th.trim());
                            }
                        }
                    } else if btype == "text" {
                        if let Some(tx) = block.get("text").and_then(Value::as_str) {
                            if !tx.is_empty() {
                                text_parts.push(tx);
                            }
                        }
                    }
                }
            }
            let thought = thought_parts.join("\n\n");
            let joined = text_parts.join("");
            if !joined.trim().is_empty() {
                Ok((joined, thought))
            } else {
                v.pointer("/content/0/text")
                    .and_then(Value::as_str)
                    .map(|t| (t.to_string(), thought))
                    .ok_or_else(|| "Пустой ответ от Anthropic API".to_string())
            }
        }
        _ => Err("Неподдерживаемый провайдер (gemini, openai или anthropic)".to_string()),
    }
}

pub async fn call_provider_with_context(
    client: &Client,
    provider: &str,
    model: &str,
    system: &str,
    prompt: &str,
    image_base64: Option<&str>,
    image_mime: Option<&str>,
    max_tokens: u32,
    temperature: Option<f32>,
    workspace_cwd: Option<&std::path::Path>,
    effort: Option<&str>,
    engine_hint: Option<&str>,
    timeout_secs: Option<u64>,
) -> Result<String, String> {
    let has_image = image_base64.is_some_and(|s| !s.is_empty());
    let safe_model = sanitize_model(model);
    let safe_effort = sanitize_effort(effort);
    let cfg = load_config();
    let stored_key = match provider {
        "gemini" => cfg.gemini_key.as_deref().filter(|k| !k.is_empty()),
        "openai" => cfg.openai_key.as_deref().filter(|k| !k.is_empty()),
        "anthropic" => cfg.anthropic_key.as_deref().filter(|k| !k.is_empty()),
        _ => return Err("Неподдерживаемый провайдер (gemini, openai или anthropic)".to_string()),
    };

    if engine_hint == Some("api") && stored_key.is_some() {
        return call_provider_with_options(
            client, provider, model, system, prompt, image_base64, image_mime, max_tokens, temperature, safe_effort, timeout_secs,
        )
        .await;
    }

    // Быстрый путь без лишнего subprocess `auth status` перед каждым сообщением.
    let cli_bin_present = match (provider, engine_hint) {
        ("gemini", Some("agy")) => crate::oauth::find_cli_binary("agy").is_some(),
        ("gemini", Some("gemini")) => crate::oauth::find_cli_binary("gemini").is_some(),
        ("gemini", _) => crate::oauth::find_cli_binary("agy").is_some() || crate::oauth::find_cli_binary("gemini").is_some(),
        ("openai", _) => crate::oauth::find_cli_binary("codex").is_some(),
        ("anthropic", _) => crate::oauth::find_cli_binary("claude").is_some(),
        _ => false,
    };
    let is_cli_hint = matches!(engine_hint, Some("agy" | "gemini" | "codex" | "claude"));
    let cli_fast_ready = cli_bin_present
        && (crate::oauth::is_provider_authorized_cached(provider) || is_cli_hint || stored_key.is_none());

    if !has_image && (cli_fast_ready || crate::oauth::is_cli_ready_for_call(provider).await) {
        return call_via_official_cli(
            provider,
            &safe_model,
            system,
            prompt,
            workspace_cwd,
            safe_effort,
            engine_hint,
            true,
            timeout_secs,
        )
        .await;
    }
    if stored_key.is_some() {
        return call_provider_with_options(
            client, provider, model, system, prompt, image_base64, image_mime, max_tokens, temperature, safe_effort, timeout_secs,
        )
        .await;
    }
    if has_image {
        return Err("Анализ скриншотов через CLI-сессию пока не поддерживается — используй текстовый запрос.".to_string());
    }
    call_via_official_cli(
        provider,
        &safe_model,
        system,
        prompt,
        workspace_cwd,
        safe_effort,
        engine_hint,
        false,
        timeout_secs,
    )
    .await
}

fn drain_valid_utf8(pending: &mut Vec<u8>) -> String {
    match std::str::from_utf8(pending) {
        Ok(s) => {
            let out = s.to_string();
            pending.clear();
            out
        }
        Err(e) => {
            let valid_len = e.valid_up_to();
            let out = if valid_len > 0 {
                String::from_utf8_lossy(&pending[..valid_len]).into_owned()
            } else {
                String::new()
            };
            if let Some(err_len) = e.error_len() {
                pending.drain(..valid_len + err_len);
            } else if valid_len > 0 {
                pending.drain(..valid_len);
            }
            out
        }
    }
}

pub async fn call_provider_streaming(
    app: &AppHandle,
    req_id: &str,
    client: &Client,
    provider: &str,
    model: &str,
    system: &str,
    prompt: &str,
    workspace_cwd: Option<&std::path::Path>,
    effort: Option<&str>,
    engine_hint: Option<&str>,
    resume_conv_id: Option<&str>,
    timeout_secs: Option<u64>,
    stall_timeout_secs: Option<u64>,
) -> Result<(String, bool, String), String> {
    set_active_stall_timeout_secs(stall_timeout_secs);
    let safe_model = sanitize_model(model);
    let safe_effort = sanitize_effort(effort);
    let cfg = load_config();
    let stored_key = match provider {
        "gemini" => cfg.gemini_key.as_deref().filter(|k| !k.is_empty()),
        "openai" => cfg.openai_key.as_deref().filter(|k| !k.is_empty()),
        "anthropic" => cfg.anthropic_key.as_deref().filter(|k| !k.is_empty()),
        _ => return Err("Неподдерживаемый провайдер (gemini, openai или anthropic)".to_string()),
    };

    if engine_hint == Some("api") && stored_key.is_some() {
        let (txt, thought) = call_provider_with_options_thought(
            client, provider, model, system, prompt, None, None, 8192, None, safe_effort, timeout_secs,
        )
        .await?;
        if !thought.trim().is_empty() && !req_id.is_empty() {
            let _ = app.emit(
                "prism-stream",
                json!({
                    "req_id": req_id,
                    "kind": "thought_delta",
                    "text": thought
                }),
            );
        }
        return Ok((txt, false, thought));
    }

    let cli_bin_present = match (provider, engine_hint) {
        ("gemini", Some("agy")) => crate::oauth::find_cli_binary("agy").is_some(),
        ("gemini", Some("gemini")) => crate::oauth::find_cli_binary("gemini").is_some(),
        ("gemini", _) => crate::oauth::find_cli_binary("agy").is_some() || crate::oauth::find_cli_binary("gemini").is_some(),
        ("openai", _) => crate::oauth::find_cli_binary("codex").is_some(),
        ("anthropic", _) => crate::oauth::find_cli_binary("claude").is_some(),
        _ => false,
    };
    let is_cli_hint = matches!(engine_hint, Some("agy" | "gemini" | "codex" | "claude"));
    let cli_fast_ready = cli_bin_present
        && (crate::oauth::is_provider_authorized_cached(provider) || is_cli_hint || stored_key.is_none());

    if cli_fast_ready || crate::oauth::is_cli_ready_for_call(provider).await {
        return call_via_official_cli_inner(
            provider,
            &safe_model,
            system,
            prompt,
            workspace_cwd,
            safe_effort,
            engine_hint,
            true,
            timeout_secs,
            stall_timeout_secs,
            Some((app, req_id)),
            resume_conv_id,
        )
        .await;
    }
    if stored_key.is_some() {
        let (txt, thought) = call_provider_with_options_thought(
            client, provider, model, system, prompt, None, None, 8192, None, safe_effort, timeout_secs,
        )
        .await?;
        if !thought.trim().is_empty() && !req_id.is_empty() {
            let _ = app.emit(
                "prism-stream",
                json!({
                    "req_id": req_id,
                    "kind": "thought_delta",
                    "text": thought
                }),
            );
        }
        return Ok((txt, false, thought));
    }
    call_via_official_cli_inner(
        provider,
        &safe_model,
        system,
        prompt,
        workspace_cwd,
        safe_effort,
        engine_hint,
        false,
        timeout_secs,
        stall_timeout_secs,
        Some((app, req_id)),
        resume_conv_id,
    )
    .await
}

async fn call_via_official_cli(
    provider: &str,
    safe_model: &str,
    system: &str,
    prompt: &str,
    workspace_cwd: Option<&std::path::Path>,
    effort: Option<&str>,
    engine_hint: Option<&str>,
    skip_ready_check: bool,
    timeout_secs: Option<u64>,
) -> Result<String, String> {
    call_via_official_cli_inner(
        provider,
        safe_model,
        system,
        prompt,
        workspace_cwd,
        effort,
        engine_hint,
        skip_ready_check,
        timeout_secs,
        None,
        None,
        None,
    )
    .await
    .map(|(s, _, _)| s)
}

async fn call_via_official_cli_inner(
    provider: &str,
    safe_model: &str,
    system: &str,
    prompt: &str,
    workspace_cwd: Option<&std::path::Path>,
    effort: Option<&str>,
    engine_hint: Option<&str>,
    skip_ready_check: bool,
    timeout_secs: Option<u64>,
    stall_timeout_secs: Option<u64>,
    stream_ctx: Option<(&AppHandle, &str)>,
    resume_conv_id: Option<&str>,
) -> Result<(String, bool, String), String> {
    let use_agy = provider == "gemini"
        && (engine_hint == Some("agy")
            || (engine_hint != Some("gemini") && crate::oauth::find_cli_binary("agy").is_some()));

    let (bin_name, label, install_cmd) = if use_agy {
        (
            "agy",
            "Google (Antigravity CLI)",
            if cfg!(target_os = "windows") {
                "irm https://antigravity.google/cli/install.ps1 | iex"
            } else {
                "curl -fsSL https://antigravity.google/cli/install.sh | bash"
            },
        )
    } else {
        match provider {
            "gemini" => ("gemini", "Google (Gemini CLI)", "curl -fsSL https://antigravity.google/cli/install.sh | bash"),
            "openai" => ("codex", "ChatGPT (Codex CLI)", "npm install -g @openai/codex"),
            "anthropic" => ("claude", "Claude (Claude Code)", "npm install -g @anthropic-ai/claude-code"),
            _ => return Err("Неподдерживаемый провайдер".to_string()),
        }
    };
    let Some(bin) = crate::oauth::find_cli_binary(bin_name) else {
        return Err(format!(
            "{label}: официальный CLI не установлен ({install_cmd}). Открой «Аккаунты» для установки и входа."
        ));
    };
    if !skip_ready_check && !crate::oauth::is_cli_ready_for_call(provider).await {
        return Err(format!(
            "{label}: не выполнен вход или сессия истекла. Открой «Аккаунты» и нажми кнопку входа."
        ));
    }

    let combined = if system.trim().is_empty() {
        prompt.to_string()
    } else if prompt.contains("Текущее сообщение пользователя:") {
        format!("{}\n\n{}", system.trim(), prompt)
    } else {
        format!("{}\n\n{}", system.trim(), prompt)
    };
    let path_env = crate::oauth::extended_path_env(Some(&bin));
    let work_dir = workspace_cwd
        .filter(|p| p.is_dir())
        .map(std::path::Path::to_path_buf)
        .or_else(default_clean_work_dir);

    let mut args: Vec<String> = Vec::new();
    if use_agy {
        let agy_model = crate::agy_session::apply_effort_to_agy_model(safe_model, effort);
        args.push("--output-format".to_string());
        args.push("text".to_string());
        args.push("--disable-slash-commands".to_string());
        if !agy_model.is_empty() {
            args.push("--model".to_string());
            args.push(agy_model);
        } else if let Some(eff) = effort {
            args.push("--effort".to_string());
            args.push(eff.to_string());
        }
        if let Some(cid) = resume_conv_id.filter(|s| !s.trim().is_empty()) {
            args.push("--conversation".to_string());
            args.push(cid.trim().to_string());
        }
        // По требованиям Antigravity CLI флаг -p с текстом запроса передаётся последним.
        args.push("-p".to_string());
        args.push(combined);
    } else {
        match provider {
            "gemini" => {
                if !safe_model.is_empty() && safe_model != "gemini-cli-default" {
                    args.push("-m".to_string());
                    args.push(safe_model.to_string());
                }
                args.push("-p".to_string());
                args.push(combined);
            }
            "openai" => {
                args.push("exec".to_string());
                args.push("--skip-git-repo-check".to_string());
                // В неинтерактивном режиме `codex exec` без --sandbox запускается в read-only.
                args.push("--sandbox".to_string());
                args.push(
                    if crate::policy::is_global_read_only() {
                        "read-only"
                    } else {
                        "workspace-write"
                    }
                    .to_string(),
                );
                // Переопределяем интерактивную политику из ~/.codex/config.toml, т.к. `codex exec` без TUI
                // немедленно отклоняет запросы подтверждения; границы записи задаёт флаг --sandbox выше.
                args.push("-c".to_string());
                args.push("approval_policy=\"never\"".to_string());
                if !safe_model.is_empty() && safe_model != "codex-default" {
                    args.push("-m".to_string());
                    args.push(safe_model.to_string());
                }
                if let Some(eff) = effort {
                    args.push("-c".to_string());
                    args.push(format!("model_reasoning_effort=\"{eff}\""));
                }
                args.push(combined);
            }
            "anthropic" => {
                if !safe_model.is_empty() && safe_model != "claude-default" {
                    args.push("--model".to_string());
                    args.push(safe_model.to_string());
                }
                args.push("-p".to_string());
                args.push(combined);
            }
            _ => {}
        }
    }

    let mut attempt: u8 = 0;
    loop {
        attempt += 1;
        let mut cmd = tokio::process::Command::new(&bin);
        cmd.args(&args)
            .env("PATH", &path_env)
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        crate::oauth::strip_provider_api_key_envs(&mut cmd, provider);
        if provider == "gemini" && !use_agy {
            if let Some(proj) = crate::oauth::effective_google_cloud_project() {
                cmd.env("GOOGLE_CLOUD_PROJECT", proj);
            }
        }
        crate::oauth::configure_hidden_window(&mut cmd);
        crate::actions::configure_process_group(&mut cmd);
        if let Some(ref wd) = work_dir {
            cmd.current_dir(wd);
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("{label}: ошибка запуска процесса ({})", crate::oauth::redact_secrets(&e.to_string())))?;
        let mut stdout_h = child.stdout.take();
        let mut stderr_h = child.stderr.take();
        let started = tokio::time::Instant::now();
        let last_act_ms = Arc::new(AtomicU64::new(0));
        let last_act_out = Arc::clone(&last_act_ms);
        let last_act_err = Arc::clone(&last_act_ms);
        let emit_pair = stream_ctx.map(|(a, r)| (a.clone(), r.to_string()));
        let emit_err = stream_ctx.map(|(a, r)| (a.clone(), r.to_string()));
        let out_task = tokio::spawn(async move {
            let mut all = Vec::new();
            let mut pending = Vec::new();
            let mut streamed = false;
            if let Some(mut h) = stdout_h.take() {
                let mut chunk = [0u8; 2048];
                loop {
                    match h.read(&mut chunk).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            last_act_out.store(started.elapsed().as_millis() as u64, Ordering::Relaxed);
                            let room = (MAX_CLI_OUTPUT_BYTES as usize).saturating_sub(all.len());
                            if room == 0 {
                                // Продолжаем сливать pipe, чтобы процесс не заблокировался на записи.
                                continue;
                            }
                            let take_n = n.min(room);
                            all.extend_from_slice(&chunk[..take_n]);
                            if let Some((ref app_c, ref rid_c)) = emit_pair {
                                if !rid_c.is_empty() {
                                    pending.extend_from_slice(&chunk[..take_n]);
                                    let delta = drain_valid_utf8(&mut pending);
                                    if !delta.is_empty() {
                                        streamed = true;
                                        let _ = app_c.emit(
                                            "prism-stream",
                                            json!({ "req_id": rid_c, "kind": "text_delta", "text": delta }),
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
            (all, streamed)
        });
        let err_task = tokio::spawn(async move {
            fn strip_ansi(input: &str) -> String {
                let mut out = String::with_capacity(input.len());
                let mut chars = input.chars().peekable();
                while let Some(ch) = chars.next() {
                    if ch == '\x1b' {
                        if matches!(chars.peek(), Some('[')) {
                            chars.next();
                            for c2 in chars.by_ref() {
                                if ('@'..='~').contains(&c2) {
                                    break;
                                }
                            }
                        }
                        continue;
                    }
                    if !ch.is_control() || ch == ' ' || ch == '\t' {
                        out.push(ch);
                    }
                }
                out
            }
            fn classify_step(raw: &str) -> Option<(&'static str, String)> {
                let cleaned = crate::oauth::redact_secrets(&strip_ansi(raw));
                let trimmed = cleaned.trim().trim_start_matches(['•', '–', '—', '·', '>', ' ']).trim();
                if trimmed.len() < 4 || trimmed.starts_with("AGY_ERROR:") {
                    return None;
                }
                if trimmed.chars().all(|c| matches!(c, '-' | '=' | '_' | '─' | '—' | '*' | '~' | '·' | '.')) {
                    return None;
                }
                // Drop raw JSON transport lines and model special control tokens.
                if (trimmed.starts_with('{') && (trimmed.contains(':') || trimmed.ends_with('}')))
                    || (trimmed.starts_with('[') && (trimmed.ends_with(']') || trimmed.contains('{')))
                    || trimmed.contains("<|")
                    || trimmed.contains("|>")
                {
                    return None;
                }
                // Drop lines containing long base64 or hex blobs.
                let has_noise_blob = trimmed.split_whitespace().any(|tok| {
                    let t = tok.trim_matches(|c: char| {
                        matches!(c, '"' | '\'' | ',' | ';' | ':' | '(' | ')' | '[' | ']' | '{' | '}')
                    });
                    t.len() >= 48
                        && !t.contains("://")
                        && (t.chars().all(|c| c.is_ascii_hexdigit() || c == '-' || c == '_')
                            || (t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
                                && t.matches('/').count() <= 2))
                });
                if has_noise_blob {
                    return None;
                }
                let low = trimmed.to_ascii_lowercase();
                let low_label = low.trim_end_matches(|c: char| matches!(c, ':' | '.' | '…'));
                if matches!(
                    low_label,
                    "thinking" | "thought" | "reasoning" | "analysis" | "final" | "codex" | "assistant" | "user" | "exec"
                ) {
                    return None;
                }
                if low.starts_with("user:") || low.starts_with("assistant:") {
                    return None;
                }
                for skip in [
                    "reading additional input from stdin",
                    "warning: this thread is configured to ask a human for approval",
                    "codex exec runs non-interactively",
                    "to review requests yourself, run this turn from the tui",
                    "openai codex v",
                    "workdir:",
                    "model:",
                    "provider:",
                    "approval:",
                    "sandbox:",
                    "reasoning effort:",
                    "reasoning summaries:",
                    "session id:",
                    "mcp startup:",
                    "mcp:",
                    "tokens used",
                    "traceback",
                    "stack backtrace",
                    "at line ",
                    "warning:",
                    "deprecationwarning",
                    "experimentalwarning",
                    "note: run with",
                    "rust_backtrace",
                    "node:internal",
                    "npm warn",
                    "npm notice",
                    "compiled with",
                    "error:",
                    "http ",
                ] {
                    if low.contains(skip) {
                        return None;
                    }
                }
                if low.contains("generate_image") || low.contains("imagen") {
                    return Some(("media", "Генерация изображения…".to_string()));
                }
                if low.contains("generate_video") || low.contains("veo") || low.contains("ffmpeg") {
                    return Some(("media", "Генерация видео…".to_string()));
                }
                if low.contains("rendering") {
                    return Some(("media", "Рендеринг…".to_string()));
                }
                let is_shell_cmd = low.starts_with("exec ")
                    || low.starts_with("$ ")
                    || low.starts_with("running ")
                    || low.contains("/bin/zsh")
                    || low.contains("/bin/bash")
                    || low.contains("/bin/sh")
                    || low.starts_with("bash ")
                    || low.starts_with("zsh ")
                    || low.starts_with("python")
                    || low.starts_with("npm ")
                    || low.starts_with("pnpm ")
                    || low.starts_with("yarn ")
                    || low.starts_with("cargo ")
                    || low.starts_with("git ");
                if is_shell_cmd {
                    let mapped = if low.contains("apply_patch") {
                        ("edit", "Применение правок в файлах…")
                    } else if low.starts_with("git ") || low.contains(" git ") {
                        ("term", "Проверка Git…")
                    } else if low.starts_with("cargo ") || low.contains(" cargo ") {
                        ("term", "Сборка Rust-проекта…")
                    } else if low.starts_with("npm ")
                        || low.starts_with("pnpm ")
                        || low.starts_with("yarn ")
                        || low.contains(" npm ")
                        || low.contains(" pnpm ")
                        || low.contains(" yarn ")
                    {
                        ("term", "Проверка пакетов Node.js…")
                    } else if low.starts_with("python") || low.contains(" python") {
                        ("term", "Запуск Python-скрипта…")
                    } else if low.contains("rg ") || low.contains("grep ") || low.contains("find ") || low.contains("fd ") {
                        ("search", "Поиск по коду…")
                    } else if low.contains("curl ") || low.contains("wget ") || low.contains("fetch") {
                        ("search", "Получение данных из сети…")
                    } else if low.contains("pytest") || low.contains("vitest") || low.contains("jest") {
                        ("term", "Запуск тестов…")
                    } else if low.contains("cat ") || low.contains("head ") || low.contains("tail ") || low.contains("ls ") {
                        ("edit", "Чтение файлов проекта…")
                    } else {
                        ("term", "Запуск команды…")
                    };
                    return Some((mapped.0, mapped.1.to_string()));
                }
                if low.contains("web_search") || low.contains("search") || low.contains("brows") {
                    return Some(("search", "Поиск информации…".to_string()));
                }
                if low.contains("fetching") || low.contains("fetch_url") {
                    return Some(("search", "Получение данных из сети…".to_string()));
                }
                if low.contains("apply_patch") || low.contains("edit_file") || low.contains("editing ") {
                    return Some(("edit", "Применение правок в файлах…".to_string()));
                }
                if low.contains("write_file")
                    || low.contains("writing ")
                    || low.contains("created ")
                    || low.contains("updated ")
                    || low.contains("saving ")
                {
                    return Some(("edit", "Запись файлов…".to_string()));
                }
                if low.contains("read_file") || low.contains("reading ") {
                    return Some(("edit", "Чтение файлов проекта…".to_string()));
                }
                if low.starts_with("tool ") || low.starts_with("mcp ") {
                    return Some(("term", "Вызов инструмента…".to_string()));
                }
                if low.starts_with("planning") || low.starts_with("analyzing") {
                    return Some(("think", "Анализ задачи…".to_string()));
                }
                None
            }
            const MAX_THOUGHT_BYTES: usize = 65_536;
            fn handle_thought_line(
                raw: &str,
                in_thinking: &mut bool,
                thought_buf: &mut String,
                emit_err: Option<&(AppHandle, String)>,
            ) {
                let cleaned = crate::oauth::redact_secrets(&strip_ansi(raw));
                let trimmed = cleaned.trim();
                let low = trimmed.to_ascii_lowercase();
                if matches!(
                    low.as_str(),
                    "thinking"
                        | "thinking:"
                        | "thought"
                        | "thought:"
                        | "reasoning"
                        | "reasoning:"
                        | "analysis"
                        | "analysis:"
                        | "**thinking**"
                        | "**reasoning**"
                ) {
                    if !*in_thinking && !thought_buf.is_empty() && !thought_buf.ends_with("\n\n") {
                        let sep = if thought_buf.ends_with('\n') { "\n" } else { "\n\n" };
                        if thought_buf.len() + sep.len() <= MAX_THOUGHT_BYTES {
                            thought_buf.push_str(sep);
                            if let Some((app_c, rid_c)) = emit_err {
                                if !rid_c.is_empty() {
                                    let _ = app_c.emit(
                                        "prism-stream",
                                        json!({ "req_id": rid_c, "kind": "thought_delta", "text": sep }),
                                    );
                                }
                            }
                        }
                    }
                    *in_thinking = true;
                    return;
                }
                if !*in_thinking {
                    return;
                }
                if matches!(
                    low.as_str(),
                    "codex"
                        | "codex:"
                        | "exec"
                        | "exec:"
                        | "user"
                        | "user:"
                        | "assistant"
                        | "assistant:"
                        | "final"
                        | "final:"
                        | "output"
                        | "output:"
                        | "tokens used"
                        | "tokens used:"
                ) || low.starts_with("tokens used")
                    || low.starts_with("workdir:")
                    || low.starts_with("session id:")
                    || low.starts_with("model:")
                    || low.starts_with("provider:")
                    || low.starts_with("approval:")
                    || low.starts_with("sandbox:")
                    || low.starts_with("mcp:")
                    || low.starts_with("mcp startup:")
                    || low.starts_with("openai codex v")
                    || trimmed.starts_with("--------")
                    || trimmed.starts_with('{')
                    || trimmed.starts_with("[{")
                    || trimmed.starts_with("/bin/")
                    || trimmed.starts_with("$ ")
                {
                    *in_thinking = false;
                    return;
                }
                if trimmed.starts_with("AGY_ERROR:")
                    || matches!(low.as_str(), "<think>" | "</think>" | "<thinking>" | "</thinking>")
                {
                    return;
                }
                let piece = if trimmed.is_empty() {
                    if thought_buf.is_empty() || thought_buf.ends_with("\n\n") {
                        return;
                    }
                    "\n".to_string()
                } else {
                    format!("{trimmed}\n")
                };
                if thought_buf.len() + piece.len() <= MAX_THOUGHT_BYTES {
                    thought_buf.push_str(&piece);
                    if let Some((app_c, rid_c)) = emit_err {
                        if !rid_c.is_empty() {
                            let _ = app_c.emit(
                                "prism-stream",
                                json!({
                                    "req_id": rid_c,
                                    "kind": "thought_delta",
                                    "text": piece
                                }),
                            );
                        }
                    }
                }
            }
            let mut buf = Vec::new();
            let mut thought_buf = String::new();
            let mut in_thinking = false;
            let mut line_pending = Vec::new();
            let mut line_acc = String::new();
            let mut emitted_steps: usize = 0;
            let mut last_step = String::new();
            if let Some(mut h) = stderr_h.take() {
                let mut chunk = [0u8; 2048];
                loop {
                    match h.read(&mut chunk).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            last_act_err.store(started.elapsed().as_millis() as u64, Ordering::Relaxed);
                            let room = (MAX_CLI_OUTPUT_BYTES as usize).saturating_sub(buf.len());
                            if room > 0 {
                                let take_n = n.min(room);
                                buf.extend_from_slice(&chunk[..take_n]);
                            }
                            line_pending.extend_from_slice(&chunk[..n]);
                            let text_chunk = drain_valid_utf8(&mut line_pending);
                            if !text_chunk.is_empty() {
                                line_acc.push_str(&text_chunk);
                                while let Some(nl) = line_acc.find('\n') {
                                    let one = line_acc[..nl].trim_end_matches('\r').to_string();
                                    line_acc.drain(..=nl);
                                    handle_thought_line(&one, &mut in_thinking, &mut thought_buf, emit_err.as_ref());
                                    if !in_thinking && emitted_steps < 24 {
                                        if let Some((ref app_c, ref rid_c)) = emit_err {
                                            if !rid_c.is_empty() {
                                                if let Some((icon, step_txt)) = classify_step(&one) {
                                                    if step_txt != last_step {
                                                        last_step = step_txt.clone();
                                                        emitted_steps += 1;
                                                        let _ = app_c.emit(
                                                            "prism-stream",
                                                            json!({
                                                                "req_id": rid_c,
                                                                "kind": "step",
                                                                "icon": icon,
                                                                "text": step_txt
                                                            }),
                                                        );
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                if line_acc.len() > 4096 {
                                    if in_thinking {
                                        let tail = std::mem::take(&mut line_acc);
                                        handle_thought_line(&tail, &mut in_thinking, &mut thought_buf, emit_err.as_ref());
                                    } else {
                                        line_acc.clear();
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if !line_pending.is_empty() {
                line_acc.push_str(&String::from_utf8_lossy(&line_pending));
            }
            if !line_acc.trim().is_empty() && in_thinking {
                handle_thought_line(line_acc.trim_end_matches('\r'), &mut in_thinking, &mut thought_buf, emit_err.as_ref());
            }
            (buf, thought_buf)
        });

        struct ReqCancelGuard<'a>(Option<&'a str>);
        impl Drop for ReqCancelGuard<'_> {
            fn drop(&mut self) {
                clear_cancelled_req(self.0);
            }
        }
        let req_gen = begin_request();
        let stream_rid = stream_ctx.map(|(_, r)| r);
        let _cancel_guard = ReqCancelGuard(stream_rid);
        let total_limit_secs = effective_total_timeout_secs(timeout_secs);
        let stall_limit_secs = effective_stall_timeout_secs(stall_timeout_secs);
        let deadline = total_limit_secs.map(|s| started + Duration::from_secs(s));
        let mut last_hb_ms: u64 = 0;

        let exit_status = loop {
            if is_req_cancelled(req_gen, stream_rid) {
                crate::actions::terminate_child_tree(&mut child).await;
                out_task.abort();
                err_task.abort();
                return Err("Запрос отменён пользователем.".to_string());
            }
            let now = tokio::time::Instant::now();
            let elapsed_ms = now.saturating_duration_since(started).as_millis() as u64;
            let last_ms = last_act_ms.load(Ordering::Relaxed);
            let idle_secs = elapsed_ms.saturating_sub(last_ms) / 1000;
            let elapsed_secs = elapsed_ms / 1000;

            if let (Some(dl), Some(limit_s)) = (deadline, total_limit_secs) {
                if now >= dl {
                    crate::actions::terminate_child_tree(&mut child).await;
                    out_task.abort();
                    err_task.abort();
                    let se = crate::oauth::StructuredError::timeout(provider, Some(safe_model), limit_s, label);
                    return Err(crate::oauth::format_structured_error(&se));
                }
            }
            if let Some(stall_s) = stall_limit_secs {
                if idle_secs >= stall_s {
                    crate::actions::terminate_child_tree(&mut child).await;
                    out_task.abort();
                    err_task.abort();
                    let se = crate::oauth::StructuredError::stall_timeout(
                        provider,
                        Some(safe_model),
                        idle_secs,
                        elapsed_secs,
                        label,
                    );
                    return Err(crate::oauth::format_structured_error(&se));
                }
            }
            if elapsed_ms.saturating_sub(last_hb_ms) >= 2000 {
                last_hb_ms = elapsed_ms;
                if let Some((app_c, rid_c)) = stream_ctx {
                    if !rid_c.is_empty() {
                        let _ = app_c.emit(
                            "prism-stream",
                            json!({
                                "req_id": rid_c,
                                "kind": "heartbeat",
                                "elapsed_secs": elapsed_secs,
                                "idle_secs": idle_secs,
                                "stall_limit_secs": stall_limit_secs.unwrap_or(0)
                            }),
                        );
                    }
                }
            }
            match child.try_wait() {
                Ok(Some(st)) => break st,
                Ok(None) => tokio::time::sleep(Duration::from_millis(18)).await,
                Err(e) => {
                    crate::actions::terminate_child_tree(&mut child).await;
                    out_task.abort();
                    err_task.abort();
                    return Err(format!("{label}: ошибка ожидания процесса ({})", crate::oauth::redact_secrets(&e.to_string())));
                }
            }
        };

        let (out_bytes, streamed) = out_task.await.unwrap_or_default();
        let (err_bytes, captured_thought) = err_task.await.unwrap_or_default();
        let stdout = String::from_utf8_lossy(&out_bytes).trim().to_string();
        let stderr = String::from_utf8_lossy(&err_bytes).trim().to_string();
        if exit_status.success() && !stdout.is_empty() {
            if provider == "gemini" {
                crate::oauth::record_gemini_runtime_hint(None);
            }
            return Ok((stdout, streamed, captured_thought.trim().to_string()));
        }

        let se = crate::oauth::classify_cli_error_structured(provider, exit_status.code(), &stderr, &stdout, Some(safe_model));
        if se.retryable && matches!(se.code, "PROVIDER_UNAVAILABLE" | "NETWORK_ERROR") && attempt == 1 && !streamed {
            tokio::time::sleep(Duration::from_millis(450)).await;
            continue;
        }
        return Err(crate::oauth::format_structured_error(&se));
    }
}

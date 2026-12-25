// Клиент официальных API Gemini, OpenAI (ChatGPT) и Anthropic (строго один ключ на провайдера, без ротации).
use crate::config::load_config;
use reqwest::Client;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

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
pub const DEFAULT_AI_STALL_TIMEOUT_SECS: u64 = 420; // защита от зависаний: 7 мин полной тишины
pub const MIN_AI_STALL_TIMEOUT_SECS: u64 = 30;
static ACTIVE_STALL_TIMEOUT_SECS: AtomicU64 = AtomicU64::new(DEFAULT_AI_STALL_TIMEOUT_SECS);


fn is_usable_openai_api_key(k: &str) -> bool {
    let t = k.trim();
    t.starts_with("sk-") && t.len() >= 20
}

fn is_cli_fatal_limit_line(line: &str) -> bool {
    let trimmed = line.trim();
    let low = trimmed.to_ascii_lowercase();
    // Never trigger on echoed chat history or Prism's own previous Russian error banners!
    if low.starts_with("последняя ошибка:")
        || low.starts_with("ассистент")
        || low.starts_with("пользователь:")
        || low.contains("не удалось получить ответ от")
        || low.contains("prism_err_json:")
        || low.contains("переподключи аккаунт в")
        || low.contains("исчерпана общая квота или баланс аккаунта")
        || low.contains("ошибка провайдера — последняя ошибка")
    {
        return false;
    }
    low.contains("you've hit your usage limit")
        || low.contains("hit your usage limit")
        || low.contains("usage limit reached")
        || low.contains("usage limit exceeded")
        || low.contains("rate_limit_exceeded")
        || low.contains("rate limit exceeded")
        || low.contains("insufficient_quota")
        || low.contains("quota exceeded")
        || low.contains("quota_exceeded")
        || low.contains("resource_exhausted")
        || low.contains("model_quota_exhausted")
        || low.contains("account_quota_exhausted")
        || low.contains("credit balance is too low")
        || low.contains("billing hard limit")
        || (low.contains("429") && (low.contains("too many requests") || low.contains("rate limit") || low.contains("quota")))
}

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
        .and_then(|s| crate::router::parse_retry_after_secs(s, crate::config::now_unix_secs()))
}

pub fn begin_request() -> u64 {
    ACTIVE_REQ_GEN.fetch_add(1, Ordering::SeqCst) + 1
}

pub fn cancel_active_request() -> Value {
    let cur = ACTIVE_REQ_GEN.load(Ordering::SeqCst);
    CANCEL_REQ_GEN.fetch_max(cur, Ordering::SeqCst);
    cancel_signal().send_replace(());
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
    drop(map);
    cancel_signal().send_replace(());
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

// A wakeup is only a hint. Recheck the generation and ID so that stopping
// one conversation cannot interrupt a request in a different window.
fn cancel_signal() -> &'static tokio::sync::watch::Sender<()> {
    static SIGNAL: OnceLock<tokio::sync::watch::Sender<()>> = OnceLock::new();
    SIGNAL.get_or_init(|| tokio::sync::watch::channel(()).0)
}

async fn await_http<T>(
    req_id: &str,
    future: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    let generation = begin_request();
    let mut signal = cancel_signal().subscribe();
    tokio::pin!(future);
    loop {
        if is_req_cancelled(generation, Some(req_id)) {
            clear_cancelled_req(Some(req_id));
            return Err("Запрос отменён пользователем.".into());
        }
        tokio::select! {
            biased;
            _ = signal.changed() => continue,
            result = &mut future => return result,
        }
    }
}

struct HttpReply {
    status: u16,
    retry_after: Option<u64>,
    text: String,
}

fn is_html_payload(content_type: &str, body: &str) -> bool {
    let ct = content_type.to_ascii_lowercase();
    if ct.contains("text/html") {
        return true;
    }
    let trimmed = body.trim_start();
    trimmed.starts_with("<!DOCTYPE html") || trimmed.starts_with("<!doctype html") || trimmed.starts_with("<html")
}

async fn send_http_cancelable(
    req: reqwest::RequestBuilder,
    timeout_secs: Option<u64>,
    provider: &str,
    model: Option<&str>,
    err_prefix: &str,
) -> Result<HttpReply, String> {
    let total_limit = effective_total_timeout_secs(timeout_secs);
    let idle_limit = effective_stall_timeout_secs(None);
    let started = tokio::time::Instant::now();
    let total_deadline = total_limit.map(|s| started + Duration::from_secs(s));

    await_http("", async {
        let send_fut = req.send();
        let mut resp = match (idle_limit, total_deadline) {
            (Some(idle), Some(dl)) => {
                let rem = dl.saturating_duration_since(tokio::time::Instant::now());
                let wait = Duration::from_secs(idle).min(rem);
                match tokio::time::timeout(wait, send_fut).await {
                    Ok(Ok(r)) => r,
                    Ok(Err(e)) => {
                        let detail = format!("{err_prefix}: {}", crate::oauth::redact_secrets(&e.to_string()));
                        return Err(crate::oauth::format_structured_error(&crate::oauth::StructuredError::network(provider, model, &detail)));
                    }
                    Err(_) => {
                        let elapsed_s = started.elapsed().as_secs();
                        let se = if rem <= Duration::from_secs(idle) {
                            crate::oauth::StructuredError::timeout(provider, model, total_limit.unwrap_or(elapsed_s), err_prefix)
                        } else {
                            crate::oauth::StructuredError::stall_timeout(provider, model, idle, elapsed_s, err_prefix)
                        };
                        return Err(crate::oauth::format_structured_error(&se));
                    }
                }
            }
            (Some(idle), None) => match tokio::time::timeout(Duration::from_secs(idle), send_fut).await {
                Ok(Ok(r)) => r,
                Ok(Err(e)) => {
                    let detail = format!("{err_prefix}: {}", crate::oauth::redact_secrets(&e.to_string()));
                    return Err(crate::oauth::format_structured_error(&crate::oauth::StructuredError::network(provider, model, &detail)));
                }
                Err(_) => {
                    let elapsed_s = started.elapsed().as_secs();
                    return Err(crate::oauth::format_structured_error(&crate::oauth::StructuredError::stall_timeout(provider, model, idle, elapsed_s, err_prefix)));
                }
            },
            (None, Some(dl)) => {
                let rem = dl.saturating_duration_since(tokio::time::Instant::now());
                match tokio::time::timeout(rem, send_fut).await {
                    Ok(Ok(r)) => r,
                    Ok(Err(e)) => {
                        let detail = format!("{err_prefix}: {}", crate::oauth::redact_secrets(&e.to_string()));
                        return Err(crate::oauth::format_structured_error(&crate::oauth::StructuredError::network(provider, model, &detail)));
                    }
                    Err(_) => {
                        return Err(crate::oauth::format_structured_error(&crate::oauth::StructuredError::timeout(provider, model, total_limit.unwrap_or(0), err_prefix)));
                    }
                }
            }
            (None, None) => send_fut.await.map_err(|e| {
                let detail = format!("{err_prefix}: {}", crate::oauth::redact_secrets(&e.to_string()));
                crate::oauth::format_structured_error(&crate::oauth::StructuredError::network(provider, model, &detail))
            })?,
        };

        if matches!(provider, "openai" | "anthropic") {
            crate::quotas::record_http_headers(provider, resp.headers());
        }
        let status = resp.status().as_u16();
        let retry_after = header_retry_after_secs(resp.headers());
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();

        // Read body chunk-by-chunk, resetting idle timer on every received chunk
        let mut buf: Vec<u8> = Vec::new();
        loop {
            let chunk_wait = match (idle_limit, total_deadline) {
                (Some(idle), Some(dl)) => {
                    let rem = dl.saturating_duration_since(tokio::time::Instant::now());
                    if rem.is_zero() {
                        let se = crate::oauth::StructuredError::timeout(provider, model, total_limit.unwrap_or(0), "Превышен общий лимит времени запроса");
                        return Err(crate::oauth::format_structured_error(&se));
                    }
                    Some((Duration::from_secs(idle).min(rem), rem <= Duration::from_secs(idle)))
                }
                (Some(idle), None) => Some((Duration::from_secs(idle), false)),
                (None, Some(dl)) => {
                    let rem = dl.saturating_duration_since(tokio::time::Instant::now());
                    if rem.is_zero() {
                        let se = crate::oauth::StructuredError::timeout(provider, model, total_limit.unwrap_or(0), "Превышен общий лимит времени запроса");
                        return Err(crate::oauth::format_structured_error(&se));
                    }
                    Some((rem, true))
                }
                (None, None) => None,
            };
            let next_chunk = match chunk_wait {
                Some((dur, is_total)) => match tokio::time::timeout(dur, resp.chunk()).await {
                    Ok(res) => res,
                    Err(_) => {
                        let elapsed_s = started.elapsed().as_secs();
                        let se = if is_total {
                            crate::oauth::StructuredError::timeout(provider, model, total_limit.unwrap_or(elapsed_s), err_prefix)
                        } else {
                            crate::oauth::StructuredError::stall_timeout(provider, model, idle_limit.unwrap_or(elapsed_s), elapsed_s, err_prefix)
                        };
                        return Err(crate::oauth::format_structured_error(&se));
                    }
                },
                None => resp.chunk().await,
            };
            match next_chunk {
                Ok(Some(bytes)) => {
                    buf.extend_from_slice(&bytes);
                }
                Ok(None) => break,
                Err(e) => {
                    let detail = format!("{err_prefix}: {}", crate::oauth::redact_secrets(&e.to_string()));
                    return Err(crate::oauth::format_structured_error(&crate::oauth::StructuredError::network(provider, model, &detail)));
                }
            }
        }
        let text = String::from_utf8_lossy(&buf).into_owned();
        if (200..300).contains(&status) && is_html_payload(&content_type, &text) {
            let detail = format!("{err_prefix}: получен HTML вместо JSON (HTTP {status}). Проверь прокси, VPN или endpoint.");
            let se = crate::oauth::StructuredError::network(provider, model, &detail);
            return Err(crate::oauth::format_structured_error(&se));
        }
        Ok(HttpReply { status, retry_after, text })
    }).await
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
        let HttpReply { status, retry_after, text: raw_text } = resp;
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
            let Some(key) = cfg.openai_key.filter(|k| is_usable_openai_api_key(k)) else {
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
            let HttpReply { status, retry_after, text: raw_text } = resp;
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
            let HttpReply { status, retry_after, text: raw_text } = resp;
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
        "openai" => cfg.openai_key.as_deref().filter(|k| is_usable_openai_api_key(k)),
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

/// Per-account isolated call options supporting multiple independent accounts, custom base URLs,
/// isolated CLI session directories, and native JSON function calling across OpenAI, Anthropic, and Gemini.
#[derive(Debug, Clone, Default)]
pub struct AccountCallOptions {
    pub api_key: Option<String>,
    pub base_url: Option<String>,
    pub isolated_home: Option<String>,
    pub tools: Option<Vec<crate::tools::UniversalToolDef>>,
    pub image_base64: Option<String>,
    pub image_mime: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ModelCallResult {
    pub text: String,
    pub streamed: bool,
    pub thought: String,
    pub tool_calls: Vec<Value>,
    pub completion_status: String,
    pub error_detail: Option<String>,
}

/// Maps UniversalToolDef into OpenAI native function-calling schema.
pub fn tools_to_openai_schema(tools: &[crate::tools::UniversalToolDef]) -> Vec<Value> {
    tools
        .iter()
        .map(|t| {
            json!({
                "type": "function",
                "function": {
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.parameters
                }
            })
        })
        .collect()
}

/// Maps UniversalToolDef into Anthropic native tool-use schema.
pub fn tools_to_anthropic_schema(tools: &[crate::tools::UniversalToolDef]) -> Vec<Value> {
    tools
        .iter()
        .map(|t| {
            json!({
                "name": t.name,
                "description": t.description,
                "input_schema": t.parameters
            })
        })
        .collect()
}

/// Maps UniversalToolDef into Gemini native function_declarations schema.
pub fn tools_to_gemini_schema(tools: &[crate::tools::UniversalToolDef]) -> Value {
    let decls: Vec<Value> = tools
        .iter()
        .map(|t| {
            json!({
                "name": t.name,
                "description": t.description,
                "parameters": t.parameters
            })
        })
        .collect();
    json!([{ "function_declarations": decls }])
}

/// Executes a REST API call for a specific account with isolated API key / base URL and native function calling.
pub async fn call_rest_for_account(
    client: &Client,
    provider: &str,
    model: &str,
    system: &str,
    prompt: &str,
    effort: Option<&str>,
    timeout_secs: Option<u64>,
    opts: &AccountCallOptions,
) -> Result<ModelCallResult, String> {
    let safe_model = sanitize_model(model);
    let max_tokens: u32 = 8192;
    let tools_slice = opts.tools.as_deref().filter(|t| !t.is_empty());

    match provider {
        "openai" | "openai_compatible" => {
            let key = opts
                .api_key
                .as_deref()
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .ok_or_else(|| "API-ключ для аккаунта OpenAI не задан".to_string())?;
            let model_id = if !safe_model.is_empty() && safe_model != "codex-default" {
                safe_model
            } else {
                "gpt-4.1".to_string()
            };
            let is_reasoning = model_id.starts_with("gpt-6")
                || model_id.starts_with("gpt-5")
                || model_id.starts_with("o1")
                || model_id.starts_with("o3")
                || model_id.starts_with("o4");
            let mut messages = Vec::new();
            if !system.trim().is_empty() {
                messages.push(json!({ "role": "system", "content": system }));
            }
            let user_content = if let Some(b64) = opts.image_base64.as_deref().filter(|s| !s.is_empty()) {
                let mime = opts.image_mime.as_deref().unwrap_or("image/png");
                json!([
                    { "type": "text", "text": prompt },
                    { "type": "image_url", "image_url": { "url": format!("data:{mime};base64,{b64}") } }
                ])
            } else {
                json!(prompt)
            };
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
            }
            if let Some(ts) = tools_slice {
                body["tools"] = Value::Array(tools_to_openai_schema(ts));
                body["tool_choice"] = json!("auto");
            }
            let base = opts
                .base_url
                .as_deref()
                .unwrap_or("https://api.openai.com/v1")
                .trim_end_matches('/');
            let url = format!("{}/chat/completions", base);
            let req = client
                .post(&url)
                .header("Authorization", format!("Bearer {key}"))
                .json(&body);
            let resp = send_http_cancelable(req, timeout_secs, "openai", Some(&model_id), "Сетевая ошибка OpenAI").await?;
            let HttpReply { status, retry_after, text: raw_text } = resp;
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
            let mut tool_calls = Vec::new();
            if let Some(tcs) = v.pointer("/choices/0/message/tool_calls").and_then(Value::as_array) {
                for tc in tcs {
                    let id = tc.get("id").and_then(Value::as_str).unwrap_or("");
                    let name = tc.pointer("/function/name").and_then(Value::as_str).unwrap_or("");
                    let raw_args = tc.pointer("/function/arguments").and_then(Value::as_str).unwrap_or("{}");
                    let parsed_args = serde_json::from_str::<Value>(raw_args).unwrap_or_else(|_| json!({}));
                    if !name.is_empty() {
                        tool_calls.push(json!({ "id": id, "name": name, "arguments": parsed_args }));
                    }
                }
            }
            let text = v
                .pointer("/choices/0/message/content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if text.trim().is_empty() && tool_calls.is_empty() {
                return Err("Пустой ответ от OpenAI API".to_string());
            }
            Ok(ModelCallResult { text, streamed: false, thought, tool_calls, completion_status: "completed".to_string(), error_detail: None })
        }
        "anthropic" => {
            let key = opts
                .api_key
                .as_deref()
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .ok_or_else(|| "API-ключ для аккаунта Anthropic не задан".to_string())?;
            let model_id = if safe_model.starts_with("claude") {
                safe_model
            } else {
                "claude-sonnet-4-5".to_string()
            };
            let mut body = json!({
                "model": model_id,
                "max_tokens": max_tokens,
                "system": system,
                "messages": [{ "role": "user", "content": if let Some(b64) = opts.image_base64.as_deref().filter(|s| !s.is_empty()) {
                    let mime = opts.image_mime.as_deref().unwrap_or("image/png");
                    json!([
                        { "type": "image", "source": { "type": "base64", "media_type": mime, "data": b64 } },
                        { "type": "text", "text": prompt }
                    ])
                } else {
                    json!(prompt)
                } }]
            });
            if let Some(ts) = tools_slice {
                body["tools"] = Value::Array(tools_to_anthropic_schema(ts));
            }
            let raw_base = opts
                .base_url
                .as_deref()
                .unwrap_or("https://api.anthropic.com/v1")
                .trim_end_matches('/');
            let base_owned = if raw_base.ends_with("/v1") {
                raw_base.to_string()
            } else {
                format!("{raw_base}/v1")
            };
            let base = base_owned.as_str();
            let url = format!("{}/messages", base);
            let req = client
                .post(&url)
                .header("x-api-key", key)
                .header("anthropic-version", "2023-06-01")
                .json(&body);
            let resp = send_http_cancelable(req, timeout_secs, "anthropic", Some(&model_id), "Сетевая ошибка Anthropic").await?;
            let HttpReply { status, retry_after, text: raw_text } = resp;
            if !(200..300).contains(&status) {
                let se = crate::oauth::classify_http_error("anthropic", status, &raw_text, Some(&model_id), retry_after);
                return Err(crate::oauth::format_structured_error(&se));
            }
            let v: Value = serde_json::from_str(&raw_text)
                .map_err(|e| format!("HTTP {status}: ошибка JSON ({e})"))?;
            let mut text_parts = Vec::new();
            let mut thought_parts = Vec::new();
            let mut tool_calls = Vec::new();
            if let Some(arr) = v.get("content").and_then(Value::as_array) {
                for block in arr {
                    match block.get("type").and_then(Value::as_str).unwrap_or("") {
                        "thinking" => {
                            if let Some(th) = block.get("thinking").and_then(Value::as_str) {
                                if !th.trim().is_empty() {
                                    thought_parts.push(th.trim());
                                }
                            }
                        }
                        "text" => {
                            if let Some(tx) = block.get("text").and_then(Value::as_str) {
                                text_parts.push(tx);
                            }
                        }
                        "tool_use" => {
                            let id = block.get("id").and_then(Value::as_str).unwrap_or("");
                            let name = block.get("name").and_then(Value::as_str).unwrap_or("");
                            let input = block.get("input").cloned().unwrap_or_else(|| json!({}));
                            if !name.is_empty() {
                                tool_calls.push(json!({ "id": id, "name": name, "arguments": input }));
                            }
                        }
                        _ => {}
                    }
                }
            }
            let text = text_parts.join("");
            let thought = thought_parts.join("\n\n");
            if text.trim().is_empty() && tool_calls.is_empty() {
                return Err("Пустой ответ от Anthropic API".to_string());
            }
            Ok(ModelCallResult { text, streamed: false, thought, tool_calls, completion_status: "completed".to_string(), error_detail: None })
        }
        "gemini" => {
            let key = opts
                .api_key
                .as_deref()
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .ok_or_else(|| "API-ключ для аккаунта Gemini не задан".to_string())?;
            let model_id = if safe_model.starts_with("gemini") {
                safe_model
            } else {
                "gemini-2.5-flash".to_string()
            };
            let mut body = json!({
                "systemInstruction": { "parts": [{ "text": system }] },
                "contents": [{ "role": "user", "parts": if let Some(b64) = opts.image_base64.as_deref().filter(|s| !s.is_empty()) {
                    let mime = opts.image_mime.as_deref().unwrap_or("image/png");
                    json!([{ "text": prompt }, { "inlineData": { "mimeType": mime, "data": b64 } }])
                } else {
                    json!([{ "text": prompt }])
                } }],
                "generationConfig": { "maxOutputTokens": max_tokens }
            });
            if let Some(ts) = tools_slice {
                body["tools"] = tools_to_gemini_schema(ts);
            }
            let base = opts
                .base_url
                .as_deref()
                .unwrap_or("https://generativelanguage.googleapis.com/v1beta/models")
                .trim_end_matches('/');
            let url = format!("{}/{}:generateContent", base, model_id);
            let req = client
                .post(&url)
                .header("x-goog-api-key", key)
                .json(&body);
            let resp = send_http_cancelable(req, timeout_secs, "gemini", Some(&model_id), "Сетевая ошибка Gemini").await?;
            let HttpReply { status, retry_after, text: raw_text } = resp;
            if !(200..300).contains(&status) {
                let se = crate::oauth::classify_http_error("gemini", status, &raw_text, Some(&model_id), retry_after);
                return Err(crate::oauth::format_structured_error(&se));
            }
            let v: Value = serde_json::from_str(&raw_text)
                .map_err(|e| format!("HTTP {status}: ошибка JSON ({e})"))?;
            let mut text_parts = Vec::new();
            let mut thought_parts = Vec::new();
            let mut tool_calls = Vec::new();
            if let Some(parts) = v.pointer("/candidates/0/content/parts").and_then(Value::as_array) {
                for p in parts {
                    if let Some(fc) = p.get("functionCall") {
                        let name = fc.get("name").and_then(Value::as_str).unwrap_or("");
                        let args = fc.get("args").cloned().unwrap_or_else(|| json!({}));
                        if !name.is_empty() {
                            tool_calls.push(json!({ "id": "", "name": name, "arguments": args }));
                        }
                    } else if let Some(tx) = p.get("text").and_then(Value::as_str) {
                        if p.get("thought").and_then(Value::as_bool).unwrap_or(false) {
                            thought_parts.push(tx);
                        } else {
                            text_parts.push(tx);
                        }
                    }
                }
            }
            let text = text_parts.join("");
            let thought = thought_parts.join("\n\n");
            if text.trim().is_empty() && tool_calls.is_empty() {
                return Err("Пустой ответ от Gemini API".to_string());
            }
            Ok(ModelCallResult { text, streamed: false, thought, tool_calls, completion_status: "completed".to_string(), error_detail: None })
        }
        _ => Err(format!("Неподдерживаемый провайдер: {}", provider)),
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
        "openai" => cfg.openai_key.as_deref().filter(|k| is_usable_openai_api_key(k)),
        "anthropic" => cfg.anthropic_key.as_deref().filter(|k| !k.is_empty()),
        _ => return Err("Неподдерживаемый провайдер (gemini, openai или anthropic)".to_string()),
    };

    if engine_hint == Some("api") && stored_key.is_some() {
        let (txt, thought) = await_http(req_id, call_provider_with_options_thought(
            client, provider, model, system, prompt, None, None, 8192, None, safe_effort, timeout_secs,
        )).await?;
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
        let (txt, thought) = await_http(req_id, call_provider_with_options_thought(
            client, provider, model, system, prompt, None, None, 8192, None, safe_effort, timeout_secs,
        )).await?;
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
    call_via_official_cli_inner_ext(
        provider,
        safe_model,
        system,
        prompt,
        workspace_cwd,
        effort,
        engine_hint,
        skip_ready_check,
        timeout_secs,
        stall_timeout_secs,
        stream_ctx,
        resume_conv_id,
        None,
    )
    .await
}


/// Real SSE streaming for OpenAI / OpenAI-compatible, Anthropic, and Gemini API-key connections.
/// Separates total request timeout from per-chunk idle timeout, rejects HTML 200 payloads,
/// emits live `prism-stream` deltas, and preserves partial text on mid-stream interruption.
async fn call_rest_sse_for_account(
    app: &AppHandle,
    req_id: &str,
    client: &Client,
    provider: &str,
    model: &str,
    system: &str,
    prompt: &str,
    effort: Option<&str>,
    timeout_secs: Option<u64>,
    opts: &AccountCallOptions,
) -> Result<ModelCallResult, String> {
    let safe_model = sanitize_model(model);
    let max_tokens: u32 = 8192;
    let total_limit = effective_total_timeout_secs(timeout_secs);
    let idle_limit = effective_stall_timeout_secs(None);
    let started = tokio::time::Instant::now();
    let total_deadline = total_limit.map(|s| started + Duration::from_secs(s));

    let (req, err_prefix, resolved_model) = match provider {
        "openai" | "openai_compatible" => {
            let key = opts.api_key.as_deref().map(str::trim).filter(|k| !k.is_empty())
                .ok_or_else(|| "API-ключ не задан".to_string())?;
            let model_id = if !safe_model.is_empty() && safe_model != "codex-default" { safe_model } else { "gpt-4.1".to_string() };
            let is_reasoning = model_id.starts_with("gpt-6") || model_id.starts_with("gpt-5") || model_id.starts_with("o1") || model_id.starts_with("o3") || model_id.starts_with("o4");
            let mut messages = Vec::new();
            if !system.trim().is_empty() { messages.push(json!({ "role": "system", "content": system })); }
            let user_content = if let Some(b64) = opts.image_base64.as_deref().filter(|s| !s.is_empty()) {
                let mime = opts.image_mime.as_deref().unwrap_or("image/png");
                json!([{ "type": "text", "text": prompt }, { "type": "image_url", "image_url": { "url": format!("data:{mime};base64,{b64}") } }])
            } else {
                json!(prompt)
            };
            messages.push(json!({ "role": "user", "content": user_content }));
            let mut body = json!({ "model": model_id, "messages": messages, "max_completion_tokens": max_tokens, "stream": true });
            if is_reasoning {
                if let Some(eff) = effort {
                    let api_eff = match eff { "low" => "low", "medium" => "medium", _ => "high" };
                    body["reasoning_effort"] = json!(api_eff);
                }
            }
            let base = opts.base_url.as_deref().unwrap_or("https://api.openai.com/v1").trim_end_matches('/');
            let url = format!("{base}/chat/completions");
            (client.post(&url).header("Authorization", format!("Bearer {key}")).header("Accept", "text/event-stream").json(&body), "Сетевая ошибка OpenAI", model_id)
        }
        "anthropic" => {
            let key = opts.api_key.as_deref().map(str::trim).filter(|k| !k.is_empty())
                .ok_or_else(|| "API-ключ для аккаунта Anthropic не задан".to_string())?;
            let model_id = if safe_model.starts_with("claude") { safe_model } else { "claude-sonnet-4-5".to_string() };
            let user_content = if let Some(b64) = opts.image_base64.as_deref().filter(|s| !s.is_empty()) {
                let mime = opts.image_mime.as_deref().unwrap_or("image/png");
                json!([{ "type": "image", "source": { "type": "base64", "media_type": mime, "data": b64 } }, { "type": "text", "text": prompt }])
            } else {
                json!(prompt)
            };
            let body = json!({ "model": model_id, "max_tokens": max_tokens, "system": system, "messages": [{ "role": "user", "content": user_content }], "stream": true });
            let raw_base = opts.base_url.as_deref().unwrap_or("https://api.anthropic.com/v1").trim_end_matches('/');
            let base_owned = if raw_base.ends_with("/v1") { raw_base.to_string() } else { format!("{raw_base}/v1") };
            let url = format!("{base_owned}/messages");
            (client.post(&url).header("x-api-key", key).header("anthropic-version", "2023-06-01").header("Accept", "text/event-stream").json(&body), "Сетевая ошибка Anthropic", model_id)
        }
        "gemini" => {
            let key = opts.api_key.as_deref().map(str::trim).filter(|k| !k.is_empty())
                .ok_or_else(|| "API-ключ для аккаунта Gemini не задан".to_string())?;
            let model_id = if safe_model.starts_with("gemini") { safe_model } else { "gemini-2.5-flash".to_string() };
            let parts = if let Some(b64) = opts.image_base64.as_deref().filter(|s| !s.is_empty()) {
                let mime = opts.image_mime.as_deref().unwrap_or("image/png");
                json!([{ "text": prompt }, { "inlineData": { "mimeType": mime, "data": b64 } }])
            } else {
                json!([{ "text": prompt }])
            };
            let body = json!({ "systemInstruction": { "parts": [{ "text": system }] }, "contents": [{ "role": "user", "parts": parts }], "generationConfig": { "maxOutputTokens": max_tokens } });
            let base = opts.base_url.as_deref().unwrap_or("https://generativelanguage.googleapis.com/v1beta/models").trim_end_matches('/');
            let url = format!("{base}/{model_id}:streamGenerateContent?alt=sse");
            (client.post(&url).header("x-goog-api-key", key).header("Accept", "text/event-stream").json(&body), "Сетевая ошибка Gemini", model_id)
        }
        _ => return Err(format!("Неподдерживаемый провайдер: {provider}")),
    };

    let init_wait = match (idle_limit, total_deadline) {
        (Some(idle), Some(dl)) => Some(Duration::from_secs(idle).min(dl.saturating_duration_since(tokio::time::Instant::now()))),
        (Some(idle), None) => Some(Duration::from_secs(idle)),
        (None, Some(dl)) => Some(dl.saturating_duration_since(tokio::time::Instant::now())),
        (None, None) => None,
    };
    let mut resp = match init_wait {
        Some(dur) => match tokio::time::timeout(dur, req.send()).await {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                let detail = format!("{err_prefix}: {}", crate::oauth::redact_secrets(&e.to_string()));
                return Err(crate::oauth::format_structured_error(&crate::oauth::StructuredError::network(provider, Some(&resolved_model), &detail)));
            }
            Err(_) => {
                let elapsed_s = started.elapsed().as_secs();
                return Err(crate::oauth::format_structured_error(&crate::oauth::StructuredError::stall_timeout(provider, Some(&resolved_model), idle_limit.unwrap_or(elapsed_s), elapsed_s, err_prefix)));
            }
        },
        None => req.send().await.map_err(|e| {
            let detail = format!("{err_prefix}: {}", crate::oauth::redact_secrets(&e.to_string()));
            crate::oauth::format_structured_error(&crate::oauth::StructuredError::network(provider, Some(&resolved_model), &detail))
        })?,
    };

    if matches!(provider, "openai" | "anthropic") {
        crate::quotas::record_http_headers(provider, resp.headers());
    }
    let status = resp.status().as_u16();
    let retry_after = header_retry_after_secs(resp.headers());
    let content_type = resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();

    if !(200..300).contains(&status) {
        let raw_err = resp.text().await.unwrap_or_default();
        let se = crate::oauth::classify_http_error(provider, status, &raw_err, Some(&resolved_model), retry_after);
        return Err(crate::oauth::format_structured_error(&se));
    }
    if content_type.to_ascii_lowercase().contains("text/html") {
        let detail = format!("{err_prefix}: получен HTML вместо JSON/SSE (HTTP {status}).");
        return Err(crate::oauth::format_structured_error(&crate::oauth::StructuredError::network(provider, Some(&resolved_model), &detail)));
    }

    let mut acc_text = String::new();
    let mut acc_thought = String::new();
    let mut pending_bytes: Vec<u8> = Vec::new();
    let mut line_buf = String::new();
    let mut saw_done = false;
    let mut stream_err_note: Option<String> = None;

    loop {
        let chunk_wait = match (idle_limit, total_deadline) {
            (Some(idle), Some(dl)) => {
                let rem = dl.saturating_duration_since(tokio::time::Instant::now());
                if rem.is_zero() {
                    stream_err_note = Some("Превышен общий таймаут запроса".to_string());
                    break;
                }
                Some(Duration::from_secs(idle).min(rem))
            }
            (Some(idle), None) => Some(Duration::from_secs(idle)),
            (None, Some(dl)) => {
                let rem = dl.saturating_duration_since(tokio::time::Instant::now());
                if rem.is_zero() {
                    stream_err_note = Some("Превышен общий таймаут запроса".to_string());
                    break;
                }
                Some(rem)
            }
            (None, None) => None,
        };
        let next_res = match chunk_wait {
            Some(dur) => match tokio::time::timeout(dur, resp.chunk()).await {
                Ok(r) => r,
                Err(_) => {
                    stream_err_note = Some(format!("Нет новых данных от провайдера {} с", idle_limit.unwrap_or(0)));
                    break;
                }
            },
            None => resp.chunk().await,
        };
        match next_res {
            Ok(Some(bytes)) => {
                pending_bytes.extend_from_slice(&bytes);
                let decoded = drain_valid_utf8(&mut pending_bytes);
                if acc_text.is_empty() && line_buf.is_empty() && is_html_payload(&content_type, &decoded) {
                    let detail = format!("{err_prefix}: получен HTML вместо SSE-потока (HTTP {status}).");
                    return Err(crate::oauth::format_structured_error(&crate::oauth::StructuredError::network(provider, Some(&resolved_model), &detail)));
                }
                line_buf.push_str(&decoded);
                while let Some(nl) = line_buf.find('\n') {
                    let raw_line = line_buf[..nl].trim_end_matches('\r').to_string();
                    line_buf.drain(..=nl);
                    let trimmed = raw_line.trim();
                    if trimmed.is_empty() || trimmed.starts_with(':') { continue; }
                    let Some(data) = trimmed.strip_prefix("data:").map(str::trim) else { continue; };
                    if data == "[DONE]" { saw_done = true; continue; }
                    let Ok(v) = serde_json::from_str::<Value>(data) else { continue; };

                    match provider {
                        "openai" | "openai_compatible" => {
                            if let Some(th) = v.pointer("/choices/0/delta/reasoning_content").or_else(|| v.pointer("/choices/0/delta/reasoning")).and_then(Value::as_str) {
                                if !th.is_empty() {
                                    acc_thought.push_str(th);
                                    let _ = app.emit("prism-stream", json!({ "req_id": req_id, "kind": "thought_delta", "text": th }));
                                }
                            }
                            if let Some(tx) = v.pointer("/choices/0/delta/content").and_then(Value::as_str) {
                                if !tx.is_empty() {
                                    acc_text.push_str(tx);
                                    let _ = app.emit("prism-stream", json!({ "req_id": req_id, "kind": "text_delta", "text": tx }));
                                }
                            }
                            if v.pointer("/choices/0/finish_reason").and_then(Value::as_str).is_some() {
                                saw_done = true;
                            }
                        }
                        "anthropic" => {
                            let ev_type = v.get("type").and_then(Value::as_str).unwrap_or("");
                            if ev_type == "content_block_delta" {
                                let d_type = v.pointer("/delta/type").and_then(Value::as_str).unwrap_or("");
                                if d_type == "text_delta" {
                                    if let Some(tx) = v.pointer("/delta/text").and_then(Value::as_str) {
                                        acc_text.push_str(tx);
                                        let _ = app.emit("prism-stream", json!({ "req_id": req_id, "kind": "text_delta", "text": tx }));
                                    }
                                } else if d_type == "thinking_delta" {
                                    if let Some(th) = v.pointer("/delta/thinking").and_then(Value::as_str) {
                                        acc_thought.push_str(th);
                                        let _ = app.emit("prism-stream", json!({ "req_id": req_id, "kind": "thought_delta", "text": th }));
                                    }
                                }
                            } else if ev_type == "message_stop" {
                                saw_done = true;
                            }
                        }
                        "gemini" => {
                            if let Some(parts) = v.pointer("/candidates/0/content/parts").and_then(Value::as_array) {
                                for p in parts {
                                    if let Some(tx) = p.get("text").and_then(Value::as_str) {
                                        if p.get("thought").and_then(Value::as_bool).unwrap_or(false) {
                                            acc_thought.push_str(tx);
                                            let _ = app.emit("prism-stream", json!({ "req_id": req_id, "kind": "thought_delta", "text": tx }));
                                        } else {
                                            acc_text.push_str(tx);
                                            let _ = app.emit("prism-stream", json!({ "req_id": req_id, "kind": "text_delta", "text": tx }));
                                        }
                                    }
                                }
                            }
                            if v.pointer("/candidates/0/finishReason").and_then(Value::as_str).is_some() {
                                saw_done = true;
                            }
                        }
                        _ => {}
                    }
                }
            }
            Ok(None) => break,
            Err(e) => {
                stream_err_note = Some(crate::oauth::redact_secrets(&e.to_string()));
                break;
            }
        }
    }

    if !acc_text.trim().is_empty() {
        let (completion_status, error_detail) = if let Some(err_s) = stream_err_note {
            ("partial_error".to_string(), Some(err_s))
        } else if saw_done {
            ("completed".to_string(), None)
        } else {
            ("partial_eof".to_string(), Some("Поток завершился до финального маркера провайдера.".to_string()))
        };
        return Ok(ModelCallResult {
            text: acc_text,
            streamed: true,
            thought: acc_thought,
            tool_calls: Vec::new(),
            completion_status,
            error_detail,
        });
    }

    if let Some(err_s) = stream_err_note {
        let detail = format!("{err_prefix}: {err_s}");
        return Err(crate::oauth::format_structured_error(&crate::oauth::StructuredError::network(provider, Some(&resolved_model), &detail)));
    }
    Err(format!("Пустой ответ от {provider} API"))
}

pub async fn call_provider_for_account(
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
    opts: &AccountCallOptions,
) -> Result<ModelCallResult, String> {
    set_active_stall_timeout_secs(stall_timeout_secs);
    let safe_model = sanitize_model(model);
    let safe_effort = sanitize_effort(effort);

    // Explicit API key account -> true SSE streaming when no native tool definitions require non-stream JSON,
    // with per-chunk idle timeout reset, HTML-200 rejection, and partial text preservation on mid-stream error.
    if opts.api_key.as_deref().map(str::trim).is_some_and(|k| !k.is_empty()) {
        let has_tools = opts.tools.as_deref().is_some_and(|t| !t.is_empty());
        if !has_tools && !req_id.is_empty() {
            return await_http(
                req_id,
                call_rest_sse_for_account(app, req_id, client, provider, &safe_model, system, prompt, safe_effort, timeout_secs, opts),
            )
            .await;
        }
        let res = await_http(
            req_id,
            call_rest_for_account(client, provider, &safe_model, system, prompt, safe_effort, timeout_secs, opts),
        )
        .await?;
        if !res.thought.trim().is_empty() && !req_id.is_empty() {
            let _ = app.emit(
                "prism-stream",
                json!({ "req_id": req_id, "kind": "thought_delta", "text": res.thought }),
            );
        }
        return Ok(res);
    }

    // Isolated CLI session account -> run official CLI with isolated session directory env!
    if opts.isolated_home.is_some() {
        let (text, streamed, thought) = call_via_official_cli_inner_ext(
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
            opts.isolated_home.as_deref(),
        )
        .await?;
        return Ok(ModelCallResult {
            text,
            streamed,
            thought,
            tool_calls: Vec::new(),
            completion_status: "completed".to_string(),
            error_detail: None,
        });
    }

    // Default native account -> delegate to existing battle-tested streaming path!
    let (text, streamed, thought) = call_provider_streaming(
        app,
        req_id,
        client,
        provider,
        model,
        system,
        prompt,
        workspace_cwd,
        effort,
        engine_hint,
        resume_conv_id,
        timeout_secs,
        stall_timeout_secs,
    )
    .await?;
    Ok(ModelCallResult {
        text,
        streamed,
        thought,
        tool_calls: Vec::new(),
        completion_status: "completed".to_string(),
        error_detail: None,
    })
}

async fn call_via_official_cli_inner_ext(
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
    isolated_home: Option<&str>,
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
        .map(|p| crate::oauth::strip_win_verbatim(p.to_path_buf()))
        .or_else(default_clean_work_dir)
        .map(crate::oauth::strip_win_verbatim);

    let mut args: Vec<String> = Vec::new();
    let mut stdin_payload: Option<String> = None;
    if use_agy {
        let agy_model = crate::agy_session::apply_effort_to_agy_model(safe_model, effort);
        args.push("--output-format".to_string());
        args.push("text".to_string());
        args.push("--disable-slash-commands".to_string());
        if !crate::policy::is_global_read_only() {
            args.push("--dangerously-skip-permissions".to_string());
        }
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
                args.push(String::new());
                stdin_payload = Some(combined);
            }
            "openai" => {
                args.push("exec".to_string());
                args.push("--skip-git-repo-check".to_string());
                if let Some(ref wd) = work_dir {
                    args.push("-C".to_string());
                    args.push(wd.to_string_lossy().into_owned());
                }
                // В неинтерактивном режиме `codex exec` без --sandbox запускается в read-only.
                args.push("--sandbox".to_string());
                args.push(
                    if crate::policy::is_global_read_only() {
                        "read-only"
                    } else {
                        "danger-full-access"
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
                // Передаём промпт через stdin (`-`), чтобы на Windows никогда не было `batch file arguments are invalid`.
                args.push("-".to_string());
                stdin_payload = Some(combined);
            }
            "anthropic" => {
                if !crate::policy::is_global_read_only() {
                    args.push("--permission-mode".to_string());
                    args.push("bypassPermissions".to_string());
                }
                if !safe_model.is_empty() && safe_model != "claude-default" {
                    args.push("--model".to_string());
                    args.push(safe_model.to_string());
                }
                args.push("-p".to_string());
                stdin_payload = Some(combined);
            }
            _ => {}
        }
    }

    let mut attempt: u8 = 0;
    loop {
        attempt += 1;
        let (resolved_prog, pre_args) = crate::oauth::resolve_windows_cli_command(&bin);
        let mut cmd = tokio::process::Command::new(&resolved_prog);
        cmd.args(&pre_args)
            .args(&args)
            .env("PATH", &path_env)
            .env("NO_COLOR", "1")
            .stdin(if stdin_payload.is_some() {
                std::process::Stdio::piped()
            } else {
                std::process::Stdio::null()
            })
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        crate::oauth::strip_provider_api_key_envs(&mut cmd, provider);
        if let Some(iso_home) = isolated_home {
            crate::oauth::apply_isolated_cli_env(&mut cmd, provider, Some(iso_home));
        }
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
        if let Some(payload_text) = stdin_payload.clone() {
            if let Some(mut stdin_h) = child.stdin.take() {
                tokio::spawn(async move {
                    let _ = stdin_h.write_all(payload_text.as_bytes()).await;
                    let _ = stdin_h.shutdown().await;
                });
            }
        }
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
                let fatal_limit_err: std::sync::Arc<std::sync::Mutex<Option<(String, tokio::time::Instant)>>> =
            std::sync::Arc::new(std::sync::Mutex::new(None));
        let fatal_limit_err_w = std::sync::Arc::clone(&fatal_limit_err);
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
            let mut in_user_echo = false;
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
                                    let low_one = one.trim().to_ascii_lowercase();
                                    if matches!(low_one.as_str(), "user" | "user:") {
                                        in_user_echo = true;
                                    } else if matches!(
                                        low_one.as_str(),
                                        "thinking" | "thinking:" | "thought" | "thought:" | "codex" | "codex:" | "assistant" | "assistant:" | "exec" | "exec:" | "final" | "final:" | "tokens used" | "tokens used:"
                                    ) || low_one.starts_with("tokens used") || (low_one.starts_with("error:") && !low_one.contains("rbx_sequential_uploader")) {
                                        in_user_echo = false;
                                    }
                                    if !in_user_echo && is_cli_fatal_limit_line(&one) {
                                        if let Ok(mut g) = fatal_limit_err_w.lock() {
                                            if g.is_none() {
                                                *g = Some((crate::oauth::redact_secrets(&strip_ansi(&one)), tokio::time::Instant::now()));
                                            }
                                        }
                                    }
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
            if let Some((limit_msg, seen_at)) = fatal_limit_err.lock().ok().and_then(|g| g.clone()) {
                if seen_at.elapsed() >= Duration::from_millis(1800) {
                    crate::actions::terminate_child_tree(&mut child).await;
                    out_task.abort();
                    err_task.abort();
                    let se = crate::oauth::classify_cli_error_structured(provider, None, &limit_msg, "", Some(safe_model));
                    return Err(crate::oauth::format_structured_error(&se));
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

#[cfg(test)]
mod http_cancel_tests {
    use super::*;

    #[tokio::test]
    async fn cancellation_is_scoped_and_drops_a_pending_body() {
        let (started, ready) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(await_http("test-prism-a", async move {
            let _ = started.send(());
            std::future::pending::<Result<(), String>>().await
        }));
        ready.await.unwrap();
        cancel_request_by_id("test-prism-b");
        tokio::task::yield_now().await;
        assert!(!task.is_finished());
        cancel_request_by_id("test-prism-a");
        let result = tokio::time::timeout(Duration::from_secs(2), task)
            .await.unwrap().unwrap();
        assert!(result.unwrap_err().contains("отменён"));
        assert!(!is_req_cancelled(0, Some("test-prism-a")));
        assert!(await_http("test-prism-b", async { Ok(()) }).await.is_err());
        assert_eq!(await_http("test-prism-c", async { Ok(42) }).await, Ok(42));
    }
}

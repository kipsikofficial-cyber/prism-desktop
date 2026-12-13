// Клиент официальных API Gemini, OpenAI (ChatGPT) и Anthropic (строго один ключ на провайдера, без ротации).
use crate::config::load_config;
use reqwest::Client;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tokio::io::AsyncReadExt;

static ACTIVE_REQ_GEN: AtomicU64 = AtomicU64::new(0);
static CANCEL_REQ_GEN: AtomicU64 = AtomicU64::new(0);
const MAX_CLI_OUTPUT_BYTES: u64 = 8 * 1024 * 1024; // 8 MiB per pipe
pub const MAX_AI_REQUEST_TIMEOUT_SECS: u64 = 3600; // жёсткий предел ожидания (60 минут)

pub fn effective_timeout_secs(timeout_secs: Option<u64>) -> u64 {
    match timeout_secs {
        Some(secs) if secs > 0 => secs.min(MAX_AI_REQUEST_TIMEOUT_SECS),
        _ => MAX_AI_REQUEST_TIMEOUT_SECS,
    }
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

pub fn is_cancel_requested(gen: u64) -> bool {
    gen > 0 && CANCEL_REQ_GEN.load(Ordering::SeqCst) >= gen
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
    let limit_secs = effective_timeout_secs(timeout_secs);
    req = req.timeout(Duration::from_secs(limit_secs));
    let req_gen = begin_request();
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
                crate::oauth::StructuredError::timeout(provider, model, limit_secs, &detail)
            } else {
                crate::oauth::StructuredError::network(provider, model, &detail)
            };
            Err(crate::oauth::format_structured_error(&se))
        }
        Err(_) => Err("Запрос отменён пользователем.".to_string()),
    }
}

pub fn build_client() -> Client {
    Client::builder()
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
        }))
        .build()
        .unwrap_or_else(|_| Client::new())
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

fn extract_gemini_text(v: &Value) -> Option<String> {
    if let Some(parts) = v.pointer("/candidates/0/content/parts").and_then(Value::as_array) {
        let joined: String = parts
            .iter()
            .filter(|p| p.get("thought").and_then(Value::as_bool) != Some(true))
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<&str>>()
            .join("");
        if !joined.trim().is_empty() {
            return Some(joined);
        }
    }
    v.pointer("/candidates/0/content/parts/0/text")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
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
            if let Some(text) = extract_gemini_text(&v) {
                return Ok((text, idx, host_label));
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
                return call_via_official_cli("gemini", &safe_model, system, prompt, None, effort, None, false, timeout_secs).await;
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
                    gen_cfg["thinkingConfig"] = json!({ "thinkingBudget": budget });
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
            call_gemini_generate_content_opts(client, &key, &model_id, &body, None, timeout_secs)
                .await
                .map(|(text, _, _)| text)
                .map_err(|(_, msg)| msg)
        }
        "openai" => {
            let Some(key) = cfg.openai_key.filter(|k| !k.is_empty()) else {
                if image_base64.is_some_and(|s| !s.is_empty()) {
                    return Err("Анализ скриншотов через CLI-сессию пока не поддерживается — используй текстовый запрос.".to_string());
                }
                return call_via_official_cli("openai", &safe_model, system, prompt, None, effort, None, false, timeout_secs).await;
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
            let is_reasoning = model_id.starts_with("gpt-5")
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
            let msg_content = v.pointer("/choices/0/message/content");
            if let Some(text) = msg_content.and_then(Value::as_str) {
                return Ok(text.to_string());
            }
            if let Some(arr) = msg_content.and_then(Value::as_array) {
                let joined: String = arr
                    .iter()
                    .filter_map(|part| part.get("text").and_then(Value::as_str))
                    .collect::<Vec<&str>>()
                    .join("\n");
                if !joined.trim().is_empty() {
                    return Ok(joined);
                }
            }
            Err("Пустой ответ от OpenAI API".to_string())
        }
        "anthropic" => {
            let Some(key) = cfg.anthropic_key.filter(|k| !k.is_empty()) else {
                if image_base64.is_some_and(|s| !s.is_empty()) {
                    return Err("Анализ скриншотов через CLI-сессию пока не поддерживается — используй текстовый запрос.".to_string());
                }
                return call_via_official_cli("anthropic", &safe_model, system, prompt, None, effort, None, false, timeout_secs).await;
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
            v.pointer("/content/0/text")
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| "Пустой ответ от Anthropic API".to_string())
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
) -> Result<(String, bool), String> {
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
        let txt = call_provider_with_options(
            client, provider, model, system, prompt, None, None, 8192, None, safe_effort, timeout_secs,
        )
        .await?;
        return Ok((txt, false));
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
            Some((app, req_id)),
            resume_conv_id,
        )
        .await;
    }
    if stored_key.is_some() {
        let txt = call_provider_with_options(
            client, provider, model, system, prompt, None, None, 8192, None, safe_effort, timeout_secs,
        )
        .await?;
        return Ok((txt, false));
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
    )
    .await
    .map(|(s, _)| s)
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
    stream_ctx: Option<(&AppHandle, &str)>,
    resume_conv_id: Option<&str>,
) -> Result<(String, bool), String> {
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
        let emit_pair = stream_ctx.map(|(a, r)| (a.clone(), r.to_string()));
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
                            let room = (MAX_CLI_OUTPUT_BYTES as usize).saturating_sub(all.len());
                            if room == 0 {
                                break;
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
            let mut buf = Vec::new();
            if let Some(h) = stderr_h.take() {
                let _ = h.take(MAX_CLI_OUTPUT_BYTES).read_to_end(&mut buf).await;
            }
            buf
        });

        let req_gen = begin_request();
        let limit_secs = effective_timeout_secs(timeout_secs);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(limit_secs);

        let exit_status = loop {
            if is_cancel_requested(req_gen) {
                crate::actions::terminate_child_tree(&mut child).await;
                out_task.abort();
                err_task.abort();
                return Err("Запрос отменён пользователем.".to_string());
            }
            if tokio::time::Instant::now() >= deadline {
                crate::actions::terminate_child_tree(&mut child).await;
                out_task.abort();
                err_task.abort();
                let se = crate::oauth::StructuredError::timeout(provider, Some(safe_model), limit_secs, label);
                return Err(crate::oauth::format_structured_error(&se));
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
        let err_bytes = err_task.await.unwrap_or_default();
        let stdout = String::from_utf8_lossy(&out_bytes).trim().to_string();
        let stderr = String::from_utf8_lossy(&err_bytes).trim().to_string();
        if exit_status.success() && !stdout.is_empty() {
            if provider == "gemini" {
                crate::oauth::record_gemini_runtime_hint(None);
            }
            return Ok((stdout, streamed));
        }

        let se = crate::oauth::classify_cli_error_structured(provider, exit_status.code(), &stderr, &stdout, Some(safe_model));
        if se.retryable && matches!(se.code, "PROVIDER_UNAVAILABLE" | "NETWORK_ERROR") && attempt == 1 && !streamed {
            tokio::time::sleep(Duration::from_millis(450)).await;
            continue;
        }
        return Err(crate::oauth::format_structured_error(&se));
    }
}

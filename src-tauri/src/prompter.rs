// Быстрый AI-промптер v3.6 на базе официального Gemini API (поддерживает ключи AIza… и AQ.…).
// Ключ хранится только локально в config.json (chmod 0600) или переменной среды PRISM_PROMPTER_API_KEY.
use crate::api::call_gemini_generate_content;
use crate::config::load_config;
use reqwest::Client;
use serde::Serialize;
use serde_json::json;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Debug, Serialize)]
pub struct OptimizeResult {
    pub optimized: String,
    pub orig_tokens: u32,
    pub opt_tokens: u32,
    pub saved_pct: u32,
    pub elapsed_ms: u64,
    pub engine: String,
    pub domain: String,
    pub quality_score: u8,
    pub missing_info: Vec<String>,
}

const FAST_FREE_GEMINI_MODELS: &[&str] = &[
    "gemini-3.5-flash-lite",
    "gemini-3.8-flash",
    "gemini-4-hydrogen",
    "gemini-2.5-flash-lite",
];

fn cached_route() -> &'static Mutex<Option<(usize, String)>> {
    static ROUTE: OnceLock<Mutex<Option<(usize, String)>>> = OnceLock::new();
    ROUTE.get_or_init(|| Mutex::new(None))
}

pub fn clear_cached_route() {
    if let Ok(mut g) = cached_route().lock() {
        *g = None;
    }
}

pub fn estimate_tokens(text: &str) -> u32 {
    if text.is_empty() {
        return 0;
    }
    let mut cyr = 0usize;
    let mut other = 0usize;
    for ch in text.chars() {
        if ('\u{0400}'..='\u{04FF}').contains(&ch) {
            cyr += 1;
        } else {
            other += 1;
        }
    }
    ((cyr as f64 / 2.25) + (other as f64 / 3.85))
        .ceil()
        .max(1.0) as u32
}

fn calc_saved(orig: u32, opt: u32) -> u32 {
    if orig > opt {
        (((orig - opt) as f64 / orig as f64) * 100.0).round() as u32
    } else {
        0
    }
}

fn resolve_gemini_prompter_key() -> Option<String> {
    let cfg = load_config();
    if let Some(k) = cfg.prompter_key.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        return Some(k);
    }
    if let Some(k) = cfg.gemini_key.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        return Some(k);
    }
    std::env::var("PRISM_PROMPTER_API_KEY")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn build_model_candidates(requested: &str) -> Vec<String> {
    let mut list: Vec<String> = Vec::new();
    let req = requested.trim();
    if !req.is_empty()
        && req != "auto"
        && req != "local"
        && req.starts_with("gemini-")
        && req.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.'))
    {
        list.push(req.to_string());
    } else if let Some((_, cached_m)) = cached_route().lock().ok().and_then(|g| g.clone()) {
        list.push(cached_m);
    }
    for &m in FAST_FREE_GEMINI_MODELS {
        if !list.iter().any(|x| x == m) {
            list.push(m.to_string());
        }
    }
    list
}

fn clean_model_output(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    if s.starts_with("```") {
        if let Some(nl) = s.find('\n') {
            s = s[nl + 1..].to_string();
        }
        if let Some(end) = s.rfind("```") {
            s = s[..end].to_string();
        }
        s = s.trim().to_string();
    }
    if (s.starts_with('«') && s.ends_with('»')) || (s.starts_with('"') && s.ends_with('"')) {
        let inner: String = s.chars().skip(1).take(s.chars().count().saturating_sub(2)).collect();
        if !inner.trim().is_empty() {
            s = inner.trim().to_string();
        }
    }
    s
}

fn split_leading_slash_commands(input: &str) -> (String, String) {
    let mut rest = input.trim_start();
    let mut cmds: Vec<String> = Vec::new();
    while rest.starts_with('/') {
        let token_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let token = &rest[..token_end];
        let valid_cmd = token.len() > 1
            && token[1..]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !valid_cmd {
            break;
        }
        cmds.push(token.to_string());
        rest = rest[token_end..].trim_start();
    }
    (cmds.join(" "), rest.trim().to_string())
}

pub async fn optimize(
    client: &Client,
    raw: &str,
    mode: &str,
    target_lang: &str,
    optimizer_model: &str,
    workspace_context: &str,
    _target_family: &str,
) -> Result<OptimizeResult, String> {
    let input = raw.trim();
    if input.is_empty() {
        return Err("Сначала напиши текст запроса.".to_string());
    }

    let (cmd_prefix, body_input) = split_leading_slash_commands(input);
    if body_input.is_empty() {
        return Err("Добавь текст задачи после команд плагинов.".to_string());
    }

    let Some(api_key) = resolve_gemini_prompter_key() else {
        return Err("NO_PROMPTER_KEY:Добавь Gemini API-ключ для быстрого промптера.".to_string());
    };

    let t0 = Instant::now();
    let lang_hint = match target_lang.trim() {
        "en" => "Write the improved prompt in crisp, natural English, adding 'Отвечай на русском.' at the end.",
        "ru" => "Пиши улучшенный промпт на живом, профессиональном и чётком русском языке (технические термины, пути, идентификаторы, команды и названия оставляй в оригинале).",
        _ => "Сохраняй тот же язык, на котором написан черновик пользователя (технические термины, пути, URL, команды и имена оставляй без искажений).",
    };

    let style_hint = match mode.trim() {
        "compress" => "Сделай текст максимально плотным, точным и ёмким: сохрани все факты, названия, пути, требования и ограничения, убрав всю воду.",
        "code" => "Преврати черновик в детальное, сильное техническое задание уровня Senior-разработчика: чёткая цель, затронутые файлы/модули и контекст из черновика, конкретные функциональные и архитектурные требования, важные крайние случаи (edge cases), критерии качества и ожидаемый результат.",
        "agent" => "Преврати черновик в чёткое, подробное задание для автономного агента: главная цель, последовательность конкретных действий, ограничения и границы безопасности, проверка результата после выполнения.",
        _ => "Сделай промпт по-настоящему качественным, подробным и структурированным, чтобы нейросеть с первого раза выдала результат топ-уровня. Для короткой бытовой реплики (1 фраза) просто сделай её ясной и точной. Для любой рабочей, творческой, дизайн- или техзадачи раскрой черновик в чёткую спецификацию: понятная цель, конкретные требования к содержанию/качеству/визуалу/логике, важные детали и крайние случаи, ожидаемый формат и критерии готовности — структурированно (короткие абзацы и маркированные пункты), без воды и канцелярита.",
    };

    let system = format!(
        "Ты элитный промпт-инженер и редактор задач в Prism Black. Твоя единственная задача — превратить сырой черновик пользователя в сильный, подробный, кристально понятный промпт, по которому Codex, Claude или Gemini с первого раза выдадут максимально качественный результат.\n\
        Строгие правила:\n\
        1. Никогда не отвечай на сам запрос и не выполняй его — только перепиши и улучши формулировку промпта.\n\
        2. НИКОГДА не удаляй, не переводи и не изменяй слэш-команды плагинов (вроде /ui, /motion, /clean, /video, /web), упоминания плагинов, MCP-серверов, инструментов, путей к файлам, URL, имён, цифр и запретов пользователя.\n\
        3. Разворачивай размытые формулировки («сделай красиво», «улучши всё», «нормально») в конкретные, измеримые и практичные критерии качества, соответствующие смыслу запроса, но не противоречь замыслу пользователя и не выдумывай несуществующих фактов/путей.\n\
        4. Убирай слова-паразиты, повторы и опечатки; запрещены дешёвые шаблоны вроде «Ты опытный эксперт с 20-летним стажем» или «Без воды и вводных фраз».\n\
        5. {style_hint}\n\
        6. {lang_hint}\n\
        7. Верни ТОЛЬКО готовый улучшенный промпт — без приветствий, пояснений, кавычек и тройных кавычек."
    );

    let user_msg = if workspace_context.trim().is_empty() {
        body_input.clone()
    } else {
        format!(
            "Контекст (для понимания, не копируй лишнее):\n{}\n\nЧерновик пользователя:\n{}",
            workspace_context.trim(),
            body_input
        )
    };

    let body = json!({
        "systemInstruction": { "parts": [{ "text": system }] },
        "contents": [{ "role": "user", "parts": [{ "text": user_msg }] }],
        "generationConfig": {
            "temperature": 0.25,
            "maxOutputTokens": 2048
        }
    });

    let pref_host = cached_route().lock().ok().and_then(|g| g.as_ref().map(|x| x.0));
    let candidates = build_model_candidates(optimizer_model);
    let mut last_err = "Не удалось улучшить промпт через Gemini API.".to_string();

    for model_id in candidates {
        let call_res = tokio::time::timeout(
            Duration::from_secs(18),
            call_gemini_generate_content(client, &api_key, &model_id, &body, pref_host),
        )
        .await;

        match call_res {
            Ok(Ok((text, host_idx, _host_lbl))) => {
                let cleaned = clean_model_output(&text);
                if cleaned.is_empty() {
                    last_err = "Gemini API вернул пустой текст.".to_string();
                    continue;
                }
                if let Ok(mut g) = cached_route().lock() {
                    *g = Some((host_idx, model_id.clone()));
                }
                let final_out = if cmd_prefix.is_empty() {
                    cleaned
                } else {
                    format!("{cmd_prefix} {cleaned}")
                };
                let orig_tokens = estimate_tokens(input);
                let opt_tokens = estimate_tokens(&final_out);
                return Ok(OptimizeResult {
                    optimized: final_out,
                    orig_tokens,
                    opt_tokens,
                    saved_pct: calc_saved(orig_tokens, opt_tokens),
                    elapsed_ms: t0.elapsed().as_millis().max(1) as u64,
                    engine: model_id,
                    domain: "general".to_string(),
                    quality_score: 94,
                    missing_info: Vec::new(),
                });
            }
            Ok(Err((status, msg))) => {
                last_err = msg;
                if matches!(status, 403 | 404 | 429 | 500 | 502 | 503 | 504) {
                    continue;
                }
                if status == 400 && last_err.to_ascii_lowercase().contains("model") {
                    continue;
                }
                return Err(last_err);
            }
            Err(_) => {
                last_err = format!("Тайм-аут Gemini API ({model_id}).");
                continue;
            }
        }
    }

    Err(last_err)
}

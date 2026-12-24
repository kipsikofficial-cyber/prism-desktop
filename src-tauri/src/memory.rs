// Prism 7.0 — Shared Intelligent User Memory.
// Persistent, cross-provider/cross-account memory with strict secret protection,
// personal vs confidential work_project scope isolation, deduplication, outdated-fact updates,
// semantic retrieval within configurable token limits, and optional async LLM consolidation.
use crate::config::{now_unix_secs, prism_data_dir, read_json_file, write_secure_json};
use crate::oauth;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub auto_update: bool,
    #[serde(default = "default_max_items")]
    pub max_items: usize,
    #[serde(default = "default_max_tokens")]
    pub max_context_tokens: usize,
    /// Providers authorized by the user to receive shared memory ("openai", "anthropic", "gemini").
    #[serde(default = "default_authorized_providers")]
    pub authorized_providers: Vec<String>,
    /// Optional explicit account ID allowlist. Empty means all accounts of authorized providers.
    #[serde(default)]
    pub authorized_account_ids: Vec<String>,
    /// Never leak confidential work_project memories to Personal or Dot modes unless explicitly enabled.
    #[serde(default)]
    pub allow_work_memory_in_personal: bool,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            auto_update: true,
            max_items: default_max_items(),
            max_context_tokens: default_max_tokens(),
            authorized_providers: default_authorized_providers(),
            authorized_account_ids: Vec::new(),
            allow_work_memory_in_personal: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UserProfileSummary {
    #[serde(default)]
    pub preferences: Vec<String>,
    #[serde(default)]
    pub communication_style: Vec<String>,
    #[serde(default)]
    pub long_term_goals: Vec<String>,
    #[serde(default)]
    pub current_projects: Vec<String>,
    #[serde(default)]
    pub personal_facts: Vec<String>,
    #[serde(default)]
    pub explicit_instructions: Vec<String>,
    #[serde(default)]
    pub updated_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryItem {
    pub id: String,
    /// "personal" | "work_project"
    pub scope: String,
    #[serde(default)]
    pub project_id: Option<String>,
    /// "preference" | "style" | "goal" | "project" | "fact" | "instruction" | "conversation_summary"
    pub category: String,
    pub content: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default = "default_confidence")]
    pub confidence: f32,
    #[serde(default)]
    pub source_conv_id: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    pub created_at: u64,
    pub updated_at: u64,
    #[serde(default)]
    pub last_used_at: u64,
    #[serde(default)]
    pub use_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MemoryStore {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub config: MemoryConfig,
    #[serde(default)]
    pub profile: UserProfileSummary,
    #[serde(default)]
    pub items: Vec<MemoryItem>,
}

fn default_true() -> bool {
    true
}
fn default_max_items() -> usize {
    120
}
fn default_max_tokens() -> usize {
    700
}
fn default_confidence() -> f32 {
    0.85
}
fn default_authorized_providers() -> Vec<String> {
    vec![
        "openai".to_string(),
        "anthropic".to_string(),
        "gemini".to_string(),
    ]
}

fn memory_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn memory_path() -> Result<PathBuf, String> {
    Ok(prism_data_dir()?.join("memory.json"))
}

/// Strictly detects credentials, API keys, tokens, private keys, or password assignments
/// that must NEVER be saved into AI user memory.
pub fn contains_secret_material(text: &str) -> bool {
    let low = text.to_ascii_lowercase();
    let forbidden_prefixes = [
        "sk-ant-",
        "sk-proj-",
        "sk-svcacct-",
        "sk-",
        "aiza",
        "ya29.",
        "eyjhbgci",
        "ghp_",
        "gho_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "ntn_",
        "-----begin ",
        "bearer ",
    ];
    for p in forbidden_prefixes {
        if low.contains(p) {
            // Confirm token-like length after short prefixes like "sk-"
            if p == "sk-" {
                if text.split_whitespace().any(|w| w.starts_with("sk-") && w.len() >= 18) {
                    return true;
                }
            } else {
                return true;
            }
        }
    }
    let sensitive_assignments = [
        "password=",
        "password:",
        "пароль:",
        "пароль=",
        "api_key=",
        "api_key:",
        "api key:",
        "client_secret=",
        "client_secret:",
        "refresh_token=",
        "access_token=",
        "private_key",
        "seed phrase",
        "сид-фраза",
        "мнемоническая фраза",
    ];
    if sensitive_assignments.iter().any(|k| low.contains(k)) {
        return true;
    }
    false
}

fn tokenize_semantic(text: &str) -> HashSet<String> {
    let mut set = HashSet::new();
    for raw in text
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
    {
        let w = raw.trim();
        if w.chars().count() >= 3 {
            set.insert(w.to_string());
            // Simple stem prefix (5 chars) improves RU/EN inflected matching
            let stem: String = w.chars().take(5).collect();
            if stem.chars().count() >= 4 {
                set.insert(stem);
            }
        }
    }
    set
}

fn jaccard_similarity(a: &HashSet<String>, b: &HashSet<String>) -> f32 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.intersection(b).count() as f32;
    let uni = a.union(b).count() as f32;
    if uni == 0.0 { 0.0 } else { inter / uni }
}

fn extract_keywords(text: &str) -> Vec<String> {
    let mut out: Vec<String> = text
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .filter(|w| w.chars().count() >= 3)
        .map(str::to_string)
        .collect();
    out.sort();
    out.dedup();
    out.truncate(16);
    out
}

fn load_store_unlocked() -> MemoryStore {
    let Ok(path) = memory_path() else {
        return MemoryStore::default();
    };
    let mut st = read_json_file::<MemoryStore>(&path).unwrap_or_default();
    if st.version == 0 {
        st.version = 1;
    }
    st
}

fn save_store_unlocked(st: &MemoryStore) -> Result<(), String> {
    let path = memory_path()?;
    write_secure_json(&path, st)
}

fn rebuild_profile_summary(st: &mut MemoryStore) {
    let mut profile = UserProfileSummary {
        updated_at: now_unix_secs(),
        ..Default::default()
    };
    for item in st.items.iter().filter(|i| i.scope == "personal") {
        let target = match item.category.as_str() {
            "preference" => &mut profile.preferences,
            "style" => &mut profile.communication_style,
            "goal" => &mut profile.long_term_goals,
            "project" => &mut profile.current_projects,
            "instruction" => &mut profile.explicit_instructions,
            "fact" => &mut profile.personal_facts,
            _ => continue,
        };
        if target.len() < 12 && !target.contains(&item.content) {
            target.push(item.content.clone());
        }
    }
    st.profile = profile;
}

fn upsert_item_unlocked(
    st: &mut MemoryStore,
    scope: &str,
    project_id: Option<String>,
    category: &str,
    content: &str,
    source_conv_id: Option<String>,
    pinned: bool,
) -> Result<MemoryItem, String> {
    let cleaned = content.trim();
    if cleaned.is_empty() {
        return Err("Текст памяти не может быть пустым".to_string());
    }
    if contains_secret_material(cleaned) {
        return Err("В память запрещено сохранять пароли, API-ключи, токены и секретные данные".to_string());
    }
    let safe_content: String = oauth::redact_secrets(cleaned).chars().take(480).collect();
    let scope_norm = if scope == "work_project" { "work_project" } else { "personal" };
    let cat_norm = match category.trim().to_ascii_lowercase().as_str() {
        "preference" | "style" | "goal" | "project" | "fact" | "instruction" | "conversation_summary" => {
            category.trim().to_ascii_lowercase()
        }
        _ => "fact".to_string(),
    };

    let now = now_unix_secs();
    let new_tokens = tokenize_semantic(&safe_content);

    // Deduplication & outdated fact update: if highly similar item exists in same scope+category, update it in place!
    if let Some(existing) = st.items.iter_mut().find(|item| {
        item.scope == scope_norm
            && item.category == cat_norm
            && item.project_id == project_id
            && (item.content.eq_ignore_ascii_case(&safe_content)
                || jaccard_similarity(&tokenize_semantic(&item.content), &new_tokens) >= 0.58)
    }) {
        existing.content = safe_content;
        existing.keywords = extract_keywords(&existing.content);
        existing.updated_at = now;
        if pinned {
            existing.pinned = true;
        }
        if source_conv_id.is_some() {
            existing.source_conv_id = source_conv_id;
        }
        let cloned = existing.clone();
        rebuild_profile_summary(st);
        return Ok(cloned);
    }

    let rand = oauth::random_urlsafe(6)?;
    let clean: String = rand.chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect();
    let item = MemoryItem {
        id: format!("mem_{}_{}", now, clean.to_ascii_lowercase()),
        scope: scope_norm.to_string(),
        project_id,
        category: cat_norm,
        keywords: extract_keywords(&safe_content),
        content: safe_content,
        confidence: 0.9,
        source_conv_id,
        pinned,
        created_at: now,
        updated_at: now,
        last_used_at: now,
        use_count: 0,
    };
    st.items.insert(0, item.clone());

    // Enforce configurable memory limit, preserving pinned items first
    let max_items = st.config.max_items.clamp(10, 500);
    if st.items.len() > max_items {
        st.items.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        st.items.truncate(max_items);
    }

    rebuild_profile_summary(st);
    Ok(item)
}

pub fn get_memory_state() -> MemoryStore {
    let _guard = memory_lock().lock().unwrap_or_else(|e| e.into_inner());
    load_store_unlocked()
}

pub fn update_memory_config(next: MemoryConfig) -> Result<MemoryConfig, String> {
    let _guard = memory_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut st = load_store_unlocked();
    let mut cfg = next;
    cfg.max_items = cfg.max_items.clamp(10, 500);
    cfg.max_context_tokens = cfg.max_context_tokens.clamp(120, 4000);
    st.config = cfg.clone();
    if st.items.len() > cfg.max_items {
        st.items.truncate(cfg.max_items);
    }
    rebuild_profile_summary(&mut st);
    save_store_unlocked(&st)?;
    Ok(cfg)
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct AddMemoryRequest {
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub category: String,
    pub content: String,
    #[serde(default)]
    pub source_conv_id: Option<String>,
    #[serde(default)]
    pub pinned: bool,
}

pub fn add_memory_item(req: AddMemoryRequest) -> Result<MemoryItem, String> {
    let _guard = memory_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut st = load_store_unlocked();
    let item = upsert_item_unlocked(
        &mut st,
        &req.scope,
        req.project_id,
        &req.category,
        &req.content,
        req.source_conv_id,
        req.pinned,
    )?;
    save_store_unlocked(&st)?;
    Ok(item)
}

pub fn edit_memory_item(
    id: &str,
    content: Option<&str>,
    category: Option<&str>,
    scope: Option<&str>,
    pinned: Option<bool>,
) -> Result<MemoryItem, String> {
    let _guard = memory_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut st = load_store_unlocked();
    let idx = st
        .items
        .iter()
        .position(|i| i.id == id)
        .ok_or_else(|| "Запись памяти не найдена".to_string())?;
    if let Some(text) = content.map(str::trim).filter(|s| !s.is_empty()) {
        if contains_secret_material(text) {
            return Err("В память запрещено сохранять пароли, API-ключи и токены".to_string());
        }
        st.items[idx].content = oauth::redact_secrets(text).chars().take(480).collect();
        st.items[idx].keywords = extract_keywords(&st.items[idx].content);
    }
    if let Some(cat) = category.map(str::trim).filter(|s| !s.is_empty()) {
        st.items[idx].category = cat.to_ascii_lowercase();
    }
    if let Some(sc) = scope {
        st.items[idx].scope = if sc == "work_project" {
            "work_project".to_string()
        } else {
            "personal".to_string()
        };
    }
    if let Some(p) = pinned {
        st.items[idx].pinned = p;
    }
    st.items[idx].updated_at = now_unix_secs();
    let updated = st.items[idx].clone();
    rebuild_profile_summary(&mut st);
    save_store_unlocked(&st)?;
    Ok(updated)
}

pub fn delete_memory_item(id: &str) -> Result<Value, String> {
    let _guard = memory_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut st = load_store_unlocked();
    let before = st.items.len();
    st.items.retain(|i| i.id != id);
    rebuild_profile_summary(&mut st);
    save_store_unlocked(&st)?;
    Ok(json!({ "ok": true, "removed": before != st.items.len() }))
}

pub fn clear_memory(scope_filter: Option<&str>) -> Result<Value, String> {
    let _guard = memory_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut st = load_store_unlocked();
    if let Some(sc) = scope_filter.map(str::trim).filter(|s| !s.is_empty()) {
        st.items.retain(|i| i.scope != sc);
    } else {
        st.items.clear();
    }
    rebuild_profile_summary(&mut st);
    save_store_unlocked(&st)?;
    Ok(json!({ "ok": true, "remaining": st.items.len() }))
}

pub fn export_memory_json() -> Result<String, String> {
    let st = get_memory_state();
    serde_json::to_string_pretty(&st).map_err(|e| e.to_string())
}

/// Deterministic + pattern-based intelligent extraction for immediate/offline consolidation,
/// paired with optional economical LLM summarization.
pub fn extract_memory_candidates_deterministic(user_msg: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let trimmed = user_msg.trim();
    if trimmed.len() < 8 || contains_secret_material(trimmed) {
        return found;
    }
    let low = trimmed.to_ascii_lowercase();

    // Explicit user instructions ("запомни", "remember that", "всегда отвечай", "always answer")
    let instruction_markers = [
        "запомни,",
        "запомни:",
        "запомни ",
        "remember that",
        "remember:",
        "всегда отвечай",
        "отвечай мне",
        "пиши кратко",
        "always reply",
        "please always",
        "prefer concise",
    ];
    if instruction_markers.iter().any(|m| low.contains(m)) {
        found.push(("instruction".to_string(), trimmed.chars().take(280).collect()));
    }

    // Personal facts & preferences ("меня зовут", "my name is", "я работаю", "i use", "я предпочитаю")
    let fact_markers = [
        "меня зовут ",
        "my name is ",
        "я работаю ",
        "i work as ",
        "мой проект ",
        "my project ",
        "я живу в ",
        "i live in ",
    ];
    if fact_markers.iter().any(|m| low.contains(m)) {
        found.push(("fact".to_string(), trimmed.chars().take(240).collect()));
    }

    let pref_markers = [
        "я предпочитаю ",
        "мне нравится ",
        "i prefer ",
        "моя цель ",
        "my goal is ",
    ];
    if pref_markers.iter().any(|m| low.contains(m)) {
        let cat = if low.contains("цель") || low.contains("goal") {
            "goal"
        } else {
            "preference"
        };
        found.push((cat.to_string(), trimmed.chars().take(240).collect()));
    }

    found
}

/// Consolidates durable memory from a conversation turn.
/// Uses an economical LLM when `use_llm` is true and an API key is available, always falling back
/// cleanly to deterministic extraction, while strictly filtering secrets.
pub async fn consolidate_turn(
    http: &reqwest::Client,
    user_msg: &str,
    assistant_msg: &str,
    mode: &str,
    project_id: Option<&str>,
    conv_id: Option<&str>,
    use_llm: bool,
) -> Result<Value, String> {
    let cfg = get_memory_state().config;
    if !cfg.enabled || !cfg.auto_update {
        return Ok(json!({ "ok": true, "added": 0, "skipped": "memory_disabled" }));
    }
    if contains_secret_material(user_msg) {
        return Ok(json!({ "ok": true, "added": 0, "skipped": "secret_filtered" }));
    }

    let scope = if mode == "work" && project_id.is_some() {
        "work_project"
    } else {
        "personal"
    };

    let mut extracted: Vec<(String, String)> = extract_memory_candidates_deterministic(user_msg);

    // Optional AI-powered summarization with economical model (only if user text is substantial and API key exists)
    if use_llm && user_msg.chars().count() >= 35 {
        if let Some(ai_items) = try_economical_llm_extract(http, user_msg, assistant_msg).await {
            for (cat, txt) in ai_items {
                if !contains_secret_material(&txt) {
                    extracted.push((cat, txt));
                }
            }
        }
    }

    let mut saved_ids = Vec::new();
    {
        let _guard = memory_lock().lock().unwrap_or_else(|e| e.into_inner());
        let mut st = load_store_unlocked();
        for (cat, content) in extracted.into_iter().take(4) {
            if let Ok(item) = upsert_item_unlocked(
                &mut st,
                scope,
                if scope == "work_project" {
                    project_id.map(str::to_string)
                } else {
                    None
                },
                &cat,
                &content,
                conv_id.map(str::to_string),
                false,
            ) {
                saved_ids.push(item.id);
            }
        }
        if !saved_ids.is_empty() {
            save_store_unlocked(&st)?;
        }
    }

    Ok(json!({ "ok": true, "added": saved_ids.len(), "ids": saved_ids }))
}

async fn try_economical_llm_extract(
    http: &reqwest::Client,
    user_msg: &str,
    assistant_msg: &str,
) -> Option<Vec<(String, String)>> {
    let app_cfg = crate::config::load_config();
    let system = "Extract durable user memory items from the exchange as a JSON array of {\"category\":\"preference|style|goal|project|fact|instruction\",\"content\":\"concise single sentence\"}. Return [] if nothing durable should be remembered. NEVER extract passwords, API keys, tokens, secrets, or transient one-off questions.";
    let prompt = format!(
        "User: {}\nAssistant: {}",
        user_msg.chars().take(1200).collect::<String>(),
        assistant_msg.chars().take(600).collect::<String>()
    );

    let raw_text = if let Some(key) = app_cfg.openai_key.as_deref().filter(|k| k.starts_with("sk-") && k.len() >= 20) {
        let resp = http
            .post("https://api.openai.com/v1/chat/completions")
            .bearer_auth(key)
            .timeout(std::time::Duration::from_secs(12))
            .json(&json!({
                "model": "gpt-4.1-mini",
                "max_completion_tokens": 250,
                "messages": [
                    { "role": "system", "content": system },
                    { "role": "user", "content": prompt }
                ]
            }))
            .send()
            .await
            .ok()?;
        let body = resp.json::<Value>().await.ok()?;
        body.pointer("/choices/0/message/content")?.as_str()?.to_string()
    } else if let Some(key) = app_cfg.gemini_key.as_deref().filter(|k| !k.trim().is_empty()) {
        let url = "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash-lite:generateContent";
        let resp = http
            .post(url)
            .header("x-goog-api-key", key)
            .timeout(std::time::Duration::from_secs(12))
            .json(&json!({
                "system_instruction": { "parts": [{ "text": system }] },
                "contents": [{ "role": "user", "parts": [{ "text": prompt }] }],
                "generationConfig": { "maxOutputTokens": 250, "temperature": 0.1 }
            }))
            .send()
            .await
            .ok()?;
        let body = resp.json::<Value>().await.ok()?;
        body.pointer("/candidates/0/content/parts/0/text")?.as_str()?.to_string()
    } else {
        return None;
    };

    let start = raw_text.find('[')?;
    let end = raw_text.rfind(']')?;
    if end <= start {
        return None;
    }
    let arr: Vec<Value> = serde_json::from_str(&raw_text[start..=end]).ok()?;
    let mut out = Vec::new();
    for item in arr.into_iter().take(4) {
        let cat = item.get("category").and_then(|v| v.as_str()).unwrap_or("fact");
        let content = item.get("content").and_then(|v| v.as_str()).unwrap_or("").trim();
        if content.len() >= 6 && !contains_secret_material(content) {
            out.push((cat.to_string(), content.to_string()));
        }
    }
    Some(out)
}

/// Retrieves relevant shared memory strictly respecting:
/// 1) `enabled` flag
/// 2) provider & account authorization
/// 3) Personal/Dot isolation from confidential `work_project` memories
/// 4) configurable token budget (`max_context_tokens`)
pub fn retrieve_relevant_context(
    query: &str,
    mode: &str,
    project_id: Option<&str>,
    provider: &str,
    account_id: Option<&str>,
) -> Value {
    let _guard = memory_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut st = load_store_unlocked();
    if !st.config.enabled {
        return json!({ "authorized": false, "context_block": "", "items": [] });
    }
    let norm_prov = crate::accounts::normalize_provider(provider).unwrap_or_else(|_| provider.to_string());
    if !st.config.authorized_providers.is_empty() && !st.config.authorized_providers.contains(&norm_prov) {
        return json!({ "authorized": false, "reason": "provider_not_authorized", "context_block": "", "items": [] });
    }
    if !st.config.authorized_account_ids.is_empty() {
        if let Some(aid) = account_id {
            if !st.config.authorized_account_ids.iter().any(|x| x == aid) {
                return json!({ "authorized": false, "reason": "account_not_authorized", "context_block": "", "items": [] });
            }
        }
    }

    let q_tokens = tokenize_semantic(query);
    let now = now_unix_secs();
    let is_work = mode == "work";

    let mut scored: Vec<(f32, usize)> = Vec::new();
    for (idx, item) in st.items.iter().enumerate() {
        // Strict separation of personal memory from confidential work project knowledge
        if item.scope == "work_project" {
            if !is_work && !st.config.allow_work_memory_in_personal {
                continue;
            }
            if is_work {
                if let (Some(req_p), Some(item_p)) = (project_id, item.project_id.as_deref()) {
                    if req_p != item_p {
                        continue;
                    }
                }
            }
        }

        let item_tokens = tokenize_semantic(&item.content);
        let sim = jaccard_similarity(&q_tokens, &item_tokens);
        let cat_weight = match item.category.as_str() {
            "instruction" => 0.45,
            "style" => 0.35,
            "preference" => 0.28,
            "project" => if is_work { 0.30 } else { 0.10 },
            "goal" => 0.22,
            _ => 0.15,
        };
        let pin_bonus = if item.pinned { 0.40 } else { 0.0 };
        let age_days = (now.saturating_sub(item.updated_at) as f32) / 86_400.0;
        let recency = (1.0 / (1.0 + age_days * 0.03)) * 0.15;
        let score = sim * 1.4 + cat_weight + pin_bonus + recency;
        scored.push((score, idx));
    }

    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));

    // Fit strictly within max_context_tokens (~3.5 chars per token for RU/EN mix)
    let max_chars = st.config.max_context_tokens.saturating_mul(3);
    let mut used_chars = 0usize;
    let mut picked_indices = Vec::new();
    let mut lines = Vec::new();

    for (_score, idx) in scored {
        let item = &st.items[idx];
        let line = format!("- [{}] {}", item.category, item.content);
        if used_chars + line.len() + 2 > max_chars {
            continue;
        }
        used_chars += line.len() + 2;
        picked_indices.push(idx);
        lines.push(line);
        if picked_indices.len() >= 18 {
            break;
        }
    }

    let mut picked_items = Vec::new();
    for idx in &picked_indices {
        st.items[*idx].last_used_at = now;
        st.items[*idx].use_count = st.items[*idx].use_count.saturating_add(1);
        picked_items.push(st.items[*idx].clone());
    }
    if !picked_indices.is_empty() {
        let _ = save_store_unlocked(&st);
    }

    let context_block = if lines.is_empty() {
        String::new()
    } else {
        format!(
            "[Shared User Memory — authorized for {}]\n{}\n",
            norm_prov,
            lines.join("\n")
        )
    };

    json!({
        "authorized": true,
        "provider": norm_prov,
        "count": picked_items.len(),
        "context_block": context_block,
        "items": picked_items
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn with_temp_dir<F: FnOnce()>(f: F) {
        let suffix = oauth::random_urlsafe(6).unwrap_or_else(|_| "mem".to_string());
        let dir = std::env::temp_dir().join(format!("prism_mem_test_{}", suffix));
        let _ = fs::create_dir_all(&dir);
        crate::config::set_test_data_dir(Some(dir.clone()));
        f();
        crate::config::set_test_data_dir(None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_secrets_and_isolates_work_memory_from_personal_and_dot() {
        with_temp_dir(|| {
            // Must reject credentials
            assert!(add_memory_item(AddMemoryRequest {
                scope: "personal".into(),
                category: "fact".into(),
                content: "My OpenAI key is sk-proj-1234567890abcdefghijklmnop".into(),
                ..Default::default()
            })
            .is_err());

            assert!(add_memory_item(AddMemoryRequest {
                scope: "personal".into(),
                category: "fact".into(),
                content: "пароль: SuperSecretPassword123".into(),
                ..Default::default()
            })
            .is_err());

            // Add personal preference & confidential work project note
            add_memory_item(AddMemoryRequest {
                scope: "personal".into(),
                category: "style".into(),
                content: "Всегда отвечай кратко на русском языке".into(),
                pinned: true,
                ..Default::default()
            })
            .expect("add personal");

            add_memory_item(AddMemoryRequest {
                scope: "work_project".into(),
                project_id: Some("proj_alpha".into()),
                category: "project".into(),
                content: "Confidential database migration schema for AlphaCorp".into(),
                ..Default::default()
            })
            .expect("add work");

            // Personal and Dot modes MUST NOT receive work_project memory
            let personal_ctx = retrieve_relevant_context("database migration", "personal", None, "openai", None);
            let personal_block = personal_ctx["context_block"].as_str().unwrap();
            assert!(personal_block.contains("кратко на русском"));
            assert!(!personal_block.contains("AlphaCorp"));

            let dot_ctx = retrieve_relevant_context("AlphaCorp", "dot", None, "openai", None);
            assert!(!dot_ctx["context_block"].as_str().unwrap().contains("AlphaCorp"));

            // Work mode with matching project_id DOES receive it
            let work_ctx = retrieve_relevant_context("database migration", "work", Some("proj_alpha"), "anthropic", None);
            assert!(work_ctx["context_block"].as_str().unwrap().contains("AlphaCorp"));

            // Unauthorized provider receives nothing
            let mut cfg = get_memory_state().config;
            cfg.authorized_providers = vec!["openai".into()];
            update_memory_config(cfg).unwrap();
            let denied = retrieve_relevant_context("привет", "personal", None, "gemini", None);
            assert_eq!(denied["authorized"], false);
            assert_eq!(denied["context_block"], "");
        });
    }

    #[test]
    fn deduplicates_and_updates_similar_memory_items() {
        with_temp_dir(|| {
            let m1 = add_memory_item(AddMemoryRequest {
                scope: "personal".into(),
                category: "preference".into(),
                content: "User prefers dark OLED theme and concise Rust code".into(),
                ..Default::default()
            })
            .unwrap();
            let m2 = add_memory_item(AddMemoryRequest {
                scope: "personal".into(),
                category: "preference".into(),
                content: "User prefers dark OLED theme and concise Rust code examples".into(),
                ..Default::default()
            })
            .unwrap();
            assert_eq!(m1.id, m2.id);
            assert_eq!(get_memory_state().items.len(), 1);
        });
    }
}

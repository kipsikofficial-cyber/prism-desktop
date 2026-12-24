// Prism 7.0 — Multi-Account Management with Secure Session Isolation & Backward Compatibility.
// Preserves all existing `config.json` API keys and default CLI sessions (`~/.codex`, `~/.claude`, `~/.gemini`, `agy`),
// while allowing users to add unlimited independent accounts per AI provider without overwriting credentials.
use crate::config::{load_config, now_unix_secs, prism_data_dir, read_json_file, write_secure_json};
use crate::oauth;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AccountUsageSnapshot {
    #[serde(default)]
    pub five_hour_remaining_pct: Option<f64>,
    #[serde(default)]
    pub weekly_remaining_pct: Option<f64>,
    #[serde(default)]
    pub reset_at: Option<u64>,
    #[serde(default)]
    pub reset_text: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub updated_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderAccount {
    pub id: String,
    /// Canonical provider: "openai" | "anthropic" | "gemini" | "openai_compatible"
    pub provider: String,
    /// "cli_oauth" | "api_key"
    pub auth_mode: String,
    pub display_name: String,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
    /// Lower number = higher routing priority (1, 2, 3...)
    #[serde(default = "default_priority")]
    pub priority: i32,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// True if this account is backed by the native default CLI store or legacy config.json key.
    #[serde(default)]
    pub is_legacy_default: bool,
    /// Isolated CLI session directory for additional CLI accounts (None = native `~/.codex`/`~/.claude`/`~/.gemini`).
    #[serde(default)]
    pub isolated_home: Option<String>,
    /// Optional custom base URL for `openai_compatible` or official API override.
    #[serde(default)]
    pub base_url: Option<String>,
    /// Genuinely reported available model slugs for this account (never invented).
    #[serde(default)]
    pub available_models: Vec<String>,
    /// Subscription tier ONLY when genuinely exposed by provider/JWT/CLI.
    #[serde(default)]
    pub subscription_tier: Option<String>,
    /// Usage/quota snapshot ONLY when genuinely exposed by provider.
    #[serde(default)]
    pub usage_limits: Option<AccountUsageSnapshot>,
    /// Real limit reset epoch seconds when exposed by provider.
    #[serde(default)]
    pub limit_reset_at: Option<u64>,
    /// "connected" | "needs_auth" | "rate_limited" | "quota_exhausted" | "budget_exceeded" | "error" | "disabled"
    #[serde(default = "default_status_needs_auth")]
    pub connection_status: String,
    /// "available" | "cooldown" | "unavailable"
    #[serde(default = "default_availability_available")]
    pub availability: String,
    #[serde(default)]
    pub cooldown_until: Option<u64>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub last_checked_at: Option<u64>,
    /// Optional monthly spending limit (USD) for paid API key accounts.
    #[serde(default)]
    pub monthly_budget_usd: Option<f64>,
    #[serde(default)]
    pub spent_usd_estimate: f64,
    #[serde(default)]
    pub budget_month: String,
    #[serde(default)]
    pub created_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoutingConfig {
    #[serde(default = "default_true")]
    pub auto_failover: bool,
    #[serde(default = "default_true")]
    pub cross_provider_fallback: bool,
    #[serde(default = "default_provider_order")]
    pub provider_fallback_order: Vec<String>,
    #[serde(default = "default_max_switches_turn")]
    pub max_switches_per_turn: usize,
    #[serde(default = "default_max_switches_task")]
    pub max_switches_per_task: usize,
    #[serde(default = "default_cooldown_secs")]
    pub default_cooldown_secs: u64,
    #[serde(default = "default_true")]
    pub notify_on_switch: bool,
}

impl Default for RoutingConfig {
    fn default() -> Self {
        Self {
            auto_failover: true,
            cross_provider_fallback: true,
            provider_fallback_order: default_provider_order(),
            max_switches_per_turn: default_max_switches_turn(),
            max_switches_per_task: default_max_switches_task(),
            default_cooldown_secs: default_cooldown_secs(),
            notify_on_switch: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AccountStore {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub accounts: Vec<ProviderAccount>,
    /// Active account ID per provider (`"openai"` -> `"acc_..."`).
    #[serde(default)]
    pub active_by_provider: HashMap<String, String>,
    /// Currently selected global primary account ID (shown in main switcher).
    #[serde(default)]
    pub global_active_account_id: Option<String>,
    #[serde(default)]
    pub routing: RoutingConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct AccountSecretsStore {
    #[serde(default)]
    api_keys: HashMap<String, String>,
}

/// Runtime credential bundle passed internally to `api.rs` (never exposed to frontend).
#[derive(Debug, Clone, Default)]
pub struct ResolvedAccountAuth {
    pub account_id: String,
    pub display_name: String,
    pub provider: String,
    pub auth_mode: String,
    pub api_key: Option<String>,
    pub base_url: Option<String>,
    pub isolated_home: Option<String>,
}

fn default_priority() -> i32 {
    100
}
fn default_true() -> bool {
    true
}
fn default_status_needs_auth() -> String {
    "needs_auth".to_string()
}
fn default_availability_available() -> String {
    "available".to_string()
}
fn default_provider_order() -> Vec<String> {
    vec![
        "openai".to_string(),
        "anthropic".to_string(),
        "gemini".to_string(),
    ]
}
fn default_max_switches_turn() -> usize {
    5
}
fn default_max_switches_task() -> usize {
    12
}
fn default_cooldown_secs() -> u64 {
    60
}

fn store_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

pub fn normalize_provider(raw: &str) -> Result<String, String> {
    let low = raw.trim().to_ascii_lowercase();
    match low.as_str() {
        "openai" | "chatgpt" | "codex" => Ok("openai".to_string()),
        "anthropic" | "claude" => Ok("anthropic".to_string()),
        "gemini" | "google" | "agy" | "antigravity" => Ok("gemini".to_string()),
        "openai_compatible" | "custom" | "local" => Ok("openai_compatible".to_string()),
        _ => Err(format!(
            "Неподдерживаемый провайдер: {}. Допустимы openai, anthropic, gemini, openai_compatible",
            raw
        )),
    }
}

fn accounts_path() -> Result<PathBuf, String> {
    Ok(prism_data_dir()?.join("accounts.json"))
}

fn secrets_path() -> Result<PathBuf, String> {
    Ok(prism_data_dir()?.join("accounts_secrets.json"))
}

fn sessions_base_dir() -> Result<PathBuf, String> {
    let dir = prism_data_dir()?.join("sessions");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    Ok(dir)
}

pub fn current_ym() -> String {
    // Simple UTC YYYY-MM calculation from unix epoch without external chrono dependency.
    let secs = now_unix_secs();
    let days = (secs / 86_400) as i64;
    // Civil date algorithm (Howard Hinnant)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{:04}-{:02}", year, m)
}

fn generate_account_id(provider: &str) -> Result<String, String> {
    let rand = oauth::random_urlsafe(8)?;
    let clean: String = rand
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(10)
        .collect();
    Ok(format!("acc_{}_{}", provider, clean.to_ascii_lowercase()))
}

pub fn mask_secret_preview(secret: &str) -> String {
    let trimmed = secret.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.is_empty() {
        return String::new();
    }
    if chars.len() <= 8 {
        return "••••".to_string();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{}…{}", head, tail)
}

fn load_store_unlocked() -> AccountStore {
    let Ok(path) = accounts_path() else {
        return AccountStore::default();
    };
    let mut store = read_json_file::<AccountStore>(&path).unwrap_or_default();
    if store.version == 0 {
        store.version = 1;
    }
    if store.routing.provider_fallback_order.is_empty() {
        store.routing.provider_fallback_order = default_provider_order();
    }
    store
}

fn save_store_unlocked(store: &AccountStore) -> Result<(), String> {
    let path = accounts_path()?;
    write_secure_json(&path, store)
}

fn load_secrets_unlocked() -> AccountSecretsStore {
    let Ok(path) = secrets_path() else {
        return AccountSecretsStore::default();
    };
    read_json_file::<AccountSecretsStore>(&path).unwrap_or_default()
}

fn save_secrets_unlocked(secrets: &AccountSecretsStore) -> Result<(), String> {
    let path = secrets_path()?;
    write_secure_json(&path, secrets)
}

fn next_priority_for_provider(store: &AccountStore, provider: &str) -> i32 {
    store
        .accounts
        .iter()
        .filter(|a| a.provider == provider)
        .map(|a| a.priority)
        .max()
        .unwrap_or(0)
        + 10
}

fn ensure_active_pointers(store: &mut AccountStore) {
    let providers = ["openai", "anthropic", "gemini", "openai_compatible"];
    for prov in providers {
        let current_valid = store
            .active_by_provider
            .get(prov)
            .and_then(|id| store.accounts.iter().find(|a| &a.id == id && a.provider == prov && a.enabled))
            .is_some();
        if !current_valid {
            if let Some(best) = store
                .accounts
                .iter()
                .filter(|a| a.provider == prov && a.enabled)
                .min_by_key(|a| (a.priority, a.created_at))
            {
                store
                    .active_by_provider
                    .insert(prov.to_string(), best.id.clone());
            } else {
                store.active_by_provider.remove(prov);
            }
        }
    }
    let global_valid = store
        .global_active_account_id
        .as_ref()
        .and_then(|id| store.accounts.iter().find(|a| &a.id == id && a.enabled))
        .is_some();
    if !global_valid {
        store.global_active_account_id = store
            .accounts
            .iter()
            .filter(|a| a.enabled && a.connection_status == "connected")
            .min_by_key(|a| (a.priority, a.created_at))
            .or_else(|| store.accounts.iter().filter(|a| a.enabled).min_by_key(|a| (a.priority, a.created_at)))
            .map(|a| a.id.clone());
    }
}

/// Non-destructively imports existing legacy `config.json` API keys and native CLI sessions
/// into `accounts.json` so existing users never lose credentials or connected accounts.
pub fn bootstrap_legacy_accounts_sync() -> AccountStore {
    let _guard = store_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut store = load_store_unlocked();
    let mut secrets = load_secrets_unlocked();
    let cfg = load_config();
    let now = now_unix_secs();
    let ym = current_ym();
    let mut changed = false;
    let mut secrets_changed = false;

    // 1. Legacy API keys from config.json
    let legacy_keys: [(&str, &str, &str, Option<&String>); 3] = [
        ("openai", "legacy_api_openai", "OpenAI API (Legacy)", cfg.openai_key.as_ref()),
        ("anthropic", "legacy_api_anthropic", "Anthropic API (Legacy)", cfg.anthropic_key.as_ref()),
        ("gemini", "legacy_api_gemini", "Gemini API (Legacy)", cfg.gemini_key.as_ref()),
    ];
    for (prov, legacy_id, label, key_opt) in legacy_keys {
        if let Some(key) = key_opt.map(|s| s.trim()).filter(|s| !s.is_empty()) {
            if !store.accounts.iter().any(|a| a.id == legacy_id) {
                let prio = next_priority_for_provider(&store, prov);
                store.accounts.push(ProviderAccount {
                    id: legacy_id.to_string(),
                    provider: prov.to_string(),
                    auth_mode: "api_key".to_string(),
                    display_name: label.to_string(),
                    email: None,
                    avatar_url: None,
                    priority: prio,
                    enabled: true,
                    is_legacy_default: true,
                    isolated_home: None,
                    base_url: None,
                    available_models: Vec::new(),
                    subscription_tier: Some("API".to_string()),
                    usage_limits: None,
                    limit_reset_at: None,
                    connection_status: "connected".to_string(),
                    availability: "available".to_string(),
                    cooldown_until: None,
                    last_error: None,
                    last_checked_at: Some(now),
                    monthly_budget_usd: None,
                    spent_usd_estimate: 0.0,
                    budget_month: ym.clone(),
                    created_at: now,
                });
                changed = true;
            }
            if secrets.api_keys.get(legacy_id).map(String::as_str) != Some(key) {
                secrets.api_keys.insert(legacy_id.to_string(), key.to_string());
                secrets_changed = true;
            }
        }
    }

    // 2. Legacy native CLI sessions (always non-destructive; uses default CLI dirs)
    let cli_defaults: [(&str, &str, &str); 3] = [
        ("openai", "legacy_cli_openai", "ChatGPT / Codex"),
        ("anthropic", "legacy_cli_anthropic", "Claude Code"),
        ("gemini", "legacy_cli_gemini", "Gemini / Antigravity"),
    ];
    for (prov, cli_id, default_label) in cli_defaults {
        let bin_present = match prov {
            "openai" => oauth::find_cli_binary("codex").is_some(),
            "anthropic" => oauth::find_cli_binary("claude").is_some(),
            "gemini" => oauth::find_cli_binary("agy").is_some() || oauth::find_cli_binary("gemini").is_some(),
            _ => false,
        };
        let _ = bin_present;
        let authorized = oauth::is_provider_authorized_cached(prov);
        if let Some(existing) = store.accounts.iter_mut().find(|a| a.id == cli_id) {
            if authorized {
                if existing.connection_status != "connected" || existing.last_error.is_some() {
                    existing.connection_status = "connected".to_string();
                    existing.availability = "available".to_string();
                    existing.last_error = None;
                    changed = true;
                }
            }
        }
        if !authorized {
            let before = store.accounts.len();
            store.accounts.retain(|a| a.id != cli_id);
            if store.accounts.len() != before {
                changed = true;
            }
        }
        if authorized && !store.accounts.iter().any(|a| a.id == cli_id) {
            let email = if prov == "gemini" {
                cfg.google_account.as_ref().map(|g| g.email.clone())
            } else {
                None
            };
            let avatar = if prov == "gemini" {
                cfg.google_account.as_ref().and_then(|g| g.picture.clone())
            } else {
                None
            };
            let display = if prov == "gemini" {
                cfg.google_account
                    .as_ref()
                    .map(|g| g.name.clone())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| default_label.to_string())
            } else {
                default_label.to_string()
            };
            // CLI subscriptions get priority 10 by default (ahead of API keys if both exist).
            store.accounts.push(ProviderAccount {
                id: cli_id.to_string(),
                provider: prov.to_string(),
                auth_mode: "cli_oauth".to_string(),
                display_name: display,
                email,
                avatar_url: avatar,
                priority: 10,
                enabled: true,
                is_legacy_default: true,
                isolated_home: None,
                base_url: None,
                available_models: Vec::new(),
                subscription_tier: None,
                usage_limits: None,
                limit_reset_at: None,
                connection_status: if authorized { "connected" } else { "needs_auth" }.to_string(),
                availability: if authorized { "available" } else { "unavailable" }.to_string(),
                cooldown_until: None,
                last_error: None,
                last_checked_at: None,
                monthly_budget_usd: None,
                spent_usd_estimate: 0.0,
                budget_month: ym.clone(),
                created_at: now,
            });
            changed = true;
        }
    }

    ensure_active_pointers(&mut store);
    if secrets_changed {
        let _ = save_secrets_unlocked(&secrets);
    }
    if changed {
        let _ = save_store_unlocked(&store);
    }
    store
}

pub fn load_store() -> AccountStore {
    bootstrap_legacy_accounts_sync()
}

pub fn get_routing_config() -> RoutingConfig {
    load_store().routing
}

pub fn set_routing_config(next: RoutingConfig) -> Result<RoutingConfig, String> {
    let _guard = store_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut store = load_store_unlocked();
    let mut cleaned = next;
    cleaned.max_switches_per_turn = cleaned.max_switches_per_turn.clamp(1, 15);
    cleaned.max_switches_per_task = cleaned.max_switches_per_task.clamp(1, 40);
    cleaned.default_cooldown_secs = cleaned.default_cooldown_secs.clamp(15, 3600);
    let mut valid_order = Vec::new();
    for p in &cleaned.provider_fallback_order {
        if let Ok(norm) = normalize_provider(p) {
            if !valid_order.contains(&norm) {
                valid_order.push(norm);
            }
        }
    }
    for def in default_provider_order() {
        if !valid_order.contains(&def) {
            valid_order.push(def);
        }
    }
    cleaned.provider_fallback_order = valid_order;
    store.routing = cleaned.clone();
    save_store_unlocked(&store)?;
    Ok(cleaned)
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct AddAccountRequest {
    pub provider: String,
    /// "api_key" | "cli_oauth"
    #[serde(default)]
    pub auth_mode: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub priority: Option<i32>,
    #[serde(default)]
    pub monthly_budget_usd: Option<f64>,
    #[serde(default)]
    pub set_active: Option<bool>,
}

pub fn add_account(req: AddAccountRequest) -> Result<Value, String> {
    let provider = normalize_provider(&req.provider)?;
    let auth_mode = match req.auth_mode.trim().to_ascii_lowercase().as_str() {
        "" | "api_key" | "api" => "api_key".to_string(),
        "cli_oauth" | "cli" | "oauth" | "subscription" => {
            if provider == "openai_compatible" {
                return Err("Для custom/OpenAI-compatible провайдера поддерживается только API-ключ".to_string());
            }
            "cli_oauth".to_string()
        }
        other => return Err(format!("Неподдерживаемый тип авторизации: {}", other)),
    };

    if auth_mode == "api_key" {
        let key = req.api_key.as_deref().map(str::trim).unwrap_or("");
        if key.len() < 8 {
            return Err("Введите корректный API-ключ (минимум 8 символов)".to_string());
        }
    }

    if let Some(url) = req.base_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if !(url.starts_with("https://") || url.starts_with("http://localhost") || url.starts_with("http://127.0.0.1")) {
            return Err("Base URL должен использовать https:// (или localhost для локального сервера)".to_string());
        }
    }

    let _guard = store_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut store = load_store_unlocked();
    let mut secrets = load_secrets_unlocked();

    let id = generate_account_id(&provider)?;
    let existing_count = store.accounts.iter().filter(|a| a.provider == provider).count();
    let display_name = if req.display_name.trim().is_empty() {
        let base = match provider.as_str() {
            "openai" => "ChatGPT",
            "anthropic" => "Claude",
            "gemini" => "Gemini",
            _ => "Custom API",
        };
        format!("{} #{}", base, existing_count + 1)
    } else {
        req.display_name.trim().chars().take(64).collect()
    };

    let isolated_home = if auth_mode == "cli_oauth" {
        // Never overwrite existing default CLI credentials: every added CLI account gets its own isolated session dir.
        let dir = sessions_base_dir()?.join(&provider).join(&id);
        fs::create_dir_all(&dir).map_err(|e| format!("Не удалось создать каталог сессии: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
        }
        Some(dir.to_string_lossy().to_string())
    } else {
        None
    };

    let priority = req
        .priority
        .unwrap_or_else(|| next_priority_for_provider(&store, &provider));
    let now = now_unix_secs();

    let account = ProviderAccount {
        id: id.clone(),
        provider: provider.clone(),
        auth_mode: auth_mode.clone(),
        display_name,
        email: req.email.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
        avatar_url: req.avatar_url.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
        priority,
        enabled: true,
        is_legacy_default: false,
        isolated_home,
        base_url: req.base_url.map(|s| s.trim().trim_end_matches('/').to_string()).filter(|s| !s.is_empty()),
        available_models: Vec::new(),
        subscription_tier: if auth_mode == "api_key" { Some("API".to_string()) } else { None },
        usage_limits: None,
        limit_reset_at: None,
        connection_status: if auth_mode == "api_key" { "connected" } else { "needs_auth" }.to_string(),
        availability: if auth_mode == "api_key" { "available" } else { "unavailable" }.to_string(),
        cooldown_until: None,
        last_error: None,
        last_checked_at: None,
        monthly_budget_usd: req.monthly_budget_usd.filter(|b| *b > 0.0 && b.is_finite()),
        spent_usd_estimate: 0.0,
        budget_month: current_ym(),
        created_at: now,
    };

    if auth_mode == "api_key" {
        if let Some(key) = req.api_key.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            secrets.api_keys.insert(id.clone(), key.to_string());
            save_secrets_unlocked(&secrets)?;
        }
    }

    store.accounts.push(account.clone());
    if req.set_active.unwrap_or(false) || !store.active_by_provider.contains_key(&provider) {
        store.active_by_provider.insert(provider.clone(), id.clone());
    }
    if req.set_active.unwrap_or(false) || store.global_active_account_id.is_none() {
        store.global_active_account_id = Some(id.clone());
    }
    ensure_active_pointers(&mut store);
    save_store_unlocked(&store)?;

    Ok(public_account_json(&account, &secrets, &store))
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct UpdateAccountRequest {
    pub account_id: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub priority: Option<i32>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub monthly_budget_usd: Option<f64>,
    #[serde(default)]
    pub clear_budget: Option<bool>,
}

pub fn update_account(req: UpdateAccountRequest) -> Result<Value, String> {
    let _guard = store_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut store = load_store_unlocked();
    let mut secrets = load_secrets_unlocked();
    let mut secrets_changed = false;

    let idx = store
        .accounts
        .iter()
        .position(|a| a.id == req.account_id)
        .ok_or_else(|| "Аккаунт не найден".to_string())?;

    {
        let acc = &mut store.accounts[idx];
        if let Some(name) = req.display_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            acc.display_name = name.chars().take(64).collect();
        }
        if let Some(email) = req.email {
            let trimmed = email.trim().to_string();
            acc.email = if trimmed.is_empty() { None } else { Some(trimmed) };
        }
        if let Some(avatar) = req.avatar_url {
            let trimmed = avatar.trim().to_string();
            acc.avatar_url = if trimmed.is_empty() { None } else { Some(trimmed) };
        }
        if let Some(prio) = req.priority {
            acc.priority = prio.clamp(1, 10_000);
        }
        if let Some(enabled) = req.enabled {
            acc.enabled = enabled;
            if !enabled {
                acc.connection_status = "disabled".to_string();
                acc.availability = "unavailable".to_string();
            } else if acc.connection_status == "disabled" {
                acc.connection_status = if acc.auth_mode == "api_key" { "connected" } else { "needs_auth" }.to_string();
                acc.availability = if acc.auth_mode == "api_key" { "available" } else { "unavailable" }.to_string();
            }
        }
        if let Some(base_url) = req.base_url {
            let trimmed = base_url.trim().trim_end_matches('/').to_string();
            if trimmed.is_empty() {
                acc.base_url = None;
            } else if trimmed.starts_with("https://")
                || trimmed.starts_with("http://localhost")
                || trimmed.starts_with("http://127.0.0.1")
            {
                acc.base_url = Some(trimmed);
            } else {
                return Err("Base URL должен использовать https:// или localhost".to_string());
            }
        }
        if req.clear_budget.unwrap_or(false) {
            acc.monthly_budget_usd = None;
        } else if let Some(budget) = req.monthly_budget_usd {
            if budget > 0.0 && budget.is_finite() {
                acc.monthly_budget_usd = Some(budget);
            }
        }
        if let Some(key) = req.api_key.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if acc.auth_mode != "api_key" {
                return Err("API-ключ можно обновить только для API-аккаунта".to_string());
            }
            secrets.api_keys.insert(acc.id.clone(), key.to_string());
            secrets_changed = true;
            acc.connection_status = "connected".to_string();
            acc.availability = "available".to_string();
            acc.cooldown_until = None;
            acc.last_error = None;
        }
    }

    ensure_active_pointers(&mut store);
    if secrets_changed {
        save_secrets_unlocked(&secrets)?;
    }
    save_store_unlocked(&store)?;
    Ok(public_account_json(&store.accounts[idx], &secrets, &store))
}

pub fn remove_account(account_id: &str) -> Result<Value, String> {
    let _guard = store_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut store = load_store_unlocked();
    let mut secrets = load_secrets_unlocked();

    let idx = store
        .accounts
        .iter()
        .position(|a| a.id == account_id)
        .ok_or_else(|| "Аккаунт не найден".to_string())?;
    let removed = store.accounts.remove(idx);

    if secrets.api_keys.remove(account_id).is_some() {
        let _ = save_secrets_unlocked(&secrets);
    }

    // Safely remove ONLY Prism-managed isolated session directory (never `~/.codex` / `~/.claude` / `~/.gemini`).
    if let Some(iso) = removed.isolated_home.as_deref() {
        if let Ok(sessions_root) = sessions_base_dir() {
            let p = Path::new(iso);
            if p.starts_with(&sessions_root) && p != sessions_root {
                let _ = fs::remove_dir_all(p);
            }
        }
    }

    store.active_by_provider.retain(|_, v| v != account_id);
    if store.global_active_account_id.as_deref() == Some(account_id) {
        store.global_active_account_id = None;
    }
    ensure_active_pointers(&mut store);
    save_store_unlocked(&store)?;
    Ok(json!({ "ok": true, "removed_id": account_id }))
}

pub fn set_active_account(account_id: &str, set_global: bool) -> Result<Value, String> {
    let _guard = store_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut store = load_store_unlocked();
    let secrets = load_secrets_unlocked();

    let acc = store
        .accounts
        .iter()
        .find(|a| a.id == account_id)
        .cloned()
        .ok_or_else(|| "Аккаунт не найден".to_string())?;
    if !acc.enabled {
        return Err("Нельзя активировать отключённый аккаунт".to_string());
    }

    store
        .active_by_provider
        .insert(acc.provider.clone(), acc.id.clone());
    if set_global {
        store.global_active_account_id = Some(acc.id.clone());
    }
    save_store_unlocked(&store)?;
    Ok(json!({
        "ok": true,
        "account": public_account_json(&acc, &secrets, &store),
        "active_by_provider": store.active_by_provider,
        "global_active_account_id": store.global_active_account_id
    }))
}

pub fn reorder_accounts(provider: &str, ordered_ids: &[String]) -> Result<Value, String> {
    let prov = normalize_provider(provider)?;
    let _guard = store_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut store = load_store_unlocked();

    let mut prio = 10i32;
    for id in ordered_ids {
        if let Some(acc) = store.accounts.iter_mut().find(|a| &a.id == id && a.provider == prov) {
            acc.priority = prio;
            prio += 10;
        }
    }
    for acc in store.accounts.iter_mut().filter(|a| a.provider == prov && !ordered_ids.contains(&a.id)) {
        acc.priority = prio;
        prio += 10;
    }
    save_store_unlocked(&store)?;
    Ok(json!({ "ok": true, "provider": prov }))
}

/// Resolves internal credentials for execution without exposing secrets to the UI.
pub fn resolve_account_auth(account_id: Option<&str>, provider: &str) -> Option<ResolvedAccountAuth> {
    let prov = normalize_provider(provider).ok()?;
    let store = load_store();
    let secrets = load_secrets_unlocked();

    let acc = if let Some(id) = account_id.map(str::trim).filter(|s| !s.is_empty()) {
        store.accounts.iter().find(|a| a.id == id && a.enabled)?
    } else if let Some(active_id) = store.active_by_provider.get(&prov) {
        store.accounts.iter().find(|a| &a.id == active_id && a.enabled)?
    } else {
        store
            .accounts
            .iter()
            .filter(|a| a.provider == prov && a.enabled)
            .min_by_key(|a| (a.priority, a.created_at))?
    };

    let api_key = if acc.auth_mode == "api_key" {
        secrets.api_keys.get(&acc.id).cloned().or_else(|| {
            if acc.is_legacy_default {
                let cfg = load_config();
                match acc.provider.as_str() {
                    "openai" => cfg.openai_key,
                    "anthropic" => cfg.anthropic_key,
                    "gemini" => cfg.gemini_key,
                    _ => None,
                }
            } else {
                None
            }
        })
    } else {
        None
    };

    Some(ResolvedAccountAuth {
        account_id: acc.id.clone(),
        display_name: acc.display_name.clone(),
        provider: acc.provider.clone(),
        auth_mode: acc.auth_mode.clone(),
        api_key,
        base_url: acc.base_url.clone(),
        isolated_home: acc.isolated_home.clone(),
    })
}

/// Updates account health, cooldown, error, or real usage metadata cleanly.
pub fn record_account_outcome(
    account_id: &str,
    ok: bool,
    error_code: Option<&str>,
    error_msg: Option<&str>,
    cooldown_until: Option<u64>,
    estimated_cost_usd: f64,
) {
    let _guard = store_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut store = load_store_unlocked();
    let now = now_unix_secs();
    let ym = current_ym();
    if let Some(acc) = store.accounts.iter_mut().find(|a| a.id == account_id) {
        acc.last_checked_at = Some(now);
        if acc.budget_month != ym {
            acc.budget_month = ym;
            acc.spent_usd_estimate = 0.0;
        }
        if ok {
            acc.connection_status = "connected".to_string();
            acc.availability = "available".to_string();
            acc.cooldown_until = None;
            acc.last_error = None;
            if acc.auth_mode == "api_key" && estimated_cost_usd > 0.0 && estimated_cost_usd.is_finite() {
                acc.spent_usd_estimate += estimated_cost_usd;
                if let Some(cap) = acc.monthly_budget_usd {
                    if acc.spent_usd_estimate >= cap {
                        acc.connection_status = "budget_exceeded".to_string();
                        acc.availability = "unavailable".to_string();
                    }
                }
            }
        } else {
            let code = error_code.unwrap_or("UNKNOWN_ERROR");
            acc.last_error = error_msg.map(|s| oauth::redact_secrets(s));
            match code {
                "AUTH_ERROR" => {
                    acc.connection_status = "needs_auth".to_string();
                    acc.availability = "unavailable".to_string();
                    acc.cooldown_until = None;
                }
                "RATE_LIMIT" => {
                    acc.connection_status = "rate_limited".to_string();
                    acc.availability = "cooldown".to_string();
                    acc.cooldown_until = cooldown_until.or(Some(now + store.routing.default_cooldown_secs));
                    acc.limit_reset_at = acc.cooldown_until;
                }
                "ACCOUNT_QUOTA_EXHAUSTED" | "MODEL_QUOTA_EXHAUSTED" => {
                    acc.connection_status = "quota_exhausted".to_string();
                    acc.availability = "cooldown".to_string();
                    acc.cooldown_until = cooldown_until.or(Some(now + 300));
                    acc.limit_reset_at = acc.cooldown_until;
                }
                "TIMEOUT" => {
                    acc.connection_status = "connected".to_string();
                    acc.availability = "cooldown".to_string();
                    acc.cooldown_until = cooldown_until.or(Some(now + 10));
                }
                "PROVIDER_UNAVAILABLE" | "NETWORK_ERROR" => {
                    acc.connection_status = "connected".to_string();
                    acc.availability = "cooldown".to_string();
                    acc.cooldown_until = cooldown_until.or(Some(now + 15));
                }
                _ => {
                    acc.connection_status = "error".to_string();
                }
            }
        }
        let _ = save_store_unlocked(&store);
    }
}

/// Synchronizes real live quota/auth/model metadata onto matching accounts without ever fabricating data.
pub fn sync_live_metadata_from_probes(
    cli_statuses: Option<&Value>,
    quotas_val: Option<&Value>,
    models_val: Option<&Value>,
) {
    let _guard = store_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut store = load_store_unlocked();
    let now = now_unix_secs();
    let mut changed = false;

    for acc in &mut store.accounts {
        if !acc.enabled {
            continue;
        }
        // Clear expired cooldowns automatically
        if let Some(until) = acc.cooldown_until {
            if until <= now {
                acc.cooldown_until = None;
                if matches!(acc.connection_status.as_str(), "rate_limited" | "quota_exhausted" | "error") {
                    acc.connection_status = "connected".to_string();
                    acc.availability = "available".to_string();
                    changed = true;
                }
            }
        }
        // Check spending budget reset on month rollover
        let ym = current_ym();
        if acc.budget_month != ym {
            acc.budget_month = ym;
            acc.spent_usd_estimate = 0.0;
            if acc.connection_status == "budget_exceeded" {
                acc.connection_status = "connected".to_string();
                acc.availability = "available".to_string();
            }
            changed = true;
        }
        // Sync native CLI default account metadata from real probes
        if acc.auth_mode == "cli_oauth" && acc.isolated_home.is_none() {
            if let Some(prov_st) = cli_statuses
                .and_then(|v| v.get("providers"))
                .and_then(|p| p.get(&acc.provider))
            {
                let auth = prov_st
                    .get("authenticated")
                    .or_else(|| prov_st.get("authorized"))
                    .and_then(|b| b.as_bool())
                    .unwrap_or(false);
                if auth {
                    if acc.cooldown_until.is_none() {
                        acc.connection_status = "connected".to_string();
                        acc.availability = "available".to_string();
                    }
                    acc.last_error = None;
                } else {
                    acc.connection_status = "needs_auth".to_string();
                    acc.availability = "unavailable".to_string();
                }
                if let Some(email) = prov_st.get("email").and_then(|s| s.as_str()).filter(|s| !s.trim().is_empty()) {
                    acc.email = Some(email.to_string());
                }
                if let Some(sub) = prov_st
                    .get("subscription")
                    .or_else(|| prov_st.get("plan"))
                    .and_then(|s| s.as_str())
                    .filter(|s| !s.trim().is_empty())
                {
                    acc.subscription_tier = Some(sub.to_string());
                }
                acc.last_checked_at = Some(now);
                changed = true;
            }
            if let Some(qv) = quotas_val {
                let pool_key = match acc.provider.as_str() {
                    "anthropic" => "claude",
                    other => other,
                };
                if let Some(pool) = qv.get("pools").and_then(|p| p.get(pool_key)) {
                    let live = pool.get("live").and_then(|b| b.as_bool()).unwrap_or(false);
                    if live {
                        let fh = pool.get("five_hour").and_then(|w| w.get("remaining_pct")).and_then(|n| n.as_f64());
                        let wk = pool.get("weekly").and_then(|w| w.get("remaining_pct")).and_then(|n| n.as_f64());
                        let reset_at = pool
                            .get("five_hour")
                            .and_then(|w| w.get("reset_at"))
                            .and_then(|n| n.as_u64())
                            .or_else(|| pool.get("weekly").and_then(|w| w.get("reset_at")).and_then(|n| n.as_u64()));
                        let reset_text = pool
                            .get("five_hour")
                            .and_then(|w| w.get("reset_text"))
                            .and_then(|s| s.as_str())
                            .or_else(|| pool.get("weekly").and_then(|w| w.get("reset_text")).and_then(|s| s.as_str()))
                            .map(str::to_string);
                        if let Some(plan) = pool.get("plan").and_then(|s| s.as_str()).filter(|s| !s.trim().is_empty()) {
                            acc.subscription_tier = Some(plan.to_string());
                        }
                        acc.usage_limits = Some(AccountUsageSnapshot {
                            five_hour_remaining_pct: fh,
                            weekly_remaining_pct: wk,
                            reset_at,
                            reset_text,
                            source: pool.get("source").and_then(|s| s.as_str()).map(str::to_string),
                            updated_at: now,
                        });
                        if reset_at.is_some() {
                            acc.limit_reset_at = reset_at;
                        }
                        changed = true;
                    }
                }
            }
        }
        // Sync available models for provider
        if let Some(mv) = models_val.and_then(|m| m.get("models")).and_then(|a| a.as_array()) {
            let matching: Vec<String> = mv
                .iter()
                .filter(|item| {
                    let p = item.get("provider").and_then(|s| s.as_str()).unwrap_or("");
                    let eng = item.get("engine").and_then(|s| s.as_str()).unwrap_or("");
                    p == acc.provider
                        && ((acc.auth_mode == "api_key" && (eng == "api" || !acc.is_legacy_default))
                            || (acc.auth_mode == "cli_oauth" && eng != "api"))
                })
                .filter_map(|item| item.get("id").and_then(|s| s.as_str()).map(str::to_string))
                .collect();
            if !matching.is_empty() {
                acc.available_models = matching;
                changed = true;
            }
        }
    }

    ensure_active_pointers(&mut store);
    if changed {
        let _ = save_store_unlocked(&store);
    }
}

/// Validates a specific account's real connection and discovers its genuinely available models.
pub async fn check_account_health(http: &reqwest::Client, account_id: &str) -> Result<Value, String> {
    let auth = resolve_account_auth(Some(account_id), "openai")
        .or_else(|| {
            let store = load_store();
            let acc = store.accounts.iter().find(|a| a.id == account_id)?;
            resolve_account_auth(Some(account_id), &acc.provider)
        })
        .ok_or_else(|| "Аккаунт не найден или отключён".to_string())?;

    let now = now_unix_secs();
    if auth.auth_mode == "api_key" {
        let key = auth
            .api_key
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "API-ключ для аккаунта не задан".to_string())?;
        let (ok, models, err_msg) = validate_api_key_live(http, &auth.provider, key, auth.base_url.as_deref()).await;
        let _guard = store_lock().lock().unwrap_or_else(|e| e.into_inner());
        let mut store = load_store_unlocked();
        let secrets = load_secrets_unlocked();
        if let Some(idx) = store.accounts.iter().position(|a| a.id == account_id) {
            {
                let acc = &mut store.accounts[idx];
                acc.last_checked_at = Some(now);
                if ok {
                    acc.connection_status = "connected".to_string();
                    acc.availability = "available".to_string();
                    acc.cooldown_until = None;
                    acc.last_error = None;
                    if !models.is_empty() {
                        acc.available_models = models;
                    }
                } else {
                    acc.connection_status = "error".to_string();
                    acc.availability = "unavailable".to_string();
                    acc.last_error = err_msg.map(|e| oauth::redact_secrets(&e));
                }
            }
            let out = public_account_json(&store.accounts[idx], &secrets, &store);
            let _ = save_store_unlocked(&store);
            return Ok(json!({ "ok": ok, "account": out }));
        }
        return Err("Аккаунт не найден".to_string());
    }

    // CLI OAuth account health check (supports both default and isolated session directories)
    let (ok, email, sub, err_msg) = check_cli_account_isolated(&auth.provider, auth.isolated_home.as_deref()).await;
    let _guard = store_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut store = load_store_unlocked();
    let secrets = load_secrets_unlocked();
    if let Some(idx) = store.accounts.iter().position(|a| a.id == account_id) {
        {
            let acc = &mut store.accounts[idx];
            acc.last_checked_at = Some(now);
            if ok {
                acc.connection_status = "connected".to_string();
                acc.availability = "available".to_string();
                acc.cooldown_until = None;
                acc.last_error = None;
                if email.is_some() {
                    acc.email = email;
                }
                if sub.is_some() {
                    acc.subscription_tier = sub;
                }
            } else {
                acc.connection_status = "needs_auth".to_string();
                acc.availability = "unavailable".to_string();
                acc.last_error = err_msg.map(|e| oauth::redact_secrets(&e));
            }
        }
        let out = public_account_json(&store.accounts[idx], &secrets, &store);
        let _ = save_store_unlocked(&store);
        return Ok(json!({ "ok": ok, "account": out }));
    }
    Err("Аккаунт не найден".to_string())
}

async fn validate_api_key_live(
    http: &reqwest::Client,
    provider: &str,
    api_key: &str,
    base_url: Option<&str>,
) -> (bool, Vec<String>, Option<String>) {
    let timeout = std::time::Duration::from_secs(12);
    match provider {
        "openai" | "openai_compatible" => {
            let base = base_url.unwrap_or("https://api.openai.com/v1").trim_end_matches('/');
            let url = format!("{}/models", base);
            match http.get(&url).bearer_auth(api_key).timeout(timeout).send().await {
                Ok(resp) if resp.status().is_success() => {
                    let body = resp.json::<Value>().await.unwrap_or(Value::Null);
                    let mut models: Vec<String> = body
                        .get("data")
                        .and_then(|d| d.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|m| m.get("id").and_then(|s| s.as_str()).map(str::to_string))
                                .take(40)
                                .collect()
                        })
                        .unwrap_or_default();
                    models.sort();
                    (true, models, None)
                }
                Ok(resp) => (false, Vec::new(), Some(format!("HTTP {}", resp.status().as_u16()))),
                Err(e) => (false, Vec::new(), Some(e.to_string())),
            }
        }
        "anthropic" => {
            let base = base_url.unwrap_or("https://api.anthropic.com/v1").trim_end_matches('/');
            let url = format!("{}/models", base);
            match http
                .get(&url)
                .header("x-api-key", api_key)
                .header("anthropic-version", "2023-06-01")
                .timeout(timeout)
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => {
                    let body = resp.json::<Value>().await.unwrap_or(Value::Null);
                    let models: Vec<String> = body
                        .get("data")
                        .and_then(|d| d.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|m| m.get("id").and_then(|s| s.as_str()).map(str::to_string))
                                .take(40)
                                .collect()
                        })
                        .unwrap_or_default();
                    (true, models, None)
                }
                Ok(resp) => (false, Vec::new(), Some(format!("HTTP {}", resp.status().as_u16()))),
                Err(e) => (false, Vec::new(), Some(e.to_string())),
            }
        }
        "gemini" => {
            let base = base_url
                .unwrap_or("https://generativelanguage.googleapis.com/v1beta")
                .trim_end_matches('/');
            let url = format!("{}/models", base);
            match http
                .get(&url)
                .header("x-goog-api-key", api_key)
                .timeout(timeout)
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => {
                    let body = resp.json::<Value>().await.unwrap_or(Value::Null);
                    let models: Vec<String> = body
                        .get("models")
                        .and_then(|d| d.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|m| m.get("name").and_then(|s| s.as_str()))
                                .map(|s| s.trim_start_matches("models/").to_string())
                                .filter(|s| s.starts_with("gemini-"))
                                .take(40)
                                .collect()
                        })
                        .unwrap_or_default();
                    (true, models, None)
                }
                Ok(resp) => (false, Vec::new(), Some(format!("HTTP {}", resp.status().as_u16()))),
                Err(e) => (false, Vec::new(), Some(e.to_string())),
            }
        }
        _ => (false, Vec::new(), Some("Неподдерживаемый провайдер".to_string())),
    }
}

async fn check_cli_account_isolated(
    provider: &str,
    isolated_home: Option<&str>,
) -> (bool, Option<String>, Option<String>, Option<String>) {
    if isolated_home.is_none() {
        let st = oauth::check_cli_auth_status(provider).await;
        let ok = st
            .get("authenticated")
            .or_else(|| st.get("authorized"))
            .and_then(|b| b.as_bool())
            .unwrap_or(false);
        let email = st.get("email").and_then(|s| s.as_str()).map(str::to_string);
        let sub = st
            .get("subscription")
            .or_else(|| st.get("plan"))
            .and_then(|s| s.as_str())
            .map(str::to_string);
        let err = if ok {
            None
        } else {
            st.get("error")
                .or_else(|| st.get("detail"))
                .and_then(|s| s.as_str())
                .map(str::to_string)
        };
        return (ok, email, sub, err);
    }

    let (bin, args): (&str, &[&str]) = match provider {
        "openai" => ("codex", &["login", "status"]),
        "anthropic" => ("claude", &["auth", "status"]),
        "gemini" => ("agy", &["login", "--status"]),
        _ => return (false, None, None, Some("Неподдерживаемый CLI провайдер".to_string())),
    };

    let Some(bin_path) = oauth::find_cli_binary(bin) else {
        return (false, None, None, Some(format!("CLI `{}` не установлен", bin)));
    };
    let mut cmd = tokio::process::Command::new(&bin_path);
    cmd.args(args);
    cmd.env("PATH", oauth::extended_path_env(bin_path.parent()));
    oauth::strip_provider_api_key_envs(&mut cmd, provider);
    oauth::apply_isolated_cli_env(&mut cmd, provider, isolated_home);

    match tokio::time::timeout(std::time::Duration::from_secs(12), cmd.output()).await {
        Ok(Ok(out)) => {
            let stdout = String::from_utf8_lossy(&out.stdout).to_string();
            let stderr = String::from_utf8_lossy(&out.stderr).to_string();
            let combined = format!("{} {}", stdout, stderr).to_ascii_lowercase();
            let logged_in = out.status.success()
                && !combined.contains("not logged in")
                && !combined.contains("unauthenticated")
                && !combined.contains("\"loggedin\":false")
                && !combined.contains("\"logged_in\":false");
            let mut email = None;
            let mut sub = None;
            if let Ok(parsed) = serde_json::from_str::<Value>(&stdout) {
                email = parsed.get("email").and_then(|s| s.as_str()).map(str::to_string);
                sub = parsed
                    .get("subscriptionType")
                    .or_else(|| parsed.get("plan"))
                    .and_then(|s| s.as_str())
                    .map(str::to_string);
            }
            if logged_in {
                (true, email, sub, None)
            } else {
                (false, email, sub, Some("Требуется авторизация в изолированной сессии".to_string()))
            }
        }
        Ok(Err(e)) => (false, None, None, Some(e.to_string())),
        Err(_) => (false, None, None, Some("Таймаут проверки CLI-сессии".to_string())),
    }
}

/// Starts CLI browser login for a specific isolated account without disturbing other accounts.
pub async fn start_isolated_cli_login(account_id: &str) -> Result<Value, String> {
    let store = load_store();
    let acc = store
        .accounts
        .iter()
        .find(|a| a.id == account_id)
        .cloned()
        .ok_or_else(|| "Аккаунт не найден".to_string())?;
    if acc.auth_mode != "cli_oauth" {
        return Err("Вход через браузер доступен только для CLI/OAuth-аккаунтов".to_string());
    }
    if acc.isolated_home.is_none() {
        return oauth::start_cli_browser_login(&acc.provider, true, false).await;
    }

    let (bin, args): (&str, &[&str]) = match acc.provider.as_str() {
        "openai" => ("codex", &["login"]),
        "anthropic" => ("claude", &["auth", "login"]),
        "gemini" => ("agy", &["login"]),
        _ => return Err("Неподдерживаемый провайдер".to_string()),
    };
    let bin_path = oauth::find_cli_binary(bin)
        .ok_or_else(|| format!("Официальный CLI `{}` не найден. Установите его сначала.", bin))?;

    let mut cmd = tokio::process::Command::new(&bin_path);
    cmd.args(args);
    cmd.env("PATH", oauth::extended_path_env(bin_path.parent()));
    oauth::strip_provider_api_key_envs(&mut cmd, &acc.provider);
    oauth::apply_isolated_cli_env(&mut cmd, &acc.provider, acc.isolated_home.as_deref());
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    let output = tokio::time::timeout(std::time::Duration::from_secs(180), cmd.output())
        .await
        .map_err(|_| "Таймаут ожидания входа в аккаунт (180 сек)".to_string())?
        .map_err(|e| format!("Не удалось запустить `{}`: {}", bin, e))?;

    if output.status.success() {
        record_account_outcome(account_id, true, None, None, None, 0.0);
        Ok(json!({ "ok": true, "account_id": account_id, "provider": acc.provider, "isolated": true }))
    } else {
        let err = oauth::redact_secrets(&String::from_utf8_lossy(&output.stderr));
        record_account_outcome(account_id, false, Some("AUTH_ERROR"), Some(&err), None, 0.0);
        Err(format!("Вход не завершён: {}", err.trim()))
    }
}

fn public_account_json(acc: &ProviderAccount, secrets: &AccountSecretsStore, store: &AccountStore) -> Value {
    let now = now_unix_secs();
    let has_secret = secrets.api_keys.contains_key(&acc.id);
    let masked_key = secrets
        .api_keys
        .get(&acc.id)
        .map(|k| mask_secret_preview(k));
    let cooldown_remaining_secs = acc
        .cooldown_until
        .and_then(|u| if u > now { Some(u - now) } else { None });
    let effective_availability = if !acc.enabled {
        "unavailable"
    } else if cooldown_remaining_secs.is_some() {
        "cooldown"
    } else if acc.connection_status == "needs_auth" || acc.connection_status == "budget_exceeded" {
        "unavailable"
    } else {
        acc.availability.as_str()
    };
    let is_provider_active = store.active_by_provider.get(&acc.provider).map(String::as_str) == Some(&acc.id);
    let is_global_active = store.global_active_account_id.as_deref() == Some(&acc.id);

    json!({
        "id": acc.id,
        "provider": acc.provider,
        "auth_mode": acc.auth_mode,
        "display_name": acc.display_name,
        "email": acc.email,
        "avatar_url": acc.avatar_url,
        "priority": acc.priority,
        "enabled": acc.enabled,
        "is_legacy_default": acc.is_legacy_default,
        "isolated": acc.isolated_home.is_some(),
        "base_url": acc.base_url,
        "has_secret": has_secret,
        "masked_key": masked_key,
        "available_models": acc.available_models,
        "subscription_tier": acc.subscription_tier,
        "usage_limits": acc.usage_limits,
        "limit_reset_at": acc.limit_reset_at,
        "connection_status": acc.connection_status,
        "availability": effective_availability,
        "cooldown_until": acc.cooldown_until,
        "cooldown_remaining_secs": cooldown_remaining_secs,
        "last_error": acc.last_error,
        "last_checked_at": acc.last_checked_at,
        "monthly_budget_usd": acc.monthly_budget_usd,
        "spent_usd_estimate": acc.spent_usd_estimate,
        "budget_month": acc.budget_month,
        "is_provider_active": is_provider_active,
        "is_global_active": is_global_active,
        "created_at": acc.created_at
    })
}

pub fn list_accounts_public() -> Value {
    let store = load_store();
    let secrets = load_secrets_unlocked();
    let mut sorted = store.accounts.clone();
    sorted.sort_by_key(|a| (a.provider.clone(), a.priority, a.created_at));
    let items: Vec<Value> = sorted
        .iter()
        .map(|a| public_account_json(a, &secrets, &store))
        .collect();
    json!({
        "accounts": items,
        "active_by_provider": store.active_by_provider,
        "global_active_account_id": store.global_active_account_id,
        "routing": store.routing
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_temp_data_dir<F: FnOnce(&Path)>(f: F) {
        let suffix = oauth::random_urlsafe(6).unwrap_or_else(|_| "test".to_string());
        let dir = std::env::temp_dir().join(format!("prism_acc_test_{}", suffix));
        let _ = fs::create_dir_all(&dir);
        crate::config::set_test_data_dir(Some(dir.clone()));
        f(&dir);
        crate::config::set_test_data_dir(None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn multiple_accounts_are_isolated_and_never_overwrite_credentials() {
        with_temp_data_dir(|_dir| {
            let a1 = add_account(AddAccountRequest {
                provider: "openai".into(),
                auth_mode: "api_key".into(),
                display_name: "Work OpenAI".into(),
                api_key: Some("sk-proj-first-account-secret-111111".into()),
                priority: Some(10),
                set_active: Some(true),
                ..Default::default()
            })
            .expect("add a1");

            let a2 = add_account(AddAccountRequest {
                provider: "openai".into(),
                auth_mode: "api_key".into(),
                display_name: "Backup OpenAI".into(),
                api_key: Some("sk-proj-second-account-secret-222222".into()),
                priority: Some(20),
                set_active: Some(false),
                ..Default::default()
            })
            .expect("add a2");

            let id1 = a1["id"].as_str().unwrap();
            let id2 = a2["id"].as_str().unwrap();
            assert_ne!(id1, id2);

            // Public JSON must never leak raw secret
            assert!(!a1.to_string().contains("first-account-secret"));
            assert!(!a2.to_string().contains("second-account-secret"));
            assert_eq!(a1["has_secret"], true);
            assert_eq!(a2["has_secret"], true);

            // Internal credential resolution must keep both keys completely separate
            let auth1 = resolve_account_auth(Some(id1), "openai").expect("resolve 1");
            let auth2 = resolve_account_auth(Some(id2), "openai").expect("resolve 2");
            assert_eq!(auth1.api_key.as_deref(), Some("sk-proj-first-account-secret-111111"));
            assert_eq!(auth2.api_key.as_deref(), Some("sk-proj-second-account-secret-222222"));

            // Isolated CLI accounts get separate session dirs
            let cli1 = add_account(AddAccountRequest {
                provider: "openai".into(),
                auth_mode: "cli_oauth".into(),
                display_name: "ChatGPT Team".into(),
                ..Default::default()
            })
            .expect("add cli1");
            let cli2 = add_account(AddAccountRequest {
                provider: "openai".into(),
                auth_mode: "cli_oauth".into(),
                display_name: "ChatGPT Personal".into(),
                ..Default::default()
            })
            .expect("add cli2");
            let c1_auth = resolve_account_auth(cli1["id"].as_str(), "openai").unwrap();
            let c2_auth = resolve_account_auth(cli2["id"].as_str(), "openai").unwrap();
            assert!(c1_auth.isolated_home.is_some());
            assert!(c2_auth.isolated_home.is_some());
            assert_ne!(c1_auth.isolated_home, c2_auth.isolated_home);
        });
    }

    #[test]
    fn spending_budget_marks_account_exceeded() {
        with_temp_data_dir(|_dir| {
            let acc = add_account(AddAccountRequest {
                provider: "anthropic".into(),
                auth_mode: "api_key".into(),
                display_name: "Claude Budgeted".into(),
                api_key: Some("sk-ant-api03-budgeted-test-key-12345".into()),
                monthly_budget_usd: Some(10.0),
                ..Default::default()
            })
            .expect("add acc");
            let id = acc["id"].as_str().unwrap();

            record_account_outcome(id, true, None, None, None, 6.0);
            let st1 = load_store();
            let item1 = st1.accounts.iter().find(|a| a.id == id).unwrap();
            assert_eq!(item1.connection_status, "connected");

            record_account_outcome(id, true, None, None, None, 4.5);
            let st2 = load_store();
            let item2 = st2.accounts.iter().find(|a| a.id == id).unwrap();
            assert_eq!(item2.connection_status, "budget_exceeded");
            assert_eq!(item2.availability, "unavailable");
        });
    }
}

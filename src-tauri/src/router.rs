// Prism 7.0 — Centralized Account Router & Automatic Failover Engine.
// Shared across Personal, Dot, and Work modes:
//   1) Active account -> 2) Same-provider backup accounts by priority -> 3) Cross-provider fallback (if enabled).
// Enforces Retry-After, cooldowns, spending limits, infinite-loop protection, and duplicate-request idempotency.
use crate::accounts::{self, ProviderAccount, RoutingConfig};
use crate::config::now_unix_secs;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteRequest {
    pub provider: String,
    #[serde(default)]
    pub preferred_account_id: Option<String>,
    #[serde(default)]
    pub requested_model: Option<String>,
    /// "personal" | "dot" | "work"
    #[serde(default = "default_work_mode")]
    pub mode: String,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub attempted_account_ids: Vec<String>,
    #[serde(default)]
    pub allow_failover: Option<bool>,
    #[serde(default)]
    pub allow_cross_provider: Option<bool>,
}

fn default_work_mode() -> String {
    "work".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteDecision {
    pub account_id: String,
    pub display_name: String,
    pub provider: String,
    pub auth_mode: String,
    pub selected_model: String,
    pub reasoning_effort: String,
    pub switched_account: bool,
    pub switched_provider: bool,
    pub fallback_reason: Option<String>,
    pub remaining_candidates: usize,
}

#[derive(Debug, Clone)]
struct IdempotencyEntry {
    recorded_at: u64,
    result_summary: String,
}

#[derive(Default)]
struct RouterRuntimeState {
    task_switch_counts: HashMap<String, usize>,
    idempotency_keys: HashMap<String, IdempotencyEntry>,
}

fn router_runtime() -> &'static Mutex<RouterRuntimeState> {
    static RT: OnceLock<Mutex<RouterRuntimeState>> = OnceLock::new();
    RT.get_or_init(|| Mutex::new(RouterRuntimeState::default()))
}

/// Checks if an account is currently eligible for routing (enabled, connected, not on cooldown, within budget).
pub fn is_account_eligible(acc: &ProviderAccount, now: u64) -> bool {
    if !acc.enabled {
        return false;
    }
    if matches!(
        acc.connection_status.as_str(),
        "needs_auth" | "disabled" | "budget_exceeded"
    ) {
        return false;
    }
    if let Some(until) = acc.cooldown_until {
        if until > now {
            return false;
        }
    }
    if acc.auth_mode == "api_key" {
        if let Some(cap) = acc.monthly_budget_usd {
            if acc.budget_month == accounts::current_ym() && acc.spent_usd_estimate >= cap {
                return false;
            }
        }
    }
    true
}

/// Parses an HTTP `Retry-After` header value (integer seconds OR RFC 7231 IMF-fixdate).
pub fn parse_retry_after_secs(raw: &str, now_unix: u64) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(secs) = trimmed.parse::<u64>() {
        if secs > 0 {
            return Some(secs.clamp(5, 3600));
        }
    }
    // Parse RFC 7231 HTTP-date: e.g., "Wed, 21 Oct 2026 07:28:00 GMT"
    parse_http_date_epoch(trimmed).and_then(|target| {
        if target > now_unix {
            Some((target - now_unix).clamp(5, 3600))
        } else {
            None
        }
    })
}

fn parse_http_date_epoch(s: &str) -> Option<u64> {
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() < 6 {
        return None;
    }
    let day: i64 = parts[1].parse().ok()?;
    let month: i64 = match parts[2].to_ascii_lowercase().as_str() {
        "jan" => 1,
        "feb" => 2,
        "mar" => 3,
        "apr" => 4,
        "may" => 5,
        "jun" => 6,
        "jul" => 7,
        "aug" => 8,
        "sep" => 9,
        "oct" => 10,
        "nov" => 11,
        "dec" => 12,
        _ => return None,
    };
    let year: i64 = parts[3].parse().ok()?;
    let hms: Vec<&str> = parts[4].split(':').collect();
    if hms.len() != 3 {
        return None;
    }
    let hour: i64 = hms[0].parse().ok()?;
    let min: i64 = hms[1].parse().ok()?;
    let sec: i64 = hms[2].parse().ok()?;
    if !(1..=31).contains(&day) || !(0..=23).contains(&hour) || !(0..=59).contains(&min) || !(0..=60).contains(&sec) {
        return None;
    }
    // Howard Hinnant days_from_civil
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = month as u64;
    let d = day as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + (doe as i64) - 719_468;
    let total = days * 86_400 + hour * 3600 + min * 60 + sec;
    if total > 0 {
        Some(total as u64)
    } else {
        None
    }
}

/// Honestly selects an economical, responsive model for Personal / Dot mode from genuinely available models.
/// For OpenAI/ChatGPT, prioritizes `gpt-6.2-instant` ONLY when genuinely present in available models.
/// Never invents or mislabels another model as `gpt-6.2-instant`.
pub fn select_economical_model(provider: &str, available_models: &[String], auth_mode: &str) -> String {
    let preferred_order: &[&str] = match provider {
        "openai" => &[
            "gpt-6.2-instant",
            "gpt-5-mini",
            "gpt-5-nano",
            "gpt-4.1-mini",
            "gpt-4.1-nano",
            "gpt-4o-mini",
            "o4-mini",
        ],
        "anthropic" => &[
            "claude-haiku-4-5",
            "claude-3-5-haiku",
            "claude-3-5-haiku-latest",
            "claude-sonnet-4-5",
        ],
        "gemini" => &[
            "gemini-3.5-flash-lite",
            "gemini-2.5-flash-lite",
            "gemini-3.8-flash",
            "gemini-2.5-flash",
            "gemini-2.0-flash",
        ],
        _ => &[],
    };

    // 1. Exact or normalized match against genuinely available models
    for wanted in preferred_order {
        if let Some(found) = available_models.iter().find(|m| {
            let low = m.to_ascii_lowercase();
            low == *wanted || low.starts_with(&format!("{}-", wanted))
        }) {
            return found.clone();
        }
    }

    // 2. Any genuinely available economical keyword match ("instant", "mini", "nano", "haiku", "flash-lite", "flash")
    let econ_tokens = ["instant", "flash-lite", "nano", "mini", "haiku", "flash"];
    for tok in econ_tokens {
        if let Some(found) = available_models
            .iter()
            .find(|m| m.to_ascii_lowercase().contains(tok))
        {
            return found.clone();
        }
    }

    // 3. First genuinely available model for this account
    if let Some(first) = available_models.first() {
        return first.clone();
    }

    // 4. Honest provider runtime default (never claiming GPT-6.2 Instant unless discovered)
    match (provider, auth_mode) {
        ("openai", "cli_oauth") => "codex-default".to_string(),
        ("openai", _) => "gpt-4.1-mini".to_string(),
        ("anthropic", "cli_oauth") => "claude-default".to_string(),
        ("anthropic", _) => "claude-haiku-4-5".to_string(),
        ("gemini", "cli_oauth") => "agy-default".to_string(),
        ("gemini", _) => "gemini-2.5-flash".to_string(),
        _ => "default".to_string(),
    }
}

fn select_compatible_model_for_account(
    acc: &ProviderAccount,
    requested_model: Option<&str>,
    same_provider: bool,
    mode: &str,
) -> String {
    if mode == "personal" || mode == "dot" {
        return select_economical_model(&acc.provider, &acc.available_models, &acc.auth_mode);
    }
    if same_provider {
        if let Some(req) = requested_model.map(str::trim).filter(|s| !s.is_empty()) {
            if acc.available_models.is_empty() || acc.available_models.iter().any(|m| m == req) {
                return req.to_string();
            }
        }
    }
    if let Some(first) = acc.available_models.first() {
        return first.clone();
    }
    match (acc.provider.as_str(), acc.auth_mode.as_str()) {
        ("openai", "cli_oauth") => "codex-default".to_string(),
        ("openai", _) => "gpt-4.1".to_string(),
        ("anthropic", "cli_oauth") => "claude-default".to_string(),
        ("anthropic", _) => "claude-sonnet-4-5".to_string(),
        ("gemini", "cli_oauth") => "agy-default".to_string(),
        ("gemini", _) => "gemini-2.5-flash".to_string(),
        _ => requested_model.unwrap_or("default").to_string(),
    }
}

/// Builds the ordered failover chain for a request:
///   1. Preferred/active account of requested provider
///   2. Same-provider backup accounts ordered by priority
///   3. Cross-provider fallback accounts ordered by `provider_fallback_order` & account priority
pub fn build_candidate_chain(
    accounts_list: &[ProviderAccount],
    active_by_provider: &HashMap<String, String>,
    routing: &RoutingConfig,
    req: &RouteRequest,
    now: u64,
) -> Vec<ProviderAccount> {
    let target_prov = accounts::normalize_provider(&req.provider).unwrap_or_else(|_| req.provider.clone());
    let attempted: HashSet<&str> = req.attempted_account_ids.iter().map(String::as_str).collect();
    let allow_failover = req.allow_failover.unwrap_or(routing.auto_failover);
    let allow_cross = req.allow_cross_provider.unwrap_or(routing.cross_provider_fallback);

    let mut ordered: Vec<ProviderAccount> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    // Step 1: Preferred or active account of requested provider
    let primary_id = req
        .preferred_account_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .or_else(|| active_by_provider.get(&target_prov).map(String::as_str));

    if let Some(pid) = primary_id {
        if !attempted.contains(pid) {
            if let Some(acc) = accounts_list.iter().find(|a| a.id == pid && a.provider == target_prov) {
                if is_account_eligible(acc, now) {
                    seen.insert(acc.id.clone());
                    ordered.push(acc.clone());
                }
            }
        }
    }

    if !allow_failover && !ordered.is_empty() {
        return ordered;
    }

    // Step 2: Same-provider backup accounts sorted strictly by priority, then created_at
    if allow_failover || ordered.is_empty() {
        let mut same_prov: Vec<&ProviderAccount> = accounts_list
            .iter()
            .filter(|a| {
                a.provider == target_prov
                    && !seen.contains(&a.id)
                    && !attempted.contains(a.id.as_str())
                    && is_account_eligible(a, now)
            })
            .collect();
        same_prov.sort_by_key(|a| (a.priority, a.created_at));
        for acc in same_prov {
            seen.insert(acc.id.clone());
            ordered.push(acc.clone());
        }
    }

    // Step 3: Cross-provider fallback ONLY if enabled and allowed
    if allow_failover && allow_cross {
        for fb_prov in &routing.provider_fallback_order {
            if fb_prov == &target_prov {
                continue;
            }
            // Active account of fallback provider first, then backups by priority
            if let Some(active_id) = active_by_provider.get(fb_prov) {
                if !seen.contains(active_id) && !attempted.contains(active_id.as_str()) {
                    if let Some(acc) = accounts_list.iter().find(|a| &a.id == active_id && &a.provider == fb_prov) {
                        if is_account_eligible(acc, now) {
                            seen.insert(acc.id.clone());
                            ordered.push(acc.clone());
                        }
                    }
                }
            }
            let mut others: Vec<&ProviderAccount> = accounts_list
                .iter()
                .filter(|a| {
                    &a.provider == fb_prov
                        && !seen.contains(&a.id)
                        && !attempted.contains(a.id.as_str())
                        && is_account_eligible(a, now)
                })
                .collect();
            others.sort_by_key(|a| (a.priority, a.created_at));
            for acc in others {
                seen.insert(acc.id.clone());
                ordered.push(acc.clone());
            }
        }
    }

    // Respect per-turn switch budget to prevent infinite switching loops
    let max_candidates = routing.max_switches_per_turn.saturating_add(1);
    ordered.truncate(max_candidates);
    ordered
}

/// Resolves the next best route for a request, enforcing loop protection and per-task switch limits.
pub fn resolve_route(req: &RouteRequest) -> Result<RouteDecision, String> {
    let store = accounts::load_store();
    let now = now_unix_secs();

    // Infinite-loop guard across a single turn
    if req.attempted_account_ids.len() > store.routing.max_switches_per_turn {
        return Err(format!(
            "Достигнут предел переключений аккаунтов за один шаг ({}) — остановка для защиты от цикла",
            store.routing.max_switches_per_turn
        ));
    }

    // Infinite-loop guard across an entire task
    if let Some(task_id) = req.task_id.as_deref().filter(|s| !s.is_empty()) {
        if !req.attempted_account_ids.is_empty() {
            let rt = router_runtime().lock().unwrap_or_else(|e| e.into_inner());
            let used = rt.task_switch_counts.get(task_id).copied().unwrap_or(0);
            if used >= store.routing.max_switches_per_task {
                return Err(format!(
                    "Достигнут лимит переключений для задачи ({}) — требуется внимание пользователя",
                    store.routing.max_switches_per_task
                ));
            }
        }
    }

    let chain = build_candidate_chain(
        &store.accounts,
        &store.active_by_provider,
        &store.routing,
        req,
        now,
    );

    let chosen = chain
        .first()
        .ok_or_else(|| "Нет доступных подключённых аккаунтов (все на паузе, исчерпаны или требуют входа)".to_string())?;

    let target_prov = accounts::normalize_provider(&req.provider).unwrap_or_else(|_| req.provider.clone());
    let same_provider = chosen.provider == target_prov;
    let switched_account = !req.attempted_account_ids.is_empty()
        || req
            .preferred_account_id
            .as_deref()
            .map(|p| p != chosen.id)
            .unwrap_or(false);
    let switched_provider = !same_provider;

    if switched_account {
        if let Some(task_id) = req.task_id.as_deref().filter(|s| !s.is_empty()) {
            let mut rt = router_runtime().lock().unwrap_or_else(|e| e.into_inner());
            *rt.task_switch_counts.entry(task_id.to_string()).or_insert(0) += 1;
        }
    }

    let selected_model = select_compatible_model_for_account(
        chosen,
        req.requested_model.as_deref(),
        same_provider,
        &req.mode,
    );
    let reasoning_effort = if req.mode == "personal" || req.mode == "dot" {
        "low".to_string()
    } else {
        "medium".to_string()
    };

    let fallback_reason = if switched_provider {
        Some(format!(
            "Все аккаунты {} недоступны — резервный переход на {}",
            target_prov, chosen.provider
        ))
    } else if switched_account {
        Some(format!(
            "Резервный аккаунт того же провайдера: {}",
            chosen.display_name
        ))
    } else {
        None
    };

    Ok(RouteDecision {
        account_id: chosen.id.clone(),
        display_name: chosen.display_name.clone(),
        provider: chosen.provider.clone(),
        auth_mode: chosen.auth_mode.clone(),
        selected_model,
        reasoning_effort,
        switched_account,
        switched_provider,
        fallback_reason,
        remaining_candidates: chain.len().saturating_sub(1),
    })
}

/// Checks or records an idempotency key to prevent duplicate execution on failover/retry.
pub fn check_idempotency(key: &str) -> Option<String> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return None;
    }
    let now = now_unix_secs();
    let mut rt = router_runtime().lock().unwrap_or_else(|e| e.into_inner());
    rt.idempotency_keys.retain(|_, v| now.saturating_sub(v.recorded_at) < 3600);
    rt.idempotency_keys.get(trimmed).map(|e| e.result_summary.clone())
}

pub fn record_idempotency(key: &str, result_summary: &str) {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return;
    }
    let now = now_unix_secs();
    let mut rt = router_runtime().lock().unwrap_or_else(|e| e.into_inner());
    if rt.idempotency_keys.len() > 512 {
        rt.idempotency_keys.retain(|_, v| now.saturating_sub(v.recorded_at) < 1800);
    }
    rt.idempotency_keys.insert(
        trimmed.to_string(),
        IdempotencyEntry {
            recorded_at: now,
            result_summary: result_summary.chars().take(500).collect(),
        },
    );
}

pub fn reset_task_switch_counter(task_id: &str) {
    let mut rt = router_runtime().lock().unwrap_or_else(|e| e.into_inner());
    rt.task_switch_counts.remove(task_id);
}

pub fn get_router_status_summary(provider: Option<&str>) -> Value {
    let store = accounts::load_store();
    let now = now_unix_secs();
    let req = RouteRequest {
        provider: provider.unwrap_or("openai").to_string(),
        preferred_account_id: None,
        requested_model: None,
        mode: "work".to_string(),
        task_id: None,
        attempted_account_ids: Vec::new(),
        allow_failover: Some(true),
        allow_cross_provider: Some(store.routing.cross_provider_fallback),
    };
    let chain = build_candidate_chain(
        &store.accounts,
        &store.active_by_provider,
        &store.routing,
        &req,
        now,
    );
    let preview: Vec<Value> = chain
        .iter()
        .map(|a| {
            json!({
                "id": a.id,
                "display_name": a.display_name,
                "provider": a.provider,
                "auth_mode": a.auth_mode,
                "priority": a.priority,
                "status": a.connection_status
            })
        })
        .collect();
    json!({
        "routing": store.routing,
        "preview_chain": preview
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_acc(id: &str, provider: &str, prio: i32, status: &str, cooldown: Option<u64>, models: &[&str]) -> ProviderAccount {
        ProviderAccount {
            id: id.into(),
            provider: provider.into(),
            auth_mode: "api_key".into(),
            display_name: id.into(),
            email: None,
            avatar_url: None,
            priority: prio,
            enabled: true,
            is_legacy_default: false,
            isolated_home: None,
            base_url: None,
            available_models: models.iter().map(|s| s.to_string()).collect(),
            subscription_tier: None,
            usage_limits: None,
            limit_reset_at: None,
            connection_status: status.into(),
            availability: if cooldown.is_some() { "cooldown" } else { "available" }.into(),
            cooldown_until: cooldown,
            last_error: None,
            last_checked_at: None,
            monthly_budget_usd: None,
            spent_usd_estimate: 0.0,
            budget_month: accounts::current_ym(),
            created_at: 100,
        }
    }

    #[test]
    fn prioritizes_same_provider_backups_before_cross_provider_fallback() {
        let now = 1_000_000;
        let list = vec![
            mk_acc("chatgpt_1", "openai", 10, "connected", None, &["gpt-5"]),
            mk_acc("chatgpt_2", "openai", 20, "connected", None, &["gpt-5"]),
            mk_acc("chatgpt_3", "openai", 30, "connected", None, &["gpt-5"]),
            mk_acc("claude_1", "anthropic", 10, "connected", None, &["claude-sonnet-4-5"]),
            mk_acc("gemini_1", "gemini", 10, "connected", None, &["gemini-2.5-flash"]),
        ];
        let mut active = HashMap::new();
        active.insert("openai".into(), "chatgpt_1".into());
        active.insert("anthropic".into(), "claude_1".into());
        active.insert("gemini".into(), "gemini_1".into());
        let routing = RoutingConfig::default();

        // Full chain: ChatGPT 1 -> ChatGPT 2 -> ChatGPT 3 -> Claude 1 -> Gemini 1
        let req = RouteRequest {
            provider: "openai".into(),
            preferred_account_id: Some("chatgpt_1".into()),
            requested_model: Some("gpt-5".into()),
            mode: "work".into(),
            task_id: None,
            attempted_account_ids: vec![],
            allow_failover: Some(true),
            allow_cross_provider: Some(true),
        };
        let chain = build_candidate_chain(&list, &active, &routing, &req, now);
        let ids: Vec<&str> = chain.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, vec!["chatgpt_1", "chatgpt_2", "chatgpt_3", "claude_1", "gemini_1"]);

        // When ChatGPT 1 fails, ChatGPT 2 is picked BEFORE Claude
        let req2 = RouteRequest {
            attempted_account_ids: vec!["chatgpt_1".into()],
            ..req.clone()
        };
        let chain2 = build_candidate_chain(&list, &active, &routing, &req2, now);
        assert_eq!(chain2[0].id, "chatgpt_2");

        // When cross_provider_fallback is disabled, stops after ChatGPT 3
        let req3 = RouteRequest {
            attempted_account_ids: vec!["chatgpt_1".into(), "chatgpt_2".into(), "chatgpt_3".into()],
            allow_cross_provider: Some(false),
            ..req
        };
        let chain3 = build_candidate_chain(&list, &active, &routing, &req3, now);
        assert!(chain3.is_empty());
    }

    #[test]
    fn skips_cooldown_auth_error_and_budget_exceeded_accounts() {
        let now = 2_000_000;
        let mut budgeted = mk_acc("chatgpt_budget", "openai", 15, "connected", None, &["gpt-5"]);
        budgeted.monthly_budget_usd = Some(5.0);
        budgeted.spent_usd_estimate = 5.5;

        let list = vec![
            mk_acc("chatgpt_rate", "openai", 10, "rate_limited", Some(now + 120), &["gpt-5"]),
            budgeted,
            mk_acc("chatgpt_auth", "openai", 18, "needs_auth", None, &["gpt-5"]),
            mk_acc("chatgpt_healthy", "openai", 25, "connected", None, &["gpt-5"]),
        ];
        let active = HashMap::new();
        let routing = RoutingConfig::default();
        let req = RouteRequest {
            provider: "openai".into(),
            preferred_account_id: None,
            requested_model: None,
            mode: "work".into(),
            task_id: None,
            attempted_account_ids: vec![],
            allow_failover: Some(true),
            allow_cross_provider: Some(false),
        };
        let chain = build_candidate_chain(&list, &active, &routing, &req, now);
        assert_eq!(chain.len(), 1);
        assert_eq!(chain[0].id, "chatgpt_healthy");
    }

    #[test]
    fn honest_economical_model_selection_never_mislabeled() {
        // When gpt-6.2-instant IS genuinely available, pick it first
        let with_62 = vec!["gpt-5".into(), "gpt-6.2-instant".into(), "gpt-4.1-mini".into()];
        assert_eq!(select_economical_model("openai", &with_62, "api_key"), "gpt-6.2-instant");

        // When gpt-6.2-instant is NOT available, pick closest genuine economical model — NEVER mislabel!
        let without_62 = vec!["gpt-5".into(), "gpt-4.1-mini".into(), "gpt-4o".into()];
        let picked = select_economical_model("openai", &without_62, "api_key");
        assert_eq!(picked, "gpt-4.1-mini");
        assert_ne!(picked, "gpt-6.2-instant");
    }

    #[test]
    fn parses_retry_after_seconds_and_http_date() {
        assert_eq!(parse_retry_after_secs("45", 1000), Some(45));
        assert_eq!(parse_retry_after_secs("2", 1000), Some(5)); // clamped min 5
        // Wed, 21 Oct 2026 07:28:00 GMT -> epoch 1792567680
        let target = parse_http_date_epoch("Wed, 21 Oct 2026 07:28:00 GMT").unwrap();
        assert_eq!(parse_retry_after_secs("Wed, 21 Oct 2026 07:28:00 GMT", target - 90), Some(90));
    }

    #[test]
    fn idempotency_prevents_duplicate_execution() {
        let key = format!("test-op-{}", now_unix_secs());
        assert!(check_idempotency(&key).is_none());
        record_idempotency(&key, "created_issue_42");
        assert_eq!(check_idempotency(&key).as_deref(), Some("created_issue_42"));
    }
}

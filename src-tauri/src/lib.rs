// Prism Black RU — независимое настольное приложение на Rust (Tauri v2) для macOS и Windows.
// Не является модификацией Google Antigravity и не связано с Google LLC, OpenAI или Anthropic.
mod accounts;
mod actions;
mod lan_relay;
mod agy_session;
mod api;
mod code_runner;
mod config;
mod continuity;
mod deps;
mod desktop_control;
mod dot;
mod mcp_client;
mod media;
mod memory;
mod models;
mod oauth;
mod updater;
mod plugins;
mod policy;
mod prompter;
mod quotas;
mod router;
mod bridge;
mod sandbox;
mod skydive;
mod services;
mod system_ops;
mod tools;
mod work_sessions;
mod workspace_state;

use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Mutex, RwLock};
use tauri::{Emitter, Manager, State};

pub struct AppState {
    pub workspace: Mutex<Option<PathBuf>>,
    pub http: RwLock<Client>,
    pub execution_policy: Mutex<policy::ExecutionMode>,
}

fn current_http(state: &State<'_, AppState>) -> Client {
    state
        .http
        .read()
        .map(|g| g.clone())
        .unwrap_or_else(|_| api::build_client())
}

#[derive(Deserialize, Default)]
struct ProxyConfigPayload {
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    protocol: String,
    #[serde(default)]
    host: String,
    #[serde(default)]
    port: u16,
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    clear_password: bool,
    #[serde(default)]
    no_proxy: String,
    #[serde(default)]
    remote_dns: Option<bool>,
    #[serde(default)]
    apply_to_cli: Option<bool>,
}

fn resolve_proxy_payload(payload: ProxyConfigPayload, existing: &config::ProxyConfig) -> config::ProxyConfig {
    let password = if payload.clear_password {
        String::new()
    } else if let Some(pw) = payload.password.filter(|v| !v.is_empty()) {
        pw
    } else {
        existing.password.clone()
    };
    let protocol = if payload.protocol.trim().is_empty() {
        existing.protocol.clone()
    } else {
        payload.protocol
    };
    config::ProxyConfig {
        enabled: payload.enabled,
        protocol,
        host: payload.host,
        port: payload.port,
        username: payload.username,
        password,
        no_proxy: payload.no_proxy,
        remote_dns: payload.remote_dns.unwrap_or(existing.remote_dns),
        apply_to_cli: payload.apply_to_cli.unwrap_or(existing.apply_to_cli),
    }
    .normalized()
}

#[derive(Deserialize, Default)]
struct ExecutionPolicyPayload {
    #[serde(default)]
    mode: String,
}

fn current_policy(state: &State<'_, AppState>) -> policy::ExecutionMode {
    state
        .execution_policy
        .lock()
        .map(|g| *g)
        .unwrap_or(policy::ExecutionMode::Ask)
}

fn effective_policy(state: &State<'_, AppState>, requested: Option<&str>) -> policy::ExecutionMode {
    let stored = current_policy(state);
    match requested.map(str::trim).filter(|s| !s.is_empty()) {
        Some(req) => stored.strictest(policy::ExecutionMode::from_str_lossy(req)),
        None => stored,
    }
}

fn ensure_not_read_only(state: &State<'_, AppState>, action_label: &str) -> Result<policy::ExecutionMode, String> {
    let mode = current_policy(state);
    if mode == policy::ExecutionMode::ReadOnly {
        return Err(format!(
            "Режим «Только чтение» активен на стороне Rust: операция «{action_label}» заблокирована."
        ));
    }
    Ok(mode)
}

fn policy_ru_label(mode: policy::ExecutionMode) -> &'static str {
    match mode {
        policy::ExecutionMode::ReadOnly => "Только чтение",
        policy::ExecutionMode::Ask => "Спрашивать",
        policy::ExecutionMode::Auto => "Без подтверждений",
    }
}

#[derive(Deserialize, Default)]
struct WriteFilePayload {
    path: String,
    content: String,
}

#[derive(Deserialize, Default)]
struct ReadFilePayload {
    path: String,
}

#[derive(Deserialize, Default)]
struct RunShellPayload {
    cmd: String,
}

#[derive(Deserialize, Default)]
struct SaveKeyPayload {
    provider: String,
    key: String,
}

#[derive(Deserialize, Default)]
struct OpenBrowserPayload {
    #[serde(default)]
    url: String,
}

#[derive(Deserialize, Default)]
struct ProviderPayload {
    #[serde(default)]
    provider: String,
}

#[derive(Deserialize, Default)]
struct StartCliLoginPayload {
    #[serde(default)]
    provider: String,
    #[serde(default)]
    auto_install: bool,
    #[serde(default)]
    force_terminal: bool,
}

#[derive(Deserialize, Default)]
struct CloudProjectPayload {
    #[serde(default)]
    project_id: String,
}

#[derive(Deserialize, Default)]
struct SaveGoogleOAuthPayload {
    #[serde(default)]
    client_id: String,
    #[serde(default)]
    client_secret: Option<String>,
}

#[derive(Deserialize, Default)]
struct PermissionSettingsPayload {
    #[serde(default)]
    kind: String,
}

#[derive(Deserialize, Default)]
struct CheckpointCreatePayload {
    #[serde(default)]
    label: String,
}

#[derive(Deserialize, Default)]
struct CheckpointRestorePayload {
    id: String,
}

#[derive(Deserialize, Default)]
struct OptimizePayload {
    raw: String,
    #[serde(default = "def_pro")]
    mode: String,
    #[serde(default = "def_auto")]
    target_lang: String,
    #[serde(default = "def_auto")]
    optimizer_model: String,
    #[serde(default)]
    workspace_context: String,
    #[serde(default)]
    target_family: String,
}

fn def_pro() -> String {
    "pro".to_string()
}
fn def_auto() -> String {
    "auto".to_string()
}

#[derive(Deserialize, Default)]
struct RefreshModelsPayload {
    #[serde(default)]
    force: bool,
}

#[derive(Deserialize, Default)]
struct UpgradeZipPayload {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    expected_sha256: Option<String>,
    #[serde(default)]
    allow_downgrade: bool,
}

#[derive(Deserialize, Default)]
struct AskModelPayload {
    provider: String,
    model: String,
    #[serde(default)]
    system: String,
    prompt: String,
    #[serde(default)]
    effort: Option<String>,
    #[serde(default)]
    engine: Option<String>,
    #[serde(default)]
    timeout_secs: Option<u64>,
    #[serde(default)]
    stall_timeout_secs: Option<u64>,
    #[serde(default)]
    conversation_id: Option<String>,
    #[serde(default)]
    fallback_prompt: Option<String>,
    #[serde(default)]
    fallback_system: Option<String>,
    #[serde(default)]
    req_id: Option<String>,
    #[serde(default)]
    reset_session: Option<bool>,
    #[serde(default)]
    account_id: Option<String>,
    #[serde(default)]
    task_id: Option<String>,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    auto_failover: Option<bool>,
    #[serde(default)]
    tools: Option<Vec<tools::UniversalToolDef>>,
    #[serde(default)]
    connection_id: Option<String>,
    #[serde(default)]
    billing_source: Option<String>,
    #[serde(default)]
    image_base64: Option<String>,
    #[serde(default)]
    image_mime: Option<String>,
    #[serde(default)]
    workspace_path: Option<String>,
}

#[derive(Deserialize, Default)]
struct SetWorkspacePayload {
    #[serde(default)]
    path: Option<String>,
}

#[derive(Deserialize, Default)]
struct WarmAgyPayload {
    #[serde(default)]
    model: String,
    #[serde(default)]
    effort: Option<String>,
}

#[derive(Deserialize, Default)]
struct AskModelVisionPayload {
    provider: String,
    model: String,
    #[serde(default)]
    system: String,
    prompt: String,
    #[serde(default)]
    image_base64: String,
    #[serde(default)]
    image_mime: Option<String>,
}

#[derive(Deserialize, Default)]
struct ActionPayload {
    kind: String,
    target: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    allow_home: bool,
    #[serde(default)]
    policy: Option<String>,
}

#[tauri::command]
fn get_execution_policy(_payload: Option<Value>, state: State<'_, AppState>) -> Value {
    let mode = current_policy(&state);
    json!({
        "mode": mode.as_str(),
        "label": policy_ru_label(mode)
    })
}

#[tauri::command]
fn set_execution_policy(payload: ExecutionPolicyPayload, state: State<'_, AppState>) -> Result<Value, String> {
    let mode = policy::ExecutionMode::from_str_lossy(&payload.mode);
    if let Ok(mut guard) = state.execution_policy.lock() {
        *guard = mode;
    }
    policy::set_global_read_only(mode == policy::ExecutionMode::ReadOnly);
    let mut cfg = config::load_config();
    cfg.execution_policy = Some(mode.as_str().to_string());
    config::save_config(&cfg)?;
    Ok(json!({
        "ok": true,
        "mode": mode.as_str(),
        "label": policy_ru_label(mode)
    }))
}

#[tauri::command]
fn get_env_info(_payload: Option<Value>) -> Value {
    json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "version": env!("CARGO_PKG_VERSION")
    })
}

#[tauri::command]
fn get_key_status(_payload: Option<Value>) -> Value {
    let cfg = config::load_config();
    json!({
        "gemini": cfg.gemini_key.as_deref().is_some_and(|s| !s.is_empty()),
        "openai": cfg.openai_key.as_deref().is_some_and(|s| !s.is_empty()),
        "anthropic": cfg.anthropic_key.as_deref().is_some_and(|s| !s.is_empty()),
        "prompter": cfg.prompter_key.as_deref().is_some_and(|s| !s.is_empty())
    })
}

#[tauri::command]
fn save_api_key(payload: SaveKeyPayload) -> Result<Value, String> {
    let mut cfg = config::load_config();
    let cleaned = payload.key.trim().to_string();
    let val = if cleaned.is_empty() { None } else { Some(cleaned) };
    match payload.provider.as_str() {
        "gemini" => {
            cfg.gemini_key = val;
            prompter::clear_cached_route();
        }
        "openai" => cfg.openai_key = val,
        "anthropic" => cfg.anthropic_key = val,
        "prompter" => {
            cfg.prompter_key = val;
            prompter::clear_cached_route();
        }
        _ => return Err("Некорректный провайдер (gemini, openai, anthropic или prompter)".to_string()),
    }
    config::save_config(&cfg)?;
    if payload.provider != "prompter" {
        models::invalidate_model_cache(Some(payload.provider.as_str()));
    }
    Ok(json!({ "ok": true }))
}

#[tauri::command]
fn save_google_oauth_config(payload: SaveGoogleOAuthPayload) -> Result<Value, String> {
    oauth::save_oauth_config(&payload.client_id, payload.client_secret.as_deref())
}

#[tauri::command]
async fn import_google_credentials_json(_payload: Option<Value>) -> Result<Value, String> {
    let picked = rfd::AsyncFileDialog::new()
        .set_title("Выбери файл client_secret.json из Google Cloud")
        .add_filter("Google OAuth JSON", &["json"])
        .pick_file()
        .await;
    let Some(handle) = picked else {
        return Ok(json!({ "cancelled": true }));
    };
    let bytes = std::fs::read(handle.path()).map_err(|e| format!("Не удалось прочитать файл: {e}"))?;
    oauth::parse_and_save_credentials_json(&bytes)
}

#[tauri::command]
fn get_google_account(_payload: Option<Value>) -> Value {
    oauth::get_account_status()
}

#[tauri::command]
async fn start_google_oauth(_payload: Option<Value>, state: State<'_, AppState>) -> Result<Value, String> {
    let http = current_http(&state);
    oauth::start_google_oauth(&http).await
}

#[tauri::command]
fn cancel_google_oauth(_payload: Option<Value>) -> Value {
    oauth::cancel_google_oauth()
}

#[tauri::command]
async fn refresh_google_session(_payload: Option<Value>, state: State<'_, AppState>) -> Result<Value, String> {
    let http = current_http(&state);
    oauth::refresh_google_session(&http).await
}

#[tauri::command]
async fn sign_out_google(_payload: Option<Value>, state: State<'_, AppState>) -> Result<Value, String> {
    let http = current_http(&state);
    oauth::sign_out_google(&http).await
}

#[tauri::command]
async fn fetch_available_models(payload: Option<RefreshModelsPayload>, state: State<'_, AppState>) -> Result<Value, String> {
    let force = payload.is_some_and(|p| p.force);
    let ws = state.workspace.lock().ok().and_then(|g| g.clone());
    let http = current_http(&state);
    let res = models::discover_all_models(&http, ws.as_deref(), force).await;
    accounts::sync_live_metadata_from_probes(None, None, Some(&res));
    Ok(res)
}

#[tauri::command]
fn get_app_version_info(_payload: Option<Value>) -> Value {
    updater::get_app_version_info()
}

#[tauri::command]
async fn upgrade_app_from_zip(payload: Option<UpgradeZipPayload>) -> Result<Value, String> {
    let p = payload.unwrap_or_default();
    updater::upgrade_app_from_zip(p.path, p.expected_sha256, p.allow_downgrade).await
}

#[tauri::command]
fn open_auth_in_browser(payload: Option<OpenBrowserPayload>) -> Result<Value, String> {
    let url = payload.map(|p| p.url).unwrap_or_default();
    oauth::open_official_auth_url(&url)
}

#[tauri::command]
async fn detect_local_auth_sessions(_payload: Option<Value>) -> Result<Value, String> {
    let res = oauth::check_all_cli_auth_sessions().await;
    accounts::sync_live_metadata_from_probes(Some(&res), None, None);
    Ok(res)
}

#[tauri::command]
async fn check_auth_session(payload: Option<ProviderPayload>) -> Result<Value, String> {
    let prov = payload.map(|p| p.provider).unwrap_or_default();
    Ok(oauth::check_cli_auth_status(&prov).await)
}

#[tauri::command]
async fn start_cli_browser_login(payload: Option<StartCliLoginPayload>) -> Result<Value, String> {
    let p = payload.unwrap_or_default();
    oauth::start_cli_browser_login(&p.provider, p.auto_install, p.force_terminal).await
}

#[tauri::command]
fn cancel_cli_browser_login(payload: Option<ProviderPayload>) -> Value {
    let prov = payload.map(|p| p.provider).unwrap_or_default();
    oauth::cancel_cli_browser_login(&prov)
}

#[tauri::command]
fn get_cli_login_url(payload: Option<ProviderPayload>) -> Value {
    let prov = payload.map(|p| p.provider).unwrap_or_default();
    oauth::get_active_auth_url(&prov)
}

#[tauri::command]
async fn logout_cli_provider(payload: Option<ProviderPayload>, state: State<'_, AppState>) -> Result<Value, String> {
    let prov = payload.map(|p| p.provider).unwrap_or_default();
    let http = current_http(&state);
    oauth::logout_cli_provider(&prov, &http).await
}

#[tauri::command]
async fn save_google_cloud_project(payload: Option<CloudProjectPayload>) -> Result<Value, String> {
    let pid = payload.map(|p| p.project_id).unwrap_or_default();
    oauth::save_google_cloud_project(&pid).await
}

#[tauri::command]
fn check_desktop_permissions(_payload: Option<Value>) -> Value {
    desktop_control::check_permissions()
}

#[tauri::command]
fn open_permission_settings(payload: Option<PermissionSettingsPayload>) -> Result<Value, String> {
    let kind = payload.map(|p| p.kind).unwrap_or_else(|| "accessibility".to_string());
    desktop_control::open_permission_settings(&kind)
}

#[tauri::command]
async fn capture_screen(_payload: Option<Value>) -> Result<Value, String> {
    tokio::task::spawn_blocking(desktop_control::capture_screen)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn abort_desktop_agent(_payload: Option<Value>) -> Value {
    desktop_control::abort_agent()
}

#[tauri::command]
fn get_system_metrics(_payload: Option<Value>, state: State<'_, AppState>) -> Value {
    let ws = state.workspace.lock().ok().and_then(|g| g.clone());
    system_ops::get_system_metrics(ws.as_deref())
}

#[tauri::command]
async fn list_workspace_files(_payload: Option<Value>, state: State<'_, AppState>) -> Result<Value, String> {
    let ws = state
        .workspace
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .ok_or_else(|| "Сначала откройте локальную папку".to_string())?;
    tokio::task::spawn_blocking(move || system_ops::list_workspace_files(&ws))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn read_workspace_file(payload: ReadFilePayload, state: State<'_, AppState>) -> Result<Value, String> {
    let ws = state
        .workspace
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .ok_or_else(|| "Сначала откройте локальную папку".to_string())?;
    let rel = payload.path;
    tokio::task::spawn_blocking(move || system_ops::read_workspace_file(&rel, &ws))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn open_in_terminal(_payload: Option<Value>, state: State<'_, AppState>) -> Result<Value, String> {
    ensure_not_read_only(&state, "open_in_terminal")?;
    let ws = state.workspace.lock().ok().and_then(|g| g.clone());
    system_ops::open_in_terminal(ws.as_deref())
}

#[tauri::command]
async fn create_checkpoint(payload: Option<CheckpointCreatePayload>, state: State<'_, AppState>) -> Result<Value, String> {
    ensure_not_read_only(&state, "create_checkpoint")?;
    let ws = state
        .workspace
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .ok_or_else(|| "Сначала откройте локальную папку".to_string())?;
    let label = payload.map(|p| p.label).unwrap_or_default();
    tokio::task::spawn_blocking(move || system_ops::create_checkpoint(&ws, &label))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn list_checkpoints(_payload: Option<Value>, state: State<'_, AppState>) -> Result<Value, String> {
    let ws = state
        .workspace
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .ok_or_else(|| "Сначала откройте локальную папку".to_string())?;
    tokio::task::spawn_blocking(move || system_ops::list_checkpoints(&ws))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn win_minimize(window: tauri::WebviewWindow) -> Result<(), String> {
    window.minimize().map_err(|e| e.to_string())
}

#[tauri::command]
fn win_toggle_maximize(window: tauri::WebviewWindow) -> Result<bool, String> {
    let is_max = window.is_maximized().map_err(|e| e.to_string())?;
    if is_max {
        window.unmaximize().map_err(|e| e.to_string())?;
        Ok(false)
    } else {
        window.maximize().map_err(|e| e.to_string())?;
        Ok(true)
    }
}

#[tauri::command]
fn win_close(window: tauri::WebviewWindow) -> Result<(), String> {
    window.close().map_err(|e| e.to_string())
}

#[tauri::command]
fn win_start_dragging(window: tauri::WebviewWindow) -> Result<(), String> {
    window.start_dragging().map_err(|e| e.to_string())
}

#[derive(Deserialize)]
struct SandboxStartPayload {
    workspace: Option<String>,
    image: Option<String>,
    network: Option<bool>,
}

#[derive(Deserialize)]
struct SandboxExecPayload {
    command: String,
    timeout_secs: Option<u64>,
}

fn workspace_string(state: &State<'_, AppState>) -> Option<String> {
    state
        .workspace
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|p| p.to_string_lossy().to_string()))
}

#[tauri::command]
async fn sandbox_status(state: State<'_, AppState>) -> Result<Value, String> {
    let ws = workspace_string(&state);
    tokio::task::spawn_blocking(move || Ok(sandbox::sandbox_status(ws.as_deref())))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn sandbox_start(payload: SandboxStartPayload, state: State<'_, AppState>) -> Result<Value, String> {
    let ws = payload.workspace.or_else(|| workspace_string(&state));
    let img = payload.image;
    let net = payload.network;
    tokio::task::spawn_blocking(move || sandbox::sandbox_start(ws.as_deref(), img.as_deref(), net))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn sandbox_exec(payload: SandboxExecPayload, state: State<'_, AppState>) -> Result<Value, String> {
    ensure_not_read_only(&state, "sandbox_exec")?;
    let ws = workspace_string(&state);
    let cmd = payload.command;
    let timeout = payload.timeout_secs;
    tokio::task::spawn_blocking(move || sandbox::sandbox_exec(ws.as_deref(), &cmd, timeout))
        .await
        .map_err(|e| e.to_string())?
}

#[derive(Deserialize)]
struct BridgeStartPayload {
    port: Option<u16>,
    workspace: Option<String>,
}

#[tauri::command]
async fn bridge_status() -> Result<Value, String> {
    tokio::task::spawn_blocking(|| Ok(bridge::bridge_status()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn bridge_start(payload: Option<BridgeStartPayload>, state: State<'_, AppState>) -> Result<Value, String> {
    let port = payload.as_ref().and_then(|p| p.port);
    let ws = payload
        .and_then(|p| p.workspace)
        .or_else(|| workspace_string(&state));
    tokio::task::spawn_blocking(move || bridge::bridge_start(port, ws))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn bridge_stop() -> Result<Value, String> {
    tokio::task::spawn_blocking(|| Ok(bridge::bridge_stop()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn bridge_regenerate_token() -> Result<Value, String> {
    tokio::task::spawn_blocking(|| Ok(bridge::bridge_regenerate_token()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn bridge_sync_desktop_chats(payload: Option<Value>) -> Result<Value, String> {
    let body = payload.unwrap_or_else(|| json!({}));
    tokio::task::spawn_blocking(move || Ok(bridge::bridge_sync_desktop_chats(body)))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn sandbox_stop() -> Result<Value, String> {
    tokio::task::spawn_blocking(sandbox::sandbox_stop)
        .await
        .map_err(|e| e.to_string())?
}

#[derive(Deserialize)]
struct DesktopNotifyPayload {
    title: String,
    body: String,
}

#[derive(serde::Deserialize)]
struct PrismHubReqPayload {
    url: String,
    method: Option<String>,
    token: Option<String>,
    body: Option<Value>,
}

#[tauri::command]
fn skydive_start(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    payload: skydive::SkydiveStartPayload,
) -> Result<Value, String> {
    let client = current_http(&state);
    skydive::start(app, client, payload)
}

#[tauri::command]
fn skydive_stop(app: tauri::AppHandle) -> Value {
    skydive::stop(&app, "Остановлено пользователем")
}

#[tauri::command]
fn skydive_save_settings(settings: skydive::SkydiveSettings) -> Result<Value, String> {
    skydive::save_settings(settings)
}

#[tauri::command]
fn skydive_launch_app() -> Result<Value, String> {
    skydive::launch_standalone_app()
}

#[tauri::command]
fn skydive_status() -> Value {
    skydive::status()
}

#[tauri::command]
async fn prism_collect_local_sessions() -> Result<Value, String> {
    // Security policy (v9.3.0): provider API keys, OAuth tokens, and CLI credential files
    // are strictly local-only and are NEVER collected or transmitted to any cloud server.
    Ok(json!({
        "apiKeys": {},
        "files": [],
        "disabled": true,
        "reason": "Provider credentials stay local on each device."
    }))
}

#[tauri::command]
async fn prism_hub_request(payload: PrismHubReqPayload, state: State<'_, AppState>) -> Result<Value, String> {
    let url_trimmed = payload.url.trim();
    let is_https = url_trimmed.starts_with("https://");
    let is_loopback = url_trimmed.starts_with("http://127.0.0.1:")
        || url_trimmed.starts_with("http://localhost:")
        || url_trimmed.starts_with("http://[::1]:");
    if !is_https && !is_loopback {
        return Err("Облачная авторизация и синхронизация требуют HTTPS (TLS).".to_string());
    }
    let client = current_http(&state);
    let m = payload.method.unwrap_or_else(|| "GET".to_string()).to_uppercase();
    let mut rb = if m == "POST" {
        client.post(&payload.url)
    } else {
        client.get(&payload.url)
    };
    rb = rb.header("Content-Type", "application/json");
    if let Some(tok) = payload.token.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        rb = rb.header("Authorization", format!("Bearer {tok}"));
    }
    if let Some(b) = payload.body {
        rb = rb.json(&b);
    }
    let resp = rb
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("Нет связи с сервером Prism Hub: {e}"))?;
    let status = resp.status().as_u16();
    let txt = resp.text().await.unwrap_or_default();
    let parsed: Value = serde_json::from_str(&txt)
        .unwrap_or_else(|_| json!({ "ok": status < 400, "error": if txt.is_empty() { format!("HTTP {status}") } else { txt } }));
    if status >= 400 || parsed.get("ok").and_then(Value::as_bool) == Some(false) {
        let msg = parsed.get("error").and_then(Value::as_str).unwrap_or("Ошибка сервера");
        return Err(msg.to_string());
    }
    Ok(parsed)
}

#[tauri::command]
async fn send_desktop_notification(payload: DesktopNotifyPayload) -> Result<Value, String> {
    let title = payload.title;
    let body = payload.body;
    tokio::task::spawn_blocking(move || system_ops::send_desktop_notification(&title, &body))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn restore_checkpoint(payload: CheckpointRestorePayload, state: State<'_, AppState>) -> Result<Value, String> {
    ensure_not_read_only(&state, "restore_checkpoint")?;
    let ws = state
        .workspace
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .ok_or_else(|| "Сначала откройте локальную папку".to_string())?;
    let id = payload.id;
    tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let info = system_ops::restore_checkpoint(&ws, &id)?;
        let snap = actions::read_workspace_snapshot(&ws);
        Ok(json!({ "info": info, "snapshot": snap }))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn open_folder(_payload: Option<Value>, state: State<'_, AppState>) -> Result<Value, String> {
    let picked = rfd::AsyncFileDialog::new()
        .set_title("Выберите папку проекта")
        .pick_folder()
        .await;
    let Some(handle) = picked else {
        return Ok(json!({}));
    };
    let folder = oauth::strip_win_verbatim(handle.path().to_path_buf());
    if let Ok(mut guard) = state.workspace.lock() {
        *guard = Some(folder.clone());
    }
    tokio::task::spawn_blocking(move || actions::read_workspace_snapshot(&folder))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn set_workspace(payload: SetWorkspacePayload, state: State<'_, AppState>) -> Result<Value, String> {
    let raw = payload.path.as_deref().map(str::trim).unwrap_or("");
    if raw.is_empty() {
        if let Ok(mut guard) = state.workspace.lock() {
            *guard = None;
        }
        return Ok(json!({ "ok": true, "path": Value::Null }));
    }
    let clean = oauth::strip_win_verbatim(PathBuf::from(raw));
    if !clean.is_dir() {
        return Err(format!("Папка не найдена: {}", clean.display()));
    }
    let folder = oauth::strip_win_verbatim(clean.canonicalize().unwrap_or(clean));
    if let Ok(mut guard) = state.workspace.lock() {
        *guard = Some(folder.clone());
    }
    tokio::task::spawn_blocking(move || actions::read_workspace_snapshot(&folder))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn write_file(payload: WriteFilePayload, state: State<'_, AppState>) -> Result<Value, String> {
    let mode = ensure_not_read_only(&state, "write_file")?;
    let ws = state.workspace.lock().ok().and_then(|g| g.clone());
    let http = current_http(&state);
    let res = actions::execute_action_with_mode(mode, &http, "write_file", &payload.path, &payload.content, ws.as_deref(), false).await?;
    Ok(json!({ "saved": payload.path, "info": res }))
}

#[tauri::command]
async fn run_shell(payload: RunShellPayload, state: State<'_, AppState>) -> Result<Value, String> {
    let mode = ensure_not_read_only(&state, "run_shell")?;
    let ws = state
        .workspace
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .ok_or_else(|| "Сначала откройте локальную папку".to_string())?;
    actions::run_shell_command_with_mode(mode, &payload.cmd, &ws).await
}

#[tauri::command]
async fn optimize_prompt(payload: OptimizePayload, state: State<'_, AppState>) -> Result<Value, String> {
    let http = current_http(&state);
    let res = prompter::optimize(
        &http,
        &payload.raw,
        &payload.mode,
        &payload.target_lang,
        &payload.optimizer_model,
        &payload.workspace_context,
        &payload.target_family,
    )
    .await?;
    serde_json::to_value(res).map_err(|e| e.to_string())
}

fn parse_failover_error_meta(err_str: &str) -> (String, Option<u64>, bool) {
    if let Some(rest) = err_str.strip_prefix(oauth::STRUCTURED_ERR_PREFIX) {
        if let Ok(v) = serde_json::from_str::<Value>(rest) {
            let code = v
                .get("code")
                .and_then(|s| s.as_str())
                .unwrap_or("UNKNOWN_ERROR")
                .to_string();
            let retry_after = v.get("retry_after_secs").and_then(|n| n.as_u64());
            let eligible = matches!(
                code.as_str(),
                "RATE_LIMIT"
                    | "MODEL_QUOTA_EXHAUSTED"
                    | "ACCOUNT_QUOTA_EXHAUSTED"
                    | "PROVIDER_UNAVAILABLE"
                    | "AUTH_ERROR"
                    | "NETWORK_ERROR"
                    | "TIMEOUT"
            );
            return (code, retry_after, eligible);
        }
    }
    let low = err_str.to_ascii_lowercase();
    if low.contains("отмен") || low.contains("cancel") {
        return ("CANCELLED".to_string(), None, false);
    }
    if low.contains("429")
        || low.contains("rate limit")
        || low.contains("rate_limit")
        || low.contains("too many requests")
        || low.contains("overloaded")
        || low.contains("capacity")
        || low.contains("503")
    {
        return ("RATE_LIMIT".to_string(), Some(60), true);
    }
    if low.contains("quota")
        || low.contains("usage limit")
        || low.contains("limit reached")
        || low.contains("hit your limit")
        || low.contains("exhausted")
        || low.contains("resource_exhausted")
        || low.contains("insufficient_quota")
        || low.contains("credit balance")
        || low.contains("billing")
        || low.contains("лимит")
        || low.contains("квот")
    {
        return ("ACCOUNT_QUOTA_EXHAUSTED".to_string(), Some(300), true);
    }
    if low.contains("401")
        || low.contains("unauthorized")
        || low.contains("not logged in")
        || low.contains("invalid api key")
        || low.contains("authentication")
    {
        return ("AUTH_ERROR".to_string(), None, true);
    }
    ("UNKNOWN_ERROR".to_string(), None, false)
}

#[tauri::command]
async fn ask_model(app: tauri::AppHandle, payload: AskModelPayload, state: State<'_, AppState>) -> Result<Value, String> {
    policy::set_global_read_only(current_policy(&state) == policy::ExecutionMode::ReadOnly);
    api::set_active_stall_timeout_secs(payload.stall_timeout_secs);
    let mut ws = state.workspace.lock().ok().and_then(|g| g.clone());
    if let Some(raw_ws) = payload.workspace_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let cand = oauth::strip_win_verbatim(PathBuf::from(raw_ws));
        if cand.is_dir() {
            let clean = oauth::strip_win_verbatim(cand.canonicalize().unwrap_or(cand));
            if ws.as_ref() != Some(&clean) {
                if let Ok(mut guard) = state.workspace.lock() {
                    *guard = Some(clean.clone());
                }
            }
            ws = Some(clean);
        }
    }
    let req_id = payload.req_id.as_deref().unwrap_or("");
    if !req_id.is_empty() {
        if let Some(prev) = router::check_idempotency(req_id) {
            return Ok(json!({
                "text": prev,
                "streamed": false,
                "thought": "",
                "deduplicated": true,
                "conversation_id": payload.conversation_id
            }));
        }
    }
    let http = current_http(&state);
    let mode = payload.mode.as_deref().unwrap_or("work");
    let routing_cfg = accounts::get_routing_config();
    let allow_failover = payload.auto_failover.unwrap_or(routing_cfg.auto_failover);

    // Resolve initial account (if multi-account store has one); if none registered yet, fall back to direct legacy path.
    let initial_auth = accounts::resolve_account_auth(payload.account_id.as_deref(), &payload.provider);
    let mut attempted_ids: Vec<String> = Vec::new();
    let mut cur_provider = payload.provider.clone();
    let mut cur_model = payload.model.clone();
    let mut cur_engine = payload.engine.clone();
    let mut cur_auth = initial_auth;
    let mut cur_prompt = payload.prompt.clone();
    let mut cur_fb_prompt = payload.fallback_prompt.clone().unwrap_or_else(|| payload.prompt.clone());
    let mut switched_from: Option<(String, String, String)> = None; // (id, name, provider)
    let mut switch_count = 0usize;

    loop {
        let safe_model = api::sanitize_model(&cur_model);
        let safe_effort = api::sanitize_effort(payload.effort.as_deref());
        let is_isolated_or_custom_api = cur_auth
            .as_ref()
            .is_some_and(|a| a.isolated_home.is_some() || (a.auth_mode == "api_key" && a.api_key.is_some()));

        let is_agy = !is_isolated_or_custom_api
            && cur_provider == "gemini"
            && (cur_engine.as_deref() == Some("agy")
                || (cur_engine.as_deref() != Some("api")
                    && cur_engine.as_deref() != Some("gemini")
                    && oauth::find_cli_binary("agy").is_some()));
        let is_orch = safe_model.to_ascii_lowercase().contains("orchestrator");

        let attempt_res: Result<Value, String> = if is_agy && !is_orch {
            match agy_session::send_turn(
                &app,
                req_id,
                &safe_model,
                safe_effort,
                &payload.system,
                &cur_prompt,
                payload.conversation_id.as_deref(),
                ws.as_deref(),
                payload.timeout_secs,
                payload.stall_timeout_secs,
                payload.reset_session.unwrap_or(false) || switch_count > 0,
            )
            .await
            {
                Ok(out) => {
                    oauth::record_gemini_runtime_hint(None);
                    Ok(json!({
                        "text": out.text,
                        "thought": out.thought,
                        "conversation_id": out.conversation_id,
                        "streamed": out.streamed,
                        "completion_status": out.completion_status,
                        "error_detail": out.error_detail,
                        "mode": "agy-stream",
                        "tool_calls": []
                    }))
                }
                Err(agy_session::AgyTurnError::Cancelled(msg)) => Err(msg),
                Err(agy_session::AgyTurnError::Fatal(msg)) => Err(msg),
                Err(agy_session::AgyTurnError::Fallback(_)) => {
                    let fb_sys = payload.fallback_system.as_deref().unwrap_or(&payload.system);
                    let (text, streamed, thought) = api::call_provider_streaming(
                        &app,
                        req_id,
                        &http,
                        &cur_provider,
                        &cur_model,
                        fb_sys,
                        &cur_fb_prompt,
                        ws.as_deref(),
                        payload.effort.as_deref(),
                        cur_engine.as_deref(),
                        payload.conversation_id.as_deref(),
                        payload.timeout_secs,
                        payload.stall_timeout_secs,
                    )
                    .await?;
                    Ok(json!({
                        "text": text,
                        "streamed": streamed,
                        "thought": thought,
                        "conversation_id": payload.conversation_id,
                        "tool_calls": []
                    }))
                }
            }
        } else {
            let fb_sys = payload.fallback_system.as_deref().unwrap_or(&payload.system);
            let opts = api::AccountCallOptions {
                api_key: cur_auth.as_ref().and_then(|a| a.api_key.clone()),
                base_url: cur_auth.as_ref().and_then(|a| a.base_url.clone()),
                isolated_home: cur_auth.as_ref().and_then(|a| a.isolated_home.clone()),
                tools: payload.tools.clone(),
                image_base64: payload.image_base64.clone(),
                image_mime: payload.image_mime.clone(),
            };
            api::call_provider_for_account(
                &app,
                req_id,
                &http,
                &cur_provider,
                &cur_model,
                fb_sys,
                &cur_fb_prompt,
                ws.as_deref(),
                payload.effort.as_deref(),
                cur_engine.as_deref(),
                if is_agy { payload.conversation_id.as_deref() } else { None },
                payload.timeout_secs,
                payload.stall_timeout_secs,
                &opts,
            )
            .await
            .map(|r| {
                json!({
                    "text": r.text,
                    "streamed": r.streamed,
                    "thought": r.thought,
                    "completion_status": if r.completion_status.is_empty() { "completed".to_string() } else { r.completion_status },
                    "error_detail": r.error_detail,
                    "conversation_id": payload.conversation_id,
                    "tool_calls": r.tool_calls
                })
            })
        };

        match attempt_res {
            Ok(mut val) => {
                if let Some(ref auth) = cur_auth {
                    // Conservative token cost estimate for API spending limits (~$0.005 / 10k chars)
                    let chars = (cur_prompt.len() + val["text"].as_str().unwrap_or("").len()) as f64;
                    let est_cost = if auth.auth_mode == "api_key" {
                        (chars / 4000.0) * 0.003
                    } else {
                        0.0
                    };
                    accounts::record_account_outcome(&auth.account_id, true, None, None, None, est_cost);
                    val["account_id"] = json!(auth.account_id);
                    val["account_name"] = json!(auth.display_name);
                    val["provider"] = json!(cur_provider);
                    val["model"] = json!(cur_model);
                    val["switched_account"] = json!(switch_count > 0);
                }
                if cur_provider.trim().eq_ignore_ascii_case("openai") {
                    let used_model = api::sanitize_model(&cur_model);
                    if !used_model.is_empty() && !used_model.eq_ignore_ascii_case("codex-default") {
                        models::remember_verified_codex_extra(&used_model);
                    }
                }
                if !req_id.is_empty() {
                    router::record_idempotency(req_id, val["text"].as_str().unwrap_or(""));
                }
                return Ok(val);
            }
            Err(err_msg) => {
                let (err_code, retry_after, eligible) = parse_failover_error_meta(&err_msg);
                let now = config::now_unix_secs();
                let cooldown_until = retry_after.map(|s| now + s);
                if let Some(ref failed_auth) = cur_auth {
                    accounts::record_account_outcome(
                        &failed_auth.account_id,
                        false,
                        Some(&err_code),
                        Some(&err_msg),
                        cooldown_until,
                        0.0,
                    );
                    attempted_ids.push(failed_auth.account_id.clone());
                    switched_from = Some((
                        failed_auth.account_id.clone(),
                        failed_auth.display_name.clone(),
                        failed_auth.provider.clone(),
                    ));
                }

                // Attempt automatic account failover (same-provider backups first, then cross-provider if enabled)
                if !allow_failover || !eligible || switch_count >= routing_cfg.max_switches_per_turn {
                    return Err(err_msg);
                }

                let route_req = router::RouteRequest {
                    provider: payload.provider.clone(),
                    preferred_account_id: payload.account_id.clone(),
                    requested_model: Some(payload.model.clone()),
                    mode: mode.to_string(),
                    task_id: payload.task_id.clone(),
                    attempted_account_ids: attempted_ids.clone(),
                    allow_failover: Some(true),
                    allow_cross_provider: Some(routing_cfg.cross_provider_fallback),
                };

                let Ok(decision) = router::resolve_route(&route_req) else {
                    return Err(err_msg);
                };
                let Some(next_auth) = accounts::resolve_account_auth(Some(&decision.account_id), &decision.provider) else {
                    return Err(err_msg);
                };

                switch_count += 1;
                let (from_id, from_name, from_prov) = switched_from
                    .clone()
                    .unwrap_or_else(|| ("".into(), payload.provider.clone(), payload.provider.clone()));

                // Record Task Continuity handoff and inject checkpoint + workspace brief into continuation prompt!
                if let Some(tid) = payload.task_id.as_deref().filter(|s| !s.trim().is_empty()) {
                    let _ = continuity::record_account_handoff(
                        tid,
                        &from_id,
                        &decision.account_id,
                        &from_prov,
                        &decision.provider,
                        &err_code,
                    );
                    let ws_brief = ws
                        .as_deref()
                        .and_then(|p| workspace_state::build_workspace_handoff_brief(p).ok());
                    if let Ok(handoff) = continuity::build_handoff_context(tid, ws_brief.as_deref()) {
                        cur_prompt = format!("{}\n\n{}", handoff, payload.prompt);
                        cur_fb_prompt = format!(
                            "{}\n\n{}",
                            handoff,
                            payload.fallback_prompt.as_deref().unwrap_or(&payload.prompt)
                        );
                    }
                }

                // Notify frontend UI with compact account switch event
                let _ = app.emit(
                    "prism-account-switch",
                    json!({
                        "req_id": req_id,
                        "task_id": payload.task_id,
                        "from_account_id": from_id,
                        "from_account_name": from_name,
                        "from_provider": from_prov,
                        "to_account_id": decision.account_id,
                        "to_account_name": decision.display_name,
                        "to_provider": decision.provider,
                        "to_model": decision.selected_model,
                        "reason": err_code,
                        "switched_provider": decision.switched_provider,
                        "continuity_preserved": true
                    }),
                );

                cur_provider = decision.provider;
                cur_model = decision.selected_model;
                cur_engine = if next_auth.auth_mode == "api_key" {
                    Some("api".to_string())
                } else {
                    None
                };
                cur_auth = Some(next_auth);
            }
        }
    }
}

#[tauri::command]
async fn warm_agy_session(payload: Option<WarmAgyPayload>, state: State<'_, AppState>) -> Result<Value, String> {
    let ws = state.workspace.lock().ok().and_then(|g| g.clone());
    let p = payload.unwrap_or_default();
    let model = api::sanitize_model(&p.model);
    let effort = api::sanitize_effort(p.effort.as_deref()).map(str::to_string);
    tokio::spawn(async move {
        agy_session::warm_session(&model, effort.as_deref(), ws.as_deref()).await;
    });
    Ok(json!({ "ok": true }))
}

#[tauri::command]
fn cancel_model_request(payload: Option<Value>) -> Value {
    if let Some(req_id) = payload
        .as_ref()
        .and_then(|v| v.get("req_id"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return api::cancel_request_by_id(req_id);
    }
    api::cancel_active_request()
}

#[tauri::command]
async fn fetch_live_quotas(payload: Option<RefreshModelsPayload>, state: State<'_, AppState>) -> Result<Value, String> {
    let force = payload.map(|p| p.force).unwrap_or(false);
    let http = current_http(&state);
    let res = quotas::fetch_all_quotas(&http, force).await;
    accounts::sync_live_metadata_from_probes(None, Some(&res), None);
    Ok(res)
}

#[tauri::command]
async fn ask_model_vision(payload: AskModelVisionPayload, state: State<'_, AppState>) -> Result<Value, String> {
    let img = if payload.image_base64.trim().is_empty() {
        None
    } else {
        Some(payload.image_base64.trim())
    };
    let http = current_http(&state);
    let text = api::call_provider_with_image(
        &http,
        &payload.provider,
        &payload.model,
        &payload.system,
        &payload.prompt,
        img,
        payload.image_mime.as_deref(),
        1024,
        Some(0.1),
    )
    .await?;
    Ok(json!({ "text": text }))
}

#[tauri::command]
fn check_action_policy(payload: ActionPayload, state: State<'_, AppState>) -> Value {
    let mode = effective_policy(&state, payload.policy.as_deref());
    let ws = state.workspace.lock().ok().and_then(|g| g.clone());
    let dec = policy::validate_action_with_mode(mode, &payload.kind, &payload.target, ws.as_deref(), payload.allow_home);
    serde_json::to_value(dec).unwrap_or_else(|_| json!({ "allowed": false, "reason": "Ошибка политики" }))
}

#[tauri::command]
async fn execute_approved_action(payload: ActionPayload, state: State<'_, AppState>) -> Result<Value, String> {
    let mode = effective_policy(&state, payload.policy.as_deref());
    let ws = state.workspace.lock().ok().and_then(|g| g.clone());
    let http = current_http(&state);
    actions::execute_action_with_mode(mode, &http, &payload.kind, &payload.target, &payload.content, ws.as_deref(), payload.allow_home).await
}

#[derive(Deserialize)]
struct DepInstallPayload {
    id: String,
}

#[derive(Deserialize)]
struct ExternalUrlPayload {
    url: String,
}

#[derive(Deserialize)]
struct MediaPathPayload {
    path: String,
    #[serde(default)]
    base_dirs: Vec<String>,
    #[serde(default)]
    project_names: Vec<String>,
}

#[derive(Deserialize, Default)]
struct StatFilesPayload {
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    base_dirs: Vec<String>,
    #[serde(default)]
    project_names: Vec<String>,
}

#[tauri::command]
async fn check_dependencies(_payload: Option<Value>) -> Result<Value, String> {
    Ok(deps::check_dependencies().await)
}

#[tauri::command]
async fn install_dependency(payload: DepInstallPayload, state: State<'_, AppState>) -> Result<Value, String> {
    ensure_not_read_only(&state, "install_dependency")?;
    let http = current_http(&state);
    deps::install_dependency(&http, &payload.id).await
}

#[tauri::command]
async fn read_media_file(payload: MediaPathPayload, state: State<'_, AppState>) -> Result<Value, String> {
    let ws = state.workspace.lock().ok().and_then(|g| g.clone());
    tokio::task::spawn_blocking(move || {
        media::read_local_media_with_hints(&payload.path, ws.as_deref(), &payload.base_dirs, &payload.project_names)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn reveal_path(payload: MediaPathPayload, state: State<'_, AppState>) -> Result<Value, String> {
    let ws = state.workspace.lock().ok().and_then(|g| g.clone());
    let resolved = media::resolve_user_file(&payload.path, ws.as_deref(), &payload.base_dirs, &payload.project_names)?;
    media::reveal_in_os(&resolved.to_string_lossy(), ws.as_deref())
}

#[tauri::command]
fn open_local_file(payload: MediaPathPayload, state: State<'_, AppState>) -> Result<Value, String> {
    let ws = state.workspace.lock().ok().and_then(|g| g.clone());
    let resolved = media::resolve_user_file(&payload.path, ws.as_deref(), &payload.base_dirs, &payload.project_names)?;
    media::open_in_os(&resolved.to_string_lossy(), ws.as_deref())
}

#[tauri::command]
async fn save_file_copy(payload: MediaPathPayload, state: State<'_, AppState>) -> Result<Value, String> {
    let ws = state.workspace.lock().ok().and_then(|g| g.clone());
    let src = media::resolve_user_file(&payload.path, ws.as_deref(), &payload.base_dirs, &payload.project_names)?;
    let is_dir = src.is_dir();
    let default_name = src
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "file".to_string());
    let mut dialog = rfd::AsyncFileDialog::new()
        .set_title(if is_dir { "Сохранить копию папки" } else { "Сохранить файл" })
        .set_file_name(&default_name);
    if let Some(dl) = dirs::download_dir().filter(|d| d.is_dir()) {
        dialog = dialog.set_directory(dl);
    }
    let Some(handle) = dialog.save_file().await else {
        return Ok(json!({ "ok": true, "cancelled": true }));
    };
    let dest = handle.path().to_path_buf();
    let dest_for_copy = dest.clone();
    let copied = tokio::task::spawn_blocking(move || media::copy_resolved_to(&src, &dest_for_copy))
        .await
        .map_err(|e| e.to_string())??;
    let dest_name = dest
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or(default_name);
    Ok(json!({
        "ok": true,
        "saved": true,
        "path": dest.to_string_lossy().to_string(),
        "filename": dest_name,
        "size_bytes": copied
    }))
}

#[tauri::command]
async fn save_file_to_downloads(payload: MediaPathPayload, state: State<'_, AppState>) -> Result<Value, String> {
    let ws = state.workspace.lock().ok().and_then(|g| g.clone());
    tokio::task::spawn_blocking(move || {
        media::copy_to_downloads(&payload.path, ws.as_deref(), &payload.base_dirs, &payload.project_names)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn read_local_text_preview(payload: MediaPathPayload, state: State<'_, AppState>) -> Result<Value, String> {
    let ws = state.workspace.lock().ok().and_then(|g| g.clone());
    tokio::task::spawn_blocking(move || {
        media::read_local_text_preview(&payload.path, ws.as_deref(), &payload.base_dirs, &payload.project_names)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn open_external_url(payload: ExternalUrlPayload) -> Result<Value, String> {
    media::open_external_url(&payload.url)
}

#[tauri::command]
async fn stat_local_files(payload: StatFilesPayload, state: State<'_, AppState>) -> Result<Value, String> {
    let ws = state.workspace.lock().ok().and_then(|g| g.clone());
    tokio::task::spawn_blocking(move || {
        media::stat_local_files(&payload.paths, ws.as_deref(), &payload.base_dirs, &payload.project_names)
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn get_proxy_config() -> Result<Value, String> {
    Ok(config::active_proxy().to_public_json())
}

#[tauri::command]
fn set_proxy_config(payload: ProxyConfigPayload, state: State<'_, AppState>) -> Result<Value, String> {
    let mut stored = config::load_config();
    let existing = stored.proxy.clone().unwrap_or_else(config::active_proxy);
    let next = resolve_proxy_payload(payload, &existing);
    next.validate()?;
    let new_client = api::build_client_with_proxy(&next)?;
    stored.proxy = Some(next.clone());
    config::save_config(&stored)?;
    config::set_active_proxy(next.clone());
    if let Ok(mut guard) = state.http.write() {
        *guard = new_client;
    }
    agy_session::kill_session_sync();
    Ok(next.to_public_json())
}

#[tauri::command]
async fn test_proxy_config(payload: ProxyConfigPayload) -> Result<Value, String> {
    let existing = config::active_proxy();
    let draft = resolve_proxy_payload(payload, &existing);
    Ok(api::test_proxy_connection(&draft).await)
}

#[derive(Debug, Deserialize, Default)]
struct DotAvailabilityPayload {
    #[serde(default)]
    plan_hint: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DotSaveStatePayload {
    state: Value,
}

#[derive(Debug, Deserialize)]
struct DotTtsPayload {
    text: String,
    #[serde(default)]
    voice: Option<String>,
    #[serde(default)]
    speed: Option<f64>,
}

#[tauri::command]
async fn check_dot_availability(payload: Option<DotAvailabilityPayload>, state: State<'_, AppState>) -> Result<Value, String> {
    let http = current_http(&state);
    let hint = payload.and_then(|p| p.plan_hint);
    Ok(dot::check_dot_availability(&http, hint).await)
}

#[tauri::command]
fn load_dot_state(_payload: Option<Value>) -> Result<Value, String> {
    dot::load_dot_state()
}

#[tauri::command]
fn save_dot_state(payload: DotSaveStatePayload) -> Result<Value, String> {
    dot::save_dot_state(payload.state)
}

#[derive(Debug, Deserialize)]
struct ProbeOpenAiModelPayload {
    model: String,
}

#[tauri::command]
async fn probe_openai_model(payload: ProbeOpenAiModelPayload, state: State<'_, AppState>) -> Result<Value, String> {
    let ws = state.workspace.lock().ok().and_then(|g| g.clone());
    Ok(models::probe_openai_model(&payload.model, ws.as_deref()).await)
}

#[derive(Debug, Deserialize)]
struct DotTranscribePayload {
    audio_base64: String,
    #[serde(default)]
    lang: Option<String>,
}

#[tauri::command]
async fn dot_tts_openai(payload: DotTtsPayload, state: State<'_, AppState>) -> Result<Value, String> {
    let http = current_http(&state);
    dot::dot_tts_openai(&http, &payload.text, payload.voice.as_deref(), payload.speed).await
}

#[tauri::command]
async fn dot_transcribe_audio(payload: DotTranscribePayload, state: State<'_, AppState>) -> Result<Value, String> {
    let http = current_http(&state);
    dot::dot_transcribe_audio(&http, &payload.audio_base64, payload.lang.as_deref()).await
}

#[tauri::command]
fn detect_dot_name() -> Value {
    dot::detect_dot_name()
}

#[derive(Debug, Default, Deserialize)]
struct ListWorkSessionsPayload {
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct ReadWorkSessionPayload {
    source: String,
    session_id: String,
    #[serde(default)]
    file_id: Option<String>,
    #[serde(default)]
    max_messages: Option<usize>,
}

#[tauri::command]
async fn list_work_sessions(payload: Option<ListWorkSessionsPayload>) -> Result<Value, String> {
    let limit = payload.and_then(|p| p.limit);
    tokio::task::spawn_blocking(move || work_sessions::list_work_sessions(limit))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn read_work_session(payload: ReadWorkSessionPayload) -> Result<Value, String> {
    tokio::task::spawn_blocking(move || {
        work_sessions::read_work_session(
            &payload.source,
            &payload.session_id,
            payload.file_id.as_deref(),
            payload.max_messages,
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Debug, Deserialize)]
struct DeleteWorkSessionPayload {
    source: String,
    session_id: String,
    #[serde(default)]
    file_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct DeleteAllWorkSessionsPayload {
    #[serde(default)]
    source: Option<String>,
}

#[tauri::command]
async fn delete_work_session(
    payload: DeleteWorkSessionPayload,
    state: State<'_, AppState>,
) -> Result<Value, String> {
    ensure_not_read_only(&state, "delete_work_session")?;
    tokio::task::spawn_blocking(move || {
        work_sessions::delete_work_session(
            &payload.source,
            &payload.session_id,
            payload.file_id.as_deref(),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn delete_all_work_sessions(
    payload: Option<DeleteAllWorkSessionsPayload>,
    state: State<'_, AppState>,
) -> Result<Value, String> {
    ensure_not_read_only(&state, "delete_all_work_sessions")?;
    let source = payload.and_then(|p| p.source);
    tokio::task::spawn_blocking(move || work_sessions::delete_all_work_sessions(source.as_deref()))
        .await
        .map_err(|e| e.to_string())?
}

#[derive(Debug, Default, Deserialize)]
struct EditorDetectEnvPayload {
    #[serde(default)]
    filename: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct EditorStopPayload {
    #[serde(default)]
    run_id: Option<String>,
}

#[tauri::command]
async fn editor_detect_env(
    payload: Option<EditorDetectEnvPayload>,
    state: State<'_, AppState>,
) -> Result<Value, String> {
    let ws = state.workspace.lock().ok().and_then(|g| g.clone());
    let filename = payload.and_then(|p| p.filename);
    tokio::task::spawn_blocking(move || {
        code_runner::detect_editor_env(ws.as_deref(), filename.as_deref())
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn editor_run_code(
    app: tauri::AppHandle,
    payload: code_runner::EditorRunPayload,
    state: State<'_, AppState>,
) -> Result<Value, String> {
    ensure_not_read_only(&state, "editor_run_code")?;
    let ws = state.workspace.lock().ok().and_then(|g| g.clone());
    code_runner::run_code(app, payload, ws).await
}

#[tauri::command]
async fn editor_install_packages(
    app: tauri::AppHandle,
    payload: code_runner::EditorInstallPayload,
    state: State<'_, AppState>,
) -> Result<Value, String> {
    ensure_not_read_only(&state, "editor_install_packages")?;
    let ws = state.workspace.lock().ok().and_then(|g| g.clone());
    code_runner::install_packages(app, payload, ws).await
}

#[tauri::command]
fn editor_stop_process(payload: Option<EditorStopPayload>) -> Value {
    let run_id = payload.and_then(|p| p.run_id);
    code_runner::stop_editor_process(run_id.as_deref())
}

#[tauri::command]
fn plugins_auto_import() -> Result<Value, String> {
    plugins::auto_import_plugins()
}

#[tauri::command]
fn plugins_list() -> Result<Value, String> {
    let list = plugins::list_plugins()?;
    Ok(json!({ "ok": true, "plugins": list }))
}

#[tauri::command]
fn plugins_install(payload: Option<Value>, plugin: Option<plugins::PrismPlugin>) -> Result<Value, String> {
    let p = if let Some(pl) = plugin {
        pl
    } else if let Some(val) = payload {
        let inner = val.get("plugin").cloned().unwrap_or(val);
        serde_json::from_value(inner).map_err(|e| format!("Некорректный манифест плагина: {e}"))?
    } else {
        return Err("Не переданы данные плагина".to_string());
    };
    plugins::install_plugin(p)
}

#[tauri::command]
fn plugins_toggle(payload: Option<Value>, id: Option<String>, enabled: Option<bool>) -> Result<Value, String> {
    let pid = id
        .or_else(|| payload.as_ref().and_then(|v| v.get("id")).and_then(Value::as_str).map(String::from))
        .ok_or_else(|| "Не указан ID плагина".to_string())?;
    let en = enabled
        .or_else(|| payload.as_ref().and_then(|v| v.get("enabled")).and_then(Value::as_bool))
        .unwrap_or(true);
    plugins::toggle_plugin(&pid, en)
}

#[tauri::command]
fn plugins_remove(payload: Option<Value>, id: Option<String>) -> Result<Value, String> {
    let pid = id
        .or_else(|| payload.as_ref().and_then(|v| v.get("id")).and_then(Value::as_str).map(String::from))
        .ok_or_else(|| "Не указан ID плагина".to_string())?;
    plugins::remove_plugin(&pid)
}

#[tauri::command]
async fn plugins_run_tool(
    state: State<'_, AppState>,
    payload: Option<Value>,
    tool: Option<String>,
    args: Option<Value>,
) -> Result<Value, String> {
    let tool_name = tool
        .or_else(|| payload.as_ref().and_then(|v| v.get("tool")).and_then(Value::as_str).map(String::from))
        .ok_or_else(|| "Не указан инструмент плагина".to_string())?;
    let tool_args = args
        .or_else(|| payload.as_ref().and_then(|v| v.get("args")).cloned())
        .unwrap_or_else(|| json!({}));
    let client = state
        .http
        .read()
        .map_err(|_| "HTTP client lock poisoned".to_string())?
        .clone();
    plugins::run_plugin_tool(&client, &tool_name, tool_args).await
}

// ===================== PRISM 7.0: MULTI-ACCOUNT, ROUTER, CONTINUITY, WORKSPACE, MEMORY, SERVICES, TOOLS =====================

#[tauri::command]
fn accounts_list(_payload: Option<Value>) -> Value {
    accounts::list_accounts_public()
}

#[tauri::command]
fn accounts_add(payload: accounts::AddAccountRequest) -> Result<Value, String> {
    accounts::add_account(payload)
}

#[tauri::command]
fn accounts_update(payload: accounts::UpdateAccountRequest) -> Result<Value, String> {
    accounts::update_account(payload)
}

#[tauri::command]
fn accounts_remove(payload: Value) -> Result<Value, String> {
    let id = payload
        .get("account_id")
        .or_else(|| payload.get("id"))
        .and_then(Value::as_str)
        .ok_or_else(|| "Не указан account_id".to_string())?;
    accounts::remove_account(id)
}

#[tauri::command]
fn accounts_set_active(payload: Value) -> Result<Value, String> {
    let id = payload
        .get("account_id")
        .or_else(|| payload.get("id"))
        .and_then(Value::as_str)
        .ok_or_else(|| "Не указан account_id".to_string())?;
    let set_global = payload.get("set_global").and_then(Value::as_bool).unwrap_or(true);
    accounts::set_active_account(id, set_global)
}

#[tauri::command]
fn accounts_reorder(payload: Value) -> Result<Value, String> {
    let provider = payload
        .get("provider")
        .and_then(Value::as_str)
        .ok_or_else(|| "Не указан provider".to_string())?;
    let ids: Vec<String> = payload
        .get("ordered_ids")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    accounts::reorder_accounts(provider, &ids)
}

#[tauri::command]
async fn accounts_check_health(payload: Value, state: State<'_, AppState>) -> Result<Value, String> {
    let id = payload
        .get("account_id")
        .or_else(|| payload.get("id"))
        .and_then(Value::as_str)
        .ok_or_else(|| "Не указан account_id".to_string())?;
    let http = current_http(&state);
    accounts::check_account_health(&http, id).await
}

#[tauri::command]
async fn accounts_reconnect(payload: Value) -> Result<Value, String> {
    let id = payload
        .get("account_id")
        .or_else(|| payload.get("id"))
        .and_then(Value::as_str)
        .ok_or_else(|| "Не указан account_id".to_string())?;
    accounts::start_isolated_cli_login(id).await
}

#[tauri::command]
fn accounts_get_routing_config(_payload: Option<Value>) -> Value {
    serde_json::to_value(accounts::get_routing_config()).unwrap_or_else(|_| json!({}))
}

#[tauri::command]
fn accounts_set_routing_config(payload: accounts::RoutingConfig) -> Result<Value, String> {
    let saved = accounts::set_routing_config(payload)?;
    serde_json::to_value(saved).map_err(|e| e.to_string())
}

#[tauri::command]
fn router_resolve_route(payload: router::RouteRequest) -> Result<Value, String> {
    let dec = router::resolve_route(&payload)?;
    serde_json::to_value(dec).map_err(|e| e.to_string())
}

#[tauri::command]
fn router_get_status(payload: Option<Value>) -> Value {
    let prov = payload.as_ref().and_then(|v| v.get("provider")).and_then(Value::as_str);
    router::get_router_status_summary(prov)
}

#[tauri::command]
fn continuity_create_or_update(payload: continuity::UpsertTaskPayload) -> Result<Value, String> {
    let cp = continuity::create_or_update_task(payload)?;
    serde_json::to_value(cp).map_err(|e| e.to_string())
}

#[tauri::command]
fn continuity_get(payload: Value) -> Result<Value, String> {
    let tid = payload.get("task_id").and_then(Value::as_str).ok_or_else(|| "Не указан task_id".to_string())?;
    let cp = continuity::get_task(tid)?;
    serde_json::to_value(cp).map_err(|e| e.to_string())
}

#[tauri::command]
fn continuity_list(payload: Option<Value>) -> Result<Value, String> {
    let only_rec = payload
        .as_ref()
        .and_then(|v| v.get("only_recoverable"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    continuity::list_tasks(only_rec)
}

#[tauri::command]
fn continuity_record_operation(payload: continuity::RecordOperationPayload) -> Result<Value, String> {
    let cp = continuity::record_operation(payload)?;
    serde_json::to_value(cp).map_err(|e| e.to_string())
}

#[tauri::command]
fn continuity_build_handoff(payload: Value, state: State<'_, AppState>) -> Result<Value, String> {
    let tid = payload.get("task_id").and_then(Value::as_str).ok_or_else(|| "Не указан task_id".to_string())?;
    let ws = state.workspace.lock().ok().and_then(|g| g.clone());
    let ws_brief = ws.as_deref().and_then(|p| workspace_state::build_workspace_handoff_brief(p).ok());
    let brief = continuity::build_handoff_context(tid, ws_brief.as_deref())?;
    Ok(json!({ "ok": true, "task_id": tid, "handoff_context": brief }))
}

#[tauri::command]
fn continuity_complete(payload: Value) -> Result<Value, String> {
    let tid = payload.get("task_id").and_then(Value::as_str).ok_or_else(|| "Не указан task_id".to_string())?;
    let st = payload.get("status").and_then(Value::as_str).unwrap_or("completed");
    router::reset_task_switch_counter(tid);
    let cp = continuity::complete_task(tid, st)?;
    serde_json::to_value(cp).map_err(|e| e.to_string())
}

#[tauri::command]
fn continuity_delete(payload: Value) -> Result<Value, String> {
    let tid = payload.get("task_id").and_then(Value::as_str).ok_or_else(|| "Не указан task_id".to_string())?;
    continuity::delete_task(tid)
}

#[tauri::command]
fn workspace_capture_state(payload: Option<Value>, state: State<'_, AppState>) -> Result<Value, String> {
    let ws = state
        .workspace
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .ok_or_else(|| "Рабочая папка проекта не открыта".to_string())?;
    let tid = payload.as_ref().and_then(|v| v.get("task_id")).and_then(Value::as_str);
    let env_val = payload.as_ref().and_then(|v| v.get("env_summary")).cloned();
    let st = workspace_state::capture_and_save_workspace_state(&ws, env_val, tid)?;
    serde_json::to_value(st).map_err(|e| e.to_string())
}

#[tauri::command]
fn workspace_get_state(_payload: Option<Value>, state: State<'_, AppState>) -> Result<Value, String> {
    let ws = state
        .workspace
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .ok_or_else(|| "Рабочая папка проекта не открыта".to_string())?;
    let st = workspace_state::load_workspace_state(&ws)?;
    serde_json::to_value(st).map_err(|e| e.to_string())
}

#[tauri::command]
fn workspace_git_status(_payload: Option<Value>, state: State<'_, AppState>) -> Result<Value, String> {
    let ws = state
        .workspace
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .ok_or_else(|| "Рабочая папка проекта не открыта".to_string())?;
    serde_json::to_value(workspace_state::capture_git_snapshot(&ws)).map_err(|e| e.to_string())
}

#[tauri::command]
fn workspace_create_snapshot(payload: Option<Value>, state: State<'_, AppState>) -> Result<Value, String> {
    ensure_not_read_only(&state, "Создание снимка рабочего пространства")?;
    let ws = state
        .workspace
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .ok_or_else(|| "Рабочая папка проекта не открыта".to_string())?;
    let label = payload.as_ref().and_then(|v| v.get("label")).and_then(Value::as_str).unwrap_or("Snapshot");
    let tid = payload.as_ref().and_then(|v| v.get("task_id")).and_then(Value::as_str);
    let meta = workspace_state::create_workspace_snapshot(&ws, label, tid)?;
    serde_json::to_value(meta).map_err(|e| e.to_string())
}

#[tauri::command]
fn workspace_restore_snapshot(payload: Value, state: State<'_, AppState>) -> Result<Value, String> {
    ensure_not_read_only(&state, "Восстановление снимка рабочего пространства")?;
    let ws = state
        .workspace
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .ok_or_else(|| "Рабочая папка проекта не открыта".to_string())?;
    let sid = payload.get("snapshot_id").and_then(Value::as_str).ok_or_else(|| "Не указан snapshot_id".to_string())?;
    workspace_state::restore_workspace_snapshot(&ws, sid)
}

#[tauri::command]
fn memory_get_state(_payload: Option<Value>) -> Value {
    serde_json::to_value(memory::get_memory_state()).unwrap_or_else(|_| json!({}))
}

#[tauri::command]
fn memory_update_config(payload: memory::MemoryConfig) -> Result<Value, String> {
    let cfg = memory::update_memory_config(payload)?;
    serde_json::to_value(cfg).map_err(|e| e.to_string())
}

#[tauri::command]
fn memory_add_item(payload: memory::AddMemoryRequest) -> Result<Value, String> {
    let item = memory::add_memory_item(payload)?;
    serde_json::to_value(item).map_err(|e| e.to_string())
}

#[tauri::command]
fn memory_edit_item(payload: Value) -> Result<Value, String> {
    let id = payload.get("id").and_then(Value::as_str).ok_or_else(|| "Не указан id".to_string())?;
    let content = payload.get("content").and_then(Value::as_str);
    let category = payload.get("category").and_then(Value::as_str);
    let scope = payload.get("scope").and_then(Value::as_str);
    let pinned = payload.get("pinned").and_then(Value::as_bool);
    let item = memory::edit_memory_item(id, content, category, scope, pinned)?;
    serde_json::to_value(item).map_err(|e| e.to_string())
}

#[tauri::command]
fn memory_delete_item(payload: Value) -> Result<Value, String> {
    let id = payload.get("id").and_then(Value::as_str).ok_or_else(|| "Не указан id".to_string())?;
    memory::delete_memory_item(id)
}

#[tauri::command]
fn memory_retrieve_context(payload: Value) -> Value {
    let query = payload.get("query").and_then(Value::as_str).unwrap_or("");
    let mode = payload.get("mode").and_then(Value::as_str).unwrap_or("personal");
    let project_id = payload.get("project_id").and_then(Value::as_str);
    let provider = payload.get("provider").and_then(Value::as_str).unwrap_or("openai");
    let account_id = payload.get("account_id").and_then(Value::as_str);
    memory::retrieve_relevant_context(query, mode, project_id, provider, account_id)
}

#[tauri::command]
async fn memory_consolidate_turn(payload: Value, state: State<'_, AppState>) -> Result<Value, String> {
    let user_msg = payload.get("user_msg").and_then(Value::as_str).unwrap_or("");
    let assistant_msg = payload.get("assistant_msg").and_then(Value::as_str).unwrap_or("");
    let mode = payload.get("mode").and_then(Value::as_str).unwrap_or("personal");
    let project_id = payload.get("project_id").and_then(Value::as_str);
    let conv_id = payload.get("conv_id").and_then(Value::as_str);
    let use_llm = payload.get("use_llm").and_then(Value::as_bool).unwrap_or(true);
    let http = current_http(&state);
    memory::consolidate_turn(&http, user_msg, assistant_msg, mode, project_id, conv_id, use_llm).await
}

#[tauri::command]
fn memory_export(_payload: Option<Value>) -> Result<Value, String> {
    let raw = memory::export_memory_json()?;
    Ok(json!({ "ok": true, "json": raw }))
}

#[tauri::command]
fn memory_clear(payload: Option<Value>) -> Result<Value, String> {
    let scope = payload.as_ref().and_then(|v| v.get("scope")).and_then(Value::as_str);
    memory::clear_memory(scope)
}

#[tauri::command]
fn services_catalog(_payload: Option<Value>) -> Value {
    services::catalog_json()
}

#[tauri::command]
fn services_list_accounts(_payload: Option<Value>) -> Value {
    services::list_service_accounts()
}

#[tauri::command]
fn services_save_oauth_app(payload: Value) -> Result<Value, String> {
    let family = payload.get("family").and_then(Value::as_str).ok_or_else(|| "Не указано семейство OAuth".to_string())?;
    let client_id = payload.get("client_id").and_then(Value::as_str).unwrap_or("");
    let client_secret = payload.get("client_secret").and_then(Value::as_str);
    let tenant_id = payload.get("tenant_id").and_then(Value::as_str);
    services::save_oauth_app(family, client_id, client_secret, tenant_id)
}

#[tauri::command]
async fn services_start_oauth(payload: Value, state: State<'_, AppState>) -> Result<Value, String> {
    let service = payload.get("service").and_then(Value::as_str).ok_or_else(|| "Не указан сервис".to_string())?;
    let scopes = payload.get("scopes").and_then(Value::as_str);
    let allow_write = payload.get("allow_write").and_then(Value::as_bool).unwrap_or(false);
    let http = current_http(&state);
    services::start_service_oauth(&http, service, scopes, allow_write).await
}

#[tauri::command]
async fn services_connect_token(payload: Value, state: State<'_, AppState>) -> Result<Value, String> {
    let service = payload.get("service").and_then(Value::as_str).ok_or_else(|| "Не указан сервис".to_string())?;
    let token = payload.get("token").and_then(Value::as_str).unwrap_or("");
    let label = payload.get("label").and_then(Value::as_str);
    let allow_write = payload.get("allow_write").and_then(Value::as_bool).unwrap_or(false);
    let http = current_http(&state);
    services::connect_service_token(&http, service, token, label, allow_write).await
}

#[tauri::command]
async fn services_validate_account(payload: Value, state: State<'_, AppState>) -> Result<Value, String> {
    let id = payload.get("account_id").and_then(Value::as_str).ok_or_else(|| "Не указан account_id".to_string())?;
    let http = current_http(&state);
    services::validate_service_account(&http, id).await
}

#[tauri::command]
async fn services_refresh_account(payload: Value, state: State<'_, AppState>) -> Result<Value, String> {
    let id = payload.get("account_id").and_then(Value::as_str).ok_or_else(|| "Не указан account_id".to_string())?;
    let http = current_http(&state);
    services::refresh_service_account(&http, id).await
}

#[tauri::command]
fn services_disconnect_account(payload: Value) -> Result<Value, String> {
    let id = payload.get("account_id").and_then(Value::as_str).ok_or_else(|| "Не указан account_id".to_string())?;
    services::disconnect_service_account(id)
}

#[tauri::command]
fn services_set_permissions(payload: Value) -> Result<Value, String> {
    let id = payload.get("account_id").and_then(Value::as_str).ok_or_else(|| "Не указан account_id".to_string())?;
    let perms: services::ServicePermissions = serde_json::from_value(
        payload.get("permissions").cloned().unwrap_or_else(|| json!({})),
    )
    .map_err(|e| e.to_string())?;
    services::update_service_permissions(id, perms)
}

#[tauri::command]
async fn services_execute_tool(payload: Value, state: State<'_, AppState>) -> Result<Value, String> {
    let tool = payload.get("tool").and_then(Value::as_str).ok_or_else(|| "Не указан инструмент".to_string())?;
    let acc_id = payload.get("account_id").and_then(Value::as_str);
    let args = payload.get("args").cloned().unwrap_or_else(|| json!({}));
    let mode = payload.get("mode").and_then(Value::as_str).unwrap_or("personal");
    let http = current_http(&state);
    services::execute_service_tool(&http, tool, acc_id, &args, mode).await
}

#[tauri::command]
fn tools_registry_list(payload: Option<Value>) -> Value {
    let mode = payload.as_ref().and_then(|v| v.get("mode")).and_then(Value::as_str).unwrap_or("work");
    tools::list_universal_registry(mode)
}

#[tauri::command]
fn tools_select_for_request(payload: Value) -> Value {
    let req = payload.get("request").and_then(Value::as_str).unwrap_or("");
    let mode = payload.get("mode").and_then(Value::as_str).unwrap_or("work");
    tools::select_for_request(req, mode)
}

#[tauri::command]
async fn tools_execute(payload: Value, state: State<'_, AppState>) -> Result<Value, String> {
    let tool = payload.get("tool").and_then(Value::as_str).ok_or_else(|| "Не указан tool".to_string())?;
    let args = payload.get("args").cloned().unwrap_or_else(|| json!({}));
    let mode = payload.get("mode").and_then(Value::as_str).unwrap_or("work");
    let task_id = payload.get("task_id").and_then(Value::as_str);
    let account_id = payload.get("account_id").and_then(Value::as_str);
    let pol = effective_policy(&state, payload.get("policy").and_then(Value::as_str));
    let ws = state.workspace.lock().ok().and_then(|g| g.clone());
    let http = current_http(&state);
    tools::execute_universal_tool(&http, mode, pol, ws.as_deref(), task_id, account_id, tool, &args).await
}

#[tauri::command]
async fn mcp_discover_tools(payload: Value) -> Result<Value, String> {
    let server_id = payload.get("server_id").and_then(Value::as_str).ok_or_else(|| "Не указан server_id".to_string())?;
    mcp_client::discover_server_tools(server_id).await
}

#[tauri::command]
async fn mcp_call_tool(payload: Value) -> Result<Value, String> {
    let server_id = payload.get("server_id").and_then(Value::as_str).ok_or_else(|| "Не указан server_id".to_string())?;
    let tool_name = payload.get("tool_name").and_then(Value::as_str).ok_or_else(|| "Не указан tool_name".to_string())?;
    let args = payload.get("arguments").cloned().unwrap_or_else(|| json!({}));
    mcp_client::call_server_tool(server_id, tool_name, args).await
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let saved_cfg = config::load_config();
    config::set_active_proxy(saved_cfg.proxy.clone().unwrap_or_default());
    let saved_mode = saved_cfg
        .execution_policy
        .as_deref()
        .map(policy::ExecutionMode::from_str_lossy)
        .unwrap_or(policy::ExecutionMode::Ask);
    policy::set_global_read_only(saved_mode == policy::ExecutionMode::ReadOnly);
    // Preserve legacy accounts non-destructively & mark any in-flight tasks from previous crash for safe resumption
    let _ = accounts::bootstrap_legacy_accounts_sync();
    let _ = continuity::mark_active_tasks_interrupted_on_startup();
    let state = AppState {
        workspace: Mutex::new(None),
        http: RwLock::new(api::build_client()),
        execution_policy: Mutex::new(saved_mode),
    };
    tauri::Builder::default()
        .manage(state)
        .setup(|app| {
            #[cfg(target_os = "macos")]
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.set_title_bar_style(tauri::TitleBarStyle::Overlay);
                let _ = win.set_title("");
            }
            #[cfg(target_os = "windows")]
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.set_decorations(false);
                let _ = win.set_shadow(true);
            }
            if config::load_config().lan_bridge_enabled == Some(true) {
                lan_relay::spawn_lan_relay();
            }
            let sd_http = app
                .state::<AppState>()
                .http
                .read()
                .map(|g| g.clone())
                .unwrap_or_else(|_| api::build_client());
            skydive::start_ipc_watcher(app.handle().clone(), sd_http);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_env_info,
            get_key_status,
            save_api_key,
            save_google_oauth_config,
            import_google_credentials_json,
            get_google_account,
            start_google_oauth,
            cancel_google_oauth,
            refresh_google_session,
            sign_out_google,
            open_auth_in_browser,
            detect_local_auth_sessions,
            check_auth_session,
            start_cli_browser_login,
            cancel_cli_browser_login,
            get_cli_login_url,
            logout_cli_provider,
            save_google_cloud_project,
            fetch_available_models,
            get_app_version_info,
            upgrade_app_from_zip,
            check_desktop_permissions,
            open_permission_settings,
            capture_screen,
            abort_desktop_agent,
            get_system_metrics,
            list_workspace_files,
            read_workspace_file,
            open_in_terminal,
            create_checkpoint,
            list_checkpoints,
            restore_checkpoint,
            send_desktop_notification,
            prism_hub_request,
            prism_collect_local_sessions,
            skydive_start,
            skydive_stop,
            skydive_status,
            skydive_save_settings,
            skydive_launch_app,
            win_minimize,
            win_toggle_maximize,
            win_close,
            win_start_dragging,
            sandbox_status,
            sandbox_start,
            sandbox_exec,
            sandbox_stop,
            bridge_status,
            bridge_start,
            bridge_stop,
            bridge_regenerate_token,
            bridge_sync_desktop_chats,
            open_folder,
            set_workspace,
            write_file,
            run_shell,
            optimize_prompt,
            ask_model,
            warm_agy_session,
            cancel_model_request,
            fetch_live_quotas,
            ask_model_vision,
            get_execution_policy,
            set_execution_policy,
            check_action_policy,
            execute_approved_action,
            check_dependencies,
            install_dependency,
            read_media_file,
            reveal_path,
            open_local_file,
            save_file_copy,
            save_file_to_downloads,
            read_local_text_preview,
            open_external_url,
            stat_local_files,
            get_proxy_config,
            set_proxy_config,
            test_proxy_config,
            check_dot_availability,
            load_dot_state,
            save_dot_state,
            dot_tts_openai,
            dot_transcribe_audio,
            detect_dot_name,
            plugins_list,
            plugins_install,
            plugins_toggle,
            plugins_remove,
            plugins_run_tool,
            plugins_auto_import,
            list_work_sessions,
            read_work_session,
            delete_work_session,
            delete_all_work_sessions,
            editor_detect_env,
            editor_run_code,
            editor_install_packages,
            editor_stop_process,
            probe_openai_model,
            accounts_list,
            accounts_add,
            accounts_update,
            accounts_remove,
            accounts_set_active,
            accounts_reorder,
            accounts_check_health,
            accounts_reconnect,
            accounts_get_routing_config,
            accounts_set_routing_config,
            router_resolve_route,
            router_get_status,
            continuity_create_or_update,
            continuity_get,
            continuity_list,
            continuity_record_operation,
            continuity_build_handoff,
            continuity_complete,
            continuity_delete,
            workspace_capture_state,
            workspace_get_state,
            workspace_git_status,
            workspace_create_snapshot,
            workspace_restore_snapshot,
            memory_get_state,
            memory_update_config,
            memory_add_item,
            memory_edit_item,
            memory_delete_item,
            memory_retrieve_context,
            memory_consolidate_turn,
            memory_export,
            memory_clear,
            services_catalog,
            services_list_accounts,
            services_save_oauth_app,
            services_start_oauth,
            services_connect_token,
            services_validate_account,
            services_refresh_account,
            services_disconnect_account,
            services_set_permissions,
            services_execute_tool,
            tools_registry_list,
            tools_select_for_request,
            tools_execute,
            mcp_discover_tools,
            mcp_call_tool
        ])
        .build(tauri::generate_context!())
        .expect("Ошибка сборки Prism Black RU")
        .run(|_app, event| {
            if let tauri::RunEvent::Exit = event {
                api::cancel_active_request();
                agy_session::kill_session_sync();
                code_runner::stop_editor_process(None);
                let _ = bridge::bridge_stop();
            }
        });
}

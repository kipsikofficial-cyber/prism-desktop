// Prism Black RU — независимое настольное приложение на Rust (Tauri v2) для macOS и Windows.
// Не является модификацией Google Antigravity и не связано с Google LLC, OpenAI или Anthropic.
mod actions;
mod agy_session;
mod api;
mod code_runner;
mod config;
mod deps;
mod desktop_control;
mod dot;
mod media;
mod models;
mod oauth;
mod updater;
mod policy;
mod prompter;
mod quotas;
mod bridge;
mod sandbox;
mod system_ops;
mod work_sessions;

use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Mutex, RwLock};
#[cfg(target_os = "macos")]
use tauri::Manager;
use tauri::State;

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
    Ok(models::discover_all_models(&http, ws.as_deref(), force).await)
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
    Ok(oauth::check_all_cli_auth_sessions().await)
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
    let folder = handle.path().to_path_buf();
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

#[tauri::command]
async fn ask_model(app: tauri::AppHandle, payload: AskModelPayload, state: State<'_, AppState>) -> Result<Value, String> {
    policy::set_global_read_only(current_policy(&state) == policy::ExecutionMode::ReadOnly);
    api::set_active_stall_timeout_secs(payload.stall_timeout_secs);
    let ws = state.workspace.lock().ok().and_then(|g| g.clone());
    let req_id = payload.req_id.as_deref().unwrap_or("");
    let safe_model = api::sanitize_model(&payload.model);
    let safe_effort = api::sanitize_effort(payload.effort.as_deref());
    let is_agy = payload.provider == "gemini"
        && (payload.engine.as_deref() == Some("agy")
            || (payload.engine.as_deref() != Some("api")
                && payload.engine.as_deref() != Some("gemini")
                && oauth::find_cli_binary("agy").is_some()));
    let is_orch = safe_model.to_ascii_lowercase().contains("orchestrator");

    if is_agy && !is_orch {
        match agy_session::send_turn(
            &app,
            req_id,
            &safe_model,
            safe_effort,
            &payload.system,
            &payload.prompt,
            payload.conversation_id.as_deref(),
            ws.as_deref(),
            payload.timeout_secs,
            payload.stall_timeout_secs,
            payload.reset_session.unwrap_or(false),
        )
        .await
        {
            Ok(out) => {
                oauth::record_gemini_runtime_hint(None);
                return Ok(json!({
                    "text": out.text,
                    "thought": out.thought,
                    "conversation_id": out.conversation_id,
                    "streamed": out.streamed,
                    "mode": "agy-stream"
                }));
            }
            Err(agy_session::AgyTurnError::Cancelled(msg)) => return Err(msg),
            Err(agy_session::AgyTurnError::Fatal(msg)) => return Err(msg),
            Err(agy_session::AgyTurnError::Fallback(_)) => {}
        }
    }

    let fb_sys = payload.fallback_system.as_deref().unwrap_or(&payload.system);
    let fb_prompt = payload.fallback_prompt.as_deref().unwrap_or(&payload.prompt);
    let http = current_http(&state);
    let (text, streamed, thought) = api::call_provider_streaming(
        &app,
        req_id,
        &http,
        &payload.provider,
        &payload.model,
        fb_sys,
        fb_prompt,
        ws.as_deref(),
        payload.effort.as_deref(),
        payload.engine.as_deref(),
        if is_agy { payload.conversation_id.as_deref() } else { None },
        payload.timeout_secs,
        payload.stall_timeout_secs,
    )
    .await?;
    if payload.provider.trim().eq_ignore_ascii_case("openai") {
        let used_model = api::sanitize_model(&payload.model);
        if !used_model.is_empty() && !used_model.eq_ignore_ascii_case("codex-default") {
            models::remember_verified_codex_extra(&used_model);
        }
    }
    Ok(json!({
        "text": text,
        "streamed": streamed,
        "thought": thought,
        "conversation_id": payload.conversation_id
    }))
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
    Ok(quotas::fetch_all_quotas(&http, force).await)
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
            let _ = app;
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
            open_folder,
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
            list_work_sessions,
            read_work_session,
            delete_work_session,
            delete_all_work_sessions,
            editor_detect_env,
            editor_run_code,
            editor_install_packages,
            editor_stop_process,
            probe_openai_model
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

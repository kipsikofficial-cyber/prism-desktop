// Prism Black RU — независимое настольное приложение на Rust (Tauri v2) для macOS и Windows.
// Не является модификацией Google Antigravity и не связано с Google LLC, OpenAI или Anthropic.
mod actions;
mod agy_session;
mod api;
mod config;
mod deps;
mod desktop_control;
mod media;
mod models;
mod oauth;
mod updater;
mod policy;
mod prompter;
mod quotas;
mod system_ops;

use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Mutex;
#[cfg(target_os = "macos")]
use tauri::Manager;
use tauri::State;

pub struct AppState {
    pub workspace: Mutex<Option<PathBuf>>,
    pub http: Client,
    pub execution_policy: Mutex<policy::ExecutionMode>,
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
    oauth::start_google_oauth(&state.http).await
}

#[tauri::command]
fn cancel_google_oauth(_payload: Option<Value>) -> Value {
    oauth::cancel_google_oauth()
}

#[tauri::command]
async fn refresh_google_session(_payload: Option<Value>, state: State<'_, AppState>) -> Result<Value, String> {
    oauth::refresh_google_session(&state.http).await
}

#[tauri::command]
async fn sign_out_google(_payload: Option<Value>, state: State<'_, AppState>) -> Result<Value, String> {
    oauth::sign_out_google(&state.http).await
}

#[tauri::command]
async fn fetch_available_models(payload: Option<RefreshModelsPayload>, state: State<'_, AppState>) -> Result<Value, String> {
    let force = payload.is_some_and(|p| p.force);
    let ws = state.workspace.lock().ok().and_then(|g| g.clone());
    Ok(models::discover_all_models(&state.http, ws.as_deref(), force).await)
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
    oauth::logout_cli_provider(&prov, &state.http).await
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
    let res = actions::execute_action_with_mode(mode, &state.http, "write_file", &payload.path, &payload.content, ws.as_deref(), false).await?;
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
    let res = prompter::optimize(
        &state.http,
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
    let (text, streamed) = api::call_provider_streaming(
        &app,
        req_id,
        &state.http,
        &payload.provider,
        &payload.model,
        fb_sys,
        fb_prompt,
        ws.as_deref(),
        payload.effort.as_deref(),
        payload.engine.as_deref(),
        if is_agy { payload.conversation_id.as_deref() } else { None },
        payload.timeout_secs,
    )
    .await?;
    Ok(json!({
        "text": text,
        "streamed": streamed,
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
fn cancel_model_request(_payload: Option<Value>) -> Value {
    api::cancel_active_request()
}

#[tauri::command]
async fn fetch_live_quotas(payload: Option<RefreshModelsPayload>, state: State<'_, AppState>) -> Result<Value, String> {
    let force = payload.map(|p| p.force).unwrap_or(false);
    Ok(quotas::fetch_all_quotas(&state.http, force).await)
}

#[tauri::command]
async fn ask_model_vision(payload: AskModelVisionPayload, state: State<'_, AppState>) -> Result<Value, String> {
    let img = if payload.image_base64.trim().is_empty() {
        None
    } else {
        Some(payload.image_base64.trim())
    };
    let text = api::call_provider_with_image(
        &state.http,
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
    actions::execute_action_with_mode(mode, &state.http, &payload.kind, &payload.target, &payload.content, ws.as_deref(), payload.allow_home).await
}

#[derive(Deserialize)]
struct DepInstallPayload {
    id: String,
}

#[derive(Deserialize)]
struct MediaPathPayload {
    path: String,
}

#[tauri::command]
async fn check_dependencies(_payload: Option<Value>) -> Result<Value, String> {
    Ok(deps::check_dependencies().await)
}

#[tauri::command]
async fn install_dependency(payload: DepInstallPayload, state: State<'_, AppState>) -> Result<Value, String> {
    ensure_not_read_only(&state, "install_dependency")?;
    deps::install_dependency(&state.http, &payload.id).await
}

#[tauri::command]
async fn read_media_file(payload: MediaPathPayload, state: State<'_, AppState>) -> Result<Value, String> {
    let ws = state.workspace.lock().ok().and_then(|g| g.clone());
    tokio::task::spawn_blocking(move || media::read_local_media(&payload.path, ws.as_deref()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn reveal_path(payload: MediaPathPayload, state: State<'_, AppState>) -> Result<Value, String> {
    ensure_not_read_only(&state, "reveal_path")?;
    let ws = state.workspace.lock().ok().and_then(|g| g.clone());
    let safe = policy::resolve_safe_path(&payload.path, ws.as_deref(), true)?;
    media::reveal_in_os(&safe.to_string_lossy(), ws.as_deref())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let saved_mode = config::load_config()
        .execution_policy
        .as_deref()
        .map(policy::ExecutionMode::from_str_lossy)
        .unwrap_or(policy::ExecutionMode::Auto);
    let state = AppState {
        workspace: Mutex::new(None),
        http: api::build_client(),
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
            reveal_path
        ])
        .build(tauri::generate_context!())
        .expect("Ошибка сборки Prism Black RU")
        .run(|_app, event| {
            if let tauri::RunEvent::Exit = event {
                api::cancel_active_request();
                agy_session::kill_session_sync();
            }
        });
}

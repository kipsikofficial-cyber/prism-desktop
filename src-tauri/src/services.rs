// Prism 7.0 — External Services & Official OAuth 2.0 + PKCE Integrations.
// Supports multiple independent accounts per service across:
// Gmail, Google Drive, Google Calendar, Google Docs, Google Sheets,
// GitHub, Notion, Slack, Outlook, OneDrive, and Dropbox.
// Strict honesty invariant: a service account is NEVER marked connected unless its
// credentials/tokens have been genuinely validated against the provider's official API.
use crate::config::{load_config, now_unix_secs, prism_data_dir, read_json_file, write_secure_json};
use crate::oauth;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize)]
pub struct ServiceDescriptor {
    pub id: &'static str,
    pub name: &'static str,
    pub family: &'static str, // "google" | "microsoft" | "github" | "notion" | "slack" | "dropbox"
    pub category: &'static str,
    pub supports_oauth: bool,
    pub supports_token: bool,
    pub requires_app_registration: bool,
    pub default_scopes: &'static str,
    pub setup_hint: &'static str,
    pub tools: &'static [&'static str],
}

pub const SUPPORTED_SERVICES: &[ServiceDescriptor] = &[
    ServiceDescriptor {
        id: "gmail",
        name: "Gmail",
        family: "google",
        category: "mail",
        supports_oauth: true,
        supports_token: false,
        requires_app_registration: true,
        default_scopes: "openid email profile https://www.googleapis.com/auth/gmail.readonly https://www.googleapis.com/auth/gmail.send",
        setup_hint: "Использует Google OAuth Client ID (Desktop/Web) из Google Cloud Console с включённым Gmail API.",
        tools: &["gmail_list_messages", "gmail_get_message", "gmail_search", "gmail_send_message"],
    },
    ServiceDescriptor {
        id: "google_drive",
        name: "Google Drive",
        family: "google",
        category: "storage",
        supports_oauth: true,
        supports_token: false,
        requires_app_registration: true,
        default_scopes: "openid email profile https://www.googleapis.com/auth/drive.readonly",
        setup_hint: "Использует Google OAuth Client ID с включённым Google Drive API.",
        tools: &["drive_list_files", "drive_search_files", "drive_read_text_file"],
    },
    ServiceDescriptor {
        id: "google_calendar",
        name: "Google Calendar",
        family: "google",
        category: "calendar",
        supports_oauth: true,
        supports_token: false,
        requires_app_registration: true,
        default_scopes: "openid email profile https://www.googleapis.com/auth/calendar.readonly https://www.googleapis.com/auth/calendar.events",
        setup_hint: "Использует Google OAuth Client ID с включённым Google Calendar API.",
        tools: &["gcal_list_events", "gcal_create_event", "gcal_list_calendars"],
    },
    ServiceDescriptor {
        id: "google_docs",
        name: "Google Docs",
        family: "google",
        category: "docs",
        supports_oauth: true,
        supports_token: false,
        requires_app_registration: true,
        default_scopes: "openid email profile https://www.googleapis.com/auth/documents https://www.googleapis.com/auth/drive.file",
        setup_hint: "Использует Google OAuth Client ID с включённым Google Docs API.",
        tools: &["gdocs_get_document", "gdocs_create_document"],
    },
    ServiceDescriptor {
        id: "google_sheets",
        name: "Google Sheets",
        family: "google",
        category: "docs",
        supports_oauth: true,
        supports_token: false,
        requires_app_registration: true,
        default_scopes: "openid email profile https://www.googleapis.com/auth/spreadsheets",
        setup_hint: "Использует Google OAuth Client ID с включённым Google Sheets API.",
        tools: &["gsheets_get_values", "gsheets_append_values"],
    },
    ServiceDescriptor {
        id: "github",
        name: "GitHub",
        family: "github",
        category: "dev",
        supports_oauth: true,
        supports_token: true,
        requires_app_registration: false,
        default_scopes: "read:user repo",
        setup_hint: "Поддерживает официальный Personal Access Token (ghp_/github_pat_) или GitHub OAuth App (Client ID + Secret).",
        tools: &["github_list_repos", "github_list_issues", "github_get_issue", "github_create_issue", "github_list_prs", "github_search_code"],
    },
    ServiceDescriptor {
        id: "notion",
        name: "Notion",
        family: "notion",
        category: "knowledge",
        supports_oauth: true,
        supports_token: true,
        requires_app_registration: false,
        default_scopes: "",
        setup_hint: "Поддерживает Notion Internal Integration Token (ntn_/secret_) или публичный Notion OAuth Client ID + Secret.",
        tools: &["notion_search", "notion_get_page", "notion_query_database", "notion_create_page"],
    },
    ServiceDescriptor {
        id: "slack",
        name: "Slack",
        family: "slack",
        category: "messaging",
        supports_oauth: true,
        supports_token: true,
        requires_app_registration: false,
        default_scopes: "channels:read channels:history chat:write users:read",
        setup_hint: "Поддерживает Slack Bot/User OAuth Token (xoxb-/xoxp-) или Slack App OAuth v2 Client ID + Secret.",
        tools: &["slack_list_channels", "slack_read_channel", "slack_post_message"],
    },
    ServiceDescriptor {
        id: "outlook",
        name: "Outlook",
        family: "microsoft",
        category: "mail",
        supports_oauth: true,
        supports_token: false,
        requires_app_registration: true,
        default_scopes: "openid email profile offline_access User.Read Mail.Read Mail.Send Calendars.Read",
        setup_hint: "Требует Azure / Microsoft Entra App Registration (Public client / Loopback redirect http://127.0.0.1).",
        tools: &["outlook_list_messages", "outlook_get_message", "outlook_send_message", "outlook_list_events"],
    },
    ServiceDescriptor {
        id: "onedrive",
        name: "OneDrive",
        family: "microsoft",
        category: "storage",
        supports_oauth: true,
        supports_token: false,
        requires_app_registration: true,
        default_scopes: "openid email profile offline_access User.Read Files.Read",
        setup_hint: "Использует Microsoft Entra App Registration с разрешением Microsoft Graph Files.Read.",
        tools: &["onedrive_list_files", "onedrive_search_files", "onedrive_read_text_file"],
    },
    ServiceDescriptor {
        id: "dropbox",
        name: "Dropbox",
        family: "dropbox",
        category: "storage",
        supports_oauth: true,
        supports_token: true,
        requires_app_registration: true,
        default_scopes: "account_info.read files.metadata.read files.content.read",
        setup_hint: "Требует Dropbox App Key (OAuth 2.0 + PKCE с token_access_type=offline) или сгенерированный access token.",
        tools: &["dropbox_list_folder", "dropbox_search", "dropbox_read_text_file"],
    },
];

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ServiceOAuthAppConfig {
    pub client_id: String,
    #[serde(default)]
    pub has_secret: bool,
    #[serde(default)]
    pub tenant_id: Option<String>, // Optional for Microsoft Entra (default "common")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServicePermissions {
    #[serde(default = "default_true")]
    pub allow_read: bool,
    #[serde(default)]
    pub allow_write: bool,
    #[serde(default = "default_true")]
    pub enabled_in_personal: bool,
    #[serde(default = "default_true")]
    pub enabled_in_work: bool,
    #[serde(default = "default_true")]
    pub enabled_in_dot: bool,
}

impl Default for ServicePermissions {
    fn default() -> Self {
        Self {
            allow_read: true,
            allow_write: false,
            enabled_in_personal: true,
            enabled_in_work: true,
            enabled_in_dot: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceAccount {
    pub id: String,
    pub service: String,
    pub family: String,
    pub auth_type: String, // "oauth2" | "token"
    pub display_name: String,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub external_user_id: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
    /// ONLY true after live API verification succeeded!
    #[serde(default)]
    pub validated: bool,
    /// "connected" | "expired" | "error" | "disconnected"
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub validated_at: Option<u64>,
    #[serde(default)]
    pub expires_at: Option<u64>,
    #[serde(default)]
    pub has_refresh_token: bool,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub permissions: ServicePermissions,
    pub created_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ServiceStore {
    #[serde(default)]
    pub version: u32,
    /// Keyed by family ("google", "microsoft", "github", "notion", "slack", "dropbox")
    #[serde(default)]
    pub oauth_apps: HashMap<String, ServiceOAuthAppConfig>,
    #[serde(default)]
    pub accounts: Vec<ServiceAccount>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct ServiceSecretEntry {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct ServiceSecretsStore {
    #[serde(default)]
    oauth_client_secrets: HashMap<String, String>,
    #[serde(default)]
    account_tokens: HashMap<String, ServiceSecretEntry>,
}

fn default_true() -> bool {
    true
}

fn svc_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn store_path() -> Result<PathBuf, String> {
    Ok(prism_data_dir()?.join("services.json"))
}

fn secrets_path() -> Result<PathBuf, String> {
    Ok(prism_data_dir()?.join("services_secrets.json"))
}

fn load_store_unlocked() -> ServiceStore {
    let Ok(path) = store_path() else {
        return ServiceStore::default();
    };
    let mut st = read_json_file::<ServiceStore>(&path).unwrap_or_default();
    if st.version == 0 {
        st.version = 1;
    }
    st
}

fn save_store_unlocked(st: &ServiceStore) -> Result<(), String> {
    write_secure_json(&store_path()?, st)
}

fn load_secrets_unlocked() -> ServiceSecretsStore {
    let Ok(path) = secrets_path() else {
        return ServiceSecretsStore::default();
    };
    read_json_file::<ServiceSecretsStore>(&path).unwrap_or_default()
}

fn save_secrets_unlocked(sec: &ServiceSecretsStore) -> Result<(), String> {
    write_secure_json(&secrets_path()?, sec)
}

pub fn find_descriptor(service_id: &str) -> Option<&'static ServiceDescriptor> {
    let low = service_id.trim().to_ascii_lowercase();
    SUPPORTED_SERVICES.iter().find(|d| d.id == low)
}

pub fn catalog_json() -> Value {
    let store = load_store_unlocked();
    let cfg = load_config();
    let has_google_cid = store
        .oauth_apps
        .get("google")
        .map(|a| !a.client_id.trim().is_empty())
        .unwrap_or(false)
        || cfg
            .google_client_id
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);

    let items: Vec<Value> = SUPPORTED_SERVICES
        .iter()
        .map(|d| {
            let oauth_configured = if d.family == "google" {
                has_google_cid
            } else {
                store
                    .oauth_apps
                    .get(d.family)
                    .map(|a| !a.client_id.trim().is_empty())
                    .unwrap_or(false)
            };
            let connected_count = store
                .accounts
                .iter()
                .filter(|a| a.service == d.id && a.validated && a.status == "connected")
                .count();
            json!({
                "id": d.id,
                "name": d.name,
                "family": d.family,
                "category": d.category,
                "supports_oauth": d.supports_oauth,
                "supports_token": d.supports_token,
                "requires_app_registration": d.requires_app_registration,
                "oauth_configured": oauth_configured,
                "default_scopes": d.default_scopes,
                "setup_hint": d.setup_hint,
                "tools": d.tools,
                "connected_accounts": connected_count
            })
        })
        .collect();
    json!({
        "services": items,
        "oauth_apps": store.oauth_apps
    })
}

pub fn list_service_accounts() -> Value {
    let store = load_store_unlocked();
    let now = now_unix_secs();
    let accounts: Vec<Value> = store
        .accounts
        .iter()
        .map(|a| {
            let expired = a.expires_at.map(|e| e <= now + 60).unwrap_or(false);
            let effective_status = if !a.validated {
                "disconnected"
            } else if expired && !a.has_refresh_token {
                "expired"
            } else {
                a.status.as_str()
            };
            json!({
                "id": a.id,
                "service": a.service,
                "family": a.family,
                "auth_type": a.auth_type,
                "display_name": a.display_name,
                "email": a.email,
                "external_user_id": a.external_user_id,
                "scopes": a.scopes,
                "validated": a.validated,
                "status": effective_status,
                "validated_at": a.validated_at,
                "expires_at": a.expires_at,
                "has_refresh_token": a.has_refresh_token,
                "last_error": a.last_error,
                "permissions": a.permissions,
                "created_at": a.created_at
            })
        })
        .collect();
    json!({
        "accounts": accounts,
        "oauth_apps": store.oauth_apps
    })
}

pub fn save_oauth_app(
    family: &str,
    client_id: &str,
    client_secret: Option<&str>,
    tenant_id: Option<&str>,
) -> Result<Value, String> {
    let fam = family.trim().to_ascii_lowercase();
    if !matches!(fam.as_str(), "google" | "microsoft" | "github" | "notion" | "slack" | "dropbox") {
        return Err(format!("Неподдерживаемое OAuth-семейство: {}", family));
    }
    let cid = client_id.trim();
    if cid.is_empty() || cid.len() > 256 || cid.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("Некорректный OAuth Client ID".to_string());
    }

    let _guard = svc_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut store = load_store_unlocked();
    let mut secrets = load_secrets_unlocked();

    if let Some(sec) = client_secret.map(str::trim).filter(|s| !s.is_empty()) {
        secrets.oauth_client_secrets.insert(fam.clone(), sec.to_string());
        save_secrets_unlocked(&secrets)?;
    }

    let has_secret = secrets.oauth_client_secrets.contains_key(&fam);
    store.oauth_apps.insert(
        fam.clone(),
        ServiceOAuthAppConfig {
            client_id: cid.to_string(),
            has_secret,
            tenant_id: tenant_id.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
        },
    );
    save_store_unlocked(&store)?;
    Ok(json!({ "ok": true, "family": fam, "has_secret": has_secret }))
}

fn resolve_oauth_app_creds(family: &str) -> Result<(String, Option<String>, String), String> {
    let store = load_store_unlocked();
    let secrets = load_secrets_unlocked();
    if let Some(app) = store.oauth_apps.get(family) {
        if !app.client_id.trim().is_empty() {
            return Ok((
                app.client_id.clone(),
                secrets.oauth_client_secrets.get(family).cloned(),
                app.tenant_id.clone().unwrap_or_else(|| "common".to_string()),
            ));
        }
    }
    // Reuse existing Google OAuth client credentials from config.json seamlessly!
    if family == "google" {
        let cfg = load_config();
        if let Some(cid) = cfg.google_client_id.filter(|s| !s.trim().is_empty()) {
            return Ok((cid, cfg.google_client_secret, "common".to_string()));
        }
        if let Ok(env_id) = std::env::var("PRISM_GOOGLE_CLIENT_ID") {
            if !env_id.trim().is_empty() {
                return Ok((
                    env_id.trim().to_string(),
                    std::env::var("PRISM_GOOGLE_CLIENT_SECRET").ok(),
                    "common".to_string(),
                ));
            }
        }
    }
    Err(format!(
        "Для OAuth {} необходимо указать Client ID (и Client Secret при необходимости) в настройках интеграций.",
        family
    ))
}

struct OAuthEndpoints {
    auth_url: String,
    token_url: String,
    uses_pkce: bool,
    extra_auth_params: Vec<(&'static str, &'static str)>,
}

fn oauth_endpoints_for_family(family: &str, tenant: &str) -> Result<OAuthEndpoints, String> {
    match family {
        "google" => Ok(OAuthEndpoints {
            auth_url: "https://accounts.google.com/o/oauth2/v2/auth".to_string(),
            token_url: "https://oauth2.googleapis.com/token".to_string(),
            uses_pkce: true,
            extra_auth_params: vec![("access_type", "offline"), ("prompt", "consent select_account")],
        }),
        "microsoft" => Ok(OAuthEndpoints {
            auth_url: format!("https://login.microsoftonline.com/{}/oauth2/v2.0/authorize", tenant),
            token_url: format!("https://login.microsoftonline.com/{}/oauth2/v2.0/token", tenant),
            uses_pkce: true,
            extra_auth_params: vec![("prompt", "select_account")],
        }),
        "dropbox" => Ok(OAuthEndpoints {
            auth_url: "https://www.dropbox.com/oauth2/authorize".to_string(),
            token_url: "https://api.dropboxapi.com/oauth2/token".to_string(),
            uses_pkce: true,
            extra_auth_params: vec![("token_access_type", "offline")],
        }),
        "github" => Ok(OAuthEndpoints {
            auth_url: "https://github.com/login/oauth/authorize".to_string(),
            token_url: "https://github.com/login/oauth/access_token".to_string(),
            uses_pkce: true,
            extra_auth_params: vec![],
        }),
        "notion" => Ok(OAuthEndpoints {
            auth_url: "https://api.notion.com/v1/oauth/authorize".to_string(),
            token_url: "https://api.notion.com/v1/oauth/token".to_string(),
            uses_pkce: false,
            extra_auth_params: vec![("owner", "user")],
        }),
        "slack" => Ok(OAuthEndpoints {
            auth_url: "https://slack.com/oauth/v2/authorize".to_string(),
            token_url: "https://slack.com/api/oauth.v2.access".to_string(),
            uses_pkce: false,
            extra_auth_params: vec![],
        }),
        _ => Err(format!("OAuth не поддерживается для {}", family)),
    }
}

/// Pure helper that builds an RFC 7636 PKCE + state authorization URL (unit-tested!).
pub fn build_service_authorize_url(
    family: &str,
    tenant: &str,
    client_id: &str,
    redirect_uri: &str,
    scopes: &str,
    state: &str,
    code_verifier: &str,
) -> Result<String, String> {
    let ep = oauth_endpoints_for_family(family, tenant)?;
    let mut params: Vec<(String, String)> = vec![
        ("client_id".into(), client_id.into()),
        ("redirect_uri".into(), redirect_uri.into()),
        ("response_type".into(), "code".into()),
        ("state".into(), state.into()),
    ];
    if !scopes.trim().is_empty() {
        params.push(("scope".into(), scopes.trim().to_string()));
    }
    if ep.uses_pkce {
        let challenge = oauth::b64url_encode(&oauth::sha256(code_verifier.as_bytes()));
        params.push(("code_challenge".into(), challenge));
        params.push(("code_challenge_method".into(), "S256".into()));
    }
    for (k, v) in ep.extra_auth_params {
        params.push((k.into(), v.into()));
    }
    let query: String = params
        .iter()
        .map(|(k, v)| format!("{}={}", oauth::percent_encode(k), oauth::percent_encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    Ok(format!("{}?{}", ep.auth_url, query))
}

fn wait_loopback_oauth_code(listener: TcpListener, expected_state: &str, timeout: Duration) -> Result<String, String> {
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + timeout;
    loop {
        if Instant::now() > deadline {
            return Err("Истекло время ожидания ответа OAuth в браузере".to_string());
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let path = first_line.split_whitespace().nth(1).unwrap_or("");
                let query = path.split_once('?').map(|x| x.1).unwrap_or("");
                let mut code = None;
                let mut state = None;
                let mut err = None;
                for pair in query.split('&') {
                    if let Some((k, v)) = pair.split_once('=') {
                        let dk = oauth::percent_decode(k);
                        let dv = oauth::percent_decode(v);
                        match dk.as_str() {
                            "code" => code = Some(dv),
                            "state" => state = Some(dv),
                            "error" => err = Some(dv),
                            _ => {}
                        }
                    }
                }
                let ok_html = oauth::callback_html(
                    err.is_none() && code.is_some(),
                    if err.is_none() && code.is_some() { "Подключение завершено" } else { "Ошибка авторизации" },
                    if err.is_none() && code.is_some() { "Можете вернуться в Prism Black." } else { "Попробуйте повторить вход в Prism Black." },
                );
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    ok_html.len(),
                    ok_html
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();

                if let Some(e) = err {
                    return Err(format!("Сервис отклонил OAuth-авторизацию: {}", e));
                }
                let got_state = state.unwrap_or_default();
                if !oauth::ct_eq(&got_state, expected_state) {
                    return Err("Несовпадение параметра OAuth state (защита от CSRF)".to_string());
                }
                return code.filter(|c| !c.is_empty()).ok_or_else(|| "OAuth-код не получен".to_string());
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(90));
            }
            Err(e) => return Err(format!("Ошибка loopback OAuth-сервера: {}", e)),
        }
    }
}

/// Validates a token against the real official service API and returns `(display_name, email, external_user_id)`.
async fn validate_token_live(
    http: &Client,
    family: &str,
    access_token: &str,
) -> Result<(String, Option<String>, Option<String>), String> {
    let timeout = Duration::from_secs(12);
    match family {
        "google" => {
            let resp = http
                .get("https://openidconnect.googleapis.com/v1/userinfo")
                .bearer_auth(access_token)
                .timeout(timeout)
                .send()
                .await
                .map_err(|e| format!("Сетевая ошибка проверки Google: {}", e))?;
            if !resp.status().is_success() {
                return Err(format!("Google отклонил токен (HTTP {})", resp.status().as_u16()));
            }
            let body = resp.json::<Value>().await.map_err(|e| e.to_string())?;
            let email = body.get("email").and_then(|v| v.as_str()).map(str::to_string);
            let name = body
                .get("name")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .or_else(|| email.clone())
                .unwrap_or_else(|| "Google Account".to_string());
            let sub = body.get("sub").and_then(|v| v.as_str()).map(str::to_string);
            Ok((name, email, sub))
        }
        "github" => {
            let resp = http
                .get("https://api.github.com/user")
                .bearer_auth(access_token)
                .header("User-Agent", "Prism-Black-RU/7.0")
                .header("Accept", "application/vnd.github+json")
                .timeout(timeout)
                .send()
                .await
                .map_err(|e| format!("Сетевая ошибка проверки GitHub: {}", e))?;
            if !resp.status().is_success() {
                return Err(format!("GitHub отклонил токен (HTTP {})", resp.status().as_u16()));
            }
            let body = resp.json::<Value>().await.map_err(|e| e.to_string())?;
            let login = body.get("login").and_then(|v| v.as_str()).unwrap_or("GitHub User");
            let name = body.get("name").and_then(|v| v.as_str()).unwrap_or(login).to_string();
            let email = body.get("email").and_then(|v| v.as_str()).map(str::to_string);
            let uid = body.get("id").map(|v| v.to_string());
            Ok((name, email, uid))
        }
        "notion" => {
            let resp = http
                .get("https://api.notion.com/v1/users/me")
                .bearer_auth(access_token)
                .header("Notion-Version", "2022-06-28")
                .timeout(timeout)
                .send()
                .await
                .map_err(|e| format!("Сетевая ошибка проверки Notion: {}", e))?;
            if !resp.status().is_success() {
                return Err(format!("Notion отклонил токен (HTTP {})", resp.status().as_u16()));
            }
            let body = resp.json::<Value>().await.map_err(|e| e.to_string())?;
            let name = body.get("name").and_then(|v| v.as_str()).unwrap_or("Notion Workspace").to_string();
            let email = body.pointer("/person/email").and_then(|v| v.as_str()).map(str::to_string);
            let uid = body.get("id").and_then(|v| v.as_str()).map(str::to_string);
            Ok((name, email, uid))
        }
        "slack" => {
            let resp = http
                .post("https://slack.com/api/auth.test")
                .bearer_auth(access_token)
                .timeout(timeout)
                .send()
                .await
                .map_err(|e| format!("Сетевая ошибка проверки Slack: {}", e))?;
            let body = resp.json::<Value>().await.map_err(|e| e.to_string())?;
            if !body.get("ok").and_then(|b| b.as_bool()).unwrap_or(false) {
                let err = body.get("error").and_then(|s| s.as_str()).unwrap_or("invalid_auth");
                return Err(format!("Slack отклонил токен: {}", err));
            }
            let team = body.get("team").and_then(|v| v.as_str()).unwrap_or("Slack");
            let user = body.get("user").and_then(|v| v.as_str()).unwrap_or("");
            let name = if user.is_empty() { team.to_string() } else { format!("{} ({})", user, team) };
            let uid = body.get("user_id").and_then(|v| v.as_str()).map(str::to_string);
            Ok((name, None, uid))
        }
        "microsoft" => {
            let resp = http
                .get("https://graph.microsoft.com/v1.0/me")
                .bearer_auth(access_token)
                .timeout(timeout)
                .send()
                .await
                .map_err(|e| format!("Сетевая ошибка проверки Microsoft Graph: {}", e))?;
            if !resp.status().is_success() {
                return Err(format!("Microsoft Graph отклонил токен (HTTP {})", resp.status().as_u16()));
            }
            let body = resp.json::<Value>().await.map_err(|e| e.to_string())?;
            let email = body
                .get("mail")
                .or_else(|| body.get("userPrincipalName"))
                .and_then(|v| v.as_str())
                .map(str::to_string);
            let name = body
                .get("displayName")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .or_else(|| email.clone())
                .unwrap_or_else(|| "Microsoft Account".to_string());
            let uid = body.get("id").and_then(|v| v.as_str()).map(str::to_string);
            Ok((name, email, uid))
        }
        "dropbox" => {
            let resp = http
                .post("https://api.dropboxapi.com/2/users/get_current_account")
                .bearer_auth(access_token)
                .timeout(timeout)
                .send()
                .await
                .map_err(|e| format!("Сетевая ошибка проверки Dropbox: {}", e))?;
            if !resp.status().is_success() {
                return Err(format!("Dropbox отклонил токен (HTTP {})", resp.status().as_u16()));
            }
            let body = resp.json::<Value>().await.map_err(|e| e.to_string())?;
            let name = body
                .pointer("/name/display_name")
                .and_then(|v| v.as_str())
                .unwrap_or("Dropbox Account")
                .to_string();
            let email = body.get("email").and_then(|v| v.as_str()).map(str::to_string);
            let uid = body.get("account_id").and_then(|v| v.as_str()).map(str::to_string);
            Ok((name, email, uid))
        }
        _ => Err(format!("Неизвестное семейство сервиса: {}", family)),
    }
}

/// Connects a service via official token (GitHub PAT, Notion Integration Token, Slack Token, Dropbox Token)
/// ONLY saving it as connected after real live API validation succeeds!
pub async fn connect_service_token(
    http: &Client,
    service_id: &str,
    token: &str,
    label: Option<&str>,
    allow_write: bool,
) -> Result<Value, String> {
    let desc = find_descriptor(service_id).ok_or_else(|| format!("Неизвестный сервис: {}", service_id))?;
    if !desc.supports_token {
        return Err(format!("{} требует официальной OAuth 2.0 авторизации", desc.name));
    }
    let clean_tok = token.trim();
    if clean_tok.len() < 8 {
        return Err("Токен слишком короткий".to_string());
    }

    // LIVE validation before storing as connected!
    let (live_name, email, ext_uid) = validate_token_live(http, desc.family, clean_tok).await?;
    let display_name = label
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or(live_name);

    let now = now_unix_secs();
    let rand = oauth::random_urlsafe(6)?;
    let clean: String = rand.chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect();
    let acc_id = format!("svc_{}_{}", desc.id, clean.to_ascii_lowercase());

    let account = ServiceAccount {
        id: acc_id.clone(),
        service: desc.id.to_string(),
        family: desc.family.to_string(),
        auth_type: "token".to_string(),
        display_name,
        email,
        external_user_id: ext_uid,
        scopes: vec![],
        validated: true,
        status: "connected".to_string(),
        validated_at: Some(now),
        expires_at: None,
        has_refresh_token: false,
        last_error: None,
        permissions: ServicePermissions {
            allow_read: true,
            allow_write,
            ..Default::default()
        },
        created_at: now,
    };

    let _guard = svc_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut store = load_store_unlocked();
    let mut secrets = load_secrets_unlocked();
    secrets.account_tokens.insert(
        acc_id,
        ServiceSecretEntry {
            access_token: clean_tok.to_string(),
            refresh_token: None,
        },
    );
    save_secrets_unlocked(&secrets)?;
    store.accounts.push(account.clone());
    save_store_unlocked(&store)?;
    Ok(serde_json::to_value(account).map_err(|e| e.to_string())?)
}

/// Runs full official OAuth 2.0 + PKCE S256 loopback authorization for a service,
/// validates the returned access token live, and persists a new independent service account.
pub async fn start_service_oauth(
    http: &Client,
    service_id: &str,
    custom_scopes: Option<&str>,
    allow_write: bool,
) -> Result<Value, String> {
    let desc = find_descriptor(service_id).ok_or_else(|| format!("Неизвестный сервис: {}", service_id))?;
    if !desc.supports_oauth {
        return Err(format!("OAuth 2.0 не поддерживается для {}", desc.name));
    }
    let (client_id, client_secret, tenant) = resolve_oauth_app_creds(desc.family)?;
    let listener = TcpListener::bind("127.0.0.1:43821")
        .or_else(|_| TcpListener::bind("127.0.0.1:0"))
        .map_err(|e| format!("Не удалось открыть локальный loopback-порт для OAuth: {}", e))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect_uri = format!("http://127.0.0.1:{}/oauth/callback", port);
    let state = oauth::random_urlsafe(24)?;
    let verifier = oauth::random_urlsafe(32)?;
    let scopes = custom_scopes
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(desc.default_scopes);

    let auth_url = build_service_authorize_url(
        desc.family,
        &tenant,
        &client_id,
        &redirect_uri,
        scopes,
        &state,
        &verifier,
    )?;

    oauth::open_system_browser(&auth_url)?;
    let state_clone = state.clone();
    let code = tokio::task::spawn_blocking(move || {
        wait_loopback_oauth_code(listener, &state_clone, Duration::from_secs(180))
    })
    .await
    .map_err(|e| format!("Ошибка ожидания OAuth: {}", e))??;

    // Exchange authorization code for tokens
    let ep = oauth_endpoints_for_family(desc.family, &tenant)?;
    let mut form: Vec<(&str, String)> = vec![
        ("grant_type", "authorization_code".into()),
        ("code", code),
        ("redirect_uri", redirect_uri),
        ("client_id", client_id.clone()),
    ];
    if ep.uses_pkce {
        form.push(("code_verifier", verifier));
    }
    if let Some(sec) = client_secret.as_deref().filter(|s| !s.is_empty()) {
        form.push(("client_secret", sec.to_string()));
    }

    let mut req_builder = http.post(&ep.token_url).timeout(Duration::from_secs(20));
    if desc.family == "github" {
        req_builder = req_builder.header("Accept", "application/json");
    }
    if desc.family == "notion" {
        // Notion requires HTTP Basic Auth with client_id:client_secret and JSON body
        let sec = client_secret
            .as_deref()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Notion OAuth требует Client Secret".to_string())?;
        req_builder = req_builder
            .basic_auth(&client_id, Some(sec))
            .json(&json!({
                "grant_type": "authorization_code",
                "code": form[1].1,
                "redirect_uri": form[2].1
            }));
    } else {
        req_builder = req_builder.form(&form);
    }

    let token_resp = req_builder
        .send()
        .await
        .map_err(|e| format!("Ошибка обмена OAuth-кода на токен: {}", e))?;
    if !token_resp.status().is_success() {
        return Err(format!(
            "Провайдер отклонил обмен OAuth-кода (HTTP {})",
            token_resp.status().as_u16()
        ));
    }
    let body = token_resp.json::<Value>().await.map_err(|e| e.to_string())?;
    let access_token = body
        .get("access_token")
        .or_else(|| body.pointer("/authed_user/access_token"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Токен доступа не найден в ответе OAuth".to_string())?
        .to_string();
    let refresh_token = body
        .get("refresh_token")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let expires_in = body.get("expires_in").and_then(|v| v.as_u64());
    let now = now_unix_secs();
    let expires_at = expires_in.map(|e| now + e);

    // LIVE validation of the newly obtained token before marking connected!
    let (live_name, email, ext_uid) = validate_token_live(http, desc.family, &access_token).await?;

    let rand = oauth::random_urlsafe(6)?;
    let clean: String = rand.chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect();
    let acc_id = format!("svc_{}_{}", desc.id, clean.to_ascii_lowercase());
    let parsed_scopes: Vec<String> = scopes.split_whitespace().map(str::to_string).collect();

    let account = ServiceAccount {
        id: acc_id.clone(),
        service: desc.id.to_string(),
        family: desc.family.to_string(),
        auth_type: "oauth2".to_string(),
        display_name: live_name,
        email,
        external_user_id: ext_uid,
        scopes: parsed_scopes,
        validated: true,
        status: "connected".to_string(),
        validated_at: Some(now),
        expires_at,
        has_refresh_token: refresh_token.is_some(),
        last_error: None,
        permissions: ServicePermissions {
            allow_read: true,
            allow_write,
            ..Default::default()
        },
        created_at: now,
    };

    let _guard = svc_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut store = load_store_unlocked();
    let mut secrets = load_secrets_unlocked();
    secrets.account_tokens.insert(
        acc_id,
        ServiceSecretEntry {
            access_token,
            refresh_token,
        },
    );
    save_secrets_unlocked(&secrets)?;
    store.accounts.push(account.clone());
    save_store_unlocked(&store)?;
    Ok(serde_json::to_value(account).map_err(|e| e.to_string())?)
}

/// Refreshes an OAuth 2.0 service account token using its stored refresh_token.
pub async fn refresh_service_account(http: &Client, account_id: &str) -> Result<Value, String> {
    let (family, refresh_tok) = {
        let store = load_store_unlocked();
        let secrets = load_secrets_unlocked();
        let acc = store
            .accounts
            .iter()
            .find(|a| a.id == account_id)
            .ok_or_else(|| "Аккаунт сервиса не найден".to_string())?;
        let sec = secrets
            .account_tokens
            .get(account_id)
            .ok_or_else(|| "Токены сервиса не найдены".to_string())?;
        let rt = sec
            .refresh_token
            .clone()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Для этого аккаунта нет refresh_token — требуется повторная авторизация".to_string())?;
        (acc.family.clone(), rt)
    };

    let (client_id, client_secret, tenant) = resolve_oauth_app_creds(&family)?;
    let ep = oauth_endpoints_for_family(&family, &tenant)?;
    let mut form: Vec<(&str, String)> = vec![
        ("grant_type", "refresh_token".into()),
        ("refresh_token", refresh_tok.clone()),
        ("client_id", client_id),
    ];
    if let Some(sec) = client_secret.filter(|s| !s.is_empty()) {
        form.push(("client_secret", sec));
    }

    let resp = http
        .post(&ep.token_url)
        .form(&form)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| format!("Сетевая ошибка обновления токена: {}", e))?;
    if !resp.status().is_success() {
        mark_account_error(account_id, &format!("Ошибка обновления токена (HTTP {})", resp.status().as_u16()), "expired");
        return Err(format!("Не удалось обновить OAuth-токен (HTTP {})", resp.status().as_u16()));
    }
    let body = resp.json::<Value>().await.map_err(|e| e.to_string())?;
    let new_access = body
        .get("access_token")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Новый access_token отсутствует в ответе".to_string())?
        .to_string();
    let new_refresh = body
        .get("refresh_token")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or(Some(refresh_tok));
    let now = now_unix_secs();
    let expires_at = body.get("expires_in").and_then(|v| v.as_u64()).map(|e| now + e);

    let _guard = svc_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut store = load_store_unlocked();
    let mut secrets = load_secrets_unlocked();
    secrets.account_tokens.insert(
        account_id.to_string(),
        ServiceSecretEntry {
            access_token: new_access,
            refresh_token: new_refresh,
        },
    );
    save_secrets_unlocked(&secrets)?;
    if let Some(acc) = store.accounts.iter_mut().find(|a| a.id == account_id) {
        acc.expires_at = expires_at;
        acc.validated = true;
        acc.validated_at = Some(now);
        acc.status = "connected".to_string();
        acc.last_error = None;
        let out = serde_json::to_value(acc.clone()).map_err(|e| e.to_string())?;
        save_store_unlocked(&store)?;
        return Ok(out);
    }
    Err("Аккаунт сервиса не найден".to_string())
}

fn mark_account_error(account_id: &str, err: &str, status: &str) {
    let _guard = svc_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut store = load_store_unlocked();
    if let Some(acc) = store.accounts.iter_mut().find(|a| a.id == account_id) {
        acc.status = status.to_string();
        acc.last_error = Some(oauth::redact_secrets(err));
        if status == "disconnected" {
            acc.validated = false;
        }
        let _ = save_store_unlocked(&store);
    }
}

pub async fn validate_service_account(http: &Client, account_id: &str) -> Result<Value, String> {
    let token = ensure_valid_access_token(http, account_id).await?;
    let family = {
        let store = load_store_unlocked();
        store
            .accounts
            .iter()
            .find(|a| a.id == account_id)
            .map(|a| a.family.clone())
            .ok_or_else(|| "Аккаунт сервиса не найден".to_string())?
    };
    match validate_token_live(http, &family, &token).await {
        Ok((name, email, uid)) => {
            let now = now_unix_secs();
            let _guard = svc_lock().lock().unwrap_or_else(|e| e.into_inner());
            let mut store = load_store_unlocked();
            if let Some(acc) = store.accounts.iter_mut().find(|a| a.id == account_id) {
                acc.display_name = name;
                if email.is_some() {
                    acc.email = email;
                }
                if uid.is_some() {
                    acc.external_user_id = uid;
                }
                acc.validated = true;
                acc.validated_at = Some(now);
                acc.status = "connected".to_string();
                acc.last_error = None;
                let out = serde_json::to_value(acc.clone()).map_err(|e| e.to_string())?;
                save_store_unlocked(&store)?;
                return Ok(json!({ "ok": true, "account": out }));
            }
            Err("Аккаунт сервиса не найден".to_string())
        }
        Err(e) => {
            mark_account_error(account_id, &e, "error");
            Err(e)
        }
    }
}

pub fn disconnect_service_account(account_id: &str) -> Result<Value, String> {
    let _guard = svc_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut store = load_store_unlocked();
    let mut secrets = load_secrets_unlocked();
    let before = store.accounts.len();
    store.accounts.retain(|a| a.id != account_id);
    secrets.account_tokens.remove(account_id);
    save_secrets_unlocked(&secrets)?;
    save_store_unlocked(&store)?;
    Ok(json!({ "ok": true, "removed": before != store.accounts.len() }))
}

pub fn update_service_permissions(account_id: &str, perms: ServicePermissions) -> Result<Value, String> {
    let _guard = svc_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut store = load_store_unlocked();
    if let Some(acc) = store.accounts.iter_mut().find(|a| a.id == account_id) {
        acc.permissions = perms;
        let out = serde_json::to_value(acc.clone()).map_err(|e| e.to_string())?;
        save_store_unlocked(&store)?;
        return Ok(out);
    }
    Err("Аккаунт сервиса не найден".to_string())
}

async fn ensure_valid_access_token(http: &Client, account_id: &str) -> Result<String, String> {
    let (needs_refresh, has_rt, current_token) = {
        let store = load_store_unlocked();
        let secrets = load_secrets_unlocked();
        let acc = store
            .accounts
            .iter()
            .find(|a| a.id == account_id)
            .ok_or_else(|| "Аккаунт сервиса не найден".to_string())?;
        let sec = secrets
            .account_tokens
            .get(account_id)
            .ok_or_else(|| "Учётные данные сервиса отсутствуют — выполните повторный вход".to_string())?;
        let now = now_unix_secs();
        let expired = acc.expires_at.map(|e| e <= now + 90).unwrap_or(false);
        (expired, sec.refresh_token.is_some(), sec.access_token.clone())
    };
    if needs_refresh && has_rt {
        let _ = refresh_service_account(http, account_id).await?;
        let secrets = load_secrets_unlocked();
        return secrets
            .account_tokens
            .get(account_id)
            .map(|s| s.access_token.clone())
            .ok_or_else(|| "Токен после обновления не найден".to_string());
    }
    Ok(current_token)
}

fn is_write_tool(tool_name: &str) -> bool {
    matches!(
        tool_name,
        "gmail_send_message"
            | "gcal_create_event"
            | "gdocs_create_document"
            | "gsheets_append_values"
            | "github_create_issue"
            | "notion_create_page"
            | "slack_post_message"
            | "outlook_send_message"
    )
}

fn service_for_tool(tool_name: &str) -> Option<&'static str> {
    SUPPORTED_SERVICES
        .iter()
        .find(|d| d.tools.contains(&tool_name))
        .map(|d| d.id)
}

/// Lists all currently callable external service tools ONLY for genuinely validated connected accounts
/// permitted in the requested Prism mode (`personal` | `dot` | `work`).
pub fn list_callable_service_tools(mode: &str) -> Vec<Value> {
    let store = load_store_unlocked();
    let mut out = Vec::new();
    for acc in store.accounts.iter().filter(|a| a.validated && a.status == "connected") {
        let allowed_mode = match mode {
            "personal" => acc.permissions.enabled_in_personal,
            "dot" => acc.permissions.enabled_in_dot,
            _ => acc.permissions.enabled_in_work,
        };
        if !allowed_mode {
            continue;
        }
        let Some(desc) = find_descriptor(&acc.service) else {
            continue;
        };
        for &tool_name in desc.tools {
            let write = is_write_tool(tool_name);
            if write && !acc.permissions.allow_write {
                continue;
            }
            if !write && !acc.permissions.allow_read {
                continue;
            }
            out.push(json!({
                "name": tool_name,
                "service": desc.id,
                "service_name": desc.name,
                "account_id": acc.id,
                "account_label": acc.display_name,
                "access": if write { "write" } else { "read" },
                "description": tool_description(tool_name)
            }));
        }
    }
    out
}

fn tool_description(name: &str) -> &'static str {
    match name {
        "gmail_list_messages" => "List recent emails from connected Gmail account (optional q query, max_results).",
        "gmail_get_message" => "Fetch subject, sender, date, and body snippet of a Gmail message by message_id.",
        "gmail_search" => "Search emails in connected Gmail using Gmail search query q.",
        "gmail_send_message" => "Send an email via Gmail (requires write permission: to, subject, body).",
        "drive_list_files" => "List files in connected Google Drive.",
        "drive_search_files" => "Search files in Google Drive by name/query.",
        "drive_read_text_file" => "Read plain text or exported text content of a Google Drive file by file_id.",
        "gcal_list_events" => "List upcoming events from connected Google Calendar.",
        "gcal_create_event" => "Create an event in Google Calendar (summary, start_iso, end_iso).",
        "gcal_list_calendars" => "List calendars available in connected Google Calendar account.",
        "gdocs_get_document" => "Read text content of a Google Docs document by document_id.",
        "gdocs_create_document" => "Create a new Google Docs document with title.",
        "gsheets_get_values" => "Read spreadsheet values by spreadsheet_id and range (e.g. Sheet1!A1:D20).",
        "gsheets_append_values" => "Append a row of values to a Google Sheet.",
        "github_list_repos" => "List repositories accessible to the connected GitHub account.",
        "github_list_issues" => "List issues in a GitHub repository (owner, repo).",
        "github_get_issue" => "Get details of a specific GitHub issue (owner, repo, issue_number).",
        "github_create_issue" => "Create an issue in a GitHub repository (owner, repo, title, body).",
        "github_list_prs" => "List pull requests in a GitHub repository (owner, repo).",
        "github_search_code" => "Search code on GitHub using query q.",
        "notion_search" => "Search pages and databases in connected Notion workspace.",
        "notion_get_page" => "Retrieve a Notion page metadata and blocks by page_id.",
        "notion_query_database" => "Query rows of a Notion database by database_id.",
        "notion_create_page" => "Create a new Notion page under parent_page_id with title and text.",
        "slack_list_channels" => "List channels visible to the connected Slack account.",
        "slack_read_channel" => "Read recent messages from a Slack channel by channel_id.",
        "slack_post_message" => "Post a message to a Slack channel (channel_id, text).",
        "outlook_list_messages" => "List recent emails from connected Microsoft Outlook mailbox.",
        "outlook_get_message" => "Get full details of an Outlook message by message_id.",
        "outlook_send_message" => "Send an email via Outlook (to, subject, body).",
        "outlook_list_events" => "List upcoming calendar events in Outlook.",
        "onedrive_list_files" => "List files in connected OneDrive root or folder_id.",
        "onedrive_search_files" => "Search files in OneDrive by query q.",
        "onedrive_read_text_file" => "Download text content of a small OneDrive file by item_id.",
        "dropbox_list_folder" => "List entries in a Dropbox folder (path, empty string for root).",
        "dropbox_search" => "Search files in connected Dropbox account by query q.",
        "dropbox_read_text_file" => "Read text content of a small Dropbox file by path.",
        _ => "Execute external service tool.",
    }
}

/// Executes a real official API call for a connected & validated external service account.
pub async fn execute_service_tool(
    http: &Client,
    tool_name: &str,
    account_id: Option<&str>,
    args: &Value,
    mode: &str,
) -> Result<Value, String> {
    let service_id = service_for_tool(tool_name)
        .ok_or_else(|| format!("Неизвестный инструмент внешнего сервиса: {}", tool_name))?;
    let write = is_write_tool(tool_name);

    let acc = {
        let store = load_store_unlocked();
        let chosen = if let Some(aid) = account_id.map(str::trim).filter(|s| !s.is_empty()) {
            store.accounts.iter().find(|a| a.id == aid && a.service == service_id)
        } else {
            store
                .accounts
                .iter()
                .find(|a| a.service == service_id && a.validated && a.status == "connected")
        };
        chosen
            .cloned()
            .ok_or_else(|| format!("Сервис `{}` не подключён или не прошёл проверку.", service_id))?
    };

    if !acc.validated || acc.status != "connected" {
        return Err(format!("Аккаунт {} требует проверки или повторного входа.", acc.display_name));
    }
    let allowed_mode = match mode {
        "personal" => acc.permissions.enabled_in_personal,
        "dot" => acc.permissions.enabled_in_dot,
        _ => acc.permissions.enabled_in_work,
    };
    if !allowed_mode {
        return Err(format!("Доступ к {} отключён в режиме {}.", acc.display_name, mode));
    }
    if write && !acc.permissions.allow_write {
        return Err(format!("Операция записи `{}` запрещена настройками прав для {}.", tool_name, acc.display_name));
    }
    if !write && !acc.permissions.allow_read {
        return Err(format!("Операция чтения `{}` запрещена настройками прав для {}.", tool_name, acc.display_name));
    }

    let token = ensure_valid_access_token(http, &acc.id).await?;
    let timeout = Duration::from_secs(20);

    match tool_name {
        "gmail_list_messages" | "gmail_search" => {
            let q = args.get("q").or_else(|| args.get("query")).and_then(|v| v.as_str()).unwrap_or("");
            let max = args.get("max_results").and_then(|v| v.as_u64()).unwrap_or(10).clamp(1, 25);
            let mut url = format!("https://gmail.googleapis.com/gmail/v1/users/me/messages?maxResults={}", max);
            if !q.trim().is_empty() {
                url.push_str(&format!("&q={}", oauth::percent_encode(q.trim())));
            }
            let body = api_get_json(http, &url, &token, timeout, None).await?;
            Ok(json!({ "ok": true, "service": "gmail", "account": acc.display_name, "data": body }))
        }
        "gmail_get_message" => {
            let mid = require_str(args, "message_id")?;
            let url = format!("https://gmail.googleapis.com/gmail/v1/users/me/messages/{}?format=full", oauth::percent_encode(mid));
            let body = api_get_json(http, &url, &token, timeout, None).await?;
            Ok(json!({ "ok": true, "service": "gmail", "account": acc.display_name, "data": body }))
        }
        "gmail_send_message" => {
            let to = require_str(args, "to")?;
            let subject = require_str(args, "subject")?;
            let msg_body = require_str(args, "body")?;
            let raw_mime = format!("To: {}\r\nSubject: {}\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{}", to, subject, msg_body);
            let encoded = oauth::b64url_encode(raw_mime.as_bytes());
            let body = api_post_json(
                http,
                "https://gmail.googleapis.com/gmail/v1/users/me/messages/send",
                &token,
                &json!({ "raw": encoded }),
                timeout,
                None,
            )
            .await?;
            Ok(json!({ "ok": true, "service": "gmail", "account": acc.display_name, "data": body }))
        }
        "drive_list_files" | "drive_search_files" => {
            let q = args.get("q").or_else(|| args.get("query")).and_then(|v| v.as_str()).unwrap_or("");
            let max = args.get("max_results").and_then(|v| v.as_u64()).unwrap_or(15).clamp(1, 50);
            let mut url = format!(
                "https://www.googleapis.com/drive/v3/files?pageSize={}&fields=files(id,name,mimeType,modifiedTime,size)",
                max
            );
            if !q.trim().is_empty() {
                let escaped = q.trim().replace('\'', "\\'");
                let filter = format!("name contains '{}' and trashed = false", escaped);
                url.push_str(&format!("&q={}", oauth::percent_encode(&filter)));
            }
            let body = api_get_json(http, &url, &token, timeout, None).await?;
            Ok(json!({ "ok": true, "service": "google_drive", "account": acc.display_name, "data": body }))
        }
        "drive_read_text_file" => {
            let fid = require_str(args, "file_id")?;
            let url = format!("https://www.googleapis.com/drive/v3/files/{}?alt=media", oauth::percent_encode(fid));
            let text = api_get_text(http, &url, &token, timeout).await?;
            Ok(json!({ "ok": true, "service": "google_drive", "account": acc.display_name, "content": text }))
        }
        "gcal_list_calendars" => {
            let body = api_get_json(http, "https://www.googleapis.com/calendar/v3/users/me/calendarList", &token, timeout, None).await?;
            Ok(json!({ "ok": true, "service": "google_calendar", "account": acc.display_name, "data": body }))
        }
        "gcal_list_events" => {
            let cal_id = args.get("calendar_id").and_then(|v| v.as_str()).unwrap_or("primary");
            let max = args.get("max_results").and_then(|v| v.as_u64()).unwrap_or(15).clamp(1, 50);
            let url = format!(
                "https://www.googleapis.com/calendar/v3/calendars/{}/events?maxResults={}&singleEvents=true&orderBy=startTime",
                oauth::percent_encode(cal_id),
                max
            );
            let body = api_get_json(http, &url, &token, timeout, None).await?;
            Ok(json!({ "ok": true, "service": "google_calendar", "account": acc.display_name, "data": body }))
        }
        "gcal_create_event" => {
            let cal_id = args.get("calendar_id").and_then(|v| v.as_str()).unwrap_or("primary");
            let summary = require_str(args, "summary")?;
            let start = require_str(args, "start_iso")?;
            let end = require_str(args, "end_iso")?;
            let url = format!(
                "https://www.googleapis.com/calendar/v3/calendars/{}/events",
                oauth::percent_encode(cal_id)
            );
            let body = api_post_json(
                http,
                &url,
                &token,
                &json!({ "summary": summary, "start": { "dateTime": start }, "end": { "dateTime": end } }),
                timeout,
                None,
            )
            .await?;
            Ok(json!({ "ok": true, "service": "google_calendar", "account": acc.display_name, "data": body }))
        }
        "gdocs_get_document" => {
            let did = require_str(args, "document_id")?;
            let url = format!("https://docs.googleapis.com/v1/documents/{}", oauth::percent_encode(did));
            let body = api_get_json(http, &url, &token, timeout, None).await?;
            Ok(json!({ "ok": true, "service": "google_docs", "account": acc.display_name, "data": body }))
        }
        "gdocs_create_document" => {
            let title = require_str(args, "title")?;
            let body = api_post_json(http, "https://docs.googleapis.com/v1/documents", &token, &json!({ "title": title }), timeout, None).await?;
            Ok(json!({ "ok": true, "service": "google_docs", "account": acc.display_name, "data": body }))
        }
        "gsheets_get_values" => {
            let sid = require_str(args, "spreadsheet_id")?;
            let range = require_str(args, "range")?;
            let url = format!(
                "https://sheets.googleapis.com/v4/spreadsheets/{}/values/{}",
                oauth::percent_encode(sid),
                oauth::percent_encode(range)
            );
            let body = api_get_json(http, &url, &token, timeout, None).await?;
            Ok(json!({ "ok": true, "service": "google_sheets", "account": acc.display_name, "data": body }))
        }
        "gsheets_append_values" => {
            let sid = require_str(args, "spreadsheet_id")?;
            let range = require_str(args, "range")?;
            let values = args.get("values").cloned().unwrap_or_else(|| json!([]));
            let url = format!(
                "https://sheets.googleapis.com/v4/spreadsheets/{}/values/{}:append?valueInputOption=USER_ENTERED",
                oauth::percent_encode(sid),
                oauth::percent_encode(range)
            );
            let body = api_post_json(http, &url, &token, &json!({ "values": values }), timeout, None).await?;
            Ok(json!({ "ok": true, "service": "google_sheets", "account": acc.display_name, "data": body }))
        }
        "github_list_repos" => {
            let body = api_get_json(
                http,
                "https://api.github.com/user/repos?sort=updated&per_page=20",
                &token,
                timeout,
                Some(&[("User-Agent", "Prism-Black-RU/7.0"), ("Accept", "application/vnd.github+json")]),
            )
            .await?;
            Ok(json!({ "ok": true, "service": "github", "account": acc.display_name, "data": body }))
        }
        "github_list_issues" => {
            let owner = require_str(args, "owner")?;
            let repo = require_str(args, "repo")?;
            let url = format!("https://api.github.com/repos/{}/{}/issues?per_page=20", oauth::percent_encode(owner), oauth::percent_encode(repo));
            let body = api_get_json(http, &url, &token, timeout, Some(&[("User-Agent", "Prism-Black-RU/7.0")])).await?;
            Ok(json!({ "ok": true, "service": "github", "account": acc.display_name, "data": body }))
        }
        "github_get_issue" => {
            let owner = require_str(args, "owner")?;
            let repo = require_str(args, "repo")?;
            let num = args.get("issue_number").and_then(|v| v.as_u64()).ok_or_else(|| "Требуется issue_number".to_string())?;
            let url = format!("https://api.github.com/repos/{}/{}/issues/{}", oauth::percent_encode(owner), oauth::percent_encode(repo), num);
            let body = api_get_json(http, &url, &token, timeout, Some(&[("User-Agent", "Prism-Black-RU/7.0")])).await?;
            Ok(json!({ "ok": true, "service": "github", "account": acc.display_name, "data": body }))
        }
        "github_create_issue" => {
            let owner = require_str(args, "owner")?;
            let repo = require_str(args, "repo")?;
            let title = require_str(args, "title")?;
            let body_txt = args.get("body").and_then(|v| v.as_str()).unwrap_or("");
            let url = format!("https://api.github.com/repos/{}/{}/issues", oauth::percent_encode(owner), oauth::percent_encode(repo));
            let body = api_post_json(
                http,
                &url,
                &token,
                &json!({ "title": title, "body": body_txt }),
                timeout,
                Some(&[("User-Agent", "Prism-Black-RU/7.0")]),
            )
            .await?;
            Ok(json!({ "ok": true, "service": "github", "account": acc.display_name, "data": body }))
        }
        "github_list_prs" => {
            let owner = require_str(args, "owner")?;
            let repo = require_str(args, "repo")?;
            let url = format!("https://api.github.com/repos/{}/{}/pulls?per_page=20", oauth::percent_encode(owner), oauth::percent_encode(repo));
            let body = api_get_json(http, &url, &token, timeout, Some(&[("User-Agent", "Prism-Black-RU/7.0")])).await?;
            Ok(json!({ "ok": true, "service": "github", "account": acc.display_name, "data": body }))
        }
        "github_search_code" => {
            let q = require_str(args, "q")?;
            let url = format!("https://api.github.com/search/code?q={}&per_page=15", oauth::percent_encode(q));
            let body = api_get_json(http, &url, &token, timeout, Some(&[("User-Agent", "Prism-Black-RU/7.0")])).await?;
            Ok(json!({ "ok": true, "service": "github", "account": acc.display_name, "data": body }))
        }
        "notion_search" => {
            let q = args.get("query").or_else(|| args.get("q")).and_then(|v| v.as_str()).unwrap_or("");
            let body = api_post_json(
                http,
                "https://api.notion.com/v1/search",
                &token,
                &json!({ "query": q, "page_size": 15 }),
                timeout,
                Some(&[("Notion-Version", "2022-06-28")]),
            )
            .await?;
            Ok(json!({ "ok": true, "service": "notion", "account": acc.display_name, "data": body }))
        }
        "notion_get_page" => {
            let pid = require_str(args, "page_id")?;
            let url = format!("https://api.notion.com/v1/blocks/{}/children?page_size=50", oauth::percent_encode(pid));
            let body = api_get_json(http, &url, &token, timeout, Some(&[("Notion-Version", "2022-06-28")])).await?;
            Ok(json!({ "ok": true, "service": "notion", "account": acc.display_name, "data": body }))
        }
        "notion_query_database" => {
            let did = require_str(args, "database_id")?;
            let url = format!("https://api.notion.com/v1/databases/{}/query", oauth::percent_encode(did));
            let body = api_post_json(http, &url, &token, &json!({ "page_size": 20 }), timeout, Some(&[("Notion-Version", "2022-06-28")])).await?;
            Ok(json!({ "ok": true, "service": "notion", "account": acc.display_name, "data": body }))
        }
        "notion_create_page" => {
            let parent = require_str(args, "parent_page_id")?;
            let title = require_str(args, "title")?;
            let text = args.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let payload = json!({
                "parent": { "page_id": parent },
                "properties": { "title": [{ "text": { "content": title } }] },
                "children": [{ "object": "block", "type": "paragraph", "paragraph": { "rich_text": [{ "type": "text", "text": { "content": text } }] } }]
            });
            let body = api_post_json(http, "https://api.notion.com/v1/pages", &token, &payload, timeout, Some(&[("Notion-Version", "2022-06-28")])).await?;
            Ok(json!({ "ok": true, "service": "notion", "account": acc.display_name, "data": body }))
        }
        "slack_list_channels" => {
            let body = api_get_json(http, "https://slack.com/api/conversations.list?limit=30&types=public_channel,private_channel", &token, timeout, None).await?;
            Ok(json!({ "ok": true, "service": "slack", "account": acc.display_name, "data": body }))
        }
        "slack_read_channel" => {
            let ch = require_str(args, "channel_id")?;
            let url = format!("https://slack.com/api/conversations.history?channel={}&limit=20", oauth::percent_encode(ch));
            let body = api_get_json(http, &url, &token, timeout, None).await?;
            Ok(json!({ "ok": true, "service": "slack", "account": acc.display_name, "data": body }))
        }
        "slack_post_message" => {
            let ch = require_str(args, "channel_id")?;
            let text = require_str(args, "text")?;
            let body = api_post_json(http, "https://slack.com/api/chat.postMessage", &token, &json!({ "channel": ch, "text": text }), timeout, None).await?;
            Ok(json!({ "ok": true, "service": "slack", "account": acc.display_name, "data": body }))
        }
        "outlook_list_messages" => {
            let body = api_get_json(http, "https://graph.microsoft.com/v1.0/me/messages?$top=15&$select=id,subject,from,receivedDateTime,bodyPreview", &token, timeout, None).await?;
            Ok(json!({ "ok": true, "service": "outlook", "account": acc.display_name, "data": body }))
        }
        "outlook_get_message" => {
            let mid = require_str(args, "message_id")?;
            let url = format!("https://graph.microsoft.com/v1.0/me/messages/{}", oauth::percent_encode(mid));
            let body = api_get_json(http, &url, &token, timeout, None).await?;
            Ok(json!({ "ok": true, "service": "outlook", "account": acc.display_name, "data": body }))
        }
        "outlook_send_message" => {
            let to = require_str(args, "to")?;
            let subject = require_str(args, "subject")?;
            let content = require_str(args, "body")?;
            let payload = json!({
                "message": {
                    "subject": subject,
                    "body": { "contentType": "Text", "content": content },
                    "toRecipients": [{ "emailAddress": { "address": to } }]
                }
            });
            let resp = http
                .post("https://graph.microsoft.com/v1.0/me/sendMail")
                .bearer_auth(&token)
                .json(&payload)
                .timeout(timeout)
                .send()
                .await
                .map_err(|e| e.to_string())?;
            if !resp.status().is_success() {
                return Err(format!("Outlook sendMail ошибка HTTP {}", resp.status().as_u16()));
            }
            Ok(json!({ "ok": true, "service": "outlook", "account": acc.display_name, "sent": true }))
        }
        "outlook_list_events" => {
            let body = api_get_json(http, "https://graph.microsoft.com/v1.0/me/events?$top=15&$select=subject,start,end,organizer", &token, timeout, None).await?;
            Ok(json!({ "ok": true, "service": "outlook", "account": acc.display_name, "data": body }))
        }
        "onedrive_list_files" => {
            let body = api_get_json(http, "https://graph.microsoft.com/v1.0/me/drive/root/children?$top=25", &token, timeout, None).await?;
            Ok(json!({ "ok": true, "service": "onedrive", "account": acc.display_name, "data": body }))
        }
        "onedrive_search_files" => {
            let q = require_str(args, "q")?;
            let url = format!("https://graph.microsoft.com/v1.0/me/drive/root/search(q='{}')?$top=20", oauth::percent_encode(q));
            let body = api_get_json(http, &url, &token, timeout, None).await?;
            Ok(json!({ "ok": true, "service": "onedrive", "account": acc.display_name, "data": body }))
        }
        "onedrive_read_text_file" => {
            let iid = require_str(args, "item_id")?;
            let url = format!("https://graph.microsoft.com/v1.0/me/drive/items/{}/content", oauth::percent_encode(iid));
            let text = api_get_text(http, &url, &token, timeout).await?;
            Ok(json!({ "ok": true, "service": "onedrive", "account": acc.display_name, "content": text }))
        }
        "dropbox_list_folder" => {
            let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let body = api_post_json(http, "https://api.dropboxapi.com/2/files/list_folder", &token, &json!({ "path": path, "limit": 25 }), timeout, None).await?;
            Ok(json!({ "ok": true, "service": "dropbox", "account": acc.display_name, "data": body }))
        }
        "dropbox_search" => {
            let q = require_str(args, "q")?;
            let body = api_post_json(http, "https://api.dropboxapi.com/2/files/search_v2", &token, &json!({ "query": q }), timeout, None).await?;
            Ok(json!({ "ok": true, "service": "dropbox", "account": acc.display_name, "data": body }))
        }
        "dropbox_read_text_file" => {
            let path = require_str(args, "path")?;
            let arg_hdr = json!({ "path": path }).to_string();
            let resp = http
                .post("https://content.dropboxapi.com/2/files/download")
                .bearer_auth(&token)
                .header("Dropbox-API-Arg", arg_hdr)
                .timeout(timeout)
                .send()
                .await
                .map_err(|e| e.to_string())?;
            if !resp.status().is_success() {
                return Err(format!("Dropbox download ошибка HTTP {}", resp.status().as_u16()));
            }
            let text = resp.text().await.map_err(|e| e.to_string())?;
            Ok(json!({ "ok": true, "service": "dropbox", "account": acc.display_name, "content": text.chars().take(16_000).collect::<String>() }))
        }
        _ => Err(format!("Инструмент `{}` не реализован", tool_name)),
    }
}

fn require_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Требуется параметр `{}`", key))
}

async fn api_get_json(
    http: &Client,
    url: &str,
    token: &str,
    timeout: Duration,
    headers: Option<&[(&str, &str)]>,
) -> Result<Value, String> {
    let mut req = http.get(url).bearer_auth(token).timeout(timeout);
    if let Some(hdrs) = headers {
        for (k, v) in hdrs {
            req = req.header(*k, *v);
        }
    }
    let resp = req.send().await.map_err(|e| format!("Сетевая ошибка: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("Ошибка API HTTP {}", resp.status().as_u16()));
    }
    resp.json::<Value>().await.map_err(|e| format!("Некорректный JSON ответа: {}", e))
}

async fn api_get_text(http: &Client, url: &str, token: &str, timeout: Duration) -> Result<String, String> {
    let resp = http
        .get(url)
        .bearer_auth(token)
        .timeout(timeout)
        .send()
        .await
        .map_err(|e| format!("Сетевая ошибка: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("Ошибка загрузки файла HTTP {}", resp.status().as_u16()));
    }
    let txt = resp.text().await.map_err(|e| e.to_string())?;
    Ok(txt.chars().take(16_000).collect())
}

async fn api_post_json(
    http: &Client,
    url: &str,
    token: &str,
    payload: &Value,
    timeout: Duration,
    headers: Option<&[(&str, &str)]>,
) -> Result<Value, String> {
    let mut req = http.post(url).bearer_auth(token).json(payload).timeout(timeout);
    if let Some(hdrs) = headers {
        for (k, v) in hdrs {
            req = req.header(*k, *v);
        }
    }
    let resp = req.send().await.map_err(|e| format!("Сетевая ошибка: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("Ошибка API HTTP {}", resp.status().as_u16()));
    }
    resp.json::<Value>().await.map_err(|e| format!("Некорректный JSON ответа: {}", e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn builds_pkce_s256_authorize_urls_for_google_microsoft_dropbox() {
        let url = build_service_authorize_url(
            "google",
            "common",
            "123.apps.googleusercontent.com",
            "http://127.0.0.1:4321/oauth/callback",
            "openid email https://www.googleapis.com/auth/gmail.readonly",
            "state-xyz",
            "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
        )
        .expect("google url");
        assert!(url.contains("code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("access_type=offline"));

        let ms_url = build_service_authorize_url(
            "microsoft",
            "common",
            "ms-client-id",
            "http://127.0.0.1:4321/oauth/callback",
            "User.Read Mail.Read",
            "st1",
            "verifier12345",
        )
        .expect("ms url");
        assert!(ms_url.starts_with("https://login.microsoftonline.com/common/oauth2/v2.0/authorize?"));
        assert!(ms_url.contains("code_challenge_method=S256"));
    }

    #[test]
    fn unvalidated_accounts_never_expose_tools_and_write_permissions_are_gated() {
        let suffix = oauth::random_urlsafe(6).unwrap_or_else(|_| "svc".to_string());
        let dir = std::env::temp_dir().join(format!("prism_svc_test_{}", suffix));
        let _ = fs::create_dir_all(&dir);
        crate::config::set_test_data_dir(Some(dir.clone()));

        // Save one unvalidated account and one validated read-only Gmail account
        let mut st = ServiceStore::default();
        st.accounts.push(ServiceAccount {
            id: "svc_unval".into(),
            service: "github".into(),
            family: "github".into(),
            auth_type: "token".into(),
            display_name: "Fake GH".into(),
            email: None,
            external_user_id: None,
            scopes: vec![],
            validated: false,
            status: "connected".into(),
            validated_at: None,
            expires_at: None,
            has_refresh_token: false,
            last_error: None,
            permissions: ServicePermissions::default(),
            created_at: 1,
        });
        st.accounts.push(ServiceAccount {
            id: "svc_gmail_ok".into(),
            service: "gmail".into(),
            family: "google".into(),
            auth_type: "oauth2".into(),
            display_name: "Work Gmail".into(),
            email: Some("me@example.com".into()),
            external_user_id: Some("1".into()),
            scopes: vec![],
            validated: true,
            status: "connected".into(),
            validated_at: Some(100),
            expires_at: None,
            has_refresh_token: true,
            last_error: None,
            permissions: ServicePermissions {
                allow_read: true,
                allow_write: false,
                enabled_in_personal: true,
                enabled_in_work: true,
                enabled_in_dot: true,
            },
            created_at: 1,
        });
        save_store_unlocked(&st).unwrap();

        let tools = list_callable_service_tools("personal");
        // Unvalidated GitHub MUST NOT expose any tools
        assert!(!tools.iter().any(|t| t["service"] == "github"));
        // Validated read-only Gmail exposes read tools but NOT gmail_send_message
        assert!(tools.iter().any(|t| t["name"] == "gmail_list_messages"));
        assert!(!tools.iter().any(|t| t["name"] == "gmail_send_message"));

        crate::config::set_test_data_dir(None);
        let _ = fs::remove_dir_all(&dir);
    }
}

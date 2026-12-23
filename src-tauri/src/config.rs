// Локальное хранение: не более одного API-ключа на провайдера и не более одного аккаунта Google (без пулов и ротации).
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};

pub const DEFAULT_NO_PROXY: &str = "localhost,127.0.0.1,::1";

fn default_proxy_protocol() -> String {
    "http".to_string()
}

fn default_no_proxy_string() -> String {
    DEFAULT_NO_PROXY.to_string()
}

fn default_true() -> bool {
    true
}

fn strip_ctrl(raw: &str) -> String {
    raw.chars().filter(|c| !c.is_control()).collect()
}

pub fn percent_encode_userinfo(raw: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(raw.len());
    for &b in raw.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_proxy_protocol")]
    pub protocol: String,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default = "default_no_proxy_string")]
    pub no_proxy: String,
    #[serde(default = "default_true")]
    pub remote_dns: bool,
    #[serde(default = "default_true")]
    pub apply_to_cli: bool,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            protocol: default_proxy_protocol(),
            host: String::new(),
            port: 0,
            username: String::new(),
            password: String::new(),
            no_proxy: default_no_proxy_string(),
            remote_dns: true,
            apply_to_cli: true,
        }
    }
}

impl ProxyConfig {
    pub fn normalized(&self) -> Self {
        let raw_proto = strip_ctrl(&self.protocol).trim().to_ascii_lowercase();
        let (protocol, remote_dns) = match raw_proto.as_str() {
            "https" => ("https".to_string(), self.remote_dns),
            "socks5h" => ("socks5".to_string(), true),
            "socks5" | "socks" => ("socks5".to_string(), self.remote_dns),
            _ => ("http".to_string(), self.remote_dns),
        };
        let host = strip_ctrl(&self.host)
            .trim()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_string();
        let username = strip_ctrl(&self.username).trim().to_string();
        let password = strip_ctrl(&self.password);
        let no_proxy_clean = strip_ctrl(&self.no_proxy)
            .split(|c| c == ',' || c == ';' || c == '\n' || c == '\r')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(",");
        let no_proxy = if no_proxy_clean.is_empty() {
            default_no_proxy_string()
        } else {
            no_proxy_clean
        };
        Self {
            enabled: self.enabled,
            protocol,
            host,
            port: self.port,
            username,
            password,
            no_proxy,
            remote_dns,
            apply_to_cli: self.apply_to_cli,
        }
    }

    pub fn formatted_host(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if !self.host.is_empty() {
            if self.host.len() > 253 {
                return Err("Слишком длинный адрес прокси-сервера.".to_string());
            }
            if self.host.chars().any(|c| {
                c.is_whitespace() || c.is_control() || matches!(c, '/' | '\\' | '@' | '?' | '#')
            }) {
                return Err("Адрес прокси содержит недопустимые символы. Укажи только хост или IP без пути и пробелов.".to_string());
            }
        }
        if self.enabled {
            if self.host.is_empty() {
                return Err("Укажи хост или IP-адрес прокси-сервера.".to_string());
            }
            if self.port == 0 {
                return Err("Укажи корректный порт прокси (от 1 до 65535).".to_string());
            }
        }
        Ok(())
    }

    pub fn effective_scheme(&self) -> &'static str {
        match self.protocol.as_str() {
            "https" => "https",
            "socks5" => {
                if self.remote_dns {
                    "socks5h"
                } else {
                    "socks5"
                }
            }
            _ => "http",
        }
    }

    pub fn display_endpoint(&self) -> String {
        if self.host.is_empty() || self.port == 0 {
            return String::new();
        }
        format!("{}://{}:{}", self.effective_scheme(), self.formatted_host(), self.port)
    }

    pub fn endpoint_url(&self) -> Option<String> {
        if !self.enabled || self.host.is_empty() || self.port == 0 {
            return None;
        }
        Some(self.display_endpoint())
    }

    pub fn auth_env_url(&self) -> Option<String> {
        if !self.enabled || self.host.is_empty() || self.port == 0 {
            return None;
        }
        let scheme = self.effective_scheme();
        let host = self.formatted_host();
        if !self.username.is_empty() {
            let u = percent_encode_userinfo(&self.username);
            if !self.password.is_empty() {
                let pw = percent_encode_userinfo(&self.password);
                Some(format!("{scheme}://{u}:{pw}@{host}:{}", self.port))
            } else {
                Some(format!("{scheme}://{u}@{host}:{}", self.port))
            }
        } else {
            Some(format!("{scheme}://{host}:{}", self.port))
        }
    }

    pub fn effective_no_proxy(&self) -> String {
        let mut items: Vec<String> = Vec::new();
        let mut push_unique = |entry: &str| {
            let trimmed = entry.trim();
            if trimmed.is_empty() {
                return;
            }
            if !items.iter().any(|x| x.eq_ignore_ascii_case(trimmed)) {
                items.push(trimmed.to_string());
            }
        };
        for required in ["localhost", "127.0.0.1", "::1"] {
            push_unique(required);
        }
        for part in self.no_proxy.split(|c| c == ',' || c == ';') {
            push_unique(part);
        }
        items.join(",")
    }

    pub fn build_reqwest_proxy(&self, include_no_proxy: bool) -> Result<Option<reqwest::Proxy>, String> {
        let Some(url) = self.endpoint_url() else {
            return Ok(None);
        };
        let mut proxy = reqwest::Proxy::all(&url)
            .map_err(|e| format!("Некорректный адрес прокси: {e}"))?;
        if !self.username.is_empty() {
            proxy = proxy.basic_auth(&self.username, &self.password);
        }
        if include_no_proxy {
            proxy = proxy.no_proxy(reqwest::NoProxy::from_string(&self.effective_no_proxy()));
        } else {
            proxy = proxy.no_proxy(None);
        }
        Ok(Some(proxy))
    }

    pub fn to_public_json(&self) -> Value {
        json!({
            "enabled": self.enabled,
            "protocol": self.protocol,
            "host": self.host,
            "port": self.port,
            "username": self.username,
            "has_password": !self.password.is_empty(),
            "no_proxy": self.no_proxy,
            "remote_dns": self.remote_dns,
            "apply_to_cli": self.apply_to_cli,
            "scheme": self.effective_scheme(),
            "display": self.display_endpoint()
        })
    }
}

static ACTIVE_PROXY: OnceLock<RwLock<ProxyConfig>> = OnceLock::new();

fn proxy_lock() -> &'static RwLock<ProxyConfig> {
    ACTIVE_PROXY.get_or_init(|| {
        let initial = load_config().proxy.unwrap_or_default().normalized();
        RwLock::new(initial)
    })
}

pub fn active_proxy() -> ProxyConfig {
    proxy_lock()
        .read()
        .map(|g| g.clone())
        .unwrap_or_default()
}

pub fn set_active_proxy(cfg: ProxyConfig) {
    let norm = cfg.normalized();
    if let Ok(mut guard) = proxy_lock().write() {
        *guard = norm;
    }
}

pub fn active_proxy_password_for_redaction() -> Option<String> {
    let pw = proxy_lock().read().ok()?.password.clone();
    if pw.len() >= 3 {
        Some(pw)
    } else {
        None
    }
}

pub fn apply_proxy_to_client_builder(
    builder: reqwest::ClientBuilder,
    cfg: &ProxyConfig,
) -> Result<reqwest::ClientBuilder, String> {
    if let Some(proxy) = cfg.build_reqwest_proxy(true)? {
        Ok(builder.proxy(proxy))
    } else {
        Ok(builder)
    }
}

pub fn apply_proxy_env_tokio(cmd: &mut tokio::process::Command) {
    let cfg = active_proxy();
    if !cfg.enabled || !cfg.apply_to_cli {
        return;
    }
    let Some(url) = cfg.auth_env_url() else {
        return;
    };
    let no_proxy = cfg.effective_no_proxy();
    cmd.env("HTTP_PROXY", &url)
        .env("HTTPS_PROXY", &url)
        .env("ALL_PROXY", &url)
        .env("http_proxy", &url)
        .env("https_proxy", &url)
        .env("all_proxy", &url)
        .env("NO_PROXY", &no_proxy)
        .env("no_proxy", &no_proxy);
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct GoogleAccount {
    pub sub: String,
    pub email: String,
    pub name: String,
    #[serde(default)]
    pub picture: Option<String>,
    #[serde(default)]
    pub connected_at: u64,
    #[serde(default)]
    pub expires_at: Option<u64>,
    #[serde(default)]
    pub access_token: Option<String>,
    #[serde(default)]
    pub refresh_token: Option<String>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct StoredConfig {
    #[serde(default)]
    pub gemini_key: Option<String>,
    #[serde(default)]
    pub openai_key: Option<String>,
    #[serde(default)]
    pub anthropic_key: Option<String>,
    #[serde(default)]
    pub prompter_key: Option<String>,
    #[serde(default)]
    pub google_client_id: Option<String>,
    #[serde(default)]
    pub google_client_secret: Option<String>,
    #[serde(default)]
    pub google_account: Option<GoogleAccount>,
    #[serde(default)]
    pub google_cloud_project: Option<String>,
    #[serde(default)]
    pub execution_policy: Option<String>,
    #[serde(default)]
    pub lan_bridge_enabled: Option<bool>,
    #[serde(default)]
    pub proxy: Option<ProxyConfig>,
}

#[cfg(test)]
std::thread_local! {
    static TEST_DATA_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub fn set_test_data_dir(dir: Option<PathBuf>) {
    TEST_DATA_DIR.with(|cell| {
        *cell.borrow_mut() = dir;
    });
}

pub fn prism_data_dir() -> Result<PathBuf, String> {
    #[cfg(test)]
    if let Some(p) = TEST_DATA_DIR.with(|cell| cell.borrow().clone()) {
        fs::create_dir_all(&p).map_err(|e| e.to_string())?;
        return Ok(p);
    }
    let base = dirs::config_dir().ok_or_else(|| "Не найден каталог конфигурации ОС".to_string())?;
    let dir = base.join("PrismBlackRU");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    Ok(dir)
}

pub fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn write_secure_json<T: Serialize>(path: &std::path::Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }
    let tmp = path.with_extension("json.tmp");
    let data = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    fs::write(&tmp, data).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    #[cfg(windows)]
    {
        if path.exists() {
            let _ = fs::remove_file(path);
        }
    }
    fs::rename(&tmp, path).map_err(|e| e.to_string())
}

pub fn read_json_file<T: serde::de::DeserializeOwned>(path: &std::path::Path) -> Option<T> {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<T>(&bytes).ok())
}

pub fn config_path() -> Result<PathBuf, String> {
    Ok(prism_data_dir()?.join("config.json"))
}

pub fn load_config() -> StoredConfig {
    let Ok(path) = config_path() else {
        return StoredConfig::default();
    };
    read_json_file(&path).unwrap_or_default()
}

pub fn save_config(cfg: &StoredConfig) -> Result<(), String> {
    let path = config_path()?;
    write_secure_json(&path, cfg)
}

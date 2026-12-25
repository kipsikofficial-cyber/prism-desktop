// Официальный вход в один аккаунт Google через системный браузер (OAuth 2.0 + PKCE S256, RFC 8252 loopback).
// Пароли никогда не вводятся в приложении; пулы аккаунтов, автопереключение и обход квот не поддерживаются.
use crate::config::{load_config, save_config, GoogleAccount};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{ErrorKind, Read, Write};
use std::net::TcpListener;
use std::process::Command as StdCommand;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const AUTH_ENDPOINT: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_ENDPOINT: &str = "https://oauth2.googleapis.com/token";
const USERINFO_ENDPOINT: &str = "https://openidconnect.googleapis.com/v1/userinfo";
const REVOKE_ENDPOINT: &str = "https://oauth2.googleapis.com/revoke";
const OAUTH_TIMEOUT: Duration = Duration::from_secs(180);

// Опциональный Client ID / Secret пользователя, вшиваемый при личной сборке (например через GitHub Secrets).
const BUNDLED_CLIENT_ID: Option<&str> = option_env!("PRISM_GOOGLE_CLIENT_ID");
const BUNDLED_CLIENT_SECRET: Option<&str> = option_env!("PRISM_GOOGLE_CLIENT_SECRET");

static OAUTH_CANCEL: AtomicBool = AtomicBool::new(false);

const SHA256_H0: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
    0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub(crate) fn sha256(data: &[u8]) -> [u8; 32] {
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    let mut h = SHA256_H0;
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[4 * i], chunk[4 * i + 1], chunk[4 * i + 2], chunk[4 * i + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(SHA256_K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub(crate) fn b64url_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((input.len() * 4 + 2) / 3);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        }
    }
    out
}

pub(crate) fn percent_encode(raw: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(raw.len() + 16);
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

pub(crate) fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = |c: u8| match c {
                    b'0'..=b'9' => Some(c - b'0'),
                    b'a'..=b'f' => Some(c - b'a' + 10),
                    b'A'..=b'F' => Some(c - b'A' + 10),
                    _ => None,
                };
                if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(crate) fn ct_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub(crate) fn random_urlsafe(num_bytes: usize) -> Result<String, String> {
    let mut buf = vec![0u8; num_bytes];
    getrandom::getrandom(&mut buf).map_err(|e| format!("Ошибка генератора случайных чисел: {e}"))?;
    Ok(b64url_encode(&buf))
}

fn validate_client_id(raw: &str) -> Result<Option<String>, String> {
    let cleaned = raw.trim();
    if cleaned.is_empty() {
        return Ok(None);
    }
    if cleaned.len() > 256 || cleaned.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("Некорректный формат OAuth Client ID".to_string());
    }
    if !cleaned.ends_with(".apps.googleusercontent.com") {
        return Err("Client ID должен заканчиваться на .apps.googleusercontent.com".to_string());
    }
    Ok(Some(cleaned.to_string()))
}

fn resolve_client_creds() -> (Option<String>, Option<String>, &'static str) {
    let cfg = load_config();
    if let Some(cid) = cfg.google_client_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let sec = cfg
            .google_client_secret
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        return (Some(cid.to_string()), sec, "saved");
    }
    if let Ok(env_id) = std::env::var("PRISM_GOOGLE_CLIENT_ID") {
        let trimmed = env_id.trim();
        if !trimmed.is_empty() && trimmed.ends_with(".apps.googleusercontent.com") {
            let env_sec = std::env::var("PRISM_GOOGLE_CLIENT_SECRET")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            return (Some(trimmed.to_string()), env_sec, "env");
        }
    }
    if let Some(bid) = BUNDLED_CLIENT_ID.map(str::trim).filter(|s| !s.is_empty()) {
        let bsec = BUNDLED_CLIENT_SECRET
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        return (Some(bid.to_string()), bsec, "bundled");
    }
    (None, None, "none")
}

fn mask_client_id(id: &str) -> String {
    let chars: Vec<char> = id.chars().collect();
    if chars.len() <= 24 {
        return id.to_string();
    }
    let head: String = chars[..8].iter().collect();
    let tail: String = chars[chars.len() - 10..].iter().collect();
    format!("{head}…{tail}")
}

fn html_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn open_system_browser(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    let low = trimmed.to_ascii_lowercase();
    if trimmed.is_empty()
        || trimmed.len() > 4096
        || trimmed.starts_with('-')
        || !(low.starts_with("https://") || low.starts_with("http://"))
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("Разрешены только корректные URL со схемой http:// или https://.".to_string());
    }
    #[cfg(target_os = "macos")]
    let status = StdCommand::new("open").arg(trimmed).status();
    #[cfg(target_os = "windows")]
    let status = {
        use std::os::windows::process::CommandExt;
        let mut cmd = StdCommand::new("powershell.exe");
        cmd.env("PRISM_OAUTH_URL", trimmed);
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", "Start-Process -FilePath $env:PRISM_OAUTH_URL"]);
        cmd.creation_flags(0x0800_0000);
        cmd.status()
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let status = StdCommand::new("xdg-open").arg(trimmed).status();

    let code = status.map_err(|e| format!("Не удалось открыть системный браузер: {e}"))?;
    if !code.success() {
        return Err("Системный браузер вернул ошибку при открытии страницы входа".to_string());
    }
    Ok(())
}

pub(crate) fn callback_html(ok: bool, title: &str, subtitle: &str) -> String {
    let title = html_escape(title);
    let subtitle = html_escape(subtitle);
    let accent = if ok { "#34A853" } else { "#EA4335" };
    let mark = if ok { "✓" } else { "!" };
    let auto_script = if ok { "<script>setTimeout(()=>window.close(),1800);</script>" } else { "" };
    format!(
        "<!DOCTYPE html><html lang=\"ru\"><head><meta charset=\"UTF-8\"><title>{title}</title>\
        <style>body{{margin:0;min-height:100vh;display:grid;place-items:center;background:#060709;color:#eef1f6;\
        font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif}}\
        .card{{max-width:420px;padding:32px 28px;border-radius:18px;background:#0e1015;border:1px solid rgba(255,255,255,.1);text-align:center;box-shadow:0 24px 64px rgba(0,0,0,.6)}}\
        .bar{{height:2px;width:96px;margin:0 auto 20px;border-radius:2px;background:linear-gradient(90deg,#4285F4 25%,#EA4335 25% 50%,#FBBC05 50% 75%,#34A853 75%)}}\
        .dot{{width:46px;height:46px;margin:0 auto 14px;border-radius:50%;display:grid;place-items:center;font-size:21px;font-weight:700;background:{accent}22;color:{accent};border:1px solid {accent}55}}\
        h1{{margin:0 0 8px;font-size:18px;font-weight:600}}p{{margin:0;font-size:13.5px;line-height:1.5;color:#9aa2b1}}</style></head>\
        <body><div class=\"card\"><div class=\"bar\"></div><div class=\"dot\">{mark}</div><h1>{title}</h1><p>{subtitle}</p></div>{auto_script}</body></html>"
    )
}

fn write_http_response(stream: &mut std::net::TcpStream, status: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn wait_for_loopback_code(listener: TcpListener, expected_state: String) -> Result<String, String> {
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + OAUTH_TIMEOUT;

    while Instant::now() < deadline {
        if OAUTH_CANCEL.load(Ordering::SeqCst) {
            return Err("Вход через Google отменён".to_string());
        }
        match listener.accept() {
            Ok((mut stream, _addr)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    continue;
                }
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let target = first_line.split_whitespace().nth(1).unwrap_or("");
                let Some(query) = target.strip_prefix("/oauth2callback?") else {
                    write_http_response(&mut stream, "404 Not Found", "Not found");
                    continue;
                };

                let mut code: Option<String> = None;
                let mut state: Option<String> = None;
                let mut err: Option<String> = None;
                for pair in query.split('&') {
                    if let Some((k, v)) = pair.split_once('=') {
                        match k {
                            "code" => code = Some(percent_decode(v)),
                            "state" => state = Some(percent_decode(v)),
                            "error" => err = Some(percent_decode(v)),
                            _ => {}
                        }
                    }
                }

                if let Some(e) = err {
                    let html = callback_html(false, "Вход отменён", "Можно закрыть эту вкладку и вернуться в Prism Black RU.");
                    write_http_response(&mut stream, "200 OK", &html);
                    return Err(format!("Google вернул ошибку авторизации: {e}"));
                }

                let valid_state = state.as_deref().is_some_and(|s| ct_eq(s, &expected_state));
                if !valid_state {
                    let html = callback_html(false, "Проверка безопасности не пройдена", "Несовпадение параметра state. Повторите вход из приложения.");
                    write_http_response(&mut stream, "400 Bad Request", &html);
                    return Err("Несовпадение CSRF-параметра state".to_string());
                }

                if let Some(auth_code) = code.filter(|c| !c.is_empty()) {
                    let html = callback_html(true, "Вход выполнен", "Аккаунт Google подключён. Возвращайся в Prism Black RU — вкладку можно закрыть.");
                    write_http_response(&mut stream, "200 OK", &html);
                    return Ok(auth_code);
                }

                let html = callback_html(false, "Код авторизации не получен", "Вернитесь в Prism Black RU и попробуйте снова.");
                write_http_response(&mut stream, "400 Bad Request", &html);
                return Err("Отсутствует код авторизации Google".to_string());
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(90));
            }
            Err(e) => return Err(format!("Ошибка локального callback-сервера: {e}")),
        }
    }
    Err("Время ожидания входа через браузер истекло (3 минуты)".to_string())
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: Option<u64>,
}

#[derive(Deserialize)]
struct UserInfoResponse {
    #[serde(default)]
    sub: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    picture: Option<String>,
}

pub fn cancel_google_oauth() -> Value {
    OAUTH_CANCEL.store(true, Ordering::SeqCst);
    json!({ "cancelled": true })
}

pub fn save_oauth_config(client_id: &str, client_secret: Option<&str>) -> Result<Value, String> {
    let mut cfg = load_config();
    cfg.google_client_id = validate_client_id(client_id)?;
    if let Some(secret_raw) = client_secret {
        let s = secret_raw.trim();
        cfg.google_client_secret = if s.is_empty() { None } else { Some(s.to_string()) };
    }
    if cfg.google_client_id.is_none() {
        cfg.google_client_secret = None;
    }
    save_config(&cfg)?;
    Ok(get_account_status())
}

pub fn parse_and_save_credentials_json(bytes: &[u8]) -> Result<Value, String> {
    if bytes.len() > 65_536 {
        return Err("Файл JSON слишком большой для Google OAuth credentials".to_string());
    }
    let root: Value = serde_json::from_slice(bytes)
        .map_err(|e| format!("Не удалось разобрать JSON-файл: {e}"))?;
    let section = root
        .get("installed")
        .or_else(|| root.get("web"))
        .unwrap_or(&root);
    let is_web = root.get("installed").is_none() && root.get("web").is_some();
    let cid = section
        .get("client_id")
        .and_then(Value::as_str)
        .ok_or_else(|| "В файле не найдено поле client_id".to_string())?;
    let csec = section.get("client_secret").and_then(Value::as_str);
    let mut status = save_oauth_config(cid, csec)?;
    if is_web {
        status["warning"] = json!("Загружен ключ типа Web app. Для десктопа лучше создать OAuth Client ID типа Desktop app в Google Cloud Console.");
    }
    Ok(status)
}

pub fn get_account_status() -> Value {
    let cfg = load_config();
    let (resolved_id, resolved_sec, source) = resolve_client_creds();
    let cid = resolved_id.unwrap_or_default();
    let now = now_unix();
    let account_val = cfg.google_account.map(|a| {
        let expired = a.expires_at.is_some_and(|exp| exp <= now + 60);
        json!({
            "email": a.email,
            "name": if a.name.is_empty() { a.email.clone() } else { a.name },
            "picture": a.picture,
            "connected_at": a.connected_at,
            "expires_at": a.expires_at,
            "expired": expired,
            "can_refresh": a.refresh_token.as_deref().is_some_and(|s| !s.is_empty())
        })
    });
    json!({
        "connected": account_val.is_some(),
        "has_client_id": !cid.is_empty(),
        "client_id_source": source,
        "client_id": if source == "saved" { cid.clone() } else { String::new() },
        "client_id_masked": if cid.is_empty() { String::new() } else { mask_client_id(&cid) },
        "has_client_secret": resolved_sec.is_some(),
        "account": account_val
    })
}

async fn fetch_userinfo(http: &Client, access_token: &str) -> Result<UserInfoResponse, String> {
    let info_resp = http
        .get(USERINFO_ENDPOINT)
        .timeout(Duration::from_secs(20))
        .bearer_auth(access_token)
        .send()
        .await
        .map_err(|e| format!("Не удалось загрузить профиль Google: {e}"))?;
    if !info_resp.status().is_success() {
        return Err(format!("Google вернул ошибку профиля ({})", info_resp.status()));
    }
    info_resp
        .json::<UserInfoResponse>()
        .await
        .map_err(|e| format!("Некорректный ответ профиля Google: {e}"))
}

pub async fn start_google_oauth(http: &Client) -> Result<Value, String> {
    let (client_id_opt, client_secret, _source) = resolve_client_creds();
    let client_id = client_id_opt
        .ok_or_else(|| "Сначала загрузи client_secret.json или укажи свой Google OAuth Desktop Client ID".to_string())?;

    OAUTH_CANCEL.store(false, Ordering::SeqCst);

    let code_verifier = random_urlsafe(32)?;
    let code_challenge = b64url_encode(&sha256(code_verifier.as_bytes()));
    let state = random_urlsafe(24)?;

    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("Не удалось открыть локальный порт для OAuth-ответа: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect_uri = format!("http://127.0.0.1:{port}/oauth2callback");

    let auth_url = format!(
        "{AUTH_ENDPOINT}?client_id={}&redirect_uri={}&response_type=code&scope={}&code_challenge={}&code_challenge_method=S256&state={}&access_type=offline&prompt=select_account",
        percent_encode(&client_id),
        percent_encode(&redirect_uri),
        percent_encode("openid email profile"),
        percent_encode(&code_challenge),
        percent_encode(&state),
    );

    open_system_browser(&auth_url)?;

    let expected_state = state.clone();
    let code = tokio::task::spawn_blocking(move || wait_for_loopback_code(listener, expected_state))
        .await
        .map_err(|e| e.to_string())??;

    let mut form_body = format!(
        "client_id={}&code={}&code_verifier={}&grant_type=authorization_code&redirect_uri={}",
        percent_encode(&client_id),
        percent_encode(&code),
        percent_encode(&code_verifier),
        percent_encode(&redirect_uri),
    );
    if let Some(secret) = client_secret {
        form_body.push_str("&client_secret=");
        form_body.push_str(&percent_encode(&secret));
    }

    let tok_resp = http
        .post(TOKEN_ENDPOINT)
        .timeout(Duration::from_secs(25))
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(form_body)
        .send()
        .await
        .map_err(|e| format!("Ошибка обмена токена Google: {e}"))?;

    if !tok_resp.status().is_success() {
        let status = tok_resp.status();
        let txt = tok_resp.text().await.unwrap_or_default();
        let safe_txt = redact_secrets(&txt);
        return Err(format!("Google отклонил обмен кода ({status}): {}", safe_txt.chars().take(180).collect::<String>()));
    }

    let token_data: TokenResponse = tok_resp
        .json()
        .await
        .map_err(|e| format!("Некорректный ответ токена Google: {e}"))?;

    let profile = fetch_userinfo(http, &token_data.access_token).await?;
    let now = now_unix();
    let expires_at = token_data.expires_in.map(|sec| now.saturating_add(sec));

    let mut updated = load_config();
    let prev_refresh = updated
        .google_account
        .as_ref()
        .filter(|prev| prev.sub == profile.sub)
        .and_then(|prev| prev.refresh_token.clone());

    updated.google_account = Some(GoogleAccount {
        sub: profile.sub,
        email: profile.email,
        name: profile.name,
        picture: profile.picture,
        connected_at: now,
        expires_at,
        access_token: Some(token_data.access_token),
        refresh_token: token_data.refresh_token.or(prev_refresh),
    });
    save_config(&updated)?;
    Ok(get_account_status())
}

pub async fn refresh_google_session(http: &Client) -> Result<Value, String> {
    let (client_id_opt, client_secret, _source) = resolve_client_creds();
    let client_id = client_id_opt.ok_or_else(|| "Google OAuth Client ID не настроен".to_string())?;
    let cfg = load_config();
    let refresh_tok = cfg
        .google_account
        .as_ref()
        .and_then(|a| a.refresh_token.clone())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Refresh-токен отсутствует — выполни повторный вход через браузер".to_string())?;

    let mut form_body = format!(
        "client_id={}&refresh_token={}&grant_type=refresh_token",
        percent_encode(&client_id),
        percent_encode(&refresh_tok),
    );
    if let Some(secret) = client_secret {
        form_body.push_str("&client_secret=");
        form_body.push_str(&percent_encode(&secret));
    }

    let resp = http
        .post(TOKEN_ENDPOINT)
        .timeout(Duration::from_secs(25))
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(form_body)
        .send()
        .await
        .map_err(|e| format!("Ошибка обновления сессии Google: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("Не удалось обновить сессию ({}) — войди повторно", resp.status()));
    }

    let token_data: TokenResponse = resp
        .json()
        .await
        .map_err(|e| format!("Некорректный ответ обновления токена: {e}"))?;

    let profile = fetch_userinfo(http, &token_data.access_token).await.ok();
    let now = now_unix();
    let mut updated = load_config();
    if let Some(acc) = updated.google_account.as_mut() {
        acc.access_token = Some(token_data.access_token);
        if let Some(new_ref) = token_data.refresh_token {
            acc.refresh_token = Some(new_ref);
        }
        acc.expires_at = token_data.expires_in.map(|sec| now.saturating_add(sec));
        if let Some(p) = profile {
            acc.name = p.name;
            acc.email = p.email;
            acc.picture = p.picture;
        }
    }
    save_config(&updated)?;
    Ok(get_account_status())
}

pub async fn sign_out_google(http: &Client) -> Result<Value, String> {
    let mut cfg = load_config();
    let revoke_tok = cfg.google_account.as_ref().and_then(|a| {
        a.refresh_token.clone().or_else(|| a.access_token.clone())
    });
    cfg.google_account = None;
    save_config(&cfg)?;

    if let Some(tok) = revoke_tok.filter(|t| !t.is_empty()) {
        let body = format!("token={}", percent_encode(&tok));
        let _ = http
            .post(REVOKE_ENDPOINT)
            .timeout(Duration::from_secs(5))
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await;
    }
    Ok(get_account_status())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc7636_pkce_s256_vector() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = b64url_encode(&sha256(verifier.as_bytes()));
        assert_eq!(challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn client_id_validation() {
        assert!(validate_client_id("123456-abc.apps.googleusercontent.com").unwrap().is_some());
        assert!(validate_client_id("").unwrap().is_none());
        assert!(validate_client_id("not-a-google-id").is_err());
        assert!(validate_client_id("bad id.apps.googleusercontent.com").is_err());
    }
}

// ============================================================================
// Официальная CLI-авторизация аккаунтов: OpenAI Codex CLI, Google Gemini CLI,
// Anthropic Claude Code. Учётные данные остаются в штатных хранилищах CLI;
// токены, пароли и секреты не копируются, не логируются и не передаются в UI.
// ============================================================================

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock, RwLock};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command as TokioCommand;
use tokio::time::timeout;

const CLI_STATUS_TIMEOUT: Duration = Duration::from_secs(10);
const CLI_LOGOUT_TIMEOUT: Duration = Duration::from_secs(12);
const CLI_LOGIN_TIMEOUT: Duration = Duration::from_secs(180);

static ACTIVE_LOGIN_PIDS: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();
static LOGIN_CANCEL_FLAGS: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
static LOGIN_AUTH_URLS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
static AUTH_STATUS_CACHE: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
static GEMINI_LAST_ERROR: OnceLock<Mutex<Option<(String, bool)>>> = OnceLock::new();

fn active_pids() -> &'static Mutex<HashMap<String, u32>> {
    ACTIVE_LOGIN_PIDS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cancel_flags() -> &'static Mutex<HashMap<String, bool>> {
    LOGIN_CANCEL_FLAGS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn auth_urls() -> &'static Mutex<HashMap<String, String>> {
    LOGIN_AUTH_URLS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn status_cache() -> &'static Mutex<HashMap<String, bool>> {
    AUTH_STATUS_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn set_cached_auth(provider: &str, authed: bool) {
    if let Ok(mut g) = status_cache().lock() {
        g.insert(provider.to_string(), authed);
    }
}

pub fn is_provider_authorized_cached(provider: &str) -> bool {
    if let Ok(g) = status_cache().lock() {
        if let Some(&val) = g.get(provider) {
            return val;
        }
    }
    false
}

pub fn record_gemini_runtime_hint(msg: Option<(String, bool)>) {
    let cell = GEMINI_LAST_ERROR.get_or_init(|| Mutex::new(None));
    if let Ok(mut g) = cell.lock() {
        *g = msg;
    }
}

fn take_gemini_runtime_hint() -> Option<(String, bool)> {
    let cell = GEMINI_LAST_ERROR.get_or_init(|| Mutex::new(None));
    cell.lock().ok().and_then(|g| g.clone())
}

fn is_login_active(provider: &str) -> bool {
    active_pids()
        .lock()
        .ok()
        .is_some_and(|g| g.contains_key(provider))
}

fn set_cancel_flag(provider: &str, value: bool) {
    if let Ok(mut g) = cancel_flags().lock() {
        g.insert(provider.to_string(), value);
    }
}

fn is_cancelled(provider: &str) -> bool {
    cancel_flags()
        .lock()
        .ok()
        .and_then(|g| g.get(provider).copied())
        .unwrap_or(false)
}

fn auth_stages() -> &'static Mutex<HashMap<String, String>> {
    static STAGES: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    STAGES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn set_auth_stage(provider: &str, stage: Option<&str>) {
    if let Ok(mut g) = auth_stages().lock() {
        match stage {
            Some(s) => {
                g.insert(provider.to_string(), s.to_string());
            }
            None => {
                g.remove(provider);
            }
        }
    }
}

fn set_active_auth_url(provider: &str, url: Option<String>) {
    if let Ok(mut g) = auth_urls().lock() {
        match url {
            Some(u) => {
                g.insert(provider.to_string(), u);
            }
            None => {
                g.remove(provider);
            }
        }
    }
}

pub fn get_active_auth_url(provider: &str) -> Value {
    let url = auth_urls()
        .lock()
        .ok()
        .and_then(|g| g.get(provider).cloned());
    let stage = auth_stages()
        .lock()
        .ok()
        .and_then(|g| g.get(provider).cloned());
    json!({
        "provider": provider,
        "login_in_progress": is_login_active(provider),
        "auth_url": url,
        "stage": stage
    })
}

fn register_login_pid(provider: &str, pid: u32) {
    if let Ok(mut g) = active_pids().lock() {
        g.insert(provider.to_string(), pid);
    }
}

fn clear_login_state(provider: &str) {
    if let Ok(mut g) = active_pids().lock() {
        g.remove(provider);
    }
    set_active_auth_url(provider, None);
    set_auth_stage(provider, None);
}

fn kill_pid_safely(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(unix)]
    {
        let pid_s = pid.to_string();
        let _ = StdCommand::new("pkill")
            .args(["-TERM", "-P", &pid_s])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = StdCommand::new("kill")
            .args(["-TERM", &pid_s])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        std::thread::sleep(Duration::from_millis(120));
        let _ = StdCommand::new("pkill")
            .args(["-KILL", "-P", &pid_s])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = StdCommand::new("kill")
            .args(["-KILL", &pid_s])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let pid_s = pid.to_string();
        let _ = StdCommand::new("taskkill")
            .args(["/F", "/T", "/PID", &pid_s])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000)
            .status();
    }
}

/// Убирает из текста возможные токены, ключи API, JWT и OAuth-параметры перед показом в UI.
pub fn redact_secrets(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    // Удаляем ANSI escape-последовательности (CSI)
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            i += 2;
            while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                i += 1;
            }
            if i < bytes.len() {
                i += 1;
            }
            continue;
        }
        let ch = raw[i..].chars().next().unwrap_or(' ');
        cleaned.push(ch);
        i += ch.len_utf8();
    }

    let prefixes = [
        "sk-ant-",
        "sk-proj-",
        "sk-svcacct-",
        "sk-",
        "AIza",
        "AQ.",
        "ya29.",
        "eyJhbGci",
        "gho_",
        "ghp_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "xoxr-",
        "ntn_",
        "secret_",
        "sl.",
        "access_token=",
        "refresh_token=",
        "id_token=",
        "client_secret=",
        "password=",
        "api_key=",
        "apikey=",
        "code=",
    ];
    let mut out = String::with_capacity(cleaned.len());
    let mut rest = cleaned.as_str();
    let mut prev_bearer = false;
    while !rest.is_empty() {
        let split_at = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '?' | '&' | ',' | ';'))
            .unwrap_or(rest.len());
        let tok = &rest[..split_at];
        if !tok.is_empty() {
            let low = tok.to_ascii_lowercase();
            if prev_bearer {
                out.push_str("[redacted]");
                prev_bearer = false;
            } else if low == "bearer" {
                out.push_str(tok);
                prev_bearer = true;
            } else if prefixes.iter().any(|p| tok.starts_with(p) || low.starts_with(&p.to_ascii_lowercase())) && tok.len() >= 10 {
                if let Some((k, _)) = tok.split_once('=') {
                    out.push_str(k);
                    out.push_str("=[redacted]");
                } else {
                    out.push_str("[redacted]");
                }
            } else if let Some(scheme_pos) = tok.find("://") {
                let after = &tok[scheme_pos + 3..];
                let auth_end = after.find(|c| matches!(c, '/' | '?' | '#')).unwrap_or(after.len());
                let authority = &after[..auth_end];
                if let Some(at_pos) = authority.rfind('@') {
                    out.push_str(&tok[..scheme_pos + 3]);
                    out.push_str("[redacted]@");
                    out.push_str(&after[at_pos + 1..]);
                } else {
                    out.push_str(tok);
                }
            } else {
                out.push_str(tok);
            }
        }
        rest = &rest[split_at..];
        if let Some(delim) = rest.chars().next() {
            out.push(delim);
            if !delim.is_whitespace() {
                prev_bearer = false;
            }
            rest = &rest[delim.len_utf8()..];
        }
    }
    if let Some(pw) = crate::config::active_proxy_password_for_redaction() {
        out = out.replace(&pw, "[redacted]");
        let encoded = crate::config::percent_encode_userinfo(&pw);
        if encoded.len() >= 3 {
            out = out.replace(&encoded, "[redacted]");
        }
    }
    out
}

pub(crate) fn strip_provider_api_key_envs(cmd: &mut TokioCommand, provider: &str) {
    configure_hidden_window(cmd);
    match provider {
        "gemini" => {
            cmd.env_remove("GEMINI_API_KEY").env_remove("GOOGLE_API_KEY").env_remove("ANTIGRAVITY_API_KEY");
        }
        "openai" => {
            cmd.env_remove("OPENAI_API_KEY");
        }
        "anthropic" => {
            cmd.env_remove("ANTHROPIC_API_KEY")
                .env_remove("ANTHROPIC_AUTH_TOKEN");
        }
        _ => {}
    }
    crate::config::apply_proxy_env_tokio(cmd);
}

/// Applies per-account session directory isolation for official CLIs without ever modifying
/// default `~/.codex`, `~/.claude`, or `~/.gemini` credentials.
pub(crate) fn apply_isolated_cli_env(cmd: &mut TokioCommand, provider: &str, isolated_home: Option<&str>) {
    let Some(home_raw) = isolated_home.map(str::trim).filter(|s| !s.is_empty()) else {
        return;
    };
    let home_path = std::path::Path::new(home_raw);
    let _ = std::fs::create_dir_all(home_path);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(home_path, std::fs::Permissions::from_mode(0o700));
    }
    match provider {
        "openai" => {
            cmd.env("CODEX_HOME", home_path);
        }
        "anthropic" => {
            cmd.env("CLAUDE_CONFIG_DIR", home_path);
        }
        "gemini" => {
            cmd.env("GEMINI_CLI_HOME", home_path);
            cmd.env("XDG_CONFIG_HOME", home_path.join("config"));
            cmd.env("XDG_DATA_HOME", home_path.join("data"));
        }
        _ => {}
    }
}

pub(crate) fn strip_win_verbatim(path: PathBuf) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        let s = path.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r#"\\?\UNC\"#) {
            return PathBuf::from(format!(r#"\\{rest}"#));
        }
        if let Some(rest) = s.strip_prefix(r#"\\?\"#) {
            return PathBuf::from(rest);
        }
    }
    path
}

/// На Windows разворачивает npm-обёртки `.cmd`/`.bat` в прямой запуск `.exe` или `node.exe <script.js>`,
/// чтобы избежать ошибки Rust `batch file arguments are invalid` и лимита 8191 символ у `cmd.exe`.
pub(crate) fn resolve_windows_cli_command(bin: &Path) -> (PathBuf, Vec<String>) {
    #[cfg(target_os = "windows")]
    {
        let ext = bin
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        if ext == "cmd" || ext == "bat" {
            let exe_sibling = bin.with_extension("exe");
            if is_executable_file(&exe_sibling) {
                return (strip_win_verbatim(exe_sibling), Vec::new());
            }
            if let Ok(raw) = std::fs::read_to_string(bin) {
                let parent = bin.parent().unwrap_or_else(|| Path::new("."));
                let mut js_target: Option<PathBuf> = None;
                for token in raw.split('"') {
                    let t = token.trim();
                    let low = t.to_ascii_lowercase();
                    if low.ends_with(".js") || low.ends_with(".mjs") || low.ends_with(".cjs") {
                        let rel = t
                            .replace(r#"%dp0%\"#, "")
                            .replace("%dp0%/", "")
                            .replace("%~dp0", "")
                            .replace("%dp0%", "");
                        let cand = parent.join(rel.trim_start_matches(['\\', '/']));
                        if cand.is_file() {
                            js_target = Some(strip_win_verbatim(cand));
                            break;
                        }
                    }
                }
                if let Some(script) = js_target {
                    let mut node_cands: Vec<PathBuf> = vec![parent.join("node.exe")];
                    for dir in extended_path_env(Some(bin)).split(';') {
                        if !dir.is_empty() {
                            node_cands.push(PathBuf::from(dir).join("node.exe"));
                        }
                    }
                    if let Some(node_exe) = node_cands.into_iter().find(|p| is_executable_file(p)) {
                        return (
                            strip_win_verbatim(node_exe),
                            vec![script.to_string_lossy().into_owned()],
                        );
                    }
                }
            }
        }
        return (strip_win_verbatim(bin.to_path_buf()), Vec::new());
    }
    #[cfg(not(target_os = "windows"))]
    {
        (bin.to_path_buf(), Vec::new())
    }
}

pub(crate) fn configure_hidden_window(cmd: &mut TokioCommand) {
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(0x0800_0000);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = cmd;
    }
}

fn push_unique_dir(parts: &mut Vec<String>, dir: PathBuf) {
    if !dir.is_dir() {
        return;
    }
    let s = dir.to_string_lossy().into_owned();
    if !s.is_empty() && !parts.iter().any(|x| x == &s) {
        parts.push(s);
    }
}

/// Расширенный PATH для запуска CLI из GUI-приложения (Finder на macOS и ярлыки Windows
/// часто не наследуют Homebrew, nvm, fnm, Volta, pnpm, bun и ~/.local/bin).
pub fn extended_path_env(extra_bin: Option<&Path>) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(parent) = extra_bin.and_then(|b| b.parent()) {
        push_unique_dir(&mut parts, parent.to_path_buf());
    }

    #[cfg(not(target_os = "windows"))]
    {
        if let Some(home) = dirs::home_dir() {
            for rel in [
                ".prism-black/tools/node/bin",
                ".local/bin",
                ".claude/local",
                ".npm-global/bin",
                ".volta/bin",
                ".bun/bin",
                ".yarn/bin",
                ".asdf/shims",
                ".local/share/mise/shims",
                "Library/pnpm",
                ".pnpm-global/bin",
                ".cargo/bin",
                "bin",
            ] {
                push_unique_dir(&mut parts, home.join(rel));
            }
            for multi_root in [
                home.join(".nvm").join("versions").join("node"),
                home.join(".local").join("state").join("fnm_multishells"),
            ] {
                if let Ok(entries) = std::fs::read_dir(&multi_root) {
                    let mut vers: Vec<PathBuf> = entries
                        .filter_map(|e| e.ok().map(|x| x.path().join("bin")))
                        .filter(|p| p.is_dir())
                        .collect();
                    vers.sort();
                    vers.reverse();
                    for v in vers {
                        push_unique_dir(&mut parts, v);
                    }
                }
            }
        }
        for fixed in [
            "/Applications/Antigravity.app/Contents/Resources/app/bin",
            "/opt/homebrew/bin",
            "/opt/homebrew/sbin",
            "/usr/local/bin",
            "/usr/local/sbin",
            "/usr/bin",
            "/bin",
            "/usr/sbin",
            "/sbin",
        ] {
            let s = fixed.to_string();
            if !parts.iter().any(|x| x == &s) {
                parts.push(s);
            }
        }
        if let Ok(cur) = std::env::var("PATH") {
            for seg in cur.split(':') {
                if !seg.is_empty() && !parts.iter().any(|x| x == seg) {
                    parts.push(seg.to_string());
                }
            }
        }
        parts.join(":")
    }

    #[cfg(target_os = "windows")]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            push_unique_dir(&mut parts, PathBuf::from(&appdata).join("npm"));
        }
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let lb = PathBuf::from(&local);
            push_unique_dir(&mut parts, lb.join("agy").join("bin"));
            push_unique_dir(&mut parts, lb.join("Antigravity"));
            push_unique_dir(&mut parts, lb.join("Programs").join("claude"));
            push_unique_dir(&mut parts, lb.join("Programs").join("OpenAI").join("Codex").join("bin"));
            push_unique_dir(&mut parts, lb.join("pnpm"));
            push_unique_dir(&mut parts, lb.join("Volta").join("bin"));
            push_unique_dir(&mut parts, lb.join("fnm_multishells"));
        }
        if let Ok(nvm_sym) = std::env::var("NVM_SYMLINK") {
            push_unique_dir(&mut parts, PathBuf::from(nvm_sym));
        }
        if let Some(home) = dirs::home_dir() {
            push_unique_dir(&mut parts, home.join("AppData").join("Roaming").join("npm"));
            push_unique_dir(&mut parts, home.join(".local").join("bin"));
            push_unique_dir(&mut parts, home.join(".claude").join("local"));
            push_unique_dir(&mut parts, home.join(".bun").join("bin"));
            push_unique_dir(&mut parts, home.join(".cargo").join("bin"));
        }
        for env_pf in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Ok(pf) = std::env::var(env_pf) {
                push_unique_dir(&mut parts, PathBuf::from(pf).join("nodejs"));
            }
        }
        if let Ok(cur) = std::env::var("PATH") {
            for seg in cur.split(';') {
                if !seg.is_empty() && !parts.iter().any(|x| x == seg) {
                    parts.push(seg.to_string());
                }
            }
        }
        parts.join(";")
    }
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

static PREFERRED_CODEX_BIN: OnceLock<RwLock<Option<PathBuf>>> = OnceLock::new();

pub(crate) fn set_preferred_codex_binary(path: Option<PathBuf>) {
    let lock = PREFERRED_CODEX_BIN.get_or_init(|| RwLock::new(None));
    if let Ok(mut g) = lock.write() {
        *g = path;
    }
}

pub(crate) fn find_all_cli_binaries(name: &str) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    let mut seen: Vec<PathBuf> = Vec::new();
    if !matches!(name, "agy" | "gemini" | "codex" | "claude") {
        return found;
    }
    let path_str = extended_path_env(None);
    #[cfg(target_os = "windows")]
    let sep = ';';
    #[cfg(not(target_os = "windows"))]
    let sep = ':';

    let mut push_unique = |cand: PathBuf| {
        if !is_executable_file(&cand) {
            return;
        }
        let key = std::fs::canonicalize(&cand).unwrap_or_else(|_| cand.clone());
        if !seen.iter().any(|s| s == &key) {
            seen.push(key);
            found.push(cand);
        }
    };

    for dir in path_str.split(sep) {
        if dir.is_empty() {
            continue;
        }
        let base = Path::new(dir);
        #[cfg(target_os = "windows")]
        {
            for ext in ["exe", "cmd", "bat"] {
                push_unique(base.join(format!("{name}.{ext}")));
            }
        }
        push_unique(base.join(name));
    }
    found
}

pub fn find_cli_binary(name: &str) -> Option<PathBuf> {
    if !matches!(name, "agy" | "gemini" | "codex" | "claude") {
        return None;
    }
    if name == "codex" {
        if let Some(lock) = PREFERRED_CODEX_BIN.get() {
            if let Ok(g) = lock.read() {
                if let Some(ref p) = *g {
                    if is_executable_file(p) {
                        return Some(p.clone());
                    }
                }
            }
        }
    }
    find_all_cli_binaries(name).into_iter().next()
}

pub(crate) fn display_short_path(path: &Path) -> String {
    if let Some(home) = dirs::home_dir() {
        if let Ok(rel) = path.strip_prefix(&home) {
            return format!("~/{}", rel.to_string_lossy());
        }
    }
    path.to_string_lossy().into_owned()
}

pub fn gemini_home_dir() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("GEMINI_CLI_HOME") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.file_name().and_then(|n| n.to_str()) == Some(".gemini") {
                return Some(p);
            }
            return Some(p.join(".gemini"));
        }
    }
    dirs::home_dir().map(|h| h.join(".gemini"))
}

fn validate_cloud_project(raw: &str) -> Result<Option<String>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() > 128
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
    {
        return Err("Некорректный ID проекта Google Cloud (допустимы латиница, цифры, -, _, ., :)".to_string());
    }
    Ok(Some(trimmed.to_string()))
}

fn read_dotenv_var(path: &Path, key: &str) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let t = t.strip_prefix("export ").map(str::trim).unwrap_or(t);
        if let Some((k, v)) = t.split_once('=') {
            if k.trim() == key {
                let unq = v.trim().trim_matches('"').trim_matches('\'').trim();
                if !unq.is_empty() {
                    return Some(unq.to_string());
                }
            }
        }
    }
    None
}

pub fn effective_google_cloud_project() -> Option<String> {
    let cfg = load_config();
    if let Some(p) = cfg
        .google_cloud_project
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(p.to_string());
    }
    for var in ["GOOGLE_CLOUD_PROJECT", "GOOGLE_CLOUD_PROJECT_ID"] {
        if let Ok(v) = std::env::var(var) {
            if let Ok(Some(valid)) = validate_cloud_project(&v) {
                return Some(valid);
            }
        }
    }
    if let Some(gdir) = gemini_home_dir() {
        let env_file = gdir.join(".env");
        if let Some(v) = read_dotenv_var(&env_file, "GOOGLE_CLOUD_PROJECT")
            .or_else(|| read_dotenv_var(&env_file, "GOOGLE_CLOUD_PROJECT_ID"))
        {
            if let Ok(Some(valid)) = validate_cloud_project(&v) {
                return Some(valid);
            }
        }
    }
    None
}

pub async fn save_google_cloud_project(raw: &str) -> Result<Value, String> {
    let validated = validate_cloud_project(raw)?;
    let mut cfg = load_config();
    cfg.google_cloud_project = validated;
    save_config(&cfg)?;
    record_gemini_runtime_hint(None);
    crate::models::invalidate_model_cache(Some("gemini"));
    Ok(check_cli_auth_status("gemini").await)
}

#[cfg(target_os = "macos")]
fn macos_keychain_entry_exists(service: &str) -> bool {
    // Без флага -w: проверяем только факт наличия записи, содержимое секрета никогда не читается.
    StdCommand::new("security")
        .args(["find-generic-password", "-s", service])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(target_os = "macos")]
fn macos_keychain_delete_entry(service: &str) {
    let _ = StdCommand::new("security")
        .args(["delete-generic-password", "-s", service])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn provider_meta_tuple(provider: &str) -> Option<(&'static str, &'static str, &'static str, &'static str)> {
    match provider {
        "gemini" => Some(("agy", "Antigravity CLI", if cfg!(target_os = "windows") { "irm https://antigravity.google/cli/install.ps1 | iex" } else { "curl -fsSL https://antigravity.google/cli/install.sh | bash" }, "https://antigravity.google/")),
        "openai" => Some(("codex", "Codex CLI", "npm install -g @openai/codex", "https://chatgpt.com/")),
        "anthropic" => Some(("claude", "Claude Code", "npm install -g @anthropic-ai/claude-code", "https://claude.ai/")),
        _ => None,
    }
}

fn missing_status_json(provider: &str, cli_name: &str, install_cmd: &str, web_url: &str) -> Value {
    set_cached_auth(provider, false);
    json!({
        "provider": provider,
        "cli_installed": false,
        "cli_name": cli_name,
        "cli_path": null,
        "state": "cli_missing",
        "authenticated": false,
        "auth_method": "none",
        "account_label": null,
        "detail": format!("{cli_name} не найден в системе"),
        "error": format!("Установи официальный {cli_name}: {install_cmd}"),
        "needs_cloud_project": false,
        "cloud_project": if provider == "gemini" { effective_google_cloud_project() } else { None },
        "install_cmd": install_cmd,
        "web_url": web_url,
        "login_in_progress": is_login_active(provider),
        "auth_url": null
    })
}

fn parse_codex_status_output(success: bool, stdout: &str, stderr: &str) -> (&'static str, bool, &'static str, Option<String>, String, Option<String>) {
    let combined_raw = format!("{stdout}\n{stderr}");
    let combined = redact_secrets(&combined_raw).trim().to_string();
    let low = combined.to_ascii_lowercase();

    if success {
        if low.contains("not logged in") || low.contains("logged out") {
            return (
                "unauthenticated",
                false,
                "none",
                None,
                "Выход выполнен — войди через ChatGPT".to_string(),
                None,
            );
        }
        if low.contains("api key") && !low.contains("chatgpt") {
            return (
                "authenticated",
                true,
                "api_key",
                Some("API key (Codex)".to_string()),
                "Codex CLI авторизован через API-ключ".to_string(),
                None,
            );
        }
        let label = extract_email_hint(&combined).or_else(|| Some("Подписка ChatGPT".to_string()));
        return (
            "authenticated",
            true,
            "chatgpt_oauth",
            label,
            "Вход через аккаунт ChatGPT выполнен (Codex CLI)".to_string(),
            None,
        );
    }

    if low.contains("expired") || low.contains("revoked") || low.contains("invalid_grant") || low.contains("401") || low.contains("refresh") {
        return (
            "expired",
            false,
            "none",
            None,
            "Сессия ChatGPT истекла".to_string(),
            Some("Срок действия сессии Codex истёк — нажми «Войти через ChatGPT» для повторного входа.".to_string()),
        );
    }
    if low.contains("not logged in") || low.contains("no credentials") || low.contains("unauthenticated") || low.contains("logged out") || combined.is_empty() {
        return (
            "unauthenticated",
            false,
            "none",
            None,
            "Не выполнен вход".to_string(),
            None,
        );
    }
    let short: String = combined.lines().next().unwrap_or("").chars().take(180).collect();
    (
        "error",
        false,
        "unknown",
        None,
        "Не удалось проверить сессию Codex".to_string(),
        Some(short),
    )
}

fn parse_claude_status_json(success: bool, stdout: &str, stderr: &str) -> (&'static str, bool, &'static str, Option<String>, String, Option<String>, Option<String>) {
    let combined_raw = format!("{stdout}\n{stderr}");
    let combined = redact_secrets(&combined_raw).trim().to_string();
    let low = combined.to_ascii_lowercase();

    if low.contains("unknown command") && low.contains("auth") {
        return (
            "error",
            false,
            "unknown",
            None,
            "Устаревшая версия Claude Code".to_string(),
            Some("Обнови Claude Code (claude update или npm install -g @anthropic-ai/claude-code), чтобы поддерживать claude auth status/login.".to_string()),
            None,
        );
    }

    // Официальный формат `claude auth status` возвращает JSON (собираем только несекретные поля отображения).
    if let Some(json_start) = stdout.find('{') {
        if let Some(v) = serde_json::Deserializer::from_str(&stdout[json_start..]).into_iter::<Value>().next().and_then(Result::ok) {
            let logged_in = v.get("loggedIn").and_then(Value::as_bool).unwrap_or(success);
            let method_raw = v
                .get("authMethod")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            let email = v
                .get("email")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.contains('@'))
                .map(str::to_string);
            let org = v
                .get("orgName")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let sub_type = v
                .get("subscriptionType")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);

            if logged_in {
                let method = if method_raw.contains("api") { "api_key" } else { "claude_oauth" };
                let sub_out = sub_type.clone();
                let label = email.or(sub_type).or(org).or_else(|| Some("Claude.ai".to_string()));
                let detail = if method == "api_key" {
                    "Claude Code использует ключ API".to_string()
                } else {
                    "Вход через аккаунт Claude выполнен (Claude Code)".to_string()
                };
                return ("authenticated", true, method, label, detail, None, sub_out);
            }
            if low.contains("expired") || low.contains("revoked") || low.contains("401") {
                return (
                    "expired",
                    false,
                    "none",
                    None,
                    "Сессия Claude истекла".to_string(),
                    Some("Срок действия сессии Claude Code истёк — войди повторно.".to_string()),
                    sub_type,
                );
            }
            return ("unauthenticated", false, "none", None, "Не выполнен вход".to_string(), None, sub_type);
        }
    }

    if success && !low.contains("not logged in") && !low.contains("logged out") {
        let label = extract_email_hint(&combined).or_else(|| Some("Claude.ai".to_string()));
        return (
            "authenticated",
            true,
            "claude_oauth",
            label,
            "Вход через аккаунт Claude выполнен (Claude Code)".to_string(),
            None,
            None,
        );
    }
    if low.contains("expired") || low.contains("revoked") || low.contains("invalid_grant") || low.contains("401") {
        return (
            "expired",
            false,
            "none",
            None,
            "Сессия Claude истекла".to_string(),
            Some("Срок действия сессии Claude Code истёк — нажми «Войти через Claude».".to_string()),
            None,
        );
    }
    if low.contains("not logged in") || low.contains("logged out") || low.contains("unauthenticated") || combined.is_empty() {
        return ("unauthenticated", false, "none", None, "Не выполнен вход".to_string(), None, None);
    }
    let short: String = combined.lines().next().unwrap_or("").chars().take(180).collect();
    (
        "error",
        false,
        "unknown",
        None,
        "Не удалось проверить сессию Claude".to_string(),
        Some(short),
        None,
    )
}

pub(crate) fn extract_email_hint(text: &str) -> Option<String> {
    for raw_tok in text.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '<' | '>' | '"' | '\'' | ',' | ';')) {
        let t = raw_tok.trim_matches('.');
        if let Some((local, domain)) = t.split_once('@') {
            if !local.is_empty() && domain.contains('.') && !domain.contains('@') && t.len() <= 120 {
                return Some(t.to_string());
            }
        }
    }
    None
}

async fn check_codex_status(bin: &Path, install_cmd: &str, web_url: &str) -> Value {
    let path_env = extended_path_env(Some(bin));
    let mut cmd = TokioCommand::new(bin);
    cmd.args(["login", "status"])
        .env("PATH", &path_env)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    strip_provider_api_key_envs(&mut cmd, "openai");
    configure_hidden_window(&mut cmd);

    let active_url = auth_urls().lock().ok().and_then(|g| g.get("openai").cloned());
    let (state_s, authed, method, label, detail, err) = match timeout(CLI_STATUS_TIMEOUT, cmd.output()).await {
        Ok(Ok(out)) => {
            let so = String::from_utf8_lossy(&out.stdout);
            let se = String::from_utf8_lossy(&out.stderr);
            parse_codex_status_output(out.status.success(), &so, &se)
        }
        Ok(Err(e)) => (
            "error",
            false,
            "unknown",
            None,
            "Ошибка запуска Codex CLI".to_string(),
            Some(redact_secrets(&e.to_string())),
        ),
        Err(_) => (
            "error",
            false,
            "unknown",
            None,
            "Тайм-аут проверки Codex CLI".to_string(),
            Some("Команда `codex login status` не ответила за 10 с.".to_string()),
        ),
    };
    set_cached_auth("openai", authed);
    json!({
        "provider": "openai",
        "cli_installed": true,
        "cli_name": "Codex CLI",
        "cli_path": display_short_path(bin),
        "state": state_s,
        "authenticated": authed,
        "auth_method": method,
        "account_label": label,
        "detail": detail,
        "error": err,
        "needs_cloud_project": false,
        "cloud_project": null,
        "install_cmd": install_cmd,
        "web_url": web_url,
        "login_in_progress": is_login_active("openai"),
        "auth_url": active_url
    })
}

async fn check_claude_status(bin: &Path, install_cmd: &str, web_url: &str) -> Value {
    let path_env = extended_path_env(Some(bin));
    let mut cmd = TokioCommand::new(bin);
    cmd.args(["auth", "status"])
        .env("PATH", &path_env)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    strip_provider_api_key_envs(&mut cmd, "anthropic");
    configure_hidden_window(&mut cmd);

    let active_url = auth_urls().lock().ok().and_then(|g| g.get("anthropic").cloned());
    let (state_s, authed, method, label, detail, err, sub_type) = match timeout(CLI_STATUS_TIMEOUT, cmd.output()).await {
        Ok(Ok(out)) => {
            let so = String::from_utf8_lossy(&out.stdout);
            let se = String::from_utf8_lossy(&out.stderr);
            parse_claude_status_json(out.status.success(), &so, &se)
        }
        Ok(Err(e)) => (
            "error",
            false,
            "unknown",
            None,
            "Ошибка запуска Claude Code".to_string(),
            Some(redact_secrets(&e.to_string())),
            None,
        ),
        Err(_) => (
            "error",
            false,
            "unknown",
            None,
            "Тайм-аут проверки Claude Code".to_string(),
            Some("Команда `claude auth status` не ответила за 10 с.".to_string()),
            None,
        ),
    };
    set_cached_auth("anthropic", authed);
    json!({
        "provider": "anthropic",
        "cli_installed": true,
        "cli_name": "Claude Code",
        "engine": "claude",
        "subscription_type": sub_type,
        "cli_path": display_short_path(bin),
        "state": state_s,
        "authenticated": authed,
        "auth_method": method,
        "account_label": label,
        "detail": detail,
        "error": err,
        "needs_cloud_project": false,
        "cloud_project": null,
        "install_cmd": install_cmd,
        "web_url": web_url,
        "login_in_progress": is_login_active("anthropic"),
        "auth_url": active_url
    })
}

fn check_gemini_status(bin: &Path, install_cmd: &str, web_url: &str) -> Value {
    let gdir = gemini_home_dir();
    let cloud_project = effective_google_cloud_project();
    let runtime_hint = take_gemini_runtime_hint();
    let needs_gcp = runtime_hint.as_ref().is_some_and(|(_, gcp)| *gcp) && cloud_project.is_none();
    let hint_err = if needs_gcp {
        runtime_hint.as_ref().map(|(m, _)| m.clone())
    } else {
        None
    };

    let selected_type = gdir
        .as_ref()
        .and_then(|d| std::fs::read(d.join("settings.json")).ok())
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| {
            v.pointer("/security/auth/selectedType")
                .or_else(|| v.get("selectedAuthType"))
                .and_then(Value::as_str)
                .map(|s| s.to_ascii_lowercase())
        });

    // Читаем только несекретный email активного аккаунта для отображения пользователю.
    let active_email = gdir
        .as_ref()
        .and_then(|d| std::fs::read(d.join("google_accounts.json")).ok())
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| {
            v.get("active")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.contains('@'))
                .map(str::to_string)
        });

    let creds_path = gdir.as_ref().map(|d| d.join("oauth_creds.json"));
    let mut state_s = "unauthenticated";
    let mut authed = false;
    let mut method = "none";
    let mut detail = "Не выполнен вход".to_string();
    let mut err: Option<String> = hint_err;

    if let Some(cp) = creds_path.filter(|p| p.is_file()) {
        // Проверяем только структурную валидность и expiry_date; значения токенов никуда не копируются.
        match std::fs::read(&cp).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
            Some(v) => {
                let has_refresh = v
                    .get("refresh_token")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty());
                let has_access = v
                    .get("access_token")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty());
                let exp_secs = v.get("expiry_date").and_then(Value::as_u64).map(|raw| {
                    if raw > 1_000_000_000_000 {
                        raw / 1000
                    } else {
                        raw
                    }
                });
                let now = now_unix();
                if has_refresh || (has_access && exp_secs.map_or(true, |e| e > now + 60)) {
                    state_s = "authenticated";
                    authed = true;
                    method = "google_oauth";
                    detail = if needs_gcp {
                        "Google-аккаунт найден, но требуется GOOGLE_CLOUD_PROJECT".to_string()
                    } else {
                        "Вход через Google выполнен (Gemini CLI)".to_string()
                    };
                } else if has_access {
                    state_s = "expired";
                    detail = "Сессия Google истекла".to_string();
                    err = Some("Срок действия OAuth-токена Gemini CLI истёк — нажми «Войти через Google» для обновления.".to_string());
                } else {
                    state_s = "unauthenticated";
                    detail = "Файл сессии Gemini CLI не содержит активного входа".to_string();
                }
            }
            None => {
                state_s = "error";
                detail = "Повреждён файл сессии Gemini CLI".to_string();
                err = Some("Нажми «Выйти», затем «Войти через Google», чтобы пересоздать сессию.".to_string());
            }
        }
    } else {
        #[cfg(target_os = "macos")]
        let in_keychain = macos_keychain_entry_exists("gemini-cli-oauth")
            || macos_keychain_entry_exists("gemini-cli-google-oauth");
        #[cfg(not(target_os = "macos"))]
        let in_keychain = false;

        if in_keychain {
            state_s = "authenticated";
            authed = true;
            method = "google_oauth";
            detail = if needs_gcp { "Google-аккаунт найден, но требуется GOOGLE_CLOUD_PROJECT".to_string() } else { "Вход через Google выполнен (хранилище ключей macOS)".to_string() };
        } else if selected_type.as_deref().is_some_and(|t| t.contains("api-key")) {
            detail = "В Gemini CLI сейчас выбран режим API-ключа".to_string();
            err = Some("Нажми «Войти через Google» и выбери «Login with Google» (или выполни /auth).".to_string());
        }
    }

    if authed && selected_type.as_deref().is_some_and(|t| t.contains("api-key")) {
        detail = "Сессия Google найдена (в Gemini CLI выбран режим API-ключа — переключи через /auth)".to_string();
    }

    set_cached_auth("gemini", authed);
    json!({
        "provider": "gemini",
        "cli_installed": true,
        "cli_name": "Gemini CLI",
        "engine": "gemini",
        "agy_installed": false,
        "legacy_gemini_installed": true,
        "agy_upgrade_recommended": authed && cloud_project.is_none(),
        "cli_path": display_short_path(bin),
        "state": state_s,
        "authenticated": authed,
        "auth_method": method,
        "account_label": if authed { active_email.or_else(|| Some("Google OAuth".to_string())) } else { None },
        "detail": detail,
        "error": err,
        "needs_cloud_project": needs_gcp,
        "cloud_project": cloud_project,
        "install_cmd": install_cmd,
        "web_url": web_url,
        "login_in_progress": is_login_active("gemini"),
        "auth_url": null
    })
}

async fn check_agy_status(bin: &Path, install_cmd: &str, web_url: &str) -> Value {
    let path_env = extended_path_env(Some(bin));
    let mut cmd = TokioCommand::new(bin);
    cmd.args(["login", "--status"])
        .env("PATH", &path_env)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    strip_provider_api_key_envs(&mut cmd, "gemini");
    configure_hidden_window(&mut cmd);

    let active_url = auth_urls().lock().ok().and_then(|g| g.get("gemini").cloned());
    let (state_s, authed, method, label, detail, err) = match timeout(CLI_STATUS_TIMEOUT, cmd.output()).await {
        Ok(Ok(out)) => {
            let so = String::from_utf8_lossy(&out.stdout);
            let se = String::from_utf8_lossy(&out.stderr);
            let combined = redact_secrets(&format!("{so}\n{se}")).trim().to_string();
            let low = combined.to_ascii_lowercase();
            if out.status.success() && !low.contains("not logged in") && !low.contains("logged out") && !low.contains("unauthenticated") {
                let lbl = extract_email_hint(&combined).or_else(|| Some("Google · Antigravity".to_string()));
                ("authenticated", true, "antigravity_oauth", lbl, "Вход через Google выполнен (Antigravity CLI)".to_string(), None)
            } else if low.contains("unknown flag") || low.contains("unknown command") {
                // Старая версия agy (< 1.5.28) без `agy login --status` — пробуем `agy models` как косвенную проверку.
                let mut mcmd = TokioCommand::new(bin);
                mcmd.arg("models")
                    .env("PATH", &path_env)
                    .env("NO_COLOR", "1")
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .kill_on_drop(true);
                strip_provider_api_key_envs(&mut mcmd, "gemini");
                configure_hidden_window(&mut mcmd);
                match timeout(CLI_STATUS_TIMEOUT, mcmd.output()).await {
                    Ok(Ok(mo)) if mo.status.success() && !String::from_utf8_lossy(&mo.stdout).trim().is_empty() => {
                        ("authenticated", true, "antigravity_oauth", Some("Google · Antigravity".to_string()), "Вход через Google выполнен (Antigravity CLI)".to_string(), None)
                    }
                    _ => ("unauthenticated", false, "none", None, "Не выполнен вход (обнови agy: agy update)".to_string(), None),
                }
            } else if low.contains("expired") || low.contains("revoked") || low.contains("401") {
                ("expired", false, "none", None, "Сессия Google истекла".to_string(), Some("Нажми «Войти через Google» для повторного входа.".to_string()))
            } else {
                ("unauthenticated", false, "none", None, "Не выполнен вход".to_string(), None)
            }
        }
        Ok(Err(e)) => (
            "error",
            false,
            "unknown",
            None,
            "Ошибка запуска Antigravity CLI".to_string(),
            Some(redact_secrets(&e.to_string())),
        ),
        Err(_) => (
            "error",
            false,
            "unknown",
            None,
            "Тайм-аут проверки Antigravity CLI".to_string(),
            Some("Команда `agy login --status` не ответила за 10 с.".to_string()),
        ),
    };
    set_cached_auth("gemini", authed);
    json!({
        "provider": "gemini",
        "cli_installed": true,
        "cli_name": "Antigravity CLI",
        "engine": "agy",
        "agy_installed": true,
        "legacy_gemini_installed": find_cli_binary("gemini").is_some(),
        "agy_upgrade_recommended": false,
        "cli_path": display_short_path(bin),
        "state": state_s,
        "authenticated": authed,
        "auth_method": method,
        "account_label": label,
        "detail": detail,
        "error": err,
        "needs_cloud_project": false,
        "cloud_project": effective_google_cloud_project(),
        "install_cmd": install_cmd,
        "web_url": web_url,
        "login_in_progress": is_login_active("gemini"),
        "auth_url": active_url
    })
}

pub async fn check_cli_auth_status(provider: &str) -> Value {
    let Some((bin_name, cli_name, install_cmd, web_url)) = provider_meta_tuple(provider) else {
        return json!({
            "provider": provider,
            "cli_installed": false,
            "state": "error",
            "authenticated": false,
            "error": "Неподдерживаемый провайдер"
        });
    };
    if provider == "gemini" {
        if let Some(agy_bin) = find_cli_binary("agy") {
            return check_agy_status(&agy_bin, install_cmd, web_url).await;
        }
        if let Some(gem_bin) = find_cli_binary("gemini") {
            return tokio::task::spawn_blocking(move || check_gemini_status(&gem_bin, install_cmd, web_url))
                .await
                .unwrap_or_else(|_| missing_status_json("gemini", cli_name, install_cmd, web_url));
        }
        let mut miss = missing_status_json("gemini", cli_name, install_cmd, web_url);
        miss["agy_installed"] = json!(false);
        miss["legacy_gemini_installed"] = json!(false);
        return miss;
    }
    let Some(bin) = find_cli_binary(bin_name) else {
        return missing_status_json(provider, cli_name, install_cmd, web_url);
    };
    match provider {
        "openai" => check_codex_status(&bin, install_cmd, web_url).await,
        "anthropic" => check_claude_status(&bin, install_cmd, web_url).await,
        _ => missing_status_json(provider, cli_name, install_cmd, web_url),
    }
}

pub async fn is_cli_ready_for_call(provider: &str) -> bool {
    let st = check_cli_auth_status(provider).await;
    st.get("authenticated").and_then(Value::as_bool).unwrap_or(false)
}

pub async fn check_all_cli_auth_sessions() -> Value {
    // Запускаем проверки параллельно через tokio::spawn (без требования feature "macros").
    let hg = tokio::spawn(async { check_cli_auth_status("gemini").await });
    let ho = tokio::spawn(async { check_cli_auth_status("openai").await });
    let ha = tokio::spawn(async { check_cli_auth_status("anthropic").await });

    let g = hg.await.unwrap_or_else(|_| json!({ "provider": "gemini", "authenticated": false, "state": "error" }));
    let o = ho.await.unwrap_or_else(|_| json!({ "provider": "openai", "authenticated": false, "state": "error" }));
    let a = ha.await.unwrap_or_else(|_| json!({ "provider": "anthropic", "authenticated": false, "state": "error" }));

    json!({
        "providers": {
            "gemini": g,
            "openai": o,
            "anthropic": a
        },
        "gemini_cli": g.get("authenticated").and_then(Value::as_bool).unwrap_or(false),
        "codex_cli": o.get("authenticated").and_then(Value::as_bool).unwrap_or(false),
        "claude_code": a.get("authenticated").and_then(Value::as_bool).unwrap_or(false),
        "has_gemini_bin": g.get("cli_installed").and_then(Value::as_bool).unwrap_or(false),
        "has_codex_bin": o.get("cli_installed").and_then(Value::as_bool).unwrap_or(false),
        "has_claude_bin": a.get("cli_installed").and_then(Value::as_bool).unwrap_or(false)
    })
}

pub(crate) fn posix_sq(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('\'');
    for ch in raw.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

fn is_allowed_login_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let host = authority.split(':').next().unwrap_or("").to_ascii_lowercase();
    matches!(
        host.as_str(),
        "accounts.google.com"
            | "antigravity.google"
            | "gemini.google.com"
            | "chatgpt.com"
            | "auth.openai.com"
            | "claude.ai"
            | "console.anthropic.com"
            | "platform.claude.com"
    )
}

fn strip_ansi_escapes(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    while let Some(c) = chars.next() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    let mut prev_esc = false;
                    while let Some(c) = chars.next() {
                        if c == '\x07' || (prev_esc && c == '\\') {
                            break;
                        }
                        prev_esc = c == '\x1b';
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
        } else if ch != '\r' {
            out.push(ch);
        }
    }
    out
}

fn extract_official_auth_url(line: &str) -> Option<String> {
    let clean = strip_ansi_escapes(line);
    let mut rest = clean.as_str();
    while let Some(start) = rest.find("https://") {
        let slice = &rest[start..];
        let end = slice
            .find(|c: char| c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '<' | '>' | ')' | ']' | '`'))
            .unwrap_or(slice.len());
        let cand = slice[..end].trim_end_matches(['.', ',', ';', ':']);
        if is_allowed_login_url(cand) {
            return Some(cand.to_string());
        }
        if end == 0 {
            break;
        }
        rest = &slice[end..];
    }
    None
}

fn launch_terminal_login_script(
    provider: &str,
    bin: Option<&Path>,
    args: &[&str],
    install_pkg: Option<&str>,
    banner_lines: &[&str],
) -> Result<(), String> {
    let path_env = extended_path_env(bin);
    let gcp = if provider == "gemini" {
        effective_google_cloud_project()
    } else {
        None
    };
    let stamp = now_unix();

    #[cfg(target_os = "macos")]
    {
        let script_path = std::env::temp_dir().join(format!("prism_auth_{provider}_{stamp}.command"));
        let mut body = String::from("#!/bin/zsh\n");
        body.push_str(&format!("SCRIPT_SELF={}\n", posix_sq(&script_path.to_string_lossy())));
        body.push_str("trap 'rm -f -- \"$SCRIPT_SELF\"' EXIT\n");
        body.push_str(&format!("export PATH={}\n", posix_sq(&path_env)));
        match provider {
            "gemini" => body.push_str("unset GEMINI_API_KEY GOOGLE_API_KEY ANTIGRAVITY_API_KEY\n"),
            "openai" => body.push_str("unset OPENAI_API_KEY\n"),
            "anthropic" => body.push_str("unset ANTHROPIC_API_KEY ANTHROPIC_AUTH_TOKEN\n"),
            _ => {}
        }
        if let Some(proj) = gcp.as_deref() {
            body.push_str(&format!("export GOOGLE_CLOUD_PROJECT={}\n", posix_sq(proj)));
        }
        body.push_str("clear\n");
        for line in banner_lines {
            body.push_str(&format!("printf '%s\\n' {}\n", posix_sq(line)));
        }
        body.push_str("echo ''\n");
        if install_pkg == Some("__agy__") {
            body.push_str("curl -fsSL https://antigravity.google/cli/install.sh | bash || { echo ''; read -k 1 '?Ошибка установки Antigravity CLI. Нажми любую клавишу...'; exit 1; }\n");
            body.push_str("export PATH=\"$HOME/.local/bin:$PATH\"\n");
            body.push_str("AGY_BIN=\"$(command -v agy || echo \"$HOME/.local/bin/agy\")\"\n");
            body.push_str("\"$AGY_BIN\" login || \"$AGY_BIN\"\n");
        } else if let Some(pkg) = install_pkg {
            body.push_str("if ! command -v npm >/dev/null 2>&1; then\n");
            body.push_str("  echo 'Node.js и npm не найдены. Установи установщик macOS с https://nodejs.org или используй API-ключ в Prism.'\n");
            body.push_str("  echo ''\n  read -k 1 '?Нажми любую клавишу для закрытия...'\n  exit 1\nfi\n");
            body.push_str("mkdir -p \"$HOME/.npm-global\" && export PATH=\"$HOME/.npm-global/bin:$PATH\"\n");
            body.push_str(&format!("npm install -g --no-fund --no-audit --prefix \"$HOME/.npm-global\" {} || {{ echo ''; read -k 1 '?Ошибка установки. Нажми любую клавишу...'; exit 1; }}\n", posix_sq(pkg)));
            body.push_str("hash -r 2>/dev/null || rehash 2>/dev/null || true\n");
            let bin_fallback = provider_meta_tuple(provider).map(|t| t.0).unwrap_or(provider);
            body.push_str(&posix_sq(bin_fallback));
            for a in args {
                body.push(' ');
                body.push_str(&posix_sq(a));
            }
            body.push('\n');
        } else if let Some(b) = bin {
            body.push_str(&posix_sq(&b.to_string_lossy()));
            for a in args {
                body.push(' ');
                body.push_str(&posix_sq(a));
            }
            body.push('\n');
        }
        body.push_str("RC=$?\necho ''\nif [ \"$RC\" -ne 0 ]; then\n  echo \"Процесс завершился с кодом $RC. Проверь сообщение выше.\"\nelse\n  echo 'Готово! Можно вернуться в Prism Black RU.'\nfi\nread -k 1 '?Нажми любую клавишу, чтобы закрыть окно...'\n");

        std::fs::write(&script_path, body).map_err(|e| format!("Не удалось создать скрипт входа: {e}"))?;
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o700));
        }
        let st = StdCommand::new("open")
            .args(["-a", "Terminal"])
            .arg(&script_path)
            .status()
            .map_err(|e| format!("Не удалось запустить Terminal: {e}"))?;
        if !st.success() {
            let _ = std::fs::remove_file(&script_path);
            return Err("macOS не удалось открыть окно Terminal для авторизации".to_string());
        }
        return Ok(());
    }

    #[cfg(target_os = "windows")]
    {
        let script_path = std::env::temp_dir().join(format!("prism_auth_{provider}_{stamp}.cmd"));
        let mut body = String::from("@echo off\r\nsetlocal\r\nchcp 65001 >nul\r\n");
        let safe_path = path_env.replace('%', "%%");
        body.push_str(&format!("set \"PATH={safe_path}\"\r\n"));
        match provider {
            "gemini" => body.push_str("set \"GEMINI_API_KEY=\"\r\nset \"GOOGLE_API_KEY=\"\r\n"),
            "openai" => body.push_str("set \"OPENAI_API_KEY=\"\r\n"),
            "anthropic" => body.push_str("set \"ANTHROPIC_API_KEY=\"\r\nset \"ANTHROPIC_AUTH_TOKEN=\"\r\n"),
            _ => {}
        }
        if let Some(proj) = gcp.as_deref() {
            body.push_str(&format!("set \"GOOGLE_CLOUD_PROJECT={proj}\"\r\n"));
        }
        body.push_str("cls\r\n");
        for line in banner_lines {
            let clean = line.replace(['&', '|', '<', '>', '^', '%'], " ");
            body.push_str(&format!("echo {clean}\r\n"));
        }
        body.push_str("echo.\r\n");
        if install_pkg == Some("__agy__") {
            body.push_str("powershell -NoProfile -ExecutionPolicy Bypass -Command \"irm https://antigravity.google/cli/install.ps1 | iex\"\r\nif errorlevel 1 (\r\n  echo Ошибка установки Antigravity CLI.\r\n  pause\r\n  exit /b 1\r\n)\r\nset \"PATH=%LOCALAPPDATA%\\agy\\bin;%LOCALAPPDATA%\\Antigravity;%PATH%\"\r\ncall agy login\r\nif errorlevel 1 call agy\r\n");
        } else if let Some(pkg) = install_pkg {
            body.push_str("where npm >nul 2>nul\r\nif errorlevel 1 (\r\n  echo Node.js и npm не найдены. Установи с https://nodejs.org\r\n  pause\r\n  exit /b 1\r\n)\r\n");
            body.push_str(&format!("call npm install -g \"{pkg}\"\r\nif errorlevel 1 (\r\n  echo Ошибка установки CLI.\r\n  pause\r\n  exit /b 1\r\n)\r\n"));
            let bin_fallback = provider_meta_tuple(provider).map(|t| t.0).unwrap_or(provider);
            body.push_str(&format!("call {bin_fallback}"));
            for a in args {
                body.push_str(&format!(" \"{a}\""));
            }
            body.push_str("\r\n");
        } else if let Some(b) = bin {
            let safe_bin = b.to_string_lossy().replace('%', "%%");
            body.push_str(&format!("call \"{safe_bin}\""));
            for a in args {
                body.push_str(&format!(" \"{a}\""));
            }
            body.push_str("\r\n");
        }
        body.push_str("echo.\r\necho Готово. Можно вернуться в Prism Black RU.\r\npause\r\n");
        body.push_str("del /f /q \"%~f0\" >nul 2>nul\r\n");

        std::fs::write(&script_path, body).map_err(|e| format!("Не удалось создать скрипт входа: {e}"))?;
        let st = StdCommand::new("powershell.exe")
            .env("PRISM_AUTH_SCRIPT", &script_path)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Process -FilePath 'cmd.exe' -ArgumentList ('/D /C \"\"' + $env:PRISM_AUTH_SCRIPT + '\"\"')",
            ])
            .status()
            .map_err(|e| format!("Не удалось открыть командную строку Windows: {e}"))?;
        if !st.success() {
            let _ = std::fs::remove_file(&script_path);
            return Err("Не удалось запустить окно терминала Windows для авторизации".to_string());
        }
        return Ok(());
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (path_env, gcp, stamp, bin, args, install_pkg, banner_lines);
        Err("Запусти официальную команду авторизации вручную в терминале".to_string())
    }
}

async fn install_cli_silently(provider: &str, cli_name: &str, install_pkg: &str) -> Result<(), String> {
    let path_env = extended_path_env(None);
    set_cancel_flag(provider, false);
    set_active_auth_url(provider, None);
    set_auth_stage(provider, Some(&format!("Устанавливаю {cli_name} в фоне (без Терминала)…")));

    #[cfg(not(target_os = "windows"))]
    let mut cmd = {
        if install_pkg == "__agy__" {
            let mut c = TokioCommand::new("/bin/bash");
            c.args(["-c", "curl -fsSL https://antigravity.google/cli/install.sh | bash"]);
            c
        } else {
            let has_npm = path_env
                .split(':')
                .filter(|d| !d.is_empty())
                .any(|d| Path::new(d).join("npm").is_file());
            if !has_npm {
                set_auth_stage(provider, None);
                return Err(format!(
                    "Для установки {cli_name} нужен Node.js (npm). Установи его с https://nodejs.org или используй API-ключ прямо в карточке."
                ));
            }
            let prefix = dirs::home_dir()
                .map(|h| h.join(".npm-global"))
                .ok_or_else(|| "Не найден домашний каталог пользователя".to_string())?;
            let _ = std::fs::create_dir_all(&prefix);
            let mut c = TokioCommand::new("npm");
            c.args(["install", "-g", "--no-fund", "--no-audit", "--prefix"])
                .arg(&prefix)
                .arg(install_pkg);
            c
        }
    };

    #[cfg(target_os = "windows")]
    let mut cmd = {
        if install_pkg == "__agy__" {
            let mut c = TokioCommand::new("powershell.exe");
            c.args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                "irm https://antigravity.google/cli/install.ps1 | iex",
            ]);
            c
        } else {
            let mut c = TokioCommand::new("cmd.exe");
            c.args(["/D", "/C", &format!("npm install -g --no-fund --no-audit {install_pkg}")]);
            c
        }
    };

    cmd.env("PATH", &path_env)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    strip_provider_api_key_envs(&mut cmd, provider);
    configure_hidden_window(&mut cmd);
    if let Some(home) = dirs::home_dir() {
        cmd.current_dir(home);
    }

    let child = cmd
        .spawn()
        .map_err(|e| {
            set_auth_stage(provider, None);
            format!("Не удалось запустить установку {cli_name}: {}", redact_secrets(&e.to_string()))
        })?;
    let pid = child.id().unwrap_or(0);
    register_login_pid(provider, pid);

    let out_res = timeout(Duration::from_secs(180), child.wait_with_output()).await;
    let was_cancelled = is_cancelled(provider);
    if out_res.is_err() {
        let _ = tokio::task::spawn_blocking(move || kill_pid_safely(pid)).await;
    }
    clear_login_state(provider);

    if was_cancelled {
        return Err("__cancelled__".to_string());
    }
    let output = out_res
        .map_err(|_| format!("Превышено время установки {cli_name} (3 мин). Попробуй ещё раз или введи API-ключ."))?
        .map_err(|e| format!("Ошибка установки {cli_name}: {}", redact_secrets(&e.to_string())))?;

    if !output.status.success() {
        let se = redact_secrets(&String::from_utf8_lossy(&output.stderr));
        let so = redact_secrets(&String::from_utf8_lossy(&output.stdout));
        let detail = se
            .lines()
            .chain(so.lines())
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("проверь подключение к интернету")
            .chars()
            .take(180)
            .collect::<String>();
        return Err(format!("Не удалось установить {cli_name}: {detail}"));
    }
    Ok(())
}

async fn run_direct_cli_login(provider: &str, bin: &Path, args: &[&str]) -> Result<Value, String> {
    use std::sync::Arc;

    let path_env = extended_path_env(Some(bin));

    // На macOS запускаем через скрытый PTY (/usr/bin/script -q /dev/null), чтобы окно Terminal.app
    // вообще не появлялось, а CLI сразу инициировал OAuth-вход в системном браузере.
    #[cfg(target_os = "macos")]
    let mut cmd = if Path::new("/usr/bin/script").is_file() {
        let mut c = TokioCommand::new("/usr/bin/script");
        c.args(["-q", "/dev/null"]).arg(bin).args(args);
        c.env("BROWSER", "open");
        c.env("TERM", "xterm-256color");
        c
    } else {
        let mut c = TokioCommand::new(bin);
        c.args(args).env("BROWSER", "open");
        c
    };

    #[cfg(not(target_os = "macos"))]
    let mut cmd = {
        let mut c = TokioCommand::new(bin);
        c.args(args);
        c
    };

    cmd.env("PATH", &path_env)
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    strip_provider_api_key_envs(&mut cmd, provider);
    configure_hidden_window(&mut cmd);

    if let Some(home) = dirs::home_dir() {
        cmd.current_dir(home);
    }

    set_cancel_flag(provider, false);
    set_active_auth_url(provider, None);
    set_auth_stage(provider, Some("Открываю страницу входа в браузере…"));

    let mut child = cmd
        .spawn()
        .map_err(|e| {
            set_auth_stage(provider, None);
            format!("Не удалось запустить процесс входа: {}", redact_secrets(&e.to_string()))
        })?;
    let _stdin_keepalive = child.stdin.take();
    let pid = child.id().unwrap_or(0);
    register_login_pid(provider, pid);

    let browser_opened = Arc::new(AtomicBool::new(false));

    let stdout_task = child.stdout.take().map(|out| {
        let prov_s = provider.to_string();
        let opened = Arc::clone(&browser_opened);
        tokio::spawn(async move {
            let mut reader = BufReader::new(out).lines();
            let mut buf = String::new();
            while let Ok(Some(line)) = reader.next_line().await {
                if let Some(url) = extract_official_auth_url(&line) {
                    set_active_auth_url(&prov_s, Some(url.clone()));
                    set_auth_stage(&prov_s, Some("Браузер открыт — подтверди вход и вернись в Prism"));
                    if !opened.swap(true, Ordering::SeqCst) {
                        let u_open = url;
                        let _ = tokio::task::spawn_blocking(move || open_system_browser(&u_open));
                    }
                }
                if buf.len() < 8192 {
                    buf.push_str(&strip_ansi_escapes(&line));
                    buf.push('\n');
                }
            }
            buf
        })
    });

    let stderr_task = child.stderr.take().map(|err_pipe| {
        let prov_s = provider.to_string();
        let opened = Arc::clone(&browser_opened);
        tokio::spawn(async move {
            let mut reader = BufReader::new(err_pipe).lines();
            let mut buf = String::new();
            while let Ok(Some(line)) = reader.next_line().await {
                if let Some(url) = extract_official_auth_url(&line) {
                    set_active_auth_url(&prov_s, Some(url.clone()));
                    set_auth_stage(&prov_s, Some("Браузер открыт — подтверди вход и вернись в Prism"));
                    if !opened.swap(true, Ordering::SeqCst) {
                        let u_open = url;
                        let _ = tokio::task::spawn_blocking(move || open_system_browser(&u_open));
                    }
                }
                if buf.len() < 8192 {
                    buf.push_str(&strip_ansi_escapes(&line));
                    buf.push('\n');
                }
            }
            buf
        })
    });

    let wait_res = timeout(CLI_LOGIN_TIMEOUT, child.wait()).await;
    let timed_out = wait_res.is_err();
    if timed_out {
        let _ = child.kill().await;
        let _ = tokio::task::spawn_blocking(move || kill_pid_safely(pid)).await;
    }
    let was_cancelled = is_cancelled(provider);
    clear_login_state(provider);

    let stdout_s = match stdout_task {
        Some(t) => timeout(Duration::from_secs(2), t).await.ok().and_then(|r| r.ok()).unwrap_or_default(),
        None => String::new(),
    };
    let stderr_s = match stderr_task {
        Some(t) => timeout(Duration::from_secs(2), t).await.ok().and_then(|r| r.ok()).unwrap_or_default(),
        None => String::new(),
    };

    if was_cancelled {
        let st = check_cli_auth_status(provider).await;
        return Ok(json!({
            "launched": false,
            "cancelled": true,
            "mode": "cancelled",
            "message": "Вход отменён пользователем",
            "status": st
        }));
    }

    if timed_out {
        let st = check_cli_auth_status(provider).await;
        return Ok(json!({
            "launched": false,
            "mode": "timeout",
            "error": "Время ожидания авторизации в браузере истекло (3 минуты). Попробуй снова.",
            "status": st
        }));
    }

    let exit = wait_res
        .ok()
        .and_then(|r| r.ok());
    let code = exit.and_then(|s| s.code());
    let low_all = format!("{stdout_s}\n{stderr_s}").to_ascii_lowercase();

    if exit.is_some_and(|s| s.success()) {
        crate::models::invalidate_model_cache(Some(provider));
        let st = check_cli_auth_status(provider).await;
        if st.get("authenticated").and_then(Value::as_bool).unwrap_or(false) {
            return Ok(json!({
                "launched": true,
                "mode": "completed",
                "message": "Авторизация успешно подтверждена",
                "status": st
            }));
        }
        return Ok(json!({
            "launched": false,
            "mode": "unconfirmed",
            "error": "Процесс входа завершился, но активная сессия не обнаружена. Возможно, окно браузера закрыли до подтверждения.",
            "status": st
        }));
    }

    // Если CLI требует интерактивный терминал или (у старого Claude Code) команду /login — открываем в терминале.
    let needs_tty = low_all.contains("not a tty")
        || low_all.contains("stdin is not a terminal")
        || low_all.contains("raw mode is not supported")
        || (provider == "anthropic" && (low_all.contains("unknown command") || low_all.contains("run /login")))
        || (provider == "gemini" && low_all.contains("unknown command"));
    if needs_tty {
        let st = check_cli_auth_status(provider).await;
        return Ok(json!({
            "launched": false,
            "mode": "needs_terminal",
            "error": "Эта версия CLI требует интерактивного подтверждения (можешь нажать «Через Терминал» ниже или войти по API-ключу).",
            "status": st
        }));
    }

    let (clean_err, kind) = classify_cli_error(provider, code, &stderr_s, &stdout_s);
    let st = check_cli_auth_status(provider).await;
    Ok(json!({
        "launched": false,
        "mode": kind,
        "error": clean_err,
        "status": st
    }))
}

pub async fn start_cli_browser_login(provider: &str, auto_install: bool, force_terminal: bool) -> Result<Value, String> {
    let Some((bin_name, cli_name, install_cmd, web_url)) = provider_meta_tuple(provider) else {
        return Err("Неподдерживаемый провайдер".to_string());
    };
    if is_login_active(provider) {
        return Err(format!("Вход через {cli_name} уже запущен — заверши его в браузере или нажми «Отмена»."));
    }

    if provider == "gemini" {
        if !force_terminal && find_cli_binary("agy").is_none() && effective_google_cloud_project().is_some() {
            if let Some(gem_bin) = find_cli_binary("gemini") {
                record_gemini_runtime_hint(None);
                return run_direct_cli_login("gemini", &gem_bin, &[]).await;
            }
        }
        if auto_install && find_cli_binary("agy").is_none() {
            if force_terminal {
                let banner = [
                    "Prism Black RU — установка консольного модуля входа Google (agy)",
                    "Само приложение Antigravity не требуется. После установки выбери аккаунт Google в браузере.",
                ];
                launch_terminal_login_script("gemini", None, &["login"], Some("__agy__"), &banner)?;
                return Ok(json!({
                    "launched": true,
                    "mode": "cli_install",
                    "install_cmd": install_cmd,
                    "web_url": web_url,
                    "message": "Открыт терминал для установки модуля входа Google и авторизации в браузере"
                }));
            }
            if let Err(e) = install_cli_silently("gemini", "модуль входа Google (agy)", "__agy__").await {
                if e == "__cancelled__" {
                    let st = check_cli_auth_status("gemini").await;
                    return Ok(json!({ "launched": false, "cancelled": true, "mode": "cancelled", "message": "Установка отменена", "status": st }));
                }
                let st = check_cli_auth_status("gemini").await;
                return Ok(json!({ "launched": false, "mode": "install_error", "error": e, "install_cmd": install_cmd, "status": st }));
            }
        }
        if let Some(agy_bin) = find_cli_binary("agy") {
            record_gemini_runtime_hint(None);
            if force_terminal {
                let banner = [
                    "Prism Black RU — вход через Google (Antigravity CLI)",
                    "Заверши авторизацию Google в открывшемся браузере и вернись в приложение.",
                ];
                launch_terminal_login_script("gemini", Some(&agy_bin), &["login"], None, &banner)?;
                let st = check_cli_auth_status("gemini").await;
                return Ok(json!({
                    "launched": true,
                    "mode": "terminal_login",
                    "provider": "gemini",
                    "web_url": web_url,
                    "message": "Терминал открыт — подтверди вход Google в браузере",
                    "status": st
                }));
            }
            return run_direct_cli_login("gemini", &agy_bin, &["login"]).await;
        }
        if force_terminal {
            if let Some(gem_bin) = find_cli_binary("gemini") {
                record_gemini_runtime_hint(None);
                let banner = [
                    "Prism Black RU — вход через Google Cloud / Code Assist (Gemini CLI)",
                    "1. Выбери «Login with Google» (для смены аккаунта введи /auth).",
                    "2. Для личных аккаунтов и подписки Google AI Pro установи Antigravity CLI (agy).",
                ];
                launch_terminal_login_script("gemini", Some(&gem_bin), &[], None, &banner)?;
                let st = check_cli_auth_status("gemini").await;
                return Ok(json!({
                    "launched": true,
                    "mode": "terminal_login",
                    "provider": "gemini",
                    "web_url": web_url,
                    "message": "Терминал Gemini CLI открыт — заверши вход в браузере",
                    "status": st
                }));
            }
        }
        let st = check_cli_auth_status("gemini").await;
        return Ok(json!({
            "launched": false,
            "mode": "cli_missing",
            "install_cmd": install_cmd,
            "web_url": web_url,
            "status": st
        }));
    }

    let (install_pkg, login_args): (&str, &[&str]) = match provider {
        "openai" => ("@openai/codex", &["login"]),
        "anthropic" => ("@anthropic-ai/claude-code", &["auth", "login"]),
        _ => return Err("Неподдерживаемый провайдер".to_string()),
    };

    let bin = match find_cli_binary(bin_name) {
        Some(b) => b,
        None => {
            if auto_install {
                if force_terminal {
                    let banner = [
                        "Prism Black RU — установка официального CLI и вход через браузер",
                        "После установки заверши вход в открывшемся браузере и вернись в приложение.",
                    ];
                    launch_terminal_login_script(provider, None, login_args, Some(install_pkg), &banner)?;
                    return Ok(json!({
                        "launched": true,
                        "mode": "cli_install",
                        "install_cmd": install_cmd,
                        "web_url": web_url,
                        "message": format!("Открыт терминал для установки {cli_name} и входа в браузере")
                    }));
                }
                if let Err(e) = install_cli_silently(provider, cli_name, install_pkg).await {
                    if e == "__cancelled__" {
                        let st = check_cli_auth_status(provider).await;
                        return Ok(json!({ "launched": false, "cancelled": true, "mode": "cancelled", "message": "Установка отменена", "status": st }));
                    }
                    let st = check_cli_auth_status(provider).await;
                    return Ok(json!({ "launched": false, "mode": "install_error", "error": e, "install_cmd": install_cmd, "status": st }));
                }
                let Some(fresh_bin) = find_cli_binary(bin_name) else {
                    let st = missing_status_json(provider, cli_name, install_cmd, web_url);
                    return Ok(json!({
                        "launched": false,
                        "mode": "install_error",
                        "error": format!("{cli_name} установился, но исполняемый файл не найден в PATH."),
                        "install_cmd": install_cmd,
                        "status": st
                    }));
                };
                fresh_bin
            } else {
                let st = missing_status_json(provider, cli_name, install_cmd, web_url);
                return Ok(json!({
                    "launched": false,
                    "mode": "cli_missing",
                    "install_cmd": install_cmd,
                    "web_url": web_url,
                    "status": st
                }));
            }
        }
    };

    if force_terminal {
        record_gemini_runtime_hint(None);
        let banner: &[&str] = match provider {
            "gemini" => &[
                "Prism Black RU — вход через Google (Gemini CLI)",
                "1. Выбери «Login with Google» (для смены аккаунта введи /auth).",
                "2. Выбери нужный Google-аккаунт в открывшемся браузере.",
                "3. Если аккаунт Workspace потребует GOOGLE_CLOUD_PROJECT — укажи его в карточке Google в Prism.",
            ],
            "openai" => &[
                "Prism Black RU — вход через ChatGPT (Codex CLI)",
                "Заверши авторизацию ChatGPT в открывшемся браузере и вернись в приложение.",
            ],
            _ => &[
                "Prism Black RU — вход через Claude (Claude Code)",
                "Заверши авторизацию Claude в открывшемся браузере и вернись в приложение.",
            ],
        };
        launch_terminal_login_script(provider, Some(&bin), login_args, None, banner)?;
        let st = check_cli_auth_status(provider).await;
        return Ok(json!({
            "launched": true,
            "mode": "terminal_login",
            "provider": provider,
            "web_url": web_url,
            "message": "Терминал открыт — выбери аккаунт и подтверди вход в браузере",
            "status": st
        }));
    }

    run_direct_cli_login(provider, &bin, login_args).await
}

pub fn cancel_cli_browser_login(provider: &str) -> Value {
    set_cancel_flag(provider, true);
    let pid_opt = active_pids().lock().ok().and_then(|mut g| g.remove(provider));
    set_active_auth_url(provider, None);
    if let Some(pid) = pid_opt {
        std::thread::spawn(move || kill_pid_safely(pid));
    }
    json!({
        "provider": provider,
        "cancelled": true
    })
}

pub async fn logout_cli_provider(provider: &str, http: &Client) -> Result<Value, String> {
    let _ = cancel_cli_browser_login(provider);
    match provider {
        "openai" => {
            if let Some(bin) = find_cli_binary("codex") {
                let path_env = extended_path_env(Some(&bin));
                let mut cmd = TokioCommand::new(&bin);
                cmd.arg("logout")
                    .env("PATH", &path_env)
                    .env("NO_COLOR", "1")
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .kill_on_drop(true);
                strip_provider_api_key_envs(&mut cmd, "openai");
                configure_hidden_window(&mut cmd);
                let res = timeout(CLI_LOGOUT_TIMEOUT, cmd.output())
                    .await
                    .map_err(|_| "Тайм-аут выхода из Codex CLI (12 с)".to_string())?
                    .map_err(|e| format!("Не удалось запустить codex logout: {}", redact_secrets(&e.to_string())))?;
                if !res.status.success() {
                    let se = redact_secrets(&String::from_utf8_lossy(&res.stderr)).trim().to_string();
                    if !se.to_ascii_lowercase().contains("not logged in") && !se.is_empty() {
                        return Err(format!("codex logout: {}", se.chars().take(180).collect::<String>()));
                    }
                }
            }
        }
        "anthropic" => {
            if let Some(bin) = find_cli_binary("claude") {
                let path_env = extended_path_env(Some(&bin));
                let mut cmd = TokioCommand::new(&bin);
                cmd.args(["auth", "logout"])
                    .env("PATH", &path_env)
                    .env("NO_COLOR", "1")
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .kill_on_drop(true);
                strip_provider_api_key_envs(&mut cmd, "anthropic");
                configure_hidden_window(&mut cmd);
                let res = timeout(CLI_LOGOUT_TIMEOUT, cmd.output())
                    .await
                    .map_err(|_| "Тайм-аут выхода из Claude Code (12 с)".to_string())?
                    .map_err(|e| format!("Не удалось запустить claude auth logout: {}", redact_secrets(&e.to_string())))?;
                if !res.status.success() {
                    let se = redact_secrets(&String::from_utf8_lossy(&res.stderr)).trim().to_string();
                    let low = se.to_ascii_lowercase();
                    if !low.contains("not logged in") && !low.contains("already logged out") && !se.is_empty() {
                        return Err(format!("claude auth logout: {}", se.chars().take(180).collect::<String>()));
                    }
                }
            }
        }
        "gemini" => {
            if let Some(agy_bin) = find_cli_binary("agy") {
                let path_env = extended_path_env(Some(&agy_bin));
                let mut cmd = TokioCommand::new(&agy_bin);
                cmd.arg("logout")
                    .env("PATH", &path_env)
                    .env("NO_COLOR", "1")
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .kill_on_drop(true);
                strip_provider_api_key_envs(&mut cmd, "gemini");
                configure_hidden_window(&mut cmd);
                let _ = timeout(CLI_LOGOUT_TIMEOUT, cmd.output()).await;
            }
            if let Some(gdir) = gemini_home_dir() {
                for fname in ["oauth_creds.json", "google_accounts.json", "mcp-oauth-tokens.json"] {
                    let p = gdir.join(fname);
                    if p.is_file() {
                        std::fs::remove_file(&p)
                            .map_err(|e| format!("Не удалось удалить кэш сессии {fname}: {e}"))?;
                    }
                }
            }
            #[cfg(target_os = "macos")]
            {
                macos_keychain_delete_entry("gemini-cli-oauth");
                macos_keychain_delete_entry("gemini-cli-google-oauth");
            }
            record_gemini_runtime_hint(None);
            let _ = sign_out_google(http).await;
        }
        _ => return Err("Неподдерживаемый провайдер".to_string()),
    }

    crate::models::invalidate_model_cache(Some(provider));
    let st = check_cli_auth_status(provider).await;
    Ok(json!({
        "ok": true,
        "status": st
    }))
}

pub const STRUCTURED_ERR_PREFIX: &str = "PRISM_ERR_JSON:";

#[derive(Debug, Clone, Serialize)]
pub struct StructuredError {
    pub code: &'static str,
    pub legacy_kind: &'static str,
    pub provider: String,
    pub model: Option<String>,
    pub http_status: Option<u16>,
    pub exit_code: Option<i32>,
    pub retry_after_secs: Option<u64>,
    pub retryable: bool,
    pub message: String,
    pub detail: String,
}

impl StructuredError {
    pub fn timeout(provider: &str, model: Option<&str>, secs: u64, detail: &str) -> Self {
        let label = provider_display_label(provider, false);
        let clean = redact_secrets(detail).trim().chars().take(280).collect::<String>();
        let message = format!(
            "{label}: превышен заданный общий лимит ожидания ({secs} с). При желании отключи лимит в Настройках → ИИ и действия."
        );
        Self {
            code: "TIMEOUT",
            legacy_kind: "transient",
            provider: provider.to_string(),
            model: model.map(str::to_string),
            http_status: Some(408),
            exit_code: None,
            retry_after_secs: Some(30),
            retryable: true,
            message,
            detail: clean,
        }
    }

    pub fn stall_timeout(
        provider: &str,
        model: Option<&str>,
        idle_secs: u64,
        elapsed_secs: u64,
        detail: &str,
    ) -> Self {
        let label = provider_display_label(provider, false);
        let clean = redact_secrets(detail).trim().chars().take(280).collect::<String>();
        let message = format!(
            "{label}: похоже на зависание — не было ответа и активности {idle_secs} с (всего шёл {elapsed_secs} с). Процесс безопасно остановлен."
        );
        Self {
            code: "TIMEOUT",
            legacy_kind: "transient",
            provider: provider.to_string(),
            model: model.map(str::to_string),
            http_status: Some(408),
            exit_code: None,
            retry_after_secs: Some(15),
            retryable: true,
            message,
            detail: clean,
        }
    }

    pub fn network(provider: &str, model: Option<&str>, detail: &str) -> Self {
        let label = provider_display_label(provider, false);
        let clean = redact_secrets(detail).trim().chars().take(280).collect::<String>();
        let message = if clean.is_empty() {
            format!("{label}: сетевая ошибка — не удалось связаться с сервером провайдера.")
        } else {
            format!("{label}: сетевая ошибка — {clean}")
        };
        Self {
            code: "NETWORK_ERROR",
            legacy_kind: "network",
            provider: provider.to_string(),
            model: model.map(str::to_string),
            http_status: None,
            exit_code: None,
            retry_after_secs: Some(30),
            retryable: true,
            message,
            detail: clean,
        }
    }
}

pub fn format_structured_error(err: &StructuredError) -> String {
    match serde_json::to_string(err) {
        Ok(js) => format!("{STRUCTURED_ERR_PREFIX}{js}"),
        Err(_) => err.message.clone(),
    }
}

fn provider_display_label(provider: &str, is_agy: bool) -> String {
    match provider {
        "gemini" if is_agy => "Google (Antigravity CLI)".to_string(),
        "gemini" => "Google (Gemini)".to_string(),
        "openai" => "OpenAI (ChatGPT / Codex)".to_string(),
        "anthropic" => "Anthropic (Claude)".to_string(),
        other => other.to_string(),
    }
}

fn merge_cli_output(raw_stderr: &str, raw_stdout: &str) -> String {
    let clean_err = redact_secrets(raw_stderr).trim().to_string();
    let clean_out = redact_secrets(raw_stdout).trim().to_string();
    match (clean_err.is_empty(), clean_out.is_empty()) {
        (true, true) => String::new(),
        (false, true) => clean_err,
        (true, false) => clean_out,
        (false, false) => {
            if clean_err.contains(&clean_out) {
                clean_err
            } else if clean_out.contains(&clean_err) {
                clean_out
            } else {
                format!("{clean_err}\n{clean_out}")
            }
        }
    }
}

fn parse_retry_after_secs(text: &str) -> Option<u64> {
    let low = text.to_ascii_lowercase();
    for marker in [
        "retry-after:",
        "retry-after ",
        "retry_after:",
        "reset after ",
        "resets after ",
        "resets in ",
        "try again in ",
        "retry in ",
        "wait ",
        "через ",
    ] {
        if let Some(pos) = low.find(marker) {
            let rest = low[pos + marker.len()..].trim_start();
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(val) = digits.parse::<u64>() {
                if val == 0 {
                    continue;
                }
                let unit = rest[digits.len()..].trim_start();
                let secs = if unit.starts_with("ms") || unit.starts_with("мс") {
                    val.saturating_add(999) / 1000
                } else if unit.starts_with('m') || unit.starts_with("мин") {
                    val.saturating_mul(60)
                } else if unit.starts_with('h') || unit.starts_with('ч') {
                    val.saturating_mul(3600)
                } else {
                    val
                };
                return Some(secs.clamp(1, 600));
            }
        }
    }
    None
}

fn contains_word(haystack_lower: &str, word: &str) -> bool {
    let b = haystack_lower.as_bytes();
    let w = word.as_bytes();
    if w.is_empty() || b.len() < w.len() {
        return false;
    }
    let mut i = 0usize;
    while i + w.len() <= b.len() {
        if &b[i..i + w.len()] == w {
            let left_ok = i == 0 || !b[i - 1].is_ascii_alphanumeric();
            let right_ok = i + w.len() == b.len() || !b[i + w.len()].is_ascii_alphanumeric();
            if left_ok && right_ok {
                return true;
            }
        }
        i += 1;
    }
    false
}

/// Разделяет ошибки строго на 10 канонических категорий, никогда не приписывая исчерпание квоты
/// по одному только exit_code == 3 без фактических признаков в ответе CLI/API.
fn classify_error_core(
    provider: &str,
    is_agy: bool,
    http_status: Option<u16>,
    status_token: &str,
    exit_code: Option<i32>,
    combined: &str,
    detail: &str,
    agy_retryable: bool,
    model: Option<&str>,
    retry_after_hdr: Option<u64>,
) -> StructuredError {
    let label = provider_display_label(provider, is_agy);
    let low = format!("{status_token} {detail} {combined}").to_ascii_lowercase();
    let st_up = status_token.trim().to_ascii_uppercase();
    let short_detail: String = detail.trim().chars().take(420).collect();
    let suffix = if short_detail.is_empty() {
        String::new()
    } else {
        format!(" — {short_detail}")
    };
    let retry_after = retry_after_hdr.or_else(|| parse_retry_after_secs(&low));

    let make = |code: &'static str, legacy_kind: &'static str, retryable: bool, message: String| StructuredError {
        code,
        legacy_kind,
        provider: provider.to_string(),
        model: model.map(str::to_string),
        http_status,
        exit_code,
        retry_after_secs: retry_after,
        retryable,
        message,
        detail: short_detail.clone(),
    };

    // Специфические CLI-состояния, которые ожидают вызывающие модули (models.rs, oauth.rs).
    if provider == "gemini"
        && !is_agy
        && (low.contains("no longer supported for personal")
            || low.contains("replaced by antigravity")
            || low.contains("not eligible")
            || (low.contains("antigravity") && low.contains("migrate")))
    {
        return make(
            "MODEL_NOT_AVAILABLE",
            "needs_agy",
            false,
            "Google перевёл личные аккаунты и подписки AI Pro / Ultra из Gemini CLI в Antigravity CLI (agy).".to_string(),
        );
    }

    if provider == "gemini"
        && (low.contains("google_cloud_project")
            || low.contains("workspace-gca")
            || low.contains("code assist license")
            || (low.contains("cloud project")
                && (low.contains("require") || low.contains("set ") || low.contains("specify"))))
    {
        let msg = "Для этого Google-аккаунта требуется ID проекта Google Cloud (GOOGLE_CLOUD_PROJECT). Укажи его в карточке Google в «Настройки → Провайдеры».".to_string();
        record_gemini_runtime_hint(Some((msg.clone(), true)));
        return make("AUTH_ERROR", "needs_cloud_project", false, msg);
    }

    if provider == "gemini" && (exit_code == Some(55) || low.contains("trusted directory") || low.contains("not trusted")) {
        return make(
            "INVALID_REQUEST",
            "untrusted_dir",
            false,
            "Gemini CLI отказал из-за недоверенной рабочей папки (код 55). Открой проект в Prism или подтверди доверие в терминале.".to_string(),
        );
    }

    if low.contains("access_denied")
        || low.contains("cancelled by user")
        || low.contains("canceled by user")
        || low.contains("запрос отменён")
        || low.contains("запрос отменен")
    {
        return make(
            "UNKNOWN_ERROR",
            "cancelled",
            false,
            format!("{label}: операция отменена пользователем."),
        );
    }

    if low.contains("workload identity") {
        return make(
            "AUTH_ERROR",
            "auth",
            false,
            format!("{label}: авторизация управляется окружением (workload identity); вход/выход через CLI заблокирован."),
        );
    }

    // 1. AUTH_ERROR
    let is_auth = http_status == Some(401)
        || st_up == "UNAUTHENTICATED"
        || low.contains("invalid_grant")
        || low.contains("invalid_api_key")
        || low.contains("invalid api key")
        || low.contains("api key not valid")
        || low.contains("api_key_invalid")
        || low.contains("authentication_error")
        || low.contains("token expired")
        || low.contains("expired token")
        || low.contains("session expired")
        || low.contains("not logged in")
        || low.contains("not signed in")
        || low.contains("please log in")
        || low.contains("login required")
        || low.contains("authentication required")
        || low.contains("re-authenticate")
        || low.contains("unauthenticated")
        || low.contains("unauthorized")
        || (http_status == Some(403)
            && (low.contains("permission") || low.contains("forbidden") || low.contains("auth") || low.contains("key")))
        || (exit_code.is_some() && contains_word(&low, "401"));
    let is_explicit_usage_limit = low.contains("hit your usage limit")
        || low.contains("usage limit")
        || low.contains("purchase more credits")
        || low.contains("resource_exhausted")
        || low.contains("insufficient_quota")
        || low.contains("account_quota_exhausted")
        || low.contains("model_quota_exhausted")
        || low.contains("квота аккаунта исчерпана")
        || low.contains("исчерпана общая квота")
        || low.contains("rate_limit_exceeded");
    if is_auth && !is_explicit_usage_limit {
        if exit_code.is_some() {
            set_cached_auth(provider, false);
        }
        return make(
            "AUTH_ERROR",
            "expired",
            false,
            format!("{label}: ошибка авторизации или истекла сессия. Переподключи аккаунт в «Настройки → Провайдеры»{suffix}"),
        );
    }

    // 2. ACCOUNT_QUOTA_EXHAUSTED (общая квота / биллинг аккаунта)
    let is_account_quota = low.contains("hit your usage limit") || low.contains("purchase more credits") || low.contains("insufficient_quota") || low.contains("account_quota_exhausted") || low.contains("model_quota_exhausted") || low.contains("квота аккаунта исчерпана") || low.contains("исчерпана общая квота")
        || low.contains("billing_not_active")
        || low.contains("billing hard limit")
        || low.contains("credit balance is too low")
        || low.contains("out of credits")
        || low.contains("exceeded your current quota")
        || low.contains("account quota")
        || low.contains("overall quota")
        || low.contains("monthly quota")
        || low.contains("weekly quota")
        || low.contains("weekly limit reached")
        || low.contains("weekly usage limit")
        || low.contains("weekly limit")
        || low.contains("plan limit reached")
        || low.contains("purchase more credits")
        || low.contains("out of usage")
        || low.contains("organization quota")
        || low.contains("spending limit");
    if is_account_quota {
        let legacy = if provider == "openai"
            && (low.contains("insufficient_quota") || low.contains("billing_not_active"))
        {
            "plan_required"
        } else {
            "rate_limit"
        };
        return make(
            "ACCOUNT_QUOTA_EXHAUSTED",
            legacy,
            false,
            format!("{label}: исчерпана общая квота или баланс аккаунта{suffix}"),
        );
    }

    // 3. RATE_LIMIT (временные ограничения частоты запросов/токенов RPM/TPM)
    let has_rate_signal = low.contains("rate limit")
        || low.contains("rate_limit")
        || low.contains("ratelimit")
        || low.contains("too many requests")
        || low.contains("requests per minute")
        || low.contains("tokens per minute")
        || low.contains("requests per second")
        || low.contains("tokens per second")
        || contains_word(&low, "rpm")
        || contains_word(&low, "tpm")
        || low.contains("slow down")
        || low.contains("throttl")
        || low.contains("concurrent requests");

    // 4. MODEL_QUOTA_EXHAUSTED (исчерпание квоты конкретной модели)
    let has_model_quota_signal = low.contains("individual quota")
        || low.contains("model quota")
        || low.contains("per-model quota")
        || low.contains("quota exhausted for model")
        || low.contains("model usage limit")
        || low.contains("daily limit")
        || low.contains("quota reached")
        || low.contains("usage limit reached")
        || low.contains("usage_limit_reached")
        || low.contains("usage_limit")
        || low.contains("you've hit your usage limit")
        || low.contains("you have hit your usage limit")
        || low.contains("hit your usage limit")
        || low.contains("hit your limit")
        || low.contains("reached your usage limit")
        || low.contains("reached the usage limit")
        || low.contains("reached your limit")
        || low.contains("exceeded your usage limit")
        || low.contains("limit reached")
        || low.contains("5-hour limit")
        || low.contains("5 hour limit")
        || low.contains("five-hour limit")
        || low.contains("message limit")
        || low.contains("usage cap")
        || low.contains("plus plan limit")
        || (low.contains("upgrade to pro")
            && (low.contains("limit")
                || low.contains("quota")
                || low.contains("usage")
                || low.contains("credit")
                || low.contains("reset")))
        || low.contains("quota exceeded")
        || low.contains("exhausted your capacity on this model");

    let is_short_reset = retry_after.map(|s| s > 0 && s <= 120).unwrap_or(false);

    if has_model_quota_signal && !has_rate_signal && !agy_retryable && !is_short_reset {
        return make(
            "MODEL_QUOTA_EXHAUSTED",
            "rate_limit",
            false,
            format!("{label}: исчерпана квота выбранной модели{suffix}"),
        );
    }

    if http_status == Some(429)
        || st_up == "RESOURCE_EXHAUSTED"
        || has_rate_signal
        || has_model_quota_signal
        || low.contains("resource_exhausted")
        || (exit_code.is_some() && contains_word(&low, "429"))
    {
        return make(
            "RATE_LIMIT",
            "rate_limit",
            true,
            format!("{label}: временное ограничение частоты запросов или нагрузки (rate limit){suffix}"),
        );
    }

    // 5. MODEL_NOT_AVAILABLE
    if provider == "openai"
        && (low.contains("upgrade to plus")
            || low.contains("chatgpt plus")
            || low.contains("free plan")
            || low.contains("does not have access")
            || low.contains("not supported when using")
            || low.contains("subscription required"))
    {
        return make(
            "MODEL_NOT_AVAILABLE",
            "plan_required",
            false,
            format!("{label}: на текущем тарифе нет доступа к выбранной модели{suffix}"),
        );
    }
    let is_model_missing = http_status == Some(404)
        || st_up == "NOT_FOUND"
        || low.contains("model_not_found")
        || low.contains("model not found")
        || low.contains("requested entity was not found")
        || low.contains("unknown model")
        || low.contains("unsupported model")
        || low.contains("deprecated model")
        || low.contains("does not exist")
        || low.contains("not available on your plan")
        || low.contains("not found for api version");
    if is_model_missing {
        return make(
            "MODEL_NOT_AVAILABLE",
            "transient",
            false,
            format!("{label}: выбранная модель сейчас недоступна для этого аккаунта или API{suffix}"),
        );
    }

    // 6. TIMEOUT
    let is_timeout = matches!(http_status, Some(408 | 504))
        || st_up == "DEADLINE_EXCEEDED"
        || low.contains("deadline_exceeded")
        || low.contains("timed out")
        || low.contains("etimedout")
        || contains_word(&low, "timeout")
        || low.contains("время ожидания")
        || contains_word(&low, "504");
    if is_timeout {
        return make(
            "TIMEOUT",
            "transient",
            true,
            format!("{label}: превышено время ожидания ответа сервера{suffix}"),
        );
    }

    // 7. NETWORK_ERROR
    let is_network = low.contains("econnrefused")
        || low.contains("econnreset")
        || low.contains("enotfound")
        || low.contains("ehostunreach")
        || low.contains("enetunreach")
        || low.contains("eai_again")
        || low.contains("connection refused")
        || low.contains("connection reset")
        || low.contains("broken pipe")
        || low.contains("socket hang up")
        || low.contains("network error")
        || low.contains("network is unreachable")
        || low.contains("failed to lookup")
        || low.contains("dns error")
        || low.contains("tls handshake")
        || low.contains("ssl error")
        || low.contains("unexpected eof")
        || low.contains("error sending request");
    if is_network {
        return make(
            "NETWORK_ERROR",
            "network",
            true,
            format!("{label}: проблема сетевого подключения к серверу провайдера{suffix}"),
        );
    }

    // 8. PROVIDER_UNAVAILABLE
    let is_unavailable = agy_retryable
        || matches!(http_status, Some(500 | 502 | 503 | 529))
        || matches!(st_up.as_str(), "UNAVAILABLE" | "INTERNAL" | "ABORTED")
        || low.contains("overloaded")
        || low.contains("service unavailable")
        || low.contains("bad gateway")
        || low.contains("internal server error")
        || low.contains("temporarily unavailable")
        || low.contains("high demand")
        || low.contains("server_error")
        || low.contains("capacity")
        || contains_word(&low, "502")
        || contains_word(&low, "503")
        || contains_word(&low, "529");
    if is_unavailable {
        let code_tag = http_status
            .map(|c| format!(" (HTTP {c})"))
            .or_else(|| if !st_up.is_empty() { Some(format!(" ({st_up})")) } else { None })
            .unwrap_or_default();
        return make(
            "PROVIDER_UNAVAILABLE",
            "transient",
            true,
            format!("{label}: провайдер временно недоступен{code_tag}{suffix}"),
        );
    }

    // 8b. Codex CLI отклонён политикой интерактивного подтверждения (без реальной 400/контекстной ошибки)
    let has_codex_approval_abort = provider == "openai"
        && (low.contains("immediately rejects approval requests")
            || low.contains("configured to ask a human for approval"));
    let has_explicit_invalid_reason = matches!(http_status, Some(400 | 413 | 422))
        || low.contains("context length exceeded")
        || low.contains("maximum context length")
        || low.contains("too many tokens")
        || low.contains("prompt is too long")
        || low.contains("payload too large")
        || low.contains("malformed")
        || low.contains("unsupported parameter")
        || low.contains("safety blocked")
        || low.contains("content_policy_violation");
    if has_codex_approval_abort && !has_explicit_invalid_reason {
        let extra = if short_detail.is_empty()
            || short_detail.to_ascii_lowercase().contains("ask a human for approval")
        {
            String::new()
        } else {
            format!(" — {short_detail}")
        };
        return make(
            "UNKNOWN_ERROR",
            "error",
            false,
            format!(
                "{label}: Codex CLI отклонил шаг из-за политики интерактивного подтверждения (approval_policy в ~/.codex/config.toml). Обновлённый Prism передаёт approval_policy=\"never\" — повтори запрос{extra}"
            ),
        );
    }

    // 9. INVALID_REQUEST
    let is_invalid = matches!(http_status, Some(400 | 413 | 422))
        || matches!(st_up.as_str(), "INVALID_ARGUMENT" | "FAILED_PRECONDITION")
        || low.contains("invalid_request")
        || low.contains("invalid request")
        || low.contains("invalid_argument")
        || low.contains("bad request")
        || low.contains("context length exceeded")
        || low.contains("maximum context length")
        || low.contains("too many tokens")
        || low.contains("prompt is too long")
        || low.contains("payload too large")
        || low.contains("malformed")
        || low.contains("unsupported parameter")
        || low.contains("safety blocked")
        || low.contains("content_policy_violation");
    if is_invalid {
        return make(
            "INVALID_REQUEST",
            "error",
            false,
            format!("{label}: некорректный запрос или превышен допустимый размер контекста{suffix}"),
        );
    }

    // 10. UNKNOWN_ERROR — никогда не выдумываем исчерпание квоты (в том числе при exit_code == 3).
    let diag_tag = match (http_status, exit_code) {
        (Some(hs), Some(ec)) => format!(" (HTTP {hs}, код выхода {ec})"),
        (Some(hs), None) => format!(" (HTTP {hs})"),
        (None, Some(ec)) => format!(" (код выхода {ec})"),
        (None, None) => String::new(),
    };
    let message = if short_detail.is_empty() {
        if exit_code == Some(3) {
            format!(
                "{label}: неизвестная ошибка процесса{diag_tag}. По ответу CLI точную причину определить нельзя — это НЕ означает автоматически, что квота исчерпана."
            )
        } else {
            format!("{label}: неизвестная ошибка{diag_tag}. Точную причину по ответу провайдера определить не удалось.")
        }
    } else if exit_code == Some(3) {
        format!("{label}: неизвестная ошибка{diag_tag} — {short_detail}")
    } else {
        format!("{label}: ошибка провайдера{diag_tag} — {short_detail}")
    };
    make("UNKNOWN_ERROR", "error", false, message)
}

/// Структурированная классификация ошибок CLI с объединением stderr и stdout (без утечки секретов).
pub fn classify_cli_error_structured(
    provider: &str,
    exit_code: Option<i32>,
    raw_stderr: &str,
    raw_stdout: &str,
    model: Option<&str>,
) -> StructuredError {
    let combined = merge_cli_output(raw_stderr, raw_stdout);
    let has_agy_marker = combined.contains("AGY_ERROR:");
    let is_agy = provider == "gemini" && (has_agy_marker || exit_code == Some(3));

    let mut agy_status = String::new();
    let mut agy_code: Option<u16> = None;
    let mut agy_msg = String::new();
    let mut agy_retryable = false;

    for line in combined.lines() {
        if let Some(pos) = line.find("AGY_ERROR:") {
            let raw_json = line[pos + "AGY_ERROR:".len()..].trim();
            if let Ok(v) = serde_json::from_str::<Value>(raw_json) {
                if let Some(s) = v.get("status").and_then(Value::as_str) {
                    agy_status = s.trim().to_string();
                }
                agy_code = v
                    .get("code")
                    .or_else(|| v.get("http_status"))
                    .and_then(Value::as_u64)
                    .and_then(|n| u16::try_from(n).ok());
                if let Some(m) = v.get("message").or_else(|| v.get("error")).and_then(Value::as_str) {
                    agy_msg = redact_secrets(m).trim().to_string();
                }
                if let Some(rt) = v.get("retryable").and_then(Value::as_bool) {
                    agy_retryable = rt;
                }
                break;
            }
        }
    }

    let is_cli_noise_line = |line: &str| -> bool {
        let t = line.trim();
        if t.is_empty() || t.starts_with("AGY_ERROR:") {
            return true;
        }
        if t.chars().all(|c| matches!(c, '-' | '=' | '_' | '─' | '—' | '–' | '*')) {
            return true;
        }
        let l = t.to_ascii_lowercase();
        l.contains("reading additional input from stdin")
            || l.contains("warning: this thread is configured to ask a human for approval")
            || l.contains("codex exec runs non-interactively and immediately rejects approval")
            || l.contains("to review requests yourself, run this turn from the tui")
            || l.starts_with("openai codex v")
            || l.starts_with("workdir:")
            || l.starts_with("model:")
            || l.starts_with("provider:")
            || l.starts_with("approval:")
            || l.starts_with("sandbox:")
            || l.starts_with("reasoning effort:")
            || l.starts_with("reasoning summaries:")
            || l.starts_with("session id:")
            || l.starts_with("mcp startup:")
            || l.starts_with("mcp: ")
    };
    let is_diag_signal = |line: &str| -> bool {
        let l = line.to_ascii_lowercase();
        [
            "error", "failed", "limit", "quota", "429", "401", "403", "500", "502", "503",
            "529", "denied", "rejected", "exceeded", "resets", "try again", "unauthorized",
            "invalid", "not found", "unavailable", "timeout", "upgrade", "credits", "capacity",
            "overloaded", "ошибк", "лимит", "квот",
        ]
        .iter()
        .any(|kw| l.contains(kw))
    };
    let non_empty: Vec<&str> = combined
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("AGY_ERROR:"))
        .collect();
    let meaningful: Vec<&str> = non_empty.iter().copied().filter(|l| !is_cli_noise_line(l)).collect();
    let diag_hits: Vec<&str> = meaningful.iter().copied().filter(|l| is_diag_signal(l)).collect();
    let chosen: Vec<&str> = if !diag_hits.is_empty() {
        let skip = diag_hits.len().saturating_sub(3);
        diag_hits.into_iter().skip(skip).collect()
    } else if !meaningful.is_empty() {
        let skip = meaningful.len().saturating_sub(3);
        meaningful.into_iter().skip(skip).collect()
    } else {
        non_empty.into_iter().take(3).collect()
    };
    let summary_lines = chosen.join(" — ");
    let detail = if !agy_msg.is_empty() {
        agy_msg
    } else {
        summary_lines
    };

    classify_error_core(
        provider,
        is_agy,
        agy_code,
        &agy_status,
        exit_code,
        &combined,
        &detail,
        agy_retryable,
        model,
        None,
    )
}

/// Структурированная классификация HTTP-ошибок прямых REST API.
pub fn classify_http_error(
    provider: &str,
    status: u16,
    raw_body: &str,
    model: Option<&str>,
    retry_after_hdr: Option<u64>,
) -> StructuredError {
    let clean_body = redact_secrets(raw_body);
    let v: Value = serde_json::from_str(&clean_body).unwrap_or(Value::Null);
    let status_token = v
        .pointer("/error/status")
        .or_else(|| v.pointer("/error/code"))
        .or_else(|| v.pointer("/error/type"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let detail = v
        .pointer("/error/message")
        .or_else(|| v.get("message"))
        .and_then(Value::as_str)
        .map(|s| redact_secrets(s).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| clean_body.trim().chars().take(260).collect());

    classify_error_core(
        provider,
        false,
        Some(status),
        status_token,
        None,
        &clean_body,
        &detail,
        false,
        model,
        retry_after_hdr,
    )
}

/// Обратно совместимая обёртка для внутренних вызовов (возвращает текст сообщения и legacy-kind).
pub fn classify_cli_error(
    provider: &str,
    exit_code: Option<i32>,
    raw_stderr: &str,
    raw_stdout: &str,
) -> (String, &'static str) {
    let se = classify_cli_error_structured(provider, exit_code, raw_stderr, raw_stdout, None);
    (se.message, se.legacy_kind)
}

pub fn open_official_auth_url(url: &str) -> Result<Value, String> {
    let trimmed = url.trim();
    if !is_allowed_login_url(trimmed)
        && !matches!(
            trimmed
                .strip_prefix("https://")
                .and_then(|r| r.split(['/', '?', '#']).next())
                .filter(|a| !a.contains('@'))
                .and_then(|a| a.split(':').next())
                .unwrap_or("")
                .to_ascii_lowercase()
                .as_str(),
            "aistudio.google.com" | "console.cloud.google.com" | "platform.openai.com"
        )
    {
        return Err("Ссылка не входит в список официальных доменов входа".to_string());
    }
    open_system_browser(trimmed)?;
    Ok(json!({ "opened": true }))
}

#[cfg(test)]
mod cli_auth_tests {
    use super::*;

    #[test]
    fn redacts_tokens_and_query_params() {
        let s = "Authorization: Bearer ya29.secret_tok_123456 https://cb.local?access_token=tok_first_112233&refresh_token=r_9876543210 sk-proj-abcdefghijklmno";
        let r = redact_secrets(s);
        assert!(!r.contains("secret_tok"));
        assert!(!r.contains("tok_first_112233"));
        assert!(!r.contains("9876543210"));
        assert!(!r.contains("abcdefghijklmno"));
    }

    #[test]
    fn quotes_paths_with_spaces_safely() {
        assert_eq!(posix_sq("/Users/O'Brien/My Apps/codex"), "'/Users/O'\\''Brien/My Apps/codex'");
    }

    #[test]
    fn validates_cloud_project_ids() {
        assert_eq!(validate_cloud_project("my-gcp-proj-123").unwrap().as_deref(), Some("my-gcp-proj-123"));
        assert_eq!(validate_cloud_project("   ").unwrap(), None);
        assert!(validate_cloud_project("bad project; rm -rf /").is_err());
    }

    #[test]
    fn parses_codex_and_claude_statuses() {
        let (st, ok, meth, _, _, _) = parse_codex_status_output(true, "Logged in using ChatGPT", "");
        assert_eq!((st, ok, meth), ("authenticated", true, "chatgpt_oauth"));

        let (st2, ok2, _, _, _, _) = parse_codex_status_output(false, "", "Not logged in");
        assert_eq!((st2, ok2), ("unauthenticated", false));

        let (st3, ok3, meth3, lbl3, _, _, _) = parse_claude_status_json(
            true,
            r#"{"loggedIn":true,"authMethod":"claude.ai","email":"user@example.com"}"#,
            "",
        );
        assert_eq!((st3, ok3, meth3), ("authenticated", true, "claude_oauth"));
        assert_eq!(lbl3.as_deref(), Some("user@example.com"));

        let (st4, ok4, _, _, _, _, _) = parse_claude_status_json(false, r#"{"loggedIn":false}"#, "");
        assert_eq!((st4, ok4), ("unauthenticated", false));
    }

    #[test]
    fn detects_gemini_cloud_project_requirement() {
        let (_, kind) = classify_cli_error(
            "gemini",
            Some(1),
            "Failed to login. Message: This account requires setting the GOOGLE_CLOUD_PROJECT env var.",
            "",
        );
        assert_eq!(kind, "needs_cloud_project");
    }

    #[test]
    fn exit_code_3_without_quota_evidence_is_unknown_error() {
        let se = classify_cli_error_structured("gemini", Some(3), "", "", Some("gemini-4-neon"));
        assert_eq!(se.code, "UNKNOWN_ERROR");
        assert_eq!(se.legacy_kind, "error");
        let se2 = classify_cli_error_structured("gemini", Some(3), "unexpected internal wrapper abort", "", Some("gemini-4-neon"));
        assert_eq!(se2.code, "UNKNOWN_ERROR");
    }

    #[test]
    fn merges_stdout_when_stderr_has_noise() {
        let se = classify_cli_error_structured(
            "gemini",
            Some(3),
            "warn: telemetry disabled",
            r#"AGY_ERROR:{"code":503,"status":"UNAVAILABLE","message":"backend overloaded","retryable":true}"#,
            Some("gemini-4-neon"),
        );
        assert_eq!(se.code, "PROVIDER_UNAVAILABLE");
        assert!(se.retryable);
    }

    #[test]
    fn classifies_all_ten_error_categories_distinctly() {
        assert_eq!(classify_http_error("openai", 429, r#"{"error":{"message":"Rate limit reached (RPM)"}}"#, None, Some(12)).code, "RATE_LIMIT");
        assert_eq!(classify_cli_error_structured("gemini", Some(3), r#"AGY_ERROR:{"code":429,"status":"RESOURCE_EXHAUSTED","message":"individual quota reached for model"}"#, "", None).code, "MODEL_QUOTA_EXHAUSTED");
        assert_eq!(classify_http_error("openai", 429, r#"{"error":{"code":"insufficient_quota","message":"You exceeded your current quota"}}"#, None, None).code, "ACCOUNT_QUOTA_EXHAUSTED");
        assert_eq!(classify_http_error("anthropic", 529, r#"{"error":{"type":"overloaded_error","message":"Overloaded"}}"#, None, None).code, "PROVIDER_UNAVAILABLE");
        assert_eq!(classify_http_error("openai", 401, r#"{"error":{"message":"Invalid API key"}}"#, None, None).code, "AUTH_ERROR");
        assert_eq!(classify_cli_error_structured("openai", Some(1), "ECONNREFUSED 1.2.3.4:443", "", None).code, "NETWORK_ERROR");
        assert_eq!(classify_http_error("gemini", 504, r#"{"error":{"status":"DEADLINE_EXCEEDED","message":"timed out"}}"#, None, None).code, "TIMEOUT");
        assert_eq!(classify_http_error("openai", 404, r#"{"error":{"code":"model_not_found","message":"Model does not exist"}}"#, None, None).code, "MODEL_NOT_AVAILABLE");
        assert_eq!(classify_http_error("anthropic", 400, r#"{"error":{"type":"invalid_request_error","message":"maximum context length exceeded"}}"#, None, None).code, "INVALID_REQUEST");
        assert_eq!(classify_cli_error_structured("gemini", Some(7), "unrecognized failure xyz", "", None).code, "UNKNOWN_ERROR");
    }
}


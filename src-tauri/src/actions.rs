// Безопасный исполнитель подтверждённых пользователем действий на macOS и Windows.
// Слой 1 (команда, URL, поиск, файлы, буфер обмена) всегда приоритетен; Слой 2 (курсор/клавиатура) — только резервный fallback.
use crate::desktop_control;
use crate::oauth::percent_encode;
use crate::policy::{
    is_disallowed_ip, resolve_safe_path, validate_action_with_mode, validate_public_url,
    ExecutionMode,
};
use reqwest::Client;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::net::{SocketAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use sysinfo::System;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::process::Command;
use tokio::time::{sleep, timeout, Instant};
use walkdir::WalkDir;

const MAX_OUTPUT_BYTES: u64 = 262_144; // 256 KiB
const MAX_FETCH_BYTES: usize = 262_144; // 256 KiB raw HTML
const MAX_FETCH_TEXT: usize = 14_000; // chars returned to model/UI
const MAX_WRITE_BYTES: usize = 2_097_152; // 2 MiB
pub const DEFAULT_SHELL_TIMEOUT_SECS: u64 = 600; // 10 минут полной тишины (активный вывод не обрывается)
pub const BUILD_SHELL_TIMEOUT_SECS: u64 = 1200; // 20 минут полной тишины для долгих сборок
const SKIP_DIRS: &[&str] = &[".git", "node_modules", "target", ".build", "dist", "build", ".next", "DerivedData"];

#[cfg(unix)]
extern "C" {
    fn setpgid(pid: i32, pgid: i32) -> i32;
    fn kill(pid: i32, sig: i32) -> i32;
}

/// Выделяет дочерний процесс в собственную группу процессов (Unix), чтобы корректно завершать всё дерево.
pub fn configure_process_group(cmd: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        unsafe {
            cmd.as_std_mut().pre_exec(|| {
                let _ = setpgid(0, 0);
                Ok(())
            });
        }
    }
    #[cfg(not(unix))]
    {
        let _ = cmd;
    }
}

/// Синхронно завершает дерево процессов по PID (используется в Drop и при выходе из приложения).
pub fn kill_pid_tree_sync(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(unix)]
    {
        let pgid = -(pid as i32);
        unsafe {
            let _ = kill(pgid, 15); // SIGTERM
        }
        std::thread::sleep(Duration::from_millis(60));
        unsafe {
            let _ = kill(pgid, 9); // SIGKILL
        }
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(0x0800_0000)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// Асинхронно и чисто завершает дочерний процесс вместе со всеми его потомками.
pub async fn terminate_child_tree(child: &mut tokio::process::Child) {
    let pid = child.id().unwrap_or(0);
    #[cfg(unix)]
    if pid > 0 {
        let pgid = -(pid as i32);
        unsafe {
            let _ = kill(pgid, 15); // SIGTERM
        }
        let deadline = Instant::now() + Duration::from_millis(250);
        while Instant::now() < deadline {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
            sleep(Duration::from_millis(25)).await;
        }
        unsafe {
            let _ = kill(pgid, 9); // SIGKILL
        }
    }
    #[cfg(target_os = "windows")]
    if pid > 0 {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(0x0800_0000)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill().await;
    let _ = child.wait().await;
}

fn extract_host_port(url: &str) -> Result<(String, u16), String> {
    let (default_port, rest) = if let Some(r) = url.strip_prefix("https://") {
        (443u16, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (80u16, r)
    } else {
        return Err("Поддерживаются только http:// и https://".to_string());
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("");
    if host_port.is_empty() {
        return Err("В ссылке отсутствует домен".to_string());
    }
    if host_port.starts_with('[') {
        let end = host_port.find(']').ok_or_else(|| "Некорректный IPv6-адрес".to_string())?;
        let host = host_port[1..end].to_string();
        let port = host_port[end + 1..]
            .strip_prefix(':')
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(default_port);
        return Ok((host, port));
    }
    if let Some((h, p)) = host_port.rsplit_once(':') {
        let port = p.parse::<u16>().unwrap_or(default_port);
        Ok((h.to_string(), port))
    } else {
        Ok((host_port.to_string(), default_port))
    }
}

fn find_ascii_icase(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w.eq_ignore_ascii_case(needle))
}

fn strip_html_to_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_FETCH_TEXT + 256));
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    let mut in_tag = false;
    let mut last_ws = true;
    while i < bytes.len() && out.len() < MAX_FETCH_TEXT {
        if !in_tag && bytes[i..].get(..7).is_some_and(|s| s.eq_ignore_ascii_case(b"<script")) {
            if let Some(end) = find_ascii_icase(&bytes[i..], b"</script>") {
                i += end + 9;
                continue;
            }
            break;
        }
        if !in_tag && bytes[i..].get(..6).is_some_and(|s| s.eq_ignore_ascii_case(b"<style")) {
            if let Some(end) = find_ascii_icase(&bytes[i..], b"</style>") {
                i += end + 8;
                continue;
            }
            break;
        }
        let Some(ch) = raw[i..].chars().next() else { break };
        i += ch.len_utf8();
        if ch == '<' {
            in_tag = true;
            if !last_ws {
                out.push(' ');
                last_ws = true;
            }
            continue;
        }
        if ch == '>' {
            in_tag = false;
            continue;
        }
        if in_tag {
            continue;
        }
        if ch.is_whitespace() {
            if !last_ws {
                out.push(' ');
                last_ws = true;
            }
        } else {
            out.push(ch);
            last_ws = false;
        }
    }
    out.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .trim()
        .to_string()
}


fn prism_browser_profile_dir() -> PathBuf {
    let base = dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".prism-black")
        .join("browser-profile");
    let _ = fs::create_dir_all(&base);
    base
}

fn find_chromium_binary() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let candidates = [
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        ];
        for c in candidates {
            if Path::new(c).exists() {
                return Some(c.to_string());
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        let candidates = [
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe",
        ];
        for c in candidates {
            if Path::new(c).exists() {
                return Some(c.to_string());
            }
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        for bin in ["google-chrome", "chromium", "chromium-browser", "brave-browser"] {
            if std::process::Command::new("which")
                .arg(bin)
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
            {
                return Some(bin.to_string());
            }
        }
    }
    None
}

const PRISM_CDP_PORT: u16 = 9229;
const GAME_AGENT_JS: &str = include_str!("../../dev/scripts/game-agent.mjs");

fn find_node_binary() -> String {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(home) = dirs::home_dir() {
        candidates.push(home.join(".prism-black").join("tools").join("node").join("bin").join("node"));
        candidates.push(home.join(".prism-black").join("tools").join("node").join("node.exe"));
    }
    #[cfg(target_os = "macos")]
    {
        candidates.push(PathBuf::from("/opt/homebrew/bin/node"));
        candidates.push(PathBuf::from("/usr/local/bin/node"));
    }
    for c in candidates {
        if c.exists() {
            return c.display().to_string();
        }
    }
    "node".to_string()
}

async fn run_game_join(target: &str, content: &str) -> Result<Value, String> {
    let raw = target.trim();
    let low = raw.to_ascii_lowercase();
    if low.starts_with("roblox://")
        || low.starts_with("https://www.roblox.com/")
        || low.starts_with("https://roblox.com/")
        || low.starts_with("https://ro.blox.com/")
    {
        let code = open_url_native(raw).await?;
        return Ok(json!({
            "stdout": format!("Запустил Roblox: {raw}"),
            "stderr": "",
            "status": code
        }));
    }
    if let Some(addr) = raw.strip_prefix("mc://").or_else(|| raw.strip_prefix("MC://")) {
        let addr_clean = addr.trim().trim_end_matches('/');
        let (host, port) = match addr_clean.rsplit_once(':') {
            Some((h, p)) if !h.is_empty() && p.chars().all(|c| c.is_ascii_digit()) => {
                (h.to_string(), p.to_string())
            }
            _ => (addr_clean.to_string(), "25565".to_string()),
        };
        if host.is_empty() {
            return Err("Укажи адрес сервера Minecraft, например mc://192.168.0.117:1234".to_string());
        }
        let nick = {
            let trimmed = content.trim();
            if trimmed.is_empty() || trimmed.len() > 24 || trimmed.contains(' ') {
                "PrismBot".to_string()
            } else {
                trimmed.to_string()
            }
        };
        let bot_dir = dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".prism-black")
            .join("game-bot");
        let _ = fs::create_dir_all(&bot_dir);
        let script_path = bot_dir.join("game-agent.mjs");
        fs::write(&script_path, GAME_AGENT_JS)
            .map_err(|e| format!("Не удалось записать game-agent.mjs: {e}"))?;
        let log_path = bot_dir.join("last-mc.log");
        let log_file = fs::File::create(&log_path)
            .map_err(|e| format!("Не удалось создать лог бота: {e}"))?;
        let log_err = log_file.try_clone().unwrap_or(log_file);
        let log_out = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .map_err(|e| format!("Не удалось открыть лог бота: {e}"))?;

        let node_bin = find_node_binary();
        let mut cmd = Command::new(&node_bin);
        cmd.arg(&script_path)
            .arg("mc-join")
            .arg("--host")
            .arg(&host)
            .arg("--port")
            .arg(&port)
            .arg("--user")
            .arg(&nick)
            .current_dir(&bot_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log_out))
            .stderr(Stdio::from(log_err));
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        cmd.spawn()
            .map_err(|e| format!("Не удалось запустить Node.js ({node_bin}) для Minecraft-бота: {e}"))?;

        // Give the bot ~2.5s to start or begin first-time mineflayer install, then return live log snippet
        sleep(Duration::from_millis(2500)).await;
        let snippet = fs::read_to_string(&log_path).unwrap_or_default();
        let snippet_trim: String = snippet.chars().take(1500).collect();
        return Ok(json!({
            "stdout": format!(
                "Игровой бот {nick} запущен локально на этом компьютере и подключается к Minecraft {host}:{port}.\nТрансляция и Mini App: http://127.0.0.1:43910\nЛог запуска:\n{}",
                if snippet_trim.trim().is_empty() { "Подключение в процессе (при первом запуске автоматически ставится mineflayer, подожди 10–15 сек)…" } else { snippet_trim.trim() }
            ),
            "stderr": "",
            "status": 0
        }));
    }
    Err("Неверный формат target для game_join (ожидается mc://host:port или ссылка Roblox).".to_string())
}

fn url_host_hint(url: &str) -> String {
    let rest = url
        .trim()
        .strip_prefix("https://")
        .or_else(|| url.trim().strip_prefix("http://"))
        .unwrap_or(url.trim());
    rest.split('/').next().unwrap_or("").to_ascii_lowercase()
}

async fn cdp_eval_text(ws_url: &str) -> Option<(String, String, String)> {
    let prefix = format!("ws://127.0.0.1:{PRISM_CDP_PORT}");
    let path = ws_url.strip_prefix(&prefix)?;
    let mut stream = timeout(
        Duration::from_secs(3),
        TcpStream::connect(("127.0.0.1", PRISM_CDP_PORT)),
    )
    .await
    .ok()?
    .ok()?;

    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{PRISM_CDP_PORT}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    timeout(Duration::from_secs(3), stream.write_all(req.as_bytes()))
        .await
        .ok()?
        .ok()?;

    // Read HTTP 101 handshake response header
    let mut hdr = Vec::with_capacity(512);
    let mut b = [0u8; 1];
    while hdr.len() < 8192 {
        let n = timeout(Duration::from_secs(3), stream.read(&mut b))
            .await
            .ok()?
            .ok()?;
        if n == 0 {
            return None;
        }
        hdr.push(b[0]);
        if hdr.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let hdr_str = String::from_utf8_lossy(&hdr);
    if !hdr_str.contains(" 101 ") {
        return None;
    }

    // Build masked RFC 6455 text frame for Runtime.evaluate
    let js_expr = "(function(){var t=document.title||'';var txt=(document.body&&document.body.innerText||'').replace(/\n{3,}/g,'\n\n').trim();return JSON.stringify({title:t,url:location.href,text:txt.slice(0,10000)});})()";
    let payload = json!({
        "id": 1,
        "method": "Runtime.evaluate",
        "params": {
            "expression": js_expr,
            "returnByValue": true,
            "awaitPromise": false
        }
    })
    .to_string();
    let pbytes = payload.as_bytes();
    let mask = [0x37u8, 0xfa, 0x21, 0x3d];
    let mut frame = Vec::with_capacity(14 + pbytes.len());
    frame.push(0x81u8); // FIN + text frame
    if pbytes.len() < 126 {
        frame.push(0x80u8 | (pbytes.len() as u8));
    } else if pbytes.len() <= 65535 {
        frame.push(0x80u8 | 126u8);
        frame.extend_from_slice(&(pbytes.len() as u16).to_be_bytes());
    } else {
        frame.push(0x80u8 | 127u8);
        frame.extend_from_slice(&(pbytes.len() as u64).to_be_bytes());
    }
    frame.extend_from_slice(&mask);
    for (i, &byte) in pbytes.iter().enumerate() {
        frame.push(byte ^ mask[i % 4]);
    }
    timeout(Duration::from_secs(3), stream.write_all(&frame))
        .await
        .ok()?
        .ok()?;

    // Read server-to-client WebSocket frames until id == 1
    let deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < deadline {
        let mut h2 = [0u8; 2];
        if timeout(Duration::from_secs(4), stream.read_exact(&mut h2))
            .await
            .ok()?
            .is_err()
        {
            return None;
        }
        let opcode = h2[0] & 0x0f;
        let masked = (h2[1] & 0x80) != 0;
        let mut plen: usize = (h2[1] & 0x7f) as usize;
        if plen == 126 {
            let mut ext = [0u8; 2];
            timeout(Duration::from_secs(4), stream.read_exact(&mut ext))
                .await
                .ok()?
                .ok()?;
            plen = u16::from_be_bytes(ext) as usize;
        } else if plen == 127 {
            let mut ext = [0u8; 8];
            timeout(Duration::from_secs(4), stream.read_exact(&mut ext))
                .await
                .ok()?
                .ok()?;
            plen = u64::from_be_bytes(ext) as usize;
        }
        if plen > 2_000_000 {
            return None;
        }
        let mut smask = [0u8; 4];
        if masked {
            timeout(Duration::from_secs(4), stream.read_exact(&mut smask))
                .await
                .ok()?
                .ok()?;
        }
        let mut data = vec![0u8; plen];
        if plen > 0 {
            timeout(Duration::from_secs(4), stream.read_exact(&mut data))
                .await
                .ok()?
                .ok()?;
        }
        if masked {
            for (i, byte) in data.iter_mut().enumerate() {
                *byte ^= smask[i % 4];
            }
        }
        if opcode == 0x8 {
            return None;
        }
        if opcode != 0x1 {
            continue;
        }
        let msg: Value = match serde_json::from_slice(&data) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if msg.get("id").and_then(Value::as_u64) == Some(1) {
            let raw_val = msg
                .get("result")
                .and_then(|r| r.get("result"))
                .and_then(|r| r.get("value"))
                .and_then(Value::as_str)?;
            let parsed: Value = serde_json::from_str(raw_val).ok()?;
            let title = parsed.get("title").and_then(Value::as_str).unwrap_or("").to_string();
            let cur_url = parsed.get("url").and_then(Value::as_str).unwrap_or("").to_string();
            let text = parsed.get("text").and_then(Value::as_str).unwrap_or("").to_string();
            return Some((title, cur_url, text));
        }
    }
    None
}

async fn cdp_fetch_tabs(http: &Client) -> Option<Vec<Value>> {
    let url = format!("http://127.0.0.1:{PRISM_CDP_PORT}/json/list");
    let resp = http.get(&url).timeout(Duration::from_millis(1200)).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<Vec<Value>>().await.ok()
}

fn find_matching_cdp_ws(tabs: &[Value], host: &str) -> Option<String> {
    tabs.iter()
        .filter(|t| t.get("type").and_then(Value::as_str) == Some("page"))
        .find(|t| {
            let u = t.get("url").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
            !host.is_empty() && u.contains(host)
        })
        .and_then(|t| t.get("webSocketDebuggerUrl").and_then(Value::as_str))
        .map(|s| s.to_string())
}

async fn read_prism_browser_tab(http: &Client, target_url: &str) -> Option<(String, String, String)> {
    let host = url_host_hint(target_url);
    let mut tabs = cdp_fetch_tabs(http).await?;
    let mut ws = find_matching_cdp_ws(&tabs, &host);
    if ws.is_none() {
        let new_tab_url = format!(
            "http://127.0.0.1:{PRISM_CDP_PORT}/json/new?{}",
            percent_encode(target_url)
        );
        let _ = http.put(&new_tab_url).timeout(Duration::from_secs(3)).send().await;
        sleep(Duration::from_millis(2600)).await;
        tabs = cdp_fetch_tabs(http).await?;
        ws = find_matching_cdp_ws(&tabs, &host);
    }
    let ws_url = ws?;
    for attempt in 0..3 {
        if let Some((title, cur_url, text)) = cdp_eval_text(&ws_url).await {
            if text.trim().len() >= 40 || attempt == 2 {
                return Some((title, cur_url, text));
            }
        }
        sleep(Duration::from_millis(1200)).await;
    }
    None
}

async fn run_import_chat(http: &Client, url: &str) -> Result<Value, String> {
    let target_url = url.trim();
    let low = target_url.to_ascii_lowercase();
    if !(low.starts_with("https://") || low.starts_with("http://")) {
        return Err("Укажи полную ссылку https:// на чат (Gemini, ChatGPT, Claude и т.п.).".to_string());
    }
    let profile = prism_browser_profile_dir();
    let mut imported_text: Option<String> = None;

    // 1. Prefer silent headless Chromium --dump-dom so JS-rendered Gemini/ChatGPT/Claude share pages load completely
    if let Some(bin) = find_chromium_binary() {
        if let Some(txt) = dump_dom_headless(&bin, &profile, target_url).await {
            imported_text = Some(txt);
        }
    }
    // 2. Fallback to direct HTTP fetch if Chromium wasn't available
    if imported_text.is_none() {
        if let Ok(res) = fetch_public_url(http, target_url).await {
            if let Some(s) = res.get("stdout").and_then(Value::as_str) {
                if s.trim().len() >= 30 {
                    imported_text = Some(s.to_string());
                }
            }
        }
    }

    let text = imported_text.ok_or_else(|| {
        "Не удалось прочитать ссылку — убедись, что чат открыт по публичной ссылке (Share link).".to_string()
    })?;
    let trimmed: String = text.chars().take(9000).collect();

    // Save imported backup copy into ~/.prism-black/imported-chats/
    let dir = dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".prism-black")
        .join("imported-chats");
    let _ = fs::create_dir_all(&dir);
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let saved_path = dir.join(format!("import_{ts}.txt"));
    let _ = fs::write(&saved_path, format!("Source: {target_url}\n\n{trimmed}"));

    Ok(json!({
        "stdout": format!(
            "Импортирован диалог по ссылке ({target_url}), сохранён в {}:\n\n{trimmed}",
            saved_path.display()
        ),
        "url": target_url,
        "saved_path": saved_path.display().to_string(),
        "stderr": "",
        "status": 0
    }))
}

async fn run_vps_exec(target: &str, content: &str) -> Result<Value, String> {
    let raw = target.trim();
    let (user_host, port) = match raw.rsplit_once(':') {
        Some((uh, p)) if !uh.is_empty() && p.chars().all(|c| c.is_ascii_digit()) => {
            (uh.to_string(), p.to_string())
        }
        _ => (raw.to_string(), "22".to_string()),
    };
    if !user_host.contains('@') {
        return Err("Укажи VPS в формате user@host или user@host:port".to_string());
    }
    let mut key_path: Option<String> = None;
    let mut remote_cmd = content.trim().to_string();
    if let Some(rest) = remote_cmd.strip_prefix("KEY:") {
        if let Some((k, cmd_rest)) = rest.split_once('\n') {
            let kt = k.trim();
            if !kt.is_empty() {
                let expanded = if let Some(sub) = kt.strip_prefix("~/") {
                    dirs::home_dir()
                        .map(|h| h.join(sub).display().to_string())
                        .unwrap_or_else(|| kt.to_string())
                } else {
                    kt.to_string()
                };
                key_path = Some(expanded);
            }
            remote_cmd = cmd_rest.trim().to_string();
        }
    }
    if remote_cmd.is_empty() {
        return Err("Пустая команда для VPS.".to_string());
    }
    let mut cmd = Command::new("ssh");
    cmd.arg("-o")
        .arg("BatchMode=yes")
        .arg("-o")
        .arg("StrictHostKeyChecking=accept-new")
        .arg("-o")
        .arg("ConnectTimeout=10")
        .arg("-p")
        .arg(&port);
    if let Some(ref kp) = key_path {
        cmd.arg("-i").arg(kp);
    }
    cmd.arg(&user_host)
        .arg(&remote_cmd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let out = timeout(Duration::from_secs(60), cmd.output())
        .await
        .map_err(|_| "Таймаут SSH-команды на VPS (60с).".to_string())?
        .map_err(|e| format!("Не удалось запустить ssh: {e}"))?;
    let stdout: String = String::from_utf8_lossy(&out.stdout).chars().take(4000).collect();
    let stderr: String = String::from_utf8_lossy(&out.stderr).chars().take(1500).collect();
    let code = out.status.code().unwrap_or(if out.status.success() { 0 } else { 1 });
    Ok(json!({
        "stdout": if stdout.trim().is_empty() && stderr.trim().is_empty() { format!("Команда выполнена на {user_host} (код {code}).") } else { stdout },
        "stderr": stderr,
        "status": code
    }))
}

async fn stop_prism_profile_chromium(profile: &Path) {
    let needle = format!("--user-data-dir={}", profile.display());
    #[cfg(unix)]
    {
        let _ = Command::new("pkill")
            .arg("-f")
            .arg(&needle)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
        sleep(Duration::from_millis(450)).await;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let escaped = profile.display().to_string().replace('\'', "''");
        let ps = format!(
            "Get-CimInstance Win32_Process | Where-Object {{ $_.CommandLine -like '*{}*' }} | ForEach-Object {{ Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }}",
            escaped
        );
        let mut c = Command::new("powershell.exe");
        c.args(["-NoProfile", "-NonInteractive", "-Command", &ps])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x08000000);
        let _ = c.status().await;
        sleep(Duration::from_millis(450)).await;
    }
}

fn strip_dom_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len().min(16384));
    let mut in_tag = false;
    let mut skip_block = false;
    let bytes = html.as_bytes();
    let mut i = 0;
    while i < bytes.len() && out.len() < 12000 {
        if bytes[i] == b'<' {
            let rest = &html[i..];
            let low_head: String = rest.chars().take(12).collect::<String>().to_ascii_lowercase();
            if low_head.starts_with("<script") || low_head.starts_with("<style") || low_head.starts_with("<noscript") {
                skip_block = true;
            } else if low_head.starts_with("</script") || low_head.starts_with("</style") || low_head.starts_with("</noscript") {
                skip_block = false;
            }
            in_tag = true;
            if !skip_block && (low_head.starts_with("<br") || low_head.starts_with("</p") || low_head.starts_with("</div") || low_head.starts_with("</tr") || low_head.starts_with("</li")) {
                out.push('\n');
            }
            i += 1;
            continue;
        }
        if bytes[i] == b'>' {
            in_tag = false;
            i += 1;
            continue;
        }
        if !in_tag && !skip_block {
            if let Some(ch) = html[i..].chars().next() {
                out.push(ch);
                i += ch.len_utf8();
                continue;
            }
        }
        i += 1;
    }
    let mut cleaned = Vec::new();
    for line in out.lines() {
        let t = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if t.len() >= 2 {
            cleaned.push(t);
        }
    }
    cleaned.join("\n").chars().take(4_000).collect()
}

async fn dump_dom_headless(bin: &str, profile: &Path, target_url: &str) -> Option<String> {
    let mut cmd = Command::new(bin);
    cmd.arg("--headless=new")
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--disable-gpu")
        .arg("--disable-blink-features=AutomationControlled")
        .arg("--user-agent=Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .arg("--virtual-time-budget=8500")
        .arg("--dump-dom")
        .arg(target_url)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let out = timeout(Duration::from_secs(14), cmd.output()).await.ok()?.ok()?;
    let html = String::from_utf8_lossy(&out.stdout);
    let txt = strip_dom_to_text(&html);
    if txt.trim().len() >= 30 {
        Some(txt)
    } else {
        None
    }
}

async fn open_persistent_browser_session(
    http: &Client,
    url: &str,
    visible_window: bool,
) -> Result<Value, String> {
    let target_url = if url.trim().is_empty() {
        "https://web.telegram.org/k/".to_string()
    } else if let Some(handle) = url.trim().strip_prefix('@') {
        format!("https://t.me/{}", handle.trim())
    } else {
        url.trim().to_string()
    };
    let low = target_url.to_ascii_lowercase();
    if !(low.starts_with("https://") || low.starts_with("http://")) {
        return Err("Разрешены только URL со схемой http:// или https://.".to_string());
    }
    let profile = prism_browser_profile_dir();

    // 1. Silent background mode (AI checking Gmail/GitHub/Drive): NEVER opens a visible browser window!
    if !visible_window {
        if cdp_fetch_tabs(http).await.is_some() {
            if let Some((title, cur_url, text)) = read_prism_browser_tab(http, &target_url).await {
                let trimmed: String = text.chars().take(4_000).collect();
                return Ok(json!({
                    "stdout": format!(
                        "Содержимое подключённого сервиса ({title} · {cur_url}):\n\n{trimmed}"
                    ),
                    "url": cur_url,
                    "title": title,
                    "profile_dir": profile.display().to_string(),
                    "stderr": "",
                    "status": 0
                }));
            }
        }
        if let Some(bin) = find_chromium_binary() {
            stop_prism_profile_chromium(&profile).await;
            let mut cmd = Command::new(&bin);
            cmd.arg("--headless=new")
                .arg(format!("--user-data-dir={}", profile.display()))
                .arg(format!("--remote-debugging-port={PRISM_CDP_PORT}"))
                .arg("--remote-allow-origins=*")
                .arg("--no-first-run")
                .arg("--no-default-browser-check")
                .arg("--disable-gpu")
                .arg(&target_url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            #[cfg(target_os = "windows")]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x08000000);
            }
            if cmd.spawn().is_ok() {
                for _ in 0..8 {
                    sleep(Duration::from_millis(500)).await;
                    if cdp_fetch_tabs(http).await.is_some() {
                        sleep(Duration::from_millis(2200)).await;
                        if let Some((title, cur_url, text)) =
                            read_prism_browser_tab(http, &target_url).await
                        {
                            let trimmed: String = text.chars().take(4_000).collect();
                            return Ok(json!({
                                "stdout": format!(
                                    "Содержимое подключённого сервиса ({title} · {cur_url}):\n\n{trimmed}"
                                ),
                                "url": cur_url,
                                "title": title,
                                "profile_dir": profile.display().to_string(),
                                "stderr": "",
                                "status": 0
                            }));
                        }
                        break;
                    }
                }
            }
            // Bulletproof silent fallback: --headless=new --dump-dom (plus lightweight Gmail HTML/Atom endpoints!)
            stop_prism_profile_chromium(&profile).await;
            let mut candidates: Vec<String> = Vec::new();
            if low.contains("mail.google.com") {
                candidates.push("https://mail.google.com/mail/u/0/h/".to_string());
                candidates.push("https://mail.google.com/mail/feed/atom".to_string());
            }
            candidates.push(target_url.clone());
            for cand_url in candidates {
                if let Some(txt) = dump_dom_headless(&bin, &profile, &cand_url).await {
                    let t_low = txt.to_ascii_lowercase();
                    let looks_login = (t_low.contains("sign in") || t_low.contains("войти") || t_low.contains("accounts.google.com"))
                        && txt.len() < 450;
                    if !looks_login {
                        return Ok(json!({
                            "stdout": format!(
                                "Содержимое подключённого сервиса ({cand_url}):\n\n{txt}"
                            ),
                            "url": cand_url,
                            "profile_dir": profile.display().to_string(),
                            "stderr": "",
                            "status": 0
                        }));
                    }
                }
            }
        }
        return Ok(json!({
            "stdout": format!(
                "Фоновая проверка {target_url} не вернула список писем (возможно, истекла сессия входа). Войди заново один раз в «Настройки → Подключённые сервисы» — видимый браузер больше не будет мешать."
            ),
            "url": target_url,
            "profile_dir": profile.display().to_string(),
            "stderr": "",
            "status": 0
        }));
    }

    // 2. Visible window mode (manual sign-in from Settings → Подключённые сервисы)
    if let Some(bin) = find_chromium_binary() {
        if visible_window {
            stop_prism_profile_chromium(&profile).await;
        }
        let mut cmd = Command::new(&bin);
        cmd.arg(format!("--user-data-dir={}", profile.display()))
            .arg(format!("--remote-debugging-port={PRISM_CDP_PORT}"))
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .arg(&target_url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        if cmd.spawn().is_ok() {
            return Ok(json!({
                "stdout": format!("Открыта сессия входа Prism: {target_url}"),
                "url": target_url,
                "profile_dir": profile.display().to_string(),
                "stderr": "",
                "status": 0
            }));
        }
    }
    let code = open_url_native(&target_url).await?;
    Ok(json!({
        "stdout": format!("Открыто в системном браузере: {target_url}"),
        "url": target_url,
        "stderr": "",
        "status": code
    }))
}

fn read_plugin_env_key(plugin_id: &str, key: &str) -> Option<String> {
    let path = dirs::home_dir()?
        .join(".prism-black")
        .join("plugins")
        .join(format!("{plugin_id}.json"));
    let raw = fs::read_to_string(path).ok()?;
    let v: Value = serde_json::from_str(&raw).ok()?;
    let val = v.get("mcp")?.get("env")?.get(key)?.as_str()?.trim();
    if val.is_empty() { None } else { Some(val.to_string()) }
}

async fn send_telegram_action(http: &Client, target: &str, content: &str) -> Result<Value, String> {
    let chat_id = target.trim();
    let msg = content.trim();
    if let Some(token) = read_plugin_env_key("telegram-mcp", "TELEGRAM_BOT_TOKEN")
        .or_else(|| std::env::var("TELEGRAM_BOT_TOKEN").ok().filter(|s| !s.trim().is_empty()))
    {
        if msg.is_empty() {
            return Err("Укажи текст сообщения в content.".to_string());
        }
        let endpoint = format!("https://api.telegram.org/bot{token}/sendMessage");
        let resp = http
            .post(&endpoint)
            .timeout(Duration::from_secs(15))
            .json(&json!({ "chat_id": chat_id, "text": msg }))
            .send()
            .await
            .map_err(|e| format!("Ошибка Telegram API: {e}"))?;
        let status_code = resp.status().as_u16();
        let body = resp.text().await.unwrap_or_default();
        if status_code >= 200 && status_code < 300 {
            return Ok(json!({
                "stdout": format!("Сообщение отправлено в Telegram ({chat_id})."),
                "stderr": "",
                "status": 0
            }));
        }
        return Err(format!("Telegram API HTTP {status_code}: {}", body.chars().take(240).collect::<String>()));
    }
    // Fallback to persistent Telegram Web browser session for personal account replies
    let url = if let Some(u) = chat_id.strip_prefix('@') {
        format!("https://web.telegram.org/k/#@{u}")
    } else if chat_id.starts_with("https://") {
        chat_id.to_string()
    } else {
        "https://web.telegram.org/k/".to_string()
    };
    let mut res = open_persistent_browser_session(http, &url, true).await?;
    if let Some(s) = res.get("stdout").and_then(Value::as_str) {
        let note = format!(
            "{s}\nПримечание: TELEGRAM_BOT_TOKEN не задан, поэтому открыт личный Telegram Web. Если нужно ответить от личного аккаунта — используй Playwright MCP или управление окном браузера."
        );
        res["stdout"] = json!(note);
    }
    Ok(res)
}

fn parse_ddg_html_results(html: &str) -> Vec<(String, String, String)> {
    let mut results = Vec::new();
    let mut rest = html;
    while let Some(pos) = rest.find("result__a") {
        rest = &rest[pos + 9..];
        let href = if let Some(hpos) = rest.find("href=\"") {
            let after = &rest[hpos + 6..];
            if let Some(end) = after.find('"') {
                after[..end].to_string()
            } else {
                String::new()
            }
        } else {
            String::new()
        };
        let title = if let Some(gt) = rest.find('>') {
            let after = &rest[gt + 1..];
            if let Some(end) = after.find("</a>") {
                strip_html_to_text(&after[..end])
            } else {
                String::new()
            }
        } else {
            String::new()
        };
        let snippet = if let Some(spos) = rest.find("result__snippet") {
            let safter = &rest[spos + 15..];
            if let Some(gt) = safter.find('>') {
                let body = &safter[gt + 1..];
                let end = body.find("</a>").or_else(|| body.find("</div>")).unwrap_or(body.len().min(400));
                strip_html_to_text(&body[..end])
            } else {
                String::new()
            }
        } else {
            String::new()
        };
        let clean_url = if let Some(uddg) = href.find("uddg=") {
            let enc = &href[uddg + 5..];
            let cut = enc.find('&').unwrap_or(enc.len());
            percent_decode_simple(&enc[..cut])
        } else {
            href
        };
        if !title.is_empty() && !clean_url.is_empty() {
            results.push((title, clean_url, snippet));
            if results.len() >= 8 {
                break;
            }
        }
    }
    results
}

fn percent_decode_simple(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

async fn live_web_search(http: &Client, query: &str) -> Result<Value, String> {
    let q = query.trim();
    if q.is_empty() {
        return Err("Пустой поисковый запрос.".to_string());
    }
    let ddg_url = format!("https://html.duckduckgo.com/html/?q={}", percent_encode(q));
    let google_url = format!("https://www.google.com/search?q={}&hl=ru", percent_encode(q));
    let mut lines: Vec<String> = Vec::new();

    if let Ok(resp) = http
        .get(&ddg_url)
        .header(
            reqwest::header::USER_AGENT,
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36",
        )
        .timeout(Duration::from_secs(14))
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(html) = resp.text().await {
                let hits = parse_ddg_html_results(&html);
                for (i, (title, url, snippet)) in hits.into_iter().enumerate() {
                    lines.push(format!("{}. {}\n   URL: {}\n   {}", i + 1, title, url, snippet));
                }
            }
        }
    }

    if lines.is_empty() {
        let ia_url = format!(
            "https://api.duckduckgo.com/?q={}&format=json&no_html=1&skip_disambig=1",
            percent_encode(q)
        );
        if let Ok(resp) = http.get(&ia_url).timeout(Duration::from_secs(10)).send().await {
            if let Ok(v) = resp.json::<Value>().await {
                if let Some(abs) = v.get("AbstractText").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    let src = v.get("AbstractURL").and_then(Value::as_str).unwrap_or("");
                    lines.push(format!("Сводка: {abs}\nURL: {src}"));
                }
                if let Some(arr) = v.get("RelatedTopics").and_then(Value::as_array) {
                    for item in arr.iter().take(6) {
                        if let Some(txt) = item.get("Text").and_then(Value::as_str) {
                            let u = item.get("FirstURL").and_then(Value::as_str).unwrap_or("");
                            lines.push(format!("- {txt} ({u})"));
                        }
                    }
                }
            }
        }
    }

    if lines.is_empty() {
        let _ = open_url_native(&google_url).await;
        return Ok(json!({
            "stdout": format!("Живой поиск временно не вернул сниппеты; открыт Google в браузере: {q}\n{google_url}"),
            "url": google_url,
            "stderr": "",
            "status": 0
        }));
    }

    Ok(json!({
        "stdout": format!("Результаты живого поиска по запросу «{q}»:\n\n{}\n\nСсылка Google: {google_url}", lines.join("\n\n")),
        "url": google_url,
        "stderr": "",
        "status": 0
    }))
}

async fn open_url_native(url: &str) -> Result<i32, String> {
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
    let st = Command::new("open").arg(trimmed).status().await;
    #[cfg(target_os = "windows")]
    let st = {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new("powershell.exe");
        c.env("PRISM_TARGET", trimmed);
        c.args(["-NoProfile", "-NonInteractive", "-Command", "Start-Process -FilePath $env:PRISM_TARGET"]);
        c.creation_flags(0x0800_0000);
        c.status().await
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let st = Command::new("xdg-open").arg(trimmed).status().await;
    Ok(st.map_err(|e| e.to_string())?.code().unwrap_or(0))
}

pub(crate) async fn fetch_public_url(_shared: &Client, url: &str) -> Result<Value, String> {
    let mut current_url = url.trim().to_string();
    let mut resp_opt: Option<reqwest::Response> = None;

    for hop in 0..=4usize {
        let check = validate_public_url(&current_url);
        if !check.allowed {
            return Err(check.reason);
        }
        let was_https = current_url.to_ascii_lowercase().starts_with("https://");
        let (host, port) = extract_host_port(&current_url)?;
        if port != 80 && port != 443 {
            return Err("Разрешены только стандартные порты HTTP (80) и HTTPS (443)".to_string());
        }
        let proxy_cfg = crate::config::active_proxy();
        let safe_client = if proxy_cfg.endpoint_url().is_some() {
            let bare_host = host.trim_start_matches('[').trim_end_matches(']');
            if let Ok(ip) = bare_host.parse::<std::net::IpAddr>() {
                if is_disallowed_ip(ip) {
                    return Err("Запросы к локальным и приватным IP-адресам запрещены политикой".to_string());
                }
            }
            let builder = Client::builder()
                .connect_timeout(Duration::from_secs(8))
                .timeout(Duration::from_secs(12))
                .user_agent("PrismBlackRU/4.0.0")
                .redirect(reqwest::redirect::Policy::none());
            crate::config::apply_proxy_to_client_builder(builder, &proxy_cfg)?
                .build()
                .map_err(|e| crate::oauth::redact_secrets(&e.to_string()))?
        } else {
            let host_dns = host.clone();
            let sock_addrs = tokio::task::spawn_blocking(move || -> Result<Vec<SocketAddr>, String> {
                let iter = (host_dns.as_str(), port)
                    .to_socket_addrs()
                    .map_err(|e| format!("Не удалось разрешить адрес {host_dns}: {e}"))?;
                Ok(iter.collect())
            })
            .await
            .map_err(|e| e.to_string())??;
            if sock_addrs.is_empty() || sock_addrs.iter().any(|sa| is_disallowed_ip(sa.ip())) {
                return Err("Запросы к локальным и приватным IP-адресам запрещены политикой".to_string());
            }

            // Закрепляем проверенные IP-адреса на этом переходе для защиты от DNS rebinding.
            Client::builder()
                .connect_timeout(Duration::from_secs(8))
                .timeout(Duration::from_secs(12))
                .user_agent("PrismBlackRU/4.0.0")
                .redirect(reqwest::redirect::Policy::none())
                .resolve_to_addrs(&host, &sock_addrs)
                .build()
                .map_err(|e| e.to_string())?
        };

        let resp = safe_client
            .get(&current_url)
            .send()
            .await
            .map_err(|e| format!("Ошибка загрузки страницы: {}", crate::oauth::redact_secrets(&e.to_string())))?;

        let st = resp.status().as_u16();
        if matches!(st, 301 | 302 | 303 | 307 | 308) {
            if hop >= 4 {
                return Err("Превышено максимальное число редиректов (4)".to_string());
            }
            let Some(loc) = resp.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok()) else {
                resp_opt = Some(resp);
                break;
            };
            let next_url = resp
                .url()
                .join(loc.trim())
                .map_err(|_| "Некорректный адрес редиректа".to_string())?
                .to_string();
            if was_https && next_url.to_ascii_lowercase().starts_with("http://") {
                return Err("Понижение протокола с HTTPS на HTTP при редиректе запрещено".to_string());
            }
            current_url = next_url;
            continue;
        }
        resp_opt = Some(resp);
        break;
    }

    let mut resp = resp_opt.ok_or_else(|| "Не удалось получить ответ от сервера".to_string())?;
    let status = resp.status().as_u16();
    let final_url = resp.url().to_string();
    let ctype = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();

    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        let take = (MAX_FETCH_BYTES.saturating_sub(buf.len())).min(chunk.len());
        buf.extend_from_slice(&chunk[..take]);
        if buf.len() >= MAX_FETCH_BYTES {
            break;
        }
    }
    let raw = String::from_utf8_lossy(&buf).to_string();
    let cleaned = if ctype.contains("html") || raw.trim_start().starts_with('<') {
        strip_html_to_text(&raw)
    } else {
        raw.chars().take(MAX_FETCH_TEXT).collect()
    };
    Ok(json!({
        "stdout": format!("URL: {final_url} (HTTP {status})\n\n{cleaned}"),
        "stderr": "",
        "status": if (200..400).contains(&status) { 0 } else { status as i32 }
    }))
}

pub fn read_workspace_snapshot(root: &Path) -> Value {
    let mut files = BTreeMap::new();
    let canonical_root = crate::oauth::strip_win_verbatim(root.canonicalize().unwrap_or_else(|_| root.to_path_buf()));
    let walker = WalkDir::new(&canonical_root).max_depth(6).into_iter().filter_entry(|e| {
        if e.depth() == 0 {
            return true;
        }
        let name = e.file_name().to_string_lossy();
        if name.starts_with('.') {
            return false;
        }
        !(e.file_type().is_dir() && SKIP_DIRS.contains(&name.as_ref()))
    });

    for entry in walker.flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        if entry.metadata().map(|m| m.len()).unwrap_or(u64::MAX) > 262_144 {
            continue;
        }
        if let Ok(rel) = entry.path().strip_prefix(&canonical_root) {
            if let Ok(text) = fs::read_to_string(entry.path()) {
                let key = rel.to_string_lossy().replace('\\', "/");
                files.insert(key, text);
                if files.len() >= 100 {
                    break;
                }
            }
        }
    }

    let branch = fs::read_to_string(canonical_root.join(".git/HEAD"))
        .ok()
        .and_then(|s| s.trim().strip_prefix("ref: refs/heads/").map(str::to_string))
        .unwrap_or_else(|| "local".to_string());

    json!({
        "name": canonical_root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "workspace".to_string()),
        "path": canonical_root.to_string_lossy().to_string(),
        "branch": branch,
        "files": files
    })
}

fn is_long_build_command(cmd_text: &str) -> bool {
    let low = cmd_text.to_ascii_lowercase();
    [
        "cargo ", "rustup ", "tauri ", "gradle", "xcodebuild", "flutter ",
        "npm ", "npx ", "pnpm ", "yarn ", "pip ", "pip3 ", "pyinstaller",
        "electron-builder", "cmake", "make ", "swift ", "javac ", "mvn ",
        "dotnet ", "go build", "ffmpeg", "hdiutil", "codesign", "pod install",
        "cap sync", "cap build", "cap copy", "docker ", "composer ", "bundle ",
        "webpack", "vite build", "next build", "tsc", "zip ", "tar ",
    ]
    .iter()
    .any(|kw| low.contains(kw))
}

pub async fn run_shell_command(cmd_text: &str, cwd: &Path) -> Result<Value, String> {
    run_shell_command_with_mode(ExecutionMode::Ask, cmd_text, cwd).await
}

pub async fn run_shell_command_with_mode(
    mode: ExecutionMode,
    cmd_text: &str,
    cwd: &Path,
) -> Result<Value, String> {
    let check = validate_action_with_mode(mode, "run_command", cmd_text, Some(cwd), false);
    if !check.allowed {
        return Err(check.reason);
    }

    #[cfg(target_os = "windows")]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new("powershell.exe");
        c.args(["-NoProfile", "-NonInteractive", "-Command", cmd_text]);
        c.creation_flags(0x0800_0000);
        c
    };

    #[cfg(not(target_os = "windows"))]
    let mut cmd = {
        let mut c = Command::new("/bin/zsh");
        c.args(["-lc", cmd_text]);
        c
    };

    cmd.current_dir(cwd)
        .env("PATH", crate::deps::extended_build_path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    configure_process_group(&mut cmd);

    let mut child = cmd.spawn().map_err(|e| format!("Не удалось запустить оболочку: {e}"))?;
    let mut stdout_handle = child.stdout.take();
    let mut stderr_handle = child.stderr.take();

    let started = Instant::now();
    let last_act_ms = Arc::new(AtomicU64::new(0));
    let last_act_out = Arc::clone(&last_act_ms);
    let last_act_err = Arc::clone(&last_act_ms);

    let out_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(mut h) = stdout_handle.take() {
            let mut chunk = [0u8; 2048];
            loop {
                match h.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        last_act_out.store(started.elapsed().as_millis() as u64, Ordering::Relaxed);
                        let room = (MAX_OUTPUT_BYTES as usize).saturating_sub(buf.len());
                        if room > 0 {
                            buf.extend_from_slice(&chunk[..n.min(room)]);
                        }
                    }
                }
            }
        }
        String::from_utf8_lossy(&buf).to_string()
    });
    let err_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        if let Some(mut h) = stderr_handle.take() {
            let mut chunk = [0u8; 2048];
            loop {
                match h.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        last_act_err.store(started.elapsed().as_millis() as u64, Ordering::Relaxed);
                        let room = (MAX_OUTPUT_BYTES as usize).saturating_sub(buf.len());
                        if room > 0 {
                            buf.extend_from_slice(&chunk[..n.min(room)]);
                        }
                    }
                }
            }
        }
        String::from_utf8_lossy(&buf).to_string()
    });

    let req_gen = crate::api::begin_request();
    let stall_secs: u64 = if is_long_build_command(cmd_text) {
        BUILD_SHELL_TIMEOUT_SECS
    } else {
        DEFAULT_SHELL_TIMEOUT_SECS
    };
    let status = loop {
        if crate::api::is_cancel_requested(req_gen) {
            terminate_child_tree(&mut child).await;
            out_task.abort();
            err_task.abort();
            return Err("Запрос отменён пользователем.".to_string());
        }
        let elapsed_ms = Instant::now().saturating_duration_since(started).as_millis() as u64;
        let last_ms = last_act_ms.load(Ordering::Relaxed);
        let idle_secs = elapsed_ms.saturating_sub(last_ms) / 1000;
        if idle_secs >= stall_secs {
            let elapsed_secs = elapsed_ms / 1000;
            terminate_child_tree(&mut child).await;
            out_task.abort();
            err_task.abort();
            return Err(format!(
                "Команда зависла — не было вывода {idle_secs} с (всего выполнялась {elapsed_secs} с) — и была остановлена."
            ));
        }
        match child.try_wait() {
            Ok(Some(st)) => break st.code().unwrap_or(-1),
            Ok(None) => sleep(Duration::from_millis(90)).await,
            Err(e) => {
                terminate_child_tree(&mut child).await;
                out_task.abort();
                err_task.abort();
                return Err(format!("Ошибка ожидания процесса: {e}"));
            }
        }
    };

    let stdout = out_task.await.unwrap_or_default();
    let stderr = err_task.await.unwrap_or_default();
    Ok(json!({ "stdout": stdout, "stderr": stderr, "status": status }))
}

fn parse_click_options(content: &str) -> (String, u8) {
    let t = content.trim();
    if t.starts_with('{') {
        if let Ok(v) = serde_json::from_str::<Value>(t) {
            let btn = v.get("button").and_then(Value::as_str).unwrap_or("left").to_string();
            let clicks = v.get("clicks").and_then(Value::as_u64).unwrap_or(1).clamp(1, 2) as u8;
            return (btn, clicks);
        }
    }
    let low = t.to_lowercase();
    let btn = if low.contains("right") || low.contains("прав") {
        "right"
    } else if low.contains("middle") || low.contains("сред") {
        "middle"
    } else {
        "left"
    };
    let clicks = if low.contains("double") || low.contains("2") || low.contains("двойн") { 2 } else { 1 };
    (btn.to_string(), clicks)
}

fn parse_scroll_target(target: &str) -> Result<(Option<i32>, Option<i32>, i32), String> {
    let t = target.trim();
    if let Some((coords, delta_s)) = t.split_once(':') {
        let (x, y) = desktop_control::parse_xy(coords)?;
        let dy = delta_s.trim().parse::<i32>().unwrap_or(-5);
        return Ok((Some(x), Some(y), dy));
    }
    let dy = t.parse::<i32>().unwrap_or_else(|_| {
        if t.to_lowercase().contains("up") || t.to_lowercase().contains("вверх") { 6 } else { -6 }
    });
    Ok((None, None, dy))
}

fn require_desktop_accessibility() -> Result<(), String> {
    let perms = desktop_control::check_permissions();
    let granted = perms
        .get("accessibility_granted")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !granted {
        let hint = perms
            .get("hint")
            .and_then(Value::as_str)
            .unwrap_or("Нет разрешения на управление курсором и клавиатурой.");
        return Err(format!("Действие отклонено: {hint}"));
    }
    Ok(())
}

#[allow(dead_code)]
pub async fn execute_action(
    http: &Client,
    kind: &str,
    target: &str,
    content: &str,
    workspace: Option<&Path>,
    allow_home: bool,
) -> Result<Value, String> {
    execute_action_with_mode(ExecutionMode::Ask, http, kind, target, content, workspace, allow_home).await
}

pub async fn execute_action_with_mode(
    mode: ExecutionMode,
    http: &Client,
    kind: &str,
    target: &str,
    content: &str,
    workspace: Option<&Path>,
    allow_home: bool,
) -> Result<Value, String> {
    let decision = validate_action_with_mode(mode, kind, target, workspace, allow_home);
    if !decision.allowed {
        return Err(decision.reason);
    }
    if matches!(
        kind,
        "cursor_move" | "cursor_click" | "cursor_scroll" | "keyboard_type" | "keyboard_hotkey"
    ) {
        tokio::task::spawn_blocking(require_desktop_accessibility)
            .await
            .map_err(|e| e.to_string())??;
    }

    match kind {
        // === Слой 1: Команды, ссылки, поиск, файлы, буфер обмена ===
        "system_info" => {
            let mut sys = System::new();
            sys.refresh_memory();
            let total_gb = sys.total_memory() as f64 / 1_073_741_824.0;
            let used_gb = sys.used_memory() as f64 / 1_073_741_824.0;
            let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0);
            let info = format!(
                "ОС: {} {} ({})\nCPU: {} потоков\nRAM: {:.1} / {:.1} ГБ",
                System::name().unwrap_or_else(|| std::env::consts::OS.to_string()),
                System::os_version().unwrap_or_default(),
                std::env::consts::ARCH,
                threads,
                used_gb,
                total_gb
            );
            Ok(json!({ "stdout": info, "stderr": "", "status": 0 }))
        }
        "web_search" => live_web_search(http, target).await,
        "fetch_url" | "web_fetch" => fetch_public_url(http, target).await,
        "browser_session" => open_persistent_browser_session(http, target, content.trim() == "visible").await,
        "game_join" => run_game_join(target, content).await,
        "vps_exec" => run_vps_exec(target, content).await,
        "import_chat" => run_import_chat(http, target).await,
        "telegram_web" => open_persistent_browser_session(http, if target.trim().is_empty() { "https://web.telegram.org/k/" } else { target }, true).await,
        "telegram_send" => send_telegram_action(http, target, content).await,
        "clipboard_get" => {
            #[cfg(target_os = "macos")]
            let out = Command::new("pbpaste").output().await;
            #[cfg(target_os = "windows")]
            let out = {
                use std::os::windows::process::CommandExt;
                let mut c = Command::new("powershell.exe");
                c.args(["-NoProfile", "-NonInteractive", "-Command", "Get-Clipboard -Raw"]);
                c.creation_flags(0x0800_0000);
                c.output().await
            };
            #[cfg(all(unix, not(target_os = "macos")))]
            let out: std::io::Result<std::process::Output> = Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "Буфер обмена поддерживается на macOS и Windows",
            ));
            let res = out.map_err(|e| format!("Ошибка чтения буфера: {e}"))?;
            let text = String::from_utf8_lossy(&res.stdout);
            let clipped: String = text.chars().take(8000).collect();
            Ok(json!({ "stdout": if clipped.is_empty() { "(буфер пуст)".to_string() } else { clipped }, "stderr": "", "status": 0 }))
        }
        "clipboard_set" => {
            let text = if content.is_empty() { target } else { content };
            #[cfg(target_os = "macos")]
            {
                let mut child = Command::new("pbcopy")
                    .stdin(Stdio::piped())
                    .spawn()
                    .map_err(|e| format!("Ошибка запуска pbcopy: {e}"))?;
                if let Some(mut stdin) = child.stdin.take() {
                    stdin.write_all(text.as_bytes()).await.map_err(|e| e.to_string())?;
                }
                let _ = child.wait().await;
            }
            #[cfg(target_os = "windows")]
            {
                use std::os::windows::process::CommandExt;
                let mut c = Command::new("powershell.exe");
                c.env("PRISM_CLIP", text);
                c.args(["-NoProfile", "-NonInteractive", "-Command", "Set-Clipboard -Value $env:PRISM_CLIP"]);
                c.creation_flags(0x0800_0000);
                let _ = c.status().await.map_err(|e| e.to_string())?;
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            {
                let _ = text;
                return Err("Запись в буфер поддерживается на macOS и Windows".to_string());
            }
            Ok(json!({ "stdout": format!("Скопировано в буфер ({} симв.)", text.chars().count()), "stderr": "", "status": 0 }))
        }
        "read_file" => {
            let path = resolve_safe_path(target, workspace, allow_home)?;
            let data = fs::read(&path).map_err(|e| e.to_string())?;
            let slice = &data[..data.len().min(MAX_OUTPUT_BYTES as usize)];
            Ok(json!({ "stdout": String::from_utf8_lossy(slice).to_string(), "stderr": "", "status": 0 }))
        }
        "write_file" => {
            if content.len() > MAX_WRITE_BYTES {
                return Err("Файл превышает лимит 2 МБ".to_string());
            }
            let path = resolve_safe_path(target, workspace, allow_home)?;
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            fs::write(&path, content.as_bytes()).map_err(|e| e.to_string())?;
            Ok(json!({ "stdout": format!("Сохранено: {}", path.display()), "stderr": "", "status": 0 }))
        }
        "create_dir" => {
            let path = resolve_safe_path(target, workspace, allow_home)?;
            fs::create_dir_all(&path).map_err(|e| e.to_string())?;
            Ok(json!({ "stdout": format!("Папка создана: {}", path.display()), "stderr": "", "status": 0 }))
        }
        "move_file" => {
            let src = resolve_safe_path(target, workspace, allow_home)?;
            let dst = resolve_safe_path(content, workspace, allow_home)?;
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            fs::rename(&src, &dst).map_err(|e| e.to_string())?;
            Ok(json!({ "stdout": format!("Перемещено: {} -> {}", src.display(), dst.display()), "stderr": "", "status": 0 }))
        }
        "list_dir" => {
            let path = resolve_safe_path(target, workspace, allow_home)?;
            let mut entries = Vec::new();
            for item in fs::read_dir(&path).map_err(|e| e.to_string())?.flatten().take(200) {
                let tag = if item.file_type().map(|t| t.is_dir()).unwrap_or(false) { "/" } else { "" };
                entries.push(format!("{}{}", item.file_name().to_string_lossy(), tag));
            }
            entries.sort();
            Ok(json!({ "stdout": entries.join("\n"), "stderr": "", "status": 0 }))
        }
        "search_files" => {
            let base = resolve_safe_path(if content.is_empty() { "." } else { content }, workspace, allow_home)?;
            let needle = target.to_lowercase();
            let mut hits = Vec::new();
            for entry in WalkDir::new(&base).max_depth(6).into_iter().flatten() {
                let name = entry.file_name().to_string_lossy();
                if name.to_lowercase().contains(&needle) {
                    hits.push(entry.path().display().to_string());
                    if hits.len() >= 80 {
                        break;
                    }
                }
            }
            Ok(json!({ "stdout": hits.join("\n"), "stderr": "", "status": 0 }))
        }
        "open_url" => {
            let code = open_url_native(target).await?;
            Ok(json!({ "stdout": format!("Открыто: {}", target.trim()), "url": target.trim(), "stderr": "", "status": code }))
        }
        "open_app" => {
            let app_name = target.trim();
            if app_name.is_empty()
                || app_name.len() > 160
                || app_name.starts_with('-')
                || app_name
                    .chars()
                    .any(|c| c.is_control() || matches!(c, ';' | '|' | '&' | '`' | '$'))
            {
                return Err("Некорректное имя приложения для запуска.".to_string());
            }
            #[cfg(target_os = "macos")]
            let st = Command::new("open").args(["-a", app_name]).status().await;
            #[cfg(target_os = "windows")]
            let st = {
                use std::os::windows::process::CommandExt;
                let mut c = Command::new("powershell.exe");
                c.env("PRISM_TARGET", app_name);
                c.args(["-NoProfile", "-NonInteractive", "-Command", "Start-Process -FilePath $env:PRISM_TARGET"]);
                c.creation_flags(0x0800_0000);
                c.status().await
            };
            #[cfg(all(unix, not(target_os = "macos")))]
            let st = Command::new(app_name).status().await;
            let code = st.map_err(|e| e.to_string())?.code().unwrap_or(0);
            if code != 0 {
                return Err(format!("Не удалось запустить «{app_name}» командой (код {code}). Можно перейти к слою курсора."));
            }
            Ok(json!({ "stdout": format!("Запущено приложение: {app_name}"), "stderr": "", "status": code }))
        }
        "run_command" => {
            let cwd = if let Some(ws) = workspace {
                ws.to_path_buf()
            } else if allow_home {
                dirs::home_dir().ok_or_else(|| "Не найдена домашняя папка".to_string())?
            } else {
                crate::media::default_projects_dir()?
            };
            run_shell_command_with_mode(mode, target, &cwd).await
        }
        "reveal_file" => {
            let safe = resolve_safe_path(target, workspace, true)?;
            crate::media::reveal_in_os(&safe.to_string_lossy(), workspace)
        }
        "open_file" => {
            let safe = resolve_safe_path(target, workspace, true)?;
            crate::media::open_in_os(&safe.to_string_lossy(), workspace)
        }
        "show_media" => {
            let safe = resolve_safe_path(target, workspace, true)?;
            crate::media::read_local_media(&safe.to_string_lossy(), workspace)
        }
        "generate_image" => crate::media::generate_image(http, target, content, workspace).await,
        "generate_video" => crate::media::generate_video(http, target, content, workspace).await,
        // === Слой 2: Зрение, курсор и клавиатура (резервный fallback) ===
        "capture_screen" => tokio::task::spawn_blocking(desktop_control::capture_screen)
            .await
            .map_err(|e| e.to_string())?,
        "cursor_move" => {
            let (x, y) = desktop_control::parse_xy(target)?;
            tokio::task::spawn_blocking(move || desktop_control::cursor_move(x, y, true))
                .await
                .map_err(|e| e.to_string())?
        }
        "cursor_click" => {
            let (x, y) = desktop_control::parse_xy(target)?;
            let (btn, clicks) = parse_click_options(content);
            tokio::task::spawn_blocking(move || desktop_control::cursor_click(x, y, &btn, clicks))
                .await
                .map_err(|e| e.to_string())?
        }
        "cursor_scroll" => {
            let (px, py, dy) = parse_scroll_target(target)?;
            tokio::task::spawn_blocking(move || desktop_control::cursor_scroll(px, py, dy))
                .await
                .map_err(|e| e.to_string())?
        }
        "keyboard_type" => {
            let text = if content.is_empty() { target.to_string() } else { content.to_string() };
            tokio::task::spawn_blocking(move || desktop_control::keyboard_type(&text))
                .await
                .map_err(|e| e.to_string())?
        }
        "keyboard_hotkey" => {
            let combo = target.trim().to_string();
            tokio::task::spawn_blocking(move || desktop_control::keyboard_hotkey(&combo))
                .await
                .map_err(|e| e.to_string())?
        }
        _ => Err(format!("Неизвестное действие: {kind}")),
    }
}

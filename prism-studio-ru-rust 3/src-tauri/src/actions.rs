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
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use sysinfo::System;
use tokio::io::AsyncReadExt;
#[cfg(target_os = "macos")]
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::time::{sleep, Instant};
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

async fn fetch_public_url(_shared: &Client, url: &str) -> Result<Value, String> {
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
    let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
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
        "web_search" => {
            let q = target.trim();
            let url = format!("https://www.google.com/search?q={}&hl=ru", percent_encode(q));
            let code = open_url_native(&url).await?;
            Ok(json!({ "stdout": format!("Открыт поиск Google: {q}\n{url}"), "url": url, "stderr": "", "status": code }))
        }
        "fetch_url" => fetch_public_url(http, target).await,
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

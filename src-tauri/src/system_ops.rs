// Системные и рабочие операции рабочего стола Prism Black RU (метрики ОС, файлы, терминал, снимки .prism-checkpoints).
use crate::policy::resolve_safe_path;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::process::Command as StdCommand;
use std::time::{SystemTime, UNIX_EPOCH};
use sysinfo::System;
use walkdir::WalkDir;

const CHECKPOINT_DIR: &str = ".prism-checkpoints";
const SKIP_DIRS: &[&str] = &[
    ".git",
    ".prism-checkpoints",
    "node_modules",
    "target",
    ".build",
    "dist",
    "build",
    ".next",
    "DerivedData",
];
const MAX_READ_BYTES: u64 = 524_288; // 512 KiB
const MAX_LIST_FILES: usize = 250;
const MAX_CP_FILES: usize = 150;
const MAX_CP_TOTAL_BYTES: u64 = 16 * 1024 * 1024; // 16 MiB

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CheckpointManifest {
    id: String,
    label: String,
    created_at: u64,
    file_count: usize,
    total_bytes: u64,
}

fn should_skip_entry(e: &walkdir::DirEntry) -> bool {
    if e.depth() == 0 {
        return false;
    }
    let name = e.file_name().to_string_lossy();
    if name.starts_with('.') {
        return true;
    }
    e.file_type().is_dir() && SKIP_DIRS.contains(&name.as_ref())
}

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn slugify(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if (ch == ' ' || ch == '-' || ch == '_') && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= 28 {
            break;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "snapshot".to_string()
    } else {
        trimmed
    }
}

fn is_safe_cp_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub fn get_system_metrics(workspace: Option<&Path>) -> Value {
    let mut sys = System::new();
    sys.refresh_memory();
    let total_mb = sys.total_memory() / (1024 * 1024);
    let used_mb = sys.used_memory() / (1024 * 1024);
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(0);

    json!({
        "os": std::env::consts::OS,
        "os_name": System::name().unwrap_or_else(|| std::env::consts::OS.to_string()),
        "os_version": System::os_version().unwrap_or_default(),
        "arch": std::env::consts::ARCH,
        "hostname": System::host_name().unwrap_or_else(|| "localhost".to_string()),
        "cpu_cores": cores,
        "mem_used_mb": used_mb,
        "mem_total_mb": total_mb,
        "uptime_sec": System::uptime(),
        "version": env!("CARGO_PKG_VERSION"),
        "workspace_path": workspace.map(|p| p.to_string_lossy().to_string()),
        "workspace_name": workspace.and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string())
    })
}

pub fn list_workspace_files(workspace: &Path) -> Result<Value, String> {
    let canonical = crate::oauth::strip_win_verbatim(
        workspace
            .canonicalize()
            .map_err(|e| format!("Недоступная папка проекта: {e}"))?,
    );
    let mut items = Vec::new();

    for entry in WalkDir::new(&canonical)
        .max_depth(6)
        .into_iter()
        .filter_entry(|e| !should_skip_entry(e))
        .flatten()
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(&canonical) else {
            continue;
        };
        let meta = entry.metadata().ok();
        let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let modified = meta
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        items.push(json!({
            "path": rel.to_string_lossy().replace('\\', "/"),
            "size": size,
            "modified": modified
        }));
        if items.len() >= MAX_LIST_FILES {
            break;
        }
    }

    items.sort_by(|a, b| {
        a.get("path")
            .and_then(Value::as_str)
            .cmp(&b.get("path").and_then(Value::as_str))
    });
    Ok(json!({
        "root": canonical.to_string_lossy().to_string(),
        "count": items.len(),
        "files": items
    }))
}

pub fn read_workspace_file(rel_path: &str, workspace: &Path) -> Result<Value, String> {
    let safe = resolve_safe_path(rel_path, Some(workspace), false)?;
    let meta = fs::metadata(&safe).map_err(|e| format!("Файл не найден: {e}"))?;
    if !meta.is_file() {
        return Err("Указанный путь не является файлом".to_string());
    }
    if meta.len() > MAX_READ_BYTES {
        return Err(format!("Файл слишком большой ({} КБ, лимит 512 КБ)", meta.len() / 1024));
    }
    let bytes = fs::read(&safe).map_err(|e| format!("Ошибка чтения файла: {e}"))?;
    Ok(json!({
        "path": rel_path.replace('\\', "/"),
        "size": bytes.len(),
        "content": String::from_utf8_lossy(&bytes).into_owned()
    }))
}

pub fn open_in_terminal(workspace: Option<&Path>) -> Result<Value, String> {
    let dir = match workspace {
        Some(ws) => ws.to_path_buf(),
        None => dirs::home_dir().ok_or_else(|| "Не найдена рабочая или домашняя папка".to_string())?,
    };
    let canonical = crate::oauth::strip_win_verbatim(
        dir.canonicalize()
            .map_err(|e| format!("Не удалось открыть папку: {e}"))?,
    );
    let dir_str = canonical.to_string_lossy().to_string();

    #[cfg(target_os = "macos")]
    {
        StdCommand::new("open")
            .args(["-a", "Terminal", &dir_str])
            .spawn()
            .map_err(|e| format!("Не удалось запустить Terminal.app: {e}"))?;
    }

    #[cfg(target_os = "windows")]
    {
        let wt_res = StdCommand::new("wt").args(["-d", &dir_str]).spawn();
        if wt_res.is_err() {
            StdCommand::new("powershell.exe")
                .env("PRISM_TERM_DIR", &dir_str)
                .args(["-NoProfile", "-NoExit", "-Command", "Set-Location -LiteralPath $env:PRISM_TERM_DIR"])
                .spawn()
                .map_err(|e| format!("Не удалось запустить PowerShell: {e}"))?;
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        StdCommand::new("x-terminal-emulator")
            .current_dir(&canonical)
            .spawn()
            .map_err(|e| format!("Не удалось запустить системный терминал: {e}"))?;
    }

    Ok(json!({ "ok": true, "path": dir_str }))
}

pub fn create_checkpoint(workspace: &Path, label: &str) -> Result<Value, String> {
    let canonical = crate::oauth::strip_win_verbatim(
        workspace
            .canonicalize()
            .map_err(|e| format!("Недоступная папка проекта: {e}"))?,
    );
    let ts = unix_secs();
    let clean_label = {
        let t = label.trim();
        if t.is_empty() {
            format!("Снимок {ts}")
        } else {
            t.chars().take(80).collect()
        }
    };
    let id = format!("{ts}_{}", slugify(&clean_label));
    let cp_root = canonical.join(CHECKPOINT_DIR).join(&id);
    let files_dir = cp_root.join("files");
    fs::create_dir_all(&files_dir).map_err(|e| format!("Не удалось создать папку чекпоинта: {e}"))?;

    let mut file_count = 0usize;
    let mut total_bytes = 0u64;

    for entry in WalkDir::new(&canonical)
        .max_depth(6)
        .into_iter()
        .filter_entry(|e| !should_skip_entry(e))
        .flatten()
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let size = entry.metadata().map(|m| m.len()).unwrap_or(u64::MAX);
        if size > MAX_READ_BYTES || total_bytes.saturating_add(size) > MAX_CP_TOTAL_BYTES {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(&canonical) else {
            continue;
        };
        let dst = files_dir.join(rel);
        if let Some(parent) = dst.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if fs::copy(entry.path(), &dst).is_ok() {
            file_count += 1;
            total_bytes += size;
            if file_count >= MAX_CP_FILES {
                break;
            }
        }
    }

    let manifest = CheckpointManifest {
        id,
        label: clean_label,
        created_at: ts,
        file_count,
        total_bytes,
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    fs::write(cp_root.join("manifest.json"), manifest_bytes)
        .map_err(|e| format!("Не удалось сохранить манифест чекпоинта: {e}"))?;

    serde_json::to_value(manifest).map_err(|e| e.to_string())
}

pub fn list_checkpoints(workspace: &Path) -> Result<Value, String> {
    let canonical = crate::oauth::strip_win_verbatim(
        workspace
            .canonicalize()
            .map_err(|e| format!("Недоступная папка проекта: {e}"))?,
    );
    let base = canonical.join(CHECKPOINT_DIR);
    if !base.exists() {
        return Ok(json!({ "checkpoints": [] }));
    }

    let mut list: Vec<CheckpointManifest> = Vec::new();
    for entry in fs::read_dir(&base).map_err(|e| e.to_string())?.flatten() {
        if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let mpath = entry.path().join("manifest.json");
        if let Ok(bytes) = fs::read(&mpath) {
            if let Ok(m) = serde_json::from_slice::<CheckpointManifest>(&bytes) {
                list.push(m);
            }
        }
    }
    list.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    list.truncate(40);
    Ok(json!({ "checkpoints": list }))
}

pub fn restore_checkpoint(workspace: &Path, id: &str) -> Result<Value, String> {
    if !is_safe_cp_id(id) {
        return Err("Некорректный идентификатор чекпоинта".to_string());
    }
    let canonical = crate::oauth::strip_win_verbatim(
        workspace
            .canonicalize()
            .map_err(|e| format!("Недоступная папка проекта: {e}"))?,
    );
    let files_dir = canonical.join(CHECKPOINT_DIR).join(id).join("files");
    if !files_dir.is_dir() {
        return Err("Снимок не найден в .prism-checkpoints".to_string());
    }

    let mut restored = 0usize;
    for entry in WalkDir::new(&files_dir).max_depth(6).into_iter().flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(&files_dir) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        let dst = resolve_safe_path(&rel_str, Some(&canonical), false)?;
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::copy(entry.path(), &dst).map_err(|e| format!("Ошибка отката {rel_str}: {e}"))?;
        restored += 1;
    }

    Ok(json!({
        "ok": true,
        "id": id,
        "restored": restored
    }))
}


pub fn send_desktop_notification(title: &str, body: &str) -> Result<Value, String> {
    let clean_title: String = title
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect();
    let clean_body: String = body
        .replace(['\r', '\n'], " ")
        .chars()
        .filter(|c| !c.is_control())
        .take(260)
        .collect();
    let t = if clean_title.trim().is_empty() {
        "Prism Black".to_string()
    } else {
        clean_title.trim().to_string()
    };
    let b = if clean_body.trim().is_empty() {
        "Задача выполнена".to_string()
    } else {
        clean_body.trim().to_string()
    };

    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("osascript")
            .arg("-e")
            .arg("on run argv")
            .arg("-e")
            .arg("display notification (item 2 of argv) with title (item 1 of argv) sound name \"Glass\"")
            .arg("-e")
            .arg("end run")
            .arg("--")
            .arg(&t)
            .arg(&b)
            .status()
            .map_err(|e| format!("osascript error: {e}"))?;
        if !status.success() {
            return Err("Не удалось показать уведомление macOS".to_string());
        }
        return Ok(json!({ "ok": true, "platform": "macos" }));
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        let ps_script = r#"
$t = [System.Security.SecurityElement]::Escape($env:PRISM_NOTIF_TITLE)
$b = [System.Security.SecurityElement]::Escape($env:PRISM_NOTIF_BODY)
[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null
[Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null
$xml = "<toast><visual><binding template='ToastText02'><text id='1'>$t</text><text id='2'>$b</text></binding></visual><audio silent='true'/></toast>"
$doc = New-Object Windows.Data.Xml.Dom.XmlDocument
$doc.LoadXml($xml)
$toast = [Windows.UI.Notifications.ToastNotification]::new($doc)
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('Prism Black').Show($toast)
"#;
        let status = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", ps_script])
            .env("PRISM_NOTIF_TITLE", &t)
            .env("PRISM_NOTIF_BODY", &b)
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map_err(|e| format!("powershell notification error: {e}"))?;
        if !status.success() {
            return Err("Не удалось показать уведомление Windows".to_string());
        }
        return Ok(json!({ "ok": true, "platform": "windows" }));
    }

    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        let status = std::process::Command::new("notify-send")
            .arg("--")
            .arg(&t)
            .arg(&b)
            .status()
            .map_err(|e| format!("notify-send error: {e}"))?;
        if !status.success() {
            return Err("Не удалось показать уведомление Linux".to_string());
        }
        return Ok(json!({ "ok": true, "platform": "linux" }));
    }
}

// Persistent, account-independent sandbox engine (Docker / Podman with policy-guarded local fallback).
// Isolated per workspace so switching AI accounts/providers preserves the exact same workspace & files.
// Note: live host/container processes are never falsely migrated across unrelated environments;
// instead, files, git diffs, command history, and task checkpoints persist safely across handoffs.

use crate::config::{prism_data_dir, read_json_file, write_secure_json};
use crate::policy;
use crate::workspace_state;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const DEFAULT_CONTAINER_NAME: &str = "prism-sandbox-room";
const DEFAULT_IMAGE: &str = "python:3.12-slim";
const MAX_OUTPUT_BYTES: usize = 24_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ActiveSandbox {
    engine: String, // "docker" | "podman" | "local"
    network: bool,
    image: String,
    workspace: String,
    #[serde(default = "default_container_name")]
    container_name: String,
    running: bool,
}

fn default_container_name() -> String {
    DEFAULT_CONTAINER_NAME.to_string()
}

fn container_name_for_workspace(ws: &Path) -> String {
    let hash = workspace_state::workspace_id_for_path(ws);
    format!("prism-sandbox-{}", hash)
}

fn persisted_sandbox_path() -> Option<PathBuf> {
    prism_data_dir().ok().map(|d| d.join("sandbox_state.json"))
}

fn save_persisted_sandbox(sb: Option<&ActiveSandbox>) {
    if let Some(p) = persisted_sandbox_path() {
        match sb {
            Some(v) => {
                let _ = write_secure_json(&p, v);
            }
            None => {
                let _ = fs::remove_file(&p);
            }
        }
    }
}

fn load_saved_sandbox() -> Option<ActiveSandbox> {
    if let Ok(g) = SANDBOX_STATE.lock() {
        if g.is_some() {
            return g.clone();
        }
    }
    let loaded = persisted_sandbox_path().and_then(|p| read_json_file::<ActiveSandbox>(&p));
    if let Some(ref sb) = loaded {
        if let Ok(mut g) = SANDBOX_STATE.lock() {
            *g = Some(sb.clone());
        }
    }
    loaded
}

static SANDBOX_STATE: Mutex<Option<ActiveSandbox>> = Mutex::new(None);

fn hide_window(cmd: &mut Command) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = cmd;
    }
}

fn detect_container_engine() -> Option<&'static str> {
    for bin in ["docker", "podman"] {
        let mut cmd = Command::new(bin);
        cmd.arg("info")
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        hide_window(&mut cmd);
        if let Ok(st) = cmd.status() {
            if st.success() {
                return Some(bin);
            }
        }
    }
    None
}

fn is_container_running(bin: &str, name: &str) -> bool {
    let mut cmd = Command::new(bin);
    cmd.args(["inspect", "-f", "{{.State.Running}}", name]);
    hide_window(&mut cmd);
    if let Ok(out) = cmd.output() {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout);
            return s.trim() == "true";
        }
    }
    false
}

fn resolve_workspace_dir(workspace: Option<&str>) -> Result<PathBuf, String> {
    if let Some(ws) = workspace {
        let trimmed = ws.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_dir() {
                return fs::canonicalize(&p).map(crate::oauth::strip_win_verbatim).map_err(|e| format!("Неверный путь проекта: {e}"));
            }
        }
    }
    let fallback = dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".prism-black-sandbox");
    fs::create_dir_all(&fallback).map_err(|e| format!("Не удалось создать папку песочницы: {e}"))?;
    fs::canonicalize(&fallback).map(crate::oauth::strip_win_verbatim).map_err(|e| e.to_string())
}

fn validate_image_name(raw: Option<&str>) -> String {
    let img = raw.unwrap_or(DEFAULT_IMAGE).trim();
    if img.is_empty() || img.len() > 120 {
        return DEFAULT_IMAGE.to_string();
    }
    if img
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | ':'))
    {
        img.to_string()
    } else {
        DEFAULT_IMAGE.to_string()
    }
}

fn trim_output(bytes: &[u8]) -> String {
    let s = String::from_utf8_lossy(bytes);
    if s.len() <= MAX_OUTPUT_BYTES {
        s.to_string()
    } else {
        let mut start = s.len().saturating_sub(MAX_OUTPUT_BYTES);
        while start < s.len() && !s.is_char_boundary(start) {
            start += 1;
        }
        let tail = &s[start..];
        format!("…(вывод сокращён до 24 KB)\n{tail}")
    }
}

pub fn sandbox_status(workspace: Option<&str>) -> Value {
    let detected = detect_container_engine();
    let saved = load_saved_sandbox();
    let cname = saved
        .as_ref()
        .map(|s| s.container_name.clone())
        .or_else(|| workspace.map(Path::new).filter(|p| p.is_dir()).map(container_name_for_workspace))
        .unwrap_or_else(|| DEFAULT_CONTAINER_NAME.to_string());
    if let Some(bin) = detected {
        let running = is_container_running(bin, &cname);
        let net = saved.as_ref().map(|s| s.network).unwrap_or(true);
        let img = saved
            .as_ref()
            .map(|s| s.image.clone())
            .unwrap_or_else(|| DEFAULT_IMAGE.to_string());
        let ws = saved
            .as_ref()
            .map(|s| s.workspace.clone())
            .or_else(|| workspace.map(|w| w.to_string()))
            .unwrap_or_default();
        return json!({
            "engine": bin,
            "container_available": true,
            "container_running": running,
            "container_name": cname,
            "image": img,
            "network": net,
            "workspace": ws,
            "account_independent": true
        });
    }
    let running = saved.as_ref().map(|s| s.running).unwrap_or(false);
    let ws = saved
        .as_ref()
        .map(|s| s.workspace.clone())
        .or_else(|| workspace.map(|w| w.to_string()))
        .unwrap_or_default();
    json!({
        "engine": "local",
        "container_available": false,
        "container_running": running,
        "container_name": "local-sandbox",
        "image": "host-isolated",
        "network": true,
        "workspace": ws,
        "account_independent": true
    })
}

pub fn sandbox_start(
    workspace: Option<&str>,
    image: Option<&str>,
    network: Option<bool>,
) -> Result<Value, String> {
    let ws_path = resolve_workspace_dir(workspace)?;
    let ws_str = ws_path.to_string_lossy().to_string();
    let cname = container_name_for_workspace(&ws_path);
    let net = network.unwrap_or(true);
    let img = validate_image_name(image);

    if let Some(bin) = detect_container_engine() {
        // Remove stale container for this workspace if any
        let mut rm = Command::new(bin);
        rm.args(["rm", "-f", &cname])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        hide_window(&mut rm);
        let _ = rm.status();

        let mount = format!("{}:/workspace", ws_str);
        let net_mode = if net { "bridge" } else { "none" };
        let mut run = Command::new(bin);
        run.args([
            "run",
            "-d",
            "--rm",
            "--name",
            &cname,
            "--memory=2g",
            "--cpus=2",
            "--network",
            net_mode,
            "-v",
            &mount,
            "-w",
            "/workspace",
            &img,
            "sh",
            "-c",
            "while true; do sleep 3600; done",
        ]);
        hide_window(&mut run);
        let out = run
            .output()
            .map_err(|e| format!("Не удалось запустить {bin}: {e}"))?;
        if !out.status.success() {
            let err = trim_output(&out.stderr);
            return Err(format!("Ошибка запуска контейнера {bin}: {err}"));
        }

        let sb = ActiveSandbox {
            engine: bin.to_string(),
            network: net,
            image: img.clone(),
            workspace: ws_str.clone(),
            container_name: cname.clone(),
            running: true,
        };
        if let Ok(mut guard) = SANDBOX_STATE.lock() {
            *guard = Some(sb.clone());
        }
        save_persisted_sandbox(Some(&sb));
        return Ok(json!({
            "ok": true,
            "engine": bin,
            "container_available": true,
            "container_running": true,
            "container_name": cname,
            "image": img,
            "network": net,
            "workspace": ws_str,
            "account_independent": true
        }));
    }

    // Fallback: isolated local sandbox folder when Docker/Podman is not installed
    let sb = ActiveSandbox {
        engine: "local".to_string(),
        network: net,
        image: "host-isolated".to_string(),
        workspace: ws_str.clone(),
        container_name: "local-sandbox".to_string(),
        running: true,
    };
    if let Ok(mut guard) = SANDBOX_STATE.lock() {
        *guard = Some(sb.clone());
    }
    save_persisted_sandbox(Some(&sb));
    Ok(json!({
        "ok": true,
        "engine": "local",
        "container_available": false,
        "container_running": true,
        "container_name": "local-sandbox",
        "image": "host-isolated",
        "network": net,
        "workspace": ws_str,
        "account_independent": true
    }))
}

pub fn sandbox_stop() -> Result<Value, String> {
    let saved = load_saved_sandbox();
    let cname = saved
        .as_ref()
        .map(|s| s.container_name.clone())
        .unwrap_or_else(|| DEFAULT_CONTAINER_NAME.to_string());
    if let Some(bin) = detect_container_engine() {
        let mut rm = Command::new(bin);
        rm.args(["rm", "-f", &cname])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        hide_window(&mut rm);
        let _ = rm.status();
    }
    if let Ok(mut guard) = SANDBOX_STATE.lock() {
        *guard = None;
    }
    save_persisted_sandbox(None);
    Ok(json!({ "ok": true, "container_running": false }))
}

fn run_with_timeout(mut cmd: Command, timeout_secs: u64) -> Result<(i32, String, String, bool), String> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    hide_window(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Не удалось запустить команду в песочнице: {e}"))?;
    let start = Instant::now();
    let limit = Duration::from_secs(timeout_secs.clamp(5, 180));
    let mut timed_out = false;

    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if start.elapsed() >= limit {
                    timed_out = true;
                    let _ = child.kill();
                    break;
                }
                std::thread::sleep(Duration::from_millis(60));
            }
            Err(e) => return Err(format!("Ошибка ожидания процесса: {e}")),
        }
    }

    let out = child
        .wait_with_output()
        .map_err(|e| format!("Ошибка чтения вывода: {e}"))?;
    let code = out.status.code().unwrap_or(if timed_out { 124 } else { -1 });
    Ok((code, trim_output(&out.stdout), trim_output(&out.stderr), timed_out))
}

pub fn sandbox_exec(
    workspace: Option<&str>,
    command: &str,
    timeout_secs: Option<u64>,
) -> Result<Value, String> {
    let cmd_str = command.trim();
    if cmd_str.is_empty() {
        return Err("Пустая команда для песочницы".to_string());
    }
    let timeout = timeout_secs.unwrap_or(45).clamp(5, 180);
    let started = Instant::now();

    let saved = load_saved_sandbox();
    let engine = saved.as_ref().map(|s| s.engine.as_str()).unwrap_or("local");
    let cname = saved
        .as_ref()
        .map(|s| s.container_name.clone())
        .unwrap_or_else(|| DEFAULT_CONTAINER_NAME.to_string());

    if (engine == "docker" || engine == "podman") && is_container_running(engine, &cname) {
        let mut cmd = Command::new(engine);
        cmd.args(["exec", "-w", "/workspace", &cname, "sh", "-c", cmd_str]);
        let (code, stdout, stderr, timed_out) = run_with_timeout(cmd, timeout)?;
        if let Some(ws) = saved.as_ref().map(|s| Path::new(&s.workspace)).filter(|p| p.is_dir()) {
            let combined = format!("{}\n{}", stdout, stderr);
            workspace_state::record_terminal_command(ws, cmd_str, ws, code, &combined, None);
        }
        return Ok(json!({
            "ok": code == 0 && !timed_out,
            "exit_code": code,
            "timed_out": timed_out,
            "stdout": stdout,
            "stderr": stderr,
            "engine": engine,
            "container_name": cname,
            "duration_ms": started.elapsed().as_millis() as u64
        }));
    }

    // Security hardening: enforce command policy in local host fallback mode too!
    let pol = policy::validate_command(cmd_str);
    if !pol.allowed {
        return Err(pol.reason);
    }

    // Local isolated fallback inside workspace directory
    let ws_path = match saved.as_ref().map(|s| Path::new(&s.workspace)) {
        Some(p) if p.is_dir() => p.to_path_buf(),
        _ => resolve_workspace_dir(workspace)?,
    };

    #[cfg(target_os = "windows")]
    let cmd = {
        let mut c = Command::new("cmd");
        c.args(["/C", cmd_str]).current_dir(&ws_path);
        c
    };
    #[cfg(not(target_os = "windows"))]
    let cmd = {
        let mut c = Command::new("sh");
        c.args(["-lc", cmd_str]).current_dir(&ws_path);
        c
    };

    let (code, stdout, stderr, timed_out) = run_with_timeout(cmd, timeout)?;
    let combined = format!("{}\n{}", stdout, stderr);
    workspace_state::record_terminal_command(&ws_path, cmd_str, &ws_path, code, &combined, None);
    Ok(json!({
        "ok": code == 0 && !timed_out,
        "exit_code": code,
        "timed_out": timed_out,
        "stdout": stdout,
        "stderr": stderr,
        "engine": "local",
        "workspace": ws_path.to_string_lossy(),
        "duration_ms": started.elapsed().as_millis() as u64
    }))
}

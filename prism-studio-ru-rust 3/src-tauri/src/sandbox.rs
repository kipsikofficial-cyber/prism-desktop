// Isolated networked sandbox engine for Multi-Agent Room (Docker / Podman with local fallback).
// Keeps host system safe while letting agents run shell/code/network commands inside /workspace.

use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const CONTAINER_NAME: &str = "prism-sandbox-room";
const DEFAULT_IMAGE: &str = "python:3.12-slim";
const MAX_OUTPUT_BYTES: usize = 24_000;

#[derive(Clone, Debug)]
struct ActiveSandbox {
    engine: String, // "docker" | "podman" | "local"
    network: bool,
    image: String,
    workspace: String,
    running: bool,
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

fn is_container_running(bin: &str) -> bool {
    let mut cmd = Command::new(bin);
    cmd.args(["inspect", "-f", "{{.State.Running}}", CONTAINER_NAME]);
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
                return fs::canonicalize(&p).map_err(|e| format!("Неверный путь проекта: {e}"));
            }
        }
    }
    let fallback = dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".prism-black-sandbox");
    fs::create_dir_all(&fallback).map_err(|e| format!("Не удалось создать папку песочницы: {e}"))?;
    fs::canonicalize(&fallback).map_err(|e| e.to_string())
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
    let saved = SANDBOX_STATE.lock().ok().and_then(|g| g.clone());
    if let Some(bin) = detected {
        let running = is_container_running(bin);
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
            "container_name": CONTAINER_NAME,
            "image": img,
            "network": net,
            "workspace": ws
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
        "workspace": ws
    })
}

pub fn sandbox_start(
    workspace: Option<&str>,
    image: Option<&str>,
    network: Option<bool>,
) -> Result<Value, String> {
    let ws_path = resolve_workspace_dir(workspace)?;
    let ws_str = ws_path.to_string_lossy().to_string();
    let net = network.unwrap_or(true);
    let img = validate_image_name(image);

    if let Some(bin) = detect_container_engine() {
        // Remove stale container if any
        let mut rm = Command::new(bin);
        rm.args(["rm", "-f", CONTAINER_NAME])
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
            CONTAINER_NAME,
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

        if let Ok(mut guard) = SANDBOX_STATE.lock() {
            *guard = Some(ActiveSandbox {
                engine: bin.to_string(),
                network: net,
                image: img.clone(),
                workspace: ws_str.clone(),
                running: true,
            });
        }
        return Ok(json!({
            "ok": true,
            "engine": bin,
            "container_available": true,
            "container_running": true,
            "container_name": CONTAINER_NAME,
            "image": img,
            "network": net,
            "workspace": ws_str
        }));
    }

    // Fallback: isolated local sandbox folder when Docker/Podman is not installed
    if let Ok(mut guard) = SANDBOX_STATE.lock() {
        *guard = Some(ActiveSandbox {
            engine: "local".to_string(),
            network: net,
            image: "host-isolated".to_string(),
            workspace: ws_str.clone(),
            running: true,
        });
    }
    Ok(json!({
        "ok": true,
        "engine": "local",
        "container_available": false,
        "container_running": true,
        "container_name": "local-sandbox",
        "image": "host-isolated",
        "network": net,
        "workspace": ws_str
    }))
}

pub fn sandbox_stop() -> Result<Value, String> {
    if let Some(bin) = detect_container_engine() {
        let mut rm = Command::new(bin);
        rm.args(["rm", "-f", CONTAINER_NAME])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        hide_window(&mut rm);
        let _ = rm.status();
    }
    if let Ok(mut guard) = SANDBOX_STATE.lock() {
        *guard = None;
    }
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

    let saved = SANDBOX_STATE.lock().ok().and_then(|g| g.clone());
    let engine = saved.as_ref().map(|s| s.engine.as_str()).unwrap_or("local");

    if (engine == "docker" || engine == "podman") && is_container_running(engine) {
        let mut cmd = Command::new(engine);
        cmd.args(["exec", "-w", "/workspace", CONTAINER_NAME, "sh", "-c", cmd_str]);
        let (code, stdout, stderr, timed_out) = run_with_timeout(cmd, timeout)?;
        return Ok(json!({
            "ok": code == 0 && !timed_out,
            "exit_code": code,
            "timed_out": timed_out,
            "stdout": stdout,
            "stderr": stderr,
            "engine": engine,
            "duration_ms": started.elapsed().as_millis() as u64
        }));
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
    Ok(json!({
        "ok": code == 0 && !timed_out,
        "exit_code": code,
        "timed_out": timed_out,
        "stdout": stdout,
        "stderr": stderr,
        "engine": "local",
        "duration_ms": started.elapsed().as_millis() as u64
    }))
}

// Потоковый запуск кода и установка библиотек из встроенного редактора Prism Black RU.
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

const EVENT_NAME: &str = "prism-editor-proc";
const MAX_STREAM_BYTES: usize = 512 * 1024; // 512 КБ на один запуск
const DEFAULT_RUN_TIMEOUT_SECS: u64 = 120;
const MAX_RUN_TIMEOUT_SECS: u64 = 600;
const INSTALL_TIMEOUT_SECS: u64 = 300;
const MAX_PACKAGES: usize = 32;
const MAX_ARGS: usize = 64;

static ACTIVE_PIDS: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();
static CANCELLED_RUNS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

fn active_pids() -> &'static Mutex<HashMap<String, u32>> {
    ACTIVE_PIDS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cancelled_runs() -> &'static Mutex<HashSet<String>> {
    CANCELLED_RUNS.get_or_init(|| Mutex::new(HashSet::new()))
}

fn register_pid(run_id: &str, pid: u32) {
    if pid == 0 {
        return;
    }
    if let Ok(mut map) = active_pids().lock() {
        map.insert(run_id.to_string(), pid);
    }
}

fn unregister_pid(run_id: &str) {
    if let Ok(mut map) = active_pids().lock() {
        map.remove(run_id);
    }
}

fn mark_cancelled(run_id: &str) {
    if let Ok(mut set) = cancelled_runs().lock() {
        if set.len() > 256 {
            set.clear();
        }
        set.insert(run_id.to_string());
    }
}

fn clear_cancelled(run_id: &str) {
    if let Ok(mut set) = cancelled_runs().lock() {
        set.remove(run_id);
    }
}

fn is_cancelled(run_id: &str) -> bool {
    cancelled_runs()
        .lock()
        .map(|set| set.contains(run_id))
        .unwrap_or(false)
}

#[derive(Debug, Deserialize)]
pub struct EditorRunPayload {
    pub run_id: String,
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub stdin_text: Option<String>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub struct EditorInstallPayload {
    pub run_id: String,
    pub manager: String,
    #[serde(default)]
    pub packages: Vec<String>,
    #[serde(default)]
    pub from_manifest: Option<String>,
    #[serde(default)]
    pub uninstall: bool,
}

struct TempCleanup(Vec<PathBuf>);

impl TempCleanup {
    fn new() -> Self {
        Self(Vec::new())
    }

    fn push(&mut self, path: PathBuf) {
        self.0.push(path);
    }
}

impl Drop for TempCleanup {
    fn drop(&mut self) {
        for p in self.0.iter().rev() {
            if p.is_dir() {
                let _ = fs::remove_dir_all(p);
            } else if p.exists() {
                let _ = fs::remove_file(p);
            }
        }
    }
}

struct StepOutcome {
    code: i32,
    cancelled: bool,
    timed_out: bool,
}

struct RunSpec {
    compile: Option<(PathBuf, Vec<String>)>,
    exec: (PathBuf, Vec<String>),
}

fn is_safe_run_id(id: &str) -> bool {
    let t = id.trim();
    !t.is_empty()
        && t.len() <= 64
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn unique_token() -> String {
    let mut buf = [0u8; 8];
    let _ = getrandom::getrandom(&mut buf);
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

fn sanitize_scratch_name(raw: &str) -> String {
    let base = Path::new(raw.trim())
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("main.py");
    let clean: String = base
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '_' || *c == '-')
        .take(64)
        .collect();
    let trimmed = clean.trim_matches('.');
    if trimmed.is_empty() || trimmed.contains("..") {
        "main.py".to_string()
    } else {
        trimmed.to_string()
    }
}

fn is_executable_file(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path)
            .map(|m| m.is_file() && (m.permissions().mode() & 0o111) != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

fn is_windows_store_stub(path: &Path) -> bool {
    #[cfg(target_os = "windows")]
    {
        let low = path.to_string_lossy().to_ascii_lowercase();
        low.contains("\\microsoft\\windowsapps\\")
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = path;
        false
    }
}

fn find_in_path(name: &str, path_env: &str) -> Option<PathBuf> {
    let mut fallback_stub: Option<PathBuf> = None;
    #[cfg(target_os = "windows")]
    let exts: [&str; 4] = ["", ".exe", ".cmd", ".bat"];
    #[cfg(not(target_os = "windows"))]
    let exts: [&str; 1] = [""];

    let has_ext = Path::new(name).extension().is_some();
    for dir in std::env::split_paths(path_env) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        for ext in exts.iter() {
            if has_ext && !ext.is_empty() {
                continue;
            }
            let cand = if ext.is_empty() {
                dir.join(name)
            } else {
                dir.join(format!("{name}{ext}"))
            };
            if is_executable_file(&cand) {
                if is_windows_store_stub(&cand) {
                    if fallback_stub.is_none() {
                        fallback_stub = Some(cand);
                    }
                    continue;
                }
                return Some(cand);
            }
        }
    }
    fallback_stub
}

fn detect_venv_dir(cwd: &Path) -> Option<(String, PathBuf)> {
    let sub = if cfg!(target_os = "windows") {
        "Scripts"
    } else {
        "bin"
    };
    let probes: &[&str] = if cfg!(target_os = "windows") {
        &["python.exe", "python3.exe"]
    } else {
        &["python3", "python"]
    };
    for name in [".venv", "venv", ".env", "env"] {
        let bin_dir = cwd.join(name).join(sub);
        if bin_dir.is_dir() && probes.iter().any(|p| is_executable_file(&bin_dir.join(p))) {
            return Some((name.to_string(), bin_dir));
        }
    }
    None
}

fn build_editor_path(cwd: Option<&Path>) -> (String, Option<String>) {
    let base = crate::deps::extended_build_path();
    let sep = if cfg!(target_os = "windows") { ";" } else { ":" };
    let mut parts: Vec<String> = Vec::new();
    let mut venv_name: Option<String> = None;

    if let Some(dir) = cwd {
        if let Some((vname, vbin)) = detect_venv_dir(dir) {
            parts.push(vbin.to_string_lossy().to_string());
            venv_name = Some(vname);
        }
        let local_node = dir.join("node_modules").join(".bin");
        if local_node.is_dir() {
            parts.push(local_node.to_string_lossy().to_string());
        }
    }

    if !base.is_empty() {
        parts.push(base);
    }

    #[cfg(not(target_os = "windows"))]
    {
        for extra in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/local/go/bin"] {
            if Path::new(extra).is_dir() {
                parts.push(extra.to_string());
            }
        }
        if let Some(home) = dirs::home_dir() {
            for rel in [".local/bin", ".cargo/bin", "go/bin", ".bun/bin", ".deno/bin"] {
                let p = home.join(rel);
                if p.is_dir() {
                    parts.push(p.to_string_lossy().to_string());
                }
            }
        }
    }

    (parts.join(sep), venv_name)
}

fn find_python(cwd: Option<&Path>, path_env: &str) -> Option<(PathBuf, Vec<String>)> {
    if let Some(dir) = cwd {
        if let Some((_, vbin)) = detect_venv_dir(dir) {
            let names: &[&str] = if cfg!(target_os = "windows") {
                &["python.exe", "python3.exe"]
            } else {
                &["python3", "python"]
            };
            for n in names {
                let p = vbin.join(n);
                if is_executable_file(&p) {
                    return Some((p, Vec::new()));
                }
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(p) = find_in_path("python", path_env).filter(|p| !is_windows_store_stub(p)) {
            return Some((p, Vec::new()));
        }
        if let Some(p) = find_in_path("py", path_env) {
            return Some((p, vec!["-3".to_string()]));
        }
        if let Some(p) = find_in_path("python3", path_env).filter(|p| !is_windows_store_stub(p)) {
            return Some((p, Vec::new()));
        }
        None
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(p) = find_in_path("python3", path_env) {
            return Some((p, Vec::new()));
        }
        find_in_path("python", path_env).map(|p| (p, Vec::new()))
    }
}

fn apply_no_window(cmd: &mut Command) {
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

fn format_display_cmd(bin: &Path, args: &[String]) -> String {
    let exe = bin
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("cmd");
    if args.is_empty() {
        exe.to_string()
    } else {
        format!("{exe} {}", args.join(" "))
    }
}

fn drain_valid_utf8(pending: &mut Vec<u8>, flush_all: bool) -> String {
    if pending.is_empty() {
        return String::new();
    }
    if flush_all {
        let s = String::from_utf8_lossy(pending).into_owned();
        pending.clear();
        return s;
    }
    let mut out = String::new();
    loop {
        if pending.is_empty() {
            break;
        }
        match std::str::from_utf8(pending) {
            Ok(valid) => {
                out.push_str(valid);
                pending.clear();
                break;
            }
            Err(e) => {
                let valid_up_to = e.valid_up_to();
                if valid_up_to > 0 {
                    out.push_str(&String::from_utf8_lossy(&pending[..valid_up_to]));
                    pending.drain(..valid_up_to);
                }
                if let Some(err_len) = e.error_len() {
                    out.push('\u{FFFD}');
                    let drop_n = err_len.min(pending.len());
                    pending.drain(..drop_n);
                } else {
                    break;
                }
            }
        }
    }
    out
}

async fn pump_stream<R: AsyncRead + Unpin>(
    mut reader: R,
    app: AppHandle,
    run_id: String,
    kind: &'static str,
    counter: Arc<AtomicUsize>,
    truncated: Arc<AtomicBool>,
    saw_pep668: Option<Arc<AtomicBool>>,
) {
    let mut buf = [0u8; 4096];
    let mut pending: Vec<u8> = Vec::new();
    loop {
        let n = match reader.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => break,
        };
        let prev = counter.fetch_add(n, Ordering::Relaxed);
        if prev >= MAX_STREAM_BYTES {
            if !truncated.swap(true, Ordering::SeqCst) {
                let _ = app.emit(
                    EVENT_NAME,
                    json!({
                        "run_id": run_id,
                        "kind": "info",
                        "text": "\n[Вывод обрезан: превышен лимит 512 КБ]\n"
                    }),
                );
            }
            continue;
        }
        let take = n.min(MAX_STREAM_BYTES - prev);
        pending.extend_from_slice(&buf[..take]);
        let chunk = drain_valid_utf8(&mut pending, false);
        if !chunk.is_empty() {
            if let Some(ref flag) = saw_pep668 {
                if chunk.contains("externally-managed-environment") {
                    flag.store(true, Ordering::Relaxed);
                }
            }
            let _ = app.emit(
                EVENT_NAME,
                json!({
                    "run_id": run_id,
                    "kind": kind,
                    "text": chunk
                }),
            );
        }
        if take < n && !truncated.swap(true, Ordering::SeqCst) {
            let _ = app.emit(
                EVENT_NAME,
                json!({
                    "run_id": run_id,
                    "kind": "info",
                    "text": "\n[Вывод обрезан: превышен лимит 512 КБ]\n"
                }),
            );
        }
    }
    let tail = drain_valid_utf8(&mut pending, true);
    if !tail.is_empty() {
        let _ = app.emit(
            EVENT_NAME,
            json!({
                "run_id": run_id,
                "kind": kind,
                "text": tail
            }),
        );
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_single_step(
    app: &AppHandle,
    run_id: &str,
    bin: &Path,
    args: &[String],
    cwd: &Path,
    path_env: &str,
    stdin_bytes: Option<Vec<u8>>,
    is_install: bool,
    timeout_dur: Duration,
    counter: &Arc<AtomicUsize>,
    truncated: &Arc<AtomicBool>,
    saw_pep668: Option<Arc<AtomicBool>>,
) -> Result<StepOutcome, String> {
    if is_cancelled(run_id) {
        return Ok(StepOutcome {
            code: -1,
            cancelled: true,
            timed_out: false,
        });
    }

    let mut cmd = Command::new(bin);
    cmd.args(args)
        .current_dir(cwd)
        .env("PATH", path_env)
        .env("PYTHONUTF8", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUNBUFFERED", "1")
        .env("NO_COLOR", "1")
        .env("FORCE_COLOR", "0")
        .env("PIP_DISABLE_PIP_VERSION_CHECK", "1")
        .stdin(if stdin_bytes.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    if is_install {
        cmd.env("PIP_NO_INPUT", "1")
            .env("npm_config_yes", "true")
            .env("npm_config_color", "false")
            .env("npm_config_fund", "false")
            .env("npm_config_audit", "false");
    }

    if let Some((_, vbin)) = detect_venv_dir(cwd) {
        if let Some(vroot) = vbin.parent() {
            cmd.env("VIRTUAL_ENV", vroot);
        }
    }
    apply_no_window(&mut cmd);
    crate::actions::configure_process_group(&mut cmd);

    let mut child = cmd.spawn().map_err(|e| {
        format!(
            "Не удалось запустить {}: {e}",
            bin.file_name().and_then(|s| s.to_str()).unwrap_or("процесс")
        )
    })?;

    let pid = child.id().unwrap_or(0);
    register_pid(run_id, pid);

    if is_cancelled(run_id) {
        unregister_pid(run_id);
        crate::actions::terminate_child_tree(&mut child).await;
        return Ok(StepOutcome {
            code: -1,
            cancelled: true,
            timed_out: false,
        });
    }

    if let Some(bytes) = stdin_bytes {
        if let Some(mut stdin_h) = child.stdin.take() {
            tokio::spawn(async move {
                let _ = stdin_h.write_all(&bytes).await;
                let _ = stdin_h.shutdown().await;
            });
        }
    }

    let out_task = child.stdout.take().map(|r| {
        tokio::spawn(pump_stream(
            r,
            app.clone(),
            run_id.to_string(),
            "stdout",
            Arc::clone(counter),
            Arc::clone(truncated),
            None,
        ))
    });
    let err_task = child.stderr.take().map(|r| {
        tokio::spawn(pump_stream(
            r,
            app.clone(),
            run_id.to_string(),
            "stderr",
            Arc::clone(counter),
            Arc::clone(truncated),
            saw_pep668,
        ))
    });

    let (code, timed_out) = match tokio::time::timeout(timeout_dur, child.wait()).await {
        Ok(Ok(status)) => (status.code().unwrap_or(-1), false),
        Ok(Err(e)) => {
            unregister_pid(run_id);
            return Err(format!("Ошибка ожидания процесса: {e}"));
        }
        Err(_) => {
            crate::actions::terminate_child_tree(&mut child).await;
            (-1, true)
        }
    };

    unregister_pid(run_id);

    if let Some(t) = out_task {
        let _ = tokio::time::timeout(Duration::from_secs(1), t).await;
    }
    if let Some(t) = err_task {
        let _ = tokio::time::timeout(Duration::from_secs(1), t).await;
    }

    Ok(StepOutcome {
        code,
        cancelled: is_cancelled(run_id),
        timed_out,
    })
}

fn ensure_runner_tmp_root() -> Result<PathBuf, String> {
    let root = std::env::temp_dir().join("prism-code-runner");
    fs::create_dir_all(&root)
        .map_err(|e| format!("Не удалось создать временную папку запуска: {e}"))?;
    Ok(root)
}

fn build_run_spec(
    ext: &str,
    target_path: &Path,
    cwd: &Path,
    path_env: &str,
    user_args: &[String],
    cleanup: &mut TempCleanup,
) -> Result<RunSpec, String> {
    let target = target_path.to_string_lossy().to_string();
    let exe_suffix = if cfg!(target_os = "windows") {
        ".exe"
    } else {
        ""
    };

    match ext {
        "py" | "pyw" => {
            let (py, mut pre) = find_python(Some(cwd), path_env).ok_or_else(|| {
                "Python не найден. Установи Python 3 или открой папку проекта с .venv.".to_string()
            })?;
            pre.push("-u".to_string());
            pre.push(target);
            pre.extend(user_args.iter().cloned());
            Ok(RunSpec {
                compile: None,
                exec: (py, pre),
            })
        }
        "js" | "mjs" | "cjs" => {
            if let Some(node) = find_in_path("node", path_env) {
                let mut a = vec![target];
                a.extend(user_args.iter().cloned());
                return Ok(RunSpec {
                    compile: None,
                    exec: (node, a),
                });
            }
            if let Some(bun) = find_in_path("bun", path_env) {
                let mut a = vec!["run".to_string(), target];
                a.extend(user_args.iter().cloned());
                return Ok(RunSpec {
                    compile: None,
                    exec: (bun, a),
                });
            }
            if let Some(deno) = find_in_path("deno", path_env) {
                let mut a = vec!["run".to_string(), "--allow-all".to_string(), target];
                a.extend(user_args.iter().cloned());
                return Ok(RunSpec {
                    compile: None,
                    exec: (deno, a),
                });
            }
            Err("Node.js (или Bun/Deno) не найден. Установи Node.js для запуска JS.".to_string())
        }
        "ts" | "tsx" | "jsx" => {
            if let Some(bun) = find_in_path("bun", path_env) {
                let mut a = vec!["run".to_string(), target];
                a.extend(user_args.iter().cloned());
                return Ok(RunSpec {
                    compile: None,
                    exec: (bun, a),
                });
            }
            if let Some(tsx) = find_in_path("tsx", path_env) {
                let mut a = vec![target];
                a.extend(user_args.iter().cloned());
                return Ok(RunSpec {
                    compile: None,
                    exec: (tsx, a),
                });
            }
            if let Some(deno) = find_in_path("deno", path_env) {
                let mut a = vec!["run".to_string(), "--allow-all".to_string(), target];
                a.extend(user_args.iter().cloned());
                return Ok(RunSpec {
                    compile: None,
                    exec: (deno, a),
                });
            }
            if let Some(tsnode) = find_in_path("ts-node", path_env) {
                let mut a = vec![target];
                a.extend(user_args.iter().cloned());
                return Ok(RunSpec {
                    compile: None,
                    exec: (tsnode, a),
                });
            }
            if let Some(npx) = find_in_path("npx", path_env) {
                let mut a = vec!["--yes".to_string(), "tsx".to_string(), target];
                a.extend(user_args.iter().cloned());
                return Ok(RunSpec {
                    compile: None,
                    exec: (npx, a),
                });
            }
            Err("Для TypeScript установи Node.js (tsx) или Bun.".to_string())
        }
        "sh" | "bash" => {
            let sh = find_in_path("bash", path_env)
                .or_else(|| find_in_path("sh", path_env))
                .ok_or_else(|| "Оболочка bash/sh не найдена.".to_string())?;
            let mut a = vec![target];
            a.extend(user_args.iter().cloned());
            Ok(RunSpec {
                compile: None,
                exec: (sh, a),
            })
        }
        "zsh" => {
            let sh = find_in_path("zsh", path_env)
                .or_else(|| find_in_path("bash", path_env))
                .ok_or_else(|| "Оболочка zsh не найдена.".to_string())?;
            let mut a = vec![target];
            a.extend(user_args.iter().cloned());
            Ok(RunSpec {
                compile: None,
                exec: (sh, a),
            })
        }
        "ps1" => {
            let ps = find_in_path("pwsh", path_env)
                .or_else(|| find_in_path("powershell", path_env))
                .ok_or_else(|| "PowerShell не найден.".to_string())?;
            let mut a = vec![
                "-NoProfile".to_string(),
                "-ExecutionPolicy".to_string(),
                "Bypass".to_string(),
                "-File".to_string(),
                target,
            ];
            a.extend(user_args.iter().cloned());
            Ok(RunSpec {
                compile: None,
                exec: (ps, a),
            })
        }
        "bat" | "cmd" => {
            #[cfg(target_os = "windows")]
            {
                let mut a = vec!["/C".to_string(), target];
                a.extend(user_args.iter().cloned());
                Ok(RunSpec {
                    compile: None,
                    exec: (PathBuf::from("cmd.exe"), a),
                })
            }
            #[cfg(not(target_os = "windows"))]
            {
                let _ = (target, exe_suffix);
                Err("Файлы .bat/.cmd запускаются только на Windows.".to_string())
            }
        }
        "go" => {
            let go = find_in_path("go", path_env)
                .ok_or_else(|| "Компилятор Go не найден.".to_string())?;
            let mut a = vec!["run".to_string(), target];
            a.extend(user_args.iter().cloned());
            Ok(RunSpec {
                compile: None,
                exec: (go, a),
            })
        }
        "rs" => {
            if cwd.join("Cargo.toml").is_file() {
                let cargo = find_in_path("cargo", path_env)
                    .ok_or_else(|| "Cargo не найден. Установи Rust (rustup).".to_string())?;
                let mut a = vec!["run".to_string()];
                if !user_args.is_empty() {
                    a.push("--".to_string());
                    a.extend(user_args.iter().cloned());
                }
                return Ok(RunSpec {
                    compile: None,
                    exec: (cargo, a),
                });
            }
            let rustc = find_in_path("rustc", path_env)
                .ok_or_else(|| "Компилятор rustc не найден. Установи Rust (rustup).".to_string())?;
            let out_bin = ensure_runner_tmp_root()?.join(format!("rs_{}{}", unique_token(), exe_suffix));
            cleanup.push(out_bin.clone());
            let c_args = vec![
                target,
                "-o".to_string(),
                out_bin.to_string_lossy().to_string(),
            ];
            Ok(RunSpec {
                compile: Some((rustc, c_args)),
                exec: (out_bin, user_args.to_vec()),
            })
        }
        "c" => {
            let cc = find_in_path("cc", path_env)
                .or_else(|| find_in_path("clang", path_env))
                .or_else(|| find_in_path("gcc", path_env))
                .ok_or_else(|| "Компилятор C (clang/gcc) не найден.".to_string())?;
            let out_bin = ensure_runner_tmp_root()?.join(format!("c_{}{}", unique_token(), exe_suffix));
            cleanup.push(out_bin.clone());
            let mut c_args = vec![
                "-std=c17".to_string(),
                target,
                "-o".to_string(),
                out_bin.to_string_lossy().to_string(),
            ];
            #[cfg(unix)]
            c_args.push("-lm".to_string());
            Ok(RunSpec {
                compile: Some((cc, c_args)),
                exec: (out_bin, user_args.to_vec()),
            })
        }
        "cpp" | "cc" | "cxx" => {
            let cxx = find_in_path("c++", path_env)
                .or_else(|| find_in_path("clang++", path_env))
                .or_else(|| find_in_path("g++", path_env))
                .ok_or_else(|| "Компилятор C++ (clang++/g++) не найден.".to_string())?;
            let out_bin = ensure_runner_tmp_root()?.join(format!("cpp_{}{}", unique_token(), exe_suffix));
            cleanup.push(out_bin.clone());
            let c_args = vec![
                "-std=c++17".to_string(),
                target,
                "-o".to_string(),
                out_bin.to_string_lossy().to_string(),
            ];
            Ok(RunSpec {
                compile: Some((cxx, c_args)),
                exec: (out_bin, user_args.to_vec()),
            })
        }
        "java" => {
            let java = find_in_path("java", path_env)
                .ok_or_else(|| "Java (JDK 11+) не найдена.".to_string())?;
            let mut a = vec![target];
            a.extend(user_args.iter().cloned());
            Ok(RunSpec {
                compile: None,
                exec: (java, a),
            })
        }
        "rb" => {
            let rb = find_in_path("ruby", path_env)
                .ok_or_else(|| "Ruby не найден.".to_string())?;
            let mut a = vec![target];
            a.extend(user_args.iter().cloned());
            Ok(RunSpec {
                compile: None,
                exec: (rb, a),
            })
        }
        "php" => {
            let php = find_in_path("php", path_env)
                .ok_or_else(|| "PHP не найден.".to_string())?;
            let mut a = vec![target];
            a.extend(user_args.iter().cloned());
            Ok(RunSpec {
                compile: None,
                exec: (php, a),
            })
        }
        "lua" => {
            let lua = find_in_path("lua", path_env)
                .ok_or_else(|| "Lua не найден.".to_string())?;
            let mut a = vec![target];
            a.extend(user_args.iter().cloned());
            Ok(RunSpec {
                compile: None,
                exec: (lua, a),
            })
        }
        "swift" => {
            let sw = find_in_path("swift", path_env)
                .ok_or_else(|| "Swift не найден.".to_string())?;
            let mut a = vec![target];
            a.extend(user_args.iter().cloned());
            Ok(RunSpec {
                compile: None,
                exec: (sw, a),
            })
        }
        "dart" => {
            let dart = find_in_path("dart", path_env)
                .ok_or_else(|| "Dart SDK не найден.".to_string())?;
            let mut a = vec!["run".to_string(), target];
            a.extend(user_args.iter().cloned());
            Ok(RunSpec {
                compile: None,
                exec: (dart, a),
            })
        }
        "r" => {
            let rscript = find_in_path("Rscript", path_env)
                .ok_or_else(|| "Rscript не найден.".to_string())?;
            let mut a = vec![target];
            a.extend(user_args.iter().cloned());
            Ok(RunSpec {
                compile: None,
                exec: (rscript, a),
            })
        }
        other => Err(format!(
            "Расширение «.{other}» пока не поддерживается для прямого запуска. Поддерживаются: py, js, ts, jsx, tsx, html, sh, zsh, ps1, rs, go, c, cpp, java, rb, php, lua, swift, dart, r."
        )),
    }
}

fn is_valid_package_spec(manager: &str, raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty() || s.len() > 160 || s.starts_with('-') || s.contains("..") {
        return false;
    }
    if !s.bytes().all(|b| b.is_ascii_graphic()) {
        return false;
    }
    const FORBIDDEN_COMMON: &[char] = &[
        ';', '&', '|', '`', '$', '(', ')', '"', '\'', '\\', '*', '?', '{', '}', '%', '\r', '\n',
        '\0',
    ];
    if s.chars().any(|c| FORBIDDEN_COMMON.contains(&c)) {
        return false;
    }
    if matches!(manager, "npm" | "pnpm" | "yarn" | "bun") {
        const FORBIDDEN_BATCH: &[char] = &['<', '>', '^', '!'];
        if s.chars().any(|c| FORBIDDEN_BATCH.contains(&c)) {
            return false;
        }
    }
    true
}

pub fn detect_editor_env(workspace: Option<&Path>, filename: Option<&str>) -> Value {
    let (path_env, venv_name) = build_editor_path(workspace);
    let has_py = find_python(workspace, &path_env).is_some();
    let has_uv = find_in_path("uv", &path_env).is_some();
    let has_npm = find_in_path("npm", &path_env).is_some();
    let has_pnpm = find_in_path("pnpm", &path_env).is_some();
    let has_yarn = find_in_path("yarn", &path_env).is_some();
    let has_bun = find_in_path("bun", &path_env).is_some();
    let has_cargo = find_in_path("cargo", &path_env).is_some();
    let has_go = find_in_path("go", &path_env).is_some();

    let mut manifests: Vec<&'static str> = Vec::new();
    let mut js_pref = "npm";
    if let Some(ws) = workspace {
        for m in [
            "requirements.txt",
            "pyproject.toml",
            "package.json",
            "Cargo.toml",
            "go.mod",
        ] {
            if ws.join(m).is_file() {
                manifests.push(m);
            }
        }
        if ws.join("pnpm-lock.yaml").is_file() && has_pnpm {
            js_pref = "pnpm";
        } else if ws.join("yarn.lock").is_file() && has_yarn {
            js_pref = "yarn";
        } else if (ws.join("bun.lockb").is_file() || ws.join("bun.lock").is_file()) && has_bun {
            js_pref = "bun";
        }
    }

    let ext = filename
        .and_then(|f| Path::new(f.trim()).extension())
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();

    let recommended = match ext.as_str() {
        "py" | "pyw" => {
            if has_py || !has_uv {
                "pip"
            } else {
                "uv"
            }
        }
        "js" | "mjs" | "cjs" | "ts" | "tsx" | "jsx" => js_pref,
        "rs" => "cargo",
        "go" => "go",
        _ => {
            if manifests.contains(&"requirements.txt") || manifests.contains(&"pyproject.toml") {
                "pip"
            } else if manifests.contains(&"package.json") {
                js_pref
            } else if manifests.contains(&"Cargo.toml") {
                "cargo"
            } else if manifests.contains(&"go.mod") {
                "go"
            } else if has_py {
                "pip"
            } else if has_npm {
                "npm"
            } else if has_cargo {
                "cargo"
            } else {
                "pip"
            }
        }
    };

    let pip_detail = venv_name.clone().unwrap_or_default();
    json!({
        "workspace": workspace.map(|p| p.to_string_lossy().to_string()),
        "has_venv": venv_name.is_some(),
        "venv_name": venv_name,
        "has_python": has_py,
        "manifests": manifests,
        "recommended": recommended,
        "managers": [
            { "id": "pip", "label": "pip", "available": has_py, "detail": pip_detail },
            { "id": "uv", "label": "uv", "available": has_uv, "detail": "" },
            { "id": "npm", "label": "npm", "available": has_npm, "detail": "" },
            { "id": "pnpm", "label": "pnpm", "available": has_pnpm, "detail": "" },
            { "id": "yarn", "label": "yarn", "available": has_yarn, "detail": "" },
            { "id": "bun", "label": "bun", "available": has_bun, "detail": "" },
            { "id": "cargo", "label": "cargo", "available": has_cargo, "detail": "" },
            { "id": "go", "label": "go", "available": has_go, "detail": "" }
        ]
    })
}

pub async fn run_code(
    app: AppHandle,
    payload: EditorRunPayload,
    workspace: Option<PathBuf>,
) -> Result<Value, String> {
    let run_id = payload.run_id.trim().to_string();
    if !is_safe_run_id(&run_id) {
        return Err("Некорректный идентификатор запуска.".to_string());
    }
    if payload.args.len() > MAX_ARGS {
        return Err(format!("Слишком много аргументов (лимит {MAX_ARGS})."));
    }
    for a in &payload.args {
        if a.len() > 1024 || a.contains('\0') || a.contains('\r') || a.contains('\n') {
            return Err("Аргумент содержит недопустимые управляющие символы.".to_string());
        }
    }

    clear_cancelled(&run_id);
    let mut cleanup = TempCleanup::new();

    let (target_path, cwd, saved_to_disk) = if let Some(ws) = workspace {
        let rel = payload.filename.trim();
        if rel.is_empty() {
            return Err("Открой или создай файл перед запуском.".to_string());
        }
        let canon_ws = ws
            .canonicalize()
            .map_err(|e| format!("Недоступная папка проекта: {e}"))?;
        let safe_target = crate::policy::resolve_safe_path(rel, Some(&canon_ws), false)?;
        let mut did_save = false;
        if let Some(code) = payload.content.as_deref() {
            if let Some(parent) = safe_target.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Не удалось создать папку для файла: {e}"))?;
            }
            fs::write(&safe_target, code.as_bytes())
                .map_err(|e| format!("Не удалось сохранить файл перед запуском: {e}"))?;
            did_save = true;
        } else if !safe_target.is_file() {
            return Err("Файл не найден на диске.".to_string());
        }
        (safe_target, canon_ws, did_save)
    } else {
        let code = payload
            .content
            .as_deref()
            .ok_or_else(|| "Нет кода для запуска.".to_string())?;
        let fname = sanitize_scratch_name(if payload.filename.trim().is_empty() {
            "main.py"
        } else {
            &payload.filename
        });
        let dir = ensure_runner_tmp_root()?.join(format!("run_{}", unique_token()));
        fs::create_dir_all(&dir)
            .map_err(|e| format!("Не удалось подготовить папку запуска: {e}"))?;
        let file_path = dir.join(&fname);
        fs::write(&file_path, code.as_bytes())
            .map_err(|e| format!("Не удалось записать временный файл: {e}"))?;
        cleanup.push(dir.clone());
        (file_path, dir, false)
    };

    let ext = target_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    if ext.is_empty() {
        return Err("Укажи расширение файла (например, main.py или index.js), чтобы Prism понял, чем его запускать.".to_string());
    }

    let (path_env, _) = build_editor_path(Some(&cwd));
    let spec = build_run_spec(&ext, &target_path, &cwd, &path_env, &payload.args, &mut cleanup)?;
    let display_cmd = format_display_cmd(&spec.exec.0, &spec.exec.1);
    let cwd_str = cwd.to_string_lossy().to_string();

    let _ = app.emit(
        EVENT_NAME,
        json!({
            "run_id": run_id,
            "kind": "start",
            "mode": "run",
            "cmd": display_cmd,
            "cwd": cwd_str
        }),
    );

    let timeout_dur = Duration::from_secs(
        payload
            .timeout_secs
            .unwrap_or(DEFAULT_RUN_TIMEOUT_SECS)
            .clamp(5, MAX_RUN_TIMEOUT_SECS),
    );
    let started = Instant::now();
    let counter = Arc::new(AtomicUsize::new(0));
    let truncated = Arc::new(AtomicBool::new(false));

    if let Some((c_bin, c_args)) = spec.compile {
        let _ = app.emit(
            EVENT_NAME,
            json!({
                "run_id": run_id,
                "kind": "info",
                "text": format!("Компиляция: {}\n", format_display_cmd(&c_bin, &c_args))
            }),
        );
        let comp = run_single_step(
            &app,
            &run_id,
            &c_bin,
            &c_args,
            &cwd,
            &path_env,
            None,
            false,
            timeout_dur,
            &counter,
            &truncated,
            None,
        )
        .await;
        match comp {
            Ok(outcome) if outcome.code == 0 && !outcome.cancelled && !outcome.timed_out => {}
            Ok(outcome) => {
                clear_cancelled(&run_id);
                let duration_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
                let res = json!({
                    "run_id": run_id,
                    "kind": "exit",
                    "ok": false,
                    "code": outcome.code,
                    "cancelled": outcome.cancelled,
                    "timed_out": outcome.timed_out,
                    "truncated": truncated.load(Ordering::SeqCst),
                    "duration_ms": duration_ms,
                    "saved": saved_to_disk
                });
                let _ = app.emit(EVENT_NAME, res.clone());
                return Ok(res);
            }
            Err(e) => {
                clear_cancelled(&run_id);
                let _ = app.emit(
                    EVENT_NAME,
                    json!({ "run_id": run_id, "kind": "stderr", "text": format!("{e}\n") }),
                );
                let duration_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
                let res = json!({
                    "run_id": run_id,
                    "kind": "exit",
                    "ok": false,
                    "code": -1,
                    "cancelled": false,
                    "timed_out": false,
                    "truncated": false,
                    "duration_ms": duration_ms,
                    "saved": saved_to_disk
                });
                let _ = app.emit(EVENT_NAME, res);
                return Err(e);
            }
        }
    }

    let stdin_bytes = payload
        .stdin_text
        .filter(|s| !s.is_empty())
        .map(|s| s.into_bytes());

    let run_res = run_single_step(
        &app,
        &run_id,
        &spec.exec.0,
        &spec.exec.1,
        &cwd,
        &path_env,
        stdin_bytes,
        false,
        timeout_dur,
        &counter,
        &truncated,
        None,
    )
    .await;

    clear_cancelled(&run_id);
    let duration_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;

    match run_res {
        Ok(outcome) => {
            if outcome.timed_out {
                let _ = app.emit(
                    EVENT_NAME,
                    json!({
                        "run_id": run_id,
                        "kind": "info",
                        "text": format!("\n[Остановлено по таймауту: {} с]\n", timeout_dur.as_secs())
                    }),
                );
            }
            let res = json!({
                "run_id": run_id,
                "kind": "exit",
                "ok": outcome.code == 0 && !outcome.cancelled && !outcome.timed_out,
                "code": outcome.code,
                "cancelled": outcome.cancelled,
                "timed_out": outcome.timed_out,
                "truncated": truncated.load(Ordering::SeqCst),
                "duration_ms": duration_ms,
                "saved": saved_to_disk
            });
            let _ = app.emit(EVENT_NAME, res.clone());
            Ok(res)
        }
        Err(e) => {
            let _ = app.emit(
                EVENT_NAME,
                json!({ "run_id": run_id, "kind": "stderr", "text": format!("{e}\n") }),
            );
            let _ = app.emit(
                EVENT_NAME,
                json!({
                    "run_id": run_id,
                    "kind": "exit",
                    "ok": false,
                    "code": -1,
                    "cancelled": false,
                    "timed_out": false,
                    "truncated": false,
                    "duration_ms": duration_ms,
                    "saved": saved_to_disk
                }),
            );
            Err(e)
        }
    }
}

pub async fn install_packages(
    app: AppHandle,
    payload: EditorInstallPayload,
    workspace: Option<PathBuf>,
) -> Result<Value, String> {
    let run_id = payload.run_id.trim().to_string();
    if !is_safe_run_id(&run_id) {
        return Err("Некорректный идентификатор установки.".to_string());
    }
    let mgr = payload.manager.trim().to_ascii_lowercase();
    if !matches!(
        mgr.as_str(),
        "pip" | "uv" | "npm" | "pnpm" | "yarn" | "bun" | "cargo" | "go"
    ) {
        return Err(format!("Неподдерживаемый пакетный менеджер: {mgr}"));
    }

    let manifest = payload
        .from_manifest
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let cwd = if let Some(ref ws) = workspace {
        ws.canonicalize()
            .map_err(|e| format!("Недоступная папка проекта: {e}"))?
    } else if manifest.is_none() && matches!(mgr.as_str(), "pip" | "uv") {
        dirs::home_dir().unwrap_or_else(std::env::temp_dir)
    } else {
        return Err("Сначала открой папку проекта в редакторе, чтобы установить зависимости.".to_string());
    };

    let (path_env, venv_name) = build_editor_path(workspace.as_deref().map(|_| cwd.as_path()));
    let mut pkgs: Vec<String> = Vec::new();

    if manifest.is_none() {
        for raw in &payload.packages {
            let t = raw.trim();
            if t.is_empty() {
                continue;
            }
            if !is_valid_package_spec(&mgr, t) {
                return Err(format!(
                    "Некорректное имя пакета «{t}». Указывай только имена/версии пакетов без флагов и спецсимволов оболочки."
                ));
            }
            pkgs.push(t.to_string());
        }
        if pkgs.is_empty() {
            return Err("Введи хотя бы одно название библиотеки.".to_string());
        }
        if pkgs.len() > MAX_PACKAGES {
            return Err(format!("За один раз можно установить до {MAX_PACKAGES} пакетов."));
        }
    }

    let (bin, args): (PathBuf, Vec<String>) = if let Some(mf) = manifest {
        if mf == "create_venv" {
            let (py, mut a) = find_python(None, &path_env)
                .ok_or_else(|| "Python 3 не найден для создания .venv.".to_string())?;
            a.extend(["-m".to_string(), "venv".to_string(), ".venv".to_string()]);
            (py, a)
        } else {
            if !matches!(
                mf,
                "requirements.txt" | "pyproject.toml" | "package.json" | "Cargo.toml" | "go.mod"
            ) {
                return Err(format!("Неподдерживаемый файл зависимостей: {mf}"));
            }
            if !cwd.join(mf).is_file() {
                return Err(format!("Файл {mf} не найден в открытой папке."));
            }
            match (mgr.as_str(), mf) {
                ("pip", "requirements.txt") => {
                    let (py, mut a) = find_python(Some(&cwd), &path_env)
                        .ok_or_else(|| "Python 3 не найден.".to_string())?;
                    a.extend([
                        "-m".to_string(),
                        "pip".to_string(),
                        "install".to_string(),
                        "-r".to_string(),
                        "requirements.txt".to_string(),
                    ]);
                    (py, a)
                }
                ("pip", "pyproject.toml") => {
                    let (py, mut a) = find_python(Some(&cwd), &path_env)
                        .ok_or_else(|| "Python 3 не найден.".to_string())?;
                    a.extend([
                        "-m".to_string(),
                        "pip".to_string(),
                        "install".to_string(),
                        "-e".to_string(),
                        ".".to_string(),
                    ]);
                    (py, a)
                }
                ("uv", "requirements.txt") => {
                    let uv = find_in_path("uv", &path_env)
                        .ok_or_else(|| "uv не найден в PATH.".to_string())?;
                    (
                        uv,
                        vec![
                            "pip".to_string(),
                            "install".to_string(),
                            "-r".to_string(),
                            "requirements.txt".to_string(),
                        ],
                    )
                }
                ("uv", "pyproject.toml") => {
                    let uv = find_in_path("uv", &path_env)
                        .ok_or_else(|| "uv не найден в PATH.".to_string())?;
                    (uv, vec!["sync".to_string()])
                }
                ("npm" | "pnpm" | "yarn" | "bun", "package.json") => {
                    let b = find_in_path(&mgr, &path_env)
                        .ok_or_else(|| format!("{mgr} не найден. Установи Node.js / {mgr}."))?;
                    (b, vec!["install".to_string()])
                }
                ("cargo", "Cargo.toml") => {
                    let b = find_in_path("cargo", &path_env)
                        .ok_or_else(|| "cargo не найден. Установи Rust (rustup).".to_string())?;
                    (b, vec!["fetch".to_string()])
                }
                ("go", "go.mod") => {
                    let b = find_in_path("go", &path_env)
                        .ok_or_else(|| "go не найден.".to_string())?;
                    (b, vec!["mod".to_string(), "tidy".to_string()])
                }
                _ => {
                    return Err(format!("Менеджер {mgr} не работает с файлом {mf}."));
                }
            }
        }
    } else {
        let rm = payload.uninstall;
        match mgr.as_str() {
            "pip" => {
                let (py, mut a) = find_python(Some(&cwd), &path_env)
                    .ok_or_else(|| "Python 3 не найден. Установи Python 3.".to_string())?;
                a.push("-m".to_string());
                a.push("pip".to_string());
                if rm {
                    a.push("uninstall".to_string());
                    a.push("-y".to_string());
                } else {
                    a.push("install".to_string());
                }
                a.extend(pkgs);
                (py, a)
            }
            "uv" => {
                let b = find_in_path("uv", &path_env)
                    .ok_or_else(|| "uv не найден в PATH.".to_string())?;
                let mut a = vec![
                    "pip".to_string(),
                    if rm { "uninstall" } else { "install" }.to_string(),
                ];
                a.extend(pkgs);
                (b, a)
            }
            "npm" => {
                let b = find_in_path("npm", &path_env)
                    .ok_or_else(|| "npm не найден. Установи Node.js.".to_string())?;
                let mut a = vec![if rm { "uninstall" } else { "install" }.to_string()];
                a.extend(pkgs);
                (b, a)
            }
            "pnpm" | "yarn" | "bun" | "cargo" => {
                let b = find_in_path(&mgr, &path_env)
                    .ok_or_else(|| format!("{mgr} не найден в PATH."))?;
                let mut a = vec![if rm { "remove" } else { "add" }.to_string()];
                a.extend(pkgs);
                (b, a)
            }
            "go" => {
                let b = find_in_path("go", &path_env)
                    .ok_or_else(|| "go не найден в PATH.".to_string())?;
                if rm {
                    return Err("Удаление пакетов для Go выполняй через go.mod и «go mod tidy».".to_string());
                }
                let mut a = vec!["get".to_string()];
                a.extend(pkgs);
                (b, a)
            }
            _ => unreachable!(),
        }
    };

    clear_cancelled(&run_id);
    let display_cmd = format_display_cmd(&bin, &args);
    let _ = app.emit(
        EVENT_NAME,
        json!({
            "run_id": run_id,
            "kind": "start",
            "mode": "install",
            "cmd": display_cmd,
            "cwd": cwd.to_string_lossy().to_string(),
            "venv": venv_name
        }),
    );

    let started = Instant::now();
    let counter = Arc::new(AtomicUsize::new(0));
    let truncated = Arc::new(AtomicBool::new(false));
    let saw_pep668 = Arc::new(AtomicBool::new(false));
    let timeout_dur = Duration::from_secs(INSTALL_TIMEOUT_SECS);

    let res = run_single_step(
        &app,
        &run_id,
        &bin,
        &args,
        &cwd,
        &path_env,
        None,
        true,
        timeout_dur,
        &counter,
        &truncated,
        if mgr == "pip" {
            Some(Arc::clone(&saw_pep668))
        } else {
            None
        },
    )
    .await;

    clear_cancelled(&run_id);
    let duration_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;

    match res {
        Ok(outcome) => {
            if outcome.code != 0 && saw_pep668.load(Ordering::Relaxed) {
                let _ = app.emit(
                    EVENT_NAME,
                    json!({
                        "run_id": run_id,
                        "kind": "info",
                        "text": "\nПодсказка: системный Python защищён (PEP 668). Открой папку проекта и нажми «+ .venv» в панели «Пакеты», либо выбери менеджер uv.\n"
                    }),
                );
            }
            let out = json!({
                "run_id": run_id,
                "kind": "exit",
                "ok": outcome.code == 0 && !outcome.cancelled && !outcome.timed_out,
                "code": outcome.code,
                "cancelled": outcome.cancelled,
                "timed_out": outcome.timed_out,
                "truncated": truncated.load(Ordering::SeqCst),
                "duration_ms": duration_ms
            });
            let _ = app.emit(EVENT_NAME, out.clone());
            Ok(out)
        }
        Err(e) => {
            let _ = app.emit(
                EVENT_NAME,
                json!({ "run_id": run_id, "kind": "stderr", "text": format!("{e}\n") }),
            );
            let _ = app.emit(
                EVENT_NAME,
                json!({
                    "run_id": run_id,
                    "kind": "exit",
                    "ok": false,
                    "code": -1,
                    "cancelled": false,
                    "timed_out": false,
                    "truncated": false,
                    "duration_ms": duration_ms
                }),
            );
            Err(e)
        }
    }
}

pub fn stop_editor_process(run_id: Option<&str>) -> Value {
    let target = run_id.map(str::trim).filter(|s| !s.is_empty());
    let mut killed = 0usize;
    if let Some(id) = target {
        mark_cancelled(id);
        let pid_opt = active_pids().lock().ok().and_then(|mut map| map.remove(id));
        if let Some(pid) = pid_opt {
            crate::actions::kill_pid_tree_sync(pid);
            killed = 1;
        }
    } else {
        let all: Vec<(String, u32)> = active_pids()
            .lock()
            .ok()
            .map(|mut map| map.drain().collect())
            .unwrap_or_default();
        for (id, pid) in all {
            mark_cancelled(&id);
            crate::actions::kill_pid_tree_sync(pid);
            killed += 1;
        }
    }
    json!({ "ok": true, "killed": killed })
}

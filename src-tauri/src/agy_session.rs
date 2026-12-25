// Постоянная прогретая сессия официального Antigravity CLI (`agy`) в режиме NDJSON stream-json.
// Убирает холодный старт процесса между сообщениями, сохраняет conversation_id (KV-cache на стороне Antigravity)
// и отправляет реальные дельты ответа/мыслей в окно через событие `prism-stream`.
use crate::api::{begin_request, clear_cancelled_req, default_clean_work_dir, is_req_cancelled};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::task::JoinHandle;
use tokio::time::{sleep, Duration, Instant};

const MAX_STDERR_BYTES: usize = 16 * 1024;
const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;

pub struct AgyTurnOutput {
    pub text: String,
    pub thought: String,
    pub conversation_id: Option<String>,
    pub streamed: bool,
    pub completion_status: String,
    pub error_detail: Option<String>,
}

pub enum AgyTurnError {
    Cancelled(String),
    Fatal(String),
    Fallback(String),
}

struct ResidentAgy {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Option<String>>,
    stdout_task: JoinHandle<()>,
    stderr_task: JoinHandle<()>,
    stderr_buf: Arc<Mutex<String>>,
    spawned_at: Instant,
    last_act_ms: Arc<AtomicU64>,
    model: String,
    cwd_key: String,
    conv_id: Option<String>,
    used_turns: u32,
}

impl Drop for ResidentAgy {
    fn drop(&mut self) {
        if let Some(pid) = self.child.id() {
            crate::actions::kill_pid_tree_sync(pid);
        }
        self.stdout_task.abort();
        self.stderr_task.abort();
    }
}

static AGY_SLOT: OnceLock<Mutex<Option<ResidentAgy>>> = OnceLock::new();
static AGY_BUSY: AtomicBool = AtomicBool::new(false);
static ACTIVE_AGY_PID: AtomicU32 = AtomicU32::new(0);

struct BusyGuard;
impl Drop for BusyGuard {
    fn drop(&mut self) {
        ACTIVE_AGY_PID.store(0, Ordering::SeqCst);
        AGY_BUSY.store(false, Ordering::SeqCst);
    }
}

/// Синхронно завершает фоновую и активную сессии Antigravity CLI при выходе из приложения.
pub fn kill_session_sync() {
    let active_pid = ACTIVE_AGY_PID.swap(0, Ordering::SeqCst);
    if active_pid > 0 {
        crate::actions::kill_pid_tree_sync(active_pid);
    }
    if let Some(sess) = take_session() {
        drop(sess);
    }
}

fn slot() -> &'static Mutex<Option<ResidentAgy>> {
    AGY_SLOT.get_or_init(|| Mutex::new(None))
}

fn take_session() -> Option<ResidentAgy> {
    slot().lock().ok().and_then(|mut g| g.take())
}

fn put_session(sess: ResidentAgy) {
    if let Ok(mut g) = slot().lock() {
        *g = Some(sess);
    }
}

fn append_stderr(buf: &Arc<Mutex<String>>, chunk: &str) {
    if let Ok(mut g) = buf.lock() {
        g.push_str(chunk);
        if g.len() > MAX_STDERR_BYTES {
            let mut start = g.len() - MAX_STDERR_BYTES;
            while start < g.len() && !g.is_char_boundary(start) {
                start += 1;
            }
            g.drain(..start);
        }
    }
}


fn is_fatal_limit_or_quota_text(s: &str) -> bool {
    let low = s.to_ascii_lowercase();
    low.contains("resource_exhausted")
        || low.contains("model_quota_exhausted")
        || low.contains("account_quota_exhausted")
        || low.contains("quota exceeded")
        || low.contains("quota_exceeded")
        || low.contains("out of quota")
        || low.contains("usage limit")
        || low.contains("limit reached")
        || low.contains("rate_limit_exceeded")
        || low.contains("rate limit exceeded")
        || low.contains("too many requests")
        || low.contains("status 429")
        || low.contains("http 429")
        || low.contains("error 429")
        || low.contains("capacity exhausted")
}

fn read_stderr(buf: &Arc<Mutex<String>>) -> String {
    buf.lock().map(|g| g.trim().to_string()).unwrap_or_default()
}

fn clear_stderr(buf: &Arc<Mutex<String>>) {
    if let Ok(mut g) = buf.lock() {
        g.clear();
    }
}

async fn shutdown_session(mut s: ResidentAgy) {
    ACTIVE_AGY_PID.store(0, Ordering::SeqCst);
    crate::actions::terminate_child_tree(&mut s.child).await;
    s.stdout_task.abort();
    s.stderr_task.abort();
}

fn split_model_effort_suffix(model: &str) -> (&str, Option<&str>) {
    let low = model.to_ascii_lowercase();
    for suf in ["-xhigh", "-medium", "-high", "-low"] {
        if low.ends_with(suf) && model.len() > suf.len() {
            let cut = model.len() - suf.len();
            if model.is_char_boundary(cut) {
                return (&model[..cut], Some(&suf[1..]));
            }
        }
    }
    (model, None)
}

/// Подставляет нужный суффикс `-low/-medium/-high/-xhigh`, если модель его поддерживает.
/// Не придумывает суффиксы для моделей без него (например `luna`, `astra`, `orchestrator`).
pub fn apply_effort_to_agy_model(model: &str, effort: Option<&str>) -> String {
    let trimmed = model.trim();
    if trimmed.is_empty() || trimmed == "agy-default" {
        return String::new();
    }
    let low_all = trimmed.to_ascii_lowercase();
    if low_all.contains("orchestrator") {
        return trimmed.to_string();
    }
    let (base, existing_suf) = split_model_effort_suffix(trimmed);
    match (existing_suf, effort) {
        (Some(_), Some(eff)) => {
            let base_low = base.to_ascii_lowercase();
            let clamped = if eff == "xhigh" && (base_low.contains("claude") || base_low.contains("carbon")) {
                "high"
            } else {
                eff
            };
            format!("{base}-{clamped}")
        }
        _ => trimmed.to_string(),
    }
}

fn is_fast_or_balanced_effort(eff: Option<&str>) -> bool {
    matches!(eff, None | Some("low") | Some("medium"))
}

fn models_compatible_warm(running_model: &str, wanted_model: &str, is_same_conv: bool) -> bool {
    if running_model == wanted_model {
        return true;
    }
    let (rb, re) = split_model_effort_suffix(running_model);
    let (wb, we) = split_model_effort_suffix(wanted_model);
    if !rb.eq_ignore_ascii_case(wb) {
        return false;
    }
    // Внутри уже открытого диалога не тратим 2–4 секунды на перезапуск процесса при мягком колебании low <-> medium.
    is_same_conv && is_fast_or_balanced_effort(re) && matches!(we, Some("low"))
}

fn can_reuse_session(s: &mut ResidentAgy, eff_model: &str, cwd_key: &str, resume_conv_id: Option<&str>) -> bool {
    if !matches!(s.child.try_wait(), Ok(None)) {
        return false;
    }
    if s.cwd_key != cwd_key {
        return false;
    }
    match resume_conv_id.filter(|c| !c.trim().is_empty()) {
        Some(cid) => s.conv_id.as_deref() == Some(cid.trim()) && models_compatible_warm(&s.model, eff_model, true),
        None => s.used_turns == 0 && s.model == eff_model,
    }
}

fn resolve_work_dir(workspace_cwd: Option<&Path>) -> (Option<PathBuf>, String) {
    let wd = workspace_cwd
        .filter(|p| p.is_dir())
        .map(Path::to_path_buf)
        .or_else(default_clean_work_dir);
    let key = wd
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    (wd, key)
}

fn spawn_resident_agy(
    eff_model: &str,
    effort: Option<&str>,
    resume_conv_id: Option<&str>,
    work_dir: Option<&Path>,
    cwd_key: String,
) -> Result<ResidentAgy, AgyTurnError> {
    let Some(bin) = crate::oauth::find_cli_binary("agy") else {
        let install_cmd = if cfg!(target_os = "windows") {
            "irm https://antigravity.google/cli/install.ps1 | iex"
        } else {
            "curl -fsSL https://antigravity.google/cli/install.sh | bash"
        };
        return Err(AgyTurnError::Fatal(format!(
            "Google (Antigravity CLI): официальный CLI не установлен ({install_cmd}). Открой «Аккаунты» для установки и входа."
        )));
    };
    let path_env = crate::oauth::extended_path_env(Some(&bin));
    let mut args: Vec<String> = vec![
        "--input-format".to_string(),
        "stream-json".to_string(),
        "--output-format".to_string(),
        "stream-json".to_string(),
        "--disable-slash-commands".to_string(),
    ];
    if !crate::policy::is_global_read_only() {
        args.push("--dangerously-skip-permissions".to_string());
    }
    if !eff_model.is_empty() {
        args.push("--model".to_string());
        args.push(eff_model.to_string());
    } else if let Some(eff) = effort {
        args.push("--effort".to_string());
        args.push(eff.to_string());
    }
    if let Some(cid) = resume_conv_id.filter(|s| !s.trim().is_empty()) {
        args.push("--conversation".to_string());
        args.push(cid.trim().to_string());
    }

    let (resolved_bin, pre_args) = crate::oauth::resolve_windows_cli_command(&bin);
    let mut cmd = Command::new(&resolved_bin);
    cmd.args(&pre_args)
        .args(&args)
        .env("PATH", &path_env)
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    crate::oauth::strip_provider_api_key_envs(&mut cmd, "gemini");
    crate::oauth::configure_hidden_window(&mut cmd);
    crate::actions::configure_process_group(&mut cmd);
    if let Some(wd) = work_dir {
        cmd.current_dir(crate::oauth::strip_win_verbatim(wd.to_path_buf()));
    }

    let mut child = cmd.spawn().map_err(|e| {
        AgyTurnError::Fallback(format!(
            "spawn stream-json failed: {}",
            crate::oauth::redact_secrets(&e.to_string())
        ))
    })?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| AgyTurnError::Fallback("missing stdin pipe".to_string()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| AgyTurnError::Fallback("missing stdout pipe".to_string()))?;
    let stderr = child.stderr.take();

    let spawned_at = Instant::now();
    let last_act_ms = Arc::new(AtomicU64::new(0));
    let last_act_out = Arc::clone(&last_act_ms);
    let last_act_err = Arc::clone(&last_act_ms);
    let (tx, rx) = mpsc::channel::<Option<String>>();
    let stdout_task = tokio::spawn(async move {
        let mut reader = BufReader::new(stdout);
        let mut raw = Vec::new();
        loop {
            raw.clear();
            match reader.read_until(b'\n', &mut raw).await {
                Ok(0) => {
                    let _ = tx.send(None);
                    break;
                }
                Ok(_) => {
                    last_act_out.store(spawned_at.elapsed().as_millis() as u64, Ordering::Relaxed);
                    if raw.len() > MAX_LINE_BYTES {
                        raw.truncate(MAX_LINE_BYTES);
                    }
                    let line = String::from_utf8_lossy(&raw).trim().to_string();
                    if !line.is_empty() && tx.send(Some(line)).is_err() {
                        break;
                    }
                }
                Err(_) => {
                    let _ = tx.send(None);
                    break;
                }
            }
        }
    });

    let stderr_buf = Arc::new(Mutex::new(String::new()));
    let stderr_clone = Arc::clone(&stderr_buf);
    let stderr_task = tokio::spawn(async move {
        if let Some(mut err_pipe) = stderr {
            let mut chunk = [0u8; 2048];
            loop {
                match err_pipe.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        last_act_err.store(spawned_at.elapsed().as_millis() as u64, Ordering::Relaxed);
                        let s = String::from_utf8_lossy(&chunk[..n]);
                        append_stderr(&stderr_clone, &s);
                    }
                }
            }
        }
    });

    Ok(ResidentAgy {
        child,
        stdin,
        rx,
        stdout_task,
        stderr_task,
        stderr_buf,
        spawned_at,
        last_act_ms,
        model: eff_model.to_string(),
        cwd_key,
        conv_id: resume_conv_id.map(|c| c.trim().to_string()).filter(|c| !c.is_empty()),
        used_turns: 0,
    })
}

fn emit_stream(app: &AppHandle, req_id: &str, kind: &str, text: &str) {
    if req_id.is_empty() || text.is_empty() {
        return;
    }
    let _ = app.emit(
        "prism-stream",
        json!({
            "req_id": req_id,
            "kind": kind,
            "text": text
        }),
    );
}

fn extract_str<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for k in keys {
        if let Some(s) = v.get(*k).and_then(Value::as_str) {
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    None
}

fn format_wire_prompt(system: &str, prompt: &str) -> String {
    let sys = system.trim();
    if sys.is_empty() {
        prompt.to_string()
    } else if prompt.contains("Текущее сообщение пользователя:") {
        format!("{sys}\n\n{prompt}")
    } else {
        format!("{sys}\n\n{prompt}")
    }
}

/// Фоновый предпрогрев процесса `agy`, чтобы даже первое сообщение уходило без задержки запуска.
pub async fn warm_session(model: &str, effort: Option<&str>, workspace_cwd: Option<&Path>) {
    let low_m = model.to_ascii_lowercase();
    if low_m.contains("orchestrator") {
        return;
    }
    if crate::oauth::find_cli_binary("agy").is_none() {
        return;
    }
    if AGY_BUSY
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    let _guard = BusyGuard;

    let eff_model = apply_effort_to_agy_model(model, effort);
    let (work_dir, cwd_key) = resolve_work_dir(workspace_cwd);

    if let Some(mut existing) = take_session() {
        let alive = matches!(existing.child.try_wait(), Ok(None));
        if alive && existing.cwd_key == cwd_key && existing.model == eff_model {
            put_session(existing);
            return;
        }
        // Не трогаем активную использованную сессию текущего чата ради случайного прогрева.
        if alive && existing.used_turns > 0 && existing.cwd_key == cwd_key {
            put_session(existing);
            return;
        }
        shutdown_session(existing).await;
    }

    let Ok(mut sess) = spawn_resident_agy(&eff_model, effort, None, work_dir.as_deref(), cwd_key) else {
        return;
    };

    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        match sess.rx.try_recv() {
            Ok(Some(line)) => {
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    if let Some(cid) = v
                        .get("conversation_id")
                        .or_else(|| v.pointer("/init/conversation_id"))
                        .and_then(Value::as_str)
                    {
                        if !cid.is_empty() {
                            sess.conv_id = Some(cid.to_string());
                        }
                    }
                    if v.get("event").and_then(Value::as_str) == Some("init") {
                        put_session(sess);
                        return;
                    }
                }
            }
            Ok(None) | Err(TryRecvError::Disconnected) => {
                shutdown_session(sess).await;
                return;
            }
            Err(TryRecvError::Empty) => {
                sleep(Duration::from_millis(25)).await;
            }
        }
    }
    // Процесс всё ещё жив — оставляем прогретым, `init` дочитаем на первом ходе.
    if matches!(sess.child.try_wait(), Ok(None)) {
        put_session(sess);
    } else {
        shutdown_session(sess).await;
    }
}

/// Сбрасывает сохранённую фоновую сессию (если она сейчас не занята).
#[allow(dead_code)]
pub async fn reset_idle_session() {
    if let Some(s) = take_session() {
        shutdown_session(s).await;
    }
}

async fn acquire_busy(req_gen: u64, req_id: &str) -> Result<BusyGuard, AgyTurnError> {
    let wait_until = Instant::now() + Duration::from_secs(5);
    loop {
        if is_req_cancelled(req_gen, Some(req_id)) {
            clear_cancelled_req(Some(req_id));
            return Err(AgyTurnError::Cancelled("Запрос отменён пользователем.".to_string()));
        }
        if AGY_BUSY
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            return Ok(BusyGuard);
        }
        if Instant::now() >= wait_until {
            return Err(AgyTurnError::Fallback("resident session busy".to_string()));
        }
        sleep(Duration::from_millis(18)).await;
    }
}

pub async fn send_turn(
    app: &AppHandle,
    req_id: &str,
    model: &str,
    effort: Option<&str>,
    system: &str,
    prompt: &str,
    resume_conv_id: Option<&str>,
    workspace_cwd: Option<&Path>,
    timeout_secs: Option<u64>,
    stall_timeout_secs: Option<u64>,
    reset_first: bool,
) -> Result<AgyTurnOutput, AgyTurnError> {
    crate::api::set_active_stall_timeout_secs(stall_timeout_secs);
    struct AgyCancelGuard<'a>(&'a str);
    impl Drop for AgyCancelGuard<'_> {
        fn drop(&mut self) {
            clear_cancelled_req(Some(self.0));
        }
    }
    let req_gen = begin_request();
    let _cancel_guard = AgyCancelGuard(req_id);
    let _guard = acquire_busy(req_gen, req_id).await?;

    let eff_model = apply_effort_to_agy_model(model, effort);
    let (work_dir, cwd_key) = resolve_work_dir(workspace_cwd);
    let wire_prompt = format_wire_prompt(system, prompt);

    if reset_first {
        if let Some(old) = take_session() {
            shutdown_session(old).await;
        }
    }

    let mut attempt: u8 = 0;
    loop {
        attempt += 1;
        let mut sess = match take_session() {
            Some(mut existing) => {
                if attempt == 1 && can_reuse_session(&mut existing, &eff_model, &cwd_key, resume_conv_id) {
                    clear_stderr(&existing.stderr_buf);
                    existing
                } else {
                    shutdown_session(existing).await;
                    spawn_resident_agy(&eff_model, effort, resume_conv_id, work_dir.as_deref(), cwd_key.clone())?
                }
            }
            None => spawn_resident_agy(&eff_model, effort, resume_conv_id, work_dir.as_deref(), cwd_key.clone())?,
        };

        // Сброс залежалых хвостовых событий между ходами (не трогая init).
        while let Ok(Some(stale)) = sess.rx.try_recv() {
            if let Ok(v) = serde_json::from_str::<Value>(&stale) {
                if let Some(cid) = v
                    .get("conversation_id")
                    .or_else(|| v.pointer("/init/conversation_id"))
                    .and_then(Value::as_str)
                {
                    if !cid.is_empty() {
                        sess.conv_id = Some(cid.to_string());
                    }
                }
            }
        }

        let msg_line = serde_json::to_string(&json!({
            "event": "user",
            "message": { "content": wire_prompt }
        }))
        .map_err(|e| AgyTurnError::Fallback(e.to_string()))?;

        let write_res = async {
            sess.stdin.write_all(msg_line.as_bytes()).await?;
            sess.stdin.write_all(b"\n").await?;
            sess.stdin.flush().await
        }
        .await;
        if let Err(e) = write_res {
            shutdown_session(sess).await;
            if attempt == 1 {
                continue;
            }
            return Err(AgyTurnError::Fallback(format!("stdin write failed: {e}")));
        }

        sess.used_turns = sess.used_turns.saturating_add(1);
        ACTIVE_AGY_PID.store(sess.child.id().unwrap_or(0), Ordering::SeqCst);

        let turn_started = Instant::now();
        let turn_start_ms = turn_started.saturating_duration_since(sess.spawned_at).as_millis() as u64;
        sess.last_act_ms.store(turn_start_ms, Ordering::Relaxed);
        let total_limit_secs = crate::api::effective_total_timeout_secs(timeout_secs);
        let stall_limit_secs = crate::api::effective_stall_timeout_secs(stall_timeout_secs);
        let deadline = total_limit_secs.map(|s| turn_started + Duration::from_secs(s));
        let mut last_hb_ms: u64 = 0;

        let mut streamed_text = String::new();
        let mut streamed_thought = String::new();
        let mut emitted_any = false;
        let mut last_error_text = String::new();
        let mut turn_done = false;
        let mut final_response = String::new();
        let mut denied_note = String::new();

        while !turn_done {
            if is_req_cancelled(req_gen, Some(req_id)) {
                clear_cancelled_req(Some(req_id));
                shutdown_session(sess).await;
                return Err(AgyTurnError::Cancelled("Запрос отменён пользователем.".to_string()));
            }
            let now = Instant::now();
            let elapsed_ms = now.saturating_duration_since(turn_started).as_millis() as u64;
            let now_since_spawn = now.saturating_duration_since(sess.spawned_at).as_millis() as u64;
            let last_ms = sess.last_act_ms.load(Ordering::Relaxed).max(turn_start_ms);
            let idle_secs = now_since_spawn.saturating_sub(last_ms) / 1000;
            let elapsed_secs = elapsed_ms / 1000;

            if let (Some(dl), Some(limit_s)) = (deadline, total_limit_secs) {
                if now >= dl {
                    let model_for_err = sess.model.clone();
                    shutdown_session(sess).await;
                    let se = crate::oauth::StructuredError::timeout(
                        "gemini",
                        Some(&model_for_err),
                        limit_s,
                        "Google (Antigravity CLI)",
                    );
                    return Err(AgyTurnError::Fatal(crate::oauth::format_structured_error(&se)));
                }
            }
            if let Some(stall_s) = stall_limit_secs {
                if idle_secs >= stall_s {
                    let model_for_err = sess.model.clone();
                    shutdown_session(sess).await;
                    let se = crate::oauth::StructuredError::stall_timeout(
                        "gemini",
                        Some(&model_for_err),
                        idle_secs,
                        elapsed_secs,
                        "Google (Antigravity CLI)",
                    );
                    return Err(AgyTurnError::Fatal(crate::oauth::format_structured_error(&se)));
                }
            }
            if elapsed_ms.saturating_sub(last_hb_ms) >= 2000 && !req_id.is_empty() {
                last_hb_ms = elapsed_ms;
                let _ = app.emit(
                    "prism-stream",
                    json!({
                        "req_id": req_id,
                        "kind": "heartbeat",
                        "elapsed_secs": elapsed_secs,
                        "idle_secs": idle_secs,
                        "stall_limit_secs": stall_limit_secs.unwrap_or(0)
                    }),
                );
            }

            match sess.rx.try_recv() {
                Ok(Some(line)) => {
                    let Ok(v) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    if let Some(cid) = v.get("conversation_id").and_then(Value::as_str) {
                        if !cid.is_empty() {
                            sess.conv_id = Some(cid.to_string());
                        }
                    }
                    let ev = v
                        .get("event")
                        .or_else(|| v.get("type"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    match ev {
                        "init" => {
                            if let Some(cid) = v.pointer("/init/conversation_id").and_then(Value::as_str) {
                                if !cid.is_empty() {
                                    sess.conv_id = Some(cid.to_string());
                                }
                            }
                        }
                        "step_update" => {
                            let su = v.get("step_update").unwrap_or(&v);
                            if let Some(cid) = su.get("conversation_id").and_then(Value::as_str) {
                                if !cid.is_empty() {
                                    sess.conv_id = Some(cid.to_string());
                                }
                            }
                            let step_type = su.get("step_type").and_then(Value::as_str).unwrap_or("");
                            let state = su.get("state").and_then(Value::as_str).unwrap_or("");
                            if step_type == "agent_response" {
                                if let Some(td) = extract_str(su, &["thinking_delta", "thought_delta", "reasoning_delta"]) {
                                    streamed_thought.push_str(td);
                                    emit_stream(app, req_id, "thought_delta", td);
                                }
                                if let Some(d) = extract_str(su, &["text_delta", "delta"]) {
                                    streamed_text.push_str(d);
                                    emitted_any = true;
                                    emit_stream(app, req_id, "text_delta", d);
                                } else if state.eq_ignore_ascii_case("DONE") {
                                    if let Some(full_t) = extract_str(su, &["thinking", "thought", "reasoning"]) {
                                        if full_t.len() > streamed_thought.len() {
                                            streamed_thought = full_t.to_string();
                                            emit_stream(app, req_id, "thought_set", &streamed_thought);
                                        }
                                    }
                                    if let Some(full_step) = extract_str(su, &["response", "text", "content"]) {
                                        if full_step.len() > streamed_text.len() {
                                            streamed_text = full_step.to_string();
                                            emitted_any = true;
                                            emit_stream(app, req_id, "text_set", &streamed_text);
                                        }
                                    }
                                }
                            } else if matches!(step_type, "thinking" | "thought" | "reasoning") {
                                if let Some(td) = extract_str(su, &["thinking_delta", "thought_delta", "reasoning_delta", "text_delta", "delta"]) {
                                    streamed_thought.push_str(td);
                                    emit_stream(app, req_id, "thought_delta", td);
                                } else if state.eq_ignore_ascii_case("DONE") {
                                    if let Some(full_t) = extract_str(su, &["thinking", "thought", "reasoning", "text", "content"]) {
                                        if full_t.len() > streamed_thought.len() {
                                            streamed_thought = full_t.to_string();
                                            emit_stream(app, req_id, "thought_set", &streamed_thought);
                                        }
                                    }
                                }
                            } else if state.eq_ignore_ascii_case("ERROR") || step_type.eq_ignore_ascii_case("error") {
                                if let Some(err_s) = extract_str(su, &["error", "message", "reason", "detail"])
                                    .or_else(|| su.pointer("/error/message").and_then(Value::as_str))
                                {
                                    if !err_s.trim().is_empty() {
                                        last_error_text = err_s.trim().to_string();
                                        if !emitted_any {
                                            turn_done = true;
                                        }
                                    }
                                }
                            } else if step_type == "tool" {
                                let tname = su
                                    .get("tool_name")
                                    .and_then(Value::as_str)
                                    .or_else(|| su.pointer("/tool_info/name").and_then(Value::as_str))
                                    .unwrap_or("");
                                if !tname.is_empty() && !state.eq_ignore_ascii_case("DONE") {
                                    emit_stream(app, req_id, "status", tname);
                                }
                            }
                        }
                        "text_delta" => {
                            if let Some(d) = extract_str(&v, &["text", "delta", "text_delta"]) {
                                streamed_text.push_str(d);
                                emitted_any = true;
                                emit_stream(app, req_id, "text_delta", d);
                            }
                        }
                        "thinking_delta" | "thought_delta" | "reasoning_delta" => {
                            if let Some(td) = extract_str(&v, &["thinking", "thought", "reasoning", "text", "delta"]) {
                                streamed_thought.push_str(td);
                                emit_stream(app, req_id, "thought_delta", td);
                            }
                        }
                        "content_block_delta" => {
                            if let Some(td) = v
                                .pointer("/delta/thinking")
                                .or_else(|| v.pointer("/delta/thought"))
                                .and_then(Value::as_str)
                            {
                                if !td.is_empty() {
                                    streamed_thought.push_str(td);
                                    emit_stream(app, req_id, "thought_delta", td);
                                }
                            }
                            if let Some(d) = v.pointer("/delta/text").and_then(Value::as_str) {
                                if !d.is_empty() {
                                    streamed_text.push_str(d);
                                    emitted_any = true;
                                    emit_stream(app, req_id, "text_delta", d);
                                }
                            }
                        }
                        "result" => {
                            let r = v.get("result").unwrap_or(&v);
                            if let Some(cid) = r.get("conversation_id").and_then(Value::as_str) {
                                if !cid.is_empty() {
                                    sess.conv_id = Some(cid.to_string());
                                }
                            }
                            if streamed_thought.trim().is_empty() {
                                if let Some(th) = extract_str(r, &["thinking", "thought", "reasoning"]) {
                                    streamed_thought = th.trim().to_string();
                                }
                            }
                            if let Some(resp) = extract_str(r, &["response", "text"]) {
                                final_response = resp.trim().to_string();
                            }
                            if let Some(err_s) = r.get("error").and_then(|ev| {
                                ev.as_str()
                                    .map(str::to_string)
                                    .or_else(|| ev.get("message").and_then(Value::as_str).map(str::to_string))
                            }) {
                                if !err_s.trim().is_empty() {
                                    last_error_text = err_s.trim().to_string();
                                }
                            }
                            if let Some(arr) = r.get("denied_actions").and_then(Value::as_array) {
                                let names: Vec<&str> = arr
                                    .iter()
                                    .filter_map(|x| {
                                        x.get("display_name")
                                            .or_else(|| x.get("action"))
                                            .and_then(Value::as_str)
                                    })
                                    .collect();
                                if !names.is_empty() {
                                    denied_note = names.join(", ");
                                }
                            }
                            turn_done = true;
                        }
                        "error" => {
                            let err_s = extract_str(&v, &["message", "error"])
                                .or_else(|| v.pointer("/error/message").and_then(Value::as_str))
                                .unwrap_or("")
                                .trim()
                                .to_string();
                            if !err_s.is_empty() {
                                last_error_text = err_s;
                                turn_done = true;
                            }
                        }
                        _ => {}
                    }
                }
                Ok(None) | Err(TryRecvError::Disconnected) => {
                    break;
                }
                Err(TryRecvError::Empty) => {
                    if !emitted_any && elapsed_ms >= 1200 {
                        let se_now = read_stderr(&sess.stderr_buf);
                        if !se_now.is_empty() && is_fatal_limit_or_quota_text(&se_now) && idle_secs >= 2 {
                            if last_error_text.is_empty() {
                                last_error_text = se_now;
                            }
                            break;
                        }
                        if matches!(sess.child.try_wait(), Ok(Some(_))) {
                            break;
                        }
                    }
                    sleep(Duration::from_millis(12)).await;
                }
            }
        }

        let trimmed_stream = streamed_text.trim().to_string();
        let chosen = if !final_response.is_empty() {
            final_response
        } else {
            trimmed_stream
        };

        // Сохраняем частичный текст отдельно от статуса завершения: различаем terminal result, ошибку и неожиданный EOF.
        if !chosen.is_empty() {
            let mut out_text = chosen;
            if !denied_note.is_empty() {
                out_text.push_str(&format!(
                    "\n\n> Заблокировано политикой Antigravity CLI ({denied_note}). Переключись в режим «Работа → Комната» или попроси модель вывести команду в блоке `pc-cmd`, чтобы подтвердить запуск прямо в Prism."
                ));
            }
            let cid = sess.conv_id.clone();
            let (completion_status, error_detail) = if !last_error_text.is_empty() {
                ("partial_error".to_string(), Some(last_error_text.clone()))
            } else if turn_done {
                ("completed".to_string(), None)
            } else {
                ("partial_eof".to_string(), Some("Поток Antigravity CLI завершился неожиданно (EOF).".to_string()))
            };
            if completion_status == "completed" && matches!(sess.child.try_wait(), Ok(None)) {
                put_session(sess);
            } else {
                shutdown_session(sess).await;
            }
            return Ok(AgyTurnOutput {
                text: out_text,
                thought: streamed_thought.trim().to_string(),
                conversation_id: cid,
                streamed: emitted_any,
                completion_status,
                error_detail,
            });
        }

        let exit_code = sess.child.try_wait().ok().flatten().and_then(|st| st.code());
        let stderr_tail = read_stderr(&sess.stderr_buf);
        let err_model = sess.model.clone();
        shutdown_session(sess).await;

        let combined_err = if !last_error_text.is_empty() && !stderr_tail.is_empty() && !stderr_tail.contains(&last_error_text) {
            format!("{last_error_text}\n{stderr_tail}")
        } else if !last_error_text.is_empty() {
            last_error_text
        } else if !stderr_tail.is_empty() {
            stderr_tail
        } else if !denied_note.is_empty() {
            return Err(AgyTurnError::Fatal(format!(
                "Google (Antigravity CLI): действие отклонено политикой CLI ({denied_note})."
            )));
        } else {
            String::new()
        };

        if !combined_err.is_empty() || exit_code == Some(3) {
            let se = crate::oauth::classify_cli_error_structured(
                "gemini",
                exit_code,
                &combined_err,
                "",
                Some(&err_model),
            );
            if se.retryable && attempt == 1 && !emitted_any {
                if matches!(se.code, "PROVIDER_UNAVAILABLE" | "NETWORK_ERROR") {
                    sleep(Duration::from_millis(450)).await;
                    continue;
                }
                if se.code == "RATE_LIMIT" && se.retry_after_secs.unwrap_or(2) <= 10 {
                    let wait_secs = se.retry_after_secs.unwrap_or(2).clamp(1, 10);
                    sleep(Duration::from_secs(wait_secs)).await;
                    continue;
                }
            }
            let wire = crate::oauth::format_structured_error(&se);
            if matches!(
                se.code,
                "RATE_LIMIT"
                    | "MODEL_QUOTA_EXHAUSTED"
                    | "ACCOUNT_QUOTA_EXHAUSTED"
                    | "AUTH_ERROR"
                    | "MODEL_NOT_AVAILABLE"
                    | "INVALID_REQUEST"
                    | "PROVIDER_UNAVAILABLE"
                    | "NETWORK_ERROR"
                    | "TIMEOUT"
            ) || exit_code == Some(3)
                || matches!(se.legacy_kind, "needs_agy" | "needs_cloud_project")
            {
                return Err(AgyTurnError::Fatal(wire));
            }
            return Err(AgyTurnError::Fallback(wire));
        }
        return Err(AgyTurnError::Fallback("empty stream-json turn".to_string()));
    }
}

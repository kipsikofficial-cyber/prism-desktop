// PrismDive / SkyDive v9.2.0 — Zero-Cold-Start Cached Bounds, Pause/Resume, Macro Batching & Real Latency Telemetry.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

static SKYDIVE_RUNNING: AtomicBool = AtomicBool::new(false);
static SKYDIVE_ABORT: AtomicBool = AtomicBool::new(false);
static CURSOR_SEQ: AtomicU32 = AtomicU32::new(1);
static STATE_SEQ: AtomicU32 = AtomicU32::new(1);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkydiveSettings {
    #[serde(default = "default_auto")]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default = "default_lang")]
    pub voice_lang: String,
    #[serde(default = "default_speed")]
    pub cursor_speed: String,
}
fn default_auto() -> String { "auto".to_string() }
fn default_lang() -> String { "ru-RU".to_string() }
fn default_speed() -> String { "fast".to_string() }

impl Default for SkydiveSettings {
    fn default() -> Self {
        Self { provider: default_auto(), model: String::new(), voice_lang: default_lang(), cursor_speed: default_speed() }
    }
}

#[derive(Debug, Clone, Serialize, Default)]
struct SkydiveRuntime {
    running: bool,
    state: String,
    provider: String,
    model: String,
    task: String,
    step: u32,
    last_reason: String,
    submitted_at: f64,
    first_action_ms: Option<u64>,
    total_ms: u64,
    last_capture_ms: u64,
    last_ai_ms: u64,
}

fn runtime_state() -> &'static Mutex<SkydiveRuntime> {
    static STATE: OnceLock<Mutex<SkydiveRuntime>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(SkydiveRuntime { state: "idle".to_string(), ..Default::default() }))
}

fn cached_display_bounds() -> (u64, u64) {
    static BOUNDS: OnceLock<(u64, u64)> = OnceLock::new();
    *BOUNDS.get_or_init(|| {
        #[cfg(target_os = "macos")]
        {
            let dims = std::process::Command::new("osascript")
                .args(["-l", "JavaScript", "-e", "ObjC.import('CoreGraphics'); const b=$.CGDisplayBounds($.CGMainDisplayID()); Math.round(b.size.width)+'x'+Math.round(b.size.height);"])
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .unwrap_or_else(|| "1440x900".to_string());
            dims.trim().split_once('x')
                .and_then(|(a, b)| Some((a.parse::<u64>().ok()?, b.parse::<u64>().ok()?)))
                .unwrap_or((1440, 900))
        }
        #[cfg(not(target_os = "macos"))]
        { (1920, 1080) }
    })
}

fn prism_dir() -> Option<PathBuf> {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    if let Some(d) = DIR.get() { return Some(d.clone()); }
    let d = dirs::home_dir()?.join(".prism-black");
    std::fs::create_dir_all(&d).ok()?;
    Some(DIR.get_or_init(|| d).clone())
}

fn write_json_atomic(name: &str, val: &Value) {
    if let Some(d) = prism_dir() {
        let tmp = d.join(format!("{name}.tmp"));
        let dst = d.join(name);
        if let Ok(s) = serde_json::to_string(val) {
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(&tmp, &dst);
            }
        }
    }
}

fn update_cursor_overlay(visible: bool, x: i32, y: i32, click: bool, hint: &str) {
    let seq = CURSOR_SEQ.fetch_add(1, Ordering::SeqCst);
    write_json_atomic("skydive-cursor.json", &json!({ "visible": visible, "x": x, "y": y, "click": click, "hint": hint, "seq": seq }));
}

fn sync_state_file(state_str: &str) {
    let seq = STATE_SEQ.fetch_add(1, Ordering::SeqCst);
    if let Ok(mut rt) = runtime_state().lock() {
        rt.state = state_str.to_string();
        write_json_atomic("skydive-state.json", &json!({
            "seq": seq,
            "submitted_at": rt.submitted_at,
            "state": rt.state,
            "running": SKYDIVE_RUNNING.load(Ordering::SeqCst),
            "step": rt.step,
            "last_reason": rt.last_reason,
            "first_action_ms": rt.first_action_ms,
            "total_ms": rt.total_ms,
            "last_capture_ms": rt.last_capture_ms,
            "last_ai_ms": rt.last_ai_ms,
        }));
    }
}

pub fn load_settings() -> SkydiveSettings {
    if let Some(p) = prism_dir().map(|d| d.join("skydive-settings.json")) {
        if let Ok(raw) = std::fs::read_to_string(p) {
            if let Ok(cfg) = serde_json::from_str::<SkydiveSettings>(&raw) { return cfg; }
        }
    }
    SkydiveSettings::default()
}

pub fn save_settings(cfg: SkydiveSettings) -> Result<Value, String> {
    let v = serde_json::to_value(&cfg).map_err(|e| e.to_string())?;
    let dir = prism_dir().ok_or("Нет папки настроек")?;
    let tmp = dir.join("skydive-settings.json.tmp");
    std::fs::write(&tmp, v.to_string()).map_err(|e| e.to_string())?;
    std::fs::rename(tmp, dir.join("skydive-settings.json")).map_err(|e| e.to_string())?;
    Ok(json!({ "ok": true, "settings": v }))
}

pub fn launch_standalone_app() -> Result<Value, String> {
    #[cfg(target_os = "macos")]
    {
        let app_path = std::env::current_exe().ok()
            .and_then(|exe| exe.ancestors().nth(4).map(|dir| dir.join("PrismSkyDive.app")))
            .filter(|p| p.is_dir()).unwrap_or_else(|| PathBuf::from("/Applications/PrismSkyDive.app"));
        if !app_path.exists() { return Err("PrismSkyDive.app не установлен.".to_string()); }
        std::process::Command::new("open").arg(app_path).spawn().map_err(|e| e.to_string())?;
        return Ok(json!({ "ok": true, "launched": true }));
    }
    #[cfg(not(target_os = "macos"))]
    { Ok(json!({ "ok": true, "launched": false })) }
}

fn clear_flags() {
    if let Some(d) = prism_dir() {
        let _ = std::fs::remove_file(d.join("skydive.stop"));
        let _ = std::fs::remove_file(d.join("skydive.pause"));
    }
}

fn is_aborted() -> bool {
    if SKYDIVE_ABORT.load(Ordering::SeqCst) { return true; }
    if let Some(p) = prism_dir().map(|d| d.join("skydive.stop")) {
        if p.exists() {
            SKYDIVE_ABORT.store(true, Ordering::SeqCst);
            let _ = std::fs::remove_file(&p);
            return true;
        }
    }
    false
}

fn is_paused() -> bool {
    prism_dir().map(|d| d.join("skydive.pause").exists()).unwrap_or(false)
}

async fn wait_while_paused() {
    if !is_paused() { return; }
    sync_state_file("paused");
    while is_paused() && !is_aborted() {
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    if !is_aborted() { sync_state_file("running"); }
}

#[derive(Debug, Clone, Deserialize)]
pub struct SkydiveStartPayload {
    pub task: String,
    #[serde(default)]
    pub submitted_at: f64,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub max_steps: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct SkydiveAction {
    action: String,
    #[serde(default)]
    x: i32,
    #[serde(default)]
    y: i32,
    #[serde(default)]
    to_x: i32,
    #[serde(default)]
    to_y: i32,
    #[serde(default)]
    dy: i32,
    #[serde(default)]
    ms: u64,
    #[serde(default)]
    text: String,
    #[serde(default)]
    reason: String,
}

#[derive(Debug, Deserialize)]
struct SkydiveBatch {
    #[serde(default)]
    actions: Vec<SkydiveAction>,
    #[serde(default)]
    done: bool,
    #[serde(default)]
    reason: String,
}

fn parse_actions(raw: &str) -> Result<(Vec<SkydiveAction>, bool, String), String> {
    let trimmed = raw.trim();
    let slice = if let (Some(s), Some(e)) = (trimmed.find('{'), trimmed.rfind('}')) {
        if e < s { return Err("Ошибка формата".into()); }
        &trimmed[s..=e]
    } else { return Err("Модель не вернула JSON".to_string()); };
    if let Ok(b) = serde_json::from_str::<SkydiveBatch>(slice) {
        if !b.actions.is_empty() || b.done { return Ok((b.actions, b.done, b.reason)); }
    }
    if let Ok(a) = serde_json::from_str::<SkydiveAction>(slice) {
        let is_done = a.action.eq_ignore_ascii_case("done");
        let reason = a.reason.clone();
        return Ok((vec![a], is_done, reason));
    }
    Err("Ошибка формата ответа".to_string())
}

async fn interruptible_sleep_ms(total_ms: u64) {
    let mut elapsed = 0u64;
    while elapsed < total_ms {
        if is_aborted() { return; }
        let chunk = (total_ms - elapsed).min(50);
        tokio::time::sleep(Duration::from_millis(chunk)).await;
        elapsed += chunk;
    }
}

fn try_instant_local_command(task: &str) -> Option<String> {
    let raw = task.trim();
    let low = raw.to_lowercase();
    #[cfg(target_os = "macos")]
    {
        if low == "выключи звук" || low == "без звука" || low == "mute" {
            if !std::process::Command::new("osascript").args(["-e", "set volume with output muted"]).status().map(|s| s.success()).unwrap_or(false) { return Some(String::new()); }
            return Some("Звук выключен".to_string());
        }
        if low == "включи звук" || low == "unmute" {
            if !std::process::Command::new("osascript").args(["-e", "set volume without output muted"]).status().map(|s| s.success()).unwrap_or(false) { return Some(String::new()); }
            return Some("Звук включён".to_string());
        }
        if low == "громче" || low == "прибавь звук" {
            if !std::process::Command::new("osascript").args(["-e", "set volume output volume ((output volume of (get volume settings)) + 15)"]).status().map(|s| s.success()).unwrap_or(false) { return Some(String::new()); }
            return Some("Громче".to_string());
        }
        if low == "тише" || low == "убавь звук" {
            if !std::process::Command::new("osascript").args(["-e", "set volume output volume ((output volume of (get volume settings)) - 15)"]).status().map(|s| s.success()).unwrap_or(false) { return Some(String::new()); }
            return Some("Тише".to_string());
        }
        if low.starts_with("найди ") || low.starts_with("поищи ") || low.starts_with("гугл ") {
            let q = raw.split_once(' ').map(|(_, r)| r.trim()).unwrap_or("");
            if !q.is_empty() {
                let (base, key) = if low.contains("ютуб") || low.contains("youtube") {
                    ("https://www.youtube.com/results","search_query")
                } else { ("https://www.google.com/search","q") };
                let url = reqwest::Url::parse_with_params(base, &[(key, q)]).ok()?.to_string();
                if !std::process::Command::new("open").arg(&url).status().map(|s| s.success()).unwrap_or(false) { return Some(String::new()); }
                return Some("Открыл поиск".to_string());
            }
        }
        if matches!(low.as_str(), "открой ютуб" | "открой youtube" | "open youtube") {
            if !std::process::Command::new("open").arg("https://www.youtube.com").status().map(|s| s.success()).unwrap_or(false) { return Some(String::new()); }
            return Some("Открыл YouTube".to_string());
        }
        let app_map = [
            ("safari", "Safari"), ("сафари", "Safari"), ("telegram", "Telegram"), ("телеграм", "Telegram"),
            ("chrome", "Google Chrome"), ("хром", "Google Chrome"), ("spotify", "Spotify"), ("спотифай", "Spotify"),
            ("discord", "Discord"), ("дискорд", "Discord"), ("steam", "Steam"), ("стим", "Steam"),
            ("zoom", "zoom.us"), ("зум", "zoom.us"), ("roblox", "Roblox"), ("роблокс", "Roblox"),
            ("finder", "Finder"), ("файндер", "Finder"), ("терминал", "Terminal"), ("terminal", "Terminal"),
            ("настройки", "System Settings"), ("калькулятор", "Calculator"), ("заметки", "Notes"),
        ];
        if (low.starts_with("открой ") || low.starts_with("запусти ") || low.starts_with("open ")) && low.split_whitespace().count() <= 3 {
            for (kw, app_name) in app_map {
                if low.split_once(' ').map(|(_, name)| name.trim()) == Some(kw) {
                    if !std::process::Command::new("open").args(["-a", app_name]).status().map(|s| s.success()).unwrap_or(false) { return Some(String::new()); }
                    return Some(format!("Открыл {app_name}"));
                }
            }
        }
        if low == "сверни окно" || low == "скрой окно" {
            if crate::desktop_control::keyboard_hotkey("cmd+h").is_err() { return Some(String::new()); }
            return Some("Скрыл окно".to_string());
        }
    }
    None
}

fn capture_screen_turbo() -> Result<Value, String> {
    #[cfg(target_os = "macos")]
    {
        let (sw, sh) = cached_display_bounds();
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let raw_p = std::env::temp_dir().join(format!("sd_t_{stamp}.jpg"));
        let out_p = std::env::temp_dir().join(format!("sd_t_{stamp}_s.jpg"));
        let st = std::process::Command::new("screencapture").args(["-x", "-t", "jpg", &raw_p.to_string_lossy()]).status();
        if st.map(|s| s.success()).unwrap_or(false) && raw_p.exists() {
            let _ = std::process::Command::new("sips")
                .args(["--resampleWidth", "1024", "-s", "format", "jpeg", "-s", "formatOptions", "68", &raw_p.to_string_lossy(), "--out", &out_p.to_string_lossy()])
                .output();
            let final_p = &out_p;
            if let Ok(bytes) = std::fs::read(final_p) {
                let img_w = 1024u64;
                let img_h = ((sh as f64) * (1024.0 / (sw.max(1) as f64))).round() as u64;
                const TBL: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
                let mut b64 = String::with_capacity((bytes.len() + 2) / 3 * 4);
                for chunk in bytes.chunks(3) {
                    let b0 = chunk[0] as u32;
                    let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
                    let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
                    let n = (b0 << 16) | (b1 << 8) | b2;
                    b64.push(TBL[((n >> 18) & 63) as usize] as char);
                    b64.push(TBL[((n >> 12) & 63) as usize] as char);
                    b64.push(if chunk.len() > 1 { TBL[((n >> 6) & 63) as usize] as char } else { '=' });
                    b64.push(if chunk.len() > 2 { TBL[(n & 63) as usize] as char } else { '=' });
                }
                let _ = std::fs::remove_file(&raw_p);
                let _ = std::fs::remove_file(&out_p);
                return Ok(json!({ "mime": "image/jpeg", "image_base64": b64, "screen_width": sw, "screen_height": sh, "image_width": img_w, "image_height": img_h }));
            }
        }
        let _ = std::fs::remove_file(&raw_p);
        let _ = std::fs::remove_file(&out_p);
    }
    crate::desktop_control::capture_screen()
}

pub fn stop(app: &AppHandle, reason: &str) -> Value {
    SKYDIVE_ABORT.store(true, Ordering::SeqCst);
    crate::desktop_control::abort_agent();
    clear_flags();
    update_cursor_overlay(false, 0, 0, false, "");
    let was_running = SKYDIVE_RUNNING.load(Ordering::SeqCst);
    let step = if let Ok(mut rt) = runtime_state().lock() {
        rt.running = false;
        rt.last_reason = reason.to_string();
        rt.step
    } else { 0 };
    sync_state_file("idle");
    let _ = app.emit("skydive://stopped", json!({ "reason": reason, "steps": step, "was_running": was_running }));
    json!({ "ok": true, "stopped": true, "was_running": was_running, "reason": reason })
}

pub fn status() -> Value {
    if let Ok(rt) = runtime_state().lock() {
        json!({
            "running": SKYDIVE_RUNNING.load(Ordering::SeqCst),
            "state": rt.state,
            "provider": rt.provider,
            "model": rt.model,
            "task": rt.task,
            "step": rt.step,
            "last_reason": rt.last_reason,
            "first_action_ms": rt.first_action_ms,
            "total_ms": rt.total_ms,
            "last_capture_ms": rt.last_capture_ms,
            "last_ai_ms": rt.last_ai_ms,
            "settings": load_settings(),
        })
    } else {
        json!({ "running": SKYDIVE_RUNNING.load(Ordering::SeqCst) })
    }
}

pub fn start_ipc_watcher(app: AppHandle, client: reqwest::Client) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) { return; }
    // Pre-warm cached display bounds once in background
    std::thread::spawn(|| { let _ = cached_display_bounds(); });
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(20)).await;
            let Some(cmd_p) = prism_dir().map(|d| d.join("skydive-cmd.json")) else { continue; };
            if !cmd_p.exists() { continue; }
            let claimed = cmd_p.with_extension(format!("{}.active", std::process::id()));
            if std::fs::rename(&cmd_p, &claimed).is_err() { continue; }
            let raw = std::fs::read_to_string(&claimed).unwrap_or_default();
            let _ = std::fs::remove_file(&claimed);
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                if v.get("action").and_then(Value::as_str) == Some("start") {
                    let task = v.get("task").and_then(Value::as_str).unwrap_or("").trim().to_string();
                    let Some(ts) = v["ts"].as_f64().filter(|ts| *ts > 0.0) else { continue; };
                    if !task.is_empty() {
                        let cfg = load_settings();
                        let handle = app.clone();
                        let http = client.clone();
                        let accepted = tokio::task::spawn_blocking(move || start(handle, http, SkydiveStartPayload {
                            task,
                            submitted_at: ts,
                            provider: Some(cfg.provider),
                            model: if cfg.model.is_empty() { None } else { Some(cfg.model) },
                            max_steps: None,
                        })).await;
                        match accepted {
                            Ok(Ok(_)) => {}
                            Ok(Err(reason)) => {
                                write_json_atomic("skydive-rejected.json", &json!({"ts": ts, "reason": reason}));
                            }
                            Err(e) => {
                                write_json_atomic("skydive-rejected.json", &json!({"ts": ts, "reason": e.to_string()}));
                            }
                        }
                    }
                }
            }
        }
    });
}

pub fn start(app: AppHandle, client: reqwest::Client, payload: SkydiveStartPayload) -> Result<Value, String> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs_f64();
    let lag = if payload.submitted_at > 0.0 { now - payload.submitted_at } else { 0.0 };
    if !(-2.0..=15.0).contains(&lag) { return Err("Команда устарела".into()); }
    let t_start = Instant::now() - Duration::from_secs_f64(lag.max(0.0));
    let task = payload.task.trim().to_string();
    if task.is_empty() { return Err("Опиши задачу".to_string()); }
    if SKYDIVE_RUNNING.swap(true, Ordering::SeqCst) { return Err("PrismDive уже работает".to_string()); }
    SKYDIVE_ABORT.store(false, Ordering::SeqCst);
    clear_flags();
    if is_aborted() {
        SKYDIVE_RUNNING.store(false, Ordering::SeqCst);
        return Err("Остановлено".into());
    }
    crate::desktop_control::reset_abort();
    if let Ok(mut rt) = runtime_state().lock() {
        *rt = SkydiveRuntime {submitted_at: payload.submitted_at, running:true, task:task.clone(), ..Default::default()};
    }
    sync_state_file("running");
    let local_start = t_start.elapsed().as_millis() as u64;

    if let Some(done_msg) = (!is_paused() && !is_aborted()).then(|| try_instant_local_command(&task)).flatten() {
        let failed = done_msg.is_empty();
        let elapsed = t_start.elapsed().as_millis() as u64;
        SKYDIVE_RUNNING.store(false, Ordering::SeqCst);
        if let Ok(mut rt) = runtime_state().lock() {
            rt.running = false; rt.last_reason = done_msg.clone(); rt.step = 1;
            rt.first_action_ms = Some(local_start); rt.total_ms = elapsed; rt.last_capture_ms = 0; rt.last_ai_ms = 0;
        }
        sync_state_file(if is_aborted() { "idle" } else if failed { "error" } else { "done" });
        if failed { return Err("Не удалось выполнить команду".into()); }
        let _ = app.emit("skydive://stopped", json!({ "reason": done_msg, "steps": 1, "total_ms": elapsed }));
        return Ok(json!({ "ok": true, "instant": true, "total_ms": elapsed }));
    }

    if is_aborted() {
        SKYDIVE_RUNNING.store(false, Ordering::SeqCst);
        sync_state_file("idle");
        return Err("Остановлено".into());
    }
    let cfg = load_settings();
    let task_low = task.to_lowercase();
    let is_continuous = ["шахмат", "chess", "тикток", "tiktok", "листай", "reels", "shorts", "играй", "бесконеч", "капч", "captcha"]
        .iter().any(|k| task_low.contains(k));
    let default_steps = if is_continuous { 150 } else { 40 };
    let max_steps = payload.max_steps.unwrap_or(default_steps).clamp(1, 250);
    let req_prov = payload.provider.as_deref().unwrap_or(&cfg.provider).trim().to_ascii_lowercase();
    let req_model = payload.model.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
        .or_else(|| if cfg.model.is_empty() { None } else { Some(cfg.model.clone()) });

    let (provider, model) = if !req_prov.is_empty() && req_prov != "auto" && req_model.is_some() {
        (req_prov, req_model.unwrap_or_default())
    } else {
        let mut fast_pick: Option<(String, String)> = None;
        if req_prov.is_empty() || req_prov == "auto" {
            for (p, m) in [("gemini", "gemini-2.5-flash"), ("openai", "gpt-4.1-mini"), ("anthropic", "claude-haiku-4-5")] {
                if let Some(auth) = crate::accounts::resolve_account_auth(None, p) {
                    let has_key = auth.api_key.as_deref().map(|k| !k.trim().is_empty()).unwrap_or(false);
                    let custom_ep = auth.base_url.as_deref().map(|u| !u.trim().is_empty()).unwrap_or(false);
                    if has_key && !custom_ep {
                        fast_pick = Some((p.to_string(), m.to_string()));
                        break;
                    }
                }
            }
        }
        if let Some(fp) = fast_pick { fp } else {
            let route_req = crate::router::RouteRequest {
                provider: if req_prov.is_empty() || req_prov == "auto" { "openai".to_string() } else { req_prov.clone() },
                preferred_account_id: None, requested_model: req_model.clone(), mode: "work".to_string(),
                task_id: Some("skydive".to_string()), attempted_account_ids: Vec::new(),
                allow_failover: Some(true), allow_cross_provider: Some(true),
            };
            match crate::router::resolve_route(&route_req) {
                Ok(dec) => (dec.provider, req_model.unwrap_or(dec.selected_model)),
                Err(_) => ("openai".to_string(), req_model.unwrap_or_else(|| "gpt-6.3-astra".to_string())),
            }
        }
    };

    if let Ok(mut rt) = runtime_state().lock() {
        *rt = SkydiveRuntime { submitted_at: payload.submitted_at, running: true, state: "running".to_string(), provider: provider.clone(), model: model.clone(), task: task.clone(), step: 0, last_reason: "Смотрю экран…".to_string(), ..Default::default() };
    }
    sync_state_file("running");

    let app_bg = app.clone();
    let prov_bg = provider.clone();
    let model_bg = model.clone();
    let task_bg = task.clone();

    tauri::async_runtime::spawn(async move {
        let mut history: Vec<String> = Vec::new();
        let mut stop_reason = "Готово".to_string();
        let mut final_state = "done";
        let mut first_action_recorded = false;
        let mut parse_retries: u32 = 0;

        for step in 1..=max_steps {
            wait_while_paused().await;
            if is_aborted() { stop_reason = "Остановлено".to_string(); final_state = "idle"; break; }
            if let Ok(mut rt) = runtime_state().lock() { rt.step = step; }

            let t_cap = Instant::now();
            let cap = match tokio::task::spawn_blocking(capture_screen_turbo).await {
                Ok(Ok(v)) => v,
                Ok(Err(e)) => { stop_reason = e; final_state = "error"; break; }
                Err(e) => { stop_reason = format!("Захват: {e}"); final_state = "error"; break; }
            };
            let cap_ms = t_cap.elapsed().as_millis() as u64;
            if is_aborted() { final_state = "idle"; break; }

            let b64 = cap.get("image_base64").and_then(Value::as_str).unwrap_or("");
            let mime = cap.get("mime").and_then(Value::as_str).unwrap_or("image/jpeg").to_string();
            let screen_w = cap.get("screen_width").and_then(Value::as_u64).unwrap_or(1440).max(1) as f64;
            let screen_h = cap.get("screen_height").and_then(Value::as_u64).unwrap_or(900).max(1) as f64;
            let img_w = cap.get("image_width").and_then(Value::as_u64).unwrap_or(768).max(1) as f64;
            let img_h = cap.get("image_height").and_then(Value::as_u64).unwrap_or(480).max(1) as f64;

            let system_prompt = format!(
                "Ты PrismDive — сверхбыстрый и точный агент управления экраном macOS. Кадр {}x{}.\n\
                Верни СТРОГО JSON с массивом из 1-6 последовательных действий:\n\
                {{\"actions\":[{{\"action\":\"click\"|\"double_click\"|\"right_click\"|\"drag\"|\"hold\"|\"move\"|\"type\"|\"hotkey\"|\"scroll\"|\"wait\",\"x\":0,\"y\":0,\"to_x\":0,\"to_y\":0,\"dy\":0,\"ms\":0,\"text\":\"\"}}],\"done\":false,\"reason\":\"2-4 слова\"}}\n\
                Координаты x,y,to_x,to_y строго в 0..{}, 0..{}.\n\
                - Шахматы: определи свой цвет, найди сильнейший легальный тактический ход (взятия, шахи, развитие, защита фигур без зевков) и сделай его одним быстрым drag (x,y -> to_x,to_y) или двумя click, затем wait (ms:450). Пока партия идёт — done:false.\n\
                - TikTok / Shorts / Reels: если просят листать ленту — делай wait (ms:4500..6500) и перелистывай вниз (hotkey:\"down\" или scroll dy:-8), держи done:false.\n\
                - Головоломки/слайдеры/игры: используй точные click (батчем по сетке), drag (для ползунков/пазлов), hold (ms:1000..3000 для удержания) и type.\n\
                Если цель полностью завершена — actions:[] и done:true.",
                img_w as u32, img_h as u32, img_w as u32, img_h as u32
            );
            let hist = if history.is_empty() { "Нет".to_string() } else { history.iter().rev().take(4).rev().cloned().collect::<Vec<_>>().join(" | ") };
            let user_prompt = format!("Задача: {task_bg}\nШаг: {step}\nИстория: {hist}");

            let t_ai = Instant::now();
            let request = crate::api::call_provider_with_image(
                &client, &prov_bg, &model_bg, &system_prompt, &user_prompt,
                Some(b64), Some(&mime), 240, Some(0.0),
            );
            let reply = tokio::select! {
                value = request => value,
                _ = async { while !is_aborted() { tokio::time::sleep(Duration::from_millis(40)).await; } } => { final_state = "idle"; break; }
            };
            let raw_reply = match reply {
                Ok(t) => t,
                Err(e) => { stop_reason = e; final_state = "error"; break; }
            };
            let ai_ms = t_ai.elapsed().as_millis() as u64;
            if let Ok(mut rt) = runtime_state().lock() { rt.last_capture_ms = cap_ms; rt.last_ai_ms = ai_ms; }
            if is_aborted() { final_state = "idle"; break; }

            let (actions, batch_done, batch_reason) = match parse_actions(&raw_reply) {
                Ok(x) => { parse_retries = 0; x }
                Err(e) => {
                    parse_retries += 1;
                    if parse_retries <= 2 {
                        history.push(format!("{step}: повтор после сбоя JSON"));
                        interruptible_sleep_ms(120).await;
                        continue;
                    }
                    stop_reason = e; final_state = "error"; break;
                }
            };

            if let Ok(mut rt) = runtime_state().lock() { rt.last_reason = batch_reason.clone(); }
            sync_state_file("running");

            let mut failed = false;
            let count = actions.len().min(6);
            for (index, act) in actions.into_iter().take(6).enumerate() {
                wait_while_paused().await;
                if is_aborted() { failed = true; final_state = "idle"; stop_reason = "Остановлено".to_string(); break; }
                let kind = act.action.trim().to_ascii_lowercase();
                if kind == "done" { stop_reason = if !batch_reason.is_empty() { batch_reason.clone() } else { "Готово".to_string() }; failed = true; break; }

                let real_x = ((act.x as f64) * (screen_w / img_w)).round() as i32;
                let real_y = ((act.y as f64) * (screen_h / img_h)).round() as i32;
                let real_tx = ((act.to_x as f64) * (screen_w / img_w)).round() as i32;
                let real_ty = ((act.to_y as f64) * (screen_h / img_h)).round() as i32;

                if matches!(kind.as_str(), "click" | "double_click" | "right_click" | "drag" | "hold" | "move" | "scroll") {
                    update_cursor_overlay(true, real_x, real_y, false, &batch_reason);
                    wait_while_paused().await;
                    if is_aborted() { failed = true; final_state = "idle"; break; }
                    update_cursor_overlay(true, real_x, real_y, !matches!(kind.as_str(), "move"), &batch_reason);
                }

                let act_text = act.text.clone();
                let dy = if act.dy != 0 { act.dy.clamp(-100, 100) } else { -6 };
                let dur_ms = act.ms;
                if !matches!(kind.as_str(), "wait" | "click" | "double_click" | "right_click" | "drag" | "hold" | "move" | "type" | "hotkey" | "scroll") {
                    final_state = "error"; failed = true; stop_reason = "Неизвестное действие".into(); break;
                }
                if kind != "wait" && !first_action_recorded {
                    first_action_recorded = true;
                    if let Ok(mut rt) = runtime_state().lock() { rt.first_action_ms = Some(t_start.elapsed().as_millis() as u64); }
                }
                let res = match kind.as_str() {
                    "click" => tokio::task::spawn_blocking(move || crate::desktop_control::cursor_click(real_x, real_y, "left", 1)).await,
                    "double_click" => tokio::task::spawn_blocking(move || crate::desktop_control::cursor_click(real_x, real_y, "left", 2)).await,
                    "right_click" => tokio::task::spawn_blocking(move || crate::desktop_control::cursor_click(real_x, real_y, "right", 1)).await,
                    "move" => tokio::task::spawn_blocking(move || crate::desktop_control::cursor_move(real_x, real_y, true)).await,
                    "drag" => {
                        let d = if dur_ms > 0 { dur_ms } else { 200 };
                        let r = tokio::task::spawn_blocking(move || crate::desktop_control::cursor_drag(real_x, real_y, real_tx, real_ty, d)).await;
                        update_cursor_overlay(true, real_tx, real_ty, false, &batch_reason);
                        r
                    }
                    "hold" => {
                        let d = if dur_ms > 0 { dur_ms } else { 1000 };
                        tokio::task::spawn_blocking(move || crate::desktop_control::cursor_hold(real_x, real_y, d)).await
                    }
                    "type" => tokio::task::spawn_blocking(move || crate::desktop_control::keyboard_type(&act_text)).await,
                    "hotkey" => tokio::task::spawn_blocking(move || crate::desktop_control::keyboard_hotkey(&act_text)).await,
                    "scroll" => tokio::task::spawn_blocking(move || crate::desktop_control::cursor_scroll(Some(real_x), Some(real_y), dy)).await,
                    "wait" => {
                        let w = if dur_ms > 0 { dur_ms.clamp(100, 15000) } else { 400 };
                        interruptible_sleep_ms(w).await;
                        Ok(Ok(json!({"ok": true})))
                    }
                    _ => Ok(Ok(json!({"ok": true}))),
                };
                if let Err(e) = res.map_err(|e| e.to_string()).and_then(|r| r) {
                    stop_reason = e; final_state = "error"; failed = true; break;
                }
                if index + 1 < count && kind != "wait" { interruptible_sleep_ms(30).await; }
            }

            history.push(format!("{step}: {batch_reason}"));
            let _ = app_bg.emit("skydive://step", json!({ "step": step, "reason": batch_reason, "capture_ms": cap_ms, "ai_ms": ai_ms }));

            if batch_done || failed {
                if batch_done && !batch_reason.is_empty() { stop_reason = batch_reason; }
                break;
            }
            if step == max_steps { final_state = "done"; stop_reason = "Лимит шагов завершён".into(); break; }
            interruptible_sleep_ms(40).await;
        }

        update_cursor_overlay(false, 0, 0, false, "");
        if is_aborted() { final_state = "idle"; }
        clear_flags();
        let total = t_start.elapsed().as_millis() as u64;
        let steps_done = if let Ok(mut rt) = runtime_state().lock() {
            rt.running = false; rt.last_reason = stop_reason.clone(); rt.total_ms = total; rt.step
        } else { 0 };
        SKYDIVE_RUNNING.store(false, Ordering::SeqCst);
        sync_state_file(final_state);
        let _ = app_bg.emit("skydive://stopped", json!({ "state": final_state, "reason": stop_reason, "steps": steps_done, "total_ms": total }));
    });

    Ok(json!({ "ok": true, "running": true, "provider": provider, "model": model }))
}

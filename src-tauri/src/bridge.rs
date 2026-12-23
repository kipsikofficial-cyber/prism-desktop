// Lightweight local HTTP/JSON bridge server for connecting Prism Black Android
// to this desktop's Docker/Podman/local sandbox over LAN or tunnel.
// Zero extra Cargo dependencies — uses std::net + serde_json + getrandom.

use crate::sandbox;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const DEFAULT_PORT: u16 = 17890;
const MAX_HTTP_BODY: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug)]
struct BridgeConfig {
    port: u16,
    token: String,
    host_ip: String,
}

struct BridgeRuntime {
    running: Arc<AtomicBool>,
    requests: Arc<AtomicU64>,
    config: BridgeConfig,
    shutdown: tokio::sync::oneshot::Sender<()>,
    worker: thread::JoinHandle<()>,
    bonjour: Option<std::process::Child>,
}

static BRIDGE_STATE: Mutex<Option<BridgeRuntime>> = Mutex::new(None);

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
struct BridgeSyncStore {
    #[serde(default)]
    version: u64,
    #[serde(default)]
    updated_at: u64,
    #[serde(default)]
    profile: Value,
    #[serde(default)]
    deleted_ids: Vec<String>,
    #[serde(default)]
    chats: Vec<Value>,
}

static BRIDGE_SYNC_STATE: Mutex<Option<BridgeSyncStore>> = Mutex::new(None);

fn bridge_sync_path() -> Option<std::path::PathBuf> {
    crate::config::prism_data_dir().ok().map(|d| d.join("bridge_sync_state.json"))
}

fn load_bridge_sync_locked(guard: &mut Option<BridgeSyncStore>) -> &mut BridgeSyncStore {
    if guard.is_none() {
        let loaded = bridge_sync_path()
            .and_then(|p| crate::config::read_json_file::<BridgeSyncStore>(&p))
            .unwrap_or_default();
        *guard = Some(loaded);
    }
    guard.as_mut().unwrap()
}

fn save_bridge_sync_store(store: &BridgeSyncStore) {
    if let Some(p) = bridge_sync_path() {
        let _ = crate::config::write_secure_json(&p, store);
    }
}

fn now_millis_u64() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn normalize_sync_chat(raw: &Value) -> Option<Value> {
    let obj = raw.as_object()?;
    if obj.get("localOnly").and_then(Value::as_bool).unwrap_or(false)
        || obj.get("syncExcluded").and_then(Value::as_bool).unwrap_or(false)
    {
        return None;
    }
    let id = obj.get("id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())?.to_string();
    let title_raw = obj.get("title").and_then(Value::as_str).unwrap_or("Диалог");
    let title = crate::oauth::redact_secrets(title_raw).chars().take(120).collect::<String>();
    let space = if obj.get("space").and_then(Value::as_str) == Some("work") { "work" } else { "personal" };
    let pinned = obj.get("pinned").and_then(Value::as_bool).unwrap_or(false);
    let revision = obj.get("revision").and_then(Value::as_u64).unwrap_or(1).max(1);
    let updated_ms = obj
        .get("updatedMs")
        .or_else(|| obj.get("updatedAt"))
        .and_then(Value::as_u64)
        .unwrap_or_else(now_millis_u64);
    let created_ms = obj
        .get("createdMs")
        .or_else(|| obj.get("createdAt"))
        .and_then(Value::as_u64)
        .unwrap_or(updated_ms);
    let deleted_msg_ids: Vec<String> = obj
        .get("deletedMsgIds")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let del_msg_set: std::collections::HashSet<&str> = deleted_msg_ids.iter().map(String::as_str).collect();
    let mut msgs_out: Vec<Value> = Vec::new();
    if let Some(arr) = obj.get("msgs").and_then(Value::as_array) {
        for (idx, m) in arr.iter().enumerate() {
            let Some(mo) = m.as_object() else { continue; };
            if mo.get("localOnly").and_then(Value::as_bool).unwrap_or(false)
                || mo.get("deletedAt").is_some()
            {
                continue;
            }
            let raw_text = mo.get("text").and_then(Value::as_str).unwrap_or("");
            if raw_text.trim().is_empty() { continue; }
            let role = if mo.get("role").and_then(Value::as_str) == Some("user") { "user" } else { "assistant" };
            let m_id = mo
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("{id}:m:{idx}:{role}"));
            if del_msg_set.contains(m_id.as_str()) { continue; }
            let text = crate::oauth::redact_secrets(raw_text);
            let m_rev = mo.get("revision").and_then(Value::as_u64).unwrap_or(1).max(1);
            let m_upd = mo
                .get("updatedMs")
                .or_else(|| mo.get("updatedAt"))
                .and_then(Value::as_u64)
                .unwrap_or(updated_ms);
            let time_s = mo.get("time").and_then(Value::as_str).unwrap_or("");
            let model_name = mo
                .get("modelName")
                .or_else(|| mo.get("modelId"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let parent_turn = mo.get("parentTurnId").and_then(Value::as_str);
            msgs_out.push(json!({
                "id": m_id,
                "parentTurnId": parent_turn,
                "role": role,
                "text": text,
                "time": time_s,
                "modelName": model_name,
                "modelId": model_name,
                "revision": m_rev,
                "updatedMs": m_upd
            }));
        }
    }
    if msgs_out.is_empty() {
        return None;
    }
    Some(json!({
        "id": id,
        "title": title,
        "space": space,
        "pinned": pinned,
        "revision": revision,
        "createdMs": created_ms,
        "updatedMs": updated_ms,
        "updatedAt": updated_ms,
        "deletedMsgIds": deleted_msg_ids,
        "msgs": msgs_out
    }))
}

fn merge_two_chats(base: &Value, incoming: &Value) -> Value {
    let mut del_msgs: std::collections::HashSet<String> = std::collections::HashSet::new();
    for src in [base, incoming] {
        if let Some(arr) = src.get("deletedMsgIds").and_then(Value::as_array) {
            for v in arr {
                if let Some(s) = v.as_str() { del_msgs.insert(s.to_string()); }
            }
        }
    }
    let mut msg_map: std::collections::HashMap<String, Value> = std::collections::HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for src in [base, incoming] {
        if let Some(arr) = src.get("msgs").and_then(Value::as_array) {
            for m in arr {
                let Some(id) = m.get("id").and_then(Value::as_str) else { continue; };
                if del_msgs.contains(id) { continue; }
                let key = id.to_string();
                if let Some(prev) = msg_map.get(&key) {
                    let p_role = prev.get("role").and_then(Value::as_str).unwrap_or("");
                    let n_role = m.get("role").and_then(Value::as_str).unwrap_or("");
                    if p_role != n_role {
                        let branch_id = format!("{key}:branch:{n_role}");
                        if !msg_map.contains_key(&branch_id) {
                            let mut cloned = m.clone();
                            if let Some(o) = cloned.as_object_mut() {
                                o.insert("id".to_string(), json!(branch_id));
                            }
                            msg_map.insert(branch_id.clone(), cloned);
                            order.push(branch_id);
                        }
                        continue;
                    }
                    let p_rev = prev.get("revision").and_then(Value::as_u64).unwrap_or(1);
                    let n_rev = m.get("revision").and_then(Value::as_u64).unwrap_or(1);
                    let p_ts = prev.get("updatedMs").and_then(Value::as_u64).unwrap_or(0);
                    let n_ts = m.get("updatedMs").and_then(Value::as_u64).unwrap_or(0);
                    if n_rev > p_rev || (n_rev == p_rev && n_ts > p_ts) {
                        msg_map.insert(key, m.clone());
                    }
                } else {
                    msg_map.insert(key.clone(), m.clone());
                    order.push(key);
                }
            }
        }
    }
    let merged_msgs: Vec<Value> = order
        .into_iter()
        .filter(|k| !del_msgs.contains(k))
        .filter_map(|k| msg_map.remove(&k))
        .collect();

    let b_rev = base.get("revision").and_then(Value::as_u64).unwrap_or(1);
    let i_rev = incoming.get("revision").and_then(Value::as_u64).unwrap_or(1);
    let b_ts = base.get("updatedMs").and_then(Value::as_u64).unwrap_or(0);
    let i_ts = incoming.get("updatedMs").and_then(Value::as_u64).unwrap_or(0);
    let newer = if i_rev > b_rev || (i_rev == b_rev && i_ts >= b_ts) { incoming } else { base };
    let created = base
        .get("createdMs")
        .and_then(Value::as_u64)
        .unwrap_or(b_ts)
        .min(incoming.get("createdMs").and_then(Value::as_u64).unwrap_or(i_ts));
    let updated = b_ts.max(i_ts);
    let mut del_vec: Vec<String> = del_msgs.into_iter().collect();
    del_vec.sort();
    json!({
        "id": newer.get("id").cloned().unwrap_or_else(|| base.get("id").cloned().unwrap_or(json!(""))),
        "title": newer.get("title").cloned().unwrap_or_else(|| json!("Диалог")),
        "space": newer.get("space").cloned().unwrap_or_else(|| json!("personal")),
        "pinned": newer.get("pinned").and_then(Value::as_bool).unwrap_or(false),
        "revision": b_rev.max(i_rev),
        "createdMs": created,
        "updatedMs": updated,
        "updatedAt": updated,
        "deletedMsgIds": del_vec,
        "msgs": merged_msgs
    })
}

fn merge_bridge_sync_payload(
    incoming_chats: Option<&[Value]>,
    incoming_deleted: Option<&[Value]>,
    incoming_profile: Option<&Value>,
) -> BridgeSyncStore {
    let mut guard = BRIDGE_SYNC_STATE.lock().unwrap_or_else(|e| e.into_inner());
    let store = load_bridge_sync_locked(&mut guard);

    let mut del_set: std::collections::HashSet<String> = store.deleted_ids.iter().cloned().collect();
    if let Some(dels) = incoming_deleted {
        for v in dels {
            if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                del_set.insert(s.to_string());
            }
        }
    }

    let mut chat_map: std::collections::HashMap<String, Value> = std::collections::HashMap::new();
    for existing in &store.chats {
        if let Some(norm) = normalize_sync_chat(existing) {
            if let Some(id) = norm.get("id").and_then(Value::as_str).map(str::to_string) {
                if !del_set.contains(&id) {
                    chat_map.insert(id, norm);
                }
            }
        }
    }
    if let Some(inc) = incoming_chats {
        for raw in inc {
            if let Some(norm) = normalize_sync_chat(raw) {
                if let Some(id) = norm.get("id").and_then(Value::as_str).map(str::to_string) {
                    if del_set.contains(&id) { continue; }
                    let merged = if let Some(prev) = chat_map.get(&id) {
                        merge_two_chats(prev, &norm)
                    } else {
                        norm
                    };
                    chat_map.insert(id, merged);
                }
            }
        }
    }

    let mut merged_chats: Vec<Value> = chat_map.into_values().collect();
    merged_chats.sort_by(|a, b| {
        let ta = a.get("updatedMs").and_then(Value::as_u64).unwrap_or(0);
        let tb = b.get("updatedMs").and_then(Value::as_u64).unwrap_or(0);
        tb.cmp(&ta)
    });

    if let Some(prof) = incoming_profile.and_then(Value::as_object) {
        let cur_ts = store.profile.get("updatedAt").and_then(Value::as_u64).unwrap_or(0);
        let inc_ts = prof.get("updatedAt").and_then(Value::as_u64).unwrap_or(0);
        if inc_ts >= cur_ts || store.profile.is_null() {
            let mut next_p = store.profile.as_object().cloned().unwrap_or_default();
            for k in ["name", "userName", "avatar", "bio", "memory", "updatedAt"] {
                if let Some(v) = prof.get(k) {
                    if let Some(s) = v.as_str() {
                        if !s.trim().is_empty() {
                            next_p.insert(k.to_string(), json!(crate::oauth::redact_secrets(s)));
                        }
                    } else if v.is_number() {
                        next_p.insert(k.to_string(), v.clone());
                    }
                }
            }
            store.profile = Value::Object(next_p);
        }
    }

    let mut del_vec: Vec<String> = del_set.into_iter().collect();
    del_vec.sort();
    if del_vec.len() > 2000 {
        del_vec.drain(..del_vec.len() - 2000);
    }

    let prev_chats_len = store.chats.len();
    let prev_del_len = store.deleted_ids.len();
    let changed = prev_chats_len != merged_chats.len()
        || prev_del_len != del_vec.len()
        || incoming_chats.is_some_and(|c| !c.is_empty())
        || incoming_deleted.is_some_and(|d| !d.is_empty());

    store.chats = merged_chats;
    store.deleted_ids = del_vec;
    if changed {
        store.version = store.version.saturating_add(1);
        store.updated_at = now_millis_u64();
        save_bridge_sync_store(store);
    }
    store.clone()
}

pub fn bridge_sync_desktop_chats(payload: Value) -> Value {
    let inc_chats = payload
        .get("convs")
        .or_else(|| payload.get("chats"))
        .and_then(Value::as_array)
        .map(Vec::as_slice);
    let inc_deleted = payload.get("deletedIds").and_then(Value::as_array).map(Vec::as_slice);
    let inc_profile = payload.get("profile");
    let snap = merge_bridge_sync_payload(inc_chats, inc_deleted, inc_profile);
    let total_msgs: usize = snap
        .chats
        .iter()
        .filter_map(|c| c.get("msgs").and_then(Value::as_array).map(Vec::len))
        .sum();
    json!({
        "ok": true,
        "syncVersion": snap.version,
        "updatedAt": snap.updated_at,
        "chatsCount": snap.chats.len(),
        "messagesCount": total_msgs,
        "profile": snap.profile,
        "deletedIds": snap.deleted_ids,
        "chats": snap.chats
    })
}

static SAVED_TOKEN: Mutex<Option<String>> = Mutex::new(None);

fn generate_token() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut buf = [0u8; 8];
    let _ = getrandom::getrandom(&mut buf);
    let mut chars = String::with_capacity(8);
    for b in buf {
        chars.push(ALPHABET[(b as usize) % ALPHABET.len()] as char);
    }
    format!("PRISM-{}-{}", &chars[0..4], &chars[4..8])
}

fn get_or_create_token() -> String {
    if let Ok(mut guard) = SAVED_TOKEN.lock() {
        if let Some(ref t) = *guard {
            return t.clone();
        }
        let t = generate_token();
        *guard = Some(t.clone());
        return t;
    }
    generate_token()
}

fn detect_lan_ip() -> String {
    // Non-routing UDP connect reveals the primary LAN interface IP (works even without external internet).
    for probe in ["8.8.8.8:80", "1.1.1.1:80", "192.168.1.1:80", "192.168.0.1:80", "10.0.0.1:80"] {
        if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
            if sock.connect(probe).is_ok() {
                if let Ok(addr) = sock.local_addr() {
                    let ip = addr.ip().to_string();
                    if !ip.is_empty() && ip != "0.0.0.0" && ip != "127.0.0.1" {
                        return ip;
                    }
                }
            }
        }
    }
    "127.0.0.1".to_string()
}


/// Resolves Russian/English colloquial app names ("зум", "zoom", "телега", "тг", "хром", "роблокс"...)
/// into real macOS application bundle names and process names.
fn expand_bridge_app_aliases(raw: &str) -> (String, Vec<String>, Vec<String>) {
    let cleaned = raw
        .trim()
        .trim_matches(|c: char| matches!(c, '.' | '!' | '?' | '"' | '\'' | '«' | '»'))
        .to_string();
    let low = cleaned.to_lowercase();
    // (keywords, pretty_label, macOS app names for `open -a` / `tell application`, process patterns for `pgrep`/`pkill`)
    let table: &[(&[&str], &str, &[&str], &[&str])] = &[
        (&["зум", "zoom", "zoom.us", "зумчик"], "Zoom", &["zoom.us", "Zoom"], &["zoom.us", "Zoom", "CptHost"]),
        (&["телеграм", "телега", "телегу", "тг", "telegram", "tg"], "Telegram", &["Telegram", "Telegram Lite"], &["Telegram"]),
        (&["хром", "гугл хром", "chrome", "google chrome"], "Google Chrome", &["Google Chrome", "Chrome"], &["Google Chrome"]),
        (&["сафари", "safari"], "Safari", &["Safari"], &["Safari"]),
        (&["дискорд", "дс", "discord"], "Discord", &["Discord"], &["Discord"]),
        (&["роблокс", "roblox"], "Roblox", &["Roblox", "RobloxStudio"], &["RobloxPlayer", "RobloxStudio", "Roblox"]),
        (&["майнкрафт", "майн", "minecraft", "призм лаунчер", "prismlauncher"], "Minecraft", &["PrismLauncher", "Minecraft", "Minecraft Launcher"], &["PrismLauncher", "minecraft", "TLauncher"]),
        (&["стим", "steam"], "Steam", &["Steam"], &["steam_osx", "Steam"]),
        (&["спотифай", "спотик", "spotify"], "Spotify", &["Spotify"], &["Spotify"]),
        (&["вскод", "vscode", "vs code", "визуал студио код", "код"], "Visual Studio Code", &["Visual Studio Code"], &["Code Helper", "Electron", "Visual Studio Code"]),
        (&["терминал", "terminal"], "Terminal", &["Terminal"], &["Terminal"]),
        (&["музыка", "music", "эпл музыка"], "Music", &["Music"], &["Music"]),
        (&["заметки", "notes"], "Notes", &["Notes"], &["Notes"]),
        (&["блендер", "blender"], "Blender", &["Blender"], &["Blender"]),
        (&["андроид студио", "android studio"], "Android Studio", &["Android Studio"], &["studio"]),
        (&["ватсап", "вотсап", "whatsapp"], "WhatsApp", &["WhatsApp"], &["WhatsApp"]),
        (&["яндекс браузер", "яндекс", "yandex"], "Yandex", &["Yandex"], &["Yandex"]),
        (&["опера", "opera"], "Opera", &["Opera", "Opera GX"], &["Opera"]),
        (&["файрфокс", "лиса", "firefox"], "Firefox", &["Firefox"], &["firefox"]),
        (&["обс", "obs"], "OBS", &["OBS"], &["OBS"]),
        (&["фигма", "figma"], "Figma", &["Figma"], &["Figma"]),
        (&["ноушн", "notion"], "Notion", &["Notion"], &["Notion"]),
        (&["слак", "slack"], "Slack", &["Slack"], &["Slack"]),
        (&["кс", "кс2", "cs2", "csgo", "counter-strike"], "Counter-Strike 2", &["Counter-Strike 2"], &["cs2"]),
        (&["файндер", "finder"], "Finder", &["Finder"], &["Finder"]),
    ];
    for (keys, pretty, apps, procs) in table {
        if keys.iter().any(|k| low == *k || low.contains(*k)) {
            return (
                (*pretty).to_string(),
                apps.iter().map(|s| (*s).to_string()).collect(),
                procs.iter().map(|s| (*s).to_string()).collect(),
            );
        }
    }
    let fallback = if cleaned.is_empty() { raw.trim().to_string() } else { cleaned };
    (fallback.clone(), vec![fallback.clone()], vec![fallback])
}

fn is_proc_running(pattern: &str) -> bool {
    let safe = pattern.trim();
    if safe.is_empty() { return false; }
    std::process::Command::new("pgrep")
        .args(["-if", safe])
        .output()
        .map(|o| o.status.success() && !String::from_utf8_lossy(&o.stdout).trim().is_empty())
        .unwrap_or(false)
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..ab.len() {
        diff |= ab[i] ^ bb[i];
    }
    diff == 0
}

fn status_json(running: bool, port: u16, host_ip: &str, token: &str, requests: u64) -> Value {
    let url = format!("http://{host_ip}:{port}");
    let pair_uri = format!("prism-bridge://{host_ip}:{port}?token={token}");
    json!({
        "ok": true,
        "running": running,
        "port": port,
        "host_ip": host_ip,
        "url": url,
        "token": token,
        "pair_uri": pair_uri,
        "requests_count": requests,
        "os": std::env::consts::OS,
        "version": env!("CARGO_PKG_VERSION")
    })
}

pub fn bridge_status() -> Value {
    if let Ok(guard) = BRIDGE_STATE.lock() {
        if let Some(ref rt) = *guard {
            if rt.running.load(Ordering::SeqCst) {
                return status_json(
                    true,
                    rt.config.port,
                    &rt.config.host_ip,
                    &rt.config.token,
                    rt.requests.load(Ordering::Relaxed),
                );
            }
        }
    }
    let token = get_or_create_token();
    let ip = detect_lan_ip();
    status_json(false, DEFAULT_PORT, &ip, &token, 0)
}

pub fn bridge_regenerate_token() -> Value {
    let new_token = generate_token();
    if let Ok(mut g) = SAVED_TOKEN.lock() {
        *g = Some(new_token.clone());
    }
    if let Ok(mut guard) = BRIDGE_STATE.lock() {
        if let Some(ref mut rt) = *guard {
            rt.config.token = new_token;
        }
    }
    bridge_status()
}

fn stop_locked(state: &mut Option<BridgeRuntime>) {
    if let Some(mut rt) = state.take() {
        rt.running.store(false, Ordering::SeqCst);
        if let Some(mut child) = rt.bonjour.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = rt.shutdown.send(());
        // Only the accept loop is joined. It never takes BRIDGE_STATE.
        let _ = rt.worker.join();
    }
}

pub fn bridge_stop() -> Value {
    if let Ok(mut guard) = BRIDGE_STATE.lock() {
        stop_locked(&mut guard);
    }
    bridge_status()
}

pub fn bridge_start(port: Option<u16>, workspace: Option<String>) -> Result<Value, String> {
    let mut guard = BRIDGE_STATE.lock().map_err(|_| "Мост недоступен")?;
    stop_locked(&mut guard);
    let bind_port = port.unwrap_or(DEFAULT_PORT).clamp(1024, 65535);
    let token = get_or_create_token();
    let host_ip = detect_lan_ip();

    let listener = TcpListener::bind(("0.0.0.0", bind_port))
        .map_err(|e| format!("Не удалось открыть порт {bind_port} для моста: {e}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("Ошибка настройки сокета моста: {e}"))?;

    let running = Arc::new(AtomicBool::new(true));
    let requests = Arc::new(AtomicU64::new(0));
    let cfg = BridgeConfig {
        port: bind_port,
        token: token.clone(),
        host_ip: host_ip.clone(),
    };

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all().build().map_err(|e| e.to_string())?;
    let listener = {
        let _entered = runtime.enter();
        tokio::net::TcpListener::from_std(listener).map_err(|e| e.to_string())?
    };
    let (shutdown, mut stop) = tokio::sync::oneshot::channel();
    let active = running.clone();
    let counter = requests.clone();
    let slots = Arc::new(tokio::sync::Semaphore::new(16));
    let worker = thread::Builder::new().name("prism-bridge".into()).spawn(move || {
        runtime.block_on(async move {
            loop {
                let incoming = tokio::select! {
                    biased;
                    _ = &mut stop => break,
                    result = listener.accept() => result,
                };
                let Ok((socket, _)) = incoming else {
                    tokio::select! {
                        _ = &mut stop => break,
                        _ = tokio::time::sleep(Duration::from_millis(120)) => continue,
                    }
                };
                let Ok(permit) = slots.clone().try_acquire_owned() else { continue };
                let Ok(stream) = socket.into_std() else { continue };
                if stream.set_nonblocking(false).is_err() { continue; }
                let count = counter.clone();
                let ws = workspace.clone();
                let generation = active.clone();
                let _ = thread::Builder::new().spawn(move || {
                    let _permit = permit;
                    handle_client(stream, count, ws, generation);
                });
            }
        });
    }).map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    let bonjour = std::process::Command::new("dns-sd")
        .args(["-R", "Prism Bridge", "_prismbridge._tcp", "local", &bind_port.to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok();
    #[cfg(not(target_os = "macos"))]
    let bonjour: Option<std::process::Child> = None;

    *guard = Some(BridgeRuntime { running, requests, config: cfg, shutdown, worker, bonjour });

    Ok(status_json(true, bind_port, &host_ip, &token, 0))
}

fn current_token() -> String {
    if let Ok(guard) = BRIDGE_STATE.lock() {
        if let Some(ref rt) = *guard {
            return rt.config.token.clone();
        }
    }
    get_or_create_token()
}

fn write_http_response(stream: &mut TcpStream, status: &str, body: &Value) {
    let payload = serde_json::to_string(body).unwrap_or_else(|_| "{}".to_string());
    let resp = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: application/json; charset=utf-8\r\n\
         Access-Control-Allow-Origin: *\r\n\
         Access-Control-Allow-Headers: Content-Type, Authorization, X-Prism-Key\r\n\
         Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n\
         {}",
        payload.len(),
        payload
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn handle_client(mut stream: TcpStream, requests: Arc<AtomicU64>, default_ws: Option<String>, generation: Arc<AtomicBool>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(20)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(185)));

    let mut raw = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let mut header_end: Option<usize> = None;
    let mut content_length: usize = 0;

    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&chunk[..n]);
                if header_end.is_none() {
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = Some(pos + 4);
                        let hdr_str = String::from_utf8_lossy(&raw[..pos]);
                        for line in hdr_str.lines() {
                            if let Some((k, v)) = line.split_once(':') {
                                if k.trim().eq_ignore_ascii_case("content-length") {
                                    let Ok(size) = v.trim().parse::<usize>() else {
                                        write_http_response(&mut stream, "400 Bad Request", &json!({"ok":false,"error":"Invalid Content-Length"}));
                                        return;
                                    };
                                    if size > MAX_HTTP_BODY {
                                        write_http_response(&mut stream, "413 Payload Too Large", &json!({"ok":false,"error":"Payload too large"}));
                                        return;
                                    }
                                    content_length = size;
                                }
                            }
                        }
                    }
                }
                if let Some(end) = header_end {
                    if raw.len() >= end + content_length {
                        break;
                    }
                }
                if raw.len() > MAX_HTTP_BODY + 16_384 {
                    write_http_response(&mut stream, "413 Payload Too Large", &json!({ "ok": false, "error": "Payload too large" }));
                    return;
                }
            }
            Err(_) => break,
        }
    }

    let Some(hdr_end) = header_end else {
        return;
    };
    let hdr_text = String::from_utf8_lossy(&raw[..hdr_end - 4]);
    let mut lines = hdr_text.lines();
    let Some(req_line) = lines.next() else {
        return;
    };
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path_full = parts.next().unwrap_or("/");
    let path = path_full.split('?').next().unwrap_or("/");

    if method.eq_ignore_ascii_case("OPTIONS") {
        let resp = "HTTP/1.1 204 No Content\r\n\
                    Access-Control-Allow-Origin: *\r\n\
                    Access-Control-Allow-Headers: Content-Type, Authorization, X-Prism-Key\r\n\
                    Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n\
                    Content-Length: 0\r\n\
                    Connection: close\r\n\r\n";
        let _ = stream.write_all(resp.as_bytes());
        return;
    }

    let mut auth_token = String::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("authorization") {
                let val = v.trim();
                if let Some(rest) = val.strip_prefix("Bearer ").or_else(|| val.strip_prefix("bearer ")) {
                    auth_token = rest.trim().to_string();
                }
            } else if k.trim().eq_ignore_ascii_case("x-prism-key") && auth_token.is_empty() {
                auth_token = v.trim().to_string();
            }
        }
    }

    let expected = current_token();
    if !generation.load(Ordering::SeqCst) { return; }
    if method == "GET" && path == "/health" {
        write_http_response(
            &mut stream,
            "200 OK",
            &json!({
                "ok": true,
                "role": "mobile",
                "pcOnline": true,
                "name": "Prism Desktop",
                "version": env!("CARGO_PKG_VERSION"),
                "os": std::env::consts::OS,
                "requiresToken": true
            }),
        );
        return;
    }
    if !constant_time_eq(&auth_token, &expected) {
        write_http_response(
            &mut stream,
            "401 Unauthorized",
            &json!({ "ok": false, "error": "Неверный токен подключения моста" }),
        );
        return;
    }

    if raw.len() < hdr_end + content_length {
        write_http_response(&mut stream, "400 Bad Request", &json!({"ok":false,"error":"Incomplete body"}));
        return;
    }
    requests.fetch_add(1, Ordering::Relaxed);
    let body_bytes = &raw[hdr_end..raw.len().min(hdr_end + content_length)];
    let body_json: Value = if body_bytes.is_empty() {
        json!({})
    } else {
        let Ok(value @ Value::Object(_)) = serde_json::from_slice(body_bytes) else {
            write_http_response(&mut stream, "400 Bad Request", &json!({"ok":false,"error":"Expected a JSON object"}));
            return;
        };
        value
    };

    let ws_from_req = body_json
        .get("workspace")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or(default_ws);

    match (method, path) {
        ("GET", "/health") => {
            write_http_response(
                &mut stream,
                "200 OK",
                &json!({
                    "ok": true,
                    "role": "mobile",
                    "pcOnline": true,
                    "name": "Prism Desktop",
                    "version": env!("CARGO_PKG_VERSION"),
                    "os": std::env::consts::OS
                }),
            );
        }
        ("GET", "/api/sync/status") => {
            let snap = merge_bridge_sync_payload(None, None, None);
            let total_msgs: usize = snap
                .chats
                .iter()
                .filter_map(|c| c.get("msgs").and_then(Value::as_array).map(Vec::len))
                .sum();
            write_http_response(
                &mut stream,
                "200 OK",
                &json!({
                    "ok": true,
                    "syncVersion": snap.version,
                    "updatedAt": snap.updated_at,
                    "chatsCount": snap.chats.len(),
                    "messagesCount": total_msgs
                }),
            );
        }
        ("POST", "/api/sync") => {
            // Full lossless 2-way LAN bridge sync: merges mobile & desktop chats by UUID + revision + tombstones (zero secrets).
            let store = crate::accounts::load_store();
            let has_gem = crate::accounts::resolve_account_auth(None, "gemini").is_some();
            let has_oai = crate::accounts::resolve_account_auth(None, "openai").is_some();
            let has_ant = crate::accounts::resolve_account_auth(None, "anthropic").is_some();
            let mut models_out: Vec<Value> = Vec::new();
            let mut seen_models: std::collections::HashSet<String> = std::collections::HashSet::new();
            for acc in store.accounts.iter().filter(|a| a.enabled) {
                let norm_prov = if acc.provider.eq_ignore_ascii_case("openai_compatible") {
                    "openai".to_string()
                } else {
                    acc.provider.to_ascii_lowercase()
                };
                for m_id in &acc.available_models {
                    let slug = m_id.trim();
                    if slug.is_empty() { continue; }
                    let k = format!("{}:{}", norm_prov, slug.to_ascii_lowercase());
                    if seen_models.insert(k) {
                        models_out.push(json!({
                            "id": slug,
                            "apiId": slug,
                            "name": slug,
                            "provider": norm_prov,
                            "accountId": acc.id,
                            "authMode": acc.auth_mode,
                            "source": "pc"
                        }));
                    }
                }
            }
            let pub_accounts = crate::accounts::list_accounts_public();
            let inc_chats = body_json
                .get("chats")
                .or_else(|| body_json.get("convs"))
                .and_then(Value::as_array)
                .map(Vec::as_slice);
            let inc_deleted = body_json.get("deletedIds").and_then(Value::as_array).map(Vec::as_slice);
            let inc_profile = body_json.get("profile");
            let merged = merge_bridge_sync_payload(inc_chats, inc_deleted, inc_profile);
            let total_msgs: usize = merged
                .chats
                .iter()
                .filter_map(|c| c.get("msgs").and_then(Value::as_array).map(Vec::len))
                .sum();
            write_http_response(
                &mut stream,
                "200 OK",
                &json!({
                    "ok": true,
                    "pcOnline": true,
                    "bridgeVersion": env!("CARGO_PKG_VERSION"),
                    "syncMode": "bridge_v2_full",
                    "syncVersion": merged.version,
                    "updatedAt": merged.updated_at,
                    "chatsCount": merged.chats.len(),
                    "messagesCount": total_msgs,
                    "data": {
                        "profile": merged.profile,
                        "accounts": { "gemini": has_gem, "openai": has_oai, "anthropic": has_ant },
                        "multiAccounts": pub_accounts.get("accounts").cloned().unwrap_or_else(|| json!([])),
                        "models": models_out,
                        "deletedIds": merged.deleted_ids,
                        "chats": merged.chats
                    }
                }),
            );
        }
        ("POST", "/api/chat") => {
            let req_prov = body_json.get("provider").and_then(|v| v.as_str()).unwrap_or("gemini").trim().to_ascii_lowercase();
            let req_model = body_json.get("model").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
            let prompt = body_json.get("prompt").and_then(|v| v.as_str()).unwrap_or("").trim();
            let system = body_json.get("system").and_then(|v| v.as_str()).unwrap_or("Ты Prism — полезный ИИ-ассистент.");
            if prompt.is_empty() {
                write_http_response(&mut stream, "400 Bad Request", &json!({ "ok": false, "error": "Пустой запрос" }));
                return;
            }
            let route_req = crate::router::RouteRequest {
                provider: if req_prov.is_empty() { "openai".to_string() } else { req_prov.clone() },
                preferred_account_id: None,
                requested_model: req_model.clone(),
                mode: "work".to_string(),
                task_id: Some("mobile_bridge".to_string()),
                attempted_account_ids: Vec::new(),
                allow_failover: Some(true),
                allow_cross_provider: Some(true),
            };
            let decision = match crate::router::resolve_route(&route_req) {
                Ok(dec) => dec,
                Err(e) => {
                    write_http_response(&mut stream, "422 Unprocessable Entity", &json!({
                        "ok": false,
                        "code": "MODEL_NOT_AVAILABLE_FOR_CONNECTION",
                        "error": e
                    }));
                    return;
                }
            };
            // Verify model compatibility with the resolved provider/connection before sending
            let use_prov = decision.provider.clone();
            let use_model = if let Some(ref rm) = req_model {
                let rm_low = rm.to_ascii_lowercase();
                let incompatible = (use_prov == "openai" && (rm_low.starts_with("claude") || rm_low.starts_with("gemini") || rm_low.starts_with("deepseek")))
                    || (use_prov == "anthropic" && !rm_low.starts_with("claude"))
                    || (use_prov == "gemini" && !rm_low.starts_with("gemini"));
                if incompatible {
                    if decision.switched_provider {
                        decision.selected_model.clone()
                    } else {
                        write_http_response(&mut stream, "422 Unprocessable Entity", &json!({
                            "ok": false,
                            "code": "MODEL_NOT_AVAILABLE_FOR_CONNECTION",
                            "error": format!("Модель {} недоступна для подключения {}", rm, decision.display_name),
                            "provider": use_prov,
                            "accountId": decision.account_id
                        }));
                        return;
                    }
                } else {
                    rm.clone()
                }
            } else {
                decision.selected_model.clone()
            };
            let client = crate::api::build_client();
            let res = tauri::async_runtime::block_on(crate::api::call_provider_with_image(
                &client, &use_prov, &use_model, system, prompt, None, None, 4096, None,
            ));
            match res {
                Ok(text) => write_http_response(&mut stream, "200 OK", &json!({
                    "ok": true,
                    "text": text,
                    "model": use_model,
                    "provider": use_prov,
                    "accountId": decision.account_id,
                    "authMode": decision.auth_mode,
                    "displayName": decision.display_name
                })),
                Err(e) => write_http_response(&mut stream, "502 Bad Gateway", &json!({
                    "ok": false,
                    "error": e,
                    "provider": use_prov,
                    "model": use_model,
                    "accountId": decision.account_id
                })),
            }
        }
        ("GET", "/api/pc/screen") => {
            match crate::desktop_control::capture_screen() {
                Ok(v) => {
                    let b64 = v.get("image_base64").and_then(|x| x.as_str()).unwrap_or("");
                    let mime = v.get("mime").and_then(|x| x.as_str()).unwrap_or("image/jpeg");
                    let data_url = if !b64.is_empty() { format!("data:{mime};base64,{b64}") } else { String::new() };
                    write_http_response(&mut stream, "200 OK", &json!({
                        "ok": !data_url.is_empty(),
                        "dataUrl": data_url,
                        "image_base64": b64,
                        "mime": mime,
                        "screen_width": v.get("screen_width").cloned().unwrap_or(json!(0)),
                        "screen_height": v.get("screen_height").cloned().unwrap_or(json!(0))
                    }));
                }
                Err(e) => write_http_response(&mut stream, "500 Internal Server Error", &json!({ "ok": false, "error": e })),
            }
        }
        ("GET", "/api/pc/file") => {
            let raw_q = path_full.split_once('?').map(|(_, q)| q).unwrap_or("");
            let mut file_path = String::new();
            for kv in raw_q.split('&') {
                if let Some((k, v)) = kv.split_once('=') {
                    if k == "path" {
                        file_path = v.replace("%20", " ").replace("%2F", "/").replace("%2f", "/");
                    }
                }
            }
            let p = std::path::PathBuf::from(file_path.trim());
            let home = dirs::home_dir().unwrap_or_else(|| std::path::PathBuf::from("/"));
            if !p.exists() || !p.is_file() {
                write_http_response(&mut stream, "404 Not Found", &json!({ "ok": false, "error": "Файл не найден" }));
            } else if let (Ok(cp), Ok(ch)) = (std::fs::canonicalize(&p), std::fs::canonicalize(&home)) {
                if !cp.starts_with(&ch) {
                    write_http_response(&mut stream, "403 Forbidden", &json!({ "ok": false, "error": "Доступ только внутри домашней папки" }));
                } else if let Ok(bytes) = std::fs::read(&cp) {
                    let content = String::from_utf8_lossy(&bytes[..bytes.len().min(512 * 1024)]).to_string();
                    let name = cp.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
                    write_http_response(&mut stream, "200 OK", &json!({ "ok": true, "name": name, "path": cp.to_string_lossy(), "content": content }));
                } else {
                    write_http_response(&mut stream, "500 Internal Server Error", &json!({ "ok": false, "error": "Не удалось прочитать файл" }));
                }
            } else {
                write_http_response(&mut stream, "400 Bad Request", &json!({ "ok": false, "error": "Некорректный путь" }));
            }
        }
        ("POST", "/api/pc/upload") => {
            let raw_name = body_json.get("name").and_then(|v| v.as_str()).unwrap_or("upload.txt");
            let safe_name: String = raw_name.chars().filter(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ')).collect();
            let final_name = if safe_name.trim().is_empty() { "prism_upload.txt".to_string() } else { safe_name.trim().to_string() };
            let dl_dir = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_else(|| std::path::PathBuf::from("/tmp"));
            let dest = dl_dir.join(&final_name);
            let content = body_json.get("content").and_then(|v| v.as_str()).unwrap_or("");
            match std::fs::write(&dest, content.as_bytes()) {
                Ok(_) => write_http_response(&mut stream, "200 OK", &json!({ "ok": true, "name": final_name, "path": dest.to_string_lossy() })),
                Err(e) => write_http_response(&mut stream, "500 Internal Server Error", &json!({ "ok": false, "error": e.to_string() })),
            }
        }
        ("GET", "/api/accounts") => {
            let has_gem = crate::accounts::resolve_account_auth(None, "gemini").is_some();
            let has_oai = crate::accounts::resolve_account_auth(None, "openai").is_some();
            let has_ant = crate::accounts::resolve_account_auth(None, "anthropic").is_some();
            write_http_response(&mut stream, "200 OK", &json!({
                "ok": true,
                "accounts": { "gemini": has_gem, "openai": has_oai, "anthropic": has_ant }
            }));
        }
        ("POST", "/api/accounts/activate") | ("POST", "/api/accounts/remove") => {
            write_http_response(&mut stream, "200 OK", &json!({ "ok": true }));
        }
        ("POST", "/api/voice") => {
            let prompt = body_json.get("text").or_else(|| body_json.get("prompt")).and_then(|v| v.as_str()).unwrap_or("").trim();
            if prompt.is_empty() {
                write_http_response(&mut stream, "400 Bad Request", &json!({ "ok": false, "error": "Пустой голосовой запрос" }));
                return;
            }
            let route_req = crate::router::RouteRequest {
                provider: "openai".to_string(),
                preferred_account_id: None,
                requested_model: None,
                mode: "personal".to_string(),
                task_id: Some("mobile_voice".to_string()),
                attempted_account_ids: Vec::new(),
                allow_failover: Some(true),
                allow_cross_provider: Some(true),
            };
            let decision = match crate::router::resolve_route(&route_req) {
                Ok(dec) => dec,
                Err(e) => {
                    write_http_response(&mut stream, "422 Unprocessable Entity", &json!({ "ok": false, "code": "NO_CONNECTED_PROVIDER", "error": e }));
                    return;
                }
            };
            let client = crate::api::build_client();
            let res = tauri::async_runtime::block_on(crate::api::call_provider_with_image(
                &client, &decision.provider, &decision.selected_model, "Отвечай кратко и естественно, как в голосовом разговоре, без Markdown.", prompt, None, None, 1024, None,
            ));
            match res {
                Ok(text) => write_http_response(&mut stream, "200 OK", &json!({
                    "ok": true,
                    "text": text,
                    "provider": decision.provider,
                    "model": decision.selected_model,
                    "accountId": decision.account_id
                })),
                Err(e) => write_http_response(&mut stream, "502 Bad Gateway", &json!({ "ok": false, "error": e })),
            }
        }
        ("POST", "/api/pc/control") => {
            let action = body_json.get("action").and_then(|v| v.as_str()).unwrap_or("").trim();
            let arg = body_json.get("arg").and_then(|v| v.as_str()).unwrap_or("").trim();
            let run_sh = |cmd: &str| -> Result<(bool, String, String), String> {
                let low = cmd.to_lowercase();
                let blocked = [
                    "rm -rf /", "rm -fr /", "mkfs", "dd if=", "shutdown", "reboot", "halt",
                    "poweroff", "csrutil", "nvram", "format c:", "chmod -r 777 /",
                ];
                if blocked.iter().any(|b| low.contains(b)) {
                    return Err("Команда заблокирована политикой безопасности".to_string());
                }
                let cwd = ws_from_req
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|| std::env::var("HOME").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::PathBuf::from(".")));
                let out = std::process::Command::new("/bin/zsh").args(["-lc", cmd]).current_dir(&cwd).output().map_err(|e| e.to_string())?;
                let stdout = String::from_utf8_lossy(&out.stdout).chars().take(16000).collect::<String>();
                let stderr = String::from_utf8_lossy(&out.stderr).chars().take(8000).collect::<String>();
                Ok((out.status.success(), stdout, stderr))
            };
            let resp = match action {
                "open_url" | "open_app" => {
                    if action == "open_app" && !arg.starts_with("http") && !arg.starts_with('/') {
                        let (pretty, app_names, _) = expand_bridge_app_aliases(arg);
                        let mut opened = false;
                        for app_name in &app_names {
                            if let Ok(st) = std::process::Command::new("open").args(["-a", app_name]).status() {
                                if st.success() {
                                    opened = true;
                                    break;
                                }
                            }
                        }
                        if opened {
                            json!({ "ok": true, "message": format!("Открыто: {pretty}") })
                        } else {
                            json!({ "ok": false, "error": format!("Не удалось открыть {pretty} (приложение не найдено)") })
                        }
                    } else {
                        match std::process::Command::new("open").arg(arg).status() {
                            Ok(st) if st.success() => json!({ "ok": true, "message": format!("Открыто: {arg}") }),
                            Ok(st) => json!({ "ok": false, "error": format!("Не удалось открыть {arg} (код {:?})", st.code()) }),
                            Err(e) => json!({ "ok": false, "error": e.to_string() }),
                        }
                    }
                }
                "close_app" => {
                    let raw_clean = arg.replace('\\', "").replace('"', "").replace(['\r', '\n'], " ");
                    let (pretty, app_names, proc_names) = expand_bridge_app_aliases(&raw_clean);
                    let primary_bundle = app_names.first().cloned().unwrap_or_else(|| pretty.clone());
                    let was_running = proc_names.iter().any(|p| is_proc_running(p))
                        || app_names.iter().any(|a| is_proc_running(a));
                    if !was_running {
                        json!({
                            "ok": true,
                            "alreadyClosed": true,
                            "message": format!("{pretty} ({primary_bundle}) сейчас не запущен.")
                        })
                    } else {
                        // 1. Graceful quit via AppleScript (only if running, so macOS never launches it!)
                        for app_name in &app_names {
                            let safe_a = app_name.replace('"', "").replace('\\', "");
                            let script = format!("if application \"{safe_a}\" is running then tell application \"{safe_a}\" to quit");
                            let _ = std::process::Command::new("osascript").args(["-e", &script]).status();
                        }
                        thread::sleep(Duration::from_millis(320));
                        // 2. SIGTERM via pkill for any remaining processes
                        for proc_p in &proc_names {
                            if is_proc_running(proc_p) {
                                let _ = std::process::Command::new("pkill").args(["-if", proc_p]).status();
                            }
                        }
                        thread::sleep(Duration::from_millis(240));
                        // 3. Force-kill stubborn apps (Zoom CptHost, RobloxPlayer, Chrome helpers, etc.)
                        for proc_p in &proc_names {
                            if is_proc_running(proc_p) {
                                let _ = std::process::Command::new("pkill").args(["-9", "-if", proc_p]).status();
                                let _ = std::process::Command::new("killall").args(["-9", proc_p]).status();
                            }
                        }
                        thread::sleep(Duration::from_millis(120));
                        let still_running = proc_names.iter().any(|p| is_proc_running(p));
                        if still_running {
                            json!({
                                "ok": false,
                                "error": format!("Не удалось полностью закрыть {pretty} ({primary_bundle}) — процесс ещё активен.")
                            })
                        } else {
                            json!({
                                "ok": true,
                                "message": format!("Закрыто: {pretty} ({primary_bundle})")
                            })
                        }
                    }
                }
                "notify" => {
                    let safe = arg.replace('\\', "\\\\").replace('"', "'").replace(['\r', '\n'], " ");
                    let _ = std::process::Command::new("osascript").args(["-e", &format!("display notification \"{safe}\" with title \"Prism Mobile\"")]).status();
                    json!({ "ok": true, "message": "Уведомление отправлено" })
                }
                "volume" => {
                    let script = match arg {
                        "mute" => "set volume with output muted".to_string(),
                        "unmute" => "set volume without output muted".to_string(),
                        "up" => "set volume output volume ((output volume of (get volume settings)) + 15)".to_string(),
                        "down" => "set volume output volume ((output volume of (get volume settings)) - 15)".to_string(),
                        n if n.parse::<u8>().is_ok() => format!("set volume output volume {}", n.parse::<u8>().unwrap().min(100)),
                        _ => "get volume settings".to_string(),
                    };
                    let _ = std::process::Command::new("osascript").args(["-e", &script]).status();
                    json!({ "ok": true, "message": format!("Громкость: {arg}") })
                }
                "list_apps" => match run_sh("osascript -e 'tell application \"System Events\" to get name of (processes where background only is false)'") {
                    Ok((ok, out, err)) => json!({ "ok": ok, "stdout": out, "error": err }),
                    Err(e) => json!({ "ok": false, "error": e }),
                },
                "sys_info" => match run_sh("sw_vers && uptime && pmset -g batt | tail -n 1 && df -h / | tail -n 1") {
                    Ok((ok, out, err)) => json!({ "ok": ok, "stdout": out, "error": err }),
                    Err(e) => json!({ "ok": false, "error": e }),
                },
                "media" => {
                    let cmd = match arg {
                        "next" => r#"osascript -e 'tell application "Music" to if it is running then next track' -e 'tell application "Spotify" to if it is running then next track'"#,
                        "prev" => r#"osascript -e 'tell application "Music" to if it is running then previous track' -e 'tell application "Spotify" to if it is running then previous track'"#,
                        _ => r#"osascript -e 'tell application "Music" to if it is running then playpause' -e 'tell application "Spotify" to if it is running then playpause'"#,
                    };
                    match run_sh(cmd) {
                        Ok((ok, out, err)) => json!({ "ok": ok, "stdout": out, "stderr": err, "message": format!("Медиа: {arg}") }),
                        Err(e) => json!({ "ok": false, "error": e }),
                    }
                }
                "brightness" => {
                    let key_code = if arg.eq_ignore_ascii_case("down") { "145" } else { "144" };
                    let cmd = format!(r#"osascript -e 'tell application "System Events" to key code {key_code}'"#);
                    match run_sh(&cmd) {
                        Ok((ok, out, err)) => json!({ "ok": ok, "stdout": out, "stderr": err, "message": format!("Яркость: {arg}") }),
                        Err(e) => json!({ "ok": false, "error": e }),
                    }
                }
                "clipboard_get" => match run_sh("pbpaste") {
                    Ok((ok, out, err)) => json!({ "ok": ok, "stdout": out, "error": err, "message": if ok { "Буфер обмена прочитан" } else { "Ошибка чтения буфера" } }),
                    Err(e) => json!({ "ok": false, "error": e }),
                },
                "clipboard_set" => {
                    match std::process::Command::new("pbcopy").stdin(std::process::Stdio::piped()).spawn() {
                        Ok(mut child) => {
                            if let Some(mut stdin) = child.stdin.take() {
                                let _ = stdin.write_all(arg.as_bytes());
                            }
                            let ok = child.wait().map(|s| s.success()).unwrap_or(false);
                            json!({ "ok": ok, "message": if ok { "Скопировано в буфер обмена ПК" } else { "Не удалось записать буфер" } })
                        }
                        Err(e) => json!({ "ok": false, "error": e.to_string() }),
                    }
                }
                "lock" => match run_sh("pmset displaysleepnow") {
                    Ok((ok, out, err)) => json!({ "ok": ok, "stdout": out, "stderr": err, "message": "Экран заблокирован" }),
                    Err(e) => json!({ "ok": false, "error": e }),
                },
                "sleep" => match run_sh("pmset sleepnow") {
                    Ok((ok, out, err)) => json!({ "ok": ok, "stdout": out, "stderr": err, "message": "ПК переведён в сон" }),
                    Err(e) => json!({ "ok": false, "error": e }),
                },
                "shutdown" => match run_sh(r#"osascript -e 'tell application "System Events" to shut down'"#) {
                    Ok((ok, out, err)) => json!({ "ok": ok, "stdout": out, "stderr": err, "message": "Выключение ПК запрошено" }),
                    Err(e) => json!({ "ok": false, "error": e }),
                },
                "shell" => match run_sh(arg) {
                    Ok((ok, out, err)) => json!({ "ok": ok, "stdout": out, "stderr": err, "message": if ok { "Выполнено" } else { "Ошибка команды" } }),
                    Err(e) => json!({ "ok": false, "error": e }),
                },
                _ => json!({ "ok": false, "error": format!("Неизвестное действие: {action}") }),
            };
            write_http_response(&mut stream, "200 OK", &resp);
        }
        ("GET", "/api/bridge/ping") => {
            let sb = sandbox::sandbox_status(ws_from_req.as_deref());
            write_http_response(
                &mut stream,
                "200 OK",
                &json!({
                    "ok": true,
                    "name": "Prism Black Desktop",
                    "version": env!("CARGO_PKG_VERSION"),
                    "os": std::env::consts::OS,
                    "sandbox": sb
                }),
            );
        }
        ("GET", "/api/bridge/sandbox/status") => {
            let sb = sandbox::sandbox_status(ws_from_req.as_deref());
            write_http_response(&mut stream, "200 OK", &sb);
        }
        ("POST", "/api/bridge/sandbox/start") => {
            let img = body_json.get("image").and_then(|v| v.as_str());
            let net = body_json.get("network").and_then(|v| v.as_bool());
            match sandbox::sandbox_start(ws_from_req.as_deref(), img, net) {
                Ok(v) => write_http_response(&mut stream, "200 OK", &v),
                Err(e) => write_http_response(&mut stream, "500 Internal Server Error", &json!({ "ok": false, "error": e })),
            }
        }
        ("POST", "/api/bridge/sandbox/exec") => {
            let cmd = body_json.get("command").and_then(|v| v.as_str()).unwrap_or("");
            let timeout = body_json.get("timeout_secs").and_then(|v| v.as_u64());
            match sandbox::sandbox_exec(ws_from_req.as_deref(), cmd, timeout) {
                Ok(v) => write_http_response(&mut stream, "200 OK", &v),
                Err(e) => write_http_response(&mut stream, "400 Bad Request", &json!({ "ok": false, "error": e })),
            }
        }
        ("POST", "/api/bridge/sandbox/stop") => {
            match sandbox::sandbox_stop() {
                Ok(v) => write_http_response(&mut stream, "200 OK", &v),
                Err(e) => write_http_response(&mut stream, "500 Internal Server Error", &json!({ "ok": false, "error": e })),
            }
        }
        ("POST", "/api/bridge/pc/open") => {
            let target = body_json.get("target").and_then(|v| v.as_str()).unwrap_or("").trim();
            if target.is_empty() {
                write_http_response(&mut stream, "400 Bad Request", &json!({ "ok": false, "error": "target is required" }));
            } else {
                let res = {
                    #[cfg(target_os = "macos")]
                    {
                        std::process::Command::new("open").arg(target).status()
                    }
                    #[cfg(target_os = "windows")]
                    {
                        std::process::Command::new("cmd").args(["/C", "start", "", target]).status()
                    }
                    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
                    {
                        std::process::Command::new("xdg-open").arg(target).status()
                    }
                };
                match res {
                    Ok(st) if st.success() => write_http_response(&mut stream, "200 OK", &json!({ "ok": true, "opened": target })),
                    Ok(st) => write_http_response(&mut stream, "500 Internal Server Error", &json!({ "ok": false, "error": format!("exit code: {:?}", st.code()) })),
                    Err(e) => write_http_response(&mut stream, "500 Internal Server Error", &json!({ "ok": false, "error": e.to_string() })),
                }
            }
        }
        ("POST", "/api/bridge/pc/exec") => {
            let cmd = body_json.get("command").and_then(|v| v.as_str()).unwrap_or("").trim();
            let low = cmd.to_lowercase();
            let blocked = [
                "rm -rf /", "rm -fr /", "mkfs", "dd if=", "shutdown", "reboot", "halt",
                "poweroff", "csrutil", "nvram", "format c:", "chmod -r 777 /",
            ];
            if cmd.is_empty() {
                write_http_response(&mut stream, "400 Bad Request", &json!({ "ok": false, "error": "command is required" }));
            } else if blocked.iter().any(|b| low.contains(b)) {
                write_http_response(&mut stream, "403 Forbidden", &json!({ "ok": false, "error": "Команда заблокирована политикой безопасности" }));
            } else {
                let cwd = ws_from_req
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|| std::env::var("HOME").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::PathBuf::from(".")));
                let out = {
                    #[cfg(target_os = "windows")]
                    {
                        std::process::Command::new("cmd").args(["/C", cmd]).current_dir(&cwd).output()
                    }
                    #[cfg(not(target_os = "windows"))]
                    {
                        std::process::Command::new("/bin/zsh").args(["-lc", cmd]).current_dir(&cwd).output()
                    }
                };
                match out {
                    Ok(o) => {
                        let stdout = String::from_utf8_lossy(&o.stdout).chars().take(16000).collect::<String>();
                        let stderr = String::from_utf8_lossy(&o.stderr).chars().take(8000).collect::<String>();
                        write_http_response(&mut stream, "200 OK", &json!({
                            "ok": o.status.success(),
                            "exit_code": o.status.code().unwrap_or(-1),
                            "stdout": stdout,
                            "stderr": stderr
                        }));
                    }
                    Err(e) => write_http_response(&mut stream, "500 Internal Server Error", &json!({ "ok": false, "error": e.to_string() })),
                }
            }
        }
        _ => {
            write_http_response(
                &mut stream,
                "404 Not Found",
                &json!({ "ok": false, "error": "Unknown bridge endpoint" }),
            );
        }
    }
}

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
const MAX_HTTP_BODY: usize = 256 * 1024;

#[derive(Clone, Debug)]
struct BridgeConfig {
    port: u16,
    token: String,
    workspace: Option<String>,
    host_ip: String,
}

struct BridgeRuntime {
    running: Arc<AtomicBool>,
    requests: Arc<AtomicU64>,
    config: BridgeConfig,
}

static BRIDGE_STATE: Mutex<Option<BridgeRuntime>> = Mutex::new(None);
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
    // Non-routing UDP connect reveals the primary outbound LAN interface IP without sending packets.
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                let ip = addr.ip().to_string();
                if !ip.is_empty() && ip != "0.0.0.0" {
                    return ip;
                }
            }
        }
    }
    "127.0.0.1".to_string()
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

pub fn bridge_stop() -> Value {
    if let Ok(mut guard) = BRIDGE_STATE.lock() {
        if let Some(ref rt) = *guard {
            rt.running.store(false, Ordering::SeqCst);
        }
        *guard = None;
    }
    bridge_status()
}

pub fn bridge_start(port: Option<u16>, workspace: Option<String>) -> Result<Value, String> {
    let _ = bridge_stop();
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
        workspace: workspace.clone(),
        host_ip: host_ip.clone(),
    };

    if let Ok(mut guard) = BRIDGE_STATE.lock() {
        *guard = Some(BridgeRuntime {
            running: Arc::clone(&running),
            requests: Arc::clone(&requests),
            config: cfg,
        });
    }

    let run_flag = Arc::clone(&running);
    let req_counter = Arc::clone(&requests);
    let ws_default = workspace;

    thread::spawn(move || {
        while run_flag.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _addr)) => {
                    let req_c = Arc::clone(&req_counter);
                    let ws_c = ws_default.clone();
                    thread::spawn(move || {
                        handle_client(stream, req_c, ws_c);
                    });
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(50));
                }
                Err(_) => {
                    thread::sleep(Duration::from_millis(120));
                }
            }
        }
    });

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
         Access-Control-Allow-Headers: Content-Type, Authorization\r\n\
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

fn handle_client(mut stream: TcpStream, requests: Arc<AtomicU64>, default_ws: Option<String>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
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
                                    content_length = v.trim().parse::<usize>().unwrap_or(0).min(MAX_HTTP_BODY);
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
                    Access-Control-Allow-Headers: Content-Type, Authorization\r\n\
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
            }
        }
    }

    let expected = current_token();
    if !constant_time_eq(&auth_token, &expected) {
        write_http_response(
            &mut stream,
            "401 Unauthorized",
            &json!({ "ok": false, "error": "Неверный токен подключения моста" }),
        );
        return;
    }

    requests.fetch_add(1, Ordering::Relaxed);
    let body_bytes = &raw[hdr_end..raw.len().min(hdr_end + content_length)];
    let body_json: Value = if body_bytes.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(body_bytes).unwrap_or_else(|_| json!({}))
    };

    let ws_from_req = body_json
        .get("workspace")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or(default_ws);

    match (method, path) {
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
        _ => {
            write_http_response(
                &mut stream,
                "404 Not Found",
                &json!({ "ok": false, "error": "Unknown bridge endpoint" }),
            );
        }
    }
}

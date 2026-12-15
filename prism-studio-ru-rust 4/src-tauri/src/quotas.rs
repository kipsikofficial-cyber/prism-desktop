// Read-only импорт реальных лимитов и квот подключённых провайдеров (без траты токенов).
// Источники: Antigravity CLI (`agy -p /usage`), Gemini CLI (`cloudcode-pa`),
// Codex CLI (`wham/usage` + локальный хвост JSONL-сессий), Claude Code (`/api/oauth/usage`),
// а также реальные заголовки HTTP rate-limit после прямых API-запросов.
use reqwest::header::HeaderMap;
use reqwest::Client;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::process::Command;
use tokio::time::timeout;
use walkdir::WalkDir;

const GLOBAL_CACHE_TTL_MS: u64 = 90_000;
const CLAUDE_CACHE_TTL_MS: u64 = 120_000;
const AGY_HUD_MAX_AGE_SECS: u64 = 1800;

static QUOTA_CACHE: OnceLock<Mutex<Option<(u64, Value)>>> = OnceLock::new();
static CLAUDE_CACHE: OnceLock<Mutex<Option<(u64, Value)>>> = OnceLock::new();
static API_HEADER_CACHE: OnceLock<Mutex<HashMap<String, Value>>> = OnceLock::new();

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn now_secs() -> u64 {
    now_ms() / 1000
}

fn header_map_store() -> &'static Mutex<HashMap<String, Value>> {
    API_HEADER_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn hdr_str(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn hdr_f64(headers: &HeaderMap, name: &str) -> Option<f64> {
    hdr_str(headers, name)?.parse::<f64>().ok().filter(|n| n.is_finite())
}

fn round1(v: f64) -> f64 {
    (v.clamp(0.0, 100.0) * 10.0).round() / 10.0
}

fn fraction_remaining_to_pct(f: f64) -> f64 {
    if f > 1.0 {
        round1(f)
    } else {
        round1(f.max(0.0) * 100.0)
    }
}

fn used_pct_to_remaining(u: f64) -> f64 {
    round1(100.0 - u.clamp(0.0, 100.0))
}

fn header_util_to_remaining(u: f64) -> f64 {
    if u <= 1.0 {
        round1((1.0 - u.max(0.0)) * 100.0)
    } else {
        round1(100.0 - u.min(100.0))
    }
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y_adj = if m <= 2 { y - 1 } else { y };
    let era = if y_adj >= 0 { y_adj } else { y_adj - 399 } / 400;
    let yoe = (y_adj - era * 400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 } as u64;
    let doy = (153 * mp + 2) / 5 + (d as u64) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

fn parse_iso_to_epoch_secs(raw: &str) -> Option<u64> {
    let s = raw.trim();
    if s.len() < 19 || !s.is_ascii() {
        return None;
    }
    let bytes = s.as_bytes();
    if bytes[4] != b'-' || bytes[7] != b'-' || (bytes[10] != b'T' && bytes[10] != b' ') {
        return None;
    }
    if bytes[13] != b':' || bytes[16] != b':' {
        return None;
    }
    let y: i64 = s[0..4].parse().ok()?;
    let m: u32 = s[5..7].parse().ok()?;
    let d: u32 = s[8..10].parse().ok()?;
    let hh: i64 = s[11..13].parse().ok()?;
    let mm: i64 = s[14..16].parse().ok()?;
    let ss: i64 = s[17..19].parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    let mut rest = &s[19..];
    if let Some(after_dot) = rest.strip_prefix('.') {
        let end = after_dot
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(after_dot.len());
        rest = &after_dot[end..];
    }
    let tz_offset_secs: i64 = if rest.is_empty() || rest.starts_with('Z') || rest.starts_with('z') {
        0
    } else if rest.len() >= 6 && (rest.starts_with('+') || rest.starts_with('-')) {
        let sign = if rest.starts_with('+') { 1i64 } else { -1i64 };
        let th: i64 = rest[1..3].parse().ok()?;
        let tm: i64 = rest[4..6].parse().ok()?;
        sign * (th * 3600 + tm * 60)
    } else if rest.len() >= 5 && (rest.starts_with('+') || rest.starts_with('-')) {
        let sign = if rest.starts_with('+') { 1i64 } else { -1i64 };
        let th: i64 = rest[1..3].parse().ok()?;
        let tm: i64 = rest[3..5].parse().ok()?;
        sign * (th * 3600 + tm * 60)
    } else {
        0
    };
    let days = days_from_civil(y, m, d);
    let epoch = days * 86_400 + hh * 3600 + mm * 60 + ss - tz_offset_secs;
    if epoch >= 0 {
        Some(epoch as u64)
    } else {
        None
    }
}

fn parse_duration_text_secs(raw: &str) -> Option<u64> {
    let bytes = raw.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut total: u64 = 0;
    let mut matched = false;
    while i < len {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < len && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let num: u64 = raw[start..i].parse().ok()?;
            while i < len && bytes[i] == b' ' {
                i += 1;
            }
            if i >= len {
                break;
            }
            let tail = &raw[i..];
            let tail_ascii = tail.to_ascii_lowercase();
            let step = if tail_ascii.starts_with("ms") {
                total = total.saturating_add((num + 999) / 1000);
                matched = true;
                2
            } else if tail_ascii.starts_with("day") || tail_ascii.starts_with('d') || tail_ascii.starts_with('д') || tail_ascii.starts_with('Д') {
                total = total.saturating_add(num.saturating_mul(86_400));
                matched = true;
                tail.chars().next().map_or(1, char::len_utf8)
            } else if tail_ascii.starts_with("hour") || tail_ascii.starts_with("hr") || tail_ascii.starts_with('h') || tail_ascii.starts_with('ч') || tail_ascii.starts_with('Ч') {
                total = total.saturating_add(num.saturating_mul(3600));
                matched = true;
                tail.chars().next().map_or(1, char::len_utf8)
            } else if tail_ascii.starts_with("min") || tail_ascii.starts_with('m') || tail_ascii.starts_with('м') || tail_ascii.starts_with('М') {
                total = total.saturating_add(num.saturating_mul(60));
                matched = true;
                tail.chars().next().map_or(1, char::len_utf8)
            } else if tail_ascii.starts_with("sec") || tail_ascii.starts_with('s') || tail_ascii.starts_with('с') || tail_ascii.starts_with('С') {
                total = total.saturating_add(num);
                matched = true;
                tail.chars().next().map_or(1, char::len_utf8)
            } else {
                tail.chars().next().map_or(1, char::len_utf8)
            };
            i += step;
        } else {
            i += raw[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    if matched {
        Some(total)
    } else {
        None
    }
}

fn strip_ansi(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if matches!(chars.peek(), Some('[')) {
                chars.next();
                for nc in chars.by_ref() {
                    if ('@'..='~').contains(&nc) {
                        break;
                    }
                }
            } else if matches!(chars.peek(), Some(']')) {
                chars.next();
                for nc in chars.by_ref() {
                    if nc == '\x07' {
                        break;
                    }
                }
            }
        } else if c != '\r' {
            out.push(c);
        }
    }
    out
}

fn make_window(
    remaining_pct: f64,
    reset_at: Option<String>,
    reset_in_secs: Option<u64>,
    reset_text: Option<String>,
    window_secs: Option<u64>,
) -> Value {
    let rem = round1(remaining_pct);
    let computed_in = reset_in_secs
        .or_else(|| {
            reset_at
                .as_deref()
                .and_then(parse_iso_to_epoch_secs)
                .map(|ts| ts.saturating_sub(now_secs()))
        })
        .or_else(|| reset_text.as_deref().and_then(parse_duration_text_secs));
    json!({
        "remaining_pct": rem,
        "used_pct": round1(100.0 - rem),
        "reset_at": reset_at,
        "reset_in_secs": computed_in,
        "reset_text": reset_text,
        "window_secs": window_secs
    })
}

fn pick_stricter_window(cur: &mut Option<Value>, cand: Value) {
    let cand_rem = cand.get("remaining_pct").and_then(Value::as_f64).unwrap_or(100.0);
    let replace = match cur {
        None => true,
        Some(prev) => {
            let prev_rem = prev.get("remaining_pct").and_then(Value::as_f64).unwrap_or(100.0);
            let prev_has_reset = prev.get("reset_in_secs").and_then(Value::as_u64).is_some();
            let cand_has_reset = cand.get("reset_in_secs").and_then(Value::as_u64).is_some();
            cand_rem < prev_rem || ((cand_rem - prev_rem).abs() < 0.05 && cand_has_reset && !prev_has_reset)
        }
    };
    if replace {
        *cur = Some(cand);
    }
}

pub fn record_http_headers(provider: &str, headers: &HeaderMap) {
    let ts = now_ms();
    let entry: Option<Value> = match provider {
        "openai" => {
            let rem_req = hdr_f64(headers, "x-ratelimit-remaining-requests");
            let lim_req = hdr_f64(headers, "x-ratelimit-limit-requests");
            let rem_tok = hdr_f64(headers, "x-ratelimit-remaining-tokens");
            let lim_tok = hdr_f64(headers, "x-ratelimit-limit-tokens");
            let rst_req = hdr_str(headers, "x-ratelimit-reset-requests")
                .or_else(|| hdr_str(headers, "retry-after"));
            let rst_tok = hdr_str(headers, "x-ratelimit-reset-tokens");
            let req_win = match (rem_req, lim_req) {
                (Some(r), Some(l)) if l > 0.0 => Some(make_window(
                    (r / l) * 100.0,
                    None,
                    rst_req.as_deref().and_then(|s| s.parse::<u64>().ok().or_else(|| parse_duration_text_secs(s))),
                    rst_req.clone(),
                    Some(60),
                )),
                _ => None,
            };
            let tok_win = match (rem_tok, lim_tok) {
                (Some(r), Some(l)) if l > 0.0 => Some(make_window(
                    (r / l) * 100.0,
                    None,
                    rst_tok.as_deref().and_then(|s| s.parse::<u64>().ok().or_else(|| parse_duration_text_secs(s))),
                    rst_tok.clone(),
                    Some(60),
                )),
                _ => None,
            };
            if req_win.is_some() || tok_win.is_some() {
                Some(json!({
                    "live": true,
                    "source": "API headers",
                    "plan": "OpenAI API",
                    "five_hour": req_win.or_else(|| tok_win.clone()),
                    "weekly": tok_win,
                    "recorded_at_ms": ts,
                    "is_rpm_tpm": true,
                    "note": "Данные из заголовков последнего ответа OpenAI API (RPM / TPM)"
                }))
            } else {
                None
            }
        }
        "anthropic" => {
            let u5 = hdr_f64(headers, "anthropic-ratelimit-unified-5h-utilization");
            let r5 = hdr_str(headers, "anthropic-ratelimit-unified-5h-reset");
            let u7 = hdr_f64(headers, "anthropic-ratelimit-unified-7d-utilization");
            let r7 = hdr_str(headers, "anthropic-ratelimit-unified-7d-reset");
            let parse_rst_field = |raw: &Option<String>| -> (Option<String>, Option<u64>) {
                match raw.as_deref() {
                    Some(s) => {
                        if let Ok(ep) = s.parse::<u64>() {
                            (None, Some(ep.saturating_sub(now_secs())))
                        } else {
                            (Some(s.to_string()), parse_iso_to_epoch_secs(s).map(|ep| ep.saturating_sub(now_secs())))
                        }
                    }
                    None => (None, None),
                }
            };
            let w5 = u5.map(|u| {
                let (ra, ri) = parse_rst_field(&r5);
                make_window(header_util_to_remaining(u), ra, ri, r5.clone(), Some(18_000))
            });
            let w7 = u7.map(|u| {
                let (ra, ri) = parse_rst_field(&r7);
                make_window(header_util_to_remaining(u), ra, ri, r7.clone(), Some(604_800))
            });
            if w5.is_some() || w7.is_some() {
                Some(json!({
                    "live": true,
                    "source": "API headers",
                    "plan": "Anthropic",
                    "five_hour": w5,
                    "weekly": w7,
                    "recorded_at_ms": ts,
                    "note": "Данные из заголовков последнего ответа Anthropic"
                }))
            } else {
                let rem_req = hdr_f64(headers, "anthropic-ratelimit-requests-remaining");
                let lim_req = hdr_f64(headers, "anthropic-ratelimit-requests-limit");
                let rst_req = hdr_str(headers, "anthropic-ratelimit-requests-reset")
                    .or_else(|| hdr_str(headers, "retry-after"));
                match (rem_req, lim_req) {
                    (Some(r), Some(l)) if l > 0.0 => {
                        let (ra, ri) = parse_rst_field(&rst_req);
                        Some(json!({
                            "live": true,
                            "source": "API headers",
                            "plan": "Anthropic API",
                            "five_hour": make_window((r / l) * 100.0, ra, ri, rst_req, Some(60)),
                            "weekly": Value::Null,
                            "recorded_at_ms": ts,
                            "is_rpm_tpm": true,
                            "note": "Данные из заголовков последнего ответа Anthropic API (RPM)"
                        }))
                    }
                    _ => None,
                }
            }
        }
        _ => None,
    };

    if let Some(val) = entry {
        if let Ok(mut map) = header_map_store().lock() {
            map.insert(provider.to_string(), val);
        }
        if let Some(cell) = QUOTA_CACHE.get() {
            if let Ok(mut g) = cell.lock() {
                *g = None;
            }
        }
    }
}

fn get_api_header_snapshot(provider: &str) -> Option<Value> {
    let map = header_map_store().lock().ok()?;
    let val = map.get(provider)?.clone();
    let rec = val.get("recorded_at_ms").and_then(Value::as_u64).unwrap_or(0);
    // Keep header snapshot visible for up to 30 minutes.
    if now_ms().saturating_sub(rec) <= 30 * 60_000 {
        Some(val)
    } else {
        None
    }
}

#[derive(Default)]
struct PoolAccum {
    five_hour: Option<Value>,
    weekly: Option<Value>,
}

impl PoolAccum {
    fn has_any(&self) -> bool {
        self.five_hour.is_some() || self.weekly.is_some()
    }
}

#[derive(Default)]
struct AgyParsed {
    gemini: PoolAccum,
    openai: PoolAccum,
    claude: PoolAccum,
    shared_other: PoolAccum,
    plan: Option<String>,
}

impl AgyParsed {
    fn has_any(&self) -> bool {
        self.gemini.has_any()
            || self.openai.has_any()
            || self.claude.has_any()
            || self.shared_other.has_any()
    }

    fn pool_mut(&mut self, name: &str) -> &mut PoolAccum {
        match name {
            "claude" => &mut self.claude,
            "openai" => &mut self.openai,
            "shared_other" => &mut self.shared_other,
            _ => &mut self.gemini,
        }
    }
}

fn extract_first_percent(line: &str) -> Option<(f64, usize)> {
    let pct_idx = line.find('%')?;
    let prefix = &line[..pct_idx];
    let trimmed = prefix.trim_end();
    let bytes = trimmed.as_bytes();
    let mut start = bytes.len();
    let mut seen_dot = false;
    while start > 0 {
        let b = bytes[start - 1];
        if b.is_ascii_digit() {
            start -= 1;
        } else if (b == b'.' || b == b',') && !seen_dot {
            seen_dot = true;
            start -= 1;
        } else {
            break;
        }
    }
    if start >= bytes.len() {
        return None;
    }
    let num_s = trimmed[start..].replace(',', ".");
    let val = num_s.parse::<f64>().ok()?;
    if val.is_finite() && (0.0..=100.0).contains(&val) {
        Some((val, pct_idx))
    } else {
        None
    }
}

fn parse_agy_usage_text(raw: &str, out: &mut AgyParsed) {
    let clean = strip_ansi(raw);
    let mut cur_pool = "gemini";
    let mut pending_kind: Option<&'static str> = None;

    for raw_line in clean.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let low = line.to_ascii_lowercase();

        if out.plan.is_none() && (low.starts_with("plan:") || low.starts_with("tier:") || low.starts_with("subscription:")) {
            if let Some((_, rhs)) = line.split_once(':') {
                let p = rhs.trim();
                if !p.is_empty() && p.len() <= 48 {
                    out.plan = Some(p.to_string());
                }
            }
        }

        let mentions_claude = low.contains("claude")
            || low.contains("opus")
            || low.contains("sonnet")
            || low.contains("haiku")
            || low.contains("anthropic");
        let mentions_openai = low.contains("gpt")
            || low.contains("openai")
            || low.contains("codex")
            || low.contains("chatgpt");
        let mentions_other = low.contains("other model");
        let mentions_gemini = low.contains("gemini");

        if mentions_claude && !mentions_openai && !mentions_gemini {
            cur_pool = "claude";
        } else if mentions_openai && !mentions_claude && !mentions_gemini {
            cur_pool = "openai";
        } else if (mentions_claude && mentions_openai)
            || (mentions_other && !mentions_gemini && !mentions_claude && !mentions_openai)
        {
            cur_pool = "shared_other";
        } else if mentions_gemini && !mentions_claude && !mentions_openai {
            cur_pool = "gemini";
        }

        let is_weekly = low.contains("weekly")
            || low.contains("week")
            || low.contains("7-day")
            || low.contains("7 day")
            || low.contains("7d")
            || low.contains("недел");
        let is_five = low.contains("five hour")
            || low.contains("five-hour")
            || low.contains("5-hour")
            || low.contains("5 hour")
            || low.contains("5h")
            || low.contains("session limit")
            || low.contains("5-час")
            || low.contains("5 ч");

        if is_weekly {
            pending_kind = Some("weekly");
        } else if is_five {
            pending_kind = Some("five_hour");
        }

        if let Some((pct_val, pct_idx)) = extract_first_percent(line) {
            let is_used = low.contains("used")
                || low.contains("utiliz")
                || low.contains("использ")
                || low.contains("израсход");
            let rem = if is_used && !low.contains("remaining") && !low.contains("остал") {
                used_pct_to_remaining(pct_val)
            } else {
                round1(pct_val)
            };
            let after = &line[pct_idx + 1..];
            let after_low = after.to_ascii_lowercase();
            let dur_slice = if let Some(pos) = after_low.find(" in ") {
                Some(&after[pos + 4..])
            } else if let Some(pos) = after_low.find("resets ") {
                Some(&after[pos + 7..])
            } else if let Some(pos) = after_low.find("refreshes ") {
                Some(&after[pos + 10..])
            } else if let Some(pos) = after_low.find("через ").or_else(|| after_low.find("Через ")) {
                Some(&after[pos + "через ".len()..])
            } else {
                None
            };
            let reset_secs = dur_slice.and_then(parse_duration_text_secs);
            let reset_iso = dur_slice
                .and_then(|d| {
                    let tok = d.trim().split_whitespace().next()?;
                    parse_iso_to_epoch_secs(tok).map(|_| tok.to_string())
                });
            let win_secs = match pending_kind {
                Some("weekly") => Some(604_800),
                Some("five_hour") => Some(18_000),
                _ => reset_secs.map(|s| if s > 6 * 3600 { 604_800 } else { 18_000 }),
            };
            let win = make_window(rem, reset_iso, reset_secs, None, win_secs);
            let target = out.pool_mut(cur_pool);
            let kind = pending_kind.unwrap_or_else(|| {
                if reset_secs.unwrap_or(0) > 6 * 3600 {
                    "weekly"
                } else if target.five_hour.is_none() {
                    "five_hour"
                } else {
                    "weekly"
                }
            });
            if kind == "weekly" {
                pick_stricter_window(&mut target.weekly, win);
            } else {
                pick_stricter_window(&mut target.five_hour, win);
            }
            pending_kind = None;
        }
    }
}

fn classify_pool_hint(hint: &str, fallback: &str) -> &'static str {
    let low = hint.to_ascii_lowercase();
    let has_o_series = low
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|t| matches!(t, "o1" | "o3" | "o4" | "astra" | "sol" | "terra" | "luna"));
    let has_gemini = low.contains("gemini")
        || low.contains("neon")
        || low.contains("carbon")
        || low.contains("argon")
        || low.contains("hydrogen");
    let has_claude = low.contains("claude")
        || low.contains("opus")
        || low.contains("sonnet")
        || low.contains("haiku")
        || low.contains("anthropic");
    let has_openai = low.contains("gpt")
        || low.contains("openai")
        || low.contains("codex")
        || low.contains("chatgpt")
        || (has_o_series && !has_gemini);

    if has_claude && !has_openai {
        "claude"
    } else if has_openai && !has_claude {
        "openai"
    } else if (has_claude && has_openai) || low.contains("other") {
        "shared_other"
    } else if has_gemini {
        "gemini"
    } else {
        match fallback {
            "claude" => "claude",
            "openai" => "openai",
            "shared_other" | "claude_gpt" => "shared_other",
            _ => "gemini",
        }
    }
}

fn extract_reset_from_obj(obj: &serde_json::Map<String, Value>) -> (Option<String>, Option<u64>, Option<String>) {
    let mut reset_at: Option<String> = None;
    let mut reset_in: Option<u64> = None;
    let mut reset_txt: Option<String> = None;

    for k in ["resetTime", "reset_time", "resetsAt", "resets_at", "refreshTime", "refresh_time", "nextReset"] {
        if let Some(v) = obj.get(k) {
            if let Some(s) = v.as_str() {
                let st = s.trim();
                if !st.is_empty() {
                    if parse_iso_to_epoch_secs(st).is_some() {
                        reset_at = Some(st.to_string());
                    } else if let Some(sec) = parse_duration_text_secs(st) {
                        reset_in = Some(sec);
                    } else {
                        reset_txt = Some(st.to_string());
                    }
                    break;
                }
            } else if let Some(n) = v.as_u64() {
                let ep = if n > 1_000_000_000_000 { n / 1000 } else { n };
                reset_in = Some(ep.saturating_sub(now_secs()));
                break;
            }
        }
    }
    if reset_in.is_none() {
        for k in ["resetAfterSeconds", "reset_after_seconds", "resetsInSeconds", "resets_in_seconds", "ttlSeconds"] {
            if let Some(n) = obj.get(k).and_then(Value::as_u64) {
                reset_in = Some(n);
                break;
            }
        }
    }
    if reset_in.is_none() {
        for k in ["resetIn", "reset_in", "refreshesIn", "refreshes_in"] {
            if let Some(s) = obj.get(k).and_then(Value::as_str) {
                if let Some(sec) = parse_duration_text_secs(s) {
                    reset_in = Some(sec);
                    break;
                }
            }
        }
    }
    (reset_at, reset_in, reset_txt)
}

fn extract_agy_json(v: &Value, ctx_pool: &str, ctx_win: &str, depth: usize, out: &mut AgyParsed) {
    if depth > 8 {
        return;
    }
    match v {
        Value::String(s) => {
            if s.contains('%') && (s.to_ascii_lowercase().contains("limit") || s.to_ascii_lowercase().contains("remaining") || s.to_ascii_lowercase().contains("gemini")) {
                parse_agy_usage_text(s, out);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                extract_agy_json(item, ctx_pool, ctx_win, depth + 1, out);
            }
        }
        Value::Object(obj) => {
            if out.plan.is_none() {
                for pk in ["plan", "planName", "plan_name", "plan_type", "tier", "subscriptionType", "subscription"] {
                    if let Some(ps) = obj.get(pk).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty() && s.len() <= 48) {
                        out.plan = Some(ps.to_string());
                        break;
                    }
                }
            }
            for tk in ["response", "text", "output", "result", "markdown", "message"] {
                if let Some(ts) = obj.get(tk).and_then(Value::as_str) {
                    if ts.contains('%') {
                        parse_agy_usage_text(ts, out);
                    }
                }
            }
            let mut hint = String::new();
            for hk in ["pool", "group", "family", "category", "modelId", "model_id", "model", "name", "label", "title", "id"] {
                if let Some(hs) = obj.get(hk).and_then(Value::as_str) {
                    hint.push(' ');
                    hint.push_str(hs);
                }
            }
            let pool = classify_pool_hint(&hint, ctx_pool);
            let mut win_hint = ctx_win.to_string();
            for wk in ["window", "period", "interval", "type", "name", "label", "title", "id"] {
                if let Some(ws) = obj.get(wk).and_then(Value::as_str) {
                    let wl = ws.to_ascii_lowercase();
                    if wl.contains("week") || wl.contains("7d") || wl.contains("7_day") || wl.contains("secondary") {
                        win_hint = "weekly".to_string();
                    } else if wl.contains("five") || wl.contains("5h") || wl.contains("5_hour") || wl.contains("session") || wl.contains("primary") {
                        win_hint = "five_hour".to_string();
                    }
                }
            }
            let win_secs_field = obj
                .get("limit_window_seconds")
                .or_else(|| obj.get("limitWindowSeconds"))
                .or_else(|| obj.get("windowSeconds"))
                .and_then(Value::as_u64);

            let rem_opt = obj
                .get("remainingFraction")
                .or_else(|| obj.get("remaining_fraction"))
                .and_then(Value::as_f64)
                .map(fraction_remaining_to_pct)
                .or_else(|| {
                    obj.get("remainingPercent")
                        .or_else(|| obj.get("remaining_percent"))
                        .or_else(|| obj.get("remainingPct"))
                        .or_else(|| obj.get("remaining_pct"))
                        .and_then(Value::as_f64)
                        .map(round1)
                })
                .or_else(|| {
                    obj.get("usedPercent")
                        .or_else(|| obj.get("used_percent"))
                        .or_else(|| obj.get("usedPct"))
                        .or_else(|| obj.get("used_pct"))
                        .and_then(Value::as_f64)
                        .map(used_pct_to_remaining)
                })
                .or_else(|| {
                    obj.get("utilization")
                        .and_then(Value::as_f64)
                        .map(|u| if u <= 1.0 && obj.contains_key("remainingFraction") { header_util_to_remaining(u) } else { used_pct_to_remaining(u) })
                });

            if let Some(rem) = rem_opt {
                let (ra, ri, rt) = extract_reset_from_obj(obj);
                let is_weekly = win_hint == "weekly"
                    || win_secs_field.unwrap_or(0) >= 2 * 86_400
                    || (win_hint.is_empty() && ri.unwrap_or(0) > 6 * 3600);
                let ws_val = win_secs_field.or(Some(if is_weekly { 604_800 } else { 18_000 }));
                let win = make_window(rem, ra, ri, rt, ws_val);
                let target = out.pool_mut(pool);
                if is_weekly {
                    pick_stricter_window(&mut target.weekly, win);
                } else {
                    pick_stricter_window(&mut target.five_hour, win);
                }
            }

            for (k, child) in obj {
                let next_pool = classify_pool_hint(k, pool);
                let kl = k.to_ascii_lowercase();
                let next_win = if kl.contains("week") || kl.contains("7d") || kl.contains("7_day") || kl.contains("secondary") {
                    "weekly"
                } else if kl.contains("five") || kl.contains("5h") || kl.contains("5_hour") || kl.contains("session") || kl.contains("primary") {
                    "five_hour"
                } else {
                    win_hint.as_str()
                };
                extract_agy_json(child, next_pool, next_win, depth + 1, out);
            }
        }
        _ => {}
    }
}

fn read_agy_hud_cache(out: &mut AgyParsed) -> bool {
    let base = std::env::var("XDG_CACHE_HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".cache")));
    let Some(path) = base.map(|b| b.join("agy-hud").join("quota_cache.json")) else {
        return false;
    };
    let Ok(meta) = fs::metadata(&path) else {
        return false;
    };
    let age_ok = meta
        .modified()
        .ok()
        .and_then(|m| SystemTime::now().duration_since(m).ok())
        .map(|d| d.as_secs() <= AGY_HUD_MAX_AGE_SECS)
        .unwrap_or(false);
    if !age_ok {
        return false;
    }
    let Ok(raw) = fs::read_to_string(&path) else {
        return false;
    };
    if let Ok(v) = serde_json::from_str::<Value>(&raw) {
        extract_agy_json(&v, "gemini", "", 0, out);
        return out.has_any();
    }
    false
}

async fn run_agy_usage_cmd(bin: &Path, json_mode: bool, wait_secs: u64) -> Option<String> {
    let path_env = crate::oauth::extended_path_env(Some(bin));
    let mut cmd = Command::new(bin);
    if json_mode {
        cmd.args(["-p", "/usage", "--output-format", "json"]);
    } else {
        cmd.args(["-p", "/usage"]);
    }
    cmd.env("PATH", &path_env)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    crate::oauth::strip_provider_api_key_envs(&mut cmd, "gemini");
    crate::oauth::configure_hidden_window(&mut cmd);
    if let Some(wd) = crate::api::default_clean_work_dir() {
        cmd.current_dir(wd);
    }
    let output = timeout(Duration::from_secs(wait_secs), cmd.output()).await.ok()?.ok()?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if !stdout.is_empty() {
        return Some(stdout);
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if stderr.contains('%') {
        Some(stderr)
    } else {
        None
    }
}

async fn probe_antigravity() -> Value {
    let mut parsed = AgyParsed::default();
    let mut source: Option<&'static str> = None;
    let bin_opt = crate::oauth::find_cli_binary("agy");

    if let Some(ref bin) = bin_opt {
        if let Some(raw_json) = run_agy_usage_cmd(bin, true, 18).await {
            let clean = strip_ansi(&raw_json);
            if let Ok(v) = serde_json::from_str::<Value>(&clean) {
                extract_agy_json(&v, "gemini", "", 0, &mut parsed);
            } else if let Some(s_idx) = clean.find('{') {
                if let Some(e_idx) = clean.rfind('}') {
                    if e_idx > s_idx {
                        if let Ok(v) = serde_json::from_str::<Value>(&clean[s_idx..=e_idx]) {
                            extract_agy_json(&v, "gemini", "", 0, &mut parsed);
                        }
                    }
                }
            }
            if !parsed.has_any() {
                parse_agy_usage_text(&clean, &mut parsed);
            }
            if parsed.has_any() {
                source = Some("agy /usage");
            }
        }
        if source.is_none() {
            if let Some(raw_txt) = run_agy_usage_cmd(bin, false, 16).await {
                parse_agy_usage_text(&raw_txt, &mut parsed);
                if parsed.has_any() {
                    source = Some("agy /usage");
                }
            }
        }
    }

    if source.is_none() && read_agy_hud_cache(&mut parsed) {
        source = Some("agy cache");
    }

    let live = source.is_some();
    let pool_to_json = |p: &PoolAccum| {
        json!({
            "live": p.has_any(),
            "source": if p.has_any() { json!(source) } else { Value::Null },
            "five_hour": p.five_hour,
            "weekly": p.weekly
        })
    };
    json!({
        "live": live,
        "installed": bin_opt.is_some(),
        "source": source,
        "plan": parsed.plan,
        "gemini": pool_to_json(&parsed.gemini),
        "openai": pool_to_json(&parsed.openai),
        "claude": pool_to_json(&parsed.claude),
        "shared_other": pool_to_json(&parsed.shared_other),
        "note": if live {
            Value::Null
        } else if bin_opt.is_none() {
            json!("Antigravity CLI (agy) не установлен")
        } else {
            json!("agy /usage не вернул таблицу квот (проверь вход или обнови agy)")
        }
    })
}

async fn probe_gemini_cloudcode(http: &Client) -> Value {
    let Some(g_home) = crate::oauth::gemini_home_dir() else {
        return json!({ "live": false, "source": Value::Null, "note": "Профиль Gemini CLI не найден" });
    };
    let creds_path = g_home.join("oauth_creds.json");
    let Ok(raw) = fs::read_to_string(&creds_path) else {
        return json!({ "live": false, "source": Value::Null, "note": "OAuth-сессия Gemini CLI не найдена" });
    };
    let Ok(creds) = serde_json::from_str::<Value>(&raw) else {
        return json!({ "live": false, "source": Value::Null, "note": "Не удалось прочитать oauth_creds.json" });
    };
    let Some(token) = creds.get("access_token").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
        return json!({ "live": false, "source": Value::Null, "note": "Нет access_token Gemini CLI" });
    };
    if let Some(exp) = creds.get("expiry_date").and_then(Value::as_u64) {
        let exp_secs = if exp > 1_000_000_000_000 { exp / 1000 } else { exp };
        if exp_secs <= now_secs() {
            return json!({ "live": false, "source": Value::Null, "note": "Токен Gemini CLI истёк — отправь запрос или обнови вход" });
        }
    }
    let body = match crate::oauth::effective_google_cloud_project() {
        Some(proj) if !proj.trim().is_empty() => json!({ "project": proj }),
        _ => json!({}),
    };
    let resp = match http
        .post("https://cloudcode-pa.googleapis.com/v1internal:retrieveUserQuota")
        .timeout(Duration::from_secs(10))
        .bearer_auth(token)
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .await
    {
        Ok(r) => r,
        Err(_) => {
            return json!({ "live": false, "source": Value::Null, "note": "Не удалось запросить квоту Cloud Code" });
        }
    };
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        return json!({ "live": false, "source": Value::Null, "note": format!("Cloud Code вернул HTTP {status}") });
    }
    let Ok(v) = resp.json::<Value>().await else {
        return json!({ "live": false, "source": Value::Null, "note": "Некорректный ответ Cloud Code" });
    };
    let Some(buckets) = v.get("buckets").and_then(Value::as_array) else {
        return json!({ "live": false, "source": Value::Null, "note": "Cloud Code не вернул бакеты квот" });
    };

    let mut gem_win: Option<Value> = None;
    let mut pro_win: Option<Value> = None;
    let mut flash_win: Option<Value> = None;
    let mut cc_claude_win: Option<Value> = None;
    let mut cc_openai_win: Option<Value> = None;
    let mut cc_shared_win: Option<Value> = None;
    for b in buckets {
        let Some(frac) = b.get("remainingFraction").and_then(Value::as_f64) else {
            continue;
        };
        let rem = fraction_remaining_to_pct(frac);
        let reset_at = b.get("resetTime").and_then(Value::as_str).map(str::to_string);
        let win = make_window(rem, reset_at, None, None, Some(86_400));
        let mid = b.get("modelId").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
        match classify_pool_hint(&mid, "gemini") {
            "claude" => pick_stricter_window(&mut cc_claude_win, win),
            "openai" => pick_stricter_window(&mut cc_openai_win, win),
            "shared_other" => pick_stricter_window(&mut cc_shared_win, win),
            _ => {
                pick_stricter_window(&mut gem_win, win.clone());
                if mid.contains("pro") || mid.contains("neon") || mid.contains("ultra") {
                    pick_stricter_window(&mut pro_win, win);
                } else if mid.contains("flash") || mid.contains("hydrogen") || mid.contains("lite") {
                    pick_stricter_window(&mut flash_win, win);
                }
            }
        }
    }

    let mut details: Vec<Value> = Vec::new();
    if let Some(ref pw) = pro_win {
        details.push(json!({ "label": "Gemini Pro", "remaining_pct": pw["remaining_pct"], "reset_in_secs": pw["reset_in_secs"] }));
    }
    if let Some(ref fw) = flash_win {
        details.push(json!({ "label": "Gemini Flash", "remaining_pct": fw["remaining_pct"], "reset_in_secs": fw["reset_in_secs"] }));
    }

    json!({
        "live": gem_win.is_some(),
        "source": if gem_win.is_some() { json!("Cloud Code") } else { Value::Null },
        "five_hour": gem_win,
        "weekly": Value::Null,
        "claude_window": cc_claude_win,
        "openai_window": cc_openai_win,
        "shared_window": cc_shared_win,
        "details": details,
        "note": if gem_win.is_some() { Value::Null } else { json!("Нет активных бакетов Cloud Code") }
    })
}

fn codex_home_dir() -> Option<PathBuf> {
    std::env::var("CODEX_HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".codex")))
}

fn read_codex_usage_url(codex_home: &Path) -> String {
    let default_base = "https://chatgpt.com/backend-api";
    let cfg_path = codex_home.join("config.toml");
    let base = fs::read_to_string(&cfg_path)
        .ok()
        .and_then(|txt| {
            for line in txt.lines() {
                let t = line.trim();
                if t.starts_with('#') {
                    continue;
                }
                if let Some((k, v)) = t.split_once('=') {
                    if k.trim() == "chatgpt_base_url" {
                        let cleaned = v.trim().trim_matches('"').trim_matches('\'').trim_end_matches('/');
                        if cleaned.starts_with("https://") && !cleaned.contains(' ') {
                            return Some(cleaned.to_string());
                        }
                    }
                }
            }
            None
        })
        .unwrap_or_else(|| default_base.to_string());
    if base.ends_with("/backend-api") {
        format!("{base}/wham/usage")
    } else {
        format!("{base}/backend-api/wham/usage")
    }
}

fn parse_codex_window(v: &Value) -> Option<(Value, Option<u64>)> {
    let obj = v.as_object()?;
    let used = obj
        .get("used_percent")
        .or_else(|| obj.get("usedPercent"))
        .and_then(Value::as_f64)?;
    let wsecs = obj
        .get("limit_window_seconds")
        .or_else(|| obj.get("limitWindowSeconds"))
        .and_then(Value::as_u64)
        .or_else(|| obj.get("window_minutes").and_then(Value::as_u64).map(|m| m.saturating_mul(60)));
    let (ra, ri, rt) = extract_reset_from_obj(obj);
    Some((make_window(used_pct_to_remaining(used), ra, ri, rt, wsecs), wsecs))
}

fn assign_codex_windows(rl: &Value, five_h: &mut Option<Value>, weekly: &mut Option<Value>) {
    let p_val = rl.get("primary_window").or_else(|| rl.get("primary"));
    let s_val = rl.get("secondary_window").or_else(|| rl.get("secondary"));
    if let Some((w, ws)) = p_val.and_then(parse_codex_window) {
        if ws.unwrap_or(18_000) >= 2 * 86_400 {
            *weekly = Some(w);
        } else {
            *five_h = Some(w);
        }
    }
    if let Some((w, ws)) = s_val.and_then(parse_codex_window) {
        if ws.unwrap_or(604_800) < 2 * 86_400 && five_h.is_none() {
            *five_h = Some(w);
        } else {
            *weekly = Some(w);
        }
    }
}

fn probe_codex_sessions_fallback(codex_home: &Path) -> Option<Value> {
    let sess_dir = codex_home.join("sessions");
    if !sess_dir.is_dir() {
        return None;
    }
    let mut files: Vec<(SystemTime, PathBuf)> = Vec::new();
    for entry in WalkDir::new(&sess_dir).max_depth(5).into_iter().flatten() {
        let p = entry.path();
        if p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            let mtime = entry.metadata().ok().and_then(|m| m.modified().ok()).unwrap_or(UNIX_EPOCH);
            files.push((mtime, p.to_path_buf()));
        }
    }
    files.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, path) in files.into_iter().take(15) {
        let Ok(mut f) = File::open(&path) else {
            continue;
        };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        let tail_len = len.min(65_536);
        if f.seek(SeekFrom::Start(len.saturating_sub(tail_len))).is_err() {
            continue;
        }
        let mut buf = Vec::with_capacity(tail_len as usize);
        if f.read_to_end(&mut buf).is_err() {
            continue;
        }
        let text = String::from_utf8_lossy(&buf);
        for line in text.lines().rev() {
            if !line.contains("rate_limits") {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let rl_opt = v
                .pointer("/payload/rate_limits")
                .or_else(|| v.pointer("/info/rate_limits"))
                .or_else(|| v.get("rate_limits"));
            if let Some(rl) = rl_opt {
                if rl.is_object() {
                    let mut w5 = None;
                    let mut w7 = None;
                    assign_codex_windows(rl, &mut w5, &mut w7);
                    if w5.is_some() || w7.is_some() {
                        let plan = rl.get("plan_type").and_then(Value::as_str).map(str::to_string);
                        return Some(json!({
                            "live": true,
                            "source": "Codex log",
                            "plan": plan,
                            "five_hour": w5,
                            "weekly": w7,
                            "note": Value::Null
                        }));
                    }
                }
            }
        }
    }
    None
}

async fn probe_codex(http: &Client) -> Value {
    let Some(home) = codex_home_dir() else {
        if let Some(snap) = get_api_header_snapshot("openai") {
            return snap;
        }
        return json!({ "live": false, "source": Value::Null, "note": "Codex CLI не настроен" });
    };
    let auth_path = home.join("auth.json");
    let mut http_note: Option<String> = None;

    if let Ok(raw) = fs::read_to_string(&auth_path) {
        if let Ok(v) = serde_json::from_str::<Value>(&raw) {
            let token = v
                .pointer("/tokens/access_token")
                .or_else(|| v.get("access_token"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let acct_id = v
                .pointer("/tokens/account_id")
                .or_else(|| v.get("account_id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if let Some(tok) = token {
                let url = read_codex_usage_url(&home);
                let mut req = http
                    .get(&url)
                    .timeout(Duration::from_secs(10))
                    .bearer_auth(tok)
                    .header("Accept", "application/json");
                if let Some(aid) = acct_id {
                    req = req.header("ChatGPT-Account-Id", aid);
                }
                match req.send().await {
                    Ok(resp) => {
                        let status = resp.status().as_u16();
                        if (200..300).contains(&status) {
                            if let Ok(body) = resp.json::<Value>().await {
                                let mut w5 = None;
                                let mut w7 = None;
                                if let Some(rl) = body.get("rate_limit") {
                                    assign_codex_windows(rl, &mut w5, &mut w7);
                                }
                                if w5.is_some() || w7.is_some() {
                                    let plan = body.get("plan_type").and_then(Value::as_str).map(str::to_string);
                                    return json!({
                                        "live": true,
                                        "source": "Codex",
                                        "plan": plan,
                                        "five_hour": w5,
                                        "weekly": w7,
                                        "note": Value::Null
                                    });
                                }
                            }
                        } else {
                            http_note = Some(format!("Codex usage HTTP {status}"));
                        }
                    }
                    Err(_) => {
                        http_note = Some("Сеть недоступна для Codex usage".to_string());
                    }
                }
            }
        }
    }

    if let Some(local_snap) = probe_codex_sessions_fallback(&home) {
        return local_snap;
    }
    if let Some(hdr_snap) = get_api_header_snapshot("openai") {
        return hdr_snap;
    }
    json!({
        "live": false,
        "source": Value::Null,
        "note": http_note.unwrap_or_else(|| "Нет активной сессии Codex".to_string())
    })
}

async fn read_claude_oauth_token() -> Option<(String, Option<String>)> {
    let parse_blob = |raw: &str| -> Option<(String, Option<String>)> {
        let v: Value = serde_json::from_str(raw.trim()).ok()?;
        let tok = v
            .pointer("/claudeAiOauth/accessToken")
            .or_else(|| v.pointer("/claudeAiOauth/access_token"))
            .or_else(|| v.get("accessToken"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())?
            .to_string();
        let sub = v
            .pointer("/claudeAiOauth/subscriptionType")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        Some((tok, sub))
    };

    if let Some(home) = dirs::home_dir() {
        for rel in [".claude/.credentials.json", ".claude/credentials.json"] {
            let p = home.join(rel);
            if let Ok(raw) = fs::read_to_string(&p) {
                if let Some(found) = parse_blob(&raw) {
                    return Some(found);
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("security");
        cmd.args(["find-generic-password", "-s", "Claude Code-credentials", "-w"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if let Ok(Ok(out)) = timeout(Duration::from_secs(4), cmd.output()).await {
            if out.status.success() {
                let raw = String::from_utf8_lossy(&out.stdout);
                if let Some(found) = parse_blob(&raw) {
                    return Some(found);
                }
            }
        }
    }

    None
}

async fn probe_claude(http: &Client, force: bool) -> Value {
    let cache = CLAUDE_CACHE.get_or_init(|| Mutex::new(None));
    let prev_cached = { cache.lock().ok().and_then(|g| g.clone()) };
    if !force {
        if let Some((ts, ref val)) = prev_cached {
            if now_ms().saturating_sub(ts) < CLAUDE_CACHE_TTL_MS {
                return val.clone();
            }
        }
    }

    if let Some((token, sub_type)) = read_claude_oauth_token().await {
        let resp = http
            .get("https://api.anthropic.com/api/oauth/usage")
            .timeout(Duration::from_secs(10))
            .bearer_auth(&token)
            .header("anthropic-beta", "oauth-2025-04-20")
            .header("User-Agent", "claude-code/2.1.69")
            .header("Accept", "application/json")
            .send()
            .await;

        match resp {
            Ok(r) => {
                let status = r.status().as_u16();
                if (200..300).contains(&status) {
                    if let Ok(body) = r.json::<Value>().await {
                        let parse_slot = |key: &str, def_sec: u64| -> Option<Value> {
                            let obj = body.get(key)?.as_object()?;
                            let util = obj.get("utilization").and_then(Value::as_f64)?;
                            let (ra, ri, rt) = extract_reset_from_obj(obj);
                            Some(make_window(used_pct_to_remaining(util), ra, ri, rt, Some(def_sec)))
                        };
                        let w5 = parse_slot("five_hour", 18_000);
                        let w7 = parse_slot("seven_day", 604_800);
                        if w5.is_some() || w7.is_some() {
                            let res = json!({
                                "live": true,
                                "source": "Claude OAuth",
                                "plan": sub_type,
                                "five_hour": w5,
                                "weekly": w7,
                                "note": Value::Null
                            });
                            if let Ok(mut g) = cache.lock() {
                                *g = Some((now_ms(), res.clone()));
                            }
                            return res;
                        }
                    }
                } else if status == 429 {
                    if let Some((_, mut prev)) = prev_cached {
                        if prev.get("live").and_then(Value::as_bool) == Some(true) {
                            prev["note"] = json!("Кэш (Claude временно ограничил частоту проверки 429)");
                            return prev;
                        }
                    }
                    let res = json!({
                        "live": false,
                        "source": Value::Null,
                        "note": "Claude временно ограничил проверку квоты (429)"
                    });
                    if let Ok(mut g) = cache.lock() {
                        *g = Some((now_ms(), res.clone()));
                    }
                    return res;
                }
            }
            Err(_) => {
                if let Some((_, prev)) = prev_cached {
                    if prev.get("live").and_then(Value::as_bool) == Some(true) {
                        return prev;
                    }
                }
            }
        }
    }

    if let Some(hdr_snap) = get_api_header_snapshot("anthropic") {
        return hdr_snap;
    }
    json!({
        "live": false,
        "source": Value::Null,
        "note": "Нет активной OAuth-сессии Claude Code"
    })
}

fn push_detail_row(rows: &mut Vec<Value>, label: &str, src: &Value) {
    if src.get("live").and_then(Value::as_bool) != Some(true) {
        return;
    }
    let p5 = src.pointer("/five_hour/remaining_pct").and_then(Value::as_f64);
    let p7 = src.pointer("/weekly/remaining_pct").and_then(Value::as_f64);
    if p5.is_some() || p7.is_some() {
        rows.push(json!({
            "label": label,
            "source": src.get("source").cloned().unwrap_or(Value::Null),
            "five_pct": p5,
            "weekly_pct": p7,
            "is_rpm_tpm": src.get("is_rpm_tpm").and_then(Value::as_bool).unwrap_or(false)
        }));
    }
}

pub async fn fetch_all_quotas(http: &Client, force: bool) -> Value {
    let cache = QUOTA_CACHE.get_or_init(|| Mutex::new(None));
    if !force {
        if let Ok(g) = cache.lock() {
            if let Some((ts, ref val)) = *g {
                if now_ms().saturating_sub(ts) < GLOBAL_CACHE_TTL_MS {
                    return val.clone();
                }
            }
        }
    }

    let h_agy = tokio::spawn(probe_antigravity());
    let h_codex = {
        let c = http.clone();
        tokio::spawn(async move { probe_codex(&c).await })
    };
    let h_claude = {
        let c = http.clone();
        tokio::spawn(async move { probe_claude(&c, force).await })
    };

    let agy = h_agy.await.unwrap_or_else(|_| json!({ "live": false }));
    let codex = h_codex.await.unwrap_or_else(|_| json!({ "live": false }));
    let claude = h_claude.await.unwrap_or_else(|_| json!({ "live": false }));

    let agy_gem_live = agy.pointer("/gemini/live").and_then(Value::as_bool).unwrap_or(false);
    let gem_cc = if agy_gem_live {
        json!({ "live": false, "skipped": true })
    } else {
        probe_gemini_cloudcode(http).await
    };

    let mut gem_details: Vec<Value> = Vec::new();
    let mut gem_pool = if agy_gem_live {
        if let Some(sub) = agy.get("openai") {
            push_detail_row(&mut gem_details, "GPT (внутри Antigravity)", sub);
        }
        if let Some(sub) = agy.get("claude") {
            push_detail_row(&mut gem_details, "Claude (внутри Antigravity)", sub);
        }
        if let Some(sub) = agy.get("shared_other") {
            push_detail_row(&mut gem_details, "Сторонние модели Antigravity", sub);
        }
        json!({
            "live": true,
            "source": agy.pointer("/gemini/source").cloned().unwrap_or(json!("agy /usage")),
            "plan": agy.get("plan").cloned().unwrap_or(Value::Null),
            "five_hour": agy.pointer("/gemini/five_hour").cloned().unwrap_or(Value::Null),
            "weekly": agy.pointer("/gemini/weekly").cloned().unwrap_or(Value::Null),
            "detail_rows": gem_details,
            "note": Value::Null
        })
    } else if gem_cc.get("live").and_then(Value::as_bool).unwrap_or(false) {
        if let Some(arr) = gem_cc.get("details").and_then(Value::as_array) {
            gem_details.extend(arr.iter().cloned());
        }
        for (field, label) in [
            ("openai_window", "GPT (внутри Cloud Code)"),
            ("claude_window", "Claude (внутри Cloud Code)"),
            ("shared_window", "Сторонние модели Cloud Code"),
        ] {
            if let Some(w) = gem_cc.get(field).filter(|v| v.is_object()) {
                gem_details.push(json!({
                    "label": label,
                    "remaining_pct": w.get("remaining_pct").cloned().unwrap_or(Value::Null),
                    "reset_in_secs": w.get("reset_in_secs").cloned().unwrap_or(Value::Null)
                }));
            }
        }
        json!({
            "live": true,
            "source": "Cloud Code",
            "plan": Value::Null,
            "five_hour": gem_cc.get("five_hour").cloned().unwrap_or(Value::Null),
            "weekly": gem_cc.get("weekly").cloned().unwrap_or(Value::Null),
            "detail_rows": gem_details,
            "note": Value::Null
        })
    } else {
        let note = if agy.get("installed").and_then(Value::as_bool).unwrap_or(false) {
            agy.get("note").cloned().unwrap_or(Value::Null)
        } else {
            gem_cc.get("note").cloned().unwrap_or(Value::Null)
        };
        json!({
            "live": false,
            "source": Value::Null,
            "plan": Value::Null,
            "five_hour": Value::Null,
            "weekly": Value::Null,
            "detail_rows": [],
            "note": note
        })
    };

    // Независимые пулы ChatGPT (OpenAI / Codex) и Claude (Anthropic):
    // никогда не объединяются между собой и не подмешивают квоты Antigravity.
    let build_independent_pool = |raw: &Value, default_source: &str| -> Value {
        if raw.get("live").and_then(Value::as_bool).unwrap_or(false) {
            json!({
                "live": true,
                "source": raw.get("source").cloned().unwrap_or_else(|| json!(default_source)),
                "plan": raw.get("plan").cloned().unwrap_or(Value::Null),
                "five_hour": raw.get("five_hour").cloned().unwrap_or(Value::Null),
                "weekly": raw.get("weekly").cloned().unwrap_or(Value::Null),
                "is_rpm_tpm": raw.get("is_rpm_tpm").and_then(Value::as_bool).unwrap_or(false),
                "detail_rows": [],
                "note": raw.get("note").cloned().unwrap_or(Value::Null)
            })
        } else {
            let note = raw
                .get("note")
                .filter(|v| v.is_string() && !v.as_str().unwrap_or("").contains("Нет активной"))
                .cloned()
                .unwrap_or(Value::Null);
            json!({
                "live": false,
                "source": Value::Null,
                "plan": raw.get("plan").cloned().unwrap_or(Value::Null),
                "five_hour": Value::Null,
                "weekly": Value::Null,
                "detail_rows": [],
                "note": note
            })
        }
    };

    let mut openai_pool = build_independent_pool(&codex, "Codex");
    let mut claude_pool = build_independent_pool(&claude, "Claude OAuth");
    enrich_pool_status(&mut gem_pool);
    enrich_pool_status(&mut openai_pool);
    enrich_pool_status(&mut claude_pool);

    let any_live = gem_pool.get("live").and_then(Value::as_bool).unwrap_or(false)
        || openai_pool.get("live").and_then(Value::as_bool).unwrap_or(false)
        || claude_pool.get("live").and_then(Value::as_bool).unwrap_or(false);

    let result = json!({
        "fetched_at_ms": now_ms(),
        "any_live": any_live,
        "pools": {
            "gemini": gem_pool,
            "openai": openai_pool,
            "claude": claude_pool
        },
        "provider_statuses": {
            "gemini": summarize_provider_quota(&gem_pool),
            "openai": summarize_provider_quota(&openai_pool),
            "anthropic": summarize_provider_quota(&claude_pool)
        },
        "providers": {
            "antigravity": agy,
            "gemini_cli": gem_cc,
            "openai": codex,
            "anthropic": claude
        }
    });

    if let Ok(mut g) = cache.lock() {
        *g = Some((now_ms(), result.clone()));
    }
    result
}

/// Добавляет явный статус квоты (`complete`, `partial`, `rate_limited`, `model_exhausted`,
/// `account_exhausted`, `unavailable`, `unknown`), чтобы неполные данные (`partial`)
/// никогда не трактовались как исчерпанная квота.
fn enrich_pool_status(pool: &mut Value) {
    let Some(obj) = pool.as_object_mut() else {
        return;
    };
    let live = obj.get("live").and_then(Value::as_bool).unwrap_or(false);
    let is_rpm = obj.get("is_rpm_tpm").and_then(Value::as_bool).unwrap_or(false);
    let p5 = obj.get("five_hour").and_then(|w| w.get("remaining_pct")).and_then(Value::as_f64);
    let pw = obj.get("weekly").and_then(|w| w.get("remaining_pct")).and_then(Value::as_f64);
    let note_str = obj.get("note").and_then(Value::as_str).unwrap_or("").to_string();
    let note_low = note_str.to_ascii_lowercase();
    let model_zero = obj
        .get("detail_rows")
        .and_then(Value::as_array)
        .is_some_and(|rows| {
            rows.iter().any(|r| {
                r.get("remaining_pct").and_then(Value::as_f64).is_some_and(|x| x <= 0.0)
                    || r.get("five_pct").and_then(Value::as_f64).is_some_and(|x| x <= 0.0)
            })
        });

    let (status, is_partial, account_state, model_state, rate_state, availability_state, status_note) = if live {
        if is_rpm && (p5.is_some_and(|x| x <= 0.0) || pw.is_some_and(|x| x <= 0.0)) {
            ("rate_limited", p5.is_none() || pw.is_none(), "unknown", "ok", "limited", "available", "Временное ограничение частоты RPM/TPM.")
        } else if !is_rpm && (p5.is_some_and(|x| x <= 0.0) || pw.is_some_and(|x| x <= 0.0)) {
            ("account_exhausted", false, "exhausted", "limited", "ok", "available", "Общее окно квоты аккаунта исчерпано до сброса.")
        } else if model_zero {
            ("model_exhausted", p5.is_none() || pw.is_none(), "ok", "exhausted", "ok", "available", "Ограничена отдельная модель; общая квота аккаунта доступна.")
        } else if p5.is_none() || pw.is_none() || is_rpm || note_low.contains("partial") || note_low.contains("неполн") {
            let acc_st = if is_rpm { "unknown" } else { "partial" };
            let rt_st = if is_rpm { "ok" } else { "unknown" };
            ("partial", true, acc_st, "unknown", rt_st, "available", "Провайдер вернул только часть метрик; это не означает исчерпание квоты.")
        } else {
            ("complete", false, "ok", "ok", "ok", "available", "Получены полные данные по окнам квоты.")
        }
    } else if !note_str.is_empty()
        && !note_low.contains("нет активн")
        && (note_low.contains("недоступ")
            || note_low.contains("ошибк")
            || note_low.contains("сеть")
            || note_low.contains("timeout")
            || note_low.contains("таймаут")
            || note_low.contains("unavailable"))
    {
        ("unavailable", false, "unknown", "unknown", "unknown", "unavailable", "Не удалось получить квоту от провайдера (возможен временный сбой).")
    } else {
        ("unknown", false, "unknown", "unknown", "unknown", "unknown", "Провайдер не предоставляет точный остаток квоты через API.")
    };

    obj.insert("quota_status".to_string(), json!(status));
    obj.insert("is_partial".to_string(), json!(is_partial));
    obj.insert("account_state".to_string(), json!(account_state));
    obj.insert("model_state".to_string(), json!(model_state));
    obj.insert("rate_state".to_string(), json!(rate_state));
    obj.insert("availability_state".to_string(), json!(availability_state));
    obj.insert("status_note".to_string(), json!(status_note));
}

fn summarize_provider_quota(pool: &Value) -> Value {
    json!({
        "live": pool.get("live").and_then(Value::as_bool).unwrap_or(false),
        "quota_status": pool.get("quota_status").cloned().unwrap_or(json!("unknown")),
        "is_partial": pool.get("is_partial").and_then(Value::as_bool).unwrap_or(false),
        "status_note": pool.get("status_note").cloned().unwrap_or(Value::Null),
        "source": pool.get("source").cloned().unwrap_or(Value::Null),
        "five_pct": pool.pointer("/five_hour/remaining_pct").cloned().unwrap_or(Value::Null),
        "weekly_pct": pool.pointer("/weekly/remaining_pct").cloned().unwrap_or(Value::Null)
    })
}



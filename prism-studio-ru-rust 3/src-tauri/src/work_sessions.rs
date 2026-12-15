// Безопасное чтение и удаление локальных историй рабочих агентов (строго в каталогах сессий, без токенов и кук).
// Поддерживаются:
//   - Google Antigravity (CLI, App, IDE): ~/.gemini/antigravity*/brain/<id>/.system_generated/logs/transcript.jsonl
//     (+ резервное чтение Markdown-заметок в brain/<id>/*.md для старых папок IDE без transcript.jsonl)
//   - OpenAI Codex (CLI / Desktop): $CODEX_HOME/sessions/**/rollout-*.jsonl (по умолчанию ~/.codex/sessions)
//   - Anthropic Claude Code: $CLAUDE_CONFIG_DIR/projects/**/*.jsonl (по умолчанию ~/.claude/projects)

use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use walkdir::WalkDir;

const DEFAULT_LIST_LIMIT: usize = 80;
const MAX_LIST_LIMIT: usize = 200;
const MAX_CANDIDATES_PER_SOURCE: usize = 240;
const HEADER_SCAN_MAX_BYTES: usize = 2 * 1024 * 1024;
const HEADER_SCAN_MAX_LINES: usize = 520;
const MAX_READ_BYTES: u64 = 16 * 1024 * 1024;
const MAX_FULL_BACKFILL_BYTES: u64 = 24 * 1024 * 1024;
const MAX_ARTIFACT_BYTES: usize = 24 * 1024;
const DEFAULT_MAX_MESSAGES: usize = 120;
const MAX_MESSAGES_CAP: usize = 200;
const MAX_MSG_CHARS: usize = 32_000;
const MAX_THOUGHT_CHARS: usize = 16_000;
const MAX_TITLE_CHARS: usize = 84;
const MAX_STEP_LABELS: usize = 24;

struct Candidate {
    source: &'static str,
    origin: &'static str,
    kind: &'static str,
    session_id: String,
    path: PathBuf,
    dir: PathBuf,
    updated_ms: u64,
    size_bytes: u64,
    priority: u8,
}

struct ParsedHeader {
    session_id: String,
    title: String,
    cwd: Option<String>,
    model: Option<String>,
    origin: &'static str,
}

struct ParsedMessage {
    role: &'static str,
    text: String,
    thought: String,
    steps: Vec<String>,
    model: Option<String>,
    time: String,
}

fn mtime_ms_of(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

fn is_safe_session_id(s: &str) -> bool {
    if s.is_empty() || s.len() > 160 || s.contains("..") {
        return false;
    }
    s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (count, ch) in input.chars().enumerate() {
        if count >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn collapse_ws(input: &str) -> String {
    input.split_whitespace().collect::<Vec<&str>>().join(" ")
}

fn extract_tag_inner(input: &str, open: &str, close: &str) -> Option<String> {
    let start = input.find(open)?;
    let after_open = start + open.len();
    let rest = &input[after_open..];
    let inner = match rest.find(close) {
        Some(rel_end) => &rest[..rel_end],
        None => rest,
    };
    let trimmed = inner.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn strip_tag_block(input: &str, open: &str, close: &str) -> String {
    let mut out = input.to_string();
    let mut guard = 0usize;
    while guard < 32 {
        guard += 1;
        let start = match out.find(open) {
            Some(i) => i,
            None => break,
        };
        let after_open = start + open.len();
        let rest = &out[after_open..];
        if let Some(rel_end) = rest.find(close) {
            let end = after_open + rel_end + close.len();
            let mut next = String::with_capacity(out.len().saturating_sub(end - start) + 1);
            next.push_str(&out[..start]);
            next.push('\n');
            next.push_str(&out[end..]);
            out = next;
        } else {
            out.truncate(start);
            break;
        }
    }
    out
}

fn clean_user_prompt(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    if s.is_empty() {
        return String::new();
    }
    if let Some(inner) = extract_tag_inner(&s, "<USER_REQUEST>", "</USER_REQUEST>") {
        s = inner;
    } else if let Some(inner) = extract_tag_inner(&s, "<user_query>", "</user_query>") {
        s = inner;
    }
    let blocks: [(&str, &str); 11] = [
        ("<ADDITIONAL_METADATA>", "</ADDITIONAL_METADATA>"),
        ("<USER_SETTINGS_CHANGE>", "</USER_SETTINGS_CHANGE>"),
        ("<SYSTEM_MESSAGE>", "</SYSTEM_MESSAGE>"),
        ("<EPHEMERAL_MESSAGE>", "</EPHEMERAL_MESSAGE>"),
        ("<environment_context>", "</environment_context>"),
        ("<INSTRUCTIONS>", "</INSTRUCTIONS>"),
        ("<permissions instructions>", "</permissions instructions>"),
        ("<collaboration_mode>", "</collaboration_mode>"),
        ("<system-reminder>", "</system-reminder>"),
        ("<local-command-caveat>", "</local-command-caveat>"),
        ("<local-command-stdout>", "</local-command-stdout>"),
    ];
    for &(open, close) in blocks.iter() {
        if s.contains(open) {
            s = strip_tag_block(&s, open, close);
        }
    }
    if s.contains("<command-name>") && s.contains("<command-message>") {
        s = strip_tag_block(&s, "<command-name>", "</command-name>");
        s = strip_tag_block(&s, "<command-message>", "</command-message>");
    }
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let low = trimmed.to_ascii_lowercase();
    if low.starts_with("# agents.md")
        || low.starts_with("agents.md instructions")
        || low.starts_with("<turn_aborted")
        || low.starts_with("caveat: the messages below were generated by the user while running local commands")
    {
        return String::new();
    }
    trimmed.to_string()
}

fn is_noise_probe_title(title: &str) -> bool {
    let norm = collapse_ws(title).to_ascii_lowercase();
    norm.is_empty()
        || norm == "ok"
        || norm == "reply with ok"
        || norm == "reply with ok."
        || norm == "/usage"
        || norm == "/status"
        || norm == "ping"
        || norm == "ответь одним словом ok"
        || norm == "ответь ok"
}

fn extract_hhmm(iso: Option<&str>) -> String {
    let s = match iso {
        Some(v) => v.trim(),
        None => return String::new(),
    };
    let pos = match s.find('T') {
        Some(i) => i,
        None => return String::new(),
    };
    let rest = &s[pos + 1..];
    let bytes = rest.as_bytes();
    if bytes.len() >= 5
        && bytes[0].is_ascii_digit()
        && bytes[1].is_ascii_digit()
        && bytes[2] == b':'
        && bytes[3].is_ascii_digit()
        && bytes[4].is_ascii_digit()
    {
        return rest[0..5].to_string();
    }
    String::new()
}

fn project_basename(cwd: Option<&str>) -> Option<String> {
    let raw = cwd?.trim();
    if raw.is_empty() {
        return None;
    }
    let p = Path::new(raw);
    let name = p.file_name()?.to_string_lossy().trim().to_string();
    if name.is_empty() || name == "/" {
        None
    } else {
        Some(truncate_chars(&name, 48))
    }
}

fn codex_root() -> Option<PathBuf> {
    if let Some(val) = env::var_os("CODEX_HOME") {
        let s = val.to_string_lossy().trim().to_string();
        if !s.is_empty() {
            return Some(PathBuf::from(s));
        }
    }
    dirs::home_dir().map(|h| h.join(".codex"))
}

fn claude_root() -> Option<PathBuf> {
    if let Some(val) = env::var_os("CLAUDE_CONFIG_DIR") {
        let s = val.to_string_lossy().trim().to_string();
        if !s.is_empty() {
            return Some(PathBuf::from(s));
        }
    }
    dirs::home_dir().map(|h| h.join(".claude"))
}

fn antigravity_brain_roots() -> Vec<(&'static str, u8, PathBuf)> {
    let mut bases: Vec<PathBuf> = Vec::new();
    if let Some(gh) = crate::oauth::gemini_home_dir() {
        bases.push(gh);
    }
    if let Some(home) = dirs::home_dir() {
        let def = home.join(".gemini");
        if !bases.iter().any(|b| b == &def) {
            bases.push(def);
        }
    }
    let variants: [(&'static str, &'static str, u8); 4] = [
        ("antigravity-cli", "agy-cli", 3),
        ("antigravity", "agy-app", 2),
        ("antigravity-desktop", "agy-app", 2),
        ("antigravity-ide", "agy-ide", 1),
    ];
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut out: Vec<(&'static str, u8, PathBuf)> = Vec::new();
    for base in bases {
        for &(folder, origin, prio) in variants.iter() {
            let brain = base.join(folder).join("brain");
            if !brain.is_dir() {
                continue;
            }
            let key = fs::canonicalize(&brain).unwrap_or_else(|_| brain.clone());
            if seen.insert(key) {
                out.push((origin, prio, brain));
            }
        }
    }
    out
}

fn upsert_candidate(map: &mut HashMap<String, Candidate>, cand: Candidate) {
    let replace = match map.get(&cand.session_id) {
        None => true,
        Some(prev) => {
            if cand.updated_ms != prev.updated_ms {
                cand.updated_ms > prev.updated_ms
            } else {
                cand.priority > prev.priority
            }
        }
    };
    if replace {
        map.insert(cand.session_id.clone(), cand);
    }
}

fn find_antigravity_artifact_file(dir: &Path) -> Option<(PathBuf, u64, u64)> {
    let names: [&str; 4] = [
        "task.md",
        "implementation_plan.md",
        "walkthrough.md",
        "proposal.md",
    ];
    let mut best: Option<(PathBuf, u64, u64)> = None;
    for &name in names.iter() {
        let p = dir.join(name);
        let meta = match fs::symlink_metadata(&p) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() || !meta.is_file() || meta.len() == 0 {
            continue;
        }
        let mt = mtime_ms_of(&meta);
        let take = match best {
            None => true,
            Some((_, prev_mt, _)) => mt > prev_mt,
        };
        if take {
            best = Some((p, mt, meta.len()));
        }
    }
    best
}

fn discover_antigravity_candidates() -> Vec<Candidate> {
    let mut by_id: HashMap<String, Candidate> = HashMap::new();
    for (origin, base_prio, brain) in antigravity_brain_roots() {
        let entries = match fs::read_dir(&brain) {
            Ok(rd) => rd,
            Err(_) => continue,
        };
        for entry_res in entries {
            let entry = match entry_res {
                Ok(e) => e,
                Err(_) => continue,
            };
            let ft = match entry.file_type() {
                Ok(f) => f,
                Err(_) => continue,
            };
            if ft.is_symlink() || !ft.is_dir() {
                continue;
            }
            let sid = entry.file_name().to_string_lossy().to_string();
            if !is_safe_session_id(&sid) {
                continue;
            }
            let dir = entry.path();
            let logs_dir = dir.join(".system_generated").join("logs");
            let primary = logs_dir.join("transcript.jsonl");
            let fallback_full = logs_dir.join("transcript_full.jsonl");
            let chosen_log = if primary.is_file() {
                Some(primary)
            } else if fallback_full.is_file() {
                Some(fallback_full)
            } else {
                None
            };
            if let Some(log_path) = chosen_log {
                let meta = match fs::symlink_metadata(&log_path) {
                    Ok(m) => m,
                    Err(_) => continue,
                };
                if meta.file_type().is_symlink() || !meta.is_file() || meta.len() == 0 {
                    continue;
                }
                upsert_candidate(
                    &mut by_id,
                    Candidate {
                        source: "antigravity",
                        origin,
                        kind: "transcript",
                        session_id: sid,
                        path: log_path,
                        dir,
                        updated_ms: mtime_ms_of(&meta),
                        size_bytes: meta.len(),
                        priority: 10 + base_prio,
                    },
                );
            } else if let Some((art_path, mt, sz)) = find_antigravity_artifact_file(&dir) {
                upsert_candidate(
                    &mut by_id,
                    Candidate {
                        source: "antigravity",
                        origin,
                        kind: "artifacts",
                        session_id: sid,
                        path: art_path,
                        dir,
                        updated_ms: mt,
                        size_bytes: sz,
                        priority: base_prio,
                    },
                );
            }
        }
    }
    let mut list: Vec<Candidate> = by_id.into_values().collect();
    list.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms));
    list.truncate(MAX_CANDIDATES_PER_SOURCE);
    list
}

fn stem_codex_session_id(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_string_lossy().to_string();
    let trimmed = stem.strip_prefix("rollout-").unwrap_or(&stem).to_string();
    if is_safe_session_id(&trimmed) {
        Some(trimmed)
    } else if is_safe_session_id(&stem) {
        Some(stem)
    } else {
        None
    }
}

fn discover_codex_candidates() -> Vec<Candidate> {
    let root = match codex_root() {
        Some(r) => r,
        None => return Vec::new(),
    };
    let sess_dir = root.join("sessions");
    if !sess_dir.is_dir() {
        return Vec::new();
    }
    let mut by_id: HashMap<String, Candidate> = HashMap::new();
    for entry in WalkDir::new(&sess_dir)
        .max_depth(5)
        .follow_links(false)
        .into_iter()
        .flatten()
    {
        if entry.file_type().is_symlink() || !entry.file_type().is_file() {
            continue;
        }
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.len() == 0 {
            continue;
        }
        let sid = match stem_codex_session_id(p) {
            Some(s) => s,
            None => continue,
        };
        let parent = p
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| sess_dir.clone());
        upsert_candidate(
            &mut by_id,
            Candidate {
                source: "codex",
                origin: "codex-cli",
                kind: "transcript",
                session_id: sid,
                path: p.to_path_buf(),
                dir: parent,
                updated_ms: mtime_ms_of(&meta),
                size_bytes: meta.len(),
                priority: 5,
            },
        );
    }
    let mut list: Vec<Candidate> = by_id.into_values().collect();
    list.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms));
    list.truncate(MAX_CANDIDATES_PER_SOURCE);
    list
}

fn discover_claude_candidates() -> Vec<Candidate> {
    let root = match claude_root() {
        Some(r) => r,
        None => return Vec::new(),
    };
    let proj_dir = root.join("projects");
    if !proj_dir.is_dir() {
        return Vec::new();
    }
    let mut by_id: HashMap<String, Candidate> = HashMap::new();
    for entry in WalkDir::new(&proj_dir)
        .max_depth(4)
        .follow_links(false)
        .into_iter()
        .flatten()
    {
        if entry.file_type().is_symlink() || !entry.file_type().is_file() {
            continue;
        }
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let fname = match p.file_name().and_then(|n| n.to_str()) {
            Some(n) => n,
            None => continue,
        };
        if fname.starts_with("agent-") {
            continue;
        }
        let sid = match p.file_stem().and_then(|s| s.to_str()) {
            Some(s) if is_safe_session_id(s) => s.to_string(),
            _ => continue,
        };
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.len() == 0 {
            continue;
        }
        let parent = p
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| proj_dir.clone());
        upsert_candidate(
            &mut by_id,
            Candidate {
                source: "claude",
                origin: "claude-code",
                kind: "transcript",
                session_id: sid,
                path: p.to_path_buf(),
                dir: parent,
                updated_ms: mtime_ms_of(&meta),
                size_bytes: meta.len(),
                priority: 5,
            },
        );
    }
    let mut list: Vec<Candidate> = by_id.into_values().collect();
    list.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms));
    list.truncate(MAX_CANDIDATES_PER_SOURCE);
    list
}

fn flatten_text_parts(val: &Value, allow_types: &[&str]) -> String {
    if let Some(s) = val.as_str() {
        return s.to_string();
    }
    let arr = match val.as_array() {
        Some(a) => a,
        None => return String::new(),
    };
    let mut parts: Vec<String> = Vec::new();
    for item in arr {
        if let Some(s) = item.as_str() {
            if !s.trim().is_empty() {
                parts.push(s.to_string());
            }
            continue;
        }
        let obj = match item.as_object() {
            Some(o) => o,
            None => continue,
        };
        let ptype = obj.get("type").and_then(Value::as_str);
        let allowed = match ptype {
            None => true,
            Some(t) => allow_types.iter().any(|&a| a == t),
        };
        if !allowed {
            continue;
        }
        if let Some(txt) = obj.get("text").and_then(Value::as_str) {
            if !txt.trim().is_empty() {
                parts.push(txt.to_string());
            }
        }
    }
    parts.join("\n")
}

fn read_prefix_lines(path: &Path) -> Vec<String> {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(_) => return Vec::new(),
    };
    let mut reader = BufReader::new(file);
    let mut out: Vec<String> = Vec::new();
    let mut total_bytes = 0usize;
    let mut buf: Vec<u8> = Vec::new();
    while out.len() < HEADER_SCAN_MAX_LINES && total_bytes < HEADER_SCAN_MAX_BYTES {
        buf.clear();
        let n = match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => break,
        };
        total_bytes = total_bytes.saturating_add(n);
        let line = String::from_utf8_lossy(&buf).trim().to_string();
        if !line.is_empty() {
            out.push(line);
        }
    }
    out
}

fn read_tail_lines(path: &Path, max_bytes: u64) -> Vec<String> {
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(_) => return Vec::new(),
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut skipped_partial = false;
    if len > max_bytes && file.seek(SeekFrom::Start(len - max_bytes)).is_ok() {
        skipped_partial = true;
    }
    let mut reader = BufReader::new(file);
    let mut buf: Vec<u8> = Vec::new();
    if skipped_partial {
        let _ = reader.read_until(b'\n', &mut buf);
    }
    let mut out: Vec<String> = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {
                if buf.len() > 4 * 1024 * 1024 {
                    continue;
                }
                let line = String::from_utf8_lossy(&buf).trim().to_string();
                if !line.is_empty() {
                    out.push(line);
                }
            }
            Err(_) => break,
        }
    }
    out
}

fn parse_antigravity_header(cand: &Candidate) -> Option<ParsedHeader> {
    if cand.kind == "artifacts" {
        let mut title = String::new();
        let meta_name = format!(
            "{}.metadata.json",
            cand.path.file_name()?.to_string_lossy()
        );
        let meta_path = cand.dir.join(meta_name);
        if let Ok(raw_meta) = fs::read_to_string(&meta_path) {
            if let Ok(v) = serde_json::from_str::<Value>(&raw_meta) {
                let keys: [&str; 4] = ["summary", "title", "Summary", "Title"];
                for &key in keys.iter() {
                    if let Some(s) = v.get(key).and_then(Value::as_str) {
                        let c = collapse_ws(s);
                        if !c.is_empty() {
                            title = c;
                            break;
                        }
                    }
                }
            }
        }
        if title.is_empty() {
            if let Ok(raw) = fs::read_to_string(&cand.path) {
                for ln in raw.lines().take(25) {
                    let t = ln.trim().trim_start_matches('#').trim();
                    if !t.is_empty() && !t.starts_with("---") {
                        title = collapse_ws(t);
                        break;
                    }
                }
            }
        }
        if title.is_empty() {
            title = format!("Antigravity · {}", truncate_chars(&cand.session_id, 12));
        }
        return Some(ParsedHeader {
            session_id: cand.session_id.clone(),
            title: truncate_chars(&crate::oauth::redact_secrets(&title), MAX_TITLE_CHARS),
            cwd: None,
            model: None,
            origin: cand.origin,
        });
    }

    let mut title = String::new();
    let mut model: Option<String> = None;
    for line in read_prefix_lines(&cand.path) {
        let v: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let rtype = v.get("type").and_then(Value::as_str).unwrap_or("");
        if title.is_empty() && rtype == "USER_INPUT" {
            if let Some(content) = v.get("content").and_then(Value::as_str) {
                let cleaned = clean_user_prompt(content);
                if !cleaned.is_empty() && !is_noise_probe_title(&cleaned) {
                    title = collapse_ws(&cleaned);
                }
            }
        } else if model.is_none() && rtype == "PLANNER_RESPONSE" {
            if let Some(m) = v.get("model").and_then(Value::as_str) {
                let mt = m.trim();
                if !mt.is_empty() {
                    model = Some(mt.to_string());
                }
            }
        }
        if !title.is_empty() && model.is_some() {
            break;
        }
    }
    if is_noise_probe_title(&title) {
        return None;
    }
    Some(ParsedHeader {
        session_id: cand.session_id.clone(),
        title: truncate_chars(&crate::oauth::redact_secrets(&title), MAX_TITLE_CHARS),
        cwd: None,
        model,
        origin: cand.origin,
    })
}

fn parse_codex_header(cand: &Candidate) -> Option<ParsedHeader> {
    let mut title = String::new();
    let mut cwd: Option<String> = None;
    let mut model: Option<String> = None;
    let mut origin = cand.origin;
    let mut sid = cand.session_id.clone();

    for line in read_prefix_lines(&cand.path) {
        let v: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let rtype = v.get("type").and_then(Value::as_str).unwrap_or("");
        let payload = match v.get("payload") {
            Some(p) => p,
            None => continue,
        };
        match rtype {
            "session_meta" => {
                if let Some(id_s) = payload.get("id").and_then(Value::as_str) {
                    if is_safe_session_id(id_s) {
                        sid = id_s.to_string();
                    }
                }
                if cwd.is_none() {
                    if let Some(c) = payload.get("cwd").and_then(Value::as_str) {
                        let ct = c.trim();
                        if !ct.is_empty() {
                            cwd = Some(ct.to_string());
                        }
                    }
                }
                if let Some(orig) = payload.get("originator").and_then(Value::as_str) {
                    if orig.to_ascii_lowercase().contains("desktop") {
                        origin = "codex-desktop";
                    }
                }
                if model.is_none() {
                    if let Some(m) = payload.get("model").and_then(Value::as_str) {
                        let mt = m.trim();
                        if !mt.is_empty() {
                            model = Some(mt.to_string());
                        }
                    }
                }
            }
            "turn_context" => {
                if model.is_none() {
                    if let Some(m) = payload.get("model").and_then(Value::as_str) {
                        let mt = m.trim();
                        if !mt.is_empty() {
                            model = Some(mt.to_string());
                        }
                    }
                }
                if cwd.is_none() {
                    if let Some(c) = payload.get("cwd").and_then(Value::as_str) {
                        let ct = c.trim();
                        if !ct.is_empty() {
                            cwd = Some(ct.to_string());
                        }
                    }
                }
            }
            "event_msg" if title.is_empty() => {
                let ptype = payload.get("type").and_then(Value::as_str).unwrap_or("");
                let raw = if ptype == "user_message" {
                    payload
                        .get("message")
                        .or_else(|| payload.get("text"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                } else if ptype == "item_completed" {
                    let it = payload
                        .pointer("/item/type")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if it == "UserMessage" {
                        payload
                            .pointer("/item/content")
                            .map(|cv| flatten_text_parts(cv, &["input_text", "text"]))
                            .or_else(|| {
                                payload
                                    .pointer("/item/text")
                                    .and_then(Value::as_str)
                                    .map(str::to_string)
                            })
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(r) = raw {
                    let cleaned = clean_user_prompt(&r);
                    if !cleaned.is_empty() && !is_noise_probe_title(&cleaned) {
                        title = collapse_ws(&cleaned);
                    }
                }
            }
            "response_item" if title.is_empty() => {
                let ptype = payload.get("type").and_then(Value::as_str).unwrap_or("");
                let role = payload.get("role").and_then(Value::as_str).unwrap_or("");
                if ptype == "message" && role == "user" {
                    if let Some(cv) = payload.get("content") {
                        let flat = flatten_text_parts(cv, &["input_text", "text"]);
                        let cleaned = clean_user_prompt(&flat);
                        if !cleaned.is_empty() && !is_noise_probe_title(&cleaned) {
                            title = collapse_ws(&cleaned);
                        }
                    }
                }
            }
            _ => {}
        }
        if !title.is_empty() && cwd.is_some() && model.is_some() {
            break;
        }
    }
    if is_noise_probe_title(&title) {
        return None;
    }
    Some(ParsedHeader {
        session_id: sid,
        title: truncate_chars(&crate::oauth::redact_secrets(&title), MAX_TITLE_CHARS),
        cwd,
        model,
        origin,
    })
}

fn parse_claude_header(cand: &Candidate) -> Option<ParsedHeader> {
    let mut summary_title = String::new();
    let mut first_user = String::new();
    let mut cwd: Option<String> = None;
    let mut model: Option<String> = None;

    for line in read_prefix_lines(&cand.path) {
        let v: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if v.get("isSidechain").and_then(Value::as_bool) == Some(true)
            || v.get("isMeta").and_then(Value::as_bool) == Some(true)
        {
            continue;
        }
        if cwd.is_none() {
            if let Some(c) = v.get("cwd").and_then(Value::as_str) {
                let ct = c.trim();
                if !ct.is_empty() {
                    cwd = Some(ct.to_string());
                }
            }
        }
        let rtype = v.get("type").and_then(Value::as_str).unwrap_or("");
        match rtype {
            "summary" if summary_title.is_empty() => {
                if let Some(s) = v.get("summary").and_then(Value::as_str) {
                    let c = collapse_ws(s);
                    if !c.is_empty() {
                        summary_title = c;
                    }
                }
            }
            "user" if first_user.is_empty() => {
                if let Some(cv) = v.pointer("/message/content") {
                    let flat = flatten_text_parts(cv, &["text", "input_text"]);
                    let cleaned = clean_user_prompt(&flat);
                    if !cleaned.is_empty() && !is_noise_probe_title(&cleaned) {
                        first_user = collapse_ws(&cleaned);
                    }
                }
            }
            "assistant" if model.is_none() => {
                if let Some(m) = v.pointer("/message/model").and_then(Value::as_str) {
                    let mt = m.trim();
                    if !mt.is_empty() {
                        model = Some(mt.to_string());
                    }
                }
            }
            _ => {}
        }
        if !summary_title.is_empty() && cwd.is_some() && model.is_some() {
            break;
        }
    }
    let chosen = if !summary_title.is_empty() {
        summary_title
    } else {
        first_user
    };
    if is_noise_probe_title(&chosen) {
        return None;
    }
    Some(ParsedHeader {
        session_id: cand.session_id.clone(),
        title: truncate_chars(&crate::oauth::redact_secrets(&chosen), MAX_TITLE_CHARS),
        cwd,
        model,
        origin: "claude-code",
    })
}

fn load_antigravity_full_map(
    dir: &Path,
    wanted: &HashSet<i64>,
) -> HashMap<i64, (Option<String>, Option<String>)> {
    let mut map: HashMap<i64, (Option<String>, Option<String>)> = HashMap::new();
    if wanted.is_empty() {
        return map;
    }
    let full_path = dir
        .join(".system_generated")
        .join("logs")
        .join("transcript_full.jsonl");
    let meta = match fs::symlink_metadata(&full_path) {
        Ok(m) => m,
        Err(_) => return map,
    };
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_FULL_BACKFILL_BYTES {
        return map;
    }
    for line in read_tail_lines(&full_path, MAX_FULL_BACKFILL_BYTES) {
        let v: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let idx = match v.get("step_index").and_then(Value::as_i64) {
            Some(i) if wanted.contains(&i) => i,
            _ => continue,
        };
        let content = v.get("content").and_then(Value::as_str).map(str::to_string);
        let thinking = v
            .get("thinking")
            .and_then(Value::as_str)
            .map(str::to_string);
        map.insert(idx, (content, thinking));
    }
    map
}

fn read_antigravity_messages(
    cand: &Candidate,
) -> (Vec<ParsedMessage>, Option<String>, Option<String>) {
    if cand.kind == "artifacts" {
        let files: [(&str, &str); 4] = [
            ("task.md", "План задач (task.md)"),
            (
                "implementation_plan.md",
                "План реализации (implementation_plan.md)",
            ),
            ("walkthrough.md", "Итог работы (walkthrough.md)"),
            ("proposal.md", "Предложение (proposal.md)"),
        ];
        let mut msgs: Vec<ParsedMessage> = Vec::new();
        for &(fname, label) in files.iter() {
            let p = cand.dir.join(fname);
            let meta = match fs::symlink_metadata(&p) {
                Ok(m) => m,
                Err(_) => continue,
            };
            if meta.file_type().is_symlink() || !meta.is_file() || meta.len() == 0 {
                continue;
            }
            let raw = match fs::read(&p) {
                Ok(b) => b,
                Err(_) => continue,
            };
            let slice_len = raw.len().min(MAX_ARTIFACT_BYTES);
            let txt = String::from_utf8_lossy(&raw[..slice_len])
                .trim()
                .to_string();
            if txt.is_empty() {
                continue;
            }
            let body = format!("### {}\n\n{}", label, txt);
            msgs.push(ParsedMessage {
                role: "assistant",
                text: body,
                thought: String::new(),
                steps: Vec::new(),
                model: Some("Antigravity IDE".to_string()),
                time: String::new(),
            });
        }
        return (msgs, None, Some("Antigravity IDE".to_string()));
    }

    let lines = read_tail_lines(&cand.path, MAX_READ_BYTES);
    let mut parsed_rows: Vec<Value> = Vec::new();
    let mut wanted_full: HashSet<i64> = HashSet::new();
    for line in lines {
        let v: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let rtype = v.get("type").and_then(Value::as_str).unwrap_or("");
        if rtype != "USER_INPUT" && rtype != "PLANNER_RESPONSE" {
            continue;
        }
        if let Some(tf) = v.get("truncated_fields").and_then(Value::as_array) {
            if !tf.is_empty() {
                if let Some(idx) = v.get("step_index").and_then(Value::as_i64) {
                    wanted_full.insert(idx);
                }
            }
        }
        parsed_rows.push(v);
    }
    let full_map = load_antigravity_full_map(&cand.dir, &wanted_full);

    let mut msgs: Vec<ParsedMessage> = Vec::new();
    let mut pending_thought: Vec<String> = Vec::new();
    let mut pending_steps: Vec<String> = Vec::new();
    let mut last_model: Option<String> = None;

    for v in parsed_rows {
        let rtype = v.get("type").and_then(Value::as_str).unwrap_or("");
        let step_idx = v.get("step_index").and_then(Value::as_i64);
        let full_pair = step_idx.and_then(|i| full_map.get(&i));
        let content_raw = full_pair
            .and_then(|p| p.0.as_deref())
            .or_else(|| v.get("content").and_then(Value::as_str))
            .unwrap_or("");
        let thought_raw = full_pair
            .and_then(|p| p.1.as_deref())
            .or_else(|| v.get("thinking").and_then(Value::as_str))
            .unwrap_or("");
        let hhmm = extract_hhmm(v.get("created_at").and_then(Value::as_str));

        if rtype == "USER_INPUT" {
            let cleaned = clean_user_prompt(content_raw);
            if cleaned.is_empty() {
                continue;
            }
            pending_thought.clear();
            pending_steps.clear();
            msgs.push(ParsedMessage {
                role: "user",
                text: cleaned,
                thought: String::new(),
                steps: Vec::new(),
                model: None,
                time: hhmm,
            });
        } else if rtype == "PLANNER_RESPONSE" {
            let row_model = v
                .get("model")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if row_model.is_some() {
                last_model = row_model.clone();
            }
            let th = thought_raw.trim();
            if !th.is_empty() {
                pending_thought.push(th.to_string());
            }
            if let Some(tcs) = v.get("tool_calls").and_then(Value::as_array) {
                for tc in tcs {
                    if pending_steps.len() >= MAX_STEP_LABELS {
                        break;
                    }
                    let summary = tc
                        .pointer("/args/toolSummary")
                        .and_then(Value::as_str)
                        .or_else(|| tc.get("name").and_then(Value::as_str))
                        .unwrap_or("")
                        .trim()
                        .trim_matches('"')
                        .to_string();
                    if !summary.is_empty() {
                        pending_steps.push(summary);
                    }
                }
            }
            let txt = content_raw.trim();
            if !txt.is_empty() {
                msgs.push(ParsedMessage {
                    role: "assistant",
                    text: txt.to_string(),
                    thought: pending_thought.join("\n\n"),
                    steps: std::mem::take(&mut pending_steps),
                    model: row_model.or_else(|| last_model.clone()),
                    time: hhmm,
                });
                pending_thought.clear();
            }
        }
    }
    (msgs, None, last_model)
}

fn extract_codex_reasoning(payload: &Value) -> String {
    if let Some(arr) = payload.get("summary").and_then(Value::as_array) {
        let mut out: Vec<String> = Vec::new();
        for item in arr {
            if let Some(t) = item.get("text").and_then(Value::as_str) {
                let tt = t.trim();
                if !tt.is_empty() {
                    out.push(tt.to_string());
                }
            } else if let Some(t) = item.as_str() {
                let tt = t.trim();
                if !tt.is_empty() {
                    out.push(tt.to_string());
                }
            }
        }
        if !out.is_empty() {
            return out.join("\n\n");
        }
    }
    payload
        .get("text")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string()
}

fn read_codex_messages(cand: &Candidate) -> (Vec<ParsedMessage>, Option<String>, Option<String>) {
    let mut resp_msgs: Vec<ParsedMessage> = Vec::new();
    let mut evt_msgs: Vec<ParsedMessage> = Vec::new();
    let mut pending_thought: Vec<String> = Vec::new();
    let mut pending_steps: Vec<String> = Vec::new();
    let mut cwd: Option<String> = None;
    let mut model: Option<String> = None;

    for line in read_tail_lines(&cand.path, MAX_READ_BYTES) {
        let v: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let rtype = v.get("type").and_then(Value::as_str).unwrap_or("");
        let hhmm = extract_hhmm(v.get("timestamp").and_then(Value::as_str));
        let payload = match v.get("payload") {
            Some(p) => p,
            None => continue,
        };
        match rtype {
            "session_meta" | "turn_context" => {
                if let Some(c) = payload.get("cwd").and_then(Value::as_str) {
                    let ct = c.trim();
                    if !ct.is_empty() {
                        cwd = Some(ct.to_string());
                    }
                }
                if let Some(m) = payload.get("model").and_then(Value::as_str) {
                    let mt = m.trim();
                    if !mt.is_empty() {
                        model = Some(mt.to_string());
                    }
                }
            }
            "response_item" => {
                let ptype = payload.get("type").and_then(Value::as_str).unwrap_or("");
                if ptype == "reasoning" {
                    let th = extract_codex_reasoning(payload);
                    if !th.is_empty() {
                        pending_thought.push(th);
                    }
                } else if ptype == "function_call" || ptype == "custom_tool_call" {
                    if pending_steps.len() < MAX_STEP_LABELS {
                        if let Some(name) = payload.get("name").and_then(Value::as_str) {
                            let nt = name.trim();
                            if !nt.is_empty() {
                                pending_steps.push(nt.to_string());
                            }
                        }
                    }
                } else if ptype == "message" {
                    let role = payload.get("role").and_then(Value::as_str).unwrap_or("");
                    if role == "user" {
                        if let Some(cv) = payload.get("content") {
                            let flat = flatten_text_parts(cv, &["input_text", "text"]);
                            let cleaned = clean_user_prompt(&flat);
                            if !cleaned.is_empty() {
                                pending_thought.clear();
                                pending_steps.clear();
                                resp_msgs.push(ParsedMessage {
                                    role: "user",
                                    text: cleaned,
                                    thought: String::new(),
                                    steps: Vec::new(),
                                    model: None,
                                    time: hhmm,
                                });
                            }
                        }
                    } else if role == "assistant" {
                        if let Some(cv) = payload.get("content") {
                            let flat = flatten_text_parts(cv, &["output_text", "text"]);
                            let txt = flat.trim();
                            if !txt.is_empty() {
                                resp_msgs.push(ParsedMessage {
                                    role: "assistant",
                                    text: txt.to_string(),
                                    thought: pending_thought.join("\n\n"),
                                    steps: std::mem::take(&mut pending_steps),
                                    model: model.clone(),
                                    time: hhmm,
                                });
                                pending_thought.clear();
                            }
                        }
                    }
                }
            }
            "event_msg" => {
                let ptype = payload.get("type").and_then(Value::as_str).unwrap_or("");
                if ptype == "user_message" {
                    let raw = payload
                        .get("message")
                        .or_else(|| payload.get("text"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let cleaned = clean_user_prompt(raw);
                    if !cleaned.is_empty() {
                        evt_msgs.push(ParsedMessage {
                            role: "user",
                            text: cleaned,
                            thought: String::new(),
                            steps: Vec::new(),
                            model: None,
                            time: hhmm,
                        });
                    }
                } else if ptype == "agent_message" {
                    let raw = payload
                        .get("message")
                        .or_else(|| payload.get("text"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim();
                    if !raw.is_empty() {
                        evt_msgs.push(ParsedMessage {
                            role: "assistant",
                            text: raw.to_string(),
                            thought: String::new(),
                            steps: Vec::new(),
                            model: model.clone(),
                            time: hhmm,
                        });
                    }
                } else if ptype == "item_completed" {
                    let it = payload
                        .pointer("/item/type")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if it == "UserMessage" {
                        let flat = payload
                            .pointer("/item/content")
                            .map(|cv| flatten_text_parts(cv, &["input_text", "text"]))
                            .or_else(|| {
                                payload
                                    .pointer("/item/text")
                                    .and_then(Value::as_str)
                                    .map(str::to_string)
                            })
                            .unwrap_or_default();
                        let cleaned = clean_user_prompt(&flat);
                        if !cleaned.is_empty() {
                            evt_msgs.push(ParsedMessage {
                                role: "user",
                                text: cleaned,
                                thought: String::new(),
                                steps: Vec::new(),
                                model: None,
                                time: hhmm,
                            });
                        }
                    } else if it == "AgentMessage" {
                        let flat = payload
                            .pointer("/item/content")
                            .map(|cv| flatten_text_parts(cv, &["output_text", "text"]))
                            .or_else(|| {
                                payload
                                    .pointer("/item/text")
                                    .and_then(Value::as_str)
                                    .map(str::to_string)
                            })
                            .unwrap_or_default();
                        let txt = flat.trim();
                        if !txt.is_empty() {
                            evt_msgs.push(ParsedMessage {
                                role: "assistant",
                                text: txt.to_string(),
                                thought: String::new(),
                                steps: Vec::new(),
                                model: model.clone(),
                                time: hhmm,
                            });
                        }
                    }
                }
            }
            _ => {}
        }
    }

    let chosen = if !resp_msgs.is_empty() {
        resp_msgs
    } else {
        evt_msgs
    };
    (chosen, cwd, model)
}

fn read_claude_messages(cand: &Candidate) -> (Vec<ParsedMessage>, Option<String>, Option<String>) {
    let mut msgs: Vec<ParsedMessage> = Vec::new();
    let mut uid_index: HashMap<String, usize> = HashMap::new();
    let mut pending_thought: Vec<String> = Vec::new();
    let mut pending_steps: Vec<String> = Vec::new();
    let mut cwd: Option<String> = None;
    let mut last_model: Option<String> = None;

    for line in read_tail_lines(&cand.path, MAX_READ_BYTES) {
        let v: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if v.get("isSidechain").and_then(Value::as_bool) == Some(true)
            || v.get("isMeta").and_then(Value::as_bool) == Some(true)
        {
            continue;
        }
        if cwd.is_none() {
            if let Some(c) = v.get("cwd").and_then(Value::as_str) {
                let ct = c.trim();
                if !ct.is_empty() {
                    cwd = Some(ct.to_string());
                }
            }
        }
        let rtype = v.get("type").and_then(Value::as_str).unwrap_or("");
        let hhmm = extract_hhmm(v.get("timestamp").and_then(Value::as_str));

        if rtype == "user" {
            let flat = match v.pointer("/message/content") {
                Some(cv) => flatten_text_parts(cv, &["text", "input_text"]),
                None => continue,
            };
            let cleaned = clean_user_prompt(&flat);
            if cleaned.is_empty() {
                continue;
            }
            pending_thought.clear();
            pending_steps.clear();
            msgs.push(ParsedMessage {
                role: "user",
                text: cleaned,
                thought: String::new(),
                steps: Vec::new(),
                model: None,
                time: hhmm,
            });
        } else if rtype == "assistant" {
            let msg_obj = match v.get("message") {
                Some(m) => m,
                None => continue,
            };
            let msg_id = msg_obj
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let row_model = msg_obj
                .get("model")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if row_model.is_some() {
                last_model = row_model.clone();
            }
            let mut texts: Vec<String> = Vec::new();
            let mut thoughts: Vec<String> = Vec::new();
            let mut steps: Vec<String> = Vec::new();
            if let Some(cv) = msg_obj.get("content") {
                if let Some(s) = cv.as_str() {
                    if !s.trim().is_empty() {
                        texts.push(s.trim().to_string());
                    }
                } else if let Some(arr) = cv.as_array() {
                    for blk in arr {
                        let btype = blk.get("type").and_then(Value::as_str).unwrap_or("");
                        if btype == "text" {
                            if let Some(t) = blk.get("text").and_then(Value::as_str) {
                                if !t.trim().is_empty() {
                                    texts.push(t.trim().to_string());
                                }
                            }
                        } else if btype == "thinking" {
                            if let Some(t) = blk.get("thinking").and_then(Value::as_str) {
                                if !t.trim().is_empty() {
                                    thoughts.push(t.trim().to_string());
                                }
                            }
                        } else if btype == "tool_use" && steps.len() < MAX_STEP_LABELS {
                            if let Some(n) = blk.get("name").and_then(Value::as_str) {
                                if !n.trim().is_empty() {
                                    steps.push(n.trim().to_string());
                                }
                            }
                        }
                    }
                }
            }
            let joined_txt = texts.join("\n\n");
            let joined_th = thoughts.join("\n\n");

            if let Some(ref uid) = msg_id {
                if let Some(&existing_idx) = uid_index.get(uid) {
                    if let Some(existing) = msgs.get_mut(existing_idx) {
                        if joined_txt.len() >= existing.text.len() && !joined_txt.is_empty() {
                            existing.text = joined_txt;
                        }
                        if joined_th.len() >= existing.thought.len() && !joined_th.is_empty() {
                            existing.thought = joined_th;
                        }
                        for st in steps {
                            if existing.steps.len() < MAX_STEP_LABELS
                                && !existing.steps.contains(&st)
                            {
                                existing.steps.push(st);
                            }
                        }
                        continue;
                    }
                }
            }

            if joined_txt.is_empty() {
                if !joined_th.is_empty() {
                    pending_thought.push(joined_th);
                }
                for st in steps {
                    if pending_steps.len() < MAX_STEP_LABELS {
                        pending_steps.push(st);
                    }
                }
                continue;
            }

            if !joined_th.is_empty() {
                pending_thought.push(joined_th);
            }
            for st in steps {
                if pending_steps.len() < MAX_STEP_LABELS {
                    pending_steps.push(st);
                }
            }
            let new_idx = msgs.len();
            if let Some(uid) = msg_id {
                uid_index.insert(uid, new_idx);
            }
            msgs.push(ParsedMessage {
                role: "assistant",
                text: joined_txt,
                thought: pending_thought.join("\n\n"),
                steps: std::mem::take(&mut pending_steps),
                model: row_model.or_else(|| last_model.clone()),
                time: hhmm,
            });
            pending_thought.clear();
        }
    }
    (msgs, cwd, last_model)
}

fn source_label(source: &str) -> &'static str {
    match source {
        "antigravity" => "Antigravity",
        "codex" => "Codex",
        "claude" => "Claude Code",
        _ => "Agent",
    }
}

pub fn list_work_sessions(limit_opt: Option<usize>) -> Value {
    let limit = limit_opt
        .unwrap_or(DEFAULT_LIST_LIMIT)
        .clamp(1, MAX_LIST_LIMIT);

    let mut all: Vec<Candidate> = Vec::new();
    all.extend(discover_antigravity_candidates());
    all.extend(discover_codex_candidates());
    all.extend(discover_claude_candidates());
    all.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms));

    let mut seen_keys: HashSet<String> = HashSet::new();
    let mut sessions: Vec<Value> = Vec::new();
    let mut cnt_agy = 0usize;
    let mut cnt_codex = 0usize;
    let mut cnt_claude = 0usize;

    for cand in all {
        let parsed = match cand.source {
            "antigravity" => parse_antigravity_header(&cand),
            "codex" => parse_codex_header(&cand),
            "claude" => parse_claude_header(&cand),
            _ => None,
        };
        let hdr = match parsed {
            Some(h) => h,
            None => continue,
        };
        let key = format!("{}:{}", cand.source, hdr.session_id);
        if !seen_keys.insert(key.clone()) {
            continue;
        }
        match cand.source {
            "antigravity" => cnt_agy += 1,
            "codex" => cnt_codex += 1,
            "claude" => cnt_claude += 1,
            _ => {}
        }
        if sessions.len() < limit {
            let proj = project_basename(hdr.cwd.as_deref());
            let can_resume_native = hdr.origin == "agy-cli" && cand.kind == "transcript";
            sessions.push(json!({
                "key": key,
                "source": cand.source,
                "source_label": source_label(cand.source),
                "origin": hdr.origin,
                "kind": cand.kind,
                "session_id": hdr.session_id,
                "file_id": cand.session_id,
                "title": hdr.title,
                "project": proj,
                "cwd": hdr.cwd,
                "model": hdr.model,
                "updated_ms": cand.updated_ms,
                "can_resume_native": can_resume_native,
                "size_bytes": cand.size_bytes
            }));
        }
    }

    let total = cnt_agy + cnt_codex + cnt_claude;
    json!({
        "sessions": sessions,
        "counts": {
            "antigravity": cnt_agy,
            "codex": cnt_codex,
            "claude": cnt_claude,
            "total": total
        }
    })
}

fn find_candidate_by_id(
    source: &str,
    session_id: &str,
    file_id: Option<&str>,
) -> Option<Candidate> {
    let list = match source {
        "antigravity" => discover_antigravity_candidates(),
        "codex" => discover_codex_candidates(),
        "claude" => discover_claude_candidates(),
        _ => return None,
    };
    if let Some(fid) = file_id {
        if is_safe_session_id(fid) {
            if let Some(found) = list.iter().position(|c| c.session_id == fid) {
                return list.into_iter().nth(found);
            }
        }
    }
    if let Some(found) = list
        .iter()
        .position(|c| c.session_id == session_id || c.session_id.ends_with(session_id))
    {
        return list.into_iter().nth(found);
    }
    if source == "codex" {
        for cand in list {
            if let Some(hdr) = parse_codex_header(&cand) {
                if hdr.session_id == session_id {
                    return Some(cand);
                }
            }
        }
    }
    None
}

pub fn read_work_session(
    source: &str,
    session_id: &str,
    file_id: Option<&str>,
    max_messages_opt: Option<usize>,
) -> Result<Value, String> {
    if !matches!(source, "antigravity" | "codex" | "claude") {
        return Err("Неизвестный источник сессии.".to_string());
    }
    let sid = session_id.trim();
    if !is_safe_session_id(sid) {
        return Err("Некорректный идентификатор сессии.".to_string());
    }
    let max_messages = max_messages_opt
        .unwrap_or(DEFAULT_MAX_MESSAGES)
        .clamp(10, MAX_MESSAGES_CAP);

    let cand = find_candidate_by_id(source, sid, file_id)
        .ok_or_else(|| "Локальный файл этой сессии больше не найден.".to_string())?;

    let (mut msgs, cwd, model) = match source {
        "antigravity" => read_antigravity_messages(&cand),
        "codex" => read_codex_messages(&cand),
        "claude" => read_claude_messages(&cand),
        _ => return Err("Неизвестный источник сессии.".to_string()),
    };

    let total_count = msgs.len();
    let truncated = total_count > max_messages;
    if truncated {
        let drop_n = total_count - max_messages;
        msgs.drain(0..drop_n);
    }

    let out_msgs: Vec<Value> = msgs
        .into_iter()
        .map(|m| {
            let safe_text = truncate_chars(&crate::oauth::redact_secrets(&m.text), MAX_MSG_CHARS);
            let safe_thought = if m.thought.trim().is_empty() {
                String::new()
            } else {
                truncate_chars(&crate::oauth::redact_secrets(&m.thought), MAX_THOUGHT_CHARS)
            };
            let safe_steps: Vec<Value> = m
                .steps
                .into_iter()
                .take(MAX_STEP_LABELS)
                .map(|st| {
                    json!({
                        "icon": "term",
                        "text": truncate_chars(&crate::oauth::redact_secrets(&st), 120)
                    })
                })
                .collect();
            json!({
                "role": m.role,
                "text": safe_text,
                "thought": safe_thought,
                "steps": safe_steps,
                "model": m.model,
                "time": m.time
            })
        })
        .collect();

    Ok(json!({
        "key": format!("{}:{}", source, sid),
        "source": source,
        "source_label": source_label(source),
        "origin": cand.origin,
        "kind": cand.kind,
        "session_id": sid,
        "project": project_basename(cwd.as_deref()),
        "cwd": cwd,
        "model": model,
        "updated_ms": cand.updated_ms,
        "total_messages": total_count,
        "truncated": truncated,
        "messages": out_msgs
    }))
}
fn is_path_strictly_inside(target: &Path, root: &Path) -> bool {
    let Ok(canon_root) = fs::canonicalize(root) else {
        return false;
    };
    let Ok(canon_target) = fs::canonicalize(target) else {
        return false;
    };
    canon_target.starts_with(&canon_root) && canon_target != canon_root
}

fn remove_file_strict(path: &Path, root: &Path) -> Result<bool, String> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("Не удалось проверить файл сессии: {e}")),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Ok(false);
    }
    if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
        return Ok(false);
    }
    if !is_path_strictly_inside(path, root) {
        return Err("Отказано в удалении пути вне каталога сессий.".to_string());
    }
    fs::remove_file(path).map_err(|e| format!("Не удалось удалить файл сессии: {e}"))?;
    Ok(true)
}

fn remove_dir_strict_direct(dir: &Path, root: &Path) -> Result<bool, String> {
    let meta = match fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("Не удалось проверить папку сессии: {e}")),
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Ok(false);
    }
    let Ok(canon_root) = fs::canonicalize(root) else {
        return Ok(false);
    };
    let Ok(parent_canon) = dir.parent().map(fs::canonicalize).transpose() else {
        return Ok(false);
    };
    if parent_canon.as_ref() != Some(&canon_root) || !is_path_strictly_inside(dir, root) {
        return Err("Отказано в удалении папки вне каталога сессий.".to_string());
    }
    fs::remove_dir_all(dir).map_err(|e| format!("Не удалось удалить папку сессии: {e}"))?;
    Ok(true)
}

fn remove_claude_subagent_dir(jsonl_path: &Path, proj_dir: &Path) {
    let Some(stem) = jsonl_path.file_stem().and_then(|s| s.to_str()) else {
        return;
    };
    if !is_safe_session_id(stem) {
        return;
    }
    let Some(parent) = jsonl_path.parent() else {
        return;
    };
    let sub = parent.join(stem);
    if let Ok(meta) = fs::symlink_metadata(&sub) {
        if !meta.file_type().is_symlink() && meta.is_dir() && is_path_strictly_inside(&sub, proj_dir) {
            let _ = fs::remove_dir_all(&sub);
        }
    }
}

pub fn delete_work_session(
    source: &str,
    session_id: &str,
    file_id: Option<&str>,
) -> Result<Value, String> {
    if !matches!(source, "antigravity" | "codex" | "claude") {
        return Err("Неизвестный источник сессии.".to_string());
    }
    let sid = session_id.trim();
    if !is_safe_session_id(sid) {
        return Err("Некорректный идентификатор сессии.".to_string());
    }
    let fid = file_id
        .map(str::trim)
        .filter(|s| !s.is_empty() && is_safe_session_id(s));

    let mut deleted: usize = 0;

    match source {
        "antigravity" => {
            let mut targets: Vec<&str> = vec![sid];
            if let Some(f) = fid {
                if f != sid {
                    targets.push(f);
                }
            }
            for (_, _, brain) in antigravity_brain_roots() {
                for id in &targets {
                    let cand_dir = brain.join(id);
                    if cand_dir.exists() && remove_dir_strict_direct(&cand_dir, &brain)? {
                        deleted += 1;
                    }
                }
            }
        }
        "codex" => {
            if let Some(root) = codex_root() {
                let sess_dir = root.join("sessions");
                if sess_dir.is_dir() {
                    let mut to_remove: Vec<PathBuf> = Vec::new();
                    for entry in WalkDir::new(&sess_dir)
                        .max_depth(5)
                        .follow_links(false)
                        .into_iter()
                        .flatten()
                    {
                        if entry.file_type().is_symlink() || !entry.file_type().is_file() {
                            continue;
                        }
                        let p = entry.path();
                        if p.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                            continue;
                        }
                        let stem_id = match stem_codex_session_id(p) {
                            Some(s) => s,
                            None => continue,
                        };
                        let matched = fid.map(|f| stem_id == f).unwrap_or(false)
                            || stem_id == sid
                            || stem_id.ends_with(sid);
                        if matched {
                            to_remove.push(p.to_path_buf());
                        } else {
                            let tmp = Candidate {
                                source: "codex",
                                origin: "codex-cli",
                                kind: "transcript",
                                session_id: stem_id,
                                path: p.to_path_buf(),
                                dir: p.parent().map(Path::to_path_buf).unwrap_or_else(|| sess_dir.clone()),
                                updated_ms: 0,
                                size_bytes: 0,
                                priority: 5,
                            };
                            if let Some(hdr) = parse_codex_header(&tmp) {
                                if hdr.session_id == sid {
                                    to_remove.push(p.to_path_buf());
                                }
                            }
                        }
                    }
                    for p in to_remove {
                        if remove_file_strict(&p, &sess_dir)? {
                            deleted += 1;
                        }
                    }
                }
            }
        }
        "claude" => {
            if let Some(root) = claude_root() {
                let proj_dir = root.join("projects");
                if proj_dir.is_dir() {
                    let mut to_remove: Vec<PathBuf> = Vec::new();
                    for entry in WalkDir::new(&proj_dir)
                        .max_depth(4)
                        .follow_links(false)
                        .into_iter()
                        .flatten()
                    {
                        if entry.file_type().is_symlink() || !entry.file_type().is_file() {
                            continue;
                        }
                        let p = entry.path();
                        if p.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                            continue;
                        }
                        let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
                            continue;
                        };
                        if fid.map(|f| stem == f).unwrap_or(false) || stem == sid {
                            to_remove.push(p.to_path_buf());
                        }
                    }
                    for p in to_remove {
                        if remove_file_strict(&p, &proj_dir)? {
                            remove_claude_subagent_dir(&p, &proj_dir);
                            deleted += 1;
                        }
                    }
                }
            }
        }
        _ => {}
    }

    Ok(json!({
        "ok": true,
        "source": source,
        "session_id": sid,
        "deleted_files": deleted,
        "already_missing": deleted == 0
    }))
}

pub fn delete_all_work_sessions(source_filter: Option<&str>) -> Result<Value, String> {
    let filt = source_filter.map(str::trim).unwrap_or("all");
    let filt = if filt.is_empty() { "all" } else { filt };
    if !matches!(filt, "all" | "antigravity" | "codex" | "claude") {
        return Err("Неизвестный фильтр источника сессий.".to_string());
    }

    let mut deleted: usize = 0;
    let mut failed: usize = 0;
    let mut first_error: Option<String> = None;

    let mut record = |res: Result<bool, String>| match res {
        Ok(true) => deleted += 1,
        Ok(false) => {}
        Err(e) => {
            failed += 1;
            if first_error.is_none() {
                first_error = Some(e);
            }
        }
    };

    if filt == "all" || filt == "antigravity" {
        for (_, _, brain) in antigravity_brain_roots() {
            let Ok(entries) = fs::read_dir(&brain) else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if ft.is_symlink() || !ft.is_dir() {
                    continue;
                }
                let sid = entry.file_name().to_string_lossy().to_string();
                if !is_safe_session_id(&sid) {
                    continue;
                }
                record(remove_dir_strict_direct(&entry.path(), &brain));
            }
        }
    }

    if filt == "all" || filt == "codex" {
        if let Some(root) = codex_root() {
            let sess_dir = root.join("sessions");
            if sess_dir.is_dir() {
                let files: Vec<PathBuf> = WalkDir::new(&sess_dir)
                    .max_depth(5)
                    .follow_links(false)
                    .into_iter()
                    .flatten()
                    .filter(|e| {
                        !e.file_type().is_symlink()
                            && e.file_type().is_file()
                            && e.path().extension().and_then(|x| x.to_str()) == Some("jsonl")
                    })
                    .map(|e| e.into_path())
                    .collect();
                for p in files {
                    record(remove_file_strict(&p, &sess_dir));
                }
            }
        }
    }

    if filt == "all" || filt == "claude" {
        if let Some(root) = claude_root() {
            let proj_dir = root.join("projects");
            if proj_dir.is_dir() {
                let files: Vec<PathBuf> = WalkDir::new(&proj_dir)
                    .max_depth(4)
                    .follow_links(false)
                    .into_iter()
                    .flatten()
                    .filter(|e| {
                        !e.file_type().is_symlink()
                            && e.file_type().is_file()
                            && e.path().extension().and_then(|x| x.to_str()) == Some("jsonl")
                    })
                    .map(|e| e.into_path())
                    .collect();
                for p in files {
                    let res = remove_file_strict(&p, &proj_dir);
                    if matches!(res, Ok(true)) {
                        remove_claude_subagent_dir(&p, &proj_dir);
                    }
                    record(res);
                }
            }
        }
    }

    Ok(json!({
        "ok": failed == 0 || deleted > 0,
        "deleted": deleted,
        "failed": failed,
        "error": first_error
    }))
}

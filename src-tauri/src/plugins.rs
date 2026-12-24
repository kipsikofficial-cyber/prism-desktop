// Prism Black RU — Real Plugin & MCP Server Runtime (Claude Code / Codex / Gemini compatible)
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpServerSpec {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrismPlugin {
    pub id: String,
    pub name: String,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_kind")]
    pub kind: String, // "mcp" | "skill" | "action"
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub badge: String,
    #[serde(default)]
    pub mcp: Option<McpServerSpec>,
    #[serde(default)]
    pub system_prompt: String,
    #[serde(default)]
    pub slash_commands: BTreeMap<String, String>,
    #[serde(default)]
    pub css: String,
}

fn default_version() -> String {
    "1.0.0".to_string()
}
fn default_kind() -> String {
    "skill".to_string()
}
fn default_true() -> bool {
    true
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn plugins_dir() -> Result<PathBuf, String> {
    let home = home_dir().ok_or_else(|| "Не удалось определить домашнюю папку".to_string())?;
    let dir = home.join(".prism-black").join("plugins");
    fs::create_dir_all(&dir).map_err(|e| format!("Не удалось создать папку плагинов: {e}"))?;
    Ok(dir)
}

fn sanitize_id(raw: &str) -> Result<String, String> {
    let clean: String = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = clean.trim_matches('-').to_string();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err("Некорректный ID плагина (нужны латинские буквы/цифры, до 64 символов)".to_string());
    }
    Ok(trimmed)
}

pub fn list_plugins() -> Result<Vec<PrismPlugin>, String> {
    let dir = plugins_dir()?;
    let mut out = Vec::new();
    let entries = fs::read_dir(&dir).map_err(|e| format!("Ошибка чтения папки плагинов: {e}"))?;
    for ent in entries.flatten() {
        let p = ent.path();
        if p.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        if let Ok(raw) = fs::read_to_string(&p) {
            if let Ok(pl) = serde_json::from_str::<PrismPlugin>(&raw) {
                out.push(pl);
            }
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(out)
}

pub fn install_plugin(mut plugin: PrismPlugin) -> Result<Value, String> {
    plugin.id = sanitize_id(&plugin.id)?;
    if plugin.name.trim().is_empty() {
        return Err("У плагина должно быть название (name)".to_string());
    }
    if let Some(ref mcp) = plugin.mcp {
        if mcp.command.trim().is_empty() { return Err("MCP: отсутствует команда запуска".to_string()); }
        if mcp.env.values().any(|v| v.trim().is_empty()) { plugin.enabled = false; }
    }
    let dir = plugins_dir()?;
    let target = dir.join(format!("{}.json", plugin.id));
    let payload = serde_json::to_string_pretty(&plugin).map_err(|e| e.to_string())?;
    fs::write(&target, payload).map_err(|e| format!("Не удалось сохранить плагин: {e}"))?;
    let sync = sync_all_mcp_configs();
    Ok(json!({
        "ok": true,
        "plugin": plugin,
        "mcp_sync": sync
    }))
}

pub fn toggle_plugin(id: &str, enabled: bool) -> Result<Value, String> {
    let cid = sanitize_id(id)?;
    let target = plugins_dir()?.join(format!("{cid}.json"));
    let raw = fs::read_to_string(&target).map_err(|_| format!("Плагин «{cid}» не найден"))?;
    let mut plugin: PrismPlugin = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    if enabled && plugin.mcp.as_ref().map_or(false, |m| m.env.values().any(|v| v.trim().is_empty())) {
        return Err("Сначала заполни ключи MCP".to_string());
    }
    plugin.enabled = enabled;
    let payload = serde_json::to_string_pretty(&plugin).map_err(|e| e.to_string())?;
    fs::write(&target, payload).map_err(|e| format!("Не удалось обновить плагин: {e}"))?;
    let sync = sync_all_mcp_configs();
    Ok(json!({
        "ok": true,
        "plugin": plugin,
        "mcp_sync": sync
    }))
}

pub fn remove_plugin(id: &str) -> Result<Value, String> {
    let cid = sanitize_id(id)?;
    let target = plugins_dir()?.join(format!("{cid}.json"));
    if target.exists() {
        fs::remove_file(&target).map_err(|e| format!("Не удалось удалить плагин: {e}"))?;
    }
    let sync = sync_all_mcp_configs();
    Ok(json!({
        "ok": true,
        "removed": cid,
        "mcp_sync": sync
    }))
}

fn sync_json_mcp_file(path: &PathBuf, servers: &[(String, McpServerSpec)]) -> bool {
    let mut root: Value = match fs::read_to_string(path) {
        Ok(raw) => match serde_json::from_str(&raw) { Ok(v) => v, Err(_) => return false },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(_) => return false,
    };
    if !root.is_object() { return false; }
    let obj = root.as_object_mut().unwrap();
    let mcp_val = obj.entry("mcpServers").or_insert_with(|| Value::Object(Map::new()));
    if !mcp_val.is_object() {
        return false;
    }
    let mcp_map = mcp_val.as_object_mut().unwrap();

    // Remove previously Prism-managed entries before re-adding enabled ones
    let stale: Vec<String> = mcp_map
        .iter()
        .filter(|(_, v)| v.get("_prism_managed").and_then(Value::as_bool) == Some(true))
        .map(|(k, _)| k.clone())
        .collect();
    for k in stale {
        mcp_map.remove(&k);
    }
    for (id, spec) in servers {
        let mut entry = json!({
            "command": spec.command,
            "args": spec.args,
            "_prism_managed": true
        });
        let clean_env: BTreeMap<String, String> = spec
            .env
            .iter()
            .filter(|(k, v)| !k.trim().is_empty() && !v.trim().is_empty())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if !clean_env.is_empty() {
            entry["env"] = json!(clean_env);
        }
        if !mcp_map.contains_key(id) { mcp_map.insert(id.clone(), entry); }
    }

    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    serde_json::to_string_pretty(&root)
        .ok()
        .and_then(|s| fs::write(path, s).ok())
        .is_some()
}

fn toml_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn sync_codex_toml(path: &PathBuf, servers: &[(String, McpServerSpec)]) -> bool {
    const START: &str = "# >>> PRISM_PLUGINS_MCP_START";
    const END: &str = "# <<< PRISM_PLUGINS_MCP_END";

    let existing = fs::read_to_string(path).unwrap_or_default();
    let stripped = if let (Some(si), Some(ei)) = (existing.find(START), existing.find(END)) {
        if ei > si {
            let after = ei + END.len();
            format!(
                "{}{}",
                existing[..si].trim_end(),
                existing[after..].trim_start_matches('\n')
            )
        } else {
            existing
        }
    } else {
        existing
    };

    let mut block = String::new();
    if !servers.is_empty() {
        block.push_str("\n\n");
        block.push_str(START);
        block.push('\n');
        for (id, spec) in servers {
            let safe_key: String = id
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
                .collect();
            let table_header = format!("[mcp_servers.{safe_key}]");
            // Never emit a duplicate TOML table if user already defined this server outside Prism's block
            if stripped.contains(&table_header) {
                continue;
            }
            let args_toml: Vec<String> = spec
                .args
                .iter()
                .map(|a| format!("\"{}\"", toml_escape(a)))
                .collect();
            block.push_str(&format!("{table_header}\n"));
            block.push_str(&format!("command = \"{}\"\n", toml_escape(&spec.command)));
            block.push_str(&format!("args = [{}]\n", args_toml.join(", ")));
            block.push_str("startup_timeout_sec = 30\n");
            let clean_env: Vec<(&String, &String)> = spec
                .env
                .iter()
                .filter(|(ek, ev)| !ek.trim().is_empty() && !ev.trim().is_empty())
                .collect();
            if !clean_env.is_empty() {
                block.push_str(&format!("[mcp_servers.{safe_key}.env]\n"));
                for (ek, ev) in clean_env {
                    block.push_str(&format!("{ek} = \"{}\"\n", toml_escape(ev)));
                }
            }
            block.push('\n');
        }
        block.push_str(END);
        block.push('\n');
    }

    let final_txt = format!("{}{}", stripped.trim_end(), block);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::write(path, final_txt).is_ok()
}

pub fn sync_all_mcp_configs() -> Value {
    let all = list_plugins().unwrap_or_default();
    let profile_dir = home_dir()
        .map(|h| h.join(".prism-black").join("browser-profile"))
        .map(|p| {
            let _ = fs::create_dir_all(&p);
            p.display().to_string()
        });
    let enabled_mcp: Vec<(String, McpServerSpec)> = all
        .into_iter()
        .filter(|p| p.enabled && p.mcp.as_ref().map_or(false, |m| !m.command.trim().is_empty() && m.env.values().all(|v| !v.trim().is_empty())))
        .filter_map(|p| {
            p.mcp.map(|mut m| {
                // Share Prism's persistent logged-in browser profile (Telegram Web, client portals) with Playwright MCP
                let is_pw = p.id.contains("playwright")
                    || m.args.iter().any(|a| a.contains("@playwright/mcp"));
                if is_pw {
                    if let Some(ref pd) = profile_dir {
                        if !m.args.iter().any(|a| a.contains("--user-data-dir")) {
                            m.args.push("--user-data-dir".to_string());
                            m.args.push(pd.clone());
                        }
                    }
                }
                (p.id, m)
            })
        })
        .collect();

    let Some(home) = home_dir() else {
        return json!({ "synced": false, "count": 0 });
    };

    let gemini_ok = sync_json_mcp_file(&home.join(".gemini").join("settings.json"), &enabled_mcp);
    let claude_settings_ok = sync_json_mcp_file(&home.join(".claude").join("settings.json"), &enabled_mcp);
    let claude_json_ok = sync_json_mcp_file(&home.join(".claude.json"), &enabled_mcp);
    let codex_ok = sync_codex_toml(&home.join(".codex").join("config.toml"), &enabled_mcp);

    json!({
        "synced": gemini_ok && codex_ok && (claude_settings_ok || claude_json_ok),
        "mcp_count": enabled_mcp.len(),
        "codex": codex_ok,
        "gemini": gemini_ok,
        "claude": claude_settings_ok || claude_json_ok,
        "claude_json": claude_json_ok
    })
}

pub async fn run_plugin_tool(client: &Client, tool: &str, args: Value) -> Result<Value, String> {
    match tool {
        "web_fetch" => {
            let url = args
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
                .ok_or_else(|| "Укажи корректный URL (http:// или https://)".to_string())?;
            let result = crate::actions::fetch_public_url(client, url).await?;
            let status = result.get("status").and_then(Value::as_i64).unwrap_or(-1);
            Ok(json!({"ok": status == 0, "status": status, "url": url,
                "text": result.get("stdout").and_then(Value::as_str).unwrap_or("")}))
        }
        "mcp_check" => {
            let cmd = args
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or("npx")
                .trim();
            let found = crate::oauth::find_cli_binary(cmd).is_some();
            Ok(json!({
                "ok": found,
                "command": cmd,
                "installed": found
            }))
        }
        _ => Err(format!("Неизвестный инструмент плагина: {tool}")),
    }
}


pub fn auto_import_plugins() -> Result<Value, String> {
    let home = home_dir().ok_or_else(|| "Не удалось определить домашнюю папку".to_string())?;
    let existing = list_plugins().unwrap_or_default();
    let mut existing_ids: std::collections::HashSet<String> =
        existing.iter().map(|p| p.id.clone()).collect();

    let mut candidates: Vec<(&str, PathBuf)> = vec![
        ("Claude Desktop", home.join("Library/Application Support/Claude/claude_desktop_config.json")),
        ("Claude Code", home.join(".claude.json")),
        ("Claude Code Settings", home.join(".claude/settings.json")),
        ("Cursor", home.join(".cursor/mcp.json")),
        ("Windsurf", home.join(".codeium/windsurf/mcp_config.json")),
        ("VS Code", home.join("Library/Application Support/Code/User/mcp.json")),
        ("VS Code (Home)", home.join(".vscode/mcp.json")),
        ("Gemini CLI", home.join(".gemini/settings.json")),
        ("LM Studio", home.join(".lmstudio/mcp.json")),
    ];
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let ap = PathBuf::from(appdata);
        candidates.push(("Claude Desktop", ap.join("Claude/claude_desktop_config.json")));
        candidates.push(("VS Code", ap.join("Code/User/mcp.json")));
    }

    let mut imported: Vec<Value> = Vec::new();
    let mut skipped: usize = 0;
    let mut scanned_sources: Vec<String> = Vec::new();

    for (app_name, path) in candidates {
        if !path.is_file() {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(doc) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        scanned_sources.push(app_name.to_string());

        let servers_obj = doc
            .get("mcpServers")
            .and_then(Value::as_object)
            .or_else(|| doc.get("servers").and_then(Value::as_object));
        let Some(servers) = servers_obj else {
            continue;
        };

        for (srv_key, srv_val) in servers {
            // Skip servers previously synced by Prism itself
            if srv_key.starts_with("prism-")
                || srv_val.get("_prism_managed").and_then(Value::as_bool) == Some(true)
            {
                continue;
            }
            let Some(cmd) = srv_val.get("command").and_then(Value::as_str) else {
                continue;
            };
            let cmd_trimmed = cmd.trim();
            if cmd_trimmed.is_empty() {
                continue;
            }
            let Ok(id) = sanitize_id(srv_key) else {
                continue;
            };
            if existing_ids.contains(&id) {
                skipped += 1;
                continue;
            }
            let args: Vec<String> = srv_val
                .get("args")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(|s| s.to_string())
                        .collect()
                })
                .unwrap_or_default();
            let mut env_map = BTreeMap::new();
            if let Some(eo) = srv_val.get("env").and_then(Value::as_object) {
                for (ek, ev) in eo {
                    if let Some(vs) = ev.as_str() {
                        env_map.insert(ek.clone(), vs.to_string());
                    }
                }
            }
            let badge: String = id
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .take(6)
                .collect::<String>()
                .to_ascii_uppercase();
            let plugin = PrismPlugin {
                id: id.clone(),
                name: srv_key.clone(),
                version: "1.0.0".to_string(),
                description: format!("Импортировано из {} ({})", app_name, cmd_trimmed),
                kind: "mcp".to_string(),
                enabled: false,
                badge: if badge.is_empty() { "MCP".to_string() } else { badge },
                mcp: Some(McpServerSpec {
                    command: cmd_trimmed.to_string(),
                    args,
                    env: env_map,
                }),
                system_prompt: format!(
                    "Используй импортированный MCP-сервер «{}» (из {}), когда он помогает решить задачу.",
                    srv_key, app_name
                ),
                slash_commands: BTreeMap::new(),
                css: String::new(),
            };
            if install_plugin(plugin).is_ok() {
                existing_ids.insert(id.clone());
                imported.push(json!({
                    "id": id,
                    "name": srv_key,
                    "source": app_name
                }));
            }
        }
    }

    // Always ensure Codex / Gemini / Claude configs stay synced with Prism's enabled plugins on startup
    let mcp_sync = sync_all_mcp_configs();

    Ok(json!({
        "ok": true,
        "imported": imported,
        "imported_count": imported.len(),
        "skipped": skipped,
        "scanned_sources": scanned_sources,
        "mcp_sync": mcp_sync
    }))
}

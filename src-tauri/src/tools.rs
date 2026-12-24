// Prism 7.0 — Universal AI Tool System & Semantic Skill/Tool Selector.
// Clearly distinguishes:
//   1. instructional_skill  (prompt instructions, loaded on-demand max 3 per turn)
//   2. executable_tool      (local built-in tools; dev tools restricted to Work mode)
//   3. mcp_tool             (MCP server tools)
//   4. external_service_tool(real validated OAuth/API service tools from `services.rs`)
// Optimizes token usage by dynamically selecting ONLY relevant skills and tools for each request.
use crate::actions;
use crate::continuity;
use crate::mcp_client;
use crate::plugins;
use crate::policy::ExecutionMode;
use crate::services;
use crate::workspace_state;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UniversalToolDef {
    pub name: String,
    /// "executable_tool" | "mcp_tool" | "external_service_tool"
    pub category: String,
    pub description: String,
    pub parameters: Value,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub access: String, // "read" | "write"
    #[serde(default)]
    pub modes: Vec<String>,
}

fn builtin_executable_tools() -> Vec<UniversalToolDef> {
    vec![
        UniversalToolDef {
            name: "web_search".into(),
            category: "executable_tool".into(),
            description: "Search the live web for current facts, news, documentation, or prices.".into(),
            parameters: json!({
                "type": "object",
                "properties": { "query": { "type": "string", "description": "Search query" } },
                "required": ["query"]
            }),
            source_id: Some("builtin".into()),
            access: "read".into(),
            modes: vec!["personal".into(), "dot".into(), "work".into()],
        },
        UniversalToolDef {
            name: "fetch_url".into(),
            category: "executable_tool".into(),
            description: "Read the text content of a public HTTPS web page.".into(),
            parameters: json!({
                "type": "object",
                "properties": { "url": { "type": "string", "description": "Public HTTP/HTTPS URL" } },
                "required": ["url"]
            }),
            source_id: Some("builtin".into()),
            access: "read".into(),
            modes: vec!["personal".into(), "dot".into(), "work".into()],
        },
        UniversalToolDef {
            name: "workspace_read_file".into(),
            category: "executable_tool".into(),
            description: "Read a file inside the authorized Work project workspace.".into(),
            parameters: json!({
                "type": "object",
                "properties": { "path": { "type": "string", "description": "Relative or workspace path" } },
                "required": ["path"]
            }),
            source_id: Some("workspace".into()),
            access: "read".into(),
            modes: vec!["work".into()],
        },
        UniversalToolDef {
            name: "workspace_write_file".into(),
            category: "executable_tool".into(),
            description: "Create or update a file inside the authorized Work project workspace.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["path", "content"]
            }),
            source_id: Some("workspace".into()),
            access: "write".into(),
            modes: vec!["work".into()],
        },
        UniversalToolDef {
            name: "workspace_list_files".into(),
            category: "executable_tool".into(),
            description: "List directory entries inside the Work project workspace.".into(),
            parameters: json!({
                "type": "object",
                "properties": { "path": { "type": "string", "description": "Subdirectory or ." } }
            }),
            source_id: Some("workspace".into()),
            access: "read".into(),
            modes: vec!["work".into()],
        },
        UniversalToolDef {
            name: "workspace_git_status".into(),
            category: "executable_tool".into(),
            description: "Inspect current Git branch, modified files, and diff summary in the Work workspace.".into(),
            parameters: json!({ "type": "object", "properties": {} }),
            source_id: Some("workspace".into()),
            access: "read".into(),
            modes: vec!["work".into()],
        },
        UniversalToolDef {
            name: "workspace_run_command".into(),
            category: "executable_tool".into(),
            description: "Execute a build, test, or inspection command inside the Work workspace/sandbox.".into(),
            parameters: json!({
                "type": "object",
                "properties": { "command": { "type": "string" } },
                "required": ["command"]
            }),
            source_id: Some("workspace".into()),
            access: "write".into(),
            modes: vec!["work".into()],
        },
    ]
}

fn service_tool_parameters(tool_name: &str) -> Value {
    match tool_name {
        "gmail_list_messages" | "gmail_search" | "drive_list_files" | "drive_search_files" | "notion_search" => json!({
            "type": "object",
            "properties": {
                "q": { "type": "string", "description": "Optional search query" },
                "max_results": { "type": "integer", "description": "Maximum items to return" }
            }
        }),
        "gmail_get_message" | "outlook_get_message" => json!({
            "type": "object",
            "properties": { "message_id": { "type": "string" } },
            "required": ["message_id"]
        }),
        "gmail_send_message" | "outlook_send_message" => json!({
            "type": "object",
            "properties": {
                "to": { "type": "string" },
                "subject": { "type": "string" },
                "body": { "type": "string" }
            },
            "required": ["to", "subject", "body"]
        }),
        "github_list_issues" | "github_list_prs" => json!({
            "type": "object",
            "properties": {
                "owner": { "type": "string" },
                "repo": { "type": "string" }
            },
            "required": ["owner", "repo"]
        }),
        "github_create_issue" => json!({
            "type": "object",
            "properties": {
                "owner": { "type": "string" },
                "repo": { "type": "string" },
                "title": { "type": "string" },
                "body": { "type": "string" }
            },
            "required": ["owner", "repo", "title"]
        }),
        "slack_read_channel" => json!({
            "type": "object",
            "properties": { "channel_id": { "type": "string" } },
            "required": ["channel_id"]
        }),
        "slack_post_message" => json!({
            "type": "object",
            "properties": {
                "channel_id": { "type": "string" },
                "text": { "type": "string" }
            },
            "required": ["channel_id", "text"]
        }),
        _ => json!({ "type": "object", "properties": {} }),
    }
}

/// Lists the complete categorized registry for UI inspection & tool routing.
pub fn list_universal_registry(mode: &str) -> Value {
    let norm_mode = match mode.trim().to_ascii_lowercase().as_str() {
        "personal" => "personal",
        "dot" => "dot",
        _ => "work",
    };

    let installed = plugins::list_plugins().unwrap_or_default();
    let instructional_skills: Vec<Value> = installed
        .iter()
        .filter(|p| p.kind == "skill")
        .filter(|p| norm_mode == "work" || !is_dev_only_skill(&p.id, &p.name, &p.description))
        .map(|p| {
            json!({
                "id": p.id,
                "name": p.name,
                "category": "instructional_skill",
                "enabled": p.enabled,
                "description": p.description,
                "slash_commands": p.slash_commands
            })
        })
        .collect();

    let mcp_servers: Vec<Value> = installed
        .iter()
        .filter(|p| p.kind == "mcp" && p.mcp.is_some())
        .filter(|p| norm_mode == "work" || !is_dev_only_skill(&p.id, &p.name, &p.description))
        .map(|p| {
            let ready = p
                .mcp
                .as_ref()
                .map(|m| !m.command.trim().is_empty() && m.env.values().all(|v| !v.trim().is_empty()))
                .unwrap_or(false);
            json!({
                "id": p.id,
                "name": p.name,
                "category": "mcp_tool",
                "enabled": p.enabled,
                "configured": ready,
                "description": p.description
            })
        })
        .collect();

    let executable_tools: Vec<UniversalToolDef> = builtin_executable_tools()
        .into_iter()
        .filter(|t| t.modes.iter().any(|m| m == norm_mode))
        .collect();

    let service_tools = services::list_callable_service_tools(norm_mode);

    json!({
        "mode": norm_mode,
        "instructional_skills": instructional_skills,
        "executable_tools": executable_tools,
        "mcp_servers": mcp_servers,
        "external_service_tools": service_tools
    })
}

fn is_dev_only_skill(id: &str, name: &str, desc: &str) -> bool {
    let hay = format!("{} {} {}", id, name, desc).to_ascii_lowercase();
    let dev_markers = [
        "rust",
        "tauri",
        "code-review",
        "pentest",
        "security-audit",
        "clean-code",
        "refactor",
        "qa",
        "auto-test",
        "graphql",
        "api-rest",
        "git",
        "docker",
        "playwright",
        "filesystem",
        "terminal",
        "sql",
        "postgres",
        "kubernetes",
        "ui-architect",
    ];
    dev_markers.iter().any(|m| hay.contains(m))
}

fn semantic_terms(text: &str) -> HashSet<String> {
    let mut terms = HashSet::new();
    let low = text.to_lowercase();
    for raw in low.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-' && c != '/') {
        let w = raw.trim();
        if w.chars().count() >= 2 {
            terms.insert(w.to_string());
        }
    }
    // Multilingual semantic concept expansion (RU <-> EN) so users never need slash commands!
    let concept_groups: &[(&[&str], &[&str])] = &[
        (&["почт", "письм", "gmail", "email", "inbox", "отправ", "mail"], &["gmail", "outlook", "mail", "email", "message"]),
        (&["календар", "встреч", "событ", "расписан", "calendar", "event", "schedule"], &["gcal", "calendar", "outlook", "event"]),
        (&["диск", "drive", "файл", "документ", "таблиц", "sheet", "docs", "onedrive", "dropbox"], &["drive", "gdocs", "gsheets", "onedrive", "dropbox", "file"]),
        (&["github", "гитхаб", "issue", "задач", "pr", "pull", "репозитор", "repo", "коммит", "git"], &["github", "git", "repo", "issue", "pr"]),
        (&["notion", "ноушн", "заметк", "база знаний", "wiki", "страниц"], &["notion", "page", "database"]),
        (&["slack", "слак", "канал", "чат команд", "напиши в канал"], &["slack", "channel", "message"]),
        (&["найд", "погугл", "поиск", "курс", "новост", "погод", "ссылк", "сайт", "search", "web", "url", "https://"], &["web_search", "fetch_url", "web", "search"]),
        (&["тест", "ошибк", "баг", "исправ", "рефактор", "код", "собери", "cargo", "npm", "rust", "test", "build", "debug"], &["workspace", "code", "rust", "test", "review", "clean", "arch"]),
    ];
    for (triggers, concepts) in concept_groups {
        if triggers.iter().any(|t| low.contains(t)) {
            for c in *concepts {
                terms.insert((*c).to_string());
            }
        }
    }
    terms
}

/// Automatically selects ONLY the most relevant skills (max 3) and executable/service tools (max 8)
/// for a user request, strictly enforcing mode isolation and token efficiency.
pub fn select_for_request(request: &str, mode: &str) -> Value {
    let norm_mode = match mode.trim().to_ascii_lowercase().as_str() {
        "personal" => "personal",
        "dot" => "dot",
        _ => "work",
    };
    let req_terms = semantic_terms(request);
    let req_low = request.to_lowercase();

    // 1. Instructional skills (max 3; NEVER load dev skills in Personal or Dot)
    let installed = plugins::list_plugins().unwrap_or_default();
    let mut skill_scores: Vec<(i32, &plugins::PrismPlugin)> = Vec::new();
    for p in installed.iter().filter(|p| p.enabled && p.kind == "skill") {
        if norm_mode != "work" && is_dev_only_skill(&p.id, &p.name, &p.description) {
            continue;
        }
        let mut score = 0i32;
        for (cmd, _) in &p.slash_commands {
            if req_low.contains(&cmd.to_lowercase()) {
                score += 100;
            }
        }
        let p_terms = semantic_terms(&format!("{} {} {}", p.id, p.name, p.description));
        let overlap = req_terms.intersection(&p_terms).count() as i32;
        score += overlap * 12;
        if score > 0 {
            skill_scores.push((score, p));
        }
    }
    skill_scores.sort_by(|a, b| b.0.cmp(&a.0));
    let selected_skills: Vec<Value> = skill_scores
        .into_iter()
        .take(3)
        .map(|(score, p)| {
            json!({
                "id": p.id,
                "name": p.name,
                "score": score,
                "system_prompt": p.system_prompt.chars().take(1600).collect::<String>()
            })
        })
        .collect();

    // 2. Executable + Connected External Service Tools (native function-calling schemas, capped at 8)
    let mut tool_scores: Vec<(i32, UniversalToolDef)> = Vec::new();

    for t in builtin_executable_tools() {
        if !t.modes.iter().any(|m| m == norm_mode) {
            continue;
        }
        let t_terms = semantic_terms(&format!("{} {}", t.name, t.description));
        let mut score = (req_terms.intersection(&t_terms).count() as i32) * 10;
        if norm_mode == "work" && t.name.starts_with("workspace_") {
            score += 4;
        }
        if score > 0 {
            tool_scores.push((score, t));
        }
    }

    for st in services::list_callable_service_tools(norm_mode) {
        let name = st["name"].as_str().unwrap_or("").to_string();
        let svc = st["service"].as_str().unwrap_or("").to_string();
        let desc = st["description"].as_str().unwrap_or("").to_string();
        let acc_id = st["account_id"].as_str().map(str::to_string);
        let access = st["access"].as_str().unwrap_or("read").to_string();
        let t_terms = semantic_terms(&format!("{} {} {}", name, svc, desc));
        let score = (req_terms.intersection(&t_terms).count() as i32) * 15;
        if score > 0 {
            tool_scores.push((
                score,
                UniversalToolDef {
                    name: name.clone(),
                    category: "external_service_tool".into(),
                    description: desc,
                    parameters: service_tool_parameters(&name),
                    source_id: acc_id,
                    access,
                    modes: vec![norm_mode.to_string()],
                },
            ));
        }
    }

    tool_scores.sort_by(|a, b| b.0.cmp(&a.0));
    let selected_tools: Vec<UniversalToolDef> = tool_scores.into_iter().take(8).map(|(_, t)| t).collect();

    json!({
        "mode": norm_mode,
        "selected_skills": selected_skills,
        "selected_tools": selected_tools
    })
}

/// Executes a tool through the Universal Tool System with mode isolation, policy enforcement,
/// and Task Continuity duplicate-operation protection.
pub async fn execute_universal_tool(
    http: &Client,
    mode: &str,
    exec_policy: ExecutionMode,
    workspace: Option<&Path>,
    task_id: Option<&str>,
    account_id: Option<&str>,
    tool_name: &str,
    args: &Value,
) -> Result<Value, String> {
    let norm_mode = match mode.trim().to_ascii_lowercase().as_str() {
        "personal" => "personal",
        "dot" => "dot",
        _ => "work",
    };

    // Duplicate irreversible operation check via Task Continuity Engine
    let args_str = serde_json::to_string(args).unwrap_or_default();
    let fp = continuity::compute_operation_fingerprint(tool_name, &args_str, None);
    if let Some(tid) = task_id.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(prev) = continuity::find_completed_operation(tid, &fp) {
            if prev.irreversible {
                return Ok(json!({
                    "ok": true,
                    "deduplicated": true,
                    "tool": tool_name,
                    "result": prev.result_summary,
                    "note": "Операция уже была выполнена ранее в рамках этой задачи — повторный запуск предотвращён."
                }));
            }
        }
    }

    // 1. Built-in executable tools
    let result = match tool_name {
        "web_search" => {
            let q = args.get("query").or_else(|| args.get("q")).and_then(|v| v.as_str()).unwrap_or("");
            actions::execute_action_with_mode(exec_policy, http, "web_search", q, "", workspace, false).await?
        }
        "fetch_url" => {
            let url = args.get("url").and_then(|v| v.as_str()).unwrap_or("");
            actions::execute_action_with_mode(exec_policy, http, "fetch_url", url, "", workspace, false).await?
        }
        "workspace_read_file" | "workspace_write_file" | "workspace_list_files" | "workspace_git_status" | "workspace_run_command" => {
            if norm_mode != "work" {
                return Err(format!("Инструмент `{}` доступен только в рабочем режиме (Work).", tool_name));
            }
            match tool_name {
                "workspace_read_file" => {
                    let p = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                    actions::execute_action_with_mode(exec_policy, http, "read_file", p, "", workspace, false).await?
                }
                "workspace_write_file" => {
                    let p = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                    let c = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
                    actions::execute_action_with_mode(exec_policy, http, "write_file", p, c, workspace, false).await?
                }
                "workspace_list_files" => {
                    let p = args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
                    actions::execute_action_with_mode(exec_policy, http, "list_dir", p, "", workspace, false).await?
                }
                "workspace_git_status" => {
                    let ws = workspace.ok_or_else(|| "Рабочая папка проекта не открыта".to_string())?;
                    let snap = workspace_state::capture_git_snapshot(ws);
                    serde_json::to_value(snap).map_err(|e| e.to_string())?
                }
                "workspace_run_command" => {
                    let cmd = args.get("command").and_then(|v| v.as_str()).unwrap_or("");
                    let out = actions::execute_action_with_mode(exec_policy, http, "run_command", cmd, "", workspace, false).await?;
                    if let Some(ws) = workspace {
                        let code = out.get("exit_code").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                        let summary = out.get("output").or_else(|| out.get("stdout")).and_then(|v| v.as_str()).unwrap_or("");
                        workspace_state::record_terminal_command(ws, cmd, ws, code, summary, account_id);
                    }
                    out
                }
                _ => unreachable!(),
            }
        }
        // 2. MCP tool syntax: "mcp:<server_id>:<tool_name>"
        name if name.starts_with("mcp:") => {
            let parts: Vec<&str> = name.splitn(3, ':').collect();
            if parts.len() != 3 {
                return Err("Некорректный формат MCP-инструмента (ожидается mcp:<server_id>:<tool_name>)".to_string());
            }
            mcp_client::call_server_tool(parts[1], parts[2], args.clone()).await?
        }
        // 3. External service tools (Gmail, Drive, Calendar, GitHub, Notion, Slack, Outlook, OneDrive, Dropbox)
        other => {
            services::execute_service_tool(http, other, account_id, args, norm_mode).await?
        }
    };

    // Record into Task Continuity Engine if task_id is active
    if let Some(tid) = task_id.map(str::trim).filter(|s| !s.is_empty()) {
        let irreversible = matches!(
            tool_name,
            "workspace_write_file"
                | "workspace_run_command"
                | "gmail_send_message"
                | "outlook_send_message"
                | "gcal_create_event"
                | "github_create_issue"
                | "slack_post_message"
                | "notion_create_page"
        );
        let summary = result.to_string().chars().take(400).collect::<String>();
        let _ = continuity::record_operation(continuity::RecordOperationPayload {
            task_id: tid.to_string(),
            kind: tool_name.to_string(),
            target: args_str,
            content: None,
            result_summary: summary,
            irreversible,
            account_id: account_id.map(str::to_string),
            modified_file: if tool_name == "workspace_write_file" {
                args.get("path").and_then(|v| v.as_str()).map(str::to_string)
            } else {
                None
            },
            artifact: None,
            error: None,
            test_passed: None,
        });
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn personal_and_dot_modes_never_receive_work_dev_tools() {
        let personal_reg = list_universal_registry("personal");
        let exec_tools = personal_reg["executable_tools"].as_array().unwrap();
        assert!(exec_tools.iter().any(|t| t["name"] == "web_search"));
        assert!(!exec_tools.iter().any(|t| t["name"] == "workspace_run_command"));
        assert!(!exec_tools.iter().any(|t| t["name"] == "workspace_write_file"));

        let dot_sel = select_for_request("run cargo test and edit src/main.rs", "dot");
        let dot_tools = dot_sel["selected_tools"].as_array().unwrap();
        assert!(!dot_tools.iter().any(|t| t["name"] == "workspace_run_command"));

        let work_sel = select_for_request("run cargo test and check git status", "work");
        let work_tools = work_sel["selected_tools"].as_array().unwrap();
        assert!(work_tools.iter().any(|t| t["name"] == "workspace_git_status" || t["name"] == "workspace_run_command"));
    }

    #[test]
    fn semantic_selection_matches_russian_web_intent_without_slash_command() {
        let sel = select_for_request("Найди в интернете актуальный курс доллара", "personal");
        let tools = sel["selected_tools"].as_array().unwrap();
        assert!(tools.iter().any(|t| t["name"] == "web_search"));
    }
}

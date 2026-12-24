// Prism 7.0 — Native MCP (Model Context Protocol) JSON-RPC 2.0 Stdio Client.
// Discovers real tools (`tools/list`) and invokes them (`tools/call`) directly from configured
// enabled MCP servers, alongside existing external CLI config synchronization in `plugins.rs`.
use crate::oauth;
use crate::plugins::{self, McpServerSpec};
use serde_json::{json, Value};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";
const MCP_TIMEOUT_SECS: u64 = 18;

fn find_mcp_spec(server_id: &str) -> Result<McpServerSpec, String> {
    let list = plugins::list_plugins().unwrap_or_default();
    let plugin = list
        .into_iter()
        .find(|p| p.id == server_id)
        .ok_or_else(|| format!("MCP-сервер `{}` не найден в установленных плагинах", server_id))?;
    if !plugin.enabled {
        return Err(format!("MCP-сервер `{}` отключён", server_id));
    }
    let spec = plugin
        .mcp
        .ok_or_else(|| format!("Плагин `{}` не содержит MCP-конфигурацию", server_id))?;
    if spec.command.trim().is_empty() {
        return Err(format!("У MCP-сервера `{}` не задана команда запуска", server_id));
    }
    for (k, v) in &spec.env {
        if v.trim().is_empty() {
            return Err(format!(
                "MCP-сервер `{}` требует заполнить переменную окружения `{}`",
                server_id, k
            ));
        }
    }
    Ok(spec)
}

/// Runs a single JSON-RPC 2.0 MCP session over stdio:
/// `initialize` -> `notifications/initialized` -> `<method>` (with strict timeout & clean kill).
pub async fn run_stdio_mcp_request(
    spec: &McpServerSpec,
    method: &str,
    params: Value,
    timeout_secs: u64,
) -> Result<Value, String> {
    let mut cmd = Command::new(spec.command.trim());
    cmd.args(&spec.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("PATH", oauth::extended_path_env(None));
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }
    crate::config::apply_proxy_env_tokio(&mut cmd);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Не удалось запустить MCP-сервер `{}`: {}", spec.command, e))?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "Не удалось открыть stdin MCP-сервера".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Не удалось открыть stdout MCP-сервера".to_string())?;
    let mut reader = BufReader::new(stdout).lines();

    let limit = Duration::from_secs(timeout_secs.clamp(4, 60));

    let res = tokio::time::timeout(limit, async {
        // 1. Initialize handshake
        let init_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": { "name": "Prism Black RU", "version": "7.0.0" }
            }
        });
        write_json_line(&mut stdin, &init_req).await?;
        let _init_resp = read_response_for_id(&mut reader, 1).await?;

        // 2. Initialized notification
        let notif = json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
            "params": {}
        });
        write_json_line(&mut stdin, &notif).await?;

        // 3. Target request (`tools/list` or `tools/call`)
        let target_req = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": method,
            "params": params
        });
        write_json_line(&mut stdin, &target_req).await?;
        read_response_for_id(&mut reader, 2).await
    })
    .await;

    let _ = child.kill().await;
    let _ = child.wait().await;

    match res {
        Ok(inner) => inner,
        Err(_) => Err(format!("Таймаут MCP-запроса `{}` ({} сек)", method, limit.as_secs())),
    }
}

async fn write_json_line(stdin: &mut tokio::process::ChildStdin, val: &Value) -> Result<(), String> {
    let mut line = serde_json::to_string(val).map_err(|e| e.to_string())?;
    line.push('\n');
    stdin
        .write_all(line.as_bytes())
        .await
        .map_err(|e| format!("Ошибка записи в MCP stdin: {}", e))?;
    stdin
        .flush()
        .await
        .map_err(|e| format!("Ошибка flush MCP stdin: {}", e))
}

async fn read_response_for_id(
    lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    expected_id: u64,
) -> Result<Value, String> {
    let mut scanned = 0usize;
    while scanned < 200 {
        scanned += 1;
        let Some(line) = lines
            .next_line()
            .await
            .map_err(|e| format!("Ошибка чтения MCP stdout: {}", e))?
        else {
            return Err("MCP-сервер закрыл stdout до отправки ответа".to_string());
        };
        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.starts_with('{') {
            continue;
        }
        let Ok(parsed) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if parsed.get("id").and_then(|v| v.as_u64()) != Some(expected_id) {
            continue;
        }
        if let Some(err) = parsed.get("error") {
            let msg = err
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("MCP JSON-RPC error");
            return Err(oauth::redact_secrets(msg));
        }
        return Ok(parsed.get("result").cloned().unwrap_or(Value::Null));
    }
    Err("Не получен ответ JSON-RPC от MCP-сервера".to_string())
}

pub async fn discover_server_tools(server_id: &str) -> Result<Value, String> {
    let spec = find_mcp_spec(server_id)?;
    let res = run_stdio_mcp_request(&spec, "tools/list", json!({}), MCP_TIMEOUT_SECS).await?;
    let tools = res
        .get("tools")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    Ok(json!({
        "ok": true,
        "server_id": server_id,
        "tools": tools,
        "count": tools.len()
    }))
}

pub async fn call_server_tool(server_id: &str, tool_name: &str, arguments: Value) -> Result<Value, String> {
    let spec = find_mcp_spec(server_id)?;
    let res = run_stdio_mcp_request(
        &spec,
        "tools/call",
        json!({ "name": tool_name, "arguments": arguments }),
        30,
    )
    .await?;
    Ok(json!({
        "ok": true,
        "server_id": server_id,
        "tool_name": tool_name,
        "result": res
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[tokio::test]
    async fn stdio_jsonrpc_handshake_discovers_and_calls_mock_mcp_tool() {
        // Uses python3 (or node) as an in-test stdio MCP JSON-RPC echo server to verify real protocol wire format!
        let script = r#"
import sys, json
for line in sys.stdin:
    line = line.strip()
    if not line: continue
    msg = json.loads(line)
    mid = msg.get("id")
    m = msg.get("method")
    if m == "initialize":
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"protocolVersion":"2024-11-05","capabilities":{"tools":{}}}}), flush=True)
    elif m == "tools/list":
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"tools":[{"name":"echo_sum","description":"Adds two ints","inputSchema":{"type":"object"}}]}}), flush=True)
    elif m == "tools/call":
        args = msg.get("params", {}).get("arguments", {})
        s = args.get("a", 0) + args.get("b", 0)
        print(json.dumps({"jsonrpc":"2.0","id":mid,"result":{"content":[{"type":"text","text":str(s)}]}}), flush=True)
"#;
        let spec = McpServerSpec {
            command: "python3".to_string(),
            args: vec!["-u".to_string(), "-c".to_string(), script.to_string()],
            env: BTreeMap::new(),
        };

        let listed = run_stdio_mcp_request(&spec, "tools/list", json!({}), 10)
            .await
            .expect("mcp tools/list");
        assert_eq!(listed["tools"][0]["name"], "echo_sum");

        let called = run_stdio_mcp_request(
            &spec,
            "tools/call",
            json!({ "name": "echo_sum", "arguments": { "a": 19, "b": 23 } }),
            10,
        )
        .await
        .expect("mcp tools/call");
        assert_eq!(called["content"][0]["text"], "42");
    }
}

// Prism 7.0 — Persistent Task Continuity Engine.
// Independent of AI provider, model, and account. Preserves structured task checkpoints,
// execution journals, completed operations (preventing duplicate execution), artifacts,
// errors, test results, and recovery state across account failovers and app restarts.
use crate::config::{now_unix_secs, prism_data_dir, read_json_file, write_secure_json};
use crate::oauth;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

const MAX_JOURNAL_ENTRIES: usize = 200;
const MAX_COMPLETED_OPS: usize = 250;
const MAX_TOOL_CALLS: usize = 120;
const MAX_RECENT_MESSAGES: usize = 24;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TaskMessageRef {
    pub role: String,
    pub content_excerpt: String,
    #[serde(default)]
    pub timestamp: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TaskPlanStep {
    pub id: String,
    pub title: String,
    /// "pending" | "in_progress" | "completed" | "failed" | "skipped"
    pub status: String,
    #[serde(default)]
    pub completed_by_account: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CompletedOperation {
    pub op_id: String,
    /// Deterministic fingerprint (e.g., kind + normalized target + content hash) to stop duplicate execution.
    pub fingerprint: String,
    pub kind: String,
    pub target: String,
    pub result_summary: String,
    #[serde(default)]
    pub irreversible: bool,
    #[serde(default)]
    pub account_id: Option<String>,
    pub timestamp: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ToolExecutionRecord {
    pub tool_name: String,
    pub args_summary: String,
    pub ok: bool,
    pub output_summary: String,
    pub timestamp: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TestResultRecord {
    pub command: String,
    pub passed: bool,
    pub summary: String,
    pub timestamp: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PendingOperation {
    pub op_id: String,
    pub kind: String,
    pub target: String,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AccountHandoffRecord {
    pub from_account: String,
    pub to_account: String,
    pub from_provider: String,
    pub to_provider: String,
    pub reason: String,
    pub timestamp: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct JournalEntry {
    pub seq: u64,
    pub event_type: String,
    pub detail: String,
    #[serde(default)]
    pub account_id: Option<String>,
    pub timestamp: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TaskCheckpoint {
    pub task_id: String,
    #[serde(default)]
    pub conv_id: Option<String>,
    /// "work" | "personal" | "dot"
    #[serde(default = "default_mode")]
    pub mode: String,
    /// "active" | "paused" | "interrupted" | "completed" | "failed"
    #[serde(default = "default_status_active")]
    pub status: String,
    pub original_request: String,
    #[serde(default)]
    pub conversation_summary: String,
    #[serde(default)]
    pub recent_messages: Vec<TaskMessageRef>,
    #[serde(default)]
    pub relevant_memory_ids: Vec<String>,
    #[serde(default)]
    pub workspace_path: Option<String>,
    #[serde(default)]
    pub project_context: Option<String>,
    #[serde(default)]
    pub objectives: Vec<String>,
    #[serde(default)]
    pub plan_steps: Vec<TaskPlanStep>,
    #[serde(default)]
    pub completed_operations: Vec<CompletedOperation>,
    #[serde(default)]
    pub tool_calls: Vec<ToolExecutionRecord>,
    #[serde(default)]
    pub modified_files: Vec<String>,
    #[serde(default)]
    pub generated_artifacts: Vec<String>,
    #[serde(default)]
    pub detected_errors: Vec<String>,
    #[serde(default)]
    pub test_results: Vec<TestResultRecord>,
    #[serde(default)]
    pub pending_operations: Vec<PendingOperation>,
    #[serde(default)]
    pub next_required_action: Option<String>,
    #[serde(default)]
    pub active_account_id: Option<String>,
    #[serde(default)]
    pub active_provider: Option<String>,
    #[serde(default)]
    pub active_model: Option<String>,
    #[serde(default)]
    pub account_handoffs: Vec<AccountHandoffRecord>,
    #[serde(default)]
    pub execution_journal: Vec<JournalEntry>,
    pub created_at: u64,
    pub updated_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct TaskIndexEntry {
    task_id: String,
    conv_id: Option<String>,
    mode: String,
    status: String,
    original_request_excerpt: String,
    workspace_path: Option<String>,
    updated_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct TaskIndex {
    entries: Vec<TaskIndexEntry>,
}

fn default_mode() -> String {
    "work".to_string()
}
fn default_status_active() -> String {
    "active".to_string()
}

fn continuity_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn tasks_dir() -> Result<PathBuf, String> {
    let dir = prism_data_dir()?.join("tasks");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    Ok(dir)
}

fn sanitize_task_id(raw: &str) -> Result<String, String> {
    let clean: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(64)
        .collect();
    if clean.is_empty() {
        return Err("Некорректный идентификатор задачи".to_string());
    }
    Ok(clean)
}

fn task_file_path(task_id: &str) -> Result<PathBuf, String> {
    let clean = sanitize_task_id(task_id)?;
    Ok(tasks_dir()?.join(format!("{}.json", clean)))
}

fn index_file_path() -> Result<PathBuf, String> {
    Ok(tasks_dir()?.join("index.json"))
}

fn update_index_unlocked(cp: &TaskCheckpoint) -> Result<(), String> {
    let idx_path = index_file_path()?;
    let mut index = read_json_file::<TaskIndex>(&idx_path).unwrap_or_default();
    index.entries.retain(|e| e.task_id != cp.task_id);
    index.entries.insert(
        0,
        TaskIndexEntry {
            task_id: cp.task_id.clone(),
            conv_id: cp.conv_id.clone(),
            mode: cp.mode.clone(),
            status: cp.status.clone(),
            original_request_excerpt: cp.original_request.chars().take(160).collect(),
            workspace_path: cp.workspace_path.clone(),
            updated_at: cp.updated_at,
        },
    );
    index.entries.truncate(120);
    write_secure_json(&idx_path, &index)
}

/// Computes a deterministic operation fingerprint to prevent duplicate execution across failovers/restarts.
pub fn compute_operation_fingerprint(kind: &str, target: &str, content: Option<&str>) -> String {
    let mut material = format!(
        "{}|{}|",
        kind.trim().to_ascii_lowercase(),
        target.trim()
    );
    if let Some(c) = content {
        material.push_str(c.trim());
    }
    let digest = oauth::sha256(material.as_bytes());
    let mut hex = String::with_capacity(32);
    for b in &digest[..16] {
        hex.push_str(&format!("{:02x}", b));
    }
    hex
}

fn append_journal(cp: &mut TaskCheckpoint, event_type: &str, detail: &str, account_id: Option<&str>) {
    let next_seq = cp.execution_journal.last().map(|j| j.seq + 1).unwrap_or(1);
    cp.execution_journal.push(JournalEntry {
        seq: next_seq,
        event_type: event_type.to_string(),
        detail: oauth::redact_secrets(detail).chars().take(400).collect(),
        account_id: account_id.map(str::to_string),
        timestamp: now_unix_secs(),
    });
    if cp.execution_journal.len() > MAX_JOURNAL_ENTRIES {
        let drop_n = cp.execution_journal.len() - MAX_JOURNAL_ENTRIES;
        cp.execution_journal.drain(0..drop_n);
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct UpsertTaskPayload {
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub conv_id: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub original_request: Option<String>,
    #[serde(default)]
    pub conversation_summary: Option<String>,
    #[serde(default)]
    pub recent_messages: Option<Vec<TaskMessageRef>>,
    #[serde(default)]
    pub relevant_memory_ids: Option<Vec<String>>,
    #[serde(default)]
    pub workspace_path: Option<String>,
    #[serde(default)]
    pub project_context: Option<String>,
    #[serde(default)]
    pub objectives: Option<Vec<String>>,
    #[serde(default)]
    pub plan_steps: Option<Vec<TaskPlanStep>>,
    #[serde(default)]
    pub modified_files: Option<Vec<String>>,
    #[serde(default)]
    pub generated_artifacts: Option<Vec<String>>,
    #[serde(default)]
    pub detected_errors: Option<Vec<String>>,
    #[serde(default)]
    pub pending_operations: Option<Vec<PendingOperation>>,
    #[serde(default)]
    pub next_required_action: Option<String>,
    #[serde(default)]
    pub active_account_id: Option<String>,
    #[serde(default)]
    pub active_provider: Option<String>,
    #[serde(default)]
    pub active_model: Option<String>,
}

pub fn create_or_update_task(payload: UpsertTaskPayload) -> Result<TaskCheckpoint, String> {
    let _guard = continuity_lock().lock().unwrap_or_else(|e| e.into_inner());
    let now = now_unix_secs();
    let task_id = match payload.task_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => sanitize_task_id(id)?,
        None => {
            let rand = oauth::random_urlsafe(6)?;
            let clean: String = rand.chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect();
            format!("task_{}_{}", now, clean.to_ascii_lowercase())
        }
    };
    let path = task_file_path(&task_id)?;
    let mut cp = read_json_file::<TaskCheckpoint>(&path).unwrap_or_else(|| TaskCheckpoint {
        task_id: task_id.clone(),
        mode: "work".to_string(),
        status: "active".to_string(),
        created_at: now,
        updated_at: now,
        ..Default::default()
    });

    if let Some(cid) = payload.conv_id {
        cp.conv_id = Some(cid);
    }
    if let Some(m) = payload.mode {
        cp.mode = m;
    }
    if let Some(st) = payload.status {
        cp.status = st;
    }
    if let Some(req) = payload.original_request.filter(|s| !s.trim().is_empty()) {
        if cp.original_request.is_empty() {
            cp.original_request = oauth::redact_secrets(&req);
        }
    }
    if let Some(sum) = payload.conversation_summary {
        cp.conversation_summary = oauth::redact_secrets(&sum).chars().take(4000).collect();
    }
    if let Some(mut msgs) = payload.recent_messages {
        if msgs.len() > MAX_RECENT_MESSAGES {
            msgs = msgs.split_off(msgs.len() - MAX_RECENT_MESSAGES);
        }
        cp.recent_messages = msgs
            .into_iter()
            .map(|mut m| {
                m.content_excerpt = oauth::redact_secrets(&m.content_excerpt).chars().take(1200).collect();
                m
            })
            .collect();
    }
    if let Some(mems) = payload.relevant_memory_ids {
        cp.relevant_memory_ids = mems;
    }
    if let Some(ws) = payload.workspace_path {
        cp.workspace_path = Some(ws);
    }
    if let Some(pc) = payload.project_context {
        cp.project_context = Some(oauth::redact_secrets(&pc).chars().take(4000).collect());
    }
    if let Some(objs) = payload.objectives {
        cp.objectives = objs;
    }
    if let Some(steps) = payload.plan_steps {
        cp.plan_steps = steps;
    }
    if let Some(files) = payload.modified_files {
        for f in files {
            if !cp.modified_files.contains(&f) {
                cp.modified_files.push(f);
            }
        }
    }
    if let Some(arts) = payload.generated_artifacts {
        for a in arts {
            if !cp.generated_artifacts.contains(&a) {
                cp.generated_artifacts.push(a);
            }
        }
    }
    if let Some(errs) = payload.detected_errors {
        cp.detected_errors = errs.into_iter().map(|e| oauth::redact_secrets(&e)).collect();
    }
    if let Some(pending) = payload.pending_operations {
        cp.pending_operations = pending;
    }
    if let Some(next_act) = payload.next_required_action {
        cp.next_required_action = if next_act.trim().is_empty() { None } else { Some(next_act) };
    }
    if let Some(acc) = payload.active_account_id {
        cp.active_account_id = Some(acc);
    }
    if let Some(prov) = payload.active_provider {
        cp.active_provider = Some(prov);
    }
    if let Some(model) = payload.active_model {
        cp.active_model = Some(model);
    }

    cp.updated_at = now;
    let detail = format!("status={} steps={} ops={}", cp.status, cp.plan_steps.len(), cp.completed_operations.len());
    let active_acc = cp.active_account_id.clone();
    append_journal(
        &mut cp,
        "checkpoint_saved",
        &detail,
        active_acc.as_deref(),
    );
    write_secure_json(&path, &cp)?;
    update_index_unlocked(&cp)?;
    Ok(cp)
}

pub fn get_task(task_id: &str) -> Result<TaskCheckpoint, String> {
    let path = task_file_path(task_id)?;
    read_json_file::<TaskCheckpoint>(&path).ok_or_else(|| "Чекпоинт задачи не найден".to_string())
}

pub fn list_tasks(only_recoverable: bool) -> Result<Value, String> {
    let idx_path = index_file_path()?;
    let index = read_json_file::<TaskIndex>(&idx_path).unwrap_or_default();
    let entries: Vec<&TaskIndexEntry> = index
        .entries
        .iter()
        .filter(|e| {
            !only_recoverable || matches!(e.status.as_str(), "active" | "interrupted" | "paused")
        })
        .collect();
    Ok(json!({ "tasks": entries, "count": entries.len() }))
}

/// Checks if an irreversible or already-completed operation was executed for this task.
pub fn find_completed_operation(task_id: &str, fingerprint: &str) -> Option<CompletedOperation> {
    let cp = get_task(task_id).ok()?;
    cp.completed_operations
        .into_iter()
        .find(|op| op.fingerprint == fingerprint)
}

#[derive(Debug, Clone, Deserialize)]
pub struct RecordOperationPayload {
    pub task_id: String,
    pub kind: String,
    pub target: String,
    #[serde(default)]
    pub content: Option<String>,
    pub result_summary: String,
    #[serde(default)]
    pub irreversible: bool,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub modified_file: Option<String>,
    #[serde(default)]
    pub artifact: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub test_passed: Option<bool>,
}

pub fn record_operation(payload: RecordOperationPayload) -> Result<TaskCheckpoint, String> {
    let _guard = continuity_lock().lock().unwrap_or_else(|e| e.into_inner());
    let path = task_file_path(&payload.task_id)?;
    let mut cp = read_json_file::<TaskCheckpoint>(&path)
        .ok_or_else(|| "Задача не найдена для записи операции".to_string())?;
    let now = now_unix_secs();
    let fp = compute_operation_fingerprint(&payload.kind, &payload.target, payload.content.as_deref());
    let op_id = format!("op_{}_{}", now, &fp[..8]);

    // Deduplicate by fingerprint
    if !cp.completed_operations.iter().any(|o| o.fingerprint == fp) {
        cp.completed_operations.push(CompletedOperation {
            op_id: op_id.clone(),
            fingerprint: fp.clone(),
            kind: payload.kind.clone(),
            target: payload.target.clone(),
            result_summary: oauth::redact_secrets(&payload.result_summary).chars().take(600).collect(),
            irreversible: payload.irreversible,
            account_id: payload.account_id.clone(),
            timestamp: now,
        });
        if cp.completed_operations.len() > MAX_COMPLETED_OPS {
            let drop_n = cp.completed_operations.len() - MAX_COMPLETED_OPS;
            cp.completed_operations.drain(0..drop_n);
        }
    }

    // Remove matching pending operation if present
    cp.pending_operations
        .retain(|p| !(p.kind == payload.kind && p.target == payload.target));

    cp.tool_calls.push(ToolExecutionRecord {
        tool_name: payload.kind.clone(),
        args_summary: oauth::redact_secrets(&payload.target).chars().take(240).collect(),
        ok: payload.error.is_none(),
        output_summary: oauth::redact_secrets(&payload.result_summary).chars().take(400).collect(),
        timestamp: now,
    });
    if cp.tool_calls.len() > MAX_TOOL_CALLS {
        let drop_n = cp.tool_calls.len() - MAX_TOOL_CALLS;
        cp.tool_calls.drain(0..drop_n);
    }

    if let Some(f) = payload.modified_file.filter(|s| !s.trim().is_empty()) {
        if !cp.modified_files.contains(&f) {
            cp.modified_files.push(f);
        }
    }
    if let Some(a) = payload.artifact.filter(|s| !s.trim().is_empty()) {
        if !cp.generated_artifacts.contains(&a) {
            cp.generated_artifacts.push(a);
        }
    }
    if let Some(err) = payload.error.filter(|s| !s.trim().is_empty()) {
        cp.detected_errors.push(oauth::redact_secrets(&err).chars().take(400).collect());
        if cp.detected_errors.len() > 20 {
            let drop_n = cp.detected_errors.len() - 20;
            cp.detected_errors.drain(0..drop_n);
        }
    }
    if let Some(passed) = payload.test_passed {
        cp.test_results.push(TestResultRecord {
            command: payload.target.clone(),
            passed,
            summary: oauth::redact_secrets(&payload.result_summary).chars().take(300).collect(),
            timestamp: now,
        });
        if cp.test_results.len() > 20 {
            let drop_n = cp.test_results.len() - 20;
            cp.test_results.drain(0..drop_n);
        }
    }

    cp.updated_at = now;
    append_journal(
        &mut cp,
        "operation_completed",
        &format!("{} {} (fp={})", payload.kind, payload.target, &fp[..8]),
        payload.account_id.as_deref(),
    );
    write_secure_json(&path, &cp)?;
    update_index_unlocked(&cp)?;
    Ok(cp)
}

pub fn record_account_handoff(
    task_id: &str,
    from_account: &str,
    to_account: &str,
    from_provider: &str,
    to_provider: &str,
    reason: &str,
) -> Result<TaskCheckpoint, String> {
    let _guard = continuity_lock().lock().unwrap_or_else(|e| e.into_inner());
    let path = task_file_path(task_id)?;
    let mut cp = read_json_file::<TaskCheckpoint>(&path)
        .ok_or_else(|| "Задача не найдена для передачи аккаунту".to_string())?;
    let now = now_unix_secs();
    cp.account_handoffs.push(AccountHandoffRecord {
        from_account: from_account.to_string(),
        to_account: to_account.to_string(),
        from_provider: from_provider.to_string(),
        to_provider: to_provider.to_string(),
        reason: reason.to_string(),
        timestamp: now,
    });
    cp.active_account_id = Some(to_account.to_string());
    cp.active_provider = Some(to_provider.to_string());
    cp.updated_at = now;
    append_journal(
        &mut cp,
        "account_handoff",
        &format!("{} ({}) -> {} ({}): {}", from_account, from_provider, to_account, to_provider, reason),
        Some(to_account),
    );
    write_secure_json(&path, &cp)?;
    update_index_unlocked(&cp)?;
    Ok(cp)
}

/// Builds a compact, structured handoff block for the next AI model/account after failover or crash recovery.
/// Explicitly instructs the model NOT to restart the task or repeat completed irreversible operations.
pub fn build_handoff_context(task_id: &str, workspace_brief: Option<&str>) -> Result<String, String> {
    let cp = get_task(task_id)?;
    let mut out = String::new();
    out.push_str("=== PRISM TASK CONTINUITY CHECKPOINT (DO NOT RESTART FROM SCRATCH) ===\n");
    out.push_str(&format!("Task ID: {} | Status: {}\n", cp.task_id, cp.status));
    out.push_str(&format!("Original Request: {}\n", cp.original_request));

    if let Some(ws) = cp.workspace_path.as_deref() {
        out.push_str(&format!("Workspace: {}\n", ws));
    }
    if !cp.conversation_summary.is_empty() {
        out.push_str(&format!("Progress Summary: {}\n", cp.conversation_summary));
    }
    if !cp.plan_steps.is_empty() {
        out.push_str("Plan Steps:\n");
        for step in &cp.plan_steps {
            out.push_str(&format!("- [{}] {}\n", step.status, step.title));
        }
    }
    if !cp.completed_operations.is_empty() {
        out.push_str("ALREADY COMPLETED OPERATIONS (DO NOT RE-EXECUTE):\n");
        for op in cp.completed_operations.iter().rev().take(15).rev() {
            let tag = if op.irreversible { " [IRREVERSIBLE]" } else { "" };
            out.push_str(&format!(
                "- {} `{}`{} -> {}\n",
                op.kind, op.target, tag, op.result_summary
            ));
        }
    }
    if !cp.modified_files.is_empty() {
        out.push_str(&format!("Modified Files: {}\n", cp.modified_files.join(", ")));
    }
    if !cp.generated_artifacts.is_empty() {
        out.push_str(&format!("Generated Artifacts: {}\n", cp.generated_artifacts.join(", ")));
    }
    if !cp.test_results.is_empty() {
        out.push_str("Recent Test Results:\n");
        for tr in cp.test_results.iter().rev().take(5).rev() {
            out.push_str(&format!(
                "- [{}] `{}`: {}\n",
                if tr.passed { "PASS" } else { "FAIL" },
                tr.command,
                tr.summary
            ));
        }
    }
    if !cp.detected_errors.is_empty() {
        out.push_str("Detected Errors:\n");
        for err in cp.detected_errors.iter().rev().take(5).rev() {
            out.push_str(&format!("- {}\n", err));
        }
    }
    if !cp.pending_operations.is_empty() {
        out.push_str("Pending Operations:\n");
        for p in &cp.pending_operations {
            out.push_str(&format!("- {} `{}`\n", p.kind, p.target));
        }
    }
    if let Some(next_act) = cp.next_required_action.as_deref() {
        out.push_str(&format!("Next Required Action: {}\n", next_act));
    }
    if let Some(ws_brief) = workspace_brief.filter(|s| !s.trim().is_empty()) {
        out.push_str("\nWorkspace State:\n");
        out.push_str(ws_brief);
        out.push('\n');
    }
    out.push_str("=== CONTINUE EXACTLY FROM WHERE THE PREVIOUS MODEL STOPPED ===\n");
    Ok(out)
}

pub fn mark_active_tasks_interrupted_on_startup() -> usize {
    let _guard = continuity_lock().lock().unwrap_or_else(|e| e.into_inner());
    let Ok(idx_path) = index_file_path() else {
        return 0;
    };
    let mut index = read_json_file::<TaskIndex>(&idx_path).unwrap_or_default();
    let mut count = 0usize;
    for entry in &mut index.entries {
        if entry.status == "active" {
            if let Ok(path) = task_file_path(&entry.task_id) {
                if let Some(mut cp) = read_json_file::<TaskCheckpoint>(&path) {
                    cp.status = "interrupted".to_string();
                    cp.updated_at = now_unix_secs();
                    append_journal(&mut cp, "app_restart_recovery", "Marked interrupted on startup for safe resumption", None);
                    let _ = write_secure_json(&path, &cp);
                    entry.status = "interrupted".to_string();
                    count += 1;
                }
            }
        }
    }
    if count > 0 {
        let _ = write_secure_json(&idx_path, &index);
    }
    count
}

pub fn complete_task(task_id: &str, final_status: &str) -> Result<TaskCheckpoint, String> {
    let _guard = continuity_lock().lock().unwrap_or_else(|e| e.into_inner());
    let path = task_file_path(task_id)?;
    let mut cp = read_json_file::<TaskCheckpoint>(&path)
        .ok_or_else(|| "Задача не найдена".to_string())?;
    cp.status = match final_status {
        "completed" | "failed" | "paused" | "interrupted" => final_status.to_string(),
        _ => "completed".to_string(),
    };
    cp.updated_at = now_unix_secs();
    let st_detail = format!("status={}", cp.status);
    let active_acc = cp.active_account_id.clone();
    append_journal(&mut cp, "status_changed", &st_detail, active_acc.as_deref());
    write_secure_json(&path, &cp)?;
    update_index_unlocked(&cp)?;
    Ok(cp)
}

pub fn delete_task(task_id: &str) -> Result<Value, String> {
    let _guard = continuity_lock().lock().unwrap_or_else(|e| e.into_inner());
    let path = task_file_path(task_id)?;
    let _ = fs::remove_file(&path);
    let idx_path = index_file_path()?;
    let mut index = read_json_file::<TaskIndex>(&idx_path).unwrap_or_default();
    index.entries.retain(|e| e.task_id != task_id);
    let _ = write_secure_json(&idx_path, &index);
    Ok(json!({ "ok": true, "deleted": task_id }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_temp_dir<F: FnOnce()>(f: F) {
        let suffix = oauth::random_urlsafe(6).unwrap_or_else(|_| "cont".to_string());
        let dir = std::env::temp_dir().join(format!("prism_cont_test_{}", suffix));
        let _ = fs::create_dir_all(&dir);
        crate::config::set_test_data_dir(Some(dir.clone()));
        f();
        crate::config::set_test_data_dir(None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn task_checkpoint_handoff_prevents_duplicates_and_recovers_after_restart() {
        with_temp_dir(|| {
            let cp = create_or_update_task(UpsertTaskPayload {
                task_id: Some("task_demo_01".into()),
                original_request: Some("Upgrade auth and run cargo test".into()),
                workspace_path: Some("/tmp/demo-project".into()),
                plan_steps: Some(vec![
                    TaskPlanStep { id: "s1".into(), title: "Patch auth".into(), status: "completed".into(), ..Default::default() },
                    TaskPlanStep { id: "s2".into(), title: "Run tests".into(), status: "pending".into(), ..Default::default() },
                ]),
                next_required_action: Some("Execute cargo test".into()),
                ..Default::default()
            })
            .expect("create task");
            assert_eq!(cp.status, "active");

            // Record an irreversible operation
            let fp = compute_operation_fingerprint("write_file", "src/auth.rs", Some("fn auth() {}"));
            record_operation(RecordOperationPayload {
                task_id: "task_demo_01".into(),
                kind: "write_file".into(),
                target: "src/auth.rs".into(),
                content: Some("fn auth() {}".into()),
                result_summary: "Wrote 12 bytes".into(),
                irreversible: true,
                account_id: Some("acc_openai_1".into()),
                modified_file: Some("src/auth.rs".into()),
                artifact: None,
                error: None,
                test_passed: None,
            })
            .expect("record op");

            // Duplicate check MUST detect completed operation
            let dup = find_completed_operation("task_demo_01", &fp).expect("must find duplicate");
            assert!(dup.irreversible);
            assert_eq!(dup.result_summary, "Wrote 12 bytes");

            // Simulate account failover handoff
            record_account_handoff(
                "task_demo_01",
                "acc_openai_1",
                "acc_openai_2",
                "openai",
                "openai",
                "RATE_LIMIT",
            )
            .expect("handoff");

            let brief = build_handoff_context("task_demo_01", None).expect("handoff brief");
            assert!(brief.contains("DO NOT RESTART FROM SCRATCH"));
            assert!(brief.contains("ALREADY COMPLETED OPERATIONS"));
            assert!(brief.contains("src/auth.rs"));
            assert!(brief.contains("Execute cargo test"));

            // Simulate crash/app restart
            let recovered = mark_active_tasks_interrupted_on_startup();
            assert_eq!(recovered, 1);
            let after = get_task("task_demo_01").unwrap();
            assert_eq!(after.status, "interrupted");
            assert_eq!(after.account_handoffs.len(), 1);
        });
    }
}

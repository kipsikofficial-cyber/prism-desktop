// Prism 7.0 — Persistent Account-Independent Workspace State & Snapshots.
// Keeps working directory, git state/diffs, terminal history, test results, environment info,
// and file snapshots isolated per workspace and completely independent of AI accounts/providers.
// Explicitly excludes credentials and private secret files during workspace handoffs.
use crate::config::{now_unix_secs, prism_data_dir, read_json_file, write_secure_json};
use crate::oauth;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use std::sync::{Mutex, OnceLock};
use walkdir::WalkDir;

const MAX_TERMINAL_HISTORY: usize = 80;
const MAX_DIFF_CHARS: usize = 12_000;
const MAX_SNAPSHOT_FILES: usize = 180;
const MAX_SNAPSHOT_FILE_BYTES: u64 = 512 * 1024;
const MAX_SNAPSHOT_TOTAL_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TerminalHistoryItem {
    pub command: String,
    pub cwd: String,
    pub exit_code: i32,
    pub ok: bool,
    pub output_excerpt: String,
    #[serde(default)]
    pub account_id: Option<String>,
    pub timestamp: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GitWorkspaceSnapshot {
    pub is_git_repo: bool,
    pub branch: String,
    pub head_commit: Option<String>,
    pub status_lines: Vec<String>,
    pub diff_stat: String,
    pub diff_excerpt: String,
    pub captured_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WorkspaceSnapshotMeta {
    pub snapshot_id: String,
    pub label: String,
    pub file_count: usize,
    pub git_branch: Option<String>,
    pub git_head: Option<String>,
    pub linked_task_id: Option<String>,
    pub created_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PersistentWorkspaceState {
    pub workspace_id: String,
    pub workspace_path: String,
    #[serde(default)]
    pub modified_files: Vec<String>,
    #[serde(default)]
    pub generated_artifacts: Vec<String>,
    #[serde(default)]
    pub git: GitWorkspaceSnapshot,
    #[serde(default)]
    pub terminal_history: Vec<TerminalHistoryItem>,
    #[serde(default)]
    pub env_summary: Value,
    #[serde(default)]
    pub test_results: Vec<Value>,
    #[serde(default)]
    pub task_checkpoint_ids: Vec<String>,
    #[serde(default)]
    pub snapshots: Vec<WorkspaceSnapshotMeta>,
    pub updated_at: u64,
}

fn ws_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// Stable short hash ID for a workspace path (for project-isolated storage & sandbox naming).
pub fn workspace_id_for_path(ws: &Path) -> String {
    let canon = ws.canonicalize().unwrap_or_else(|_| ws.to_path_buf());
    let norm = canon.to_string_lossy().to_string();
    let digest = oauth::sha256(norm.as_bytes());
    let mut hex = String::with_capacity(16);
    for b in &digest[..8] {
        hex.push_str(&format!("{:02x}", b));
    }
    hex
}

fn workspace_store_dir(ws: &Path) -> Result<PathBuf, String> {
    let id = workspace_id_for_path(ws);
    let dir = prism_data_dir()?.join("workspaces").join(id);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    Ok(dir)
}

/// Strictly identifies sensitive files that must NEVER be exported or included in workspace handoffs.
pub fn is_sensitive_workspace_path(rel_path: &str) -> bool {
    let norm = rel_path.replace('\\', "/").to_ascii_lowercase();
    let file_name = norm.rsplit('/').next().unwrap_or(&norm);
    if file_name == ".env"
        || file_name.starts_with(".env.")
        || file_name.ends_with(".pem")
        || file_name.ends_with(".key")
        || file_name.ends_with(".p12")
        || file_name.ends_with(".pfx")
        || file_name.ends_with(".kdbx")
        || file_name == "id_rsa"
        || file_name == "id_ed25519"
        || file_name == "credentials.json"
        || file_name == ".credentials.json"
        || file_name == "oauth_creds.json"
        || file_name == "accounts_secrets.json"
        || file_name == "services.json"
    {
        return true;
    }
    for seg in norm.split('/') {
        if matches!(seg, ".ssh" | ".gnupg" | ".aws" | ".kube" | "keychains") {
            return true;
        }
    }
    false
}

fn run_git_readonly(ws: &Path, args: &[&str]) -> Option<String> {
    let out = StdCommand::new("git")
        .args(args)
        .current_dir(ws)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

pub fn capture_git_snapshot(ws: &Path) -> GitWorkspaceSnapshot {
    let now = now_unix_secs();
    let is_repo = run_git_readonly(ws, &["rev-parse", "--is-inside-work-tree"])
        .map(|s| s.trim() == "true")
        .unwrap_or(false);
    if !is_repo {
        return GitWorkspaceSnapshot {
            is_git_repo: false,
            branch: "local".to_string(),
            head_commit: None,
            status_lines: Vec::new(),
            diff_stat: String::new(),
            diff_excerpt: String::new(),
            captured_at: now,
        };
    }

    let branch = run_git_readonly(ws, &["rev-parse", "--abbrev-ref", "HEAD"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "HEAD".to_string());
    let head_commit = run_git_readonly(ws, &["rev-parse", "--short", "HEAD"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let status_raw = run_git_readonly(ws, &["status", "--porcelain"]).unwrap_or_default();
    let status_lines: Vec<String> = status_raw
        .lines()
        .map(|l| l.trim_end().to_string())
        .filter(|l| {
            let path_part = l.get(3..).unwrap_or(l).trim();
            !l.is_empty() && !is_sensitive_workspace_path(path_part)
        })
        .take(120)
        .collect();

    let diff_stat = run_git_readonly(ws, &["diff", "--stat"])
        .map(|s| oauth::redact_secrets(s.trim()))
        .unwrap_or_default();

    let diff_raw = run_git_readonly(ws, &["diff", "--unified=2"]).unwrap_or_default();
    let diff_excerpt: String = oauth::redact_secrets(&diff_raw)
        .chars()
        .take(MAX_DIFF_CHARS)
        .collect();

    GitWorkspaceSnapshot {
        is_git_repo: true,
        branch,
        head_commit,
        status_lines,
        diff_stat,
        diff_excerpt,
        captured_at: now,
    }
}

pub fn load_workspace_state(ws: &Path) -> Result<PersistentWorkspaceState, String> {
    let dir = workspace_store_dir(ws)?;
    let path = dir.join("state.json");
    let ws_id = workspace_id_for_path(ws);
    let mut st = read_json_file::<PersistentWorkspaceState>(&path).unwrap_or_else(|| PersistentWorkspaceState {
        workspace_id: ws_id.clone(),
        workspace_path: ws.to_string_lossy().to_string(),
        updated_at: now_unix_secs(),
        ..Default::default()
    });
    st.workspace_id = ws_id;
    st.workspace_path = ws.to_string_lossy().to_string();
    Ok(st)
}

pub fn capture_and_save_workspace_state(
    ws: &Path,
    env_summary: Option<Value>,
    linked_task_id: Option<&str>,
) -> Result<PersistentWorkspaceState, String> {
    let _guard = ws_lock().lock().unwrap_or_else(|e| e.into_inner());
    let dir = workspace_store_dir(ws)?;
    let path = dir.join("state.json");
    let mut st = load_workspace_state(ws)?;
    st.git = capture_git_snapshot(ws);
    if let Some(env_val) = env_summary {
        st.env_summary = env_val;
    }
    if let Some(tid) = linked_task_id.map(str::trim).filter(|s| !s.is_empty()) {
        if !st.task_checkpoint_ids.contains(&tid.to_string()) {
            st.task_checkpoint_ids.push(tid.to_string());
        }
    }
    // Extract modified paths from git status safely
    for line in &st.git.status_lines {
        if let Some(p) = line.get(3..).map(str::trim).filter(|s| !s.is_empty()) {
            if !is_sensitive_workspace_path(p) && !st.modified_files.contains(&p.to_string()) {
                st.modified_files.push(p.to_string());
            }
        }
    }
    st.updated_at = now_unix_secs();
    write_secure_json(&path, &st)?;
    Ok(st)
}

pub fn record_terminal_command(
    ws: &Path,
    command: &str,
    cwd: &Path,
    exit_code: i32,
    output: &str,
    account_id: Option<&str>,
) {
    let _guard = ws_lock().lock().unwrap_or_else(|e| e.into_inner());
    let Ok(dir) = workspace_store_dir(ws) else {
        return;
    };
    let path = dir.join("state.json");
    let Ok(mut st) = load_workspace_state(ws) else {
        return;
    };
    st.terminal_history.push(TerminalHistoryItem {
        command: oauth::redact_secrets(command).chars().take(500).collect(),
        cwd: cwd.to_string_lossy().to_string(),
        exit_code,
        ok: exit_code == 0,
        output_excerpt: oauth::redact_secrets(output).chars().take(1200).collect(),
        account_id: account_id.map(str::to_string),
        timestamp: now_unix_secs(),
    });
    if st.terminal_history.len() > MAX_TERMINAL_HISTORY {
        let drop_n = st.terminal_history.len() - MAX_TERMINAL_HISTORY;
        st.terminal_history.drain(0..drop_n);
    }
    st.updated_at = now_unix_secs();
    let _ = write_secure_json(&path, &st);
}

/// Creates a workspace snapshot (excluding sensitive files & build dirs) for safe recovery across account switches.
pub fn create_workspace_snapshot(
    ws: &Path,
    label: &str,
    linked_task_id: Option<&str>,
) -> Result<WorkspaceSnapshotMeta, String> {
    let _guard = ws_lock().lock().unwrap_or_else(|e| e.into_inner());
    let dir = workspace_store_dir(ws)?;
    let now = now_unix_secs();
    let rand = oauth::random_urlsafe(4)?;
    let clean: String = rand.chars().filter(|c| c.is_ascii_alphanumeric()).take(6).collect();
    let snap_id = format!("snap_{}_{}", now, clean.to_ascii_lowercase());
    let snap_root = dir.join("snapshots").join(&snap_id);
    let files_root = snap_root.join("files");
    fs::create_dir_all(&files_root).map_err(|e| e.to_string())?;

    let skip_dirs = [
        ".git",
        "node_modules",
        "target",
        ".build",
        ".next",
        "DerivedData",
        ".prism-checkpoints",
        "__pycache__",
        ".venv",
        "venv",
    ];

    let mut file_count = 0usize;
    let mut total_bytes = 0u64;
    for entry in WalkDir::new(ws)
        .max_depth(6)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            !skip_dirs.iter().any(|s| *s == name)
        })
        .flatten()
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(ws) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if is_sensitive_workspace_path(&rel_str) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.len() > MAX_SNAPSHOT_FILE_BYTES || total_bytes + meta.len() > MAX_SNAPSHOT_TOTAL_BYTES {
            continue;
        }
        if file_count >= MAX_SNAPSHOT_FILES {
            break;
        }
        let dst = files_root.join(rel);
        if let Some(p) = dst.parent() {
            let _ = fs::create_dir_all(p);
        }
        if fs::copy(entry.path(), &dst).is_ok() {
            file_count += 1;
            total_bytes += meta.len();
        }
    }

    let git = capture_git_snapshot(ws);
    let snap_meta = WorkspaceSnapshotMeta {
        snapshot_id: snap_id.clone(),
        label: if label.trim().is_empty() {
            "Workspace Snapshot".to_string()
        } else {
            label.trim().chars().take(80).collect()
        },
        file_count,
        git_branch: if git.is_git_repo { Some(git.branch.clone()) } else { None },
        git_head: git.head_commit.clone(),
        linked_task_id: linked_task_id.map(str::to_string),
        created_at: now,
    };
    write_secure_json(&snap_root.join("manifest.json"), &snap_meta)?;

    let mut st = load_workspace_state(ws)?;
    st.git = git;
    st.snapshots.insert(0, snap_meta.clone());
    st.snapshots.truncate(30);
    st.updated_at = now;
    write_secure_json(&dir.join("state.json"), &st)?;
    Ok(snap_meta)
}

pub fn restore_workspace_snapshot(ws: &Path, snapshot_id: &str) -> Result<Value, String> {
    let clean_id: String = snapshot_id
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if clean_id.is_empty() {
        return Err("Некорректный ID снимка".to_string());
    }
    let dir = workspace_store_dir(ws)?;
    let files_root = dir.join("snapshots").join(&clean_id).join("files");
    if !files_root.is_dir() {
        return Err("Снимок рабочего пространства не найден".to_string());
    }
    let mut restored = 0usize;
    for entry in WalkDir::new(&files_root).follow_links(false).into_iter().flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(&files_root) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if rel_str.contains("..") || is_sensitive_workspace_path(&rel_str) {
            continue;
        }
        let dst = ws.join(rel);
        if let Some(p) = dst.parent() {
            let _ = fs::create_dir_all(p);
        }
        fs::copy(entry.path(), &dst).map_err(|e| format!("Ошибка восстановления {}: {}", rel_str, e))?;
        restored += 1;
    }
    Ok(json!({ "ok": true, "snapshot_id": clean_id, "restored_files": restored }))
}

/// Builds a sanitized, secret-free workspace handoff brief for the next AI account/model.
pub fn build_workspace_handoff_brief(ws: &Path) -> Result<String, String> {
    let st = capture_and_save_workspace_state(ws, None, None)?;
    let mut out = String::new();
    out.push_str(&format!("Working Directory: {}\n", st.workspace_path));
    if st.git.is_git_repo {
        out.push_str(&format!(
            "Git Branch: {} (HEAD: {})\n",
            st.git.branch,
            st.git.head_commit.as_deref().unwrap_or("unknown")
        ));
        if !st.git.status_lines.is_empty() {
            out.push_str("Git Status:\n");
            for l in st.git.status_lines.iter().take(25) {
                out.push_str(&format!("  {}\n", l));
            }
        }
        if !st.git.diff_stat.is_empty() {
            out.push_str(&format!("Git Diff Stat:\n{}\n", st.git.diff_stat));
        }
    }
    if !st.terminal_history.is_empty() {
        out.push_str("Recent Terminal Commands:\n");
        for item in st.terminal_history.iter().rev().take(6).rev() {
            out.push_str(&format!(
                "- [exit={}] `{}`\n",
                item.exit_code, item.command
            ));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_excludes_secrets_and_restores_modified_files() {
        let suffix = oauth::random_urlsafe(6).unwrap_or_else(|_| "ws".to_string());
        let data_dir = std::env::temp_dir().join(format!("prism_ws_data_{}", suffix));
        let ws_dir = std::env::temp_dir().join(format!("prism_ws_proj_{}", suffix));
        let _ = fs::create_dir_all(&data_dir);
        let _ = fs::create_dir_all(&ws_dir);
        crate::config::set_test_data_dir(Some(data_dir.clone()));

        fs::write(ws_dir.join("app.rs"), "fn main() { println!(\"v1\"); }").unwrap();
        fs::write(ws_dir.join(".env"), "OPENAI_API_KEY=sk-secret-must-not-copy").unwrap();
        fs::write(ws_dir.join("private.pem"), "-----BEGIN PRIVATE KEY-----").unwrap();

        let snap = create_workspace_snapshot(&ws_dir, "Before refactor", Some("task_1")).expect("snapshot");
        assert_eq!(snap.file_count, 1); // Only app.rs, NEVER .env or private.pem!

        // Mutate app.rs and record terminal history with a secret that must be redacted
        fs::write(ws_dir.join("app.rs"), "BROKEN").unwrap();
        record_terminal_command(
            &ws_dir,
            "curl -H 'Authorization: Bearer sk-proj-supersecret123456'",
            &ws_dir,
            0,
            "ok",
            Some("acc_1"),
        );

        let st = load_workspace_state(&ws_dir).unwrap();
        assert_eq!(st.terminal_history.len(), 1);
        assert!(!st.terminal_history[0].command.contains("supersecret123456"));

        // Restore snapshot
        let res = restore_workspace_snapshot(&ws_dir, &snap.snapshot_id).expect("restore");
        assert_eq!(res["restored_files"], 1);
        assert_eq!(
            fs::read_to_string(ws_dir.join("app.rs")).unwrap(),
            "fn main() { println!(\"v1\"); }"
        );

        crate::config::set_test_data_dir(None);
        let _ = fs::remove_dir_all(&data_dir);
        let _ = fs::remove_dir_all(&ws_dir);
    }
}

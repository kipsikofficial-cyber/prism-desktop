// Проверка и автоматическая установка нужных инструментов в пользовательский каталог (без sudo и без тяжёлой сборки Homebrew).
use crate::oauth::redact_secrets;
use reqwest::Client;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;
use tokio::time::timeout;

#[cfg(not(target_os = "windows"))]
fn make_private_temp_dir(prefix: &str) -> Result<PathBuf, String> {
    let mut rnd = [0u8; 12];
    getrandom::getrandom(&mut rnd).map_err(|e| format!("RNG error: {e}"))?;
    let mut hex = String::with_capacity(24);
    for b in rnd {
        hex.push_str(&format!("{b:02x}"));
    }
    let dir = std::env::temp_dir().join(format!("{prefix}-{hex}"));
    fs::create_dir(&dir).map_err(|e| format!("Failed to create temp dir: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    Ok(dir)
}

pub fn extended_build_path() -> String {
    let base = crate::oauth::extended_path_env(None);
    let mut extras: Vec<String> = Vec::new();
    if let Some(home) = dirs::home_dir() {
        #[cfg(not(target_os = "windows"))]
        {
            for rel in [
                ".prism-black/tools/node/bin",
                ".npm-global/bin",
                ".cargo/bin",
                ".local/bin",
                "Library/Android/sdk/platform-tools",
                "Library/Android/sdk/cmdline-tools/latest/bin",
                "Android/Sdk/platform-tools",
                "flutter/bin",
            ] {
                let p = home.join(rel);
                if p.is_dir() {
                    extras.push(p.to_string_lossy().to_string());
                }
            }
        }
        #[cfg(target_os = "windows")]
        {
            for rel in [
                ".cargo\\bin",
                "AppData\\Roaming\\npm",
                "AppData\\Local\\Programs\\nodejs",
                "AppData\\Local\\PrismBlack\\tools\\node",
                "AppData\\Local\\Android\\Sdk\\platform-tools",
            ] {
                let p = home.join(rel);
                if p.is_dir() {
                    extras.push(p.to_string_lossy().to_string());
                }
            }
        }
    }
    #[cfg(target_os = "windows")]
    let sep = ";";
    #[cfg(not(target_os = "windows"))]
    let sep = ":";

    if extras.is_empty() {
        base
    } else if base.is_empty() {
        extras.join(sep)
    } else {
        format!("{}{sep}{base}", extras.join(sep))
    }
}

fn find_in_path(bin: &str, path_env: &str) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let exts: &[&str] = &["", ".exe", ".cmd", ".bat"];
    #[cfg(not(target_os = "windows"))]
    let exts: &[&str] = &[""];

    for dir in std::env::split_paths(path_env) {
        for ext in exts {
            let cand = dir.join(format!("{bin}{ext}"));
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

async fn probe_version(bin_path: &Path, args: &[&str], path_env: &str) -> Option<String> {
    let mut cmd = Command::new(bin_path);
    cmd.args(args)
        .env("PATH", path_env)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = timeout(Duration::from_secs(3), cmd.output()).await.ok()?.ok()?;
    let combined = if out.stdout.is_empty() {
        String::from_utf8_lossy(&out.stderr).to_string()
    } else {
        String::from_utf8_lossy(&out.stdout).to_string()
    };
    let line = combined.lines().find(|l| !l.trim().is_empty())?.trim();
    Some(line.chars().take(64).collect())
}

struct DepSpec {
    id: &'static str,
    name: &'static str,
    category: &'static str,
    bins: &'static [&'static str],
    args: &'static [&'static str],
    required: bool,
    auto_unix: bool,
    auto_win: bool,
    hint_unix: &'static str,
    hint_win: &'static str,
}

const DEPS: &[DepSpec] = &[
    DepSpec {
        id: "node",
        name: "Node.js",
        category: "core",
        bins: &["node"],
        args: &["-v"],
        required: true,
        auto_unix: true,
        auto_win: true,
        hint_unix: "Downloads official LTS tarball into ~/.prism-black/tools/node (no sudo)",
        hint_win: "Installs via winget (OpenJS.NodeJS.LTS)",
    },
    DepSpec {
        id: "npm",
        name: "npm",
        category: "core",
        bins: &["npm"],
        args: &["-v"],
        required: true,
        auto_unix: true,
        auto_win: true,
        hint_unix: "Bundled automatically with Node.js",
        hint_win: "Bundled automatically with Node.js",
    },
    DepSpec {
        id: "git",
        name: "Git",
        category: "core",
        bins: &["git"],
        args: &["--version"],
        required: false,
        auto_unix: true,
        auto_win: true,
        hint_unix: "Triggers macOS Xcode Command Line Tools installer",
        hint_win: "Installs via winget (Git.Git)",
    },
    DepSpec {
        id: "python3",
        name: "Python 3",
        category: "core",
        bins: &["python3", "python"],
        args: &["--version"],
        required: false,
        auto_unix: false,
        auto_win: true,
        hint_unix: "Download from python.org/downloads/macos",
        hint_win: "Installs via winget (Python.Python.3.12)",
    },
    DepSpec {
        id: "gemini_cli",
        name: "Gemini / Antigravity CLI",
        category: "ai",
        bins: &["agy", "gemini"],
        args: &["--version"],
        required: false,
        auto_unix: true,
        auto_win: true,
        hint_unix: "Installs @google/gemini-cli into ~/.npm-global",
        hint_win: "Installs @google/gemini-cli via npm",
    },
    DepSpec {
        id: "codex_cli",
        name: "OpenAI Codex CLI",
        category: "ai",
        bins: &["codex"],
        args: &["--version"],
        required: false,
        auto_unix: true,
        auto_win: true,
        hint_unix: "Installs @openai/codex into ~/.npm-global",
        hint_win: "Installs @openai/codex via npm",
    },
    DepSpec {
        id: "claude_cli",
        name: "Anthropic Claude CLI",
        category: "ai",
        bins: &["claude"],
        args: &["--version"],
        required: false,
        auto_unix: true,
        auto_win: true,
        hint_unix: "Installs @anthropic-ai/claude-code into ~/.npm-global",
        hint_win: "Installs @anthropic-ai/claude-code via npm",
    },
    DepSpec {
        id: "rust",
        name: "Rust / Cargo",
        category: "build",
        bins: &["cargo"],
        args: &["--version"],
        required: false,
        auto_unix: true,
        auto_win: true,
        hint_unix: "Installs via official rustup (no sudo)",
        hint_win: "Installs via winget (Rustlang.Rustup)",
    },
    DepSpec {
        id: "tauri_cli",
        name: "Tauri CLI v2",
        category: "build",
        bins: &["cargo-tauri"],
        args: &["--version"],
        required: false,
        auto_unix: true,
        auto_win: true,
        hint_unix: "Installs via cargo install tauri-cli --version ^2",
        hint_win: "Installs via cargo install tauri-cli --version ^2",
    },
    DepSpec {
        id: "java",
        name: "Java JDK (APK)",
        category: "build",
        bins: &["javac", "java"],
        args: &["-version"],
        required: false,
        auto_unix: false,
        auto_win: true,
        hint_unix: "Download Temurin JDK from adoptium.net for Android APK builds",
        hint_win: "Installs via winget (EclipseAdoptium.Temurin.21.JDK)",
    },
    DepSpec {
        id: "ffmpeg",
        name: "FFmpeg (Video)",
        category: "media",
        bins: &["ffmpeg"],
        args: &["-version"],
        required: false,
        auto_unix: false,
        auto_win: true,
        hint_unix: "Download static macOS binary from evermeet.cx/ffmpeg",
        hint_win: "Installs via winget (Gyan.FFmpeg)",
    },
];

pub async fn check_dependencies() -> Value {
    let path_env = extended_build_path();
    let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(4));
    let mut handles = Vec::with_capacity(DEPS.len());
    for spec in DEPS {
        let pe = path_env.clone();
        let sem_c = sem.clone();
        handles.push(tokio::spawn(async move {
            let _permit = sem_c.acquire_owned().await;
            let mut found: Option<PathBuf> = None;
            for b in spec.bins {
                if let Some(p) = find_in_path(b, &pe) {
                    found = Some(p);
                    break;
                }
            }
            let (installed, version, path_str) = if let Some(p) = found {
                let ver = probe_version(&p, spec.args, &pe).await.unwrap_or_else(|| "installed".to_string());
                (true, ver, p.to_string_lossy().to_string())
            } else {
                (false, String::new(), String::new())
            };
            #[cfg(target_os = "windows")]
            let (can_auto, hint) = (spec.auto_win, spec.hint_win);
            #[cfg(not(target_os = "windows"))]
            let (can_auto, hint) = (spec.auto_unix, spec.hint_unix);
            json!({
                "id": spec.id,
                "name": spec.name,
                "category": spec.category,
                "installed": installed,
                "version": version,
                "path": path_str,
                "required": spec.required,
                "can_auto_install": can_auto,
                "install_hint": hint
            })
        }));
    }
    let mut items = Vec::with_capacity(handles.len());
    for h in handles {
        if let Ok(v) = h.await {
            items.push(v);
        }
    }
    let missing_required = items
        .iter()
        .filter(|x| x.get("required").and_then(Value::as_bool) == Some(true) && x.get("installed").and_then(Value::as_bool) != Some(true))
        .count();
    json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "missing_required": missing_required,
        "items": items
    })
}

async fn run_install_cmd(program: &str, args: &[&str], path_env: &str, max_secs: u64) -> Result<String, String> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .env("PATH", path_env)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    crate::config::apply_proxy_env_tokio(&mut cmd);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = timeout(Duration::from_secs(max_secs), cmd.output())
        .await
        .map_err(|_| format!("Installer timed out after {max_secs}s"))?
        .map_err(|e| format!("Failed to launch {program}: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    if !out.status.success() {
        let tail: String = redact_secrets(if stderr.trim().is_empty() { &stdout } else { &stderr })
            .chars()
            .rev()
            .take(400)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        return Err(format!("Install failed (code {}): {}", out.status.code().unwrap_or(-1), tail.trim()));
    }
    Ok(stdout.lines().last().unwrap_or("OK").to_string())
}

#[cfg(not(target_os = "windows"))]
async fn install_node_unix(client: &Client) -> Result<String, String> {
    let home = dirs::home_dir().ok_or_else(|| "Home directory not found".to_string())?;
    let os_tag = if cfg!(target_os = "macos") { "darwin" } else { "linux" };
    let arch_tag = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        other => return Err(format!("Unsupported architecture for auto Node.js download: {other}")),
    };
    let idx_resp = client
        .get("https://nodejs.org/dist/index.json")
        .timeout(Duration::from_secs(25))
        .send()
        .await
        .map_err(|e| format!("Failed to fetch nodejs.org index: {e}"))?;
    let list: Value = idx_resp.json().await.map_err(|e| format!("Invalid nodejs.org index JSON: {e}"))?;
    let ver = list
        .as_array()
        .and_then(|arr| {
            arr.iter().find(|e| {
                e.get("lts").is_some_and(|l| l.is_string())
                    && e.get("version").and_then(Value::as_str).is_some()
            })
        })
        .and_then(|e| e.get("version").and_then(Value::as_str))
        .ok_or_else(|| "Could not locate Node.js LTS version".to_string())?
        .to_string();

    let archive_name = format!("node-{ver}-{os_tag}-{arch_tag}.tar.gz");
    let url = format!("https://nodejs.org/dist/{ver}/{archive_name}");
    let bytes = client
        .get(&url)
        .timeout(Duration::from_secs(180))
        .send()
        .await
        .map_err(|e| format!("Failed to download {archive_name}: {e}"))?
        .error_for_status()
        .map_err(|e| format!("Download failed: {e}"))?
        .bytes()
        .await
        .map_err(|e| e.to_string())?;

    let tmp_dir = make_private_temp_dir("prism-node")?;
    let tmp_file = tmp_dir.join(&archive_name);
    if let Err(e) = fs::write(&tmp_file, &bytes) {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(e.to_string());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp_file, fs::Permissions::from_mode(0o600));
    }
    let tools_dir = home.join(".prism-black").join("tools");
    let target_dir = tools_dir.join("node");
    let _ = fs::remove_dir_all(&target_dir);
    if let Err(e) = fs::create_dir_all(&target_dir) {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(e.to_string());
    }

    let tmp_str = tmp_file.to_string_lossy().to_string();
    let dst_str = target_dir.to_string_lossy().to_string();
    let res = run_install_cmd("tar", &["-xzf", &tmp_str, "-C", &dst_str, "--strip-components=1"], "/usr/bin:/bin", 120).await;
    let _ = fs::remove_dir_all(&tmp_dir);
    res?;
    Ok(format!("Node.js {ver} installed to {}", target_dir.display()))
}

pub async fn install_dependency(client: &Client, id: &str) -> Result<Value, String> {
    let path_env = extended_build_path();
    let msg = match id.trim() {
        "node" | "npm" => {
            #[cfg(not(target_os = "windows"))]
            {
                install_node_unix(client).await?
            }
            #[cfg(target_os = "windows")]
            {
                let _ = client;
                run_install_cmd(
                    "winget",
                    &["install", "-e", "--id", "OpenJS.NodeJS.LTS", "--silent", "--accept-package-agreements", "--accept-source-agreements"],
                    &path_env,
                    300,
                )
                .await?
            }
        }
        "gemini_cli" | "codex_cli" | "claude_cli" => {
            let pkg = match id.trim() {
                "gemini_cli" => "@google/gemini-cli",
                "codex_cli" => "@openai/codex",
                _ => "@anthropic-ai/claude-code",
            };
            let mut cur_path = path_env.clone();
            if find_in_path("npm", &cur_path).is_none() {
                #[cfg(not(target_os = "windows"))]
                {
                    let _ = install_node_unix(client).await?;
                    cur_path = extended_build_path();
                }
            }
            let npm_bin = find_in_path("npm", &cur_path)
                .ok_or_else(|| "npm not found — install Node.js first.".to_string())?;
            let npm_str = npm_bin.to_string_lossy().to_string();
            #[cfg(not(target_os = "windows"))]
            {
                let prefix = dirs::home_dir()
                    .ok_or_else(|| "Home directory not found".to_string())?
                    .join(".npm-global");
                let _ = fs::create_dir_all(&prefix);
                let pref_str = prefix.to_string_lossy().to_string();
                run_install_cmd(&npm_str, &["install", "-g", "--prefix", &pref_str, pkg], &cur_path, 300).await?;
            }
            #[cfg(target_os = "windows")]
            {
                run_install_cmd(&npm_str, &["install", "-g", pkg], &cur_path, 300).await?;
            }
            format!("Installed {pkg}")
        }
        "rust" => {
            #[cfg(target_os = "windows")]
            let _ = client;
            #[cfg(not(target_os = "windows"))]
            {
                let script = client
                    .get("https://sh.rustup.rs")
                    .timeout(Duration::from_secs(30))
                    .send()
                    .await
                    .map_err(|e| format!("Failed to fetch rustup: {e}"))?
                    .text()
                    .await
                    .map_err(|e| e.to_string())?;
                let tmp_dir = make_private_temp_dir("prism-rustup")?;
                let tmp = tmp_dir.join("rustup-init.sh");
                if let Err(e) = fs::write(&tmp, script) {
                    let _ = fs::remove_dir_all(&tmp_dir);
                    return Err(e.to_string());
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
                }
                let tmp_s = tmp.to_string_lossy().to_string();
                let r = run_install_cmd("/bin/sh", &[&tmp_s, "-y"], &path_env, 420).await;
                let _ = fs::remove_dir_all(&tmp_dir);
                r?;
                "Rust / Cargo installed via rustup".to_string()
            }
            #[cfg(target_os = "windows")]
            {
                run_install_cmd(
                    "winget",
                    &["install", "-e", "--id", "Rustlang.Rustup", "--silent", "--accept-package-agreements", "--accept-source-agreements"],
                    &path_env,
                    420,
                )
                .await?
            }
        }
        "tauri_cli" => {
            let cargo_bin = find_in_path("cargo", &path_env)
                .ok_or_else(|| "Cargo not found — install Rust first.".to_string())?;
            let cs = cargo_bin.to_string_lossy().to_string();
            run_install_cmd(&cs, &["install", "tauri-cli", "--version", "^2", "--locked"], &path_env, 600).await?;
            "Tauri CLI v2 installed".to_string()
        }
        "git" => {
            #[cfg(target_os = "macos")]
            {
                let _ = std::process::Command::new("xcode-select").arg("--install").spawn();
                "Opened macOS Xcode Command Line Tools installer dialog.".to_string()
            }
            #[cfg(target_os = "windows")]
            {
                run_install_cmd(
                    "winget",
                    &["install", "-e", "--id", "Git.Git", "--silent", "--accept-package-agreements", "--accept-source-agreements"],
                    &path_env,
                    300,
                )
                .await?
            }
            #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
            {
                return Err("Install Git with your system package manager.".to_string());
            }
        }
        "python3" | "java" | "ffmpeg" => {
            #[cfg(target_os = "windows")]
            {
                let pkg_id = match id.trim() {
                    "python3" => "Python.Python.3.12",
                    "java" => "EclipseAdoptium.Temurin.21.JDK",
                    _ => "Gyan.FFmpeg",
                };
                run_install_cmd(
                    "winget",
                    &["install", "-e", "--id", pkg_id, "--silent", "--accept-package-agreements", "--accept-source-agreements"],
                    &path_env,
                    360,
                )
                .await?
            }
            #[cfg(not(target_os = "windows"))]
            {
                let hint = match id.trim() {
                    "python3" => "Download Python 3 from https://www.python.org/downloads/macos/",
                    "java" => "Download Temurin JDK 21 from https://adoptium.net/",
                    _ => "Download static FFmpeg for macOS from https://evermeet.cx/ffmpeg/",
                };
                return Err(hint.to_string());
            }
        }
        other => return Err(format!("Unknown dependency id: {other}")),
    };
    let deps = check_dependencies().await;
    Ok(json!({ "ok": true, "id": id, "message": msg, "deps": deps }))
}

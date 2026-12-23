// Обновление Prism Black RU «на месте» из ZIP-архива без удаления приложения,
// чатов, настроек и активных CLI-сессий; общий CARGO_TARGET_DIR ускоряет повторные сборки.
// Проверяет архив на traversal/symlink-записи, identifier, понижение версии (semver),
// обязательный манифест CHECKSUMS.sha256, опциональный SHA-256 архива и опциональную подпись minisign.
use crate::oauth::{extended_path_env, posix_sq};
use serde_json::{json, Value};
use std::cmp::Ordering;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const APP_IDENTIFIER: &str = "local.prismblack.studio";

const REQUIRED_MANIFEST_FILES: &[&str] = &[
    "src-tauri/Cargo.toml",
    "src-tauri/tauri.conf.json",
    "src-tauri/src/lib.rs",
    "dist/index.html",
];

fn updater_root_dir() -> Result<PathBuf, String> {
    let base = dirs::config_dir()
        .or_else(dirs::data_local_dir)
        .ok_or_else(|| "Не удалось определить каталог данных пользователя".to_string())?;
    Ok(base.join("PrismBlackRU"))
}

fn shared_cargo_target_dir() -> Result<PathBuf, String> {
    Ok(updater_root_dir()?.join("cargo-target"))
}

fn persistent_source_dir() -> Result<PathBuf, String> {
    Ok(updater_root_dir()?.join("updater-src"))
}

fn detect_install_path() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Ok(exe) = std::env::current_exe() {
            for anc in exe.ancestors() {
                if anc.extension().and_then(|e| e.to_str()) == Some("app") {
                    let s = anc.to_string_lossy();
                    if s.starts_with("/Applications/")
                        || dirs::home_dir().is_some_and(|h| anc.starts_with(h.join("Applications")))
                    {
                        return anc.to_path_buf();
                    }
                }
            }
        }
        PathBuf::from("/Applications/Prism Black RU.app")
    }
    #[cfg(target_os = "windows")]
    {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(parent) = exe.parent() {
                return parent.to_path_buf();
            }
        }
        dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from("C:\\Program Files"))
            .join("Prism Black RU")
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        std::env::current_exe().unwrap_or_else(|_| PathBuf::from("prism-black-ru"))
    }
}

pub fn get_app_version_info() -> Value {
    let target_ok = shared_cargo_target_dir()
        .map(|d| d.join("release").is_dir())
        .unwrap_or(false);
    let install_path = detect_install_path();
    let cache_path = shared_cargo_target_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    json!({
        "version": APP_VERSION,
        "product": "Prism Black RU",
        "identifier": APP_IDENTIFIER,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "install_path": install_path.to_string_lossy(),
        "has_build_cache": target_ok,
        "cache_path": cache_path,
        "signature_mode": "sha256_manifest_optional_minisign"
    })
}

fn is_safe_archive_entry(entry: &str) -> bool {
    let trimmed = entry.trim();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.contains('\0') || trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return false;
    }
    if trimmed.len() >= 2 && trimmed.as_bytes()[1] == b':' {
        return false;
    }
    !trimmed.split(['/', '\\']).any(|seg| seg == "..")
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn parse_semver_triple(raw: &str) -> Option<(u64, u64, u64)> {
    let core = raw
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

fn compare_semver(a: &str, b: &str) -> Option<Ordering> {
    Some(parse_semver_triple(a)?.cmp(&parse_semver_triple(b)?))
}

fn compute_file_sha256(path: &Path) -> Result<String, String> {
    #[cfg(any(target_os = "macos", unix))]
    {
        let out = StdCommand::new("shasum")
            .args(["-a", "256", "--"])
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .or_else(|_| {
                StdCommand::new("sha256sum")
                    .arg("--")
                    .arg(path)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .output()
            })
            .map_err(|e| format!("Не удалось вычислить SHA-256: {e}"))?;
        if !out.status.success() {
            return Err(format!("Ошибка вычисления SHA-256 для {}.", path.display()));
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        let hex = stdout.split_whitespace().next().unwrap_or("").trim().to_ascii_lowercase();
        if !is_valid_sha256_hex(&hex) {
            return Err("Получен некорректный формат контрольной суммы SHA-256.".to_string());
        }
        Ok(hex)
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let out = StdCommand::new("powershell.exe")
            .env("PRISM_HASH_FILE", path)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "(Get-FileHash -LiteralPath $env:PRISM_HASH_FILE -Algorithm SHA256).Hash.ToLowerInvariant()",
            ])
            .creation_flags(0x0800_0000)
            .output()
            .map_err(|e| format!("Не удалось вычислить SHA-256: {e}"))?;
        if !out.status.success() {
            return Err(format!("Ошибка вычисления SHA-256 для {}.", path.display()));
        }
        let hex = String::from_utf8_lossy(&out.stdout).trim().to_ascii_lowercase();
        if !is_valid_sha256_hex(&hex) {
            return Err("Получен некорректный формат контрольной суммы SHA-256.".to_string());
        }
        Ok(hex)
    }
}

fn contains_symlink_recursive(dir: &Path) -> Result<bool, String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("Ошибка проверки распакованной папки: {e}"))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Ошибка чтения элемента архива: {e}"))?;
        let meta = fs::symlink_metadata(entry.path())
            .map_err(|e| format!("Ошибка проверки типа файла: {e}"))?;
        if meta.file_type().is_symlink() {
            return Ok(true);
        }
        if meta.is_dir() && contains_symlink_recursive(&entry.path())? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn collect_relative_files(root: &Path, cur: &Path, out: &mut Vec<String>) -> Result<(), String> {
    let entries = fs::read_dir(cur).map_err(|e| format!("Ошибка обхода файлов проекта: {e}"))?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_s = name.to_string_lossy();
        if name_s == ".DS_Store" || name_s == "__MACOSX" || name_s == "target" {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)
            .map_err(|e| format!("Ошибка чтения метаданных {}: {e}", name_s))?;
        if meta.file_type().is_symlink() {
            return Err(format!("Символическая ссылка в архиве запрещена: {name_s}"));
        }
        if meta.is_dir() {
            collect_relative_files(root, &path, out)?;
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|_| "Некорректный путь файла в архиве.".to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            out.push(rel);
        }
    }
    Ok(())
}

fn verify_checksum_manifest(project_root: &Path) -> Result<usize, String> {
    let manifest_path = project_root.join("CHECKSUMS.sha256");
    if !manifest_path.is_file() {
        return Err(
            "В архиве обновления отсутствует обязательный файл целостности CHECKSUMS.sha256."
                .to_string(),
        );
    }
    let raw = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("Не удалось прочитать CHECKSUMS.sha256: {e}"))?;
    let mut entries: Vec<(String, String)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((hex_part, path_part)) = trimmed.split_once("  ").or_else(|| trimmed.split_once(" *")) else {
            return Err(format!("Некорректная строка {} в CHECKSUMS.sha256.", idx + 1));
        };
        let expected_hex = hex_part.trim().to_ascii_lowercase();
        let rel = path_part.trim().replace('\\', "/");
        if !is_valid_sha256_hex(&expected_hex) || !is_safe_archive_entry(&rel) || rel == "CHECKSUMS.sha256" {
            return Err(format!("Недопустимая запись {} в CHECKSUMS.sha256.", idx + 1));
        }
        if !seen.insert(rel.clone()) {
            return Err(format!("Дублирующаяся запись «{rel}» в CHECKSUMS.sha256."));
        }
        entries.push((expected_hex, rel));
    }
    if entries.is_empty() {
        return Err("Файл CHECKSUMS.sha256 пуст и отклонён.".to_string());
    }
    for req in REQUIRED_MANIFEST_FILES {
        if !seen.contains(*req) {
            return Err(format!("В CHECKSUMS.sha256 отсутствует обязательный файл «{req}»."));
        }
    }

    let mut actual_files = Vec::new();
    collect_relative_files(project_root, project_root, &mut actual_files)?;
    for rel in actual_files {
        if rel == "CHECKSUMS.sha256" {
            continue;
        }
        if !seen.contains(&rel) {
            return Err(format!("Архив содержит файл вне манифеста CHECKSUMS.sha256: «{rel}»."));
        }
    }

    #[cfg(any(target_os = "macos", unix))]
    {
        let out = StdCommand::new("shasum")
            .args(["-a", "256", "-c", "CHECKSUMS.sha256"])
            .current_dir(project_root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output();
        if let Ok(res) = out {
            if res.status.success() {
                return Ok(entries.len());
            }
            let detail = String::from_utf8_lossy(&res.stdout)
                .lines()
                .find(|l| l.contains("FAILED"))
                .unwrap_or("несовпадение хэша")
                .trim()
                .to_string();
            return Err(format!("Проверка целостности CHECKSUMS.sha256 не пройдена: {detail}."));
        }
    }

    for (expected_hex, rel) in &entries {
        let full = project_root.join(rel);
        if !full.is_file() {
            return Err(format!("В архиве отсутствует файл «{rel}», указанный в CHECKSUMS.sha256."));
        }
        let actual = compute_file_sha256(&full)?;
        if actual != *expected_hex {
            return Err(format!("Несовпадение SHA-256 для файла «{rel}» — архив повреждён или изменён."));
        }
    }
    Ok(entries.len())
}

fn verify_optional_minisign(zip_path: &Path) -> Result<&'static str, String> {
    let mut sig_os = zip_path.as_os_str().to_os_string();
    sig_os.push(".minisig");
    let sig_path = PathBuf::from(sig_os);
    let env_pub = std::env::var("PRISM_UPDATE_PUBKEY").ok().map(PathBuf::from).filter(|p| p.is_file());
    let cfg_pub = updater_root_dir().ok().map(|d| d.join("updater-pubkey.pub")).filter(|p| p.is_file());
    let pub_path = env_pub.or(cfg_pub);

    let Some(pubkey) = pub_path else {
        return Ok("unsigned_local_source_zip");
    };
    if !sig_path.is_file() {
        return Err("Настроен открытый ключ minisign, но рядом с ZIP отсутствует файл подписи .minisig.".to_string());
    }
    let out = StdCommand::new("minisign")
        .arg("-Vm")
        .arg(zip_path)
        .arg("-p")
        .arg(&pubkey)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|_| "Настроен открытый ключ minisign, но утилита minisign не установлена.".to_string())?;
    if !out.status.success() {
        return Err("Цифровая подпись minisign архива недействительна — обновление отклонено.".to_string());
    }
    Ok("minisign_verified")
}

fn find_project_root(stage: &Path) -> Option<PathBuf> {
    if stage.join("src-tauri").join("Cargo.toml").is_file() && stage.join("dist").join("index.html").is_file() {
        return Some(stage.to_path_buf());
    }
    if let Ok(entries) = fs::read_dir(stage) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir()
                && p.join("src-tauri").join("Cargo.toml").is_file()
                && p.join("dist").join("index.html").is_file()
            {
                return Some(p);
            }
        }
    }
    None
}

fn copy_dir_filtered(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("Не удалось создать папку {}: {e}", dst.display()))?;
    let entries = fs::read_dir(src).map_err(|e| format!("Ошибка чтения {}: {e}", src.display()))?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_s = name.to_string_lossy();
        if name_s == "target" || name_s == ".DS_Store" || name_s == "__MACOSX" {
            continue;
        }
        let from = entry.path();
        let to = dst.join(&name);
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            return Err(format!("Обнаружена символическая ссылка «{name_s}» — обновление отклонено."));
        }
        if ft.is_dir() {
            copy_dir_filtered(&from, &to)?;
        } else if ft.is_file() {
            fs::copy(&from, &to).map_err(|e| format!("Ошибка копирования {}: {e}", name_s))?;
            #[cfg(unix)]
            if name_s.ends_with(".command") || name_s.ends_with(".sh") {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&to, fs::Permissions::from_mode(0o755));
            }
        }
    }
    Ok(())
}

fn read_archive_manifest(project_root: &Path) -> Result<(String, String), String> {
    let bytes = fs::read(project_root.join("src-tauri").join("tauri.conf.json"))
        .map_err(|e| format!("Не удалось прочитать src-tauri/tauri.conf.json: {e}"))?;
    let v: Value = serde_json::from_slice(&bytes)
        .map_err(|e| format!("Повреждён src-tauri/tauri.conf.json: {e}"))?;
    let identifier = v
        .get("identifier")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if identifier != APP_IDENTIFIER {
        return Err(format!(
            "Несовпадающий идентификатор приложения в архиве («{identifier}» вместо «{APP_IDENTIFIER}»)."
        ));
    }
    let version = v
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if version.is_empty() || parse_semver_triple(&version).is_none() {
        return Err(format!("Некорректная версия в архиве: «{version}»."));
    }
    Ok((identifier, version))
}

fn extract_and_validate_zip(zip_path: &Path, stage_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(stage_dir).map_err(|e| format!("Не удалось создать временную папку: {e}"))?;

    #[cfg(target_os = "macos")]
    {
        let mode_out = StdCommand::new("unzip")
            .args(["-Z"])
            .arg(zip_path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| format!("Не удалось запустить unzip: {e}"))?;
        if !mode_out.status.success() {
            return Err("Не удалось прочитать ZIP-архив — убедись, что файл скачался полностью.".to_string());
        }
        for line in String::from_utf8_lossy(&mode_out.stdout).lines() {
            let trimmed = line.trim_start();
            if let Some(first) = trimmed.chars().next() {
                if matches!(first, 'l' | 'c' | 'b' | 'p') && trimmed.len() >= 10 {
                    let mode_token = trimmed.split_whitespace().next().unwrap_or("");
                    if mode_token.len() == 10 {
                        return Err("Архив содержит символические ссылки или специальные файлы и отклонён.".to_string());
                    }
                }
            }
        }
        let list_out = StdCommand::new("unzip")
            .args(["-Z1"])
            .arg(zip_path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| format!("Не удалось проверить список файлов ZIP: {e}"))?;
        if !list_out.status.success() {
            return Err("Не удалось прочитать список файлов ZIP-архива.".to_string());
        }
        for line in String::from_utf8_lossy(&list_out.stdout).lines() {
            if !is_safe_archive_entry(line) {
                return Err("Архив содержит небезопасные пути и отклонён.".to_string());
            }
        }
        let st = StdCommand::new("unzip")
            .args(["-oq"])
            .arg(zip_path)
            .arg("-d")
            .arg(stage_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| format!("Ошибка распаковки архива: {e}"))?;
        if !st.status.success() {
            return Err("Ошибка при распаковке ZIP-архива.".to_string());
        }
        if contains_symlink_recursive(stage_dir)? {
            return Err("После распаковки обнаружены символические ссылки — архив отклонён.".to_string());
        }
        return Ok(());
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let ps_check = "Add-Type -AssemblyName System.IO.Compression.FileSystem; $z = [System.IO.Compression.ZipFile]::OpenRead($env:PRISM_ZIP); try { foreach ($e in $z.Entries) { $attr = [uint32]$e.ExternalAttributes; $mode = ($attr -shr 16) -band 0xF000; if ($mode -eq 0xA000 -or ($attr -band 0x400) -ne 0) { Write-Error 'SYMLINK_FORBIDDEN'; exit 2 }; Write-Output $e.FullName } } finally { $z.Dispose() }";
        let list_out = StdCommand::new("powershell.exe")
            .env("PRISM_ZIP", zip_path)
            .args(["-NoProfile", "-NonInteractive", "-Command", ps_check])
            .creation_flags(0x0800_0000)
            .output()
            .map_err(|e| format!("Не удалось проверить ZIP-архив: {e}"))?;
        if list_out.status.code() == Some(2) {
            return Err("Архив содержит символические ссылки и отклонён.".to_string());
        }
        if !list_out.status.success() {
            return Err("Не удалось прочитать ZIP-архив — проверь целостность файла.".to_string());
        }
        for line in String::from_utf8_lossy(&list_out.stdout).lines() {
            if !is_safe_archive_entry(line) {
                return Err("Архив содержит небезопасные пути и отклонён.".to_string());
            }
        }
        let st = StdCommand::new("powershell.exe")
            .env("PRISM_ZIP", zip_path)
            .env("PRISM_STAGE", stage_dir)
            .args(["-NoProfile", "-NonInteractive", "-Command", "Expand-Archive -LiteralPath $env:PRISM_ZIP -DestinationPath $env:PRISM_STAGE -Force"])
            .creation_flags(0x0800_0000)
            .status()
            .map_err(|e| format!("Ошибка распаковки ZIP-архива: {e}"))?;
        if !st.success() {
            return Err("PowerShell не удалось распаковать ZIP-архив.".to_string());
        }
        if contains_symlink_recursive(stage_dir)? {
            return Err("После распаковки обнаружены символические ссылки — архив отклонён.".to_string());
        }
        return Ok(());
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (zip_path, stage_dir);
        Err("Автообновление из ZIP поддерживается на macOS и Windows.".to_string())
    }
}

struct PreparedUpgrade {
    version: String,
    zip_sha256: String,
    verified_files: usize,
    signature_status: &'static str,
}

pub async fn upgrade_app_from_zip(
    explicit_path: Option<String>,
    expected_sha256: Option<String>,
    allow_downgrade: bool,
) -> Result<Value, String> {
    let zip_path = match explicit_path.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        Some(p) => PathBuf::from(p),
        None => {
            let picked = rfd::AsyncFileDialog::new()
                .set_title("Выбери ZIP-архив обновления Prism Black RU")
                .add_filter("ZIP-архив", &["zip"])
                .pick_file()
                .await;
            let Some(handle) = picked else {
                return Ok(json!({ "cancelled": true }));
            };
            handle.path().to_path_buf()
        }
    };

    if !zip_path.is_file()
        || zip_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref()
            != Some("zip")
    {
        return Err("Выбери существующий файл .zip с проектом Prism Black RU.".to_string());
    }

    let expected_clean = expected_sha256
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    if let Some(ref exp) = expected_clean {
        if !is_valid_sha256_hex(exp) {
            return Err("Ожидаемый SHA-256 архива должен содержать ровно 64 шестнадцатеричных символа.".to_string());
        }
    }

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let stage_dir = std::env::temp_dir().join(format!("prism_upgrade_stage_{stamp}"));
    let src_dir = persistent_source_dir()?;
    let prev_src_dir = src_dir.with_extension("prev");
    let target_dir = shared_cargo_target_dir()?;
    let install_dest = detect_install_path();

    let zp_clone = zip_path.clone();
    let st_clone = stage_dir.clone();
    let sd_clone = src_dir.clone();
    let prev_clone = prev_src_dir.clone();
    let prepared = tokio::task::spawn_blocking(move || -> Result<PreparedUpgrade, String> {
        let zip_sha256 = compute_file_sha256(&zp_clone)?;
        if let Some(ref exp) = expected_clean {
            if &zip_sha256 != exp {
                return Err("SHA-256 выбранного ZIP-архива не совпадает с указанным значением.".to_string());
            }
        }
        let signature_status = verify_optional_minisign(&zp_clone)?;

        let _ = fs::remove_dir_all(&st_clone);
        let extract_res = (|| -> Result<(String, usize), String> {
            extract_and_validate_zip(&zp_clone, &st_clone)?;
            let Some(proj_root) = find_project_root(&st_clone) else {
                return Err(
                    "Внутри ZIP не найден проект Prism Black RU (нужны src-tauri/Cargo.toml и dist/index.html)."
                        .to_string(),
                );
            };
            let (_id, ver) = read_archive_manifest(&proj_root)?;
            if !allow_downgrade && compare_semver(&ver, APP_VERSION) == Some(Ordering::Less) {
                return Err(format!(
                    "Понижение версии ({APP_VERSION} → {ver}) заблокировано. Включи разрешение на откат версии, если это намеренно."
                ));
            }
            let verified_files = verify_checksum_manifest(&proj_root)?;
            let _ = fs::remove_dir_all(&prev_clone);
            if sd_clone.exists() {
                fs::rename(&sd_clone, &prev_clone)
                    .map_err(|e| format!("Не удалось подготовить резервную копию исходников: {e}"))?;
            }
            if let Err(e) = copy_dir_filtered(&proj_root, &sd_clone) {
                let _ = fs::remove_dir_all(&sd_clone);
                if prev_clone.exists() {
                    let _ = fs::rename(&prev_clone, &sd_clone);
                }
                return Err(e);
            }
            Ok((ver, verified_files))
        })();
        let _ = fs::remove_dir_all(&st_clone);
        let (version, verified_files) = extract_res?;
        Ok(PreparedUpgrade {
            version,
            zip_sha256,
            verified_files,
            signature_status,
        })
    })
    .await
    .map_err(|_| "Внутренняя ошибка подготовки обновления".to_string())??;

    let new_ver = prepared.version;
    let path_env = extended_path_env(None);

    #[cfg(target_os = "macos")]
    {
        let script_path = std::env::temp_dir().join(format!("prism_upgrade_{stamp}.command"));
        let body = format!(
            "#!/bin/zsh\n\
set -euo pipefail\n\
SCRIPT_SELF={self_sq}\n\
ADMIN_HELPER=\"\"\n\
SRC_DIR={src_sq}\n\
PREV_SRC={prev_sq}\n\
BUILD_OK=0\n\
cleanup() {{\n\
  if [ -n \"$ADMIN_HELPER\" ] && [ -f \"$ADMIN_HELPER\" ]; then rm -f -- \"$ADMIN_HELPER\"; fi\n\
  if [ \"$BUILD_OK\" -eq 0 ] && [ -d \"$PREV_SRC\" ]; then\n\
    rm -rf -- \"$SRC_DIR\"\n\
    mv -- \"$PREV_SRC\" \"$SRC_DIR\" || true\n\
  fi\n\
  rm -f -- \"$SCRIPT_SELF\"\n\
}}\n\
trap cleanup EXIT\n\
export PATH={path_sq}\n\
if [ -f \"$HOME/.cargo/env\" ]; then source \"$HOME/.cargo/env\"; fi\n\
export CARGO_TARGET_DIR={tgt_sq}\n\
APP_DEST={dest_sq}\n\
mkdir -p \"$(dirname \"$CARGO_TARGET_DIR\")\"\n\
clear\n\
echo 'Prism Black RU — обновление на месте ({old_v} -> {new_v})'\n\
echo 'Манифест CHECKSUMS.sha256 проверен ({vfiles} файлов). Все чаты, настройки и аккаунты сохранятся.'\n\
echo ''\n\
if ! command -v cargo >/dev/null 2>&1; then\n\
  echo 'Ошибка: Rust (cargo) не найден. Установи его с https://rustup.rs и повтори обновление.'\n\
  read -k 1 '?Нажми любую клавишу для закрытия...'\n\
  exit 1\n\
fi\n\
if ! cargo tauri --version >/dev/null 2>&1; then\n\
  echo 'Устанавливаю tauri-cli v2...'\n\
  cargo install tauri-cli --version '^2' --locked\n\
fi\n\
cd \"$SRC_DIR\"\n\
echo 'Очищаю кэш пакета prism-black-ru и устаревший бандл...'\n\
cargo clean --manifest-path \"$SRC_DIR/src-tauri/Cargo.toml\" -p prism-black-ru >/dev/null 2>&1 || true\n\
rm -rf -- \"$CARGO_TARGET_DIR/release/bundle/macos/Prism Black RU.app\"\n\
echo 'Собираю обновлённое приложение (--locked)...'\n\
if ! cargo tauri build --bundles app -- --locked; then\n\
  echo 'Ошибка сборки — предыдущие исходники восстановлены.'\n\
  read -k 1 '?Нажми любую клавишу для закрытия...'\n\
  exit 1\n\
fi\n\
BUILT_APP=\"$CARGO_TARGET_DIR/release/bundle/macos/Prism Black RU.app\"\n\
if [ ! -f \"$BUILT_APP/Contents/Info.plist\" ]; then\n\
  echo 'Ошибка: собранный .app не найден — предыдущие исходники восстановлены.'\n\
  read -k 1 '?Нажми любую клавишу для закрытия...'\n\
  exit 1\n\
fi\n\
BUILT_VER=\"$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' \"$BUILT_APP/Contents/Info.plist\" 2>/dev/null || true)\"\n\
if [ -n \"$BUILT_VER\" ] && [ \"$BUILT_VER\" != \"{new_v}\" ]; then\n\
  echo \"Ошибка: собранная версия ($BUILT_VER) не совпадает с целевой ({new_v}).\"\n\
  read -k 1 '?Нажми любую клавишу для закрытия...'\n\
  exit 1\n\
fi\n\
ENT_FILE=\"$SRC_DIR/src-tauri/Entitlements.plist\"\n\
if [ -f \"$ENT_FILE\" ]; then\n\
  if ! codesign --force --deep --entitlements \"$ENT_FILE\" --sign - \"$BUILT_APP\"; then\n\
    echo 'Ошибка локальной подписи .app — отменяю установку.'\n\
    exit 1\n\
  fi\n\
else\n\
  if ! codesign --force --deep --sign - \"$BUILT_APP\"; then\n\
    echo 'Ошибка локальной подписи .app — отменяю установку.'\n\
    exit 1\n\
  fi\n\
fi\n\
echo 'Закрываю текущую версию и заменяю приложение...'\n\
osascript -e 'tell application \"Prism\" to quit' >/dev/null 2>&1 || true\n\
osascript -e 'tell application \"Prism Black RU\" to quit' >/dev/null 2>&1 || true\n\
sleep 1\n\
pkill -x 'Prism' >/dev/null 2>&1 || true\n\
pkill -x 'Prism Black RU' >/dev/null 2>&1 || true\n\
pkill -x 'prism-black-ru' >/dev/null 2>&1 || true\n\
sleep 0.5\n\
DEST_PARENT=\"$(dirname \"$APP_DEST\")\"\n\
mkdir -p \"$DEST_PARENT\" 2>/dev/null || true\n\
if [ -w \"$DEST_PARENT\" ]; then\n\
  if [ -d \"$APP_DEST\" ]; then\n\
    rm -rf -- \"${{APP_DEST}}.prev\"\n\
    mv -- \"$APP_DEST\" \"${{APP_DEST}}.prev\"\n\
  fi\n\
  if ditto \"$BUILT_APP\" \"$APP_DEST\" && [ -f \"$APP_DEST/Contents/Info.plist\" ]; then\n\
    rm -rf -- \"${{APP_DEST}}.prev\"\n\
  else\n\
    rm -rf -- \"$APP_DEST\"\n\
    [ -d \"${{APP_DEST}}.prev\" ] && mv -- \"${{APP_DEST}}.prev\" \"$APP_DEST\"\n\
    echo 'Ошибка копирования — предыдущая версия восстановлена.'\n\
    read -k 1 '?Нажми любую клавишу...'\n\
    exit 1\n\
  fi\n\
  xattr -dr com.apple.quarantine \"$APP_DEST\" >/dev/null 2>&1 || true\n\
else\n\
  echo 'Запрашиваю права администратора для обновления /Applications...'\n\
  ADMIN_HELPER=\"$(mktemp /tmp/prism_install_helper.XXXXXX)\"\n\
  chmod 700 \"$ADMIN_HELPER\"\n\
  cat <<'PRISM_ADMIN_EOF' > \"$ADMIN_HELPER\"\n\
#!/bin/zsh\n\
set -euo pipefail\n\
SRC_APP=\"$1\"\n\
DST_APP=\"$2\"\n\
PREV_APP=\"${{DST_APP}}.prev\"\n\
rm -rf -- \"$PREV_APP\"\n\
if [ -d \"$DST_APP\" ]; then mv -- \"$DST_APP\" \"$PREV_APP\"; fi\n\
if ditto \"$SRC_APP\" \"$DST_APP\"; then\n\
  rm -rf -- \"$PREV_APP\"\n\
  xattr -dr com.apple.quarantine \"$DST_APP\" >/dev/null 2>&1 || true\n\
else\n\
  rm -rf -- \"$DST_APP\"\n\
  if [ -d \"$PREV_APP\" ]; then mv -- \"$PREV_APP\" \"$DST_APP\"; fi\n\
  exit 1\n\
fi\n\
PRISM_ADMIN_EOF\n\
  if ! osascript - \"$ADMIN_HELPER\" \"$BUILT_APP\" \"$APP_DEST\" <<'PRISM_OSA_EOF'\n\
on run argv\n\
  set h to quoted form of item 1 of argv\n\
  set s to quoted form of item 2 of argv\n\
  set d to quoted form of item 3 of argv\n\
  do shell script \"/bin/zsh \" & h & \" \" & s & \" \" & d with administrator privileges\n\
end run\n\
PRISM_OSA_EOF\n\
  then\n\
    echo 'Установка с правами администратора отменена или завершилась ошибкой — предыдущая версия сохранена.'\n\
    read -k 1 '?Нажми любую клавишу...'\n\
    exit 1\n\
  fi\n\
fi\n\
BUILD_OK=1\n\
rm -rf -- \"$PREV_SRC\"\n\
echo ''\n\
echo 'Готово! Запускаю обновлённый Prism Black RU v{new_v}...'\n\
open -n \"$APP_DEST\"\n\
sleep 2\n",
            self_sq = posix_sq(&script_path.to_string_lossy()),
            path_sq = posix_sq(&path_env),
            src_sq = posix_sq(&src_dir.to_string_lossy()),
            prev_sq = posix_sq(&prev_src_dir.to_string_lossy()),
            tgt_sq = posix_sq(&target_dir.to_string_lossy()),
            dest_sq = posix_sq(&install_dest.to_string_lossy()),
            old_v = APP_VERSION,
            new_v = new_ver,
            vfiles = prepared.verified_files,
        );
        fs::write(&script_path, body).map_err(|e| format!("Не удалось создать скрипт обновления: {e}"))?;
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&script_path, fs::Permissions::from_mode(0o700));
        }
        let st = StdCommand::new("open")
            .args(["-a", "Terminal"])
            .arg(&script_path)
            .status()
            .map_err(|e| format!("Не удалось открыть Terminal для обновления: {e}"))?;
        if !st.success() {
            let _ = fs::remove_file(&script_path);
            return Err("Не удалось запустить окно Terminal.".to_string());
        }
    }

    #[cfg(target_os = "windows")]
    {
        let script_path = std::env::temp_dir().join(format!("prism_upgrade_{stamp}.cmd"));
        let safe_path = path_env.replace('%', "%%");
        let safe_src = src_dir.to_string_lossy().replace('%', "%%");
        let safe_prev = prev_src_dir.to_string_lossy().replace('%', "%%");
        let safe_tgt = target_dir.to_string_lossy().replace('%', "%%");
        let body = format!(
            "@echo off\r\nsetlocal\r\nchcp 65001 >nul\r\n\
set \"PATH={safe_path}\"\r\n\
set \"CARGO_TARGET_DIR={safe_tgt}\"\r\n\
set \"SRC_DIR={safe_src}\"\r\n\
set \"PREV_SRC={safe_prev}\"\r\n\
cd /d \"%SRC_DIR%\"\r\n\
echo Prism Black RU — обновление ({old_v} -^> {new_v}, проверено файлов: {vfiles})\r\n\
where cargo >nul 2>nul\r\n\
if errorlevel 1 (\r\n  echo Ошибка: Rust (cargo) не найден.\r\n  pause\r\n  exit /b 1\r\n)\r\n\
cargo clean --manifest-path \"%SRC_DIR%\\src-tauri\\Cargo.toml\" -p prism-black-ru >nul 2>nul\r\n\
if exist \"%CARGO_TARGET_DIR%\\release\\bundle\\nsis\" del /f /q \"%CARGO_TARGET_DIR%\\release\\bundle\\nsis\\*.exe\" >nul 2>nul\r\n\
cargo tauri build --bundles nsis -- --locked\r\n\
if errorlevel 1 (\r\n  echo Ошибка сборки обновления — восстанавливаю предыдущие исходники.\r\n  cd /d \"%TEMP%\"\r\n  if exist \"%PREV_SRC%\" (\r\n    rmdir /s /q \"%SRC_DIR%\" 2>nul\r\n    move \"%PREV_SRC%\" \"%SRC_DIR%\" >nul\r\n  )\r\n  pause\r\n  exit /b 1\r\n)\r\n\
set \"INSTALLER=\"\r\n\
for %%f in (\"%CARGO_TARGET_DIR%\\release\\bundle\\nsis\\*{new_v}*setup.exe\") do set \"INSTALLER=%%~ff\"\r\n\
if not defined INSTALLER (\r\n  for %%f in (\"%CARGO_TARGET_DIR%\\release\\bundle\\nsis\\*-setup.exe\") do set \"INSTALLER=%%~ff\"\r\n)\r\n\
if not defined INSTALLER (\r\n  echo Ошибка: установщик NSIS не найден.\r\n  pause\r\n  exit /b 1\r\n)\r\n\
taskkill /IM \"Prism Black RU.exe\" /F >nul 2>nul\r\n\
timeout /t 2 /nobreak >nul\r\n\
\"%INSTALLER%\" /S\r\n\
if errorlevel 1 (\r\n  echo Ошибка тихой установки обновления — резервные исходники сохранены.\r\n  pause\r\n  exit /b 1\r\n)\r\n\
if exist \"%PREV_SRC%\" rmdir /s /q \"%PREV_SRC%\" 2>nul\r\n\
echo Готово! Запускаю Prism Black RU v{new_v}...\r\n\
if exist \"%LOCALAPPDATA%\\Prism Black RU\\Prism Black RU.exe\" start \"\" \"%LOCALAPPDATA%\\Prism Black RU\\Prism Black RU.exe\"\r\n\
del /f /q \"%~f0\" >nul 2>nul\r\n",
            old_v = APP_VERSION,
            new_v = new_ver,
            vfiles = prepared.verified_files,
        );
        fs::write(&script_path, body).map_err(|e| format!("Не удалось создать скрипт обновления: {e}"))?;
        let st = StdCommand::new("powershell.exe")
            .env("PRISM_UPG_SCRIPT", &script_path)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Process -FilePath 'cmd.exe' -ArgumentList ('/D /C \"\"' + $env:PRISM_UPG_SCRIPT + '\"\"')",
            ])
            .status()
            .map_err(|e| format!("Не удалось открыть окно обновления Windows: {e}"))?;
        if !st.success() {
            let _ = fs::remove_file(&script_path);
            return Err("Не удалось запустить терминал обновления.".to_string());
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (path_env, src_dir, prev_src_dir, target_dir, stamp, &install_dest, &new_ver, prepared.verified_files);
        return Err("Автообновление из ZIP поддерживается на macOS и Windows.".to_string());
    }

    #[allow(unreachable_code)]
    Ok(json!({
        "started": true,
        "from_version": APP_VERSION,
        "to_version": new_ver,
        "identifier": APP_IDENTIFIER,
        "zip_sha256": prepared.zip_sha256,
        "verified_files": prepared.verified_files,
        "signature_status": prepared.signature_status,
        "install_path": install_dest.to_string_lossy(),
        "message": format!(
            "Запущено обновление {APP_VERSION} → {new_ver} (проверено файлов SHA-256: {}). После сборки приложение перезапустится автоматически.",
            prepared.verified_files
        )
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_blocks_downgrades_accurately() {
        assert_eq!(compare_semver("7.0.0", "6.0.2"), Some(std::cmp::Ordering::Greater));
        assert_eq!(compare_semver("6.0.2", "7.0.0"), Some(std::cmp::Ordering::Less));
        assert_eq!(compare_semver("7.0.0", "7.0.0"), Some(std::cmp::Ordering::Equal));
        assert_eq!(compare_semver("10.0.0", "6.0.2"), Some(std::cmp::Ordering::Greater));
    }

    #[test]
    fn archive_entry_safety_blocks_traversal_and_absolute_paths() {
        assert!(is_safe_archive_entry("Prism-Black-RU-7.0.0/dist/index.html"));
        assert!(!is_safe_archive_entry("../etc/passwd"));
        assert!(!is_safe_archive_entry("/etc/passwd"));
        assert!(!is_safe_archive_entry("C:\\Windows\\System32\\cmd.exe"));
        assert!(!is_safe_archive_entry("foo/../../bar"));
    }
}

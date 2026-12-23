use std::fs;
use std::path::Path;

fn emit_rerun_recursive(path: &Path) {
    println!("cargo:rerun-if-changed={}", path.display());
    if path.is_dir() {
        if let Ok(entries) = fs::read_dir(path) {
            let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
            paths.sort();
            for p in paths {
                let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
                if name == ".DS_Store" {
                    continue;
                }
                emit_rerun_recursive(&p);
            }
        }
    }
}

fn main() {
    // Recursively track every frontend file & subdirectory in ../dist so shared CARGO_TARGET_DIR
    // caches can NEVER embed stale HTML/CSS/JS/3D assets across updates or ZIP extractions.
    let dist_dir = Path::new("../dist");
    if dist_dir.exists() {
        emit_rerun_recursive(dist_dir);
    }
    println!("cargo:rerun-if-changed=tauri.conf.json");
    println!("cargo:rerun-if-changed=Entitlements.plist");
    println!("cargo:rerun-if-changed=Info.plist");
    tauri_build::build()
}

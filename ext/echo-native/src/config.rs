//! Application data directory layout and atomic `config.json` persistence.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use directories::ProjectDirs;

use crate::types::AppConfig;

/// Resolves the root `<app_data_dir>` for Echo and ensures subdirectories exist.
pub fn resolve_data_dir() -> Result<PathBuf> {
    if let Ok(env_dir) = std::env::var("ECHO_DATA_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            ensure_layout(&p)?;
            return Ok(p);
        }
    }

    if let Some(dir) = nsh_core::data_dir() {
        ensure_layout(&dir)?;
        return Ok(dir);
    }

    let proj = ProjectDirs::from("dev", "echo", "Echo")
        .context("failed to determine platform application data directory")?;
    let dir = proj.data_dir().to_path_buf();
    ensure_layout(&dir)?;
    Ok(dir)
}

/// Creates `<app_data_dir>`, `<app_data_dir>/audio`, and `<app_data_dir>/models`.
pub fn ensure_layout(data_dir: &Path) -> Result<()> {
    fs::create_dir_all(data_dir)
        .with_context(|| format!("failed to create data dir {}", data_dir.display()))?;
    fs::create_dir_all(data_dir.join("audio"))
        .with_context(|| format!("failed to create audio dir under {}", data_dir.display()))?;
    fs::create_dir_all(data_dir.join("models"))
        .with_context(|| format!("failed to create models dir under {}", data_dir.display()))?;
    Ok(())
}

/// Loads `config.json` from `data_dir`, returning defaults if missing or invalid.
pub fn load_config(data_dir: &Path) -> AppConfig {
    let path = data_dir.join("config.json");
    match fs::read_to_string(&path) {
        Ok(raw) => serde_json::from_str::<AppConfig>(&raw).unwrap_or_default(),
        Err(_) => AppConfig::default(),
    }
}

/// Atomically persists `config.json` inside `data_dir`.
pub fn save_config(data_dir: &Path, config: &AppConfig) -> Result<()> {
    ensure_layout(data_dir)?;
    let path = data_dir.join("config.json");
    let tmp_path = data_dir.join("config.json.tmp");
    let json = serde_json::to_string_pretty(config)?;
    fs::write(&tmp_path, json)
        .with_context(|| format!("failed to write {}", tmp_path.display()))?;
    fs::rename(&tmp_path, &path)
        .with_context(|| format!("failed to replace {}", path.display()))?;
    Ok(())
}

/// Computes total byte size of all regular files in a directory recursively.
pub fn dir_byte_size(dir: &Path) -> i64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total: i64 = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if let Ok(meta) = entry.metadata() {
            if meta.is_file() {
                total += meta.len() as i64;
            } else if meta.is_dir() {
                total += dir_byte_size(&path);
            }
        }
    }
    total
}

use std::path::PathBuf;

use anyhow::{Context, Result};
use directories::{ProjectDirs, UserDirs};

fn project() -> Result<ProjectDirs> {
    ProjectDirs::from("", "", "likes-sync").context("cannot resolve user profile directories")
}

/// %APPDATA%\likes-sync — settings.
pub fn config_dir() -> Result<PathBuf> {
    Ok(project()?.config_dir().to_path_buf())
}

/// %LOCALAPPDATA%\likes-sync — database, logs, models, secrets.
pub fn data_dir() -> Result<PathBuf> {
    Ok(project()?.data_local_dir().to_path_buf())
}

pub fn config_file() -> Result<PathBuf> {
    Ok(config_dir()?.join("settings.toml"))
}

pub fn db_file() -> Result<PathBuf> {
    Ok(data_dir()?.join("likes.sqlite3"))
}

pub fn secrets_file() -> Result<PathBuf> {
    Ok(data_dir()?.join("secrets.bin"))
}

pub fn logs_dir() -> Result<PathBuf> {
    Ok(data_dir()?.join("logs"))
}

pub fn models_dir() -> Result<PathBuf> {
    Ok(data_dir()?.join("models"))
}

/// Pictures\LikesSync; ~/Pictures/LikesSync when the system names no pictures folder
/// (Linux without xdg-user-dirs).
pub fn default_storage_root() -> PathBuf {
    let dirs = UserDirs::new();
    dirs.as_ref()
        .and_then(|u| u.picture_dir().map(|p| p.to_path_buf()))
        .or_else(|| dirs.as_ref().map(|u| u.home_dir().join("Pictures")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("LikesSync")
}

#[cfg(windows)]
pub const PIPE_NAME: &str = r"\\.\pipe\likes-sync";

/// Where the daemon listens for the UI: a named pipe on Windows, a Unix socket elsewhere.
#[cfg(windows)]
pub fn ipc_endpoint() -> String {
    PIPE_NAME.into()
}

#[cfg(unix)]
pub fn ipc_endpoint() -> String {
    runtime_dir().unwrap_or_else(|_| std::env::temp_dir()).join("ipc.sock").to_string_lossy().into_owned()
}

/// Per-user directory only this user can enter, for the socket and lock files:
/// $XDG_RUNTIME_DIR/likes-sync, or the data directory when there is none.
#[cfg(unix)]
pub fn runtime_dir() -> Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let dir = match std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_dir()) {
        Some(base) => base.join("likes-sync"),
        None => data_dir()?.join("run"),
    };
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    Ok(dir)
}

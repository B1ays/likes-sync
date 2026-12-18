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

pub fn default_storage_root() -> PathBuf {
    UserDirs::new()
        .and_then(|u| u.picture_dir().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("LikesSync")
}

pub const PIPE_NAME: &str = r"\\.\pipe\likes-sync";

use std::path::PathBuf;

use anyhow::{Context, Result};
use directories::{ProjectDirs, UserDirs};

/// Environment overrides, for servers and containers: settings, data (database,
/// secrets, models, logs) and the default folder for downloads.
pub const ENV_CONFIG_DIR: &str = "LIKES_SYNC_CONFIG_DIR";
pub const ENV_DATA_DIR: &str = "LIKES_SYNC_DATA_DIR";
pub const ENV_STORAGE_DIR: &str = "LIKES_SYNC_STORAGE_DIR";
/// The components that come with the program, when they are not next to it.
pub const ENV_COMPONENTS_DIR: &str = "LIKES_SYNC_COMPONENTS_DIR";

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Set when the data directory is overridden: keeps this copy's lock and IPC
/// endpoint apart from the desktop copy of the same user.
pub fn instance_tag() -> Option<String> {
    let dir = env_dir(ENV_DATA_DIR)?;
    // FNV-1a: the same value in every process, unlike a randomly keyed hasher
    let h = dir
        .to_string_lossy()
        .bytes()
        .fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    Some(format!("{:08x}", h as u32))
}

fn project() -> Result<ProjectDirs> {
    ProjectDirs::from("", "", "likes-sync").context("cannot resolve user profile directories")
}

/// %APPDATA%\likes-sync — settings.
pub fn config_dir() -> Result<PathBuf> {
    if let Some(d) = env_dir(ENV_CONFIG_DIR) {
        return Ok(d);
    }
    Ok(project()?.config_dir().to_path_buf())
}

/// %LOCALAPPDATA%\likes-sync — database, logs, models, secrets.
pub fn data_dir() -> Result<PathBuf> {
    if let Some(d) = env_dir(ENV_DATA_DIR) {
        return Ok(d);
    }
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

/// Components that come with the program: next to it, or where a package puts them.
/// Only read; what is downloaded goes to `models_dir`.
pub fn bundled_dir() -> Option<PathBuf> {
    if let Some(d) = env_dir(ENV_COMPONENTS_DIR) {
        return Some(d);
    }
    // a build to work on the program has nothing next to it
    #[cfg(debug_assertions)]
    let dir =
        Some(PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../packaging/components")));
    #[cfg(not(debug_assertions))]
    let dir = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join("components")));
    dir
}

/// Downloaded files waiting to be sorted.
pub fn incoming_dir() -> Result<PathBuf> {
    Ok(data_dir()?.join("incoming"))
}

/// Plugins, a folder each.
pub fn plugins_dir() -> Result<PathBuf> {
    Ok(data_dir()?.join("plugins"))
}

/// Which plugins are off, and what is left of the removed ones.
pub fn plugins_state_file() -> Result<PathBuf> {
    Ok(data_dir()?.join("plugins.toml"))
}

/// Where a plugin is unpacked and checked, next to the folder it moves to.
pub fn plugins_spare_dir() -> Result<PathBuf> {
    Ok(data_dir()?.join("plugins.tmp"))
}

/// Pictures\LikesSync; ~/Pictures/LikesSync when the system names no pictures folder
/// (Linux without xdg-user-dirs).
pub fn default_storage_root() -> PathBuf {
    if let Some(d) = env_dir(ENV_STORAGE_DIR) {
        return d;
    }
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
    match instance_tag() {
        Some(tag) => format!("{PIPE_NAME}-{tag}"),
        None => PIPE_NAME.into(),
    }
}

#[cfg(unix)]
pub fn ipc_endpoint() -> String {
    runtime_dir()
        .unwrap_or_else(|_| std::env::temp_dir())
        .join("ipc.sock")
        .to_string_lossy()
        .into_owned()
}

/// Per-user directory only this user can enter, for the socket and lock files:
/// $XDG_RUNTIME_DIR/likes-sync, or <data dir>/run when there is none or the
/// data directory is overridden.
#[cfg(unix)]
pub fn runtime_dir() -> Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_dir());
    let dir = match runtime {
        Some(base) if instance_tag().is_none() => base.join("likes-sync"),
        _ => data_dir()?.join("run"),
    };
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    Ok(dir)
}

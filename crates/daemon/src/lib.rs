//! The engine of Likes Sync: sync, sorting, storage, the IPC handler and the web
//! API. likes-sync runs it in the background with a tray icon (`--background`) or
//! as a server without a screen (`server`).

pub mod accounts;
pub mod app;
pub mod autostart;
mod browsers;
mod callback;
mod cancel;
mod components;
mod folders;
pub mod handler;
mod incoming;
pub mod library;
mod limits;
mod local;
mod looking;
mod moving;
mod plugins;
mod reading;
pub mod sync;
pub mod updates;
pub mod web;
mod words;

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;

pub use app::{App, Mode};
pub use moving::check_folders;

/// Starts the background work on the current Tokio runtime: the scheduler,
/// the web server, the classifier; the IPC server for the window on desktops.
pub fn start(app: &Arc<App>) {
    if !app.is_server() {
        app.callback.start();
        tokio::spawn(ipc_server(app.clone()));
    }
    tokio::spawn(scheduler(app.clone()));
    web::apply(app);
    // Desktop installation waits for an explicit choice in the shared UI.
    tokio::spawn(sync::unload_idle_classifier(app.clone(), Duration::from_secs(180)));
    components::initialize(app);
    tokio::spawn(library::find_copies(app.clone()));
    tokio::spawn(updates::watch(app.clone()));
}

async fn ipc_server(app: Arc<App>) {
    let events = app.events.clone();
    if let Err(e) = likes_ipc::serve(
        likes_core::paths::ipc_endpoint(),
        Arc::new(handler::IpcHandler(app.clone())),
        events,
    )
    .await
    {
        tracing::error!("IPC server stopped: {e:#}");
        (app.quit)();
    }
}

/// Runs a sync every `sync_interval_minutes` or when requested.
pub async fn scheduler(app: Arc<App>) {
    // first automatic sync shortly after start
    let mut next = Some(tokio::time::Instant::now() + Duration::from_secs(20));
    loop {
        let settings = app.settings();
        // nothing on schedule until the first-run steps are done
        let interval = if settings.onboarding { 0 } else { settings.sync_interval_minutes };
        if interval == 0 {
            next = None;
        } else if next.is_none() {
            next = Some(tokio::time::Instant::now() + Duration::from_secs(interval as u64 * 60));
        }
        let next_wall = next.map(|n| chrono::Utc::now() + (n - tokio::time::Instant::now()));
        app.update_status(|s| s.next_sync = next_wall);

        let manual = match next {
            Some(at) => tokio::select! {
                _ = tokio::time::sleep_until(at) => false,
                _ = app.wake.notified() => true,
            },
            None => {
                app.wake.notified().await;
                true
            }
        };
        let Some(cancel) = app.begin_sync(manual) else {
            // woken by a settings change: recompute the schedule
            next = None;
            continue;
        };
        app.update_status(|s| s.next_sync = None);
        let only = if manual { app.sync_only.lock().unwrap().take() } else { None };
        let running = app.syncing.lock().await;
        sync::run(&app, if manual { "manual" } else { "schedule" }, only, &cancel).await;
        drop(running);
        // one asked for meanwhile comes next: a local folder may have been added
        next = None;
    }
}

/// Starts this program again in the same mode (`args`) with `--after <pid>`; the new
/// copy waits until this one has exited.
pub fn respawn(args: &[&str]) -> std::io::Result<()> {
    let_go_of_image();
    std::process::Command::new(self_exe()?)
        .args(args)
        .arg("--after")
        .arg(std::process::id().to_string())
        .spawn()
        .map(|_| ())
}

/// The AppImage this program runs from. The variables alone do not tell: everything that
/// was started from another AppImage, a terminal say, has them too.
pub(crate) fn app_image() -> Option<std::path::PathBuf> {
    let mount = std::path::PathBuf::from(std::env::var_os("APPDIR")?).canonicalize().ok()?;
    let own = std::env::current_exe().ok()?.starts_with(mount);
    std::env::var_os("APPIMAGE").filter(|_| own && cfg!(unix)).map(Into::into)
}

/// The program to start again: the AppImage itself when running from one (its
/// mount goes away with this process), else this executable.
pub fn self_exe() -> std::io::Result<std::path::PathBuf> {
    app_image().map_or_else(std::env::current_exe, Ok)
}

/// An AppImage stays mounted while a pipe it gave to the program is open. Without this the
/// copy started next would inherit the pipe and hold the mount of this one.
pub(crate) fn let_go_of_image() {
    #[cfg(unix)]
    if app_image().is_some() {
        use rustix::io::{FdFlags, fcntl_getfd, fcntl_setfd};
        // the program itself opens everything this way: only what is inherited changes
        for fd in std::fs::read_dir("/proc/self/fd").into_iter().flatten().flatten() {
            let number = fd.file_name().to_str().and_then(|n| n.parse().ok());
            let Some(number) = number.filter(|n| *n > 2) else { continue };
            // SAFETY: used only for these two calls; one that is closed by now is an error
            let fd = unsafe { std::os::fd::BorrowedFd::borrow_raw(number) };
            if let Ok(flags) = fcntl_getfd(fd) {
                fcntl_setfd(fd, flags | FdFlags::CLOEXEC).ok();
            }
        }
    }
}

/// `--after <pid>` on the command line: wait until that process has exited.
pub fn wait_for_previous() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(pid) = args
        .iter()
        .position(|a| a == "--after")
        .and_then(|i| args.get(i + 1))
        .and_then(|p| p.parse::<u32>().ok())
    {
        wait_for_exit(pid);
    }
}

#[cfg(windows)]
fn wait_for_exit(pid: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            WaitForSingleObject(h, 30_000);
            let _ = CloseHandle(h);
        }
    }
}

#[cfg(unix)]
fn wait_for_exit(pid: u32) {
    let proc = std::path::PathBuf::from(format!("/proc/{pid}"));
    let start = std::time::Instant::now();
    while proc.exists() && start.elapsed() < Duration::from_secs(30) {
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Logs to stderr, and to a daily file in the logs directory when `file` is given.
pub fn init_logging(
    file: Option<&str>,
) -> Result<Option<tracing_appender::non_blocking::WorkerGuard>> {
    use tracing_subscriber::prelude::*;
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "info,ort=warn,reqwest=warn,hyper=warn,tk_encode=warn".into());
    let (file_layer, guard) = match file {
        Some(name) => {
            let dir = likes_core::paths::logs_dir()?;
            std::fs::create_dir_all(&dir)?;
            let (w, guard) =
                tracing_appender::non_blocking(tracing_appender::rolling::daily(&dir, name));
            (Some(tracing_subscriber::fmt::layer().with_writer(w).with_ansi(false)), Some(guard))
        }
        None => (None, None),
    };
    tracing_subscriber::registry()
        .with(filter)
        .with(file_layer)
        .with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr))
        .init();
    Ok(guard)
}

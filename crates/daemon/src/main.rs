//! likes-syncd: background daemon with a tray icon.
//! Main thread: tao event loop (tray). Tokio runtime: IPC server, scheduler, sync.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod accounts;
mod app;
mod autostart;
mod handler;
mod library;
mod sync;
mod web;

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use likes_core::paths::PIPE_NAME;
use tao::event::Event;
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, TrayIconBuilder, TrayIconEvent};

use crate::app::App;

enum UserEvent {
    Menu(MenuEvent),
    Tray(TrayIconEvent),
    Quit,
}

fn main() -> Result<()> {
    let _guard = init_logging()?;
    // started by restart(): wait until the old process has exited
    let args: Vec<String> = std::env::args().collect();
    if let Some(pid) = args.iter().position(|a| a == "--after").and_then(|i| args.get(i + 1)).and_then(|p| p.parse::<u32>().ok()) {
        wait_for_exit(pid);
    }
    let Some(_instance) = SingleInstance::acquire() else {
        tracing::info!("another likes-syncd is already running");
        return Ok(());
    };

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let quit_proxy = std::sync::Mutex::new(proxy.clone());
    let app = App::new(Box::new(move || {
        let _ = quit_proxy.lock().unwrap().send_event(UserEvent::Quit);
    }))?;

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().worker_threads(4).build()?;
    rt.spawn(ipc_server(app.clone()));
    rt.spawn(scheduler(app.clone()));
    {
        let app = app.clone();
        rt.spawn(async move { web::apply(&app) });
    }
    {
        // load the model in the background so the first sync does not wait for it
        let app = app.clone();
        rt.spawn(async move {
            let settings = app.settings();
            sync::ensure_classifier_ready(&app, &settings).await;
            library::spawn(&app, library::Pass::Missing);
        });
    }

    let p = std::sync::Mutex::new(proxy.clone());
    MenuEvent::set_event_handler(Some(Arc::new(move |e| {
        let _ = p.lock().unwrap().send_event(UserEvent::Menu(e));
    })));
    let p = std::sync::Mutex::new(proxy.clone());
    TrayIconEvent::set_event_handler(Some(move |e| {
        let _ = p.lock().unwrap().send_event(UserEvent::Tray(e));
    }));

    let menu = Menu::new();
    let open_item = MenuItem::new("Open Likes Sync", true, None);
    let sync_item = MenuItem::new("Sync now", true, None);
    let quit_item = MenuItem::new("Quit", true, None);
    menu.append_items(&[&open_item, &sync_item, &PredefinedMenuItem::separator(), &quit_item])?;
    let mut tray = None;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::NewEvents(tao::event::StartCause::Init) => {
                tray = TrayIconBuilder::new()
                    .with_menu(Box::new(menu.clone()))
                    .with_tooltip("Likes Sync")
                    .with_icon(tray_icon_image())
                    .build()
                    .map_err(|e| tracing::error!("tray icon: {e}"))
                    .ok();
            }
            Event::UserEvent(UserEvent::Menu(e)) => {
                if e.id == open_item.id() {
                    open_ui();
                } else if e.id == sync_item.id() {
                    app.request_sync();
                } else if e.id == quit_item.id() {
                    *control_flow = ControlFlow::Exit;
                }
            }
            Event::UserEvent(UserEvent::Tray(TrayIconEvent::DoubleClick { button: MouseButton::Left, .. })) => open_ui(),
            Event::UserEvent(UserEvent::Quit) => *control_flow = ControlFlow::Exit,
            Event::LoopDestroyed => {
                tray.take();
                tracing::info!("daemon exiting");
            }
            _ => {}
        }
    });
}

async fn ipc_server(app: Arc<App>) {
    let events = app.events.clone();
    if let Err(e) = likes_ipc::serve(PIPE_NAME.to_string(), Arc::new(handler::IpcHandler(app.clone())), events).await {
        tracing::error!("IPC server stopped: {e:#}");
        (app.quit)();
    }
}

/// Runs a sync every `sync_interval_minutes` or when requested.
async fn scheduler(app: Arc<App>) {
    use std::sync::atomic::Ordering;
    // first automatic sync shortly after start
    let mut next = Some(tokio::time::Instant::now() + Duration::from_secs(20));
    loop {
        let interval = app.settings().sync_interval_minutes;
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
        if manual && !app.sync_requested.swap(false, Ordering::SeqCst) {
            // woken by a settings change: recompute the schedule
            next = None;
            continue;
        }
        app.update_status(|s| s.next_sync = None);
        let only = if manual { app.sync_only.lock().unwrap().take() } else { None };
        sync::run(&app, if manual { "manual" } else { "schedule" }, only).await;
        app.sync_requested.store(false, Ordering::SeqCst);
        next = None;
    }
}

/// Starts a new daemon that waits for this one, then quits this one.
pub fn restart(app: &Arc<App>) {
    match std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg("--after").arg(std::process::id().to_string()).spawn()) {
        Ok(_) => (app.quit)(),
        Err(e) => app.log(likes_ipc::LogLevel::Error, format!("Не удалось перезапустить службу: {e}")),
    }
}

fn wait_for_exit(pid: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            WaitForSingleObject(h, 30_000);
            let _ = CloseHandle(h);
        }
    }
}

fn open_ui() {
    let Ok(exe) = std::env::current_exe() else { return };
    let ui = exe.with_file_name("likes-sync.exe");
    if let Err(e) = std::process::Command::new(&ui).spawn() {
        tracing::error!("start {}: {e}", ui.display());
    }
}

/// 32x32 icon: rounded square with a heart.
fn tray_icon_image() -> Icon {
    const N: u32 = 32;
    let mut rgba = Vec::with_capacity((N * N * 4) as usize);
    for y in 0..N {
        for x in 0..N {
            let (fx, fy) = ((x as f32 + 0.5) / N as f32 * 2.0 - 1.0, (y as f32 + 0.5) / N as f32 * 2.0 - 1.0);
            // heart curve: (x^2 + y^2 - 1)^3 - x^2 y^3 <= 0, scaled and flipped
            let (hx, hy) = (fx * 1.25, -(fy * 1.25) + 0.25);
            let heart = (hx * hx + hy * hy - 1.0).powi(3) - hx * hx * hy.powi(3) <= 0.0;
            let corner = (fx.abs().max(0.75) - 0.75).hypot(fy.abs().max(0.75) - 0.75) <= 0.25;
            let px: [u8; 4] = if !corner {
                [0, 0, 0, 0]
            } else if heart {
                [255, 255, 255, 255]
            } else {
                [214, 64, 69, 255]
            };
            rgba.extend_from_slice(&px);
        }
    }
    Icon::from_rgba(rgba, N, N).expect("valid icon")
}

fn init_logging() -> Result<tracing_appender::non_blocking::WorkerGuard> {
    use tracing_subscriber::prelude::*;
    let dir = likes_core::paths::logs_dir()?;
    std::fs::create_dir_all(&dir)?;
    let (file, guard) = tracing_appender::non_blocking(tracing_appender::rolling::daily(&dir, "likes-syncd.log"));
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "info,ort=warn,reqwest=warn,hyper=warn,tk_encode=warn".into());
    tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer().with_writer(file).with_ansi(false))
        .with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr))
        .init();
    Ok(guard)
}

/// Named mutex so only one daemon runs per user session.
struct SingleInstance(windows::Win32::Foundation::HANDLE);

impl SingleInstance {
    fn acquire() -> Option<Self> {
        use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
        use windows::Win32::System::Threading::CreateMutexW;
        use windows::core::w;
        unsafe {
            let h = CreateMutexW(None, true, w!("Local\\likes-sync-daemon")).ok()?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = windows::Win32::Foundation::CloseHandle(h);
                return None;
            }
            Some(Self(h))
        }
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

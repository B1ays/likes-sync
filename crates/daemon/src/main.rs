//! likes-syncd: background daemon with a tray icon.
//! Main thread: tao event loop (tray). Tokio runtime: the engine (likes_daemon).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::Arc;

use anyhow::Result;
use likes_daemon::{App, Mode};
use tao::event::Event;
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, TrayIconBuilder, TrayIconEvent};

enum UserEvent {
    Menu(MenuEvent),
    Tray(TrayIconEvent),
    Quit,
}

fn main() -> Result<()> {
    let _guard = likes_daemon::init_logging(Some("likes-syncd.log"))?;
    // started by a restart: wait until the old process has exited
    likes_daemon::wait_for_previous();
    let Some(_instance) = likes_core::instance::SingleInstance::acquire("likes-sync-daemon") else {
        tracing::info!("another likes-syncd is already running");
        return Ok(());
    };

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let quit_proxy = std::sync::Mutex::new(proxy.clone());
    let restart_proxy = std::sync::Mutex::new(proxy.clone());
    let app = App::new(
        Mode::Desktop,
        Box::new(move || {
            let _ = quit_proxy.lock().unwrap().send_event(UserEvent::Quit);
        }),
        Box::new(move || match likes_daemon::respawn() {
            Ok(()) => {
                let _ = restart_proxy.lock().unwrap().send_event(UserEvent::Quit);
            }
            Err(e) => tracing::error!("restart: {e}"),
        }),
    )?;

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().worker_threads(4).build()?;
    {
        let app = app.clone();
        rt.spawn(async move { likes_daemon::start(&app) });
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

fn open_ui() {
    // from an AppImage: the image starts the UI by default
    let ui = match std::env::var_os("APPIMAGE").filter(|_| cfg!(unix)) {
        Some(image) => std::path::PathBuf::from(image),
        None => {
            let Ok(exe) = std::env::current_exe() else { return };
            exe.with_file_name(format!("likes-sync{}", std::env::consts::EXE_SUFFIX))
        }
    };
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

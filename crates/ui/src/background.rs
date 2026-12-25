//! `likes-sync --background`: the background service of the desktop: sync, sorting,
//! the web server and the IPC for the window, with a tray icon.
//! Windows: tao + tray-icon. Linux: a StatusNotifierItem over D-Bus (ksni), so the
//! program needs no GTK and also starts on servers without it.

use std::sync::Arc;

use likes_core::protocol::Event;
use likes_core::t;
use likes_daemon::{App, Mode};

pub fn main() -> i32 {
    let _guard = match likes_daemon::init_logging(Some("likes-sync.log")) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("log: {e:#}");
            None
        }
    };
    // started by a restart: wait until the old process has exited
    likes_daemon::wait_for_previous();
    let Some(_instance) = likes_core::instance::SingleInstance::acquire("likes-sync-daemon") else {
        tracing::info!("the background service is already running");
        return 0;
    };
    // an entry written by an older version may start a program that is gone
    if likes_core::config::Settings::load().is_ok_and(|s| s.autostart)
        && let Err(e) = likes_daemon::autostart::set(true)
    {
        tracing::warn!("autostart: {e:#}");
    }
    match platform::run() {
        Ok(()) => 0,
        Err(e) => {
            tracing::error!("{e:#}");
            1
        }
    }
}

/// Opens the window: this program without arguments.
fn open_ui() {
    match likes_daemon::self_exe() {
        Ok(exe) => {
            if let Err(e) = std::process::Command::new(&exe).spawn() {
                tracing::error!("start {}: {e}", exe.display());
            }
        }
        Err(e) => tracing::error!("start window: {e}"),
    }
}

/// Waits until the settings change; false when the service is stopping.
async fn next_settings_change(events: &mut tokio::sync::broadcast::Receiver<Event>) -> bool {
    use tokio::sync::broadcast::error::RecvError;
    loop {
        match events.recv().await {
            Ok(Event::SettingsChanged) | Err(RecvError::Lagged(_)) => return true,
            Ok(_) => {}
            Err(RecvError::Closed) => return false,
        }
    }
}

fn restart() -> bool {
    match likes_daemon::respawn(&["--background"]) {
        Ok(()) => true,
        Err(e) => {
            tracing::error!("restart: {e}");
            false
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use tao::event::Event as TaoEvent;
    use tao::event_loop::{ControlFlow, EventLoopBuilder};
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, MouseButton, TrayIconBuilder, TrayIconEvent};

    enum UserEvent {
        Menu(MenuEvent),
        Tray(TrayIconEvent),
        Quit,
        /// The settings may have changed the language.
        Relabel,
    }

    pub fn run() -> anyhow::Result<()> {
        let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
        let proxy = event_loop.create_proxy();
        let quit_proxy = std::sync::Mutex::new(proxy.clone());
        let restart_proxy = std::sync::Mutex::new(proxy.clone());
        let app = App::new(
            Mode::Desktop,
            Box::new(move || {
                let _ = quit_proxy.lock().unwrap().send_event(UserEvent::Quit);
            }),
            Box::new(move || {
                if restart() {
                    let _ = restart_proxy.lock().unwrap().send_event(UserEvent::Quit);
                }
            }),
        )?;

        let rt =
            tokio::runtime::Builder::new_multi_thread().enable_all().worker_threads(4).build()?;
        {
            let app = app.clone();
            rt.spawn(async move { likes_daemon::start(&app) });
        }
        {
            let (mut events, proxy) = (app.events.subscribe(), proxy.clone());
            rt.spawn(async move {
                while next_settings_change(&mut events).await {
                    let _ = proxy.send_event(UserEvent::Relabel);
                }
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
        let open_item = MenuItem::new(t!(tray.open), true, None);
        let sync_item = MenuItem::new(t!(tray.sync), true, None);
        let cancel_item = MenuItem::new(t!(overview.cancel_sync), true, None);
        let quit_item = MenuItem::new(t!(tray.quit), true, None);
        menu.append_items(&[
            &open_item,
            &sync_item,
            &cancel_item,
            &PredefinedMenuItem::separator(),
            &quit_item,
        ])?;
        let mut tray = None;

        event_loop.run(move |event, _, control_flow| {
            *control_flow = ControlFlow::Wait;
            match event {
                TaoEvent::NewEvents(tao::event::StartCause::Init) => {
                    tray = TrayIconBuilder::new()
                        .with_menu(Box::new(menu.clone()))
                        .with_tooltip("Likes Sync")
                        .with_icon(Icon::from_resource(1, None).expect("icon.rc"))
                        .build()
                        .map_err(|e| tracing::error!("tray icon: {e}"))
                        .ok();
                }
                TaoEvent::UserEvent(UserEvent::Menu(e)) => {
                    if e.id == open_item.id() {
                        open_ui();
                    } else if e.id == sync_item.id() {
                        app.request_sync();
                    } else if e.id == cancel_item.id() {
                        app.cancel_sync();
                    } else if e.id == quit_item.id() {
                        // the window closes too; the loop exits on UserEvent::Quit
                        app.quit_all();
                    }
                }
                TaoEvent::UserEvent(UserEvent::Tray(TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                })) => open_ui(),
                TaoEvent::UserEvent(UserEvent::Relabel) => {
                    open_item.set_text(t!(tray.open));
                    sync_item.set_text(t!(tray.sync));
                    cancel_item.set_text(t!(overview.cancel_sync));
                    quit_item.set_text(t!(tray.quit));
                }
                TaoEvent::UserEvent(UserEvent::Quit) => *control_flow = ControlFlow::Exit,
                TaoEvent::LoopDestroyed => {
                    tray.take();
                    tracing::info!("background service exiting");
                }
                _ => {}
            }
        });
    }
}

#[cfg(not(windows))]
mod platform {
    use super::*;
    use ksni::TrayMethods;
    use tokio::sync::Notify;

    struct Tray {
        app: Arc<App>,
    }

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "likes-sync".into()
        }
        fn title(&self) -> String {
            "Likes Sync".into()
        }
        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            let rgba = include_bytes!("../../gui/assets/app/icon-32.rgba");
            // ARGB32 in network byte order
            let data =
                rgba.as_chunks::<4>().0.iter().flat_map(|p| [p[3], p[0], p[1], p[2]]).collect();
            vec![ksni::Icon { width: 32, height: 32, data }]
        }
        fn activate(&mut self, _x: i32, _y: i32) {
            open_ui();
        }
        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            use ksni::menu::StandardItem;
            vec![
                StandardItem {
                    label: t!(tray.open).into(),
                    activate: Box::new(|_: &mut Self| open_ui()),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: t!(tray.sync).into(),
                    activate: Box::new(|t: &mut Self| {
                        t.app.request_sync();
                    }),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: t!(overview.cancel_sync).into(),
                    activate: Box::new(|t: &mut Self| {
                        t.app.cancel_sync();
                    }),
                    ..Default::default()
                }
                .into(),
                ksni::MenuItem::Separator,
                // the window closes too; quit_all ends with the app's quit, which notifies `quit`
                StandardItem {
                    label: t!(tray.quit).into(),
                    activate: Box::new(|t: &mut Self| t.app.quit_all()),
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    pub fn run() -> anyhow::Result<()> {
        let rt =
            tokio::runtime::Builder::new_multi_thread().enable_all().worker_threads(4).build()?;
        rt.block_on(async {
            let quit = Arc::new(Notify::new());
            let (q1, q2) = (quit.clone(), quit.clone());
            let app = App::new(
                Mode::Desktop,
                Box::new(move || q1.notify_one()),
                Box::new(move || {
                    if restart() {
                        q2.notify_one();
                    }
                }),
            )?;
            likes_daemon::start(&app);
            // no tray host (a desktop without one, a server): run without the icon
            let _tray = match (Tray { app: app.clone() }).spawn().await {
                Ok(h) => {
                    let (mut events, tray) = (app.events.subscribe(), h.clone());
                    tokio::spawn(async move {
                        while next_settings_change(&mut events).await {
                            // nothing to change in the state: the menu is read again
                            tray.update(|_| {}).await;
                        }
                    });
                    Some(h)
                }
                Err(e) => {
                    tracing::warn!("tray icon: {e}");
                    None
                }
            };
            let mut term =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
            tokio::select! {
                _ = quit.notified() => {}
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            tracing::info!("background service exiting");
            anyhow::Ok(())
        })?;
        rt.shutdown_timeout(std::time::Duration::from_secs(5));
        Ok(())
    }
}

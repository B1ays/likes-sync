//! Login helper: shows the platform's login page in a WebView2 window, waits until
//! the session cookies appear, prints them as one JSON line to stdout and exits.
//! Started by the background service: `likes-sync --login <reddit|x|pixiv> [--link-stdin]` on Windows,
//! the separate `likes-login <reddit|x|pixiv> [--link-stdin]` on Linux, where WebKitGTK must stay
//! out of the main program so it runs on servers without it. Exit code 2 = window closed.
//! With `--link-stdin` the first stdin line is a Reddit one-time sign-in link that is
//! opened instead of the login page.

use std::collections::BTreeMap;
use std::io::Write;
use std::time::{Duration, Instant};

use likes_core::model::Platform;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::window::{Icon, WindowBuilder};
use wry::{WebContext, WebViewBuilder};

#[cfg(windows)]
fn window_icon() -> Option<Icon> {
    use tao::platform::windows::IconExtWindows;
    // likes-sync.exe carries it (crates/ui/icon.rc)
    Icon::from_resource(1, None).ok()
}

#[cfg(not(windows))]
fn window_icon() -> Option<Icon> {
    Icon::from_rgba(include_bytes!("../../gui/assets/app/icon-32.rgba").to_vec(), 32, 32).ok()
}

/// `args`: the platform, then optionally `--link-stdin`.
pub fn run(args: &[String]) -> anyhow::Result<()> {
    likes_core::plugins::load();
    let arg = args.first().cloned().unwrap_or_default();
    let platform = Platform::parse(&arg)
        .ok_or_else(|| anyhow::anyhow!("usage: --login <reddit|x|pixiv> [--link-stdin]"))?;
    let site = platform
        .site_login()
        .ok_or_else(|| anyhow::anyhow!("{} does not sign in through a window", platform.title()))?;
    let start_url = if args.get(1).map(String::as_str) == Some("--link-stdin") {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        let mail = site
            .mail_link
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("{} has no sign-in links", platform.title()))?;
        (mail.check)(&line)
            .ok_or_else(|| anyhow::anyhow!("not a {} sign-in link", platform.title()))?
    } else {
        site.login_url.to_string()
    };

    let profile = likes_core::paths::data_dir()?.join("webview").join(platform.as_str());
    std::fs::create_dir_all(&profile)?;
    // the event loop first: on Linux it starts GTK, which WebContext needs
    let event_loop = EventLoop::new();
    let mut ctx = WebContext::new(Some(profile));
    let window = WindowBuilder::new()
        .with_title(format!("Likes Sync — sign in to {}", platform.title()))
        .with_inner_size(LogicalSize::new(520.0, 760.0))
        .with_window_icon(window_icon())
        .build(&event_loop)?;
    let builder = WebViewBuilder::new_with_web_context(&mut ctx).with_url(&start_url);
    #[cfg(not(target_os = "linux"))]
    let webview = builder.build(&window)?;
    // WebKitGTK goes into the window's GTK box (works on X11 and Wayland)
    #[cfg(target_os = "linux")]
    let webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        builder.build_gtk(
            window
                .default_vbox()
                .ok_or_else(|| anyhow::anyhow!("no GTK container in the window"))?,
        )?
    };

    let started = Instant::now();
    let mut previous_host = None;
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(1000));
        match event {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => std::process::exit(2),
            Event::NewEvents(_) => {
                // give the page time to set fresh cookies after the login redirect
                if started.elapsed() < Duration::from_secs(2) {
                    return;
                }
                let mut jar = BTreeMap::new();
                if let Ok(cookies) = webview.cookies_for_url(site.cookie_url) {
                    for c in cookies {
                        jar.insert(c.name().to_string(), c.value().to_string());
                    }
                }
                for host in site.other_hosts() {
                    for c in
                        webview.cookies_for_url(&format!("https://{host}/")).unwrap_or_default()
                    {
                        jar.insert(format!("{host}/{}", c.name()), c.value().to_string());
                    }
                }
                if platform.is_plugin() {
                    site.restrict_session(&mut jar);
                }
                let waiting = site.waiting_host(&jar);
                if waiting != previous_host {
                    previous_host = waiting;
                    let hint = waiting
                        .map(|host| {
                            format!(" — {}", likes_core::t!(service.waiting_host, host = host))
                        })
                        .unwrap_or_default();
                    window.set_title(&format!("Likes Sync — {}{hint}", platform.title()));
                }
                if site.signed_in(&jar) {
                    let line = serde_json::json!({ "platform": platform, "cookies": jar });
                    let mut out = std::io::stdout();
                    let _ = writeln!(out, "{line}");
                    let _ = out.flush();
                    std::process::exit(0);
                }
            }
            _ => {}
        }
    });
}

//! Login helper: shows the platform's login page in a WebView2 window, waits until
//! the session cookies appear, prints them as one JSON line to stdout and exits.
//! Started by the background service: `likes-sync --login <reddit|x|pixiv|google_photos> [--link-stdin]` on Windows,
//! the separate `likes-login <reddit|x|pixiv|google_photos> [--link-stdin]` on Linux, where WebKitGTK must stay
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

#[cfg(windows)]
fn native_theme(choice: likes_core::config::ThemeChoice) -> Option<tao::window::Theme> {
    choice
        .forced_dark()
        .map(|dark| if dark { tao::window::Theme::Dark } else { tao::window::Theme::Light })
}

#[cfg(windows)]
fn settings_modified() -> Option<std::time::SystemTime> {
    std::fs::metadata(likes_core::paths::config_file().ok()?).ok()?.modified().ok()
}

#[cfg(windows)]
fn sync_caption(
    window: &tao::window::Window,
    choice: likes_core::config::ThemeChoice,
    last: &mut Option<likes_core::window_theme::CaptionStyle>,
    force: bool,
) {
    use likes_core::window_theme::{
        ChromePalette,
        windows::{apply, high_contrast},
    };
    use tao::{platform::windows::WindowExtWindows, window::Theme};
    let p = ChromePalette::for_choice(choice, window.theme() == Theme::Dark);
    let style = p.caption(window.is_focused(), high_contrast());
    if force || *last != Some(style) {
        apply(window.hwnd(), style);
        *last = Some(style);
    }
}

// A signed-in Photos page and its media service use independent host sessions.
// Closing on the first cookie alone can leave every photo download unauthorized.
fn google_photos_ready(jar: &BTreeMap<String, String>) -> bool {
    let prefix = likes_core::links::GOOGLE_PHOTOS_MEDIA_COOKIE_PREFIX;
    let present = |name: &str| jar.get(name).is_some_and(|v| !v.is_empty());
    let page = ["OSID", "__Secure-OSID"].iter().any(|name| present(name));
    let media = ["OSID", "__Secure-OSID"].iter().any(|name| present(&format!("{prefix}{name}")));
    page && media
}

/// `args`: the platform, then optionally `--link-stdin`.
pub fn run(args: &[String]) -> anyhow::Result<()> {
    let arg = args.first().cloned().unwrap_or_default();
    let platform = Platform::parse(&arg).ok_or_else(|| {
        anyhow::anyhow!("usage: --login <reddit|x|pixiv|google_photos> [--link-stdin]")
    })?;
    let site = platform
        .site_login()
        .ok_or_else(|| anyhow::anyhow!("{} does not sign in through a window", platform.title()))?;
    let start_url = if args.get(1).map(String::as_str) == Some("--link-stdin") {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        let check = site
            .mail_link
            .ok_or_else(|| anyhow::anyhow!("{} has no sign-in links", platform.title()))?;
        check(&line).ok_or_else(|| anyhow::anyhow!("not a {} sign-in link", platform.title()))?
    } else {
        site.login_url.to_string()
    };

    let profile = likes_core::paths::data_dir()?.join("webview").join(platform.as_str());
    std::fs::create_dir_all(&profile)?;
    // the event loop first: on Linux it starts GTK, which WebContext needs
    let event_loop = EventLoop::new();
    let mut ctx = WebContext::new(Some(profile));
    let settings = likes_core::Settings::load().unwrap_or_default();
    likes_core::i18n::apply(settings.language);
    #[cfg(windows)]
    let mut theme_choice = settings.theme;
    let window = WindowBuilder::new()
        .with_title(likes_core::t!(login.window_title, platform = platform.title()))
        .with_inner_size(LogicalSize::new(520.0, 760.0))
        .with_window_icon(window_icon());
    #[cfg(windows)]
    let window = window.with_theme(native_theme(theme_choice));
    let window = window.build(&event_loop)?;
    #[cfg(windows)]
    let mut caption = {
        let mut caption = None;
        sync_caption(&window, theme_choice, &mut caption, true);
        caption
    };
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
    #[cfg(windows)]
    let mut last_caption_check = started;
    #[cfg(windows)]
    let mut last_settings_modified = settings_modified();
    let mut both_ready_since: Option<Instant> = None;
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(1000));
        match event {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => std::process::exit(2),
            #[cfg(windows)]
            Event::WindowEvent {
                event: WindowEvent::ThemeChanged(_) | WindowEvent::Focused(_),
                ..
            } => {
                sync_caption(&window, theme_choice, &mut caption, true);
            }
            Event::NewEvents(_) => {
                #[cfg(windows)]
                if last_caption_check.elapsed() >= Duration::from_secs(2) {
                    last_caption_check = Instant::now();
                    let modified = settings_modified();
                    if modified != last_settings_modified
                        && let Ok(settings) = likes_core::Settings::load()
                    {
                        last_settings_modified = modified;
                        if theme_choice != settings.theme {
                            theme_choice = settings.theme;
                            window.set_theme(native_theme(theme_choice));
                        }
                        likes_core::i18n::apply(settings.language);
                        window.set_title(&likes_core::t!(
                            login.window_title,
                            platform = platform.title()
                        ));
                    }
                    sync_caption(&window, theme_choice, &mut caption, false);
                }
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
                if platform == Platform::GooglePhotos {
                    if let Ok(cookies) =
                        webview.cookies_for_url("https://photos.fife.usercontent.google.com/pw/")
                    {
                        let prefix = likes_core::links::GOOGLE_PHOTOS_MEDIA_COOKIE_PREFIX;
                        for c in cookies {
                            jar.insert(format!("{prefix}{}", c.name()), c.value().to_string());
                        }
                    }
                }
                if platform == Platform::GooglePhotos {
                    let on_photos = webview
                        .url()
                        .is_ok_and(|url| url.starts_with("https://photos.google.com/"));
                    if !on_photos || !google_photos_ready(&jar) {
                        both_ready_since = None;
                        if on_photos && site.signed_in(&jar) {
                            window.set_title(
                                "Likes Sync — Google Photos | Откройте любое фото / Open any photo",
                            );
                        }
                        return;
                    }
                    let since = both_ready_since.get_or_insert_with(Instant::now);
                    if since.elapsed() < Duration::from_secs(2) {
                        return;
                    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn google_login_waits_for_both_independent_host_sessions() {
        let mut jar = BTreeMap::new();
        jar.insert("OSID".into(), "page-session".into());
        jar.insert("photos-media:SID".into(), "shared-cookie".into());
        assert!(!google_photos_ready(&jar));
        jar.insert("photos-media:__Secure-OSID".into(), "media-session".into());
        assert!(google_photos_ready(&jar));
        jar.remove("OSID");
        assert!(!google_photos_ready(&jar));
    }
}

use likes_core::t;
use std::collections::BTreeMap;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use likes_core::model::*;
use likes_core::secrets::Credential;
use likes_core::service::SignIn;
use likes_ipc::LogLevel;
use likes_providers::oauth;
use tokio::io::AsyncBufReadExt;

use crate::app::App;

/// Starts an interactive login in the background. `link` is a Reddit one-time
/// sign-in link; it is a credential, so it is never logged.
pub fn start_login(
    app: &Arc<App>,
    platform: Platform,
    link: Option<String>,
    tumblr: Option<(String, String)>,
) -> Result<()> {
    let (title, key) = (platform.title(), platform.as_str());
    let way = app.settings().sign_in(platform);
    match way {
        SignIn::AppPassword => bail!(t!(error.use_app_password, title = title, key = key)),
        SignIn::OAuth(o) if o.on_server && app.is_server() => {
            bail!(t!(error.use_oauth_link, title = title, key = key))
        }
        SignIn::OAuth(o)
            if o.with_secret
                && tumblr.as_ref().is_none_or(|(id, secret)| {
                    id.trim().is_empty() || secret.trim().is_empty()
                }) =>
        {
            bail!(t!(error.keys_in_window))
        }
        SignIn::OAuth(_) | SignIn::Site(_) => {}
    }
    if app.is_server() {
        bail!(t!(error.no_window_on_server, key = key));
    }
    let link = match link {
        None => None,
        Some(l) => {
            let Some(check) = platform.site_login().and_then(|s| s.mail_link) else {
                bail!(t!(error.no_mail_link, title = title));
            };
            if !matches!(way, SignIn::Site(_)) {
                bail!(t!(error.mail_link_needs_site));
            }
            Some(check(&l).with_context(|| t!(error.not_mail_link, title = title))?)
        }
    };
    {
        let mut running = app.login_running.lock().unwrap();
        if running.is_some() {
            bail!(t!(error.window_open));
        }
        *running = Some(platform);
    }
    let app = app.clone();
    tokio::spawn(async move {
        let mode = way.mode();
        let result = match way {
            SignIn::Site(_) => cookie_login(platform, link).await,
            SignIn::OAuth(_) | SignIn::AppPassword => oauth_login(&app, platform, tumblr).await,
        };
        match result {
            Ok(Some(cred)) => match finish(&app, platform, mode, cred).await {
                Ok(name) => {
                    app.set_account_error(platform, None);
                    if platform == Platform::GooglePhotos {
                        *app.google_reconnect_at.lock().unwrap() = None;
                    }
                    app.log(
                        LogLevel::Info,
                        t!(log.signed_in, platform = platform.title(), name = name),
                    );
                }
                Err(e) => {
                    app.log(
                        LogLevel::Error,
                        t!(
                            log.sign_in_unchecked,
                            platform = platform.title(),
                            e = format_args!("{e:#}")
                        ),
                    );
                }
            },
            Ok(None) => {
                app.log(LogLevel::Info, t!(log.sign_in_cancelled, platform = platform.title()))
            }
            Err(e) => {
                app.log(
                    LogLevel::Error,
                    t!(log.sign_in_failed, platform = platform.title(), e = format_args!("{e:#}")),
                );
            }
        }
        *app.login_running.lock().unwrap() = None;
    });
    Ok(())
}

/// Only reuse the application's own existing sign-in window. Never inspect another
/// browser, change the account, or try to bypass a Google authentication challenge.
pub(crate) async fn reconnect_google(app: &Arc<App>, cancel: &crate::app::SyncCancel) -> bool {
    let platform = Platform::GooglePhotos;
    if app.is_server()
        || cancel.cancelled()
        || !app.settings().google_photos_auto_reconnect
        || likes_providers::google_photos::request_cooldown().is_some()
    {
        return false;
    }
    let Ok(data) = likes_core::paths::data_dir() else { return false };
    if !data.join("webview").join(platform.as_str()).is_dir() {
        // A manually entered Cookie may have no corresponding window session.
        return false;
    }
    let Ok(Some(previous)) = app.secrets.get(platform, AuthMode::Cookie) else { return false };
    let Some(expected) = previous.username.as_deref().filter(|n| !n.is_empty()) else {
        return false;
    };
    {
        let mut running = app.login_running.lock().unwrap();
        if running.is_some() {
            return false;
        }
        let mut next = app.google_reconnect_at.lock().unwrap();
        let now = tokio::time::Instant::now();
        if next.is_some_and(|at| at > now) {
            return false;
        }
        *next = Some(now + Duration::from_secs(15 * 60));
        *running = Some(platform);
    }
    struct Slot<'a>(&'a std::sync::Mutex<Option<Platform>>);
    impl Drop for Slot<'_> {
        fn drop(&mut self) {
            *self.0.lock().unwrap() = None;
        }
    }
    let _slot = Slot(&app.login_running);
    app.log(LogLevel::Info, t!(log.google_reconnecting));
    let attempt = async {
        let Some(mut cred) = cookie_login(platform, None).await? else {
            return Ok::<_, anyhow::Error>(false);
        };
        let provider = likes_providers::build(platform, AuthMode::Cookie, cred.clone())?;
        let name = provider.whoami().await?;
        // Reject accidental account switching and do not overwrite a newer manual sign-in.
        if name != expected || cancel.cancelled() || !app.settings().google_photos_auto_reconnect {
            return Ok(false);
        }
        cred.username = Some(name);
        app.secrets.replace_if_current(platform, AuthMode::Cookie, &previous, cred)
    };
    let restored = bounded_reconnect(cancel, attempt).await;
    if restored {
        app.set_account_error(platform, None);
        app.log(LogLevel::Info, t!(log.google_reconnected));
    } else if !cancel.cancelled() {
        app.log(LogLevel::Warn, t!(log.google_reconnect_failed));
    }
    restored
}

async fn bounded_reconnect(
    cancel: &crate::app::SyncCancel,
    attempt: impl std::future::Future<Output = Result<bool>>,
) -> bool {
    tokio::select! {
        biased;
        _ = cancel.wait() => false,
        result = tokio::time::timeout(Duration::from_secs(90), attempt) => matches!(result, Ok(Ok(true))),
    }
}

#[cfg(test)]
mod reconnect_tests {
    use super::*;
    use crate::app::SyncCancel;

    #[tokio::test(start_paused = true)]
    async fn attempt_is_bounded_and_cancelled_without_starting_another() {
        let token = SyncCancel::default();
        let start = tokio::time::Instant::now();
        assert!(!bounded_reconnect(&token, std::future::pending()).await);
        assert_eq!(start.elapsed(), Duration::from_secs(90));
        assert!(bounded_reconnect(&token, async { Ok(true) }).await);
        assert!(!bounded_reconnect(&token, async { Ok(false) }).await);
        token.cancel();
        assert!(!bounded_reconnect(&token, async { panic!("cancelled before login") }).await);
    }
}

/// Verifies the credential with the API and stores it with the account name.
pub(crate) async fn finish(
    app: &App,
    platform: Platform,
    mode: AuthMode,
    mut cred: Credential,
) -> Result<String> {
    let provider = likes_providers::build(platform, mode, cred.clone())?;
    // Only a session the service rejects is a failed login; any other error while
    // reading the user name (API changes, network) must not throw the session away.
    let name = match provider.whoami().await {
        Ok(name) => Some(name),
        Err(e @ likes_providers::ProviderError::Auth(_)) => return Err(e.into()),
        Err(e) if platform == Platform::GooglePhotos => return Err(e.into()),
        Err(e) => {
            tracing::warn!("{}: signed in, but the user name is unknown: {e}", platform.title());
            None
        }
    };
    cred.username = name.clone();
    app.secrets.set(platform, mode, cred)?;
    Ok(name.unwrap_or_else(|| t!(log.name_unknown).into()))
}

/// Signs in with cookies copied from a browser. They are checked with the
/// service first; their values are never logged.
pub async fn sign_in_with_cookies(
    app: &Arc<App>,
    platform: Platform,
    cookies: BTreeMap<String, String>,
) -> Result<String> {
    let Some(site) = platform.site_login() else {
        let instead = match app.settings().sign_in(platform) {
            SignIn::AppPassword => t!(error.with_app_password),
            SignIn::OAuth(_) | SignIn::Site(_) => t!(error.with_api),
        };
        bail!(t!(error.cookies_refused, platform = platform.title(), instead = instead));
    };
    if !matches!(app.settings().sign_in(platform), SignIn::Site(_)) {
        bail!(t!(error.cookies_need_site, platform = platform.title()));
    }
    let mut clean = BTreeMap::new();
    for (name, value) in cookies {
        let (name, value) = (name.trim(), value.trim());
        if name.is_empty() || value.is_empty() {
            continue;
        }
        let bad = |s: &str| s.chars().any(|c| c.is_control() || c == ';' || c.is_whitespace());
        if bad(name) || bad(value) || name.contains('=') {
            bail!(t!(error.cookie_characters, name = format_args!("{name:?}")));
        }
        clean.insert(name.to_string(), value.to_string());
    }
    let missing: Vec<&str> =
        site.cookies.iter().copied().filter(|n| !clean.contains_key(*n)).collect();
    if !missing.is_empty() {
        bail!(t!(error.cookies_missing, names = missing.join(", ")));
    }
    if let Some(c) = site.visitor(&clean) {
        bail!(t!(
            error.visitor_cookie,
            platform = platform.title(),
            cookie = c.name,
            hint = c.hint
        ));
    }
    let name = finish(
        app,
        platform,
        AuthMode::Cookie,
        Credential { cookies: clean, ..Default::default() },
    )
    .await
    .map_err(|e| {
        anyhow::anyhow!(t!(
            error.cookies_rejected,
            platform = platform.title(),
            e = format_args!("{e:#}")
        ))
    })?;
    app.set_account_error(platform, None);
    app.log(LogLevel::Info, t!(log.signed_in, platform = platform.title(), name = name));
    Ok(name)
}

/// Signs in with a password made for this program. Neither the name nor the password is logged; only the
/// session tokens are stored.
pub async fn sign_in_with_app_password(
    app: &Arc<App>,
    platform: Platform,
    identifier: &str,
    password: &str,
) -> Result<()> {
    let cred = likes_providers::sign_in_with_app_password(platform, identifier, password).await?;
    let name = finish(app, platform, AuthMode::OAuth, cred).await?;
    app.set_account_error(platform, None);
    app.log(LogLevel::Info, t!(log.signed_in, platform = platform.title(), name = name));
    Ok(())
}

/// The sign-in window: `likes-sync --login` on Windows; on Linux the separate
/// likes-login next to the program, which keeps WebKitGTK out of likes-sync.
fn helper_command() -> Result<tokio::process::Command> {
    let exe = std::env::current_exe()?;
    if cfg!(windows) {
        let mut cmd = tokio::process::Command::new(exe);
        cmd.arg("--login");
        return Ok(cmd);
    }
    let p = exe.with_file_name("likes-login");
    if !p.exists() {
        bail!("{} not found", p.display());
    }
    Ok(tokio::process::Command::new(p))
}

/// Runs the WebView2 login helper and reads the captured cookies from its stdout.
/// Ok(None) = the user closed the window.
async fn cookie_login(platform: Platform, link: Option<String>) -> Result<Option<Credential>> {
    let mut cmd = helper_command()?;
    cmd.arg(platform.as_str()).stdout(Stdio::piped()).kill_on_drop(true);
    // the link goes through stdin, not the command line, which other processes can read
    if link.is_some() {
        cmd.arg("--link-stdin").stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    let mut child = cmd.spawn().context("start login window")?;
    if let Some(link) = link {
        use tokio::io::AsyncWriteExt;
        let mut stdin = child.stdin.take().context("login window stdin")?;
        stdin.write_all(format!("{link}\n").as_bytes()).await?;
        drop(stdin);
    }
    let stdout = child.stdout.take().unwrap();
    let mut lines = tokio::io::BufReader::new(stdout).lines();
    let line = tokio::time::timeout(Duration::from_secs(30 * 60), lines.next_line())
        .await
        .context("sign-in timed out")??;
    let _ = child.wait().await;
    let Some(line) = line else { return Ok(None) };
    let v: serde_json::Value = serde_json::from_str(&line)?;
    let cookies: BTreeMap<String, String> = serde_json::from_value(v["cookies"].clone())?;
    Ok(Some(Credential { cookies, ..Default::default() }))
}

async fn oauth_login(
    app: &App,
    platform: Platform,
    tumblr: Option<(String, String)>,
) -> Result<Option<Credential>> {
    let (client_id, secret) = match tumblr {
        Some((id, secret)) => (id, Some(secret)),
        None => (app.settings().platform(platform).client_id.clone(), None),
    };
    let login = oauth::begin(platform, &client_id)?;
    let Some(code) = app.callback.authorize(&login).await? else { return Ok(None) };
    Ok(Some(oauth::exchange_code(&login, &code, secret).await?))
}

pub fn logout(app: &App, platform: Platform) -> Result<()> {
    let running = app.login_running.lock().unwrap();
    if *running == Some(platform) {
        bail!(t!(error.window_open));
    }
    for mode in [AuthMode::Cookie, AuthMode::OAuth] {
        app.secrets.remove(platform, mode)?;
    }
    // drop the browser profile so the next login starts clean
    let profile = likes_core::paths::data_dir()?.join("webview").join(platform.as_str());
    let _ = std::fs::remove_dir_all(profile);
    app.set_account_error(platform, None);
    app.log(LogLevel::Info, t!(log.signed_out, platform = platform.title()));
    Ok(())
}

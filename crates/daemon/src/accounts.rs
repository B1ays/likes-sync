use likes_core::t;
use std::collections::BTreeMap;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use likes_core::config::Settings;
use likes_core::model::*;
use likes_core::protocol::OpenIn;
use likes_core::secrets::{Credential, SecretStore};
use likes_core::service::SignIn;
use likes_ipc::{Event, LogLevel};
use likes_providers::oauth;
use tokio::io::AsyncBufReadExt;

use crate::app::App;
use crate::browsers;

/// Starts an interactive login in the background. `link` is a Reddit one-time
/// sign-in link; it is a credential, so it is never logged.
pub fn start_login(
    app: &Arc<App>,
    platform: Platform,
    link: Option<String>,
    keys: Option<(String, String)>,
    expected_mode: Option<AuthMode>,
) -> Result<()> {
    let _change = plugins_still(app)?;
    let settings = app.settings();
    let (title, key) = (platform.title(), platform.as_str());
    let Some(way) = settings.sign_in(platform) else {
        bail!(t!(error.unknown_service, service = platform.as_str()));
    };
    if expected_mode.is_some_and(|expected| way.mode() != expected) {
        bail!(t!(error.sign_in_interrupted));
    }
    let chosen_id = settings.platform(platform).client_id.clone();
    match way {
        SignIn::AppPassword(_) => bail!(t!(error.use_app_password, title = title, key = key)),
        SignIn::OAuth(o) if o.on_server && app.is_server() => {
            bail!(t!(error.use_oauth_link, title = title, key = key))
        }
        SignIn::OAuth(o)
            if o.with_secret
                && keys.as_ref().is_none_or(|(id, secret)| {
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
            let Some(mail) = platform.site_login().and_then(|s| s.mail_link.as_ref()) else {
                bail!(t!(error.no_mail_link, title = title));
            };
            if !matches!(way, SignIn::Site(_)) {
                bail!(t!(error.mail_link_needs_site));
            }
            Some((mail.check)(&l).with_context(|| t!(error.not_mail_link, title = title))?)
        }
    };
    if let SignIn::OAuth(_) = way {
        let (id, secret) = match keys {
            Some((id, secret)) => (id, Some(secret)),
            None => (chosen_id, None),
        };
        return browser_login(app, platform, &id, secret, Place::Default).map(drop);
    }
    {
        let mut running = app.login_running.lock().unwrap();
        if running.is_some() {
            bail!(t!(error.window_open));
        }
        *running = Some(platform);
    }
    let app = app.clone();
    tokio::spawn(async move {
        let result = cookie_login(platform, link).await;
        complete(&app, platform, way.mode(), result, &chosen_id).await;
        *app.login_running.lock().unwrap() = None;
        go_back(&app, platform);
    });
    Ok(())
}

/// Nothing installs or removes a plugin while the answer is held.
fn plugins_still(app: &App) -> Result<tokio::sync::MutexGuard<'_, ()>> {
    app.changing_plugins.try_lock().map_err(|_| anyhow::anyhow!(t!(error.plugins_changing)))
}

/// Signs in through the official API in a place the user picked in the program's own
/// window. The answer is the link, when the user takes it. No HTTP API for this.
pub(crate) fn browser_oauth(
    app: &Arc<App>,
    platform: Platform,
    secret: Option<String>,
    open: OpenIn,
) -> Result<Option<String>> {
    if app.is_server() {
        bail!(t!(error.not_in_browser));
    }
    let _change = plugins_still(app)?;
    let settings = app.settings();
    let Some(SignIn::OAuth(spec)) = settings.sign_in(platform) else {
        bail!(t!(error.browser_needs_oauth));
    };
    if spec.with_secret != secret.is_some() || secret.as_ref().is_some_and(|s| s.trim().is_empty())
    {
        bail!(t!(error.keys_in_window));
    }
    let place = match open {
        OpenIn::Browser(id) => Place::Browser(browsers::by_id(&id)?),
        OpenIn::Link => Place::Link,
    };
    browser_login(app, platform, &settings.platform(platform).client_id, secret, place)
}

enum Place {
    Default,
    Browser(browsers::Found),
    Link,
}

/// Opens the service's page and waits for its answer in the background.
fn browser_login(
    app: &Arc<App>,
    platform: Platform,
    client_id: &str,
    secret: Option<String>,
    place: Place,
) -> Result<Option<String>> {
    let mut running = app.login_running.lock().unwrap();
    if running.is_some() {
        bail!(t!(error.window_open));
    }
    let login = oauth::begin(platform, client_id.trim())?;
    let result = app.callback.prepare(&login)?;
    let opened = match &place {
        Place::Default => open::that_detached(&login.url).context("open browser"),
        Place::Browser(browser) => browser.open(&login.url),
        Place::Link => Ok(()),
    };
    if let Err(e) = opened {
        app.callback.cancel(platform);
        return Err(e);
    }
    *running = Some(platform);
    drop(running);
    let link = matches!(place, Place::Link);
    let browser = match place {
        Place::Browser(browser) => Some(browser.name),
        Place::Default | Place::Link => None,
    };
    app.update_status(|s| s.browser_login = Some(BrowserLogin { platform, browser, link }));
    let url = link.then(|| login.url.clone());
    let app = app.clone();
    tokio::spawn(async move {
        let answer = app.callback.wait(&login, result).await;
        app.update_status(|s| s.browser_login = None);
        let result = async {
            let Some(code) = answer? else { return Ok(None) };
            let current = app.settings();
            if !matches!(current.sign_in(platform), Some(SignIn::OAuth(_)))
                || current.platform(platform).client_id.trim() != login.client_id
            {
                bail!(t!(error.sign_in_interrupted));
            }
            Ok(Some(oauth::exchange_code(&login, &code, secret).await?))
        }
        .await;
        complete(&app, platform, AuthMode::OAuth, result, &login.client_id).await;
        *app.login_running.lock().unwrap() = None;
        go_back(&app, platform);
    });
    Ok(url)
}

/// Another way the service is signed in to, when the chosen one is not. Signing out erases
/// every sign-in, so this is a change of the way that did not end with one.
pub(crate) fn way_back(
    settings: &Settings,
    secrets: &SecretStore,
    platform: Platform,
) -> Option<AuthMode> {
    let chosen = settings.sign_in(platform)?.mode();
    // sign-ins that cannot be read now are no reason to change anything
    if secrets.get(platform, chosen).ok()?.is_some() {
        return None;
    }
    let mut ways = platform.service().sign_in.iter().map(SignIn::mode);
    ways.find(|&way| secrets.get(platform, way).is_ok_and(|c| c.is_some()))
}

/// After a sign-in that failed or was given up: the way that still works is chosen again.
pub(crate) fn go_back(app: &App, platform: Platform) {
    // one that is still under way ends here too
    if *app.login_running.lock().unwrap() == Some(platform) {
        return;
    }
    let mut settings = app.settings.lock().unwrap();
    let Some(way) = way_back(&settings, &app.secrets, platform) else { return };
    let mut new = settings.clone();
    new.platform_mut(platform).mode = way;
    if let Err(e) = new.save() {
        tracing::warn!("settings not saved: {e:#}");
        return;
    }
    *settings = new;
    drop(settings);
    app.emit(Event::AccountsChanged);
    app.emit(Event::SettingsChanged);
}

/// Stops waiting for a browser when the way to sign in or the client id it was opened
/// with is no longer the chosen one. The next sign-in can start at once.
pub(crate) async fn drop_outdated(app: &App, old: &Settings, new: &Settings) {
    let Some(BrowserLogin { platform: p, .. }) = app.status().browser_login else { return };
    let chosen =
        |s: &Settings| (s.sign_in(p).map(SignIn::mode), s.platform(p).client_id.trim().to_string());
    if chosen(old) == chosen(new) || !app.callback.cancel(p) {
        return;
    }
    for _ in 0..50 {
        if app.login_running.lock().unwrap().is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

pub(crate) fn cancel_browser_oauth(app: &App, platform: Platform) -> Result<()> {
    if app.status().browser_login.is_none_or(|b| b.platform != platform)
        || !app.callback.cancel(platform)
    {
        bail!(t!(error.attempt_expired));
    }
    Ok(())
}

async fn complete(
    app: &App,
    platform: Platform,
    mode: AuthMode,
    result: Result<Option<Credential>>,
    chosen_id: &str,
) {
    match result {
        Ok(Some(cred)) => match finish_current(app, platform, mode, cred, Some(chosen_id)).await {
            Ok(name) => {
                app.set_account_error(platform, None);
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
        Ok(None) => app.log(LogLevel::Info, t!(log.sign_in_cancelled, platform = platform.title())),
        Err(e) => {
            app.log(
                LogLevel::Error,
                t!(log.sign_in_failed, platform = platform.title(), e = format_args!("{e:#}")),
            );
        }
    }
}

/// Verifies the credential with the API and stores it with the account name.
pub(crate) async fn finish(
    app: &App,
    platform: Platform,
    mode: AuthMode,
    cred: Credential,
) -> Result<String> {
    finish_current(app, platform, mode, cred, None).await
}

async fn finish_current(
    app: &App,
    platform: Platform,
    mode: AuthMode,
    mut cred: Credential,
    chosen_id: Option<&str>,
) -> Result<String> {
    let provider = likes_providers::build(platform, mode, cred.clone())?;
    // Only a session the service rejects is a failed login; any other error while
    // reading the user name (API changes, network) must not throw the session away.
    let name = match provider.whoami().await {
        Ok(name) => Some(name),
        Err(e @ likes_providers::ProviderError::Auth(_)) => return Err(e.into()),
        Err(e) => {
            tracing::warn!("{}: signed in, but the user name is unknown: {e}", platform.title());
            None
        }
    };
    cred.username = name.clone();
    // The selection can change while the provider checks the account. Hold
    // the settings lock for the final comparison and write, never over I/O to the site.
    let settings = app.settings.lock().unwrap();
    if let Some(id) = chosen_id
        && (settings.sign_in(platform).is_none_or(|s| s.mode() != mode)
            || (mode == AuthMode::OAuth
                && settings.platform(platform).client_id.trim() != id.trim()))
    {
        bail!(t!(error.sign_in_interrupted));
    }
    app.secrets.set(platform, mode, cred)?;
    drop(settings);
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
            Some(SignIn::AppPassword(_)) => t!(error.with_app_password),
            _ => t!(error.with_api),
        };
        bail!(t!(error.cookies_refused, platform = platform.title(), instead = instead));
    };
    if !matches!(app.settings().sign_in(platform), Some(SignIn::Site(_))) {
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
    if platform.is_plugin() {
        site.restrict_session(&mut clean);
    }
    let missing: Vec<&str> = site.required().filter(|n| !clean.contains_key(*n)).collect();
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
    let mut cookies: BTreeMap<String, String> = serde_json::from_value(v["cookies"].clone())?;
    let site = platform.site_login().context(t!(error.sign_in_interrupted))?;
    if platform.is_plugin() {
        site.restrict_session(&mut cookies);
    }
    if v["platform"].as_str() != Some(platform.as_str()) || !site.signed_in(&cookies) {
        bail!(t!(error.sign_in_interrupted));
    }
    Ok(Some(Credential { cookies, ..Default::default() }))
}

pub fn logout(app: &App, platform: Platform) -> Result<()> {
    let running = app.login_running.lock().unwrap();
    if *running == Some(platform) {
        bail!(t!(error.window_open));
    }
    forget(app, platform)?;
    drop(running);
    app.log(LogLevel::Info, t!(log.signed_out, platform = platform.title()));
    Ok(())
}

/// Erases the sign-in and what the sign-in window kept.
pub(crate) fn forget(app: &App, platform: Platform) -> Result<()> {
    for mode in [AuthMode::Cookie, AuthMode::OAuth] {
        app.secrets.remove(platform, mode)?;
    }
    // drop the browser profile so the next login starts clean
    let profile = likes_core::paths::data_dir()?.join("webview").join(platform.as_str());
    let _ = std::fs::remove_dir_all(profile);
    app.set_account_error(platform, None);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_way_that_works_is_found_again() {
        let path = std::env::temp_dir().join(format!("likes-way-back-{}.bin", std::process::id()));
        #[cfg(windows)]
        let secrets = SecretStore::new(&path);
        #[cfg(unix)]
        let secrets = SecretStore::with_key(&path, Some([7; 32]));
        let mut settings = Settings::default();
        let x = Platform::X;
        settings.platform_mut(x).mode = AuthMode::OAuth;
        assert_eq!(way_back(&settings, &secrets, x), None, "signed in nowhere");
        secrets.set(x, AuthMode::Cookie, Credential::default()).unwrap();
        assert_eq!(way_back(&settings, &secrets, x), Some(AuthMode::Cookie));
        assert_eq!(way_back(&settings, &secrets, Platform::REDDIT), None);
        secrets.set(x, AuthMode::OAuth, Credential::default()).unwrap();
        assert_eq!(way_back(&settings, &secrets, x), None, "the new one works");
        std::fs::remove_file(path).ok();
    }
}

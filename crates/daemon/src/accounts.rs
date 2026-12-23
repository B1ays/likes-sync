use std::collections::BTreeMap;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use likes_core::model::*;
use likes_core::secrets::Credential;
use likes_ipc::LogLevel;
use likes_providers::oauth;
use tokio::io::AsyncBufReadExt;

use crate::app::App;

/// Starts an interactive login in the background. `link` is a Reddit one-time
/// sign-in link; it is a credential, so it is never logged.
pub fn start_login(app: &Arc<App>, platform: Platform, link: Option<String>, tumblr: Option<(String, String)>) -> Result<()> {
    if platform == Platform::Bluesky {
        bail!("вход в Bluesky идёт по паролю приложения (PUT /api/v1/accounts/bluesky/app-password)");
    }
    if platform == Platform::Tumblr && app.is_server() {
        bail!("на сервере вход в Tumblr идёт по ссылке: POST /api/v1/accounts/tumblr/oauth/start, затем …/oauth/finish с адресом возврата");
    }
    if platform == Platform::Tumblr && tumblr.as_ref().is_none_or(|(id, secret)| id.trim().is_empty() || secret.trim().is_empty()) {
        bail!("Введите Consumer Key и Secret Key в окне приложения на компьютере");
    }
    if app.is_server() {
        bail!("на сервере нет окна для входа: вставьте cookie из браузера (PUT /api/v1/accounts/{}/cookies)", platform.as_str());
    }
    let link = match link {
        None => None,
        Some(l) => {
            if platform != Platform::Reddit {
                bail!("вход по ссылке есть только у Reddit");
            }
            if app.settings().platform(platform).mode != AuthMode::Cookie {
                bail!("вход по ссылке работает в режиме «Вход через сайт»");
            }
            Some(likes_core::links::reddit_magic_link(&l).context("это не ссылка для входа в Reddit")?)
        }
    };
    {
        let mut running = app.login_running.lock().unwrap();
        if running.is_some() {
            bail!("окно входа уже открыто");
        }
        *running = Some(platform);
    }
    let app = app.clone();
    tokio::spawn(async move {
        let mode = app.settings().platform(platform).mode;
        let result = match mode {
            AuthMode::Cookie => cookie_login(platform, link).await,
            AuthMode::OAuth => oauth_login(&app, platform, tumblr).await,
        };
        *app.login_running.lock().unwrap() = None;
        match result {
            Ok(Some(cred)) => match finish(&app, platform, mode, cred).await {
                Ok(name) => {
                    app.set_account_error(platform, None);
                    app.log(LogLevel::Info, format!("{}: вход выполнен ({name})", platform.title()));
                }
                Err(e) => {
                    app.log(LogLevel::Error, format!("{}: не удалось проверить вход: {e:#}", platform.title()));
                }
            },
            Ok(None) => app.log(LogLevel::Info, format!("{}: вход отменён", platform.title())),
            Err(e) => {
                app.log(LogLevel::Error, format!("{}: вход не удался: {e:#}", platform.title()));
            }
        }
    });
    Ok(())
}

/// Verifies the credential with the API and stores it with the account name.
pub(crate) async fn finish(app: &App, platform: Platform, mode: AuthMode, mut cred: Credential) -> Result<String> {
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
    app.secrets.set(platform, mode, cred)?;
    Ok(name.unwrap_or_else(|| "имя пользователя пока не получено".into()))
}

/// Cookies each service needs for a session.
pub fn required_cookies(platform: Platform) -> &'static [&'static str] {
    match platform {
        Platform::Reddit => &["reddit_session"],
        Platform::X => &["auth_token", "ct0"],
        Platform::Pixiv => &["PHPSESSID"],
        Platform::Tumblr | Platform::Bluesky => &[],
    }
}

/// Signs in with cookies copied from a browser. They are checked with the
/// service first; their values are never logged.
pub async fn sign_in_with_cookies(app: &Arc<App>, platform: Platform, cookies: BTreeMap<String, String>) -> Result<String> {
    if platform == Platform::Tumblr {
        bail!("Tumblr поддерживает только OAuth в настольном приложении");
    }
    if platform == Platform::Bluesky {
        bail!("Bluesky не принимает cookie: войдите с паролем приложения");
    }
    if app.settings().platform(platform).mode != AuthMode::Cookie {
        bail!("вставка cookie работает в режиме «Вход через сайт»: переключите его в настройках {}", platform.title());
    }
    let mut clean = BTreeMap::new();
    for (name, value) in cookies {
        let (name, value) = (name.trim(), value.trim());
        if name.is_empty() || value.is_empty() {
            continue;
        }
        let bad = |s: &str| s.chars().any(|c| c.is_control() || c == ';' || c.is_whitespace());
        if bad(name) || bad(value) || name.contains('=') {
            bail!("cookie {name:?} содержит недопустимые символы");
        }
        clean.insert(name.to_string(), value.to_string());
    }
    let missing: Vec<&str> = required_cookies(platform).iter().copied().filter(|n| !clean.contains_key(*n)).collect();
    if !missing.is_empty() {
        bail!("не хватает cookie: {}", missing.join(", "));
    }
    if platform == Platform::Pixiv && clean.get("PHPSESSID").is_some_and(|v| likes_core::links::pixiv_user_id(v).is_none()) {
        bail!("это cookie гостя, а не вошедшего аккаунта: войдите в Pixiv в браузере и скопируйте PHPSESSID снова (она начинается с номера и знака _)");
    }
    let name = finish(app, platform, AuthMode::Cookie, Credential { cookies: clean, ..Default::default() })
        .await
        .map_err(|e| anyhow::anyhow!("{} не принял эти cookie: {e:#}", platform.title()))?;
    app.set_account_error(platform, None);
    app.log(LogLevel::Info, format!("{}: вход выполнен ({name})", platform.title()));
    Ok(name)
}

/// Signs in to Bluesky. Neither the name nor the password is logged; only the
/// session tokens are stored.
pub async fn sign_in_with_app_password(app: &Arc<App>, platform: Platform, identifier: &str, password: &str) -> Result<()> {
    if platform != Platform::Bluesky {
        bail!("вход с паролем приложения есть только у Bluesky");
    }
    let cred = likes_providers::bluesky::sign_in(identifier, password).await?;
    let name = finish(app, platform, AuthMode::OAuth, cred).await?;
    app.set_account_error(platform, None);
    app.log(LogLevel::Info, format!("{}: вход выполнен ({name})", platform.title()));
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

async fn oauth_login(app: &App, platform: Platform, tumblr: Option<(String, String)>) -> Result<Option<Credential>> {
    let (client_id, secret) = match tumblr {
        Some((id, secret)) => (id, Some(secret)),
        None => (app.settings().platform(platform).client_id.clone(), None),
    };
    let login = oauth::begin(platform, &client_id)?;
    let Some(code) = app.callback.authorize(&login).await? else { return Ok(None) };
    Ok(Some(oauth::exchange_code(&login, &code, secret).await?))
}

pub fn logout(app: &App, platform: Platform) -> Result<()> {
    for mode in [AuthMode::Cookie, AuthMode::OAuth] {
        app.secrets.remove(platform, mode)?;
    }
    // drop the browser profile so the next login starts clean
    let profile = likes_core::paths::data_dir()?.join("webview").join(platform.as_str());
    let _ = std::fs::remove_dir_all(profile);
    app.set_account_error(platform, None);
    app.log(LogLevel::Info, format!("{}: выход выполнен", platform.title()));
    Ok(())
}

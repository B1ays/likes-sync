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

/// Starts an interactive login in the background.
pub fn start_login(app: &Arc<App>, platform: Platform) -> Result<()> {
    {
        let mut running = app.login_running.lock().unwrap();
        if running.is_some() {
            bail!("another sign-in window is already open");
        }
        *running = Some(platform);
    }
    let app = app.clone();
    tokio::spawn(async move {
        let mode = app.settings().platform(platform).mode;
        let result = match mode {
            AuthMode::Cookie => cookie_login(platform).await,
            AuthMode::OAuth => oauth_login(&app, platform).await,
        };
        *app.login_running.lock().unwrap() = None;
        match result {
            Ok(Some(cred)) => match finish(&app, platform, mode, cred).await {
                Ok(name) => {
                    app.set_account_error(platform, None);
                    app.log(LogLevel::Info, format!("{}: signed in as {name}", platform.title()));
                }
                Err(e) => {
                    app.set_account_error(platform, Some(format!("{e:#}")));
                    app.log(LogLevel::Error, format!("{}: sign-in check failed: {e:#}", platform.title()));
                }
            },
            Ok(None) => app.log(LogLevel::Info, format!("{}: sign-in cancelled", platform.title())),
            Err(e) => {
                app.set_account_error(platform, Some(format!("{e:#}")));
                app.log(LogLevel::Error, format!("{}: sign-in failed: {e:#}", platform.title()));
            }
        }
    });
    Ok(())
}

/// Verifies the credential with the API and stores it with the account name.
async fn finish(app: &App, platform: Platform, mode: AuthMode, mut cred: Credential) -> Result<String> {
    let provider = likes_providers::build(platform, mode, cred.clone())?;
    let name = provider.whoami().await?;
    cred.username = Some(name.clone());
    app.secrets.set(platform, mode, cred)?;
    Ok(name)
}

fn helper_exe() -> Result<std::path::PathBuf> {
    let exe = std::env::current_exe()?;
    let p = exe.with_file_name("likes-login.exe");
    if !p.exists() {
        bail!("{} not found", p.display());
    }
    Ok(p)
}

/// Runs the WebView2 login helper and reads the captured cookies from its stdout.
/// Ok(None) = the user closed the window.
async fn cookie_login(platform: Platform) -> Result<Option<Credential>> {
    let mut child = tokio::process::Command::new(helper_exe()?)
        .arg(platform.as_str())
        .stdout(Stdio::piped())
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .context("start login window")?;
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

async fn oauth_login(app: &App, platform: Platform) -> Result<Option<Credential>> {
    let client_id = app.settings().platform(platform).client_id.clone();
    let login = oauth::begin(platform, &client_id)?;
    open::that_detached(&login.url).context("open browser")?;
    let code = oauth::wait_for_code(&login, Duration::from_secs(10 * 60)).await?;
    Ok(Some(oauth::exchange_code(&login, &code).await?))
}

pub fn logout(app: &App, platform: Platform) -> Result<()> {
    for mode in [AuthMode::Cookie, AuthMode::OAuth] {
        app.secrets.remove(platform, mode)?;
    }
    // drop the browser profile so the next login starts clean
    let profile = likes_core::paths::data_dir()?.join("webview").join(platform.as_str());
    let _ = std::fs::remove_dir_all(profile);
    app.set_account_error(platform, None);
    app.log(LogLevel::Info, format!("{}: signed out", platform.title()));
    Ok(())
}

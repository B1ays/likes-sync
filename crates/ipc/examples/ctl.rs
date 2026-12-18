//! Debug client: cargo run -p likes-ipc --example ctl -- <ping|status|accounts|stats|media|runs|settings|sync|reclassify|retry|login-reddit|login-x|events|shutdown>

use likes_core::model::Platform;
use likes_ipc::{Client, Request};

fn main() -> anyhow::Result<()> {
    let cmd = std::env::args().nth(1).unwrap_or_else(|| "status".into());
    let pipe = likes_core::paths::PIPE_NAME;
    if cmd == "events" {
        for e in Client::connect(pipe)?.subscribe()? {
            println!("{}", serde_json::to_string(&e?)?);
        }
        return Ok(());
    }
    let req = match cmd.as_str() {
        "ping" => Request::Ping,
        "status" => Request::Status,
        "accounts" => Request::Accounts,
        "stats" => Request::Stats,
        "media" => Request::RecentMedia { limit: 10 },
        "runs" => Request::RecentRuns { limit: 5 },
        "settings" => Request::GetSettings,
        "sync" => Request::SyncNow,
        "reclassify" => Request::Reclassify,
        "retry" => Request::RetryFailed,
        "login-reddit" => Request::StartLogin { platform: Platform::Reddit, link: None },
        "login-x" => Request::StartLogin { platform: Platform::X, link: None },
        "shutdown" => Request::Shutdown,
        other => anyhow::bail!("unknown command {other}"),
    };
    let resp = Client::connect(pipe)?.call(&req)?;
    println!("{}", serde_json::to_string_pretty(&resp)?);
    Ok(())
}

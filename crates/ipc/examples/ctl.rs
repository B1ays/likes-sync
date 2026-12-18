//! Debug client: cargo run -p likes-ipc --example ctl -- <ping|status|accounts|stats|media|runs|settings|sync|reclassify|retry|login-reddit|login-x|events|shutdown|gpu on|off|tags [character|fandom|general]|search kind:name...>

use likes_core::model::{MediaQuery, Platform, TagKind, TagRef};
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
    if cmd == "gpu" {
        // gpu on|off: flips settings.classifier.gpu
        let on = std::env::args().nth(2).as_deref() == Some("on");
        let likes_ipc::Response::Settings(mut s) = Client::connect(pipe)?.call(&Request::GetSettings)? else { anyhow::bail!("no settings") };
        s.classifier.gpu = on;
        println!("{:?}", Client::connect(pipe)?.call(&Request::SetSettings { settings: s })?);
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
        "tags" => Request::TopTags { kind: std::env::args().nth(2).and_then(|k| TagKind::parse(&k)), limit: 30 },
        "search" => Request::Search {
            query: MediaQuery {
                tags: std::env::args()
                    .skip(2)
                    .filter_map(|a| {
                        let (k, n) = a.split_once(':')?;
                        Some(TagRef { kind: TagKind::parse(k)?, name: n.to_string() })
                    })
                    .collect(),
                limit: 5,
                ..Default::default()
            },
        },
        other => anyhow::bail!("unknown command {other}"),
    };
    let resp = Client::connect(pipe)?.call(&req)?;
    println!("{}", serde_json::to_string_pretty(&resp)?);
    Ok(())
}

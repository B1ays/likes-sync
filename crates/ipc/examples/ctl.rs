//! Debug client: cargo run -p likes-ipc --example ctl -- <ping|status|accounts|stats|media|runs|settings|sync|cancel-sync|reclassify|cancel-sorting|retry|login-reddit|login-x|events|shutdown|gpu on|off|web on|off [lan]|web-password [--clear]|tags [character|fandom|general]|search [similar:id] kind:name...>

use likes_core::model::{MediaQuery, Platform, TagKind, TagRef};
use likes_ipc::{Client, Request};

fn main() -> anyhow::Result<()> {
    let cmd = std::env::args().nth(1).unwrap_or_else(|| "status".into());
    let endpoint = likes_core::paths::ipc_endpoint();
    let pipe = endpoint.as_str();
    if cmd == "events" {
        for e in Client::connect(pipe)?.subscribe()? {
            println!("{}", serde_json::to_string(&e?)?);
        }
        return Ok(());
    }
    if cmd == "web" {
        // web on|off [lan]: the library in a browser
        let on = std::env::args().nth(2).as_deref() == Some("on");
        let lan = std::env::args().nth(3).as_deref() == Some("lan");
        let likes_ipc::Response::Settings(mut s) =
            Client::connect(pipe)?.call(&Request::GetSettings)?
        else {
            anyhow::bail!("no settings")
        };
        s.web.enabled = on;
        s.web.lan = lan;
        println!("{:?}", Client::connect(pipe)?.call(&Request::SetSettings { settings: s })?);
        return Ok(());
    }
    if cmd == "web-password" {
        // the password is read from stdin, never from the command line; --clear removes it
        let password = if std::env::args().nth(2).as_deref() == Some("--clear") {
            None
        } else {
            let mut line = String::new();
            std::io::stdin().read_line(&mut line)?;
            Some(line.trim_end_matches(['\r', '\n']).to_string())
        };
        println!("{:?}", Client::connect(pipe)?.call(&Request::SetWebPassword { password })?);
        return Ok(());
    }
    if cmd == "gpu" {
        // gpu on|off: flips settings.classifier.gpu
        let on = std::env::args().nth(2).as_deref() == Some("on");
        let likes_ipc::Response::Settings(mut s) =
            Client::connect(pipe)?.call(&Request::GetSettings)?
        else {
            anyhow::bail!("no settings")
        };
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
        "cancel-sync" => Request::CancelSync,
        "reclassify" => Request::Reclassify,
        "cancel-sorting" => Request::CancelSorting,
        "retry" => Request::RetryFailed,
        "login-reddit" => {
            Request::StartLogin { platform: Platform::REDDIT, link: None, expected_mode: None }
        }
        "login-x" => Request::StartLogin { platform: Platform::X, link: None, expected_mode: None },
        "shutdown" => Request::Shutdown,
        "tags" => Request::TopTags {
            kind: std::env::args().nth(2).and_then(|k| TagKind::parse(&k)),
            limit: 30,
        },
        "search" => Request::Search {
            query: MediaQuery {
                tags: std::env::args()
                    .skip(2)
                    .filter_map(|a| {
                        let (k, n) = a.split_once(':')?;
                        Some(TagRef { kind: TagKind::parse(k)?, name: n.to_string() })
                    })
                    .collect(),
                text: std::env::args()
                    .skip(2)
                    .filter_map(|a| a.strip_prefix("text:").map(String::from))
                    .collect(),
                similar_to: std::env::args()
                    .skip(2)
                    .find_map(|a| a.strip_prefix("similar:")?.parse().ok()),
                description: std::env::args()
                    .skip(2)
                    .find_map(|a| a.strip_prefix("words:").map(String::from)),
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

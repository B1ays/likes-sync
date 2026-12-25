//! Checks how a Reddit gallery post exposes its images, using the stored cookie
//! session (secrets are never printed):
//! cargo run -p likes-providers --example rdiag -- <post permalink>

use likes_core::model::{AuthMode, Platform};
use likes_core::secrets::SecretStore;
use serde_json::Value;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let permalink = std::env::args().nth(1).ok_or_else(|| anyhow::anyhow!("permalink required"))?;
    let cred = SecretStore::default_location()?
        .get(Platform::REDDIT, AuthMode::Cookie)?
        .ok_or_else(|| anyhow::anyhow!("no stored Reddit cookie session"))?;
    let cookie: String =
        cred.cookies.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ");
    let http = reqwest::Client::builder().user_agent(likes_providers::BROWSER_UA).build()?;
    let url = format!("{}.json?raw_json=1", permalink.trim_end_matches('/'));
    let v: Value = http.get(&url).header("cookie", &cookie).send().await?.json().await?;
    let d = &v[0]["data"]["children"][0]["data"];
    println!(
        "is_gallery={} removed={} url={}",
        d["is_gallery"], d["removed_by_category"], d["url"]
    );
    if let Some(mm) = d["media_metadata"].as_object() {
        for (id, m) in mm {
            let s_u = m["s"]["u"].as_str().unwrap_or("");
            println!(
                "{id}: status={} e={} m={} s.u={}",
                m["status"],
                m["e"],
                m["m"],
                &s_u[..s_u.len().min(120)]
            );
            for u in [
                format!("https://i.redd.it/{id}.jpg"),
                format!("https://i.redd.it/{id}.png"),
                s_u.to_string(),
            ] {
                if u.is_empty() {
                    continue;
                }
                let r = http.get(&u).send().await?;
                println!(
                    "   {} {} {}",
                    r.status(),
                    r.headers().get("content-type").and_then(|h| h.to_str().ok()).unwrap_or("-"),
                    &u[..u.len().min(100)]
                );
            }
        }
    }
    Ok(())
}

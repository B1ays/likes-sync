//! Diagnoses the X cookie session stored by the daemon without printing secrets:
//! cargo run -p likes-providers --example xdiag -- <dir to save x-home.html>
//! Prints which markers the x.com page contains and what whoami / Likes return.

use likes_core::model::{AuthMode, Platform, Source};
use likes_core::secrets::SecretStore;
use likes_providers::Provider;
use likes_providers::x_graphql::XGraphql;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let out_dir = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    let store = SecretStore::default_location()?;
    let Some(cred) = store.get(Platform::X, AuthMode::Cookie)? else {
        anyhow::bail!("no stored X cookie session");
    };
    let mut names: Vec<_> = cred.cookies.keys().cloned().collect();
    names.sort();
    println!("cookie names: {names:?}");

    let client = reqwest::Client::builder().user_agent(likes_providers::BROWSER_UA).build()?;
    let cookie: String =
        cred.cookies.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ");
    let resp = client.get("https://x.com/home").header("cookie", &cookie).send().await?;
    let status = resp.status();
    let final_url = resp.url().to_string();
    let html = resp.text().await?;
    let path = std::path::Path::new(&out_dir).join("x-home.html");
    std::fs::write(&path, &html)?;
    println!("home: {status} -> {final_url}, {} bytes, saved to {}", html.len(), path.display());
    for marker in [
        "ondemand.s",
        "\"ondemand\"",
        "ondemand",
        "entry-client-logged-out",
        "loading-x-anim",
        "twitter-site-verification",
        "main.",
        "client-web",
    ] {
        println!("  {marker:<28} {}", html.matches(marker).count());
    }

    let x = XGraphql::new(cred)?;
    match x.whoami().await {
        Ok(n) => println!("whoami: ok ({} chars)", n.len()),
        Err(e) => println!("whoami: {e}"),
    }
    match x.fetch_page(Source::X_LIKES, None).await {
        Ok(p) => println!("likes page: {} posts, next={}", p.posts.len(), p.next.is_some()),
        Err(e) => println!("likes: {e}"),
    }
    Ok(())
}

//! cargo run -p likes-classifier --example classify -- <image>...
//! Downloads the models on first run into %LOCALAPPDATA%\likes-sync\models.

use likes_classifier::{Analyzer, PostText, ensure_assets};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let dir = likes_core::paths::models_dir()?;
    let paths = ensure_assets(&dir, |s| eprintln!("{s}")).await?;
    let t = std::time::Instant::now();
    let mut a = Analyzer::load(&paths, &[])?;
    eprintln!("models ready in {:?}", t.elapsed());
    for path in std::env::args().skip(1) {
        let t = std::time::Instant::now();
        let r = a.analyze(&std::fs::read(&path)?, &PostText { title: "", community: None })?;
        let mut shown: Vec<_> = r.tags.iter().filter(|t| t.score >= 0.5).collect();
        shown.sort_by(|a, b| b.score.total_cmp(&a.score));
        let names: Vec<_> = shown.iter().take(12).map(|t| t.name.as_str()).collect();
        println!("{path}\t{:?}\t{}\t{}\t{:?}", r.folder, r.rating, names.join(", "), t.elapsed());
    }
    Ok(())
}

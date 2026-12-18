//! cargo run -p likes-classifier --example classify -- <image>...
//! Downloads the model on first run into %LOCALAPPDATA%\likes-sync\models.

use likes_classifier::{Classifier, Clip, ensure_assets};
use likes_core::config::ClassifierSettings;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let dir = likes_core::paths::models_dir()?;
    let paths = ensure_assets(&dir, |s| eprintln!("{s}")).await?;
    let t = std::time::Instant::now();
    let clip = Clip::load(&paths)?;
    let mut c = Classifier::new(clip, &ClassifierSettings::default())?;
    eprintln!("model ready in {:?}", t.elapsed());
    for path in std::env::args().skip(1) {
        let t = std::time::Instant::now();
        let p = c.classify(&std::fs::read(&path)?)?;
        println!("{path}\t{}\t{:.2}\t{:?}", p.category, p.score, t.elapsed());
    }
    Ok(())
}

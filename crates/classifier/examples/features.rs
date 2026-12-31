//! cargo run --release -p likes-classifier --example features -- <list> <out>
//! For training/folders: what SigLIP 2 makes of the pictures whose paths are the lines of
//! <list>, 768 little-endian f32 numbers each.

use likes_classifier::{Accel, Analyzer, Picture, ensure_assets};
use likes_core::model::AiLevel;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [list, out] = &args[..] else { anyhow::bail!("a list and a file for the numbers") };
    let paths = ensure_assets(&likes_core::paths::models_dir()?, |_| {}).await?;
    let mut models = Analyzer::load(&paths, &Accel::Cpu, AiLevel::Basic)?;
    let mut numbers = Vec::new();
    for path in std::fs::read_to_string(list)?.lines() {
        let picture = Picture::new(&std::fs::read(path)?, AiLevel::Basic, false)?;
        let seen = models.siglip_features(picture)?;
        numbers.extend(seen.iter().flat_map(|n| n.to_le_bytes()));
    }
    std::fs::write(out, numbers)?;
    Ok(())
}

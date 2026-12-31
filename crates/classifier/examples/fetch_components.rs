//! cargo run --release -p likes-classifier --example fetch_components -- <folder> [--gpu]
//! Downloads the components for a package that needs no downloads of its own, see
//! scripts/build-portable.ps1 and build-linux.sh. --gpu: with what DirectML cards need.

use likes_classifier::assets::ensure_component;
use likes_core::model::{AiLevel, Component};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let gpu = args.iter().any(|a| a == "--gpu");
    let dir = args.iter().find(|a| !a.starts_with("--")).expect("a folder");
    let mut list = AiLevel::Full.components(None);
    // it is in the repository
    list.retain(|c| *c != Component::Folders);
    list.push(Component::SiglipText);
    if gpu {
        list.extend([Component::DirectMl, Component::Pixai]);
    }
    for component in list {
        eprintln!("{component:?}");
        ensure_component(dir.as_ref(), component, |_| {}).await?;
    }
    Ok(())
}

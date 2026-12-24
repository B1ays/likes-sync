//! cargo run --release -p likes-classifier --example classify -- [--gpu] <image>...
//! Downloads the models on first run into %LOCALAPPDATA%\likes-sync\data\models.
//! Prints the folder, rating and top tags per image, then the average time.

use likes_classifier::{Accel, Analyzer, PostText, ensure_assets, ensure_gpu_runtime};
use likes_core::model::AiLevel;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut files: Vec<String> = std::env::args().skip(1).collect();
    let gpu = files.first().is_some_and(|a| a == "--gpu");
    if gpu {
        files.remove(0);
    }
    let dir = likes_core::paths::models_dir()?;
    let paths = ensure_assets(&dir, |s| eprintln!("{s}")).await?;
    // --dml-cpu: the DirectML build of onnxruntime, models on the processor (diagnostics)
    if files.first().is_some_and(|a| a == "--dml-cpu") {
        files.remove(0);
        let rt = ensure_gpu_runtime(&dir, |s| eprintln!("{s}")).await?;
        eprintln!("loading {}", rt.onnxruntime.display());
        likes_classifier::runtime(&rt.onnxruntime, Some(&rt.directml))?;
        eprintln!("runtime loaded");
    }
    // --basic: folders only, by CLIP
    let basic = files.first().is_some_and(|a| a == "--basic");
    if basic {
        files.remove(0);
    }
    let level = if basic { AiLevel::Basic } else { AiLevel::Full };
    let accel = if gpu {
        Accel::Gpu(ensure_gpu_runtime(&dir, |s| eprintln!("{s}")).await?)
    } else {
        Accel::Cpu
    };
    let t = std::time::Instant::now();
    let mut a = Analyzer::load(&paths, &[], &accel, level)?;
    eprintln!("models ready in {:?} on {:?} (gpu error: {:?})", t.elapsed(), a.gpu, a.gpu_error);
    let mut total = std::time::Duration::ZERO;
    for (i, path) in files.iter().enumerate() {
        let bytes = std::fs::read(path)?;
        let t = std::time::Instant::now();
        let r = a.analyze(&bytes, &PostText { title: "", community: None })?;
        let dt = t.elapsed();
        if i > 0 {
            total += dt; // the first run includes warm-up
        }
        let mut shown: Vec<_> = r.tags.iter().filter(|t| t.score >= 0.5).collect();
        shown.sort_by(|a, b| b.score.total_cmp(&a.score));
        let names: Vec<_> = shown.iter().take(8).map(|t| t.name.as_str()).collect();
        println!(
            "{}\t{:?}\t{}\t{}\t{:?}",
            std::path::Path::new(path).file_name().unwrap().to_string_lossy(),
            r.folder,
            r.rating.as_deref().unwrap_or("-"),
            names.join(", "),
            dt
        );
    }
    if files.len() > 1 {
        eprintln!("average after warm-up: {:?}", total / (files.len() as u32 - 1));
    }
    Ok(())
}

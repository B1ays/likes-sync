//! cargo run --release -p likes-classifier --example classify -- [--gpu [--pixai] [--tensorrt]] [--ahead=N] <image>...
//! Downloads the models on first run into %LOCALAPPDATA%\likes-sync\data\models.
//! Prints the folder, rating and top tags per image, then the average time.
//! --ahead: how many pictures are prepared at once while the models work.

use futures::StreamExt;
use likes_classifier::{Accel, Analyzer, Picture, ensure_assets, ensure_gpu_runtime};
use likes_core::model::{AiLevel, Component};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut files: Vec<String> = std::env::args().skip(1).collect();
    let gpu = files.first().is_some_and(|a| a == "--gpu");
    if gpu {
        files.remove(0);
    }
    let pixai = files.first().is_some_and(|a| a == "--pixai");
    if pixai {
        files.remove(0);
    }
    let tensorrt = files.first().is_some_and(|a| a == "--tensorrt");
    if tensorrt {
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
    // --basic: folders only, by SigLIP
    let basic = files.first().is_some_and(|a| a == "--basic");
    if basic {
        files.remove(0);
    }
    let ahead = files.first().and_then(|a| a.strip_prefix("--ahead=")?.parse().ok());
    if ahead.is_some() {
        files.remove(0);
    }
    let level = if basic { AiLevel::Basic } else { AiLevel::Full };
    let accel = if gpu {
        let rt = ensure_gpu_runtime(&dir, |s| eprintln!("{s}")).await?;
        if pixai {
            likes_classifier::assets::ensure_component(&dir, Component::Pixai, |_| {}).await?;
        }
        if tensorrt {
            likes_classifier::assets::ensure_component(&dir, Component::TensorRt, |_| {}).await?;
        }
        let rt = if tensorrt { rt.with_tensorrt(&dir) } else { rt };
        Accel::Gpu(if pixai { rt.with_pixai(&dir) } else { rt })
    } else {
        Accel::Cpu
    };
    let t = std::time::Instant::now();
    let mut a = Analyzer::load(&paths, &accel, level)?;
    eprintln!("models ready in {:?} on {:?} (gpu error: {:?})", t.elapsed(), a.gpu, a.gpu_error);
    eprintln!("PixAI: {} ({:?})", a.uses_pixai(), a.pixai_error);
    eprintln!("TensorRT RTX: {} ({:?})", a.uses_tensorrt(), a.tensorrt_error);
    let mut pictures = futures::stream::iter(files.clone())
        .map(|path| {
            tokio::task::spawn_blocking(move || Picture::new(&std::fs::read(path)?, level, pixai))
        })
        .buffered(ahead.unwrap_or(1));
    let mut started = std::time::Instant::now();
    for (i, path) in files.iter().enumerate() {
        let picture = pictures.next().await.expect("one for each file")??;
        let t = std::time::Instant::now();
        let r = a.analyze(picture)?;
        let dt = t.elapsed();
        if i == 0 {
            started = std::time::Instant::now(); // the first run includes warm-up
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
        eprintln!("average after warm-up: {:?}", started.elapsed() / (files.len() as u32 - 1));
    }
    Ok(())
}

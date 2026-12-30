//! Reads the text of pictures: read_text <models dir> [--gpu] <file>... ; a JSON line each.

use likes_classifier::{Accel, AssetPaths, GpuRuntime, OcrPaths, Page, TextReader};

fn main() -> anyhow::Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let gpu = args.iter().position(|a| a == "--gpu").map(|i| args.remove(i)).is_some();
    let dir = std::path::PathBuf::from(args.remove(0));
    if let Some(list) = args.first().and_then(|a| a.strip_prefix('@')) {
        args = std::fs::read_to_string(list)?.lines().map(String::from).collect();
    }
    let accel = if gpu { Accel::Gpu(GpuRuntime::in_dir(&dir)) } else { Accel::Cpu };
    let mut r = TextReader::load(&OcrPaths::in_dir(&dir), &AssetPaths::in_dir(&dir), &accel)?;
    eprintln!("gpu: {}, error: {:?}", r.gpu, r.gpu_error);
    for f in args {
        let t = std::time::Instant::now();
        let text = Page::new(&std::fs::read(&f)?, r.gpu).and_then(|p| r.read(p));
        let ms = t.elapsed().as_millis() as u64;
        println!(
            "{}",
            serde_json::json!({ "file": f, "ms": ms, "text": text.as_deref().ok(), "error": text.as_ref().err().map(|e| format!("{e:#}")) })
        );
    }
    Ok(())
}

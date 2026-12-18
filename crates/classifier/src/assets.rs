//! Model and runtime files, downloaded on first use:
//! * CLIP ViT-B/32 ONNX export (quantized) from HuggingFace (Xenova/clip-vit-base-patch32);
//! * WD ViT Tagger v3 (SmilingWolf/wd-vit-tagger-v3, pinned commit) for tags and characters;
//! * ONNX Runtime DLL from the official GitHub release (microsoft/onnxruntime).

use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use futures::StreamExt;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

struct Asset {
    base: &'static str,
    url: &'static str,
    file: &'static str,
    sha256: &'static str,
}

const HF: &str = "https://huggingface.co/Xenova/clip-vit-base-patch32/resolve/main";

const WD: &str = "https://huggingface.co/SmilingWolf/wd-vit-tagger-v3/resolve/7f6b584d0bd3f55c4531f14ba3d4761b2bccdc0f";

const VISION: Asset = Asset {
    base: HF,
    url: "onnx/vision_model_quantized.onnx",
    file: "clip-vision-q8.onnx",
    sha256: "583fd1110a514667812fee7d684952aaf82a99b959760c8d7dca7e0ab9839299",
};
const TEXT: Asset = Asset {
    base: HF,
    url: "onnx/text_model_quantized.onnx",
    file: "clip-text-q8.onnx",
    sha256: "73baab855d406190da9faa498cfedf65f15cf309f4cc7385b7b032e6d08e5c3a",
};
const TOKENIZER: Asset = Asset { base: HF, url: "tokenizer.json", file: "clip-tokenizer.json", sha256: "" };
const TAGGER: Asset = Asset {
    base: WD,
    url: "model.onnx",
    file: "wd-vit-tagger-v3.onnx",
    sha256: "35f23693620b668f4d53fd3c62bf65e40af739bc52c7eb0fbc49258b58d065b6",
};
const TAGGER_TAGS: Asset = Asset {
    base: WD,
    url: "selected_tags.csv",
    file: "wd-vit-tagger-v3-tags.csv",
    sha256: "298633d94d0031d2081c0893f29c82eab7f0df00b08483ba8f29d1e979441217",
};

const ORT_ZIP: &str = "https://github.com/microsoft/onnxruntime/releases/download/v1.32.0/onnxruntime-win-x64-1.32.0.zip";
const ORT_ZIP_SHA256: &str = "aaa1d04fcf86bd31e84b90bc0cbde80e632bd0720dcc5d8ba05c4fe45c09d127";
const ORT_DLL_IN_ZIP: &str = "onnxruntime-win-x64-1.32.0/lib/onnxruntime.dll";
const ORT_DLL: &str = "onnxruntime-1.32.0.dll";

#[derive(Debug, Clone)]
pub struct AssetPaths {
    pub vision: PathBuf,
    pub text: PathBuf,
    pub tokenizer: PathBuf,
    pub tagger: PathBuf,
    pub tagger_tags: PathBuf,
    pub onnxruntime: PathBuf,
}

impl AssetPaths {
    pub fn in_dir(dir: &Path) -> Self {
        Self {
            vision: dir.join(VISION.file),
            text: dir.join(TEXT.file),
            tokenizer: dir.join(TOKENIZER.file),
            tagger: dir.join(TAGGER.file),
            tagger_tags: dir.join(TAGGER_TAGS.file),
            onnxruntime: dir.join(ORT_DLL),
        }
    }

    pub fn all_present(&self) -> bool {
        [&self.vision, &self.text, &self.tokenizer, &self.tagger, &self.tagger_tags, &self.onnxruntime].iter().all(|p| p.exists())
    }
}

/// Downloads missing files into `dir`. `progress` receives human readable status lines.
pub async fn ensure_assets(dir: &Path, progress: impl Fn(String)) -> Result<AssetPaths> {
    tokio::fs::create_dir_all(dir).await?;
    let paths = AssetPaths::in_dir(dir);
    let http = reqwest::Client::builder().user_agent("likes-sync").build()?;

    for a in [&VISION, &TEXT, &TOKENIZER, &TAGGER_TAGS, &TAGGER] {
        let dest = dir.join(a.file);
        if !dest.exists() {
            download(&http, &format!("{}/{}", a.base, a.url), &dest, a.sha256, &progress).await?;
        }
    }

    if !paths.onnxruntime.exists() {
        let zip_path = dir.join("onnxruntime.zip");
        download(&http, ORT_ZIP, &zip_path, ORT_ZIP_SHA256, &progress).await?;
        progress("Подготовка модели автосортировки…".into());
        let dll = paths.onnxruntime.clone();
        let zp = zip_path.clone();
        tokio::task::spawn_blocking(move || extract(&zp, ORT_DLL_IN_ZIP, &dll)).await??;
        tokio::fs::remove_file(&zip_path).await.ok();
    }
    Ok(paths)
}

async fn download(http: &reqwest::Client, url: &str, dest: &Path, sha256: &str, progress: &impl Fn(String)) -> Result<()> {
    let name = dest.file_name().unwrap().to_string_lossy().to_string();
    let resp = http.get(url).send().await?.error_for_status().with_context(|| format!("download {url}"))?;
    let total = resp.content_length().unwrap_or(0);
    let part = dest.with_extension("part");
    let mut file = tokio::fs::File::create(&part).await?;
    let mut hasher = Sha256::new();
    let mut done = 0u64;
    let mut last_report = 0u64;
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        hasher.update(&chunk);
        file.write_all(&chunk).await?;
        done += chunk.len() as u64;
        if done - last_report > 8 << 20 || done == total {
            last_report = done;
            progress(format!("Загрузка модели автосортировки: {} из {} МБ", done >> 20, total >> 20));
        }
    }
    file.flush().await?;
    drop(file);
    let got = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>();
    if !sha256.is_empty() && got != sha256 {
        tokio::fs::remove_file(&part).await.ok();
        bail!("checksum mismatch for {name}: expected {sha256}, got {got}");
    }
    tokio::fs::rename(&part, dest).await?;
    Ok(())
}

fn extract(zip_path: &Path, inner: &str, dest: &Path) -> Result<()> {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(zip_path)?)?;
    let mut entry = archive.by_name(inner).with_context(|| format!("{inner} not found in archive"))?;
    let mut buf = Vec::with_capacity(entry.size() as usize);
    entry.read_to_end(&mut buf)?;
    let tmp = dest.with_extension("part");
    std::fs::write(&tmp, buf)?;
    std::fs::rename(tmp, dest)?;
    Ok(())
}

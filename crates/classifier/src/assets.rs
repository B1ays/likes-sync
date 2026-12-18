//! Model and runtime files, downloaded on first use:
//! * CLIP ViT-B/32 ONNX export (quantized) from HuggingFace (Xenova/clip-vit-base-patch32);
//! * WD ViT Tagger v3 (SmilingWolf/wd-vit-tagger-v3, pinned commit) for tags and characters;
//! * ONNX Runtime DLL from the official GitHub release (microsoft/onnxruntime);
//! * for the graphics card option only: the DirectML build of ONNX Runtime and
//!   DirectML.dll from Microsoft's NuGet packages (not published on GitHub).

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

#[cfg(windows)]
const ORT_ZIP: &str = "https://github.com/microsoft/onnxruntime/releases/download/v1.32.0/onnxruntime-win-x64-1.32.0.zip";
#[cfg(windows)]
const ORT_ZIP_SHA256: &str = "aaa1d04fcf86bd31e84b90bc0cbde80e632bd0720dcc5d8ba05c4fe45c09d127";
#[cfg(windows)]
const ORT_DLL_IN_ZIP: &str = "onnxruntime-win-x64-1.32.0/lib/onnxruntime.dll";
#[cfg(windows)]
const ORT_DLL: &str = "onnxruntime-1.32.0.dll";

#[cfg(unix)]
const ORT_ZIP: &str = "https://github.com/microsoft/onnxruntime/releases/download/v1.32.0/onnxruntime-linux-x64-1.32.0.tgz";
#[cfg(unix)]
const ORT_ZIP_SHA256: &str = "bb169b7e374731730d2ae406fb39de7be4b315f413a9132efe896261c31bb503";
/// The library itself; libonnxruntime.so and .so.1 in the archive are links to it.
#[cfg(unix)]
const ORT_DLL_IN_ZIP: &str = "onnxruntime-linux-x64-1.32.0/lib/libonnxruntime.so.1.32.0";
#[cfg(unix)]
const ORT_DLL: &str = "libonnxruntime-1.32.0.so";

/// A file taken out of a pinned package.
struct Packaged {
    url: &'static str,
    sha256: &'static str,
    inner: &'static str,
    file: &'static str,
    file_sha256: &'static str,
}

const DML_DIR: &str = "directml-1.24.4";
const DML_ORT: Packaged = Packaged {
    url: "https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime.directml/1.24.4/microsoft.ml.onnxruntime.directml.1.24.4.nupkg",
    sha256: "57e9f11b73437bef7a309496135d4c1f96b1a8e9ddba60013fa27bfc1d788681",
    inner: "runtimes/win-x64/native/onnxruntime.dll",
    file: "onnxruntime.dll",
    file_sha256: "e7eedec6a6f26dc39dc948276a75ef6d2bee3fff944d874ceed0bbd3b97bff40",
};
const DML_LIB: Packaged = Packaged {
    url: "https://api.nuget.org/v3-flatcontainer/microsoft.ai.directml/1.15.4/microsoft.ai.directml.1.15.4.nupkg",
    sha256: "4e7cb7ddce8cf837a7a75dc029209b520ca0101470fcdf275c1f49736a3615b9",
    inner: "bin/x64-win/DirectML.dll",
    file: "DirectML.dll",
    file_sha256: "9c9e6d822561c6c41b90e6994b3e8857cf1d66dbfb1e0c4c799c7c89b4e92da1",
};

/// ONNX Runtime with DirectML, for running the models on the graphics card.
#[derive(Debug, Clone, PartialEq)]
pub struct GpuRuntime {
    pub onnxruntime: PathBuf,
    pub directml: PathBuf,
}

impl GpuRuntime {
    pub fn in_dir(models: &Path) -> Self {
        let d = models.join(DML_DIR);
        Self { onnxruntime: d.join(DML_ORT.file), directml: d.join(DML_LIB.file) }
    }
}

/// Downloads the DirectML runtime (about 215 MB of packages, 36 MB kept).
pub async fn ensure_gpu_runtime(models: &Path, progress: impl Fn(String)) -> Result<GpuRuntime> {
    let rt = GpuRuntime::in_dir(models);
    let dir = models.join(DML_DIR);
    tokio::fs::create_dir_all(&dir).await?;
    let http = reqwest::Client::builder().user_agent("likes-sync").build()?;
    for (p, dest) in [(&DML_LIB, &rt.directml), (&DML_ORT, &rt.onnxruntime)] {
        if dest.exists() {
            continue;
        }
        let pkg = dir.join(format!("{}.nupkg", p.file));
        download(&http, p.url, &pkg, p.sha256, &progress).await?;
        progress("Подготовка ускорения на видеокарте…".into());
        let (pk, d, inner, sha) = (pkg.clone(), dest.clone(), p.inner, p.file_sha256);
        tokio::task::spawn_blocking(move || -> Result<()> {
            extract(&pk, inner, &d)?;
            let got = sha256_file(&d)?;
            if got != sha {
                std::fs::remove_file(&d).ok();
                bail!("checksum mismatch for {inner}: expected {sha}, got {got}");
            }
            Ok(())
        })
        .await??;
        tokio::fs::remove_file(&pkg).await.ok();
    }
    Ok(rt)
}

fn sha256_file(p: &Path) -> Result<String> {
    let mut h = Sha256::new();
    h.update(std::fs::read(p)?);
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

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
        let zip_path = dir.join(if ORT_ZIP.ends_with(".tgz") { "onnxruntime.tgz" } else { "onnxruntime.zip" });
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

fn extract(archive_path: &Path, inner: &str, dest: &Path) -> Result<()> {
    let buf = if archive_path.extension().is_some_and(|e| e == "tgz") { from_tgz(archive_path, inner)? } else { from_zip(archive_path, inner)? };
    let tmp = dest.with_extension("part");
    std::fs::write(&tmp, buf)?;
    std::fs::rename(tmp, dest)?;
    Ok(())
}

fn from_zip(path: &Path, inner: &str) -> Result<Vec<u8>> {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(path)?)?;
    let mut entry = archive.by_name(inner).with_context(|| format!("{inner} not found in archive"))?;
    let mut buf = Vec::with_capacity(entry.size() as usize);
    entry.read_to_end(&mut buf)?;
    Ok(buf)
}

#[cfg(unix)]
fn from_tgz(path: &Path, inner: &str) -> Result<Vec<u8>> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(std::fs::File::open(path)?));
    for entry in archive.entries()? {
        let mut entry = entry?;
        if entry.path()?.to_str() == Some(inner) {
            let mut buf = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut buf)?;
            return Ok(buf);
        }
    }
    anyhow::bail!("{inner} not found in archive")
}

#[cfg(not(unix))]
fn from_tgz(_: &Path, _: &str) -> Result<Vec<u8>> {
    anyhow::bail!(".tgz archives are used on Linux only")
}

//! Model and runtime files, downloaded on first use:
//! * the picture half of SigLIP 2 B/16 (onnx-community/siglip2-base-patch16-224-ONNX, pinned
//!   commit) for the kind of a picture;
//! * its text half, only on request, to find pictures by a description;
//! * WD ViT Tagger v3 (SmilingWolf/wd-vit-tagger-v3, pinned commit) for tags and characters;
//! * PixAI Tagger v1.0 (nocturna/pixai-tagger-v1.0-onnx, pinned commit) instead of it for
//!   tags on graphics cards with enough memory;
//! * PP-OCRv6 and the PP-OCRv5 reader for Cyrillic (PaddlePaddle, pinned commits) for text in pictures;
//! * ONNX Runtime DLL from the official GitHub release (microsoft/onnxruntime);
//! * for the graphics card option only: the DirectML build of ONNX Runtime and
//!   DirectML.dll from Microsoft's NuGet packages (not published on GitHub);
//! * for NVIDIA RTX 30 and newer also TensorRT RTX, NVIDIA's own package on PyPI.
//!
//! The classifier of folders is not downloaded, it comes with the program. Any other component
//! may come with it too: one that is whole in `paths::bundled_dir` is used from there.

use likes_core::t;
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use futures::StreamExt;
use likes_core::model::{AiLevel, Component, ComponentDownload};
use sha2::{Digest, Sha256};

use crate::folders::Folders;
use crate::tensorrt::{MADE_FOR, TensorRt};
use tokio::io::AsyncWriteExt;

struct Asset {
    base: &'static str,
    url: &'static str,
    file: &'static str,
    sha256: &'static str,
}

const HF: &str = "https://huggingface.co/onnx-community/siglip2-base-patch16-224-ONNX/resolve/dedd1e35000301332db9d8d769b3c0f9d5af72ad";

const WD: &str = "https://huggingface.co/SmilingWolf/wd-vit-tagger-v3/resolve/7f6b584d0bd3f55c4531f14ba3d4761b2bccdc0f";

/// For the processor. The smaller q8 file sees something else in pictures (cosine 0.8 with
/// fp32, most memes are photos to it), this one is nearly exact.
const SIGLIP: Asset = Asset {
    base: HF,
    url: "onnx/vision_model_q4.onnx",
    file: "siglip2-vision-q4.onnx",
    sha256: "03e61be280fb24114facd87a1e1e6b2b654aad49845686da2f930c72740914aa",
};
const SIGLIP_GPU: Asset = Asset {
    base: HF,
    url: "onnx/vision_model_fp16.onnx",
    file: "siglip2-vision-fp16.onnx",
    sha256: "a1959f7bd3993a607e48839f6d01e25b876fe76afda301b028b78eef68aabd95",
};
/// Half the size of fp16 and as good; the smaller int8 file understands Russian much worse.
const SIGLIP_TEXT: Asset = Asset {
    base: HF,
    url: "onnx/text_model_q4f16.onnx",
    file: "siglip2-text-q4f16.onnx",
    sha256: "596e67924c3d4b15d30f7532d892da13cfe26fbc229b4442a911bfce16498154",
};
const SIGLIP_TOKENIZER: Asset = Asset {
    base: HF,
    url: "tokenizer.json",
    file: "siglip2-tokenizer.json",
    sha256: "cb9140fae3ac5122c972d37adf83e1248471a38147ad76f8215c8872c6fd8322",
};
/// CLIP did the same work before SigLIP 2.
const REPLACED: &[&str] = &[
    "clip-vision-q8.onnx",
    "clip-text-q8.onnx",
    "clip-vision-fp16.onnx",
    "clip-text-fp16.onnx",
    "clip-tokenizer.json",
];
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

const PIXAI_HF: &str = "https://huggingface.co/nocturna/pixai-tagger-v1.0-onnx/resolve/2d0a6a9e85c0152212e07d0c6529bda4ccac21f4";
/// Changed after the download, see `prepare_pixai`.
const PIXAI: Asset = Asset {
    base: PIXAI_HF,
    url: "model.onnx",
    file: "pixai-tagger-v1.onnx",
    sha256: "b92931bb37dc464697be6e79c963d4cb456dc260936e936a040b0a79845df31c",
};
/// The configuration has the list of tags.
const PIXAI_TAGS: Asset = Asset {
    base: PIXAI_HF,
    url: "config.json",
    file: "pixai-tagger-v1.json",
    sha256: "f8a19b38661c37dc5fd519f2137be70f6f897972021b4ebc17b7d35a0e27b9dd",
};

/// Finds lines of text.
const OCR_LINES: Asset = Asset {
    base: "https://huggingface.co/PaddlePaddle/PP-OCRv6_medium_det_onnx/resolve/61323801669c338b7891481ec7bac61ce31b576a",
    url: "inference.onnx",
    file: "ppocr-v6-lines.onnx",
    sha256: "eb13b44b25bb36f89528b68720af8a61d9cf381176107f465db1757b65d086e1",
};
const OCR_MAIN: &str = "https://huggingface.co/PaddlePaddle/PP-OCRv6_medium_rec_onnx/resolve/50c7eacafc52fa7bcf4194e8cd08e46f8558504b";
/// Reads Latin, Japanese and Chinese scripts.
const OCR_READER: Asset = Asset {
    base: OCR_MAIN,
    url: "inference.onnx",
    file: "ppocr-v6-reader.onnx",
    sha256: "9c09abf0957f7968c7586464b7397b84ad2387a0497a351af40e9acc71b673ba",
};
/// Its configuration has the list of characters.
const OCR_READER_CHARS: Asset = Asset {
    base: OCR_MAIN,
    url: "inference.yml",
    file: "ppocr-v6-reader.yml",
    sha256: "991b700facf5b50a7de193468207d5f4255b538dde0d312ae3b7c7a9b6873129",
};
const OCR_ESLAV: &str = "https://huggingface.co/PaddlePaddle/eslav_PP-OCRv5_mobile_rec_onnx/resolve/9a32171fc5718746875e1a261818884517975013";
const OCR_CYRILLIC: Asset = Asset {
    base: OCR_ESLAV,
    url: "inference.onnx",
    file: "ppocr-v5-cyrillic.onnx",
    sha256: "b3018ef2b09a0250b6e0c8e871c927098363e5fd4df890cc68e8358eb0aaf1bd",
};
const OCR_CYRILLIC_CHARS: Asset = Asset {
    base: OCR_ESLAV,
    url: "inference.yml",
    file: "ppocr-v5-cyrillic.yml",
    sha256: "025039bac23eb4a308efcefa4d58eab3af440767815c6ba6938468bf6353ee5a",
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

/// See `folders`.
const FOLDERS: &str = "folders-siglip2.bin";

const TENSORRT: &str = "tensorrt-rtx-0.5.1";
const TENSORRT_URL: &str = "https://files.pythonhosted.org/packages/95/f0/9e95f800336a33d74161a2a03c5130928c1150d77a4438e759952bc6c5d1/onnxruntime_ep_nv_tensorrt_rtx_cu13-0.5.1-py3-none-win_amd64.whl";
const TENSORRT_SHA256: &str = "0c07ab437d27711f92bd7caa57f7a23659d6e71124743ccfe5463f5cdc8c708a";
/// Where TensorRT RTX keeps what it has made of the models for the card.
const PREPARED: &str = "pixai-tensorrt";
const TENSORRT_LIBRARY: &str = "onnxruntime_providers_nv_tensorrt_rtx.dll";
/// NVIDIA wants the libraries kept together, and its notices with them.
const TENSORRT_FILES: [&str; 7] = [
    "TRTRTX_README.txt",
    "TRTRTX_Acknowledgements.txt",
    "cudart64_13.dll",
    "tensorrt_onnxparser_rtx_1_8.dll",
    "tensorrt_plugins.dll",
    "tensorrt_rtx_1_8.dll",
    TENSORRT_LIBRARY,
];

/// ONNX Runtime with DirectML and the fp16 SigLIP, for running the models on the graphics card.
#[derive(Debug, Clone, PartialEq)]
pub struct GpuRuntime {
    pub onnxruntime: PathBuf,
    pub directml: PathBuf,
    pub siglip: PathBuf,
    /// The model and the tags of PixAI, when it is to be used.
    pub pixai: Option<(PathBuf, PathBuf)>,
    /// Runs the tagger in place of DirectML, when it is to be used.
    pub tensorrt: Option<TensorRt>,
}

impl GpuRuntime {
    pub fn in_dir(models: &Path) -> Self {
        Self::at(&place(models, Component::DirectMl))
    }

    fn at(models: &Path) -> Self {
        let d = models.join(DML_DIR);
        Self {
            onnxruntime: d.join(DML_ORT.file),
            directml: d.join(DML_LIB.file),
            siglip: models.join(SIGLIP_GPU.file),
            pixai: None,
            tensorrt: None,
        }
    }

    /// With PixAI for the tags, if it is installed.
    pub fn with_pixai(mut self, models: &Path) -> Self {
        let dir = place(models, Component::Pixai);
        self.pixai = whole(&dir, Component::Pixai)
            .then(|| (dir.join(PIXAI.file), dir.join(PIXAI_TAGS.file)));
        self
    }

    /// With TensorRT RTX for the tagger, if it is installed.
    pub fn with_tensorrt(mut self, models: &Path) -> Self {
        let dir = place(models, Component::TensorRt);
        self.tensorrt = whole(&dir, Component::TensorRt).then(|| TensorRt {
            library: dir.join(TENSORRT).join(TENSORRT_LIBRARY),
            prepared: models.join(PREPARED),
            version: format!("{TENSORRT}\n{}", PIXAI.sha256),
        });
        self
    }

    /// The DirectML runtime itself: enough to run the tagger on the card.
    pub fn runtime_present(&self) -> bool {
        present(&self.directml) && present(&self.onnxruntime)
    }

    /// The fp16 SigLIP for the card. Without it SigLIP stays on the processor.
    pub fn siglip_present(&self) -> bool {
        present(&self.siglip)
    }
}

/// Downloads the DirectML runtime and the fp16 SigLIP (about 400 MB, 220 MB kept).
pub async fn ensure_gpu_runtime(models: &Path, progress: impl Fn(String)) -> Result<GpuRuntime> {
    ensure_component(models, Component::DirectMl, |d| {
        progress(format!("{}: {} bytes", d.file, d.done))
    })
    .await?;
    Ok(GpuRuntime::in_dir(models))
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent("likes-sync")
        .read_timeout(std::time::Duration::from_secs(60))
        .build()?)
}

async fn install_gpu(models: &Path, progress: &impl Fn(&str, u64, Option<u64>)) -> Result<()> {
    let rt = GpuRuntime::at(models);
    let dir = models.join(DML_DIR);
    tokio::fs::create_dir_all(&dir).await?;
    let http = client()?;
    for (p, dest) in [(&DML_LIB, &rt.directml), (&DML_ORT, &rt.onnxruntime)] {
        if present(dest) {
            continue;
        }
        let pkg = dir.join(format!("{}.nupkg", p.file));
        download(&http, p.url, &pkg, p.sha256, progress).await?;
        progress(t!(components.unpacking_directml), 0, None);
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
    if !rt.siglip_present() {
        let url = format!("{}/{}", SIGLIP_GPU.base, SIGLIP_GPU.url);
        download(&http, &url, &rt.siglip, SIGLIP_GPU.sha256, progress).await?;
    }
    Ok(())
}

async fn install_tensorrt(models: &Path, progress: &impl Fn(&str, u64, Option<u64>)) -> Result<()> {
    let dir = models.join(TENSORRT);
    tokio::fs::create_dir_all(&dir).await?;
    let package = dir.join("package.whl");
    download(&client()?, TENSORRT_URL, &package, TENSORRT_SHA256, progress).await?;
    progress(t!(components.unpacking_tensorrt), 0, None);
    let from = package.clone();
    tokio::task::spawn_blocking(move || {
        TENSORRT_FILES.iter().try_for_each(|file| {
            extract(&from, &format!("onnxruntime_ep_nv_tensorrt_rtx/{file}"), &dir.join(file))
        })
    })
    .await??;
    tokio::fs::remove_file(&package).await.ok();
    Ok(())
}

fn sha256_file(p: &Path) -> Result<String> {
    let mut h = Sha256::new();
    h.update(std::fs::read(p)?);
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

#[derive(Debug, Clone)]
pub struct AssetPaths {
    pub siglip: PathBuf,
    pub folders: PathBuf,
    pub tagger: PathBuf,
    pub tagger_tags: PathBuf,
    pub onnxruntime: PathBuf,
}

impl AssetPaths {
    pub fn in_dir(dir: &Path) -> Self {
        let tagger = place(dir, Component::Tagger);
        Self {
            siglip: place(dir, Component::Siglip).join(SIGLIP.file),
            folders: place(dir, Component::Folders).join(FOLDERS),
            tagger: tagger.join(TAGGER.file),
            tagger_tags: tagger.join(TAGGER_TAGS.file),
            onnxruntime: place(dir, Component::Runtime).join(ORT_DLL),
        }
    }

    /// Everything the sorting needs; the tagger only for the full set of features.
    pub fn all_present(&self, level: AiLevel) -> bool {
        let tagger = [&self.tagger, &self.tagger_tags];
        [&self.siglip, &self.onnxruntime].iter().all(|p| present(p))
            && Folders::load(&self.folders).is_ok()
            && (level != AiLevel::Full || tagger.iter().all(|p| present(p)))
    }
}

/// Files of the text reader.
#[derive(Debug, Clone)]
pub struct OcrPaths {
    pub lines: PathBuf,
    pub main: PathBuf,
    pub main_chars: PathBuf,
    pub cyrillic: PathBuf,
    pub cyrillic_chars: PathBuf,
}

impl OcrPaths {
    pub fn in_dir(dir: &Path) -> Self {
        let dir = place(dir, Component::Ocr);
        Self {
            lines: dir.join(OCR_LINES.file),
            main: dir.join(OCR_READER.file),
            main_chars: dir.join(OCR_READER_CHARS.file),
            cyrillic: dir.join(OCR_CYRILLIC.file),
            cyrillic_chars: dir.join(OCR_CYRILLIC_CHARS.file),
        }
    }
}

/// Files of the text half of SigLIP.
#[derive(Debug, Clone)]
pub struct WordsPaths {
    pub model: PathBuf,
    pub tokenizer: PathBuf,
}

impl WordsPaths {
    pub fn in_dir(dir: &Path) -> Self {
        let dir = place(dir, Component::SiglipText);
        Self { model: dir.join(SIGLIP_TEXT.file), tokenizer: dir.join(SIGLIP_TOKENIZER.file) }
    }
}

/// Downloads missing files into `dir`. `progress` receives human readable status lines.
pub async fn ensure_assets(dir: &Path, progress: impl Fn(String)) -> Result<AssetPaths> {
    for component in [Component::Siglip, Component::Tagger, Component::Runtime] {
        ensure_component(dir, component, |d| progress(format!("{}: {} bytes", d.file, d.done)))
            .await?;
    }
    Ok(AssetPaths::in_dir(dir))
}

fn present(path: &Path) -> bool {
    path.metadata().is_ok_and(|m| m.is_file() && m.len() > 0)
}

fn model_files(component: Component) -> &'static [Asset] {
    match component {
        Component::Siglip => &[SIGLIP],
        Component::SiglipText => &[SIGLIP_TOKENIZER, SIGLIP_TEXT],
        Component::Tagger => &[TAGGER_TAGS, TAGGER],
        Component::Pixai => &[PIXAI_TAGS, PIXAI],
        Component::Ocr => {
            &[OCR_READER_CHARS, OCR_CYRILLIC_CHARS, OCR_CYRILLIC, OCR_LINES, OCR_READER]
        }
        _ => &[],
    }
}

/// Where a component is: with the program if it is whole there, or in the folder for downloads.
fn place(models: &Path, component: Component) -> PathBuf {
    choose(likes_core::paths::bundled_dir(), models, component)
}

fn choose(bundled: Option<PathBuf>, models: &Path, component: Component) -> PathBuf {
    bundled.filter(|dir| whole(dir, component)).unwrap_or_else(|| models.to_path_buf())
}

pub fn installed(dir: &Path, component: Component) -> bool {
    whole(&place(dir, component), component)
}

/// All files of the component are in this folder.
fn whole(dir: &Path, component: Component) -> bool {
    match component {
        Component::Folders => Folders::load(&dir.join(FOLDERS)).is_ok(),
        Component::DirectMl => {
            let rt = GpuRuntime::at(dir);
            rt.runtime_present() && rt.siglip_present()
        }
        Component::TensorRt => TENSORRT_FILES.iter().all(|f| present(&dir.join(TENSORRT).join(f))),
        Component::Runtime => present(&dir.join(ORT_DLL)),
        _ => model_files(component).iter().all(|a| present(&dir.join(a.file))),
    }
}

/// Bytes the files of a component take on the disk.
pub fn size(dir: &Path, component: Component) -> u64 {
    let dir = &place(dir, component);
    let len = |path: PathBuf| path.metadata().map_or(0, |m| m.len());
    match component {
        Component::Folders => len(dir.join(FOLDERS)),
        Component::DirectMl => {
            let rt = GpuRuntime::at(dir);
            len(rt.onnxruntime) + len(rt.directml) + len(rt.siglip)
        }
        Component::TensorRt => folder_size(&dir.join(TENSORRT)),
        Component::Runtime => len(dir.join(ORT_DLL)),
        _ => model_files(component).iter().map(|a| len(dir.join(a.file))).sum(),
    }
}

/// Bytes of the models made for the graphics card; 0 while they are not ready.
pub fn prepared_size(dir: &Path) -> u64 {
    let dir = dir.join(PREPARED);
    if present(&dir.join(MADE_FOR)) { folder_size(&dir) } else { 0 }
}

/// Of the files right in the folder.
fn folder_size(dir: &Path) -> u64 {
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten();
    files.filter_map(|f| f.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()
}

pub async fn ensure_component(
    dir: &Path,
    component: Component,
    report: impl Fn(ComponentDownload),
) -> Result<()> {
    if installed(dir, component) {
        return Ok(());
    }
    let progress = |file: &str, done, total| {
        report(ComponentDownload { component, file: file.into(), done, total })
    };
    if component == Component::Folders {
        bail!(t!(components.folders_lost));
    }
    if component == Component::DirectMl {
        return install_gpu(dir, &progress).await;
    }
    if component == Component::TensorRt {
        return install_tensorrt(dir, &progress).await;
    }
    tokio::fs::create_dir_all(dir).await?;
    let http = client()?;
    for a in model_files(component) {
        let dest = dir.join(a.file);
        if present(&dest) {
            continue;
        }
        let url = format!("{}/{}", a.base, a.url);
        if a.file == PIXAI.file {
            // gets its name only when it is ready for use
            let raw = dest.with_extension("download");
            download(&http, &url, &raw, a.sha256, &progress).await?;
            let file = raw.clone();
            tokio::task::spawn_blocking(move || prepare_pixai(&file)).await??;
            tokio::fs::rename(&raw, &dest).await?;
        } else {
            download(&http, &url, &dest, a.sha256, &progress).await?;
        }
    }
    if component == Component::Siglip {
        for file in REPLACED {
            tokio::fs::remove_file(dir.join(file)).await.ok();
        }
    }
    if component == Component::Runtime {
        let zip_path =
            dir.join(if ORT_ZIP.ends_with(".tgz") { "onnxruntime.tgz" } else { "onnxruntime.zip" });
        download(&http, ORT_ZIP, &zip_path, ORT_ZIP_SHA256, &progress).await?;
        progress(t!(components.unpacking_runtime), 0, None);
        let dll = dir.join(ORT_DLL);
        let zp = zip_path.clone();
        tokio::task::spawn_blocking(move || extract(&zp, ORT_DLL_IN_ZIP, &dll)).await??;
        tokio::fs::remove_file(&zip_path).await.ok();
    }
    Ok(())
}

fn prepare_pixai(model: &Path) -> Result<()> {
    use std::io::Write;
    for_directml(model)?;
    let mut file = std::fs::File::options().append(true).open(model)?;
    file.write_all(&crate::tagger::extra_output(crate::tagger::PIXAI_FEATURES))?;
    file.sync_all()?;
    Ok(())
}

/// DirectML refuses a Reshape with `allowzero` set to 1. It only matters for sizes of 0,
/// which PixAI does not have, so it is set to 0 in the file. Returns how many were changed.
fn for_directml(model: &Path) -> Result<usize> {
    use std::io::{Seek, SeekFrom, Write};
    // AttributeProto: name (1) = "allowzero", i (3) = 1
    const SET: &[u8] = b"\x0a\x09allowzero\x18\x01";
    let mut file = std::fs::File::options().read(true).write(true).open(model)?;
    // read in parts that overlap: the file has a gigabyte
    let mut part = Vec::new();
    let (mut start, mut found) = (0u64, Vec::new());
    while (&mut file).take(1 << 22).read_to_end(&mut part)? > 0 {
        let places = part.windows(SET.len()).enumerate().filter(|(_, w)| *w == SET);
        found.extend(places.map(|(at, _)| start + (at + SET.len() - 1) as u64));
        let seen = part.len().saturating_sub(SET.len() - 1);
        start += seen as u64;
        part.drain(..seen);
    }
    for at in &found {
        file.seek(SeekFrom::Start(*at))?;
        file.write_all(&[0])?;
    }
    file.sync_all()?;
    Ok(found.len())
}

async fn download(
    http: &reqwest::Client,
    url: &str,
    dest: &Path,
    sha256: &str,
    progress: &impl Fn(&str, u64, Option<u64>),
) -> Result<()> {
    let name = dest.file_name().unwrap().to_string_lossy().to_string();
    progress(&name, 0, None);
    let resp = http
        .get(url)
        .send()
        .await?
        .error_for_status()
        .with_context(|| format!("download {url}"))?;
    let total = resp.content_length().filter(|n| *n > 0);
    progress(&name, 0, total);
    let part = dest.with_extension("part");
    let mut file = tokio::fs::File::create(&part).await?;
    let mut hasher = Sha256::new();
    let mut done = 0u64;
    let mut last_report = std::time::Instant::now();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        hasher.update(&chunk);
        file.write_all(&chunk).await?;
        done += chunk.len() as u64;
        if last_report.elapsed().as_millis() >= 200 || Some(done) == total {
            last_report = std::time::Instant::now();
            progress(&name, done, total);
        }
    }
    file.flush().await?;
    drop(file);
    anyhow::ensure!(done > 0, "empty download: {name}");
    let got = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>();
    if !sha256.is_empty() && got != sha256 {
        tokio::fs::remove_file(&part).await.ok();
        bail!("checksum mismatch for {name}: expected {sha256}, got {got}");
    }
    tokio::fs::rename(&part, dest).await?;
    Ok(())
}

fn extract(archive_path: &Path, inner: &str, dest: &Path) -> Result<()> {
    let buf = if archive_path.extension().is_some_and(|e| e == "tgz") {
        from_tgz(archive_path, inner)?
    } else {
        from_zip(archive_path, inner)?
    };
    let tmp = dest.with_extension("part");
    std::fs::write(&tmp, buf)?;
    std::fs::rename(tmp, dest)?;
    Ok(())
}

fn from_zip(path: &Path, inner: &str) -> Result<Vec<u8>> {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(path)?)?;
    let mut entry =
        archive.by_name(inner).with_context(|| format!("{inner} not found in archive"))?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn component_requires_all_files_and_ignores_partial_downloads() {
        let dir = std::env::temp_dir().join(format!("likes-assets-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let paths = AssetPaths::in_dir(&dir);
        fs::write(paths.siglip.with_extension("part"), [1]).unwrap();
        assert!(!installed(&dir, Component::Siglip));
        fs::write(&paths.siglip, [1]).unwrap();
        assert!(installed(&dir, Component::Siglip));
        fs::write(&paths.tagger, [1]).unwrap();
        assert!(!installed(&dir, Component::Tagger));
        fs::write(&paths.tagger_tags, [1]).unwrap();
        assert!(installed(&dir, Component::Tagger));
        fs::write(&paths.onnxruntime, []).unwrap();
        assert!(!installed(&dir, Component::Runtime));
        fs::write(&paths.onnxruntime, [1]).unwrap();
        assert!(paths.all_present(AiLevel::Full));
        let gpu = GpuRuntime::in_dir(&dir);
        fs::create_dir(gpu.directml.parent().unwrap()).unwrap();
        fs::write(&gpu.directml, [1]).unwrap();
        assert!(!installed(&dir, Component::DirectMl));
        fs::write(&gpu.onnxruntime, [1]).unwrap();
        assert!(gpu.runtime_present() && !installed(&dir, Component::DirectMl));
        fs::write(&gpu.siglip, [1]).unwrap();
        assert!(gpu.siglip_present() && installed(&dir, Component::DirectMl));
        fs::create_dir(dir.join(TENSORRT)).unwrap();
        for file in TENSORRT_FILES {
            assert!(gpu.clone().with_tensorrt(&dir).tensorrt.is_none());
            fs::write(dir.join(TENSORRT).join(file), [1]).unwrap();
        }
        assert!(gpu.with_tensorrt(&dir).tensorrt.is_some());
        assert_eq!(size(&dir, Component::Siglip), 1);
        assert_eq!(size(&dir, Component::Tagger), 2);
        assert_eq!(size(&dir, Component::Ocr), 0);
        assert_eq!(size(&dir, Component::DirectMl), 3);
        assert_eq!(size(&dir, Component::TensorRt), TENSORRT_FILES.len() as u64);
        fs::create_dir(dir.join(PREPARED)).unwrap();
        fs::write(dir.join(PREPARED).join("model.onnx"), [1; 5]).unwrap();
        assert_eq!(prepared_size(&dir), 0);
        fs::write(dir.join(PREPARED).join(MADE_FOR), [1]).unwrap();
        assert_eq!(prepared_size(&dir), 6);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_whole_component_next_to_the_program_goes_first() {
        let dir = std::env::temp_dir().join(format!("likes-bundled-{}", std::process::id()));
        let (bundled, models) = (dir.join("components"), dir.join("models"));
        fs::create_dir_all(&bundled).unwrap();
        let from = |c| choose(Some(bundled.clone()), &models, c);
        assert_eq!(from(Component::Tagger), models);
        fs::write(bundled.join(TAGGER.file), [1]).unwrap();
        assert_eq!(from(Component::Tagger), models);
        fs::write(bundled.join(TAGGER_TAGS.file), [1]).unwrap();
        assert_eq!(from(Component::Tagger), bundled);
        assert_eq!(from(Component::Siglip), models);
        assert_eq!(choose(None, &models, Component::Tagger), models);
        // a damaged classifier is as good as none
        fs::write(bundled.join(FOLDERS), [1; 100]).unwrap();
        assert!(!whole(&bundled, Component::Folders));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_model_is_changed_for_directml() {
        let path = std::env::temp_dir().join(format!("likes-model-{}", std::process::id()));
        let set = b"\x0a\x09allowzero\x18\x01\xa0\x01\x02";
        // at the start, across the parts the file is read in, and at the end
        let mut model = set.to_vec();
        model.resize((1 << 22) - 5, 7);
        model.extend(set);
        model.extend(b"\x0a\x09allowzero\x18\x00");
        model.extend(set);
        fs::write(&path, &model).unwrap();
        assert_eq!(for_directml(&path).unwrap(), 3);
        let after = fs::read(&path).unwrap();
        assert_eq!(after.len(), model.len());
        assert_eq!(after.iter().zip(&model).filter(|(a, b)| a != b).count(), 3);
        assert_eq!(for_directml(&path).unwrap(), 0);
        fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn report_progress_and_publish_only_verified_files() {
        use std::sync::Mutex;
        use tokio::io::AsyncReadExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let _ = socket.read(&mut [0; 1024]).await.unwrap();
                socket
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc",
                    )
                    .await
                    .unwrap();
            }
        });
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let dir = std::env::temp_dir().join(format!("likes-transfer-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let dest = dir.join("test.onnx");
        let reports = Mutex::new(Vec::new());
        let report = |name: &str, done, total| {
            assert_eq!(name, "test.onnx");
            reports.lock().unwrap().push((done, total));
        };
        assert!(download(&http, &url, &dest, "bad", &report).await.is_err());
        assert!(!dest.exists() && !dest.with_extension("part").exists());
        let valid: String = Sha256::digest(b"abc").iter().map(|b| format!("{b:02x}")).collect();
        download(&http, &url, &dest, &valid, &report).await.unwrap();
        server.await.unwrap();
        assert_eq!(fs::read(dest).unwrap(), b"abc");
        assert_eq!(reports.lock().unwrap().last(), Some(&(3, Some(3))));
        fs::remove_dir_all(dir).unwrap();
    }
}

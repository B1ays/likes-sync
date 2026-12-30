//! Image analysis: content tags, characters and rating (WD tagger or PixAI), photo /
//! screenshot / drawing detection (SigLIP 2), and the folder a file goes to.

pub mod assets;
pub mod gpu;
pub mod names;
mod ocr;
mod siglip;
pub mod tagger;
mod tensorrt;
pub mod words;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub use assets::{AssetPaths, GpuRuntime, ensure_assets, ensure_gpu_runtime};
pub use assets::{OcrPaths, WordsPaths};
pub use ocr::{Page, TextReader};
pub use siglip::Siglip;
pub use tensorrt::{TensorRt, fits as fits_tensorrt};

use anyhow::{Context, Result, anyhow};
use image::{DynamicImage, RgbImage};
use likes_core::model::{AiLevel, FolderKind, NewTag, TagKind};
use ndarray::Array4;
use ort::environment::Environment;
use ort::session::Session;
use ort::session::builder::SessionBuilder;

use tagger::{
    CATEGORY_CHARACTER, CATEGORY_GENERAL, CATEGORY_RATING, CATEGORY_SOURCE, Device, TagDef, Tagger,
};

/// Scores below these are not stored at all.
const STORE_GENERAL: f32 = 0.25;
const STORE_CHARACTER: f32 = 0.5;
/// A character must be at least this sure to name its fandom.
const FANDOM_FROM_CHARACTER: f32 = likes_core::db::CHARACTER_MIN_SCORE;
/// The source of a picture named by PixAI is as often right from this score up as a character.
const SOURCE_MIN: f32 = 0.6;

/// From what scores up a picture is a comic or a meme.
#[derive(Debug, Clone, Copy)]
pub struct Cuts {
    comic: f32,
    meme: f32,
}

const WD_CUTS: Cuts = Cuts { comic: 0.5, meme: 0.5 };
/// Picked so that PixAI puts pictures into the same folders as WD.
const PIXAI_CUTS: Cuts = Cuts { comic: 0.3, meme: 0.7 };

pub(crate) fn session_builder(env: &Environment, gpu: bool) -> Result<SessionBuilder> {
    let mut b = Session::builder(env).map_err(|e| anyhow!("{e}"))?;
    if gpu {
        b = b
            .with_memory_pattern(false)
            .map_err(|e| anyhow!("{e}"))?
            .with_execution_providers([dml_ep().build().error_on_failure()])
            .map_err(|e| anyhow!("DirectML: {e}"))?;
    } else {
        b = b
            .with_intra_threads(threads())
            .map_err(|e| anyhow!("{e}"))?
            // threads that wait by spinning take the processor from everything else
            .with_intra_op_spinning(false)
            .map_err(|e| anyhow!("{e}"))?;
    }
    Ok(b)
}

/// Threads of a model on the processor: half of what there is, so that the computer stays
/// usable. More than 8 add little.
fn threads() -> usize {
    std::thread::available_parallelism().map_or(2, |n| n.get() / 2).clamp(2, 8)
}

pub(crate) fn session(env: &Environment, path: &Path, gpu: bool) -> Result<Session> {
    session_builder(env, gpu)?
        .commit_from_file(path)
        .map_err(|e| anyhow!("load {}: {e}", path.display()))
}

fn dml_ep() -> ort::ep::DirectML {
    ort::ep::DirectML::default()
        .with_device_filter(ort::ep::directml::DeviceFilter::Gpu)
        .with_performance_preference(ort::ep::directml::PerformancePreference::HighPerformance)
}

/// Asks Windows not to save power on this process. Without it a program with no window in
/// front may get only the slow cores of a hybrid processor: sorting took four times longer.
#[cfg(windows)]
fn full_speed() {
    use windows::Win32::System::Threading::*;
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    // SAFETY: the pointer and the size are those of `state`
    let r = unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            (&raw const state).cast(),
            size_of_val(&state) as u32,
        )
    };
    if let Err(e) = r {
        tracing::debug!("power throttling stays on: {e}");
    }
}

#[cfg(not(windows))]
fn full_speed() {}

static RUNTIME: std::sync::Mutex<Option<(std::path::PathBuf, Environment)>> =
    std::sync::Mutex::new(None);

/// The onnxruntime DLL loaded in this process, if any. It stays loaded until exit.
pub fn loaded_runtime() -> Option<std::path::PathBuf> {
    RUNTIME.lock().unwrap().as_ref().map(|(p, _)| p.clone())
}

/// Loads onnxruntime from `dll` (once per process; DirectML.dll first when given).
/// Asking for a different DLL later fails: the process has to restart.
pub fn runtime(dll: &Path, directml: Option<&Path>) -> Result<Environment> {
    let mut g = RUNTIME.lock().unwrap();
    if let Some((p, env)) = g.as_ref() {
        if p == dll {
            return Ok(env.clone());
        }
        return Err(anyhow!("another onnxruntime is already loaded ({})", p.display()));
    }
    if let Some(d) = directml {
        gpu::preload(d)?;
    }
    let env = ort::init_from(dll)
        .map_err(|e| anyhow!("load onnxruntime: {e}"))?
        .with_name("likes-sync")
        .build()
        .map_err(|e| anyhow!("onnxruntime environment: {e}"))?;
    full_speed();
    *g = Some((dll.to_path_buf(), env.clone()));
    Ok(env)
}

/// Where the models run.
#[derive(Debug, Clone, PartialEq)]
#[expect(clippy::large_enum_variant, reason = "there is one for each load of the models")]
pub enum Accel {
    Cpu,
    Gpu(GpuRuntime),
}

/// What SigLIP thinks an image without drawn characters is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Photo,
    Screenshot,
    Meme,
    Drawing,
}

/// In the order of `looks.f32`: for each kind the sum, with the length of 1, of what the text
/// half of SigLIP makes of these words (768 little-endian `f32`). The words do not change, so
/// that half (280 MB at least) is not downloaded.
/// * photo: "a photo", "a photograph of a real scene", "a photo of an object"
/// * screenshot: "a screenshot of a website or app", "a screenshot of text", "a screenshot of
///   a chat"
/// * meme: "a meme with text", "a funny image with a caption"
/// * drawing: "a drawing", "a digital illustration", "an anime drawing", "a cartoon"
const LOOKS: [Look; 4] = [Look::Photo, Look::Screenshot, Look::Meme, Look::Drawing];
static LOOK_NUMBERS: &[u8] = include_bytes!("looks.f32");
const LOOK_MIN: f32 = 0.4;

/// Tags that only appear on drawn characters and scenes.
const DRAWN: &[&str] = &[
    "1girl",
    "2girls",
    "3girls",
    "4girls",
    "5girls",
    "6+girls",
    "multiple_girls",
    "1boy",
    "2boys",
    "3boys",
    "multiple_boys",
    "solo",
    "chibi",
    "animal_ears",
    "horse_girl",
    "anime_coloring",
    "sketch",
    "monochrome",
    "greyscale",
    "lineart",
    "looking_at_viewer",
    "blush",
];
const COMIC: &[&str] = &["comic", "2koma", "3koma", "4koma", "manga"];

/// The folder for an image. `general` gives a content tag's score (0 when absent).
pub fn decide_folder(
    general: impl Fn(&str) -> f32,
    has_character: bool,
    cuts: Cuts,
    look: Option<(Look, f32)>,
) -> FolderKind {
    let any = |list: &[&str], min| list.iter().any(|t| general(t) >= min);
    if any(COMIC, cuts.comic) {
        return FolderKind::Comics;
    }
    if general("meme") >= cuts.meme {
        return FolderKind::Memes;
    }
    if has_character || any(DRAWN, 0.5) {
        return FolderKind::Art;
    }
    match look {
        Some((_, s)) if s < LOOK_MIN => FolderKind::Other,
        Some((Look::Photo, _)) => FolderKind::Photos,
        Some((Look::Screenshot, _)) => FolderKind::Screenshots,
        Some((Look::Meme, _)) => FolderKind::Memes,
        Some((Look::Drawing, _)) => FolderKind::Art,
        None => FolderKind::Other,
    }
}

/// A character the model saw from this score up makes an image "drawn"
/// (the folder rule was calibrated with it).
const DRAWN_CHARACTER: f32 = 0.6;

fn model_score(tags: &[NewTag], kind: TagKind, key: &str) -> f32 {
    tags.iter().find(|t| t.kind == kind && t.key == key).map(|t| t.score).unwrap_or(0.0)
}

fn model_character(tags: &[NewTag]) -> bool {
    tags.iter().any(|t| t.kind == TagKind::Character && t.score >= DRAWN_CHARACTER)
}

/// Folder from the tags of an image.
pub fn image_folder(tags: &[NewTag], cuts: Cuts, look: Option<(Look, f32)>) -> FolderKind {
    decide_folder(|n| model_score(tags, TagKind::General, n), model_character(tags), cuts, look)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Analysis {
    /// Characters, fandoms and content tags with raw scores (filtered on display).
    pub tags: Vec<NewTag>,
    /// "general", "sensitive", "questionable" or "explicit"; None when only the
    /// folder was determined (no tagger).
    pub rating: Option<String>,
    pub folder: FolderKind,
    /// The tags are from PixAI.
    pub pixai: bool,
    /// What the picture looks like to the tagger and then to SigLIP, to find similar ones by.
    /// Empty without the tagger.
    pub features: Vec<f32>,
}

/// Keywords shown to the user and written into files: characters, fandoms,
/// then content tags from `min` up (at most `MAX_KEYWORD_TAGS` of those).
pub fn keywords(tags: &[NewTag], min: f32) -> Vec<String> {
    let char_min = likes_core::db::CHARACTER_MIN_SCORE.max(min);
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: &str| {
        if !out.iter().any(|o| o == s) {
            out.push(s.to_string());
        }
    };
    let mut sorted: Vec<&NewTag> = tags.iter().collect();
    sorted.sort_by(|a, b| b.score.total_cmp(&a.score));
    sorted
        .iter()
        .filter(|t| t.kind == TagKind::Character && t.score >= char_min)
        .for_each(|t| push(&t.name));
    sorted.iter().filter(|t| t.kind == TagKind::Fandom).for_each(|t| push(&t.name));
    sorted
        .iter()
        .filter(|t| t.kind == TagKind::General && t.score >= min)
        .take(MAX_KEYWORD_TAGS)
        .for_each(|t| push(&t.name));
    out
}

const MAX_KEYWORD_TAGS: usize = 40;

impl Analysis {
    /// The tagger considers the image 18+.
    pub fn explicit(&self) -> bool {
        matches!(self.rating.as_deref(), Some("questionable" | "explicit"))
    }

    /// The tags were looked for, not only the folder.
    pub fn tagged(&self) -> bool {
        self.rating.is_some()
    }
}

/// A picture decoded and shrunk to what the models take. Making one is slow and needs no
/// model, so several can be made at once while the models are busy with another.
pub struct Picture {
    /// For the tagger; None when only the folder is wanted.
    tagger: Option<Array4<f32>>,
    pixai: Option<Array4<f32>>,
    siglip: Array4<f32>,
}

impl Picture {
    /// `pixai`: for that model too (see `GpuRuntime::pixai`).
    pub fn new(bytes: &[u8], level: AiLevel, pixai: bool) -> Result<Self> {
        let img = decode(bytes)?;
        let (tagger, pixai) = match level {
            AiLevel::Full => {
                let rgb = tagger::on_white(&img);
                let pixai = pixai.then(|| tagger::preprocess_pixai(&rgb)).transpose()?;
                (Some(tagger::preprocess(&rgb)?), pixai)
            }
            _ => (None, None),
        };
        Ok(Self { tagger, pixai, siglip: siglip::preprocess(img)? })
    }
}

pub struct Analyzer {
    /// Graphics card name when the models run on it.
    pub gpu: Option<String>,
    /// Why the graphics card was asked for but is not used.
    pub gpu_error: Option<String>,
    /// Why PixAI was asked for but is not used. May appear during the work.
    pub pixai_error: Option<String>,
    /// Why TensorRT RTX was asked for but is not used. May appear during the work.
    pub tensorrt_error: Option<String>,
    siglip: Siglip,
    /// PixAI or WD. None with the basic features: SigLIP alone picks the folder.
    tagger: Option<Tagger>,
    /// For loading another tagger if this one stops working.
    env: Environment,
    paths: AssetPaths,
    pixai: Option<(PathBuf, PathBuf)>,
    /// The tagger's content tags, squashed: a word among them does not name a fandom.
    general: HashSet<String>,
}

impl Analyzer {
    /// With `Accel::Gpu` the DirectML runtime is used; if the card can't run the
    /// models they run on the processor and `gpu_error` says why.
    pub fn load(paths: &AssetPaths, accel: &Accel, level: AiLevel) -> Result<Self> {
        let (env, want_gpu) = match accel {
            Accel::Gpu(rt) => (runtime(&rt.onnxruntime, Some(&rt.directml))?, true),
            // the DirectML runtime runs on the processor as well: keep whichever is loaded
            Accel::Cpu => match loaded_runtime() {
                Some(p) => (runtime(&p, None)?, false),
                None => (runtime(&paths.onnxruntime, None)?, false),
            },
        };
        let mut gpu_error = None;
        let (mut pixai_error, mut tensorrt_error) = (None, None);
        let (pixai_files, mut tensorrt) = match accel {
            Accel::Gpu(rt) => (rt.pixai.clone(), rt.tensorrt.as_ref()),
            Accel::Cpu => (None, None),
        };
        // without the tagger nothing speaks against the card until SigLIP is loaded
        let mut on_gpu = want_gpu;
        let mut pixai = None;
        if let Some((model, tags)) = &pixai_files
            && level == AiLevel::Full
        {
            let load = |device| Tagger::load_pixai(&env, model, tags, device);
            if let Some(t) = tensorrt {
                match load(Device::TensorRt(t)) {
                    Ok(t) => pixai = Some(t),
                    Err(e) => {
                        tensorrt_error = Some(format!("{e:#}"));
                        tensorrt = None;
                    }
                }
            }
            if pixai.is_none() {
                match load(Device::DirectMl) {
                    Ok(t) => pixai = Some(t),
                    Err(e) => pixai_error = Some(format!("{e:#}")),
                }
            }
        }
        let tagger = if level != AiLevel::Full {
            None
        } else if pixai.is_some() {
            pixai
        } else if let Some(wd) = tensorrt.and_then(|t| {
            Tagger::load(&env, &paths.tagger, &paths.tagger_tags, Device::TensorRt(t))
                .map_err(|e| tensorrt_error = Some(format!("{e:#}")))
                .ok()
        }) {
            Some(wd)
        } else {
            let (wd, error) = load_wd(&env, paths, want_gpu)?;
            on_gpu &= error.is_none();
            gpu_error = error;
            Some(wd)
        };
        let on_card = match accel {
            Accel::Gpu(rt) if on_gpu && rt.siglip_present() => Some(&rt.siglip),
            _ => None,
        };
        let siglip = match on_card {
            Some(model) => match Siglip::load(&env, model, true) {
                Ok(s) => s,
                Err(e) => {
                    gpu_error = Some(format!("SigLIP: {e:#}"));
                    Siglip::load(&env, &paths.siglip, false)?
                }
            },
            None => Siglip::load(&env, &paths.siglip, false)?,
        };
        if tagger.is_none() {
            on_gpu = on_card.is_some() && gpu_error.is_none();
        }
        let gpu = on_gpu.then(|| gpu::adapter().map_or_else(|| "GPU".into(), |a| a.name));
        let general = general_tags(tagger.as_ref());
        let paths = paths.clone();
        Ok(Self {
            gpu,
            gpu_error,
            pixai_error,
            tensorrt_error,
            siglip,
            tagger,
            env,
            paths,
            pixai: pixai_files,
            general,
        })
    }

    /// Finds tags, not only the folder.
    pub fn finds_tags(&self) -> bool {
        self.tagger.is_some()
    }

    /// TensorRT RTX runs the tagger.
    pub fn uses_tensorrt(&self) -> bool {
        self.tagger.as_ref().is_some_and(|t| t.tensorrt)
    }

    /// PixAI finds the tags.
    pub fn uses_pixai(&self) -> bool {
        self.tagger.as_ref().is_some_and(|t| t.pixai)
    }

    pub fn analyze(&mut self, picture: Picture) -> Result<Analysis> {
        let seen = self.siglip.embed(picture.siglip)?;
        let Some((scores, mut features)) = self.scores(picture.tagger, picture.pixai)? else {
            let look = look(&seen);
            return Ok(Analysis {
                tags: Vec::new(),
                rating: None,
                folder: image_folder(&[], WD_CUTS, Some(look)),
                pixai: false,
                features: Vec::new(),
            });
        };
        features.extend(&seen);
        let pixai = self.uses_pixai();
        let cuts = if pixai { PIXAI_CUTS } else { WD_CUTS };
        let defs = self.tagger.as_ref().map_or(&[][..], |t| &t.tags);
        let (tags, rating) = read_tags(defs, &scores, &self.general);
        let folder = match image_folder(&tags, cuts, None) {
            // nothing drawn was seen: SigLIP decides
            FolderKind::Other => image_folder(&tags, cuts, Some(look(&seen))),
            drawn => drawn,
        };
        Ok(Analysis { tags, rating: Some(rating.into()), folder, pixai, features })
    }

    /// Only what the picture looks like (see `Analysis::features`); empty without the tagger.
    pub fn features(&mut self, picture: Picture) -> Result<Vec<f32>> {
        let Some((_, mut features)) = self.scores(picture.tagger, picture.pixai)? else {
            return Ok(Vec::new());
        };
        features.extend(self.siglip.embed(picture.siglip)?);
        Ok(features)
    }

    /// Only SigLIP's part of the features.
    pub fn siglip_features(&mut self, picture: Picture) -> Result<Vec<f32>> {
        self.siglip.embed(picture.siglip)
    }

    /// What the tagger says; None when only the folder is wanted. DirectML takes over from
    /// TensorRT RTX if that one fails, and WD from PixAI, which needs much more memory of the
    /// card.
    fn scores(
        &mut self,
        input: Option<Array4<f32>>,
        pixai_input: Option<Array4<f32>>,
    ) -> Result<Option<(Vec<f32>, Vec<f32>)>> {
        let Some(input) = input else { return Ok(None) };
        while let Some(tagger) = &mut self.tagger {
            let (pixai, tensorrt) = (tagger.pixai, tagger.tensorrt);
            let input = if pixai {
                pixai_input.as_ref().context("the picture is not for PixAI")?
            } else {
                &input
            };
            let error = match tagger.scores(input) {
                Err(e) if pixai || tensorrt => Some(format!("{e:#}")),
                r => return r.map(Some),
            };
            // frees the memory first
            self.tagger = None;
            if tensorrt {
                self.tensorrt_error = error;
            } else {
                self.pixai_error = error;
            }
            self.replace_tagger(pixai && tensorrt)?;
        }
        Ok(None)
    }

    /// Loads a tagger for DirectML: PixAI, if it is asked for and works, or WD.
    fn replace_tagger(&mut self, pixai: bool) -> Result<()> {
        if let Some((model, tags)) = self.pixai.as_ref().filter(|_| pixai) {
            match Tagger::load_pixai(&self.env, model, tags, Device::DirectMl) {
                Ok(t) => {
                    self.tagger = Some(t);
                    return Ok(());
                }
                Err(e) => self.pixai_error = Some(format!("{e:#}")),
            }
        }
        let (wd, error) = load_wd(&self.env, &self.paths, true)?;
        if let Some(e) = error {
            tracing::warn!("WD runs on the processor: {e}");
        }
        self.general = general_tags(Some(&wd));
        self.tagger = Some(wd);
        Ok(())
    }
}

/// What an image is, by what SigLIP sees in it, and how sure that is.
fn look(seen: &[f32]) -> (Look, f32) {
    let numbers = LOOK_NUMBERS.as_chunks().0;
    let logits: Vec<f32> = numbers
        .chunks_exact(numbers.len() / LOOKS.len())
        .map(|l| 100. * l.iter().zip(seen).map(|(a, b)| f32::from_le_bytes(*a) * b).sum::<f32>())
        .collect();
    let max = logits.iter().copied().fold(f32::MIN, f32::max);
    let sum: f32 = logits.iter().map(|l| (l - max).exp()).sum();
    let best = logits.iter().position(|l| *l == max).unwrap_or(0);
    (LOOKS[best], 1. / sum)
}

/// WD Tagger, on the processor if the card cannot run it: then with the reason.
fn load_wd(env: &Environment, paths: &AssetPaths, gpu: bool) -> Result<(Tagger, Option<String>)> {
    let load = |device| Tagger::load(env, &paths.tagger, &paths.tagger_tags, device);
    if !gpu {
        return Ok((load(Device::Processor)?, None));
    }
    match load(Device::DirectMl) {
        Ok(t) => Ok((t, None)),
        Err(e) => Ok((load(Device::Processor)?, Some(format!("{e:#}")))),
    }
}

fn general_tags(tagger: Option<&Tagger>) -> HashSet<String> {
    let tags = tagger.iter().flat_map(|t| &t.tags);
    tags.filter(|t| t.category == CATEGORY_GENERAL).map(|t| names::squash_key(&t.name)).collect()
}

/// Characters, fandoms and content tags with their scores, and the rating. `general`:
/// squashed names of content tags.
fn read_tags(
    defs: &[TagDef],
    scores: &[f32],
    general: &HashSet<String>,
) -> (Vec<NewTag>, &'static str) {
    let mut tags: Vec<NewTag> = Vec::new();
    let mut rating = ("general", 0f32);
    let (mut sources, mut of_characters) = (HashSet::new(), HashSet::new());
    for (def, &score) in defs.iter().zip(scores) {
        match def.category {
            CATEGORY_RATING if score > rating.1 => rating = (rating_name(&def.name), score),
            CATEGORY_SOURCE if score >= SOURCE_MIN => {
                sources.extend(names::source_fandom(&def.name).map(String::from));
            }
            CATEGORY_CHARACTER if score >= STORE_CHARACTER => {
                let (name, fandom_key) = names::split_character(&def.name);
                let fandom_key = fandom_key.filter(|f| names::is_fandom_key(f, general));
                if score >= FANDOM_FROM_CHARACTER {
                    of_characters.extend(fandom_key.clone());
                }
                tags.push(NewTag {
                    kind: TagKind::Character,
                    key: def.name.clone(),
                    name,
                    fandom: fandom_key.as_deref().map(names::fandom_name),
                    score,
                });
            }
            CATEGORY_GENERAL if score >= STORE_GENERAL => tags.push(NewTag {
                kind: TagKind::General,
                key: def.name.clone(),
                name: names::pretty_tag(&def.name),
                fandom: None,
                score,
            }),
            _ => {}
        }
    }
    // the names of characters often have a short form of the same source
    let fandoms = if sources.is_empty() { of_characters } else { sources };
    for f in fandoms {
        let key = names::squash_key(&f);
        if !tags.iter().any(|t| t.kind == TagKind::Fandom && t.key == key) {
            tags.push(NewTag {
                kind: TagKind::Fandom,
                key,
                name: names::fandom_name(&f),
                fandom: None,
                score: 1.0,
            });
        }
    }
    (tags, rating.0)
}

/// With the filter the model was trained with. `image` has the same ones, many times slower.
pub(crate) fn shrink(
    img: &RgbImage,
    width: u32,
    height: u32,
    filter: fast_image_resize::FilterType,
) -> Result<RgbImage> {
    use fast_image_resize::{PixelType, ResizeAlg, ResizeOptions, Resizer, images::ImageRef};
    let from = ImageRef::new(img.width(), img.height(), img.as_raw(), PixelType::U8x3)?;
    let mut to = fast_image_resize::images::Image::new(width, height, PixelType::U8x3);
    let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(filter));
    Resizer::new().resize(&from, &mut to, &options)?;
    RgbImage::from_raw(width, height, to.into_vec()).context("a shrunk picture of a wrong size")
}

fn decode(bytes: &[u8]) -> Result<DynamicImage> {
    Ok(image::load_from_memory(bytes)?)
}

fn rating_name(s: &str) -> &'static str {
    match s {
        "sensitive" | "rating:s" => "sensitive",
        "questionable" | "rating:q" => "questionable",
        "explicit" | "rating:e" => "explicit",
        _ => "general",
    }
}

pub fn normalize(v: &mut [f32]) {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        v.iter_mut().for_each(|x| *x /= n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(list: &'static [(&'static str, f32)]) -> impl Fn(&str) -> f32 {
        move |n| list.iter().find(|(t, _)| *t == n).map(|(_, s)| *s).unwrap_or(0.0)
    }

    #[test]
    fn folders() {
        let decide_folder = |general: &'static [_], character, look| {
            decide_folder(tags(general), character, WD_CUTS, look)
        };
        // comic beats meme and art
        assert_eq!(
            decide_folder(&[("comic", 0.9), ("meme", 0.6), ("1girl", 0.9)], true, None),
            FolderKind::Comics
        );
        assert_eq!(decide_folder(&[("meme", 0.7), ("1girl", 0.9)], true, None), FolderKind::Memes);
        // a drawn character with a photo inset is still art: SigLIP is not asked
        assert_eq!(
            decide_folder(&[("animal_ears", 0.9)], false, Some((Look::Photo, 0.9))),
            FolderKind::Art
        );
        assert_eq!(decide_folder(&[], true, None), FolderKind::Art);
        // nothing drawn: SigLIP decides
        assert_eq!(
            decide_folder(&[("plant", 0.8)], false, Some((Look::Photo, 0.8))),
            FolderKind::Photos
        );
        assert_eq!(
            decide_folder(&[("text_focus", 0.6)], false, Some((Look::Screenshot, 0.7))),
            FolderKind::Screenshots
        );
        assert_eq!(decide_folder(&[], false, Some((Look::Meme, 0.6))), FolderKind::Memes);
        assert_eq!(decide_folder(&[], false, Some((Look::Photo, 0.3))), FolderKind::Other);
    }

    #[test]
    fn each_kind_is_the_closest_to_its_own_words() {
        assert_eq!(LOOK_NUMBERS.len(), LOOKS.len() * 768 * 4);
        for (own, numbers) in LOOKS.into_iter().zip(LOOK_NUMBERS.as_chunks().0.chunks(768)) {
            let words: Vec<f32> = numbers.iter().map(|b| f32::from_le_bytes(*b)).collect();
            let (seen, sure) = look(&words);
            assert!(seen == own && sure > 0.9, "{own:?}: {seen:?} {sure}");
        }
    }

    #[test]
    fn a_character_makes_a_picture_art() {
        let seen = [NewTag {
            kind: TagKind::Character,
            key: "white_rabbit_(looking_glass)".into(),
            name: "White Rabbit".into(),
            fandom: None,
            score: 0.65,
        }];
        assert_eq!(image_folder(&seen, WD_CUTS, None), FolderKind::Art);
    }

    #[test]
    fn a_comic_needs_less_from_pixai_and_a_meme_more() {
        let folder = |general, cuts| decide_folder(tags(general), false, cuts, None);
        assert_eq!(folder(&[("comic", 0.4), ("solo", 0.9)], WD_CUTS), FolderKind::Art);
        assert_eq!(folder(&[("comic", 0.4), ("solo", 0.9)], PIXAI_CUTS), FolderKind::Comics);
        assert_eq!(folder(&[("meme", 0.6), ("solo", 0.9)], WD_CUTS), FolderKind::Memes);
        assert_eq!(folder(&[("meme", 0.6), ("solo", 0.9)], PIXAI_CUTS), FolderKind::Art);
    }

    #[test]
    fn a_named_source_is_the_fandom() {
        let def = |name: &str, category| TagDef { name: name.into(), category };
        let defs = [
            def("umbrella", CATEGORY_GENERAL),
            def("white_rabbit_(glass)", CATEGORY_CHARACTER),
            def("original", CATEGORY_SOURCE),
            def("looking_glass_(series)", CATEGORY_SOURCE),
            def("rating:g", CATEGORY_RATING),
            def("rating:s", CATEGORY_RATING),
        ];
        let fandoms = |scores| {
            let (tags, rating) = read_tags(&defs, scores, &HashSet::new());
            assert_eq!(rating, "sensitive");
            let fandoms = tags.into_iter().filter(|t| t.kind == TagKind::Fandom);
            fandoms.map(|t| t.name).collect::<Vec<_>>()
        };
        assert_eq!(fandoms(&[0.9, 0.9, 0.7, 0.8, 0.1, 0.6]), ["Looking Glass"]);
        // not sure of the source: it is taken from the character
        assert_eq!(fandoms(&[0.9, 0.9, 0.7, 0.5, 0.1, 0.6]), ["Glass"]);
        assert!(fandoms(&[0.9, 0.6, 0.7, 0.5, 0.1, 0.6]).is_empty());
    }
}

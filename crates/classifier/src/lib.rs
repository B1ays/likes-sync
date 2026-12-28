//! Image analysis: content tags, characters and rating (WD tagger), photo /
//! screenshot / drawing detection (CLIP zero-shot), and the folder a file goes to.

pub mod assets;
mod clip;
pub mod gpu;
pub mod names;
mod ocr;
pub mod tagger;

use std::collections::HashSet;
use std::path::Path;

pub use assets::OcrPaths;
pub use assets::{AssetPaths, GpuRuntime, ensure_assets, ensure_gpu_runtime};
pub use clip::Clip;
pub use ocr::TextReader;

use anyhow::{Context, Result, anyhow};
use image::{DynamicImage, RgbImage};
use likes_core::config::CustomCharacter;
use likes_core::model::{AiLevel, FolderKind, NewTag, TagKind, TagSource};
use ndarray::Array4;
use ort::environment::Environment;
use ort::session::Session;
use ort::session::builder::SessionBuilder;

use names::NameIndex;
use tagger::{CATEGORY_CHARACTER, CATEGORY_GENERAL, CATEGORY_RATING, Tagger};

/// Scores below these are not stored at all.
const STORE_GENERAL: f32 = 0.25;
const STORE_CHARACTER: f32 = 0.5;
/// A character must be at least this sure to name its fandom.
const FANDOM_FROM_CHARACTER: f32 = likes_core::db::CHARACTER_MIN_SCORE;
/// Score given to names found in the post text.
const TEXT_SCORE: f32 = 0.9;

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
pub enum Accel {
    Cpu,
    Gpu(GpuRuntime),
}

/// What CLIP thinks an image without drawn characters is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Photo,
    Screenshot,
    Meme,
    Drawing,
}

const LOOKS: &[(Look, &[&str])] = &[
    (Look::Photo, &["a photo", "a photograph of a real scene", "a photo of an object"]),
    (
        Look::Screenshot,
        &["a screenshot of a website or app", "a screenshot of text", "a screenshot of a chat"],
    ),
    (Look::Meme, &["a meme with text", "a funny image with a caption"]),
    (Look::Drawing, &["a drawing", "a digital illustration", "an anime drawing", "a cartoon"]),
];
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
    look: Option<(Look, f32)>,
) -> FolderKind {
    let any = |list: &[&str]| list.iter().any(|t| general(t) >= 0.5);
    if any(COMIC) {
        return FolderKind::Comics;
    }
    if general("meme") >= 0.5 {
        return FolderKind::Memes;
    }
    if has_character || any(DRAWN) {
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
    tags.iter()
        .find(|t| t.source == TagSource::Model && t.kind == kind && t.key == key)
        .map(|t| t.score)
        .unwrap_or(0.0)
}

fn model_character(tags: &[NewTag]) -> bool {
    tags.iter().any(|t| {
        t.source == TagSource::Model && t.kind == TagKind::Character && t.score >= DRAWN_CHARACTER
    })
}

/// The tagger saw drawn characters or a drawn scene: what CLIP thinks does not matter.
fn image_is_drawn(tags: &[NewTag]) -> bool {
    model_character(tags)
        || DRAWN
            .iter()
            .chain(COMIC)
            .chain(&["meme"])
            .any(|t| model_score(tags, TagKind::General, t) >= 0.5)
}

/// Folder from the model's own tags; names found in the post text don't count.
pub fn image_folder(tags: &[NewTag], look: Option<(Look, f32)>) -> FolderKind {
    decide_folder(|n| model_score(tags, TagKind::General, n), model_character(tags), look)
}

/// Post text used to find characters.
pub struct PostText<'a> {
    pub title: &'a str,
    pub community: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Analysis {
    /// Characters, fandoms and content tags with raw scores (filtered on display).
    pub tags: Vec<NewTag>,
    /// "general", "sensitive", "questionable" or "explicit"; None when only the
    /// folder was determined (no tagger).
    pub rating: Option<String>,
    pub folder: FolderKind,
    /// What the picture looks like to the tagger and then to CLIP, to find similar ones by.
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
    clip: Array4<f32>,
}

impl Picture {
    pub fn new(bytes: &[u8], level: AiLevel) -> Result<Self> {
        let img = decode(bytes)?;
        let tagger = match level {
            AiLevel::Full => Some(tagger::preprocess(&img)?),
            _ => None,
        };
        Ok(Self { tagger, clip: clip::preprocess(img)? })
    }
}

pub struct Analyzer {
    /// Graphics card name when the models run on it.
    pub gpu: Option<String>,
    /// Why the graphics card was asked for but is not used.
    pub gpu_error: Option<String>,
    clip: Clip,
    looks: Vec<(Look, Vec<f32>)>,
    /// None with the basic features: CLIP alone picks the folder.
    tagger: Option<Tagger>,
    names: NameIndex,
    custom: Vec<CustomCharacter>,
}

impl Analyzer {
    /// With `Accel::Gpu` the DirectML runtime is used; if the card can't run the
    /// models they run on the processor and `gpu_error` says why.
    pub fn load(
        paths: &AssetPaths,
        custom: &[CustomCharacter],
        accel: &Accel,
        level: AiLevel,
    ) -> Result<Self> {
        let (env, want_gpu) = match accel {
            Accel::Gpu(rt) => (runtime(&rt.onnxruntime, Some(&rt.directml))?, true),
            // the DirectML runtime runs on the processor as well: keep whichever is loaded
            Accel::Cpu => match loaded_runtime() {
                Some(p) => (runtime(&p, None)?, false),
                None => (runtime(&paths.onnxruntime, None)?, false),
            },
        };
        let mut gpu_error = None;
        // without the tagger nothing speaks against the card until CLIP is loaded
        let mut on_gpu = want_gpu;
        // The quantized CLIP crashes DirectML 1.24 while the session is created (a
        // crash in the extended graph fusions, not an error), so the card gets the
        // fp16 CLIP; without those files CLIP stays on the processor.
        let tagger = if level != AiLevel::Full {
            None
        } else if want_gpu {
            Some(match Tagger::load(&env, &paths.tagger, &paths.tagger_tags, true) {
                Ok(t) => t,
                Err(e) => {
                    on_gpu = false;
                    gpu_error = Some(format!("{e:#}"));
                    Tagger::load(&env, &paths.tagger, &paths.tagger_tags, false)?
                }
            })
        } else {
            Some(Tagger::load(&env, &paths.tagger, &paths.tagger_tags, false)?)
        };
        let gpu_clip = match accel {
            Accel::Gpu(rt) if on_gpu && rt.clip_present() => Some(rt),
            _ => None,
        };
        let mut clip = match gpu_clip {
            Some(rt) => match Clip::load(&env, paths, Some((&rt.clip_vision, &rt.clip_text)), true)
            {
                Ok(c) => c,
                Err(e) => {
                    gpu_error = Some(format!("CLIP: {e:#}"));
                    Clip::load(&env, paths, None, false)?
                }
            },
            None => Clip::load(&env, paths, None, false)?,
        };
        if tagger.is_none() {
            on_gpu = gpu_clip.is_some() && gpu_error.is_none();
        }
        let gpu = on_gpu.then(|| gpu::adapter_name().unwrap_or_else(|| "GPU".into()));
        let mut looks = Vec::new();
        for (look, prompts) in LOOKS {
            let embs =
                clip.embed_texts(&prompts.iter().map(|s| s.to_string()).collect::<Vec<_>>())?;
            let mut mean = vec![0f32; embs[0].len()];
            for e in &embs {
                mean.iter_mut().zip(e).for_each(|(m, v)| *m += v);
            }
            normalize(&mut mean);
            looks.push((*look, mean));
        }
        let names = Self::index(tagger.as_ref(), custom);
        Ok(Self { gpu, gpu_error, clip, looks, tagger, names, custom: custom.to_vec() })
    }

    fn index(tagger: Option<&Tagger>, custom: &[CustomCharacter]) -> NameIndex {
        let tags = || tagger.iter().flat_map(|t| &t.tags);
        let keys: Vec<String> =
            tags().filter(|t| t.category == CATEGORY_CHARACTER).map(|t| t.name.clone()).collect();
        let general: HashSet<String> = tags()
            .filter(|t| t.category == CATEGORY_GENERAL)
            .map(|t| names::squash_key(&t.name))
            .collect();
        NameIndex::new(&keys, &general, custom)
    }

    fn is_fandom(&self, key: &str) -> bool {
        self.names.knows_fandom(key)
    }

    pub fn set_custom_characters(&mut self, custom: &[CustomCharacter]) {
        if custom != self.custom.as_slice() {
            self.names = Self::index(self.tagger.as_ref(), custom);
            self.custom = custom.to_vec();
        }
    }

    /// Finds tags, not only the folder.
    pub fn finds_tags(&self) -> bool {
        self.tagger.is_some()
    }

    pub fn analyze(&mut self, picture: Picture, post: &PostText) -> Result<Analysis> {
        let (Some(tagger), Some(input)) = (&mut self.tagger, picture.tagger) else {
            let clip = self.clip.embed_image(picture.clip)?;
            let look = self.look(&clip);
            return Ok(Analysis {
                tags: Vec::new(),
                rating: None,
                folder: image_folder(&[], Some(look)),
                features: Vec::new(),
            });
        };
        let (scores, mut features) = tagger.scores(input)?;
        let clip = self.clip.embed_image(picture.clip)?;
        features.extend(&clip);
        let mut tags: Vec<NewTag> = Vec::new();
        let mut rating = ("general", 0f32);
        let mut fandoms: HashSet<String> = HashSet::new();
        for (def, &score) in self.tagger.iter().flat_map(|t| &t.tags).zip(&scores) {
            match def.category {
                CATEGORY_RATING if score > rating.1 => rating = (rating_name(&def.name), score),
                CATEGORY_CHARACTER if score >= STORE_CHARACTER => {
                    let (name, fandom_key) = names::split_character(&def.name);
                    let fandom_key = fandom_key.filter(|f| self.is_fandom(f));
                    if score >= FANDOM_FROM_CHARACTER
                        && let Some(f) = &fandom_key
                    {
                        fandoms.insert(f.clone());
                    }
                    tags.push(NewTag {
                        kind: TagKind::Character,
                        key: def.name.clone(),
                        name,
                        fandom: fandom_key.as_deref().map(names::fandom_name),
                        score,
                        source: TagSource::Model,
                    });
                }
                CATEGORY_GENERAL if score >= STORE_GENERAL => tags.push(NewTag {
                    kind: TagKind::General,
                    key: def.name.clone(),
                    name: names::pretty_tag(&def.name),
                    fandom: None,
                    score,
                    source: TagSource::Model,
                }),
                _ => {}
            }
        }

        // the folder depends only on what the model saw in the image, not on names in the post
        let look = if image_is_drawn(&tags) { None } else { Some(self.look(&clip)) };
        let folder = image_folder(&tags, look);

        let model_fandoms = fandoms.clone();
        for t in self.text_tags(post, &model_fandoms) {
            match tags.iter_mut().find(|m| m.kind == t.kind && m.key == t.key) {
                Some(m) => m.score = m.score.max(t.score),
                None => tags.push(t),
            }
        }
        for f in model_fandoms {
            if !tags.iter().any(|t| t.kind == TagKind::Fandom && t.key == names::squash_key(&f)) {
                tags.push(self.fandom_tag(&f, TagSource::Model));
            }
        }

        Ok(Analysis { tags, rating: Some(rating.0.to_string()), folder, features })
    }

    /// Only what the picture looks like (see `Analysis::features`); empty without the tagger.
    pub fn features(&mut self, picture: Picture) -> Result<Vec<f32>> {
        let (Some(tagger), Some(input)) = (&mut self.tagger, picture.tagger) else {
            return Ok(Vec::new());
        };
        let mut features = tagger.scores(input)?.1;
        features.extend(self.clip.embed_image(picture.clip)?);
        Ok(features)
    }

    fn fandom_tag(&self, key: &str, source: TagSource) -> NewTag {
        let name = self
            .custom
            .iter()
            .find(|c| names::squash_key(&c.fandom) == names::squash_key(key))
            .map(|c| c.fandom.clone())
            .unwrap_or_else(|| names::fandom_name(key));
        NewTag {
            kind: TagKind::Fandom,
            key: names::squash_key(key),
            name,
            fandom: None,
            score: 1.0,
            source,
        }
    }

    /// Characters and fandoms named in the post text. `model_fandoms` are fandom
    /// keys of characters recognized in the image; they confirm built-in names.
    pub fn text_tags(&self, post: &PostText, model_fandoms: &HashSet<String>) -> Vec<NewTag> {
        let mut out: Vec<NewTag> = Vec::new();
        let mut fandoms: HashSet<String> = self.names.fandoms_in(post.title, post.community);
        for c in self.names.find(post.title, post.community, model_fandoms) {
            if let Some(f) = &c.fandom_key {
                fandoms.insert(f.clone());
            }
            out.push(NewTag {
                kind: TagKind::Character,
                key: c.key.clone(),
                name: c.name.clone(),
                fandom: self.names.character_fandom(c, &self.custom),
                score: TEXT_SCORE,
                source: TagSource::Text,
            });
        }
        let known: HashSet<String> = model_fandoms.iter().map(|f| names::squash_key(f)).collect();
        for f in fandoms {
            if !known.contains(&names::squash_key(&f)) {
                out.push(self.fandom_tag(&f, TagSource::Text));
            }
        }
        out
    }

    /// What an image is, by its CLIP numbers.
    fn look(&self, emb: &[f32]) -> (Look, f32) {
        let logits: Vec<f32> = self
            .looks
            .iter()
            .map(|(_, l)| 100.0 * l.iter().zip(emb).map(|(a, b)| a * b).sum::<f32>())
            .collect();
        let max = logits.iter().cloned().fold(f32::MIN, f32::max);
        let exp: Vec<f32> = logits.iter().map(|l| (l - max).exp()).collect();
        let sum: f32 = exp.iter().sum();
        let (i, p) = exp
            .iter()
            .enumerate()
            .map(|(i, e)| (i, e / sum))
            .fold((0, 0.0), |a, b| if b.1 > a.1 { b } else { a });
        (self.looks[i].0, p)
    }
}

/// Bicubic, as the models were trained with. `image` has the same one, many times slower.
pub(crate) fn shrink(img: &RgbImage, width: u32, height: u32) -> Result<RgbImage> {
    use fast_image_resize::{
        FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer, images::ImageRef,
    };
    let from = ImageRef::new(img.width(), img.height(), img.as_raw(), PixelType::U8x3)?;
    let mut to = fast_image_resize::images::Image::new(width, height, PixelType::U8x3);
    let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::CatmullRom));
    Resizer::new().resize(&from, &mut to, &options)?;
    RgbImage::from_raw(width, height, to.into_vec()).context("a shrunk picture of a wrong size")
}

fn decode(bytes: &[u8]) -> Result<DynamicImage> {
    Ok(image::load_from_memory(bytes)?)
}

fn rating_name(s: &str) -> &'static str {
    match s {
        "sensitive" => "sensitive",
        "questionable" => "questionable",
        "explicit" => "explicit",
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
        // comic beats meme and art
        assert_eq!(
            decide_folder(tags(&[("comic", 0.9), ("meme", 0.6), ("1girl", 0.9)]), true, None),
            FolderKind::Comics
        );
        assert_eq!(
            decide_folder(tags(&[("meme", 0.7), ("1girl", 0.9)]), true, None),
            FolderKind::Memes
        );
        // a drawn character with a photo inset is still art: CLIP is not asked
        assert_eq!(
            decide_folder(tags(&[("animal_ears", 0.9)]), false, Some((Look::Photo, 0.9))),
            FolderKind::Art
        );
        assert_eq!(decide_folder(tags(&[]), true, None), FolderKind::Art);
        // nothing drawn: CLIP decides
        assert_eq!(
            decide_folder(tags(&[("plant", 0.8)]), false, Some((Look::Photo, 0.8))),
            FolderKind::Photos
        );
        assert_eq!(
            decide_folder(tags(&[("text_focus", 0.6)]), false, Some((Look::Screenshot, 0.7))),
            FolderKind::Screenshots
        );
        assert_eq!(decide_folder(tags(&[]), false, Some((Look::Meme, 0.6))), FolderKind::Memes);
        assert_eq!(decide_folder(tags(&[]), false, Some((Look::Photo, 0.3))), FolderKind::Other);
    }

    #[test]
    fn names_in_the_post_do_not_make_a_photo_art() {
        let t = |kind, key: &str, score, source| NewTag {
            kind,
            key: key.into(),
            name: key.into(),
            fandom: None,
            score,
            source,
        };
        // a figure photo in r/LookingGlass titled with the character's name
        let tags = vec![
            t(TagKind::Character, "white_rabbit_(looking_glass)", 0.9, TagSource::Text),
            t(TagKind::Fandom, "lookingglass", 1.0, TagSource::Text),
            t(TagKind::General, "figure", 0.8, TagSource::Model),
        ];
        assert!(!image_is_drawn(&tags));
        assert_eq!(image_folder(&tags, Some((Look::Photo, 0.8))), FolderKind::Photos);
        // the model itself saw the character
        let seen =
            vec![t(TagKind::Character, "white_rabbit_(looking_glass)", 0.65, TagSource::Model)];
        assert!(image_is_drawn(&seen));
        assert_eq!(image_folder(&seen, None), FolderKind::Art);
    }
}

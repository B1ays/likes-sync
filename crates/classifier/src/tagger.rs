//! Danbooru tags, characters and a content rating: WD ViT Tagger v3 and, on graphics cards
//! with enough memory, PixAI Tagger v1.0.

use std::path::Path;

use anyhow::{Context, Result, anyhow};
use fast_image_resize::FilterType;
use image::{DynamicImage, Rgb, RgbImage};
use ndarray::Array4;
use ort::environment::Environment;
use ort::session::Session;
use ort::value::TensorRef;

use crate::tensorrt::TensorRt;

pub const CATEGORY_GENERAL: u8 = 0;
pub const CATEGORY_SOURCE: u8 = 3;
pub const CATEGORY_CHARACTER: u8 = 4;
pub const CATEGORY_RATING: u8 = 9;
/// Artists and notes about the file: known to PixAI, not used.
const CATEGORY_UNUSED: u8 = u8::MAX;
const SIZE: u32 = 448;
const PIXAI_SIZE: u32 = 1008;
/// The tensors the tags are decided from. Pictures alike in content have close ones.
const FEATURES: &str = "/core_model/ReduceMean_output_0";
pub(crate) const PIXAI_FEATURES: &str = "squeeze";

/// What the models make of `sample`, counted on the processor: `features` as little-endian
/// `f32`.
static WD_SAMPLE: &[u8] = include_bytes!("sample_wd.f32");
static PIXAI_SAMPLE: &[u8] = include_bytes!("sample_pixai.f32");

/// What a tagger runs on.
#[derive(Clone, Copy)]
pub(crate) enum Device<'a> {
    Processor,
    DirectMl,
    TensorRt(&'a TensorRt),
}

/// A card that answers, but not what it should.
#[derive(Debug)]
struct WrongNumbers(f32);

impl std::fmt::Display for WrongNumbers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "wrong numbers for the test picture ({:.3})", self.0)
    }
}

impl std::error::Error for WrongNumbers {}

#[derive(Debug, Clone, PartialEq)]
pub struct TagDef {
    pub name: String,
    pub category: u8,
}

pub struct Tagger {
    _env: Environment,
    session: Session,
    input: String,
    output: String,
    features: &'static str,
    pub pixai: bool,
    /// Runs with TensorRT RTX.
    pub tensorrt: bool,
    /// Runs on the graphics card, with TensorRT RTX or DirectML.
    pub(crate) gpu: bool,
    pub tags: Vec<TagDef>,
}

impl Tagger {
    pub(crate) fn load(
        env: &Environment,
        model: &Path,
        tags_csv: &Path,
        device: Device,
    ) -> Result<Self> {
        let mut bytes =
            std::fs::read(model).with_context(|| format!("read {}", model.display()))?;
        bytes.extend(extra_output(FEATURES));
        let session = match device {
            Device::TensorRt(t) => t.session(env, &bytes)?,
            _ => crate::session_builder(env, matches!(device, Device::DirectMl))?
                .commit_from_memory(&bytes)
                .map_err(|e| anyhow!("load {}: {e}", model.display()))?,
        };
        drop(bytes);
        let tags = parse_tags(
            &std::fs::read_to_string(tags_csv)
                .with_context(|| format!("read {}", tags_csv.display()))?,
        )?;
        Self::new(env, session, tags, false, device)
    }

    /// PixAI Tagger, not for the processor: there it takes ten seconds. The file has the
    /// output for the features already.
    pub(crate) fn load_pixai(
        env: &Environment,
        model: &Path,
        config: &Path,
        device: Device,
    ) -> Result<Self> {
        let tags = parse_pixai_tags(
            &std::fs::read(config).with_context(|| format!("read {}", config.display()))?,
        )?;
        let (session, new) = match device {
            Device::TensorRt(t) => t.prepared_session(env, model)?,
            _ => (crate::session(env, model, matches!(device, Device::DirectMl))?, true),
        };
        let tagger = Self::new(env, session, tags, true, device);
        if let (Err(e), Device::TensorRt(t)) = (&tagger, device) {
            let wrong = e.is::<WrongNumbers>();
            // the card may only have been busy: a model made just now is kept for another try
            if wrong || !new {
                t.wrong(wrong && new);
            }
        }
        tagger
    }

    fn new(
        env: &Environment,
        session: Session,
        tags: Vec<TagDef>,
        pixai: bool,
        device: Device,
    ) -> Result<Self> {
        let input = session.inputs().first().context("tagger has no input")?.name().to_string();
        let output = session.outputs().first().context("tagger has no output")?.name().to_string();
        let features = if pixai { PIXAI_FEATURES } else { FEATURES };
        let tensorrt = matches!(device, Device::TensorRt(_));
        let gpu = !matches!(device, Device::Processor);
        let _env = env.clone();
        let mut tagger =
            Self { _env, session, input, output, features, pixai, tensorrt, gpu, tags };
        if tensorrt {
            tagger.check()?;
        }
        Ok(tagger)
    }

    /// TensorRT RTX gave wrong numbers for other models without an error, so on every card it
    /// has to see the same in a picture as the processor.
    fn check(&mut self) -> Result<()> {
        let sample = sample();
        let (input, known) = if self.pixai {
            (preprocess_pixai(&sample)?, PIXAI_SAMPLE)
        } else {
            (preprocess(&sample)?, WD_SAMPLE)
        };
        let (_, mut seen) = self.scores(&input)?;
        let mut known: Vec<f32> =
            known.as_chunks().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        crate::normalize(&mut seen);
        crate::normalize(&mut known);
        let alike: f32 = seen.iter().zip(&known).map(|(a, b)| a * b).sum();
        if seen.len() != known.len() || alike <= 0.99 || alike.is_nan() {
            return Err(WrongNumbers(alike).into());
        }
        Ok(())
    }

    /// One probability per entry of `tags`, and what the picture looks like to the model
    /// (the models see it differently: their numbers cannot be compared).
    pub fn scores(&mut self, input: &Array4<f32>) -> Result<(Vec<f32>, Vec<f32>)> {
        let input = TensorRef::from_array_view(input.view())?;
        let outputs = self.session.run(ort::inputs![self.input.as_str() => input])?;
        let probs: Vec<f32> =
            outputs[self.output.as_str()].try_extract_array::<f32>()?.iter().cloned().collect();
        if probs.len() != self.tags.len() {
            return Err(anyhow!(
                "tagger returned {} scores for {} tags",
                probs.len(),
                self.tags.len()
            ));
        }
        anyhow::ensure!(probs.iter().all(|p| p.is_finite()), "the scores are not numbers");
        let features = &outputs[self.features];
        let features = if self.pixai {
            // the weights are fp16, and only the tags are turned into f32
            features.try_extract_array::<half::f16>()?.iter().map(|v| v.to_f32()).collect()
        } else {
            features.try_extract_array::<f32>()?.iter().copied().collect()
        };
        Ok((probs, features))
    }
}

/// A picture for `Tagger::check`: slopes of color under a chessboard.
fn sample() -> RgbImage {
    RgbImage::from_fn(256, 256, |x, y| {
        let light = (x / 32 + y / 32) % 2 == 0;
        Rgb([x as u8, y as u8, if light { 255 } else { 0 }])
    })
}

/// Makes an inner tensor of an ONNX model one of its outputs, when added to the end of the
/// file: protobuf joins the parts of a message that come separately.
pub(crate) fn extra_output(tensor: &str) -> Vec<u8> {
    // ModelProto.graph (7) > GraphProto.output (12) > ValueInfoProto.name (1)
    [1u8, 12, 7].into_iter().fold(tensor.as_bytes().to_vec(), |inner, field| {
        let len = u8::try_from(inner.len()).ok().filter(|n| *n < 128).expect("a short name");
        [&[field << 3 | 2, len], inner.as_slice()].concat()
    })
}

/// `tag_id,name,category,count`; a name may be quoted and contain commas.
pub fn parse_tags(csv: &str) -> Result<Vec<TagDef>> {
    let mut tags = Vec::new();
    for line in csv.lines().skip(1).filter(|l| !l.trim().is_empty()) {
        let (_, rest) = line.split_once(',').context("bad tag line")?;
        let (name, rest) = if let Some(q) = rest.strip_prefix('"') {
            let end = q.find("\",").context("bad quoted tag")?;
            (q[..end].replace("\"\"", "\""), &q[end + 2..])
        } else {
            let (n, r) = rest.split_once(',').context("bad tag line")?;
            (n.to_string(), r)
        };
        let category = rest.split(',').next().unwrap_or("0").trim().parse().unwrap_or(0);
        tags.push(TagDef { name, category });
    }
    Ok(tags)
}

/// The `config.json` of PixAI: all the names, and how many of each category follow.
fn parse_pixai_tags(json: &[u8]) -> Result<Vec<TagDef>> {
    #[derive(serde::Deserialize)]
    struct Config {
        tags: Vec<String>,
        tags_split: Vec<(String, usize)>,
    }
    let config: Config = serde_json::from_slice(json).context("tag list")?;
    let categories = config.tags_split.iter().flat_map(|(name, count)| {
        let category = match name.as_str() {
            "general" => CATEGORY_GENERAL,
            "character" => CATEGORY_CHARACTER,
            "copyright" => CATEGORY_SOURCE,
            "rating" => CATEGORY_RATING,
            _ => CATEGORY_UNUSED,
        };
        std::iter::repeat_n(category, *count)
    });
    let count = config.tags_split.iter().map(|s| s.1).sum::<usize>();
    anyhow::ensure!(
        count == config.tags.len(),
        "{count} categories for {} tags",
        config.tags.len()
    );
    Ok(config
        .tags
        .into_iter()
        .zip(categories)
        .map(|(name, category)| TagDef { name, category })
        .collect())
}

/// Shrunk to a square with the empty part filled.
fn padded(img: &RgbImage, size: u32, fill: u8, filter: FilterType) -> Result<RgbImage> {
    let scale = size as f32 / img.width().max(img.height()).max(1) as f32;
    let [w, h] = [img.width(), img.height()]
        .map(|side| ((side as f32 * scale).round() as u32).clamp(1, size));
    // the padding comes last: around a long comic strip it would take a gigabyte
    let small = crate::shrink(img, w, h, filter)?;
    let mut out = RgbImage::from_pixel(size, size, Rgb([fill; 3]));
    let (x, y) = (((size - w) / 2) as i64, ((size - h) / 2) as i64);
    image::imageops::replace(&mut out, &small, x, y);
    Ok(out)
}

/// For PixAI: padded on black, 1008x1008, RGB, -1..1, NCHW.
pub(crate) fn preprocess_pixai(img: &RgbImage) -> Result<Array4<f32>> {
    let square = padded(img, PIXAI_SIZE, 0, FilterType::Bilinear)?;
    let side = PIXAI_SIZE as usize;
    let data = (0..3)
        .flat_map(|c| square.as_raw().iter().skip(c).step_by(3))
        .map(|v| *v as f32 / 127.5 - 1.)
        .collect();
    Ok(Array4::from_shape_vec((1, 3, side, side), data)?)
}

/// For WD: padded on white, 448x448, BGR, 0..255, NHWC.
pub(crate) fn preprocess(img: &RgbImage) -> Result<Array4<f32>> {
    let resized = padded(img, SIZE, 255, FilterType::CatmullRom)?;
    let mut arr = Array4::<f32>::zeros((1, SIZE as usize, SIZE as usize, 3));
    for (x, y, p) in resized.enumerate_pixels() {
        for c in 0..3 {
            arr[[0, y as usize, x as usize, 2 - c]] = p[c] as f32;
        }
    }
    Ok(arr)
}

pub(crate) fn on_white(img: &DynamicImage) -> RgbImage {
    if !img.color().has_alpha() {
        return img.to_rgb8();
    }
    let rgba = img.to_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let a = a as u32;
        Rgb([r, g, b].map(|v| ((v as u32 * a + 255 * (255 - a) + 127) / 255) as u8))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_an_output() {
        assert_eq!(extra_output("ab"), [0x3a, 6, 0x62, 4, 0x0a, 2, b'a', b'b']);
    }

    #[test]
    fn pads_and_joins_with_white() {
        // black on the left, see-through on the right; twice as wide as high
        let img = image::RgbaImage::from_fn(1000, 500, |x, _| {
            image::Rgba(if x < 500 { [0, 0, 0, 255] } else { [0; 4] })
        });
        let img = on_white(&img.into());
        let arr = preprocess(&img).unwrap();
        assert_eq!(arr.dim(), (1, 448, 448, 3));
        assert_eq!(arr[[0, 224, 50, 0]], 0.0);
        assert_eq!(arr[[0, 224, 400, 0]], 255.0);
        assert_eq!(arr[[0, 50, 50, 0]], 255.0);
        // PixAI gets the same on black, the colors apart
        let arr = preprocess_pixai(&img).unwrap();
        assert_eq!(arr.dim(), (1, 3, 1008, 1008));
        assert_eq!([100, 900].map(|x| arr[[0, 2, 504, x]]), [-1.0, 1.0]);
        assert_eq!(arr[[0, 0, 100, 900]], -1.0);
        // very long
        let strip = RgbImage::from_pixel(2, 4000, Rgb([0; 3]));
        let arr = preprocess(&strip).unwrap();
        assert_eq!([223, 224].map(|x| arr[[0, 9, x, 0]]).iter().sum::<f32>(), 255.0);
        // blue comes first
        let red = RgbImage::from_pixel(10, 10, Rgb([255, 0, 0]));
        let arr = preprocess(&red).unwrap();
        assert_eq!([0, 1, 2].map(|c| arr[[0, 9, 9, c]]), [0.0, 0.0, 255.0]);
        let arr = preprocess_pixai(&red).unwrap();
        assert_eq!([0, 1, 2].map(|c| arr[[0, c, 9, 9]]), [1.0, -1.0, -1.0]);
    }

    #[test]
    fn parses_csv() {
        let t = parse_tags("tag_id,name,category,count\n1,general,9,10\n2,\"a,b\",0,5\n3,white_rabbit_(looking_glass),4,7\n").unwrap();
        assert_eq!(t.len(), 3);
        assert_eq!(t[1], TagDef { name: "a,b".into(), category: 0 });
        assert_eq!(t[2].category, CATEGORY_CHARACTER);
    }

    #[test]
    fn parses_the_tags_of_pixai() {
        let json = |n| {
            format!(
                r#"{{"tags":["umbrella","white_rabbit_(looking_glass)","someone","looking_glass"],
                "tags_split":[["general",1],["character",1],["style",1],["copyright",{n}]]}}"#
            )
        };
        let categories: Vec<u8> =
            parse_pixai_tags(json(1).as_bytes()).unwrap().iter().map(|t| t.category).collect();
        assert_eq!(
            categories,
            [CATEGORY_GENERAL, CATEGORY_CHARACTER, CATEGORY_UNUSED, CATEGORY_SOURCE]
        );
        assert!(parse_pixai_tags(json(2).as_bytes()).is_err());
    }
}

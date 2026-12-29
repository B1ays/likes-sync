//! WD ViT Tagger v3: multi-label Danbooru tags, characters and a content rating.

use std::path::Path;

use anyhow::{Context, Result, anyhow};
use image::{DynamicImage, Rgb, RgbImage};
use ndarray::Array4;
use ort::environment::Environment;
use ort::session::Session;
use ort::value::Tensor;

pub const CATEGORY_GENERAL: u8 = 0;
pub const CATEGORY_CHARACTER: u8 = 4;
pub const CATEGORY_RATING: u8 = 9;
const SIZE: u32 = 448;
/// The tensor the tags are decided from. Pictures alike in content have close ones.
const FEATURES: &str = "/core_model/ReduceMean_output_0";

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
    pub tags: Vec<TagDef>,
}

impl Tagger {
    pub fn load(env: &Environment, model: &Path, tags_csv: &Path, gpu: bool) -> Result<Self> {
        let mut bytes =
            std::fs::read(model).with_context(|| format!("read {}", model.display()))?;
        bytes.extend(extra_output(FEATURES));
        let session = crate::session_builder(env, gpu)?
            .commit_from_memory(&bytes)
            .map_err(|e| anyhow!("load {}: {e}", model.display()))?;
        drop(bytes);
        let input = session.inputs().first().context("tagger has no input")?.name().to_string();
        let output = session.outputs().first().context("tagger has no output")?.name().to_string();
        let tags = parse_tags(
            &std::fs::read_to_string(tags_csv)
                .with_context(|| format!("read {}", tags_csv.display()))?,
        )?;
        Ok(Self { _env: env.clone(), session, input, output, tags })
    }

    /// One probability per entry of `tags`, and what the picture looks like to the model.
    pub fn scores(&mut self, input: Array4<f32>) -> Result<(Vec<f32>, Vec<f32>)> {
        let outputs =
            self.session.run(ort::inputs![self.input.as_str() => Tensor::from_array(input)?])?;
        let probs: Vec<f32> =
            outputs[self.output.as_str()].try_extract_array::<f32>()?.iter().cloned().collect();
        if probs.len() != self.tags.len() {
            return Err(anyhow!(
                "tagger returned {} scores for {} tags",
                probs.len(),
                self.tags.len()
            ));
        }
        let features = outputs[FEATURES].try_extract_array::<f32>()?.iter().copied().collect();
        Ok((probs, features))
    }
}

/// Makes an inner tensor of an ONNX model one of its outputs, when added to the end of the
/// file: protobuf joins the parts of a message that come separately.
fn extra_output(tensor: &str) -> Vec<u8> {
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

/// Square padded on white, 448x448, BGR, 0..255, NHWC.
pub(crate) fn preprocess(img: &DynamicImage) -> Result<Array4<f32>> {
    let scale = SIZE as f32 / img.width().max(img.height()).max(1) as f32;
    let [w, h] = [img.width(), img.height()]
        .map(|side| ((side as f32 * scale).round() as u32).clamp(1, SIZE));
    // the padding comes last: around a long comic strip it would take a gigabyte
    let small = crate::shrink(&on_white(img), w, h)?;
    let mut resized = RgbImage::from_pixel(SIZE, SIZE, Rgb([255; 3]));
    let (x, y) = (((SIZE - w) / 2) as i64, ((SIZE - h) / 2) as i64);
    image::imageops::replace(&mut resized, &small, x, y);
    let mut arr = Array4::<f32>::zeros((1, SIZE as usize, SIZE as usize, 3));
    for (x, y, p) in resized.enumerate_pixels() {
        for c in 0..3 {
            arr[[0, y as usize, x as usize, 2 - c]] = p[c] as f32;
        }
    }
    Ok(arr)
}

fn on_white(img: &DynamicImage) -> RgbImage {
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
        let arr = preprocess(&img.into()).unwrap();
        assert_eq!(arr.dim(), (1, 448, 448, 3));
        assert_eq!(arr[[0, 224, 50, 0]], 0.0);
        assert_eq!(arr[[0, 224, 400, 0]], 255.0);
        assert_eq!(arr[[0, 50, 50, 0]], 255.0);
        // very long
        let strip = RgbImage::from_pixel(2, 4000, Rgb([0; 3]));
        let arr = preprocess(&strip.into()).unwrap();
        assert_eq!([223, 224].map(|x| arr[[0, 9, x, 0]]).iter().sum::<f32>(), 255.0);
        // blue comes first
        let red = RgbImage::from_pixel(10, 10, Rgb([255, 0, 0]));
        let arr = preprocess(&red.into()).unwrap();
        assert_eq!([0, 1, 2].map(|c| arr[[0, 9, 9, c]]), [0.0, 0.0, 255.0]);
    }

    #[test]
    fn parses_csv() {
        let t = parse_tags("tag_id,name,category,count\n1,general,9,10\n2,\"a,b\",0,5\n3,white_rabbit_(looking_glass),4,7\n").unwrap();
        assert_eq!(t.len(), 3);
        assert_eq!(t[1], TagDef { name: "a,b".into(), category: 0 });
        assert_eq!(t[2].category, CATEGORY_CHARACTER);
    }
}

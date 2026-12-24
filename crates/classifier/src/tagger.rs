//! WD ViT Tagger v3: multi-label Danbooru tags, characters and a content rating.

use std::path::Path;

use anyhow::{Context, Result, anyhow};
use image::{DynamicImage, Rgba, RgbaImage, imageops::FilterType};
use ndarray::Array4;
use ort::environment::Environment;
use ort::session::Session;
use ort::value::Tensor;

pub const CATEGORY_GENERAL: u8 = 0;
pub const CATEGORY_CHARACTER: u8 = 4;
pub const CATEGORY_RATING: u8 = 9;
const SIZE: u32 = 448;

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
        let session = crate::session(env, model, gpu)?;
        let input = session.inputs().first().context("tagger has no input")?.name().to_string();
        let output = session.outputs().first().context("tagger has no output")?.name().to_string();
        let tags = parse_tags(
            &std::fs::read_to_string(tags_csv)
                .with_context(|| format!("read {}", tags_csv.display()))?,
        )?;
        Ok(Self { _env: env.clone(), session, input, output, tags })
    }

    /// One probability per entry of `tags`.
    pub fn scores(&mut self, img: &DynamicImage) -> Result<Vec<f32>> {
        let input = preprocess(img);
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
        Ok(probs)
    }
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
fn preprocess(img: &DynamicImage) -> Array4<f32> {
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let side = w.max(h).max(1);
    let mut canvas = RgbaImage::from_pixel(side, side, Rgba([255, 255, 255, 255]));
    image::imageops::overlay(&mut canvas, &rgba, ((side - w) / 2) as i64, ((side - h) / 2) as i64);
    let resized = image::imageops::resize(&canvas, SIZE, SIZE, FilterType::CatmullRom);
    let mut arr = Array4::<f32>::zeros((1, SIZE as usize, SIZE as usize, 3));
    for (x, y, p) in resized.enumerate_pixels() {
        let a = p[3] as f32 / 255.0;
        for c in 0..3 {
            arr[[0, y as usize, x as usize, 2 - c]] = p[c] as f32 * a + 255.0 * (1.0 - a);
        }
    }
    arr
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_csv() {
        let t = parse_tags("tag_id,name,category,count\n1,general,9,10\n2,\"a,b\",0,5\n3,white_rabbit_(looking_glass),4,7\n").unwrap();
        assert_eq!(t.len(), 3);
        assert_eq!(t[1], TagDef { name: "a,b".into(), category: 0 });
        assert_eq!(t[2].category, CATEGORY_CHARACTER);
    }
}

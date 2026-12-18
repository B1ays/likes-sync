use std::path::Path;

use anyhow::{Context, Result, anyhow};
use image::DynamicImage;
use image::imageops::FilterType;
use ndarray::{Array2, Array4};
use ort::environment::Environment;
use ort::session::Session;
use ort::value::Tensor;
use tokenizers::{EncodeOptions, Tokenizer};

use crate::assets::AssetPaths;

use crate::normalize;

const SIZE: u32 = 224;
const MEAN: [f32; 3] = [0.481_454_66, 0.457_827_5, 0.408_210_73];
const STD: [f32; 3] = [0.268_629_54, 0.261_302_58, 0.275_777_11];
const MAX_TOKENS: usize = 77;

pub struct Clip {
    _env: Environment,
    vision: Session,
    text: Session,
    tokenizer: Tokenizer,
}

impl Clip {
    /// Loads onnxruntime from the downloaded DLL and both CLIP towers.
    /// Call once per process (the DLL is loaded globally).
    pub fn load(paths: &AssetPaths) -> Result<Self> {
        let env = ort::init_from(&paths.onnxruntime)
            .map_err(|e| anyhow!("load onnxruntime: {e}"))?
            .with_name("likes-sync")
            .build()
            .map_err(|e| anyhow!("onnxruntime environment: {e}"))?;
        let session = |p: &Path| -> Result<Session> {
            Session::builder(&env)
                .map_err(|e| anyhow!("{e}"))?
                .with_intra_threads(2)
                .map_err(|e| anyhow!("{e}"))?
                .commit_from_file(p)
                .map_err(|e| anyhow!("load {}: {e}", p.display()))
        };
        Ok(Self {
            vision: session(&paths.vision)?,
            text: session(&paths.text)?,
            tokenizer: tokenizers::from_file(&paths.tokenizer).map_err(|e| anyhow!("tokenizer: {e}"))?,
            _env: env,
        })
    }

    pub fn embed_texts(&mut self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        let enc = self
            .tokenizer
            .encode(texts.to_vec(), &EncodeOptions::default())
            .wait()
            .map_err(|e| anyhow!("tokenize: {e}"))?;
        let len = enc.iter().map(|e| e.ids().len().min(MAX_TOKENS)).max().unwrap_or(1);
        let mut ids = Array2::<i64>::zeros((texts.len(), len));
        let mut mask = Array2::<i64>::zeros((texts.len(), len));
        for (i, e) in enc.iter().enumerate() {
            let m = e.attention_mask();
            for (j, &id) in e.ids().iter().take(len).enumerate() {
                ids[[i, j]] = id as i64;
                mask[[i, j]] = m.map_or(1, |m| m[j] as i64);
            }
        }
        let wants_mask = self.text.inputs().iter().any(|i| i.name() == "attention_mask");
        let ids = Tensor::from_array(ids)?;
        let outputs = if wants_mask {
            self.text.run(ort::inputs!["input_ids" => ids, "attention_mask" => Tensor::from_array(mask)?])?
        } else {
            self.text.run(ort::inputs!["input_ids" => ids])?
        };
        let out = outputs.get("text_embeds").context("text model has no text_embeds output")?;
        let arr = out.try_extract_array::<f32>()?;
        Ok(arr
            .outer_iter()
            .map(|row| {
                let mut v = row.iter().cloned().collect::<Vec<_>>();
                normalize(&mut v);
                v
            })
            .collect())
    }

    pub fn embed_image(&mut self, img: &DynamicImage) -> Result<Vec<f32>> {
        let input = preprocess(img);
        let outputs = self.vision.run(ort::inputs!["pixel_values" => Tensor::from_array(input)?])?;
        let out = outputs.get("image_embeds").context("vision model has no image_embeds output")?;
        let mut v: Vec<f32> = out.try_extract_array::<f32>()?.iter().cloned().collect();
        normalize(&mut v);
        Ok(v)
    }
}

/// Resize shortest edge to 224 (bicubic), center crop 224x224, normalize, NCHW.
pub fn preprocess(img: &DynamicImage) -> Array4<f32> {
    let (w, h) = (img.width().max(1), img.height().max(1));
    let scale = SIZE as f32 / w.min(h) as f32;
    let (nw, nh) = (((w as f32 * scale).round() as u32).max(SIZE), ((h as f32 * scale).round() as u32).max(SIZE));
    let resized = img.resize_exact(nw, nh, FilterType::CatmullRom).to_rgb8();
    let (x0, y0) = ((nw - SIZE) / 2, (nh - SIZE) / 2);
    let mut arr = Array4::<f32>::zeros((1, 3, SIZE as usize, SIZE as usize));
    for y in 0..SIZE {
        for x in 0..SIZE {
            let p = resized.get_pixel(x0 + x, y0 + y);
            for c in 0..3 {
                arr[[0, c, y as usize, x as usize]] = (p[c] as f32 / 255.0 - MEAN[c]) / STD[c];
            }
        }
    }
    arr
}

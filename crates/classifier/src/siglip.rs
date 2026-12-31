//! SigLIP 2: what kind of picture it is and what is in it, for pictures of any kind.

use std::path::Path;

use anyhow::{Context, Result};
use fast_image_resize::FilterType;
use image::DynamicImage;
use ndarray::Array4;
use ort::environment::Environment;
use ort::session::Session;
use ort::value::TensorRef;

use crate::normalize;

const SIZE: u32 = 224;

pub struct Siglip {
    _env: Environment,
    vision: Session,
    /// Runs on the graphics card.
    pub(crate) gpu: bool,
}

impl Siglip {
    pub fn load(env: &Environment, model: &Path, gpu: bool) -> Result<Self> {
        Ok(Self { vision: crate::session(env, model, gpu)?, _env: env.clone(), gpu })
    }

    /// `input` comes from `preprocess`.
    pub fn embed(&mut self, input: &Array4<f32>) -> Result<Vec<f32>> {
        let input = TensorRef::from_array_view(input.view())?;
        let outputs = self.vision.run(ort::inputs!["pixel_values" => input])?;
        let out = outputs.get("pooler_output").context("SigLIP has no pooler_output")?;
        let mut v: Vec<f32> = out.try_extract_array::<f32>()?.iter().copied().collect();
        normalize(&mut v);
        Ok(v)
    }
}

/// The whole picture in 224x224 whatever its shape, from -1 to 1, NCHW.
pub(crate) fn preprocess(img: DynamicImage) -> Result<Array4<f32>> {
    let resized = crate::shrink(&img.into_rgb8(), SIZE, SIZE, FilterType::Bilinear)?;
    Ok(Array4::from_shape_fn((1, 3, SIZE as usize, SIZE as usize), |(_, c, y, x)| {
        resized.get_pixel(x as u32, y as u32)[c] as f32 / 127.5 - 1.
    }))
}

//! Zero-shot image classification with CLIP ViT-B/32 (ONNX) and user-defined categories.

pub mod assets;
mod clip;

pub use assets::{AssetPaths, ensure_assets};
pub use clip::Clip;

use anyhow::Result;
use likes_core::config::{Category, ClassifierSettings};

pub const UNSORTED: &str = "unsorted";

pub struct Classifier {
    clip: Clip,
    labels: Vec<(String, Vec<f32>)>,
    threshold: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Prediction {
    pub category: String,
    /// Softmax probability of the best category.
    pub score: f32,
}

impl Classifier {
    pub fn new(clip: Clip, settings: &ClassifierSettings) -> Result<Self> {
        let mut c = Self { clip, labels: Vec::new(), threshold: settings.threshold };
        c.set_categories(&settings.categories, settings.threshold)?;
        Ok(c)
    }

    /// Recomputes label embeddings (mean of the prompt embeddings).
    pub fn set_categories(&mut self, cats: &[Category], threshold: f32) -> Result<()> {
        self.threshold = threshold;
        self.labels.clear();
        for cat in cats {
            let embs = self.clip.embed_texts(&cat.prompts)?;
            let mut mean = vec![0f32; embs[0].len()];
            for e in &embs {
                for (m, v) in mean.iter_mut().zip(e) {
                    *m += v;
                }
            }
            normalize(&mut mean);
            self.labels.push((cat.name.clone(), mean));
        }
        Ok(())
    }

    pub fn classify(&mut self, image_bytes: &[u8]) -> Result<Prediction> {
        let img = image::load_from_memory(image_bytes)?;
        let emb = self.clip.embed_image(&img)?;
        Ok(pick(&self.labels, &emb, self.threshold))
    }
}

pub fn normalize(v: &mut [f32]) {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        v.iter_mut().for_each(|x| *x /= n);
    }
}

/// CLIP logits (cosine * 100) -> softmax -> best label, or UNSORTED below the threshold.
pub fn pick(labels: &[(String, Vec<f32>)], image: &[f32], threshold: f32) -> Prediction {
    if labels.is_empty() {
        return Prediction { category: UNSORTED.into(), score: 0.0 };
    }
    let logits: Vec<f32> = labels.iter().map(|(_, l)| 100.0 * l.iter().zip(image).map(|(a, b)| a * b).sum::<f32>()).collect();
    let max = logits.iter().cloned().fold(f32::MIN, f32::max);
    let exp: Vec<f32> = logits.iter().map(|l| (l - max).exp()).collect();
    let sum: f32 = exp.iter().sum();
    let (best, p) = exp.iter().enumerate().map(|(i, e)| (i, e / sum)).fold((0, 0.0), |a, b| if b.1 > a.1 { b } else { a });
    if p < threshold {
        Prediction { category: UNSORTED.into(), score: p }
    } else {
        Prediction { category: labels[best].0.clone(), score: p }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_best_and_respects_threshold() {
        let labels = vec![("a".to_string(), vec![1.0, 0.0]), ("b".to_string(), vec![0.0, 1.0])];
        let p = pick(&labels, &[0.9, 0.1], 0.5);
        assert_eq!(p.category, "a");
        assert!(p.score > 0.99);
        let p = pick(&labels, &[0.5, 0.5], 0.6);
        assert_eq!(p.category, UNSORTED);
    }
}

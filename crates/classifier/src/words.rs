//! The half of SigLIP 2 that reads: finds pictures and tags by what is said about them.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result, anyhow};
use ort::environment::Environment;
use ort::session::Session;
use ort::value::Tensor;
use serde::Deserialize;

use crate::assets::{AssetPaths, WordsPaths};
use crate::{Accel, GpuRuntime, normalize};

/// The model takes texts of this many tokens: a shorter one is filled up with `PAD`.
const TOKENS: usize = 64;
const PAD: i64 = 0;
const END: i64 = 1;

/// What texts have in common, 768 little-endian `f32` for each line: the average of 40
/// English phrases about anything ("a car on the road", "food on a table"…), of 40 Russian
/// ones, and of the names of tags. Without it the same few pictures fit any words.
static USUAL: &[u8] = include_bytes!("usual.f32");

fn usual(line: usize) -> impl Iterator<Item = f32> {
    let numbers = USUAL.as_chunks().0;
    let len = numbers.len() / 3;
    numbers[line * len..][..len].iter().map(|b| f32::from_le_bytes(*b))
}

pub struct Words {
    _env: Environment,
    tokenizer: Tokenizer,
    model: Session,
}

impl Words {
    /// Always on the processor: one phrase takes it a moment. The onnxruntime is the one the
    /// other models use, or will.
    pub fn load(paths: &WordsPaths, base: &AssetPaths, accel: &Accel) -> Result<Self> {
        let env = match (accel, crate::loaded_runtime()) {
            (_, Some(p)) => crate::runtime(&p, None)?,
            (Accel::Gpu(GpuRuntime { onnxruntime, directml, .. }), None) => {
                crate::runtime(onnxruntime, Some(directml))?
            }
            (Accel::Cpu, None) => crate::runtime(&base.onnxruntime, None)?,
        };
        let tokenizer = Tokenizer::load(&paths.tokenizer)
            .with_context(|| format!("load {}", paths.tokenizer.display()))?;
        let model = crate::session_builder(&env, false)?
            // onnxruntime 1.24 fails to load the model with it
            .with_disabled_optimizers("SimplifiedLayerNormFusion")
            .map_err(|e| anyhow!("{e}"))?
            .commit_from_file(&paths.model)
            .map_err(|e| anyhow!("load {}: {e}", paths.model.display()))?;
        Ok(Self { _env: env, tokenizer, model })
    }

    /// What SigLIP makes of a text, with the length of 1.
    pub fn embed(&mut self, text: &str) -> Result<Vec<f32>> {
        let input = Tensor::from_array(([1, TOKENS], self.tokenizer.tokens(text)))?;
        let outputs = self.model.run(ort::inputs!["input_ids" => input])?;
        let out = outputs
            .get("pooler_output")
            .ok_or_else(|| anyhow!("the text half of SigLIP has no pooler_output"))?;
        let mut v: Vec<f32> = out.try_extract_array::<f32>()?.iter().copied().collect();
        normalize(&mut v);
        Ok(v)
    }
}

/// Splits a text into the pieces the model knows: starts with letters and joins neighbours in
/// the order of the list that comes with the model. Its file has settings for much more, but
/// this model uses nothing else of it.
struct Tokenizer {
    pieces: HashMap<String, u32>,
    /// For two neighbours: their place in the list and what they become.
    joins: HashMap<(u32, u32), (u32, u32)>,
}

impl Tokenizer {
    fn load(file: &Path) -> Result<Self> {
        Self::parse(&std::fs::read(file)?)
    }

    fn parse(json: &[u8]) -> Result<Self> {
        #[derive(Deserialize)]
        struct File {
            model: Model,
        }
        #[derive(Deserialize)]
        struct Model {
            vocab: HashMap<String, u32>,
            merges: Vec<(String, String)>,
        }
        let Model { vocab: pieces, merges } = serde_json::from_slice::<File>(json)?.model;
        let joins = merges
            .iter()
            .zip(0..)
            .map(|((a, b), place)| {
                let id = |piece: &str| {
                    pieces.get(piece).copied().with_context(|| format!("unknown piece {piece:?}"))
                };
                Ok(((id(a)?, id(b)?), (place, id(&format!("{a}{b}"))?)))
            })
            .collect::<Result<_>>()?;
        Ok(Self { pieces, joins })
    }

    /// As the model wants them: small letters, the end after them and then the filling.
    fn tokens(&self, text: &str) -> Vec<i64> {
        let text = text.to_lowercase().replace(' ', "▁");
        let mut ids: Vec<u32> = Vec::new();
        let mut buf = [0; 4];
        for c in text.chars() {
            let letter: &str = c.encode_utf8(&mut buf);
            match self.pieces.get(letter) {
                Some(id) => ids.push(*id),
                None => ids.extend(
                    letter.bytes().filter_map(|b| self.pieces.get(&format!("<0x{b:02X}>"))),
                ),
            }
        }
        while let Some((_, id, at)) = ids
            .windows(2)
            .enumerate()
            .filter_map(|(at, two)| {
                let (place, id) = self.joins.get(&(two[0], two[1]))?;
                Some((*place, *id, at))
            })
            .min()
        {
            ids[at] = id;
            ids.remove(at + 1);
        }
        let mut ids: Vec<i64> = ids.into_iter().take(TOKENS - 1).map(i64::from).collect();
        ids.push(END);
        ids.resize(TOKENS, PAD);
        ids
    }
}

/// How the words differ from any others in their language: what to compare pictures with.
pub fn for_pictures(text: &str, embedded: &[f32]) -> Vec<f32> {
    let russian = text.chars().any(|c| matches!(c, 'а'..='я' | 'А'..='Я' | 'ё' | 'Ё'));
    embedded.iter().zip(usual(usize::from(russian))).map(|(v, u)| v - u).collect()
}

/// How a phrase or the name of a tag differs from names of tags, with the length of 1: these
/// are compared with each other.
pub fn for_tags(embedded: &[f32]) -> Vec<f32> {
    let mut v: Vec<f32> = embedded.iter().zip(usual(2)).map(|(v, u)| v - u).collect();
    normalize(&mut v);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_split_as_the_model_wants() {
        let json = r#"{"model": {
            "vocab": {"▁": 10, "a": 11, "b": 12, "c": 13, "ab": 14, "bc": 15, "▁a": 16, "abc": 17,
                      "<0xD0>": 20, "<0xB6>": 21},
            "merges": [["b", "c"], ["a", "b"], ["▁", "a"], ["a", "bc"]]}}"#;
        let t = Tokenizer::parse(json.as_bytes()).unwrap();
        let ids = |text: &str| {
            let ids = t.tokens(text);
            assert_eq!(ids.len(), TOKENS);
            let end = ids.iter().position(|id| *id == END).unwrap();
            assert!(ids[end + 1..].iter().all(|id| *id == PAD));
            ids[..end].to_vec()
        };
        // the first in the list is joined first, not the first in the text
        assert_eq!(ids("abc"), [17]);
        assert_eq!(ids("AB a"), [14, 16]);
        // a letter the model does not know goes by its bytes, one without them is left out
        assert_eq!(ids("aж"), [11, 20, 21]);
        assert_eq!(ids("я"), [0; 0]);
        assert_eq!(ids(""), [0; 0]);
        assert_eq!(ids(&"c".repeat(500)).len(), TOKENS - 1);
    }

    #[test]
    fn each_language_has_its_own_usual_words() {
        let zero = vec![0.; 768];
        assert_eq!(for_pictures("rain", &zero).len(), 768);
        assert_eq!(for_pictures("rain", &zero), for_pictures("雨", &zero));
        assert_ne!(for_pictures("rain", &zero), for_pictures("Дождь", &zero));
        let tag = for_tags(&zero);
        assert!((tag.iter().map(|v| v * v).sum::<f32>() - 1.).abs() < 1e-4);
    }
}

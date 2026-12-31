//! The folder of a picture by what SigLIP 2 sees in it. The numbers are in a file that comes
//! with the program; training/folders makes it.
//!
//! The file: a line with the kind and the version, a line with the model the numbers are for, a
//! line with the folders, for each folder 768 weights and what is added to their sum
//! (little-endian `f32`), and the SHA-256 of all that.

use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use likes_core::model::FolderKind;
use sha2::{Digest, Sha256};

const KIND: &str = "likes-sync folders 1";
const MODEL: &str = "siglip2-base-patch16-224";
const NUMBERS: usize = 768;

#[derive(Debug)]
pub struct Folders(Vec<(FolderKind, Vec<f32>, f32)>);

impl Folders {
    pub fn load(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
        Self::parse(&bytes).with_context(|| format!("{}", path.display()))
    }

    fn parse(bytes: &[u8]) -> Result<Self> {
        let (body, sum) = bytes.split_last_chunk::<32>().context("the file is too short")?;
        ensure!(Sha256::digest(body)[..] == sum[..], "the file is damaged");
        let mut parts = body.splitn(4, |b| *b == b'\n');
        let mut line = || std::str::from_utf8(parts.next().unwrap_or_default());
        let (kind, model, folders) = (line()?, line()?, line()?);
        if (kind, model) != (KIND, MODEL) {
            bail!("the file is for another version of the program: {kind}, {model}");
        }
        let numbers: Vec<f32> = parts
            .next()
            .unwrap_or_default()
            .as_chunks()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        let folders = folders
            .split(' ')
            .map(|f| FolderKind::parse(f).with_context(|| format!("unknown folder {f}")))
            .collect::<Result<Vec<_>>>()?;
        ensure!(numbers.len() == folders.len() * (NUMBERS + 1), "numbers are missing");
        let rows = folders.into_iter().zip(numbers.as_chunks::<{ NUMBERS + 1 }>().0);
        Ok(Self(rows.map(|(f, row)| (f, row[..NUMBERS].to_vec(), row[NUMBERS])).collect()))
    }

    /// `seen`: what SigLIP makes of the picture, with the length of 1.
    pub fn pick(&self, seen: &[f32]) -> FolderKind {
        let score = |(_, weights, add): &(FolderKind, Vec<f32>, f32)| {
            weights.iter().zip(seen).map(|(w, s)| w * s).sum::<f32>() + add
        };
        self.0
            .iter()
            .max_by(|a, b| score(a).total_cmp(&score(b)))
            .map_or(FolderKind::Other, |(folder, ..)| *folder)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static SHIPPED: &[u8] = include_bytes!("../../../packaging/components/folders-siglip2.bin");

    #[test]
    fn the_shipped_file_knows_every_folder() {
        let folders = Folders::parse(SHIPPED).unwrap();
        for (own, weights, _) in &folders.0 {
            let length = weights.iter().map(|w| w * w).sum::<f32>().sqrt();
            let seen: Vec<f32> = weights.iter().map(|w| w / length).collect();
            assert_eq!(folders.pick(&seen), *own);
        }
        let mut known: Vec<_> = folders.0.iter().map(|(f, ..)| f.key()).collect();
        known.sort();
        assert_eq!(known, ["art", "comics", "memes", "other", "photos", "screenshots"]);
    }

    #[test]
    fn a_wrong_file_is_refused() {
        let error = |bytes: &[u8]| Folders::parse(bytes).unwrap_err().to_string();
        assert_eq!(error(b"short"), "the file is too short");
        assert_eq!(error(&SHIPPED[..SHIPPED.len() - 1]), "the file is damaged");
        let mut changed = SHIPPED.to_vec();
        changed[2000] ^= 1;
        assert_eq!(error(&changed), "the file is damaged");
        let signed = |body: &[u8]| [body, &Sha256::digest(body)[..]].concat();
        let other = signed(b"likes-sync folders 2\nsiglip3\nart\n");
        assert!(error(&other).contains("another version"), "{}", error(&other));
        let empty = signed(format!("{KIND}\n{MODEL}\nart other\n").as_bytes());
        assert_eq!(error(&empty), "numbers are missing");
    }
}

//! Fingerprint of a picture that stays the same after resizing and recompression, to
//! find copies of one picture. This is PDQ, 256 bits, by Meta (ThreatExchange,
//! https://github.com/facebook/ThreatExchange/tree/main/pdq): brightness, blur, 64×64
//! samples, the lowest 16×16 frequencies, one bit each for "above the median".

use std::io::Cursor;

use anyhow::{Context as _, Result};
use image::{DynamicImage, ImageDecoder, ImageReader};

pub type Hash = [u8; 32];

/// Hashes this close (bits of 256) belong to the same picture. In trials
/// every pair up to 6 was a real copy; from 10 on they were edited versions.
pub const SAME: u32 = 6;

/// Below this the picture is almost flat, and flat pictures all look alike to PDQ.
const MIN_QUALITY: f32 = 0.5;
const MIN_SIDE: u32 = 5;

#[derive(Debug, Clone, PartialEq)]
pub struct Fingerprint {
    pub width: u32,
    pub height: u32,
    /// None when the picture is too small or too flat to compare.
    pub hash: Option<Hash>,
}

pub fn distance(a: &Hash, b: &Hash) -> u32 {
    a.iter().zip(b).map(|(x, y)| (x ^ y).count_ones()).sum()
}

pub fn of_bytes(bytes: &[u8]) -> Result<Fingerprint> {
    let mut decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()?
        .into_decoder()
        .context("not an image")?;
    let orientation = decoder.orientation()?;
    let mut img = DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);
    let (width, height) = (img.width(), img.height());
    let hash = (width.min(height) >= MIN_SIDE)
        .then(|| pdq(&img))
        .filter(|(_, quality)| *quality >= MIN_QUALITY)
        .map(|(h, _)| h);
    Ok(Fingerprint { width, height, hash })
}

const N: usize = 64;
const LOW: usize = 16;

fn pdq(img: &DynamicImage) -> (Hash, f32) {
    let (w, h) = (img.width().min(512), img.height().min(512));
    // transparent parts count as white, as they mostly look on a page
    let mut luma: Vec<f32> = if img.color().has_alpha() {
        let mut rgba = img.to_rgba8();
        for p in rgba.pixels_mut() {
            let a = p.0[3] as u32;
            for c in &mut p.0[..3] {
                *c = ((*c as u32 * a + 255 * (255 - a)) / 255) as u8;
            }
            p.0[3] = 255;
        }
        image::imageops::thumbnail(&rgba, w, h)
            .pixels()
            .map(|p| brightness(p.0[0], p.0[1], p.0[2]))
            .collect()
    } else {
        image::imageops::thumbnail(&img.to_rgb8(), w, h)
            .pixels()
            .map(|p| brightness(p.0[0], p.0[1], p.0[2]))
            .collect()
    };
    let (w, h) = (w as usize, h as usize);

    let mut tmp = vec![0f32; luma.len()];
    let window = |side: usize| side.div_ceil(2 * N);
    for _ in 0..2 {
        for row in 0..h {
            blur(&luma, &mut tmp, row * w, w, 1, window(w));
        }
        for col in 0..w {
            blur(&tmp, &mut luma, col, h, w, window(h));
        }
    }

    let mut small = [[0f32; N]; N];
    for (i, line) in small.iter_mut().enumerate() {
        let y = (i * 2 + 1) * h / (N * 2);
        for (j, v) in line.iter_mut().enumerate() {
            *v = luma[y * w + (j * 2 + 1) * w / (N * 2)];
        }
    }

    let mut gradient = 0f32;
    for i in 0..N {
        for j in 0..N {
            if i + 1 < N {
                gradient += ((small[i][j] - small[i + 1][j]) / 255.).abs();
            }
            if j + 1 < N {
                gradient += ((small[i][j] - small[i][j + 1]) / 255.).abs();
            }
        }
    }

    let freq = low_frequencies(&small);
    let mut sorted = freq;
    sorted.sort_unstable_by(f32::total_cmp);
    let median = sorted[LOW * LOW / 2 - 1];
    let mut hash = [0u8; 32];
    for (i, v) in freq.iter().enumerate() {
        if *v > median {
            hash[31 - i / 8] |= 1 << (i % 8);
        }
    }
    (hash, (gradient / 90.).min(1.))
}

fn brightness(r: u8, g: u8, b: u8) -> f32 {
    r as f32 * 0.299 + g as f32 * 0.587 + b as f32 * 0.114
}

/// Moving average over `len` values `stride` apart, starting at `start`; the window
/// shrinks at the ends.
fn blur(input: &[f32], out: &mut [f32], start: usize, len: usize, stride: usize, window: usize) {
    let ahead = window / 2;
    let behind = window - ahead - 1;
    let (mut sum, mut n) = (0f32, 0f32);
    for i in 0..ahead.min(len) {
        sum += input[start + i * stride];
        n += 1.;
    }
    for i in 0..len {
        if i + ahead < len {
            sum += input[start + (i + ahead) * stride];
            n += 1.;
        }
        if i > behind {
            sum -= input[start + (i - behind - 1) * stride];
            n -= 1.;
        }
        out[start + i * stride] = sum / n;
    }
}

/// The 16×16 lowest frequencies (without the constant one) of the cosine transform.
fn low_frequencies(small: &[[f32; N]; N]) -> [f32; LOW * LOW] {
    let mut cos = [[0f32; N]; LOW];
    for (i, line) in cos.iter_mut().enumerate() {
        for (k, v) in line.iter_mut().enumerate() {
            let angle = std::f64::consts::PI / (2 * N) as f64 * (i + 1) as f64 * (2 * k + 1) as f64;
            *v = ((2. / N as f64).sqrt() * angle.cos()) as f32;
        }
    }
    let mut half = [[0f32; N]; LOW];
    for i in 0..LOW {
        for j in 0..N {
            half[i][j] = (0..N).map(|k| cos[i][k] * small[k][j]).sum();
        }
    }
    let mut out = [0f32; LOW * LOW];
    for i in 0..LOW {
        for j in 0..LOW {
            out[i * LOW + j] = (0..N).map(|k| half[i][k] * cos[j][k]).sum();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(img: DynamicImage) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    /// Soft blobs, placed differently for every seed.
    fn picture(seed: u32, w: u32, h: u32) -> DynamicImage {
        DynamicImage::ImageRgb8(image::RgbImage::from_fn(w, h, |x, y| {
            let (x, y) = (x as f32 / w as f32, y as f32 / h as f32);
            let mut v = 0f32;
            for i in 0..40u32 {
                let r = |k: u32| ((seed * 131 + i * 37 + k * 101) as f32 * 12.9898).sin().abs();
                v += (-((x - r(1)).powi(2) + (y - r(2)).powi(2)) * 300.).exp()
                    * (120. + 120. * r(3));
            }
            let c = v.min(255.) as u8;
            image::Rgb([c, c / 2, 255 - c])
        }))
    }

    #[::std::prelude::v1::test]
    fn copies_are_close_and_others_far() {
        let a = of_bytes(&png(picture(1, 900, 1200))).unwrap();
        assert_eq!((a.width, a.height), (900, 1200));
        let small = of_bytes(&png(picture(1, 450, 600))).unwrap();
        let other = of_bytes(&png(picture(2, 900, 1200))).unwrap();
        let (a, small, other) = (a.hash.unwrap(), small.hash.unwrap(), other.hash.unwrap());
        assert!(distance(&a, &small) <= SAME, "{}", distance(&a, &small));
        assert!(distance(&a, &other) > 40, "{}", distance(&a, &other));
    }

    #[::std::prelude::v1::test]
    fn flat_pictures_have_no_hash() {
        let f = of_bytes(&png(DynamicImage::new_rgb8(300, 200))).unwrap();
        assert_eq!((f.width, f.height, f.hash), (300, 200, None));
        assert!(of_bytes(b"not a picture").is_err());
    }
}

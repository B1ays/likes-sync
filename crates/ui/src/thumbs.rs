//! Preview images: GPUI scales pictures down without filtering, so a 2000 px
//! image in a 150 px cell looks jagged. Previews are made once at about the
//! size they are shown, with an area-averaging filter, and kept on disk.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use anyhow::{Context as _, Result};
use gpui_kit::*;
use image::{DynamicImage, ImageDecoder, ImageReader};

use crate::shell::Shell;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Size {
    /// Overview rows (40 px).
    Small,
    /// Library grid cells, cropped to fill.
    Grid,
    /// Library detail panel, shown whole.
    Detail,
}

impl Size {
    /// (shortest side, longest side) in pixels; enough for 200% scaling.
    fn bounds(self) -> (u32, u32) {
        match self {
            Size::Small => (96, 288),
            Size::Grid => (360, 1080),
            Size::Detail => (0, 760),
        }
    }
}

enum State {
    Pending,
    Ready(PathBuf),
    Failed,
}

#[derive(Default, Clone)]
pub struct Thumbs(Rc<RefCell<HashMap<(PathBuf, Size), State>>>);

/// The preview to draw for `path`, or None while it is being made.
/// Falls back to the original file if a preview cannot be made.
pub fn get(s: &Shell, path: &str, size: Size, cx: &mut Context<Shell>) -> Option<PathBuf> {
    let key = (PathBuf::from(path), size);
    let mut map = s.thumbs.0.borrow_mut();
    match map.get(&key) {
        Some(State::Ready(p)) => return Some(p.clone()),
        Some(State::Failed) => return Some(key.0),
        Some(State::Pending) => return None,
        None => {}
    }
    map.insert(key.clone(), State::Pending);
    drop(map);
    let src = key.0.clone();
    let task = cx.background_executor().spawn(async move { make(&src, size) });
    cx.spawn(async move |this, cx| {
        let result = task.await;
        let _ = this.update(cx, |s, cx| {
            let state = match result {
                Ok(p) => State::Ready(p),
                Err(_) => State::Failed,
            };
            s.thumbs.0.borrow_mut().insert(key, state);
            cx.notify();
        });
    })
    .detach();
    None
}

fn cache_dir() -> Result<PathBuf> {
    Ok(likes_core::paths::data_dir()?.join("cache").join("previews"))
}

/// Makes the preview (or finds it from an earlier run) and returns its path.
fn make(src: &Path, size: Size) -> Result<PathBuf> {
    let meta = std::fs::metadata(src).context("source")?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    src.hash(&mut h);
    meta.len().hash(&mut h);
    meta.modified().ok().hash(&mut h);
    size.hash(&mut h);
    // bump when the way previews are made changes
    2u8.hash(&mut h);
    let stem = format!("{:016x}", h.finish());
    let dir = cache_dir()?;
    for ext in ["jpg", "png"] {
        let p = dir.join(format!("{stem}.{ext}"));
        if p.exists() {
            return Ok(p);
        }
    }

    let mut decoder = ImageReader::open(src)?.with_guessed_format()?.into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut img = DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);
    let img = scale(img, size.bounds());

    std::fs::create_dir_all(&dir)?;
    let (out, tmp) = if img.color().has_alpha() {
        (dir.join(format!("{stem}.png")), dir.join(format!("{stem}.png.part")))
    } else {
        (dir.join(format!("{stem}.jpg")), dir.join(format!("{stem}.jpg.part")))
    };
    {
        let mut f = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        if img.color().has_alpha() {
            img.to_rgba8().write_to(&mut f, image::ImageFormat::Png)?;
        } else {
            let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut f, 90);
            img.to_rgb8().write_with_encoder(enc)?;
        }
    }
    std::fs::rename(&tmp, &out)?;
    Ok(out)
}

/// Shrinks so the shortest side is at least `min` (when set) and the longest
/// at most `max`. Never enlarges.
fn scale(img: DynamicImage, (min, max): (u32, u32)) -> DynamicImage {
    let (w, h) = (img.width().max(1), img.height().max(1));
    let (short, long) = (w.min(h) as f64, w.max(h) as f64);
    // fill: shortest side reaches `min`; very tall or wide pictures are capped by `max`
    let k = if min > 0 { (min as f64 / short).min(max as f64 / long) } else { max as f64 / long };
    if k >= 1. {
        return img;
    }
    let nw = ((w as f64 * k).round() as u32).max(1);
    let nh = ((h as f64 * k).round() as u32).max(1);
    // area averaging: no aliasing on big reductions
    match img {
        DynamicImage::ImageRgba8(_) | DynamicImage::ImageLumaA8(_) => DynamicImage::ImageRgba8(image::imageops::thumbnail(&img.to_rgba8(), nw, nh)),
        _ => DynamicImage::ImageRgb8(image::imageops::thumbnail(&img.to_rgb8(), nw, nh)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::std::prelude::v1::test]
    fn scales_to_fill_and_fit() {
        let big = DynamicImage::new_rgb8(2000, 3000);
        let g = scale(big.clone(), Size::Grid.bounds());
        assert_eq!((g.width(), g.height()), (360, 540));
        let d = scale(big, Size::Detail.bounds());
        assert_eq!((d.width(), d.height()), (507, 760));
        let small = DynamicImage::new_rgb8(100, 80);
        assert_eq!(scale(small, Size::Grid.bounds()).width(), 100);
    }
}

//! Trial run of the WD v3 tagger over already downloaded files; changes nothing.
//! cargo run --release -p likes-classifier --example tag_probe -- <model dir> <out.jsonl> [limit]
//! The model dir holds model.onnx and selected_tags.csv from SmilingWolf/wd-vit-tagger-v3.

#![allow(clippy::type_complexity)]

use anyhow::{Context, Result, anyhow};
use image::{DynamicImage, Rgba, RgbaImage, imageops::FilterType};
use ndarray::Array4;
use ort::session::Session;
use ort::value::Tensor;
use serde_json::json;
use std::io::Write;
use std::path::Path;

struct Tag {
    name: String,
    category: u8,
}

fn load_tags(path: &Path) -> Result<Vec<Tag>> {
    let text = std::fs::read_to_string(path)?;
    let mut tags = Vec::new();
    for line in text.lines().skip(1) {
        // tag_id,name,category,count — a name may be quoted and contain commas
        let (name, rest) = if let Some(after_id) = line.split_once(',').map(|x| x.1) {
            if let Some(q) = after_id.strip_prefix('"') {
                let end = q.find("\",").context("bad quoted tag")?;
                (q[..end].replace("\"\"", "\""), &q[end + 2..])
            } else {
                let (n, r) = after_id.split_once(',').context("bad tag line")?;
                (n.to_string(), r)
            }
        } else {
            continue;
        };
        let category: u8 = rest.split(',').next().unwrap_or("0").parse().unwrap_or(0);
        tags.push(Tag { name, category });
    }
    Ok(tags)
}

/// WD v3 input: square padded on white, 448x448, BGR, 0..255, NHWC.
fn preprocess(img: &DynamicImage, size: u32) -> Array4<f32> {
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let side = w.max(h).max(1);
    let mut canvas = RgbaImage::from_pixel(side, side, Rgba([255, 255, 255, 255]));
    image::imageops::overlay(&mut canvas, &rgba, ((side - w) / 2) as i64, ((side - h) / 2) as i64);
    let resized = image::imageops::resize(&canvas, size, size, FilterType::CatmullRom);
    let mut arr = Array4::<f32>::zeros((1, size as usize, size as usize, 3));
    for (x, y, p) in resized.enumerate_pixels() {
        let a = p[3] as f32 / 255.0;
        for c in 0..3 {
            // composite any remaining alpha on white, then RGB -> BGR
            let v = p[c] as f32 * a + 255.0 * (1.0 - a);
            arr[[0, y as usize, x as usize, 2 - c]] = v;
        }
    }
    arr
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let model_dir = std::path::PathBuf::from(args.next().context("model dir")?);
    let out_path = args.next().context("out.jsonl")?;
    let limit: usize = args.next().map(|s| s.parse()).transpose()?.unwrap_or(usize::MAX);

    let models = likes_core::paths::models_dir()?;
    let dll = std::fs::read_dir(&models)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("onnxruntime") && n.ends_with(".dll"))
        })
        .context("onnxruntime dll not found")?;
    let env = ort::init_from(&dll)
        .map_err(|e| anyhow!("{e}"))?
        .with_name("probe")
        .build()
        .map_err(|e| anyhow!("{e}"))?;
    let t = std::time::Instant::now();
    let mut session = Session::builder(&env)
        .map_err(|e| anyhow!("{e}"))?
        .with_intra_threads(4)
        .map_err(|e| anyhow!("{e}"))?
        .commit_from_file(model_dir.join("model.onnx"))
        .map_err(|e| anyhow!("{e}"))?;
    let input_name = session.inputs()[0].name().to_string();
    let output_name = session.outputs()[0].name().to_string();
    let tags = load_tags(&model_dir.join("selected_tags.csv"))?;
    eprintln!(
        "model loaded in {:?}; input {input_name}, output {output_name}, {} tags",
        t.elapsed(),
        tags.len()
    );

    let db = rusqlite::Connection::open_with_flags(
        likes_core::paths::data_dir()?.join("likes.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let mut stmt = db.prepare(
        "SELECT m.id, m.platform, m.path, m.category, m.score, p.community, p.title, p.nsfw
           FROM media m JOIN posts p ON p.platform = m.platform AND p.post_id = m.post_id
          WHERE m.status = 'done' AND m.path IS NOT NULL ORDER BY m.id",
    )?;
    let rows: Vec<(
        i64,
        String,
        String,
        Option<String>,
        Option<f64>,
        Option<String>,
        Option<String>,
        bool,
    )> = stmt
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;

    let mut out = std::fs::File::create(&out_path)?;
    let (mut n, mut total) = (0usize, std::time::Duration::ZERO);
    for (id, platform, path, category, score, community, title, nsfw) in
        rows.into_iter().take(limit)
    {
        let started = std::time::Instant::now();
        let img = match std::fs::read(&path)
            .map_err(anyhow::Error::from)
            .and_then(|b| Ok(image::load_from_memory(&b)?))
        {
            Ok(i) => i,
            Err(e) => {
                eprintln!("{id}: {e}");
                continue;
            }
        };
        let input = preprocess(&img, 448);
        let outputs =
            session.run(ort::inputs![input_name.as_str() => Tensor::from_array(input)?])?;
        let probs: Vec<f32> =
            outputs[output_name.as_str()].try_extract_array::<f32>()?.iter().cloned().collect();
        let elapsed = started.elapsed();
        total += elapsed;
        n += 1;

        let pick = |cat: u8, min: f32| {
            let mut v: Vec<(&str, f32)> = tags
                .iter()
                .zip(&probs)
                .filter(|(t, p)| t.category == cat && **p >= min)
                .map(|(t, p)| (t.name.as_str(), *p))
                .collect();
            v.sort_by(|a, b| b.1.total_cmp(&a.1));
            v.into_iter().map(|(t, p)| json!([t, (p * 100.0).round() / 100.0])).collect::<Vec<_>>()
        };
        let rating = tags
            .iter()
            .zip(&probs)
            .filter(|(t, _)| t.category == 9)
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(t, _)| t.name.clone());
        let line = json!({
            "id": id, "platform": platform, "path": path, "clip": category, "clip_score": score,
            "community": community, "title": title, "nsfw": nsfw, "rating": rating,
            "characters": pick(4, 0.6), "general": pick(0, 0.35), "ms": elapsed.as_millis(),
        });
        writeln!(out, "{line}")?;
        if n % 50 == 0 {
            eprintln!("{n} done, avg {:?}", total / n as u32);
        }
    }
    eprintln!("finished: {n} images, avg {:?}/image", total / n.max(1) as u32);
    Ok(())
}

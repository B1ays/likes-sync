//! Reading text in pictures with PP-OCRv6 (medium): one model finds the lines, another
//! reads them (Latin, Japanese and Chinese scripts), a small third one reads Cyrillic.
//! Lines are joined into blocks, a speech bubble each, in reading order.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, ensure};
use fast_image_resize as fir;
use image::imageops::FilterType;
use image::{DynamicImage, Rgb, RgbImage};
use ndarray::Array4;
use ort::environment::Environment;
use ort::session::Session;
use ort::value::TensorRef;

use crate::assets::{AssetPaths, OcrPaths};
use crate::{Accel, GpuRuntime};

/// Pictures are brought to this size for finding lines: the long side at most, the
/// short side at least when the first allows it.
const LONG_SIDE: f32 = 1280.;
const SHORT_SIDE: f32 = 736.;
/// From the model's own configuration.
const PIXEL_MIN: f32 = 0.2;
const BOX_MIN: f32 = 0.45;
const UNCLIP: f32 = 1.4;
/// Height of a line given to the reader.
const LINE: u32 = 48;
/// Widths lines are filled up to on the graphics card. The room to the right also helps:
/// without it the main reader makes almost twice the mistakes in short words on photos.
const WIDTHS: [u32; 6] = [224, 320, 448, 640, 1280, 2048];
/// Pictures longer than this many widths are looked at in parts: scaled down whole,
/// their text would be too small to read.
const LONG_PICTURE: f32 = 2.;

#[derive(Debug, Clone, Copy, PartialEq)]
struct P(f32, f32);

impl P {
    fn to(self, o: P) -> f32 {
        ((self.0 - o.0).powi(2) + (self.1 - o.1).powi(2)).sqrt()
    }
}

/// Corners of a line: top left, top right, bottom right, bottom left.
#[derive(Debug, Clone, Copy)]
struct Quad([P; 4]);

/// Edges: left, top, right, bottom.
type Edges = [f32; 4];

impl Quad {
    fn edges(&self) -> Edges {
        let f = |v: fn(&P) -> f32, pick: fn(f32, f32) -> f32| {
            self.0.iter().map(v).reduce(pick).unwrap()
        };
        [f(|p| p.0, f32::min), f(|p| p.1, f32::min), f(|p| p.0, f32::max), f(|p| p.1, f32::max)]
    }

    fn thickness(&self) -> f32 {
        self.0[0].to(self.0[1]).min(self.0[0].to(self.0[3]))
    }
}

/// Sizes of the input that a model leaves open, by their place in its shape.
type Open = &'static [usize];
const OPEN_LINES: Open = &[0, 2, 3];
const OPEN_READER: Open = &[0, 3];

struct Loaded {
    session: Session,
    input: String,
    output: String,
}

impl Loaded {
    fn new(session: Session) -> Result<Self> {
        let input = session.inputs().first().context("model has no input")?.name().to_string();
        let output = session.outputs().first().context("model has no output")?.name().to_string();
        Ok(Self { session, input, output })
    }
}

/// On the graphics card a model is loaded once for every size of its input: DirectML is
/// many times slower with sizes other than the one it was prepared for.
struct Model {
    env: Environment,
    path: PathBuf,
    open: Open,
    gpu: bool,
    loaded: Vec<(Vec<usize>, Loaded)>,
}

impl Model {
    /// `first` is a size it will be needed for: a model that cannot work is found at once.
    fn load(
        env: &Environment,
        path: &Path,
        open: Open,
        gpu: bool,
        first: &[usize],
    ) -> Result<Self> {
        let (env, path) = (env.clone(), path.to_path_buf());
        let mut model = Self { env, path, open, gpu, loaded: Vec::new() };
        model.fitting(first)?;
        Ok(model)
    }

    fn fitting(&mut self, shape: &[usize]) -> Result<&mut Loaded> {
        let known = self.loaded.iter().position(|(s, _)| !self.gpu || s == shape);
        let i = match known {
            Some(i) => i,
            None => {
                let mut b = crate::session_builder(&self.env, self.gpu)?;
                if self.gpu {
                    for (i, place) in self.open.iter().enumerate() {
                        b = b
                            .with_dimension_override(
                                format!("DynamicDimension.{i}"),
                                shape[*place] as i64,
                            )
                            .map_err(|e| anyhow!("{e}"))?;
                    }
                }
                let session = b
                    .commit_from_file(&self.path)
                    .map_err(|e| anyhow!("load {}: {e}", self.path.display()))?;
                self.loaded.push((shape.to_vec(), Loaded::new(session)?));
                self.loaded.len() - 1
            }
        };
        Ok(&mut self.loaded[i].1)
    }

    /// The first output and its shape. The processor takes over when the card fails.
    fn run(&mut self, input: &Array4<f32>) -> Result<(Vec<usize>, Vec<f32>)> {
        match self.run_once(input) {
            Err(e) if self.gpu => {
                tracing::warn!("{} runs on the processor: {e:#}", self.path.display());
                self.gpu = false;
                self.loaded.clear();
                self.run_once(input)
            }
            done => done,
        }
    }

    fn run_once(&mut self, input: &Array4<f32>) -> Result<(Vec<usize>, Vec<f32>)> {
        let Loaded { session, input: name, output } = self.fitting(input.shape())?;
        let input = TensorRef::from_array_view(input.view())?;
        let out = session.run(ort::inputs![name.as_str() => input])?;
        let a = out[output.as_str()].try_extract_array::<f32>()?;
        let values = a.as_slice().map_or_else(|| a.iter().copied().collect(), <[f32]>::to_vec);
        Ok((a.shape().to_vec(), values))
    }
}

struct Reader {
    model: Model,
    /// Characters by class; class 0 means "nothing here".
    chars: Vec<String>,
}

pub struct TextReader {
    _env: Environment,
    /// The models run on the graphics card.
    pub gpu: bool,
    /// Why the graphics card was asked for but is not used.
    pub gpu_error: Option<String>,
    lines: Model,
    main: Reader,
    cyrillic: Reader,
}

/// A part of a picture made ready for the model that finds lines.
struct View {
    input: Array4<f32>,
    size: (u32, u32),
    /// From the model's pixels to those of the part.
    scale: (f32, f32),
}

impl View {
    /// `square` fills it up to a square of the greatest size, always the same one.
    fn new(img: &RgbImage, part: &Part, square: bool) -> Result<Self> {
        let cut;
        let img = if (part.w, part.h) == img.dimensions() {
            img
        } else {
            cut = image::imageops::crop_imm(img, part.x, part.y, part.w, part.h).to_image();
            &cut
        };
        let (iw, ih) = (img.width() as f32, img.height() as f32);
        let most = LONG_SIDE / iw.max(ih);
        let mut scale = most.min(1.);
        if iw.min(ih) * scale < SHORT_SIDE {
            scale = scale.max((SHORT_SIDE / iw.min(ih)).min(most));
        }
        let side = |v: f32| (((v * scale / 32.).round() as u32) * 32).max(32);
        let (w, h) = (side(iw), side(ih));
        let small = resized(img, w, h)?;
        const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
        const STD: [f32; 3] = [0.229, 0.224, 0.225];
        let full = if square { (LONG_SIDE as u32, LONG_SIDE as u32) } else { (w, h) };
        let norm = |c: usize, v: f32| (v / 255. - MEAN[c]) / STD[c];
        let input = bgr(&small, full, |c| norm(c, 0.), norm);
        Ok(Self { input, size: (w, h), scale: (iw / w as f32, ih / h as f32) })
    }
}

/// A picture made ready for reading. Needs no models: the next one can be prepared while
/// they work.
pub struct Page {
    img: RgbImage,
    /// Made for the graphics card.
    square: bool,
    /// Only the first part: all those of a long picture would take too much memory.
    first: Option<View>,
}

impl Page {
    /// `gpu` tells where the models work: [`TextReader::gpu`]. An error means that the file
    /// is not a picture that can be read.
    pub fn new(bytes: &[u8], gpu: bool) -> Result<Self> {
        let img = on_white(&image::load_from_memory(bytes)?);
        let first = parts(img.width(), img.height()).first().map(|p| View::new(&img, p, gpu));
        Ok(Self { first: first.transpose()?, img, square: gpu })
    }
}

struct Line {
    quad: Quad,
    text: String,
}

impl TextReader {
    /// Uses the onnxruntime already loaded in this process, whichever it is.
    pub fn load(paths: &OcrPaths, base: &AssetPaths, accel: &Accel) -> Result<Self> {
        let loaded = crate::loaded_runtime();
        let (env, want_gpu) = match (accel, loaded) {
            (Accel::Gpu(GpuRuntime { onnxruntime, directml, .. }), loaded)
                if loaded.as_ref().is_none_or(|p| p == onnxruntime) =>
            {
                (crate::runtime(onnxruntime, Some(directml))?, true)
            }
            (_, Some(p)) => (crate::runtime(&p, None)?, false),
            (_, None) => (crate::runtime(&base.onnxruntime, None)?, false),
        };
        const SIDE: usize = LONG_SIDE as usize;
        let load = |gpu| -> Result<_> {
            Ok((
                Model::load(&env, &paths.lines, OPEN_LINES, gpu, &[1, 3, SIDE, SIDE])?,
                Reader::load(&env, &paths.main, &paths.main_chars, gpu)?,
            ))
        };
        let mut gpu_error = None;
        let mut gpu = want_gpu;
        let (lines, main) = match load(want_gpu) {
            Err(e) if want_gpu => {
                gpu_error = Some(format!("{e:#}"));
                gpu = false;
                load(false)?
            }
            r => r?,
        };
        // small enough for the processor, where it works next to the main one
        let cyrillic = Reader::load(&env, &paths.cyrillic, &paths.cyrillic_chars, false)?;
        Ok(Self { _env: env, gpu, gpu_error, lines, main, cyrillic })
    }

    /// Everything readable in a picture, a block of text per line; empty when there is none.
    pub fn read(&mut self, mut page: Page) -> Result<String> {
        let quads = self.find_lines(&mut page)?;
        let crops: Vec<(Quad, RgbImage)> =
            quads.into_iter().filter_map(|q| Some((q, cut_out(&page.img, &q)?))).collect();
        if crops.is_empty() {
            return Ok(String::new());
        }
        let (gpu, main, cyrillic) = (self.gpu, &mut self.main, &mut self.cyrillic);
        // the second reader follows the first one line by line
        let texts = std::thread::scope(|s| -> Result<Vec<Option<String>>> {
            let (tx, rx) = std::sync::mpsc::channel::<(&RgbImage, (String, f32))>();
            let second = s.spawn(move || {
                rx.into_iter()
                    .map(|(crop, seen)| {
                        // Cyrillic is never taken for these; Latin letters it is taken for, and surely
                        if seen.1 > 0.8 && seen.0.chars().any(likes_core::text::is_wide) {
                            return Ok(kept(seen));
                        }
                        let own = cyrillic.read(line_input(crop, tight(natural(crop))))?;
                        Ok(kept(better(seen, own)))
                    })
                    .collect::<Result<Vec<_>>>()
            });
            for (_, crop) in &crops {
                let seen = main.read(line_input(crop, roomy(natural(crop), gpu)))?;
                if tx.send((crop, seen)).is_err() {
                    break; // it failed: the error is below
                }
            }
            drop(tx);
            second.join().map_err(|_| anyhow!("reading Cyrillic stopped"))?
        })?;
        let lines = crops.into_iter().zip(texts);
        Ok(join(lines.filter_map(|((quad, _), t)| Some(Line { quad, text: t? })).collect()))
    }

    fn find_lines(&mut self, page: &mut Page) -> Result<Vec<Quad>> {
        let mut out = Vec::new();
        for part in parts(page.img.width(), page.img.height()) {
            let view = match page.first.take() {
                Some(v) => v,
                None => View::new(&page.img, &part, page.square)?,
            };
            for mut q in self.lines_in(view)? {
                q.0.iter_mut().for_each(|p| *p = P(p.0 + part.x as f32, p.1 + part.y as f32));
                let [x0, y0, x1, y1] = q.edges();
                // a line on a seam belongs to the part that has more of it
                if part.keeps((x0 + x1) / 2., (y0 + y1) / 2.) {
                    out.push(q);
                }
            }
        }
        Ok(out)
    }

    fn lines_in(&mut self, view: View) -> Result<Vec<Quad>> {
        let View { input, size: (w, h), scale: (kx, ky) } = view;
        let (shape, map) = self.lines.run(&input)?;
        let (w, h) = (w as usize, h as usize);
        let &[1, 1, rows, row] = shape.as_slice() else {
            return Err(anyhow!("unexpected map of lines: {shape:?}"));
        };
        ensure!(rows >= h && row >= w, "the map of lines is too small: {shape:?}");
        // without what the picture was filled up with
        let map = if row == w {
            map
        } else {
            map.chunks_exact(row).take(h).flat_map(|r| &r[..w]).copied().collect()
        };
        let mut quads = boxes(&map, w, h);
        quads.iter_mut().flat_map(|q| &mut q.0).for_each(|p| *p = P(p.0 * kx, p.1 * ky));
        Ok(quads)
    }
}

/// What the main reader saw in a line or what the Cyrillic one did.
fn better(main: (String, f32), cyr: (String, f32)) -> (String, f32) {
    let own = cyrillic_letters(&cyr.0);
    if cyr.1 >= 0.7 && (own >= 2 && cyr.1 >= main.1 - 0.15 || own == 1 && cyr.1 > main.1) {
        cyr
    } else {
        main
    }
}

fn kept((text, sure): (String, f32)) -> Option<String> {
    let text = text.trim();
    worth_keeping(text, sure).then(|| text.to_string())
}

impl Reader {
    fn load(env: &Environment, model: &Path, config: &Path, gpu: bool) -> Result<Self> {
        let config = std::fs::read_to_string(config)
            .with_context(|| format!("read {}", config.display()))?;
        let chars = dictionary(&config)?;
        let first = [1, 3, LINE as usize, WIDTHS[0] as usize];
        Ok(Self { model: Model::load(env, model, OPEN_READER, gpu, &first)?, chars })
    }

    /// The text of a line and how sure the model is of it on average, 0 to 1.
    fn read(&mut self, input: Array4<f32>) -> Result<(String, f32)> {
        let (shape, probs) = self.model.run(&input)?;
        let &[1, _, classes] = shape.as_slice() else {
            return Err(anyhow!("unexpected reading: {shape:?}"));
        };
        ensure!(
            classes == self.chars.len(),
            "the model knows {classes} characters, its list has {}",
            self.chars.len()
        );
        let (mut text, mut sum, mut n, mut last) = (String::new(), 0f32, 0u32, 0usize);
        for step in probs.chunks_exact(classes) {
            let (class, &p) = step
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .context("empty reading")?;
            if class != 0 && class != last {
                text += &self.chars[class];
                sum += p;
                n += 1;
            }
            last = class;
        }
        Ok((text, if n > 0 { sum / n as f32 } else { 0. }))
    }
}

/// The `character_dict` list of a model's inference.yml, with the blank class before it
/// and the space after it.
fn dictionary(yml: &str) -> Result<Vec<String>> {
    let mut out = vec![String::new()];
    let items = yml.lines().skip_while(|l| !l.contains("character_dict:")).skip(1);
    for item in items.map_while(|l| l.strip_prefix("  - ")) {
        let quoted = |q: char| item.len() >= 2 && item.starts_with(q) && item.ends_with(q);
        out.push(if quoted('\'') {
            item[1..item.len() - 1].replace("''", "'")
        } else if quoted('"') {
            unescape(&item[1..item.len() - 1])
        } else {
            item.to_string()
        });
    }
    ensure!(out.len() > 1, "no characters in the model's configuration");
    out.push(" ".into());
    Ok(out)
}

/// A double-quoted YAML text: \\, \" and \uXXXX are all that occurs.
fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some(k @ ('x' | 'u' | 'U')) => {
                let len = match k {
                    'x' => 2,
                    'u' => 4,
                    _ => 8,
                };
                let hex: String = it.by_ref().take(len).collect();
                out.extend(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32));
            }
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some(c) => out.push(c),
            None => {}
        }
    }
    out
}

fn on_white(img: &DynamicImage) -> RgbImage {
    if !img.color().has_alpha() {
        return img.to_rgb8();
    }
    let rgba = img.to_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let p = rgba.get_pixel(x, y).0;
        let a = p[3] as u32;
        Rgb([0, 1, 2].map(|i| ((p[i] as u32 * a + 255 * (255 - a)) / 255) as u8))
    })
}

/// NCHW, blue first, filled up to the given width and height on the right and below.
fn bgr(
    img: &RgbImage,
    (width, height): (u32, u32),
    empty: impl Fn(usize) -> f32,
    norm: impl Fn(usize, f32) -> f32,
) -> Array4<f32> {
    let (width, height) = (width as usize, height as usize);
    let mut a = Array4::<f32>::zeros((1, 3, height, width));
    // indexing the array for every value takes many times longer
    let values = a.as_slice_mut().expect("a new array is in one piece");
    for (c, plane) in values.chunks_exact_mut(width * height).enumerate() {
        plane.fill(empty(c));
        let rows = img.as_raw().chunks_exact(img.width() as usize * 3);
        for (to, from) in plane.chunks_exact_mut(width).zip(rows) {
            for (v, p) in to.iter_mut().zip(from.as_chunks::<3>().0) {
                *v = norm(c, p[2 - c] as f32);
            }
        }
    }
    a
}

/// The same as `imageops::resize` with the triangle filter, many times faster. Counted in
/// 16 bits: with 8 every tenth value is off by one, enough to read some lines differently.
fn resized(img: &RgbImage, width: u32, height: u32) -> Result<RgbImage> {
    use fir::images::{TypedImage, TypedImageRef};
    use fir::pixels::U16x3;
    let wide: Vec<U16x3> = img
        .as_raw()
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| U16x3::new(p.map(|v| v as u16 * 257)))
        .collect();
    let from = TypedImageRef::new(img.width(), img.height(), &wide)?;
    let mut to = TypedImage::<U16x3>::new(width, height);
    let filter = fir::ResizeAlg::Convolution(fir::FilterType::Bilinear);
    fir::Resizer::new().resize_typed(
        &from,
        &mut to,
        &fir::ResizeOptions::new().resize_alg(filter),
    )?;
    let narrow = to.pixels().iter().flat_map(|p| p.0.map(|v| ((v as u32 + 128) / 257) as u8));
    RgbImage::from_raw(width, height, narrow.collect()).context("a resized picture of a wrong size")
}

/// Width of a line brought to the height the readers take.
fn natural(crop: &RgbImage) -> u32 {
    let w = (LINE as f32 * crop.width() as f32 / crop.height() as f32).ceil() as u32;
    w.clamp(1, 3200)
}

/// Width given to the main reader. On the processor it is as small as does no harm.
fn roomy(natural: u32, gpu: bool) -> u32 {
    if gpu {
        let last = WIDTHS[WIDTHS.len() - 1];
        WIDTHS.into_iter().find(|w| *w >= natural).unwrap_or(last)
    } else {
        tight((natural * 5 / 4).clamp(WIDTHS[0], 3200))
    }
}

/// Width given to the Cyrillic reader, which does not need the room.
fn tight(natural: u32) -> u32 {
    natural.max(LINE).next_multiple_of(32)
}

/// A line in `width` pixels: a shorter one is followed by grey, a longer one is squeezed.
fn line_input(crop: &RgbImage, width: u32) -> Array4<f32> {
    let small = image::imageops::resize(crop, natural(crop).min(width), LINE, FilterType::Triangle);
    bgr(&small, (width, LINE), |_| 0., |_, v| (v / 255. - 0.5) / 0.5)
}

/// A piece of a picture looked at on its own.
#[derive(Debug, Clone, Copy)]
struct Part {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    /// Lines with their middle inside belong to this part.
    core: Edges,
}

impl Part {
    fn keeps(&self, x: f32, y: f32) -> bool {
        let [x0, y0, x1, y1] = self.core;
        x >= x0 && x < x1 && y >= y0 && y < y1
    }
}

fn parts(w: u32, h: u32) -> Vec<Part> {
    const ALL: Edges = [f32::MIN, f32::MIN, f32::MAX, f32::MAX];
    let (short, long) = (w.min(h), w.max(h));
    if long as f32 <= LONG_PICTURE * short as f32 {
        return vec![Part { x: 0, y: 0, w, h, core: ALL }];
    }
    // half as long again as wide, sharing a quarter of the width with the next one
    let (size, shared) = (short * 3 / 2, short / 4);
    let n = (long - shared).div_ceil(size - shared).max(1);
    let starts: Vec<u32> =
        (0..n).map(|i| ((long - size) as u64 * i as u64 / (n - 1).max(1) as u64) as u32).collect();
    let seam = |i: usize| (starts[i] + starts[i - 1] + size) as f32 / 2.;
    (0..starts.len())
        .map(|i| {
            let from = if i == 0 { f32::MIN } else { seam(i) };
            let to = if i + 1 == starts.len() { f32::MAX } else { seam(i + 1) };
            if h > w {
                Part { x: 0, y: starts[i], w, h: size, core: [f32::MIN, from, f32::MAX, to] }
            } else {
                Part { x: starts[i], y: 0, w: size, h, core: [from, f32::MIN, to, f32::MAX] }
            }
        })
        .collect()
}

/// Lines on the map of how likely every pixel belongs to one.
fn boxes(map: &[f32], w: usize, h: usize) -> Vec<Quad> {
    let mut seen = vec![false; w * h];
    let mut out = Vec::new();
    let mut stack = Vec::new();
    for start in 0..w * h {
        if seen[start] || map[start] <= PIXEL_MIN {
            continue;
        }
        // the outline of a blob: its leftmost and rightmost pixel in every row
        let mut rows: std::collections::BTreeMap<usize, (usize, usize)> = Default::default();
        seen[start] = true;
        stack.push(start);
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            let r = rows.entry(y).or_insert((x, x));
            *r = (r.0.min(x), r.1.max(x));
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let j = ny * w + nx;
                    if !seen[j] && map[j] > PIXEL_MIN {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        let outline = rows
            .iter()
            .flat_map(|(&y, &(a, b))| [P(a as f32, y as f32), P(b as f32, y as f32)])
            .collect();
        let Some(r) = Rect::around(outline) else { continue };
        if r.half.0.min(r.half.1) * 2. < 3. || r.mean(map, w, h) < BOX_MIN {
            continue;
        }
        out.push(r.grown().corners());
    }
    out
}

/// A rectangle at any angle.
#[derive(Debug, Clone, Copy)]
struct Rect {
    center: P,
    /// Direction of the first side.
    dir: P,
    half: (f32, f32),
}

impl Rect {
    /// The smallest one around the points.
    fn around(points: Vec<P>) -> Option<Rect> {
        let hull = hull(points);
        let mut best: Option<(f32, Rect)> = None;
        for i in 0..hull.len() {
            let (a, b) = (hull[i], hull[(i + 1) % hull.len()]);
            let len = a.to(b);
            if len == 0. {
                continue;
            }
            let dir = P((b.0 - a.0) / len, (b.1 - a.1) / len);
            let (mut u, mut v) = ((f32::MAX, f32::MIN), (f32::MAX, f32::MIN));
            for p in &hull {
                let (pu, pv) = (p.0 * dir.0 + p.1 * dir.1, p.1 * dir.0 - p.0 * dir.1);
                u = (u.0.min(pu), u.1.max(pu));
                v = (v.0.min(pv), v.1.max(pv));
            }
            let area = (u.1 - u.0) * (v.1 - v.0);
            if best.is_none_or(|(a, _)| area < a) {
                let (cu, cv) = ((u.0 + u.1) / 2., (v.0 + v.1) / 2.);
                let center = P(cu * dir.0 - cv * dir.1, cu * dir.1 + cv * dir.0);
                best =
                    Some((area, Rect { center, dir, half: ((u.1 - u.0) / 2., (v.1 - v.0) / 2.) }));
            }
        }
        best.map(|b| b.1)
    }

    fn at(&self, u: f32, v: f32) -> P {
        P(
            self.center.0 + u * self.dir.0 - v * self.dir.1,
            self.center.1 + u * self.dir.1 + v * self.dir.0,
        )
    }

    fn corners(&self) -> Quad {
        let (u, v) = self.half;
        let c = [self.at(-u, -v), self.at(u, -v), self.at(u, v), self.at(-u, v)];
        let first =
            |key: fn(&P) -> f32| *c.iter().min_by(|a, b| key(a).total_cmp(&key(b))).unwrap();
        Quad([
            first(|p| p.0 + p.1),
            first(|p| p.1 - p.0),
            first(|p| -p.0 - p.1),
            first(|p| p.0 - p.1),
        ])
    }

    /// Mean of the map inside.
    fn mean(&self, map: &[f32], w: usize, h: usize) -> f32 {
        let [x0, y0, x1, y1] = self.corners().edges();
        let (mut sum, mut n) = (0f32, 0u32);
        for y in y0.floor().max(0.) as usize..=(y1.ceil() as usize).min(h - 1) {
            for x in x0.floor().max(0.) as usize..=(x1.ceil() as usize).min(w - 1) {
                let (dx, dy) = (x as f32 - self.center.0, y as f32 - self.center.1);
                let (u, v) = (dx * self.dir.0 + dy * self.dir.1, dy * self.dir.0 - dx * self.dir.1);
                if u.abs() <= self.half.0 + 0.5 && v.abs() <= self.half.1 + 0.5 {
                    sum += map[y * w + x];
                    n += 1;
                }
            }
        }
        if n > 0 { sum / n as f32 } else { 0. }
    }

    /// The map shows the middle of a line; the letters reach further out.
    fn grown(mut self) -> Rect {
        let (a, b) = (self.half.0 * 2., self.half.1 * 2.);
        let by = a * b * UNCLIP / (2. * (a + b)).max(1.);
        self.half = (self.half.0 + by, self.half.1 + by);
        self
    }
}

fn hull(mut pts: Vec<P>) -> Vec<P> {
    pts.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    pts.dedup();
    if pts.len() < 3 {
        return pts;
    }
    let turn = |o: P, a: P, b: P| (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0);
    let half = |it: &mut dyn Iterator<Item = P>| {
        let mut out: Vec<P> = Vec::new();
        for p in it {
            while out.len() >= 2 && turn(out[out.len() - 2], out[out.len() - 1], p) <= 0. {
                out.pop();
            }
            out.push(p);
        }
        out.pop();
        out
    };
    let mut out = half(&mut pts.iter().copied());
    out.extend(half(&mut pts.iter().rev().copied()));
    out
}

/// The picture inside the quad, straightened; vertical lines are turned on their side.
fn cut_out(img: &RgbImage, q: &Quad) -> Option<RgbImage> {
    let [tl, tr, br, bl] = q.0;
    let (w, h) = (tl.to(tr).max(bl.to(br)) as u32, tl.to(bl).max(tr.to(br)) as u32);
    if w < 4 || h < 4 {
        return None;
    }
    let (mx, my) = (img.width() as f32 - 1., img.height() as f32 - 1.);
    let sample = |x: u32, y: u32| {
        let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
        let px = (tl.0 + (tr.0 - tl.0) * u + (bl.0 - tl.0) * v).clamp(0., mx);
        let py = (tl.1 + (tr.1 - tl.1) * u + (bl.1 - tl.1) * v).clamp(0., my);
        let (x0, y0) = (px as u32, py as u32);
        let (x1, y1) = ((x0 + 1).min(mx as u32), (y0 + 1).min(my as u32));
        let (fx, fy) = (px - x0 as f32, py - y0 as f32);
        let [a, b, c, d] =
            [(x0, y0), (x1, y0), (x0, y1), (x1, y1)].map(|(x, y)| img.get_pixel(x, y).0);
        Rgb([0, 1, 2].map(|i| {
            let top = a[i] as f32 * (1. - fx) + b[i] as f32 * fx;
            let bottom = c[i] as f32 * (1. - fx) + d[i] as f32 * fx;
            (top * (1. - fy) + bottom * fy).round() as u8
        }))
    };
    Some(if h as f32 >= 1.5 * w as f32 {
        RgbImage::from_fn(h, w, |x, y| sample(w - 1 - y, x))
    } else {
        RgbImage::from_fn(w, h, sample)
    })
}

/// Cyrillic letters that no Latin one looks like; none when the line is mostly Latin.
fn cyrillic_letters(s: &str) -> usize {
    let letters = s.chars().filter(|c| c.is_alphabetic()).count();
    let cyrillic: Vec<char> = s.chars().filter(|c| ('\u{400}'..='\u{52f}').contains(c)).collect();
    if cyrillic.len() * 3 < letters {
        return 0;
    }
    cyrillic.iter().filter(|c| !"АВЕЅЗІЈКМНОРСТУХаеѕзіјорсух".contains(**c)).count()
}

/// The finder takes parts of a drawing for text now and then: those come out short and
/// uncertain.
fn worth_keeping(text: &str, sure: f32) -> bool {
    let wide = text.chars().filter(|c| likes_core::text::is_wide(*c)).count();
    let letters = text.chars().filter(|c| c.is_alphanumeric()).count();
    match letters + wide {
        0 => false,
        1 => sure >= 0.95,
        2 => sure >= 0.85,
        _ => sure >= 0.5,
    }
}

/// Joins lines standing together, then puts the blocks in order.
fn join(lines: Vec<Line>) -> String {
    let edges: Vec<Edges> = lines.iter().map(|l| l.quad.edges()).collect();
    let thick: Vec<f32> = lines.iter().map(|l| l.quad.thickness()).collect();
    let mut parent: Vec<usize> = (0..lines.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for i in 0..lines.len() {
        for j in 0..i {
            let t = thick[i].min(thick[j]);
            if thick[i].max(thick[j]) > 2. * t {
                continue;
            }
            let (a, b) = (edges[i], edges[j]);
            let gap_x = a[0].max(b[0]) - a[2].min(b[2]);
            let gap_y = a[1].max(b[1]) - a[3].min(b[3]);
            if (gap_x < -0.2 * t && gap_y < 0.7 * t) || (gap_x < 0.9 * t && gap_y < -0.5 * t) {
                let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                parent[a] = b;
            }
        }
    }
    let mut groups: std::collections::BTreeMap<usize, Vec<usize>> = Default::default();
    for i in 0..lines.len() {
        groups.entry(root(&mut parent, i)).or_default().push(i);
    }
    let middle = |i: usize| (edges[i][1] + edges[i][3]) / 2.;
    let mut blocks: Vec<(f32, f32, String)> = groups
        .into_values()
        .map(|mut g| {
            let upright =
                |i: &usize| edges[*i][3] - edges[*i][1] > 1.5 * (edges[*i][2] - edges[*i][0]);
            if g.iter().filter(|i| upright(i)).count() * 2 > g.len() {
                // columns, right to left
                g.sort_by(|a, b| edges[*b][2].total_cmp(&edges[*a][2]));
            } else {
                g.sort_by(|a, b| middle(*a).total_cmp(&middle(*b)));
                let mut rows: Vec<Vec<usize>> = Vec::new();
                for i in g {
                    match rows.last_mut() {
                        Some(r) if middle(i) - middle(r[0]) < 0.5 * thick[i] => r.push(i),
                        _ => rows.push(vec![i]),
                    }
                }
                rows.iter_mut()
                    .for_each(|r| r.sort_by(|a, b| edges[*a][0].total_cmp(&edges[*b][0])));
                g = rows.concat();
            }
            let top = g.iter().map(|i| edges[*i][1]).fold(f32::MAX, f32::min);
            let left = g.iter().map(|i| edges[*i][0]).fold(f32::MAX, f32::min);
            let mut text = String::new();
            for i in g {
                let next = &lines[i].text;
                let glued = text.chars().last().is_none_or(likes_core::text::is_wide)
                    && next.chars().next().is_some_and(likes_core::text::is_wide);
                if !text.is_empty() && !glued {
                    text.push(' ');
                }
                text += next;
            }
            (top, left, text)
        })
        .collect();
    blocks.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    blocks.into_iter().map(|b| b.2).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_character_list() {
        let yml = "PostProcess:\n  name: CTCLabelDecode\n  character_dict:\n  - '0'\n  - ''''\n  - a\n  - \"\\u3000\"\n  - \"\\\\\"\nHpi: 1\n  - no\n";
        assert_eq!(dictionary(yml).unwrap(), ["", "0", "'", "a", "\u{3000}", "\\", " "]);
        assert!(dictionary("nothing").is_err());
    }

    fn map(w: usize, h: usize, inside: impl Fn(f32, f32) -> bool) -> Vec<f32> {
        (0..w * h).map(|i| if inside((i % w) as f32, (i / w) as f32) { 0.9 } else { 0. }).collect()
    }

    #[test]
    fn finds_straight_and_tilted_lines() {
        let m = map(200, 100, |x, y| (20. ..=120.).contains(&x) && (30. ..=40.).contains(&y));
        let q = boxes(&m, 200, 100);
        assert_eq!(q.len(), 1);
        // 100 × 10 grows by 100·10·1.4 / 220 on every side
        let [x0, y0, x1, y1] = q[0].edges();
        for (got, want) in [(x0, 13.64), (y0, 23.64), (x1, 126.36), (y1, 46.36)] {
            assert!((got - want).abs() < 0.1, "{got} {want}");
        }
        let tilted = map(200, 200, |x, y| {
            ((y - x) / 2f32.sqrt()).abs() < 6. && (100. ..=220.).contains(&(x + y))
        });
        let q = boxes(&tilted, 200, 200);
        assert_eq!(q.len(), 1);
        assert!(q[0].thickness() < 35., "{}", q[0].thickness());
        // a dot is not a line
        assert!(boxes(&map(50, 50, |x, y| x == 5. && y == 5.), 50, 50).is_empty());
    }

    #[test]
    fn resizes_like_the_image_crate() {
        let img = RgbImage::from_fn(317, 203, |x, y| {
            Rgb([(x * 7 + y * 3) as u8, (x * y / 5) as u8, (x ^ y) as u8])
        });
        for (w, h) in [(160, 96), (640, 416)] {
            let want = image::imageops::resize(&img, w, h, FilterType::Triangle);
            let got = resized(&img, w, h).unwrap();
            let off: Vec<u8> = want.iter().zip(got.iter()).map(|(a, b)| a.abs_diff(*b)).collect();
            assert!(off.iter().all(|d| *d <= 1));
            assert!(off.iter().filter(|d| **d > 0).count() * 100 < off.len(), "{w}x{h}");
        }
    }

    #[test]
    fn gives_the_models_blue_first() {
        let img = RgbImage::from_fn(2, 2, |x, y| Rgb([1, 2, (10 * y + x) as u8]));
        let a = bgr(&img, (3, 3), |c| -(c as f32), |c, v| v + 100. * c as f32);
        assert_eq!(a.shape(), [1, 3, 3, 3]);
        let v: Vec<f32> = a.iter().copied().collect();
        assert_eq!(v[..9], [0., 1., 0., 10., 11., 0., 0., 0., 0.]);
        assert_eq!(v[9..18], [102., 102., -1., 102., 102., -1., -1., -1., -1.]);
        assert_eq!(v[18..], [201., 201., -2., 201., 201., -2., -2., -2., -2.]);
    }

    #[test]
    fn lines_get_room_to_the_right() {
        assert_eq!([1, 224, 225, 2000, 3200].map(|w| roomy(w, true)), [224, 224, 320, 2048, 2048]);
        assert_eq!([1, 224, 400, 3200].map(|w| roomy(w, false)), [224, 288, 512, 3200]);
        assert_eq!([1, 49, 3200].map(tight), [64, 64, 3200]);
        let long = RgbImage::new(4800, 48);
        assert_eq!(line_input(&long, 2048).shape(), [1, 3, 48, 2048]);
    }

    #[test]
    fn cyrillic_is_taken_when_it_is_surely_there() {
        let (main, cyr) = (("IIpuBeT".to_string(), 0.8), ("Привет".to_string(), 0.95));
        assert_eq!(better(main, cyr).0, "Привет");
        let (main, cyr) = (("COCA".to_string(), 0.9), ("СОСА".to_string(), 0.95));
        assert_eq!(better(main, cyr).0, "COCA");
    }

    #[test]
    fn long_pictures_are_read_in_parts() {
        assert_eq!(parts(1000, 2000).len(), 1);
        for (w, h) in [(800, 8504), (1080, 2340), (800, 1601), (5000, 700)] {
            let p = parts(w, h);
            assert!(p.len() > 1);
            assert!(p.iter().all(|p| p.x + p.w <= w && p.y + p.h <= h));
            for v in 0..w.max(h) {
                let (x, y) = if h > w { (1., v as f32) } else { (v as f32, 1.) };
                let own: Vec<_> = p.iter().filter(|p| p.keeps(x, y)).collect();
                assert_eq!(own.len(), 1, "{v}");
                assert!(
                    x >= own[0].x as f32
                        && x < (own[0].x + own[0].w) as f32
                        && y >= own[0].y as f32
                        && y < (own[0].y + own[0].h) as f32
                );
            }
        }
    }

    #[test]
    fn vertical_lines_are_turned() {
        // the top half is white: it has to end up on the left
        let img =
            RgbImage::from_fn(20, 60, |_, y| if y < 30 { Rgb([255; 3]) } else { Rgb([0; 3]) });
        let q = Quad([P(5., 5.), P(15., 5.), P(15., 55.), P(5., 55.)]);
        let c = cut_out(&img, &q).unwrap();
        assert_eq!(c.dimensions(), (50, 10));
        assert_eq!((c.get_pixel(2, 5)[0], c.get_pixel(47, 5)[0]), (255, 0));
    }

    fn line(x0: f32, y0: f32, x1: f32, y1: f32, text: &str) -> Line {
        Line { quad: Quad([P(x0, y0), P(x1, y0), P(x1, y1), P(x0, y1)]), text: text.into() }
    }

    #[test]
    fn joins_bubbles_in_reading_order() {
        let lines = vec![
            line(500., 300., 700., 320., "over there"),
            line(110., 122., 260., 142., "let's go"),
            line(100., 100., 280., 120., "SO HUNGRY"),
            line(400., 10., 420., 110., "いた"),
            line(425., 10., 445., 110., "お腹す"),
        ];
        assert_eq!(join(lines), "お腹すいた\nSO HUNGRY let's go\nover there");
    }

    #[test]
    fn keeps_text_and_drops_noise() {
        assert!(worth_keeping("hungry", 0.6));
        assert!(!worth_keeping("hungry", 0.4));
        assert!(!worth_keeping("o", 0.8));
        assert!(!worth_keeping("...!?", 0.99));
        assert_eq!(cyrillic_letters("Привет"), 4);
        assert_eq!(cyrillic_letters("ТОСТ И СОК"), 1);
        assert_eq!(cyrillic_letters("Hello мир"), 2);
        assert_eq!(cyrillic_letters("СОСА"), 0);
        assert_eq!(cyrillic_letters("good morning Иди"), 0);
    }
}

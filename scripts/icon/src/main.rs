//! Draws the application icon files from crates/gui/assets/app/*.svg. The results
//! are committed; run it again only after the drawing changes:
//!
//!   cargo run --manifest-path scripts/icon/Cargo.toml --target-dir target/icon

use std::path::Path;

use resvg::{tiny_skia, usvg};

fn draw(svg: &str, size: u32) -> tiny_skia::Pixmap {
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).expect("valid svg");
    let mut map = tiny_skia::Pixmap::new(size, size).expect("size");
    let k = size as f32 / tree.size().width();
    resvg::render(&tree, tiny_skia::Transform::from_scale(k, k), &mut map.as_mut());
    map
}

fn rgba(map: &tiny_skia::Pixmap) -> Vec<u8> {
    map.pixels()
        .iter()
        .map(|p| p.demultiply())
        .flat_map(|c| [c.red(), c.green(), c.blue(), c.alpha()])
        .collect()
}

/// An .ico entry: PNG for 256, otherwise a 32-bit bitmap, which every reader understands.
fn ico_entry(map: &tiny_skia::Pixmap) -> Vec<u8> {
    let n = map.width();
    if n >= 256 {
        return map.encode_png().expect("png");
    }
    let mut out = Vec::new();
    out.extend(40u32.to_le_bytes());
    out.extend(n.to_le_bytes());
    out.extend((n * 2).to_le_bytes()); // colour rows, then the mask
    out.extend(1u16.to_le_bytes());
    out.extend(32u16.to_le_bytes());
    out.extend([0u8; 24]);
    for row in rgba(map).chunks_exact(n as usize * 4).rev() {
        out.extend(row.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]));
    }
    // the mask is unused with an alpha channel; rows are padded to 4 bytes
    out.resize(out.len() + (n.div_ceil(32) * 4 * n) as usize, 0);
    out
}

fn ico(entries: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend([0u16, 1, entries.len() as u16].iter().flat_map(|v| v.to_le_bytes()));
    let mut at = 6 + 16 * entries.len();
    for (n, data) in entries {
        let side = if *n >= 256 { 0 } else { *n as u8 };
        out.extend([side, side, 0, 0, 1, 0, 32, 0]);
        out.extend((data.len() as u32).to_le_bytes());
        out.extend((at as u32).to_le_bytes());
        at += data.len();
    }
    out.extend(entries.iter().flat_map(|(_, d)| d));
    out
}

fn main() -> std::io::Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let app = root.join("crates/gui/assets/app");
    let big = std::fs::read_to_string(app.join("icon.svg"))?;
    // simpler shapes for sizes up to 32
    let small = std::fs::read_to_string(app.join("icon-small.svg"))?;
    let at = |n: u32| draw(if n <= 32 { &small } else { &big }, n);

    let entries: Vec<_> =
        [16, 20, 24, 32, 40, 48, 64, 128, 256].map(|n| (n, ico_entry(&at(n)))).into();
    std::fs::write(app.join("icon.ico"), ico(&entries))?;
    // the Linux tray and login window take raw pixels
    std::fs::write(app.join("icon-32.rgba"), rgba(&at(32)))?;
    std::fs::write(
        root.join("packaging/linux/likes-sync.png"),
        at(256).encode_png().expect("png"),
    )?;
    // phones round the corners themselves, so theirs is a full square
    let tile = r#"x="8" y="8" width="240" height="240" rx="56""#;
    assert!(big.contains(tile), "the tile changed: update the phone icon too");
    let square = big.replace(tile, r#"width="256" height="256""#);
    let web = root.join("crates/web/static/login");
    std::fs::write(web.join("icon-180.png"), draw(&square, 180).encode_png().expect("png"))?;
    std::fs::write(web.join("icon.svg"), small)
}

//! cargo run -p likes-core --example xmp_check -- <in> <out> <keyword>...
//! Writes keywords into a copy of an image and checks it still decodes.

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let (src, dst) = (args.next().unwrap(), args.next().unwrap());
    let kw: Vec<String> = args.collect();
    let mut bytes = std::fs::read(&src)?;
    // "<in> <out.webp>": convert first (the library holds no WebP yet)
    if dst.ends_with(".webp") && !src.ends_with(".webp") {
        let mut buf = std::io::Cursor::new(Vec::new());
        image::load_from_memory(&bytes)?.write_to(&mut buf, image::ImageFormat::WebP)?;
        bytes = buf.into_inner();
    }
    let out = likes_core::xmp::embed(&bytes, &kw)
        .ok_or_else(|| anyhow::anyhow!("format not supported"))?;
    let again = likes_core::xmp::embed(&out, &kw).unwrap();
    assert_eq!(out, again, "second write must not change the file");
    let a = image::load_from_memory(&bytes)?;
    let b = image::load_from_memory(&out)?;
    assert_eq!(a.to_rgba8().as_raw(), b.to_rgba8().as_raw(), "pixels changed");
    std::fs::write(&dst, &out)?;
    println!(
        "{dst}: {} -> {} bytes, keywords {:?}",
        bytes.len(),
        out.len(),
        likes_core::xmp::read_keywords(&out)
    );
    Ok(())
}

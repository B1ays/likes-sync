//! Writes keywords (dc:subject) into JPEG, PNG and WebP files as an XMP packet,
//! so Windows Explorer shows them as "Tags" and finds files by them.
//! An existing XMP packet is replaced, never duplicated; pixel data is untouched.

const XMP_NS_JPEG: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const XMP_EXT_JPEG: &[u8] = b"http://ns.adobe.com/xmp/extension/\0";
const PNG_KEYWORD: &[u8] = b"XML:com.adobe.xmp";

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if (c as u32) < 0x20 && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

/// The XMP packet with the keywords as an unordered dc:subject bag.
pub fn packet(keywords: &[String]) -> String {
    let items: String =
        keywords.iter().map(|k| format!("<rdf:li>{}</rdf:li>", escape(k))).collect();
    format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
<rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\
<dc:subject><rdf:Bag>{items}</rdf:Bag></dc:subject></rdf:Description></rdf:RDF></x:xmpmeta>\
<?xpacket end=\"w\"?>"
    )
}

/// Returns the file with the keywords embedded, or None for formats without XMP
/// support here (GIF, BMP) or files that don't parse.
pub fn embed(bytes: &[u8], keywords: &[String]) -> Option<Vec<u8>> {
    let xmp = packet(keywords);
    match bytes {
        [0xFF, 0xD8, ..] => jpeg(bytes, xmp.as_bytes()),
        [0x89, b'P', b'N', b'G', ..] => png(bytes, xmp.as_bytes()),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => {
            webp(bytes, xmp.as_bytes())
        }
        _ => None,
    }
}

fn jpeg(b: &[u8], xmp: &[u8]) -> Option<Vec<u8>> {
    let payload_len = XMP_NS_JPEG.len() + xmp.len();
    if payload_len + 2 > 0xFFFF {
        return None;
    }
    let mut out = Vec::with_capacity(b.len() + payload_len + 4);
    out.extend_from_slice(&b[..2]);
    let mut pos = 2;
    let mut inserted = false;
    let insert = |out: &mut Vec<u8>| {
        out.extend_from_slice(&[0xFF, 0xE1]);
        out.extend_from_slice(&((payload_len + 2) as u16).to_be_bytes());
        out.extend_from_slice(XMP_NS_JPEG);
        out.extend_from_slice(xmp);
    };
    loop {
        if pos + 4 > b.len() || b[pos] != 0xFF {
            return None;
        }
        let marker = b[pos + 1];
        if marker == 0xFF {
            pos += 1; // fill byte
            continue;
        }
        // start of scan: the rest is entropy-coded data, copied as is
        if marker == 0xDA {
            if !inserted {
                insert(&mut out);
            }
            out.extend_from_slice(&b[pos..]);
            return Some(out);
        }
        let len = u16::from_be_bytes([b[pos + 2], b[pos + 3]]) as usize;
        let end = pos + 2 + len;
        if len < 2 || end > b.len() {
            return None;
        }
        let data = &b[pos + 4..end];
        let is_app0_or_exif = marker == 0xE0 || (marker == 0xE1 && data.starts_with(b"Exif\0"));
        let is_xmp =
            marker == 0xE1 && (data.starts_with(XMP_NS_JPEG) || data.starts_with(XMP_EXT_JPEG));
        if !inserted && !is_app0_or_exif && !is_xmp {
            insert(&mut out);
            inserted = true;
        }
        if !is_xmp {
            out.extend_from_slice(&b[pos..end]);
        }
        pos = end;
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn png(b: &[u8], xmp: &[u8]) -> Option<Vec<u8>> {
    let mut chunk = Vec::with_capacity(xmp.len() + 40);
    chunk.extend_from_slice(PNG_KEYWORD);
    chunk.extend_from_slice(&[0, 0, 0, 0, 0]); // keyword end, no compression, method, empty language, empty translation
    chunk.extend_from_slice(xmp);
    let mut out = Vec::with_capacity(b.len() + chunk.len() + 12);
    out.extend_from_slice(&b[..8]);
    let mut pos = 8;
    while pos + 12 <= b.len() {
        let len = u32::from_be_bytes(b[pos..pos + 4].try_into().ok()?) as usize;
        let end = pos + 12 + len;
        if end > b.len() {
            return None;
        }
        let kind = &b[pos + 4..pos + 8];
        let data = &b[pos + 8..pos + 8 + len];
        let is_xmp = kind == b"iTXt"
            && data.starts_with(PNG_KEYWORD)
            && data.get(PNG_KEYWORD.len()) == Some(&0);
        if !is_xmp {
            out.extend_from_slice(&b[pos..end]);
        }
        if kind == b"IHDR" {
            out.extend_from_slice(&(chunk.len() as u32).to_be_bytes());
            let start = out.len();
            out.extend_from_slice(b"iTXt");
            out.extend_from_slice(&chunk);
            let crc = crc32(&out[start..]);
            out.extend_from_slice(&crc.to_be_bytes());
        }
        if kind == b"IEND" {
            return Some(out);
        }
        pos = end;
    }
    None
}

/// Canvas size and alpha of a simple (VP8 / VP8L) WebP, for the VP8X header.
fn webp_canvas(kind: &[u8], data: &[u8]) -> Option<(u32, u32, bool)> {
    match kind {
        b"VP8 " if data.len() >= 10 && data[3..6] == [0x9D, 0x01, 0x2A] => {
            let w = u16::from_le_bytes([data[6], data[7]]) as u32 & 0x3FFF;
            let h = u16::from_le_bytes([data[8], data[9]]) as u32 & 0x3FFF;
            Some((w, h, false))
        }
        b"VP8L" if data.len() >= 5 && data[0] == 0x2F => {
            let bits = u32::from_le_bytes([data[1], data[2], data[3], data[4]]);
            Some(((bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1, (bits >> 28) & 1 == 1))
        }
        _ => None,
    }
}

fn webp(b: &[u8], xmp: &[u8]) -> Option<Vec<u8>> {
    let mut chunks: Vec<(&[u8], &[u8])> = Vec::new();
    let mut pos = 12;
    while pos + 8 <= b.len() {
        let kind = &b[pos..pos + 4];
        let len = u32::from_le_bytes(b[pos + 4..pos + 8].try_into().ok()?) as usize;
        let end = pos + 8 + len;
        if end > b.len() {
            return None;
        }
        chunks.push((kind, &b[pos + 8..end]));
        pos = end + (len & 1);
    }
    let first = *chunks.first()?;
    let mut vp8x: [u8; 10];
    let rest: Vec<(&[u8], &[u8])>;
    if first.0 == b"VP8X" && first.1.len() >= 10 {
        vp8x = first.1[..10].try_into().ok()?;
        rest = chunks[1..].iter().copied().filter(|(k, _)| *k != b"XMP ").collect();
    } else {
        let (w, h, alpha) = webp_canvas(first.0, first.1)?;
        vp8x = [0; 10];
        if alpha {
            vp8x[0] |= 0x10;
        }
        vp8x[4..7].copy_from_slice(&(w - 1).to_le_bytes()[..3]);
        vp8x[7..10].copy_from_slice(&(h - 1).to_le_bytes()[..3]);
        rest = chunks.iter().copied().filter(|(k, _)| *k != b"XMP ").collect();
    }
    vp8x[0] |= 0x04; // XMP present
    let mut body = Vec::with_capacity(b.len() + xmp.len() + 32);
    body.extend_from_slice(b"WEBP");
    let mut push = |kind: &[u8], data: &[u8]| {
        body.extend_from_slice(kind);
        body.extend_from_slice(&(data.len() as u32).to_le_bytes());
        body.extend_from_slice(data);
        if data.len() & 1 == 1 {
            body.push(0);
        }
    };
    push(b"VP8X", &vp8x);
    for (k, data) in rest {
        push(k, data);
    }
    push(b"XMP ", xmp);
    let mut out = Vec::with_capacity(body.len() + 8);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    Some(out)
}

/// Keywords found in a file's XMP packet (for tests and diagnostics).
pub fn read_keywords(bytes: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(bytes);
    let Some(start) = text.find("<dc:subject>") else { return Vec::new() };
    let Some(end) = text[start..].find("</dc:subject>") else { return Vec::new() };
    text[start..start + end]
        .split("<rdf:li>")
        .skip(1)
        .filter_map(|s| s.split("</rdf:li>").next())
        .map(|s| {
            s.replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&amp;", "&")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kw() -> Vec<String> {
        vec!["White Rabbit".into(), "Looking Glass".into(), "rain & <umbrella>".into()]
    }

    #[test]
    fn jpeg_replaces_existing_packet() {
        // SOI, APP0 (JFIF), DQT stub, SOS + data, EOI
        let mut f = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x07, b'J', b'F', b'I', b'F', 0];
        f.extend_from_slice(&[0xFF, 0xDB, 0x00, 0x03, 0x00]);
        f.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x02, 1, 2, 3, 0xFF, 0xD9]);
        let once = embed(&f, &kw()).unwrap();
        let twice = embed(&once, &["other".to_string()]).unwrap();
        assert_eq!(read_keywords(&once), kw());
        assert_eq!(read_keywords(&twice), ["other"]);
        assert_eq!(String::from_utf8_lossy(&twice).matches("x:xmpmeta xmlns").count(), 1);
        // XMP goes after APP0 and before the tables; scan data untouched
        assert_eq!(&twice[2..4], &[0xFF, 0xE0]);
        assert!(twice.ends_with(&[0xFF, 0xDA, 0x00, 0x02, 1, 2, 3, 0xFF, 0xD9]));
    }

    #[test]
    fn png_and_webp_decode_after_embedding() {
        let img = image::RgbaImage::from_pixel(3, 2, image::Rgba([10, 20, 30, 128]));
        for fmt in [image::ImageFormat::Png, image::ImageFormat::WebP, image::ImageFormat::Jpeg] {
            let mut buf = std::io::Cursor::new(Vec::new());
            if fmt == image::ImageFormat::Jpeg {
                image::DynamicImage::ImageRgba8(img.clone())
                    .to_rgb8()
                    .write_to(&mut buf, fmt)
                    .unwrap();
            } else {
                img.write_to(&mut buf, fmt).unwrap();
            }
            let src = buf.into_inner();
            let out = embed(&embed(&src, &kw()).unwrap(), &kw()).unwrap();
            assert_eq!(read_keywords(&out), kw(), "{fmt:?}");
            assert_eq!(String::from_utf8_lossy(&out).matches("<dc:subject>").count(), 1, "{fmt:?}");
            let decoded = image::load_from_memory(&out).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (3, 2), "{fmt:?}");
        }
        assert!(embed(b"GIF89a....", &kw()).is_none());
    }
}

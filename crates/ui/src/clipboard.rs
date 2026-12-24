//! Copies pictures to the Windows clipboard.
//!
//! GPUI puts only a "PNG" entry there, which many programs do not read. This
//! offers the picture as PNG (keeps transparency) and as a bitmap (understood
//! everywhere), and the file itself for Explorer and messengers.

use likes_core::t;
use std::sync::atomic::{AtomicU64, Ordering};

/// Bumped by every copy: a big picture that is still being prepared must not
/// replace what was copied after it.
static LATEST: AtomicU64 = AtomicU64::new(0);

pub fn next() -> u64 {
    LATEST.fetch_add(1, Ordering::SeqCst) + 1
}

#[cfg(not(windows))]
pub fn copy_picture(_: &str, _: u64) -> Result<(), String> {
    Err(t!(error.copy_unsupported).into())
}

/// Slow for big pictures: call it in the background.
#[cfg(windows)]
pub fn copy_picture(path: &str, ticket: u64) -> Result<(), String> {
    let path = std::path::Path::new(path);
    if !path.is_file() {
        return Err(t!(error.file_missing).into());
    }
    // a file that cannot be decoded is still copied as a file
    let picture = likes_core::preview::decode(path).and_then(|img| {
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)?;
        Ok((png, dib(&img.to_rgba8())))
    });
    if let Err(e) = &picture {
        tracing::warn!("copy: picture not decoded: {e:#}");
    }
    if ticket != LATEST.load(Ordering::SeqCst) {
        return Ok(());
    }
    windows_clipboard::write(picture.ok(), &drop_files(path)).map_err(|e| {
        tracing::warn!("copy: {e}");
        t!(error.clipboard_busy).into()
    })
}

/// CF_DIB: a 24-bit bitmap, bottom row first. Bitmaps have no transparency that
/// programs agree on, so see-through parts become white.
#[cfg(any(windows, test))]
fn dib(img: &image::RgbaImage) -> Vec<u8> {
    let (w, h) = img.dimensions();
    let stride = (w as usize * 3).next_multiple_of(4);
    let size = stride * h as usize;
    let mut out = Vec::with_capacity(40 + size);
    out.extend(40u32.to_le_bytes());
    out.extend((w as i32).to_le_bytes());
    out.extend((h as i32).to_le_bytes());
    out.extend(1u16.to_le_bytes()); // planes
    out.extend(24u16.to_le_bytes()); // bits per pixel
    out.extend(0u32.to_le_bytes()); // not compressed
    out.extend((size as u32).to_le_bytes());
    out.extend([0; 16]); // resolution and palette: not set
    for row in img.rows().rev() {
        let start = out.len();
        for px in row {
            let [r, g, b, a] = px.0.map(u32::from);
            let on_white = |c: u32| ((c * a + 255 * (255 - a) + 127) / 255) as u8;
            out.extend([on_white(b), on_white(g), on_white(r)]);
        }
        out.resize(start + stride, 0);
    }
    out
}

/// CF_HDROP: a DROPFILES header, then the path in UTF-16 and two zeros.
#[cfg(windows)]
fn drop_files(path: &std::path::Path) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt as _;
    let mut out = Vec::new();
    out.extend(20u32.to_le_bytes()); // where the path starts
    out.extend([0; 12]); // drop point, not used
    out.extend(1u32.to_le_bytes()); // UTF-16
    let path = path.to_string_lossy().replace('/', "\\");
    let path = path.strip_prefix(r"\\?\").unwrap_or(&path);
    for unit in std::ffi::OsStr::new(path).encode_wide().chain([0, 0]) {
        out.extend(unit.to_le_bytes());
    }
    out
}

#[cfg(windows)]
mod windows_clipboard {
    use std::time::Duration;

    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows::core::{Result, w};

    const CF_DIB: u32 = 8;
    const CF_HDROP: u32 = 15;
    const DROPEFFECT_COPY: u32 = 1;

    struct Open;

    impl Open {
        /// Other programs hold the clipboard for moments at a time.
        fn new() -> Result<Self> {
            let mut tries = 0;
            loop {
                // SAFETY: no window is passed; closed again in Drop.
                match unsafe { OpenClipboard(None) } {
                    Ok(()) => return Ok(Self),
                    Err(e) if tries >= 20 => return Err(e),
                    Err(_) => std::thread::sleep(Duration::from_millis(25)),
                }
                tries += 1;
            }
        }
    }

    impl Drop for Open {
        fn drop(&mut self) {
            // SAFETY: this thread opened the clipboard.
            let _ = unsafe { CloseClipboard() };
        }
    }

    fn put(format: u32, data: &[u8]) -> Result<()> {
        // SAFETY: the block is as long as `data`; Windows owns it once
        // SetClipboardData succeeds, otherwise it is freed here.
        unsafe {
            let block = GlobalAlloc(GMEM_MOVEABLE, data.len())?;
            let to = GlobalLock(block);
            if to.is_null() {
                let e = windows::core::Error::from_thread();
                let _ = GlobalFree(Some(block));
                return Err(e);
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), to.cast(), data.len());
            let _ = GlobalUnlock(block);
            if let Err(e) = SetClipboardData(format, Some(HANDLE(block.0))) {
                let _ = GlobalFree(Some(block));
                return Err(e);
            }
        }
        Ok(())
    }

    /// Programs take the first entry they understand, so the picture goes first.
    pub fn write(picture: Option<(Vec<u8>, Vec<u8>)>, files: &[u8]) -> Result<()> {
        // SAFETY: the names are constant zero-terminated strings.
        let (png_format, effect) = unsafe {
            (
                RegisterClipboardFormatW(w!("PNG")),
                RegisterClipboardFormatW(w!("Preferred DropEffect")),
            )
        };
        let _open = Open::new()?;
        // SAFETY: the clipboard is open on this thread.
        unsafe { EmptyClipboard()? };
        if let Some((png, dib)) = picture {
            put(png_format, &png)?;
            put(CF_DIB, &dib)?;
        }
        put(CF_HDROP, files)?;
        // pasting in Explorer copies the file and never moves it
        put(effect, &DROPEFFECT_COPY.to_le_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitmap_is_bottom_up_bgr_with_padded_rows() {
        let mut img = image::RgbaImage::new(1, 2);
        img.put_pixel(0, 0, image::Rgba([10, 20, 30, 255]));
        img.put_pixel(0, 1, image::Rgba([1, 2, 3, 0]));
        let d = dib(&img);
        assert_eq!(d.len(), 40 + 8);
        assert_eq!(&d[40..], [255, 255, 255, 0, 30, 20, 10, 0]);
    }

    /// Replaces what is on the clipboard: run by hand with COPY_TEST_FILE set.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn copies_a_real_file() {
        copy_picture(&std::env::var("COPY_TEST_FILE").unwrap(), next()).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn dropped_path_has_backslashes_and_ends_with_two_zeros() {
        let d = drop_files(std::path::Path::new("C:/a/б.png"));
        let text: Vec<u16> = d[20..].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        assert_eq!(String::from_utf16(&text).unwrap(), "C:\\a\\б.png\0\0");
    }
}

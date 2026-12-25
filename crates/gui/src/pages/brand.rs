//! Draws a service's badge and sign from its [`likes_core::service::Look`].

use gpui_kit::*;
use likes_core::model::Platform;
use likes_core::service::Look;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

/// The logo as a vector image, made once: the renderer caches it by identity.
fn logo(look: &Look) -> Arc<Image> {
    thread_local! {
        static LOGOS: RefCell<HashMap<*const u8, Arc<Image>>> = RefCell::default();
    }
    LOGOS.with_borrow_mut(|logos| {
        // large, so the raster stays sharp when scaled down
        let new = || image(look.logo, 256., None);
        // by the bytes, not the service: a new version of a plugin may have another logo
        logos.entry(look.logo.as_ptr()).or_insert_with(new).clone()
    })
}

fn image(logo: &[u8], size: f32, color: Option<u32>) -> Arc<Image> {
    let svg = redrawn(logo, size, color).map_or_else(|| logo.to_vec(), String::into_bytes);
    Arc::new(Image::from_bytes(ImageFormat::Svg, svg))
}

/// The logo at this size and, if asked, with its whole shape in one color, whatever size
/// and colors the file names: it goes inside another SVG. None if it is not an SVG.
fn redrawn(logo: &[u8], size: f32, color: Option<u32>) -> Option<String> {
    let text = std::str::from_utf8(logo).ok()?;
    let doc = roxmltree::Document::parse(text).ok()?;
    let root = doc.root_element();
    let mut inner = text[root.range()].to_owned();
    let own = ["width", "height"].map(|name| root.attribute_node(name));
    // from the end, so that the earlier range stays right
    let mut cuts: Vec<_> = own.iter().flatten().map(|a| a.range()).collect();
    cuts.sort_by_key(|r| std::cmp::Reverse(r.start));
    for cut in cuts {
        inner.replace_range(cut.start - root.range().start..cut.end - root.range().start, "");
    }
    if let ([Some(w), Some(h)], false) = (own, root.has_attribute("viewBox")) {
        let number = |a: roxmltree::Attribute| a.value().trim_end_matches("px").parse::<f32>().ok();
        let view = format!(" viewBox=\"0 0 {} {}\"", number(w)?, number(h)?);
        let name = inner.find(|c: char| c.is_whitespace() || c == '>' || c == '/')?;
        inner.insert_str(name, &view);
    }
    let (filter, group) = match color {
        Some(color) => (
            format!(
                "<filter id=\"likes-sign\" filterUnits=\"userSpaceOnUse\" x=\"0\" y=\"0\" \
                 width=\"{size}\" height=\"{size}\" color-interpolation-filters=\"sRGB\">\
                 <feFlood flood-color=\"#{color:06x}\"/>\
                 <feComposite in2=\"SourceAlpha\" operator=\"in\"/></filter>"
            ),
            "<g filter=\"url(#likes-sign)\">",
        ),
        None => (String::new(), "<g>"),
    };
    Some(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{size}\" height=\"{size}\" \
         viewBox=\"0 0 {size} {size}\">{filter}{group}{inner}</g></svg>"
    ))
}

/// The logo in one quiet color, for the cards of the library.
pub fn sign(pl: Platform, color: Hsla) -> Img {
    thread_local! {
        static SIGNS: RefCell<HashMap<(*const u8, u32), Arc<Image>>> = RefCell::default();
    }
    let look = &pl.service().look;
    let size = look.sign;
    let color = u32::from(Rgba::from(color)) >> 8;
    let image = SIGNS.with_borrow_mut(|signs| {
        // drawn at its own size: a large image scaled down this much gets ragged
        let new = || image(look.logo, size, Some(color));
        signs.entry((look.logo.as_ptr(), color)).or_insert_with(new).clone()
    });
    img(image).size(px(size)).flex_none()
}

/// The service's logo on its color.
pub fn badge(pl: Platform, size: f32) -> Div {
    badge_of(&pl.service().look, size)
}

pub fn badge_of(look: &Look, size: f32) -> Div {
    div()
        .size(px(size))
        .flex_none()
        .rounded(px(10.))
        .bg(rgb(look.color))
        .border_1()
        .border_color(hsla(0., 0., 1., 0.12))
        .flex()
        .items_center()
        .justify_center()
        .child(img(logo(look)).size(px(size * look.scale)).flex_none())
}

#[cfg(test)]
mod tests {
    // not all of gpui_kit: its `test` would stand in for the standard one
    use super::image;
    use gpui_kit::TestAppContext;
    use likes_core::model::Platform;

    /// The width, and the pixels as [blue, green, red, alpha].
    fn drawn(
        cx: &TestAppContext,
        logo: &str,
        size: f32,
        color: Option<u32>,
    ) -> (i32, Vec<[u8; 4]>) {
        let image = image(logo.as_bytes(), size, color);
        let frame = cx.read(|cx| image.to_image_data(cx.svg_renderer())).unwrap();
        let pixels = frame.as_bytes(0).unwrap().as_chunks::<4>().0.iter();
        (frame.size(0).width.0, pixels.copied().collect())
    }

    #[gpui_kit::test]
    fn a_logo_draws_the_same_however_it_is_written(cx: &mut TestAppContext) {
        const SHAPE: &str = r#"d="M4 4h16v8H4z"/></svg>"#;
        let plain = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="256" height="256"><path fill="#fff" {SHAPE}"##
        );
        let others = [
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="white" "#,
            r##"<!-- <svg> --><svg height="24px" xmlns="http://www.w3.org/2000/svg" width="24px"><path fill="#FFFFFF" "##,
            r#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" width="1em" viewBox="0 0 24 24"><path style="fill:rgb(255,255,255)" "#,
        ];
        for (size, color) in [(256., None), (12., Some(0x336699))] {
            let (width, pixels) = drawn(cx, &plain, size, color);
            assert_eq!(width, size as i32 * 2);
            let [r, g, b] = color.map_or([255; 3], |_| [0x33, 0x66, 0x99]);
            assert!(pixels.contains(&[b, g, r, 255]) && pixels.contains(&[0; 4]));
            for other in others {
                assert!(
                    drawn(cx, &format!("{other}{SHAPE}"), size, color) == (width, pixels.clone()),
                    "{other}"
                );
            }
        }
    }

    #[gpui_kit::test]
    fn every_sign_takes_the_color(cx: &mut TestAppContext) {
        let example = include_str!("../../../../plugins/example/logo.svg");
        let built_in = Platform::all().map(|p| std::str::from_utf8(p.service().look.logo).unwrap());
        for logo in built_in.chain([example]) {
            let (_, pixels) = drawn(cx, logo, 12., Some(0x336699));
            let solid: Vec<_> = pixels.iter().filter(|p| p[3] == 255).collect();
            assert!(
                !solid.is_empty() && solid.iter().all(|p| p[..3] == [0x99, 0x66, 0x33]),
                "{logo}"
            );
        }
    }
}

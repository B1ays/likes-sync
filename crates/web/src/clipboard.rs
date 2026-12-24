//! The browser's clipboard. Pictures need a secure page (HTTPS or this computer);
//! text also works on a plain HTTP page in the home network.

use js_sys::{Array, Function, Object, Promise, Reflect};
use likes_core::i18n::Msg;
use likes_core::{msg, t};
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, future_to_promise};

use crate::http::browser;

const FAILED: Msg = msg!(error.browser_no_copy);

/// `navigator.clipboard`; missing on pages that are not secure.
fn clipboard() -> Option<JsValue> {
    Reflect::get(&browser().navigator(), &"clipboard".into()).ok().filter(|c| c.is_object())
}

/// Hands the picture to the browser as a promise, so that the copy counts as part
/// of the key press although the file still has to be downloaded.
pub fn copy_picture(url: String) -> Result<impl Future<Output = Result<(), String>>, String> {
    let write = clipboard().and_then(|c| {
        Some((Reflect::get(&c, &"write".into()).ok()?.dyn_into::<Function>().ok()?, c))
    });
    let item = Reflect::get(&browser(), &"ClipboardItem".into())
        .ok()
        .and_then(|f| f.dyn_into::<Function>().ok());
    let (Some((write, clipboard)), Some(item)) = (write, item) else {
        return Err(if browser().is_secure_context() {
            t!(error.browser_no_pictures).into()
        } else {
            t!(error.copy_needs_https).into()
        });
    };
    let started = || -> Result<Promise, JsValue> {
        let data = Object::new();
        Reflect::set(&data, &"image/png".into(), &future_to_promise(png(url)))?;
        let item = Reflect::construct(&item, &Array::of1(&data))?;
        write.call1(&clipboard, &Array::of1(&item))?.dyn_into()
    };
    let promise = started().map_err(|_| FAILED.to_string())?;
    Ok(async move { JsFuture::from(promise).await.map(|_| ()).map_err(|_| FAILED.to_string()) })
}

/// The file as PNG, the only picture format every browser accepts here.
async fn png(url: String) -> Result<JsValue, JsValue> {
    let res: web_sys::Response =
        JsFuture::from(browser().fetch_with_str(&url)).await?.dyn_into()?;
    if !res.ok() {
        return Err("file".into());
    }
    let blob: web_sys::Blob = JsFuture::from(res.blob()?).await?.dyn_into()?;
    if blob.type_() == "image/png" {
        return Ok(blob.into());
    }
    let bitmap: web_sys::ImageBitmap =
        JsFuture::from(browser().create_image_bitmap_with_blob(&blob)?).await?.dyn_into()?;
    let canvas: web_sys::HtmlCanvasElement =
        browser().document().ok_or("document")?.create_element("canvas")?.dyn_into()?;
    canvas.set_width(bitmap.width());
    canvas.set_height(bitmap.height());
    let ctx: web_sys::CanvasRenderingContext2d =
        canvas.get_context("2d")?.ok_or("canvas")?.dyn_into()?;
    ctx.draw_image_with_image_bitmap(&bitmap, 0., 0.)?;
    bitmap.close();
    let made = Promise::new(&mut |resolve, reject| {
        let done = Closure::once_into_js(move |blob: JsValue| {
            let _ = if blob.is_null() {
                reject.call0(&JsValue::NULL)
            } else {
                resolve.call1(&JsValue::NULL, &blob)
            };
        });
        let _ = canvas.to_blob(done.unchecked_ref());
    });
    JsFuture::from(made).await
}

pub fn copy_text(text: &str) -> Result<(), String> {
    if clipboard().is_some() {
        // the browser asks no permission for text copied inside a key press or click
        let _ = browser().navigator().clipboard().write_text(text);
        return Ok(());
    }
    copy_through_field(text).ok().filter(|done| *done).map(|_| ()).ok_or_else(|| FAILED.to_string())
}

/// The old way, for pages without `navigator.clipboard`: select the text in a
/// hidden field and run the browser's own copy command.
fn copy_through_field(text: &str) -> Result<bool, JsValue> {
    let doc: web_sys::HtmlDocument = browser().document().ok_or("document")?.dyn_into()?;
    let focused = doc.active_element();
    let field: web_sys::HtmlTextAreaElement = doc.create_element("textarea")?.dyn_into()?;
    field.set_value(text);
    field.set_read_only(true);
    field.set_attribute("style", "position:fixed;top:0;left:0;opacity:0")?;
    doc.body().ok_or("body")?.append_child(&field)?;
    field.select();
    let done = doc.exec_command("copy");
    field.remove();
    // GPUI reads keys from its own hidden field
    if let Some(e) = focused.and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok()) {
        let _ = e.focus();
    }
    done
}

//! Moving through the grid with the keyboard.

use gpui_kit::*;

use super::Host;
use super::grid::reveal;
use super::search::search;
use super::similar::leave_similar;

/// Arrows move the selection, Enter opens the selected file, Ctrl+C copies it and
/// Ctrl+Shift+C the link to its post. Only while the page or the viewer has the
/// focus: in the search field the same keys work on the text, and Escape leaves it. Escape
/// on the page goes back from similar pictures to the library.
pub(crate) fn keys<H: Host, E: InteractiveElement>(s: &H, el: E, cx: &mut Context<H>) -> E {
    let page = s.lib().focus.clone();
    let grid = s.lib().grid_focus.clone();
    let viewer = s.lib().viewer_focus.clone();
    el.capture_any_mouse_down(cx.listener(|s: &mut H, _: &MouseDownEvent, _, cx| {
        if s.lib().grid_ring.replace(false) {
            cx.notify();
        }
    }))
    .on_key_down(cx.listener(move |s: &mut H, e: &KeyDownEvent, window, cx| {
        // a key that does something here: the frame round the grid has served
        if grid.is_focused(window) && s.lib().grid_ring.replace(false) {
            cx.notify();
        }
        let mods = e.keystroke.modifiers;
        let key = e.keystroke.key.as_str();
        let here = page.is_focused(window)
            || grid.is_focused(window)
            || ((s.lib().viewer.is_some() || s.lib().sheet.is_some())
                && viewer.contains_focused(window, cx));
        if !here {
            if key == "escape" && !mods.modified() && s.lib().viewer.is_none() {
                // closes the phone's filters too, and the suggestions when Tab went into them
                s.lib_mut().sheet = None;
                s.lib_mut().list_closed = true;
                page.focus(window, cx);
                cx.stop_propagation();
                cx.notify();
            }
            return;
        }
        // the browser names the key by its letter in the current layout: Cyrillic "с" too
        if matches!(key, "c" | "с") && mods.secondary(cx) && !mods.alt {
            let lib = s.lib();
            let id = lib.viewer.as_ref().map(|v| v.id).or(lib.selected);
            let Some(m) = id.and_then(|id| lib.file(id)).cloned() else { return };
            if !e.is_held {
                if mods.shift { s.copy_link(&m, cx) } else { s.copy_picture(&m, cx) }
            }
            cx.stop_propagation();
            return;
        }
        if s.lib().viewer.is_none() && s.lib().sheet.is_some() {
            // the phone's filters lie over the grid
            if key == "escape" && !mods.modified() {
                s.lib_mut().sheet = None;
                page.focus(window, cx);
                cx.stop_propagation();
                cx.notify();
            }
            return;
        }
        if s.lib().viewer.is_some() {
            // shift is part of "+" on many layouts
            if mods.alt || mods.platform || !crate::viewer::key(s, key, window, cx) {
                return;
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if mods.modified() {
            return;
        }
        if key == "enter" {
            let lib = s.lib();
            let Some(id) = lib.selected.filter(|id| lib.file(*id).is_some()) else {
                return;
            };
            crate::viewer::open(s, id, window, cx);
        } else if key == "escape" && s.lib().similar.is_some() {
            leave_similar(s);
        } else if !step(s, key, cx) {
            return;
        }
        cx.stop_propagation();
        cx.notify();
    }))
}

/// Moves the selection by one card (left, right) or one row (up, down) and
/// scrolls it into view. Going down past the loaded cards loads the next page.
fn step<H: Host>(s: &mut H, key: &str, cx: &mut Context<H>) -> bool {
    let lib = s.lib();
    let n = lib.items.len();
    let cols = lib.cols.get().max(1) as usize;
    let delta: isize = match key {
        "left" => -1,
        "right" => 1,
        "up" => -(cols as isize),
        "down" => cols as isize,
        _ => return false,
    };
    if n == 0 {
        return true;
    }
    let next = match lib.items.iter().position(|m| Some(m.id) == lib.selected) {
        None => 0,
        Some(i) => {
            let j = i as isize + delta;
            if j < 0 {
                i
            } else if j as usize >= n {
                // last row is short: down goes to the last card; more to load: load it
                if (n as u64) < lib.total && !lib.loading {
                    search(s, true, cx);
                }
                if delta > 1 { n - 1 } else { i }
            } else {
                j as usize
            }
        }
    };
    let id = s.lib().items[next].id;
    s.lib_mut().selected = Some(id);
    reveal(s, next);
    true
}

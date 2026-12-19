//! Decoded pictures the window keeps. GPUI's default cache never forgets a
//! picture, so browsing the library made the window grow by every preview it
//! ever showed. This one keeps a byte budget and drops the pictures not used for
//! a while; a dropped one loads again from the preview files on disk.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Duration;
use web_time::Instant;

use gpui_kit::*;

/// Decoded size the window keeps: about 40–60 library previews, a few screens' worth.
/// The graphics card holds a copy of each, so the real cost is about twice this.
const BUDGET: usize = 48 << 20;
/// After eviction the cache is this full, so it does not evict on every new picture.
const AFTER_EVICTION: usize = BUDGET / 4 * 3;
/// Pictures used this recently are on screen: never dropped.
const IN_USE: Duration = Duration::from_secs(2);

pub struct Images {
    items: HashMap<u64, Entry>,
    bytes: usize,
}

struct Entry {
    item: ImageCacheItem,
    used: Instant,
    /// 0 until loaded.
    bytes: usize,
}

impl Images {
    pub fn new(cx: &mut App) -> Entity<Self> {
        let e = cx.new(|_| Self { items: HashMap::new(), bytes: 0 });
        cx.observe_release(&e, |images, cx| {
            for (_, entry) in images.items.drain() {
                if let Some(Ok(image)) = entry.item.get() {
                    cx.drop_image(image, None);
                }
            }
        })
        .detach();
        e
    }

    fn evict(&mut self, now: Instant, window: &mut Window, cx: &mut App) {
        let mut old: Vec<(Instant, u64)> =
            self.items.iter().filter(|(_, e)| e.bytes > 0 && now.duration_since(e.used) > IN_USE).map(|(k, e)| (e.used, *k)).collect();
        old.sort_unstable();
        for (_, key) in old {
            if self.bytes <= AFTER_EVICTION {
                break;
            }
            if let Some(entry) = self.items.remove(&key) {
                self.bytes -= entry.bytes;
                if let Some(Ok(image)) = entry.item.get() {
                    cx.drop_image(image, Some(window));
                }
            }
        }
    }
}

impl Images {
    /// Size in pixels of a picture already loaded through this cache.
    pub fn size_of(&self, resource: &Resource) -> Option<Size<DevicePixels>> {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        resource.hash(&mut h);
        match self.items.get(&h.finish())?.item.get()? {
            Ok(image) => Some(image.size(0)),
            Err(_) => None,
        }
    }
}

fn image_bytes(image: &RenderImage) -> usize {
    (0..image.frame_count()).map(|i| image.as_bytes(i).map_or(0, <[u8]>::len)).sum::<usize>().max(1)
}

impl ImageCache for Images {
    fn load(&mut self, resource: &Resource, window: &mut Window, cx: &mut App) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        resource.hash(&mut h);
        let key = h.finish();
        let now = Instant::now();
        let entry = self.items.entry(key).or_insert_with(|| Entry { item: ImageCacheItem::new(resource, cx), used: now, bytes: 0 });
        entry.used = now;
        let result = entry.item.use_image(window);
        if entry.bytes == 0
            && let Some(Ok(image)) = &result
        {
            entry.bytes = image_bytes(image);
            self.bytes += entry.bytes;
            if self.bytes > BUDGET {
                self.evict(now, window, cx);
            }
        }
        result
    }
}

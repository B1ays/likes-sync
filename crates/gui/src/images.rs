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
    /// Currently displayed original and its immediate swipe neighbours.
    viewer_keys: Vec<u64>,
}

struct Entry {
    item: ImageCacheItem,
    used: Instant,
    /// 0 until loaded.
    bytes: usize,
}

impl Images {
    pub fn new(cx: &mut App) -> Entity<Self> {
        let e = cx.new(|_| Self { items: HashMap::new(), bytes: 0, viewer_keys: Vec::new() });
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
        let mut old: Vec<(Instant, u64)> = self
            .items
            .iter()
            .filter(|(k, e)| {
                e.bytes > 0 && now.duration_since(e.used) > IN_USE && !self.viewer_keys.contains(k)
            })
            .map(|(k, e)| (e.used, *k))
            .collect();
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
    pub fn has_viewer_images(&self) -> bool {
        !self.viewer_keys.is_empty()
    }

    /// Use the same decoded images as img(), without painting offscreen elements.
    pub fn preload_viewer(&mut self, sources: &[Resource], window: &mut Window, cx: &mut App) {
        let keys: Vec<_> = sources.iter().map(resource_key).collect();
        if self.viewer_keys != keys {
            for key in &self.viewer_keys {
                if keys.contains(key) {
                    continue;
                }
                // Drop abandoned loads, including ones completed between frames
                // whose decoded bytes have not yet been counted by load().
                if self.items.get(key).is_some_and(|entry| entry.bytes == 0) {
                    self.items.remove(key);
                }
            }
            self.viewer_keys = keys;
        }
        for resource in sources {
            let _ = self.load(resource, window, cx);
        }
    }

    /// Size in pixels of a picture already loaded through this cache.
    pub fn size_of(&self, resource: &Resource) -> Option<Size<DevicePixels>> {
        match self.items.get(&resource_key(resource))?.item.get()? {
            Ok(image) => Some(image.size(0)),
            Err(_) => None,
        }
    }
}

fn resource_key(resource: &Resource) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    resource.hash(&mut h);
    h.finish()
}

fn image_bytes(image: &RenderImage) -> usize {
    (0..image.frame_count()).map(|i| image.as_bytes(i).map_or(0, <[u8]>::len)).sum::<usize>().max(1)
}

impl ImageCache for Images {
    fn load(
        &mut self,
        resource: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        let key = resource_key(resource);
        let now = Instant::now();
        let entry = self.items.entry(key).or_insert_with(|| Entry {
            item: ImageCacheItem::new(resource, cx),
            used: now,
            bytes: 0,
        });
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

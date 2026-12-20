//! Cross-frame cache for filtered layers (`filter: blur()` results).
//!
//! The dispatch arm renders a filtered subtree to an offscreen layer, blurs it,
//! and composites it back. That render + blur is the expensive part; the composite
//! is a single textured quad. A static filtered element produces the *same* blurred
//! layer every frame, so this cache holds the finished blur in a persistent
//! `Arc<ViewTreeTarget>` and lets the arm skip straight to the composite until the
//! content changes — the shape of `cache_scroll_content` / [`ContentLayerCache`],
//! one level up.
//!
//! # Key — a content fingerprint, not a view id
//!
//! A filtered group already holds *every* quad of its isolated subtree, so a hash of
//! those quads (relative to the element origin, so a pure translation reuses the
//! blur), the filter chain's parameters, and the physical layer size is a complete,
//! self-contained validity key: it changes exactly when the blurred result would. No
//! scene-cache key or dirty-signal bridge is needed — the isolation tag already put
//! the whole subtree in one place. The compositor computes the key
//! ([`layer_filter_cache_key`](super::clip_planning::layer_filter_cache_key)); this
//! module just maps it to a texture.
//!
//! # Budget — texels, not layers
//!
//! The cache holds at most a budget of texels, which the caller sizes to the
//! screen; how many layers that is depends on their size. An entry drawn this
//! frame or the last is *pinned*: it is the working set, and evicting it would
//! only make the frame that draws it miss. Any other entry is *recyclable*. A miss
//! takes a recyclable entry's texture when one has the right size — so an
//! animating filter, whose key changes every frame, settles on two textures — or
//! evicts recyclable entries, least recently used first, to make room. When the
//! pinned entries leave no room the layer is refused and composites from its
//! scratch: past the budget, the layers drawn first stay cached and the rest
//! render every frame, rather than each evicting one the frame is about to draw.
//!
//! Pinning is for the hit rate alone. Passes run in recording order, so a texture
//! a pass sampled earlier in the frame could be drawn into later without harm.
//!
//! [`ContentLayerCache`]: super::content_layer::ContentLayerCache

use std::collections::HashMap;
use std::sync::Arc;

use super::resources::ViewTreeTarget;

/// A live cached layer: the blurred result and the frame it was last drawn.
struct CachedLayer {
    target: Arc<ViewTreeTarget>,
    last_used: u64,
}

impl CachedLayer {
    /// Drawn in `frame` or the one before: part of the working set.
    fn is_pinned(&self, frame: u64) -> bool {
        frame.saturating_sub(self.last_used) <= 1
    }

    fn has_size(&self, width: u32, height: u32) -> bool {
        self.target.width == width && self.target.height == height
    }
}

/// Cache of finished filtered layers, keyed by content fingerprint.
#[derive(Default)]
pub struct LayerFilterCache {
    /// Fingerprint → cached blurred layer.
    live: HashMap<u64, CachedLayer>,
    /// Texels of every live layer.
    texels: u64,
    /// Cache hits since the last [`take_stats`](Self::take_stats) — for tests/diagnostics.
    hits: u32,
    /// Cache misses since the last [`take_stats`](Self::take_stats).
    misses: u32,
}

impl LayerFilterCache {
    /// An empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Looks up the cached blurred layer for `key` at the expected physical size,
    /// recording a hit (and refreshing its LRU stamp) or a miss.
    ///
    /// A size mismatch is treated as a miss — the fingerprint folds in size, so this
    /// only guards against a hash collision across differently-sized layers.
    pub fn get(
        &mut self,
        key: u64,
        width: u32,
        height: u32,
        frame: u64,
    ) -> Option<Arc<ViewTreeTarget>> {
        if let Some(slot) = self.live.get_mut(&key)
            && slot.has_size(width, height)
        {
            slot.last_used = frame;
            self.hits += 1;
            return Some(slot.target.clone());
        }
        self.misses += 1;
        None
    }

    /// Marks `key` as active in `frame` when its cached layer is already live,
    /// without counting an uncached layer as a miss.
    ///
    /// Called when incremental damage tracking skips compositing an unchanged
    /// filtered layer whose pixels already sit in the persistent scene target:
    /// the layer remains on screen (keeping its cache slot pinned and preventing
    /// [`end_frame`](Self::end_frame) from aging it out), and a live slot counts
    /// as a cache hit.
    pub fn retain_if_cached(&mut self, key: u64, width: u32, height: u32, frame: u64) -> bool {
        if let Some(slot) = self.live.get_mut(&key)
            && slot.has_size(width, height)
        {
            slot.last_used = frame;
            self.hits += 1;
            true
        } else {
            false
        }
    }

    /// A persistent target to render a freshly-blurred layer into on a miss,
    /// recorded live under `key` so later frames hit via [`get`](Self::get); or
    /// `None` when the layer does not fit within `budget` texels beside the
    /// pinned entries, and must composite from its scratch uncached.
    #[allow(clippy::too_many_arguments)]
    pub fn allocate(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        key: u64,
        width: u32,
        height: u32,
        frame: u64,
        budget: u64,
    ) -> Option<Arc<ViewTreeTarget>> {
        // A key `get` missed is live only at another size: a collision,
        // which the new layer displaces.
        self.evict(key);
        let needed = u64::from(width) * u64::from(height);
        let target = match self.least_recently_used(frame, |layer| layer.has_size(width, height)) {
            Some(recycled) => self.evict(recycled)?.target,
            None => {
                let reclaimable: u64 = self
                    .live
                    .values()
                    .filter(|layer| !layer.is_pinned(frame))
                    .map(|layer| layer.target.texels())
                    .sum();
                if self.texels - reclaimable + needed > budget {
                    return None;
                }
                while self.texels + needed > budget {
                    let stale = self.least_recently_used(frame, |_| true)?;
                    self.evict(stale);
                }
                // The plan fitted the layer to the device; a refusal falls back
                // to uncached scratch like an over-budget layer.
                #[cfg_attr(target_arch = "wasm32", allow(clippy::arc_with_non_send_sync))]
                let target = Arc::new(ViewTreeTarget::new(device, format, width, height).ok()?);
                target
            }
        };
        self.texels += target.texels();
        self.live.insert(
            key,
            CachedLayer {
                target: target.clone(),
                last_used: frame,
            },
        );
        Some(target)
    }

    /// The least recently used recyclable entry that `suits`, ties broken by
    /// key so eviction does not depend on the map's order.
    fn least_recently_used(&self, frame: u64, suits: impl Fn(&CachedLayer) -> bool) -> Option<u64> {
        self.live
            .iter()
            .filter(|(_, layer)| !layer.is_pinned(frame) && suits(layer))
            .min_by_key(|&(&key, layer)| (layer.last_used, key))
            .map(|(&key, _)| key)
    }

    /// Removes `key`'s entry, if any, and returns it.
    fn evict(&mut self, key: u64) -> Option<CachedLayer> {
        let layer = self.live.remove(&key)?;
        self.texels -= layer.target.texels();
        Some(layer)
    }

    /// End-of-frame upkeep: drops layers not drawn for more than `max_age`
    /// frames, freeing their textures.
    pub fn end_frame(&mut self, frame: u64, max_age: u64) {
        let stale: Vec<u64> = self
            .live
            .iter()
            .filter(|(_, layer)| frame.saturating_sub(layer.last_used) > max_age)
            .map(|(&key, _)| key)
            .collect();
        for key in stale {
            self.evict(key);
        }
    }

    /// Texels of every cached layer.
    pub fn texels(&self) -> u64 {
        self.texels
    }

    /// Returns and resets the (hits, misses) counters since the last call.
    pub fn take_stats(&mut self) -> (u32, u32) {
        let stats = (self.hits, self.misses);
        self.hits = 0;
        self.misses = 0;
        stats
    }

    /// Drops every cached texture. Call on viewport resize or swapchain
    /// recreation, where every layer's size/format assumptions are stale.
    pub fn clear(&mut self) {
        self.live.clear();
        self.texels = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    /// A device from the headless backend, so the cache holds genuine GPU
    /// textures (mirrors `content_layer`'s test helper).
    fn device() -> wgpu::Device {
        use crate::backend::headless::{HeadlessConfig, HeadlessContext};
        let config = HeadlessConfig::new(64, 64).software();
        let ctx = pollster::block_on(HeadlessContext::new(config))
            .expect("dummy GPU for layer_filter_cache tests");
        ctx.device().clone()
    }

    /// Room for any number of 8×8 layers.
    const UNBOUNDED: u64 = u64::MAX;

    #[test]
    fn miss_then_hit_for_stable_key() {
        let device = device();
        let mut cache = LayerFilterCache::new();

        // First sight of a key misses; allocate records it live.
        assert!(cache.get(7, 32, 32, 0).is_none());
        let slot = cache
            .allocate(&device, FORMAT, 7, 32, 32, 0, UNBOUNDED)
            .expect("room");

        // Same key, next frame: a hit returning the same texture.
        let hit = cache.get(7, 32, 32, 1).expect("hit");
        assert_eq!(Arc::as_ptr(&hit), Arc::as_ptr(&slot));
        assert_eq!(cache.take_stats(), (1, 1));
    }

    #[test]
    fn size_mismatch_is_a_miss() {
        let device = device();
        let mut cache = LayerFilterCache::new();
        cache.allocate(&device, FORMAT, 1, 32, 32, 0, UNBOUNDED);

        // A hash collision across sizes must not return a wrong-size texture.
        assert!(cache.get(1, 48, 48, 1).is_none());
    }

    #[test]
    fn a_colliding_key_is_displaced_by_the_new_layer() {
        let device = device();
        let mut cache = LayerFilterCache::new();
        cache.allocate(&device, FORMAT, 1, 32, 32, 0, UNBOUNDED);
        cache.allocate(&device, FORMAT, 1, 48, 48, 0, UNBOUNDED);
        assert_eq!(cache.texels(), 48 * 48);
        assert!(cache.get(1, 48, 48, 1).is_some());
    }

    #[test]
    fn different_key_misses() {
        let device = device();
        let mut cache = LayerFilterCache::new();
        cache.allocate(&device, FORMAT, 1, 32, 32, 0, UNBOUNDED);
        // A changed fingerprint (content changed) is a different key — a miss.
        assert!(cache.get(2, 32, 32, 1).is_none());
    }

    #[test]
    fn a_layer_larger_than_the_budget_is_refused() {
        let device = device();
        let mut cache = LayerFilterCache::new();
        assert!(cache.allocate(&device, FORMAT, 1, 8, 8, 0, 63).is_none());
        assert_eq!(cache.texels(), 0);
        assert!(cache.allocate(&device, FORMAT, 1, 8, 8, 0, 64).is_some());
    }

    /// An animating filter changes its key every frame. From its third frame
    /// it draws into the texture of the frame before last, which is no longer
    /// pinned: two textures, however long it animates.
    #[test]
    fn an_animating_layer_recycles_its_own_textures() {
        let device = device();
        let mut cache = LayerFilterCache::new();
        let textures: Vec<_> = (0..6)
            .map(|frame| {
                let target = cache
                    .allocate(&device, FORMAT, frame, 8, 8, frame, UNBOUNDED)
                    .expect("room");
                Arc::as_ptr(&target)
            })
            .collect();
        assert_eq!(textures[2], textures[0]);
        assert_eq!(textures[3], textures[1]);
        assert_eq!(textures[4], textures[0]);
        assert_eq!(cache.texels(), 2 * 64);
    }

    #[test]
    fn eviction_takes_the_least_recently_used_unpinned_layer() {
        let device = device();
        let mut cache = LayerFilterCache::new();
        let budget = 3 * 64;

        for key in 1..=3 {
            cache.allocate(&device, FORMAT, key, 8, 8, 0, budget);
        }
        assert!(cache.get(1, 8, 8, 1).is_some());
        assert!(cache.get(3, 8, 8, 1).is_some());
        assert!(cache.get(1, 8, 8, 3).is_some());
        // At frame 4 key 1, drawn at 3, is pinned; keys 3 (drawn at 1) and 2
        // (at 0) are not, and key 2 is the older. A layer of another size
        // cannot recycle either.
        assert!(
            cache
                .allocate(&device, FORMAT, 4, 16, 4, 4, budget)
                .is_some()
        );

        let _ = cache.take_stats();
        assert!(cache.get(2, 8, 8, 4).is_none());
        assert!(cache.get(1, 8, 8, 4).is_some());
        assert!(cache.get(3, 8, 8, 4).is_some());
        assert!(cache.get(4, 16, 4, 4).is_some());
        assert_eq!(cache.texels(), budget);
    }

    #[test]
    fn a_pinned_layer_is_never_evicted_or_recycled() {
        let device = device();
        let mut cache = LayerFilterCache::new();
        let budget = 2 * 64;
        let first = cache
            .allocate(&device, FORMAT, 1, 8, 8, 0, budget)
            .expect("room");
        cache.allocate(&device, FORMAT, 2, 8, 8, 1, budget);

        // At frame 1 both are pinned: no room, and no texture to recycle.
        assert!(
            cache
                .allocate(&device, FORMAT, 3, 8, 8, 1, budget)
                .is_none()
        );
        assert!(
            cache
                .allocate(&device, FORMAT, 3, 4, 4, 1, budget)
                .is_none()
        );
        assert_eq!(cache.texels(), budget, "a refusal evicts nothing");

        // At frame 2 key 1 (drawn at 0) is recyclable, key 2 is not.
        let recycled = cache
            .allocate(&device, FORMAT, 3, 8, 8, 2, budget)
            .expect("room");
        assert_eq!(Arc::as_ptr(&recycled), Arc::as_ptr(&first));
        let _ = cache.take_stats();
        assert!(cache.get(2, 8, 8, 2).is_some());
    }

    /// The case a count-capped LRU gets wrong: every frame draws more layers
    /// than fit. The layers drawn first stay cached; the rest are refused
    /// rather than evicting layers the frame has yet to draw.
    #[test]
    fn a_working_set_past_the_budget_keeps_a_stable_cached_subset() {
        const LAYERS: u64 = 10;
        const FIT: u64 = 4;
        let device = device();
        let mut cache = LayerFilterCache::new();
        let budget = FIT * 64;
        for frame in 0..6 {
            for key in 0..LAYERS {
                if cache.get(key, 8, 8, frame).is_none() {
                    cache.allocate(&device, FORMAT, key, 8, 8, frame, budget);
                }
            }
            let (hits, misses) = cache.take_stats();
            let cached = if frame == 0 { 0 } else { FIT as u32 };
            assert_eq!(
                (hits, misses),
                (cached, LAYERS as u32 - cached),
                "frame {frame}"
            );
            assert_eq!(cache.texels(), budget);
            cache.end_frame(frame, 4);
        }
    }

    #[test]
    fn layers_unused_past_the_age_are_dropped() {
        let device = device();
        let mut cache = LayerFilterCache::new();
        cache.allocate(&device, FORMAT, 1, 8, 8, 0, UNBOUNDED);
        cache.allocate(&device, FORMAT, 2, 4, 4, 3, UNBOUNDED);

        cache.end_frame(4, 4);
        assert_eq!(cache.texels(), 64 + 16, "drawn four frames ago: kept");
        cache.end_frame(5, 4);
        assert_eq!(cache.texels(), 16);
        let _ = cache.take_stats();
        assert!(cache.get(1, 8, 8, 5).is_none());
        assert!(cache.get(2, 4, 4, 5).is_some());
    }

    #[test]
    fn clear_drops_every_layer() {
        let device = device();
        let mut cache = LayerFilterCache::new();
        cache.allocate(&device, FORMAT, 1, 8, 8, 0, UNBOUNDED);
        cache.clear();
        assert_eq!(cache.texels(), 0);
        assert!(cache.get(1, 8, 8, 1).is_none());
    }

    #[test]
    fn retain_if_cached_refreshes_live_entries_without_counting_uncached_misses() {
        let device = device();
        let mut cache = LayerFilterCache::new();
        cache.allocate(&device, FORMAT, 1, 8, 8, 0, UNBOUNDED);

        for frame in 1..=6 {
            assert!(cache.retain_if_cached(1, 8, 8, frame));
            assert!(!cache.retain_if_cached(99, 8, 8, frame));
            assert_eq!(cache.take_stats(), (1, 0));
            cache.end_frame(frame, 4);
        }
        assert_eq!(
            cache.texels(),
            64,
            "retained layer must survive past max_age"
        );
    }
}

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
//! # Recycling
//!
//! On a miss the cache reuses a same-size texture retired from a previous frame
//! before allocating a new one, so an *animating* filter (a new key every frame)
//! recycles one target instead of churning allocations — never worse than the
//! uncached pool path.
//!
//! [`ContentLayerCache`]: super::content_layer::ContentLayerCache

use std::collections::HashMap;
use std::sync::Arc;

use super::resources::ViewTreeTarget;

/// A live cached layer: the blurred result plus the size it was rendered at and the
/// frame it was last used, for size validation and LRU recycling.
struct CachedLayer {
    target: Arc<ViewTreeTarget>,
    width: u32,
    height: u32,
    last_used: u64,
}

/// A retired same-size texture available for reuse on the next miss.
struct FreeTarget {
    target: Arc<ViewTreeTarget>,
    width: u32,
    height: u32,
}

/// Cache of finished filtered layers, keyed by content fingerprint.
pub struct LayerFilterCache {
    /// Fingerprint → cached blurred layer.
    live: HashMap<u64, CachedLayer>,
    /// Textures retired this/last frame, kept for same-size reuse.
    free: Vec<FreeTarget>,
    /// Cache hits since the last [`take_stats`](Self::take_stats) — for tests/diagnostics.
    hits: u32,
    /// Cache misses since the last [`take_stats`](Self::take_stats).
    misses: u32,
    /// Cap on live entries; the least-recently-used is evicted past this.
    max_live: usize,
    /// Cap on retired textures held for reuse (bounds idle GPU memory).
    max_free: usize,
}

impl Default for LayerFilterCache {
    fn default() -> Self {
        Self::new()
    }
}

impl LayerFilterCache {
    /// A cache with default budgets (32 live layers, 8 recycled textures).
    pub fn new() -> Self {
        Self {
            live: HashMap::new(),
            free: Vec::new(),
            hits: 0,
            misses: 0,
            max_live: 32,
            max_free: 8,
        }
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
            && slot.width == width
            && slot.height == height
        {
            slot.last_used = frame;
            self.hits += 1;
            return Some(slot.target.clone());
        }
        self.misses += 1;
        None
    }

    /// Provides a persistent target to render a freshly-blurred layer into on a miss,
    /// and records it live under `key`. Reuses a retired same-size texture when one is
    /// available, otherwise allocates. The caller renders the blur into the returned
    /// target's view; subsequent frames with the same `key` hit via [`get`](Self::get).
    pub fn allocate(
        &mut self,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        key: u64,
        width: u32,
        height: u32,
        frame: u64,
    ) -> Arc<ViewTreeTarget> {
        let target = match self
            .free
            .iter()
            .position(|f| f.width == width && f.height == height)
        {
            Some(i) => self.free.swap_remove(i).target,
            None => Arc::new(ViewTreeTarget::new(device, format, width, height)),
        };
        self.live.insert(
            key,
            CachedLayer {
                target: target.clone(),
                width,
                height,
                last_used: frame,
            },
        );
        self.enforce_live_cap();
        target
    }

    /// Evicts the least-recently-used live entries past `max_live`, retiring their
    /// textures for reuse (subject to `max_free`).
    fn enforce_live_cap(&mut self) {
        while self.live.len() > self.max_live {
            let Some(lru_key) = self
                .live
                .iter()
                .min_by_key(|(_, s)| s.last_used)
                .map(|(k, _)| *k)
            else {
                break;
            };
            if let Some(slot) = self.live.remove(&lru_key) {
                self.retire(slot);
            }
        }
    }

    /// End-of-frame upkeep: retire layers not used for `max_age` frames into the
    /// reuse pool so an animating filter recycles textures instead of churning.
    pub fn end_frame(&mut self, frame: u64, max_age: u64) {
        let stale: Vec<u64> = self
            .live
            .iter()
            .filter(|(_, s)| frame.saturating_sub(s.last_used) > max_age)
            .map(|(k, _)| *k)
            .collect();
        for key in stale {
            if let Some(slot) = self.live.remove(&key) {
                self.retire(slot);
            }
        }
    }

    /// Moves a retired layer's texture to the reuse pool, or drops it past `max_free`.
    fn retire(&mut self, slot: CachedLayer) {
        if self.free.len() < self.max_free {
            self.free.push(FreeTarget {
                target: slot.target,
                width: slot.width,
                height: slot.height,
            });
        }
        // else: dropping the Arc frees the GPU texture.
    }

    /// Returns and resets the (hits, misses) counters since the last call.
    pub fn take_stats(&mut self) -> (u32, u32) {
        let stats = (self.hits, self.misses);
        self.hits = 0;
        self.misses = 0;
        stats
    }

    /// Drops every cached and retired texture. Call on viewport resize or swapchain
    /// recreation, where every layer's size/format assumptions are stale.
    pub fn clear(&mut self) {
        self.live.clear();
        self.free.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real `Arc<ViewTreeTarget>` via the headless backend, so the cache holds
    /// genuine GPU textures (mirrors `content_layer`'s test helper).
    fn target(width: u32, height: u32) -> (Arc<ViewTreeTarget>, wgpu::Device) {
        use crate::backend::headless::{HeadlessConfig, HeadlessContext};
        let config = HeadlessConfig::new(64, 64).force_software(true);
        let ctx = pollster::block_on(HeadlessContext::new(config))
            .expect("dummy GPU for layer_filter_cache tests");
        let device = ctx.device().clone();
        (
            Arc::new(ViewTreeTarget::new(
                &device,
                wgpu::TextureFormat::Rgba8Unorm,
                width,
                height,
            )),
            device,
        )
    }

    #[test]
    fn miss_then_hit_for_stable_key() {
        let (_t, device) = target(32, 32);
        let mut cache = LayerFilterCache::new();

        // First sight of a key misses; allocate records it live.
        assert!(cache.get(7, 32, 32, 0).is_none());
        let _slot = cache.allocate(&device, wgpu::TextureFormat::Rgba8Unorm, 7, 32, 32, 0);

        // Same key, next frame: a hit returning the same texture.
        let hit = cache.get(7, 32, 32, 1).expect("hit");
        assert_eq!(Arc::as_ptr(&hit), Arc::as_ptr(&_slot));
        assert_eq!(cache.take_stats(), (1, 1));
    }

    #[test]
    fn size_mismatch_is_a_miss() {
        let (_t, device) = target(32, 32);
        let mut cache = LayerFilterCache::new();
        cache.allocate(&device, wgpu::TextureFormat::Rgba8Unorm, 1, 32, 32, 0);

        // A hash collision across sizes must not return a wrong-size texture.
        assert!(cache.get(1, 48, 48, 1).is_none());
    }

    #[test]
    fn different_key_misses() {
        let (_t, device) = target(32, 32);
        let mut cache = LayerFilterCache::new();
        cache.allocate(&device, wgpu::TextureFormat::Rgba8Unorm, 1, 32, 32, 0);
        // A changed fingerprint (content changed) is a different key — a miss.
        assert!(cache.get(2, 32, 32, 1).is_none());
    }

    #[test]
    fn stale_entries_are_retired_and_reused() {
        let (_t, device) = target(32, 32);
        let mut cache = LayerFilterCache::new();

        let first = cache.allocate(&device, wgpu::TextureFormat::Rgba8Unorm, 10, 32, 32, 0);
        let first_ptr = Arc::as_ptr(&first);
        drop(first);

        // Frame 5: key 10 hasn't been used since frame 0 → retired into the free list.
        cache.end_frame(5, 1);

        // A new key at the same size reuses the retired texture instead of allocating.
        let reused = cache.allocate(&device, wgpu::TextureFormat::Rgba8Unorm, 11, 32, 32, 5);
        assert_eq!(
            Arc::as_ptr(&reused),
            first_ptr,
            "an animating filter should recycle the same-size texture"
        );
    }

    #[test]
    fn live_cap_evicts_least_recently_used() {
        let (_t, device) = target(8, 8);
        let mut cache = LayerFilterCache::new();
        cache.max_live = 2;

        cache.allocate(&device, wgpu::TextureFormat::Rgba8Unorm, 1, 8, 8, 0);
        cache.allocate(&device, wgpu::TextureFormat::Rgba8Unorm, 2, 8, 8, 1);
        // Touch key 1 so key 2 is the LRU.
        assert!(cache.get(1, 8, 8, 2).is_some());
        cache.allocate(&device, wgpu::TextureFormat::Rgba8Unorm, 3, 8, 8, 3);

        // Key 2 (least recently used) was evicted; 1 and 3 remain.
        let _ = cache.take_stats();
        assert!(cache.get(1, 8, 8, 4).is_some());
        assert!(cache.get(3, 8, 8, 4).is_some());
        assert!(cache.get(2, 8, 8, 4).is_none());
    }
}

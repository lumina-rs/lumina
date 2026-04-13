//! Content layer caching for scroll containers.
//!
//! Renders static scroll content to an offscreen texture once, then scrolls
//! by blitting the texture at a new offset. Only re-renders when content
//! changes (ViewTree rebuild) or scroll moves past the overscan margin.
//!
//! # Architecture
//!
//! Each `Overflow::Scroll` container gets an independent content layer.
//! Cache entries own their render target via `Arc<ViewTreeTarget>`, so the
//! GPU texture stays alive as long as the cache entry exists — no pool index
//! bookkeeping or per-frame re-acquisition needed.
//!
//! Cache validity is determined by the ViewTree rebuild counter — all content
//! changes flow through Signal-driven rebuilds that increment this counter.
//! During active interaction (hover/pressed), the rebuild counter increments
//! and the cache falls back to direct rendering via Phase 1+2.

use std::sync::Arc;

use super::resources::ViewTreeTarget;

/// Metadata for a cached content layer associated with a scroll container.
///
/// Tracks cache validity, rendered scroll offset, and owned render target.
/// Keyed by the scroll container's stable string key (survives ViewTree rebuilds).
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ContentLayerEntry {
    /// The cached render target texture. `None` if not yet rendered.
    /// Owned via `Arc` so the GPU texture stays alive as long as the cache
    /// entry exists, independent of any pool lifecycle.
    pub target: Option<Arc<ViewTreeTarget>>,
    /// Scroll offset (x, y) when the content layer was last rendered.
    pub rendered_offset: (f32, f32),
    /// ViewTree rebuild counter when the content layer was last rendered.
    /// If the current rebuild counter is higher, the cache is invalid.
    pub rendered_at_rebuild: u64,
    /// Viewport dimensions (width, height) in logical pixels.
    pub viewport: (f32, f32),
    /// Overscan margin in logical pixels (extends beyond viewport in each direction).
    pub overscan: f32,
}

/// Default overscan as a fraction of viewport height (1.0 = one full viewport above and below).
pub const DEFAULT_OVERSCAN_FACTOR: f32 = 1.0;

#[allow(dead_code)]
impl ContentLayerEntry {
    /// Creates a new content layer entry with no cached texture.
    pub fn new(viewport_width: f32, viewport_height: f32) -> Self {
        Self {
            target: None,
            rendered_offset: (0.0, 0.0),
            rendered_at_rebuild: 0,
            viewport: (viewport_width, viewport_height),
            overscan: viewport_height * DEFAULT_OVERSCAN_FACTOR,
        }
    }

    /// Returns the total texture height needed: viewport + 2 * overscan.
    pub fn texture_height(&self) -> f32 {
        self.viewport.1 + 2.0 * self.overscan
    }

    /// Returns the total texture width (same as viewport width).
    pub fn texture_width(&self) -> f32 {
        self.viewport.0
    }

    /// Returns true if the cached texture can serve the given scroll offset
    /// without any re-rendering.
    ///
    /// Valid when:
    /// 1. A texture is allocated
    /// 2. The ViewTree hasn't been rebuilt since last render
    /// 3. The scroll offset is within the overscan margin of what was rendered
    pub fn is_valid(&self, scroll_offset: (f32, f32), current_rebuild: u64) -> bool {
        self.target.is_some()
            && self.rendered_at_rebuild == current_rebuild
            && (scroll_offset.0 - self.rendered_offset.0).abs() <= self.overscan
            && (scroll_offset.1 - self.rendered_offset.1).abs() <= self.overscan
    }

    /// Returns true if the scroll offset is within the overscan margin but
    /// the content needs re-rendering (rebuild counter changed).
    pub fn needs_content_rerender(&self, current_rebuild: u64) -> bool {
        self.rendered_at_rebuild != current_rebuild
    }

    /// Returns true if the scroll moved past the overscan margin and the
    /// cached texture can't serve the new position (needs edge strip or full re-render).
    pub fn needs_offset_rerender(&self, scroll_offset: (f32, f32)) -> bool {
        self.target.is_some()
            && ((scroll_offset.0 - self.rendered_offset.0).abs() > self.overscan
                || (scroll_offset.1 - self.rendered_offset.1).abs() > self.overscan)
    }

    /// Computes the source UV rect for blitting the cached texture at the given scroll offset.
    ///
    /// The texture covers `[rendered_offset - overscan, rendered_offset + viewport + overscan]`.
    /// The source UV rect maps the viewport-sized window within that range.
    ///
    /// Returns `[u_min, v_min, u_max, v_max]` in 0.0-1.0 range.
    pub fn source_uv_rect(
        &self,
        scroll_offset: (f32, f32),
        texture_width: u32,
        texture_height: u32,
    ) -> [f32; 4] {
        let tex_w = texture_width as f32;
        let tex_h = texture_height as f32;

        // The texture covers: rendered_offset - overscan to rendered_offset + viewport + overscan
        // The viewport at current scroll_offset is: scroll_offset to scroll_offset + viewport
        // UV offset = (scroll_offset - (rendered_offset - overscan)) / texture_logical_size
        let scroll_dy = scroll_offset.1 - (self.rendered_offset.1 - self.overscan);
        let scroll_dx = scroll_offset.0 - (self.rendered_offset.0 - self.overscan);

        // Map logical coordinates to texture UV directly
        let u_min = (scroll_dx / tex_w).clamp(0.0, 1.0);
        let v_min = (scroll_dy / tex_h).clamp(0.0, 1.0);
        let u_max = ((scroll_dx + self.viewport.0) / tex_w).clamp(0.0, 1.0);
        let v_max = ((scroll_dy + self.viewport.1) / tex_h).clamp(0.0, 1.0);

        [u_min, v_min, u_max, v_max]
    }

    /// Records that the content layer was rendered at the given offset and rebuild counter.
    pub fn mark_rendered(&mut self, scroll_offset: (f32, f32), rebuild_counter: u64) {
        self.rendered_offset = scroll_offset;
        self.rendered_at_rebuild = rebuild_counter;
    }
}

/// Cache of content layers for all active scroll containers.
///
/// Keyed by the scroll container's stable string key. Entries persist across
/// ViewTree rebuilds — the rebuild counter determines cache validity.
#[derive(Debug, Default)]
pub struct ContentLayerCache {
    entries: std::collections::HashMap<String, ContentLayerEntry>,
}

#[allow(dead_code)]
impl ContentLayerCache {
    /// Creates a new empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Gets or creates a content layer entry for the given scroll container key.
    pub fn get_or_create(
        &mut self,
        key: &str,
        viewport_width: f32,
        viewport_height: f32,
    ) -> &mut ContentLayerEntry {
        self.entries
            .entry(key.to_string())
            .or_insert_with(|| ContentLayerEntry::new(viewport_width, viewport_height))
    }

    /// Gets an existing content layer entry.
    pub fn get(&self, key: &str) -> Option<&ContentLayerEntry> {
        self.entries.get(key)
    }

    /// Returns the set of keys with valid caches for the given rebuild counter.
    pub fn valid_keys(&self, rebuild_counter: u64) -> std::collections::HashSet<String> {
        self.entries
            .iter()
            .filter(|(_, entry)| {
                entry.target.is_some() && entry.rendered_at_rebuild == rebuild_counter
            })
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// Gets a mutable reference to an existing content layer entry.
    pub fn get_mut(&mut self, key: &str) -> Option<&mut ContentLayerEntry> {
        self.entries.get_mut(key)
    }

    /// Removes stale entries that haven't been used in the given number of frames.
    /// Call periodically to free GPU memory for removed scroll containers.
    pub fn evict_stale(&mut self, current_rebuild: u64, max_staleness: u64) {
        self.entries.retain(|_, entry| {
            current_rebuild.saturating_sub(entry.rendered_at_rebuild) <= max_staleness
        });
    }

    /// Returns the number of cached entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns true if the cache is empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Clears all cached entries. Call on viewport resize or swapchain recreation.
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Creates a dummy target for unit tests. This uses a real wgpu device
    /// via the headless backend so the Arc<ViewTreeTarget> is genuine.
    fn dummy_target() -> Arc<ViewTreeTarget> {
        use crate::backend::headless::{HeadlessConfig, HeadlessContext};
        let config = HeadlessConfig::new(64, 64).force_software(true);
        let ctx = pollster::block_on(HeadlessContext::new(config))
            .expect("dummy GPU for content_layer tests");
        Arc::new(ViewTreeTarget::new(
            ctx.device(),
            wgpu::TextureFormat::Bgra8Unorm,
            64,
            64,
        ))
    }

    /// Sets a dummy target on the entry so `target.is_some()` checks pass.
    fn with_target(entry: &mut ContentLayerEntry) {
        entry.target = Some(dummy_target());
    }

    #[test]
    fn new_entry_has_no_target() {
        let entry = ContentLayerEntry::new(400.0, 300.0);
        assert!(entry.target.is_none());
        assert!(!entry.is_valid((0.0, 0.0), 0));
    }

    #[test]
    fn valid_after_render() {
        let mut entry = ContentLayerEntry::new(400.0, 300.0);
        with_target(&mut entry);
        entry.mark_rendered((0.0, 100.0), 5);

        // Same rebuild counter, same offset → valid
        assert!(entry.is_valid((0.0, 100.0), 5));

        // Small scroll within overscan → still valid
        assert!(entry.is_valid((0.0, 200.0), 5)); // 100px delta < 300px overscan
    }

    #[test]
    fn invalid_after_rebuild() {
        let mut entry = ContentLayerEntry::new(400.0, 300.0);
        with_target(&mut entry);
        entry.mark_rendered((0.0, 100.0), 5);

        // Rebuild counter advanced → invalid
        assert!(!entry.is_valid((0.0, 100.0), 6));
        assert!(entry.needs_content_rerender(6));
    }

    #[test]
    fn invalid_when_scroll_past_overscan() {
        let mut entry = ContentLayerEntry::new(400.0, 300.0);
        with_target(&mut entry);
        entry.mark_rendered((0.0, 0.0), 5);

        // Scroll 400px — exceeds 300px overscan
        assert!(!entry.is_valid((0.0, 400.0), 5));
        assert!(entry.needs_offset_rerender((0.0, 400.0)));
    }

    #[test]
    fn texture_dimensions() {
        let entry = ContentLayerEntry::new(400.0, 300.0);
        assert_eq!(entry.texture_width(), 400.0);
        // viewport (300) + 2 * overscan (300) = 900
        assert_eq!(entry.texture_height(), 900.0);
    }

    #[test]
    fn cache_get_or_create() {
        let mut cache = ContentLayerCache::new();
        assert!(cache.is_empty());

        let entry = cache.get_or_create("scroller-1", 400.0, 300.0);
        with_target(entry);
        entry.mark_rendered((0.0, 0.0), 1);

        assert_eq!(cache.len(), 1);
        assert!(cache.get("scroller-1").is_some());
        assert!(cache.get("nonexistent").is_none());
    }

    #[test]
    fn cache_evict_stale() {
        let mut cache = ContentLayerCache::new();

        let e1 = cache.get_or_create("fresh", 400.0, 300.0);
        e1.mark_rendered((0.0, 0.0), 10);

        let e2 = cache.get_or_create("stale", 400.0, 300.0);
        e2.mark_rendered((0.0, 0.0), 1);

        assert_eq!(cache.len(), 2);

        // Evict entries more than 5 rebuilds old
        cache.evict_stale(10, 5);

        assert_eq!(cache.len(), 1);
        assert!(cache.get("fresh").is_some());
        assert!(cache.get("stale").is_none());
    }

    #[test]
    fn source_uv_rect_centered() {
        let mut entry = ContentLayerEntry::new(400.0, 300.0);
        with_target(&mut entry);
        entry.mark_rendered((0.0, 100.0), 1);

        // Texture covers y=[100-300, 100+300+300] = [-200, 700], height=900
        // Viewport at scroll_offset=(0, 100) covers y=[100, 400]
        // In texture space: dy = 100 - (-200) = 300
        // UV: v_min = 300/1024 (power-of-2 texture), v_max = (300+300)/1024
        let uv = entry.source_uv_rect((0.0, 100.0), 512, 1024);
        assert!(uv[0] >= 0.0 && uv[0] <= 1.0, "u_min in range: {}", uv[0]);
        assert!(uv[1] >= 0.0 && uv[1] <= 1.0, "v_min in range: {}", uv[1]);
        assert!(uv[2] >= uv[0], "u_max >= u_min: {} >= {}", uv[2], uv[0]);
        assert!(uv[3] >= uv[1], "v_max >= v_min: {} >= {}", uv[3], uv[1]);
    }
}

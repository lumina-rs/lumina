//! One rendered screen of an in-flight transition, reused across the frames it
//! slides for.
//!
//! A screen transition composites two whole `ViewTree`s over the live main
//! tree. Re-rendering both every frame costs about what the live UI costs,
//! twice — and under a theme whose surfaces carry backdrop blur that is three
//! full renders of a blurred UI per frame.
//!
//! A screen does not change while it slides. Nothing ticks a screen tree's own
//! animations ([`ViewTree::update_screen_transition`] advances only the shared
//! progress spring), and the transient screens receive no pointer events, so
//! the only thing that mutates one is the renderer's SVG resolve pass writing
//! rasterized textures into its styles — which bumps
//! [`ScreenTransition::content_generation`]. So the screen is rendered once,
//! into a target of its own, and every later frame composites that texture at
//! wherever the screen has slid to.
//!
//! # Validity is a level check
//!
//! An entry is valid for a frame iff *everything it was rendered against* still
//! holds: the same transition, the same content generation, and the same target
//! geometry. It is never "did something change this frame?" — the scroll
//! content-layer cache learned that the expensive way, and its plan records
//! why.
//!
//! Nothing here refers to progress. An interactive transition scrubs backwards
//! under a finger and can settle back at 0; none of that changes what a screen
//! *looks* like, only where it sits, and where it sits is the composite's
//! business.
//!
//! [`ViewTree::update_screen_transition`]: crate::layout::ViewTree::update_screen_transition
//! [`ScreenTransition::content_generation`]: crate::layout::ScreenTransition::content_generation

use std::sync::Arc;

use super::resources::ViewTreeTarget;

/// What a screen was rendered against. An entry serves a frame only if the
/// frame agrees with all of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SnapshotKey {
    /// The owning transition's [`id`](crate::layout::ScreenTransition::id) and
    /// [`content_generation`](crate::layout::ScreenTransition::content_generation).
    pub(crate) content: (u64, u64),
    /// The target's size in physical pixels. Folds in viewport resize and DPI
    /// change together: both reach a screen only by changing how large it is
    /// rendered.
    pub(crate) physical_size: (u32, u32),
}

/// One screen's rendered image, and what it was rendered against.
struct ScreenSnapshot<T> {
    target: T,
    key: SnapshotKey,
}

/// The per-layer snapshots live here between frames.
///
/// Generic over what it stores only because the validity model is: the cache
/// never looks inside a target, and a `ViewTreeTarget` cannot be built without a
/// GPU. Keeping the payload abstract is what lets every rule below be pinned by
/// a unit test instead of a golden image.
pub(crate) struct ScreenSnapshotCache<T = Arc<ViewTreeTarget>> {
    /// Indexed by screen layer (back = 0, front = 1). Two entries at most, so a
    /// flat vec of options beats a map.
    entries: Vec<Option<ScreenSnapshot<T>>>,
}

impl<T> Default for ScreenSnapshotCache<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}

impl<T> ScreenSnapshotCache<T> {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// The target to composite `layer` from, if one was rendered against
    /// `key`. `None` means this frame must render the screen.
    pub(crate) fn get(&self, layer: u8, key: SnapshotKey) -> Option<&T> {
        self.entries
            .get(layer as usize)?
            .as_ref()
            .filter(|entry| entry.key == key)
            .map(|entry| &entry.target)
    }

    /// Records a freshly rendered screen. Replaces whatever was there.
    pub(crate) fn insert(&mut self, layer: u8, target: T, key: SnapshotKey) {
        let idx = layer as usize;
        if self.entries.len() <= idx {
            self.entries.resize_with(idx + 1, || None);
        }
        self.entries[idx] = Some(ScreenSnapshot { target, key });
    }

    /// Drops one layer's entry, if it had one.
    ///
    /// Used when a screen turns out not to be reusable: leaving the old entry
    /// behind would let it serve again the moment the screen went static.
    pub(crate) fn remove(&mut self, layer: u8) {
        if let Some(slot) = self.entries.get_mut(layer as usize) {
            *slot = None;
        }
    }

    /// Drops every entry, releasing the targets. Returns whether anything was
    /// dropped — the caller invalidates address-keyed caches on that.
    ///
    /// Called on the first frame with no screen transition. Without it the two
    /// viewport-sized textures of the last transition stay resident for the
    /// life of the compositor; the scroll cache shipped exactly that leak.
    pub(crate) fn clear(&mut self) -> bool {
        let had_any = self.entries.iter().any(Option::is_some);
        self.entries.clear();
        had_any
    }

    /// Number of live entries.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.iter().filter(|e| e.is_some()).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key differing from `base` in exactly one component, so each test names
    /// the single thing it changed.
    fn key(content: (u64, u64), physical_size: (u32, u32)) -> SnapshotKey {
        SnapshotKey {
            content,
            physical_size,
        }
    }

    /// Stand-in for a rendered screen: the cache never looks inside a target,
    /// so the validity model runs without a GPU.
    fn target() -> &'static str {
        "rendered screen"
    }

    fn cache() -> ScreenSnapshotCache<&'static str> {
        ScreenSnapshotCache::new()
    }

    #[test]
    fn a_screen_rendered_against_this_frame_is_served() {
        let mut cache = cache();
        let k = key((7, 0), (1024, 720));
        cache.insert(0, target(), k);
        assert!(cache.get(0, k).is_some());
    }

    #[test]
    fn nothing_is_served_for_a_layer_never_rendered() {
        let cache = cache();
        assert!(cache.get(0, key((7, 0), (1024, 720))).is_none());
        assert!(cache.get(1, key((7, 0), (1024, 720))).is_none());
    }

    #[test]
    fn the_two_screens_do_not_share_an_entry() {
        let mut cache = cache();
        let k = key((7, 0), (1024, 720));
        cache.insert(1, target(), k);
        assert!(
            cache.get(0, k).is_none(),
            "the front screen's image must never serve the back one"
        );
        assert!(cache.get(1, k).is_some());
    }

    #[test]
    fn a_replacement_transition_does_not_inherit_the_old_screens() {
        let mut cache = cache();
        cache.insert(0, target(), key((7, 0), (1024, 720)));
        assert!(
            cache.get(0, key((8, 0), (1024, 720))).is_none(),
            "a new transition reusing layer 0 must re-render, not show the \
             screens it interrupted"
        );
    }

    #[test]
    fn resolving_an_svg_into_a_screen_invalidates_it() {
        let mut cache = cache();
        cache.insert(0, target(), key((7, 0), (1024, 720)));
        assert!(
            cache.get(0, key((7, 1), (1024, 720))).is_none(),
            "a bumped content generation means the screen's pixels changed"
        );
    }

    #[test]
    fn a_resize_or_dpi_change_invalidates_it() {
        let mut cache = cache();
        cache.insert(0, target(), key((7, 0), (1024, 720)));
        assert!(cache.get(0, key((7, 0), (1280, 720))).is_none());
        assert!(
            cache.get(0, key((7, 0), (2048, 1440))).is_none(),
            "the same logical viewport at 2x renders a larger target"
        );
    }

    /// The case a naive edge-triggered cache gets wrong: progress moves every
    /// frame, and none of it means the screen changed.
    #[test]
    fn scrubbing_progress_forward_and_back_to_zero_never_invalidates() {
        let mut cache = cache();
        let k = key((7, 0), (1024, 720));
        cache.insert(0, target(), k);
        // A finger dragging out, past the threshold, and all the way back.
        for _ in 0..64 {
            assert!(
                cache.get(0, k).is_some(),
                "the screen was never re-rendered, so it must still serve"
            );
        }
    }

    #[test]
    fn clearing_releases_every_entry_and_reports_it() {
        let mut cache = cache();
        cache.insert(0, target(), key((7, 0), (1024, 720)));
        cache.insert(1, target(), key((7, 0), (1024, 720)));
        assert_eq!(cache.len(), 2);

        assert!(cache.clear(), "dropping entries must be reported");
        assert_eq!(cache.len(), 0);
        assert!(
            !cache.clear(),
            "clearing an empty cache drops nothing, so callers must not \
             invalidate their address-keyed caches for it every frame"
        );
    }

    /// A screen that turns out not to be reusable — one carrying a continuous
    /// animation — must not leave an entry behind that could serve a frozen
    /// image the moment it went static again.
    #[test]
    fn removing_a_layer_drops_only_that_layer() {
        let mut cache = cache();
        let k = key((7, 0), (1024, 720));
        cache.insert(0, target(), k);
        cache.insert(1, target(), k);

        cache.remove(0);
        assert!(cache.get(0, k).is_none());
        assert!(
            cache.get(1, k).is_some(),
            "one screen re-rendering must not cost the other its image"
        );

        cache.remove(0);
        cache.remove(9);
        assert_eq!(cache.len(), 1, "removing what is not there is a no-op");
    }

    #[test]
    fn re_rendering_a_layer_replaces_its_entry() {
        let mut cache = cache();
        cache.insert(0, target(), key((7, 0), (1024, 720)));
        cache.insert(0, target(), key((7, 1), (1024, 720)));
        assert_eq!(cache.len(), 1, "a layer holds one image, not a history");
        assert!(cache.get(0, key((7, 1), (1024, 720))).is_some());
        assert!(cache.get(0, key((7, 0), (1024, 720))).is_none());
    }
}

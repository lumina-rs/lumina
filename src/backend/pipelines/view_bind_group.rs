//! Bind-group caches keyed by `wgpu::TextureView` identity.

use std::cell::{Cell, RefCell};

/// The bind group built for one texture view, kept until another view is asked
/// for.
///
/// Keyed by the view itself: wgpu compares views by identity, and the cache
/// holds the view it was built for, so the key cannot be reused. A view's
/// address is no key — a texture replaced in place, as an atlas that grows
/// replaces its own, keeps the address while the view behind it changes.
#[derive(Default)]
pub(crate) struct ViewBindGroup(Cell<Option<(wgpu::TextureView, wgpu::BindGroup)>>);

impl ViewBindGroup {
    /// The bind group for `view`: the cached one when it was built for `view`,
    /// else a new one from `build`, which replaces it.
    pub(crate) fn get(
        &self,
        view: &wgpu::TextureView,
        build: impl FnOnce() -> wgpu::BindGroup,
    ) -> wgpu::BindGroup {
        let bind_group = match self.0.take() {
            Some((cached, bind_group)) if cached == *view => bind_group,
            _ => build(),
        };
        self.0.set(Some((view.clone(), bind_group.clone())));
        bind_group
    }

    /// Drops the cached bind group and the view it holds.
    pub(crate) fn clear(&self) {
        self.0.set(None);
    }

    /// How many bind groups are cached: one or none.
    pub(crate) fn len(&self) -> usize {
        let cached = self.0.take();
        let len = usize::from(cached.is_some());
        self.0.set(cached);
        len
    }
}

/// A small bounded cache of bind groups keyed by `wgpu::TextureView` identity
/// (`==`), for pipelines that cycle through several stable targets per frame
/// (such as per-region backdrop blur views).
pub(crate) struct ViewBindGroupPool {
    entries: RefCell<Vec<(wgpu::TextureView, wgpu::BindGroup)>>,
    slots: Cell<usize>,
}

impl ViewBindGroupPool {
    /// Creates an empty pool bounded to `slots` entries.
    pub(crate) fn new(slots: usize) -> Self {
        Self {
            entries: RefCell::new(Vec::new()),
            slots: Cell::new(slots),
        }
    }

    /// Updates the pool's entry count, trimming oldest entries if lowered.
    pub(crate) fn set_slots(&self, slots: usize) {
        self.slots.set(slots);
        let mut entries = self.entries.borrow_mut();
        if entries.len() > slots {
            let excess = entries.len() - slots;
            entries.drain(0..excess);
        }
    }

    /// Returns the cached bind group for `view`, or inserts one from `build`.
    pub(crate) fn get(
        &self,
        view: &wgpu::TextureView,
        build: impl FnOnce() -> wgpu::BindGroup,
    ) -> wgpu::BindGroup {
        let mut entries = self.entries.borrow_mut();
        if let Some((_, bind_group)) = entries.iter().find(|(cached, _)| cached == view) {
            return bind_group.clone();
        }
        let bind_group = build();
        let slots = self.slots.get();
        if slots > 0 {
            if entries.len() >= slots {
                entries.remove(0);
            }
            entries.push((view.clone(), bind_group.clone()));
        }
        bind_group
    }

    /// Drops all cached bind groups and the views they hold.
    pub(crate) fn clear(&self) {
        self.entries.borrow_mut().clear();
    }

    /// Number of currently cached bind groups.
    pub(crate) fn len(&self) -> usize {
        self.entries.borrow().len()
    }
}

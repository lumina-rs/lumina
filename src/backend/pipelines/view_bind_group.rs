//! A bind group cached for the texture view it binds.

use std::cell::Cell;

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

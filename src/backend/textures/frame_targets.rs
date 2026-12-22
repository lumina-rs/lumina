//! Render targets bound as images for one frame.
//!
//! A transformed view tree renders into a pooled offscreen target and is then
//! drawn as an ordinary quad showing that target, so it composites by the
//! same rules as every other quad on every render path. The quad names the
//! target by a [`TextureId`] like any image; the binding lasts until the
//! frame's [`release_frame_targets`](TextureManager::release_frame_targets),
//! because the pool hands the target to someone else next frame.

use super::{Mipmaps, TextureManager};
use crate::api::TextureId;

impl TextureManager {
    /// Binds a render target drawn this frame so a quad can show it, and
    /// returns the id to show it by.
    ///
    /// Ids are reused frame to frame (the frame's first target always gets the
    /// same id), so a frame binding never drains the id space however long the
    /// app runs.
    pub(crate) fn bind_frame_target(
        &mut self,
        device: &wgpu::Device,
        bind_group_layout: &wgpu::BindGroupLayout,
        view: &wgpu::TextureView,
    ) -> TextureId {
        let id = match self.frame_target_ids.get(self.frame_targets_bound) {
            Some(&id) => id,
            None => {
                let id = self.next_id;
                self.next_id += 1;
                self.frame_target_ids.push(id);
                id
            }
        };
        self.frame_targets_bound += 1;
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Frame Target Bind Group"),
            layout: bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(self.sampler_for(Mipmaps::None)),
                },
            ],
        });
        self.bind_groups.insert(id, bind_group);
        TextureId(id)
    }

    /// Unbinds every render target bound this frame. Call it once the frame
    /// is submitted, when the targets go back to their pool; a quad still
    /// naming one samples the pipeline's 1×1 white fallback.
    pub(crate) fn release_frame_targets(&mut self) {
        for id in self.frame_target_ids.iter().take(self.frame_targets_bound) {
            self.bind_groups.remove(id);
        }
        self.frame_targets_bound = 0;
    }

    /// Whether `id` names a render target transiently bound for the current frame.
    pub(crate) fn is_frame_target(&self, id: TextureId) -> bool {
        self.frame_target_ids
            .iter()
            .take(self.frame_targets_bound)
            .any(|&bound| bound == id.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::headless::{HeadlessConfig, HeadlessContext};

    fn gpu() -> HeadlessContext {
        pollster::block_on(HeadlessContext::new(HeadlessConfig::new(16, 16).software()))
            .expect("software GPU for frame target tests")
    }

    fn target(device: &wgpu::Device) -> wgpu::TextureView {
        device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("frame target test texture"),
                size: wgpu::Extent3d {
                    width: 4,
                    height: 4,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&wgpu::TextureViewDescriptor::default())
    }

    #[test]
    fn a_bound_target_draws_until_the_frame_releases_it() {
        let ctx = gpu();
        let layout = ctx
            .texture_bind_group_layout()
            .expect("headless compositor has GPU resources");
        let mut textures = TextureManager::new(ctx.device());

        let id = textures.bind_frame_target(ctx.device(), layout, &target(ctx.device()));
        assert!(textures.bind_group(id).is_some());

        textures.release_frame_targets();
        assert!(textures.bind_group(id).is_none());
    }

    #[test]
    fn frames_reuse_their_ids_in_binding_order() {
        let ctx = gpu();
        let layout = ctx
            .texture_bind_group_layout()
            .expect("headless compositor has GPU resources");
        let mut textures = TextureManager::new(ctx.device());

        let first = [
            textures.bind_frame_target(ctx.device(), layout, &target(ctx.device())),
            textures.bind_frame_target(ctx.device(), layout, &target(ctx.device())),
        ];
        assert_ne!(first[0], first[1]);
        textures.release_frame_targets();

        let second = [
            textures.bind_frame_target(ctx.device(), layout, &target(ctx.device())),
            textures.bind_frame_target(ctx.device(), layout, &target(ctx.device())),
            textures.bind_frame_target(ctx.device(), layout, &target(ctx.device())),
        ];
        assert_eq!(second[..2], first);
        assert!(!first.contains(&second[2]));
    }

    #[test]
    fn frame_targets_never_take_an_images_id() {
        let ctx = gpu();
        let layout = ctx
            .texture_bind_group_layout()
            .expect("headless compositor has GPU resources");
        let mut textures = TextureManager::new(ctx.device());

        let frame = textures.bind_frame_target(ctx.device(), layout, &target(ctx.device()));
        textures.release_frame_targets();
        let image = textures
            .load_rgba(ctx.device(), ctx.queue(), layout, 1, 1, &[255; 4], None)
            .expect("a 1 px texture");

        assert_ne!(image, frame);
        assert!(textures.bind_group(image).is_some());
    }
}

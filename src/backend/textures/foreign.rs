//! Foreign textures: views of textures another renderer owns.
//!
//! A foreign texture binds like a loaded image (same id space, same bind
//! group layout), so any quad can sample it. The manager never writes,
//! resizes or frees it: the producer renders into its texture every frame
//! and hands over a new view when it recreates it.

use std::sync::Arc;

use super::{Mipmaps, TextureManager};
use crate::api::{ForeignTextureError, ForeignTextureId, TextureId};

/// Formats a quad samples in linear light: sRGB-encoded 8-bit, or float.
const SAMPLED_FORMATS: [wgpu::TextureFormat; 3] = [
    wgpu::TextureFormat::Rgba8UnormSrgb,
    wgpu::TextureFormat::Bgra8UnormSrgb,
    wgpu::TextureFormat::Rgba16Float,
];

impl TextureManager {
    /// Registers a view of a texture another renderer draws into, so quads
    /// can sample it.
    ///
    /// The texture must be created on the same device, with
    /// `TextureUsages::TEXTURE_BINDING`, single-sampled 2D, in
    /// `Rgba8UnormSrgb`, `Bgra8UnormSrgb` or `Rgba16Float` — whatever Lumina
    /// renders to. Draw it with
    /// [`Quad::foreign_texture`](crate::Quad::foreign_texture) or
    /// [`View::foreign_texture`](crate::View::foreign_texture).
    ///
    /// # Errors
    ///
    /// The [`ForeignTextureError`] naming the requirement the texture misses.
    pub fn register_foreign(
        &mut self,
        device: &wgpu::Device,
        bind_group_layout: &wgpu::BindGroupLayout,
        view: Arc<wgpu::TextureView>,
    ) -> Result<ForeignTextureId, ForeignTextureError> {
        check_sampleable(&view)?;
        let id = self.next_id;
        self.next_id += 1;
        self.bind_foreign(device, bind_group_layout, id, view);
        Ok(ForeignTextureId(id))
    }

    /// Replaces a foreign texture's view, after its producer recreated the
    /// texture (a resize, say). Every quad and view showing `id` draws the
    /// new one from the next frame.
    ///
    /// # Errors
    ///
    /// [`ForeignTextureError::NotFound`] for an unregistered id, or the error
    /// naming the requirement the new texture misses.
    pub fn update_foreign(
        &mut self,
        device: &wgpu::Device,
        bind_group_layout: &wgpu::BindGroupLayout,
        id: ForeignTextureId,
        view: Arc<wgpu::TextureView>,
    ) -> Result<(), ForeignTextureError> {
        if !self.foreign.contains_key(&id.0) {
            return Err(ForeignTextureError::NotFound { id });
        }
        check_sampleable(&view)?;
        self.bind_foreign(device, bind_group_layout, id.0, view);
        Ok(())
    }

    /// Forgets a foreign texture. Stop showing it first: a quad still naming
    /// it samples the pipeline's 1×1 white fallback texture.
    ///
    /// # Errors
    ///
    /// [`ForeignTextureError::NotFound`] for an unregistered id.
    pub fn unregister_foreign(&mut self, id: ForeignTextureId) -> Result<(), ForeignTextureError> {
        if self.foreign.remove(&id.0).is_none() {
            return Err(ForeignTextureError::NotFound { id });
        }
        self.bind_groups.remove(&id.0);
        Ok(())
    }

    /// Whether `id` names a foreign texture, whose pixels change without
    /// Lumina's knowledge — a cache of anything drawn from it is never valid.
    pub fn is_foreign(&self, id: TextureId) -> bool {
        self.foreign.contains_key(&id.0)
    }

    /// The (width, height) of a foreign texture.
    pub(super) fn foreign_dimensions(&self, id: TextureId) -> Option<(u32, u32)> {
        self.foreign.get(&id.0).map(|view| {
            let texture = view.texture();
            (texture.width(), texture.height())
        })
    }

    fn bind_foreign(
        &mut self,
        device: &wgpu::Device,
        bind_group_layout: &wgpu::BindGroupLayout,
        id: u32,
        view: Arc<wgpu::TextureView>,
    ) {
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Foreign Texture Bind Group"),
            layout: bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(self.sampler_for(Mipmaps::None)),
                },
            ],
        });
        self.bind_groups.insert(id, bind_group);
        self.foreign.insert(id, view);
    }
}

/// Checks the texture behind `view` against what sampling it as a quad's
/// image requires, before wgpu would reject the bind group.
fn check_sampleable(view: &wgpu::TextureView) -> Result<(), ForeignTextureError> {
    let texture = view.texture();
    if !texture
        .usage()
        .contains(wgpu::TextureUsages::TEXTURE_BINDING)
    {
        return Err(ForeignTextureError::MissingTextureBinding);
    }
    if texture.dimension() != wgpu::TextureDimension::D2 || texture.sample_count() != 1 {
        return Err(ForeignTextureError::NotSingleSample2d {
            dimension: texture.dimension(),
            sample_count: texture.sample_count(),
        });
    }
    if !SAMPLED_FORMATS.contains(&texture.format()) {
        return Err(ForeignTextureError::UnsupportedFormat {
            format: texture.format(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::headless::{HeadlessConfig, HeadlessContext};

    fn gpu() -> HeadlessContext {
        pollster::block_on(HeadlessContext::new(HeadlessConfig::new(16, 16).software()))
            .expect("software GPU for foreign texture tests")
    }

    fn view(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        usage: wgpu::TextureUsages,
        sample_count: u32,
        size: (u32, u32),
    ) -> Arc<wgpu::TextureView> {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("foreign test texture"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        Arc::new(texture.create_view(&wgpu::TextureViewDescriptor::default()))
    }

    fn sampled(device: &wgpu::Device, size: (u32, u32)) -> Arc<wgpu::TextureView> {
        view(
            device,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            1,
            size,
        )
    }

    fn layout(ctx: &HeadlessContext) -> &wgpu::BindGroupLayout {
        ctx.texture_bind_group_layout()
            .expect("headless compositor has GPU resources")
    }

    #[test]
    fn a_registered_view_binds_like_an_image() {
        let ctx = gpu();
        let mut textures = TextureManager::new(ctx.device());
        let id = textures
            .register_foreign(ctx.device(), layout(&ctx), sampled(ctx.device(), (8, 4)))
            .expect("sampleable texture registers");

        assert!(textures.is_foreign(id.texture()));
        assert!(textures.bind_group(id.texture()).is_some());
        assert_eq!(textures.dimensions(id.texture()), Some((8, 4)));
    }

    #[test]
    fn foreign_and_owned_textures_share_one_id_space() {
        let ctx = gpu();
        let mut textures = TextureManager::new(ctx.device());
        let owned = textures
            .load_rgba(
                ctx.device(),
                ctx.queue(),
                layout(&ctx),
                1,
                1,
                &[255; 4],
                None,
            )
            .expect("a 1 px texture");
        let foreign = textures
            .register_foreign(ctx.device(), layout(&ctx), sampled(ctx.device(), (2, 2)))
            .expect("registers");

        assert_ne!(owned, foreign.texture());
        assert!(!textures.is_foreign(owned));
    }

    #[test]
    fn update_swaps_the_view_under_the_same_id() {
        let ctx = gpu();
        let mut textures = TextureManager::new(ctx.device());
        let id = textures
            .register_foreign(ctx.device(), layout(&ctx), sampled(ctx.device(), (8, 8)))
            .expect("registers");

        textures
            .update_foreign(
                ctx.device(),
                layout(&ctx),
                id,
                sampled(ctx.device(), (32, 16)),
            )
            .expect("update of a registered id");

        assert_eq!(textures.dimensions(id.texture()), Some((32, 16)));
    }

    #[test]
    fn unregister_forgets_the_binding_and_rejects_a_second_time() {
        let ctx = gpu();
        let mut textures = TextureManager::new(ctx.device());
        let id = textures
            .register_foreign(ctx.device(), layout(&ctx), sampled(ctx.device(), (4, 4)))
            .expect("registers");

        assert_eq!(textures.unregister_foreign(id), Ok(()));
        assert!(!textures.is_foreign(id.texture()));
        assert!(textures.bind_group(id.texture()).is_none());
        assert_eq!(
            textures.unregister_foreign(id),
            Err(ForeignTextureError::NotFound { id })
        );
        assert_eq!(
            textures.update_foreign(
                ctx.device(),
                layout(&ctx),
                id,
                sampled(ctx.device(), (4, 4))
            ),
            Err(ForeignTextureError::NotFound { id })
        );
    }

    #[test]
    fn every_unsampleable_texture_is_refused_with_its_reason() {
        let ctx = gpu();
        let device = ctx.device();
        let mut textures = TextureManager::new(device);
        let usable = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT;

        let unorm = view(device, wgpu::TextureFormat::Rgba8Unorm, usable, 1, (4, 4));
        assert_eq!(
            textures.register_foreign(device, layout(&ctx), unorm),
            Err(ForeignTextureError::UnsupportedFormat {
                format: wgpu::TextureFormat::Rgba8Unorm
            })
        );

        let unbindable = view(
            device,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
            1,
            (4, 4),
        );
        assert_eq!(
            textures.register_foreign(device, layout(&ctx), unbindable),
            Err(ForeignTextureError::MissingTextureBinding)
        );

        let multisampled = view(
            device,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            usable,
            4,
            (4, 4),
        );
        assert_eq!(
            textures.register_foreign(device, layout(&ctx), multisampled),
            Err(ForeignTextureError::NotSingleSample2d {
                dimension: wgpu::TextureDimension::D2,
                sample_count: 4
            })
        );
    }

    #[test]
    fn every_format_lumina_samples_in_linear_light_registers() {
        let ctx = gpu();
        let device = ctx.device();
        let mut textures = TextureManager::new(device);
        let usable = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT;
        for format in SAMPLED_FORMATS {
            let registered = textures.register_foreign(
                device,
                layout(&ctx),
                view(device, format, usable, 1, (4, 4)),
            );
            assert!(registered.is_ok(), "{format:?}: {registered:?}");
        }
    }
}

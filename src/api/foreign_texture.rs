//! Foreign textures: GPU content another renderer draws, shown by a view.
//!
//! A web engine, PDF renderer, terminal or game viewport renders into a
//! texture it owns, on the same `wgpu::Device` as Lumina. Registered, the
//! texture is an image like any other: a view or quad samples it in the SDF
//! pipeline, so it is clipped, rounded, faded, ordered and transformed with
//! the content around it on every render path, with no copy of its pixels.
//!
//! # Renderer API
//!
//! ```ignore
//! // 1. Create the texture in a format Lumina samples in linear light
//! //    (Rgba8UnormSrgb, Bgra8UnormSrgb or Rgba16Float), with
//! //    TEXTURE_BINDING usage, and register a view of it.
//! let texture = device.create_texture(&wgpu::TextureDescriptor {
//!     format: wgpu::TextureFormat::Rgba8UnormSrgb,
//!     usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
//!     // ...
//! });
//! let viewport = renderer.register_foreign_texture(Arc::new(texture.create_view(&Default::default())))?;
//!
//! // 2. Render into it before each frame.
//! renderer.on_pre_render(move |device, queue| my_engine.render(device, queue));
//!
//! // 3. Show it: the view's layout box is where it lands.
//! let content = View::new().foreign_texture(viewport).flex(1.0);
//! ```
//!
//! On resize the producer recreates its texture and hands the new view to
//! [`Renderer::update_foreign_texture`](crate::Renderer::update_foreign_texture);
//! the id, and every view showing it, stay valid.
//!
//! # Compositor API
//!
//! Without a `Renderer`, register the view on the
//! [`TextureManager`](crate::TextureManager) passed to the compositor's render
//! calls ([`TextureManager::register_foreign`](crate::TextureManager::register_foreign))
//! and draw it with [`Quad::foreign_texture`](crate::Quad::foreign_texture).

use crate::api::TextureId;

/// A texture another renderer owns and draws into, registered for Lumina to
/// sample.
///
/// Show it with [`View::foreign_texture`](crate::View::foreign_texture) or
/// [`Quad::foreign_texture`](crate::Quad::foreign_texture). Unlike a
/// [`TextureId`], whose pixels Lumina uploaded, a foreign texture's pixels
/// change whenever its producer renders, so content caches never hold it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ForeignTextureId(pub(crate) u32);

impl ForeignTextureId {
    /// The texture binding a quad samples. It shares the
    /// [`TextureManager`](crate::TextureManager)'s id space with owned textures.
    pub(crate) fn texture(self) -> TextureId {
        TextureId(self.0)
    }
}

/// Why a foreign texture could not be registered or updated.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ForeignTextureError {
    /// The SDF pipeline works in linear light, which sampling gives only for
    /// sRGB-encoded 8-bit and float formats; a plain UNORM texture would be
    /// read as linear and drawn too bright.
    UnsupportedFormat {
        /// The texture's format.
        format: wgpu::TextureFormat,
    },
    /// The texture lacks `TextureUsages::TEXTURE_BINDING`, so no shader can
    /// sample it.
    MissingTextureBinding,
    /// Only a single-sampled 2D texture can be drawn as a quad's image.
    NotSingleSample2d {
        /// The texture's dimension.
        dimension: wgpu::TextureDimension,
        /// The texture's sample count.
        sample_count: u32,
    },
    /// No foreign texture is registered under this id.
    NotFound {
        /// The unknown id.
        id: ForeignTextureId,
    },
    /// The compositor has no GPU resources yet, so there is no texture binding
    /// layout to register against.
    CompositorNotInitialized,
}

impl core::fmt::Display for ForeignTextureError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::UnsupportedFormat { format } => write!(
                f,
                "foreign texture format {format:?} is not sampled in linear light; \
                 use Rgba8UnormSrgb, Bgra8UnormSrgb or Rgba16Float"
            ),
            Self::MissingTextureBinding => write!(
                f,
                "foreign texture lacks TextureUsages::TEXTURE_BINDING, so it cannot be sampled"
            ),
            Self::NotSingleSample2d {
                dimension,
                sample_count,
            } => write!(
                f,
                "foreign texture must be single-sampled 2D, got {dimension:?} with \
                 {sample_count} samples"
            ),
            Self::NotFound { id } => write!(f, "no foreign texture is registered as {id:?}"),
            Self::CompositorNotInitialized => write!(
                f,
                "the compositor has no GPU resources yet; register foreign textures after it \
                 is created"
            ),
        }
    }
}

impl std::error::Error for ForeignTextureError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreign_texture_id_names_its_texture_binding() {
        assert_eq!(ForeignTextureId(7).texture(), TextureId(7));
    }

    #[test]
    fn unsupported_format_names_the_format_and_the_ones_that_work() {
        let msg = ForeignTextureError::UnsupportedFormat {
            format: wgpu::TextureFormat::Bgra8Unorm,
        }
        .to_string();
        assert!(msg.contains("Bgra8Unorm "), "{msg}");
        assert!(msg.contains("Rgba8UnormSrgb"), "{msg}");
        assert!(msg.contains("Rgba16Float"), "{msg}");
    }

    #[test]
    fn not_single_sample_2d_reports_what_it_got() {
        let msg = ForeignTextureError::NotSingleSample2d {
            dimension: wgpu::TextureDimension::D3,
            sample_count: 4,
        }
        .to_string();
        assert!(msg.contains("D3"), "{msg}");
        assert!(msg.contains("4 samples"), "{msg}");
    }

    #[test]
    fn remaining_errors_say_what_went_wrong() {
        assert!(
            ForeignTextureError::MissingTextureBinding
                .to_string()
                .contains("TEXTURE_BINDING")
        );
        assert!(
            ForeignTextureError::NotFound {
                id: ForeignTextureId(42)
            }
            .to_string()
            .contains("ForeignTextureId(42)")
        );
        assert!(
            ForeignTextureError::CompositorNotInitialized
                .to_string()
                .contains("no GPU resources")
        );
    }
}

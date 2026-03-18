//! Foreign texture registration and compositing support.
//!
//! Foreign textures are GPU textures created and rendered to by external code
//! (web engines, PDF viewers, terminals, game viewports) that Lumina composites
//! into the scene without owning or managing the texture.
//!
//! # Architecture
//!
//! The foreign renderer and Lumina share the same `wgpu::Device`. The foreign
//! renderer writes to a GPU texture, and Lumina composites that texture into
//! the correct viewport area using the blit pipeline. No CPU readback. No pixel
//! copies.
//!
//! # Renderer API (recommended)
//!
//! For applications using [`Renderer`](crate::Renderer), foreign texture
//! viewports are positioned automatically when a [`View`](crate::View) has
//! [`foreign_texture()`](crate::View::foreign_texture) set:
//!
//! ```ignore
//! // 1. Register the foreign texture
//! let format = renderer.render_target_format();
//! let texture = device.create_texture(&wgpu::TextureDescriptor { format, /* ... */ });
//! let view = Arc::new(texture.create_view(&Default::default()));
//! let foreign_id = renderer.register_foreign_texture(view, (1280, 720), format)?;
//!
//! // 2. Sync foreign content before each frame
//! renderer.on_pre_render(move |device, queue| {
//!     my_engine.render(device, queue)  // returns Option<CommandBuffer>
//! });
//!
//! // 3. Associate with a View — layout sets the dest_rect automatically
//! let content_view = View::new()
//!     .foreign_texture(foreign_id)
//!     .flex(1.0);
//!
//! // 4. Render — compositing happens automatically in Frame::present()
//! renderer.frame(clear, time)?
//!     .animated_view_tree(&mut tree)
//!     .present()?;
//! ```
//!
//! # Compositor API (advanced)
//!
//! Game engines and OS shells using [`Compositor`](crate::Compositor) directly
//! can construct [`ForeignComposite`] values and call
//! [`Compositor::composite_foreign_textures()`](crate::Compositor::composite_foreign_textures):
//!
//! ```ignore
//! let composite = ForeignComposite {
//!     view: foreign_texture_view,
//!     dest_rect: [100.0, 50.0, 800.0, 600.0],
//!     opacity: 1.0,
//!     z_index: 0.0,
//! };
//! compositor.composite_foreign_textures(device, &mut encoder, output, vec![composite], viewport)?;
//! ```

use std::sync::Arc;

/// Unique identifier for a foreign texture registered with the renderer.
///
/// Unlike [`TextureId`](crate::TextureId), which identifies textures owned by
/// [`TextureManager`](crate::TextureManager), a `ForeignTextureId` refers to a
/// texture created and managed by external code. Lumina only borrows the
/// texture view for compositing.
///
/// `ForeignTextureId` is [`Copy`] and cheap to pass around.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ForeignTextureId(pub(crate) u32);

/// A registered foreign texture that Lumina can composite into the scene.
///
/// The application owns the underlying `wgpu::Texture` and is responsible for:
/// - Creating it on the same `wgpu::Device` as the renderer
/// - Rendering content to it before each frame (via the pre-render callback)
/// - Recreating it when the size or format changes
///
/// Lumina holds an `Arc<wgpu::TextureView>` for reading during compositing.
#[derive(Debug)]
pub(crate) struct ForeignTextureEntry {
    /// The GPU texture view for sampling during compositing.
    pub view: Arc<wgpu::TextureView>,
    /// Size in physical pixels (width, height).
    pub size: (u32, u32),
    /// Texture format (must match renderer's render target format).
    pub format: wgpu::TextureFormat,
    /// Screen-space destination rectangle [x, y, width, height] in logical pixels.
    /// Set when a View with this foreign texture is laid out.
    pub dest_rect: Option<[f32; 4]>,
    /// Opacity for compositing (0.0 to 1.0).
    pub opacity: f32,
    /// Z-index for layering with other content.
    pub z_index: f32,
}

/// Error when registering a foreign texture with an incompatible format.
///
/// The foreign renderer must create its texture in the same format as the
/// renderer's current render target. When Lumina switches modes (e.g., SDR to
/// HDR), a `ViewportEvent::Reconfigure` will notify the foreign renderer to
/// recreate its texture in the new format.
#[derive(Debug, Clone, PartialEq)]
pub enum ForeignTextureError {
    /// Foreign texture format doesn't match the renderer's render target format.
    FormatMismatch {
        /// The renderer's expected format.
        expected: wgpu::TextureFormat,
        /// The format provided by the foreign renderer.
        got: wgpu::TextureFormat,
    },
    /// The specified foreign texture ID was not found.
    NotFound {
        /// The ID that was not found.
        id: ForeignTextureId,
    },
}

impl core::fmt::Display for ForeignTextureError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::FormatMismatch { expected, got } => {
                write!(
                    f,
                    "foreign texture format mismatch: expected {expected:?}, got {got:?}"
                )
            }
            Self::NotFound { id } => {
                write!(f, "foreign texture not found: {:?}", id)
            }
        }
    }
}

impl std::error::Error for ForeignTextureError {}

/// Describes a foreign texture to composite during a frame.
///
/// Used by the compositor to blit a foreign texture to a specific
/// screen-space rectangle. Applications using the `Renderer` API don't
/// need this directly — use [`Renderer::register_foreign_texture()`] instead.
/// Compositor-level users (game engines, OS shells) can construct these
/// manually for `Compositor::composite_foreign_textures()`.
#[derive(Debug, Clone)]
pub struct ForeignComposite {
    /// The texture view to sample from.
    pub view: Arc<wgpu::TextureView>,
    /// Destination rectangle [x, y, width, height] in logical pixels.
    pub dest_rect: [f32; 4],
    /// Compositing opacity.
    pub opacity: f32,
    /// Z-index for ordering with other content.
    pub z_index: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreign_texture_id_is_copy() {
        let id = ForeignTextureId(1);
        let id2 = id;
        assert_eq!(id, id2);
    }

    #[test]
    fn foreign_texture_id_hash() {
        use std::collections::HashSet;
        let mut set = HashSet::new();
        set.insert(ForeignTextureId(1));
        set.insert(ForeignTextureId(2));
        set.insert(ForeignTextureId(1)); // duplicate
        assert_eq!(set.len(), 2);
    }

    #[test]
    fn foreign_texture_error_display() {
        let err = ForeignTextureError::FormatMismatch {
            expected: wgpu::TextureFormat::Bgra8UnormSrgb,
            got: wgpu::TextureFormat::Rgba16Float,
        };
        let msg = format!("{err}");
        assert!(msg.contains("format mismatch"));
        assert!(msg.contains("Bgra8UnormSrgb"));
        assert!(msg.contains("Rgba16Float"));
    }

    #[test]
    fn foreign_texture_error_not_found_display() {
        let err = ForeignTextureError::NotFound {
            id: ForeignTextureId(42),
        };
        let msg = format!("{err}");
        assert!(msg.contains("not found"));
    }
}

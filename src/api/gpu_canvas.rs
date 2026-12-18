//! Layout-managed GPU canvas targets that compose as [`View`](crate::View)s.
//!
//! Where [`View::foreign_texture`](crate::View::foreign_texture) expects the
//! caller to allocate, resize, register, and update a `wgpu::Texture` on its
//! own, [`GpuCanvas`] closes that lifecycle loop inside Lumina:
//!
//! 1. Create a [`GpuCanvas`] once (beside your [`Signal`](crate::Signal)s) with
//!    a paint closure receiving [`CanvasContext`].
//! 2. Attach it to a [`View`](crate::View) with
//!    [`View::gpu_canvas`](crate::View::gpu_canvas) (cloning the handle is
//!    cheap, and preserves its identity and backing texture across rebuilds).
//! 3. After layout, the resolve pass (`Renderer::resolve_images` /
//!    `HeadlessContext::resolve_images`) allocates or resizes the backing
//!    texture to the view's physical box (clamped to the device's texture
//!    limit), and before the frame composites Lumina invokes the painter into
//!    the frame's own command encoder — on both windowed
//!    [`Renderer`](crate::Renderer) and [`HeadlessContext`](crate::HeadlessContext).
//! 4. When no view displays the canvas anymore, the backing GPU texture and
//!    bind group are freed automatically on the next frame.
//!
//! # Example
//!
//! ```ignore
//! use lumina::{CanvasContext, GpuCanvas, View};
//!
//! let canvas = GpuCanvas::new(|cx: &mut CanvasContext<'_>| {
//!     let _pass = cx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
//!         label: Some("Chart Pass"),
//!         color_attachments: &[Some(wgpu::RenderPassColorAttachment {
//!             view: cx.target,
//!             resolve_target: None,
//!             ops: wgpu::Operations {
//!                 load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.1, g: 0.2, b: 0.4, a: 1.0 }),
//!                 store: wgpu::StoreOp::Store,
//!             },
//!             depth_slice: None,
//!         })],
//!         ..Default::default()
//!     });
//! });
//!
//! let view = View::new()
//!     .gpu_canvas(canvas.clone())
//!     .with_style(|s| s.flex_grow(1.0));
//! ```

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Pixel format of a [`GpuCanvas`]'s backing texture.
///
/// Every variant is sampled by Lumina's SDF pipeline in linear light
/// (hardware sRGB decode for the 8-bit sRGB formats, linear floats for
/// [`Rgba16Float`](Self::Rgba16Float)).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CanvasFormat {
    /// 8-bit RGBA with sRGB transfer (`wgpu::TextureFormat::Rgba8UnormSrgb`).
    ///
    /// Default: portable across Vulkan, Metal, DX12, OpenGL ES, and WebGPU.
    #[default]
    Rgba8Srgb,
    /// 8-bit BGRA with sRGB transfer (`wgpu::TextureFormat::Bgra8UnormSrgb`).
    Bgra8Srgb,
    /// 16-bit floating-point linear RGBA (`wgpu::TextureFormat::Rgba16Float`),
    /// for HDR content.
    Rgba16Float,
}

impl CanvasFormat {
    /// Converts this format to the corresponding [`wgpu::TextureFormat`].
    #[inline]
    pub const fn to_wgpu(self) -> wgpu::TextureFormat {
        match self {
            Self::Rgba8Srgb => wgpu::TextureFormat::Rgba8UnormSrgb,
            Self::Bgra8Srgb => wgpu::TextureFormat::Bgra8UnormSrgb,
            Self::Rgba16Float => wgpu::TextureFormat::Rgba16Float,
        }
    }
}

/// Stable identity of a [`GpuCanvas`], shared across clones and view rebuilds.
///
/// Backing GPU textures are keyed by this id so rebuilding a view tree reuses
/// the existing texture without reallocating.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GpuCanvasId(u64);

impl GpuCanvasId {
    fn next() -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        Self(NEXT_ID.fetch_add(1, Ordering::Relaxed))
    }

    /// Raw numeric identifier (unique within the process).
    #[inline]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// GPU resources and laid-out geometry handed to a [`GpuCanvas`] painter.
///
/// Passes encoded onto [`encoder`](Self::encoder) execute in the same queue
/// submission before Lumina's SDF pass samples [`target`](Self::target), so
/// resource barriers are automatic and there is no extra copy.
///
/// Lumina samples `target` as straight-alpha linear colour (`ImageFit::Fill`),
/// matching [`View::foreign_texture`](crate::View::foreign_texture). If the
/// canvas content has not changed and [`resized`](Self::resized) is `false`,
/// return without recording a pass — `target` retains its pixels from the
/// previous frame.
#[non_exhaustive]
pub struct CanvasContext<'a> {
    /// Shared GPU device for creating pipelines, buffers, and auxiliary
    /// targets (such as an MSAA colour attachment).
    pub device: &'a wgpu::Device,
    /// Shared command queue for buffer and texture uploads.
    pub queue: &'a wgpu::Queue,
    /// Frame command encoder; record render or compute passes targeting
    /// [`target`](Self::target) here.
    pub encoder: &'a mut wgpu::CommandEncoder,
    /// Backing 2D single-sampled texture view
    /// (`RENDER_ATTACHMENT | TEXTURE_BINDING`).
    pub target: &'a wgpu::TextureView,
    /// Backing texture width in physical pixels (at least `1`, clamped to the
    /// device's `max_texture_dimension_2d`).
    pub width: u32,
    /// Backing texture height in physical pixels (at least `1`, clamped to the
    /// device's `max_texture_dimension_2d`).
    pub height: u32,
    /// Laid-out view dimensions `[width, height]` in logical pixels.
    pub logical_size: [f32; 2],
    /// Effective pixels per logical pixel (folding DPI scale, ancestor
    /// `subtree_scale`, and any device-limit clamping).
    pub scale_factor: f32,
    /// Concrete [`wgpu::TextureFormat`] of [`target`](Self::target).
    pub format: wgpu::TextureFormat,
    /// `true` on the first draw or whenever [`width`](Self::width),
    /// [`height`](Self::height), or [`format`](Self::format) changed since the
    /// previous draw. When `true`, `target` is freshly allocated and its
    /// contents are undefined until cleared or overwritten.
    pub resized: bool,
    /// Frame animation time in seconds (paced wall-clock time in windowed
    /// apps, deterministic virtual time in headless captures).
    pub time: f64,
}

type CanvasPaintFn = dyn FnMut(&mut CanvasContext<'_>) + 'static;

/// A layout-managed GPU render target that composes as a [`View`](crate::View).
///
/// Cheaply cloneable (`Rc`-backed) with a stable [`GpuCanvasId`]: construct
/// once outside your view builder, configure with [`with_format`](Self::with_format)
/// or [`continuous`](Self::continuous), and clone into
/// [`View::gpu_canvas`](crate::View::gpu_canvas) on each rebuild. The painter
/// closure lives inside the handle across rebuilds so pipelines, vertex
/// buffers, and auxiliary MSAA textures persist naturally.
#[derive(Clone)]
pub struct GpuCanvas {
    id: GpuCanvasId,
    format: CanvasFormat,
    continuous: bool,
    painter: Rc<RefCell<Box<CanvasPaintFn>>>,
}

impl GpuCanvas {
    /// Creates a new GPU canvas backed by `painter`.
    ///
    /// Defaults to [`CanvasFormat::Rgba8Srgb`] and on-demand rendering
    /// (`continuous = false`, so idle apps stay asleep until input, signals,
    /// or layout changes trigger a frame).
    pub fn new(painter: impl FnMut(&mut CanvasContext<'_>) + 'static) -> Self {
        Self {
            id: GpuCanvasId::next(),
            format: CanvasFormat::default(),
            continuous: false,
            painter: Rc::new(RefCell::new(Box::new(painter))),
        }
    }

    /// Selects the backing texture's pixel format.
    #[inline]
    pub const fn with_format(mut self, format: CanvasFormat) -> Self {
        self.format = format;
        self
    }

    /// Marks this canvas as continuously animating (e.g. live waveforms,
    /// streaming charts, 3D viewports).
    ///
    /// When `true`, `ViewTree::has_continuous_animations()` returns `true`
    /// while this canvas is mounted, keeping frame pacers rendering while the
    /// window is visible and pausing automatically when occluded.
    #[inline]
    pub const fn continuous(mut self, continuous: bool) -> Self {
        self.continuous = continuous;
        self
    }

    /// Returns this canvas's stable identity.
    #[inline]
    pub const fn id(&self) -> GpuCanvasId {
        self.id
    }

    /// Returns the requested backing texture format.
    #[inline]
    pub const fn format(&self) -> CanvasFormat {
        self.format
    }

    /// Returns whether this canvas requests continuous per-refresh rendering.
    #[inline]
    pub const fn is_continuous(&self) -> bool {
        self.continuous
    }

    /// Invokes the painter callback against `cx`.
    ///
    /// Logs and skips rather than panicking if the painter is already borrowed
    /// re-entrantly.
    pub(crate) fn paint(&self, cx: &mut CanvasContext<'_>) {
        match self.painter.try_borrow_mut() {
            Ok(mut painter) => painter(cx),
            Err(_) => {
                tracing::warn!(
                    canvas = self.id.0,
                    "GpuCanvas painter already borrowed; skipping paint"
                );
            }
        }
    }
}

impl fmt::Debug for GpuCanvas {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GpuCanvas")
            .field("id", &self.id)
            .field("format", &self.format)
            .field("continuous", &self.continuous)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clones_share_stable_id_and_distinct_canvases_differ() {
        let a = GpuCanvas::new(|_| {});
        let a_clone = a.clone();
        let b = GpuCanvas::new(|_| {});

        assert_eq!(a.id(), a_clone.id());
        assert_ne!(a.id(), b.id());
    }

    #[test]
    fn defaults_and_builders_configure_format_and_continuous() {
        let canvas = GpuCanvas::new(|_| {});
        assert_eq!(canvas.format(), CanvasFormat::Rgba8Srgb);
        assert_eq!(
            canvas.format().to_wgpu(),
            wgpu::TextureFormat::Rgba8UnormSrgb
        );
        assert!(!canvas.is_continuous());

        let hdr = canvas
            .with_format(CanvasFormat::Rgba16Float)
            .continuous(true);
        assert_eq!(hdr.format(), CanvasFormat::Rgba16Float);
        assert_eq!(hdr.format().to_wgpu(), wgpu::TextureFormat::Rgba16Float);
        assert!(hdr.is_continuous());

        assert_eq!(
            CanvasFormat::Bgra8Srgb.to_wgpu(),
            wgpu::TextureFormat::Bgra8UnormSrgb
        );
    }
}

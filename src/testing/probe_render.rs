//! Renders a probe under a glass element at a capture's exact geometry.
//!
//! The renderer knows nothing about where a reference frame came from: it
//! takes a [`ProbeImage`], a [`Material`], and the logical size, scale and
//! element rectangle recorded with the reference, and returns Lumina's
//! frame at the same physical size so the two can be compared pixel for
//! pixel.

use crate::api::TextureId;
use crate::api::design::Radius;
use crate::api::{Color, ImageFit};
use crate::backend::headless::{HeadlessConfig, HeadlessContext, HeadlessError};
use crate::backend::materials::Material;
use crate::backend::pipelines::PipelineSet;
use crate::backend::textures::TextureManager;
use crate::compositor::{AutoBackdropRequest, Compositor, CompositorError};
use crate::testing::probe::ProbeImage;
use crate::{Quad, Style};

/// Why a probe could not be rendered.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ProbeRenderError {
    /// The headless GPU context failed.
    #[error("headless error: {0}")]
    Headless(#[from] HeadlessError),
    /// The compositor failed to build or render.
    #[error("compositor error: {0}")]
    Compositor(#[from] CompositorError),
    /// The probe image could not be uploaded.
    #[error("texture error: {0}")]
    Texture(#[from] crate::backend::textures::TextureError),
    /// The probe image is not at the geometry's physical size.
    #[error("probe is {probe_width}x{probe_height} but the geometry is {width}x{height} physical")]
    SizeMismatch {
        /// Probe width.
        probe_width: u32,
        /// Probe height.
        probe_height: u32,
        /// Expected width.
        width: u32,
        /// Expected height.
        height: u32,
    },
}

/// The glass element's placement in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ElementRect {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub width: f32,
    /// Height.
    pub height: f32,
    /// Uniform corner radius.
    pub radius: f32,
}

/// Window and element geometry a probe was captured at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProbeGeometry {
    /// Window content width in logical pixels.
    pub width: u32,
    /// Window content height in logical pixels.
    pub height: u32,
    /// Device pixels per logical pixel.
    pub scale: f32,
    /// Where the glass element sits.
    pub element: ElementRect,
}

impl ProbeGeometry {
    /// Physical size of the frame: logical size times scale, rounded.
    pub fn physical_size(&self) -> (u32, u32) {
        (
            (self.width as f32 * self.scale).round() as u32,
            (self.height as f32 * self.scale).round() as u32,
        )
    }

    /// The element's bounds in physical pixels, clamped to the frame.
    pub fn element_physical(&self) -> PixelRect {
        let (fw, fh) = self.physical_size();
        let e = self.element;
        let x0 = ((e.x * self.scale).floor().max(0.0) as u32).min(fw);
        let y0 = ((e.y * self.scale).floor().max(0.0) as u32).min(fh);
        let x1 = (((e.x + e.width) * self.scale).ceil().max(0.0) as u32).min(fw);
        let y1 = (((e.y + e.height) * self.scale).ceil().max(0.0) as u32).min(fh);
        PixelRect {
            x: x0,
            y: y0,
            width: x1.saturating_sub(x0),
            height: y1.saturating_sub(y0),
        }
    }
}

/// An axis-aligned region of a frame in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelRect {
    /// Left edge.
    pub x: u32,
    /// Top edge.
    pub y: u32,
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
}

impl PixelRect {
    /// Grows the rect by `margin` on every side, clamped to `(width, height)`.
    pub fn expanded(self, margin: u32, width: u32, height: u32) -> Self {
        let x = self.x.saturating_sub(margin);
        let y = self.y.saturating_sub(margin);
        let x1 = (self.x + self.width).saturating_add(margin).min(width);
        let y1 = (self.y + self.height).saturating_add(margin).min(height);
        Self {
            x,
            y,
            width: x1.saturating_sub(x),
            height: y1.saturating_sub(y),
        }
    }
}

/// Headless renderer that mirrors a reference capture's geometry.
pub struct ProbeRenderer {
    ctx: HeadlessContext,
    compositor: Compositor,
    textures: TextureManager,
    geometry: ProbeGeometry,
}

impl ProbeRenderer {
    /// Creates a renderer for one capture geometry. The frame is rendered
    /// into an sRGB 8-bit target, matching an sRGB reference capture.
    pub async fn new(geometry: ProbeGeometry) -> Result<Self, ProbeRenderError> {
        let (pw, ph) = geometry.physical_size();
        let ctx = HeadlessContext::new(HeadlessConfig::new(pw, ph)).await?;
        let compositor = Compositor::builder()
            .size(pw, ph)
            .scale(geometry.scale)
            // Every blur algorithm: the planner escalates Kawase to the
            // dual-filter pyramid for large σ, and a missing pipeline would
            // silently clamp the blur under measurement.
            .prewarm(PipelineSet::all())
            .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())?;
        let textures = TextureManager::new(ctx.device());
        Ok(Self {
            ctx,
            compositor,
            textures,
            geometry,
        })
    }

    /// The geometry this renderer was built for.
    pub fn geometry(&self) -> ProbeGeometry {
        self.geometry
    }

    /// Name of the GPU rendering the frames, for the report header.
    pub fn adapter_name(&self) -> String {
        self.adapter_info().name.clone()
    }

    /// The GPU rendering the frames, for golden provenance.
    pub fn adapter_info(&self) -> &wgpu::AdapterInfo {
        self.ctx.adapter_info()
    }

    /// Renders `probe` full-window under a glass element with `material`.
    ///
    /// The probe must be at the geometry's physical size, so one texel lands
    /// on one device pixel. Returns the frame at that same size.
    pub fn render(
        &mut self,
        probe: &ProbeImage,
        material: &Material,
    ) -> Result<ProbeImage, ProbeRenderError> {
        let (pw, ph) = self.geometry.physical_size();
        if (probe.width, probe.height) != (pw, ph) {
            return Err(ProbeRenderError::SizeMismatch {
                probe_width: probe.width,
                probe_height: probe.height,
                width: pw,
                height: ph,
            });
        }
        let layout = self
            .compositor
            .texture_bind_group_layout()
            .ok_or(CompositorError::NotInitialized)?;
        let texture = self.textures.load_rgba(
            self.ctx.device(),
            self.ctx.queue(),
            layout,
            probe.width,
            probe.height,
            &probe.rgba,
            Some("probe backdrop"),
        )?;

        let g = self.geometry;
        let quads = [
            Quad::new()
                .at(0.0, 0.0)
                .size(g.width as f32, g.height as f32)
                .color(Color::WHITE)
                .with_texture(texture, 1.0)
                .image_fit(ImageFit::Fill),
            Quad::new()
                .at(g.element.x, g.element.y)
                .size(g.element.width, g.element.height)
                .z(1.0)
                .with_style(
                    Style::new()
                        .background(Color::TRANSPARENT)
                        .corner_radius(Radius::Px(g.element.radius))
                        .with_material(material.clone()),
                ),
        ];

        let mut encoder =
            self.ctx
                .device()
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("probe render"),
                });
        let result = self.compositor.render_with_auto_backdrop(
            self.ctx.device(),
            self.ctx.queue(),
            AutoBackdropRequest {
                encoder: &mut encoder,
                output: &self.ctx.render_target().view,
                quads: &quads,
                clear_color: wgpu::Color::BLACK,
                time: 0.0,
                texture: None,
                textures: Some(&self.textures),
                cursor: None,
            },
        );
        self.ctx.queue().submit(std::iter::once(encoder.finish()));
        let rgba = match result {
            Ok(()) => self.ctx.read_pixels()?,
            Err(e) => {
                self.release(texture);
                return Err(e.into());
            }
        };
        self.release(texture);
        Ok(ProbeImage {
            width: pw,
            height: ph,
            rgba,
        })
    }

    /// Frees the per-render backdrop texture; a failed removal only means
    /// it was never registered, which cannot happen for an id we just got.
    fn release(&mut self, texture: TextureId) {
        let _ = self.textures.remove(texture);
    }
}

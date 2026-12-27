//! Feedback rendering helpers.
//!
//! This module contains helper functions for rendering to feedback target buffers.
//! Feedback effects create trails/motion blur by blending current frame with previous frames.

#![allow(clippy::too_many_arguments)]

#[cfg(feature = "text")]
use crate::api::text_content::VibrantTextConfig;
#[cfg(feature = "text")]
use crate::compositor::compositor::GlyphSource;
use crate::compositor::error::CompositorError;
use crate::compositor::resources::CompositorResources;

#[cfg(feature = "text")]
use super::glyph_draw::{GlyphDrawKind, GlyphPassSpec, PlainGlyphSource, draw_glyph_pass};
#[cfg(feature = "text")]
use super::{InstanceRange, Viewport};

use crate::compositor::gpu_timestamps::GpuTimestamps;
#[cfg(feature = "text")]
use crate::compositor::gpu_timestamps::with_timestamped_pass;

/// Renders a batch of quads to feedback target buffer.
pub(super) fn render_quad_batch_to_feedback_target(
    resources: &mut CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    start: u32,
    count: u32,
    target_opaque: bool,
    frame_uniforms: &crate::backend::pipelines::SdfFrameUniforms,
    frame_bind_group: &wgpu::BindGroup,
    texture: Option<&wgpu::BindGroup>,
    textures: Option<&crate::backend::textures::TextureManager>,
    instances: &[crate::backend::buffers::QuadInstance],
    viewport: super::Viewport,
    gpu_timestamps: Option<&GpuTimestamps>,
) -> Result<(), CompositorError> {
    use crate::compositor::blend_draw::{
        BlendDrawParams, QuadBufferSlot, draw_blended_quad_ranges,
    };

    let ranges = [(start, count)];
    draw_blended_quad_ranges(
        resources,
        device,
        encoder,
        BlendDrawParams {
            target,
            target_size: (viewport.width, viewport.height),
            target_opaque,
            load_op: wgpu::LoadOp::Load,
            scissor: None,
            explicit_viewport: None,
            stencil: None,
            frame_uniforms,
            frame_bind_group,
            buffer_slot: QuadBufferSlot::Background,
            instance_base: 0,
            instances,
            ranges: &ranges,
            scale: viewport.scale,
            instances_are_physical: false,
            textures,
            fallback_texture: texture,
            pass_label: "Feedback Quad Batch",
            profiler_label: "feedback_quad_batch",
            gpu_timestamps,
        },
    )?;

    Ok(())
}

#[cfg(feature = "text")]
fn draw_feedback_glyphs(
    resources: &CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    label: &'static str,
    gpu_timestamps: Option<&GpuTimestamps>,
    profiler_label: &'static str,
    range: InstanceRange,
    viewport: Viewport,
    plane_3d: Option<crate::math::transform3d::PlaneTransform3D>,
    kind: GlyphDrawKind<'_>,
) -> Result<(), CompositorError> {
    if range.count == 0 {
        return Ok(());
    }
    with_timestamped_pass(
        gpu_timestamps,
        profiler_label,
        encoder,
        |encoder, timestamp_writes| {
            draw_glyph_pass(
                resources,
                device,
                encoder,
                GlyphPassSpec {
                    label,
                    target,
                    load_op: wgpu::LoadOp::Load,
                    width: viewport.width,
                    height: viewport.height,
                    viewport_offset: [0.0, 0.0],
                    explicit_viewport: false,
                    scissor_rect: None,
                    instances: range.start..range.start + range.count,
                    plane_3d,
                    kind,
                },
                timestamp_writes,
            )
        },
    )
}

/// Renders plain text instances to feedback target buffer.
#[cfg(feature = "text")]
#[allow(clippy::too_many_arguments)]
pub(super) fn render_text_instance_range_to_feedback_target(
    resources: &CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    range: InstanceRange,
    viewport: Viewport,
    gpu_timestamps: Option<&GpuTimestamps>,
    plane_3d: Option<crate::math::transform3d::PlaneTransform3D>,
) -> Result<(), CompositorError> {
    draw_feedback_glyphs(
        resources,
        device,
        encoder,
        target,
        "Feedback Text Batch",
        gpu_timestamps,
        "feedback_text",
        range,
        viewport,
        plane_3d,
        GlyphDrawKind::Plain {
            source: PlainGlyphSource::Frame,
        },
    )
}

/// Renders RGBA color glyph instances to a feedback target buffer.
#[cfg(feature = "text")]
#[allow(clippy::too_many_arguments)]
pub(super) fn render_color_text_instance_range_to_feedback_target(
    resources: &CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    range: InstanceRange,
    viewport: Viewport,
    gpu_timestamps: Option<&GpuTimestamps>,
    plane_3d: Option<crate::math::transform3d::PlaneTransform3D>,
) -> Result<(), CompositorError> {
    draw_feedback_glyphs(
        resources,
        device,
        encoder,
        target,
        "Feedback Color Text Batch",
        gpu_timestamps,
        "feedback_color_text",
        range,
        viewport,
        plane_3d,
        GlyphDrawKind::Color {
            source: GlyphSource::Frame,
        },
    )
}

/// Renders scalable (SDF) text instances to feedback target buffer.
#[cfg(feature = "text-sdf")]
#[allow(clippy::too_many_arguments)]
pub(super) fn render_sdf_text_instance_range_to_feedback_target(
    resources: &CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    range: InstanceRange,
    viewport: Viewport,
    gpu_timestamps: Option<&GpuTimestamps>,
    plane_3d: Option<crate::math::transform3d::PlaneTransform3D>,
) -> Result<(), CompositorError> {
    draw_feedback_glyphs(
        resources,
        device,
        encoder,
        target,
        "Feedback SDF Text Batch",
        gpu_timestamps,
        "feedback_sdf_text",
        range,
        viewport,
        plane_3d,
        GlyphDrawKind::Scalable {
            source: GlyphSource::Frame,
        },
    )
}

/// Renders styled text instances to feedback target buffer.
#[cfg(feature = "text")]
#[allow(clippy::too_many_arguments)]
pub(super) fn render_styled_text_instance_range_to_feedback_target(
    resources: &CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    range: InstanceRange,
    viewport: Viewport,
    gpu_timestamps: Option<&GpuTimestamps>,
    plane_3d: Option<crate::math::transform3d::PlaneTransform3D>,
) -> Result<(), CompositorError> {
    draw_feedback_glyphs(
        resources,
        device,
        encoder,
        target,
        "Feedback Styled Text Batch",
        gpu_timestamps,
        "feedback_styled_text",
        range,
        viewport,
        plane_3d,
        GlyphDrawKind::Styled {
            source: GlyphSource::Frame,
        },
    )
}

/// Renders vibrant text instances to feedback target buffer.
///
/// Vibrant text samples the vibrant backdrop, which
/// `Compositor::ready_vibrant_draw` fills from `target` first and whose
/// share it covers is `backdrop_scale`.
#[cfg(feature = "text")]
#[allow(clippy::too_many_arguments)]
pub(super) fn render_vibrant_text_instance_range_to_feedback_target(
    resources: &CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    range: InstanceRange,
    config: &VibrantTextConfig,
    viewport: Viewport,
    backdrop_scale: [f32; 2],
    gpu_timestamps: Option<&GpuTimestamps>,
    plane_3d: Option<crate::math::transform3d::PlaneTransform3D>,
) -> Result<(), CompositorError> {
    draw_feedback_glyphs(
        resources,
        device,
        encoder,
        target,
        "Feedback Vibrant Text Batch",
        gpu_timestamps,
        "feedback_vibrant_text",
        range,
        viewport,
        plane_3d,
        GlyphDrawKind::Vibrant {
            source: GlyphSource::Frame,
            config,
            backdrop_scale,
        },
    )
}

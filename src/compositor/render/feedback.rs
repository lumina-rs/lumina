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

/// Records `draws` into a load-preserving render pass targeting a feedback
/// buffer, wrapping the gpu-profiler timestamp-query lifecycle.
///
/// Every feedback pass shares this attachment shape — `Load`/`Store` color, no
/// depth — so it lives in exactly one place: a change to how feedback trails
/// composite can't reach one pass and silently miss the other three.
fn draw_to_feedback_target(
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    label: &str,
    #[cfg(feature = "gpu-profiler")] gpu_timestamps: Option<
        &crate::compositor::gpu_timestamps::GpuTimestamps,
    >,
    #[cfg(feature = "gpu-profiler")] profiler_label: &str,
    draws: impl FnOnce(&mut wgpu::RenderPass<'_>),
) {
    #[cfg(feature = "gpu-profiler")]
    let query = gpu_timestamps.map(|ts| ts.begin_pass_query(profiler_label, encoder));
    #[cfg(feature = "gpu-profiler")]
    let timestamp_writes = query
        .as_ref()
        .and_then(|q| q.render_pass_timestamp_writes());

    let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
            depth_slice: None,
        })],
        depth_stencil_attachment: None,
        timestamp_writes: {
            #[cfg(feature = "gpu-profiler")]
            {
                timestamp_writes
            }
            #[cfg(not(feature = "gpu-profiler"))]
            {
                None
            }
        },
        occlusion_query_set: None,
        multiview_mask: None,
    });

    draws(&mut render_pass);

    drop(render_pass);

    #[cfg(feature = "gpu-profiler")]
    if let (Some(ts), Some(query)) = (gpu_timestamps, query) {
        ts.end_query(encoder, query);
    }
}

/// Renders a batch of quads to feedback target buffer.
pub(super) fn render_quad_batch_to_feedback_target(
    resources: &CompositorResources,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    start: u32,
    count: u32,
    frame_bind_group: &wgpu::BindGroup,
    texture: Option<&wgpu::BindGroup>,
    textures: Option<&crate::backend::textures::TextureManager>,
    instances: &[crate::backend::buffers::QuadInstance],
    #[cfg(feature = "gpu-profiler")] gpu_timestamps: Option<
        &crate::compositor::gpu_timestamps::GpuTimestamps,
    >,
) -> Result<(), CompositorError> {
    use crate::compositor::texture_batching;

    draw_to_feedback_target(
        encoder,
        target,
        "Feedback Quad Batch",
        #[cfg(feature = "gpu-profiler")]
        gpu_timestamps,
        #[cfg(feature = "gpu-profiler")]
        "feedback_quad_batch",
        |render_pass| {
            render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
            render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
            render_pass.set_bind_group(2, frame_bind_group, &[]);
            render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));

            texture_batching::draw_textured_instances(
                render_pass,
                &resources.background_buffer,
                instances,
                start,
                count,
                &resources.materials,
                textures,
                texture,
                resources.sdf_pipeline.dummy_texture_bind_group(),
            );
        },
    );

    Ok(())
}

#[cfg(feature = "text")]
fn draw_feedback_glyphs(
    resources: &CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    label: &'static str,
    #[cfg(feature = "gpu-profiler")] gpu_timestamps: Option<
        &crate::compositor::gpu_timestamps::GpuTimestamps,
    >,
    #[cfg(feature = "gpu-profiler")] profiler_label: &'static str,
    range: InstanceRange,
    viewport: Viewport,
    kind: GlyphDrawKind<'_>,
) -> Result<(), CompositorError> {
    if range.count == 0 {
        return Ok(());
    }
    #[cfg(feature = "gpu-profiler")]
    let query = gpu_timestamps.map(|ts| ts.begin_pass_query(profiler_label, encoder));
    #[cfg(feature = "gpu-profiler")]
    let timestamp_writes = query
        .as_ref()
        .and_then(|q| q.render_pass_timestamp_writes());
    #[cfg(not(feature = "gpu-profiler"))]
    let timestamp_writes = None;

    let result = draw_glyph_pass(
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
            kind,
        },
        timestamp_writes,
    );

    #[cfg(feature = "gpu-profiler")]
    if let (Some(ts), Some(query)) = (gpu_timestamps, query) {
        ts.end_query(encoder, query);
    }

    result
}

/// Renders plain text instances to feedback target buffer.
#[cfg(feature = "text")]
pub(super) fn render_text_instance_range_to_feedback_target(
    resources: &CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    range: InstanceRange,
    viewport: Viewport,
    #[cfg(feature = "gpu-profiler")] gpu_timestamps: Option<
        &crate::compositor::gpu_timestamps::GpuTimestamps,
    >,
) -> Result<(), CompositorError> {
    draw_feedback_glyphs(
        resources,
        device,
        encoder,
        target,
        "Feedback Text Batch",
        #[cfg(feature = "gpu-profiler")]
        gpu_timestamps,
        #[cfg(feature = "gpu-profiler")]
        "feedback_text",
        range,
        viewport,
        GlyphDrawKind::Plain {
            source: PlainGlyphSource::Frame,
        },
    )
}

/// Renders RGBA color glyph instances to a feedback target buffer.
#[cfg(feature = "text")]
pub(super) fn render_color_text_instance_range_to_feedback_target(
    resources: &CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    range: InstanceRange,
    viewport: Viewport,
    #[cfg(feature = "gpu-profiler")] gpu_timestamps: Option<
        &crate::compositor::gpu_timestamps::GpuTimestamps,
    >,
) -> Result<(), CompositorError> {
    draw_feedback_glyphs(
        resources,
        device,
        encoder,
        target,
        "Feedback Color Text Batch",
        #[cfg(feature = "gpu-profiler")]
        gpu_timestamps,
        #[cfg(feature = "gpu-profiler")]
        "feedback_color_text",
        range,
        viewport,
        GlyphDrawKind::Color {
            source: GlyphSource::Frame,
        },
    )
}

/// Renders scalable (SDF) text instances to feedback target buffer.
#[cfg(feature = "text-sdf")]
pub(super) fn render_sdf_text_instance_range_to_feedback_target(
    resources: &CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    range: InstanceRange,
    viewport: Viewport,
    #[cfg(feature = "gpu-profiler")] gpu_timestamps: Option<
        &crate::compositor::gpu_timestamps::GpuTimestamps,
    >,
) -> Result<(), CompositorError> {
    draw_feedback_glyphs(
        resources,
        device,
        encoder,
        target,
        "Feedback SDF Text Batch",
        #[cfg(feature = "gpu-profiler")]
        gpu_timestamps,
        #[cfg(feature = "gpu-profiler")]
        "feedback_sdf_text",
        range,
        viewport,
        GlyphDrawKind::Scalable {
            source: GlyphSource::Frame,
        },
    )
}

/// Renders styled text instances to feedback target buffer.
#[cfg(feature = "text")]
pub(super) fn render_styled_text_instance_range_to_feedback_target(
    resources: &CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    range: InstanceRange,
    viewport: Viewport,
    #[cfg(feature = "gpu-profiler")] gpu_timestamps: Option<
        &crate::compositor::gpu_timestamps::GpuTimestamps,
    >,
) -> Result<(), CompositorError> {
    draw_feedback_glyphs(
        resources,
        device,
        encoder,
        target,
        "Feedback Styled Text Batch",
        #[cfg(feature = "gpu-profiler")]
        gpu_timestamps,
        #[cfg(feature = "gpu-profiler")]
        "feedback_styled_text",
        range,
        viewport,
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
    #[cfg(feature = "gpu-profiler")] gpu_timestamps: Option<
        &crate::compositor::gpu_timestamps::GpuTimestamps,
    >,
) -> Result<(), CompositorError> {
    draw_feedback_glyphs(
        resources,
        device,
        encoder,
        target,
        "Feedback Vibrant Text Batch",
        #[cfg(feature = "gpu-profiler")]
        gpu_timestamps,
        #[cfg(feature = "gpu-profiler")]
        "feedback_vibrant_text",
        range,
        viewport,
        GlyphDrawKind::Vibrant {
            source: GlyphSource::Frame,
            config,
            backdrop_scale,
        },
    )
}

//! Feedback rendering helpers.
//!
//! This module contains helper functions for rendering to feedback target buffers.
//! Feedback effects create trails/motion blur by blending current frame with previous frames.

#![allow(clippy::too_many_arguments)]

#[cfg(feature = "text")]
use std::sync::Arc;

#[cfg(feature = "text")]
use crate::backend::pipelines::{TextUniforms, VibrantTextUniforms};
use crate::compositor::error::CompositorError;
use crate::compositor::resources::CompositorResources;
#[cfg(feature = "text")]
use crate::compositor::state::VibrantTextConfig;

use super::FeedbackTarget;
#[cfg(feature = "text")]
use super::{InstanceRange, Viewport};

/// Renders a batch of quads to feedback target buffer.
pub(super) fn render_quad_batch_to_feedback_target(
    resources: &CompositorResources,
    encoder: &mut wgpu::CommandEncoder,
    feedback: FeedbackTarget,
    start: u32,
    count: u32,
    frame_uniforms_offset: u32,
    texture: Option<&wgpu::BindGroup>,
    textures: Option<&crate::backend::textures::TextureManager>,
    instances: &[crate::backend::buffers::QuadInstance],
    #[cfg(feature = "gpu-profiler")] gpu_timestamps: Option<
        &crate::compositor::gpu_timestamps::GpuTimestamps,
    >,
) -> Result<(), CompositorError> {
    use crate::compositor::texture_batching;

    // Target is the opposite of current (we write to B when reading from A)
    let target = if feedback.current_buffer == 0 {
        resources
            .feedback_view_b
            .as_ref()
            .ok_or(CompositorError::RenderFailed("Feedback B".to_string()))?
    } else {
        resources
            .feedback_view_a
            .as_ref()
            .ok_or(CompositorError::RenderFailed("Feedback A".to_string()))?
    };

    #[cfg(feature = "gpu-profiler")]
    let query = gpu_timestamps.map(|ts| ts.begin_pass_query("feedback_quad_batch", encoder));
    #[cfg(feature = "gpu-profiler")]
    let timestamp_writes = query
        .as_ref()
        .and_then(|q| q.render_pass_timestamp_writes());

    let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Feedback Quad Batch"),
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

    render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
    render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
    render_pass.set_bind_group(
        2,
        resources.sdf_pipeline.frame_uniforms_bind_group(),
        &[frame_uniforms_offset],
    );
    render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
    render_pass.set_vertex_buffer(1, resources.background_buffer.slice());

    texture_batching::draw_textured_instances(
        &mut render_pass,
        instances,
        start,
        count,
        &resources.materials,
        textures,
        texture,
        resources.sdf_pipeline.dummy_texture_bind_group(),
    );

    drop(render_pass);

    #[cfg(feature = "gpu-profiler")]
    if let (Some(ts), Some(query)) = (gpu_timestamps, query) {
        ts.end_query(encoder, query);
    }

    Ok(())
}

/// Renders plain text instances to feedback target buffer.
#[cfg(feature = "text")]
pub(super) fn render_text_instance_range_to_feedback_target(
    resources: &CompositorResources,
    queue: &Arc<wgpu::Queue>,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    feedback: FeedbackTarget,
    range: InstanceRange,
    text_buffer_capacity: u32,
    viewport: Viewport,
    #[cfg(feature = "gpu-profiler")] gpu_timestamps: Option<
        &crate::compositor::gpu_timestamps::GpuTimestamps,
    >,
) -> Result<(), CompositorError> {
    // Clamp range to buffer capacity (batch ranges may exceed uploaded instance count
    // when text_buffer_needs_growth is set and growth hasn't happened yet)
    let count = if range.start >= text_buffer_capacity {
        0
    } else {
        range.count.min(text_buffer_capacity - range.start)
    };

    if count == 0 {
        return Ok(());
    }

    let text_pipeline = resources
        .text_pipeline
        .as_ref()
        .ok_or(CompositorError::TextPipelineNotInitialized)?;
    let glyph_atlas = resources
        .glyph_atlas
        .as_ref()
        .ok_or(CompositorError::TextNotEnabled)?;
    let text_instance_buffer = resources
        .text_instance_buffer
        .as_ref()
        .ok_or(CompositorError::TextNotEnabled)?;

    // Target is the opposite of current
    let target = if feedback.current_buffer == 0 {
        resources
            .feedback_view_b
            .as_ref()
            .ok_or(CompositorError::RenderFailed("Feedback B".to_string()))?
    } else {
        resources
            .feedback_view_a
            .as_ref()
            .ok_or(CompositorError::RenderFailed("Feedback A".to_string()))?
    };

    let text_uniforms = TextUniforms {
        viewport_size: [viewport.width as f32, viewport.height as f32],
        viewport_offset: [0.0, 0.0],
        blend_space: u32::from(
            !crate::backend::BlendSpace::of_format(resources.sdf_pipeline.surface_format())
                .is_linear(),
        ),
        _pad: [0; 3],
    };
    let text_uniforms_offset = text_pipeline.write_uniforms(queue, &text_uniforms);

    let atlas_bind_group_key =
        text_pipeline.ensure_atlas_bind_group_cached(device, glyph_atlas.texture_view());
    let Some(atlas_bind_group) = text_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key)
    else {
        return Ok(());
    };

    #[cfg(feature = "gpu-profiler")]
    let query = gpu_timestamps.map(|ts| ts.begin_pass_query("feedback_text", encoder));
    #[cfg(feature = "gpu-profiler")]
    let timestamp_writes = query
        .as_ref()
        .and_then(|q| q.render_pass_timestamp_writes());

    let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Feedback Text Batch"),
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

    render_pass.set_pipeline(text_pipeline.pipeline());
    render_pass.set_bind_group(
        0,
        text_pipeline.uniform_bind_group(),
        &[text_uniforms_offset],
    );
    render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
    render_pass.set_vertex_buffer(0, text_pipeline.vertex_buffer().slice(..));
    render_pass.set_vertex_buffer(1, text_instance_buffer.slice(..));
    render_pass.draw(0..6, range.start..range.start + count);

    drop(render_pass);

    #[cfg(feature = "gpu-profiler")]
    if let (Some(ts), Some(query)) = (gpu_timestamps, query) {
        ts.end_query(encoder, query);
    }

    Ok(())
}

/// Renders styled text instances to feedback target buffer.
#[cfg(feature = "text")]
pub(super) fn render_styled_text_instance_range_to_feedback_target(
    resources: &CompositorResources,
    queue: &Arc<wgpu::Queue>,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    feedback: FeedbackTarget,
    range: InstanceRange,
    text_buffer_capacity: u32,
    viewport: Viewport,
    #[cfg(feature = "gpu-profiler")] gpu_timestamps: Option<
        &crate::compositor::gpu_timestamps::GpuTimestamps,
    >,
) -> Result<(), CompositorError> {
    // Clamp range to buffer capacity (batch ranges may exceed uploaded instance count
    // when text_buffer_needs_growth is set and growth hasn't happened yet)
    let count = if range.start >= text_buffer_capacity {
        0
    } else {
        range.count.min(text_buffer_capacity - range.start)
    };

    if count == 0 {
        return Ok(());
    }

    let styled_pipeline = resources
        .styled_text_pipeline
        .as_ref()
        .ok_or(CompositorError::TextPipelineNotInitialized)?;
    let glyph_atlas = resources
        .glyph_atlas
        .as_ref()
        .ok_or(CompositorError::TextNotEnabled)?;
    let styled_buffer = resources
        .styled_text_instance_buffer
        .as_ref()
        .ok_or(CompositorError::TextNotEnabled)?;

    // Target is the opposite of current
    let target = if feedback.current_buffer == 0 {
        resources
            .feedback_view_b
            .as_ref()
            .ok_or(CompositorError::RenderFailed("Feedback B".to_string()))?
    } else {
        resources
            .feedback_view_a
            .as_ref()
            .ok_or(CompositorError::RenderFailed("Feedback A".to_string()))?
    };

    let text_uniforms = TextUniforms {
        viewport_size: [viewport.width as f32, viewport.height as f32],
        viewport_offset: [0.0, 0.0],
        blend_space: u32::from(
            !crate::backend::BlendSpace::of_format(resources.sdf_pipeline.surface_format())
                .is_linear(),
        ),
        _pad: [0; 3],
    };
    let text_uniforms_offset = styled_pipeline.write_uniforms(queue, &text_uniforms);

    let atlas_bind_group_key =
        styled_pipeline.ensure_atlas_bind_group_cached(device, glyph_atlas.texture_view());
    let Some(atlas_bind_group) = styled_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key)
    else {
        return Ok(());
    };

    #[cfg(feature = "gpu-profiler")]
    let query = gpu_timestamps.map(|ts| ts.begin_pass_query("feedback_styled_text", encoder));
    #[cfg(feature = "gpu-profiler")]
    let timestamp_writes = query
        .as_ref()
        .and_then(|q| q.render_pass_timestamp_writes());

    let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Feedback Styled Text Batch"),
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

    render_pass.set_pipeline(styled_pipeline.pipeline());
    render_pass.set_bind_group(
        0,
        styled_pipeline.uniform_bind_group(),
        &[text_uniforms_offset],
    );
    render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
    render_pass.set_vertex_buffer(0, styled_pipeline.vertex_buffer().slice(..));
    render_pass.set_vertex_buffer(1, styled_buffer.slice(..));
    render_pass.draw(0..6, range.start..range.start + count);

    drop(render_pass);

    #[cfg(feature = "gpu-profiler")]
    if let (Some(ts), Some(query)) = (gpu_timestamps, query) {
        ts.end_query(encoder, query);
    }

    Ok(())
}

/// Renders vibrant text instances to feedback target buffer.
///
/// Vibrant text samples from the scene texture (must be populated before calling).
#[cfg(feature = "text")]
pub(super) fn render_vibrant_text_instance_range_to_feedback_target(
    resources: &CompositorResources,
    queue: &Arc<wgpu::Queue>,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    feedback: FeedbackTarget,
    range: InstanceRange,
    config: &VibrantTextConfig,
    text_buffer_capacity: u32,
    viewport: Viewport,
    #[cfg(feature = "gpu-profiler")] gpu_timestamps: Option<
        &crate::compositor::gpu_timestamps::GpuTimestamps,
    >,
) -> Result<(), CompositorError> {
    // Clamp range to buffer capacity (batch ranges may exceed uploaded instance count
    // when text_buffer_needs_growth is set and growth hasn't happened yet)
    let count = if range.start >= text_buffer_capacity {
        0
    } else {
        range.count.min(text_buffer_capacity - range.start)
    };

    if count == 0 {
        return Ok(());
    }

    let vibrant_pipeline = resources
        .vibrant_text_pipeline
        .as_ref()
        .ok_or(CompositorError::VibrantTextPipelineNotInitialized)?;
    let glyph_atlas = resources
        .glyph_atlas
        .as_ref()
        .ok_or(CompositorError::TextNotEnabled)?;
    let vibrant_instance_buffer = resources
        .vibrant_text_instance_buffer
        .as_ref()
        .ok_or(CompositorError::TextNotEnabled)?;
    let scene_view = &resources.render_targets.scene.view;

    // Target is the opposite of current (same as other feedback methods)
    let target = if feedback.current_buffer == 0 {
        resources
            .feedback_view_b
            .as_ref()
            .ok_or(CompositorError::RenderFailed("Feedback B".to_string()))?
    } else {
        resources
            .feedback_view_a
            .as_ref()
            .ok_or(CompositorError::RenderFailed("Feedback A".to_string()))?
    };

    // Backdrop scale is [1.0, 1.0] because blit_output_to_scene stretches the
    // viewport content to fill the entire (bucketed) scene texture. The screen_pos
    // UV from the vertex shader maps directly to the scene texture UV.
    let backdrop_scale = [1.0_f32, 1.0_f32];

    // Update uniforms
    let uniforms = VibrantTextUniforms {
        viewport_size: [viewport.width as f32, viewport.height as f32],
        backdrop_scale,
        primary_color: config.primary_color,
        secondary_color: config.secondary_color,
        vibrancy_params: [config.lum_min, config.lum_max, config.contrast_boost, 0.0],
        viewport_offset: [0.0, 0.0],
        _padding: [0.0, 0.0],
    };
    let vibrant_uniforms_offset = vibrant_pipeline.write_uniforms(queue, &uniforms);

    // Create bind groups
    let atlas_key = vibrant_pipeline.get_atlas_bind_group(device, glyph_atlas.texture_view());
    let atlas_bind_group = vibrant_pipeline
        .get_cached_atlas_bind_group(atlas_key)
        .ok_or(CompositorError::NotInitialized)?;

    let backdrop_key = vibrant_pipeline.get_backdrop_bind_group(device, scene_view);
    let backdrop_bind_group = vibrant_pipeline
        .get_cached_backdrop_bind_group(backdrop_key)
        .ok_or(CompositorError::NotInitialized)?;

    #[cfg(feature = "gpu-profiler")]
    let query = gpu_timestamps.map(|ts| ts.begin_pass_query("feedback_vibrant_text", encoder));
    #[cfg(feature = "gpu-profiler")]
    let timestamp_writes = query
        .as_ref()
        .and_then(|q| q.render_pass_timestamp_writes());

    // Create render pass to feedback target
    let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Feedback Vibrant Text Batch"),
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

    render_pass.set_pipeline(vibrant_pipeline.pipeline());
    render_pass.set_bind_group(
        0,
        vibrant_pipeline.uniform_bind_group(),
        &[vibrant_uniforms_offset],
    );
    render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
    render_pass.set_bind_group(2, &*backdrop_bind_group, &[]);
    render_pass.set_vertex_buffer(0, vibrant_pipeline.vertex_buffer_slice());
    render_pass.set_vertex_buffer(1, vibrant_instance_buffer.slice(..));
    render_pass.draw(0..6, range.start..range.start + count);

    drop(render_pass);

    #[cfg(feature = "gpu-profiler")]
    if let (Some(ts), Some(query)) = (gpu_timestamps, query) {
        ts.end_query(encoder, query);
    }

    Ok(())
}

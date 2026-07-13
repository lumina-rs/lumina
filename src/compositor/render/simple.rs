//! Simple render path (no backdrop effects).
//!
//! This module contains the fast-path rendering implementation for frames
//! without backdrop blur effects. It handles z-sorted interleaving of quads
//! and text using the painter's algorithm.

use crate::backend::buffers::QuadInstance;
use crate::backend::textures::TextureManager;
use crate::compositor::error::CompositorError;
use crate::compositor::resources::CompositorResources;
use crate::compositor::texture_batching;
use crate::engine::DamageRegion;

use super::Viewport;

/// Renders a batch of quads for the simple render path.
///
/// This is a standalone function that can be called from render_simple to render
/// a batch of quads at a specific instance range.
///
/// When `textures` is `Some`, per-quad texture binding is enabled: the function
/// scans the instances to find different `texture_id` values and issues separate
/// draw calls for each texture sub-batch. When `None`, the legacy single-texture
/// path is used.
///
/// `use_scene_capture` binds the frame data variant carrying the Scene
/// target's view (caustic shadow tinting). Pass `false` for any pass that
/// renders *to* the scene texture or runs before it is captured.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_quad_batch(
    resources: &CompositorResources,
    encoder: &mut wgpu::CommandEncoder,
    output: &wgpu::TextureView,
    start: u32,
    count: u32,
    clear_color: wgpu::Color,
    frame_uniforms_offset: u32,
    is_first_batch: bool,
    use_scene_capture: bool,
    texture: Option<&wgpu::BindGroup>,
    textures: Option<&TextureManager>,
    instances: &[QuadInstance],
    damage: Option<DamageRegion>,
    viewport: Viewport,
    #[cfg(feature = "gpu-profiler")] gpu_timestamps: Option<
        &crate::compositor::gpu_timestamps::GpuTimestamps,
    >,
) -> Result<(), CompositorError> {
    let load_op = if is_first_batch {
        wgpu::LoadOp::Clear(clear_color)
    } else {
        wgpu::LoadOp::Load
    };

    #[cfg(feature = "gpu-profiler")]
    let query = gpu_timestamps.map(|ts| ts.begin_pass_query("quad_batch", encoder));
    #[cfg(feature = "gpu-profiler")]
    let timestamp_writes = query
        .as_ref()
        .and_then(|q| q.render_pass_timestamp_writes());

    let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Lumina Quad Batch Pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: output,
            resolve_target: None,
            ops: wgpu::Operations {
                load: load_op,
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

    // Apply damage-aware scissor if provided (only on first batch)
    if is_first_batch && let Some(damage) = damage {
        let physical_damage = damage.to_physical(viewport.scale);
        if !physical_damage.is_full_viewport(viewport.width, viewport.height) {
            let (x, y, w, h) = physical_damage.as_scissor_rect();
            if let Some((cx, cy, cw, ch)) =
                crate::compositor::clamp_scissor_rect(x, y, w, h, viewport.width, viewport.height)
            {
                render_pass.set_scissor_rect(cx, cy, cw, ch);
            }
        }
    }

    render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
    render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
    let frame_bind_group = if use_scene_capture {
        &resources.scene_frame_bind_group
    } else {
        resources.sdf_pipeline.frame_uniforms_bind_group()
    };
    render_pass.set_bind_group(2, frame_bind_group, &[frame_uniforms_offset]);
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

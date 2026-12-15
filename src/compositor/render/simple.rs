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
/// `frame_bind_group` carries the Scene target's view as its capture
/// (caustic shadow tinting) only for a pass that runs after the scene is
/// captured and does not render *to* the scene texture.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_quad_batch(
    resources: &CompositorResources,
    encoder: &mut wgpu::CommandEncoder,
    output: &wgpu::TextureView,
    start: u32,
    count: u32,
    clear_color: wgpu::Color,
    frame_bind_group: &wgpu::BindGroup,
    is_first_batch: bool,
    texture: Option<&wgpu::BindGroup>,
    textures: Option<&TextureManager>,
    instances: &[QuadInstance],
    scissor_rect: Option<[u32; 4]>,
    viewport: Viewport,
    gpu_timestamps: Option<&crate::compositor::gpu_timestamps::GpuTimestamps>,
) -> Result<(), CompositorError> {
    let clamped_scissor = match scissor_rect {
        Some([x, y, w, h]) => {
            match crate::compositor::clamp_scissor_rect(x, y, w, h, viewport.width, viewport.height)
            {
                Some(sc) => Some(sc),
                None => return Ok(()),
            }
        }
        None => None,
    };

    let load_op = if is_first_batch {
        wgpu::LoadOp::Clear(clear_color)
    } else {
        wgpu::LoadOp::Load
    };

    crate::compositor::gpu_timestamps::with_timestamped_pass(
        gpu_timestamps,
        "quad_batch",
        encoder,
        |encoder, timestamp_writes| {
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
                timestamp_writes,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            if let Some((cx, cy, cw, ch)) = clamped_scissor {
                render_pass.set_scissor_rect(cx, cy, cw, ch);
            }

            render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
            render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
            render_pass.set_bind_group(2, frame_bind_group, &[]);
            render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));

            texture_batching::draw_textured_instances(
                &mut render_pass,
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

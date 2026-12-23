//! Simple render path (no backdrop effects).
//!
//! This module contains the fast-path rendering implementation for frames
//! without backdrop blur effects. It handles z-sorted interleaving of quads
//! and text using the painter's algorithm.

use crate::backend::buffers::QuadInstance;
use crate::backend::pipelines::SdfFrameUniforms;
use crate::backend::textures::TextureManager;
use crate::compositor::blend_draw::{BlendDrawParams, QuadBufferSlot, draw_blended_quad_ranges};
use crate::compositor::error::CompositorError;
use crate::compositor::resources::CompositorResources;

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
    resources: &mut CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    output: &wgpu::TextureView,
    start: u32,
    count: u32,
    clear_color: wgpu::Color,
    target_opaque: bool,
    frame_uniforms: &SdfFrameUniforms,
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

    let ranges = [(start, count)];
    draw_blended_quad_ranges(
        resources,
        device,
        encoder,
        BlendDrawParams {
            target: output,
            target_size: (viewport.width, viewport.height),
            target_opaque,
            load_op,
            scissor: clamped_scissor,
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
            pass_label: "Lumina Quad Batch Pass",
            profiler_label: "quad_batch",
            gpu_timestamps,
        },
    )?;

    Ok(())
}

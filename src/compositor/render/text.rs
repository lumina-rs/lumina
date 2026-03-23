//! Text rendering functions.
//!
//! This module contains standalone functions for rendering text using various pipelines:
//! - Plain text (TextPipeline)
//! - Styled text with shadows/outlines (StyledTextPipeline)
//! - SDF text for resolution-independent scaling (SdfTextPipeline)
//! - Vibrant text that adapts to backdrop luminance (VibrantTextPipeline)

// These functions are the high-level text() API, not yet wired into the render executor.
#![allow(dead_code)]

use crate::backend::buffers::{StyledTextInstance, TextInstance};
use crate::backend::pipelines::{TextUniforms, VibrantTextUniforms};
use crate::compositor::diagnostics::trace_text_upload;
use crate::compositor::error::CompositorError;
use crate::compositor::resources::CompositorResources;
use crate::compositor::state::{CompositorState, QueuedText};

/// Scales a plain glyph instance's position and size relative to a text origin.
///
/// Glyph offsets from the origin are multiplied by `text_scale`, and glyph
/// dimensions are uniformly scaled. This enables subtree zoom without
/// re-shaping text (the glyph atlas stays stable).
#[inline]
pub(crate) fn scale_plain_glyph(inst: &TextInstance, text_scale: f32, origin: [f32; 2]) -> TextInstance {
    TextInstance {
        position: [
            origin[0] + (inst.position[0] - origin[0]) * text_scale,
            origin[1] + (inst.position[1] - origin[1]) * text_scale,
        ],
        size: [inst.size[0] * text_scale, inst.size[1] * text_scale],
        uv: inst.uv,
        color: inst.color,
        transform: inst.transform,
        origin: [
            inst.origin[0] * text_scale,
            inst.origin[1] * text_scale,
            inst.origin[2],
            inst.origin[3],
        ],
        z_index: inst.z_index,
    }
}

/// Scales a styled glyph instance's position and size relative to a text origin.
#[inline]
pub(crate) fn scale_styled_glyph(inst: &StyledTextInstance, text_scale: f32, origin: [f32; 2]) -> StyledTextInstance {
    StyledTextInstance {
        position: [
            origin[0] + (inst.position[0] - origin[0]) * text_scale,
            origin[1] + (inst.position[1] - origin[1]) * text_scale,
        ],
        size: [inst.size[0] * text_scale, inst.size[1] * text_scale],
        uv: inst.uv,
        color: inst.color,
        transform: inst.transform,
        origin: [
            inst.origin[0] * text_scale,
            inst.origin[1] * text_scale,
            inst.origin[2],
            inst.origin[3],
        ],
        outline_color: inst.outline_color,
        outline_params: [
            inst.outline_params[0] * text_scale,
            inst.outline_params[1],
            inst.outline_params[2],
            inst.outline_params[3],
        ],
        shadow_color: inst.shadow_color,
        shadow_params: [
            inst.shadow_params[0] * text_scale,
            inst.shadow_params[1] * text_scale,
            inst.shadow_params[2] * text_scale,
            inst.shadow_params[3],
        ],
        glyph_uv_bounds: inst.glyph_uv_bounds,
        z_index: inst.z_index,
    }
}

/// Renders text queued via the high-level `text()` API.
///
/// This processes all text queued with `compositor.text().queue()` and renders
/// it on top of the current frame. The queue is automatically cleared after rendering.
///
/// Text marked with `.scalable()` is rendered using the SDF pipeline for resolution-
/// independent scaling. Regular text uses the raster pipeline which is more memory-efficient
/// for fixed-size text.
pub(super) fn render_queued_text(
    state: &mut CompositorState,
    resources: &mut CompositorResources,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    output: &wgpu::TextureView,
) -> Result<(), CompositorError> {
    // Early exit if no queued text
    if state.queued_text.is_empty() {
        return Ok(());
    }

    // Check if high-level text support is enabled
    if !resources.has_text_support() {
        // Text was queued but support not enabled - clear queue and return
        state.queued_text.clear();
        return Ok(());
    }

    let (width, height) = state.physical_size;
    let scale = state.scale_factor;

    // Take queued text to process (clears the queue)
    let queued = std::mem::take(&mut state.queued_text);

    // First partition: vibrant vs non-vibrant
    let (vibrant_text, non_vibrant_text): (Vec<_>, Vec<_>) =
        queued.into_iter().partition(|t| t.vibrant.is_some());

    // Second partition: raster (non-scalable) and SDF (scalable) for non-vibrant
    let (raster_text, sdf_text): (Vec<_>, Vec<_>) =
        non_vibrant_text.into_iter().partition(|t| !t.scalable);

    // Render raster text (non-scalable, non-vibrant)
    if !raster_text.is_empty() {
        render_raster_text(state, resources, device, queue, encoder, output, &raster_text, width, height, scale)?;
    }

    // Render SDF text (scalable, non-vibrant)
    #[cfg(feature = "text-sdf")]
    if !sdf_text.is_empty() {
        render_sdf_text(state, resources, device, queue, encoder, output, &sdf_text, width, height, scale)?;
    }

    // If text-sdf feature is not enabled, scalable text falls back to raster
    #[cfg(not(feature = "text-sdf"))]
    if !sdf_text.is_empty() {
        render_raster_text(state, resources, device, queue, encoder, output, &sdf_text, width, height, scale)?;
    }

    // Render vibrant text (backdrop-adaptive)
    if !vibrant_text.is_empty() {
        render_vibrant_text(state, resources, device, queue, encoder, output, &vibrant_text, width, height, scale)?;
    }

    Ok(())
}

/// Renders raster (non-SDF) text using TextPipeline and StyledTextPipeline.
///
/// Text with style effects (shadow, outline) uses StyledTextPipeline.
/// Plain text uses the standard TextPipeline.
#[allow(clippy::too_many_arguments)]
fn render_raster_text(
    state: &mut CompositorState,
    resources: &mut CompositorResources,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    output: &wgpu::TextureView,
    text_items: &[QueuedText],
    width: u32,
    height: u32,
    scale: f32,
) -> Result<(), CompositorError> {
    // Separate plain text from styled text
    let (plain_items, styled_items): (Vec<_>, Vec<_>) = text_items
        .iter()
        .partition(|t| t.style.is_none());

    // Render plain text with TextPipeline
    if !plain_items.is_empty() {
        render_plain_text(state, resources, device, queue, encoder, output, &plain_items, width, height, scale)?;
    }

    // Render styled text with StyledTextPipeline
    if !styled_items.is_empty() {
        render_styled_text(state, resources, device, queue, encoder, output, &styled_items, width, height, scale)?;
    }

    Ok(())
}

/// Renders plain text (no style effects) using TextPipeline.
///
/// Text items are grouped by clip_bounds and rendered with per-draw scissor rects
/// within a single render pass. All glyph instances are prepared into one buffer,
/// then each clip_bounds group is drawn with its appropriate scissor rect.
#[allow(clippy::too_many_arguments)]
fn render_plain_text(
    state: &mut CompositorState,
    resources: &mut CompositorResources,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    output: &wgpu::TextureView,
    text_items: &[&QueuedText],
    width: u32,
    height: u32,
    scale: f32,
) -> Result<(), CompositorError> {
    if text_items.is_empty() {
        return Ok(());
    }

    state.scaled_text_buffer.clear();

    // Group text items by clip_bounds, tracking instance ranges for each group
    // Each group entry: (clip_bounds, start_instance, instance_count)
    let mut groups: Vec<(Option<[f32; 4]>, u32, u32)> = Vec::new();
    let mut current_clip_bounds: Option<Option<[f32; 4]>> = None;
    let mut group_start: u32 = 0;

    for &text in text_items {
        let instance_start = state.scaled_text_buffer.len() as u32;

        // Prepare glyph instances for this text item
        let text_renderer = resources.text_renderer.as_mut().ok_or(CompositorError::TextNotEnabled)?;
        let glyph_atlas = resources.glyph_atlas.as_mut().ok_or(CompositorError::TextNotEnabled)?;

        let buffer = if let Some(max_width) = text.max_width {
            text_renderer.create_buffer_with_width_family_weight_style(
                &text.content,
                text.font_size,
                text.line_height,
                max_width,
                text.font_family.as_deref(),
                text.font_weight,
                text.font_style,
            )
        } else {
            text_renderer.create_buffer_family_weight_style(
                &text.content,
                text.font_size,
                text.line_height,
                text.font_family.as_deref(),
                text.font_weight,
                text.font_style,
            )
        };

        let instances = text_renderer.prepare_buffer_spaced(
            &buffer,
            glyph_atlas,
            device,
            queue,
            text.position,
            text.color.into(),
            text.letter_spacing,
        );

        // Apply text_scale (subtree zoom) to glyph positions/sizes relative to text origin.
        // This keeps the glyph atlas stable — text is shaped at base font_size, then
        // glyph quads are scaled on the CPU for correct visual sizing during zoom.
        let ts = text.text_scale;
        let has_text_scale = (ts - 1.0).abs() >= 0.001;
        let origin = text.position;

        // Apply z_index to each glyph instance (normalized later before GPU upload)
        let z = text.z_index;
        if (scale - 1.0).abs() >= 0.001 {
            state.scaled_text_buffer.extend(instances.iter().map(|i| {
                let base = if has_text_scale {
                    scale_plain_glyph(i, ts, origin)
                } else {
                    *i
                };
                let mut scaled = base.scaled(scale);
                scaled.z_index[0] = z;
                scaled
            }));
        } else {
            state.scaled_text_buffer.extend(instances.into_iter().map(|mut i| {
                if has_text_scale {
                    i = scale_plain_glyph(&i, ts, origin);
                }
                i.z_index[0] = z;
                i
            }));
        }

        // Track groups by clip_bounds
        if current_clip_bounds != Some(text.clip_bounds) {
            // Finalize previous group if it had instances
            if let Some(prev_bounds) = current_clip_bounds {
                let count = instance_start - group_start;
                if count > 0 {
                    groups.push((prev_bounds, group_start, count));
                }
            }
            // Start new group
            current_clip_bounds = Some(text.clip_bounds);
            group_start = instance_start;
        }
    }

    // Finalize last group
    if let Some(bounds) = current_clip_bounds {
        let count = state.scaled_text_buffer.len() as u32 - group_start;
        if count > 0 {
            groups.push((bounds, group_start, count));
        }
    }

    if state.scaled_text_buffer.is_empty() {
        return Ok(());
    }

    // Normalize z_index values to [0, 1] range for NDC depth
    // Use global max_z if available (for consistent quad/text interleaving)
    let max_z = state.current_max_z.unwrap_or_else(|| {
        state.scaled_text_buffer.iter()
            .map(|i| i.z_index[0])
            .fold(1.0_f32, |a, b| a.max(b))
    });

    if max_z > 0.0 {
        // Normalize: map [0, max_z] -> [0, 1]
        // Using 0.999 as max to avoid z-fighting at far plane
        let z_scale = 0.999 / max_z;
        for inst in &mut state.scaled_text_buffer {
            inst.z_index[0] *= z_scale;
        }
    }

    let text_pipeline = resources.text_pipeline.as_ref().ok_or(CompositorError::TextPipelineNotInitialized)?;
    let glyph_atlas = resources.glyph_atlas.as_ref().ok_or(CompositorError::TextNotEnabled)?;
    let text_instance_buffer = resources.text_instance_buffer.as_ref().ok_or(CompositorError::TextNotEnabled)?;

    let text_uniforms = TextUniforms {
        viewport_size: [width as f32, height as f32],
        _padding: [0.0, 0.0],
    };
    text_pipeline.update_uniforms(queue, &text_uniforms);

    let buffer_capacity = state.buffer_capacity;
    let total_instances = state.scaled_text_buffer.len().min(buffer_capacity);

    if state.scaled_text_buffer.len() > buffer_capacity {
        tracing::warn!(
            instances = state.scaled_text_buffer.len(),
            capacity = buffer_capacity,
            "Text instance buffer overflow"
        );
    }

    // Write ALL instances to GPU buffer
    trace_text_upload(total_instances as u32, "plain");
    queue.write_buffer(
        text_instance_buffer,
        0,
        bytemuck::cast_slice(&state.scaled_text_buffer[..total_instances]),
    );

    let atlas_bind_group_key = text_pipeline.ensure_atlas_bind_group_cached(
        device,
        glyph_atlas.texture_view(),
    );
    let Some(atlas_bind_group) = text_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key) else {
        return Ok(());
    };

    // Single render pass for all text
    let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Lumina Plain Text Pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: output,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
            depth_slice: None,
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });

    render_pass.set_pipeline(text_pipeline.pipeline());
    render_pass.set_bind_group(0, text_pipeline.uniform_bind_group(), &[]);
    render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
    render_pass.set_vertex_buffer(0, text_pipeline.vertex_buffer().slice(..));
    render_pass.set_vertex_buffer(1, text_instance_buffer.slice(..));

    // Draw each group with its scissor rect
    for (clip_bounds, start, count) in groups {
        // Clamp to buffer capacity
        let clamped_start = start.min(total_instances as u32);
        let clamped_count = count.min(total_instances as u32 - clamped_start);
        if clamped_count == 0 {
            continue;
        }

        // Set scissor rect for this group
        if let Some([x, y, w, h]) = clip_bounds {
            // Convert logical to physical pixels and clamp to viewport
            let phys_x = (x * scale).round() as u32;
            let phys_y = (y * scale).round() as u32;
            let phys_w = (w * scale).round() as u32;
            let phys_h = (h * scale).round() as u32;
            if let Some((cx, cy, cw, ch)) = crate::compositor::clamp_scissor_rect(phys_x, phys_y, phys_w, phys_h, width, height) {
                render_pass.set_scissor_rect(cx, cy, cw, ch);
            } else {
                // Scissor rect fully outside viewport, skip this draw
                continue;
            }
        } else {
            // Reset to full viewport for unclipped text
            render_pass.set_scissor_rect(0, 0, width, height);
        }

        // Draw this group's instances
        render_pass.draw(0..6, clamped_start..clamped_start + clamped_count);
    }

    Ok(())
}

/// Renders styled text (shadow, outline effects) using StyledTextPipeline.
///
/// Like `render_plain_text`, styled text items are grouped by clip_bounds and
/// rendered with per-draw scissor rects within a single render pass.
#[allow(clippy::too_many_arguments)]
fn render_styled_text(
    state: &mut CompositorState,
    resources: &mut CompositorResources,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    output: &wgpu::TextureView,
    text_items: &[&QueuedText],
    width: u32,
    height: u32,
    scale: f32,
) -> Result<(), CompositorError> {
    if text_items.is_empty() {
        return Ok(());
    }

    state.scaled_styled_text_buffer.clear();

    // Group text items by clip_bounds, tracking instance ranges for each group
    // Each group entry: (clip_bounds, start_instance, instance_count)
    let mut groups: Vec<(Option<[f32; 4]>, u32, u32)> = Vec::new();
    let mut current_clip_bounds: Option<Option<[f32; 4]>> = None;
    let mut group_start: u32 = 0;

    for &text in text_items {
        let instance_start = state.scaled_styled_text_buffer.len() as u32;
        let Some(mut style) = text.style else {
            continue;
        };
        style.letter_spacing = text.letter_spacing;

        let text_renderer = resources.text_renderer.as_mut().ok_or(CompositorError::TextNotEnabled)?;
        let glyph_atlas = resources.glyph_atlas.as_mut().ok_or(CompositorError::TextNotEnabled)?;

        let buffer = if let Some(max_width) = text.max_width {
            text_renderer.create_buffer_with_width_family_weight_style(
                &text.content,
                text.font_size,
                text.line_height,
                max_width,
                text.font_family.as_deref(),
                text.font_weight,
                text.font_style,
            )
        } else {
            text_renderer.create_buffer_family_weight_style(
                &text.content,
                text.font_size,
                text.line_height,
                text.font_family.as_deref(),
                text.font_weight,
                text.font_style,
            )
        };

        let instances = text_renderer.prepare_buffer_styled(
            &buffer,
            glyph_atlas,
            device,
            queue,
            text.position,
            style,
        );

        // Apply text_scale (subtree zoom) to styled glyph positions/sizes
        let ts = text.text_scale;
        let has_text_scale = (ts - 1.0).abs() >= 0.001;
        let origin = text.position;

        // Apply z_index to each glyph instance (normalized later before GPU upload)
        let z = text.z_index;
        if (scale - 1.0).abs() >= 0.001 {
            state.scaled_styled_text_buffer.extend(instances.iter().map(|i| {
                let base = if has_text_scale {
                    scale_styled_glyph(i, ts, origin)
                } else {
                    *i
                };
                let mut scaled = base.scaled(scale);
                scaled.z_index[0] = z;
                scaled
            }));
        } else {
            state.scaled_styled_text_buffer.extend(instances.into_iter().map(|mut i| {
                if has_text_scale {
                    i = scale_styled_glyph(&i, ts, origin);
                }
                i.z_index[0] = z;
                i
            }));
        }

        // Track groups by clip_bounds
        if current_clip_bounds != Some(text.clip_bounds) {
            // Finalize previous group if it had instances
            if let Some(prev_bounds) = current_clip_bounds {
                let count = instance_start - group_start;
                if count > 0 {
                    groups.push((prev_bounds, group_start, count));
                }
            }
            // Start new group
            current_clip_bounds = Some(text.clip_bounds);
            group_start = instance_start;
        }
    }

    // Finalize last group
    if let Some(bounds) = current_clip_bounds {
        let count = state.scaled_styled_text_buffer.len() as u32 - group_start;
        if count > 0 {
            groups.push((bounds, group_start, count));
        }
    }

    if state.scaled_styled_text_buffer.is_empty() {
        return Ok(());
    }

    // Normalize z_index values to [0, 1] range for NDC depth
    // Use global max_z if available (for consistent quad/text interleaving)
    let max_z = state.current_max_z.unwrap_or_else(|| {
        state.scaled_styled_text_buffer.iter()
            .map(|i| i.z_index[0])
            .fold(1.0_f32, |a, b| a.max(b))
    });

    if max_z > 0.0 {
        let z_scale = 0.999 / max_z;
        for inst in &mut state.scaled_styled_text_buffer {
            inst.z_index[0] *= z_scale;
        }
    }

    let styled_pipeline = resources.styled_text_pipeline.as_ref()
        .ok_or(CompositorError::RenderFailed("StyledTextPipeline not initialized".to_string()))?;
    let glyph_atlas = resources.glyph_atlas.as_ref().ok_or(CompositorError::TextNotEnabled)?;
    let styled_instance_buffer = resources.styled_text_instance_buffer.as_ref()
        .ok_or(CompositorError::TextNotEnabled)?;

    let text_uniforms = TextUniforms {
        viewport_size: [width as f32, height as f32],
        _padding: [0.0, 0.0],
    };
    styled_pipeline.update_uniforms(queue, &text_uniforms);

    let buffer_capacity = state.buffer_capacity;
    let total_instances = state.scaled_styled_text_buffer.len().min(buffer_capacity);

    if state.scaled_styled_text_buffer.len() > buffer_capacity {
        tracing::warn!(
            instances = state.scaled_styled_text_buffer.len(),
            capacity = buffer_capacity,
            "Styled text instance buffer overflow"
        );
    }

    // Write ALL instances to GPU buffer
    trace_text_upload(total_instances as u32, "styled");
    queue.write_buffer(
        styled_instance_buffer,
        0,
        bytemuck::cast_slice(&state.scaled_styled_text_buffer[..total_instances]),
    );

    let atlas_bind_group_key = styled_pipeline.ensure_atlas_bind_group_cached(
        device,
        glyph_atlas.texture_view(),
    );
    let Some(atlas_bind_group) = styled_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key) else {
        return Ok(());
    };

    // Single render pass for all styled text
    let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Lumina Styled Text Pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: output,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
            depth_slice: None,
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });

    render_pass.set_pipeline(styled_pipeline.pipeline());
    render_pass.set_bind_group(0, styled_pipeline.uniform_bind_group(), &[]);
    render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
    render_pass.set_vertex_buffer(0, styled_pipeline.vertex_buffer().slice(..));
    render_pass.set_vertex_buffer(1, styled_instance_buffer.slice(..));

    // Draw each group with its scissor rect
    for (clip_bounds, start, count) in groups {
        // Clamp to buffer capacity
        let clamped_start = start.min(total_instances as u32);
        let clamped_count = count.min(total_instances as u32 - clamped_start);
        if clamped_count == 0 {
            continue;
        }

        // Set scissor rect for this group
        if let Some([x, y, w, h]) = clip_bounds {
            // Convert logical to physical pixels and clamp to viewport
            let phys_x = (x * scale).round() as u32;
            let phys_y = (y * scale).round() as u32;
            let phys_w = (w * scale).round() as u32;
            let phys_h = (h * scale).round() as u32;
            if let Some((cx, cy, cw, ch)) = crate::compositor::clamp_scissor_rect(phys_x, phys_y, phys_w, phys_h, width, height) {
                render_pass.set_scissor_rect(cx, cy, cw, ch);
            } else {
                // Scissor rect fully outside viewport, skip this draw
                continue;
            }
        } else {
            // Reset to full viewport for unclipped text
            render_pass.set_scissor_rect(0, 0, width, height);
        }

        // Draw this group's instances
        render_pass.draw(0..6, clamped_start..clamped_start + clamped_count);
    }

    Ok(())
}

/// Renders SDF (scalable) text using the SdfTextPipeline.
///
/// SDF text is resolution-independent and can scale to any size without
/// exhausting the glyph atlas. Each glyph is cached only once regardless
/// of the render size.
#[cfg(feature = "text-sdf")]
#[allow(clippy::too_many_arguments)]
fn render_sdf_text(
    state: &mut CompositorState,
    resources: &mut CompositorResources,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    output: &wgpu::TextureView,
    text_items: &[QueuedText],
    width: u32,
    height: u32,
    scale: f32,
) -> Result<(), CompositorError> {
    use crate::backend::buffers::SdfTextInstance;
    use crate::backend::pipelines::SdfTextUniforms;

    // Check if SDF text support is available
    if !resources.has_sdf_text_support() {
        // Fall back to raster rendering if SDF not available
        return render_raster_text(state, resources, device, queue, encoder, output, text_items, width, height, scale);
    }

    // Collect SDF instances
    let mut sdf_instances: Vec<SdfTextInstance> = Vec::new();

    for text in text_items {
        let text_renderer = resources.text_renderer.as_mut().ok_or(CompositorError::TextNotEnabled)?;
        let sdf_atlas = resources.sdf_atlas.as_mut().ok_or(CompositorError::TextNotEnabled)?;
        let sdf_generator = resources.sdf_generator.as_ref().ok_or(CompositorError::TextNotEnabled)?;

        // Create buffer with a base font size (layout size)
        // The actual render size is passed to prepare_buffer_sdf
        let base_size = 24.0; // Fixed layout size for metric calculation
        let buffer = if let Some(max_width) = text.max_width {
            // Scale max_width to match the layout size ratio
            let layout_max_width = max_width * (base_size / text.font_size);
            text_renderer.create_buffer_with_width_family_weight_style(
                &text.content,
                base_size,
                base_size * 1.25,
                layout_max_width,
                text.font_family.as_deref(),
                text.font_weight,
                text.font_style,
            )
        } else {
            text_renderer.create_buffer_family_weight_style(
                &text.content,
                base_size,
                base_size * 1.25,
                text.font_family.as_deref(),
                text.font_weight,
                text.font_style,
            )
        };

        // Prepare SDF instances at the target font size
        let instances = text_renderer.prepare_buffer_sdf(
            &buffer,
            sdf_atlas,
            sdf_generator,
            device,
            queue,
            text.position,
            text.color.into(),
            text.font_size, // Target render size
        );

        // Apply z_index to each glyph instance (normalized later before GPU upload)
        let z = text.z_index;
        if (scale - 1.0).abs() >= 0.001 {
            sdf_instances.extend(instances.iter().map(|i| {
                let mut scaled = i.scaled(scale);
                scaled.z_index[0] = z;
                scaled
            }));
        } else {
            sdf_instances.extend(instances.into_iter().map(|mut i| {
                i.z_index[0] = z;
                i
            }));
        }
    }

    // Early exit if no instances
    if sdf_instances.is_empty() {
        return Ok(());
    }

    // Normalize z_index values to [0, 1] range for NDC depth
    // Use global max_z if available (for consistent quad/text interleaving)
    let max_z = state.current_max_z.unwrap_or_else(|| {
        sdf_instances.iter()
            .map(|i| i.z_index[0])
            .fold(1.0_f32, |a, b| a.max(b))
    });

    if max_z > 0.0 {
        let z_scale = 0.999 / max_z;
        for inst in &mut sdf_instances {
            inst.z_index[0] *= z_scale;
        }
    }

    // Get resources for rendering
    let sdf_text_pipeline = resources.sdf_text_pipeline.as_ref().ok_or(CompositorError::TextPipelineNotInitialized)?;
    let sdf_atlas = resources.sdf_atlas.as_ref().ok_or(CompositorError::TextNotEnabled)?;
    // Use dedicated SDF instance buffer (SdfTextInstance is 160 bytes vs TextInstance's 80)
    let sdf_instance_buffer = resources.sdf_text_instance_buffer.as_ref().ok_or(CompositorError::TextNotEnabled)?;

    // Update SDF text uniforms
    let sdf_uniforms = SdfTextUniforms::new(
        [width as f32, height as f32],
        [sdf_atlas.size() as f32, sdf_atlas.size() as f32],
        4.0, // SDF range - should match generator config
    );
    sdf_text_pipeline.update_uniforms(queue, &sdf_uniforms);

    // Check buffer capacity
    let buffer_capacity = state.buffer_capacity;
    let instance_count = sdf_instances.len().min(buffer_capacity);

    if sdf_instances.len() > buffer_capacity {
        tracing::warn!(
            instances = sdf_instances.len(),
            capacity = buffer_capacity,
            "SDF text instance buffer overflow"
        );
    }

    // Upload instances to dedicated SDF GPU buffer
    trace_text_upload(instance_count as u32, "sdf");
    queue.write_buffer(
        sdf_instance_buffer,
        0,
        bytemuck::cast_slice(&sdf_instances[..instance_count]),
    );

    // Get or create atlas bind group
    let atlas_bind_group_key = sdf_text_pipeline.ensure_atlas_bind_group_cached(
        device,
        sdf_atlas.texture_view(),
    );
    let Some(atlas_bind_group) = sdf_text_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key) else {
        return Ok(());
    };

    // Render pass for SDF text
    let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Lumina SDF Text Pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: output,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
            depth_slice: None,
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });

    render_pass.set_pipeline(sdf_text_pipeline.pipeline());
    render_pass.set_bind_group(0, sdf_text_pipeline.uniform_bind_group(), &[]);
    render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
    render_pass.set_vertex_buffer(0, sdf_text_pipeline.vertex_buffer().slice(..));
    render_pass.set_vertex_buffer(1, sdf_instance_buffer.slice(..));
    render_pass.draw(0..6, 0..instance_count as u32);

    Ok(())
}

/// Renders vibrant (backdrop-adaptive) text using the VibrantTextPipeline.
///
/// Vibrant text automatically adapts its color based on the luminance of the
/// backdrop behind it, similar to Apple's vibrancy effects. Each text item's
/// VibrantTextConfig specifies primary/secondary colors and luminance thresholds.
///
/// The scene texture is used as the backdrop for luminance sampling.
#[allow(clippy::too_many_arguments)]
fn render_vibrant_text(
    state: &mut CompositorState,
    resources: &mut CompositorResources,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    output: &wgpu::TextureView,
    text_items: &[QueuedText],
    width: u32,
    height: u32,
    scale: f32,
) -> Result<(), CompositorError> {
    use crate::backend::buffers::TextInstance;

    if text_items.is_empty() {
        return Ok(());
    }

    // Check if vibrant text pipeline is available
    if resources.vibrant_text_pipeline.is_none() {
        tracing::warn!(
            "Vibrant text requested but VibrantText pipeline not enabled. \
             Text will render without backdrop adaptation. \
             Call renderer.enable_vibrant_text() or add Pipeline::VibrantText to your pipeline set."
        );
        return render_raster_text(state, resources, device, queue, encoder, output, text_items, width, height, scale);
    }

    // Scene texture is already populated by render_simple when vibrant text is queued.
    // This avoids trying to blit from the swap chain which may not be readable.

    // Prepare glyph instances (requires mutable access)
    let mut instances: Vec<TextInstance> = Vec::new();

    for text in text_items {
        let text_renderer = resources.text_renderer.as_mut().ok_or(CompositorError::TextNotEnabled)?;
        let glyph_atlas = resources.glyph_atlas.as_mut().ok_or(CompositorError::TextNotEnabled)?;

        let buffer = if let Some(max_width) = text.max_width {
            text_renderer.create_buffer_with_width_family_weight_style(
                &text.content,
                text.font_size,
                text.line_height,
                max_width,
                text.font_family.as_deref(),
                text.font_weight,
                text.font_style,
            )
        } else {
            text_renderer.create_buffer_family_weight_style(
                &text.content,
                text.font_size,
                text.line_height,
                text.font_family.as_deref(),
                text.font_weight,
                text.font_style,
            )
        };

        let text_instances = text_renderer.prepare_buffer_spaced(
            &buffer,
            glyph_atlas,
            device,
            queue,
            text.position,
            text.color.into(),
            text.letter_spacing,
        );

        // Apply z_index and scaling to each glyph instance
        let z = text.z_index;
        if (scale - 1.0).abs() >= 0.001 {
            instances.extend(text_instances.iter().map(|i| {
                let mut scaled = i.scaled(scale);
                scaled.z_index[0] = z;
                scaled
            }));
        } else {
            instances.extend(text_instances.into_iter().map(|mut i| {
                i.z_index[0] = z;
                i
            }));
        }
    }

    if instances.is_empty() {
        return Ok(());
    }

    // Normalize z_index values to [0, 1] range for NDC depth
    // Use global max_z if available (for consistent quad/text interleaving)
    let max_z = state.current_max_z.unwrap_or_else(|| {
        instances.iter()
            .map(|i| i.z_index[0])
            .fold(1.0_f32, |a, b| a.max(b))
    });

    if max_z > 0.0 {
        let scale_z = 0.999 / max_z;
        for inst in &mut instances {
            inst.z_index[0] *= scale_z;
        }
    }

    // Get the first vibrant config (all items should have one since we partitioned by vibrant)
    // For now, use the first item's config for all text in this batch
    // TODO: Group by config for mixed vibrant configurations
    let Some(config) = text_items[0].vibrant.as_ref() else {
        return Ok(());
    };

    // Check buffer capacity
    let buffer_capacity = state.buffer_capacity;
    let total_instances = instances.len().min(buffer_capacity);

    if instances.len() > buffer_capacity {
        tracing::warn!(
            instances = instances.len(),
            capacity = buffer_capacity,
            "Vibrant text instance buffer overflow"
        );
    }

    // Now get immutable resources for rendering
    let vibrant_pipeline = resources.vibrant_text_pipeline.as_ref()
        .ok_or(CompositorError::VibrantTextPipelineNotInitialized)?;
    let glyph_atlas = resources.glyph_atlas.as_ref().ok_or(CompositorError::TextNotEnabled)?;
    let vibrant_instance_buffer = resources.vibrant_text_instance_buffer.as_ref()
        .ok_or(CompositorError::TextNotEnabled)?;
    let scene_view = &resources.render_targets.scene.view;

    // Backdrop scale is [1.0, 1.0] because blit_output_to_scene stretches the
    // viewport content to fill the entire (bucketed) scene texture. The screen_pos
    // UV from the vertex shader maps directly to the scene texture UV.
    let backdrop_scale = [1.0_f32, 1.0_f32];

    // Update uniforms with this config
    let uniforms = VibrantTextUniforms {
        viewport_size: [width as f32, height as f32],
        backdrop_scale,
        primary_color: config.primary_color,
        secondary_color: config.secondary_color,
        vibrancy_params: [
            config.lum_min,
            config.lum_max,
            config.contrast_boost,
            0.0, // reserved
        ],
    };
    vibrant_pipeline.update_uniforms(queue, &uniforms);

    // Write instances to GPU buffer
    trace_text_upload(total_instances as u32, "vibrant");
    queue.write_buffer(
        vibrant_instance_buffer,
        0,
        bytemuck::cast_slice(&instances[..total_instances]),
    );

    // Create bind groups for atlas and backdrop
    let atlas_key = vibrant_pipeline.get_atlas_bind_group(device, glyph_atlas.texture_view());
    let atlas_bind_group = vibrant_pipeline.get_cached_atlas_bind_group(atlas_key)
        .ok_or(CompositorError::NotInitialized)?;

    let backdrop_key = vibrant_pipeline.get_backdrop_bind_group(device, scene_view);
    let backdrop_bind_group = vibrant_pipeline.get_cached_backdrop_bind_group(backdrop_key)
        .ok_or(CompositorError::NotInitialized)?;

    // Render pass
    let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Lumina Vibrant Text Pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: output,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
            depth_slice: None,
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });

    render_pass.set_pipeline(vibrant_pipeline.pipeline());
    render_pass.set_bind_group(0, vibrant_pipeline.uniform_bind_group(), &[]);
    render_pass.set_bind_group(1, &*atlas_bind_group, &[]);
    render_pass.set_bind_group(2, &*backdrop_bind_group, &[]);
    render_pass.set_vertex_buffer(0, vibrant_pipeline.vertex_buffer_slice());
    render_pass.set_vertex_buffer(1, vibrant_instance_buffer.slice(..));
    render_pass.draw(0..6, 0..total_instances as u32);

    Ok(())
}

// ==========================================================================
// Extracted Pure Logic (testable without GPU)
// ==========================================================================

/// Partitions queued text items into three categories for pipeline routing.
///
/// Returns `(raster, sdf, vibrant)` where:
/// - `raster`: Non-scalable, non-vibrant text (rendered with TextPipeline/StyledTextPipeline)
/// - `sdf`: Scalable, non-vibrant text (rendered with SdfTextPipeline)
/// - `vibrant`: Backdrop-adaptive text (rendered with VibrantTextPipeline)
#[cfg(feature = "text")]
pub(crate) fn partition_queued_text(
    queued: Vec<QueuedText>,
) -> (Vec<QueuedText>, Vec<QueuedText>, Vec<QueuedText>) {
    let (vibrant, non_vibrant): (Vec<_>, Vec<_>) =
        queued.into_iter().partition(|t| t.vibrant.is_some());
    let (raster, sdf): (Vec<_>, Vec<_>) =
        non_vibrant.into_iter().partition(|t| !t.scalable);
    (raster, sdf, vibrant)
}

/// Builds clip-bounds groups from a sequence of clip bounds values.
///
/// Consecutive text items with the same clip_bounds are grouped together.
/// Each group entry is `(clip_bounds, start_index, count)`.
///
/// This is used to batch draw calls by scissor rect — all glyphs with the
/// same clip bounds can be drawn in a single draw call.
pub(crate) fn group_by_clip_bounds(
    clip_bounds_seq: &[Option<[f32; 4]>],
    instance_counts: &[u32],
) -> Vec<(Option<[f32; 4]>, u32, u32)> {
    assert_eq!(clip_bounds_seq.len(), instance_counts.len());

    let mut groups: Vec<(Option<[f32; 4]>, u32, u32)> = Vec::new();
    let mut current_clip: Option<Option<[f32; 4]>> = None;
    let mut group_start: u32 = 0;
    let mut running_offset: u32 = 0;

    for (bounds, &count) in clip_bounds_seq.iter().zip(instance_counts.iter()) {
        if current_clip != Some(*bounds) {
            // Finalize previous group
            if let Some(prev) = current_clip {
                let total = running_offset - group_start;
                if total > 0 {
                    groups.push((prev, group_start, total));
                }
            }
            current_clip = Some(*bounds);
            group_start = running_offset;
        }
        running_offset += count;
    }

    // Finalize last group
    if let Some(bounds) = current_clip {
        let total = running_offset - group_start;
        if total > 0 {
            groups.push((bounds, group_start, total));
        }
    }

    groups
}

/// Normalizes z-index values to [0, 0.999] for NDC depth buffer.
///
/// If `global_max_z` is provided (from quad rendering), it's used to ensure
/// consistent z-ordering between text and quads. Otherwise, the maximum z
/// value in the slice is used.
///
/// Values are scaled linearly: `z_normalized = z * (0.999 / max_z)`.
pub(crate) fn normalize_text_z_values(z_values: &mut [f32], global_max_z: Option<f32>) {
    if z_values.is_empty() {
        return;
    }

    let max_z = global_max_z.unwrap_or_else(|| {
        z_values.iter().copied().fold(1.0_f32, f32::max)
    });

    if max_z > 0.0 {
        let z_scale = 0.999 / max_z;
        for z in z_values.iter_mut() {
            *z *= z_scale;
        }
    }
}

/// Partitions plain text items into those with and without style effects.
///
/// Items with `style: Some(...)` use StyledTextPipeline (shadow/outline).
/// Items with `style: None` use the simpler TextPipeline.
#[cfg(feature = "text")]
pub(crate) fn partition_plain_styled<'a>(
    items: &'a [&'a QueuedText],
) -> (Vec<&'a QueuedText>, Vec<&'a QueuedText>) {
    items.iter().partition(|t| t.style.is_none())
}

#[cfg(test)]
mod tests {
    use super::*;

    // ======================================================================
    // partition_queued_text
    // ======================================================================

    #[cfg(feature = "text")]
    fn make_queued_text(scalable: bool, vibrant: bool) -> QueuedText {
        use crate::api::Color;
        QueuedText {
            content: "test".to_string(),
            position: [0.0, 0.0],
            z_index: 0.0,
            font_size: 16.0,
            line_height: 20.0,
            color: Color::WHITE,
            max_width: None,
            scalable,
            style: None,
            clip_bounds: None,
            vibrant: if vibrant {
                Some(crate::compositor::state::VibrantTextConfig::default())
            } else {
                None
            },
            render_layer: Default::default(),
            font_family: None,
            letter_spacing: 0.0,
            font_weight: None,
            font_style: None,
            text_scale: 1.0,
            overflow: crate::api::TextOverflow::Clip,
        }
    }

    #[cfg(feature = "text")]
    #[test]
    fn partition_empty() {
        let (raster, sdf, vibrant) = partition_queued_text(vec![]);
        assert!(raster.is_empty());
        assert!(sdf.is_empty());
        assert!(vibrant.is_empty());
    }

    #[cfg(feature = "text")]
    #[test]
    fn partition_raster_only() {
        let items = vec![
            make_queued_text(false, false),
            make_queued_text(false, false),
        ];
        let (raster, sdf, vibrant) = partition_queued_text(items);
        assert_eq!(raster.len(), 2);
        assert!(sdf.is_empty());
        assert!(vibrant.is_empty());
    }

    #[cfg(feature = "text")]
    #[test]
    fn partition_sdf_only() {
        let items = vec![
            make_queued_text(true, false),
        ];
        let (raster, sdf, vibrant) = partition_queued_text(items);
        assert!(raster.is_empty());
        assert_eq!(sdf.len(), 1);
        assert!(vibrant.is_empty());
    }

    #[cfg(feature = "text")]
    #[test]
    fn partition_vibrant_only() {
        let items = vec![
            make_queued_text(false, true),
        ];
        let (raster, sdf, vibrant) = partition_queued_text(items);
        assert!(raster.is_empty());
        assert!(sdf.is_empty());
        assert_eq!(vibrant.len(), 1);
    }

    #[cfg(feature = "text")]
    #[test]
    fn partition_mixed() {
        let items = vec![
            make_queued_text(false, false), // raster
            make_queued_text(true, false),  // sdf
            make_queued_text(false, true),  // vibrant
            make_queued_text(false, false), // raster
            make_queued_text(true, true),   // vibrant (vibrant takes priority)
        ];
        let (raster, sdf, vibrant) = partition_queued_text(items);
        assert_eq!(raster.len(), 2);
        assert_eq!(sdf.len(), 1);
        assert_eq!(vibrant.len(), 2);
    }

    #[cfg(feature = "text")]
    #[test]
    fn partition_vibrant_overrides_scalable() {
        // Vibrant + scalable → goes to vibrant, not SDF
        let items = vec![make_queued_text(true, true)];
        let (raster, sdf, vibrant) = partition_queued_text(items);
        assert!(raster.is_empty());
        assert!(sdf.is_empty());
        assert_eq!(vibrant.len(), 1);
    }

    // ======================================================================
    // group_by_clip_bounds
    // ======================================================================

    #[test]
    fn group_clip_empty() {
        let groups = group_by_clip_bounds(&[], &[]);
        assert!(groups.is_empty());
    }

    #[test]
    fn group_clip_single_item() {
        let bounds = [None];
        let counts = [5];
        let groups = group_by_clip_bounds(&bounds, &counts);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0], (None, 0, 5));
    }

    #[test]
    fn group_clip_same_bounds_merged() {
        let bounds = [None, None, None];
        let counts = [3, 4, 2];
        let groups = group_by_clip_bounds(&bounds, &counts);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0], (None, 0, 9));
    }

    #[test]
    fn group_clip_different_bounds_separate() {
        let clip_a = Some([0.0, 0.0, 100.0, 100.0]);
        let clip_b = Some([50.0, 50.0, 200.0, 200.0]);
        let bounds = [None, clip_a, clip_b];
        let counts = [3, 4, 2];
        let groups = group_by_clip_bounds(&bounds, &counts);
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0], (None, 0, 3));
        assert_eq!(groups[1], (clip_a, 3, 4));
        assert_eq!(groups[2], (clip_b, 7, 2));
    }

    #[test]
    fn group_clip_alternating_bounds() {
        let clip_a = Some([0.0, 0.0, 100.0, 100.0]);
        let bounds = [None, clip_a, None, clip_a];
        let counts = [2, 3, 1, 4];
        let groups = group_by_clip_bounds(&bounds, &counts);
        // Consecutive runs only — does NOT merge non-adjacent same-bounds
        assert_eq!(groups.len(), 4);
        assert_eq!(groups[0], (None, 0, 2));
        assert_eq!(groups[1], (clip_a, 2, 3));
        assert_eq!(groups[2], (None, 5, 1));
        assert_eq!(groups[3], (clip_a, 6, 4));
    }

    #[test]
    fn group_clip_zero_instance_items_skipped() {
        // Items with 0 instances shouldn't create empty groups
        let bounds = [None, None];
        let counts = [0, 5];
        let groups = group_by_clip_bounds(&bounds, &counts);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0], (None, 0, 5));
    }

    // ======================================================================
    // normalize_text_z_values
    // ======================================================================

    #[test]
    fn normalize_z_empty() {
        let mut values: Vec<f32> = vec![];
        normalize_text_z_values(&mut values, None);
        assert!(values.is_empty());
    }

    #[test]
    fn normalize_z_single_value() {
        let mut values = vec![10.0];
        normalize_text_z_values(&mut values, None);
        // max_z=10, z_scale=0.999/10=0.0999
        assert!((values[0] - 0.999).abs() < 0.001);
    }

    #[test]
    fn normalize_z_multiple_values() {
        let mut values = vec![0.0, 5.0, 10.0];
        normalize_text_z_values(&mut values, None);
        // max_z=10, z_scale=0.0999
        assert!((values[0] - 0.0).abs() < 0.001);
        assert!((values[1] - 0.4995).abs() < 0.001);
        assert!((values[2] - 0.999).abs() < 0.001);
    }

    #[test]
    fn normalize_z_with_global_max() {
        let mut values = vec![0.0, 5.0, 10.0];
        normalize_text_z_values(&mut values, Some(100.0));
        // global max=100, z_scale=0.00999
        assert!((values[0] - 0.0).abs() < 0.001);
        assert!((values[1] - 0.04995).abs() < 0.001);
        assert!((values[2] - 0.0999).abs() < 0.001);
    }

    #[test]
    fn normalize_z_all_zero() {
        let mut values = vec![0.0, 0.0, 0.0];
        normalize_text_z_values(&mut values, None);
        // max_z from fold starts at 1.0, so z_scale=0.999
        // All zeros stay zero
        assert_eq!(values, vec![0.0, 0.0, 0.0]);
    }

    #[test]
    fn normalize_z_global_max_zero_no_panic() {
        let mut values = vec![0.0, 5.0];
        normalize_text_z_values(&mut values, Some(0.0));
        // max_z=0, skip normalization entirely
        assert_eq!(values, vec![0.0, 5.0]);
    }

    #[test]
    fn normalize_z_preserves_relative_ordering() {
        let mut values = vec![1.0, 3.0, 7.0, 2.0, 5.0];
        let original_order: Vec<bool> = values.windows(2).map(|w| w[0] < w[1]).collect();
        normalize_text_z_values(&mut values, None);
        let new_order: Vec<bool> = values.windows(2).map(|w| w[0] < w[1]).collect();
        assert_eq!(original_order, new_order);
    }

    #[test]
    fn normalize_z_result_within_ndc_range() {
        let mut values = vec![0.0, 50.0, 100.0, 200.0, 500.0];
        normalize_text_z_values(&mut values, None);
        for &v in &values {
            assert!(v >= 0.0, "z value {v} is negative");
            assert!(v <= 1.0, "z value {v} exceeds 1.0");
        }
    }

    // ======================================================================
    // partition_plain_styled
    // ======================================================================

    #[cfg(feature = "text")]
    #[test]
    fn partition_plain_styled_all_plain() {
        let items = vec![
            make_queued_text(false, false),
            make_queued_text(false, false),
        ];
        let refs: Vec<&QueuedText> = items.iter().collect();
        let (plain, styled) = partition_plain_styled(&refs);
        assert_eq!(plain.len(), 2);
        assert!(styled.is_empty());
    }

    #[cfg(feature = "text")]
    #[test]
    fn partition_plain_styled_mixed() {
        let mut styled_item = make_queued_text(false, false);
        styled_item.style = Some(crate::text::TextStyle::default());

        let plain_item = make_queued_text(false, false);

        let items = vec![&plain_item, &styled_item];
        let (plain, styled) = partition_plain_styled(&items);
        assert_eq!(plain.len(), 1);
        assert_eq!(styled.len(), 1);
    }

    // ======================================================================
    // scale_plain_glyph / scale_styled_glyph
    // ======================================================================

    #[test]
    fn scale_plain_glyph_scales_offset_from_origin() {
        let inst = TextInstance::new(
            [100.0, 200.0], // position: origin + glyph offset
            [10.0, 14.0],   // glyph size
            [0.0, 0.0, 1.0, 1.0],
            [1.0, 1.0, 1.0, 1.0],
        );
        let origin = [80.0, 190.0]; // text origin
        let result = scale_plain_glyph(&inst, 2.0, origin);

        // Offset from origin: (20, 10) → scaled: (40, 20)
        assert!((result.position[0] - 120.0).abs() < 0.001, "x={}", result.position[0]);
        assert!((result.position[1] - 210.0).abs() < 0.001, "y={}", result.position[1]);
        // Size doubled
        assert!((result.size[0] - 20.0).abs() < 0.001);
        assert!((result.size[1] - 28.0).abs() < 0.001);
    }

    #[test]
    fn scale_plain_glyph_at_origin_stays_in_place() {
        let inst = TextInstance::new(
            [50.0, 50.0],
            [8.0, 12.0],
            [0.0, 0.0, 1.0, 1.0],
            [1.0, 1.0, 1.0, 1.0],
        );
        // Glyph is exactly at the origin — offset is zero
        let result = scale_plain_glyph(&inst, 3.0, [50.0, 50.0]);
        assert!((result.position[0] - 50.0).abs() < 0.001);
        assert!((result.position[1] - 50.0).abs() < 0.001);
        // Size still scales
        assert!((result.size[0] - 24.0).abs() < 0.001);
        assert!((result.size[1] - 36.0).abs() < 0.001);
    }

    #[test]
    fn scale_plain_glyph_scale_one_is_identity() {
        let inst = TextInstance::new(
            [100.0, 200.0],
            [10.0, 14.0],
            [0.0, 0.0, 1.0, 1.0],
            [1.0, 1.0, 1.0, 1.0],
        );
        let result = scale_plain_glyph(&inst, 1.0, [0.0, 0.0]);
        assert_eq!(result.position, inst.position);
        assert_eq!(result.size, inst.size);
        assert_eq!(result.uv, inst.uv);
        assert_eq!(result.color, inst.color);
    }

    #[test]
    fn scale_plain_glyph_preserves_uv_and_color() {
        let inst = TextInstance::new(
            [100.0, 200.0],
            [10.0, 14.0],
            [0.1, 0.2, 0.3, 0.4],
            [0.5, 0.6, 0.7, 0.8],
        );
        let result = scale_plain_glyph(&inst, 2.5, [0.0, 0.0]);
        assert_eq!(result.uv, [0.1, 0.2, 0.3, 0.4]);
        assert_eq!(result.color, [0.5, 0.6, 0.7, 0.8]);
    }

    #[test]
    fn scale_styled_glyph_scales_offset_from_origin() {
        let inst = StyledTextInstance {
            position: [110.0, 210.0],
            size: [12.0, 16.0],
            uv: [0.0; 4],
            color: [1.0; 4],
            transform: [0.0; 4],
            origin: [0.0; 4],
            outline_color: [0.0; 4],
            outline_params: [2.0, 0.0, 0.0, 0.0],
            shadow_color: [0.0; 4],
            shadow_params: [3.0, 4.0, 5.0, 0.0],
            glyph_uv_bounds: [0.0; 4],
            z_index: [0.0; 4],
        };
        let origin = [100.0, 200.0];
        let result = scale_styled_glyph(&inst, 2.0, origin);

        // Offset (10, 10) → (20, 20)
        assert!((result.position[0] - 120.0).abs() < 0.001);
        assert!((result.position[1] - 220.0).abs() < 0.001);
        assert!((result.size[0] - 24.0).abs() < 0.001);
        assert!((result.size[1] - 32.0).abs() < 0.001);
        // Outline width scaled
        assert!((result.outline_params[0] - 4.0).abs() < 0.001);
        // Shadow offset scaled
        assert!((result.shadow_params[0] - 6.0).abs() < 0.001);
        assert!((result.shadow_params[1] - 8.0).abs() < 0.001);
        assert!((result.shadow_params[2] - 10.0).abs() < 0.001);
    }
}

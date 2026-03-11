//! Text rendering functions.
//!
//! This module contains standalone functions for rendering text using various pipelines:
//! - Plain text (TextPipeline)
//! - Styled text with shadows/outlines (StyledTextPipeline)
//! - SDF text for resolution-independent scaling (SdfTextPipeline)
//! - Vibrant text that adapts to backdrop luminance (VibrantTextPipeline)

use crate::backend::pipelines::{TextUniforms, VibrantTextUniforms};
use crate::compositor::diagnostics::trace_text_upload;
use crate::compositor::error::CompositorError;
use crate::compositor::resources::CompositorResources;
use crate::compositor::state::{CompositorState, QueuedText};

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
            queue,
            text.position,
            text.color.into(),
            text.letter_spacing,
        );

        // Apply z_index to each glyph instance (normalized later before GPU upload)
        let z = text.z_index;
        if (scale - 1.0).abs() >= 0.001 {
            state.scaled_text_buffer.extend(instances.iter().map(|i| {
                let mut scaled = i.scaled(scale);
                scaled.z_index[0] = z;
                scaled
            }));
        } else {
            state.scaled_text_buffer.extend(instances.into_iter().map(|mut i| {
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
    let atlas_bind_group = text_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key);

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
        let mut style = text.style.expect("styled text must have style");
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
            queue,
            text.position,
            style,
        );

        // Apply z_index to each glyph instance (normalized later before GPU upload)
        let z = text.z_index;
        if (scale - 1.0).abs() >= 0.001 {
            state.scaled_styled_text_buffer.extend(instances.iter().map(|i| {
                let mut scaled = i.scaled(scale);
                scaled.z_index[0] = z;
                scaled
            }));
        } else {
            state.scaled_styled_text_buffer.extend(instances.into_iter().map(|mut i| {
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
    let atlas_bind_group = styled_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key);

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
    let atlas_bind_group = sdf_text_pipeline.get_cached_atlas_bind_group(atlas_bind_group_key);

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
    let config = text_items[0].vibrant.as_ref()
        .expect("vibrant text must have vibrant config");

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

    // Compute backdrop scale for texture bucketing
    // Scene texture is bucketed (rounded up to 64px), so we need to scale UVs
    let scene_width = resources.render_targets.scene.width as f32;
    let scene_height = resources.render_targets.scene.height as f32;
    let backdrop_scale = [
        width as f32 / scene_width,
        height as f32 / scene_height,
    ];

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

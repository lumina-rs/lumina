//! Text instance accumulation helpers.
//!
//! These functions accumulate text instances into state buffers for later rendering.
//! They are separated from the render paths because they're shared across multiple
//! render implementations (simple, backdrop, feedback).
//!
//! # Text Instance Caching (Phase 5)
//!
//! A content-hash-keyed cache stores the `Vec<TextInstance>` / `Vec<StyledTextInstance>`
//! output from `prepare_buffer`. On cache hit, cached instances are reused with a
//! position delta applied, completely skipping the glyph iteration and atlas lookup path.

use std::collections::HashMap;

use crate::backend::buffers::QuadInstance;
use crate::compositor::error::CompositorError;
use crate::compositor::render::TextBatchRange;
use crate::compositor::resources::CompositorResources;
#[cfg(feature = "text-sdf")]
use crate::compositor::state::TextLane;
use crate::compositor::state::{CompositorState, QueuedText};
#[cfg(feature = "text")]
use crate::compositor::state::{EditTextRecord, TextHitCache};
#[cfg(feature = "text")]
use crate::compositor::state::{RenderBatch, SortedRenderData};
#[cfg(feature = "text")]
use crate::text::instance_cache::{CachedInstances, ContentHashParams, compute_content_hash};
use crate::text::snap::snap_origin;

/// Accumulates text instances (plain or styled) into state buffers.
///
/// Checks the text instance cache before calling `prepare_buffer`. On cache hit,
/// cached instances are reused with position delta applied. On miss, instances are
/// generated normally and stored in the cache for future frames.
#[cfg(feature = "text")]
pub(crate) fn accumulate_text_instances(
    state: &mut CompositorState,
    resources: &mut CompositorResources,
    queue: &wgpu::Queue,
    text: &QueuedText,
    scale: f32,
) -> Result<(), CompositorError> {
    let (scale_factor, font_gen, hinting, dilation) = {
        let text_renderer = resources
            .text
            .text_renderer
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        (
            text_renderer.scale_factor(),
            text_renderer.font_generation(),
            text_renderer.glyph_hinting(),
            text_renderer.glyph_dilation(),
        )
    };
    let paper = text.blend_paper(state.text.text_blend_space);
    let z = text.z_index;
    let clip_rect = crate::backend::buffers::physical_clip(text.clip_bounds, scale);
    let ts = text.text_scale;
    let has_ts = (ts - 1.0).abs() >= 0.001;
    let has_plane_3d = text.plane_3d.is_some();
    // Scaled or 3D-projected text is bilinearly resampled regardless of
    // subpixel bin, so pin its cache lookup to phase 0 (whole physical pixels)
    // to avoid churning four quarter-pixel cache variants per run during
    // modal/zoom/3D-tilt animations.
    let (cache_origin, x_phase, origin) = if has_ts || has_plane_3d {
        let whole_x = (text.position[0] * scale_factor).round() / scale_factor;
        let whole_y = (text.position[1] * scale_factor).round() / scale_factor;
        ([whole_x, whole_y], 0u8, text.position)
    } else {
        let snapped = snap_origin(text.position, scale_factor);
        (snapped.position, snapped.x_phase, snapped.position)
    };
    // Plain uniform-color text caches at alpha = 1.0 and applies alpha in
    // `append_plain_instances` so opacity animations never bust the cache.
    let raw_color: [f32; 4] = text.color.into();
    let plain_alpha_decoupled = text.spans.is_empty() && text.style.is_none();
    let (cache_color, post_opacity) = if plain_alpha_decoupled {
        (
            [raw_color[0], raw_color[1], raw_color[2], 1.0],
            raw_color[3],
        )
    } else {
        (raw_color, 1.0)
    };
    let content_hash = compute_content_hash(&ContentHashParams {
        content: &text.content,
        spans: &text.spans,
        x_phase,
        font_size: text.font_size,
        line_height: text.line_height,
        max_width: text.max_width,
        color: cache_color,
        font_family: text.font_family.as_deref(),
        font_weight: text.font_weight,
        font_style: text.font_style,
        font_features: text.font_features.as_ref(),
        font_variations: text.font_variations.as_ref(),
        letter_spacing: text.letter_spacing,
        overflow: text.overflow,
        scale_factor,
        hinting,
        dilation,
        style: text.style.as_ref(),
        direction: text.paragraph_direction,
        buffer_align: text.buffer_align(),
    });

    let resolved = crate::text::spans::resolve_spans(&text.content, &text.spans);
    let per_glyph_assumed_paper =
        text.paper.is_none() && !state.text.text_blend_space.is_linear() && !resolved.is_empty();
    // A styled text's glyphs name the row of its appearance; plain glyphs
    // carry their own colour and paper.
    let owned_style_rows: Vec<u32>;
    let style_rows: &[u32] = if text.style.is_some() {
        let has_scale = (scale - 1.0).abs() >= 0.001;
        let enlarged = if has_ts { ts } else { 1.0 } * if has_scale { scale } else { 1.0 };
        owned_style_rows = intern_span_glyph_styles(
            resources,
            text,
            &resolved,
            state.text.text_blend_space,
            enlarged,
            crate::text::GlyphDilation::Undilated,
        );
        &owned_style_rows
    } else {
        &[0]
    };

    resources.text.sync_shared_fonts();
    let mut glyph_atlas = resources
        .text
        .glyph_atlas
        .as_mut()
        .ok_or(CompositorError::TextNotEnabled)?
        .lock_mut();
    let mut color_atlas_guard = resources
        .text
        .color_glyph_atlas
        .as_mut()
        .map(|slot| slot.lock_mut());
    let color_atlas = color_atlas_guard.as_deref_mut();

    let color_gen = color_atlas.as_deref().map_or(0, |a| a.generation());
    if let Some(run) = state.text.text_instance_cache.get(
        content_hash,
        glyph_atlas.generation(),
        color_gen,
        font_gen,
    ) {
        glyph_atlas.keep(run.rows);
        if let Some(ca) = color_atlas
            && !run.color_instances.is_empty()
        {
            ca.keep(run.color_rows);
        }
        let base_pos = run.base_position;
        let stretched = run.degraded_glyphs;
        // Same phase, so the delta is a whole number of physical pixels and
        // the reused quads stay on the grid.
        let delta = [origin[0] - base_pos[0], origin[1] - base_pos[1]];
        let has_delta = delta[0].abs() > f32::EPSILON || delta[1].abs() > f32::EPSILON;
        let params = TextTransformParams {
            delta: if has_delta { Some(delta) } else { None },
            z_index: z,
            clip_rect,
            paper,
            per_glyph_assumed_paper,
            style_rows,
            text_scale: ts,
            has_text_scale: has_ts,
            origin,
            rotation: text.rotation,
            has_plane_3d,
            compositor_scale: scale,
            opacity: post_opacity,
        };

        match run.instances {
            CachedInstances::Plain(instances) => {
                append_plain_instances(&mut state.text.scaled_text_buffer, instances, &params);
            }
            CachedInstances::Styled(instances) => {
                append_styled_instances(
                    &mut state.text.scaled_styled_text_buffer,
                    instances,
                    &params,
                );
            }
        }
        if !run.color_instances.is_empty() {
            append_plain_instances(
                &mut state.text.scaled_color_text_buffer,
                run.color_instances,
                &params,
            );
        }
        state
            .fidelity
            .note_degraded(crate::compositor::Degraded::Glyph, stretched);

        return Ok(());
    }

    drop(color_atlas_guard);
    drop(glyph_atlas);

    // Cache miss — generate instances via prepare_buffer
    tracing::trace!(
        content = %truncate_for_log(&text.content),
        font_size = text.font_size,
        hash = content_hash,
        "text cache miss"
    );

    let text_renderer = resources
        .text
        .text_renderer
        .as_mut()
        .ok_or(CompositorError::TextNotEnabled)?;
    let mut glyph_atlas = resources
        .text
        .glyph_atlas
        .as_mut()
        .ok_or(CompositorError::TextNotEnabled)?
        .lock_mut();
    let mut color_atlas_guard = resources
        .text
        .color_glyph_atlas
        .as_mut()
        .map(|slot| slot.lock_mut());
    let color_atlas = color_atlas_guard.as_deref_mut();

    let buffer = create_text_buffer(text_renderer, text);

    let miss_delta = {
        let d = [origin[0] - cache_origin[0], origin[1] - cache_origin[1]];
        (d[0].abs() > f32::EPSILON || d[1].abs() > f32::EPSILON).then_some(d)
    };
    let skipped_before = text_renderer.skipped_glyphs();
    let degraded_before = text_renderer.degraded_glyphs();
    if let Some(mut style) = text.style {
        style.letter_spacing = 0.0;
        let color_gen = color_atlas.as_deref().map_or(0, |a| a.generation());
        let prepared = text_renderer.prepare_buffer_rich_styled(
            &buffer,
            &mut glyph_atlas,
            color_atlas,
            queue,
            cache_origin,
            style,
            &resolved,
        );

        if text_renderer.skipped_glyphs() == skipped_before {
            state.text.text_instance_cache.insert(
                content_hash,
                CachedInstances::Styled(prepared.styled.clone()),
                prepared.color.clone(),
                cache_origin,
                glyph_atlas.generation(),
                color_gen,
                font_gen,
                text_renderer.degraded_glyphs() - degraded_before,
            );
        }

        let params = TextTransformParams {
            delta: miss_delta,
            z_index: z,
            clip_rect,
            paper,
            per_glyph_assumed_paper,
            style_rows,
            text_scale: ts,
            has_text_scale: has_ts,
            origin,
            rotation: text.rotation,
            has_plane_3d,
            compositor_scale: scale,
            opacity: post_opacity,
        };
        append_styled_instances(
            &mut state.text.scaled_styled_text_buffer,
            &prepared.styled,
            &params,
        );
        if !prepared.color.is_empty() {
            append_plain_instances(
                &mut state.text.scaled_color_text_buffer,
                &prepared.color,
                &params,
            );
        }
    } else {
        let color_gen = color_atlas.as_deref().map_or(0, |a| a.generation());
        let prepared = text_renderer.prepare_buffer_rich(
            &buffer,
            &mut glyph_atlas,
            color_atlas,
            queue,
            cache_origin,
            cache_color,
            crate::text::TextPrepareOptions::new(),
            &resolved,
        );

        if text_renderer.skipped_glyphs() == skipped_before {
            state.text.text_instance_cache.insert(
                content_hash,
                CachedInstances::Plain(prepared.mask.clone()),
                prepared.color.clone(),
                cache_origin,
                glyph_atlas.generation(),
                color_gen,
                font_gen,
                text_renderer.degraded_glyphs() - degraded_before,
            );
        }

        let params = TextTransformParams {
            delta: miss_delta,
            z_index: z,
            clip_rect,
            paper,
            per_glyph_assumed_paper,
            style_rows,
            text_scale: ts,
            has_text_scale: has_ts,
            origin,
            rotation: text.rotation,
            has_plane_3d,
            compositor_scale: scale,
            opacity: post_opacity,
        };
        append_plain_instances(&mut state.text.scaled_text_buffer, &prepared.mask, &params);
        if !prepared.color.is_empty() {
            append_plain_instances(
                &mut state.text.scaled_color_text_buffer,
                &prepared.color,
                &params,
            );
        }
    }

    Ok(())
}

/// Accumulates vibrant text instances into the vibrant text buffer.
///
/// Vibrant text is rendered with a special shader that samples the background
/// for vibrancy effects. Uses the same text instance cache as plain text.
#[cfg(feature = "text")]
pub(crate) fn accumulate_vibrant_text_instances(
    state: &mut CompositorState,
    resources: &mut CompositorResources,
    queue: &wgpu::Queue,
    text: &QueuedText,
    scale: f32,
) -> Result<(), CompositorError> {
    resources.text.sync_shared_fonts();
    let text_renderer = resources
        .text
        .text_renderer
        .as_mut()
        .ok_or(CompositorError::TextNotEnabled)?;
    let mut glyph_atlas = resources
        .text
        .glyph_atlas
        .as_mut()
        .ok_or(CompositorError::TextNotEnabled)?
        .lock_mut();
    let mut color_atlas_guard = resources
        .text
        .color_glyph_atlas
        .as_mut()
        .map(|slot| slot.lock_mut());
    let color_atlas = color_atlas_guard.as_deref_mut();

    let scale_factor = text_renderer.scale_factor();
    let font_gen = text_renderer.font_generation();
    let z = text.z_index;
    let clip_rect = crate::backend::buffers::physical_clip(text.clip_bounds, scale);
    let ts = text.text_scale;
    let has_ts = (ts - 1.0).abs() >= 0.001;
    let has_plane_3d = text.plane_3d.is_some();
    let (cache_origin, x_phase, origin) = if has_ts || has_plane_3d {
        let whole_x = (text.position[0] * scale_factor).round() / scale_factor;
        let whole_y = (text.position[1] * scale_factor).round() / scale_factor;
        ([whole_x, whole_y], 0u8, text.position)
    } else {
        let snapped = snap_origin(text.position, scale_factor);
        (snapped.position, snapped.x_phase, snapped.position)
    };
    let raw_color: [f32; 4] = text.color.into();
    let (cache_color, post_opacity) = if text.spans.is_empty() {
        (
            [raw_color[0], raw_color[1], raw_color[2], 1.0],
            raw_color[3],
        )
    } else {
        (raw_color, 1.0)
    };
    let content_hash = compute_content_hash(&ContentHashParams {
        content: &text.content,
        spans: &text.spans,
        x_phase,
        font_size: text.font_size,
        line_height: text.line_height,
        max_width: text.max_width,
        color: cache_color,
        font_family: text.font_family.as_deref(),
        font_weight: text.font_weight,
        font_style: text.font_style,
        font_features: text.font_features.as_ref(),
        font_variations: text.font_variations.as_ref(),
        letter_spacing: text.letter_spacing,
        overflow: text.overflow,
        scale_factor,
        hinting: text_renderer.glyph_hinting(),
        dilation: text_renderer.glyph_dilation(),
        style: text.style.as_ref(),
        direction: text.paragraph_direction,
        buffer_align: text.buffer_align(),
    });

    let no_styles = [0u32];

    let color_gen = color_atlas.as_deref().map_or(0, |a| a.generation());
    if let Some(run) = state.text.text_instance_cache.get(
        content_hash,
        glyph_atlas.generation(),
        color_gen,
        font_gen,
    ) {
        glyph_atlas.keep(run.rows);
        if let Some(ca) = color_atlas
            && !run.color_instances.is_empty()
        {
            ca.keep(run.color_rows);
        }
        let base_pos = run.base_position;
        let stretched = run.degraded_glyphs;
        // Same phase, so the delta is a whole number of physical pixels and
        // the reused quads stay on the grid.
        let delta = [origin[0] - base_pos[0], origin[1] - base_pos[1]];
        let has_delta = delta[0].abs() > f32::EPSILON || delta[1].abs() > f32::EPSILON;

        if let CachedInstances::Plain(instances) = run.instances {
            let params = TextTransformParams {
                delta: if has_delta { Some(delta) } else { None },
                z_index: z,
                clip_rect,
                paper: [0.0; 4],
                per_glyph_assumed_paper: false,
                style_rows: &no_styles,
                text_scale: ts,
                has_text_scale: has_ts,
                origin,
                rotation: text.rotation,
                has_plane_3d,
                compositor_scale: scale,
                opacity: post_opacity,
            };
            append_plain_instances(
                &mut state.text.scaled_vibrant_text_buffer,
                instances,
                &params,
            );
            if !run.color_instances.is_empty() {
                append_plain_instances(
                    &mut state.text.scaled_color_text_buffer,
                    run.color_instances,
                    &params,
                );
            }
        }
        state
            .fidelity
            .note_degraded(crate::compositor::Degraded::Glyph, stretched);

        return Ok(());
    }

    // Cache miss

    let resolved = crate::text::spans::resolve_spans(&text.content, &text.spans);
    let buffer = create_text_buffer(text_renderer, text);

    let miss_delta = {
        let d = [origin[0] - cache_origin[0], origin[1] - cache_origin[1]];
        (d[0].abs() > f32::EPSILON || d[1].abs() > f32::EPSILON).then_some(d)
    };
    let skipped_before = text_renderer.skipped_glyphs();
    let degraded_before = text_renderer.degraded_glyphs();
    let color_gen = color_atlas.as_deref().map_or(0, |a| a.generation());
    let prepared = text_renderer.prepare_buffer_rich(
        &buffer,
        &mut glyph_atlas,
        color_atlas,
        queue,
        cache_origin,
        cache_color,
        crate::text::TextPrepareOptions::new(),
        &resolved,
    );

    if text_renderer.skipped_glyphs() == skipped_before {
        state.text.text_instance_cache.insert(
            content_hash,
            CachedInstances::Plain(prepared.mask.clone()),
            prepared.color.clone(),
            cache_origin,
            glyph_atlas.generation(),
            color_gen,
            font_gen,
            text_renderer.degraded_glyphs() - degraded_before,
        );
    }

    let params = TextTransformParams {
        delta: miss_delta,
        z_index: z,
        clip_rect,
        paper: [0.0; 4],
        per_glyph_assumed_paper: false,
        style_rows: &no_styles,
        text_scale: ts,
        has_text_scale: has_ts,
        origin,
        rotation: text.rotation,
        has_plane_3d,
        compositor_scale: scale,
        opacity: post_opacity,
    };
    append_plain_instances(
        &mut state.text.scaled_vibrant_text_buffer,
        &prepared.mask,
        &params,
    );
    if !prepared.color.is_empty() {
        append_plain_instances(
            &mut state.text.scaled_color_text_buffer,
            &prepared.color,
            &params,
        );
    }

    Ok(())
}

/// Puts the frame's accumulated glyph instances on the GPU, their z
/// normalised over `min_z..=max_z`, and returns the bytes written. A buffer
/// whose bytes match what it last uploaded writes nothing, so a frame of
/// unchanged text costs no upload.
#[cfg(feature = "text")]
fn upload_text_instances(
    state: &mut CompositorState,
    resources: &mut CompositorResources,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    min_z: f32,
    max_z: f32,
) -> Result<u64, CompositorError> {
    use crate::compositor::state::normalize_z;

    for inst in state
        .text
        .scaled_text_buffer
        .iter_mut()
        .chain(state.text.scaled_vibrant_text_buffer.iter_mut())
        .chain(state.text.scaled_color_text_buffer.iter_mut())
    {
        inst.set_z(normalize_z(inst.z_index(), min_z, max_z));
    }
    for inst in &mut state.text.scaled_styled_text_buffer {
        inst.set_z(normalize_z(inst.z_index(), min_z, max_z));
    }

    if !state.text.scaled_color_text_buffer.is_empty() {
        resources.ensure_color_text_pipeline(device, queue);
    }

    resources.sync_glyph_styles_staged(device, queue, encoder)?;
    let uploader = &mut resources.staging_uploader;
    let raster = upload_glyphs(
        resources.text.text_instance_buffer.as_mut(),
        device,
        queue,
        encoder,
        uploader,
        &state.text.scaled_text_buffer,
    )? + upload_glyphs(
        resources.text.styled_text_instance_buffer.as_mut(),
        device,
        queue,
        encoder,
        uploader,
        &state.text.scaled_styled_text_buffer,
    )? + upload_glyphs(
        resources.text.vibrant_text_instance_buffer.as_mut(),
        device,
        queue,
        encoder,
        uploader,
        &state.text.scaled_vibrant_text_buffer,
    )? + upload_glyphs(
        resources.text.color_text_instance_buffer.as_mut(),
        device,
        queue,
        encoder,
        uploader,
        &state.text.scaled_color_text_buffer,
    )?;

    #[cfg(feature = "text-sdf")]
    {
        for inst in &mut state.text.scaled_sdf_text_buffer {
            inst.set_z(normalize_z(inst.z_index(), min_z, max_z));
        }
        Ok(raster
            + upload_glyphs(
                resources.text.sdf_text_instance_buffer.as_mut(),
                device,
                queue,
                encoder,
                uploader,
                &state.text.scaled_sdf_text_buffer,
            )?)
    }
    #[cfg(not(feature = "text-sdf"))]
    Ok(raster)
}

/// Writes `instances` into `buffer` as far as they differ from what it holds,
/// returning the bytes written. A frame without such glyphs needs no buffer:
/// a compositor made without text has none.
#[cfg(feature = "text")]
fn upload_glyphs<T: bytemuck::Pod>(
    buffer: Option<&mut crate::compositor::resources::InstanceBuffer<T>>,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    uploader: &mut crate::backend::staging::StagingUploader,
    instances: &[T],
) -> Result<u64, CompositorError> {
    if instances.is_empty() {
        return Ok(0);
    }
    let buffer = buffer.ok_or(CompositorError::TextNotEnabled)?;
    let (_, stats, _) = buffer.upload_delta_staged(device, queue, encoder, uploader, instances);
    Ok(stats.bytes_uploaded)
}

/// Transform parameters applied to cached text instances.
#[cfg(feature = "text")]
struct TextTransformParams<'a> {
    delta: Option<[f32; 2]>,
    z_index: f32,
    /// The text's paper, as [`QueuedText::blend_paper`] gives it. Stamped
    /// like the z-index, so cached instances serve a text on any paper.
    /// All zero for vibrant text, which takes its colours from the backdrop
    /// it samples and reads no paper.
    paper: [f32; 4],
    /// When true, each glyph computes its own assumed paper from its linear
    /// ink color (used for multi-color rich text on non-solid backgrounds).
    per_glyph_assumed_paper: bool,
    /// Frame glyph-style table rows indexed by each styled glyph's palette
    /// slot (`0` = base style, `k >= 1` = span palette entry `k - 1`).
    style_rows: &'a [u32],
    clip_rect: [f32; 4],
    text_scale: f32,
    has_text_scale: bool,
    origin: [f32; 2],
    rotation: f32,
    /// When true, glyphs are projected through a 3D plane in the vertex shader,
    /// so CPU 2D screen-space clip culling must be bypassed.
    has_plane_3d: bool,
    compositor_scale: f32,
    /// Post-cache alpha multiplier for plain uniform-color text (`1.0` when
    /// alpha is already baked into the cached instances).
    opacity: f32,
}

/// Appends plain text instances to a buffer with optional position delta,
/// text scale, compositor scale, rigid planar rotation, and opacity applied.
/// Returns true when a transformed glyph quad intersects `clip_rect` in
/// physical pixels (or cannot be cheaply AABB-culled because it is rotated or
/// carries non-unit shader-side scaling).
#[cfg(feature = "text")]
#[inline]
fn glyph_intersects_clip(
    position: [f32; 2],
    size: [f32; 2],
    transform: [f32; 4],
    has_rot: bool,
    clip_rect: [f32; 4],
) -> bool {
    if has_rot
        || transform[1].abs() > 1e-6
        || (transform[2] - 1.0).abs() > 1e-4
        || (transform[3] - 1.0).abs() > 1e-4
    {
        return true;
    }
    let skew_pad = transform[0].abs() * size[1];
    let gx0 = position[0] - skew_pad;
    let gx1 = position[0] + size[0] + skew_pad;
    let gy0 = position[1];
    let gy1 = position[1] + size[1];
    let cx0 = clip_rect[0];
    let cy0 = clip_rect[1];
    let cx1 = cx0 + clip_rect[2];
    let cy1 = cy0 + clip_rect[3];
    gx1 > cx0 && gx0 < cx1 && gy1 > cy0 && gy0 < cy1
}

/// Appends plain text instances to a buffer with optional position delta,
/// text scale, compositor scale, rigid planar rotation, and opacity applied,
/// culling glyphs that fall completely outside `params.clip_rect`.
#[cfg(feature = "text")]
fn append_plain_instances(
    buffer: &mut Vec<crate::backend::buffers::TextInstance>,
    instances: &[crate::backend::buffers::TextInstance],
    params: &TextTransformParams<'_>,
) {
    let needs_scale = (params.compositor_scale - 1.0).abs() >= 0.001;
    let has_rot = params.rotation.abs() > 1e-6;
    let has_opacity = (params.opacity - 1.0).abs() > f32::EPSILON;
    let rot_pivot = [
        params.origin[0] * params.compositor_scale,
        params.origin[1] * params.compositor_scale,
    ];
    for inst in instances {
        let mut i = *inst;
        if let Some(d) = params.delta {
            i.translate(d);
        }
        if params.has_text_scale {
            i = super::text::scale_plain_glyph(&i, params.text_scale, params.origin);
        }
        if needs_scale {
            i = i.scaled(params.compositor_scale);
        }
        if !params.has_plane_3d
            && !glyph_intersects_clip(
                i.position(),
                i.size(),
                i.transform(),
                has_rot,
                params.clip_rect,
            )
        {
            continue;
        }
        if has_rot {
            super::text::rotate_plain_glyph(&mut i, params.rotation, rot_pivot);
        }
        if has_opacity {
            i.scale_alpha(params.opacity);
        }
        i.set_z(params.z_index);
        i.set_clip_rect(params.clip_rect);
        let paper = if params.per_glyph_assumed_paper {
            let color = i.color();
            let assumed = crate::math::text_blend::assumed_paper([color[0], color[1], color[2]]);
            [
                assumed.paper[0],
                assumed.paper[1],
                assumed.paper[2],
                assumed.strength,
            ]
        } else {
            params.paper
        };
        i.set_paper(paper);
        buffer.push(i);
    }
}

/// Appends styled text instances to a buffer with optional position delta,
/// text scale, compositor scale, and rigid planar rotation applied, culling
/// glyphs whose expanded quad (including outline/shadow padding) falls
/// completely outside `params.clip_rect`.
#[cfg(feature = "text")]
fn append_styled_instances(
    buffer: &mut Vec<crate::backend::buffers::StyledTextInstance>,
    instances: &[crate::backend::buffers::StyledTextInstance],
    params: &TextTransformParams<'_>,
) {
    let needs_scale = (params.compositor_scale - 1.0).abs() >= 0.001;
    let has_rot = params.rotation.abs() > 1e-6;
    let rot_pivot = [
        params.origin[0] * params.compositor_scale,
        params.origin[1] * params.compositor_scale,
    ];
    let base_style = params.style_rows.first().copied().unwrap_or(0);
    for inst in instances {
        let mut i = *inst;
        if let Some(d) = params.delta {
            i.translate(d);
        }
        if params.has_text_scale {
            i = super::text::scale_styled_glyph(&i, params.text_scale, params.origin);
        }
        if needs_scale {
            i = i.scaled(params.compositor_scale);
        }
        if !params.has_plane_3d
            && !glyph_intersects_clip(
                i.position(),
                i.size(),
                i.transform(),
                has_rot,
                params.clip_rect,
            )
        {
            continue;
        }
        if has_rot {
            super::text::rotate_styled_glyph(&mut i, params.rotation, rot_pivot);
        }
        i.set_z(params.z_index);
        i.set_clip_rect(params.clip_rect);
        let style_row = params
            .style_rows
            .get(i.style() as usize)
            .copied()
            .unwrap_or(base_style);
        i.set_style(style_row);
        buffer.push(i);
    }
}

/// The appearance row of `text`'s outlined or distance-field glyphs: its
/// colours as it was queued with them, the paper its coverage blends for in
/// `text_blend`, and its outline and shadow in target pixels. `enlarged` is
/// how much its glyphs are drawn larger than the size those lengths are
/// given at: its subtree's zoom times the display scale. `dilation` is how
/// the shader thickens the glyphs: the renderer's setting for distance-field
/// glyphs, and `Undilated` for raster ones, which are thickened when they
/// are rasterized.
#[cfg(feature = "text")]
pub(crate) fn glyph_style(
    text: &QueuedText,
    text_blend: crate::backend::BlendSpace,
    enlarged: f32,
    dilation: crate::text::GlyphDilation,
) -> crate::backend::GlyphStyle {
    let paper = text.blend_paper(text_blend);
    let plain: [f32; 4] = text.color.into();
    let [r, g, b, _] = text.style.map_or(plain, |style| style.fill);
    let dilation = dilation.px(text.font_size * enlarged, [r, g, b]);
    match text.style {
        Some(style) => crate::backend::GlyphStyle {
            fill: style.fill,
            outline_color: style.outline_color,
            shadow_color: style.shadow_color,
            shadow_offset: style.shadow_offset.map(|offset| offset * enlarged),
            shadow_blur: style.shadow_blur * enlarged,
            outline_width: style.outline_width * enlarged,
            dilation,
            ..crate::backend::GlyphStyle::plain(style.fill, paper)
        },
        None => crate::backend::GlyphStyle {
            dilation,
            ..crate::backend::GlyphStyle::plain(plain, paper)
        },
    }
}

/// The row of the frame's glyph style table that holds `style`. Without a
/// table (text was never enabled) nothing draws glyphs to read one.
#[cfg(feature = "text")]
pub(crate) fn intern_glyph_style(
    resources: &mut CompositorResources,
    style: crate::backend::GlyphStyle,
) -> u32 {
    resources
        .text
        .glyph_styles
        .as_mut()
        .map_or(0, |table| table.intern(style))
}

/// Interns one [`GlyphStyle`](crate::backend::GlyphStyle) row per palette slot
/// (`0` = base text style, `k >= 1` = `resolved.palette[k - 1]`), reusing slot
/// `0` for spans that inherit both fill color and font size.
#[cfg(feature = "text")]
pub(crate) fn intern_span_glyph_styles(
    resources: &mut CompositorResources,
    text: &QueuedText,
    resolved: &crate::text::spans::ResolvedSpans,
    text_blend: crate::backend::BlendSpace,
    enlarged: f32,
    dilation: crate::text::GlyphDilation,
) -> Vec<u32> {
    let base = glyph_style(text, text_blend, enlarged, dilation);
    let base_row = intern_glyph_style(resources, base);
    if resolved.is_empty() {
        return vec![base_row];
    }
    let mut rows = Vec::with_capacity(resolved.palette.len() + 1);
    rows.push(base_row);
    for span in &resolved.palette {
        if span.color.is_none() && span.font_size.is_none() {
            rows.push(base_row);
            continue;
        }
        let mut row = base;
        if let Some(color) = span.color {
            row.fill = color.into();
            if text.paper.is_none() && !text_blend.is_linear() {
                let assumed = crate::math::text_blend::assumed_paper([
                    color.linear_r(),
                    color.linear_g(),
                    color.linear_b(),
                ]);
                row.paper = [
                    assumed.paper[0],
                    assumed.paper[1],
                    assumed.paper[2],
                    assumed.strength,
                ];
            }
        }
        let span_size = span.font_size.unwrap_or(text.font_size);
        let [r, g, b, _] = row.fill;
        row.dilation = dilation.px(span_size * enlarged, [r, g, b]);
        rows.push(intern_glyph_style(resources, row));
    }
    rows
}

/// Maps a [`TextOverflow`](crate::api::TextOverflow) to the matching shaped
/// buffer-creation call. This is the single source of truth for the overflow →
/// wrap/ellipsize/single-line decision; every render path routes through it so
/// the behavior cannot drift between paths (a missing gate here once caused
/// `Clip` text to wrap).
///
/// - `Ellipsis`/`MiddleEllipsis` → ellipsized at `max_width` (truncates with `…`)
/// - `Wrap` with a `max_width` → wrapped, treating the width as the wrap boundary
/// - everything else, including `Clip` → single-line; horizontal overflow is
///   clipped at render time, never wrapped
///
/// Callers pass resolved metrics rather than a `QueuedText` so paths that shape
/// at a different size (the SDF path uses a fixed layout size) can supply their
/// own `font_size`/`line_height`/`max_width` while sharing the decision logic.
/// For the common case of shaping straight from a `QueuedText`, use
/// [`create_text_buffer`].
#[cfg(feature = "text")]
#[allow(clippy::too_many_arguments)]
pub(crate) fn create_buffer_for_overflow(
    text_renderer: &mut crate::text::TextRenderer,
    content: &str,
    spans: &[crate::api::StyledSpan],
    font_size: f32,
    line_height: f32,
    letter_spacing: f32,
    max_width: Option<f32>,
    overflow: crate::api::TextOverflow,
    font_family: Option<&str>,
    font_weight: Option<u16>,
    font_style: Option<crate::api::FontStyle>,
    font_features: Option<&crate::api::FontFeatures>,
    font_variations: Option<&crate::api::FontVariations>,
    direction: Option<crate::api::ResolvedDirection>,
    align: Option<crate::text::PhysicalAlign>,
) -> crate::text::TextBuffer {
    // A capped wrap ellipsizes too, but only once a width bounds it — with
    // no width there is nothing to wrap against and the run is one line.
    let needs_ellipsize = match overflow {
        crate::api::TextOverflow::Ellipsis | crate::api::TextOverflow::MiddleEllipsis => true,
        crate::api::TextOverflow::Wrap { max_lines } => max_lines.is_some() && max_width.is_some(),
        crate::api::TextOverflow::Clip => false,
    };

    let ellipsize = if needs_ellipsize {
        crate::text::Ellipsize::for_overflow(overflow)
    } else {
        crate::text::Ellipsize::NONE
    };
    let width = if needs_ellipsize {
        Some(max_width.unwrap_or(f32::MAX))
    } else if matches!(overflow, crate::api::TextOverflow::Wrap { .. }) {
        // Only Wrap honors the width as a wrap boundary. Clip stays single-line;
        // its horizontal overflow is clipped at render time, not wrapped.
        max_width
    } else {
        None
    };

    text_renderer.create_buffer_for_run(
        content,
        spans,
        font_size,
        line_height,
        letter_spacing,
        width,
        font_family,
        font_weight,
        font_style,
        ellipsize,
        font_features,
        font_variations,
        direction,
        align,
    )
}

/// Shapes a queued text for the SDF pipeline at its fixed layout size.
///
/// SDF glyphs are shaped at a fixed layout size and rescaled to the target
/// size at render time, so the atlas stays size-independent. Metrics (font
/// size, line height, and any wrap/ellipsize width) are expressed in that
/// layout space, then the shared overflow decision is applied.
///
/// `font_size` is the size the text is drawn at, above zero: the layout
/// space is a multiple of it.
#[cfg(feature = "text-sdf")]
pub(crate) fn create_sdf_text_buffer(
    text_renderer: &mut crate::text::TextRenderer,
    text: &QueuedText,
    font_size: f32,
) -> crate::text::TextBuffer {
    // Laid out at a fixed size and scaled to the text's. Its line height and
    // wrap width scale with it, so its baselines fall where the raster
    // lane's do.
    let base_size = 24.0;
    let layout_scale = base_size / font_size;
    let scaled_spans: Vec<crate::api::StyledSpan> = if text.spans.is_empty() {
        Vec::new()
    } else {
        text.spans
            .iter()
            .map(|span| crate::api::StyledSpan {
                range: span.range.clone(),
                style: span.style.scaled_and_faded(layout_scale, 1.0),
            })
            .collect()
    };
    create_buffer_for_overflow(
        text_renderer,
        &text.content,
        &scaled_spans,
        base_size,
        text.line_height * layout_scale,
        text.letter_spacing * layout_scale,
        text.max_width.map(|w| w * layout_scale),
        text.overflow,
        text.font_family.as_deref(),
        text.font_weight,
        text.font_style,
        text.font_features.as_ref(),
        text.font_variations.as_ref(),
        text.paragraph_direction,
        text.buffer_align(),
    )
}

/// A scalable text's glyph instances in physical pixels at display `scale`:
/// plain, or a layer at a time (shadows, rings, fills) when it is styled,
/// with its subtree zoom, display scale and physical clip rect applied. Every
/// path that draws through the SDF lane builds them here and sets their z.
#[cfg(feature = "text-sdf")]
pub(crate) struct ScaledSdfText {
    pub sdf: Vec<crate::backend::buffers::SdfTextInstance>,
    pub color: Vec<crate::backend::buffers::TextInstance>,
}

#[cfg(feature = "text-sdf")]
pub(crate) fn sdf_text_instances(
    resources: &mut CompositorResources,
    queue: &wgpu::Queue,
    text: &QueuedText,
    scale: f32,
    text_blend: crate::backend::BlendSpace,
) -> Result<ScaledSdfText, CompositorError> {
    sdf_text_instances_with_buffer(resources, queue, text, None, scale, text_blend)
}

#[cfg(feature = "text-sdf")]
fn sdf_text_instances_with_buffer(
    resources: &mut CompositorResources,
    queue: &wgpu::Queue,
    text: &QueuedText,
    preshaped: Option<&crate::text::TextBuffer>,
    scale: f32,
    text_blend: crate::backend::BlendSpace,
) -> Result<ScaledSdfText, CompositorError> {
    resources.text.sync_shared_fonts();
    let text_renderer = resources
        .text
        .text_renderer
        .as_mut()
        .ok_or(CompositorError::TextNotEnabled)?;
    let mut sdf_atlas = resources
        .text
        .sdf_atlas
        .as_mut()
        .ok_or(CompositorError::TextNotEnabled)?
        .lock_mut();
    let mut color_atlas_guard = resources
        .text
        .color_glyph_atlas
        .as_mut()
        .map(|slot| slot.lock_mut());
    let color_atlas = color_atlas_guard.as_deref_mut();
    let sdf_generator = resources
        .text
        .sdf_generator
        .as_ref()
        .ok_or(CompositorError::TextNotEnabled)?;

    let font_size = crate::text::size::drawable_size(text.font_size);
    if font_size == 0.0 {
        return Ok(ScaledSdfText {
            sdf: Vec::new(),
            color: Vec::new(),
        });
    }
    let dilation = text_renderer.glyph_dilation();
    let owned_buffer;
    let buffer = match preshaped {
        Some(buf) => buf,
        None => {
            owned_buffer = create_sdf_text_buffer(text_renderer, text, font_size);
            &owned_buffer
        }
    };
    let prepared = match text.style {
        Some(mut style) => {
            style.letter_spacing = 0.0;
            text_renderer.prepare_buffer_sdf_styled_with_color(
                buffer,
                &mut sdf_atlas,
                color_atlas,
                sdf_generator,
                queue,
                text.position,
                style,
                font_size,
            )
        }
        None => text_renderer.prepare_buffer_sdf_with_color(
            buffer,
            &mut sdf_atlas,
            color_atlas,
            sdf_generator,
            queue,
            text.position,
            font_size,
            0.0,
            text.color.alpha(),
        ),
    };
    drop(color_atlas_guard);
    drop(sdf_atlas);

    // Clip bounds live in logical content space; the fragment shader
    // compares against physical pixel positions, so scale them up front.
    let phys_clip = crate::backend::buffers::physical_clip(text.clip_bounds, scale);
    let ts = text.text_scale;
    let has_ts = (ts - 1.0).abs() >= 0.001;
    let origin = text.position;
    let has_scale = (scale - 1.0).abs() >= 0.001;
    let enlarged = if has_ts { ts } else { 1.0 } * if has_scale { scale } else { 1.0 };
    let resolved = crate::text::spans::resolve_spans(&text.content, &text.spans);
    let style_rows =
        intern_span_glyph_styles(resources, text, &resolved, text_blend, enlarged, dilation);
    let base_style = style_rows.first().copied().unwrap_or(0);
    let has_rot = text.rotation.abs() > 1e-6;
    let rot_pivot = [origin[0] * scale, origin[1] * scale];
    let sdf = prepared
        .sdf
        .into_iter()
        .map(|mut i| {
            if has_ts {
                i = super::text::scale_sdf_glyph(&i, ts, origin);
            }
            if has_scale {
                i = i.scaled(scale);
            }
            if has_rot {
                super::text::rotate_sdf_glyph(&mut i, text.rotation, rot_pivot);
            }
            i.set_clip_rect(phys_clip);
            let style_row = style_rows
                .get(i.style() as usize)
                .copied()
                .unwrap_or(base_style);
            i.set_style(style_row);
            i
        })
        .collect();
    let color = prepared
        .color
        .into_iter()
        .map(|mut i| {
            if has_ts {
                i = super::text::scale_plain_glyph(&i, ts, origin);
            }
            if has_scale {
                i = i.scaled(scale);
            }
            if has_rot {
                super::text::rotate_plain_glyph(&mut i, text.rotation, rot_pivot);
            }
            i.set_clip_rect(phys_clip);
            i
        })
        .collect();
    Ok(ScaledSdfText { sdf, color })
}

/// Accumulates SDF (scalable) text instances into the state buffer.
///
/// The scalable lane's counterpart to [`accumulate_text_instances`]: the
/// text's [`sdf_text_instances`] land in `scaled_sdf_text_buffer` at its
/// z-index, ready for the single per-frame upload. Color glyphs bypass SDF and
/// land in `scaled_color_text_buffer` at the same z-index.
///
/// The text instance cache is deliberately raster-only: scalable text's
/// primary use is per-frame size animation, where a content-keyed cache
/// never hits, and static scalable text re-shapes at the same cost the
/// immediate-mode SDF path already pays. Atlas work is unaffected — glyphs
/// are cached in the SDF atlas by (font, glyph) regardless of size.
#[cfg(feature = "text-sdf")]
pub(crate) fn accumulate_sdf_text_instances(
    state: &mut CompositorState,
    resources: &mut CompositorResources,
    queue: &wgpu::Queue,
    text: &QueuedText,
    scale: f32,
) -> Result<(), CompositorError> {
    accumulate_sdf_text_instances_with_buffer(state, resources, queue, text, None, scale)
}

#[cfg(feature = "text-sdf")]
pub(crate) fn accumulate_sdf_text_instances_with_buffer(
    state: &mut CompositorState,
    resources: &mut CompositorResources,
    queue: &wgpu::Queue,
    text: &QueuedText,
    preshaped: Option<&crate::text::TextBuffer>,
    scale: f32,
) -> Result<(), CompositorError> {
    let prepared = sdf_text_instances_with_buffer(
        resources,
        queue,
        text,
        preshaped,
        scale,
        state.text.text_blend_space,
    )?;
    state
        .text
        .scaled_sdf_text_buffer
        .extend(prepared.sdf.into_iter().map(|i| i.z(text.z_index)));
    state
        .text
        .scaled_color_text_buffer
        .extend(prepared.color.into_iter().map(|i| i.z(text.z_index)));
    Ok(())
}

/// Shapes a slice of scalable text items once, generates every unique missing
/// SDF glyph across all of them in a single parallel batch, inserts them into
/// the SDF atlas in layout order, and returns the shaped buffers so the caller
/// can build instances without shaping twice.
#[cfg(feature = "text-sdf")]
pub(crate) fn prewarm_sdf_text_batch(
    resources: &mut CompositorResources,
    queue: &wgpu::Queue,
    texts: &[&QueuedText],
) -> Result<Vec<Option<crate::text::TextBuffer>>, CompositorError> {
    resources.text.sync_shared_fonts();
    let text_renderer = resources
        .text
        .text_renderer
        .as_mut()
        .ok_or(CompositorError::TextNotEnabled)?;
    let mut sdf_atlas = resources
        .text
        .sdf_atlas
        .as_mut()
        .ok_or(CompositorError::TextNotEnabled)?
        .lock_mut();
    let has_color_atlas = resources.text.color_glyph_atlas.is_some();
    let sdf_generator = resources
        .text
        .sdf_generator
        .as_ref()
        .ok_or(CompositorError::TextNotEnabled)?;

    let buffers: Vec<Option<crate::text::TextBuffer>> = texts
        .iter()
        .map(|text| {
            let font_size = crate::text::size::drawable_size(text.font_size);
            if font_size == 0.0 {
                None
            } else {
                Some(create_sdf_text_buffer(text_renderer, text, font_size))
            }
        })
        .collect();
    let buf_refs: Vec<&crate::text::TextBuffer> = buffers.iter().flatten().collect();
    if !buf_refs.is_empty() {
        text_renderer.ensure_sdf_buffers_in_atlas(
            &buf_refs,
            &mut sdf_atlas,
            has_color_atlas,
            sdf_generator,
            queue,
        );
    }
    Ok(buffers)
}

/// Creates a shaped text buffer for a queued text item.
///
/// Thin wrapper over [`create_buffer_for_overflow`] that supplies the item's own
/// metrics. Shared across every text render path so the overflow decision lives
/// in exactly one place.
#[cfg(feature = "text")]
pub(crate) fn create_text_buffer(
    text_renderer: &mut crate::text::TextRenderer,
    text: &QueuedText,
) -> crate::text::TextBuffer {
    create_buffer_for_overflow(
        text_renderer,
        &text.content,
        &text.spans,
        text.font_size,
        text.line_height,
        text.letter_spacing,
        text.max_width,
        text.overflow,
        text.font_family.as_deref(),
        text.font_weight,
        text.font_style,
        text.font_features.as_ref(),
        text.font_variations.as_ref(),
        text.paragraph_direction,
        text.buffer_align(),
    )
}

/// Decoration quads derived from shaped text runs: span backgrounds that paint
/// behind glyphs, and underlines, strikethroughs, selections, and carets that
/// paint at or above glyphs.
#[cfg(feature = "text")]
#[derive(Default)]
pub(crate) struct TextDecorationQuads {
    /// Span background highlight quads (behind text glyphs).
    pub under_text: Vec<QuadInstance>,
    /// Submission `call_order` parallel to `under_text`.
    pub under_text_orders: Vec<u32>,
    /// Underlines, strikethroughs, selection highlights, and caret quads.
    pub over_text: Vec<QuadInstance>,
    /// Submission `call_order` parallel to `over_text`.
    pub over_text_orders: Vec<u32>,
}

/// Generates text decoration quads (span backgrounds, underlines,
/// strikethroughs) and edit decoration quads (caret, selection) for queued
/// text items, populating `state.text_hit_caches` and `edit_text_layouts` for
/// edited items.
///
/// `scale` converts each text item's logical `clip_bounds` into physical
/// pixels for [`QuadInstance::clip_rect`]. When `record_edit_state` is false
/// (offscreen RTT passes), hit caches and IME anchors are left untouched.
#[cfg(feature = "text")]
pub(crate) fn generate_text_decoration_quads(
    state: &mut CompositorState,
    resources: &mut CompositorResources,
    text_items: &[QueuedText],
    scale: f32,
    record_edit_state: bool,
) -> TextDecorationQuads {
    let text_renderer = match resources.text.text_renderer.as_mut() {
        Some(tr) => tr,
        None => return TextDecorationQuads::default(),
    };

    if record_edit_state {
        // The records of the edited text a frame shows start empty each frame.
        state.text.clear_edit_records();
        #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
        state.edit_text_layouts.clear();
    }

    let mut out = TextDecorationQuads::default();
    for text in text_items {
        collect_item_text_decorations(
            state,
            text_renderer,
            text,
            text.clip_bounds,
            scale,
            record_edit_state,
            &mut out,
        );
    }

    out
}

/// Generates text decoration quads for a single [`QueuedText`] item, appending
/// span backgrounds into `out.under_text` and underlines, strikethroughs,
/// selections, and carets into `out.over_text`.
///
/// `clip_bounds` overrides `text.clip_bounds` so direct-scroll items can
/// intersect with their scroll container's visible viewport clip.
#[cfg(feature = "text")]
#[allow(clippy::too_many_arguments)]
pub(crate) fn collect_item_text_decorations(
    state: &mut CompositorState,
    text_renderer: &mut crate::text::TextRenderer,
    text: &QueuedText,
    clip_bounds: Option<[f32; 4]>,
    scale: f32,
    record_edit_state: bool,
    out: &mut TextDecorationQuads,
) {
    let has_edit = text.edit_info.is_some();
    let has_span_decos = crate::api::text_content::spans_have_decorations(&text.spans);
    if !has_edit && !has_span_decos {
        return;
    }

    let inv_scale = 1.0 / text_renderer.scale_factor();
    {
        let buffer = create_text_buffer(text_renderer, text);
        let phys_clip = crate::backend::buffers::physical_clip(clip_bounds, scale);
        let ts = text.text_scale;
        let has_ts = (ts - 1.0).abs() >= 0.001;
        let has_rot = text.rotation.abs() > 1e-6;
        let (rot_sin, rot_cos) = if has_rot {
            text.rotation.sin_cos()
        } else {
            (0.0, 1.0)
        };
        let place_quad = |x: f32, y: f32, w: f32, h: f32, z: f32, color: crate::api::Color| {
            let (lx, ly, qw, qh) = if has_ts {
                (x * ts, y * ts, w * ts, h * ts)
            } else {
                (x, y, w, h)
            };
            let (qx, qy) = if has_rot {
                let cx_local = lx + qw * 0.5;
                let cy_local = ly + qh * 0.5;
                let cx = text.position[0] + rot_cos * cx_local - rot_sin * cy_local;
                let cy = text.position[1] + rot_sin * cx_local + rot_cos * cy_local;
                (cx - qw * 0.5, cy - qh * 0.5)
            } else {
                (text.position[0] + lx, text.position[1] + ly)
            };
            let mut quad = QuadInstance::at_size(qx, qy, qw, qh)
                .z(z)
                .layer(text.render_layer)
                .color(color);
            if has_rot {
                let half = text.rotation * 0.5;
                quad = quad.rotation_quat([0.0, 0.0, half.sin(), half.cos()]);
            }
            quad.clip_rect = phys_clip;
            quad
        };

        if has_span_decos {
            let resolved = crate::text::spans::resolve_spans(&text.content, &text.spans);
            let base_color: [f32; 4] = text.color.into();

            struct RunChunk {
                meta: usize,
                x_min: f32,
                x_max: f32,
                baseline: f32,
                font_size: f32,
                underline_offset: f32,
                underline_size: f32,
                strikethrough_offset: f32,
                strikethrough_size: f32,
            }

            for line in buffer.layout.lines() {
                let metrics = line.metrics();
                let line_top = metrics.block_min_coord * inv_scale;
                let line_height = metrics.line_height * inv_scale;
                let mut chunks: Vec<RunChunk> = Vec::new();
                for item in line.items() {
                    let parley::PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                        continue;
                    };
                    let adv = glyph_run.advance();
                    if adv <= 0.0 {
                        continue;
                    }
                    let x_min = glyph_run.offset();
                    let fm = glyph_run.run().font_metrics();
                    chunks.push(RunChunk {
                        meta: glyph_run.style().brush,
                        x_min,
                        x_max: x_min + adv,
                        baseline: glyph_run.baseline(),
                        font_size: glyph_run.run().font_size(),
                        underline_offset: fm.underline_offset,
                        underline_size: fm.underline_size,
                        strikethrough_offset: fm.strikethrough_offset,
                        strikethrough_size: fm.strikethrough_size,
                    });
                }

                // Span backgrounds (contiguous runs of equal background color)
                let mut i = 0;
                while i < chunks.len() {
                    let Some(bg) = resolved.background_for(chunks[i].meta) else {
                        i += 1;
                        continue;
                    };
                    let mut x_min = chunks[i].x_min;
                    let mut x_max = chunks[i].x_max;
                    let mut j = i + 1;
                    while j < chunks.len() && resolved.background_for(chunks[j].meta) == Some(bg) {
                        x_min = x_min.min(chunks[j].x_min);
                        x_max = x_max.max(chunks[j].x_max);
                        j += 1;
                    }
                    let w = (x_max - x_min) * inv_scale;
                    if w > 0.0 {
                        out.under_text.push(place_quad(
                            x_min * inv_scale,
                            line_top,
                            w,
                            line_height,
                            text.z_index,
                            bg,
                        ));
                        out.under_text_orders.push(text.call_order);
                    }
                    i = j;
                }

                // Underlines and strikethroughs coalesced across adjacent chunks
                // sharing the same span style metadata.
                for group in chunks.chunk_by(|a, b| a.meta == b.meta) {
                    let meta = group[0].meta;
                    let Some(span_style) = resolved.style_for(meta) else {
                        continue;
                    };
                    if !span_style.underline && !span_style.strikethrough {
                        continue;
                    }
                    let mut x_min = f32::INFINITY;
                    let mut x_max = f32::NEG_INFINITY;
                    for c in group {
                        x_min = x_min.min(c.x_min);
                        x_max = x_max.max(c.x_max);
                    }
                    let w = (x_max - x_min) * inv_scale;
                    if !x_min.is_finite() || w <= 0.0 {
                        continue;
                    }
                    let x = x_min * inv_scale;
                    let ref_chunk = &group[0];
                    let baseline_y = ref_chunk.baseline * inv_scale;
                    let font_size_logical = ref_chunk.font_size * inv_scale;

                    if span_style.underline {
                        let color = crate::api::Color::from_linear_array(
                            resolved.underline_color_for(meta, base_color),
                        );
                        let thickness = (ref_chunk.underline_size * inv_scale).max(1.0);
                        let offset = if ref_chunk.underline_offset.abs() > 1e-4 {
                            ref_chunk.underline_offset * inv_scale
                        } else {
                            -0.12 * font_size_logical
                        };
                        let y = baseline_y - offset;
                        match span_style.underline_style {
                            crate::api::UnderlineStyle::Solid => {
                                out.over_text.push(place_quad(
                                    x,
                                    y,
                                    w,
                                    thickness,
                                    text.z_index,
                                    color,
                                ));
                                out.over_text_orders.push(text.call_order);
                            }
                            crate::api::UnderlineStyle::Dotted => {
                                // `thickness` is at least 1.0 logical px, so `dot >= 2.0`.
                                let dot = thickness * 2.0;
                                let pitch = dot * 1.85;
                                let radius = dot * 0.5;
                                let mut cursor = x;
                                while cursor + dot * 0.5 <= x + w {
                                    let mut quad =
                                        place_quad(cursor, y, dot, dot, text.z_index, color);
                                    quad.radii = [radius; 4];
                                    out.over_text.push(quad);
                                    out.over_text_orders.push(text.call_order);
                                    cursor += pitch;
                                }
                            }
                            crate::api::UnderlineStyle::Wavy => {
                                let dot = thickness * 1.75;
                                let pitch = dot * 1.15;
                                let amplitude = dot * 0.65;
                                let radius = dot * 0.5;
                                let mut cursor = x;
                                let mut idx = 0usize;
                                while cursor + dot * 0.5 <= x + w {
                                    let phase = (idx as f32) * std::f32::consts::FRAC_PI_2;
                                    let dy = phase.sin() * amplitude;
                                    let mut quad =
                                        place_quad(cursor, y + dy, dot, dot, text.z_index, color);
                                    quad.radii = [radius; 4];
                                    out.over_text.push(quad);
                                    out.over_text_orders.push(text.call_order);
                                    cursor += pitch;
                                    idx += 1;
                                }
                            }
                        }
                    }

                    if span_style.strikethrough {
                        let color = crate::api::Color::from_linear_array(
                            resolved.strikethrough_color_for(meta, base_color),
                        );
                        let thickness = (ref_chunk.strikethrough_size * inv_scale).max(1.0);
                        let offset = if ref_chunk.strikethrough_offset.abs() > 1e-4 {
                            ref_chunk.strikethrough_offset * inv_scale
                        } else {
                            0.3 * font_size_logical
                        };
                        let y = baseline_y - offset;
                        out.over_text
                            .push(place_quad(x, y, w, thickness, text.z_index, color));
                        out.over_text_orders.push(text.call_order);
                    }
                }
            }
        }

        let Some(ref edit_info) = text.edit_info else {
            return;
        };

        let cursor = edit_info.caret.as_ref().and_then(|caret| {
            text_renderer
                .get_cursor_pos(&buffer, caret.byte_offset)
                .map(|position| (caret, position))
        });

        let selection_endpoints = edit_info.selection.as_ref().and_then(|sel| {
            let start = sel.anchor.min(sel.active);
            let end = sel.anchor.max(sel.active);
            if start == end {
                return None;
            }
            let (sx, sy, sh) = text_renderer.get_cursor_pos(&buffer, start)?;
            let (ex, ey, eh) = text_renderer.get_cursor_pos(&buffer, end)?;
            Some((
                crate::layout::Rect::new(text.position[0] + sx, text.position[1] + sy, 0.0, sh),
                crate::layout::Rect::new(text.position[0] + ex, text.position[1] + ey, 0.0, eh),
            ))
        });

        if record_edit_state {
            // Use the view's own key if set (widgets assign a stable key for hit-test
            // lookups), otherwise fall back to scroll container key or position-based.
            let hit_key = text
                .view_key
                .as_deref()
                .or(text.scroll_container_key.as_deref())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("edit-{:.0}-{:.0}", text.position[0], text.position[1]));
            let hit_rows = hit_rows_with_bounds(&buffer, inv_scale);
            let record = EditTextRecord {
                hit_key,
                hit: TextHitCache {
                    text_origin: text.position,
                    rows: hit_rows.rows,
                    row_bounds: hit_rows.row_bounds,
                    line_height: text.line_height,
                    rtl: hit_rows.rtl,
                },
                // The IME anchor is recorded even when the blink animation has
                // the caret at alpha 0: it must not vanish on blink-off frames.
                caret: cursor.map(|(caret, (cx, cy, ch))| {
                    crate::layout::Rect::new(
                        text.position[0] + cx,
                        text.position[1] + cy,
                        caret.width,
                        ch,
                    )
                }),
                selection_endpoints,
                #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
                layout: text.edit_text_id.map(|id| {
                    let selection = match (&edit_info.selection, &edit_info.caret) {
                        (Some(sel), _) => Some((sel.anchor, sel.active)),
                        (None, Some(caret)) => Some((caret.byte_offset, caret.byte_offset)),
                        (None, None) => None,
                    };
                    let layout = crate::a11y::text_layout::EditTextLayout::from_buffer(
                        &buffer,
                        text.position,
                        inv_scale,
                        selection,
                    );
                    (id, layout)
                }),
            };
            if let Some(container) = text.scroll_container_key.as_deref() {
                state
                    .text
                    .edit_text_in_containers
                    .entry(container.to_owned())
                    .or_default()
                    .push(record.clone());
            }
            record.file(state);
        }

        // Selection quads (above text as semi-transparent overlay, below caret)
        if let Some(ref sel) = edit_info.selection {
            let start = sel.anchor.min(sel.active);
            let end = sel.anchor.max(sel.active);
            if start != end {
                let rects = text_renderer.get_selection_rects(&buffer, start, end);
                for (sx, sy, sw, sh) in rects {
                    out.over_text
                        .push(place_quad(sx, sy, sw, sh, text.z_index, sel.color));
                    out.over_text_orders.push(text.call_order);
                }
            }
        }

        // Caret quad (in front of text)
        if let Some((caret, (cx, cy, ch))) = cursor
            && caret.color.alpha() > 0.0
        {
            out.over_text.push(
                place_quad(
                    cx - caret.width / 2.0,
                    cy - caret.height_padding,
                    caret.width,
                    ch + 2.0 * caret.height_padding,
                    text.z_index,
                    caret.color,
                )
                .corner_radius(caret.corner_radius),
            );
            out.over_text_orders.push(text.call_order);
        }
    }
}

/// Readies a z-sorted frame's text for drawing: accumulates every text
/// batch's glyphs into the frame's instance buffers, uploads them with z
/// normalised over the frame's range, and returns each text batch's ranges
/// by batch index.
///
/// Every text batch gets an entry, even one whose text draws no glyph (an
/// empty or all-space label): whoever draws the batches looks each one up.
#[cfg(feature = "text")]
pub(crate) fn prepare_batch_text(
    state: &mut CompositorState,
    resources: &mut CompositorResources,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    render_data: &SortedRenderData,
    scale: f32,
) -> Result<HashMap<usize, TextBatchRange>, CompositorError> {
    state.text.begin_frame();

    let mut ranges = HashMap::new();
    for (index, batch) in render_data.batches.iter().enumerate() {
        let range = match batch {
            RenderBatch::Quads { .. } => continue,
            #[cfg(feature = "text-sdf")]
            RenderBatch::Text {
                lane: TextLane::Scalable,
                texts,
            } => {
                let start = state.text.scaled_sdf_text_buffer.len() as u32;
                let color_start = state.text.scaled_color_text_buffer.len() as u32;
                if texts.len() >= 2 {
                    let text_refs: Vec<&QueuedText> = texts.iter().collect();
                    let buffers = prewarm_sdf_text_batch(resources, queue, &text_refs)?;
                    for (text, buf) in texts.iter().zip(buffers.iter()) {
                        accumulate_sdf_text_instances_with_buffer(
                            state,
                            resources,
                            queue,
                            text,
                            buf.as_ref(),
                            scale,
                        )?;
                    }
                } else {
                    for text in texts {
                        accumulate_sdf_text_instances(state, resources, queue, text, scale)?;
                    }
                }
                TextBatchRange {
                    sdf: filled(start, state.text.scaled_sdf_text_buffer.len()),
                    color: filled(color_start, state.text.scaled_color_text_buffer.len()),
                    plane_3d: texts
                        .first()
                        .and_then(|t| t.plane_3d)
                        .map(|p| p.scaled(scale)),
                    ..TextBatchRange::default()
                }
            }
            RenderBatch::Text { texts, .. } => {
                let plain_start = state.text.scaled_text_buffer.len() as u32;
                let styled_start = state.text.scaled_styled_text_buffer.len() as u32;
                let color_start = state.text.scaled_color_text_buffer.len() as u32;
                for text in texts {
                    accumulate_text_instances(state, resources, queue, text, scale)?;
                }
                TextBatchRange {
                    plain: filled(plain_start, state.text.scaled_text_buffer.len()),
                    styled: filled(styled_start, state.text.scaled_styled_text_buffer.len()),
                    color: filled(color_start, state.text.scaled_color_text_buffer.len()),
                    plane_3d: texts
                        .first()
                        .and_then(|t| t.plane_3d)
                        .map(|p| p.scaled(scale)),
                    ..TextBatchRange::default()
                }
            }
            RenderBatch::VibrantText { texts, .. } => {
                let start = state.text.scaled_vibrant_text_buffer.len() as u32;
                let color_start = state.text.scaled_color_text_buffer.len() as u32;
                for text in texts {
                    accumulate_vibrant_text_instances(state, resources, queue, text, scale)?;
                }
                TextBatchRange {
                    vibrant: filled(start, state.text.scaled_vibrant_text_buffer.len()),
                    color: filled(color_start, state.text.scaled_color_text_buffer.len()),
                    plane_3d: texts
                        .first()
                        .and_then(|t| t.plane_3d)
                        .map(|p| p.scaled(scale)),
                    ..TextBatchRange::default()
                }
            }
        };
        ranges.insert(index, range);
    }

    let bytes_uploaded = upload_text_instances(
        state,
        resources,
        device,
        queue,
        encoder,
        render_data.min_z,
        render_data.max_z,
    )?;
    let cache_stats = state.text.text_instance_cache.frame_stats();
    tracing::debug!(
        hits = cache_stats.hits,
        misses = cache_stats.misses,
        stale = cache_stats.stale_misses,
        new = cache_stats.misses - cache_stats.stale_misses,
        entries = cache_stats.entries,
        bytes_uploaded,
        "text cache"
    );
    Ok(ranges)
}

/// The instances a batch appended from `start` to a buffer now `len` long,
/// as `(start, count)`, or `None` when it appended none.
#[cfg(feature = "text")]
fn filled(start: u32, len: usize) -> Option<(u32, u32)> {
    let count = len as u32 - start;
    (count > 0).then_some((start, count))
}

/// Truncate a string for logging — show first 40 chars.
fn truncate_for_log(s: &str) -> &str {
    let end = s.char_indices().nth(40).map_or(s.len(), |(i, _)| i);
    &s[..end]
}

/// The grapheme boundaries of a shaped buffer, one row per visual row, in
/// logical pixels for [`TextHitCache::rows`].
///
/// A line that wraps lays out as one run per visual row and an empty line as
/// a run with no glyphs, so each run is a row; an empty one holds its line's
/// start offset at x = 0. Byte offsets count each line ending as one byte, as
/// `TextRenderer::get_cursor_pos` does.
#[cfg(feature = "text")]
struct HitRowsWithBounds {
    rows: Vec<Vec<(f32, usize)>>,
    row_bounds: Vec<(f32, f32)>,
    rtl: bool,
}

#[cfg(feature = "text")]
fn hit_rows_with_bounds(buffer: &crate::text::TextBuffer, inv_scale: f32) -> HitRowsWithBounds {
    let mut rows = Vec::new();
    let mut bounds = Vec::new();
    for line in buffer.layout.lines() {
        let stops = crate::text::bidi::visual_stops_for_line(
            &line,
            &buffer.layout,
            buffer.align,
            buffer.max_width_phys,
            inv_scale,
        );
        let mut row: Vec<(f32, usize)> = stops.into_iter().map(|s| (s.x, s.byte)).collect();
        row.dedup_by(|(ax, ab), (bx, bb)| (*ax - *bx).abs() < f32::EPSILON && ab == bb);
        rows.push(row);
        let m = line.metrics();
        bounds.push((m.block_min_coord * inv_scale, m.line_height * inv_scale));
    }
    HitRowsWithBounds {
        rows,
        row_bounds: bounds,
        rtl: buffer.layout.is_rtl(),
    }
}

#[cfg(all(test, feature = "text"))]
mod hit_rows_tests {
    use super::hit_rows_with_bounds;
    use crate::compositor::state::TextHitCache;
    use crate::text::TextRenderer;

    const FONT_SIZE: f32 = 16.0;
    const LINE_HEIGHT: f32 = 20.0;

    fn cache_for(renderer: &mut TextRenderer, text: &str, width: f32) -> TextHitCache {
        let buffer = renderer.create_buffer_with_width(text, FONT_SIZE, LINE_HEIGHT, width);
        let hit_rows = hit_rows_with_bounds(&buffer, 1.0 / renderer.scale_factor());
        TextHitCache {
            text_origin: [0.0, 0.0],
            rows: hit_rows.rows,
            row_bounds: hit_rows.row_bounds,
            line_height: LINE_HEIGHT,
            rtl: hit_rows.rtl,
        }
    }

    #[test]
    fn a_wrapped_line_gives_one_row_per_visual_row() {
        let mut renderer = TextRenderer::new();
        let text = "one two three four five six";
        let cache = cache_for(&mut renderer, text, 60.0);

        assert!(cache.rows.len() > 2, "{} rows at 60 px", cache.rows.len());
        // Each row continues where the previous one ended, past the space
        // the wrap swallowed.
        for pair in cache.rows.windows(2) {
            let ended = pair[0].iter().map(|&(_, byte)| byte).max().unwrap_or(0);
            let started = pair[1].iter().map(|&(_, byte)| byte).min().unwrap_or(0);
            assert!(
                text.get(ended..started)
                    .is_some_and(|gap| gap.trim().is_empty())
            );
        }
        assert_eq!(
            cache.caret_position(text.len()).map(|(row, _)| row),
            Some(cache.rows.len() - 1)
        );
        // A point on the second visual row lands in that row's bytes.
        let second_row: Vec<usize> = cache.rows[1].iter().map(|&(_, byte)| byte).collect();
        let hit = cache.hit_test(1.0, LINE_HEIGHT * 1.5);
        assert!(
            hit.is_some_and(|byte| second_row.contains(&byte)),
            "{hit:?} not in {second_row:?}"
        );
    }

    #[test]
    fn an_empty_line_is_a_row_holding_its_start() {
        let mut renderer = TextRenderer::new();
        let cache = cache_for(&mut renderer, "a\n\nb", 200.0);
        assert_eq!(cache.rows.len(), 3);
        assert_eq!(cache.rows[1], vec![(0.0, 2)]);
        assert_eq!(cache.caret_position(2), Some((1, 0.0)));
    }

    #[test]
    fn caret_rows_agree_with_the_drawn_caret() {
        let mut renderer = TextRenderer::new();
        let text = "wrap this sentence\nover a few rows\n\nand an empty line";
        let buffer = renderer.create_buffer_with_width(text, FONT_SIZE, LINE_HEIGHT, 70.0);
        let hit_rows = hit_rows_with_bounds(&buffer, 1.0 / renderer.scale_factor());
        let cache = TextHitCache {
            text_origin: [0.0, 0.0],
            rows: hit_rows.rows,
            row_bounds: hit_rows.row_bounds,
            line_height: LINE_HEIGHT,
            rtl: hit_rows.rtl,
        };
        for byte in (0..=text.len()).filter(|&b| text.is_char_boundary(b)) {
            let Some((_, drawn_y, _)) = renderer.get_cursor_pos(&buffer, byte) else {
                continue;
            };
            let drawn_row = (drawn_y / LINE_HEIGHT).round() as usize;
            assert_eq!(
                cache.caret_position(byte).map(|(row, _)| row),
                Some(drawn_row),
                "byte {byte}"
            );
        }
    }
}

#[cfg(all(test, feature = "text-sdf"))]
mod sdf_placement_tests {
    use super::{create_sdf_text_buffer, create_text_buffer};
    use crate::backend::headless::{HeadlessConfig, HeadlessContext};
    use crate::compositor::Compositor;
    use crate::text::{SdfAtlas, SdfCacheKey, SdfGenerator, TextRenderer};

    /// Scalable text puts each glyph where the raster lane's layout of the
    /// same text puts its pen: on the baseline the text's own line height
    /// places, at its fractional advance. The two lanes then draw one label
    /// in one place, the raster's only snapped to its pixel grid.
    #[test]
    fn scalable_glyphs_sit_on_the_raster_layouts_pens() {
        let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(16, 16).software()))
            .expect("software GPU for the SDF atlas");
        let mut compositor = Compositor::create_empty(400, 200, 1.0);
        compositor
            .text("Sharpness")
            .at(24.25, 40.5)
            .size(28.0)
            .line_height(33.6)
            .scalable()
            .queue();
        let text = compositor.state.text.queued_text[0].clone();

        let mut renderer = TextRenderer::new();
        let mut atlas = SdfAtlas::new(ctx.device(), 512, 2048);
        let generator = SdfGenerator::new();
        let buffer = create_sdf_text_buffer(&mut renderer, &text, text.font_size);
        let glyphs = renderer.prepare_buffer_sdf(
            &buffer,
            &mut atlas,
            &generator,
            ctx.queue(),
            text.position,
            text.font_size,
            text.letter_spacing,
        );

        let raster = create_text_buffer(&mut renderer, &text);
        let pens: Vec<_> = raster
            .shaped_glyphs()
            .into_iter()
            .map(|glyph| {
                (
                    SdfCacheKey::new(glyph.font_id, glyph.glyph_id),
                    [glyph.x, glyph.y],
                )
            })
            .collect();
        assert_eq!(glyphs.len(), pens.len(), "every letter has an outline");
        for (glyph, (key, pen)) in glyphs.iter().zip(&pens) {
            let bounds = atlas.get(key).expect("generated").metrics.plane_bounds;
            let want = [
                text.position[0] + pen[0] + bounds.left * text.font_size,
                text.position[1] + pen[1] - bounds.top * text.font_size,
            ];
            assert!(
                (glyph.position()[0] - want[0]).abs() < 0.01
                    && (glyph.position()[1] - want[1]).abs() < 0.01,
                "an SDF glyph's corner is at {:?}, where the raster layout puts it at {want:?}",
                glyph.position()
            );
        }
    }

    /// Letter spacing tracks every glyph of a line, the space included, as
    /// layout measures it (a run is its characters' advances plus the
    /// spacing between each pair): each glyph stands its index in the line
    /// times the spacing right of where the unspaced line puts it, plain or
    /// styled.
    #[test]
    fn scalable_glyphs_take_the_text_s_letter_spacing() {
        let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(16, 16).software()))
            .expect("software GPU for the SDF atlas");
        let mut renderer = TextRenderer::new();
        let mut atlas = SdfAtlas::new(ctx.device(), 512, 2048);
        let generator = SdfGenerator::new();
        let mut compositor = Compositor::create_empty(400, 200, 1.0);
        compositor
            .text("Sharp ness")
            .at(24.25, 40.5)
            .size(28.0)
            .line_height(33.6)
            .scalable()
            .queue();
        let text = compositor.state.text.queued_text[0].clone();
        let buffer = create_sdf_text_buffer(&mut renderer, &text, text.font_size);
        // The space at 5 draws nothing but is tracked.
        let indices = [0, 1, 2, 3, 4, 6, 7, 8, 9];

        let mut plain = |spacing: f32| {
            renderer.prepare_buffer_sdf(
                &buffer,
                &mut atlas,
                &generator,
                ctx.queue(),
                text.position,
                text.font_size,
                spacing,
            )
        };
        let plain = [plain(0.0), plain(1.5)];
        let mut styled = |spacing: f32| {
            let style = crate::text::TextStyle::new()
                .outline([0.0, 0.0, 0.0, 1.0], 1.0)
                .letter_spacing(spacing);
            renderer.prepare_buffer_sdf_styled(
                &buffer,
                &mut atlas,
                &generator,
                ctx.queue(),
                text.position,
                style,
                text.font_size,
            )
        };
        // An outline's rings come first, a glyph each, then the fills.
        let styled = [styled(0.0), styled(1.5)].map(|layers| layers[9..].to_vec());

        for (lane, [unspaced, spaced]) in [("plain", plain), ("styled", styled)] {
            assert_eq!(
                (unspaced.len(), spaced.len()),
                (9, 9),
                "{lane}: nine letters draw, the space between them does not"
            );
            for ((before, after), index) in unspaced.iter().zip(&spaced).zip(indices) {
                assert!(
                    (after.position()[0] - before.position()[0] - index as f32 * 1.5).abs() < 0.001
                        && after.position()[1] == before.position()[1],
                    "{lane}: glyph {index} of the line moves {index} × 1.5 px right: from {:?} \
                     to {:?}",
                    before.position(),
                    after.position()
                );
            }
        }
    }

    #[test]
    fn queued_tracked_text_matches_between_sdf_raster_and_hit_rows() {
        let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(16, 16).software()))
            .expect("software GPU for the SDF atlas");
        let mut renderer = TextRenderer::new();
        let mut atlas = SdfAtlas::new(ctx.device(), 512, 2048);
        let generator = SdfGenerator::new();
        let spacing = 2.0;

        let mut compositor = Compositor::create_empty(400, 200, 1.0);
        compositor
            .text("Sharp ness")
            .at(24.25, 40.5)
            .size(28.0)
            .line_height(33.6)
            .letter_spacing(spacing)
            .scalable()
            .queue();
        let tracked = compositor.state.text.queued_text[0].clone();

        let mut compositor0 = Compositor::create_empty(400, 200, 1.0);
        compositor0
            .text("Sharp ness")
            .at(24.25, 40.5)
            .size(28.0)
            .line_height(33.6)
            .scalable()
            .queue();
        let untracked = compositor0.state.text.queued_text[0].clone();

        // Hit-test stops move in lockstep with shaped tracking (byte 6 = 'n' moves +12 px).
        let buf0 = create_text_buffer(&mut renderer, &untracked);
        let buf2 = create_text_buffer(&mut renderer, &tracked);
        let rows0 = super::hit_rows_with_bounds(&buf0, 1.0);
        let rows2 = super::hit_rows_with_bounds(&buf2, 1.0);
        let x_for = |rows: &super::HitRowsWithBounds, byte: usize| {
            rows.rows[0]
                .iter()
                .find(|(_, b)| *b == byte)
                .map(|(x, _)| *x)
                .expect("stop")
        };
        assert!(
            ((x_for(&rows2, 6) - x_for(&rows0, 6)) - 12.0).abs() < 0.05,
            "hit stop at byte 6 should shift +12 px, got {}",
            x_for(&rows2, 6) - x_for(&rows0, 6)
        );

        // SDF buffer shaped with tracked spacing matches raster buffer glyph positions
        // when prepared with post-shaping spacing = 0.0 (no double tracking).
        let sdf_buf = create_sdf_text_buffer(&mut renderer, &tracked, tracked.font_size);
        let sdf_glyphs = renderer.prepare_buffer_sdf(
            &sdf_buf,
            &mut atlas,
            &generator,
            ctx.queue(),
            tracked.position,
            tracked.font_size,
            0.0,
        );
        let raster_pens: Vec<_> = buf2
            .shaped_glyphs()
            .into_iter()
            .filter_map(|glyph| {
                let key = SdfCacheKey::new(glyph.font_id, glyph.glyph_id);
                atlas.get(&key)?;
                Some((key, [glyph.x, glyph.y]))
            })
            .collect();
        assert_eq!(sdf_glyphs.len(), 9, "nine letters draw, space does not");
        assert_eq!(sdf_glyphs.len(), raster_pens.len());
        for (glyph, (key, pen)) in sdf_glyphs.iter().zip(&raster_pens) {
            let bounds = atlas.get(key).expect("generated").metrics.plane_bounds;
            let want = [
                tracked.position[0] + pen[0] + bounds.left * tracked.font_size,
                tracked.position[1] + pen[1] - bounds.top * tracked.font_size,
            ];
            assert!(
                (glyph.position()[0] - want[0]).abs() < 0.05
                    && (glyph.position()[1] - want[1]).abs() < 0.05,
                "tracked SDF glyph corner {:?} diverged from tracked raster pen {want:?}",
                glyph.position()
            );
        }
    }
}

#[cfg(all(test, feature = "text", feature = "webgpu"))]
mod cache_animation_tests {
    use super::accumulate_text_instances;
    use crate::api::Color;
    use crate::backend::headless::{HeadlessConfig, HeadlessContext};
    use crate::compositor::Compositor;

    /// Modal open/close animations vary scale (0.97..1.0), subpixel position,
    /// and opacity every frame. Plain uniform-color text must reuse its cached
    /// glyph instances across the whole sweep instead of reshaping and
    /// rebuilding instances each frame.
    #[test]
    fn scale_and_opacity_sweep_reuses_cached_plain_instances() {
        let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(16, 16).software()))
            .expect("software GPU for glyph atlas");
        let mut compositor = Compositor::builder()
            .size(400, 200)
            .scale(1.0)
            .with_text()
            .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
            .expect("compositor");

        for step in 0..10 {
            let t = step as f32 / 9.0;
            let scale = 0.97 + 0.028 * t;
            let opacity = 0.4 + 0.55 * t;
            let x = 40.0 + step as f32 * 0.37;
            let y = 24.0 + step as f32 * 0.21;

            compositor.state.text.queued_text.clear();
            compositor.state.text.scaled_text_buffer.clear();
            compositor
                .text("fn main() { println!(\"hello\"); }")
                .at(x, y)
                .size(12.0)
                .line_height(16.0)
                .color(Color::linear(0.9, 0.9, 0.9, opacity))
                .queue();
            let mut text = compositor.state.text.queued_text.pop().unwrap();
            text.text_scale = scale;

            let resources = compositor.resources.as_mut().expect("compositor resources");
            accumulate_text_instances(&mut compositor.state, resources, ctx.queue(), &text, 1.0)
                .expect("accumulate plain text");

            assert!(
                !compositor.state.text.scaled_text_buffer.is_empty(),
                "step {step} emitted glyphs"
            );
            for inst in &compositor.state.text.scaled_text_buffer {
                assert!(
                    (inst.color()[3] - opacity).abs() < 1e-5,
                    "step {step}: expected alpha {opacity}, got {}",
                    inst.color()[3]
                );
            }
        }

        let stats = compositor.state.text.text_instance_cache.frame_stats();
        assert_eq!(
            stats.misses, 1,
            "10 scaled+fading frames should miss only once, got {stats:?}"
        );
        assert_eq!(stats.hits, 9, "9 subsequent frames should hit cache");
    }

    /// A monolithic multi-line log inside a small viewport clip must cache the
    /// full shaped run once and cull out-of-clip glyphs on submission so scroll
    /// frames only push visible glyphs to the GPU.
    #[test]
    fn clip_rect_culls_offscreen_glyphs_in_tall_text_run() {
        let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(16, 16).software()))
            .expect("software GPU for glyph atlas");
        let mut compositor = Compositor::builder()
            .size(400, 200)
            .scale(1.0)
            .with_text()
            .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
            .expect("compositor");

        let log_body: String = (0..80)
            .map(|i| format!("2026-12-16 line {i:03}: checking clip culling in monolithic logs\n"))
            .collect();

        // 1. Unclipped baseline count.
        compositor.state.text.queued_text.clear();
        compositor.state.text.scaled_text_buffer.clear();
        compositor
            .text(&log_body)
            .at(10.0, 10.0)
            .size(12.0)
            .line_height(16.0)
            .color(Color::WHITE)
            .queue();
        let unclipped_text = compositor.state.text.queued_text.pop().unwrap();
        {
            let resources = compositor.resources.as_mut().expect("compositor resources");
            accumulate_text_instances(
                &mut compositor.state,
                resources,
                ctx.queue(),
                &unclipped_text,
                1.0,
            )
            .expect("accumulate unclipped");
        }
        let total_glyphs = compositor.state.text.scaled_text_buffer.len();
        assert!(
            total_glyphs > 3000,
            "expected >3000 glyphs, got {total_glyphs}"
        );

        // 2. Clipped to a 96px tall viewport (~6 lines out of 80): must hit
        //    the text cache and emit far fewer glyphs, all intersecting clip.
        let clip = [0.0, 10.0, 400.0, 96.0];
        for scroll_y in [10.0_f32, -400.0_f32] {
            compositor.state.text.queued_text.clear();
            compositor.state.text.scaled_text_buffer.clear();
            compositor
                .text(&log_body)
                .at(10.0, scroll_y)
                .size(12.0)
                .line_height(16.0)
                .color(Color::WHITE)
                .queue();
            let mut clipped_text = compositor.state.text.queued_text.pop().unwrap();
            clipped_text.clip_bounds = Some(clip);
            let resources = compositor.resources.as_mut().expect("compositor resources");
            accumulate_text_instances(
                &mut compositor.state,
                resources,
                ctx.queue(),
                &clipped_text,
                1.0,
            )
            .expect("accumulate clipped");
            let visible_glyphs = compositor.state.text.scaled_text_buffer.len();
            assert!(
                visible_glyphs > 100 && visible_glyphs < total_glyphs / 5,
                "at scroll_y={scroll_y}, expected ~6 visible lines (< {}), got {visible_glyphs}",
                total_glyphs / 5
            );
            for inst in &compositor.state.text.scaled_text_buffer {
                assert!(
                    inst.position()[1] + inst.size()[1] > clip[1]
                        && inst.position()[1] < clip[1] + clip[3],
                    "culled run emitted out-of-clip glyph at y={}..{}",
                    inst.position()[1],
                    inst.position()[1] + inst.size()[1]
                );
            }
        }

        let stats = compositor.state.text.text_instance_cache.frame_stats();
        assert_eq!(stats.misses, 1, "all 3 passes share 1 cached run");
        assert_eq!(stats.hits, 2, "both clipped scroll passes hit cache");
    }
}

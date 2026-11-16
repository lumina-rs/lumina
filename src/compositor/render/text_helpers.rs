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
    let text_renderer = resources
        .text_renderer
        .as_mut()
        .ok_or(CompositorError::TextNotEnabled)?;
    let glyph_atlas = resources
        .glyph_atlas
        .as_mut()
        .ok_or(CompositorError::TextNotEnabled)?;

    let scale_factor = text_renderer.scale_factor();
    let font_gen = text_renderer.font_generation();
    let paper = text.blend_paper(state.text_blend_space);
    let snapped = snap_origin(text.position, scale_factor);
    let content_hash = compute_content_hash(&ContentHashParams {
        content: &text.content,
        x_phase: snapped.x_phase,
        font_size: text.font_size,
        line_height: text.line_height,
        max_width: text.max_width,
        color: text.color.into(),
        font_family: text.font_family.as_deref(),
        font_weight: text.font_weight,
        font_style: text.font_style,
        font_features: text.font_features.as_ref(),
        letter_spacing: text.letter_spacing,
        overflow: text.overflow,
        scale_factor,
        hinting: text_renderer.glyph_hinting(),
        dilation: text_renderer.glyph_dilation(),
        style: text.style.as_ref(),
    });

    let z = text.z_index;
    let ts = text.text_scale;
    let has_ts = (ts - 1.0).abs() >= 0.001;
    let origin = snapped.position;
    // A styled text's glyphs name the row of its appearance; plain glyphs
    // carry their own colour and paper.
    let style_row = match (text.style.is_some(), resources.glyph_styles.as_mut()) {
        (true, Some(table)) => {
            let has_scale = (scale - 1.0).abs() >= 0.001;
            let enlarged = if has_ts { ts } else { 1.0 } * if has_scale { scale } else { 1.0 };
            table.intern(glyph_style(
                text,
                state.text_blend_space,
                enlarged,
                crate::text::GlyphDilation::Undilated,
            ))
        }
        _ => 0,
    };

    if let Some((cached_instances, base_pos)) =
        cached_run(state, glyph_atlas, content_hash, font_gen)
    {
        // Same phase, so the delta is a whole number of physical pixels and
        // the reused quads stay on the grid.
        let delta = [origin[0] - base_pos[0], origin[1] - base_pos[1]];
        let has_delta = delta[0].abs() > f32::EPSILON || delta[1].abs() > f32::EPSILON;
        let params = TextTransformParams {
            delta: if has_delta { Some(delta) } else { None },
            z_index: z,
            paper,
            style: style_row,
            text_scale: ts,
            has_text_scale: has_ts,
            origin,
            compositor_scale: scale,
        };

        match cached_instances {
            CachedInstances::Plain(instances) => {
                append_plain_instances(&mut state.scaled_text_buffer, &instances, &params);
            }
            CachedInstances::Styled(instances) => {
                append_styled_instances(&mut state.scaled_styled_text_buffer, &instances, &params);
            }
        }

        return Ok(());
    }

    // Cache miss — generate instances via prepare_buffer
    tracing::trace!(
        content = %truncate_for_log(&text.content),
        font_size = text.font_size,
        hash = content_hash,
        "text cache miss"
    );

    let buffer = create_text_buffer(text_renderer, text);

    let skipped_before = text_renderer.skipped_glyphs();
    let degraded_before = text_renderer.degraded_glyphs();
    if let Some(mut style) = text.style {
        style.letter_spacing = text.letter_spacing;
        let instances =
            text_renderer.prepare_buffer_styled(&buffer, glyph_atlas, queue, origin, style);

        if text_renderer.skipped_glyphs() == skipped_before {
            state.text_instance_cache.insert(
                content_hash,
                CachedInstances::Styled(instances.clone()),
                origin,
                glyph_atlas.generation(),
                font_gen,
                text_renderer.degraded_glyphs() - degraded_before,
            );
        }

        let params = TextTransformParams {
            delta: None,
            z_index: z,
            paper,
            style: style_row,
            text_scale: ts,
            has_text_scale: has_ts,
            origin,
            compositor_scale: scale,
        };
        append_styled_instances(&mut state.scaled_styled_text_buffer, &instances, &params);
    } else {
        let instances = text_renderer.prepare_buffer_spaced(
            &buffer,
            glyph_atlas,
            queue,
            origin,
            text.color.into(),
            text.letter_spacing,
        );

        if text_renderer.skipped_glyphs() == skipped_before {
            state.text_instance_cache.insert(
                content_hash,
                CachedInstances::Plain(instances.clone()),
                origin,
                glyph_atlas.generation(),
                font_gen,
                text_renderer.degraded_glyphs() - degraded_before,
            );
        }

        let params = TextTransformParams {
            delta: None,
            z_index: z,
            paper,
            style: style_row,
            text_scale: ts,
            has_text_scale: has_ts,
            origin,
            compositor_scale: scale,
        };
        append_plain_instances(&mut state.scaled_text_buffer, &instances, &params);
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
    let text_renderer = resources
        .text_renderer
        .as_mut()
        .ok_or(CompositorError::TextNotEnabled)?;
    let glyph_atlas = resources
        .glyph_atlas
        .as_mut()
        .ok_or(CompositorError::TextNotEnabled)?;

    let scale_factor = text_renderer.scale_factor();
    let font_gen = text_renderer.font_generation();
    let snapped = snap_origin(text.position, scale_factor);
    let content_hash = compute_content_hash(&ContentHashParams {
        content: &text.content,
        x_phase: snapped.x_phase,
        font_size: text.font_size,
        line_height: text.line_height,
        max_width: text.max_width,
        color: text.color.into(),
        font_family: text.font_family.as_deref(),
        font_weight: text.font_weight,
        font_style: text.font_style,
        font_features: text.font_features.as_ref(),
        letter_spacing: text.letter_spacing,
        overflow: text.overflow,
        scale_factor,
        hinting: text_renderer.glyph_hinting(),
        dilation: text_renderer.glyph_dilation(),
        style: text.style.as_ref(),
    });

    let z = text.z_index;
    let ts = text.text_scale;
    let has_ts = (ts - 1.0).abs() >= 0.001;
    let origin = snapped.position;

    if let Some((cached_instances, base_pos)) =
        cached_run(state, glyph_atlas, content_hash, font_gen)
    {
        // Same phase, so the delta is a whole number of physical pixels and
        // the reused quads stay on the grid.
        let delta = [origin[0] - base_pos[0], origin[1] - base_pos[1]];
        let has_delta = delta[0].abs() > f32::EPSILON || delta[1].abs() > f32::EPSILON;

        if let CachedInstances::Plain(instances) = cached_instances {
            let params = TextTransformParams {
                delta: if has_delta { Some(delta) } else { None },
                z_index: z,
                paper: [0.0; 4],
                style: 0,
                text_scale: ts,
                has_text_scale: has_ts,
                origin,
                compositor_scale: scale,
            };
            append_plain_instances(&mut state.scaled_vibrant_text_buffer, &instances, &params);
        }

        return Ok(());
    }

    // Cache miss

    let buffer = create_text_buffer(text_renderer, text);

    let skipped_before = text_renderer.skipped_glyphs();
    let degraded_before = text_renderer.degraded_glyphs();
    let instances = text_renderer.prepare_buffer_spaced(
        &buffer,
        glyph_atlas,
        queue,
        origin,
        text.color.into(),
        text.letter_spacing,
    );

    if text_renderer.skipped_glyphs() == skipped_before {
        state.text_instance_cache.insert(
            content_hash,
            CachedInstances::Plain(instances.clone()),
            origin,
            glyph_atlas.generation(),
            font_gen,
            text_renderer.degraded_glyphs() - degraded_before,
        );
    }

    let params = TextTransformParams {
        delta: None,
        z_index: z,
        paper: [0.0; 4],
        style: 0,
        text_scale: ts,
        has_text_scale: has_ts,
        origin,
        compositor_scale: scale,
    };
    append_plain_instances(&mut state.scaled_vibrant_text_buffer, &instances, &params);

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
    min_z: f32,
    max_z: f32,
) -> Result<u64, CompositorError> {
    use crate::compositor::state::normalize_z;

    for inst in state
        .scaled_text_buffer
        .iter_mut()
        .chain(state.scaled_vibrant_text_buffer.iter_mut())
    {
        inst.z_index[0] = normalize_z(inst.z_index[0], min_z, max_z);
    }
    for inst in &mut state.scaled_styled_text_buffer {
        inst.z_index[0] = normalize_z(inst.z_index[0], min_z, max_z);
    }

    resources.sync_glyph_styles(device, queue)?;
    let raster = upload_glyphs(
        resources.text_instance_buffer.as_mut(),
        device,
        queue,
        &state.scaled_text_buffer,
    )? + upload_glyphs(
        resources.styled_text_instance_buffer.as_mut(),
        device,
        queue,
        &state.scaled_styled_text_buffer,
    )? + upload_glyphs(
        resources.vibrant_text_instance_buffer.as_mut(),
        device,
        queue,
        &state.scaled_vibrant_text_buffer,
    )?;

    #[cfg(feature = "text-sdf")]
    {
        for inst in &mut state.scaled_sdf_text_buffer {
            inst.z_index[0] = normalize_z(inst.z_index[0], min_z, max_z);
        }
        Ok(raster
            + upload_glyphs(
                resources.sdf_text_instance_buffer.as_mut(),
                device,
                queue,
                &state.scaled_sdf_text_buffer,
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
    instances: &[T],
) -> Result<u64, CompositorError> {
    if instances.is_empty() {
        return Ok(0);
    }
    let buffer = buffer.ok_or(CompositorError::TextNotEnabled)?;
    let (_, stats, _) = buffer.upload_delta(device, queue, instances);
    Ok(stats.bytes_uploaded)
}

/// A run's cached instances and the position they were made at, their glyphs
/// kept resident for this frame: a hit draws them without looking them up, so
/// the atlas would otherwise see them as unused and could evict them while
/// this frame samples them.
///
/// Runs reach the cache only whole, so a miss is also how a run that lost
/// glyphs to a full atlas retries them — and reports the loss — every frame.
/// A run with stretched glyphs is whole and is cached; a hit never reaches
/// the renderer that counts them, so they are counted here.
#[cfg(feature = "text")]
fn cached_run(
    state: &mut CompositorState,
    glyph_atlas: &mut crate::text::GlyphAtlas,
    content_hash: u64,
    font_generation: u64,
) -> Option<(CachedInstances, [f32; 2])> {
    let run =
        state
            .text_instance_cache
            .get(content_hash, glyph_atlas.generation(), font_generation)?;
    glyph_atlas.keep(run.rows);
    let hit = (run.instances.clone(), run.base_position);
    let stretched = run.degraded_glyphs;
    state
        .fidelity
        .note_degraded(crate::compositor::Degraded::Glyph, stretched);
    Some(hit)
}

/// Transform parameters applied to cached text instances.
#[cfg(feature = "text")]
struct TextTransformParams {
    delta: Option<[f32; 2]>,
    z_index: f32,
    /// The text's paper, as [`QueuedText::blend_paper`] gives it. Stamped
    /// like the z-index, so cached instances serve a text on any paper.
    /// All zero for vibrant text, which takes its colours from the backdrop
    /// it samples and reads no paper.
    paper: [f32; 4],
    /// The row of the frame's glyph style table holding the text's
    /// appearance, for the styled instances, which carry none of their own.
    style: u32,
    text_scale: f32,
    has_text_scale: bool,
    origin: [f32; 2],
    compositor_scale: f32,
}

/// Appends plain text instances to a buffer with optional position delta,
/// text scale, and compositor scale applied.
#[cfg(feature = "text")]
fn append_plain_instances(
    buffer: &mut Vec<crate::backend::buffers::TextInstance>,
    instances: &[crate::backend::buffers::TextInstance],
    params: &TextTransformParams,
) {
    let needs_scale = (params.compositor_scale - 1.0).abs() >= 0.001;
    buffer.extend(instances.iter().map(|inst| {
        let mut i = *inst;
        if let Some(d) = params.delta {
            i.position[0] += d[0];
            i.position[1] += d[1];
        }
        if params.has_text_scale {
            i = super::text::scale_plain_glyph(&i, params.text_scale, params.origin);
        }
        if needs_scale {
            i = i.scaled(params.compositor_scale);
        }
        i.z_index[0] = params.z_index;
        i.paper = params.paper;
        i
    }));
}

/// Appends styled text instances to a buffer with optional position delta,
/// text scale, and compositor scale applied.
#[cfg(feature = "text")]
fn append_styled_instances(
    buffer: &mut Vec<crate::backend::buffers::StyledTextInstance>,
    instances: &[crate::backend::buffers::StyledTextInstance],
    params: &TextTransformParams,
) {
    let needs_scale = (params.compositor_scale - 1.0).abs() >= 0.001;
    buffer.extend(instances.iter().map(|inst| {
        let mut i = *inst;
        if let Some(d) = params.delta {
            i.position[0] += d[0];
            i.position[1] += d[1];
        }
        if params.has_text_scale {
            i = super::text::scale_styled_glyph(&i, params.text_scale, params.origin);
        }
        if needs_scale {
            i = i.scaled(params.compositor_scale);
        }
        i.z_index[0] = params.z_index;
        i.style = params.style;
        i
    }));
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
        .glyph_styles
        .as_mut()
        .map_or(0, |table| table.intern(style))
}

/// Maps a [`TextOverflow`](crate::api::TextOverflow) to the matching cosmic-text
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
    font_size: f32,
    line_height: f32,
    max_width: Option<f32>,
    overflow: crate::api::TextOverflow,
    font_family: Option<&str>,
    font_weight: Option<u16>,
    font_style: Option<crate::api::FontStyle>,
    font_features: Option<&crate::api::FontFeatures>,
) -> cosmic_text::Buffer {
    // A capped wrap ellipsizes too, but only once a width bounds it — with
    // no width there is nothing to wrap against and the run is one line.
    let needs_ellipsize = match overflow {
        crate::api::TextOverflow::Ellipsis | crate::api::TextOverflow::MiddleEllipsis => true,
        crate::api::TextOverflow::Wrap { max_lines } => max_lines.is_some() && max_width.is_some(),
        crate::api::TextOverflow::Clip => false,
    };

    if needs_ellipsize {
        text_renderer.create_buffer_ellipsized(
            content,
            font_size,
            line_height,
            max_width.unwrap_or(f32::MAX),
            font_family,
            font_weight,
            font_style,
            overflow,
            font_features,
        )
    } else if let Some(max_width) = max_width
        && matches!(overflow, crate::api::TextOverflow::Wrap { .. })
    {
        // Only Wrap honors the width as a wrap boundary. Clip stays single-line;
        // its horizontal overflow is clipped at render time, not wrapped.
        text_renderer.create_buffer_with_width_family_weight_style(
            content,
            font_size,
            line_height,
            max_width,
            font_family,
            font_weight,
            font_style,
            font_features,
        )
    } else {
        text_renderer.create_buffer_family_weight_style(
            content,
            font_size,
            line_height,
            font_family,
            font_weight,
            font_style,
            font_features,
        )
    }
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
) -> cosmic_text::Buffer {
    // Laid out at a fixed size and scaled to the text's. Its line height and
    // wrap width scale with it, so its baselines fall where the raster
    // lane's do.
    let base_size = 24.0;
    let layout_scale = base_size / font_size;
    create_buffer_for_overflow(
        text_renderer,
        &text.content,
        base_size,
        text.line_height * layout_scale,
        text.max_width.map(|w| w * layout_scale),
        text.overflow,
        text.font_family.as_deref(),
        text.font_weight,
        text.font_style,
        text.font_features.as_ref(),
    )
}

/// A scalable text's glyph instances in physical pixels at display `scale`:
/// plain, or a layer at a time (shadows, rings, fills) when it is styled,
/// with its subtree zoom, display scale and physical clip rect applied. Every
/// path that draws through the SDF lane builds them here and sets their z.
#[cfg(feature = "text-sdf")]
pub(crate) fn sdf_text_instances(
    resources: &mut CompositorResources,
    queue: &wgpu::Queue,
    text: &QueuedText,
    scale: f32,
    text_blend: crate::backend::BlendSpace,
) -> Result<Vec<crate::backend::buffers::SdfTextInstance>, CompositorError> {
    let text_renderer = resources
        .text_renderer
        .as_mut()
        .ok_or(CompositorError::TextNotEnabled)?;
    let sdf_atlas = resources
        .sdf_atlas
        .as_mut()
        .ok_or(CompositorError::TextNotEnabled)?;
    let sdf_generator = resources
        .sdf_generator
        .as_ref()
        .ok_or(CompositorError::TextNotEnabled)?;

    let font_size = crate::text::size::drawable_size(text.font_size);
    if font_size == 0.0 {
        return Ok(Vec::new());
    }
    let dilation = text_renderer.glyph_dilation();
    let buffer = create_sdf_text_buffer(text_renderer, text, font_size);
    let instances = match text.style {
        Some(mut style) => {
            style.letter_spacing = text.letter_spacing;
            text_renderer.prepare_buffer_sdf_styled(
                &buffer,
                sdf_atlas,
                sdf_generator,
                queue,
                text.position,
                style,
                font_size,
            )
        }
        None => text_renderer.prepare_buffer_sdf(
            &buffer,
            sdf_atlas,
            sdf_generator,
            queue,
            text.position,
            font_size,
            text.letter_spacing,
        ),
    };

    // Clip bounds live in logical content space; the fragment shader
    // compares against physical pixel positions, so scale them up front.
    let phys_clip = crate::backend::buffers::physical_clip(text.clip_bounds, scale);
    let ts = text.text_scale;
    let has_ts = (ts - 1.0).abs() >= 0.001;
    let origin = text.position;
    let has_scale = (scale - 1.0).abs() >= 0.001;
    let enlarged = if has_ts { ts } else { 1.0 } * if has_scale { scale } else { 1.0 };
    let style = intern_glyph_style(resources, glyph_style(text, text_blend, enlarged, dilation));
    Ok(instances
        .into_iter()
        .map(|mut i| {
            if has_ts {
                i = super::text::scale_sdf_glyph(&i, ts, origin);
            }
            if has_scale {
                i = i.scaled(scale);
            }
            i.clip_rect = phys_clip;
            i.style = style;
            i
        })
        .collect())
}

/// Accumulates SDF (scalable) text instances into the state buffer.
///
/// The scalable lane's counterpart to [`accumulate_text_instances`]: the
/// text's [`sdf_text_instances`] land in `scaled_sdf_text_buffer` at its
/// z-index, ready for the single per-frame upload.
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
    let instances = sdf_text_instances(resources, queue, text, scale, state.text_blend_space)?;
    state
        .scaled_sdf_text_buffer
        .extend(instances.into_iter().map(|i| i.z(text.z_index)));
    Ok(())
}

/// Creates a cosmic-text buffer for a queued text item.
///
/// Thin wrapper over [`create_buffer_for_overflow`] that supplies the item's own
/// metrics. Shared across every text render path so the overflow decision lives
/// in exactly one place.
#[cfg(feature = "text")]
pub(crate) fn create_text_buffer(
    text_renderer: &mut crate::text::TextRenderer,
    text: &QueuedText,
) -> cosmic_text::Buffer {
    create_buffer_for_overflow(
        text_renderer,
        &text.content,
        text.font_size,
        text.line_height,
        text.max_width,
        text.overflow,
        text.font_family.as_deref(),
        text.font_weight,
        text.font_style,
        text.font_features.as_ref(),
    )
}

/// Generates caret and selection quads for text items with [`TextEditInfo`].
///
/// Called before `SortedRenderData::from_items()` so the decoration quads
/// participate in z-sorting alongside regular quads and text. The cosmic-text
/// buffer is created to compute cursor/selection positions; the text instance
/// cache ensures this doesn't result in double shaping during `accumulate_text_instances`.
///
/// Also populates `state.text_hit_caches` with grapheme boundary positions
/// for click-to-position support.
///
/// Returns `QuadInstance`s with:
/// - Selection quads at `z_index - 0.001` (render behind text)
/// - Caret quad at `z_index + 0.001` (render in front of text)
#[cfg(feature = "text")]
pub(crate) fn generate_edit_decoration_quads(
    state: &mut CompositorState,
    resources: &mut CompositorResources,
    text_items: &[QueuedText],
) -> Vec<QuadInstance> {
    let text_renderer = match resources.text_renderer.as_mut() {
        Some(tr) => tr,
        None => return Vec::new(),
    };

    // The records of the edited text a frame shows start empty each frame.
    state.text_hit_caches.clear();
    state.edit_text_in_containers.clear();
    #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
    state.edit_text_layouts.clear();
    state.ime_caret_rect = None;

    let mut quads = Vec::new();

    for text in text_items {
        let edit_info = match &text.edit_info {
            Some(info) => info,
            None => continue,
        };

        let buffer = create_text_buffer(text_renderer, text);
        let cursor = edit_info.caret.as_ref().and_then(|caret| {
            text_renderer
                .get_cursor_pos(&buffer, caret.byte_offset)
                .map(|position| (caret, position))
        });

        // Use the view's own key if set (widgets assign a stable key for hit-test
        // lookups), otherwise fall back to scroll container key or position-based.
        let hit_key = text
            .view_key
            .clone()
            .or_else(|| text.scroll_container_key.clone())
            .unwrap_or_else(|| format!("edit-{:.0}-{:.0}", text.position[0], text.position[1]));
        let record = EditTextRecord {
            hit_key,
            hit: TextHitCache {
                text_origin: text.position,
                rows: hit_rows(&buffer, 1.0 / text_renderer.scale_factor()),
                line_height: text.line_height,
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
                    1.0 / text_renderer.scale_factor(),
                    selection,
                );
                (id, layout)
            }),
        };
        if let Some(container) = &text.scroll_container_key {
            state
                .edit_text_in_containers
                .entry(container.clone())
                .or_default()
                .push(record.clone());
        }
        record.file(state);

        // Selection quads (above text as semi-transparent overlay, below caret)
        if let Some(ref sel) = edit_info.selection {
            let start = sel.anchor.min(sel.active);
            let end = sel.anchor.max(sel.active);
            if start != end {
                let rects = text_renderer.get_selection_rects(&buffer, start, end);
                for (sx, sy, sw, sh) in rects {
                    quads.push(
                        QuadInstance::at_size(text.position[0] + sx, text.position[1] + sy, sw, sh)
                            .z(text.z_index + 0.0005)
                            .color(sel.color),
                    );
                }
            }
        }

        // Caret quad (in front of text)
        if let Some((caret, (cx, cy, ch))) = cursor
            && caret.color.a > 0.0
        {
            quads.push(
                QuadInstance::at_size(
                    text.position[0] + cx - caret.width / 2.0,
                    text.position[1] + cy - caret.height_padding,
                    caret.width,
                    ch + 2.0 * caret.height_padding,
                )
                .z(text.z_index + 0.001)
                .color(caret.color)
                .corner_radius(caret.corner_radius),
            );
        }
    }

    quads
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
    render_data: &SortedRenderData,
    scale: f32,
) -> Result<HashMap<usize, TextBatchRange>, CompositorError> {
    state.scaled_text_buffer.clear();
    state.scaled_styled_text_buffer.clear();
    state.scaled_vibrant_text_buffer.clear();
    #[cfg(feature = "text-sdf")]
    state.scaled_sdf_text_buffer.clear();
    state.text_instance_cache.advance_frame();

    let mut ranges = HashMap::new();
    for (index, batch) in render_data.batches.iter().enumerate() {
        let range = match batch {
            RenderBatch::Quads { .. } => continue,
            #[cfg(feature = "text-sdf")]
            RenderBatch::Text {
                lane: TextLane::Scalable,
                texts,
            } => {
                let start = state.scaled_sdf_text_buffer.len() as u32;
                for text in texts {
                    accumulate_sdf_text_instances(state, resources, queue, text, scale)?;
                }
                TextBatchRange {
                    sdf: filled(start, state.scaled_sdf_text_buffer.len()),
                    ..TextBatchRange::default()
                }
            }
            RenderBatch::Text { texts, .. } => {
                let plain_start = state.scaled_text_buffer.len() as u32;
                let styled_start = state.scaled_styled_text_buffer.len() as u32;
                for text in texts {
                    accumulate_text_instances(state, resources, queue, text, scale)?;
                }
                TextBatchRange {
                    plain: filled(plain_start, state.scaled_text_buffer.len()),
                    styled: filled(styled_start, state.scaled_styled_text_buffer.len()),
                    ..TextBatchRange::default()
                }
            }
            RenderBatch::VibrantText { texts, .. } => {
                let start = state.scaled_vibrant_text_buffer.len() as u32;
                for text in texts {
                    accumulate_vibrant_text_instances(state, resources, queue, text, scale)?;
                }
                TextBatchRange {
                    vibrant: filled(start, state.scaled_vibrant_text_buffer.len()),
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
        render_data.min_z,
        render_data.max_z,
    )?;
    let cache_stats = state.text_instance_cache.frame_stats();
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
fn hit_rows(buffer: &cosmic_text::Buffer, inv_scale: f32) -> Vec<Vec<(f32, usize)>> {
    let mut next_line_start = 0usize;
    let line_starts: Vec<usize> = buffer
        .lines
        .iter()
        .map(|line| {
            let start = next_line_start;
            next_line_start += line.text().len() + 1;
            start
        })
        .collect();
    buffer
        .layout_runs()
        .map(|run| {
            let line_start = line_starts.get(run.line_i).copied().unwrap_or(0);
            let mut row: Vec<(f32, usize)> = run
                .glyphs
                .iter()
                .map(|glyph| (glyph.x * inv_scale, line_start + glyph.start))
                .collect();
            row.push(match run.glyphs.last() {
                Some(last) => ((last.x + last.w) * inv_scale, line_start + last.end),
                None => (0.0, line_start),
            });
            row.sort_by(|(a, _), (b, _)| a.total_cmp(b));
            row.dedup_by(|(a, _), (b, _)| (*a - *b).abs() < f32::EPSILON);
            row
        })
        .collect()
}

#[cfg(all(test, feature = "text"))]
mod hit_rows_tests {
    use super::hit_rows;
    use crate::compositor::state::TextHitCache;
    use crate::text::TextRenderer;

    const FONT_SIZE: f32 = 16.0;
    const LINE_HEIGHT: f32 = 20.0;

    fn cache_for(renderer: &mut TextRenderer, text: &str, width: f32) -> TextHitCache {
        let buffer = renderer.create_buffer_with_width(text, FONT_SIZE, LINE_HEIGHT, width);
        TextHitCache {
            text_origin: [0.0, 0.0],
            rows: hit_rows(&buffer, 1.0 / renderer.scale_factor()),
            line_height: LINE_HEIGHT,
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
        let cache = TextHitCache {
            text_origin: [0.0, 0.0],
            rows: hit_rows(&buffer, 1.0 / renderer.scale_factor()),
            line_height: LINE_HEIGHT,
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
        let text = compositor.state.queued_text[0].clone();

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
            .layout_runs()
            .flat_map(|run| {
                run.glyphs
                    .iter()
                    .map(|glyph| {
                        let pen = [
                            glyph.x + glyph.font_size * glyph.x_offset,
                            run.line_y + glyph.y - glyph.font_size * glyph.y_offset,
                        ];
                        (SdfCacheKey::new(glyph.font_id, glyph.glyph_id), pen)
                    })
                    .collect::<Vec<_>>()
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
                (glyph.position[0] - want[0]).abs() < 0.01
                    && (glyph.position[1] - want[1]).abs() < 0.01,
                "an SDF glyph's corner is at {:?}, where the raster layout puts it at {want:?}",
                glyph.position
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
        let text = compositor.state.queued_text[0].clone();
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
                    (after.position[0] - before.position[0] - index as f32 * 1.5).abs() < 0.001
                        && after.position[1] == before.position[1],
                    "{lane}: glyph {index} of the line moves {index} × 1.5 px right: from {:?} \
                     to {:?}",
                    before.position,
                    after.position
                );
            }
        }
    }
}

//! Text instance accumulation helpers.
//!
//! These functions accumulate text instances into state buffers for later rendering.
//! They are separated from the render paths because they're shared across multiple
//! render implementations (simple, backdrop, feedback).

use std::collections::HashMap;

use crate::compositor::error::CompositorError;
use crate::compositor::render::TextBatchRange;
use crate::compositor::resources::CompositorResources;
use crate::compositor::state::{CompositorState, QueuedText};

/// Accumulates text instances (plain or styled) into state buffers.
///
/// This function prepares text glyphs and adds them to either `scaled_text_buffer`
/// (for plain text) or `scaled_styled_text_buffer` (for styled text) based on
/// whether a style is specified.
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

    let needs_ellipsize = matches!(
        text.overflow,
        crate::api::TextOverflow::Ellipsis | crate::api::TextOverflow::MiddleEllipsis
    );

    let buffer = if needs_ellipsize {
        let max_width = text.max_width.unwrap_or(f32::MAX);
        text_renderer.create_buffer_ellipsized(
            &text.content,
            text.font_size,
            text.line_height,
            max_width,
            text.font_family.as_deref(),
            text.font_weight,
            text.font_style,
            text.overflow,
            text.font_features.as_ref(),
        )
    } else if let Some(max_width) = text.max_width {
        text_renderer.create_buffer_with_width_family_weight_style(
            &text.content,
            text.font_size,
            text.line_height,
            max_width,
            text.font_family.as_deref(),
            text.font_weight,
            text.font_style,
            text.font_features.as_ref(),
        )
    } else {
        text_renderer.create_buffer_family_weight_style(&text.content, text.font_size, text.line_height, text.font_family.as_deref(), text.font_weight, text.font_style, text.font_features.as_ref())
    };

    let z = text.z_index;
    let ts = text.text_scale;
    let has_ts = (ts - 1.0).abs() >= 0.001;
    let origin = text.position;

    if let Some(mut style) = text.style {
        style.letter_spacing = text.letter_spacing;
        let instances =
            text_renderer.prepare_buffer_styled(&buffer, glyph_atlas, queue, text.position, style);
        if (scale - 1.0).abs() >= 0.001 {
            state
                .scaled_styled_text_buffer
                .extend(instances.iter().map(|i| {
                    let base = if has_ts { super::text::scale_styled_glyph(i, ts, origin) } else { *i };
                    let mut scaled = base.scaled(scale);
                    scaled.z_index[0] = z;
                    scaled
                }));
        } else {
            state
                .scaled_styled_text_buffer
                .extend(instances.into_iter().map(|mut i| {
                    if has_ts { i = super::text::scale_styled_glyph(&i, ts, origin); }
                    i.z_index[0] = z;
                    i
                }));
        }
    } else {
        let instances = text_renderer.prepare_buffer_spaced(
            &buffer,
            glyph_atlas,
            queue,
            text.position,
            text.color.into(),
            text.letter_spacing,
        );
        if (scale - 1.0).abs() >= 0.001 {
            state.scaled_text_buffer.extend(instances.iter().map(|i| {
                let base = if has_ts { super::text::scale_plain_glyph(i, ts, origin) } else { *i };
                let mut scaled = base.scaled(scale);
                scaled.z_index[0] = z;
                scaled
            }));
        } else {
            state
                .scaled_text_buffer
                .extend(instances.into_iter().map(|mut i| {
                    if has_ts { i = super::text::scale_plain_glyph(&i, ts, origin); }
                    i.z_index[0] = z;
                    i
                }));
        }
    }

    Ok(())
}

/// Accumulates vibrant text instances into the vibrant text buffer.
///
/// Vibrant text is rendered with a special shader that samples the background
/// for vibrancy effects. This function prepares those instances separately
/// from regular text.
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

    let needs_ellipsize = matches!(
        text.overflow,
        crate::api::TextOverflow::Ellipsis | crate::api::TextOverflow::MiddleEllipsis
    );

    let buffer = if needs_ellipsize {
        let max_width = text.max_width.unwrap_or(f32::MAX);
        text_renderer.create_buffer_ellipsized(
            &text.content,
            text.font_size,
            text.line_height,
            max_width,
            text.font_family.as_deref(),
            text.font_weight,
            text.font_style,
            text.overflow,
            text.font_features.as_ref(),
        )
    } else if let Some(max_width) = text.max_width {
        text_renderer.create_buffer_with_width_family_weight_style(
            &text.content,
            text.font_size,
            text.line_height,
            max_width,
            text.font_family.as_deref(),
            text.font_weight,
            text.font_style,
            text.font_features.as_ref(),
        )
    } else {
        text_renderer.create_buffer_family_weight_style(&text.content, text.font_size, text.line_height, text.font_family.as_deref(), text.font_weight, text.font_style, text.font_features.as_ref())
    };

    let instances = text_renderer.prepare_buffer_spaced(
        &buffer,
        glyph_atlas,
        queue,
        text.position,
        text.color.into(),
        text.letter_spacing,
    );

    let z = text.z_index;
    let ts = text.text_scale;
    let has_ts = (ts - 1.0).abs() >= 0.001;
    let origin = text.position;
    if (scale - 1.0).abs() >= 0.001 {
        state
            .scaled_vibrant_text_buffer
            .extend(instances.iter().map(|i| {
                let base = if has_ts { super::text::scale_plain_glyph(i, ts, origin) } else { *i };
                let mut scaled = base.scaled(scale);
                scaled.z_index[0] = z;
                scaled
            }));
    } else {
        state
            .scaled_vibrant_text_buffer
            .extend(instances.into_iter().map(|mut i| {
                if has_ts { i = super::text::scale_plain_glyph(&i, ts, origin); }
                i.z_index[0] = z;
                i
            }));
    }

    Ok(())
}

/// Converts old-style batch ranges to the unified TextBatchRange format.
///
/// The old format uses separate vectors for text and vibrant text ranges:
/// - `text_batch_ranges`: `Vec<(batch_idx, plain_start, plain_count, styled_start, styled_count)>`
/// - `vibrant_batch_ranges`: `Vec<(batch_idx, start, count, config)>`
///
/// This function merges them into a single `HashMap<batch_idx, TextBatchRange>`.
#[cfg(feature = "text")]
pub(crate) fn convert_batch_ranges(
    text_batch_ranges: &[(usize, u32, u32, u32, u32)],
    vibrant_batch_ranges: &[(usize, u32, u32, crate::compositor::state::VibrantTextConfig)],
) -> HashMap<usize, TextBatchRange> {
    let mut result: HashMap<usize, TextBatchRange> = HashMap::new();

    // Add text batch ranges
    for &(batch_idx, plain_start, plain_count, styled_start, styled_count) in text_batch_ranges {
        let entry = result.entry(batch_idx).or_default();
        if plain_count > 0 {
            entry.plain = Some((plain_start, plain_count));
        }
        if styled_count > 0 {
            entry.styled = Some((styled_start, styled_count));
        }
    }

    // Add vibrant batch ranges
    for &(batch_idx, start, count, _config) in vibrant_batch_ranges {
        let entry = result.entry(batch_idx).or_default();
        if count > 0 {
            entry.vibrant = Some((start, count));
        }
    }

    result
}

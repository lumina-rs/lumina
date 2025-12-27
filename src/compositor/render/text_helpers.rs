//! Text instance accumulation helpers.
//!
//! These functions accumulate text instances into state buffers for later rendering.
//! They are separated from the render paths because they're shared across multiple
//! render implementations (simple, backdrop, feedback).

use crate::compositor::error::CompositorError;
use crate::compositor::resources::CompositorResources;
use crate::compositor::state::{CompositorState, QueuedText};

/// Accumulates text instances (plain or styled) into state buffers.
///
/// This function prepares text glyphs and adds them to either `scaled_text_buffer`
/// (for plain text) or `scaled_styled_text_buffer` (for styled text) based on
/// whether a style is specified.
#[cfg(feature = "text")]
pub(super) fn accumulate_text_instances(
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

    let buffer = if let Some(max_width) = text.max_width {
        text_renderer.create_buffer_with_width(
            &text.content,
            text.font_size,
            text.line_height,
            max_width,
        )
    } else {
        text_renderer.create_buffer(&text.content, text.font_size, text.line_height)
    };

    let z = text.z_index;

    if let Some(style) = text.style {
        let instances =
            text_renderer.prepare_buffer_styled(&buffer, glyph_atlas, queue, text.position, style);
        if (scale - 1.0).abs() >= 0.001 {
            state
                .scaled_styled_text_buffer
                .extend(instances.iter().map(|i| {
                    let mut scaled = i.scaled(scale);
                    scaled.z_index[0] = z;
                    scaled
                }));
        } else {
            state
                .scaled_styled_text_buffer
                .extend(instances.into_iter().map(|mut i| {
                    i.z_index[0] = z;
                    i
                }));
        }
    } else {
        let instances = text_renderer.prepare_buffer(
            &buffer,
            glyph_atlas,
            queue,
            text.position,
            text.color.into(),
        );
        if (scale - 1.0).abs() >= 0.001 {
            state.scaled_text_buffer.extend(instances.iter().map(|i| {
                let mut scaled = i.scaled(scale);
                scaled.z_index[0] = z;
                scaled
            }));
        } else {
            state
                .scaled_text_buffer
                .extend(instances.into_iter().map(|mut i| {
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
pub(super) fn accumulate_vibrant_text_instances(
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

    let buffer = if let Some(max_width) = text.max_width {
        text_renderer.create_buffer_with_width(
            &text.content,
            text.font_size,
            text.line_height,
            max_width,
        )
    } else {
        text_renderer.create_buffer(&text.content, text.font_size, text.line_height)
    };

    let instances = text_renderer.prepare_buffer(
        &buffer,
        glyph_atlas,
        queue,
        text.position,
        text.color.into(),
    );

    let z = text.z_index;
    if (scale - 1.0).abs() >= 0.001 {
        state
            .scaled_vibrant_text_buffer
            .extend(instances.iter().map(|i| {
                let mut scaled = i.scaled(scale);
                scaled.z_index[0] = z;
                scaled
            }));
    } else {
        state
            .scaled_vibrant_text_buffer
            .extend(instances.into_iter().map(|mut i| {
                i.z_index[0] = z;
                i
            }));
    }

    Ok(())
}

//! Text generation functions for ViewTree.
//!
//! This module contains free functions for generating positioned text from a ViewTree,
//! extracted from view_tree.rs for maintainability. All functions take
//! `&ViewTree` as a parameter and the public API remains on ViewTree itself.

use crate::api::text_content::{TextAlign, TextContent, TextOverflow, TextValign};
use crate::api::{Color, Overflow, View};

use super::interaction_state::InteractionContext;
use super::types::{PositionedText, Rect};
use super::view_tree::ViewTree;
use super::view_tree_render;

/// Resolves the effective text color for a view with inheritance.
///
/// Priority order:
/// 1. Style override from hover/pressed/focused state (`hover_style().text_color()`)
/// 2. Explicit `TextContent::color` set via `View::text_color()`
/// 3. Inherited color from nearest ancestor (threaded through recursion)
/// 4. `Color::BLACK` as final fallback
fn resolve_text_color(
    tree: &ViewTree,
    view: &View,
    tc: &TextContent,
    state: Option<&InteractionContext>,
    inherited: Option<Color>,
) -> Color {
    // 1. Style override (hover/pressed/focused)
    if let Some(state) = state {
        let effective_style = tree.compute_effective_style(view, state);
        if let Some(color) = effective_style.text_color {
            return color;
        }
    }
    // 2. Explicit color on this view's TextContent
    if let Some(color) = tc.color {
        return color;
    }
    // 3. Inherited from ancestor, or 4. BLACK fallback
    inherited.unwrap_or(Color::BLACK)
}

/// Resolves the text color that this view contributes to its descendants.
///
/// A view provides an inherited text color if it has a `text_color` on its
/// `Style` (including hover/pressed overrides). Views without text content
/// can still set `Style::text_color()` to provide color to descendants.
fn resolve_inherited_text_color(
    tree: &ViewTree,
    view: &View,
    state: Option<&InteractionContext>,
    parent_inherited: Option<Color>,
) -> Option<Color> {
    // Check style override first (hover_style, pressed_style, etc.)
    if let Some(state) = state {
        let effective_style = tree.compute_effective_style(view, state);
        if effective_style.text_color.is_some() {
            return effective_style.text_color;
        }
    }
    // Check static Style::text_color
    if view.style.text_color.is_some() {
        return view.style.text_color;
    }
    // Pass through parent's inherited color
    parent_inherited
}

// ==========================================================================
// Text Generation
// ==========================================================================

/// Generates positioned text data for all Views with text content.
///
/// When `state` is provided, text color overrides from `hover_style`,
/// `pressed_style`, etc. are applied via the animation system.
pub fn generate_positioned_text(
    tree: &ViewTree,
    state: Option<&InteractionContext>,
    apply_transform: bool,
) -> Vec<PositionedText> {
    let mut text_items = Vec::new();
    if tree.has_root_node() {
        generate_text_recursive(
            tree,
            tree.root(),
            0.0,
            0.0,
            0.0,
            None,
            &mut text_items,
            apply_transform,
            state,
        );
    }
    text_items
}

/// Recursively generates positioned text for views with text content.
///
/// The `parent_z` parameter accumulates z-indices from ancestor views,
/// ensuring text from high-z containers renders above lower layers.
/// `inherited_text_color` propagates the nearest ancestor's text color
/// to descendants that don't set an explicit color.
///
/// When `apply_transform` is false, the render transform is ignored,
/// generating text at 100% scale for render-to-texture.
#[allow(clippy::too_many_arguments)]
fn generate_text_recursive(
    tree: &ViewTree,
    view: &View,
    parent_x: f32,
    parent_y: f32,
    parent_z: f32,
    inherited_text_color: Option<Color>,
    text_items: &mut Vec<PositionedText>,
    apply_transform: bool,
    state: Option<&InteractionContext>,
) {
    let Some(node) = tree.get_node_for_view(view.id()) else {
        return;
    };

    let Ok(layout) = tree.get_layout(node) else {
        return;
    };

    // Base coordinates in layout space
    let base_x = parent_x + layout.location.x;
    let base_y = parent_y + layout.location.y;
    let view_width = layout.size.width;
    let view_height = layout.size.height;

    // Effective z is this view's z_index plus all ancestors' z_indices
    let effective_z = parent_z + view.style.z_index;

    // Get padding for content area
    let padding = [
        layout.padding.top,
        layout.padding.right,
        layout.padding.bottom,
        layout.padding.left,
    ];

    // Content area after padding (in layout space)
    let content_x = base_x + padding[3];
    let content_y = base_y + padding[0];
    let content_width = view_width - padding[1] - padding[3];
    let content_height = view_height - padding[0] - padding[2];

    if let Some(tc) = &view.text_content
        && !tc.text.is_empty()
    {
        let (text_width, text_height) = tree
            .get_text_measurement(view.id())
            .unwrap_or((0.0, tc.line_height));

        // Compute text position in layout space
        let layout_text_x = match tc.align {
            TextAlign::Start => content_x,
            TextAlign::Center => content_x + (content_width - text_width) / 2.0,
            TextAlign::End => content_x + content_width - text_width,
        };

        let layout_text_y = match tc.valign {
            TextValign::Top => content_y,
            TextValign::Center => content_y + (content_height - text_height) / 2.0,
            TextValign::Bottom => content_y + content_height - text_height,
        };

        // Apply render transform if present AND requested
        let (final_text_x, final_text_y, scale, opacity_mult) = if apply_transform {
            if let Some(transform) = tree.render_transform() {
                let bounds = tree.cached_root_bounds().unwrap_or(Rect::new(
                    0.0,
                    0.0,
                    view_width,
                    view_height,
                ));
                let (tx, ty) = transform.apply_scale(layout_text_x, layout_text_y, &bounds);
                (tx, ty, transform.scale, transform.opacity)
            } else {
                (layout_text_x, layout_text_y, 1.0, 1.0)
            }
        } else {
            (layout_text_x, layout_text_y, 1.0, 1.0)
        };

        // For Clip/Ellipsis/MiddleEllipsis modes, use measured text_width to prevent unwanted wrapping.
        // Text will be clipped at view bounds via clip_bounds.
        // For Wrap mode, clamp to content_width so text wraps at the content boundary.
        let effective_width = match tc.overflow {
            TextOverflow::Wrap { .. } => text_width.min(content_width),
            TextOverflow::Clip | TextOverflow::Ellipsis | TextOverflow::MiddleEllipsis => {
                text_width
            }
        };

        // Only set clip_bounds for text that actually needs clipping
        // (Clip/Ellipsis modes where text may exceed container bounds)
        // For Wrap mode, text wraps within bounds so no scissor needed
        let needs_clipping = matches!(
            tc.overflow,
            TextOverflow::Clip | TextOverflow::Ellipsis | TextOverflow::MiddleEllipsis
        );

        // Transform clip bounds if requested
        let clip_bounds = if needs_clipping {
            if apply_transform {
                if let Some(transform) = tree.render_transform() {
                    let bounds = tree.cached_root_bounds().unwrap_or(Rect::new(
                        0.0,
                        0.0,
                        view_width,
                        view_height,
                    ));
                    let (clip_x, clip_y) = transform.apply_scale(content_x, content_y, &bounds);
                    Some([
                        clip_x,
                        clip_y,
                        content_width * scale,
                        content_height * scale,
                    ])
                } else {
                    Some([content_x, content_y, content_width, content_height])
                }
            } else {
                Some([content_x, content_y, content_width, content_height])
            }
        } else {
            None
        };

        // Resolve text color with inheritance from ancestors
        let resolved_color = resolve_text_color(tree, view, tc, state, inherited_text_color);
        let color = [
            resolved_color.r,
            resolved_color.g,
            resolved_color.b,
            resolved_color.a * opacity_mult,
        ];

        // When apply_transform is false (RTT mode), scale = 1.0 and all values
        // stay at their original sizes. The transform is applied later during
        // compositing via the blit pipeline, avoiding font atlas exhaustion.
        text_items.push(PositionedText {
            view_id: view.id(),
            text: tc.text.clone(),
            x: final_text_x,
            y: final_text_y,
            z_index: effective_z,
            width: effective_width * scale,
            height: text_height.min(content_height) * scale,
            font_size: tc.font_size * scale,
            line_height: tc.line_height * scale,
            color,
            overflow: tc.overflow,
            clip_bounds,
            shadow: tc.shadow,
            outline: tc.outline,
            // Vibrant text is configured through compositor.text() API
            vibrant: None,
            font_family: tc.font_family.clone(),
            letter_spacing: tc.letter_spacing,
            font_weight: tc.weight.map(|w| w.to_value()),
            font_style: tc.style,
            render_layer: Default::default(),
        });
    }

    // Compute inherited text color for children
    let child_inherited = resolve_inherited_text_color(tree, view, state, inherited_text_color);

    // Apply scroll offset to children's coordinates (if this view is a scroll container)
    // Non-animated: use current offset directly
    let (child_x, child_y) =
        if let Some((scroll_x, scroll_y)) = tree.get_scroll_offset_current(view.id()) {
            (base_x + scroll_x, base_y + scroll_y)
        } else {
            (base_x, base_y)
        };

    // Recurse with base coordinates for layout traversal
    for child in &view.children {
        generate_text_recursive(tree, child, child_x, child_y, effective_z, child_inherited, text_items, apply_transform, state);
    }
}

// ==========================================================================
// Clipped Text Generation
// ==========================================================================

/// Generates positioned text with clip bounds from `Overflow::Hidden` ancestors.
///
/// Unlike [`generate_positioned_text`], this version propagates clip bounds from
/// parent containers with `Overflow::Hidden`, enabling proper text clipping in
/// scroll containers and virtualized lists.
///
/// # Arguments
///
/// * `alpha` - Interpolation factor (0.0-1.0) for scroll offset interpolation.
///   Must match the alpha passed to quad generation to keep text and quads in sync.
/// Generates positioned text with clip bounds from `Overflow::Hidden` ancestors.
///
/// When `state` is provided, text color overrides from interactive styles are applied.
pub fn generate_clipped_positioned_text(
    tree: &ViewTree,
    state: Option<&InteractionContext>,
    alpha: f32,
) -> Vec<PositionedText> {
    let mut text_items = Vec::new();
    if tree.has_root_node() {
        generate_clipped_text_recursive(
            tree,
            tree.root(),
            0.0,
            0.0,
            0.0,
            None,
            None,
            &mut text_items,
            true,
            alpha,
            state,
        );
    }
    text_items
}

/// Recursively generates positioned text with inherited clip bounds and text color.
#[allow(clippy::too_many_arguments)]
fn generate_clipped_text_recursive(
    tree: &ViewTree,
    view: &View,
    parent_x: f32,
    parent_y: f32,
    parent_z: f32,
    inherited_clip: Option<[f32; 4]>,
    inherited_text_color: Option<Color>,
    text_items: &mut Vec<PositionedText>,
    apply_transform: bool,
    alpha: f32,
    state: Option<&InteractionContext>,
) {
    let Some(node) = tree.get_node_for_view(view.id()) else {
        return;
    };

    let Ok(layout) = tree.get_layout(node) else {
        return;
    };

    // Base coordinates in layout space
    let base_x = parent_x + layout.location.x;
    let base_y = parent_y + layout.location.y;
    let view_width = layout.size.width;
    let view_height = layout.size.height;

    // Effective z is this view's z_index plus all ancestors' z_indices
    let effective_z = parent_z + view.style.z_index;

    // Get padding for content area
    let padding = [
        layout.padding.top,
        layout.padding.right,
        layout.padding.bottom,
        layout.padding.left,
    ];

    // Content area after padding (in layout space)
    let content_x = base_x + padding[3];
    let content_y = base_y + padding[0];
    let content_width = view_width - padding[1] - padding[3];
    let content_height = view_height - padding[0] - padding[2];

    // Apply render transform if present
    let (x, y, width, height, scale, opacity_mult) = if apply_transform {
        if let Some(transform) = tree.render_transform() {
            let bounds =
                tree.cached_root_bounds()
                    .unwrap_or(Rect::new(0.0, 0.0, view_width, view_height));
            let (tx, ty) = transform.apply_scale(base_x, base_y, &bounds);
            (
                tx,
                ty,
                view_width * transform.scale,
                view_height * transform.scale,
                transform.scale,
                transform.opacity,
            )
        } else {
            (base_x, base_y, view_width, view_height, 1.0, 1.0)
        }
    } else {
        (base_x, base_y, view_width, view_height, 1.0, 1.0)
    };

    // Determine clip rect for children (in transformed space)
    let child_clip = if view.style.overflow == Overflow::Hidden {
        let view_bounds = [x, y, width, height];
        Some(view_tree_render::intersect_clip_rects(inherited_clip, view_bounds))
    } else {
        inherited_clip
    };

    if let Some(tc) = &view.text_content
        && !tc.text.is_empty()
    {
        let (text_width, text_height) = tree
            .get_text_measurement(view.id())
            .unwrap_or((0.0, tc.line_height));

        // Compute text position in layout space
        let layout_text_x = match tc.align {
            TextAlign::Start => content_x,
            TextAlign::Center => content_x + (content_width - text_width) / 2.0,
            TextAlign::End => content_x + content_width - text_width,
        };

        let layout_text_y = match tc.valign {
            TextValign::Top => content_y,
            TextValign::Center => content_y + (content_height - text_height) / 2.0,
            TextValign::Bottom => content_y + content_height - text_height,
        };

        // Apply render transform if present AND requested
        let (final_text_x, final_text_y) = if apply_transform {
            if let Some(transform) = tree.render_transform() {
                let bounds = tree.cached_root_bounds().unwrap_or(Rect::new(
                    0.0,
                    0.0,
                    view_width,
                    view_height,
                ));
                transform.apply_scale(layout_text_x, layout_text_y, &bounds)
            } else {
                (layout_text_x, layout_text_y)
            }
        } else {
            (layout_text_x, layout_text_y)
        };

        // For clipped text, use inherited clip bounds (from Overflow::Hidden ancestors)
        // as the primary clip. Fall back to content bounds for text overflow modes.
        let clip_bounds = if inherited_clip.is_some() {
            inherited_clip
        } else {
            // Only set local clip_bounds for text that actually needs clipping
            let needs_clipping = matches!(
                tc.overflow,
                TextOverflow::Clip | TextOverflow::Ellipsis | TextOverflow::MiddleEllipsis
            );
            if needs_clipping {
                if apply_transform {
                    if let Some(transform) = tree.render_transform() {
                        let bounds = tree.cached_root_bounds().unwrap_or(Rect::new(
                            0.0,
                            0.0,
                            view_width,
                            view_height,
                        ));
                        let (clip_x, clip_y) =
                            transform.apply_scale(content_x, content_y, &bounds);
                        Some([
                            clip_x,
                            clip_y,
                            content_width * scale,
                            content_height * scale,
                        ])
                    } else {
                        Some([content_x, content_y, content_width, content_height])
                    }
                } else {
                    Some([content_x, content_y, content_width, content_height])
                }
            } else {
                None
            }
        };

        // Effective width based on text overflow mode
        let effective_width = match tc.overflow {
            TextOverflow::Wrap { .. } => text_width.min(content_width),
            TextOverflow::Clip | TextOverflow::Ellipsis | TextOverflow::MiddleEllipsis => {
                text_width
            }
        };

        // Resolve text color with inheritance from ancestors
        let resolved_color = resolve_text_color(tree, view, tc, state, inherited_text_color);
        let color = [
            resolved_color.r,
            resolved_color.g,
            resolved_color.b,
            resolved_color.a * opacity_mult,
        ];

        text_items.push(PositionedText {
            view_id: view.id(),
            text: tc.text.clone(),
            x: final_text_x,
            y: final_text_y,
            z_index: effective_z,
            width: effective_width * scale,
            height: text_height.min(content_height) * scale,
            font_size: tc.font_size * scale,
            line_height: tc.line_height * scale,
            color,
            overflow: tc.overflow,
            clip_bounds,
            shadow: tc.shadow,
            outline: tc.outline,
            vibrant: None,
            font_family: tc.font_family.clone(),
            letter_spacing: tc.letter_spacing,
            font_weight: tc.weight.map(|w| w.to_value()),
            font_style: tc.style,
            render_layer: Default::default(),
        });
    }

    // Compute inherited text color for children
    let child_inherited = resolve_inherited_text_color(tree, view, state, inherited_text_color);

    // Apply scroll offset to children's coordinates (if this view is a scroll container)
    // Interpolate to match quad rendering and prevent text/quad desync
    let (child_x, child_y) =
        if let Some((scroll_x, scroll_y)) = tree.get_scroll_offset_interpolated(view.id(), alpha) {
            (base_x + scroll_x, base_y + scroll_y)
        } else {
            (base_x, base_y)
        };

    // Recurse with updated clip bounds and inherited text color
    for child in &view.children {
        generate_clipped_text_recursive(
            tree,
            child,
            child_x,
            child_y,
            effective_z,
            child_clip,
            child_inherited,
            text_items,
            apply_transform,
            alpha,
            state,
        );
    }
}

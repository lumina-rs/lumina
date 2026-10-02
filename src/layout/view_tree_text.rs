//! Text generation functions for ViewTree.
//!
//! This module contains free functions for generating positioned text from a ViewTree,
//! extracted from view_tree.rs for maintainability. All functions take
//! `&ViewTree` as a parameter and the public API remains on ViewTree itself.

use crate::api::text_content::{TextAlign, TextContent, TextOverflow, TextValign};
use crate::api::{Color, Overflow, View};

use super::interaction_state::InteractionContext;
use super::types::{PositionedText, Rect, TraversalContext, TraversalPosition};
use super::view_tree::ViewTree;
use super::view_tree_render;

/// The width a run is shaped against.
///
/// Layout decided whether the run fits its box; shaping follows that
/// decision rather than re-deciding it by a rounding hair. cosmic-text
/// shapes without tracking (the renderer spaces glyphs after), so the
/// run's letter spacing comes out of every width handed to it. A run whose
/// single-line width fits the content box — within the pixel layout
/// rounding can take off a box — is shaped a pixel wider than it needs, so
/// it neither wraps nor ellipsizes. One that does not is shaped at the
/// content width with half a pixel of slack — a line that fills the box
/// exactly must not break by rounding — so the modes that break or
/// truncate do so at the box. Clip shapes at the text's own width — nothing
/// breaks, the overflow is clipped at render time.
pub(super) fn shaping_width(tc: &TextContent, intrinsic_width: f32, content_width: f32) -> f32 {
    match tc.overflow {
        TextOverflow::Clip => intrinsic_width,
        TextOverflow::Wrap { .. } | TextOverflow::Ellipsis | TextOverflow::MiddleEllipsis => {
            let spacing = super::tree_helpers::letter_spacing_extra(&tc.text, tc.letter_spacing);
            match breaking_width(tc, intrinsic_width, content_width) {
                Some(width) => width,
                None => intrinsic_width.max(content_width) - spacing + 1.0,
            }
        }
    }
}

/// The width a run is aligned by in its content box: its measured width,
/// except for a run an ellipsis cuts to the box. That run is shaped no wider
/// than the box, so aligning it by its full width would push it off the
/// box's start by part of its overflow — all of it, for a centered label
/// squeezed below half its width. It aligns as a box-wide run instead: at
/// the start, as CSS aligns a line its content overflows. The fit decision
/// is [`breaking_width`]'s, so a run that fits within rounding keeps its own
/// width.
pub(super) fn aligned_width(
    tc: &TextContent,
    measured_width: f32,
    intrinsic_width: f32,
    content_width: f32,
) -> f32 {
    let ellipsized = matches!(
        tc.overflow,
        TextOverflow::Ellipsis | TextOverflow::MiddleEllipsis
    ) && breaking_width(tc, intrinsic_width, content_width).is_some();
    if ellipsized {
        content_width
    } else {
        measured_width
    }
}

/// The width a run that overflows its content box breaks or truncates at,
/// letter spacing taken out; `None` for a run that fits on one line within
/// the pixel layout rounding can take off a box. The one fit decision the
/// shaping width and the wrapped re-measurement both follow, so a run is
/// never measured as wrapped and drawn as one line, or the reverse.
pub(super) fn breaking_width(
    tc: &TextContent,
    intrinsic_width: f32,
    content_width: f32,
) -> Option<f32> {
    if intrinsic_width <= content_width + 1.0 {
        return None;
    }
    let spacing = super::tree_helpers::letter_spacing_extra(&tc.text, tc.letter_spacing);
    Some((content_width - spacing + 0.5).max(0.0))
}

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
    // 1. The view's own style. With interaction state this is the effective
    //    style (base + hover/pressed/focused overrides); without it, the
    //    static style directly — the same precedence either way, so a tree
    //    renders identically through the animated and non-animated walks.
    //    (The clipped scene walk always computes the effective style; this
    //    stateless arm keeps the text-only walk in parity with it.)
    if let Some(state) = state {
        let effective_style = tree.compute_effective_style(view, state);
        if let Some(color) = effective_style.text_color {
            return color;
        }
    } else if let Some(color) = view.style.text_color {
        return color;
    }
    // 2. Explicit color on this view's TextContent
    if let Some(color) = tc.color {
        return color;
    }
    // 3. Inherited from ancestor, or 4. BLACK fallback
    inherited.unwrap_or_else(|| {
        #[cfg(debug_assertions)]
        tree.warn_black_text_fallback(view);
        Color::BLACK
    })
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
            TraversalPosition {
                parent_x: 0.0,
                parent_y: 0.0,
                parent_z: 0.0,
                accumulated_scale: 1.0,
                camera: None,
            },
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
/// The `pos.parent_z` field accumulates z-indices from ancestor views,
/// ensuring text from high-z containers renders above lower layers.
/// `inherited_text_color` propagates the nearest ancestor's text color
/// to descendants that don't set an explicit color.
///
/// When `apply_transform` is false, the render transform is ignored,
/// generating text at 100% scale for render-to-texture.
fn generate_text_recursive(
    tree: &ViewTree,
    view: &View,
    pos: TraversalPosition,
    inherited_text_color: Option<Color>,
    text_items: &mut Vec<PositionedText>,
    apply_transform: bool,
    state: Option<&InteractionContext>,
) {
    // Mirror of the quad walk's skip: a subtree parked at opacity 0 (a
    // shared-element morph hiding its live destination) emits nothing on the
    // flat path even though the rest of the NodeTransform substrate is
    // clipped-path-only.
    if tree
        .render_node_transform(view)
        .is_some_and(|nt| nt.opacity == 0.0)
    {
        return;
    }
    let TraversalPosition {
        parent_x,
        parent_y,
        parent_z,
        accumulated_scale,
        ..
    } = pos;
    let Some(node) = tree.get_node_for_view(view.id()) else {
        return;
    };

    let Ok(layout) = tree.get_layout(node) else {
        return;
    };

    // Base coordinates in layout space (scaled by accumulated subtree scale)
    let base_x = parent_x + layout.location.x * accumulated_scale;
    let base_y = parent_y + layout.location.y * accumulated_scale;
    let view_width = layout.size.width * accumulated_scale;
    let view_height = layout.size.height * accumulated_scale;

    // Effective z is this view's z_index plus all ancestors' z_indices
    let effective_z = parent_z + view.style.z_index;

    // Compute per-view translation from effective style (matches quad pipeline)
    let translation = if let Some(state) = state {
        tree.compute_effective_style(view, state).translation
    } else {
        view.style.translation
    };

    // Get render transform scale for translation (matches quad pipeline: tx = translation * scale)
    let rt_scale = if apply_transform {
        tree.render_transform().map(|t| t.scale).unwrap_or(1.0)
    } else {
        1.0
    };
    let combined_scale = rt_scale * accumulated_scale;
    let tx = translation[0] * combined_scale;
    let ty = translation[1] * combined_scale;

    if let Some(tc) = &view.text_content
        && tc.is_laid_out()
    {
        // Text box insets in scaled space (for position computation)
        let insets = tree.text_insets(view.id(), layout);
        let insets_scaled = [
            insets.top * accumulated_scale,
            insets.right * accumulated_scale,
            insets.bottom * accumulated_scale,
            insets.left * accumulated_scale,
        ];

        // Text box in scaled space (for position / alignment)
        let content_x = base_x + insets_scaled[3];
        let content_y = base_y + insets_scaled[0];
        let content_width = view_width - insets_scaled[1] - insets_scaled[3];
        let content_height = view_height - insets_scaled[0] - insets_scaled[2];

        // Text box at base (for cosmic-text shaping — must match font_size scale)
        let content_width_base = layout.size.width - insets.right - insets.left;
        let content_height_base = layout.size.height - insets.top - insets.bottom;

        // Base text measurements (unscaled — matches base font_size for cosmic-text)
        let (text_width_base, text_height_base) = tree
            .get_text_measurement(view.id())
            .unwrap_or((0.0, tc.line_height));
        let intrinsic_width_base = tree
            .get_intrinsic_text_measurement(view.id())
            .map_or(text_width_base, |(w, _)| w);

        // Scaled text measurements for position alignment
        let text_width = aligned_width(
            tc,
            text_width_base,
            intrinsic_width_base,
            content_width_base,
        ) * accumulated_scale;
        let text_height = text_height_base * accumulated_scale;

        // Compute text position in scaled space (for screen placement)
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

        // Apply render transform and per-view translation (matches quad pipeline)
        let (final_text_x, final_text_y, scale, opacity_mult) = if apply_transform {
            if let Some(transform) = tree.render_transform() {
                let bounds = tree.cached_root_bounds().unwrap_or(Rect::new(
                    0.0,
                    0.0,
                    view_width,
                    view_height,
                ));
                let (rt_x, rt_y) = transform.apply_scale(layout_text_x, layout_text_y, &bounds);
                (rt_x + tx, rt_y + ty, transform.scale, transform.opacity)
            } else {
                (layout_text_x + tx, layout_text_y + ty, 1.0, 1.0)
            }
        } else {
            (layout_text_x + tx, layout_text_y + ty, 1.0, 1.0)
        };

        // Effective width at BASE (for cosmic-text wrapping — must match font_size scale)
        let effective_width_base = shaping_width(tc, intrinsic_width_base, content_width_base);

        // Only set clip_bounds for text that actually needs clipping
        let needs_clipping = matches!(
            tc.overflow,
            TextOverflow::Clip | TextOverflow::Ellipsis | TextOverflow::MiddleEllipsis
        );

        // Transform clip bounds if requested (translation applied to match quad pipeline)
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
                        clip_x + tx,
                        clip_y + ty,
                        content_width * scale,
                        content_height * scale,
                    ])
                } else {
                    Some([
                        content_x + tx,
                        content_y + ty,
                        content_width,
                        content_height,
                    ])
                }
            } else {
                Some([
                    content_x + tx,
                    content_y + ty,
                    content_width,
                    content_height,
                ])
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

        // Font size and shaping dimensions stay at base * rt_scale (no accumulated_scale).
        // This keeps the glyph atlas stable during zoom. text_scale carries the
        // accumulated_scale and is applied to glyph quad positions/sizes on the GPU.
        text_items.push(PositionedText {
            view_id: view.id(),
            text: tc.text.clone(),
            x: final_text_x,
            y: final_text_y,
            z_index: effective_z,
            width: effective_width_base * scale,
            height: text_height_base.min(content_height_base) * scale,
            font_size: tc.font_size * scale,
            line_height: tc.line_height * scale,
            color,
            overflow: tc.overflow,
            clip_bounds,
            shadow: tc.shadow,
            outline: tc.outline,
            vibrant: tc.vibrant,
            font_family: tc.font_family.clone(),
            letter_spacing: tc.letter_spacing,
            font_weight: tc.weight.map(|w| w.to_value()),
            font_style: tc.style,
            font_features: tc.font_features.clone(),
            render_layer: Default::default(),
            text_scale: accumulated_scale,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: view.key.as_ref().map(|k| k.to_string()),
            edit_info: tc.edit_info.clone(),
            scalable: tc.scalable,
        });
    }

    // Compute inherited text color for children
    let child_inherited = resolve_inherited_text_color(tree, view, state, inherited_text_color);

    // Apply scroll offset and per-view translation to children's coordinates
    // Translation cascades to children (like CSS transform: translate), matching quad pipeline
    let child_scale = accumulated_scale * view.style.subtree_scale;
    let (child_x, child_y) =
        if let Some((scroll_x, scroll_y)) = tree.get_scroll_offset_current(view.id()) {
            (
                base_x + tx + scroll_x * accumulated_scale,
                base_y + ty + scroll_y * accumulated_scale,
            )
        } else {
            (base_x + tx, base_y + ty)
        };

    // Recurse with base coordinates for layout traversal
    for child in &view.children {
        generate_text_recursive(
            tree,
            child,
            TraversalPosition {
                parent_x: child_x,
                parent_y: child_y,
                parent_z: effective_z,
                accumulated_scale: child_scale,
                camera: None,
            },
            child_inherited,
            text_items,
            apply_transform,
            state,
        );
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
///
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
            TraversalContext {
                pos: TraversalPosition {
                    parent_x: 0.0,
                    parent_y: 0.0,
                    parent_z: 0.0,
                    accumulated_scale: 1.0,
                    camera: None,
                },
                clip: None,
                clip_shapes: &[],
                alpha_mask: None,
                // The text-only walk is filter-agnostic (text-in-filter renders
                // via the scene walk); it never reads this field.
                filter: None,
                inherited_text_color: None,
                scroll_key: None,
                apply_transform: true,
                alpha,
                accumulated_opacity: 1.0,
                fade_capture: super::types::FadeCapture::None,
                // Inert here: the text walk emits glyphs, not snapped quads.
                // Marked non-snappable so no shared code ever grid-snaps text.
                dynamic: true,
            },
            &mut text_items,
            state,
        );
    }
    text_items
}

/// Recursively generates positioned text with inherited clip bounds and text color.
fn generate_clipped_text_recursive(
    tree: &ViewTree,
    view: &View,
    ctx: TraversalContext,
    text_items: &mut Vec<PositionedText>,
    state: Option<&InteractionContext>,
) {
    let TraversalPosition {
        parent_x,
        parent_y,
        parent_z,
        accumulated_scale,
        ..
    } = ctx.pos;
    let inherited_clip = ctx.clip;
    let inherited_text_color = ctx.inherited_text_color;
    let apply_transform = ctx.apply_transform;
    let alpha = ctx.alpha;
    let current_scroll_key = ctx.scroll_key;
    let incoming_opacity = ctx.accumulated_opacity;
    let Some(node) = tree.get_node_for_view(view.id()) else {
        return;
    };

    let Ok(layout) = tree.get_layout(node) else {
        return;
    };

    // Base coordinates in layout space (scaled by accumulated subtree scale)
    let base_x = parent_x + layout.location.x * accumulated_scale;
    let base_y = parent_y + layout.location.y * accumulated_scale;

    // Per-node render transform — identical fold to the combined scene path
    // (`generate_clipped_scene_recursive`) so text in a NodeTransform-animated
    // subtree moves/scales/fades exactly as its quads do when the text-only walk
    // is used (web bridge, sub-tree text extraction).
    let (base_x, base_y, accumulated_scale, accumulated_opacity) =
        if let Some(nt) = tree.render_node_transform(view) {
            (
                base_x + nt.offset.0 * accumulated_scale,
                base_y + nt.offset.1 * accumulated_scale,
                accumulated_scale * nt.scale,
                incoming_opacity * nt.opacity,
            )
        } else {
            (base_x, base_y, accumulated_scale, incoming_opacity)
        };

    let view_width = layout.size.width * accumulated_scale;
    let view_height = layout.size.height * accumulated_scale;

    // Effective z is this view's z_index plus all ancestors' z_indices
    let effective_z = parent_z + view.style.z_index;

    // Per-view translation and subtree opacity from the effective style
    // (matches the quad pipeline).
    let (translation, subtree_opacity) = if let Some(state) = state {
        let effective = tree.compute_effective_style(view, state);
        (effective.translation, effective.subtree_opacity)
    } else {
        (view.style.translation, view.style.subtree_opacity)
    };

    // Get render transform scale for translation (matches quad pipeline: tx = translation * scale)
    let rt_scale = if apply_transform {
        tree.render_transform().map(|t| t.scale).unwrap_or(1.0)
    } else {
        1.0
    };
    let combined_scale = rt_scale * accumulated_scale;
    let tx = translation[0] * combined_scale;
    let ty = translation[1] * combined_scale;

    // Apply render transform and per-view translation (matches quad pipeline)
    let (x, y, width, height, scale, opacity_mult) = if apply_transform {
        if let Some(transform) = tree.render_transform() {
            let bounds =
                tree.cached_root_bounds()
                    .unwrap_or(Rect::new(0.0, 0.0, view_width, view_height));
            let (rt_x, rt_y) = transform.apply_scale(base_x, base_y, &bounds);
            (
                rt_x + tx,
                rt_y + ty,
                view_width * transform.scale,
                view_height * transform.scale,
                transform.scale,
                transform.opacity,
            )
        } else {
            (base_x + tx, base_y + ty, view_width, view_height, 1.0, 1.0)
        }
    } else {
        (base_x + tx, base_y + ty, view_width, view_height, 1.0, 1.0)
    };

    // Combine whole-tree RenderTransform opacity with the accumulated per-node
    // NodeTransform opacity and this node's subtree opacity (applied to text
    // color below, cascaded to children).
    let accumulated_opacity = accumulated_opacity * subtree_opacity;
    let opacity_mult = opacity_mult * accumulated_opacity;

    // Determine clip rect for children (in transformed space, includes translation)
    let child_clip = if view.style.overflow.clips() {
        let view_bounds = [x, y, width, height];
        Some(view_tree_render::intersect_clip_rects(
            inherited_clip,
            view_bounds,
        ))
    } else {
        inherited_clip
    };

    if let Some(tc) = &view.text_content
        && tc.is_laid_out()
    {
        // Text box insets in scaled space (for position computation)
        let insets = tree.text_insets(view.id(), layout);
        let insets_scaled = [
            insets.top * accumulated_scale,
            insets.right * accumulated_scale,
            insets.bottom * accumulated_scale,
            insets.left * accumulated_scale,
        ];

        // Text box in scaled space (for position / alignment)
        let content_x = base_x + insets_scaled[3];
        let content_y = base_y + insets_scaled[0];
        let content_width = view_width - insets_scaled[1] - insets_scaled[3];
        let content_height = view_height - insets_scaled[0] - insets_scaled[2];

        // Text box at base (for cosmic-text shaping — must match font_size scale)
        let content_width_base = layout.size.width - insets.right - insets.left;
        let content_height_base = layout.size.height - insets.top - insets.bottom;

        // Base text measurements (unscaled — matches base font_size for cosmic-text)
        let (text_width_base, text_height_base) = tree
            .get_text_measurement(view.id())
            .unwrap_or((0.0, tc.line_height));
        let intrinsic_width_base = tree
            .get_intrinsic_text_measurement(view.id())
            .map_or(text_width_base, |(w, _)| w);

        // Scaled text measurements for position alignment
        let text_width = aligned_width(
            tc,
            text_width_base,
            intrinsic_width_base,
            content_width_base,
        ) * accumulated_scale;
        let text_height = text_height_base * accumulated_scale;

        // Compute text position in scaled space (for screen placement)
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

        // Apply render transform and per-view translation (matches quad pipeline)
        let (final_text_x, final_text_y) = if apply_transform {
            if let Some(transform) = tree.render_transform() {
                let bounds = tree.cached_root_bounds().unwrap_or(Rect::new(
                    0.0,
                    0.0,
                    view_width,
                    view_height,
                ));
                let (rt_x, rt_y) = transform.apply_scale(layout_text_x, layout_text_y, &bounds);
                (rt_x + tx, rt_y + ty)
            } else {
                (layout_text_x + tx, layout_text_y + ty)
            }
        } else {
            (layout_text_x + tx, layout_text_y + ty)
        };

        // A single-line run is cut to its own content box, and an ancestor
        // clip cuts it further.
        let own_clip = matches!(
            tc.overflow,
            TextOverflow::Clip | TextOverflow::Ellipsis | TextOverflow::MiddleEllipsis
        )
        .then(
            || match tree.render_transform().filter(|_| apply_transform) {
                Some(transform) => {
                    let bounds = tree.cached_root_bounds().unwrap_or(Rect::new(
                        0.0,
                        0.0,
                        view_width,
                        view_height,
                    ));
                    let (clip_x, clip_y) = transform.apply_scale(content_x, content_y, &bounds);
                    [
                        clip_x + tx,
                        clip_y + ty,
                        content_width * scale,
                        content_height * scale,
                    ]
                }
                None => [
                    content_x + tx,
                    content_y + ty,
                    content_width,
                    content_height,
                ],
            },
        );
        let clip_bounds = match own_clip {
            Some(own) => Some(view_tree_render::intersect_clip_rects(inherited_clip, own)),
            None => inherited_clip,
        };

        // Effective width at BASE (for cosmic-text wrapping — must match font_size scale)
        let effective_width_base = shaping_width(tc, intrinsic_width_base, content_width_base);

        // Resolve text color with inheritance from ancestors
        let resolved_color = resolve_text_color(tree, view, tc, state, inherited_text_color);
        let color = [
            resolved_color.r,
            resolved_color.g,
            resolved_color.b,
            resolved_color.a * opacity_mult,
        ];

        // Font size and shaping dimensions stay at base * rt_scale (no accumulated_scale).
        text_items.push(PositionedText {
            view_id: view.id(),
            text: tc.text.clone(),
            x: final_text_x,
            y: final_text_y,
            z_index: effective_z,
            width: effective_width_base * scale,
            height: text_height_base.min(content_height_base) * scale,
            font_size: tc.font_size * scale,
            line_height: tc.line_height * scale,
            color,
            overflow: tc.overflow,
            clip_bounds,
            shadow: tc.shadow,
            outline: tc.outline,
            vibrant: tc.vibrant,
            font_family: tc.font_family.clone(),
            letter_spacing: tc.letter_spacing,
            font_weight: tc.weight.map(|w| w.to_value()),
            font_style: tc.style,
            font_features: tc.font_features.clone(),
            render_layer: Default::default(),
            text_scale: accumulated_scale,
            scroll_container_key: current_scroll_key.map(String::from),
            // This standalone clipped-text walk does not track `filter` (the live
            // filter arm is fed by `generate_clipped_scene`); text routed here is
            // never filtered. See [`PositionedText::filter_layer`].
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: view.key.as_ref().map(|k| k.to_string()),
            edit_info: tc.edit_info.clone(),
            scalable: tc.scalable,
        });
    }

    // Compute inherited text color for children
    let child_inherited = resolve_inherited_text_color(tree, view, state, inherited_text_color);

    // Detect scroll containers: if this view has Overflow::Scroll and a key,
    // its children belong to a cacheable scroll container (matches quad pipeline).
    // Gated on `cache_scroll_content` to stay aligned with the quad pipeline —
    // text scroll keys only make sense when the RTT cache is active.
    let child_scroll_key =
        if view.style.overflow == Overflow::Scroll && view.style.cache_scroll_content {
            if let Some(ref key) = view.key {
                Some(key.as_ref())
            } else {
                current_scroll_key
            }
        } else {
            current_scroll_key
        };

    // Apply scroll offset and per-view translation to children's coordinates
    // Translation cascades to children (like CSS transform: translate), matching quad pipeline
    // Interpolate to match quad rendering and prevent text/quad desync
    let child_scale = accumulated_scale * view.style.subtree_scale;
    let (child_x, child_y) =
        if let Some((scroll_x, scroll_y)) = tree.get_scroll_offset_interpolated(view.id(), alpha) {
            (
                base_x + tx + scroll_x * accumulated_scale,
                base_y + ty + scroll_y * accumulated_scale,
            )
        } else {
            (base_x + tx, base_y + ty)
        };

    // Recurse with updated clip bounds and inherited text color.
    // Skip children whose layout bounds are entirely outside the clip rect.
    for child in &view.children {
        if super::view_tree_render::is_child_outside_clip(
            tree,
            child,
            child_x,
            child_y,
            child_clip,
            child_scale,
        ) {
            continue;
        }
        generate_clipped_text_recursive(
            tree,
            child,
            TraversalContext {
                pos: TraversalPosition {
                    parent_x: child_x,
                    parent_y: child_y,
                    parent_z: effective_z,
                    accumulated_scale: child_scale,
                    camera: None,
                },
                clip: child_clip,
                clip_shapes: &[],
                alpha_mask: None,
                filter: None,
                inherited_text_color: child_inherited,
                scroll_key: child_scroll_key,
                apply_transform,
                alpha,
                accumulated_opacity,
                fade_capture: super::types::FadeCapture::None,
                // Inert here (see the text-walk root): text is never grid-snapped.
                dynamic: true,
            },
            text_items,
            state,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::StyleOverride;
    use crate::api::design::Space;
    use crate::api::text_content::VibrantTextConfig;
    use crate::api::{Style, View};
    use crate::layout::TextMeasurer;
    use crate::layout::view_tree::ViewTree;

    struct MockMeasurer;

    impl TextMeasurer for MockMeasurer {
        fn measure_text(
            &mut self,
            text: &str,
            font_size: f32,
            line_height: f32,
            _max_width: Option<f32>,
            _font_weight: Option<u16>,
            _font_family: Option<&str>,
        ) -> (f32, f32) {
            let width = text.len() as f32 * font_size * 0.6;
            (width, line_height)
        }
    }

    fn make_tree_with_text(root: View, viewport_w: f32, viewport_h: f32) -> ViewTree {
        let mut tree = ViewTree::new(root).expect("tree creation");
        let mut measurer = MockMeasurer;
        tree.compute_layout_with_text(viewport_w, viewport_h, &mut measurer)
            .unwrap();
        tree
    }

    // === Basic behavior ===

    #[test]
    fn empty_tree_returns_empty_vec() {
        // A view with no text should produce no text items
        let root = View::new().style(Style::new().width(100.0).height(100.0));
        let tree = make_tree_with_text(root, 100.0, 100.0);
        let items = generate_positioned_text(&tree, None, true);
        assert!(items.is_empty());
    }

    #[test]
    fn vibrant_config_reaches_positioned_text() {
        let config = VibrantTextConfig::with_colors([0.9, 0.95, 1.0, 1.0], [0.05, 0.1, 0.15, 1.0]);
        let root = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Adaptive")
            .text_vibrant(config);
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].vibrant, Some(config));

        let plain = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Plain");
        let tree = make_tree_with_text(plain, 200.0, 50.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items[0].vibrant, None);
    }

    #[test]
    fn text_vibrant_auto_creates_text_content() {
        let view = View::new().text_vibrant_auto();
        let tc = view.text_content.as_ref().expect("text content created");
        assert_eq!(tc.vibrant, Some(VibrantTextConfig::default()));
    }

    #[test]
    fn empty_string_produces_no_text() {
        let root = View::new()
            .style(Style::new().width(100.0).height(50.0))
            .text("")
            .font_size(16.0);
        let tree = make_tree_with_text(root, 100.0, 50.0);
        let items = generate_positioned_text(&tree, None, true);
        assert!(items.is_empty());
    }

    /// An empty field is still a line with a caret on it: its text item is
    /// generated so the compositor can place the caret from real metrics.
    #[test]
    fn empty_text_with_edit_state_is_still_a_text_item() {
        let root = View::new()
            .style(Style::new().width(100.0).height(50.0))
            .text("")
            .font_size(16.0)
            .text_edit_info(Some(crate::api::text_content::TextEditInfo {
                caret: Some(crate::api::text_content::CaretInfo {
                    byte_offset: 0,
                    color: Color::BLACK,
                    width: 2.0,
                    corner_radius: 1.0,
                    height_padding: 0.0,
                }),
                selection: None,
            }));
        let tree = make_tree_with_text(root, 100.0, 50.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].text, "");
        assert!(items[0].edit_info.is_some());
    }

    #[test]
    fn single_view_with_text() {
        let root = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Hello")
            .font_size(16.0);
        let root_id = root.id();
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].view_id, root_id);
        assert_eq!(items[0].text, "Hello");
        assert_eq!(items[0].font_size, 16.0);
    }

    #[test]
    fn multiple_children_with_text() {
        let child1 = View::new()
            .style(Style::new().width(100.0).height(30.0))
            .text("A")
            .font_size(14.0);
        let child2 = View::new()
            .style(Style::new().width(100.0).height(30.0))
            .text("B")
            .font_size(14.0);
        let root = View::new()
            .style(Style::new().width(200.0).height(100.0).column())
            .child(child1)
            .child(child2);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 2);
    }

    // === Text alignment ===

    #[test]
    fn text_align_start() {
        let root = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Hi")
            .font_size(16.0)
            .text_align(TextAlign::Start);
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // Start alignment: x = content_x = 0 (no padding)
        assert!((items[0].x - 0.0).abs() < 0.001);
    }

    #[test]
    fn text_align_center() {
        let root = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Hi")
            .font_size(16.0)
            .text_align(TextAlign::Center);
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // "Hi" = 2 chars * 16 * 0.6 = 19.2 width
        // Center: x = (200 - 19.2) / 2 = 90.4
        let expected = (200.0 - 19.2) / 2.0;
        assert!((items[0].x - expected).abs() < 0.1);
    }

    #[test]
    fn text_align_end() {
        let root = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Hi")
            .font_size(16.0)
            .text_align(TextAlign::End);
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // End: x = 200 - 19.2 = 180.8
        let text_width = 2.0 * 16.0 * 0.6;
        let expected = 200.0 - text_width;
        assert!((items[0].x - expected).abs() < 0.1);
    }

    // === Vertical alignment ===

    #[test]
    fn text_valign_top() {
        let root = View::new()
            .style(Style::new().width(200.0).height(100.0))
            .text("Hi")
            .font_size(16.0)
            .line_height(20.0)
            .text_valign(TextValign::Top);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        assert!((items[0].y - 0.0).abs() < 0.001);
    }

    #[test]
    fn text_valign_center() {
        let root = View::new()
            .style(Style::new().width(200.0).height(100.0))
            .text("Hi")
            .font_size(16.0)
            .line_height(20.0)
            .text_valign(TextValign::Center);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // Center: y = (100 - 20) / 2 = 40
        assert!((items[0].y - 40.0).abs() < 0.1);
    }

    #[test]
    fn text_valign_bottom() {
        let root = View::new()
            .style(Style::new().width(200.0).height(100.0))
            .text("Hi")
            .font_size(16.0)
            .line_height(20.0)
            .text_valign(TextValign::Bottom);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // Bottom: y = 100 - 20 = 80
        assert!((items[0].y - 80.0).abs() < 0.1);
    }

    // === Z-index accumulation ===

    #[test]
    fn z_index_from_parent() {
        let child = View::new()
            .style(Style::new().width(50.0).height(30.0))
            .text("Hi")
            .font_size(14.0);
        let root = View::new()
            .style(Style::new().width(200.0).height(100.0).z_index(10.0))
            .child(child);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        assert!((items[0].z_index - 10.0).abs() < 0.001);
    }

    #[test]
    fn z_index_accumulates_through_hierarchy() {
        let grandchild = View::new()
            .style(Style::new().width(50.0).height(30.0).z_index(3.0))
            .text("Hi")
            .font_size(14.0);
        let child = View::new()
            .style(Style::new().width(100.0).height(50.0).z_index(5.0))
            .child(grandchild);
        let root = View::new()
            .style(Style::new().width(200.0).height(100.0).z_index(2.0))
            .child(child);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // 2.0 + 5.0 + 3.0 = 10.0
        assert!((items[0].z_index - 10.0).abs() < 0.001);
    }

    // === Text overflow modes ===

    #[test]
    fn text_overflow_wrap_no_clip_bounds() {
        let root = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Hello")
            .font_size(16.0)
            .text_overflow(TextOverflow::Wrap { max_lines: None });
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        assert!(items[0].clip_bounds.is_none());
    }

    #[test]
    fn text_overflow_clip_has_clip_bounds() {
        let root = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Hello")
            .font_size(16.0)
            .text_overflow(TextOverflow::Clip);
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        assert!(items[0].clip_bounds.is_some());
        let clip = items[0].clip_bounds.unwrap();
        // Clip bounds = content area (no padding)
        assert!((clip[2] - 200.0).abs() < 0.1); // width
        assert!((clip[3] - 50.0).abs() < 0.1); // height
    }

    #[test]
    fn text_overflow_ellipsis_has_clip_bounds() {
        let root = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Hello")
            .font_size(16.0)
            .text_overflow(TextOverflow::Ellipsis);
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        assert!(items[0].clip_bounds.is_some());
    }

    // === Text color ===

    #[test]
    fn text_color_explicit() {
        let root = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Hi")
            .font_size(16.0)
            .text_color(Color::RED);
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        assert!((items[0].color[0] - Color::RED.r).abs() < 0.001);
    }

    #[test]
    fn text_color_defaults_to_black() {
        let root = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Hi")
            .font_size(16.0);
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // BLACK = r:0, g:0, b:0, a:1
        assert!((items[0].color[0] - 0.0).abs() < 0.001);
        assert!((items[0].color[1] - 0.0).abs() < 0.001);
        assert!((items[0].color[2] - 0.0).abs() < 0.001);
        assert!((items[0].color[3] - 1.0).abs() < 0.001);
    }

    #[test]
    fn text_color_inherited_from_parent_style() {
        let child = View::new()
            .style(Style::new().width(100.0).height(30.0))
            .text("Hi")
            .font_size(14.0);
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .text_color(Color::GREEN),
            )
            .child(child);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        assert!((items[0].color[1] - Color::GREEN.g).abs() < 0.001);
    }

    #[test]
    fn text_color_explicit_overrides_inherited() {
        let child = View::new()
            .style(Style::new().width(100.0).height(30.0))
            .text("Hi")
            .font_size(14.0)
            .text_color(Color::BLUE);
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .text_color(Color::RED),
            )
            .child(child);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // Child's explicit BLUE should win over parent's RED
        assert!((items[0].color[2] - Color::BLUE.b).abs() < 0.001);
    }

    // === Padding affects content area ===

    #[test]
    fn padding_offsets_text_position() {
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .padding(Space::Px(20.0)),
            )
            .text("Hi")
            .font_size(16.0)
            .text_valign(TextValign::Top);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // With 20px padding on all sides, content starts at (20, 20)
        assert!((items[0].x - 20.0).abs() < 0.1);
        assert!((items[0].y - 20.0).abs() < 0.1);
    }

    #[test]
    fn padding_reduces_content_width_for_center_alignment() {
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(50.0)
                    .padding(Space::Px(20.0)),
            )
            .text("Hi")
            .font_size(16.0)
            .text_align(TextAlign::Center);
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // Content width = 200 - 40 = 160
        // text_width = 2 * 16 * 0.6 = 19.2
        // x = 20 + (160 - 19.2) / 2 = 20 + 70.4 = 90.4
        let expected = 20.0 + (160.0 - 19.2) / 2.0;
        assert!((items[0].x - expected).abs() < 0.1);
    }

    // === Clipped text generation ===

    #[test]
    fn clipped_text_no_overflow_hidden() {
        let root = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Hello")
            .font_size(16.0)
            .text_overflow(TextOverflow::Wrap { max_lines: None });
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = generate_clipped_positioned_text(&tree, None, 1.0);
        assert_eq!(items.len(), 1);
        // No overflow hidden parent → no inherited clip
        assert!(items[0].clip_bounds.is_none());
    }

    #[test]
    fn clipped_text_with_overflow_hidden_parent() {
        let child = View::new()
            .style(Style::new().width(100.0).height(30.0))
            .text("Hello")
            .font_size(14.0)
            .text_overflow(TextOverflow::Wrap { max_lines: None });
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .overflow(Overflow::Hidden),
            )
            .child(child);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = generate_clipped_positioned_text(&tree, None, 1.0);
        assert_eq!(items.len(), 1);
        // Overflow::Hidden on parent → clip bounds set
        assert!(items[0].clip_bounds.is_some());
        let clip = items[0].clip_bounds.unwrap();
        assert!((clip[2] - 200.0).abs() < 0.1); // parent width
        assert!((clip[3] - 100.0).abs() < 0.1); // parent height
    }

    /// A single-line run under a clipping parent keeps its own box: the two
    /// clips intersect, and the one straddling the parent's edge is cut by
    /// both.
    #[test]
    fn clipped_single_line_text_intersects_its_box_with_the_parent_clip() {
        let label = |x: f32| {
            View::new()
                .style(
                    Style::new()
                        .position(crate::api::Position::Absolute)
                        .left(x)
                        .top(10.0)
                        .width(100.0)
                        .height(30.0),
                )
                .text("Hello")
                .font_size(14.0)
                .text_overflow(TextOverflow::Clip)
        };
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .overflow(Overflow::Hidden),
            )
            .child(label(20.0))
            .child(label(150.0));
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = generate_clipped_positioned_text(&tree, None, 1.0);
        let clips: Vec<_> = items.iter().map(|t| t.clip_bounds).collect();
        assert_eq!(
            clips,
            [
                Some([20.0, 10.0, 100.0, 30.0]),
                Some([150.0, 10.0, 50.0, 30.0]),
            ]
        );
    }

    /// An empty field's edit node is a zero-width box on the clip's edge;
    /// its caret still paints, so the node is not culled as invisible.
    #[test]
    fn empty_edit_text_on_the_clip_edge_is_not_culled() {
        let caret = crate::api::text_content::CaretInfo {
            byte_offset: 0,
            color: Color::BLACK,
            width: 2.0,
            corner_radius: 1.0,
            height_padding: 2.0,
        };
        let field = View::new().text("").font_size(14.0).text_edit_info(Some(
            crate::api::text_content::TextEditInfo {
                caret: Some(caret),
                selection: None,
            },
        ));
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .overflow(Overflow::Hidden),
            )
            .child(field);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = generate_clipped_positioned_text(&tree, None, 1.0);
        assert_eq!(items.len(), 1);
        assert!(items[0].edit_info.is_some());
        assert_eq!(items[0].x, 0.0);
    }

    // === Hover style text color override ===

    #[test]
    fn hover_style_text_color_override() {
        use super::super::interaction_state::InteractionContext;

        let child = View::new()
            .key("btn")
            .style(
                Style::new()
                    .width(100.0)
                    .height(40.0)
                    .background(Color::BLUE),
            )
            .hover_style(StyleOverride::new().text_color(Color::RED))
            .text("Click")
            .font_size(14.0);
        let root = View::new()
            .style(Style::new().width(200.0).height(100.0))
            .child(child);
        let tree = make_tree_with_text(root, 200.0, 100.0);

        let mut ctx = InteractionContext::new();
        ctx.init_animations_from_tree(&tree, crate::api::Transition::default());
        ctx.set_hovered(Some("btn"));
        // Advance animations so hover spring reaches ~1.0
        for _ in 0..60 {
            ctx.update_animations(1.0 / 60.0);
        }

        let items = generate_positioned_text(&tree, Some(&ctx), true);
        assert_eq!(items.len(), 1);
        // Hovered text color should be close to RED
        assert!(
            items[0].color[0] > 0.5,
            "red channel should be high when hovered"
        );
    }

    // === Parent and child both have text ===

    #[test]
    fn parent_and_child_both_have_text() {
        let child = View::new()
            .style(Style::new().width(80.0).height(30.0))
            .text("child")
            .font_size(14.0);
        let root = View::new()
            .style(Style::new().width(200.0).height(100.0))
            .text("parent")
            .font_size(16.0)
            .child(child);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 2);
    }

    // === Overflow mode preserved in output ===

    #[test]
    fn overflow_mode_preserved_in_positioned_text() {
        let root = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Hello")
            .font_size(16.0)
            .text_overflow(TextOverflow::Ellipsis);
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        assert!(matches!(items[0].overflow, TextOverflow::Ellipsis));
    }

    /// A run an ellipsis cuts is shaped to its box, so wherever it is aligned
    /// it starts at the box: aligned by its full 60 px in a 20 px box, a
    /// centered run would start 20 px left of the box and be clipped away.
    #[test]
    fn an_ellipsized_run_starts_at_its_box_however_it_is_aligned() {
        let label = |width: f32, align: TextAlign, overflow: TextOverflow| {
            View::new()
                .style(
                    Style::new()
                        .width(width)
                        .height(20.0)
                        .padding(Space::Px(4.0)),
                )
                .text("abcdefghij")
                .font_size(10.0)
                .text_align(align)
                .text_overflow(overflow)
        };
        let starts = |view: View| {
            let mut tree = make_tree_with_text(view, 400.0, 100.0);
            let state = InteractionContext::new();
            let x = |items: Vec<PositionedText>| items.iter().map(|t| t.x).collect::<Vec<_>>();
            [
                x(generate_positioned_text(&tree, None, true)),
                x(generate_clipped_positioned_text(&tree, None, 0.0)),
                x(tree.generate_clipped_scene(&state, 0.0).text),
            ]
        };
        for overflow in [TextOverflow::Ellipsis, TextOverflow::MiddleEllipsis] {
            for align in [TextAlign::Start, TextAlign::Center, TextAlign::End] {
                assert_eq!(
                    starts(label(28.0, align, overflow)),
                    [[4.0], [4.0], [4.0]],
                    "{align:?} {overflow:?}"
                );
            }
        }
        // A run with room keeps its alignment.
        assert_eq!(
            starts(label(200.0, TextAlign::Center, TextOverflow::Ellipsis)),
            [[70.0], [70.0], [70.0]]
        );
    }

    // === Style translation applied to text position ===

    #[test]
    fn translation_offsets_text_position() {
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(50.0)
                    .translation(30.0, 20.0),
            )
            .text("Hi")
            .font_size(16.0)
            .text_valign(TextValign::Top);
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // Translation should offset text by (30, 20) from the layout position
        assert!(
            (items[0].x - 30.0).abs() < 0.1,
            "x={}, expected 30.0",
            items[0].x
        );
        assert!(
            (items[0].y - 20.0).abs() < 0.1,
            "y={}, expected 20.0",
            items[0].y
        );
    }

    #[test]
    fn translation_cascades_to_child_text() {
        let child = View::new()
            .style(Style::new().width(100.0).height(30.0))
            .text("child")
            .font_size(14.0)
            .text_valign(TextValign::Top);
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .translation(50.0, 40.0),
            )
            .child(child);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // Child text should be offset by parent's translation
        assert!(
            (items[0].x - 50.0).abs() < 0.1,
            "x={}, expected 50.0",
            items[0].x
        );
        assert!(
            (items[0].y - 40.0).abs() < 0.1,
            "y={}, expected 40.0",
            items[0].y
        );
    }

    #[test]
    fn translation_accumulates_parent_and_child() {
        let child = View::new()
            .style(
                Style::new()
                    .width(100.0)
                    .height(30.0)
                    .translation(10.0, 5.0),
            )
            .text("nested")
            .font_size(14.0)
            .text_valign(TextValign::Top);
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .translation(20.0, 15.0),
            )
            .child(child);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // Parent translation (20, 15) cascades to child, plus child's own (10, 5)
        assert!(
            (items[0].x - 30.0).abs() < 0.1,
            "x={}, expected 30.0",
            items[0].x
        );
        assert!(
            (items[0].y - 20.0).abs() < 0.1,
            "y={}, expected 20.0",
            items[0].y
        );
    }

    #[test]
    fn translation_with_padding_and_alignment() {
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .padding(Space::Px(10.0))
                    .translation(25.0, 15.0),
            )
            .text("Hi")
            .font_size(16.0)
            .text_valign(TextValign::Top);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        // content_x = 0 + 10 (padding), then translation adds 25 → 35
        // content_y = 0 + 10 (padding), then translation adds 15 → 25
        assert!(
            (items[0].x - 35.0).abs() < 0.1,
            "x={}, expected 35.0",
            items[0].x
        );
        assert!(
            (items[0].y - 25.0).abs() < 0.1,
            "y={}, expected 25.0",
            items[0].y
        );
    }

    #[test]
    fn translation_offsets_clip_bounds() {
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(50.0)
                    .translation(30.0, 20.0),
            )
            .text("Hello")
            .font_size(16.0)
            .text_overflow(TextOverflow::Clip);
        let tree = make_tree_with_text(root, 200.0, 50.0);
        let items = generate_positioned_text(&tree, None, true);
        assert_eq!(items.len(), 1);
        let clip = items[0].clip_bounds.expect("should have clip bounds");
        // Clip bounds should be offset by translation
        assert!(
            (clip[0] - 30.0).abs() < 0.1,
            "clip_x={}, expected 30.0",
            clip[0]
        );
        assert!(
            (clip[1] - 20.0).abs() < 0.1,
            "clip_y={}, expected 20.0",
            clip[1]
        );
    }

    #[test]
    fn zero_translation_matches_no_translation() {
        let without = View::new()
            .style(Style::new().width(200.0).height(50.0))
            .text("Hello")
            .font_size(16.0);
        let with_zero = View::new()
            .style(Style::new().width(200.0).height(50.0).translation(0.0, 0.0))
            .text("Hello")
            .font_size(16.0);
        let tree_without = make_tree_with_text(without, 200.0, 50.0);
        let tree_with = make_tree_with_text(with_zero, 200.0, 50.0);
        let items_without = generate_positioned_text(&tree_without, None, true);
        let items_with = generate_positioned_text(&tree_with, None, true);
        assert!((items_without[0].x - items_with[0].x).abs() < 0.001);
        assert!((items_without[0].y - items_with[0].y).abs() < 0.001);
    }

    // === Clipped text with translation ===

    #[test]
    fn clipped_text_translation_cascades_to_child() {
        let child = View::new()
            .style(Style::new().width(100.0).height(30.0))
            .text("Hello")
            .font_size(14.0)
            .text_valign(TextValign::Top)
            .text_overflow(TextOverflow::Wrap { max_lines: None });
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .translation(40.0, 30.0),
            )
            .child(child);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = generate_clipped_positioned_text(&tree, None, 1.0);
        assert_eq!(items.len(), 1);
        // Child text should be offset by parent's translation
        assert!(
            (items[0].x - 40.0).abs() < 0.1,
            "x={}, expected 40.0",
            items[0].x
        );
        assert!(
            (items[0].y - 30.0).abs() < 0.1,
            "y={}, expected 30.0",
            items[0].y
        );
    }

    #[test]
    fn clipped_text_translation_with_overflow_hidden() {
        let child = View::new()
            .style(Style::new().width(100.0).height(30.0))
            .text("Hello")
            .font_size(14.0)
            .text_overflow(TextOverflow::Wrap { max_lines: None });
        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .overflow(Overflow::Hidden)
                    .translation(50.0, 25.0),
            )
            .child(child);
        let tree = make_tree_with_text(root, 200.0, 100.0);
        let items = generate_clipped_positioned_text(&tree, None, 1.0);
        assert_eq!(items.len(), 1);
        // Clip bounds should include translation offset
        let clip = items[0]
            .clip_bounds
            .expect("should have clip bounds from Overflow::Hidden");
        assert!(
            (clip[0] - 50.0).abs() < 0.1,
            "clip_x={}, expected 50.0",
            clip[0]
        );
        assert!(
            (clip[1] - 25.0).abs() < 0.1,
            "clip_y={}, expected 25.0",
            clip[1]
        );
    }

    // === Subtree scale ===

    #[test]
    fn subtree_scale_keeps_font_size_and_sets_text_scale() {
        let child = View::new()
            .style(Style::new().width(100.0).height(50.0))
            .text("Hello")
            .font_size(16.0);
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0).subtree_scale(2.0))
            .child(child);
        let tree = make_tree_with_text(root, 400.0, 300.0);
        let items = generate_positioned_text(&tree, None, false);
        assert_eq!(items.len(), 1);
        // font_size stays at base (16.0) — glyph atlas stability
        assert!(
            (items[0].font_size - 16.0).abs() < 0.01,
            "font_size={}, expected 16.0",
            items[0].font_size
        );
        // text_scale carries the subtree scale for GPU-level glyph scaling
        assert!(
            (items[0].text_scale - 2.0).abs() < 0.01,
            "text_scale={}, expected 2.0",
            items[0].text_scale
        );
    }

    #[test]
    fn subtree_scale_scales_text_position() {
        let child = View::new()
            .style(Style::new().width(100.0).height(50.0))
            .text("Hi")
            .font_size(16.0)
            .text_valign(TextValign::Top);
        let root = View::new()
            .style(
                Style::new()
                    .width(400.0)
                    .height(300.0)
                    .padding(Space::Px(10.0))
                    .subtree_scale(2.0),
            )
            .child(child);
        let tree = make_tree_with_text(root, 400.0, 300.0);
        let items = generate_positioned_text(&tree, None, false);
        assert_eq!(items.len(), 1);
        // Child at layout offset (10,10) under scale(2.0) → text position offset (20,20)
        assert!(
            (items[0].x - 20.0).abs() < 0.1,
            "x={}, expected 20.0",
            items[0].x
        );
        assert!(
            (items[0].y - 20.0).abs() < 0.1,
            "y={}, expected 20.0",
            items[0].y
        );
    }

    #[test]
    fn subtree_scale_width_stays_at_base_for_wrapping() {
        // Width must stay at base (not scaled by accumulated_scale) so cosmic-text
        // wrapping matches font_size. Compare with and without subtree_scale.
        let make_child = || {
            View::new()
                .style(Style::new().width(200.0).height(50.0))
                .text("Hello World")
                .font_size(16.0)
        };

        // Without scale
        let root_no_scale = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(make_child());
        let tree1 = make_tree_with_text(root_no_scale, 400.0, 300.0);
        let items1 = generate_positioned_text(&tree1, None, false);

        // With scale 3x
        let root_scaled = View::new()
            .style(Style::new().width(400.0).height(300.0).subtree_scale(3.0))
            .child(make_child());
        let tree2 = make_tree_with_text(root_scaled, 400.0, 300.0);
        let items2 = generate_positioned_text(&tree2, None, false);

        assert_eq!(items1.len(), 1);
        assert_eq!(items2.len(), 1);

        // Width should be identical — subtree_scale doesn't affect shaping dimensions
        assert!(
            (items1[0].width - items2[0].width).abs() < 0.01,
            "no_scale width={}, scaled width={} — should match",
            items1[0].width,
            items2[0].width
        );
        // Font size should also match
        assert!(
            (items1[0].font_size - items2[0].font_size).abs() < 0.01,
            "font sizes should match"
        );
    }

    #[test]
    fn subtree_scale_text_scale_one_at_no_zoom() {
        let child = View::new()
            .style(Style::new().width(100.0).height(50.0))
            .text("Hello")
            .font_size(16.0);
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(child);
        let tree = make_tree_with_text(root, 400.0, 300.0);
        let items = generate_positioned_text(&tree, None, false);
        assert_eq!(items.len(), 1);
        assert!(
            (items[0].text_scale - 1.0).abs() < 0.001,
            "text_scale={}, expected 1.0 with no subtree_scale",
            items[0].text_scale
        );
    }

    // === Scroll container key propagation ===

    #[test]
    fn text_inside_scroll_container_gets_scroll_key() {
        let child = View::new()
            .style(Style::new().width(100.0).height(30.0))
            .text("Scrolled")
            .font_size(14.0)
            .text_overflow(TextOverflow::Wrap { max_lines: None });
        let scroller = View::new()
            .key("scroller")
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .column()
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true),
            )
            .child(child);
        let root = View::new()
            .style(Style::new().width(400.0).height(400.0))
            .child(scroller);
        let tree = make_tree_with_text(root, 400.0, 400.0);
        let items = generate_clipped_positioned_text(&tree, None, 1.0);
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0].scroll_container_key.as_deref(),
            Some("scroller"),
            "text inside Overflow::Scroll should have scroll_container_key"
        );
    }

    #[test]
    fn text_outside_scroll_container_has_no_scroll_key() {
        let header = View::new()
            .style(Style::new().width(200.0).height(30.0))
            .text("Header")
            .font_size(14.0)
            .text_overflow(TextOverflow::Wrap { max_lines: None });
        let scrolled = View::new()
            .style(Style::new().width(100.0).height(30.0))
            .text("Scrolled")
            .font_size(14.0)
            .text_overflow(TextOverflow::Wrap { max_lines: None });
        let scroller = View::new()
            .key("scroller")
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .column()
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true),
            )
            .child(scrolled);
        let root = View::new()
            .style(Style::new().width(400.0).height(400.0).column())
            .child(header)
            .child(scroller);
        let tree = make_tree_with_text(root, 400.0, 400.0);
        let items = generate_clipped_positioned_text(&tree, None, 1.0);
        assert_eq!(items.len(), 2);
        let header_text = items.iter().find(|t| t.text == "Header").unwrap();
        let scrolled_text = items.iter().find(|t| t.text == "Scrolled").unwrap();
        assert_eq!(
            header_text.scroll_container_key, None,
            "text outside scroll container should have no scroll_container_key"
        );
        assert_eq!(
            scrolled_text.scroll_container_key.as_deref(),
            Some("scroller"),
        );
    }

    #[test]
    fn overflow_scroll_clips_text() {
        // Overflow::Scroll should produce clip bounds, just like Hidden
        let child = View::new()
            .style(Style::new().width(100.0).height(30.0))
            .text("Clipped")
            .font_size(14.0)
            .text_overflow(TextOverflow::Wrap { max_lines: None });
        let container = View::new()
            .key("clipper")
            .style(
                Style::new()
                    .width(200.0)
                    .height(80.0)
                    .overflow(Overflow::Scroll),
            )
            .child(child);
        let root = View::new()
            .style(Style::new().width(400.0).height(400.0))
            .child(container);
        let tree = make_tree_with_text(root, 400.0, 400.0);
        let items = generate_clipped_positioned_text(&tree, None, 1.0);
        assert_eq!(items.len(), 1);
        assert!(
            items[0].clip_bounds.is_some(),
            "Overflow::Scroll should clip text like Overflow::Hidden"
        );
        let clip = items[0].clip_bounds.unwrap();
        assert!(
            (clip[2] - 200.0).abs() < 0.1,
            "clip width should match container"
        );
        assert!(
            (clip[3] - 80.0).abs() < 0.1,
            "clip height should match container"
        );
    }

    #[test]
    fn nested_scroll_containers_use_innermost_key() {
        let text_child = View::new()
            .style(Style::new().width(80.0).height(20.0))
            .text("Deep")
            .font_size(12.0)
            .text_overflow(TextOverflow::Wrap { max_lines: None });
        let inner = View::new()
            .key("inner-scroll")
            .style(
                Style::new()
                    .width(150.0)
                    .height(60.0)
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true),
            )
            .child(text_child);
        let outer = View::new()
            .key("outer-scroll")
            .style(
                Style::new()
                    .width(300.0)
                    .height(200.0)
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true),
            )
            .child(inner);
        let root = View::new()
            .style(Style::new().width(400.0).height(400.0))
            .child(outer);
        let tree = make_tree_with_text(root, 400.0, 400.0);
        let items = generate_clipped_positioned_text(&tree, None, 1.0);
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0].scroll_container_key.as_deref(),
            Some("inner-scroll"),
            "text should use innermost scroll container key"
        );
    }

    #[test]
    fn nested_scroll_container_gets_own_scroll_key() {
        // With universal auto-keying, every scroll container has a key and
        // becomes a proper scroll container. Text inside a nested scroll
        // container gets the inner container's key, not the outer one.
        let text_child = View::new()
            .style(Style::new().width(80.0).height(20.0))
            .text("Inherited")
            .font_size(12.0)
            .text_overflow(TextOverflow::Wrap { max_lines: None });
        let inner_scroll = View::new()
            .style(
                Style::new()
                    .width(150.0)
                    .height(60.0)
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true),
            )
            .child(text_child);
        let outer = View::new()
            .key("parent-scroll")
            .style(
                Style::new()
                    .width(300.0)
                    .height(200.0)
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true),
            )
            .child(inner_scroll);
        let root = View::new()
            .style(Style::new().width(400.0).height(400.0))
            .child(outer);
        let tree = make_tree_with_text(root, 400.0, 400.0);
        let items = generate_clipped_positioned_text(&tree, None, 1.0);
        assert_eq!(items.len(), 1);
        // Inner scroll container gets auto-key "__0/0" (path: root→outer→inner)
        // and text is assigned to that container, not the outer one.
        let scroll_key = items[0].scroll_container_key.as_deref().unwrap();
        assert!(
            scroll_key.starts_with("__"),
            "nested scroll container should have auto-key, got: {scroll_key}"
        );
    }
}

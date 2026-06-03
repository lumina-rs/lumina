//! Quad generation functions for ViewTree.
//!
//! This module contains free functions for generating quads from a ViewTree,
//! extracted from view_tree.rs for maintainability. All functions take
//! `&ViewTree` as a parameter and the public API remains on ViewTree itself.

#![allow(clippy::too_many_arguments)]
#![allow(clippy::type_complexity)]

use crate::api::{ContinuousAnimation, ForeignTextureId, Quad, Shape, Style, View};

use super::interaction_state::InteractionContext;
use super::types::{
    AlphaMaskRegion, ClipRegion, ClippedQuadGroup, Rect, TraversalContext, TraversalPosition,
};
use super::view_tree::ViewTree;

// ==========================================================================
// Deferred Shape Resolution
// ==========================================================================

/// Resolves any deferred shape on a style using the view's layout dimensions.
///
/// If the style has a [`DeferredShape`], it is resolved to a concrete [`Shape`]
/// and set as the style's shape. The deferred_shape field is then cleared.
#[inline]
pub(super) fn resolve_deferred_shape(style: &mut Style, width: f32, height: f32) {
    if let Some(deferred) = style.deferred_shape.take() {
        style.shape = deferred.resolve(width, height);
    }
}

// ==========================================================================
// Continuous Animation
// ==========================================================================

/// Applies a [`ContinuousAnimation`] to a style using the current frame time.
///
/// Called during quad generation, after `compute_effective_style` and before
/// the quad is emitted. Modifies the style in-place.
#[inline]
pub(super) fn apply_continuous_animation(
    style: &mut Style,
    animation: &ContinuousAnimation,
    time: f32,
) {
    match *animation {
        ContinuousAnimation::Rotate(rps) => {
            style.rotation += rps * std::f32::consts::TAU * time;
        }
        ContinuousAnimation::Pulse {
            frequency,
            min,
            max,
        } => {
            let t = (std::f32::consts::TAU * frequency * time).sin() * 0.5 + 0.5;
            let opacity = min + (max - min) * t;
            style.background.a *= opacity;
        }
        ContinuousAnimation::Breathe {
            frequency,
            min,
            max,
        } => {
            let t = (std::f32::consts::TAU * frequency * time).sin() * 0.5 + 0.5;
            let scale = min + (max - min) * t;
            style.scale_3d[0] *= scale;
            style.scale_3d[1] *= scale;
        }
    }
}

// ==========================================================================
// Foreign Texture Viewport Collection
// ==========================================================================

/// Screen-space metadata for a View with a foreign texture.
///
/// Collected during layout traversal so the renderer can automatically
/// set destination rects for foreign texture compositing.
#[derive(Debug, Clone)]
pub struct ForeignViewport {
    /// The foreign texture to composite.
    pub id: ForeignTextureId,
    /// Destination rectangle [x, y, width, height] in logical pixels.
    pub dest_rect: [f32; 4],
    /// Compositing opacity (accumulated from ancestors).
    pub opacity: f32,
    /// Z-index for layering.
    pub z_index: f32,
}

/// Collects screen-space viewports for all views with `foreign_texture_id` set.
///
/// Traverses the view tree using the computed layout positions. Returns
/// one [`ForeignViewport`] per view that has a foreign texture associated.
pub fn collect_foreign_viewports(tree: &ViewTree) -> Vec<ForeignViewport> {
    let mut viewports = Vec::new();
    if tree.has_root_node() {
        collect_foreign_viewports_recursive(
            tree,
            tree.root(),
            TraversalPosition {
                parent_x: 0.0,
                parent_y: 0.0,
                parent_z: 0.0,
                accumulated_scale: 1.0,
            },
            1.0,
            &mut viewports,
        );
    }
    viewports
}

fn collect_foreign_viewports_recursive(
    tree: &ViewTree,
    view: &View,
    pos: TraversalPosition,
    parent_opacity: f32,
    viewports: &mut Vec<ForeignViewport>,
) {
    let TraversalPosition {
        parent_x,
        parent_y,
        parent_z,
        accumulated_scale,
    } = pos;
    let Some(node) = tree.get_node_for_view(view.id()) else {
        return;
    };

    let Ok(layout) = tree.get_layout(node) else {
        return;
    };

    let x = parent_x + layout.location.x * accumulated_scale;
    let y = parent_y + layout.location.y * accumulated_scale;
    let width = layout.size.width * accumulated_scale;
    let height = layout.size.height * accumulated_scale;

    let effective_z = parent_z + view.style.z_index;

    // Apply render transform if present
    let (tx, ty, tw, th, opacity) = if let Some(transform) = tree.render_transform() {
        let bounds = tree
            .cached_root_bounds()
            .unwrap_or(Rect::new(0.0, 0.0, width, height));
        let (sx, sy) = transform.apply_scale(x, y, &bounds);
        (
            sx,
            sy,
            width * transform.scale,
            height * transform.scale,
            parent_opacity * transform.opacity,
        )
    } else {
        (x, y, width, height, parent_opacity)
    };

    if let Some(foreign_id) = view.foreign_texture_id {
        viewports.push(ForeignViewport {
            id: foreign_id,
            dest_rect: [tx, ty, tw, th],
            opacity,
            z_index: effective_z,
        });
    }

    // Apply scroll offset for children (scaled by accumulated_scale)
    let child_scale = accumulated_scale * view.style.subtree_scale;
    let (child_x, child_y) = tree
        .get_scroll_offset_current(view.id())
        .map(|(scroll_x, scroll_y)| {
            (
                x + scroll_x * accumulated_scale,
                y + scroll_y * accumulated_scale,
            )
        })
        .unwrap_or((x, y));

    for child in &view.children {
        collect_foreign_viewports_recursive(
            tree,
            child,
            TraversalPosition {
                parent_x: child_x,
                parent_y: child_y,
                parent_z: effective_z,
                accumulated_scale: child_scale,
            },
            opacity,
            viewports,
        );
    }
}

// ==========================================================================
// Quad Generation
// ==========================================================================

/// Generates Quads for rendering the view tree.
///
/// Returns a vector of Quads positioned according to the computed layout.
pub fn generate_quads(tree: &ViewTree, apply_transform: bool) -> Vec<Quad> {
    let _span = tracing::trace_span!("ViewTree::generate_quads").entered();
    let mut quads_with_z: Vec<(f32, Quad)> = Vec::new();
    if tree.has_root_node() {
        generate_quads_recursive(
            tree,
            tree.root(),
            TraversalPosition {
                parent_x: 0.0,
                parent_y: 0.0,
                parent_z: 0.0,
                accumulated_scale: 1.0,
            },
            &mut quads_with_z,
            apply_transform,
        );
    }
    // Sort by z_index using stable sort to maintain tree order for equal z values
    quads_with_z.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    // Strip z_index and return just the quads
    quads_with_z.into_iter().map(|(_, quad)| quad).collect()
}

/// Recursively generates quads for a view and its children.
///
/// The `parent_z` parameter accumulates z-indices from ancestor views,
/// ensuring children of high-z containers render above lower layers.
fn generate_quads_recursive(
    tree: &ViewTree,
    view: &View,
    pos: TraversalPosition,
    quads: &mut Vec<(f32, Quad)>,
    apply_transform: bool,
) {
    let TraversalPosition {
        parent_x,
        parent_y,
        parent_z,
        accumulated_scale,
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
    let base_width = layout.size.width * accumulated_scale;
    let base_height = layout.size.height * accumulated_scale;

    // Apply render transform if present AND requested
    let (x, y, width, height, opacity_mult, scale) = if apply_transform {
        if let Some(transform) = tree.render_transform() {
            let bounds =
                tree.cached_root_bounds()
                    .unwrap_or(Rect::new(0.0, 0.0, base_width, base_height));
            let (tx, ty) = transform.apply_scale(base_x, base_y, &bounds);
            (
                tx,
                ty,
                base_width * transform.scale,
                base_height * transform.scale,
                transform.opacity,
                transform.scale,
            )
        } else {
            (base_x, base_y, base_width, base_height, 1.0, 1.0)
        }
    } else {
        (base_x, base_y, base_width, base_height, 1.0, 1.0)
    };

    let style = &view.style;

    // Combined scale for dimensional properties (corner radii, outline, borders)
    let combined_scale = scale * accumulated_scale;

    // Effective z is this view's z_index plus all ancestors' z_indices
    let effective_z = parent_z + style.z_index;

    // Generate outline quad FIRST (renders behind the main element)
    generate_outline_quad(
        style,
        x,
        y,
        width,
        height,
        effective_z,
        opacity_mult,
        combined_scale,
        quads,
    );

    // Only generate a quad if the view has visible content
    let has_visible_border = style.has_visible_border();
    if style.background.a > 0.0
        || has_visible_border
        || style.material_id > 0
        || style.inline_material.is_some()
        || style.gradient_enabled
    {
        let mut quad_style = style.clone();
        // Resolve deferred shape now that layout dimensions are known
        resolve_deferred_shape(&mut quad_style, width, height);
        // Apply opacity transform to per-edge border colors
        quad_style.background.a *= opacity_mult;
        apply_opacity_to_borders(&mut quad_style, opacity_mult);
        // Scale corner radii by combined scale (render transform + subtree scale)
        for radius in &mut quad_style.corner_radii {
            *radius *= combined_scale;
        }

        quads.push((
            effective_z,
            Quad {
                position: [x, y, effective_z],
                size: [width, height],
                style: quad_style,
                render_layer: Default::default(),
            },
        ));
    }

    // Generate per-edge border quads for non-uniform borders
    for quad in per_edge_border_quads(
        style,
        x,
        y,
        width,
        height,
        effective_z,
        opacity_mult,
        accumulated_scale,
    ) {
        let z = effective_z + 0.0005;
        quads.push((z, quad));
    }

    // Apply scroll offset to children's coordinates (if this view is a scroll container)
    // Non-animated: use current offset directly (scaled by accumulated_scale)
    let child_scale = accumulated_scale * style.subtree_scale;
    let (child_x, child_y) = tree
        .get_scroll_offset_current(view.id())
        .map(|(scroll_x, scroll_y)| {
            (
                base_x + scroll_x * accumulated_scale,
                base_y + scroll_y * accumulated_scale,
            )
        })
        .unwrap_or((base_x, base_y));

    // Recurse into children with accumulated z (using base coordinates for layout)
    for child in &view.children {
        generate_quads_recursive(
            tree,
            child,
            TraversalPosition {
                parent_x: child_x,
                parent_y: child_y,
                parent_z: effective_z,
                accumulated_scale: child_scale,
            },
            quads,
            apply_transform,
        );
    }
}

/// Generates an outline quad if the style has an outline.
#[allow(clippy::too_many_arguments)]
fn generate_outline_quad(
    style: &Style,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    effective_z: f32,
    opacity_mult: f32,
    scale: f32,
    quads: &mut Vec<(f32, Quad)>,
) {
    if style.outline_width > 0.0 && style.outline_color.a > 0.0 {
        let scaled_outline_width = style.outline_width * scale;
        let scaled_outline_offset = style.outline_offset * scale;
        let total_offset = scaled_outline_offset + scaled_outline_width / 2.0;
        let outline_radii = [
            (style.corner_radii[0] * scale + total_offset).max(0.0),
            (style.corner_radii[1] * scale + total_offset).max(0.0),
            (style.corner_radii[2] * scale + total_offset).max(0.0),
            (style.corner_radii[3] * scale + total_offset).max(0.0),
        ];
        // Outline renders slightly in front to avoid being covered by parent backgrounds.
        let outline_z = effective_z + 0.001;

        let mut outline_color = style.outline_color;
        outline_color.a *= opacity_mult;

        quads.push((
            outline_z,
            Quad {
                position: [x - total_offset, y - total_offset, outline_z],
                size: [width + total_offset * 2.0, height + total_offset * 2.0],
                style: Style::new()
                    .border(scaled_outline_width, outline_color)
                    .corner_radii(outline_radii),
                render_layer: Default::default(),
            },
        ));
    }
}

// ==========================================================================
// Clipped Quad Generation
// ==========================================================================

/// Generates Quads grouped by clip rect for scissor clipping.
pub fn generate_clipped_quads(tree: &ViewTree) -> Vec<ClippedQuadGroup> {
    let _span = tracing::trace_span!("ViewTree::generate_clipped_quads").entered();
    let mut quads_with_z: Vec<(
        f32,
        Option<[f32; 4]>,
        Vec<ClipRegion>,
        Option<AlphaMaskRegion>,
        Quad,
    )> = Vec::new();

    if tree.has_root_node() {
        generate_clipped_quads_recursive(
            tree,
            tree.root(),
            TraversalPosition {
                parent_x: 0.0,
                parent_y: 0.0,
                parent_z: 0.0,
                accumulated_scale: 1.0,
            },
            None,
            &[],
            None,
            &mut quads_with_z,
        );
    }

    // Sort by z_index (stable sort maintains tree order for equal z values)
    quads_with_z.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

    // Group by clip_rect + clip_shapes + alpha_mask (maintaining z-sorted order within each group)
    let mut groups: Vec<ClippedQuadGroup> = Vec::new();
    for (_, clip_rect, clip_shapes, alpha_mask, quad) in quads_with_z {
        add_quad_to_group(&mut groups, clip_rect, clip_shapes, alpha_mask, quad);
    }

    // Merge groups with the same clip state
    merge_clip_groups(groups)
}

/// Recursively generates quads with clip rect, clip shape, and alpha mask tracking.
fn generate_clipped_quads_recursive(
    tree: &ViewTree,
    view: &View,
    pos: TraversalPosition,
    current_clip: Option<[f32; 4]>,
    current_clip_shapes: &[ClipRegion],
    current_alpha_mask: Option<&AlphaMaskRegion>,
    quads: &mut Vec<(
        f32,
        Option<[f32; 4]>,
        Vec<ClipRegion>,
        Option<AlphaMaskRegion>,
        Quad,
    )>,
) {
    let TraversalPosition {
        parent_x,
        parent_y,
        parent_z,
        accumulated_scale,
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
    let base_width = layout.size.width * accumulated_scale;
    let base_height = layout.size.height * accumulated_scale;

    // Apply render transform if present
    let (x, y, width, height, opacity_mult) = if let Some(transform) = tree.render_transform() {
        let bounds =
            tree.cached_root_bounds()
                .unwrap_or(Rect::new(0.0, 0.0, base_width, base_height));
        let (tx, ty) = transform.apply_scale(base_x, base_y, &bounds);
        (
            tx,
            ty,
            base_width * transform.scale,
            base_height * transform.scale,
            transform.opacity,
        )
    } else {
        (base_x, base_y, base_width, base_height, 1.0)
    };

    let style = &view.style;
    let effective_z = parent_z + style.z_index;

    // Combined scale for dimensional properties
    let rt_scale = tree.render_transform().map(|t| t.scale).unwrap_or(1.0);
    let combined_scale = rt_scale * accumulated_scale;

    // Generate quad for this view if it has visible content
    let has_visible_border = style.has_visible_border();
    if style.background.a > 0.0
        || has_visible_border
        || style.material_id > 0
        || style.inline_material.is_some()
        || style.gradient_enabled
    {
        let mut quad_style = style.clone();
        // Resolve deferred shape now that layout dimensions are known
        resolve_deferred_shape(&mut quad_style, width, height);
        // Apply opacity transform
        quad_style.background.a *= opacity_mult;
        apply_opacity_to_borders(&mut quad_style, opacity_mult);
        // Scale corner radii by combined scale (render transform + subtree scale)
        for radius in &mut quad_style.corner_radii {
            *radius *= combined_scale;
        }

        let quad = Quad {
            position: [x, y, effective_z],
            size: [width, height],
            style: quad_style,
            render_layer: Default::default(),
        };

        quads.push((
            effective_z,
            current_clip,
            current_clip_shapes.to_vec(),
            current_alpha_mask.cloned(),
            quad,
        ));
    }

    // Generate per-edge border quads for non-uniform borders
    for quad in per_edge_border_quads(
        style,
        x,
        y,
        width,
        height,
        effective_z,
        opacity_mult,
        accumulated_scale,
    ) {
        let z = effective_z + 0.0005;
        quads.push((
            z,
            current_clip,
            current_clip_shapes.to_vec(),
            current_alpha_mask.cloned(),
            quad,
        ));
    }

    // Determine clip rect for children (in transformed space)
    let child_clip = if style.overflow.clips() {
        let view_bounds = [x, y, width, height];
        Some(intersect_clip_rects(current_clip, view_bounds))
    } else {
        current_clip
    };

    // Build clip shape stack for children.
    // Explicit clip_shape goes through stencil clipping (binary, hard-edge).
    // overflow:hidden + corner_radius auto-promotes to alpha mask (see below)
    // for antialiased rounded corners.
    let clip_shape_for_children = style.clip_shape;

    let child_clip_shapes: Vec<ClipRegion>;
    let child_clip_shapes_ref = if let Some(ref clip_shape) = clip_shape_for_children {
        let depth = (current_clip_shapes.len() as u8) + 1;
        let mut shapes = current_clip_shapes.to_vec();
        shapes.push(ClipRegion {
            shape: *clip_shape,
            bounds: [x, y, width, height],
            corner_radii: style.corner_radii,
            depth,
        });
        child_clip_shapes = shapes;
        child_clip_shapes.as_slice()
    } else {
        current_clip_shapes
    };

    // Build alpha mask for children (overrides any inherited mask).
    // Explicit alpha_mask takes priority. Otherwise, overflow:hidden + corner_radius
    // auto-promotes to alpha mask for antialiased rounded clipping (matching CSS
    // overflow:hidden + border-radius). Without this, rounded clips would go through
    // stencil which is binary (aliased edges).
    let child_alpha_mask_owned: Option<AlphaMaskRegion>;
    let child_alpha_mask = if let Some(ref mask_shape) = style.alpha_mask {
        child_alpha_mask_owned = Some(AlphaMaskRegion {
            shape: *mask_shape,
            bounds: [x, y, width, height],
            corner_radii: style.corner_radii,
            feather: style.alpha_mask_feather,
        });
        child_alpha_mask_owned.as_ref()
    } else if style.clip_shape.is_none()
        && style.overflow.clips()
        && style.corner_radii.iter().any(|&r| r > 0.0)
    {
        // Auto-promote overflow:hidden + corner_radius to alpha mask.
        // Feather 0.0 → shader clamps to 0.5px minimum for crisp AA.
        child_alpha_mask_owned = Some(AlphaMaskRegion {
            shape: Shape::RoundedRect,
            bounds: [x, y, width, height],
            corner_radii: style.corner_radii,
            feather: 0.0,
        });
        child_alpha_mask_owned.as_ref()
    } else {
        current_alpha_mask
    };

    // Apply scroll offset to children's coordinates (scaled by accumulated_scale)
    let child_scale = accumulated_scale * style.subtree_scale;
    let (child_x, child_y) = tree
        .get_scroll_offset_current(view.id())
        .map(|(scroll_x, scroll_y)| {
            (
                base_x + scroll_x * accumulated_scale,
                base_y + scroll_y * accumulated_scale,
            )
        })
        .unwrap_or((base_x, base_y));

    // Recurse into children with accumulated z and potentially new clip rect.
    // Skip children whose layout bounds are entirely outside the clip rect
    // (visibility culling for scroll containers with many off-screen children).
    for child in &view.children {
        if is_child_outside_clip(tree, child, child_x, child_y, child_clip, child_scale) {
            continue;
        }
        generate_clipped_quads_recursive(
            tree,
            child,
            TraversalPosition {
                parent_x: child_x,
                parent_y: child_y,
                parent_z: effective_z,
                accumulated_scale: child_scale,
            },
            child_clip,
            child_clip_shapes_ref,
            child_alpha_mask,
            quads,
        );
    }
}

/// Generates an animated outline quad if the style has an outline.
#[allow(clippy::too_many_arguments)]
fn generate_animated_outline_quad(
    effective_style: &Style,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    effective_z: f32,
    opacity_mult: f32,
    scale: f32,
    quads: &mut Vec<(f32, Quad)>,
) {
    if effective_style.outline_width > 0.0 && effective_style.outline_color.a > 0.0 {
        let scaled_outline_width = effective_style.outline_width * scale;
        let scaled_outline_offset = effective_style.outline_offset * scale;
        let total_offset = scaled_outline_offset + scaled_outline_width / 2.0;

        // Expand corner radii to maintain consistent gap around corners
        let outline_radii = [
            (effective_style.corner_radii[0] + total_offset).max(0.0),
            (effective_style.corner_radii[1] + total_offset).max(0.0),
            (effective_style.corner_radii[2] + total_offset).max(0.0),
            (effective_style.corner_radii[3] + total_offset).max(0.0),
        ];

        let outline_z = effective_z + 0.001;

        let mut outline_color = effective_style.outline_color;
        outline_color.a *= opacity_mult;

        quads.push((
            outline_z,
            Quad {
                position: [x - total_offset, y - total_offset, outline_z],
                size: [width + total_offset * 2.0, height + total_offset * 2.0],
                style: Style::new()
                    .border(scaled_outline_width, outline_color)
                    .corner_radii(outline_radii),
                render_layer: Default::default(),
            },
        ));
    }
}

// ==========================================================================
// Animated Quad Generation with External State
// ==========================================================================

/// Generates Quads with animated styles using external interaction state.
///
/// This is the external-state variant of [`generate_animated_quads`]. It uses
/// the provided [`InteractionContext`] for animation state lookup instead of
/// ViewTree's internal state.
pub fn generate_animated_quads(
    tree: &ViewTree,
    state: &InteractionContext,
    apply_transform: bool,
) -> Vec<Quad> {
    let _span = tracing::trace_span!("ViewTree::generate_animated_quads").entered();
    let mut quads_with_z: Vec<(f32, Quad)> = Vec::new();
    if tree.has_root_node() {
        generate_animated_quads_recursive(
            tree,
            state,
            tree.root(),
            TraversalPosition {
                parent_x: 0.0,
                parent_y: 0.0,
                parent_z: 0.0,
                accumulated_scale: 1.0,
            },
            &mut quads_with_z,
            apply_transform,
        );
    }
    // Sort by z_index using stable sort to maintain tree order for equal z values
    quads_with_z.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    // Strip z_index and return just the quads
    quads_with_z.into_iter().map(|(_, quad)| quad).collect()
}

/// Recursively generates animated quads using external state.
fn generate_animated_quads_recursive(
    tree: &ViewTree,
    state: &InteractionContext,
    view: &View,
    pos: TraversalPosition,
    quads: &mut Vec<(f32, Quad)>,
    apply_transform: bool,
) {
    let TraversalPosition {
        parent_x,
        parent_y,
        parent_z,
        accumulated_scale,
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
    let base_width = layout.size.width * accumulated_scale;
    let base_height = layout.size.height * accumulated_scale;

    // Apply render transform if present AND requested
    let (x, y, width, height, opacity_mult, scale) = if apply_transform {
        if let Some(transform) = tree.render_transform() {
            let bounds =
                tree.cached_root_bounds()
                    .unwrap_or(Rect::new(0.0, 0.0, base_width, base_height));
            let (tx, ty) = transform.apply_scale(base_x, base_y, &bounds);
            (
                tx,
                ty,
                base_width * transform.scale,
                base_height * transform.scale,
                transform.opacity,
                transform.scale,
            )
        } else {
            (base_x, base_y, base_width, base_height, 1.0, 1.0)
        }
    } else {
        (base_x, base_y, base_width, base_height, 1.0, 1.0)
    };

    // Compute effective style with animations applied (using external state)
    let mut effective_style = tree.compute_effective_style(view, state);

    // Apply continuous animation (rotation, pulse, etc.) before shape resolution
    if let Some(ref animation) = view.animation {
        apply_continuous_animation(&mut effective_style, animation, state.time());
    }

    // Resolve deferred shape now that layout dimensions are known
    resolve_deferred_shape(&mut effective_style, width, height);

    // Combined scale for dimensional properties
    let combined_scale = scale * accumulated_scale;

    // Apply post-layout translation offset (scaled by combined scale)
    let tx = effective_style.translation[0] * combined_scale;
    let ty = effective_style.translation[1] * combined_scale;
    let x = x + tx;
    let y = y + ty;

    // Apply render transform to style
    effective_style.background.a *= opacity_mult;
    apply_opacity_to_borders(&mut effective_style, opacity_mult);
    for radius in &mut effective_style.corner_radii {
        *radius *= combined_scale;
    }

    // Effective z is this view's z_index plus all ancestors' z_indices
    let effective_z = parent_z + effective_style.z_index;

    // Generate outline quad FIRST (renders behind the main element)
    generate_animated_outline_quad(
        &effective_style,
        x,
        y,
        width,
        height,
        effective_z,
        opacity_mult,
        combined_scale,
        quads,
    );

    // Inject ripple/reveal data into the material if active
    let has_interaction_effects = inject_interaction_effects(&mut effective_style, view, state);

    // Only generate a quad if the view has visible content
    let has_visible_border = effective_style.has_visible_border();
    if effective_style.background.a > 0.0
        || has_visible_border
        || effective_style.material_id > 0
        || effective_style.inline_material.is_some()
        || effective_style.gradient_enabled
        || has_interaction_effects
    {
        // Generate per-edge border quads before consuming effective_style
        let edge_quads = per_edge_border_quads(
            &effective_style,
            x,
            y,
            width,
            height,
            effective_z,
            opacity_mult,
            accumulated_scale,
        );

        quads.push((
            effective_z,
            Quad {
                position: [x, y, effective_z],
                size: [width, height],
                style: effective_style,
                render_layer: Default::default(),
            },
        ));

        for quad in edge_quads {
            let z = effective_z + 0.0005;
            quads.push((z, quad));
        }
    }

    // Apply scroll offset to children's coordinates (if this view is a scroll container)
    // Translation cascades to children (like CSS transform: translate)
    let child_scale = accumulated_scale * view.style.subtree_scale;
    let (child_x, child_y) = tree
        .get_scroll_offset_current(view.id())
        .map(|(scroll_x, scroll_y)| {
            (
                base_x + tx + scroll_x * accumulated_scale,
                base_y + ty + scroll_y * accumulated_scale,
            )
        })
        .unwrap_or((base_x + tx, base_y + ty));

    // Recurse into children with accumulated z (using base coordinates for layout)
    for child in &view.children {
        generate_animated_quads_recursive(
            tree,
            state,
            child,
            TraversalPosition {
                parent_x: child_x,
                parent_y: child_y,
                parent_z: effective_z,
                accumulated_scale: child_scale,
            },
            quads,
            apply_transform,
        );
    }
}

// ==========================================================================
// Animated Clipped Quad Generation with External State
// ==========================================================================

/// Generates animated clipped quads using external interaction state.
///
/// This is the external-state variant of [`generate_animated_clipped_quads`].
/// It uses the provided [`InteractionContext`] for animation state lookup.
pub fn generate_animated_clipped_quads(
    tree: &ViewTree,
    state: &InteractionContext,
    alpha: f32,
) -> Vec<ClippedQuadGroup> {
    let _span = tracing::trace_span!("ViewTree::generate_animated_clipped_quads").entered();
    let mut quads_with_z: Vec<(
        f32,
        Option<[f32; 4]>,
        Vec<ClipRegion>,
        Option<AlphaMaskRegion>,
        Quad,
    )> = Vec::new();

    if tree.has_root_node() {
        generate_animated_clipped_quads_recursive(
            tree,
            state,
            tree.root(),
            TraversalContext {
                pos: TraversalPosition {
                    parent_x: 0.0,
                    parent_y: 0.0,
                    parent_z: 0.0,
                    accumulated_scale: 1.0,
                },
                clip: None,
                clip_shapes: &[],
                alpha_mask: None,
                inherited_text_color: None,
                scroll_key: None,
                apply_transform: true,
                alpha,
            },
            &mut quads_with_z,
        );
    }

    // Sort by z_index (stable sort maintains tree order for equal z values)
    quads_with_z.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

    // Group by clip state (maintaining z-sorted order within each group)
    let mut groups: Vec<ClippedQuadGroup> = Vec::new();
    for (_, clip_rect, clip_shapes, alpha_mask, quad) in quads_with_z {
        add_quad_to_group(&mut groups, clip_rect, clip_shapes, alpha_mask, quad);
    }

    // Merge groups with the same clip state
    merge_clip_groups(groups)
}

/// Recursively generates animated clipped quads using external state.
fn generate_animated_clipped_quads_recursive(
    tree: &ViewTree,
    state: &InteractionContext,
    view: &View,
    ctx: TraversalContext<'_>,
    quads: &mut Vec<(
        f32,
        Option<[f32; 4]>,
        Vec<ClipRegion>,
        Option<AlphaMaskRegion>,
        Quad,
    )>,
) {
    let TraversalPosition {
        parent_x,
        parent_y,
        parent_z,
        accumulated_scale,
    } = ctx.pos;
    let current_clip = ctx.clip;
    let current_clip_shapes = ctx.clip_shapes;
    let current_alpha_mask = ctx.alpha_mask;
    let apply_transform = ctx.apply_transform;
    let alpha = ctx.alpha;
    let Some(node) = tree.get_node_for_view(view.id()) else {
        return;
    };

    let Ok(layout) = tree.get_layout(node) else {
        return;
    };

    // Base coordinates in layout space (scaled by accumulated subtree scale)
    let base_x = parent_x + layout.location.x * accumulated_scale;
    let base_y = parent_y + layout.location.y * accumulated_scale;
    let base_width = layout.size.width * accumulated_scale;
    let base_height = layout.size.height * accumulated_scale;

    // Apply render transform if present AND requested
    let (x, y, width, height, opacity_mult, scale) = if apply_transform {
        if let Some(transform) = tree.render_transform() {
            let bounds =
                tree.cached_root_bounds()
                    .unwrap_or(Rect::new(0.0, 0.0, base_width, base_height));
            let (tx, ty) = transform.apply_scale(base_x, base_y, &bounds);
            (
                tx,
                ty,
                base_width * transform.scale,
                base_height * transform.scale,
                transform.opacity,
                transform.scale,
            )
        } else {
            (base_x, base_y, base_width, base_height, 1.0, 1.0)
        }
    } else {
        (base_x, base_y, base_width, base_height, 1.0, 1.0)
    };

    // Compute effective style with animations applied (using external state)
    let mut effective_style = tree.compute_effective_style(view, state);

    // Apply continuous animation (rotation, pulse, etc.) before shape resolution
    if let Some(ref animation) = view.animation {
        apply_continuous_animation(&mut effective_style, animation, state.time());
    }

    // Resolve deferred shape now that layout dimensions are known
    resolve_deferred_shape(&mut effective_style, width, height);

    // Combined scale for dimensional properties (render transform + subtree scale)
    let combined_scale = scale * accumulated_scale;

    // Apply post-layout translation offset (scaled by combined scale)
    let tx = effective_style.translation[0] * combined_scale;
    let ty = effective_style.translation[1] * combined_scale;
    let x = x + tx;
    let y = y + ty;

    // Apply render transform to style
    effective_style.background.a *= opacity_mult;
    apply_opacity_to_borders(&mut effective_style, opacity_mult);
    for radius in &mut effective_style.corner_radii {
        *radius *= combined_scale;
    }

    // Effective z is this view's z_index plus all ancestors' z_indices
    let effective_z = parent_z + effective_style.z_index;

    // Generate outline quad FIRST (renders behind the main element)
    if effective_style.outline_width > 0.0 && effective_style.outline_color.a > 0.0 {
        let scaled_outline_width = effective_style.outline_width * combined_scale;
        let scaled_outline_offset = effective_style.outline_offset * combined_scale;
        let total_offset = scaled_outline_offset + scaled_outline_width / 2.0;

        let outline_radii = [
            (effective_style.corner_radii[0] + total_offset).max(0.0),
            (effective_style.corner_radii[1] + total_offset).max(0.0),
            (effective_style.corner_radii[2] + total_offset).max(0.0),
            (effective_style.corner_radii[3] + total_offset).max(0.0),
        ];

        let outline_z = effective_z + 0.001;

        let mut outline_color = effective_style.outline_color;
        outline_color.a *= opacity_mult;

        quads.push((
            outline_z,
            current_clip,
            current_clip_shapes.to_vec(),
            current_alpha_mask.cloned(),
            Quad {
                position: [x - total_offset, y - total_offset, outline_z],
                size: [width + total_offset * 2.0, height + total_offset * 2.0],
                style: Style::new()
                    .border(scaled_outline_width, outline_color)
                    .corner_radii(outline_radii),
                render_layer: Default::default(),
            },
        ));
    }

    // Inject ripple/reveal data into the material if active
    let has_interaction_effects = inject_interaction_effects(&mut effective_style, view, state);

    // Only generate a quad if the view has visible content
    let has_visible_border = effective_style.has_visible_border();
    if effective_style.background.a > 0.0
        || has_visible_border
        || effective_style.material_id > 0
        || effective_style.inline_material.is_some()
        || effective_style.gradient_enabled
        || has_interaction_effects
    {
        // Generate per-edge border quads before consuming effective_style
        let edge_quads = per_edge_border_quads(
            &effective_style,
            x,
            y,
            width,
            height,
            effective_z,
            opacity_mult,
            accumulated_scale,
        );

        quads.push((
            effective_z,
            current_clip,
            current_clip_shapes.to_vec(),
            current_alpha_mask.cloned(),
            Quad {
                position: [x, y, effective_z],
                size: [width, height],
                style: effective_style,
                render_layer: Default::default(),
            },
        ));

        for quad in edge_quads {
            let z = effective_z + 0.0005;
            quads.push((
                z,
                current_clip,
                current_clip_shapes.to_vec(),
                current_alpha_mask.cloned(),
                quad,
            ));
        }
    }

    // Determine clip rect for children (in transformed space)
    let child_clip = if view.style.overflow.clips() {
        let view_bounds = [x, y, width, height];
        Some(intersect_clip_rects(current_clip, view_bounds))
    } else {
        current_clip
    };

    // Build clip shape stack for children (see first path for rationale).
    // Explicit clip_shape goes through stencil; overflow:hidden + corner_radius
    // auto-promotes to alpha mask (see below).
    let clip_shape_for_children = view.style.clip_shape;

    let child_clip_shapes: Vec<ClipRegion>;
    let child_clip_shapes_ref = if let Some(ref clip_shape) = clip_shape_for_children {
        let depth = (current_clip_shapes.len() as u8) + 1;
        let mut shapes = current_clip_shapes.to_vec();
        shapes.push(ClipRegion {
            shape: *clip_shape,
            bounds: [x, y, width, height],
            corner_radii: view.style.corner_radii,
            depth,
        });
        child_clip_shapes = shapes;
        child_clip_shapes.as_slice()
    } else {
        current_clip_shapes
    };

    // Build alpha mask for children (see first path for rationale).
    let child_alpha_mask_owned: Option<AlphaMaskRegion>;
    let child_alpha_mask = if let Some(ref mask_shape) = view.style.alpha_mask {
        child_alpha_mask_owned = Some(AlphaMaskRegion {
            shape: *mask_shape,
            bounds: [x, y, width, height],
            corner_radii: view.style.corner_radii,
            feather: view.style.alpha_mask_feather,
        });
        child_alpha_mask_owned.as_ref()
    } else if view.style.clip_shape.is_none()
        && view.style.overflow.clips()
        && view.style.corner_radii.iter().any(|&r| r > 0.0)
    {
        child_alpha_mask_owned = Some(AlphaMaskRegion {
            shape: Shape::RoundedRect,
            bounds: [x, y, width, height],
            corner_radii: view.style.corner_radii,
            feather: 0.0,
        });
        child_alpha_mask_owned.as_ref()
    } else {
        current_alpha_mask
    };

    // Apply scroll offset to children's coordinates (if this view is a scroll container)
    // Translation cascades to children (like CSS transform: translate)
    // Interpolate between prev and current for smooth scrolling
    let child_scale = accumulated_scale * view.style.subtree_scale;
    let (child_x, child_y) = tree
        .get_scroll_offset_interpolated(view.id(), alpha)
        .map(|(scroll_x, scroll_y)| {
            (
                base_x + tx + scroll_x * accumulated_scale,
                base_y + ty + scroll_y * accumulated_scale,
            )
        })
        .unwrap_or((base_x + tx, base_y + ty));

    // Recurse into children with accumulated z and potentially new clip rect.
    // Skip children whose layout bounds are entirely outside the clip rect.
    for child in &view.children {
        if is_child_outside_clip(tree, child, child_x, child_y, child_clip, child_scale) {
            continue;
        }
        generate_animated_clipped_quads_recursive(
            tree,
            state,
            child,
            TraversalContext {
                pos: TraversalPosition {
                    parent_x: child_x,
                    parent_y: child_y,
                    parent_z: effective_z,
                    accumulated_scale: child_scale,
                },
                clip: child_clip,
                clip_shapes: child_clip_shapes_ref,
                alpha_mask: child_alpha_mask,
                inherited_text_color: None,
                scroll_key: None,
                apply_transform,
                alpha,
            },
            quads,
        );
    }
}

// ==========================================================================
// Utility Functions
// ==========================================================================

/// Returns true if a child's layout bounds are completely outside the clip rect.
///
/// Used for visibility culling: when a scroll container clips its children,
/// skip quad/text generation for children whose bounds don't intersect the
/// visible area. This turns O(total_children) into O(visible_children).
///
/// Returns `false` (don't cull) when there's no clip rect or when layout
/// information is unavailable — erring on the side of rendering.
pub(super) fn is_child_outside_clip(
    tree: &super::view_tree::ViewTree,
    child: &crate::api::View,
    parent_x: f32,
    parent_y: f32,
    clip: Option<[f32; 4]>,
    scale: f32,
) -> bool {
    let Some([clip_x, clip_y, clip_w, clip_h]) = clip else {
        return false; // No clip = no culling
    };

    let Some(node) = tree.get_node_for_view(child.id()) else {
        return false; // Can't determine bounds = don't cull
    };

    let Ok(layout) = tree.get_layout(node) else {
        return false;
    };

    let base_cx = parent_x + layout.location.x * scale;
    let base_cy = parent_y + layout.location.y * scale;
    let mut cw = layout.size.width * scale;
    let mut ch = layout.size.height * scale;

    // Clip rect is in post-transform space; transform child bounds to match
    let (cx, cy) = if let Some(transform) = tree.render_transform() {
        let bounds = tree.cached_root_bounds().unwrap_or_default();
        cw *= transform.scale;
        ch *= transform.scale;
        transform.apply_scale(base_cx, base_cy, &bounds)
    } else {
        (base_cx, base_cy)
    };

    // AABB disjoint test: child is fully outside clip rect
    cx + cw <= clip_x || cx >= clip_x + clip_w || cy + ch <= clip_y || cy >= clip_y + clip_h
}

/// Adds a quad to the appropriate group based on clip rect, clip shapes, and alpha mask.
pub(crate) fn add_quad_to_group(
    groups: &mut Vec<ClippedQuadGroup>,
    clip_rect: Option<[f32; 4]>,
    clip_shapes: Vec<ClipRegion>,
    alpha_mask: Option<AlphaMaskRegion>,
    quad: Quad,
) {
    add_quad_to_group_with_scroll_key(groups, clip_rect, clip_shapes, alpha_mask, quad, None);
}

/// Adds a quad to the appropriate group, including scroll container key matching.
///
/// Quads inside scroll containers are grouped separately so the compositor
/// can route entire containers through content layer caching.
pub(crate) fn add_quad_to_group_with_scroll_key(
    groups: &mut Vec<ClippedQuadGroup>,
    clip_rect: Option<[f32; 4]>,
    clip_shapes: Vec<ClipRegion>,
    alpha_mask: Option<AlphaMaskRegion>,
    quad: Quad,
    scroll_container_key: Option<String>,
) {
    // Only check the last group — coalescing across clip-state boundaries
    // would break z-sorted paint order between groups.
    if let Some(last) = groups.last_mut()
        && last.clip_rect == clip_rect
        && last.scroll_container_key == scroll_container_key
        && clip_shapes_match(&last.clip_shapes, &clip_shapes)
        && alpha_masks_match(&last.alpha_mask, &alpha_mask)
    {
        last.quads.push(quad);
        return;
    }

    groups.push(ClippedQuadGroup {
        clip_rect,
        clip_shapes,
        alpha_mask,
        quads: vec![quad],
        overlay_index: None,
        screen_layer: None,
        scroll_container_key,
    });
}

/// Returns true if two clip shape stacks are equivalent (same shapes at same positions).
fn clip_shapes_match(a: &[ClipRegion], b: &[ClipRegion]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b.iter()).all(|(ra, rb)| {
        ra.depth == rb.depth
            && ra.bounds == rb.bounds
            && ra.corner_radii == rb.corner_radii
            && std::mem::discriminant(&ra.shape) == std::mem::discriminant(&rb.shape)
    })
}

/// Returns true if two alpha mask configurations are equivalent.
fn alpha_masks_match(a: &Option<AlphaMaskRegion>, b: &Option<AlphaMaskRegion>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(ma), Some(mb)) => {
            ma.bounds == mb.bounds
                && ma.corner_radii == mb.corner_radii
                && (ma.feather - mb.feather).abs() < 0.001
                && std::mem::discriminant(&ma.shape) == std::mem::discriminant(&mb.shape)
        }
        _ => false,
    }
}

/// Intersects two clip rects, returning the overlapping region.
pub(crate) fn intersect_clip_rects(current: Option<[f32; 4]>, new_bounds: [f32; 4]) -> [f32; 4] {
    match current {
        None => new_bounds,
        Some([cx, cy, cw, ch]) => {
            let [nx, ny, nw, nh] = new_bounds;

            let left = cx.max(nx);
            let top = cy.max(ny);
            let right = (cx + cw).min(nx + nw);
            let bottom = (cy + ch).min(ny + nh);

            let width = (right - left).max(0.0);
            let height = (bottom - top).max(0.0);

            [left, top, width, height]
        }
    }
}

/// Merges groups with identical clip state for rendering efficiency.
pub(crate) fn merge_clip_groups(groups: Vec<ClippedQuadGroup>) -> Vec<ClippedQuadGroup> {
    let mut merged: Vec<ClippedQuadGroup> = Vec::new();

    for group in groups.into_iter() {
        // Only merge with the immediately preceding group — merging across
        // clip-state boundaries would break z-sorted paint order.
        let can_merge = if let Some(last) = merged.last() {
            last.clip_rect == group.clip_rect
                && last.scroll_container_key == group.scroll_container_key
                && clip_shapes_match(&last.clip_shapes, &group.clip_shapes)
                && alpha_masks_match(&last.alpha_mask, &group.alpha_mask)
        } else {
            false
        };
        if can_merge {
            if let Some(last) = merged.last_mut() {
                last.quads.extend(group.quads);
            }
        } else {
            merged.push(group);
        }
    }

    merged
}

// ==========================================================================
// Per-Edge Border Helpers
// ==========================================================================

/// Applies opacity multiplier to all per-edge border colors on a style.
pub(super) fn apply_opacity_to_borders(style: &mut Style, opacity_mult: f32) {
    for (_, c) in [
        &mut style.border_top,
        &mut style.border_right,
        &mut style.border_bottom,
        &mut style.border_left,
    ]
    .into_iter()
    .flatten()
    {
        c.a *= opacity_mult;
    }
}

/// Generates colored rectangle quads for per-edge borders.
///
/// Returns an empty vec when borders are uniform (handled by the SDF material
/// path) or when no borders are set.
#[allow(clippy::too_many_arguments)]
pub(super) fn per_edge_border_quads(
    style: &Style,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    effective_z: f32,
    opacity_mult: f32,
    accumulated_scale: f32,
) -> Vec<Quad> {
    // Uniform borders are rendered by the SDF shader via the material system
    if style.uniform_border().is_some() || !style.has_visible_border() {
        return Vec::new();
    }

    let border_z = effective_z + 0.0005;
    let edges = [
        style.border_top,
        style.border_right,
        style.border_bottom,
        style.border_left,
    ];

    let mut quads = Vec::new();
    for (i, edge) in edges.iter().enumerate() {
        if let Some((bw, bc)) = edge
            && *bw > 0.0
            && bc.a > 0.0
        {
            // Scale border width by accumulated subtree scale
            let sbw = *bw * accumulated_scale;
            let (ex, ey, ew, eh) = match i {
                0 => (x, y, width, sbw),                // top
                1 => (x + width - sbw, y, sbw, height), // right
                2 => (x, y + height - sbw, width, sbw), // bottom
                3 => (x, y, sbw, height),               // left
                _ => continue,
            };
            let mut c = *bc;
            c.a *= opacity_mult;
            quads.push(Quad {
                position: [ex, ey, border_z],
                size: [ew, eh],
                style: Style::new().background(c),
                render_layer: Default::default(),
            });
        }
    }
    quads
}

// ==========================================================================
// Interaction Effect Injection (Ripple & Reveal)
// ==========================================================================

/// Injects ripple and reveal highlight data into a view's style material.
///
/// When a view has active ripples or reveal highlights, this creates or extends
/// the inline material to include the interaction effect data. Returns `true`
/// if any interaction effects were injected.
pub(super) fn inject_interaction_effects(
    style: &mut Style,
    view: &crate::api::View,
    state: &InteractionContext,
) -> bool {
    let key = match view.get_key() {
        Some(k) => k,
        None => return false,
    };

    let has_ripples = style.ripple_color.is_some() && state.has_ripples(key);
    let has_reveal =
        style.reveal_color.is_some() && state.get_reveal(key).is_some_and(|r| r.opacity > 0.001);

    if !has_ripples && !has_reveal {
        return false;
    }

    // Start with existing inline material, or build from style effects.
    // We must include all style effects because inline_material takes priority
    // over auto-generated materials in Quad::to_instance().
    let mut mat = if let Some(ref existing) = style.inline_material {
        existing.clone()
    } else {
        let mut m = crate::Material::new();
        // Mirror style effects so they aren't lost (same logic as Quad::to_material)
        if !style.box_shadows.is_empty() {
            m = m.box_shadow(style.box_shadows.clone());
        }
        if let Some((width, color)) = style.uniform_border()
            && width > 0.0
        {
            m = m.border(width, color);
        }
        if style.skew_x != 0.0 {
            m = m.skew(style.skew_x, 0.0);
        }
        if style.distortion != 0.0 {
            m = m.distortion(style.distortion);
        }
        if style.gradient_enabled {
            if style.advanced_gradient_id > 0 {
                m = m.advanced_gradient(style.advanced_gradient_id);
            } else if style.gradient_conic {
                m = m.conic_gradient(
                    style.gradient_start,
                    style.gradient_end,
                    style.gradient_angle.to_degrees(),
                );
            } else {
                m = m.gradient(
                    style.gradient_start,
                    style.gradient_end,
                    style.gradient_angle.to_degrees(),
                );
            }
        }
        if style.texture_mix > 0.0 && style.texture.0 > 0 {
            m = m.texture_scaled(style.texture, style.texture_mix, style.texture_scale);
            if style.texture_is_template {
                m = m.texture_template(true);
            }
        }
        if style.backdrop {
            m = m.backdrop_blur(
                crate::compositor::BackdropConfig::default().blur_radius(style.backdrop_blur),
            );
        }
        m
    };

    // Inject ripple data
    if has_ripples && let Some(vr) = state.get_ripples(key) {
        let color = style.ripple_color.unwrap_or(crate::api::Color::TRANSPARENT);
        mat = mat.interaction_ripples(&vr.ripples, color);
    }

    // Inject reveal data
    if has_reveal && let Some(reveal) = state.get_reveal(key) {
        mat = mat.interaction_reveal(reveal);
    }

    style.inline_material = Some(mat);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Color, Style, View};
    use crate::layout::InteractionContext;

    #[test]
    fn inject_returns_false_without_key() {
        let mut style = Style::new().ripple(Color::WHITE.with_alpha(0.12));
        let view = View::new(); // No key set
        let state = InteractionContext::new();

        assert!(!inject_interaction_effects(&mut style, &view, &state));
        assert!(style.inline_material.is_none());
    }

    #[test]
    fn inject_returns_false_without_active_effects() {
        let mut style = Style::new().ripple(Color::WHITE.with_alpha(0.12));
        let view = View::new().key("btn");
        let state = InteractionContext::new(); // No ripples added

        assert!(!inject_interaction_effects(&mut style, &view, &state));
        assert!(style.inline_material.is_none());
    }

    #[test]
    fn inject_ripple_sets_inline_material() {
        let color = Color::WHITE.with_alpha(0.12);
        let mut style = Style::new().ripple(color);
        let view = View::new().key("btn");
        let mut state = InteractionContext::new();
        state.add_ripple("btn", [0.5, 0.5], color);

        assert!(inject_interaction_effects(&mut style, &view, &state));
        assert!(style.inline_material.is_some());

        let mat = style.inline_material.unwrap().build();
        assert_eq!(mat.ripple_count, 1);
        assert_eq!(mat.ripple_0[0], 0.5);
        assert_eq!(mat.ripple_0[1], 0.5);
    }

    #[test]
    fn inject_reveal_sets_inline_material() {
        let color = Color::WHITE.with_alpha(0.08);
        let mut style = Style::new().reveal_highlight(color);
        let view = View::new().key("card");
        let mut state = InteractionContext::new();
        let reveal = state.get_or_create_reveal("card", color);
        reveal.active = true;
        reveal.opacity = 0.5;
        reveal.position = [0.3, 0.7];

        assert!(inject_interaction_effects(&mut style, &view, &state));
        assert!(style.inline_material.is_some());

        let mat = style.inline_material.unwrap().build();
        assert_eq!(mat.reveal[0], 0.3);
        assert_eq!(mat.reveal[1], 0.7);
        assert_eq!(mat.reveal[2], 0.5);
    }

    #[test]
    fn inject_preserves_existing_shadow() {
        let color = Color::WHITE.with_alpha(0.12);
        let mut style =
            Style::new()
                .ripple(color)
                .shadow(10.0, Color::BLACK.with_alpha(0.5), [0.0, 4.0]);
        let view = View::new().key("btn");
        let mut state = InteractionContext::new();
        state.add_ripple("btn", [0.5, 0.5], color);

        inject_interaction_effects(&mut style, &view, &state);
        let builder = style.inline_material.unwrap();

        // The existing shadow is preserved on the builder...
        assert_eq!(builder.shadows().len(), 1);
        assert_eq!(builder.shadows()[0].blur, 10.0);

        // ...alongside the injected ripple in the QuadMaterial.
        let mat = builder.box_shadow(Vec::new()).build();
        assert_eq!(mat.ripple_count, 1);
    }

    #[test]
    fn inject_preserves_existing_inline_material() {
        let color = Color::WHITE.with_alpha(0.12);
        let existing_material = crate::Material::new().border(2.0, Color::RED);
        let mut style = Style::new().ripple(color).with_material(existing_material);
        let view = View::new().key("btn");
        let mut state = InteractionContext::new();
        state.add_ripple("btn", [0.5, 0.5], color);

        inject_interaction_effects(&mut style, &view, &state);
        let mat = style.inline_material.unwrap().build();

        // Should have both the original border AND the ripple
        assert_eq!(mat.border_width, 2.0);
        assert_eq!(mat.ripple_count, 1);
    }

    #[test]
    fn inject_both_ripple_and_reveal() {
        let ripple_color = Color::WHITE.with_alpha(0.12);
        let reveal_color = Color::WHITE.with_alpha(0.08);
        let mut style = Style::new()
            .ripple(ripple_color)
            .reveal_highlight(reveal_color);
        let view = View::new().key("btn");
        let mut state = InteractionContext::new();

        state.add_ripple("btn", [0.3, 0.4], ripple_color);
        let reveal = state.get_or_create_reveal("btn", reveal_color);
        reveal.active = true;
        reveal.opacity = 0.6;
        reveal.position = [0.7, 0.8];

        assert!(inject_interaction_effects(&mut style, &view, &state));
        let mat = style.inline_material.unwrap().build();

        assert_eq!(mat.ripple_count, 1);
        assert_eq!(mat.reveal[2], 0.6); // opacity
    }

    #[test]
    fn inject_ignores_low_opacity_reveal() {
        let color = Color::WHITE.with_alpha(0.08);
        let mut style = Style::new().reveal_highlight(color);
        let view = View::new().key("card");
        let mut state = InteractionContext::new();
        let reveal = state.get_or_create_reveal("card", color);
        reveal.opacity = 0.0005; // Below threshold of 0.001

        assert!(!inject_interaction_effects(&mut style, &view, &state));
        assert!(style.inline_material.is_none());
    }

    // ======================================================================
    // intersect_clip_rects
    // ======================================================================

    #[test]
    fn intersect_clip_rects_none_returns_new() {
        let result = intersect_clip_rects(None, [10.0, 20.0, 100.0, 50.0]);
        assert_eq!(result, [10.0, 20.0, 100.0, 50.0]);
    }

    #[test]
    fn intersect_clip_rects_overlapping() {
        let current = Some([0.0, 0.0, 100.0, 100.0]);
        let result = intersect_clip_rects(current, [50.0, 50.0, 100.0, 100.0]);
        assert_eq!(result, [50.0, 50.0, 50.0, 50.0]);
    }

    #[test]
    fn intersect_clip_rects_no_overlap() {
        let current = Some([0.0, 0.0, 50.0, 50.0]);
        let result = intersect_clip_rects(current, [100.0, 100.0, 50.0, 50.0]);
        assert_eq!(result[2], 0.0); // width = 0
        assert_eq!(result[3], 0.0); // height = 0
    }

    #[test]
    fn intersect_clip_rects_contained() {
        let current = Some([0.0, 0.0, 200.0, 200.0]);
        let result = intersect_clip_rects(current, [50.0, 50.0, 50.0, 50.0]);
        assert_eq!(result, [50.0, 50.0, 50.0, 50.0]);
    }

    // ======================================================================
    // clip_shapes_match
    // ======================================================================

    #[test]
    fn clip_shapes_match_both_empty() {
        assert!(clip_shapes_match(&[], &[]));
    }

    #[test]
    fn clip_shapes_match_different_lengths() {
        let a = vec![ClipRegion {
            shape: crate::api::Shape::Ellipse,
            bounds: [0.0, 0.0, 100.0, 100.0],
            corner_radii: [0.0; 4],
            depth: 1,
        }];
        assert!(!clip_shapes_match(&a, &[]));
    }

    #[test]
    fn clip_shapes_match_same() {
        let a = vec![ClipRegion {
            shape: crate::api::Shape::Ellipse,
            bounds: [10.0, 20.0, 100.0, 50.0],
            corner_radii: [8.0; 4],
            depth: 1,
        }];
        let b = vec![ClipRegion {
            shape: crate::api::Shape::Ellipse,
            bounds: [10.0, 20.0, 100.0, 50.0],
            corner_radii: [8.0; 4],
            depth: 1,
        }];
        assert!(clip_shapes_match(&a, &b));
    }

    #[test]
    fn clip_shapes_match_different_bounds() {
        let a = vec![ClipRegion {
            shape: crate::api::Shape::Ellipse,
            bounds: [0.0, 0.0, 100.0, 100.0],
            corner_radii: [0.0; 4],
            depth: 1,
        }];
        let b = vec![ClipRegion {
            shape: crate::api::Shape::Ellipse,
            bounds: [10.0, 10.0, 100.0, 100.0],
            corner_radii: [0.0; 4],
            depth: 1,
        }];
        assert!(!clip_shapes_match(&a, &b));
    }

    // ======================================================================
    // alpha_masks_match
    // ======================================================================

    #[test]
    fn alpha_masks_match_both_none() {
        assert!(alpha_masks_match(&None, &None));
    }

    #[test]
    fn alpha_masks_match_one_none() {
        let a = Some(AlphaMaskRegion {
            shape: crate::api::Shape::Ellipse,
            bounds: [0.0, 0.0, 100.0, 100.0],
            corner_radii: [0.0; 4],
            feather: 5.0,
        });
        assert!(!alpha_masks_match(&a, &None));
        assert!(!alpha_masks_match(&None, &a));
    }

    #[test]
    fn alpha_masks_match_same() {
        let a = Some(AlphaMaskRegion {
            shape: crate::api::Shape::Ellipse,
            bounds: [0.0, 0.0, 100.0, 100.0],
            corner_radii: [0.0; 4],
            feather: 5.0,
        });
        let b = Some(AlphaMaskRegion {
            shape: crate::api::Shape::Ellipse,
            bounds: [0.0, 0.0, 100.0, 100.0],
            corner_radii: [0.0; 4],
            feather: 5.0,
        });
        assert!(alpha_masks_match(&a, &b));
    }

    #[test]
    fn alpha_masks_match_different_feather() {
        let a = Some(AlphaMaskRegion {
            shape: crate::api::Shape::Ellipse,
            bounds: [0.0, 0.0, 100.0, 100.0],
            corner_radii: [0.0; 4],
            feather: 5.0,
        });
        let b = Some(AlphaMaskRegion {
            shape: crate::api::Shape::Ellipse,
            bounds: [0.0, 0.0, 100.0, 100.0],
            corner_radii: [0.0; 4],
            feather: 10.0,
        });
        assert!(!alpha_masks_match(&a, &b));
    }

    // ======================================================================
    // add_quad_to_group
    // ======================================================================

    #[test]
    fn add_quad_creates_new_group() {
        let mut groups = Vec::new();
        let quad = Quad {
            position: [0.0, 0.0, 0.0],
            size: [100.0, 50.0],
            style: Style::new().background(Color::RED),
            render_layer: Default::default(),
        };
        add_quad_to_group(&mut groups, None, vec![], None, quad);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].quads.len(), 1);
    }

    #[test]
    fn add_quad_appends_to_matching_group() {
        let mut groups = Vec::new();
        let quad1 = Quad {
            position: [0.0, 0.0, 0.0],
            size: [100.0, 50.0],
            style: Style::new().background(Color::RED),
            render_layer: Default::default(),
        };
        let quad2 = Quad {
            position: [10.0, 10.0, 0.0],
            size: [50.0, 50.0],
            style: Style::new().background(Color::BLUE),
            render_layer: Default::default(),
        };
        add_quad_to_group(&mut groups, None, vec![], None, quad1);
        add_quad_to_group(&mut groups, None, vec![], None, quad2);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].quads.len(), 2);
    }

    #[test]
    fn add_quad_different_clip_creates_separate_groups() {
        let mut groups = Vec::new();
        let quad1 = Quad {
            position: [0.0, 0.0, 0.0],
            size: [100.0, 50.0],
            style: Style::new().background(Color::RED),
            render_layer: Default::default(),
        };
        let quad2 = Quad {
            position: [10.0, 10.0, 0.0],
            size: [50.0, 50.0],
            style: Style::new().background(Color::BLUE),
            render_layer: Default::default(),
        };
        add_quad_to_group(&mut groups, None, vec![], None, quad1);
        add_quad_to_group(
            &mut groups,
            Some([0.0, 0.0, 100.0, 100.0]),
            vec![],
            None,
            quad2,
        );
        assert_eq!(groups.len(), 2);
    }

    // ======================================================================
    // merge_clip_groups
    // ======================================================================

    #[test]
    fn merge_groups_no_duplicates() {
        let groups = vec![
            ClippedQuadGroup {
                clip_rect: None,
                clip_shapes: vec![],
                alpha_mask: None,
                quads: vec![Quad {
                    position: [0.0, 0.0, 0.0],
                    size: [100.0, 50.0],
                    style: Style::new().background(Color::RED),
                    render_layer: Default::default(),
                }],
                overlay_index: None,
                screen_layer: None,
                scroll_container_key: None,
            },
            ClippedQuadGroup {
                clip_rect: Some([0.0, 0.0, 100.0, 100.0]),
                clip_shapes: vec![],
                alpha_mask: None,
                quads: vec![Quad {
                    position: [10.0, 10.0, 0.0],
                    size: [50.0, 50.0],
                    style: Style::new().background(Color::BLUE),
                    render_layer: Default::default(),
                }],
                overlay_index: None,
                screen_layer: None,
                scroll_container_key: None,
            },
        ];
        let merged = merge_clip_groups(groups);
        assert_eq!(merged.len(), 2);
    }

    #[test]
    fn merge_groups_combines_duplicates() {
        let groups = vec![
            ClippedQuadGroup {
                clip_rect: None,
                clip_shapes: vec![],
                alpha_mask: None,
                quads: vec![Quad {
                    position: [0.0, 0.0, 0.0],
                    size: [100.0, 50.0],
                    style: Style::new().background(Color::RED),
                    render_layer: Default::default(),
                }],
                overlay_index: None,
                screen_layer: None,
                scroll_container_key: None,
            },
            ClippedQuadGroup {
                clip_rect: None,
                clip_shapes: vec![],
                alpha_mask: None,
                quads: vec![Quad {
                    position: [10.0, 10.0, 0.0],
                    size: [50.0, 50.0],
                    style: Style::new().background(Color::BLUE),
                    render_layer: Default::default(),
                }],
                overlay_index: None,
                screen_layer: None,
                scroll_container_key: None,
            },
        ];
        let merged = merge_clip_groups(groups);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].quads.len(), 2);
    }

    #[test]
    fn merge_groups_preserves_non_adjacent_groups() {
        // Groups A(no-clip), B(clipped), C(no-clip) must NOT merge A and C —
        // doing so would break z-sorted paint order across group boundaries.
        let groups = vec![
            ClippedQuadGroup {
                clip_rect: None,
                clip_shapes: vec![],
                alpha_mask: None,
                quads: vec![Quad {
                    position: [0.0, 0.0, 0.0],
                    size: [100.0, 50.0],
                    style: Style::new().background(Color::RED),
                    render_layer: Default::default(),
                }],
                overlay_index: None,
                screen_layer: None,
                scroll_container_key: None,
            },
            ClippedQuadGroup {
                clip_rect: Some([0.0, 0.0, 50.0, 50.0]),
                clip_shapes: vec![],
                alpha_mask: None,
                quads: vec![Quad {
                    position: [10.0, 10.0, 0.0],
                    size: [30.0, 30.0],
                    style: Style::new().background(Color::GREEN),
                    render_layer: Default::default(),
                }],
                overlay_index: None,
                screen_layer: None,
                scroll_container_key: None,
            },
            ClippedQuadGroup {
                clip_rect: None,
                clip_shapes: vec![],
                alpha_mask: None,
                quads: vec![Quad {
                    position: [20.0, 20.0, 0.0],
                    size: [60.0, 60.0],
                    style: Style::new().background(Color::BLUE),
                    render_layer: Default::default(),
                }],
                overlay_index: None,
                screen_layer: None,
                scroll_container_key: None,
            },
        ];
        let merged = merge_clip_groups(groups);
        assert_eq!(
            merged.len(),
            3,
            "non-adjacent groups with same clip state must stay separate"
        );
    }

    #[test]
    fn add_quad_does_not_coalesce_across_clip_boundaries() {
        // Simulates: quad1(no-clip), quad2(clipped), quad3(no-clip).
        // quad3 must NOT merge into quad1's group.
        let mut groups = Vec::new();
        let quad1 = Quad {
            position: [0.0, 0.0, 1.0],
            size: [100.0, 50.0],
            style: Style::new().background(Color::RED),
            render_layer: Default::default(),
        };
        let quad2 = Quad {
            position: [0.0, 0.0, 2.0],
            size: [50.0, 50.0],
            style: Style::new().background(Color::GREEN),
            render_layer: Default::default(),
        };
        let quad3 = Quad {
            position: [0.0, 0.0, 3.0],
            size: [60.0, 60.0],
            style: Style::new().background(Color::BLUE),
            render_layer: Default::default(),
        };
        add_quad_to_group(&mut groups, None, vec![], None, quad1);
        add_quad_to_group(
            &mut groups,
            Some([0.0, 0.0, 50.0, 50.0]),
            vec![],
            None,
            quad2,
        );
        add_quad_to_group(&mut groups, None, vec![], None, quad3);
        assert_eq!(
            groups.len(),
            3,
            "quad3 must not coalesce into quad1's group"
        );
        assert_eq!(groups[2].quads[0].position[2], 3.0);
    }

    // ======================================================================
    // per_edge_border_quads
    // ======================================================================

    #[test]
    fn per_edge_border_returns_empty_for_uniform_border() {
        let style = Style::new().border(2.0, Color::RED);
        let quads = per_edge_border_quads(&style, 0.0, 0.0, 100.0, 100.0, 0.0, 1.0, 1.0);
        assert!(quads.is_empty());
    }

    #[test]
    fn per_edge_border_returns_empty_for_no_borders() {
        let style = Style::new();
        let quads = per_edge_border_quads(&style, 0.0, 0.0, 100.0, 100.0, 0.0, 1.0, 1.0);
        assert!(quads.is_empty());
    }

    #[test]
    fn per_edge_border_generates_quads_for_mixed_borders() {
        let mut style = Style::new();
        style.border_top = Some((2.0, Color::RED));
        style.border_bottom = Some((3.0, Color::BLUE));

        let quads = per_edge_border_quads(&style, 10.0, 20.0, 100.0, 80.0, 0.0, 1.0, 1.0);
        assert_eq!(quads.len(), 2);

        // Top border: at (10, 20), width=100, height=2
        assert_eq!(quads[0].position[0], 10.0);
        assert_eq!(quads[0].position[1], 20.0);
        assert_eq!(quads[0].size, [100.0, 2.0]);

        // Bottom border: at (10, 20+80-3=97), width=100, height=3
        assert_eq!(quads[1].position[0], 10.0);
        assert_eq!(quads[1].position[1], 97.0);
        assert_eq!(quads[1].size, [100.0, 3.0]);
    }

    #[test]
    fn per_edge_border_applies_opacity() {
        let mut style = Style::new();
        style.border_left = Some((4.0, Color::RED));

        let quads = per_edge_border_quads(&style, 0.0, 0.0, 100.0, 100.0, 0.0, 0.5, 1.0);
        assert_eq!(quads.len(), 1);
        assert!((quads[0].style.background.a - 0.5).abs() < 0.01);
    }

    // ======================================================================
    // apply_opacity_to_borders
    // ======================================================================

    #[test]
    fn apply_opacity_to_borders_scales_alpha() {
        let mut style = Style::new();
        style.border_top = Some((2.0, Color::RED));
        style.border_right = Some((2.0, Color::BLUE));

        apply_opacity_to_borders(&mut style, 0.5);

        assert!((style.border_top.unwrap().1.a - 0.5).abs() < 0.01);
        assert!((style.border_right.unwrap().1.a - 0.5).abs() < 0.01);
    }

    #[test]
    fn apply_opacity_to_borders_no_borders_no_crash() {
        let mut style = Style::new();
        apply_opacity_to_borders(&mut style, 0.5); // Should not panic
    }

    // ======================================================================
    // generate_quads (through ViewTree API)
    // ======================================================================

    #[test]
    fn generate_quads_child_inherits_parent_z() {
        let child = View::new().with_style(|s| {
            s.width(50.0)
                .height(50.0)
                .background(Color::RED)
                .z_index(1.0)
        });
        let parent = View::new()
            .with_style(|s| {
                s.width(200.0)
                    .height(200.0)
                    .background(Color::BLUE)
                    .z_index(10.0)
            })
            .child(child);

        let mut tree = super::ViewTree::new(parent).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let quads = tree.generate_quads();
        assert_eq!(quads.len(), 2);

        // Parent z=10, child z=10+1=11
        // After sorting: parent (z=10) first, then child (z=11)
        assert_eq!(quads[0].position[2], 10.0);
        assert_eq!(quads[1].position[2], 11.0);
    }

    #[test]
    fn generate_quads_no_quad_for_transparent_view() {
        let view = View::new().with_style(|s| s.width(100.0).height(100.0));
        let mut tree = super::ViewTree::new(view).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let quads = tree.generate_quads();
        assert!(quads.is_empty());
    }

    #[test]
    fn generate_quads_outline_renders_behind() {
        let view = View::new().with_style(|s| {
            s.width(100.0)
                .height(100.0)
                .background(Color::WHITE)
                .outline(2.0, Color::BLUE)
        });
        let mut tree = super::ViewTree::new(view).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let quads = tree.generate_quads();
        assert_eq!(quads.len(), 2);

        // After z-sort: main quad at z=0.0, outline at z=0.001
        // Outline quad should be second (higher z = renders on top in z-buffer)
        assert!(quads[1].position[2] > quads[0].position[2]);
    }

    #[test]
    fn generate_clipped_quads_overflow_hidden_clips_children() {
        let child = View::new().with_style(|s| s.width(200.0).height(200.0).background(Color::RED));
        let parent = View::new()
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s.background = Color::BLUE;
                s.overflow = crate::api::Overflow::Hidden;
                s
            })
            .child(child);

        let mut tree = super::ViewTree::new(parent).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let groups = tree.generate_clipped_quads();

        // Parent is unclipped, child gets clip_rect from parent's overflow:hidden
        let clipped_groups: Vec<_> = groups.iter().filter(|g| g.clip_rect.is_some()).collect();
        assert!(!clipped_groups.is_empty());
        assert_eq!(clipped_groups[0].clip_rect, Some([0.0, 0.0, 100.0, 100.0]));
    }

    #[test]
    fn clipped_quads_with_render_transform_offset_preserves_children() {
        // Regression: when a ViewTree has a RenderTransform offset AND an
        // overflow:hidden container, the visibility culling compared child
        // positions in pre-transform space against clip rects in post-transform
        // space, causing all children to be incorrectly culled.
        let child = View::new().with_style(|s| s.width(80.0).height(80.0).background(Color::RED));
        let parent = View::new()
            .with_style(|mut s| {
                s.width = 200.0.into();
                s.height = 200.0.into();
                s.background = Color::BLUE;
                s.overflow = crate::api::Overflow::Hidden;
                s
            })
            .child(child);

        let mut tree = super::ViewTree::new(parent).expect("tree");
        tree.compute_layout(800.0, 600.0).unwrap();
        tree.set_transform(crate::layout::RenderTransform::with_offset(500.0, 0.0));

        let groups = tree.generate_clipped_quads();

        // Should produce quads for both parent and child (child is inside parent bounds)
        let total_quads: usize = groups.iter().map(|g| g.quads.len()).sum();
        assert_eq!(
            total_quads, 2,
            "child inside overflow:hidden parent must not be culled by RenderTransform offset"
        );

        // Clip rect should be in post-transform space
        let clipped: Vec<_> = groups.iter().filter(|g| g.clip_rect.is_some()).collect();
        assert!(!clipped.is_empty());
        assert_eq!(clipped[0].clip_rect, Some([500.0, 0.0, 200.0, 200.0]));
    }

    // ======================================================================
    // generate_outline_quad
    // ======================================================================

    #[test]
    fn outline_quad_expanded_by_offset() {
        let mut quads = Vec::new();
        let style = Style::new().outline(3.0, Color::BLUE).outline_offset(5.0);

        generate_outline_quad(&style, 10.0, 20.0, 100.0, 50.0, 0.0, 1.0, 1.0, &mut quads);
        assert_eq!(quads.len(), 1);

        let total_offset = 5.0 + 3.0 / 2.0; // offset + width/2 = 6.5
        let (outline_z, outline) = &quads[0];
        assert!(*outline_z > 0.0);
        assert!((outline.position[0] - (10.0 - total_offset)).abs() < 0.01);
        assert!((outline.position[1] - (20.0 - total_offset)).abs() < 0.01);
        assert!((outline.size[0] - (100.0 + total_offset * 2.0)).abs() < 0.01);
        assert!((outline.size[1] - (50.0 + total_offset * 2.0)).abs() < 0.01);
    }

    #[test]
    fn outline_quad_not_generated_for_zero_width() {
        let mut quads = Vec::new();
        let style = Style::new();

        generate_outline_quad(&style, 0.0, 0.0, 100.0, 50.0, 0.0, 1.0, 1.0, &mut quads);
        assert!(quads.is_empty());
    }

    #[test]
    fn outline_quad_not_generated_for_transparent_color() {
        let mut quads = Vec::new();
        let style = Style::new().outline(2.0, Color::TRANSPARENT);

        generate_outline_quad(&style, 0.0, 0.0, 100.0, 50.0, 0.0, 1.0, 1.0, &mut quads);
        assert!(quads.is_empty());
    }

    // ==========================================================================
    // Deferred Shape Resolution Tests
    // ==========================================================================

    #[test]
    fn resolve_deferred_shape_sets_polygon_shape() {
        use crate::api::{CalloutConfig, Edge, Shape};

        let config = CalloutConfig::new(Edge::Bottom).corner_radius(6.0);
        let mut style = Style::new().callout(config).background(Color::WHITE);

        // Before resolution, shape is still the default (RoundedRect)
        assert_eq!(style.shape, Shape::RoundedRect);
        assert!(style.deferred_shape.is_some());

        // Resolve with known dimensions
        resolve_deferred_shape(&mut style, 200.0, 100.0);

        // After resolution, shape is a polygon and deferred_shape is cleared
        assert!(style.deferred_shape.is_none());
        assert_eq!(style.shape.shape_type_id(), 2); // Polygon
        assert_eq!(style.shape.vertex_count(), 7);

        // Should match direct build
        let expected = config.build(200.0, 100.0);
        assert_eq!(style.shape, expected);
    }

    #[test]
    fn resolve_deferred_shape_noop_when_none() {
        use crate::api::Shape;

        let mut style = Style::new().background(Color::RED);

        // No deferred shape set
        assert!(style.deferred_shape.is_none());
        assert_eq!(style.shape, Shape::RoundedRect);

        // Resolution should be a no-op
        resolve_deferred_shape(&mut style, 100.0, 50.0);
        assert_eq!(style.shape, Shape::RoundedRect);
    }

    #[test]
    fn resolve_deferred_shape_preserves_other_style_properties() {
        use crate::api::{CalloutConfig, Edge};

        let config = CalloutConfig::new(Edge::Top).pointer_size(16.0, 10.0);
        let mut style = Style::new()
            .callout(config)
            .background(Color::BLUE)
            .corner_radius(8.0)
            .padding(12.0);

        resolve_deferred_shape(&mut style, 150.0, 80.0);

        // Shape resolved, but other style properties are unchanged
        assert_eq!(style.background, Color::BLUE);
        assert_eq!(style.corner_radii, [8.0, 8.0, 8.0, 8.0]);
        assert_eq!(style.padding, [12.0, 12.0, 12.0, 12.0]);
    }

    #[test]
    fn deferred_shape_resolves_in_generate_quads() {
        use crate::api::{CalloutConfig, Edge};

        let view = View::new().with_style(|s| {
            s.callout(CalloutConfig::new(Edge::Bottom).corner_radius(4.0))
                .background(Color::WHITE)
                .width(200.0)
                .height(100.0)
        });

        let mut tree = super::ViewTree::new(view).expect("tree");
        tree.compute_layout(200.0, 100.0).unwrap();

        let quads = generate_quads(&tree, false);
        assert_eq!(quads.len(), 1);

        // The quad should have a resolved polygon shape, not the default RoundedRect
        let quad = &quads[0];
        assert_eq!(quad.style.shape.shape_type_id(), 2); // Polygon
        assert_eq!(quad.style.shape.vertex_count(), 7);
        // Deferred shape should be cleared after resolution
        assert!(quad.style.deferred_shape.is_none());
    }

    #[test]
    fn deferred_shape_resolves_in_animated_quads() {
        use crate::api::{CalloutConfig, Edge};

        let view = View::new().with_style(|s| {
            s.callout(CalloutConfig::new(Edge::Top).corner_radius(6.0))
                .background(Color::WHITE)
                .width(150.0)
                .height(80.0)
        });

        let mut tree = super::ViewTree::new(view).expect("tree");
        tree.compute_layout(150.0, 80.0).unwrap();
        let state = InteractionContext::new();

        let quads = generate_animated_quads(&tree, &state, false);
        assert_eq!(quads.len(), 1);

        let quad = &quads[0];
        assert_eq!(quad.style.shape.shape_type_id(), 2); // Polygon
        assert_eq!(quad.style.shape.vertex_count(), 7);
        assert!(quad.style.deferred_shape.is_none());
    }

    // ======================================================================
    // subtree_scale
    // ======================================================================

    #[test]
    fn subtree_scale_doubles_child_size() {
        let child = View::new().with_style(|s| s.width(100.0).height(50.0).background(Color::RED));
        let parent = View::new()
            .with_style(|s| s.width(400.0).height(300.0).subtree_scale(2.0))
            .child(child);

        let mut tree = ViewTree::new(parent).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let quads = generate_quads(&tree, false);
        assert_eq!(quads.len(), 1);
        // Child 100x50 under scale(2.0) → 200x100
        assert!(
            (quads[0].size[0] - 200.0).abs() < 0.01,
            "width={}",
            quads[0].size[0]
        );
        assert!(
            (quads[0].size[1] - 100.0).abs() < 0.01,
            "height={}",
            quads[0].size[1]
        );
    }

    #[test]
    fn subtree_scale_doubles_child_position() {
        let child = View::new().with_style(|s| s.width(50.0).height(50.0).background(Color::RED));
        // Parent with padding to create a layout offset for the child
        let parent = View::new()
            .with_style(|s| {
                s.width(400.0)
                    .height(300.0)
                    .padding(10.0)
                    .subtree_scale(2.0)
            })
            .child(child);

        let mut tree = ViewTree::new(parent).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let quads = generate_quads(&tree, false);
        assert_eq!(quads.len(), 1);
        // Child at layout offset (10,10) under scale(2.0) → position (20,20)
        assert!(
            (quads[0].position[0] - 20.0).abs() < 0.01,
            "x={}",
            quads[0].position[0]
        );
        assert!(
            (quads[0].position[1] - 20.0).abs() < 0.01,
            "y={}",
            quads[0].position[1]
        );
    }

    #[test]
    fn subtree_scale_cascades_multiplicatively() {
        let grandchild =
            View::new().with_style(|s| s.width(100.0).height(50.0).background(Color::RED));
        let child = View::new()
            .with_style(|s| s.width(200.0).height(100.0).subtree_scale(0.5))
            .child(grandchild);
        let parent = View::new()
            .with_style(|s| s.width(400.0).height(300.0).subtree_scale(2.0))
            .child(child);

        let mut tree = ViewTree::new(parent).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let quads = generate_quads(&tree, false);
        assert_eq!(quads.len(), 1);
        // parent 2.0 * child 0.5 = effective 1.0 for grandchild
        // Grandchild is 100x50 with effective scale 1.0
        assert!(
            (quads[0].size[0] - 100.0).abs() < 0.01,
            "width={}",
            quads[0].size[0]
        );
        assert!(
            (quads[0].size[1] - 50.0).abs() < 0.01,
            "height={}",
            quads[0].size[1]
        );
    }

    #[test]
    fn subtree_scale_scales_corner_radii() {
        let child = View::new().with_style(|s| {
            s.width(100.0)
                .height(100.0)
                .background(Color::RED)
                .corner_radius(8.0)
        });
        let parent = View::new()
            .with_style(|s| s.width(400.0).height(300.0).subtree_scale(3.0))
            .child(child);

        let mut tree = ViewTree::new(parent).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let quads = generate_quads(&tree, false);
        assert_eq!(quads.len(), 1);
        // corner_radius(8) under scale(3.0) → 24.0
        for r in &quads[0].style.corner_radii {
            assert!((*r - 24.0).abs() < 0.01, "radius={}", r);
        }
    }

    #[test]
    fn subtree_scale_one_is_noop() {
        // Without subtree_scale
        let child1 = View::new().with_style(|s| {
            s.width(100.0)
                .height(50.0)
                .background(Color::RED)
                .corner_radius(8.0)
        });
        let parent_no_scale = View::new()
            .with_style(|s| s.width(400.0).height(300.0))
            .child(child1);

        let mut tree1 = ViewTree::new(parent_no_scale).expect("tree");
        tree1.compute_layout(400.0, 300.0).unwrap();
        let quads1 = generate_quads(&tree1, false);

        // With subtree_scale(1.0)
        let child2 = View::new().with_style(|s| {
            s.width(100.0)
                .height(50.0)
                .background(Color::RED)
                .corner_radius(8.0)
        });
        let parent_scale_one = View::new()
            .with_style(|s| s.width(400.0).height(300.0).subtree_scale(1.0))
            .child(child2);

        let mut tree2 = ViewTree::new(parent_scale_one).expect("tree");
        tree2.compute_layout(400.0, 300.0).unwrap();
        let quads2 = generate_quads(&tree2, false);

        assert_eq!(quads1.len(), quads2.len());
        assert_eq!(quads1[0].size, quads2[0].size);
        assert_eq!(quads1[0].position, quads2[0].position);
        assert_eq!(quads1[0].style.corner_radii, quads2[0].style.corner_radii);
    }
}

//! Quad generation functions for ViewTree.
//!
//! This module contains free functions for generating quads from a ViewTree,
//! extracted from view_tree.rs for maintainability. All functions take
//! `&ViewTree` as a parameter and the public API remains on ViewTree itself.

#![allow(clippy::too_many_arguments)]
#![allow(clippy::type_complexity)]

use crate::api::{
    ContinuousAnimation, ForeignTextureId, ImageFit, Quad, RasterImageSource, Style,
    SvgImageSource, View, ViewId,
};

use super::interaction_state::InteractionContext;
use super::types::{
    AlphaMaskRegion, ClipRegion, ClippedQuadGroup, FilterRegion, Rect, TraversalPosition,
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
        ContinuousAnimation::Shake {
            frequency,
            amplitude,
            angle,
            phase,
        } => {
            // Translation and rotation run a quarter-cycle apart (sin vs cos)
            // so a combined shake wobbles instead of sliding in one axis.
            // `phase` (in turns) lets sibling elements desync.
            let w = std::f32::consts::TAU * (frequency * time + phase);
            style.translation[0] += amplitude * w.sin();
            style.rotation += angle.to_radians() * w.cos();
        }
    }
}

#[cfg(test)]
mod shake_tests {
    use super::*;

    #[test]
    fn shake_translates_within_amplitude_and_rotates_within_angle() {
        let anim = ContinuousAnimation::Shake {
            frequency: 3.0,
            amplitude: 6.0,
            angle: 4.0,
            phase: 0.0,
        };
        let max_rot = 4.0_f32.to_radians();
        // Sweep a full second; offsets must stay inside their peaks.
        for i in 0..=240 {
            let t = i as f32 / 240.0;
            let mut style = Style::default();
            apply_continuous_animation(&mut style, &anim, t);
            assert!(style.translation[0].abs() <= 6.0 + 1e-4);
            assert!(style.rotation.abs() <= max_rot + 1e-4);
        }
    }

    #[test]
    fn shake_components_are_a_quarter_cycle_apart() {
        // At t=0, phase=0: translation = amplitude*sin(0) = 0,
        // rotation = angle*cos(0) = max. They peak at different times.
        let anim = ContinuousAnimation::Shake {
            frequency: 1.0,
            amplitude: 10.0,
            angle: 8.0,
            phase: 0.0,
        };
        let mut style = Style::default();
        apply_continuous_animation(&mut style, &anim, 0.0);
        assert!(
            style.translation[0].abs() < 1e-4,
            "translation starts at rest"
        );
        assert!(
            (style.rotation - 8.0_f32.to_radians()).abs() < 1e-4,
            "rotation starts at its peak"
        );
    }

    #[test]
    fn shake_phase_offset_desyncs_siblings() {
        let base = |phase| ContinuousAnimation::Shake {
            frequency: 2.0,
            amplitude: 5.0,
            angle: 0.0,
            phase,
        };
        let mut a = Style::default();
        let mut b = Style::default();
        apply_continuous_animation(&mut a, &base(0.0), 0.1);
        apply_continuous_animation(&mut b, &base(0.5), 0.1);
        assert!(
            (a.translation[0] - b.translation[0]).abs() > 1e-3,
            "a half-turn phase offset must move siblings differently"
        );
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
                camera: None,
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
        ..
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
    let (tx, ty, tw, th, opacity) = if let Some(transform) = tree.effective_render_transform() {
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
                camera: None,
            },
            opacity,
            viewports,
        );
    }
}

// ==========================================================================
// Image Source Resolution
// ==========================================================================

/// A request to rasterize a view's SVG source at its laid-out physical size.
///
/// Produced by [`ViewTree::collect_svg_image_requests`]. The image resolve
/// pass rasterizes each request (or hits its content+size cache) and writes
/// the textures back via [`ViewTree::apply_image_textures`].
#[derive(Debug, Clone)]
pub struct SvgImageRequest {
    /// The view carrying the SVG source.
    pub view_id: ViewId,
    /// The SVG source to rasterize.
    pub source: SvgImageSource,
    /// Target width in physical pixels.
    pub width: u32,
    /// Target height in physical pixels.
    pub height: u32,
}

/// A request to decode a view's raster image source.
///
/// Produced by [`ViewTree::collect_raster_image_requests`]. The image resolve
/// pass decodes each request to the size its box needs (or hits its content
/// cache) and writes the textures back via
/// [`ViewTree::apply_image_textures`].
#[derive(Debug, Clone)]
pub struct RasterImageRequest {
    /// The view carrying the raster source.
    pub view_id: ViewId,
    /// The encoded image to decode.
    pub source: RasterImageSource,
    /// Width of the view's box in physical pixels.
    pub width: u32,
    /// Height of the view's box in physical pixels.
    pub height: u32,
    /// How the texture maps to that box, which decides how much of the image
    /// has to survive the downscale.
    pub fit: ImageFit,
}

impl ViewTree {
    /// Collects one decode request per view that has a raster image source,
    /// from the main tree, every overlay tree, and both screens of an
    /// in-flight [`ScreenTransition`](super::ScreenTransition).
    pub fn collect_raster_image_requests(&self, scale: f32) -> Vec<RasterImageRequest> {
        let mut requests = Vec::new();
        self.collect_raster_image_requests_into(scale, &mut requests);
        requests
    }

    fn collect_raster_image_requests_into(
        &self,
        scale: f32,
        requests: &mut Vec<RasterImageRequest>,
    ) {
        if self.has_root_node() {
            collect_raster_requests_recursive(self, self.root(), 1.0, scale, requests);
        }
        for layer in self.overlays() {
            layer
                .tree
                .collect_raster_image_requests_into(scale, requests);
        }
        if let Some(screens) = self.screen_transition.as_deref() {
            screens
                .outgoing
                .collect_raster_image_requests_into(scale, requests);
            screens
                .incoming
                .collect_raster_image_requests_into(scale, requests);
        }
    }

    /// Collects one rasterization request per view that has an SVG source and
    /// a non-zero laid-out size, from the main tree, every overlay tree, and
    /// both screens of an in-flight
    /// [`ScreenTransition`](super::ScreenTransition). Sizes are physical
    /// pixels: the laid-out size scaled by ancestor `subtree_scale` and the
    /// given DPI `scale`.
    pub fn collect_svg_image_requests(&self, scale: f32) -> Vec<SvgImageRequest> {
        let mut requests = Vec::new();
        self.collect_svg_image_requests_into(scale, &mut requests);
        requests
    }

    fn collect_svg_image_requests_into(&self, scale: f32, requests: &mut Vec<SvgImageRequest>) {
        if self.has_root_node() {
            collect_svg_requests_recursive(self, self.root(), 1.0, scale, requests);
        }
        for layer in self.overlays() {
            layer.tree.collect_svg_image_requests_into(scale, requests);
        }
        // The two screens render from their live styles every frame, so they
        // need the same per-frame resolve the main tree gets — without it an
        // SVG icon composites as the bare background rect its texture tints.
        if let Some(screens) = self.screen_transition.as_deref() {
            screens
                .outgoing
                .collect_svg_image_requests_into(scale, requests);
            screens
                .incoming
                .collect_svg_image_requests_into(scale, requests);
        }
    }

    /// Writes resolved image textures (SVG or raster) into their views' styles
    /// (`texture`, `texture_mix = 1`, and the SVG source's template flag) so
    /// the normal image quad path renders them. Walks the main tree, every
    /// overlay tree, and both screens of an in-flight transition, mirroring
    /// the request collectors.
    ///
    /// Returns whether any style actually changed — a steady-state frame
    /// re-applies the same cached textures and reports `false`.
    pub fn apply_image_textures(
        &mut self,
        resolved: &std::collections::HashMap<ViewId, crate::api::TextureId>,
    ) -> bool {
        if resolved.is_empty() {
            return false;
        }
        // Keys whose cached scene fragment was drawn before this texture
        // existed.
        let mut dirtied = Vec::new();
        let mut changed =
            apply_image_textures_recursive(self.root_mut(), resolved, None, &mut dirtied);
        for layer in self.overlays_mut() {
            changed |= layer.tree.apply_image_textures(resolved);
        }
        let screens_changed = match self.screen_transition.as_deref_mut() {
            Some(screens) => {
                let changed = screens.outgoing.apply_image_textures(resolved)
                    | screens.incoming.apply_image_textures(resolved);
                // The screens' pixels just changed, so anything cached from
                // them (a snapshot of a screen's rendered image) is stale.
                if changed {
                    screens.mark_content_changed();
                }
                changed
            }
            None => false,
        };
        // Screen-synced morphs froze their endpoints during the layout pass,
        // before this one could rasterize anything — so the freeze that just
        // went stale has to be retaken against the resolved styles, in this
        // same frame, or the heroes fly showing bare template rects.
        if screens_changed {
            self.rebind_screen_morph_fragments();
        }
        let changed = changed | screens_changed;
        if changed {
            // The fragment cache's visual hash is recorded during the rebuild
            // and this pass runs after it, so a texture written now is
            // invisible to the hash already taken — and with no rebuild to
            // follow, nothing ever disagrees with it again.
            self.record_content_change_after_rebuild(dirtied.iter().map(|k| k.as_ref()));
        }
        changed
    }
}

fn collect_svg_requests_recursive(
    tree: &ViewTree,
    view: &View,
    accumulated_scale: f32,
    dpi_scale: f32,
    requests: &mut Vec<SvgImageRequest>,
) {
    if let Some(source) = view.svg_image.as_ref()
        && let Some(node) = tree.get_node_for_view(view.id())
        && let Ok(layout) = tree.get_layout(node)
    {
        let width = (layout.size.width * accumulated_scale * dpi_scale).round() as u32;
        let height = (layout.size.height * accumulated_scale * dpi_scale).round() as u32;
        if width > 0 && height > 0 {
            requests.push(SvgImageRequest {
                view_id: view.id(),
                source: source.clone(),
                width,
                height,
            });
        }
    }
    let child_scale = accumulated_scale * view.style.subtree_scale;
    for child in &view.children {
        collect_svg_requests_recursive(tree, child, child_scale, dpi_scale, requests);
    }
}

fn collect_raster_requests_recursive(
    tree: &ViewTree,
    view: &View,
    accumulated_scale: f32,
    dpi_scale: f32,
    requests: &mut Vec<RasterImageRequest>,
) {
    if let Some(source) = view.raster_image.as_ref() {
        // A view with no layout node yet still decodes, at the smallest step:
        // an image that never resolves is worse than one that resolves coarse
        // and sharpens on the next pass.
        let (width, height) = tree
            .get_node_for_view(view.id())
            .and_then(|node| tree.get_layout(node).ok())
            .map_or((0, 0), |layout| {
                (
                    (layout.size.width * accumulated_scale * dpi_scale).round() as u32,
                    (layout.size.height * accumulated_scale * dpi_scale).round() as u32,
                )
            });
        requests.push(RasterImageRequest {
            view_id: view.id(),
            source: source.clone(),
            width,
            height,
            fit: view.style.image_fit,
        });
    }
    let child_scale = accumulated_scale * view.style.subtree_scale;
    for child in &view.children {
        collect_raster_requests_recursive(tree, child, child_scale, dpi_scale, requests);
    }
}

/// Returns whether any view's style changed. A view holds one image source,
/// so the template flag is the SVG source's when that is the one set, and
/// off for a raster image.
/// Writes each resolved texture into its view's style, collecting the nearest
/// keyed ancestor of every view that actually changed so the caller can
/// invalidate their cached fragments.
///
/// The nearest *keyed* ancestor rather than the view itself: an unkeyed image
/// is drawn into the fragment its closest keyed ancestor owns, and that is the
/// entry that would replay without it.
fn apply_image_textures_recursive(
    view: &mut View,
    resolved: &std::collections::HashMap<ViewId, crate::api::TextureId>,
    nearest_key: Option<&std::borrow::Cow<'static, str>>,
    dirtied: &mut Vec<std::borrow::Cow<'static, str>>,
) -> bool {
    let mut changed = false;
    if let Some(&texture) = resolved.get(&view.id()) {
        let template = view
            .svg_image
            .as_ref()
            .is_some_and(|source| source.template);
        changed = view.style.texture != texture
            || view.style.texture_mix != 1.0
            || view.style.texture_is_template != template;
        view.style.texture = texture;
        view.style.texture_mix = 1.0;
        view.style.texture_is_template = template;
    }
    let own_key = view.key.clone();
    let key = own_key.as_ref().or(nearest_key);
    if changed && let Some(key) = key {
        dirtied.push(key.clone());
    }
    for child in &mut view.children {
        changed |= apply_image_textures_recursive(child, resolved, key, dirtied);
    }
    changed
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
                camera: None,
            },
            &mut quads_with_z,
            apply_transform,
        );
    }
    // Sort by z_index using stable sort to maintain tree order for equal z values
    quads_with_z.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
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
    // The flat path does not fold the NodeTransform substrate (offset / scale
    // / partial opacity live on the clipped path), but full invisibility is
    // path-independent: a view suppressed to opacity 0 — a shared-element
    // morph hiding its live destination — renders nothing anywhere.
    if tree
        .get_node_transform(view.id())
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
    let base_width = layout.size.width * accumulated_scale;
    let base_height = layout.size.height * accumulated_scale;

    // Apply render transform if present AND requested
    let (x, y, width, height, opacity_mult, scale) = if apply_transform {
        if let Some(transform) = tree.effective_render_transform() {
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

    // Perspective: this view's own quads take the inherited camera; its
    // children inherit the view's own declaration, if any (nearest wins).
    let camera = pos.camera;
    let child_camera = pos.child_camera(style, x, y, width, height, combined_scale);

    // Effective z is this view's z_index plus all ancestors' z_indices
    let effective_z = parent_z + style.z_index;

    let paints = style.paints();
    let has_outline = style.outline_width > 0.0 && style.outline_color.a > 0.0;

    if paints || has_outline {
        let mut quad_style = style.clone();
        // Resolve deferred shape now that layout dimensions are known
        resolve_deferred_shape(&mut quad_style, width, height);
        // Apply opacity transform to per-edge border colors
        quad_style.background.a *= opacity_mult;
        apply_opacity_to_borders(&mut quad_style, opacity_mult);
        apply_opacity_to_shadows(&mut quad_style, opacity_mult);
        apply_opacity_to_gradients(&mut quad_style, opacity_mult);
        apply_transform_to_outline(&mut quad_style, opacity_mult, combined_scale);
        // Scale corner radii by combined scale (render transform + subtree scale)
        for radius in &mut quad_style.corner_radii {
            *radius *= combined_scale;
        }

        let main_quad = Quad {
            position: [x, y, effective_z],
            size: [width, height],
            style: quad_style,
            render_layer: Default::default(),
            camera,
        };
        // Emitted whether or not the element paints: an outline on an
        // invisible element is legal, as in CSS, and how hit areas get debugged.
        let outline_quad = main_quad.outline_clone();
        if paints {
            quads.push((effective_z, main_quad));
        }
        if let Some(outline_quad) = outline_quad {
            quads.push((outline_quad.position[2], outline_quad));
        }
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
        camera,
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
                camera: child_camera,
            },
            quads,
            apply_transform,
        );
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
                camera: None,
            },
            &mut quads_with_z,
            apply_transform,
        );
    }
    // Sort by z_index using stable sort to maintain tree order for equal z values
    quads_with_z.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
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
    let base_width = layout.size.width * accumulated_scale;
    let base_height = layout.size.height * accumulated_scale;

    // Apply render transform if present AND requested
    let (x, y, width, height, opacity_mult, scale) = if apply_transform {
        if let Some(transform) = tree.effective_render_transform() {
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

    // Perspective: this view's own quads take the inherited camera; its
    // children inherit the view's own declaration, if any (nearest wins).
    let camera = pos.camera;
    let child_camera = pos.child_camera(&effective_style, x, y, width, height, combined_scale);

    // Apply render transform to style
    effective_style.background.a *= opacity_mult;
    apply_opacity_to_borders(&mut effective_style, opacity_mult);
    apply_opacity_to_shadows(&mut effective_style, opacity_mult);
    apply_opacity_to_gradients(&mut effective_style, opacity_mult);
    apply_transform_to_outline(&mut effective_style, opacity_mult, combined_scale);
    for radius in &mut effective_style.corner_radii {
        *radius *= combined_scale;
    }

    // Effective z is this view's z_index plus all ancestors' z_indices
    let effective_z = parent_z + effective_style.z_index;

    // Inject ripple/reveal data into the material if active
    let has_interaction_effects = inject_interaction_effects(&mut effective_style, view, state);

    let paints = effective_style.paints() || has_interaction_effects;

    // Generate per-edge border quads before consuming effective_style
    let edge_quads = if paints {
        per_edge_border_quads(
            &effective_style,
            x,
            y,
            width,
            height,
            effective_z,
            opacity_mult,
            accumulated_scale,
            camera,
        )
    } else {
        Vec::new()
    };

    let main_quad = Quad {
        position: [x, y, effective_z],
        size: [width, height],
        style: effective_style,
        render_layer: Default::default(),
        camera,
    };
    // Emitted whether or not the element paints: an outline on an invisible
    // element is legal, as in CSS, and how hit areas get debugged.
    let outline_quad = main_quad.outline_clone();

    if let Some(outline_quad) = outline_quad {
        quads.push((outline_quad.position[2], outline_quad));
    }

    if paints {
        quads.push((effective_z, main_quad));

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
                camera: child_camera,
            },
            quads,
            apply_transform,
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
    let (cx, cy) = if let Some(transform) = tree.effective_render_transform() {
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
///
/// Test-only: production grouping funnels through
/// [`add_quad_to_group_with_scroll_key`], which also tracks the scroll-container
/// key. This no-scroll-key convenience now exists solely for the grouping-logic
/// unit tests below.
#[cfg(test)]
pub(crate) fn add_quad_to_group(
    groups: &mut Vec<ClippedQuadGroup>,
    clip_rect: Option<[f32; 4]>,
    clip_shapes: Vec<ClipRegion>,
    alpha_mask: Option<AlphaMaskRegion>,
    quad: Quad,
) {
    add_quad_to_group_with_scroll_key(groups, clip_rect, clip_shapes, alpha_mask, None, quad, None);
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
    filter: Option<FilterRegion>,
    quad: Quad,
    scroll_container_key: Option<String>,
) {
    // Only check the last group — coalescing across clip-state boundaries
    // would break z-sorted paint order between groups. A filter never coalesces
    // with a different one: every filtered subtree is its own isolation layer,
    // and all quads within one subtree carry a byte-identical `FilterRegion`, so
    // exact equality both joins a subtree and separates distinct filters.
    if let Some(last) = groups.last_mut()
        && last.clip_rect == clip_rect
        && last.scroll_container_key == scroll_container_key
        && clip_shapes_match(&last.clip_shapes, &clip_shapes)
        && alpha_masks_match(&last.alpha_mask, &alpha_mask)
        && last.filter == filter
    {
        last.quads.push(quad);
        return;
    }

    groups.push(ClippedQuadGroup {
        clip_rect,
        clip_shapes,
        alpha_mask,
        filter,
        quads: vec![quad],
        overlay_index: None,
        screen_layer: None,
        shared_element: false,
        isolated_layer: None,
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
                && last.filter == group.filter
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
/// Folds a node's paint-time transform into its outline: the render-transform
/// scale into the band's lengths and the accumulated opacity into its colour.
/// The outline clone is built from the node's own quad afterwards, so this is
/// the one place the outline learns about either.
pub(super) fn apply_transform_to_outline(style: &mut Style, opacity_mult: f32, scale: f32) {
    style.outline_width *= scale;
    style.outline_offset *= scale;
    style.outline_color.a *= opacity_mult;
}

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

/// Applies an opacity multiplier to every gradient a style paints with — the
/// simple 2-colour fill, an inline multi-stop fill, and the border gradient.
///
/// Without this a faded view keeps its gradients at full strength while its
/// background, borders and shadows dim, so a gradient-filled or
/// gradient-bordered view stays visible through an exit animation. Group fades
/// that route through a `FadeLayer` composite the whole subtree and never
/// reach here.
pub(super) fn apply_opacity_to_gradients(style: &mut Style, opacity_mult: f32) {
    if opacity_mult >= 1.0 {
        return;
    }
    if style.gradient_enabled {
        style.gradient_start.a *= opacity_mult;
        style.gradient_end.a *= opacity_mult;
    }
    for gradient in [
        style.inline_gradient.as_deref_mut(),
        style.border_gradient.as_deref_mut(),
    ]
    .into_iter()
    .flatten()
    {
        let stop_count = (gradient.config[3] as usize).min(gradient.stop_colors.len());
        for stop in &mut gradient.stop_colors[..stop_count] {
            // Stops are premultiplied, so colour scales with alpha.
            for channel in stop.iter_mut() {
                *channel *= opacity_mult;
            }
        }
    }
}

/// Applies opacity multiplier to a style's box shadows — both the style list
/// and an inline material's copy (which wins at instance conversion). Without
/// this a faded or suppressed view's shadow would render at full strength.
/// Shadows referenced through a shared `material_id` are per-material, not
/// per-instance, and cannot be dimmed here.
pub(super) fn apply_opacity_to_shadows(style: &mut Style, opacity_mult: f32) {
    if opacity_mult >= 1.0 {
        return;
    }
    for shadow in &mut style.box_shadows {
        shadow.color.a *= opacity_mult;
    }
    if let Some(material) = style.inline_material.take() {
        let dimmed: Vec<crate::Shadow> = material
            .shadows()
            .iter()
            .map(|s| crate::Shadow {
                color: s.color.with_alpha(s.color.a * opacity_mult),
                ..*s
            })
            .collect();
        style.inline_material = Some(material.box_shadow(dimmed));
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
    camera: Option<crate::api::PerspectiveCamera>,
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
                camera,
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
        if style.shows_texture() {
            m = m
                .texture_scaled(style.texture, style.texture_mix, style.texture_scale)
                .texture_fit(style.image_fit);
            if style.texture_is_template {
                m = m.texture_template(true);
            }
        }
        if style.backdrop {
            let mut config =
                crate::compositor::BackdropConfig::default().blur_radius(style.backdrop_blur);
            if let Some(ramp) = style.backdrop_ramp {
                config = config.ramp(ramp);
            }
            m = m.backdrop_blur(config);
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

    /// A texture resolved after the rebuild must dirty the fragment that
    /// would otherwise be replayed without it.
    ///
    /// The visual hash that guards the fragment cache is recorded during the
    /// rebuild, and the resolve pass runs after it — so a texture written now
    /// is invisible to the hash already taken, and with no rebuild to follow,
    /// nothing ever disagrees with it again. Without this the image would
    /// never appear: a gallery of empty tiles that fills in only when
    /// something else drops the cache, like a resize.
    #[test]
    fn a_resolved_texture_dirties_the_fragment_that_would_replay_without_it() {
        use crate::api::TextureId;
        use std::collections::HashMap;

        let photo = View::new().key("photo-image");
        let photo_id = photo.id();
        let tile = View::new().key("tile").child(photo);
        let mut tree = ViewTree::new(tile).expect("tree");
        tree.compute_layout(200.0, 200.0).expect("layout");
        tree.scene_cache_mut().clear_dirty_for_test();

        assert!(!tree.scene_cache_mut().is_dirty_for_test("photo-image"));

        let mut resolved = HashMap::new();
        resolved.insert(photo_id, TextureId(7));
        assert!(tree.apply_image_textures(&resolved));

        assert!(
            tree.scene_cache_mut().is_dirty_for_test("photo-image"),
            "the view that got the texture"
        );
        assert!(
            tree.scene_cache_mut().is_dirty_for_test("tile"),
            "and the keyed ancestor whose fragment contains it"
        );
    }

    /// A scroll container that caches its content renders it once into a
    /// texture, and that texture's epoch is the rebuild counter. The resolve
    /// pass runs after the rebuild and never bumps it, so the per-key
    /// fragment invalidation above cannot save the container: its subtree is
    /// not walked at all while the cache serves. The frame that resolves a
    /// texture has to bypass the content layers outright.
    #[test]
    fn a_resolved_texture_bypasses_the_content_layer_cache_for_one_frame() {
        use crate::api::{Overflow, TextureId};
        use std::collections::{HashMap, HashSet};

        let photo = View::new().key("photo-image");
        let photo_id = photo.id();
        let gallery = View::new()
            .key("gallery")
            .style(
                Style::new()
                    .width(200.0)
                    .height(200.0)
                    .column()
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true),
            )
            .child(photo);
        let mut tree = ViewTree::new(gallery).expect("tree");
        tree.compute_layout(200.0, 200.0).expect("layout");

        let state = InteractionContext::new();
        tree.generate_clipped_scene_with_cache(&state, 0.0, &HashSet::new());
        assert!(
            !tree.should_bypass_content_caches(&state),
            "steady state must serve the cache (precondition)"
        );

        let mut resolved = HashMap::new();
        resolved.insert(photo_id, TextureId(7));
        assert!(tree.apply_image_textures(&resolved));
        assert!(
            tree.should_bypass_content_caches(&state),
            "the frame that resolved the texture must re-render the container"
        );

        tree.generate_clipped_scene_with_cache(&state, 0.0, &HashSet::new());
        assert!(
            !tree.should_bypass_content_caches(&state),
            "and only that frame — the next one caches again"
        );
    }

    /// A node transform is the same shape of change as a resolved texture:
    /// written between the rebuild and the frame, so the content layer's
    /// epoch cannot see it. Dropping the key's fragment reaches nothing
    /// inside a container that is being blitted rather than walked — a
    /// panned photograph in a cached gallery would sit still.
    #[test]
    fn a_node_transform_bypasses_the_content_layer_cache_for_one_frame() {
        use crate::api::Overflow;
        use crate::layout::NodeTransform;
        use std::collections::HashSet;

        let photo = View::new().key("photo-image");
        let gallery = View::new()
            .key("gallery")
            .style(
                Style::new()
                    .width(200.0)
                    .height(200.0)
                    .column()
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true),
            )
            .child(photo);
        let mut tree = ViewTree::new(gallery).expect("tree");
        tree.compute_layout(200.0, 200.0).expect("layout");

        let state = InteractionContext::new();
        tree.generate_clipped_scene_with_cache(&state, 0.0, &HashSet::new());
        assert!(
            !tree.should_bypass_content_caches(&state),
            "steady state must serve the cache (precondition)"
        );

        let moved = NodeTransform {
            offset: (10.0, 0.0),
            ..NodeTransform::default()
        };
        assert!(tree.set_node_transform_by_key("photo-image", moved));
        assert!(
            tree.should_bypass_content_caches(&state),
            "the frame that moved the node must re-render the container"
        );

        tree.generate_clipped_scene_with_cache(&state, 0.0, &HashSet::new());
        assert!(
            !tree.should_bypass_content_caches(&state),
            "and only that frame — the next one caches again"
        );
    }

    /// An unkeyed image is drawn into its nearest keyed ancestor's fragment,
    /// so that is the entry that has to be dropped.
    #[test]
    fn an_unkeyed_image_dirties_its_keyed_ancestor() {
        use crate::api::TextureId;
        use std::collections::HashMap;

        let photo = View::new();
        let photo_id = photo.id();
        let tile = View::new().key("tile").child(photo);
        let mut tree = ViewTree::new(tile).expect("tree");
        tree.compute_layout(200.0, 200.0).expect("layout");
        tree.scene_cache_mut().clear_dirty_for_test();

        let mut resolved = HashMap::new();
        resolved.insert(photo_id, TextureId(7));
        tree.apply_image_textures(&resolved);

        assert!(tree.scene_cache_mut().is_dirty_for_test("tile"));
    }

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

        let mat = style.inline_material.unwrap().build().unwrap();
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

        let mat = style.inline_material.unwrap().build().unwrap();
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
        let mat = builder.box_shadow(Vec::new()).build().unwrap();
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
        let mat = style.inline_material.unwrap().build().unwrap();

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
        let mat = style.inline_material.unwrap().build().unwrap();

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
            camera: None,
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
            camera: None,
        };
        let quad2 = Quad {
            position: [10.0, 10.0, 0.0],
            size: [50.0, 50.0],
            style: Style::new().background(Color::BLUE),
            render_layer: Default::default(),
            camera: None,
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
            camera: None,
        };
        let quad2 = Quad {
            position: [10.0, 10.0, 0.0],
            size: [50.0, 50.0],
            style: Style::new().background(Color::BLUE),
            render_layer: Default::default(),
            camera: None,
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
                filter: None,
                quads: vec![Quad {
                    position: [0.0, 0.0, 0.0],
                    size: [100.0, 50.0],
                    style: Style::new().background(Color::RED),
                    render_layer: Default::default(),
                    camera: None,
                }],
                overlay_index: None,
                screen_layer: None,
                shared_element: false,
                isolated_layer: None,
                scroll_container_key: None,
            },
            ClippedQuadGroup {
                clip_rect: Some([0.0, 0.0, 100.0, 100.0]),
                clip_shapes: vec![],
                alpha_mask: None,
                filter: None,
                quads: vec![Quad {
                    position: [10.0, 10.0, 0.0],
                    size: [50.0, 50.0],
                    style: Style::new().background(Color::BLUE),
                    render_layer: Default::default(),
                    camera: None,
                }],
                overlay_index: None,
                screen_layer: None,
                shared_element: false,
                isolated_layer: None,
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
                filter: None,
                quads: vec![Quad {
                    position: [0.0, 0.0, 0.0],
                    size: [100.0, 50.0],
                    style: Style::new().background(Color::RED),
                    render_layer: Default::default(),
                    camera: None,
                }],
                overlay_index: None,
                screen_layer: None,
                shared_element: false,
                isolated_layer: None,
                scroll_container_key: None,
            },
            ClippedQuadGroup {
                clip_rect: None,
                clip_shapes: vec![],
                alpha_mask: None,
                filter: None,
                quads: vec![Quad {
                    position: [10.0, 10.0, 0.0],
                    size: [50.0, 50.0],
                    style: Style::new().background(Color::BLUE),
                    render_layer: Default::default(),
                    camera: None,
                }],
                overlay_index: None,
                screen_layer: None,
                shared_element: false,
                isolated_layer: None,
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
                filter: None,
                quads: vec![Quad {
                    position: [0.0, 0.0, 0.0],
                    size: [100.0, 50.0],
                    style: Style::new().background(Color::RED),
                    render_layer: Default::default(),
                    camera: None,
                }],
                overlay_index: None,
                screen_layer: None,
                shared_element: false,
                isolated_layer: None,
                scroll_container_key: None,
            },
            ClippedQuadGroup {
                clip_rect: Some([0.0, 0.0, 50.0, 50.0]),
                clip_shapes: vec![],
                alpha_mask: None,
                filter: None,
                quads: vec![Quad {
                    position: [10.0, 10.0, 0.0],
                    size: [30.0, 30.0],
                    style: Style::new().background(Color::GREEN),
                    render_layer: Default::default(),
                    camera: None,
                }],
                overlay_index: None,
                screen_layer: None,
                shared_element: false,
                isolated_layer: None,
                scroll_container_key: None,
            },
            ClippedQuadGroup {
                clip_rect: None,
                clip_shapes: vec![],
                alpha_mask: None,
                filter: None,
                quads: vec![Quad {
                    position: [20.0, 20.0, 0.0],
                    size: [60.0, 60.0],
                    style: Style::new().background(Color::BLUE),
                    render_layer: Default::default(),
                    camera: None,
                }],
                overlay_index: None,
                screen_layer: None,
                shared_element: false,
                isolated_layer: None,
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
            camera: None,
        };
        let quad2 = Quad {
            position: [0.0, 0.0, 2.0],
            size: [50.0, 50.0],
            style: Style::new().background(Color::GREEN),
            render_layer: Default::default(),
            camera: None,
        };
        let quad3 = Quad {
            position: [0.0, 0.0, 3.0],
            size: [60.0, 60.0],
            style: Style::new().background(Color::BLUE),
            render_layer: Default::default(),
            camera: None,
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
        let quads = per_edge_border_quads(&style, 0.0, 0.0, 100.0, 100.0, 0.0, 1.0, 1.0, None);
        assert!(quads.is_empty());
    }

    #[test]
    fn per_edge_border_returns_empty_for_no_borders() {
        let style = Style::new();
        let quads = per_edge_border_quads(&style, 0.0, 0.0, 100.0, 100.0, 0.0, 1.0, 1.0, None);
        assert!(quads.is_empty());
    }

    #[test]
    fn per_edge_border_generates_quads_for_mixed_borders() {
        let mut style = Style::new();
        style.border_top = Some((2.0, Color::RED));
        style.border_bottom = Some((3.0, Color::BLUE));

        let quads = per_edge_border_quads(&style, 10.0, 20.0, 100.0, 80.0, 0.0, 1.0, 1.0, None);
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

        let quads = per_edge_border_quads(&style, 0.0, 0.0, 100.0, 100.0, 0.0, 0.5, 1.0, None);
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
    fn apply_transform_to_outline_scales_lengths_and_dims_colour() {
        let mut style = Style::new().outline(2.0, Color::BLUE).outline_offset(3.0);
        apply_transform_to_outline(&mut style, 0.25, 1.5);
        assert!((style.outline_width - 3.0).abs() < 1e-6);
        assert!((style.outline_offset - 4.5).abs() < 1e-6);
        assert!((style.outline_color.a - 0.25).abs() < 1e-6);
        assert_eq!(style.outline_color.b, Color::BLUE.b);
    }

    #[test]
    fn apply_opacity_to_borders_no_borders_no_crash() {
        let mut style = Style::new();
        apply_opacity_to_borders(&mut style, 0.5); // Should not panic
    }

    // ======================================================================
    // apply_opacity_to_gradients
    // ======================================================================

    /// A fading view dimmed its background, borders and shadows but left every
    /// gradient at full strength, so a gradient-filled or gradient-bordered
    /// view stayed fully visible through a per-quad fade.
    #[test]
    fn apply_opacity_to_gradients_scales_every_gradient() {
        use crate::backend::gradients::Gradient;

        let opaque = |c: Color| c.with_alpha(1.0);
        let mut style = Style::new()
            .gradient(opaque(Color::RED), opaque(Color::BLUE))
            .inline_gradient(
                Gradient::linear(0.0)
                    .stop(opaque(Color::RED), 0.0)
                    .stop(opaque(Color::BLUE), 1.0)
                    .build(),
            )
            .border_gradient(
                2.0,
                Gradient::conic()
                    .stop(opaque(Color::GREEN), 0.0)
                    .stop(opaque(Color::RED), 1.0)
                    .build(),
            );

        apply_opacity_to_gradients(&mut style, 0.5);

        assert!((style.gradient_start.a - 0.5).abs() < 0.01);
        assert!((style.gradient_end.a - 0.5).abs() < 0.01);
        for gradient in [
            style.inline_gradient.as_deref().unwrap(),
            style.border_gradient.as_deref().unwrap(),
        ] {
            let count = gradient.config[3] as usize;
            for stop in &gradient.stop_colors[..count] {
                assert!(
                    (stop[3] - 0.5).abs() < 0.01,
                    "stop alpha should halve, got {}",
                    stop[3]
                );
            }
        }
    }

    /// Stops are premultiplied, so scaling alpha without scaling colour would
    /// leave the stop brighter than its own alpha allows — an over-bright
    /// fringe as the view fades.
    #[test]
    fn apply_opacity_to_gradients_keeps_stops_premultiplied() {
        use crate::backend::gradients::Gradient;

        let mut style = Style::new().border_gradient(
            2.0,
            Gradient::linear(0.0)
                .stop(Color::WHITE.with_alpha(1.0), 0.0)
                .stop(Color::WHITE.with_alpha(1.0), 1.0)
                .build(),
        );

        apply_opacity_to_gradients(&mut style, 0.25);

        let gradient = style.border_gradient.as_deref().unwrap();
        let count = gradient.config[3] as usize;
        for stop in &gradient.stop_colors[..count] {
            for channel in &stop[..3] {
                assert!(
                    (channel - stop[3]).abs() < 0.01,
                    "premultiplied white must keep rgb == a, got {stop:?}"
                );
            }
        }
    }

    /// The full-opacity case must be a no-op, not a rounding pass.
    #[test]
    fn apply_opacity_to_gradients_is_identity_at_full_opacity() {
        use crate::backend::gradients::Gradient;

        let build = || {
            Style::new().border_gradient(
                2.0,
                Gradient::conic()
                    .stop(Color::RED.with_alpha(1.0), 0.0)
                    .stop(Color::BLUE.with_alpha(0.5), 1.0)
                    .build(),
            )
        };
        let mut style = build();
        apply_opacity_to_gradients(&mut style, 1.0);

        assert_eq!(
            format!("{:?}", style.border_gradient),
            format!("{:?}", build().border_gradient)
        );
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
    // Outline clone
    // ======================================================================

    /// The clone carries the element's own shape and transform; the band is
    /// drawn on the element's SDF, so nothing about the geometry changes.
    #[test]
    fn outline_clone_is_the_element_marked_outline_only() {
        use crate::api::{OUTLINE_Z_LIFT, Shape};

        let view = View::new().with_style(|s| {
            s.width(100.0)
                .height(50.0)
                .background(Color::WHITE)
                .shape(Shape::Ellipse)
                .rotate(0.4)
                .transform_origin(0.1, 0.9)
                .outline(3.0, Color::BLUE)
                .outline_offset(5.0)
        });
        let mut tree = super::ViewTree::new(view).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let quads = tree.generate_quads();
        assert_eq!(quads.len(), 2);
        let (element, outline) = (&quads[0], &quads[1]);

        assert!(!element.style.outline_only);
        assert!(outline.style.outline_only);
        assert_eq!(outline.size, element.size);
        assert_eq!(outline.position[..2], element.position[..2]);
        assert!((outline.position[2] - (element.position[2] + OUTLINE_Z_LIFT)).abs() < 1e-6);
        assert!(matches!(outline.style.shape, Shape::Ellipse));
        assert_eq!(outline.style.rotation, 0.4);
        assert_eq!(outline.style.transform_origin, [0.1, 0.9]);
        assert_eq!(outline.style.outline_width, 3.0);
        assert_eq!(outline.style.outline_offset, 5.0);
        assert_eq!(outline.style.outline_color, Color::BLUE);
    }

    /// A render transform scales the band's lengths and dims its colour, the
    /// way it does the element's radii and background.
    #[test]
    fn outline_follows_the_render_transform() {
        let view = View::new().with_style(|s| {
            s.width(100.0)
                .height(50.0)
                .background(Color::WHITE)
                .outline(3.0, Color::BLUE)
                .outline_offset(5.0)
        });
        let mut tree = super::ViewTree::new(view).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        tree.set_transform(crate::layout::RenderTransform {
            scale: 2.0,
            opacity: 0.5,
            ..Default::default()
        });

        let quads = tree.generate_quads();
        let outline = quads
            .iter()
            .find(|q| q.style.outline_only)
            .expect("outline clone");
        assert_eq!(outline.size, [200.0, 100.0]);
        assert!((outline.style.outline_width - 6.0).abs() < 1e-6);
        assert!((outline.style.outline_offset - 10.0).abs() < 1e-6);
        assert!((outline.style.outline_color.a - 0.5).abs() < 1e-6);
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

    // ======================================================================
    // perspective camera cascade
    // ======================================================================

    #[test]
    fn perspective_child_inherits_containers_camera() {
        let child = View::new().with_style(|s| s.width(100.0).height(50.0).background(Color::RED));
        let parent = View::new()
            .with_style(|s| s.width(400.0).height(300.0).perspective(800.0))
            .child(child);

        let mut tree = ViewTree::new(parent).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let quads = generate_quads(&tree, false);
        assert_eq!(quads.len(), 1);
        let cam = quads[0].camera.expect("child quad should carry the camera");
        assert_eq!(cam.distance, 800.0);
        // Vanishing point defaults to the container's center.
        assert_eq!(cam.vanishing_point, [200.0, 150.0]);
    }

    #[test]
    fn perspective_containers_own_quad_is_not_projected() {
        // CSS: a container's perspective applies to descendants, not itself.
        let child = View::new().with_style(|s| s.width(100.0).height(50.0).background(Color::RED));
        let parent = View::new()
            .with_style(|s| {
                s.width(400.0)
                    .height(300.0)
                    .background(Color::BLUE)
                    .perspective(800.0)
            })
            .child(child);

        let mut tree = ViewTree::new(parent).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let quads = generate_quads(&tree, false);
        assert_eq!(quads.len(), 2);
        // Quads are z-sorted; parent (BLUE) first at equal z via tree order.
        assert!(quads[0].camera.is_none(), "container must not self-project");
        assert!(quads[1].camera.is_some(), "child must inherit the camera");
    }

    #[test]
    fn perspective_nearest_ancestor_wins() {
        let grandchild =
            View::new().with_style(|s| s.width(50.0).height(50.0).background(Color::RED));
        let inner = View::new()
            .with_style(|s| s.width(200.0).height(200.0).perspective(500.0))
            .child(grandchild);
        let outer = View::new()
            .with_style(|s| s.width(400.0).height(300.0).perspective(1000.0))
            .child(inner);

        let mut tree = ViewTree::new(outer).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let quads = generate_quads(&tree, false);
        assert_eq!(quads.len(), 1);
        let cam = quads[0].camera.expect("grandchild should carry a camera");
        assert_eq!(cam.distance, 500.0, "the nearer ancestor's camera must win");
    }

    #[test]
    fn perspective_distance_scales_with_subtree_scale() {
        // The camera distance is a length in the same px space as the
        // geometry it projects; a scaled subtree scales it equally so the
        // foreshortening ratio is scale-invariant.
        let child = View::new().with_style(|s| s.width(100.0).height(50.0).background(Color::RED));
        let container = View::new()
            .with_style(|s| s.width(200.0).height(200.0).perspective(800.0))
            .child(child);
        let root = View::new()
            .with_style(|s| s.width(400.0).height(300.0).subtree_scale(2.0))
            .child(container);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let quads = generate_quads(&tree, false);
        assert_eq!(quads.len(), 1);
        let cam = quads[0].camera.expect("child should carry a camera");
        assert_eq!(cam.distance, 1600.0);
    }

    #[test]
    fn perspective_origin_moves_the_vanishing_point() {
        let child = View::new().with_style(|s| s.width(100.0).height(50.0).background(Color::RED));
        let parent = View::new()
            .with_style(|s| {
                s.width(400.0)
                    .height(300.0)
                    .perspective(800.0)
                    .perspective_origin(0.5, 0.0)
            })
            .child(child);

        let mut tree = ViewTree::new(parent).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let quads = generate_quads(&tree, false);
        let cam = quads[0].camera.expect("child should carry a camera");
        // Top-center of the container's rect.
        assert_eq!(cam.vanishing_point, [200.0, 0.0]);
    }

    #[test]
    fn perspective_absent_leaves_quads_orthographic() {
        let child = View::new().with_style(|s| s.width(100.0).height(50.0).background(Color::RED));
        let parent = View::new()
            .with_style(|s| s.width(400.0).height(300.0))
            .child(child);

        let mut tree = ViewTree::new(parent).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let quads = generate_quads(&tree, false);
        assert!(quads[0].camera.is_none());
    }

    #[test]
    fn perspective_cascades_through_animated_walk() {
        use crate::layout::InteractionContext;

        let child = View::new().with_style(|s| s.width(100.0).height(50.0).background(Color::RED));
        let parent = View::new()
            .with_style(|s| s.width(400.0).height(300.0).perspective(800.0))
            .child(child);

        let mut tree = ViewTree::new(parent).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let state = InteractionContext::new();
        let quads = generate_animated_quads(&tree, &state, false);
        assert_eq!(quads.len(), 1);
        let cam = quads[0].camera.expect("animated walk must cascade too");
        assert_eq!(cam.distance, 800.0);
        assert_eq!(cam.vanishing_point, [200.0, 150.0]);
    }

    #[test]
    fn perspective_cascades_through_scene_walk() {
        use crate::layout::InteractionContext;

        let child = View::new().with_style(|s| s.width(100.0).height(50.0).background(Color::RED));
        let parent = View::new()
            .with_style(|s| s.width(400.0).height(300.0).perspective(800.0))
            .child(child);

        let mut tree = ViewTree::new(parent).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let state = InteractionContext::new();
        let scene = tree.generate_clipped_scene(&state, 1.0);
        let quads: Vec<_> = scene
            .quad_groups
            .iter()
            .flat_map(|g| g.quads.iter())
            .collect();
        assert_eq!(quads.len(), 1);
        let cam = quads[0].camera.expect("scene walk must cascade too");
        assert_eq!(cam.distance, 800.0);
        assert_eq!(cam.vanishing_point, [200.0, 150.0]);
    }
}

#[cfg(test)]
mod image_source_tests {
    use super::*;
    use crate::api::TextureId;
    use std::collections::HashMap;

    const CIRCLE_SVG: &[u8] = b"<svg xmlns='http://www.w3.org/2000/svg' width='16' height='16'>\
          <circle cx='8' cy='8' r='8' fill='#ffffff'/></svg>";
    const SQUARE_SVG: &[u8] = b"<svg xmlns='http://www.w3.org/2000/svg' width='16' height='16'>\
          <rect width='16' height='16' fill='#ffffff'/></svg>";

    fn icon(size: f32) -> View {
        View::new()
            .svg_image(CIRCLE_SVG, true)
            .with_style(|s| s.width(size).height(size))
    }

    #[test]
    fn same_content_hashes_equal_different_content_differs() {
        let a = View::new().svg_image(CIRCLE_SVG, true);
        let b = View::new().svg_image(CIRCLE_SVG.to_vec(), false);
        let c = View::new().svg_image(SQUARE_SVG, true);
        let hash = |v: &View| v.svg_image.as_ref().expect("source set").hash;
        assert_eq!(hash(&a), hash(&b), "equal bytes must share a cache key");
        assert_ne!(hash(&a), hash(&c), "different bytes must not collide");
    }

    #[test]
    fn collect_scales_layout_size_to_physical_pixels() {
        let root = View::new()
            .with_style(|s| s.width(200.0).height(200.0))
            .child(icon(48.0));
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(200.0, 200.0).expect("layout");

        let requests = tree.collect_svg_image_requests(2.0);
        assert_eq!(requests.len(), 1);
        assert_eq!((requests[0].width, requests[0].height), (96, 96));
        assert!(requests[0].source.template);
    }

    #[test]
    fn collect_accumulates_ancestor_subtree_scale() {
        let root = View::new()
            .with_style(|s| s.width(200.0).height(200.0).subtree_scale(2.0))
            .child(icon(16.0));
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(200.0, 200.0).expect("layout");

        let requests = tree.collect_svg_image_requests(1.0);
        assert_eq!(requests.len(), 1);
        assert_eq!((requests[0].width, requests[0].height), (32, 32));
    }

    #[test]
    fn collect_skips_zero_sized_views() {
        let root = View::new()
            .with_style(|s| s.width(200.0).height(200.0))
            .child(icon(0.0));
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(200.0, 200.0).expect("layout");

        assert!(tree.collect_svg_image_requests(2.0).is_empty());
    }

    #[test]
    fn collect_and_apply_cover_overlay_trees() {
        use crate::layout::OverlayLayer;

        let root = View::new().with_style(|s| s.width(200.0).height(200.0));
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(200.0, 200.0).expect("layout");

        let overlay_root = View::new()
            .with_style(|s| s.width(100.0).height(100.0))
            .child(icon(24.0));
        let mut overlay_tree = ViewTree::new(overlay_root).expect("overlay tree");
        overlay_tree.compute_layout(100.0, 100.0).expect("layout");
        tree.set_overlay(OverlayLayer::new("popup", overlay_tree));

        let requests = tree.collect_svg_image_requests(2.0);
        assert_eq!(requests.len(), 1, "overlay icons must be collected");
        assert_eq!((requests[0].width, requests[0].height), (48, 48));

        let mut resolved = HashMap::new();
        resolved.insert(requests[0].view_id, TextureId(9));
        tree.apply_image_textures(&resolved);

        let overlay = tree.overlay("popup").expect("overlay present");
        let icon_view = &overlay.tree.root().children[0];
        assert_eq!(icon_view.style.texture, TextureId(9));
        assert!(icon_view.style.texture_is_template);
    }

    #[test]
    fn collect_and_apply_cover_screen_transition_trees() {
        use crate::api::Transition;
        use crate::layout::{NavDirection, ScreenTransition, ScreenTransitionStyle};

        let screen = |icon_size: f32| {
            let root = View::new()
                .with_style(|s| s.width(200.0).height(200.0))
                .child(icon(icon_size));
            let mut tree = ViewTree::new(root).expect("screen tree");
            tree.compute_layout(200.0, 200.0).expect("layout");
            tree
        };

        let mut tree = ViewTree::new(View::new()).expect("tree");
        tree.compute_layout(200.0, 200.0).expect("layout");
        tree.begin_screen_transition(ScreenTransition::new(
            screen(16.0),
            screen(24.0),
            ScreenTransitionStyle::slide(),
            NavDirection::Push,
            Transition::SMOOTH,
        ));

        let requests = tree.collect_svg_image_requests(2.0);
        assert_eq!(requests.len(), 2, "both screens' icons must be collected");
        let mut sizes: Vec<u32> = requests.iter().map(|r| r.width).collect();
        sizes.sort_unstable();
        assert_eq!(sizes, vec![32, 48]);

        let mut resolved = HashMap::new();
        for (i, request) in requests.iter().enumerate() {
            resolved.insert(request.view_id, TextureId(i as u32 + 1));
        }
        tree.apply_image_textures(&resolved);

        let screens = tree.screen_transition().expect("transition installed");
        for screen in [&screens.outgoing, &screens.incoming] {
            let icon_view = &screen.root().children[0];
            assert_ne!(icon_view.style.texture, TextureId(0));
            assert_eq!(icon_view.style.texture_mix, 1.0);
            assert!(icon_view.style.texture_is_template);
        }
    }

    #[test]
    fn apply_writes_texture_into_requesting_views_style() {
        let root = View::new()
            .with_style(|s| s.width(200.0).height(200.0))
            .child(icon(48.0))
            .child(View::new().with_style(|s| s.width(48.0).height(48.0)));
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(200.0, 200.0).expect("layout");

        let requests = tree.collect_svg_image_requests(1.0);
        assert_eq!(requests.len(), 1);
        let mut resolved = HashMap::new();
        resolved.insert(requests[0].view_id, TextureId(7));
        tree.apply_image_textures(&resolved);

        let svg_view = &tree.root().children[0];
        assert_eq!(svg_view.style.texture, TextureId(7));
        assert_eq!(svg_view.style.texture_mix, 1.0);
        assert!(svg_view.style.texture_is_template);

        let plain_view = &tree.root().children[1];
        assert_eq!(plain_view.style.texture, TextureId(0));
        assert_eq!(plain_view.style.texture_mix, 0.0);
    }

    const PNG_BYTES: &[u8] = b"pretend these are PNG bytes";

    fn photo() -> View {
        View::new()
            .raster_image(PNG_BYTES)
            .with_style(|s| s.width(80.0).height(60.0))
    }

    #[test]
    fn raster_collect_covers_main_overlay_and_screen_trees() {
        use crate::api::Transition;
        use crate::layout::{NavDirection, OverlayLayer, ScreenTransition, ScreenTransitionStyle};

        let laid_out = |root: View| {
            let mut tree = ViewTree::new(root).expect("tree");
            tree.compute_layout(200.0, 200.0).expect("layout");
            tree
        };
        let mut tree = laid_out(
            View::new()
                .with_style(|s| s.width(200.0).height(200.0))
                .child(photo())
                .child(View::new()),
        );
        tree.set_overlay(OverlayLayer::new(
            "popup",
            laid_out(View::new().child(photo())),
        ));
        tree.begin_screen_transition(ScreenTransition::new(
            laid_out(View::new().child(photo())),
            laid_out(View::new().child(photo())),
            ScreenTransitionStyle::slide(),
            NavDirection::Push,
            Transition::SMOOTH,
        ));

        let requests = tree.collect_raster_image_requests(1.0);
        assert_eq!(requests.len(), 4, "main, overlay, and both screens");
        assert!(requests.iter().all(|r| &*r.source.data == PNG_BYTES));
        assert!(tree.collect_svg_image_requests(1.0).is_empty());
    }

    #[test]
    fn raster_apply_writes_texture_without_template() {
        let root = View::new()
            .with_style(|s| s.width(200.0).height(200.0))
            .child(photo())
            .child(icon(48.0));
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(200.0, 200.0).expect("layout");

        let raster = tree.collect_raster_image_requests(1.0);
        let svg = tree.collect_svg_image_requests(1.0);
        assert_eq!((raster.len(), svg.len()), (1, 1));
        let mut resolved = HashMap::new();
        resolved.insert(raster[0].view_id, TextureId(3));
        resolved.insert(svg[0].view_id, TextureId(4));
        assert!(tree.apply_image_textures(&resolved));

        let photo_view = &tree.root().children[0];
        assert_eq!(photo_view.style.texture, TextureId(3));
        assert_eq!(photo_view.style.texture_mix, 1.0);
        assert!(!photo_view.style.texture_is_template);
        let icon_view = &tree.root().children[1];
        assert_eq!(icon_view.style.texture, TextureId(4));
        assert!(icon_view.style.texture_is_template);

        assert!(
            !tree.apply_image_textures(&resolved),
            "re-applying the same textures is a steady-state no-op"
        );
    }
}

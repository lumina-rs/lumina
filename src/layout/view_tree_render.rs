//! Quad generation functions for ViewTree.
//!
//! This module contains free functions for generating quads from a ViewTree,
//! extracted from view_tree.rs for maintainability. All functions take
//! `&ViewTree` as a parameter and the public API remains on ViewTree itself.

#![allow(clippy::too_many_arguments)]
#![allow(clippy::type_complexity)]

#[cfg(test)]
use crate::api::Quad;
#[cfg(feature = "raster-images")]
use crate::api::RasterImageSource;
#[cfg(feature = "svg")]
use crate::api::SvgImageSource;
use crate::api::{ContinuousAnimation, GpuCanvas, ImageFit, Style, View, ViewId};

use std::borrow::Cow;

use super::interaction_state::InteractionContext;
#[cfg(test)]
use super::types::FilterRegion;
use super::types::{AlphaMaskRegion, ClipRegion, ClippedQuadGroup, Rect};
use super::view_tree::ViewTree;
use super::view_tree_hit_test::{PaintFrame, ScrollPose, place, rotated_aabb};

// ==========================================================================
// Deferred Shape Resolution
// ==========================================================================

/// Resolves any deferred shape on a style using the view's layout dimensions.
///
/// If the style has a [`DeferredShape`], it is resolved to a concrete [`Shape`]
/// and set as the style's shape. The deferred_shape field is then cleared.
#[inline]
pub(super) fn resolve_deferred_shape(style: &mut Style, width: f32, height: f32) {
    if style.deferred_shape_ref().is_some() {
        let fx = style.effects_mut();
        if let Some(deferred) = fx.deferred_shape.take() {
            fx.shape = deferred.resolve(width, height);
        }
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
    time: f64,
) {
    use std::f32::consts::TAU;
    // How far into its cycle an animation at `hz` is, in turns. Taken in f64
    // and only the fraction kept: an f32 angle or phase grown from hours of
    // uptime only lands on whole-degree steps.
    let turns = |hz: f32| (f64::from(hz) * time).fract() as f32;
    match *animation {
        ContinuousAnimation::Rotate(rps) => {
            style.rotation += TAU * turns(rps);
        }
        ContinuousAnimation::Pulse {
            frequency,
            min,
            max,
        } => {
            let t = (TAU * turns(frequency)).sin() * 0.5 + 0.5;
            let opacity = min + (max - min) * t;
            style.opacity *= opacity;
        }
        ContinuousAnimation::Breathe {
            frequency,
            min,
            max,
        } => {
            let t = (TAU * turns(frequency)).sin() * 0.5 + 0.5;
            let scale = min + (max - min) * t;
            let fx = style.effects_mut();
            fx.scale_3d[0] *= scale;
            fx.scale_3d[1] *= scale;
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
            let w = TAU * (turns(frequency) + phase);
            style.translation[0] += amplitude * w.sin();
            style.rotation += angle.to_radians() * w.cos();
        }
    }
}

#[cfg(test)]
mod continuous_animation_tests {
    use super::*;

    #[test]
    fn rotation_steps_evenly_after_a_week() {
        // A turn a second at 240 Hz, a week of uptime in: every frame turns
        // the element by the same 1.5°.
        let anim = ContinuousAnimation::Rotate(1.0);
        let angle_at = |time: f64| {
            let mut style = Style::default();
            apply_continuous_animation(&mut style, &anim, time);
            style.rotation
        };
        let week = 7.0 * 24.0 * 3600.0;
        let step = std::f32::consts::TAU / 240.0;
        let mut previous = angle_at(week);
        for k in 1..=240 {
            let angle = angle_at(week + f64::from(k) / 240.0);
            let turned = (angle - previous).rem_euclid(std::f32::consts::TAU);
            assert!(
                (turned - step).abs() < 1e-4,
                "frame {k} turned {turned} rad, not {step}"
            );
            previous = angle;
        }
    }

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
            let t = f64::from(i) / 240.0;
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
// Image Source Resolution
// ==========================================================================

/// A request to rasterize a view's SVG source at its laid-out physical size.
///
/// Produced by [`ViewTree::collect_svg_image_requests`]. The image resolve
/// pass rasterizes each request (or hits its content+size cache) and writes
/// the textures back via [`ViewTree::apply_image_textures`].
#[cfg(feature = "svg")]
#[derive(Debug, Clone)]
#[non_exhaustive]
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
#[cfg(feature = "raster-images")]
#[derive(Debug, Clone)]
#[non_exhaustive]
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
    /// Whether an animated image plays (`true`, default) or stays paused.
    pub playing: bool,
    /// Optional repeat-mode override for animated images.
    pub loop_mode: Option<crate::backend::textures::LoopMode>,
}

/// A request to prepare and paint a view's [`GpuCanvas`] at its laid-out
/// physical size.
///
/// Produced by [`ViewTree::collect_gpu_canvas_requests`]. The resolve pass
/// ensures the backing texture matches `(width, height)`, writes its texture id
/// into the view's style via [`ViewTree::apply_image_textures`], and queues the
/// canvas to paint before the frame composites.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct GpuCanvasRequest {
    /// The view carrying the GPU canvas.
    pub view_id: ViewId,
    /// The canvas handle.
    pub canvas: GpuCanvas,
    /// Target width in physical pixels.
    pub width: u32,
    /// Target height in physical pixels.
    pub height: u32,
    /// Laid-out view dimensions `[width, height]` in logical pixels.
    pub logical_size: [f32; 2],
    /// Effective scale factor (`DPI scale × ancestor subtree_scale`).
    pub scale_factor: f32,
}

impl ViewTree {
    /// Visits this tree, every overlay tree, and both screens of any in-flight
    /// [`ScreenTransition`](super::ScreenTransition) recursively.
    pub(crate) fn for_each_active_tree(&self, visit: &mut impl FnMut(&ViewTree)) {
        visit(self);
        for mask_tree in self.mask_trees.values() {
            mask_tree.for_each_active_tree(visit);
        }
        for layer in self.overlays() {
            layer.tree.for_each_active_tree(visit);
        }
        if let Some(screens) = self.screen_transition.as_deref() {
            screens.outgoing.for_each_active_tree(visit);
            screens.incoming.for_each_active_tree(visit);
        }
    }

    /// Mutable counterpart to [`for_each_active_tree`](Self::for_each_active_tree).
    #[allow(dead_code)]
    pub(crate) fn for_each_active_tree_mut(&mut self, visit: &mut impl FnMut(&mut ViewTree)) {
        visit(self);
        for mask_tree in self.mask_trees.values_mut() {
            mask_tree.for_each_active_tree_mut(visit);
        }
        for layer in self.overlays_mut() {
            layer.tree.for_each_active_tree_mut(visit);
        }
        if let Some(screens) = self.screen_transition.as_deref_mut() {
            screens.outgoing.for_each_active_tree_mut(visit);
            screens.incoming.for_each_active_tree_mut(visit);
        }
    }

    /// Collects one decode request per view that has a raster image source,
    /// from the main tree, every overlay tree, and both screens of an
    /// in-flight [`ScreenTransition`](super::ScreenTransition).
    #[cfg(feature = "raster-images")]
    pub fn collect_raster_image_requests(&self, scale: f32) -> Vec<RasterImageRequest> {
        let mut requests = Vec::new();
        self.for_each_active_tree(&mut |tree| {
            if tree.has_root_node() {
                walk_views_with_scale(
                    tree,
                    tree.root(),
                    1.0,
                    scale,
                    &mut |view, eff_scale, layout| {
                        if let Some(source) = view.raster_image.as_ref() {
                            // A view with no layout node yet still decodes, at the smallest step:
                            // an image that never resolves is worse than one that resolves coarse
                            // and sharpens on the next pass.
                            let (width, height) = layout.map_or((0, 0), |l| {
                                (
                                    (l.size.width * eff_scale).round() as u32,
                                    (l.size.height * eff_scale).round() as u32,
                                )
                            });
                            requests.push(RasterImageRequest {
                                view_id: view.id(),
                                source: source.clone(),
                                width,
                                height,
                                fit: view.style.image_fit_val(),
                                playing: view.raster_image_playing,
                                loop_mode: view.raster_image_loop_mode,
                            });
                        }
                    },
                );
            }
        });
        requests
    }

    /// Collects one rasterization request per view that has an SVG source and
    /// a non-zero laid-out size, from the main tree, every overlay tree, and
    /// both screens of an in-flight
    /// [`ScreenTransition`](super::ScreenTransition). Sizes are physical
    /// pixels: the laid-out size scaled by ancestor `subtree_scale` and the
    /// given DPI `scale`.
    #[cfg(feature = "svg")]
    pub fn collect_svg_image_requests(&self, scale: f32) -> Vec<SvgImageRequest> {
        let mut requests = Vec::new();
        self.for_each_active_tree(&mut |tree| {
            if tree.has_root_node() {
                walk_views_with_scale(
                    tree,
                    tree.root(),
                    1.0,
                    scale,
                    &mut |view, eff_scale, layout| {
                        if let Some(source) = view.svg_image.as_deref()
                            && let Some(layout) = layout
                        {
                            let width = (layout.size.width * eff_scale).round() as u32;
                            let height = (layout.size.height * eff_scale).round() as u32;
                            if width > 0 && height > 0 {
                                requests.push(SvgImageRequest {
                                    view_id: view.id(),
                                    source: source.clone(),
                                    width,
                                    height,
                                });
                            }
                        }
                    },
                );
            }
        });
        requests
    }

    /// Collects one prepare/paint request per view that carries a [`GpuCanvas`]
    /// and has a non-zero laid-out size, from the main tree, every overlay
    /// tree, and both screens of an in-flight
    /// [`ScreenTransition`](super::ScreenTransition).
    pub fn collect_gpu_canvas_requests(&self, scale: f32) -> Vec<GpuCanvasRequest> {
        let mut requests = Vec::new();
        self.for_each_active_tree(&mut |tree| {
            if tree.has_root_node() {
                walk_views_with_scale(
                    tree,
                    tree.root(),
                    1.0,
                    scale,
                    &mut |view, eff_scale, layout| {
                        if let Some(canvas) = view.gpu_canvas.as_ref()
                            && let Some(layout) = layout
                        {
                            let width = (layout.size.width * eff_scale).round() as u32;
                            let height = (layout.size.height * eff_scale).round() as u32;
                            if width > 0 && height > 0 {
                                requests.push(GpuCanvasRequest {
                                    view_id: view.id(),
                                    canvas: canvas.clone(),
                                    width,
                                    height,
                                    logical_size: [layout.size.width, layout.size.height],
                                    scale_factor: eff_scale,
                                });
                            }
                        }
                    },
                );
            }
        });
        requests
    }

    /// Collects raster, SVG, and GPU-canvas resolve requests in a single pass
    /// over active trees, avoiding Taffy layout lookups on views without images.
    pub(crate) fn collect_all_image_requests(&self, scale: f32) -> CollectedImageRequests {
        let mut out = CollectedImageRequests {
            #[cfg(feature = "raster-images")]
            raster: Vec::new(),
            #[cfg(feature = "raster-images")]
            raster_masks: Vec::new(),
            #[cfg(feature = "svg")]
            svg: Vec::new(),
            canvases: Vec::new(),
        };
        self.for_each_active_tree(&mut |tree| {
            if !tree.has_root_node() {
                return;
            }
            walk_views_with_eff_scale(
                tree,
                tree.root(),
                1.0,
                scale,
                &mut |tree, view, eff_scale| {
                    #[cfg(feature = "raster-images")]
                    let has_raster =
                        view.raster_image.is_some() || view.raster_mask_image.is_some();
                    #[cfg(not(feature = "raster-images"))]
                    let has_raster = false;
                    #[cfg(feature = "svg")]
                    let has_svg = view.svg_image.is_some();
                    #[cfg(not(feature = "svg"))]
                    let has_svg = false;
                    let has_canvas = view.gpu_canvas.is_some();
                    if !has_raster && !has_svg && !has_canvas {
                        return;
                    }
                    let layout = tree
                        .get_node_for_view(view.id())
                        .and_then(|node| tree.get_layout(node).ok());
                    #[cfg(feature = "raster-images")]
                    if let Some(source) = view.raster_image.as_ref() {
                        let (width, height) = layout.map_or((0, 0), |l| {
                            (
                                (l.size.width * eff_scale).round() as u32,
                                (l.size.height * eff_scale).round() as u32,
                            )
                        });
                        out.raster.push(RasterImageRequest {
                            view_id: view.id(),
                            source: source.clone(),
                            width,
                            height,
                            fit: view.style.image_fit_val(),
                            playing: view.raster_image_playing,
                            loop_mode: view.raster_image_loop_mode,
                        });
                    }
                    #[cfg(feature = "raster-images")]
                    if let Some(source) = view.raster_mask_image.as_deref() {
                        let (width, height) = layout.map_or((0, 0), |l| {
                            (
                                (l.size.width * eff_scale).round() as u32,
                                (l.size.height * eff_scale).round() as u32,
                            )
                        });
                        let fit = match view
                            .style
                            .texture_mask_ref()
                            .map_or(crate::api::MaskFit::Fill, |m| m.fit)
                        {
                            crate::api::MaskFit::Cover => ImageFit::Cover,
                            crate::api::MaskFit::Contain => ImageFit::Contain,
                            crate::api::MaskFit::Fill | crate::api::MaskFit::None => ImageFit::Fill,
                        };
                        out.raster_masks.push(RasterImageRequest {
                            view_id: view.id(),
                            source: source.clone(),
                            width,
                            height,
                            fit,
                            playing: true,
                            loop_mode: None,
                        });
                    }
                    #[cfg(feature = "svg")]
                    if let Some(source) = view.svg_image.as_deref()
                        && let Some(layout) = layout
                    {
                        let width = (layout.size.width * eff_scale).round() as u32;
                        let height = (layout.size.height * eff_scale).round() as u32;
                        if width > 0 && height > 0 {
                            out.svg.push(SvgImageRequest {
                                view_id: view.id(),
                                source: source.clone(),
                                width,
                                height,
                            });
                        }
                    }
                    if let Some(canvas) = view.gpu_canvas.as_ref()
                        && let Some(layout) = layout
                    {
                        let width = (layout.size.width * eff_scale).round() as u32;
                        let height = (layout.size.height * eff_scale).round() as u32;
                        if width > 0 && height > 0 {
                            out.canvases.push(GpuCanvasRequest {
                                view_id: view.id(),
                                canvas: canvas.clone(),
                                width,
                                height,
                                logical_size: [layout.size.width, layout.size.height],
                                scale_factor: eff_scale,
                            });
                        }
                    }
                },
            );
        });
        out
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
        self.apply_image_textures_with(&|id| {
            resolved.get(&id).map(|&tex| (tex, [0.0, 0.0, 1.0, 1.0]))
        })
    }

    /// Applies resolved textures together with optional atlas UV sub-rects.
    pub(crate) fn apply_resolved_image_textures(
        &mut self,
        resolved: &std::collections::HashMap<ViewId, (crate::api::TextureId, [f32; 4])>,
    ) -> bool {
        if resolved.is_empty() {
            return false;
        }
        self.apply_image_textures_with(&|id| resolved.get(&id).copied())
    }

    /// Applies resolved byte-backed texture masks into `style.effects.texture_mask`.
    #[cfg(feature = "raster-images")]
    pub(crate) fn apply_resolved_texture_masks(
        &mut self,
        resolved: &std::collections::HashMap<ViewId, crate::api::TextureId>,
    ) -> bool {
        if resolved.is_empty() {
            return false;
        }
        self.apply_texture_masks_with(&|id| resolved.get(&id).copied())
    }

    #[cfg(feature = "raster-images")]
    fn apply_texture_masks_with<F>(&mut self, lookup: &F) -> bool
    where
        F: Fn(ViewId) -> Option<crate::api::TextureId>,
    {
        let mut dirtied = Vec::new();
        let mut changed =
            apply_texture_masks_recursive(self.root_mut(), lookup, None, &mut dirtied);
        let mut mask_hosts_changed = Vec::new();
        for (&host_id, mask_tree) in &mut self.mask_trees {
            if mask_tree.apply_texture_masks_with(lookup) {
                changed = true;
                mask_hosts_changed.push(host_id);
            }
        }
        for host_id in mask_hosts_changed {
            if let Some(key) = Self::find_key_for_id(&self.key_to_id, host_id) {
                dirtied.push(key);
            }
        }
        for layer in self.overlays_mut() {
            changed |= layer.tree.apply_texture_masks_with(lookup);
        }
        let screens_changed = match self.screen_transition.as_deref_mut() {
            Some(screens) => {
                let changed = screens.outgoing.apply_texture_masks_with(lookup)
                    | screens.incoming.apply_texture_masks_with(lookup);
                if changed {
                    screens.mark_content_changed();
                }
                changed
            }
            None => false,
        };
        if screens_changed {
            self.rebind_screen_morph_fragments();
        }
        let changed = changed | screens_changed;
        if changed {
            self.record_content_change_after_rebuild(dirtied.iter().map(|k| k.as_ref()));
        }
        changed
    }

    fn apply_image_textures_with<F>(&mut self, lookup: &F) -> bool
    where
        F: Fn(ViewId) -> Option<(crate::api::TextureId, [f32; 4])>,
    {
        // Keys whose cached scene fragment was drawn before this texture
        // existed.
        let mut dirtied = Vec::new();
        let mut changed =
            apply_image_textures_recursive(self.root_mut(), lookup, None, &mut dirtied);
        let mut mask_hosts_changed = Vec::new();
        for (&host_id, mask_tree) in &mut self.mask_trees {
            if mask_tree.apply_image_textures_with(lookup) {
                changed = true;
                mask_hosts_changed.push(host_id);
            }
        }
        for host_id in mask_hosts_changed {
            if let Some(key) = Self::find_key_for_id(&self.key_to_id, host_id) {
                dirtied.push(key);
            }
        }
        for layer in self.overlays_mut() {
            changed |= layer.tree.apply_image_textures_with(lookup);
        }
        let screens_changed = match self.screen_transition.as_deref_mut() {
            Some(screens) => {
                let changed = screens.outgoing.apply_image_textures_with(lookup)
                    | screens.incoming.apply_image_textures_with(lookup);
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

/// All image/canvas resolve requests collected in a single walk of the active
/// view trees.
pub(crate) struct CollectedImageRequests {
    #[cfg(feature = "raster-images")]
    pub(crate) raster: Vec<RasterImageRequest>,
    #[cfg(feature = "raster-images")]
    pub(crate) raster_masks: Vec<RasterImageRequest>,
    #[cfg(feature = "svg")]
    pub(crate) svg: Vec<SvgImageRequest>,
    pub(crate) canvases: Vec<GpuCanvasRequest>,
}

/// Walks every view in `tree`, accumulating ancestor `subtree_scale * dpi_scale`
/// and invoking `visit` without performing a layout lookup upfront (callers
/// look up layout only for views that actually carry an image or canvas).
fn walk_views_with_eff_scale(
    tree: &ViewTree,
    view: &View,
    accumulated_scale: f32,
    dpi_scale: f32,
    visit: &mut impl FnMut(&ViewTree, &View, f32),
) {
    visit(tree, view, accumulated_scale * dpi_scale);
    let child_scale = accumulated_scale * view.style.subtree_scale;
    for child in &view.children {
        walk_views_with_eff_scale(tree, child, child_scale, dpi_scale, visit);
    }
}

/// Walks every view in `tree`, accumulating ancestor `subtree_scale * dpi_scale`
/// and supplying each view's resolved Taffy layout (when present).
fn walk_views_with_scale(
    tree: &ViewTree,
    view: &View,
    accumulated_scale: f32,
    dpi_scale: f32,
    visit: &mut impl FnMut(&View, f32, Option<&taffy::Layout>),
) {
    let layout = tree
        .get_node_for_view(view.id())
        .and_then(|node| tree.get_layout(node).ok());
    visit(view, accumulated_scale * dpi_scale, layout);
    let child_scale = accumulated_scale * view.style.subtree_scale;
    for child in &view.children {
        walk_views_with_scale(tree, child, child_scale, dpi_scale, visit);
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
fn apply_image_textures_recursive<F>(
    view: &mut View,
    lookup: &F,
    nearest_key: Option<&std::borrow::Cow<'static, str>>,
    dirtied: &mut Vec<std::borrow::Cow<'static, str>>,
) -> bool
where
    F: Fn(ViewId) -> Option<(crate::api::TextureId, [f32; 4])>,
{
    let mut changed = false;
    if let Some((texture, uv_rect)) = lookup(view.id()) {
        let template = view.is_svg_template();
        let force_fill = view.gpu_canvas.is_some();
        let fx = view.style.effects_mut();
        changed = fx.texture != texture
            || fx.texture_uv_rect != uv_rect
            || fx.texture_mix != 1.0
            || fx.texture_is_template != template
            || (force_fill && fx.image_fit != ImageFit::Fill);
        fx.texture = texture;
        fx.texture_uv_rect = uv_rect;
        fx.texture_mix = 1.0;
        fx.texture_is_template = template;
        if force_fill {
            fx.image_fit = ImageFit::Fill;
        }
    }
    let own_key = view.key.clone();
    let key = own_key.as_ref().or(nearest_key);
    if changed && let Some(key) = key {
        dirtied.push(key.clone());
    }
    for child in &mut view.children {
        changed |= apply_image_textures_recursive(child, lookup, key, dirtied);
    }
    changed
}

#[cfg(feature = "raster-images")]
fn apply_texture_masks_recursive<F>(
    view: &mut View,
    lookup: &F,
    nearest_key: Option<&std::borrow::Cow<'static, str>>,
    dirtied: &mut Vec<std::borrow::Cow<'static, str>>,
) -> bool
where
    F: Fn(ViewId) -> Option<crate::api::TextureId>,
{
    let mut changed = false;
    if let Some(texture) = lookup(view.id()) {
        let fx = view.style.effects_mut();
        let cfg = fx
            .texture_mask
            .get_or_insert_with(|| crate::api::TextureMaskConfig::new(texture));
        changed = cfg.texture != texture;
        cfg.texture = texture;
    }
    let own_key = view.key.clone();
    let key = own_key.as_ref().or(nearest_key);
    if changed && let Some(key) = key {
        dirtied.push(key.clone());
    }
    for child in &mut view.children {
        changed |= apply_texture_masks_recursive(child, lookup, key, dirtied);
    }
    changed
}

// ==========================================================================
// Utility Functions
// ==========================================================================

/// What a cull test reads from the walk, the same for every child of one
/// parent.
#[derive(Clone, Copy)]
pub(super) struct CullContext<'a> {
    /// The interaction state the walk paints styles with.
    pub(super) state: Option<&'a InteractionContext>,
    /// How far between scroll steps the frame is painted.
    pub(super) alpha: f32,
    /// Whether the tree's render transform maps placements into the clip's
    /// space, as it maps the walk's own positions.
    pub(super) apply_transform: bool,
}

/// Whether nothing `child`'s subtree paints can land inside `clip`, so the
/// walk may skip it.
///
/// Culling turns O(total children) into O(visible children) when a scroll
/// container clips its children. What a view paints is more than its layout
/// box: [`paint_extent`] adds what it draws past its edges, [`place`] folds
/// the transforms the walk folds, and descendants can sit anywhere their
/// clips let them, so a child is skipped only when none of that reaches the
/// clip. A visible child costs one placement; an invisible one is searched
/// until something reaches or a clip shuts its subtree out.
///
/// `parent` is the frame the walk places `child` in. Returns `false` (don't
/// cull) without a clip.
pub(super) fn is_child_outside_clip(
    tree: &super::view_tree::ViewTree,
    cx: CullContext<'_>,
    child: &View,
    parent: PaintFrame,
    clip: Option<[f32; 4]>,
) -> bool {
    let Some([x, y, width, height]) = clip else {
        return false;
    };
    let space = ClipSpace::of(tree, cx.apply_transform);
    !subtree_reaches(
        tree,
        cx,
        child,
        parent,
        Rect::new(x, y, width, height),
        &space,
    )
}

/// Whether anything `view` or its descendants paint can land inside `clip`.
fn subtree_reaches(
    tree: &super::view_tree::ViewTree,
    cx: CullContext<'_>,
    view: &View,
    frame: PaintFrame,
    clip: Rect,
    space: &ClipSpace,
) -> bool {
    let style = painted_style(tree, cx.state, view);
    let Some(placement) = place(
        tree,
        view,
        &style,
        frame,
        ScrollPose::Interpolated(cx.alpha),
    ) else {
        return true;
    };

    // A filter spreads everything beneath it by its padding, so whatever
    // lands within that padding of the clip reaches it.
    let grow = placement.scale.max(1.0) * space.scale();
    let [left, top, right, bottom] = style.filter_chain().spatial_padding().map(|p| p * grow);
    let clip = Rect::new(
        clip.x - right,
        clip.y - bottom,
        clip.width + left + right,
        clip.height + top + bottom,
    );

    match paint_extent(
        tree,
        view,
        &style,
        placement.bounds,
        placement.scale,
        placement.rotation,
    ) {
        Some(paint) if space.map(paint).intersection(&clip).is_none() => {}
        _ => return true,
    }
    if view.children.is_empty() {
        return false;
    }
    // A perspective camera projects the descendants: their paint is not
    // bounded by their placements.
    if style.perspective_val().is_some() {
        return true;
    }
    let clip = if style.overflow.clips() {
        let clip_rect = if placement.rotation != 0.0 {
            rotated_aabb(
                &placement.bounds,
                (
                    placement.bounds.x + placement.bounds.width * 0.5,
                    placement.bounds.y + placement.bounds.height * 0.5,
                ),
                placement.rotation,
            )
        } else {
            placement.bounds
        };
        match space.map(clip_rect).intersection(&clip) {
            Some(inner) => inner,
            None => return false,
        }
    } else {
        clip
    };
    view.children
        .iter()
        .any(|child| subtree_reaches(tree, cx, child, placement.children, clip, space))
}

/// The style the walk paints `view` with: its own, with the interaction
/// overrides and continuous animation `state` holds for it. Borrowed when
/// neither applies.
fn painted_style<'v>(
    tree: &super::view_tree::ViewTree,
    state: Option<&InteractionContext>,
    view: &'v View,
) -> Cow<'v, Style> {
    let Some(state) = state else {
        return Cow::Borrowed(&view.style);
    };
    let mut style = tree
        .style_overrides(view, state)
        .map_or(Cow::Borrowed(&view.style), Cow::Owned);
    if let Some(animation) = &view.animation {
        apply_continuous_animation(style.to_mut(), animation, state.time());
    }
    style
}

/// Everything `view` itself paints, in the space of `bounds`, its placed box
/// at `scale`: the box grown by its outer shadows, its outline, its text and
/// an edit caret, and then also as its quad's own scale and rotation move
/// it. `None` when the view alone cannot bound it: a pre-registered material
/// keeps its shadows in the compositor.
///
/// Shadow lengths stay logical while an outline's scale with the view, so
/// every outset is grown by `max(scale, 1)`, which covers both.
fn paint_extent(
    tree: &super::view_tree::ViewTree,
    view: &View,
    style: &Style,
    bounds: Rect,
    scale: f32,
    rotation: f32,
) -> Option<Rect> {
    if style.material_id != 0 {
        return None;
    }
    let grow = scale.max(1.0);
    let mut paint = bounds;

    // The shader's Gaussian runs out at 3σ, and σ is half the CSS blur.
    let material_shadows = style
        .inline_material
        .as_ref()
        .map_or(&[][..], |material| material.shadows());
    for shadow in style.box_shadows().iter().chain(material_shadows) {
        if shadow.inset {
            continue;
        }
        let reach = (1.5 * shadow.blur.max(0.0) + shadow.spread.max(0.0)) * grow;
        let cast = Rect::new(
            bounds.x + shadow.offset[0] * grow,
            bounds.y + shadow.offset[1] * grow,
            bounds.width,
            bounds.height,
        );
        paint = union(paint, inflate(cast, reach, reach));
    }

    let outline_width = style.outline_width_val();
    if outline_width > 0.0 {
        // The band reaches offset + width, and its coverage a pixel past that.
        let reach = (style.outline_offset_val() + outline_width) * scale + 1.0;
        paint = union(paint, inflate(bounds, reach.max(0.0), reach.max(0.0)));
    }

    if let Some(text) = &view.text_content {
        paint = union(paint, text_paint(tree, view, text, bounds, scale)?);
    }

    Some(union(
        paint,
        transformed_quad(style, bounds, paint, rotation),
    ))
}

/// The box a view's text paints in: its text area, grown on every side by as
/// much as the laid-out run overflows it (alignment can put the overflow on
/// either side), by its shadow and outline, and by an edit caret, which
/// straddles the area's edge at the start or end of the text. `None` when the
/// run has no measurement to bound it.
fn text_paint(
    tree: &super::view_tree::ViewTree,
    view: &View,
    text: &crate::api::TextContent,
    bounds: Rect,
    scale: f32,
) -> Option<Rect> {
    let node = tree.get_node_for_view(view.id())?;
    let layout = tree.get_layout(node).ok()?;
    let insets = tree.text_insets(view.id(), layout);
    let area = Rect::new(
        bounds.x + insets.left * scale,
        bounds.y + insets.top * scale,
        (bounds.width - (insets.left + insets.right) * scale).max(0.0),
        (bounds.height - (insets.top + insets.bottom) * scale).max(0.0),
    );
    let (run_width, run_height) = tree.get_text_measurement(view.id())?;
    let mut reach_x = (run_width * scale - area.width).max(0.0);
    let mut reach_y = (run_height * scale - area.height).max(0.0);

    let grow = scale.max(1.0);
    let mut effects = 0.0;
    if let Some(shadow) = &text.shadow {
        effects += (shadow.offset[0].hypot(shadow.offset[1]) + 1.5 * shadow.blur.max(0.0)) * grow;
    }
    if let Some(outline) = &text.outline {
        effects += outline.width.max(0.0) * grow;
    }
    reach_x += effects;
    reach_y += effects;

    if let Some(caret) = text.edit_info.as_ref().and_then(|edit| edit.caret.as_ref()) {
        reach_x = reach_x.max(caret.width / 2.0 * scale);
        reach_y = reach_y.max(caret.height_padding * scale);
    }
    Some(inflate(area, reach_x, reach_y))
}

/// `paint`, the untransformed box a view paints in, as its quad's own scale
/// and rotation move it about the pivot `transform_origin` sets on `bounds`.
/// A 3D rotation turns it in depth, so it is bounded by the sphere it can
/// sweep around the pivot.
fn transformed_quad(style: &Style, bounds: Rect, paint: Rect, rotation: f32) -> Rect {
    let pivot = if rotation != 0.0 {
        (
            bounds.x + bounds.width * 0.5,
            bounds.y + bounds.height * 0.5,
        )
    } else {
        (
            bounds.x + bounds.width * style.transform_origin[0],
            bounds.y + bounds.height * style.transform_origin[1],
        )
    };
    let [scale_x, scale_y, scale_z] = style.scale_3d_val();
    let (x0, x1) = (
        pivot.0 + (paint.x - pivot.0) * scale_x,
        pivot.0 + (paint.right() - pivot.0) * scale_x,
    );
    let (y0, y1) = (
        pivot.1 + (paint.y - pivot.1) * scale_y,
        pivot.1 + (paint.bottom() - pivot.1) * scale_y,
    );
    let scaled = Rect::new(x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs());

    if !style.rotation_3d_val().is_identity() {
        let reach_x = (scaled.x - pivot.0)
            .abs()
            .max((scaled.right() - pivot.0).abs());
        let reach_y = (scaled.y - pivot.1)
            .abs()
            .max((scaled.bottom() - pivot.1).abs());
        let reach_z = (style.transform_origin_z_val() * scale_z).abs();
        let radius = (reach_x * reach_x + reach_y * reach_y + reach_z * reach_z).sqrt();
        return Rect::new(
            pivot.0 - radius,
            pivot.1 - radius,
            2.0 * radius,
            2.0 * radius,
        );
    }
    if rotation != 0.0 {
        return rotated_aabb(&scaled, pivot, rotation);
    }
    scaled
}

/// The walk's placements mapped into the space its clips are in: through the
/// tree's render transform when the walk applies it.
struct ClipSpace {
    transform: Option<(super::types::RenderTransform, Rect)>,
}

impl ClipSpace {
    fn of(tree: &super::view_tree::ViewTree, apply_transform: bool) -> Self {
        let transform = apply_transform
            .then(|| tree.effective_render_transform())
            .flatten()
            .map(|t| (t, tree.cached_root_bounds().unwrap_or_default()));
        Self { transform }
    }

    fn map(&self, rect: Rect) -> Rect {
        match &self.transform {
            None => rect,
            Some((t, root)) => {
                let (x, y) = t.apply_scale(rect.x, rect.y, root);
                Rect::new(x, y, rect.width * t.scale, rect.height * t.scale)
            }
        }
    }

    /// How much longer a length is in clip space.
    fn scale(&self) -> f32 {
        self.transform.as_ref().map_or(1.0, |(t, _)| t.scale)
    }
}

fn union(a: Rect, b: Rect) -> Rect {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    Rect::new(
        x,
        y,
        a.right().max(b.right()) - x,
        a.bottom().max(b.bottom()) - y,
    )
}

fn inflate(rect: Rect, dx: f32, dy: f32) -> Rect {
    Rect::new(
        rect.x - dx,
        rect.y - dy,
        rect.width + 2.0 * dx,
        rect.height + 2.0 * dy,
    )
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
    add_quad_to_group_with_scroll_key(
        groups,
        clip_rect,
        clip_shapes,
        alpha_mask,
        None,
        quad,
        None,
        None,
    );
}

/// Adds a quad to the appropriate group, including scroll container key matching.
///
/// Test-only: production clipped scene grouping uses pre-sized contiguous runs
/// in `view_tree_scene::group_raw_quads`.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn add_quad_to_group_with_scroll_key(
    groups: &mut Vec<ClippedQuadGroup>,
    clip_rect: Option<[f32; 4]>,
    clip_shapes: Vec<ClipRegion>,
    alpha_mask: Option<AlphaMaskRegion>,
    filter: Option<FilterRegion>,
    quad: Quad,
    scroll_container_key: Option<std::sync::Arc<str>>,
    lowered: Option<crate::backend::buffers::QuadInstance>,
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
        if lowered.is_some() && last.prelowered.is_empty() {
            last.prelowered.resize(last.quads.len(), None);
        }
        if !last.prelowered.is_empty() {
            last.prelowered.push(lowered);
        }
        last.quads.push(quad);
        return;
    }

    let prelowered = if lowered.is_some() {
        vec![lowered]
    } else {
        Vec::new()
    };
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
        call_order: 0,
        prelowered,
    });
}

/// Returns true if two clip shape stacks are equivalent (same shapes at same positions).
pub(crate) fn clip_shapes_match(a: &[ClipRegion], b: &[ClipRegion]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b.iter()).all(|(ra, rb)| {
        ra.depth == rb.depth
            && ra.bounds == rb.bounds
            && ra.corner_radii == rb.corner_radii
            && ra.rotation.to_bits() == rb.rotation.to_bits()
            && ra.shape == rb.shape
    })
}

/// Returns true if two alpha mask configurations are equivalent.
pub(crate) fn alpha_masks_match(a: &Option<AlphaMaskRegion>, b: &Option<AlphaMaskRegion>) -> bool {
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
                if !last.prelowered.is_empty() || !group.prelowered.is_empty() {
                    if last.prelowered.is_empty() {
                        last.prelowered.resize(last.quads.len(), None);
                    }
                    if group.prelowered.len() == group.quads.len() {
                        last.prelowered.extend(group.prelowered);
                    } else {
                        last.prelowered
                            .resize(last.quads.len() + group.quads.len(), None);
                    }
                }
                last.quads.extend(group.quads);
            }
        } else {
            merged.push(group);
        }
    }

    merged
}

// ==========================================================================
// Outline Helpers
// ==========================================================================

/// Folds a node's paint-time scale into its outline lengths. The outline
/// clone is built from the node's own quad afterwards, so this is the one
/// place the outline learns about it.
pub(super) fn scale_outline(style: &mut Style, scale: f32) {
    if style.outline_width_val() > 0.0 || style.outline_offset_val() != 0.0 {
        let fx = style.effects_mut();
        fx.outline_width *= scale;
        fx.outline_offset *= scale;
    }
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

    let ripple_color = style.ripple_color_val();
    let has_ripples = ripple_color.is_some() && state.has_ripples(key);
    let has_reveal = style.reveal_color_val().is_some()
        && state.get_reveal(key).is_some_and(|r| r.opacity > 0.001);

    if !has_ripples && !has_reveal {
        return false;
    }

    // Start with existing inline material, or build from style effects.
    // We must include all style effects because inline_material takes priority
    // over auto-generated materials in Quad::to_instance().
    let mut mat = if let Some(ref existing) = style.inline_material {
        (**existing).clone()
    } else {
        let mut m = crate::Material::new();
        // Mirror style effects so they aren't lost (same logic as Quad::to_material)
        let [top, right, bottom, left] = style.border_edges();
        if let Some((width, color)) = top
            && width > 0.0
        {
            m = m.border_top(width, color);
        }
        if let Some((width, color)) = right
            && width > 0.0
        {
            m = m.border_right(width, color);
        }
        if let Some((width, color)) = bottom
            && width > 0.0
        {
            m = m.border_bottom(width, color);
        }
        if let Some((width, color)) = left
            && width > 0.0
        {
            m = m.border_left(width, color);
        }
        if style.skew_x != 0.0 {
            m = m.skew(style.skew_x, 0.0);
        }
        if let Some(fx) = style.effects() {
            if !fx.box_shadows.is_empty() {
                m = m.box_shadow(fx.box_shadows.clone());
            }
            if fx.distortion != 0.0 {
                m = m.distortion(fx.distortion);
            }
            if fx.gradient_enabled {
                if fx.advanced_gradient_id > 0 {
                    m = m.advanced_gradient(fx.advanced_gradient_id);
                } else if fx.gradient_conic {
                    m = m.conic_gradient(
                        fx.gradient_start,
                        fx.gradient_end,
                        fx.gradient_angle.to_degrees(),
                    );
                } else {
                    m = m.gradient(
                        fx.gradient_start,
                        fx.gradient_end,
                        fx.gradient_angle.to_degrees(),
                    );
                }
            }
            if fx.texture_mix > 0.0 && fx.texture.0 > 0 {
                m = m
                    .texture_scaled(fx.texture, fx.texture_mix, fx.texture_scale)
                    .texture_uv_rect(fx.texture_uv_rect)
                    .texture_fit(fx.image_fit);
                if fx.texture_is_template {
                    m = m.texture_template(true);
                }
            }
        }
        if style.backdrop {
            let mut config =
                crate::compositor::BackdropConfig::default().blur_radius(style.backdrop_blur);
            if let Some(ramp) = style.backdrop_ramp_ref().copied() {
                config = config.ramp(ramp);
            }
            m = m.backdrop_blur(config);
        }
        m
    };

    // Inject ripple data
    if has_ripples && let Some(vr) = state.get_ripples(key) {
        let color = ripple_color.unwrap_or(crate::api::Color::TRANSPARENT);
        mat = mat.interaction_ripples(&vr.ripples, color);
    }

    // Inject reveal data
    if has_reveal && let Some(reveal) = state.get_reveal(key) {
        mat = mat.interaction_reveal(reveal);
    }

    style.inline_material = Some(Box::new(mat));
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::design::{Radius, Space};
    use crate::api::{Color, Style, View};
    use crate::layout::InteractionContext;
    use crate::layout::view_tree_scene::generate_flat_scene;

    /// With no interaction to apply, the static and animated flat walks draw
    /// the same quads — a view's translation, and its children's, included.
    #[test]
    fn static_walk_draws_what_the_animated_walk_draws_without_interaction() {
        let child = View::new().style(
            Style::new()
                .width(10.0)
                .height(10.0)
                .background(Color::BLUE),
        );
        let translated = View::new()
            .style(
                Style::new()
                    .width(50.0)
                    .height(50.0)
                    .background(Color::RED)
                    .translation(30.0, 10.0),
            )
            .child(child);
        let root = View::new()
            .style(Style::new().width(200.0).height(200.0))
            .child(translated);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(200.0, 200.0).expect("layout");

        let placed = |quads: Vec<Quad>| {
            quads
                .into_iter()
                .map(|quad| (quad.position, quad.size))
                .collect::<Vec<_>>()
        };
        let drawn = placed(tree.generate_quads());
        assert_eq!(
            drawn,
            placed(tree.generate_animated_quads(&InteractionContext::new()))
        );
        assert_eq!(
            drawn,
            [
                ([30.0, 10.0, 0.0], [50.0, 50.0]),
                ([30.0, 10.0, 0.0], [10.0, 10.0])
            ]
        );
    }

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
        assert_eq!(mat.border_widths, [2.0; 4]);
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
        let a = vec![ClipRegion::new(
            crate::api::Shape::Ellipse,
            [0.0, 0.0, 100.0, 100.0],
            [0.0; 4],
            1,
        )];
        assert!(!clip_shapes_match(&a, &[]));
    }

    #[test]
    fn clip_shapes_match_same() {
        let a = vec![ClipRegion::new(
            crate::api::Shape::Ellipse,
            [10.0, 20.0, 100.0, 50.0],
            [8.0; 4],
            1,
        )];
        let b = vec![ClipRegion::new(
            crate::api::Shape::Ellipse,
            [10.0, 20.0, 100.0, 50.0],
            [8.0; 4],
            1,
        )];
        assert!(clip_shapes_match(&a, &b));
    }

    #[test]
    fn clip_shapes_match_different_bounds() {
        let a = vec![ClipRegion::new(
            crate::api::Shape::Ellipse,
            [0.0, 0.0, 100.0, 100.0],
            [0.0; 4],
            1,
        )];
        let b = vec![ClipRegion::new(
            crate::api::Shape::Ellipse,
            [10.0, 10.0, 100.0, 100.0],
            [0.0; 4],
            1,
        )];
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
                ..Default::default()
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
                ..Default::default()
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
                ..Default::default()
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
                ..Default::default()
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
                ..Default::default()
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
                ..Default::default()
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
                ..Default::default()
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

    #[test]
    fn scale_outline_scales_lengths_only() {
        let mut style = Style::new().outline(2.0, Color::BLUE).outline_offset(3.0);
        scale_outline(&mut style, 1.5);
        assert!((style.outline_width_val() - 3.0).abs() < 1e-6);
        assert!((style.outline_offset_val() - 4.5).abs() < 1e-6);
        assert_eq!(style.outline_color_val(), Color::BLUE);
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

        assert!(!element.style.is_outline_only());
        assert!(outline.style.is_outline_only());
        assert_eq!(outline.size, element.size);
        assert_eq!(outline.position[..2], element.position[..2]);
        assert!((outline.position[2] - (element.position[2] + OUTLINE_Z_LIFT)).abs() < 1e-6);
        assert!(matches!(outline.style.shape_ref(), Shape::Ellipse));
        assert_eq!(outline.style.rotation, 0.4);
        assert_eq!(outline.style.transform_origin, [0.1, 0.9]);
        assert_eq!(outline.style.outline_width_val(), 3.0);
        assert_eq!(outline.style.outline_offset_val(), 5.0);
        assert_eq!(outline.style.outline_color_val(), Color::BLUE);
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
            .find(|q| q.style.is_outline_only())
            .expect("outline clone");
        assert_eq!(outline.size, [200.0, 100.0]);
        assert!((outline.style.outline_width_val() - 6.0).abs() < 1e-6);
        assert!((outline.style.outline_offset_val() - 10.0).abs() < 1e-6);
        assert!((outline.style.opacity - 0.5).abs() < 1e-6);
        assert_eq!(outline.style.outline_color_val().alpha(), 1.0);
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
        assert_eq!(*style.shape_ref(), Shape::RoundedRect);
        assert!(style.deferred_shape_ref().is_some());

        // Resolve with known dimensions
        resolve_deferred_shape(&mut style, 200.0, 100.0);

        // After resolution, shape is a polygon and deferred_shape is cleared
        assert!(style.deferred_shape_ref().is_none());
        assert_eq!(style.shape_ref().shape_type_id(), 2); // Polygon
        assert_eq!(style.shape_ref().vertex_count(), 7);

        // Should match direct build
        let expected = config.build(200.0, 100.0);
        assert_eq!(*style.shape_ref(), expected);
    }

    #[test]
    fn resolve_deferred_shape_noop_when_none() {
        use crate::api::Shape;

        let mut style = Style::new().background(Color::RED);

        // No deferred shape set
        assert!(style.deferred_shape_ref().is_none());
        assert_eq!(*style.shape_ref(), Shape::RoundedRect);

        // Resolution should be a no-op
        resolve_deferred_shape(&mut style, 100.0, 50.0);
        assert_eq!(*style.shape_ref(), Shape::RoundedRect);
    }

    #[test]
    fn resolve_deferred_shape_preserves_other_style_properties() {
        use crate::api::{CalloutConfig, Edge};

        let config = CalloutConfig::new(Edge::Top).pointer_size(16.0, 10.0);
        let mut style = Style::new()
            .callout(config)
            .background(Color::BLUE)
            .corner_radius(Radius::Px(8.0))
            .padding(Space::Px(12.0));

        resolve_deferred_shape(&mut style, 150.0, 80.0);

        // Shape resolved, but other style properties are unchanged
        assert_eq!(style.background, Color::BLUE);
        assert_eq!(style.corner_radii_px(), [8.0, 8.0, 8.0, 8.0]);
        assert_eq!(style.padding_px(), [12.0, 12.0, 12.0, 12.0]);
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

        let quads = generate_flat_scene(&tree, None, false).quads;
        assert_eq!(quads.len(), 1);

        // The quad should have a resolved polygon shape, not the default RoundedRect
        let quad = &quads[0];
        assert_eq!(quad.style.shape_ref().shape_type_id(), 2); // Polygon
        assert_eq!(quad.style.shape_ref().vertex_count(), 7);
        // Deferred shape should be cleared after resolution
        assert!(quad.style.deferred_shape_ref().is_none());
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

        let quads = generate_flat_scene(&tree, Some(&state), false).quads;
        assert_eq!(quads.len(), 1);

        let quad = &quads[0];
        assert_eq!(quad.style.shape_ref().shape_type_id(), 2); // Polygon
        assert_eq!(quad.style.shape_ref().vertex_count(), 7);
        assert!(quad.style.deferred_shape_ref().is_none());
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

        let quads = generate_flat_scene(&tree, None, false).quads;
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
                    .padding(Space::Px(10.0))
                    .subtree_scale(2.0)
            })
            .child(child);

        let mut tree = ViewTree::new(parent).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let quads = generate_flat_scene(&tree, None, false).quads;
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

        let quads = generate_flat_scene(&tree, None, false).quads;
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
                .corner_radius(Radius::Px(8.0))
        });
        let parent = View::new()
            .with_style(|s| s.width(400.0).height(300.0).subtree_scale(3.0))
            .child(child);

        let mut tree = ViewTree::new(parent).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let quads = generate_flat_scene(&tree, None, false).quads;
        assert_eq!(quads.len(), 1);
        // corner_radius(8) under scale(3.0) → 24.0
        for r in &quads[0].style.corner_radii_px() {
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
                .corner_radius(Radius::Px(8.0))
        });
        let parent_no_scale = View::new()
            .with_style(|s| s.width(400.0).height(300.0))
            .child(child1);

        let mut tree1 = ViewTree::new(parent_no_scale).expect("tree");
        tree1.compute_layout(400.0, 300.0).unwrap();
        let quads1 = generate_flat_scene(&tree1, None, false).quads;

        // With subtree_scale(1.0)
        let child2 = View::new().with_style(|s| {
            s.width(100.0)
                .height(50.0)
                .background(Color::RED)
                .corner_radius(Radius::Px(8.0))
        });
        let parent_scale_one = View::new()
            .with_style(|s| s.width(400.0).height(300.0).subtree_scale(1.0))
            .child(child2);

        let mut tree2 = ViewTree::new(parent_scale_one).expect("tree");
        tree2.compute_layout(400.0, 300.0).unwrap();
        let quads2 = generate_flat_scene(&tree2, None, false).quads;

        assert_eq!(quads1.len(), quads2.len());
        assert_eq!(quads1[0].size, quads2[0].size);
        assert_eq!(quads1[0].position, quads2[0].position);
        assert_eq!(
            quads1[0].style.corner_radii_px(),
            quads2[0].style.corner_radii_px()
        );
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

        let quads = generate_flat_scene(&tree, None, false).quads;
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

        let quads = generate_flat_scene(&tree, None, false).quads;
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

        let quads = generate_flat_scene(&tree, None, false).quads;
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

        let quads = generate_flat_scene(&tree, None, false).quads;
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

        let quads = generate_flat_scene(&tree, None, false).quads;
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

        let quads = generate_flat_scene(&tree, None, false).quads;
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
        let quads = generate_flat_scene(&tree, Some(&state), false).quads;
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

#[cfg(all(test, feature = "svg", feature = "raster-images"))]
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
        assert_eq!(icon_view.style.texture_id(), TextureId(9));
        assert!(icon_view.style.texture_is_template_val());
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
            assert_ne!(icon_view.style.texture_id(), TextureId(0));
            assert_eq!(icon_view.style.texture_mix_val(), 1.0);
            assert!(icon_view.style.texture_is_template_val());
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
        assert_eq!(svg_view.style.texture_id(), TextureId(7));
        assert_eq!(svg_view.style.texture_mix_val(), 1.0);
        assert!(svg_view.style.texture_is_template_val());

        let plain_view = &tree.root().children[1];
        assert_eq!(plain_view.style.texture_id(), TextureId(0));
        assert_eq!(plain_view.style.texture_mix_val(), 0.0);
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
        assert_eq!(photo_view.style.texture_id(), TextureId(3));
        assert_eq!(photo_view.style.texture_mix_val(), 1.0);
        assert!(!photo_view.style.texture_is_template_val());
        let icon_view = &tree.root().children[1];
        assert_eq!(icon_view.style.texture_id(), TextureId(4));
        assert!(icon_view.style.texture_is_template_val());

        assert!(
            !tree.apply_image_textures(&resolved),
            "re-applying the same textures is a steady-state no-op"
        );
    }
}

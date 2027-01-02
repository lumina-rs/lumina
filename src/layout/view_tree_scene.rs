//! Combined scene generation for ViewTree.
//!
//! Produces both quads and text in a single tree traversal, eliminating the
//! duplicate layout lookups, coordinate math, and effective style computations
//! of walking the tree once for clipped quads and again for positioned text.

#![allow(clippy::too_many_arguments)]
#![allow(clippy::type_complexity)]

use crate::api::text_content::{TextAlign, TextOverflow, TextValign};
use crate::api::{Color, Quad, Shape, Style, View};

use super::interaction_state::InteractionContext;
use crate::api::Overflow;

use super::layer_transform::LayerTransform;
use super::types::{
    AlphaMaskRegion, ClipRegion, ClippedQuadGroup, FADE_OPACITY_MAX, FADE_OPACITY_MIN, FadeCapture,
    FilterRegion, PositionedText, Rect, SceneDrops, SceneOutput, ScrollContainerInfo,
    ScrollContent, TraversalContext, TraversalPosition, content_extents,
};
use super::view_tree::ViewTree;
use super::view_tree_hit_test::{PaintFrame, planar_rotation, rotate_vec, rotated_aabb};
use super::view_tree_render::{
    CullContext, alpha_masks_match, apply_continuous_animation, clip_shapes_match,
    inject_interaction_effects, intersect_clip_rects, is_child_outside_clip, merge_clip_groups,
    resolve_deferred_shape, scale_outline,
};

/// One quad the walk emits: its z, then the clip rect, clip shapes, alpha
/// mask, filter, quad, scroll container key, and optional pre-lowered GPU instance.
pub(super) type RawQuad = (
    f32,
    Option<[f32; 4]>,
    Vec<ClipRegion>,
    Option<AlphaMaskRegion>,
    Option<FilterRegion>,
    Quad,
    Option<std::sync::Arc<str>>,
    Option<crate::backend::buffers::QuadInstance>,
);

/// Generates the complete scene (quads + text) from a single tree traversal.
///
/// This is the primary render data generation path for clipped view trees.
///
/// Scene fragment caching: with `scene_cache`, keyed subtrees whose input
/// state (style, interaction, layout, position, inherited state) hasn't
/// changed since the previous frame reuse their cached output and skip
/// subtree traversal entirely.
///
/// `cached_scroll_keys` contains the keys of scroll containers with valid
/// content layer caches. Subtrees of those containers are skipped entirely —
/// the compositor will blit cached RTT textures instead of re-rendering.
/// Pass an empty set to disable cache-aware skipping. `scroll_content` says
/// whether content layers serve the tree's caching scroll containers at all.
pub fn generate_clipped_scene(
    tree: &ViewTree,
    state: &InteractionContext,
    alpha: f32,
    scroll_content: ScrollContent,
    cached_scroll_keys: &std::collections::HashSet<String>,
    scene_cache: Option<&mut super::scene_cache::SceneCache>,
) -> SceneOutput {
    let walked = walk(
        tree,
        Some(state),
        alpha,
        tree.effective_render_transform().is_some(),
        false,
        scroll_content,
        cached_scroll_keys,
        scene_cache,
    );
    let mut text_items = walked.text;

    let groups = group_raw_quads(walked.quads);

    let quad_groups = premultiply_split_fades(merge_clip_groups(groups), &mut text_items);

    let scroll_container_epochs = walked
        .scroll_containers
        .iter()
        .map(|sc| (sc.key.clone(), tree.content_epoch_for_key(&sc.key)))
        .collect();

    SceneOutput {
        quad_groups,
        text: text_items,
        scroll_containers: walked.scroll_containers,
        rebuild_counter: tree.rebuild_counter(),
        scroll_container_epochs,
        drops: walked.drops,
    }
}

/// Groups contiguous raw quads sharing clip, mask, filter, and scroll-layer
/// state into [`ClippedQuadGroup`]s with exact pre-sized buffers so large
/// cached scenes avoid repeated `Vec` doubling reallocations.
fn group_raw_quads(raw_quads: Vec<RawQuad>) -> Vec<ClippedQuadGroup> {
    if raw_quads.is_empty() {
        return Vec::new();
    }
    let same_group = |a: &RawQuad, b: &RawQuad| -> bool {
        a.1 == b.1
            && a.6 == b.6
            && clip_shapes_match(&a.2, &b.2)
            && alpha_masks_match(&a.3, &b.3)
            && a.4 == b.4
    };

    // Pass 1: find contiguous run bounds and whether each run carries any
    // pre-lowered GPU instance.
    let mut runs: Vec<(usize, bool)> = Vec::new();
    let mut i = 0;
    while i < raw_quads.len() {
        let mut end = i + 1;
        let mut any_lowered = raw_quads[i].7.is_some();
        while end < raw_quads.len() && same_group(&raw_quads[i], &raw_quads[end]) {
            any_lowered |= raw_quads[end].7.is_some();
            end += 1;
        }
        runs.push((end - i, any_lowered));
        i = end;
    }

    // Pass 2: drain each run into exact-capacity group buffers.
    let mut groups = Vec::with_capacity(runs.len());
    let mut iter = raw_quads.into_iter();
    for (run_len, any_lowered) in runs {
        let Some((
            _,
            clip_rect,
            clip_shapes,
            alpha_mask,
            filter,
            first_quad,
            scroll_key,
            first_lowered,
        )) = iter.next()
        else {
            break;
        };
        let mut quads = Vec::with_capacity(run_len);
        quads.push(first_quad);
        let mut prelowered = if any_lowered {
            let mut v = Vec::with_capacity(run_len);
            v.push(first_lowered);
            v
        } else {
            Vec::new()
        };
        for _ in 1..run_len {
            if let Some((_, _, _, _, _, quad, _, lowered)) = iter.next() {
                quads.push(quad);
                if any_lowered {
                    prelowered.push(lowered);
                }
            }
        }
        groups.push(ClippedQuadGroup {
            clip_rect,
            clip_shapes,
            alpha_mask,
            filter,
            quads,
            overlay_index: None,
            screen_layer: None,
            shared_element: false,
            isolated_layer: None,
            scroll_container_key: scroll_key,
            call_order: 0,
            prelowered,
        });
    }
    groups
}

/// Generates the scene a flat frame draws: every quad in z order, and the
/// text, from the walk the clipped scene takes — with nothing clipped,
/// masked or filtered, and every fade premultiplied into what it fades.
///
/// With `state`, views draw with the hover, press and focus styles,
/// continuous animations and ripples it holds; without, in their base
/// style. `apply_transform` places the tree by its render transform.
pub(crate) fn generate_flat_scene(
    tree: &ViewTree,
    state: Option<&InteractionContext>,
    apply_transform: bool,
) -> FlatScene {
    let walked = walk(
        tree,
        state,
        1.0,
        apply_transform,
        true,
        ScrollContent::Inline,
        &std::collections::HashSet::new(),
        None,
    );
    FlatScene {
        quads: walked.quads.into_iter().map(|raw| raw.5).collect(),
        text: walked.text,
    }
}

/// What a flat walk emits: every quad in z order and the text.
pub(crate) struct FlatScene {
    pub(crate) quads: Vec<Quad>,
    pub(crate) text: Vec<PositionedText>,
}

/// What one walk of a tree emits, quads sorted by z (stable, so equal z
/// keeps paint order).
struct Walked {
    quads: Vec<RawQuad>,
    text: Vec<PositionedText>,
    scroll_containers: Vec<ScrollContainerInfo>,
    drops: SceneDrops,
}

/// Walks the tree from its root, then adds its exit ghosts.
///
/// `flat` walks for a frame that draws one z-sorted list: clips, clip
/// shapes, alpha masks, filters and scroll content layers are not applied,
/// and a fade folds into the opacity of what it fades instead of becoming
/// a layer.
fn walk(
    tree: &ViewTree,
    state: Option<&InteractionContext>,
    alpha: f32,
    apply_transform: bool,
    flat: bool,
    scroll_content: ScrollContent,
    cached_scroll_keys: &std::collections::HashSet<String>,
    scene_cache: Option<&mut super::scene_cache::SceneCache>,
) -> Walked {
    let mut raw_quads: Vec<RawQuad> = Vec::new();
    let mut text_items = Vec::new();
    let mut scroll_containers = Vec::new();
    let mut drops = SceneDrops::default();
    let mut z3d_lifts: Vec<(f32, usize, usize)> = Vec::new();

    // A whole-tree render transform only moves content off the settled grid
    // while it can animate (non-unit scale / partial opacity / RTT-locked). A
    // pure translation is resting positioning — `effective_render_transform`
    // snaps its offset to the device grid — so the subtree stays snappable;
    // gating on mere presence would leave everything inside an overlay
    // permanently un-snappable and fringe its 1px borders.
    let transform_animating = apply_transform
        && tree
            .effective_render_transform()
            .is_some_and(|t| !t.is_pure_translation());

    let _ = generate_clipped_scene_recursive(
        tree,
        state,
        &tree.root,
        TraversalContext {
            pos: TraversalPosition {
                parent_x: 0.0,
                parent_y: 0.0,
                parent_z: 0.0,
                accumulated_scale: 1.0,
                accumulated_rotation: 0.0,
                camera: None,
                world_3d: None,
                preserve_3d: false,
                in_3d_context: false,
            },
            clip: None,
            viewport_clip: None,
            clip_shapes: &[],
            alpha_mask: None,
            filter: None,
            inherited_text_color: None,
            inherited_font_family: None,
            inherited_typography: crate::api::TextMetricOverrides::default(),
            inherited_font_features: None,
            paper: None,
            scroll_key: None,
            apply_transform,
            alpha,
            accumulated_opacity: 1.0,
            fade_capture: FadeCapture::None,
            dynamic: transform_animating,
            flat,
            scroll_content,
        },
        cached_scroll_keys,
        &mut raw_quads,
        &mut text_items,
        &mut scroll_containers,
        &mut drops,
        scene_cache,
        None,
        None,
        &mut z3d_lifts,
    );

    // Keep DOM-later siblings that share `base_z` with an earlier `preserve-3d`
    // container painting *after* the container's micro-z-sorted atoms
    // (`(base_z, base_z + 0.00045]`), while staying strictly below
    // `OUTLINE_Z_LIFT = 0.001`.
    for &(base_z, q_end, t_end) in &z3d_lifts {
        let lifted_z = base_z + 0.0005;
        for q in &mut raw_quads[q_end..] {
            if (q.0 - base_z).abs() < 1e-6 {
                q.0 = lifted_z;
                q.5.position[2] = lifted_z;
                if let Some(ref mut lowered) = q.7 {
                    lowered.position[2] = lifted_z;
                }
            }
        }
        for t in &mut text_items[t_end..] {
            if (t.z_index - base_z).abs() < 1e-6 {
                t.z_index = lifted_z;
            }
        }
    }

    // Exit ghosts: frozen primitives of presence-managed views whose keys left
    // the tree, transformed by their exit springs. Appended after the live
    // walk so the stable z-sort keeps a ghost on top of live content in its
    // own band. Its ancestors are live views that still stand where they
    // were, so the ghost slides out *within* their clips, while the regions
    // its own views add travel with it (`Ghost::place_clip`). The scroll key
    // is dropped: ghosts change every frame, so baking them into a scroll
    // container's cached content layer would replay stale frames.
    //
    // A fading ghost takes the live side's fork (`capture_fade_subtree`): its
    // frozen content, at full alpha, is tagged with a fade region when every
    // frozen quad shares one clip, so a toast fades identically in and out;
    // placing is a function of the frozen regions, so quads that shared them
    // share them placed. Otherwise, and for an opaque (pure-slide) ghost, the
    // fade premultiplies. A flat walk drops the quads' frozen clip state and
    // always premultiplies, as it does for live content.
    for ghost in &tree.presence_ghosts {
        let xform = ghost.layer_transform();
        let shared_clip = ghost.quads.first().map(|f| (f.clip, f.alpha_mask.clone()));
        let flattenable = !flat
            && xform.opacity < FADE_OPACITY_MAX
            && !ghost.quads.is_empty()
            && ghost.quads.iter().all(|f| {
                f.clip_shapes.is_empty()
                    && f.filter.is_none()
                    && shared_clip.as_ref().is_some_and(|(clip, mask)| {
                        f.clip == *clip && alpha_masks_match(&f.alpha_mask, mask)
                    })
            })
            && ghost.text.iter().all(|t| t.filter_layer.is_none());
        let content_xform = if flattenable {
            LayerTransform {
                opacity: 1.0,
                ..xform
            }
        } else {
            xform
        };

        let mut ghost_quads = Vec::with_capacity(ghost.quads.len());
        for frozen in &ghost.quads {
            let mut quad = frozen.quad.clone();
            content_xform.apply_quad(&mut quad);
            ghost_quads.push(if flat {
                (
                    quad.position[2],
                    None,
                    Vec::new(),
                    None,
                    None,
                    quad,
                    None,
                    None,
                )
            } else {
                (
                    quad.position[2],
                    ghost.place_clip(frozen.clip, &xform),
                    ghost.place_clip_shapes(&frozen.clip_shapes, &xform),
                    ghost.place_alpha_mask(&frozen.alpha_mask, &xform),
                    ghost.place_filter(&frozen.filter, &xform),
                    quad,
                    None,
                    None,
                )
            });
        }
        let mut ghost_text = Vec::with_capacity(ghost.text.len());
        for frozen in &ghost.text {
            let mut text = frozen.clone();
            content_xform.apply_text(&mut text);
            text.clip_bounds = ghost.place_clip(frozen.clip_bounds, &xform);
            // Same caching rationale as the quad scroll key — and the view key
            // must not collide with a re-entered live view in the text
            // hit-test cache (a ghost is render-only, never hit).
            text.scroll_container_key = None;
            text.view_key = None;
            if flat {
                text.filter_layer = None;
            }
            ghost_text.push(text);
        }

        if flattenable {
            let (clip, mask) = ghost_quads
                .first()
                .map_or((None, None), |placed| (placed.1, placed.3.clone()));
            let Some(region) = fade_region(
                &ghost_quads,
                &ghost_text,
                clip,
                mask.as_ref(),
                xform.opacity,
            ) else {
                continue;
            };
            tag_fade_region(&region, &mut ghost_quads, &mut ghost_text);
        }
        raw_quads.extend(ghost_quads);
        text_items.extend(ghost_text);
    }

    raw_quads.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    Walked {
        quads: raw_quads,
        text: text_items,
        scroll_containers,
        drops,
    }
}

/// Premultiplies every fade region the z-sort split into several groups.
///
/// A fade region is one layer only while its quads stay one group. Content
/// from outside it that sorts between two of its quads — a descendant raised
/// by `z_index` above a sibling of the fading view — splits it, and each part
/// would composite as a layer of its own, overlapping parts blending twice. A
/// split region's quads and text take the per-primitive fade instead.
fn premultiply_split_fades(
    mut groups: Vec<ClippedQuadGroup>,
    text: &mut [PositionedText],
) -> Vec<ClippedQuadGroup> {
    let mut group_counts: std::collections::HashMap<u64, (usize, f32)> =
        std::collections::HashMap::new();
    for filter in groups.iter().filter_map(|g| g.filter.as_ref()) {
        if filter.is_fade() {
            group_counts
                .entry(filter.identity())
                .or_insert((0, filter.opacity))
                .0 += 1;
        }
    }
    group_counts.retain(|_, (count, _)| *count > 1);
    if group_counts.is_empty() {
        return groups;
    }
    tracing::debug!(
        regions = group_counts.len(),
        "fade regions split by the z-sort premultiply instead of flattening"
    );
    let opacities = group_counts
        .into_iter()
        .map(|(id, (_, opacity))| (id, opacity))
        .collect();
    premultiply_fade_groups(&mut groups, &opacities);
    for item in text {
        if let Some(&opacity) = item.filter_layer.and_then(|id| opacities.get(&id)) {
            item.filter_layer = None;
            LayerTransform::fade(opacity).apply_text(item);
        }
    }
    merge_clip_groups(groups)
}

/// Turns the fade regions in `opacities` (identity → opacity) back into plain
/// groups with the fade premultiplied into each quad — the per-primitive fade
/// for a region that can't be a layer. The regions' text is the caller's to
/// untag and premultiply the same way.
fn premultiply_fade_groups(
    groups: &mut [ClippedQuadGroup],
    opacities: &std::collections::HashMap<u64, f32>,
) {
    for group in groups {
        let Some(&opacity) = group
            .filter
            .as_ref()
            .and_then(|f| opacities.get(&f.identity()))
        else {
            continue;
        };
        let premultiply = LayerTransform::fade(opacity);
        for quad in &mut group.quads {
            premultiply.apply_quad(quad);
        }
        group.prelowered.clear();
        group.filter = None;
    }
}

/// Generates the complete scene (quads + text) in one walk **without** the
/// persistent scene-fragment cache — the entry point for trees borrowed
/// immutably.
///
/// The cached entry point ([`ViewTree::generate_clipped_scene_with_cache`])
/// needs `&mut self` to own its per-frame [`SceneCache`](super::scene_cache::SceneCache).
/// Trees read out of a parent as `&ViewTree` — overlay layers, and the two
/// screens of a [`ScreenTransition`](super::ScreenTransition) — can't satisfy
/// that, and as transient/secondary content they don't want persistent caching
/// anyway. This runs the same single walk with no fragment cache and no
/// cached-scroll-key skipping, so every producer of
/// [`ClippedQuadGroup`](super::ClippedQuadGroup)s funnels through one traversal.
///
/// No content layer serves these trees' scroll containers (the cache is
/// keyed on persistent main-tree containers), so a container that caches its
/// content draws it inline, clipped to its viewport.
pub fn generate_clipped_scene_uncached(
    tree: &ViewTree,
    state: &InteractionContext,
    alpha: f32,
) -> SceneOutput {
    generate_clipped_scene(
        tree,
        state,
        alpha,
        ScrollContent::Inline,
        &std::collections::HashSet::new(),
        None,
    )
}

/// One keyed subtree singled out for regeneration: the root→target ancestor
/// chain contributes traversal context only, off-path siblings are skipped,
/// and the target subtree runs the normal walk — including its cache insert,
/// which is the point.
pub(super) struct ScopedTarget {
    /// Every [`ViewId`](crate::api::ViewId) on the root→target chain, target
    /// inclusive.
    pub path: std::collections::HashSet<crate::api::ViewId>,
    /// The keyed view whose subtree regenerates normally.
    pub target: crate::api::ViewId,
}

/// Regenerates one keyed subtree's fragment into `scene_cache` — the same
/// walk [`generate_clipped_scene`] runs tree-wide, bounded to `scope`.
///
/// The emitted quads/text are discarded: the product is the cache insert the
/// target subtree performs at the end of its walk (with a fresh generation
/// stamp), which is exactly what a shared-element morph re-clones. Ancestors
/// on the path accumulate context (position, clips, scale, opacity, camera,
/// text color) precisely as the tree-wide walk would, so the fragment's
/// baked-in coordinates and its context hash agree with a full generation of
/// the same tree — but they neither replay from nor write to the cache:
/// replaying would stop the walk above the target, and writing would store
/// ancestor fragments missing their off-path siblings' content.
pub(super) fn generate_scoped_fragment(
    tree: &ViewTree,
    state: &InteractionContext,
    alpha: f32,
    scope: &ScopedTarget,
    scene_cache: &mut super::scene_cache::SceneCache,
) {
    let mut raw_quads = Vec::new();
    let mut text_items = Vec::new();
    let mut scroll_containers = Vec::new();
    let mut drops = SceneDrops::default();
    let mut z3d_lifts: Vec<(f32, usize, usize)> = Vec::new();

    let apply_transform = tree.effective_render_transform().is_some();
    let transform_animating = tree
        .effective_render_transform()
        .is_some_and(|t| !t.is_pure_translation());

    let _ = generate_clipped_scene_recursive(
        tree,
        Some(state),
        &tree.root,
        TraversalContext {
            pos: TraversalPosition {
                parent_x: 0.0,
                parent_y: 0.0,
                parent_z: 0.0,
                accumulated_scale: 1.0,
                accumulated_rotation: 0.0,
                camera: None,
                world_3d: None,
                preserve_3d: false,
                in_3d_context: false,
            },
            clip: None,
            viewport_clip: None,
            clip_shapes: &[],
            alpha_mask: None,
            filter: None,
            inherited_text_color: None,
            inherited_font_family: None,
            inherited_typography: crate::api::TextMetricOverrides::default(),
            inherited_font_features: None,
            paper: None,
            scroll_key: None,
            apply_transform,
            alpha,
            accumulated_opacity: 1.0,
            fade_capture: FadeCapture::None,
            dynamic: transform_animating,
            flat: false,
            // As `generate_clipped_scene_with_cache` walks: the fragment's
            // context hash must agree with that walk's.
            scroll_content: ScrollContent::Layered,
        },
        &std::collections::HashSet::new(),
        &mut raw_quads,
        &mut text_items,
        &mut scroll_containers,
        &mut drops,
        Some(scene_cache),
        Some(scope),
        None,
        &mut z3d_lifts,
    );
}

/// Captures a fading subtree so it composites as one surface.
///
/// Re-enters the walk for `view` with [`FadeCapture::LiftRoot`] and its output
/// redirected into fresh buffers, so the subtree is produced at full alpha with
/// offset/scale folded as usual. The captured content is then either:
///
/// * **Tagged with a fade region** ([`FilterRegion::fade`]) — when every quad
///   in it is clipped exactly as the incoming context clips it. The
///   compositor's layer arm renders the region into a layer at its place in
///   paint order and composites it at the fade's opacity through that clip,
///   so overlapping translucent children fade as one surface (CSS `opacity`).
/// * **Premultiplied inline** — under a stencil clip or a filtered ancestor,
///   or when a clip, mask, filter or scroll-cache routing changes inside the
///   subtree: the layer arm renders one group per layer, and any of those
///   would split the subtree into several.
///
/// One level deep: a nested fading descendant premultiplies inside the
/// captured content (its capture re-entry sees
/// [`FadeCapture::Inside`](FadeCapture::Inside)).
fn capture_fade_subtree(
    tree: &ViewTree,
    state: Option<&InteractionContext>,
    view: &View,
    ctx: TraversalContext,
    cached_scroll_keys: &std::collections::HashSet<String>,
    quads: &mut Vec<RawQuad>,
    text_items: &mut Vec<PositionedText>,
    scroll_containers: &mut Vec<ScrollContainerInfo>,
    drops: &mut SceneDrops,
    scene_cache: Option<&mut super::scene_cache::SceneCache>,
    opacity: f32,
    scope: Option<&ScopedTarget>,
) -> bool {
    let mut captured_quads = Vec::new();
    let mut captured_text = Vec::new();
    let mut captured_z3d_lifts: Vec<(f32, usize, usize)> = Vec::new();
    let skipped_cached_scroll = generate_clipped_scene_recursive(
        tree,
        state,
        view,
        TraversalContext {
            fade_capture: FadeCapture::LiftRoot,
            ..ctx
        },
        cached_scroll_keys,
        &mut captured_quads,
        &mut captured_text,
        scroll_containers,
        drops,
        scene_cache,
        scope,
        None,
        &mut captured_z3d_lifts,
    );

    let incoming_mask = ctx.alpha_mask.cloned();
    // A layer is a quad group; text alone has no group to render into.
    let flattenable = !captured_quads.is_empty()
        && ctx.clip_shapes.is_empty()
        && ctx.filter.is_none()
        && captured_quads
            .iter()
            .all(|(_, clip, shapes, mask, filter, _, scroll_key, _)| {
                *clip == ctx.clip
                    && shapes.is_empty()
                    && alpha_masks_match(mask, &incoming_mask)
                    && filter.is_none()
                    && scroll_key.is_none()
            })
        && captured_text
            .iter()
            .all(|t| t.filter_layer.is_none() && t.scroll_container_key.is_none());

    if flattenable {
        // No region means nothing would show: nothing to emit.
        if let Some(region) = fade_region(
            &captured_quads,
            &captured_text,
            ctx.clip,
            ctx.alpha_mask,
            opacity,
        ) {
            tag_fade_region(&region, &mut captured_quads, &mut captured_text);
            quads.extend(captured_quads);
            text_items.extend(captured_text);
        }
        return skipped_cached_scroll;
    }

    let premultiply = LayerTransform::fade(opacity);
    for (z, clip, shapes, mask, filter, mut quad, scroll_key, _) in captured_quads {
        premultiply.apply_quad(&mut quad);
        quads.push((z, clip, shapes, mask, filter, quad, scroll_key, None));
    }
    for mut text in captured_text {
        premultiply.apply_text(&mut text);
        text_items.push(text);
    }
    skipped_cached_scroll
}

/// Grows the filter layer `region` — tagged on its element's box while the
/// subtree was walked — to everything that subtree paints, and retags its
/// quads and text with the grown region.
///
/// A filter applies to all of its element's painting: a box-shadow, an
/// outline, children overflowing the box. The layer keeps the box too, so a
/// chain that paints where nothing is drawn still covers the element. A
/// filtered descendant is its own layer and keeps its own tag.
fn grow_filter_layer(region: &FilterRegion, quads: &mut [RawQuad], text: &mut [PositionedText]) {
    let id = region.identity();
    let ink = content_extents(
        quads
            .iter()
            .filter(|raw| raw.4.as_ref() == Some(region))
            .map(|raw| &raw.5),
        text.iter().filter(|item| item.filter_layer == Some(id)),
    );
    let [x, y, width, height] = region.bounds;
    let Some([ink_x, ink_y, ink_width, ink_height]) = ink else {
        return;
    };
    let left = x.min(ink_x);
    let top = y.min(ink_y);
    let right = (x + width).max(ink_x + ink_width);
    let bottom = (y + height).max(ink_y + ink_height);
    let bounds = [left, top, right - left, bottom - top];
    if bounds == region.bounds {
        return;
    }

    let grown = region.grown_to(bounds);
    for raw in quads
        .iter_mut()
        .filter(|raw| raw.4.as_ref() == Some(region))
    {
        raw.4 = Some(grown.clone());
    }
    for item in text.iter_mut().filter(|item| item.filter_layer == Some(id)) {
        item.filter_layer = Some(grown.identity());
    }
}

/// The fade region for content clipped by `clip` and `mask`: a layer over the
/// content's extents within them, composited at `opacity`. `None` when
/// nothing would show — nothing paints inside the clip, or the fade is at
/// [`FADE_OPACITY_MIN`].
///
/// The extents, not the fading view's box: a subtree's ink leaves its box
/// (shadows, overflowing children), and the layer is the whole target. Cut to
/// the clip, a layer is never larger than what can show — a page taller than
/// the window fading in asks for a window-sized target, not one past the
/// device's texture limit.
pub(super) fn fade_region(
    quads: &[RawQuad],
    text: &[PositionedText],
    clip: Option<[f32; 4]>,
    mask: Option<&AlphaMaskRegion>,
    opacity: f32,
) -> Option<FilterRegion> {
    let mut bounds = content_extents(quads.iter().map(|q| &q.5), text)?;
    for cut in clip.into_iter().chain(mask.map(|m| m.bounds)) {
        bounds = intersect_clip_rects(Some(cut), bounds);
    }
    (bounds[2] > 0.0 && bounds[3] > 0.0 && opacity > FADE_OPACITY_MIN)
        .then(|| FilterRegion::fade(bounds, opacity))
}

/// Tags every quad and text run with `region`, making them one layer.
fn tag_fade_region(region: &FilterRegion, quads: &mut [RawQuad], text: &mut [PositionedText]) {
    for quad in quads {
        quad.4 = Some(region.clone());
    }
    for item in text {
        item.filter_layer = Some(region.identity());
    }
}

/// Number of distinct micro-z sub-bands carved inside `(base_z, base_z + 0.00045]`
/// for independent sibling `TransformStyle::Preserve3d` containers that share
/// the exact same `base_z` (staying strictly below `OUTLINE_Z_LIFT = 0.001`).
const PRESERVE_3D_Z_SLOTS: usize = 4;

/// Recorded 3D atom participating in an open `TransformStyle::Preserve3d`
/// rendering context.
struct Atom3DEntry {
    geom: crate::math::transform3d::Atom3D,
    quad_range: std::ops::Range<usize>,
    text_range: std::ops::Range<usize>,
}

/// Active 3D rendering context established by an outermost
/// `TransformStyle::Preserve3d` container. Collects each participating 3D plane
/// atom and depth-sorts their emitted quads/text on context exit.
struct Context3DTracker {
    base_z: f32,
    quads_start: usize,
    text_start: usize,
    atoms: Vec<Atom3DEntry>,
}

impl Context3DTracker {
    fn new(base_z: f32, quads_start: usize, text_start: usize) -> Self {
        Self {
            base_z,
            quads_start,
            text_start,
            atoms: Vec::new(),
        }
    }

    fn push_atom(
        &mut self,
        geom: crate::math::transform3d::Atom3D,
        quad_range: std::ops::Range<usize>,
        text_range: std::ops::Range<usize>,
    ) {
        if quad_range.is_empty() && text_range.is_empty() {
            return;
        }
        self.atoms.push(Atom3DEntry {
            geom,
            quad_range,
            text_range,
        });
    }

    /// Reorders `quads[self.quads_start..]` and `text_items[self.text_start..]`
    /// into exact back-to-front painter's order and assigns strictly ascending
    /// micro-z values within `(base_z, base_z + 0.00045]` (strictly below
    /// `OUTLINE_Z_LIFT = 0.001`).
    fn finalize(
        &self,
        quads: &mut [RawQuad],
        text_items: &mut [PositionedText],
        slot_index: usize,
    ) -> bool {
        if self.atoms.is_empty() {
            return false;
        }
        let geoms: Vec<_> = self.atoms.iter().map(|a| a.geom).collect();
        let order = if geoms.len() >= 2 {
            crate::math::transform3d::sort_3d_atoms(&geoms)
        } else {
            vec![0]
        };

        let total_q = quads.len().saturating_sub(self.quads_start);
        let total_t = text_items.len().saturating_sub(self.text_start);
        let mut sorted_quads: Vec<RawQuad> = Vec::with_capacity(total_q);
        let mut sorted_text: Vec<PositionedText> = Vec::with_capacity(total_t);

        let slot = slot_index.min(PRESERVE_3D_Z_SLOTS - 1) as f32;
        let band_start = self.base_z + 0.00001 + slot * 0.00011;
        let band_span = 0.00010;
        let m = order.len() as f32;
        let step = band_span / (m + 1.0);

        for (rank, &atom_idx) in order.iter().enumerate() {
            let entry = &self.atoms[atom_idx];
            let atom_z = band_start + (rank as f32 + 1.0) * step;
            let outline_z = atom_z + step * 0.25;

            for q in &quads[entry.quad_range.clone()] {
                let mut cloned = q.clone();
                let z = if cloned.5.style.is_outline_only() {
                    outline_z
                } else {
                    atom_z
                };
                cloned.0 = z;
                cloned.5.position[2] = z;
                if let Some(ref mut lowered) = cloned.7 {
                    lowered.position[2] = z;
                }
                sorted_quads.push(cloned);
            }
            for t in &text_items[entry.text_range.clone()] {
                let mut cloned = t.clone();
                cloned.z_index = atom_z;
                sorted_text.push(cloned);
            }
        }

        debug_assert_eq!(sorted_quads.len(), total_q);
        debug_assert_eq!(sorted_text.len(), total_t);
        if sorted_quads.len() == total_q {
            quads[self.quads_start..].clone_from_slice(&sorted_quads);
        }
        if sorted_text.len() == total_t {
            text_items[self.text_start..].clone_from_slice(&sorted_text);
        }
        true
    }
}

/// State kept live across child recursion in [`generate_clipped_scene_recursive`].
///
/// Rare owned regions (clip shapes, alpha masks, filter layers) are boxed so the
/// common path allocates nothing and keeps the recursive frame under ~1 KiB in
/// unoptimized builds.
struct EnteredSceneNode<'a> {
    scoped_ancestor: bool,
    child_scope: Option<&'a ScopedTarget>,
    quads_start: usize,
    text_start: usize,
    scroll_start: usize,
    x: f32,
    y: f32,
    base_width: f32,
    base_height: f32,
    effective_z: f32,
    accumulated_scale: f32,
    accumulated_opacity: f32,
    child_pos: TraversalPosition,
    child_clip: Option<[f32; 4]>,
    child_viewport_clip: Option<[f32; 4]>,
    #[expect(clippy::box_collection)]
    child_clip_shapes_owned: Option<Box<Vec<ClipRegion>>>,
    child_alpha_mask_owned: Option<Box<AlphaMaskRegion>>,
    clears_alpha_mask: bool,
    effective_filter_owned: Option<Box<FilterRegion>>,
    child_text_color: Option<Color>,
    paper: Option<[f32; 3]>,
    child_scroll_key: Option<std::sync::Arc<str>>,
    suppressed_overscan: bool,
    child_opacity: f32,
    child_dynamic: bool,
    /// True when this node is the outermost `TransformStyle::Preserve3d` root
    /// that opens and finalizes a `Context3DTracker`.
    starts_3d_context: bool,
    /// True when this node sets `TransformStyle::Preserve3d`.
    is_preserve_3d: bool,
    /// 3D plane atom geometry for this node when participating in a 3D context.
    self_atom_3d: Option<crate::math::transform3d::Atom3D>,
}

// Transient return value of `enter_scene_node` (never stored in collections);
// keeping `Descend` inline avoids a heap allocation per view during traversal.
#[allow(clippy::large_enum_variant)]
enum EnterOutcome<'a> {
    Done {
        skipped_cached_scroll: bool,
        cache_hit: bool,
    },
    SkippedCachedScroll(EnteredSceneNode<'a>),
    FadeCapture(f32),
    Descend(EnteredSceneNode<'a>),
}

/// Recursive scene generation producing both quads and text in one walk.
///
/// Returns `true` when this node or any descendant short-circuited via a
/// cached scroll container (`cached_scroll_keys`), signalling enclosing keyed
/// ancestors not to store an incomplete `SceneCache` fragment.
///
/// The per-node emission and cache writeback live in out-of-line helpers
/// ([`enter_scene_node`] and [`exit_scene_node`]) so each recursive frame only
/// carries the compact [`EnteredSceneNode`] across children.
#[allow(clippy::too_many_arguments)]
fn generate_clipped_scene_recursive<'a>(
    tree: &ViewTree,
    state: Option<&InteractionContext>,
    view: &'a View,
    mut ctx: TraversalContext<'_>,
    cached_scroll_keys: &std::collections::HashSet<String>,
    quads: &mut Vec<RawQuad>,
    text_items: &mut Vec<PositionedText>,
    scroll_containers: &mut Vec<ScrollContainerInfo>,
    drops: &mut SceneDrops,
    mut scene_cache: Option<&mut super::scene_cache::SceneCache>,
    scope: Option<&'a ScopedTarget>,
    mut tracker_3d: Option<&mut Context3DTracker>,
    z3d_lifts: &mut Vec<(f32, usize, usize)>,
) -> bool {
    // A view opted out of ancestor scroll caching renders directly in the main
    // scene pass clipped to the ancestor's live visible viewport rather than
    // baking into an enclosing cached scroll container's RTT.
    if !ctx.flat
        && ctx.scroll_content == ScrollContent::Layered
        && view.style.exclude_from_scroll_cache
        && ctx.scroll_key.is_some()
    {
        ctx.scroll_key = None;
        ctx.clip = ctx.viewport_clip;
    }

    let (entered, skipped_self) = match enter_scene_node(
        tree,
        state,
        view,
        &ctx,
        cached_scroll_keys,
        quads,
        text_items,
        scroll_containers,
        drops,
        scene_cache.as_deref(),
        scope,
        tracker_3d.as_deref().map_or(0, |t| t.atoms.len()),
    ) {
        EnterOutcome::Done {
            skipped_cached_scroll,
            cache_hit,
        } => {
            if cache_hit {
                if let Some(cache) = scene_cache {
                    cache.record_hit();
                }
                if !ctx.pos.in_3d_context
                    && view.style.transform_style_val() == crate::api::TransformStyle::Preserve3d
                {
                    let base_z = ctx.pos.parent_z + view.style.z_index;
                    z3d_lifts.push((base_z, quads.len(), text_items.len()));
                }
            }
            return skipped_cached_scroll;
        }
        EnterOutcome::SkippedCachedScroll(entered) => (entered, true),
        EnterOutcome::FadeCapture(opacity) => {
            return capture_fade_subtree(
                tree,
                state,
                view,
                ctx,
                cached_scroll_keys,
                quads,
                text_items,
                scroll_containers,
                drops,
                scene_cache,
                opacity,
                scope,
            );
        }
        EnterOutcome::Descend(entered) => (entered, false),
    };

    let child_clip_shapes_ref: &[ClipRegion] = entered
        .child_clip_shapes_owned
        .as_deref()
        .map_or(ctx.clip_shapes, Vec::as_slice);
    let child_alpha_mask: Option<&AlphaMaskRegion> = if entered.clears_alpha_mask {
        None
    } else {
        entered.child_alpha_mask_owned.as_deref().or(ctx.alpha_mask)
    };
    let effective_filter: Option<&FilterRegion> =
        entered.effective_filter_owned.as_deref().or(ctx.filter);
    let child_fade_capture = match ctx.fade_capture {
        FadeCapture::None => FadeCapture::None,
        FadeCapture::LiftRoot | FadeCapture::Inside => FadeCapture::Inside,
    };

    let cull = CullContext {
        state,
        alpha: ctx.alpha,
        apply_transform: ctx.apply_transform,
    };
    let frame = PaintFrame {
        x: entered.child_pos.parent_x,
        y: entered.child_pos.parent_y,
        scale: entered.child_pos.accumulated_scale,
        rotation: entered.child_pos.accumulated_rotation,
    };

    let child_typography = ctx
        .inherited_typography
        .merge(view.style.inherited_text_metrics());
    let child_font_features = view
        .style
        .inherited_font_features()
        .or(ctx.inherited_font_features);
    if skipped_self {
        let child_font_family = view
            .style
            .font_family
            .as_deref()
            .or(ctx.inherited_font_family);
        for child in &view.children {
            if entered.child_pos.camera.is_none()
                && entered.child_pos.world_3d.is_none()
                && !entered.child_pos.in_3d_context
                && is_child_outside_clip(tree, cull, child, frame, entered.child_viewport_clip)
            {
                continue;
            }
            walk_skipped_cached_scroll_subtree(
                tree,
                state,
                child,
                TraversalContext {
                    pos: entered.child_pos,
                    clip: entered.child_viewport_clip,
                    viewport_clip: entered.child_viewport_clip,
                    clip_shapes: child_clip_shapes_ref,
                    alpha_mask: child_alpha_mask,
                    filter: effective_filter,
                    inherited_text_color: entered.child_text_color,
                    inherited_font_family: child_font_family,
                    inherited_typography: child_typography,
                    inherited_font_features: child_font_features,
                    paper: entered.paper,
                    scroll_key: None,
                    apply_transform: ctx.apply_transform,
                    alpha: ctx.alpha,
                    accumulated_opacity: entered.child_opacity,
                    fade_capture: child_fade_capture,
                    dynamic: entered.child_dynamic,
                    flat: ctx.flat,
                    scroll_content: ctx.scroll_content,
                },
                cached_scroll_keys,
                quads,
                text_items,
                scroll_containers,
                drops,
                scene_cache.as_deref_mut(),
            );
        }
        if let Some(ref key) = view.key
            && !entered.scoped_ancestor
            && let Some(cache) = scene_cache
        {
            cache.remove(key);
        }
        return true;
    }

    // 3D rendering context lifecycle:
    // - If this node starts a 3D context (outermost `Preserve3d`), open a local
    //   tracker, record this node's own atom before descending, and finalize
    //   painter's order sorting before `exit_scene_node` caches the subtree.
    // - If we are already inside an ancestor's 3D context and the parent is
    //   `Preserve3d`:
    //   - `Preserve3d` node: record own atom now and pass the tracker down so
    //     each child creates its own independent atom.
    //   - `Flat` node: pass `None` down (children flatten onto this plane) and
    //     record ONE atom covering `[quads_start..quads.len()]` after return.
    let mut local_tracker = entered.starts_3d_context.then(|| {
        let mut t =
            Context3DTracker::new(entered.effective_z, entered.quads_start, entered.text_start);
        if let Some(atom) = entered.self_atom_3d {
            t.push_atom(
                atom,
                entered.quads_start..quads.len(),
                entered.text_start..text_items.len(),
            );
        }
        t
    });
    if !entered.starts_3d_context
        && ctx.pos.preserve_3d
        && entered.is_preserve_3d
        && let Some(t) = tracker_3d.as_deref_mut()
        && let Some(atom) = entered.self_atom_3d
    {
        t.push_atom(
            atom,
            entered.quads_start..quads.len(),
            entered.text_start..text_items.len(),
        );
    }

    let scroll_info_idx = entered
        .child_scroll_key
        .as_ref()
        .and_then(|_| scroll_containers.len().checked_sub(1));
    let nested_filters_before = drops.nested_filters;
    let mut skipped_cached_scroll = entered.suppressed_overscan;
    for child in &view.children {
        if entered.child_pos.camera.is_none()
            && entered.child_pos.world_3d.is_none()
            && !entered.child_pos.in_3d_context
            && is_child_outside_clip(tree, cull, child, frame, entered.child_clip)
        {
            continue;
        }
        let child_tracker: Option<&mut Context3DTracker> = if local_tracker.is_some() {
            local_tracker.as_mut()
        } else if entered.is_preserve_3d {
            tracker_3d.as_deref_mut()
        } else {
            None
        };
        skipped_cached_scroll |= generate_clipped_scene_recursive(
            tree,
            state,
            child,
            TraversalContext {
                pos: entered.child_pos,
                clip: entered.child_clip,
                viewport_clip: entered.child_viewport_clip,
                clip_shapes: child_clip_shapes_ref,
                alpha_mask: child_alpha_mask,
                filter: effective_filter,
                inherited_text_color: entered.child_text_color,
                inherited_font_family: view
                    .style
                    .font_family
                    .as_deref()
                    .or(ctx.inherited_font_family),
                inherited_typography: child_typography,
                inherited_font_features: child_font_features,
                paper: entered.paper,
                scroll_key: entered.child_scroll_key.as_ref().or(ctx.scroll_key),
                apply_transform: ctx.apply_transform,
                alpha: ctx.alpha,
                accumulated_opacity: entered.child_opacity,
                fade_capture: child_fade_capture,
                dynamic: entered.child_dynamic,
                flat: ctx.flat,
                scroll_content: ctx.scroll_content,
            },
            cached_scroll_keys,
            quads,
            text_items,
            scroll_containers,
            drops,
            if entered.suppressed_overscan {
                None
            } else {
                scene_cache.as_deref_mut()
            },
            entered.child_scope,
            child_tracker,
            z3d_lifts,
        );
    }

    if let Some(ref tracker) = local_tracker {
        let slot = z3d_lifts
            .iter()
            .filter(|&&(bz, _, _)| (bz - tracker.base_z).abs() < 1e-6)
            .count();
        if tracker.finalize(quads, text_items, slot) {
            z3d_lifts.push((tracker.base_z, quads.len(), text_items.len()));
        }
    } else if !entered.starts_3d_context
        && ctx.pos.preserve_3d
        && !entered.is_preserve_3d
        && let Some(t) = tracker_3d
        && let Some(atom) = entered.self_atom_3d
    {
        t.push_atom(
            atom,
            entered.quads_start..quads.len(),
            entered.text_start..text_items.len(),
        );
    }

    if let Some(idx) = scroll_info_idx {
        let inner_nested: usize = scroll_containers[idx + 1..]
            .iter()
            .map(|sc| sc.nested_filters)
            .sum();
        scroll_containers[idx].nested_filters =
            (drops.nested_filters - nested_filters_before).saturating_sub(inner_nested);
    }

    exit_scene_node(
        view,
        &ctx,
        &entered,
        state,
        skipped_cached_scroll,
        quads,
        text_items,
        scroll_containers,
        scene_cache,
    );
    skipped_cached_scroll
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn enter_scene_node<'a>(
    tree: &ViewTree,
    state: Option<&InteractionContext>,
    view: &'a View,
    ctx: &TraversalContext<'_>,
    cached_scroll_keys: &std::collections::HashSet<String>,
    quads: &mut Vec<RawQuad>,
    text_items: &mut Vec<PositionedText>,
    scroll_containers: &mut Vec<ScrollContainerInfo>,
    drops: &mut SceneDrops,
    scene_cache: Option<&super::scene_cache::SceneCache>,
    mut scope: Option<&'a ScopedTarget>,
    atom_dom_order: usize,
) -> EnterOutcome<'a> {
    // Scoped generation (see [`generate_scoped_fragment`]): at the target the
    // scope lifts and the subtree runs the normal walk; on the ancestor chain
    // the walk accumulates context but must not touch the cache; everywhere
    // else it stops.
    let scoped_ancestor = match scope {
        Some(s) if view.id() == s.target => {
            scope = None;
            false
        }
        Some(s) => {
            if !s.path.contains(&view.id()) {
                return EnterOutcome::Done {
                    skipped_cached_scroll: false,
                    cache_hit: false,
                };
            }
            true
        }
        None => false,
    };
    let TraversalPosition {
        parent_x,
        parent_y,
        parent_z,
        accumulated_scale,
        accumulated_rotation: parent_rot,
        ..
    } = ctx.pos;
    let current_clip = ctx.clip;
    let current_clip_shapes = ctx.clip_shapes;
    let current_alpha_mask = ctx.alpha_mask;
    let current_filter = ctx.filter;
    let inherited_text_color = ctx.inherited_text_color;
    let effective_font_family = view
        .style
        .font_family
        .as_deref()
        .or(ctx.inherited_font_family);
    let effective_typography = ctx
        .inherited_typography
        .merge(view.style.inherited_text_metrics());
    let effective_font_features = view
        .style
        .inherited_font_features()
        .or(ctx.inherited_font_features);
    let paper_beneath = ctx.paper;
    let current_scroll_key = ctx.scroll_key;
    let apply_transform = ctx.apply_transform;
    let alpha = ctx.alpha;
    let incoming_opacity = ctx.accumulated_opacity;
    let fade_capture = ctx.fade_capture;
    // --- Layout lookup (ONCE, was 2x) ---
    let Some(node) = tree.get_node_for_view(view.id()) else {
        return EnterOutcome::Done {
            skipped_cached_scroll: false,
            cache_hit: false,
        };
    };
    let Ok(layout) = tree.get_layout(node) else {
        return EnterOutcome::Done {
            skipped_cached_scroll: false,
            cache_hit: false,
        };
    };

    // --- Base coordinates (ONCE, was 2x) ---
    let (loc_x, loc_y) = rotate_vec(
        layout.location.x * accumulated_scale,
        layout.location.y * accumulated_scale,
        parent_rot,
    );
    let base_x = parent_x + loc_x;
    let base_y = parent_y + loc_y;

    // --- Group-opacity capture (fading subtrees flatten for compositing) ---
    // A node fading via `NodeTransform` re-enters this function with
    // `lift_node_opacity` set and its output redirected into fresh buffers:
    // the subtree renders at full alpha (offset/scale still folded) and the
    // fade is applied when the flattened content is composited — CSS group
    // opacity, where overlapping translucent children fade as one surface.
    // Content that can't be flattened is premultiplied back inline, which is
    // byte-identical to what the fold below would have produced — and the
    // fold is all a flat walk, which has no layers, ever does.
    if !ctx.flat
        && !ctx.pos.in_3d_context
        && fade_capture == FadeCapture::None
        && let Some(nt) = tree.render_node_transform(view)
        && nt.opacity < FADE_OPACITY_MAX
    {
        return EnterOutcome::FadeCapture(nt.opacity);
    }

    // --- Per-node render transform (offset + scale + opacity, no rebuild) ---
    // Folded at the top of the recursion so the node's own quads AND its entire
    // subtree move/scale/fade together: the offset shifts the base coords, the
    // scale compounds into `accumulated_scale` (cascading to child positions,
    // quad sizes, corner radii, and text), and the opacity multiplies into the
    // inherited `accumulated_opacity` that rides the existing `opacity_mult`
    // cascade. The symmetric fold in `node_at_recursive` keeps a transformed
    // node hittable at its rendered position. Folding before the scene-cache
    // check (below) means an offset/scale change shifts `(x, y, size)` and so
    // misses the cache and regenerates; a pure opacity change keeps the same
    // position, handled by cache invalidation on `set_node_transform`.
    //
    // At a capture root, this node's own opacity stays out of the fold (it
    // becomes the flattened layer's blit opacity), which also means any scene
    // fragment cached beneath a fading key stores full-alpha content —
    // exit-ghost capture accounts for it via the opacity captured at removal.
    let incoming_accumulated_scale = accumulated_scale;
    let (base_x, base_y, accumulated_scale, accumulated_opacity, node_transform_moves, nt_offset) =
        if let Some(nt) = tree.render_node_transform(view) {
            let node_opacity = if fade_capture == FadeCapture::LiftRoot {
                1.0
            } else {
                nt.opacity
            };
            // A NodeTransform that only fades (no offset, unit scale) leaves
            // geometry on the settled grid; one that shifts or scales it does not.
            let moves = nt.offset.0 != 0.0 || nt.offset.1 != 0.0 || nt.scale != 1.0;
            let (nt_dx, nt_dy) = rotate_vec(
                nt.offset.0 * accumulated_scale,
                nt.offset.1 * accumulated_scale,
                parent_rot,
            );
            (
                base_x + nt_dx,
                base_y + nt_dy,
                accumulated_scale * nt.scale,
                incoming_opacity * node_opacity,
                moves,
                nt.offset,
            )
        } else {
            (
                base_x,
                base_y,
                accumulated_scale,
                incoming_opacity,
                false,
                (0.0, 0.0),
            )
        };
    // A clipped walk's capture leaves out a fade too faint to show
    // (`fade_region`); a flat walk folds the fade in, so it leaves the
    // subtree out here — a morph's hidden destination among it.
    if ctx.flat && accumulated_opacity <= FADE_OPACITY_MIN {
        return EnterOutcome::Done {
            skipped_cached_scroll: false,
            cache_hit: false,
        };
    }

    let base_width = layout.size.width * accumulated_scale;
    let base_height = layout.size.height * accumulated_scale;

    if let ReplayOutcome::Hit {
        skipped_cached_scroll,
    } = try_replay_scene_fragment(
        tree,
        view,
        ctx,
        scoped_ancestor,
        scene_cache,
        cached_scroll_keys,
        (base_x, base_y, base_width, base_height),
        (accumulated_scale, parent_rot, accumulated_opacity),
        node_transform_moves,
        quads,
        text_items,
        scroll_containers,
    ) {
        return EnterOutcome::Done {
            skipped_cached_scroll,
            cache_hit: true,
        };
    }

    // Track output range for caching this subtree
    let quads_start = quads.len();
    let text_start = text_items.len();
    let scroll_start = scroll_containers.len();

    // --- Render transform (ONCE, was 2x) ---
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

    // --- Effective style (ONCE, was 1-4x) ---
    let mut effective_style = effective_style(tree, view, state);

    // Combine the whole-tree RenderTransform opacity with the accumulated
    // per-node NodeTransform opacity and this node's style-level subtree
    // opacity. The node's own quads carry it as their instance opacity and
    // its text as colour alpha, so this single fold dims the node and — via
    // `child_opacity` passed to children — its subtree. `accumulated_opacity`
    // itself stays the incoming value: it keys this node's own cache fragment.
    let child_opacity = accumulated_opacity * effective_style.subtree_opacity;
    let opacity_mult = opacity_mult * child_opacity;

    if let Some(ref animation) = view.animation
        && let Some(state) = state
    {
        apply_continuous_animation(&mut effective_style, animation, state.time());
    }

    resolve_deferred_shape(&mut effective_style, width, height);

    let combined_scale = scale * accumulated_scale;

    // Translation (in the parent's rotated frame when `parent_rot != 0.0`).
    let (tx, ty) = rotate_vec(
        effective_style.translation[0] * combined_scale,
        effective_style.translation[1] * combined_scale,
        parent_rot,
    );
    let (tx_tree, ty_tree) = rotate_vec(
        effective_style.translation[0] * accumulated_scale,
        effective_style.translation[1] * accumulated_scale,
        parent_rot,
    );
    let x = x + tx;
    let y = y + ty;

    // Device-pixel snapping (crisp 1× borders/edges). Only for a static,
    // axis-aligned node: there the rect below *is* the settled layout rect, so
    // snapping it to the device grid can't quantise in-flight motion. Animated
    // or scrolled subtrees (`dynamic`) and transformed/rotated ones are left
    // sub-pixel. The identical gate runs in the cache-check path
    // (`compute_absolute_position`) so a snapped fragment's stored position
    // matches on replay and shifts — self-invalidating the cache — on a DPR
    // change. `math::snap_rect_to_device` rounds each edge, keeping shared
    // edges seam-free.
    let node_static = geometry_is_static(
        ctx.dynamic,
        node_transform_moves,
        accumulated_scale,
        parent_rot,
        ctx.pos.camera.is_some(),
        ctx.pos.world_3d.is_some() || ctx.pos.in_3d_context,
        &effective_style,
    );
    let (x, y, width, height) = {
        let s = tree.scale_factor();
        if node_static && s > 0.0 {
            crate::math::snap_rect_to_device(x, y, width, height, s)
        } else {
            (x, y, width, height)
        }
    };

    // Planar 2D rotation cascade: compose this view's planar rotation onto
    // the parent's frame. `frame_x/y` (render-transform space) and
    // `tree_frame_x/y` (tree space) record where local `(0, 0)` lands after
    // `total_rot` about `transform_origin`.
    let own_rot = planar_rotation(&effective_style).unwrap_or(0.0);
    let total_rot = parent_rot + own_rot;
    let (frame_x, frame_y) = if own_rot != 0.0 {
        let ox = width * effective_style.transform_origin[0];
        let oy = height * effective_style.transform_origin[1];
        let (pdx, pdy) = rotate_vec(ox, oy, parent_rot);
        let (odx, ody) = rotate_vec(ox, oy, total_rot);
        (x + pdx - odx, y + pdy - ody)
    } else {
        (x, y)
    };
    let (tree_frame_x, tree_frame_y) = if own_rot != 0.0 {
        let ox = base_width * effective_style.transform_origin[0];
        let oy = base_height * effective_style.transform_origin[1];
        let (pdx, pdy) = rotate_vec(ox, oy, parent_rot);
        let (odx, ody) = rotate_vec(ox, oy, total_rot);
        (base_x + tx_tree + pdx - odx, base_y + ty_tree + pdy - ody)
    } else {
        (base_x + tx_tree, base_y + ty_tree)
    };

    // Perspective: this view's own quads take the inherited camera; its
    // children inherit the view's own declaration, if any (nearest wins).
    let camera = ctx.pos.camera;
    let child_camera = ctx
        .pos
        .child_camera(&effective_style, x, y, width, height, combined_scale);

    // Opacity, borders, outline, corner radii
    effective_style.opacity *= opacity_mult;
    scale_outline(&mut effective_style, combined_scale);
    effective_style.scale_borders(combined_scale);
    effective_style.scale_corner_radii(combined_scale);

    // Rounded clips and alpha masks pair these radii with the scaled
    // `[x, y, width, height]` bounds below, so derive them from the scaled
    // effective radii (not raw `view.style`) and CSS-normalize against the
    // same box the quad fill is normalized against in `Quad::to_instance`.
    let clip_corner_radii =
        crate::math::normalize_corner_radii(effective_style.corner_radii_px(), width, height);

    // CSS overflow clips children to the padding box (inside borders), with
    // inner corner radii shrunk by the adjacent border widths.
    let [bt, br, bb, bl] = effective_style.border_widths();
    let padding_box = [
        x + bl,
        y + bt,
        (width - bl - br).max(0.0),
        (height - bt - bb).max(0.0),
    ];
    let padding_corner_radii = [
        (clip_corner_radii[0] - bl.max(bt)).max(0.0),
        (clip_corner_radii[1] - br.max(bt)).max(0.0),
        (clip_corner_radii[2] - br.max(bb)).max(0.0),
        (clip_corner_radii[3] - bl.max(bb)).max(0.0),
    ];

    let effective_z = parent_z + effective_style.z_index;

    // Extract text_color before effective_style is potentially consumed by quad generation.
    // This avoids a second compute_effective_style call for text color resolution.
    let effective_text_color = effective_style.text_color;

    // Derive the filter tagging this view and its subtree. A filter is
    // stacking-context isolation: the element's own quads *and* every descendant
    // carry the same `FilterRegion` — this element's if it sets one, otherwise the
    // inherited one — which is what groups them into a single isolation layer.
    // Read here, before `effective_style` is moved into the main quad below.
    let active_texture_mask = effective_style
        .texture_mask_ref()
        .copied()
        .filter(|m| m.texture != crate::api::TextureId::NONE);
    let active_view_mask = if !ctx.flat
        && let Some(vm) = view.view_mask.as_deref()
        && let Some(mask_tree) = tree.mask_trees.get(&view.id())
    {
        Some(build_active_view_mask(
            mask_tree,
            vm.config,
            combined_scale * scale,
            alpha,
            drops,
        ))
    } else {
        None
    };
    let effective_filter_owned: Option<Box<FilterRegion>> = (!ctx.flat
        && (!effective_style.filter_chain().is_empty()
            || active_texture_mask.is_some()
            || active_view_mask.is_some()))
    .then(|| {
        let mut region = FilterRegion::new(
            effective_style.filter_chain().clone(),
            [x, y, width, height],
        )
        .with_ancestor_clip(ctx.clip, ctx.alpha_mask.cloned());
        if let Some(mask) = active_texture_mask {
            region = region.with_texture_mask(mask);
        }
        if let Some(vm_data) = active_view_mask {
            region = region.with_view_mask(vm_data);
        }
        Box::new(region)
    });
    if effective_filter_owned.is_some() && current_filter.is_some() {
        // An element's own filter replaces the inherited tag, so this subtree
        // becomes its own isolation layer beside the ancestor's — the ancestor's
        // chain runs over its remaining quads but never over this element's
        // filtered result. True layer-in-layer composition (render the inner
        // layer, feed it into the outer chain's RTT) is not supported yet;
        // rendering as independent sibling layers is the best available shape.
        drops.nested_filters += 1;
    }
    let effective_filter: Option<&FilterRegion> =
        effective_filter_owned.as_deref().or(current_filter);

    // ===================================================================
    // 3D TRANSFORM CASCADE (`preserve-3d`, `translate_z`, `backface-visibility`)
    // ===================================================================
    let is_preserve_3d =
        effective_style.transform_style_val() == crate::api::TransformStyle::Preserve3d;
    let starts_3d_context = !ctx.pos.in_3d_context && is_preserve_3d;
    let translate_z_px = effective_style.translate_z_val() * combined_scale;
    let has_own_3d = !effective_style.rotation_3d_val().is_identity()
        || translate_z_px.abs() > 1e-6
        || is_preserve_3d;
    let node_mat4: Option<glam::Mat4> =
        if ctx.pos.world_3d.is_some() || ctx.pos.in_3d_context || has_own_3d {
            let own_quat = if !effective_style.rotation_3d_val().is_identity() {
                effective_style.rotation_3d_val().to_quaternion()
            } else if effective_style.rotation.abs() > 1e-6 {
                let (s, c) = (effective_style.rotation * 0.5).sin_cos();
                [0.0, 0.0, s, c]
            } else {
                [0.0, 0.0, 0.0, 1.0]
            };
            let origin_px = [
                effective_style.transform_origin[0] * width,
                effective_style.transform_origin[1] * height,
                effective_style.transform_origin_z_val() * combined_scale,
            ];
            let scale_3d = effective_style.scale_3d_val();
            if let Some(parent_m) = ctx.pos.world_3d {
                let rel_scale = incoming_accumulated_scale * scale;
                let rel_pos = [
                    (layout.location.x + nt_offset.0) * rel_scale,
                    (layout.location.y + nt_offset.1) * rel_scale,
                ];
                let own_t = [
                    effective_style.translation[0] * combined_scale,
                    effective_style.translation[1] * combined_scale,
                    translate_z_px,
                ];
                let raw_local = crate::math::transform3d::build_node_local_mat4(
                    rel_pos, own_t, origin_px, own_quat, scale_3d,
                );
                let local = if ctx.pos.preserve_3d {
                    raw_local
                } else {
                    crate::math::transform3d::flatten_mat4_2d(raw_local)
                };
                Some(parent_m * local)
            } else {
                let parent_2d = glam::Mat4::from_translation(glam::Vec3::new(x, y, 0.0))
                    * glam::Mat4::from_rotation_z(parent_rot);
                let local = crate::math::transform3d::build_node_local_mat4(
                    [0.0, 0.0],
                    [0.0, 0.0, translate_z_px],
                    origin_px,
                    own_quat,
                    scale_3d,
                );
                Some(parent_2d * local)
            }
        } else {
            None
        };
    let node_plane_3d =
        node_mat4.map(|m| crate::math::transform3d::PlaneTransform3D::from_mat4(m, camera));
    let backface_culled = effective_style.backface_visibility_val()
        == crate::api::BackfaceVisibility::Hidden
        && node_plane_3d.is_some_and(|p| p.is_back_facing());
    if backface_culled && !is_preserve_3d {
        return EnterOutcome::Done {
            skipped_cached_scroll: false,
            cache_hit: false,
        };
    }
    let self_atom_3d = if starts_3d_context || (ctx.pos.in_3d_context && ctx.pos.preserve_3d) {
        node_plane_3d.map(|p| {
            crate::math::transform3d::Atom3D::from_plane(&p, width, height, atom_dom_order)
        })
    } else {
        None
    };

    // ===================================================================
    // QUADS: interaction effects, main quad, per-edge borders, outline
    // ===================================================================

    // Interaction effects (ripple/reveal)
    let has_interaction_effects =
        state.is_some_and(|state| inject_interaction_effects(&mut effective_style, view, state));

    let paints = !backface_culled && (effective_style.paints() || has_interaction_effects);

    // What this view's text and its children are drawn over. Read here, where
    // the style holds the fill as it draws and before the main quad takes it.
    let paper = super::paper::paper_over(&effective_style, paper_beneath);

    // When participating in a nested 3D transform (`world_3d` inherited) or
    // explicit `translate_z`, decompose `node_mat4` into centered quad + world Z
    // parameters. Single-level 3D rotation without `translate_z` keeps the
    // bit-exact original path.
    let use_decomposed_3d_quad = ctx.pos.world_3d.is_some() || translate_z_px.abs() > 1e-6;
    let (quad_x, quad_y) = if use_decomposed_3d_quad && let Some(node_m) = node_mat4 {
        let dec = crate::math::transform3d::decompose_plane_for_quad(node_m, width, height);
        effective_style.rotation = 0.0;
        effective_style = effective_style
            .rotation_3d(crate::api::Rotation3D::Quaternion(dec.rotation))
            .scale_3d(dec.scale_xy[0], dec.scale_xy[1], 1.0)
            .transform_origin_3d(0.5, 0.5, 0.0)
            .translate_z(dec.world_z);
        (dec.position_xy[0], dec.position_xy[1])
    } else if parent_rot != 0.0 {
        let (hdx, hdy) = rotate_vec(width * 0.5, height * 0.5, total_rot);
        if effective_style.rotation_3d_val().is_identity() {
            effective_style.rotation = total_rot;
            effective_style.transform_origin = [0.5, 0.5];
        }
        (frame_x + hdx - width * 0.5, frame_y + hdy - height * 0.5)
    } else {
        (x, y)
    };

    let (skipped_cached, child_scroll_key, cached_container_overscan_margins, suppressed_overscan) =
        match enter_cached_scroll_container(
            tree,
            view,
            ctx,
            effective_filter.is_some() || node_mat4.is_some(),
            layout,
            (x, y, width, height),
            padding_box,
            padding_corner_radii,
            effective_z,
            cached_scroll_keys,
            scroll_containers,
        ) {
            ScrollEntryOutcome::SkippedCached => (true, None, None, false),
            ScrollEntryOutcome::Continue {
                child_scroll_key,
                overscan_margins,
                suppressed_overscan,
            } => (
                false,
                child_scroll_key,
                overscan_margins,
                suppressed_overscan,
            ),
        };

    let (clip_padding_box, clip_padding_radii) = if let Some(ref plane) = node_plane_3d {
        let [ax, ay, aw, ah] = plane.projected_rect_aabb(
            bl,
            bt,
            (width - bl - br).max(0.0),
            (height - bt - bb).max(0.0),
        );
        ([ax - 1.0, ay - 1.0, aw + 2.0, ah + 2.0], [0.0; 4])
    } else {
        (padding_box, padding_corner_radii)
    };
    let (child_clip, child_viewport_clip, child_clip_shapes_owned, child_alpha_mask_owned) =
        build_child_clip_and_mask(
            view,
            ctx.flat,
            current_clip,
            ctx.viewport_clip,
            current_clip_shapes,
            [quad_x, quad_y, width, height],
            total_rot,
            clip_corner_radii,
            clip_padding_box,
            clip_padding_radii,
            cached_container_overscan_margins,
            drops,
        );

    let mut main_quad = Quad {
        position: [quad_x, quad_y, effective_z],
        size: [width, height],
        style: effective_style,
        render_layer: Default::default(),
        camera,
    };
    // Emitted whether or not the element paints: an outline on an invisible
    // element is legal, as in CSS, and how hit areas get debugged.
    let outline_quad = (!backface_culled)
        .then(|| main_quad.outline_clone())
        .flatten();

    if paints {
        let has_auto_rounded_mask = !skipped_cached
            && node_mat4.is_none()
            && child_alpha_mask_owned.is_some()
            && view.style.alpha_mask_ref().is_none()
            && view.style.clip_shape_ref().is_none()
            && view.style.overflow.clips()
            && padding_corner_radii.iter().any(|&r| r > 0.0);
        if can_fold_fill_into_rounded_mask(
            view,
            &main_quad,
            [bt, br, bb, bl],
            total_rot,
            current_alpha_mask.is_some(),
            has_auto_rounded_mask,
        ) {
            if !main_quad.style.box_shadows().is_empty() {
                let mut shadow_style = Style::new();
                shadow_style.set_corner_radii_px(main_quad.style.corner_radii_px());
                shadow_style.opacity = main_quad.style.opacity;
                shadow_style = shadow_style.box_shadow(main_quad.style.box_shadows().to_vec());
                if main_quad.style.exposure_val() != 0.0 {
                    shadow_style = shadow_style.exposure(main_quad.style.exposure_val());
                }
                let shadow_quad = Quad {
                    position: main_quad.position,
                    size: main_quad.size,
                    style: shadow_style,
                    render_layer: main_quad.render_layer,
                    camera: main_quad.camera,
                };
                quads.push((
                    effective_z,
                    current_clip,
                    current_clip_shapes.to_vec(),
                    current_alpha_mask.cloned(),
                    effective_filter.cloned(),
                    shadow_quad,
                    current_scroll_key.cloned(),
                    None,
                ));
                main_quad.style.clear_box_shadows();
            }
            main_quad.style.set_corner_radii_px([0.0; 4]);
            if main_quad.style.outline_width_val() > 0.0 {
                main_quad.style = main_quad.style.outline(0.0, Color::TRANSPARENT);
            }
            quads.push((
                effective_z,
                child_clip,
                current_clip_shapes.to_vec(),
                child_alpha_mask_owned.as_deref().cloned(),
                effective_filter.cloned(),
                main_quad,
                current_scroll_key.cloned(),
                None,
            ));
        } else {
            quads.push((
                effective_z,
                current_clip,
                current_clip_shapes.to_vec(),
                current_alpha_mask.cloned(),
                effective_filter.cloned(),
                main_quad,
                current_scroll_key.cloned(),
                None,
            ));
        }
    }

    if let Some(outline_quad) = outline_quad {
        quads.push((
            outline_quad.position[2],
            current_clip,
            current_clip_shapes.to_vec(),
            current_alpha_mask.cloned(),
            effective_filter.cloned(),
            outline_quad,
            current_scroll_key.cloned(),
            None,
        ));
    }

    if !backface_culled
        && let Some(tc) = &view.text_content
        && tc.is_laid_out()
    {
        let text_clip_shapes: &[ClipRegion] = child_clip_shapes_owned
            .as_deref()
            .map_or(current_clip_shapes, Vec::as_slice);
        emit_node_text(
            tree,
            view,
            tc,
            layout,
            &NodeTextFrame {
                base_x,
                base_y,
                base_width,
                base_height,
                frame_x,
                frame_y,
                width,
                height,
                tx,
                ty,
                scale,
                accumulated_scale,
                total_rot,
                effective_z,
                opacity_mult,
                apply_transform,
                node_mat4,
                node_plane_3d,
                camera,
            },
            effective_text_color,
            inherited_text_color,
            effective_font_family,
            effective_typography,
            effective_font_features,
            paper,
            current_clip,
            text_clip_shapes,
            current_scroll_key,
            effective_filter,
            text_items,
        );
    }

    // Inherited text color for children
    // Priority: effective_style.text_color > view.style.text_color > parent inherited
    let child_text_color = effective_text_color
        .or(view.style.text_color)
        .or(inherited_text_color);

    // Scroll offset (interpolated)
    let child_scale = accumulated_scale * view.style.subtree_scale;
    let scroll_offset = tree.get_scroll_offset_interpolated(view.id(), alpha);
    // A scroll container moves its children (not its own chrome), so they leave
    // the settled grid and must not snap — consistently, whether or not the
    // container is currently scrolled, so nothing pops on the first scroll tick.
    let scrolls_children = scroll_offset.is_some();
    let (child_x, child_y) = scroll_offset
        .map(|(scroll_x, scroll_y)| {
            let (sdx, sdy) = rotate_vec(
                scroll_x * accumulated_scale,
                scroll_y * accumulated_scale,
                total_rot,
            );
            (tree_frame_x + sdx, tree_frame_y + sdy)
        })
        .unwrap_or((tree_frame_x, tree_frame_y));

    let child_world_3d = node_mat4.map(|m| {
        if let Some((scroll_x, scroll_y)) = scroll_offset {
            m * glam::Mat4::from_translation(glam::Vec3::new(
                scroll_x * combined_scale,
                scroll_y * combined_scale,
                0.0,
            ))
        } else {
            m
        }
    });

    // Children inherit `dynamic` if this node moves/scales them off the grid,
    // scrolls them, rotates them, or introduces a perspective camera, 3D
    // transform, or non-unit scale.
    let child_dynamic = !node_static
        || scrolls_children
        || child_camera.is_some()
        || child_world_3d.is_some()
        || is_preserve_3d
        || (child_scale - 1.0).abs() > 1e-4
        || total_rot != 0.0;

    let entered = EnteredSceneNode {
        scoped_ancestor,
        child_scope: scope,
        quads_start,
        text_start,
        scroll_start,
        x,
        y,
        base_width,
        base_height,
        effective_z,
        accumulated_scale,
        accumulated_opacity,
        child_pos: TraversalPosition {
            parent_x: child_x,
            parent_y: child_y,
            parent_z: effective_z,
            accumulated_scale: child_scale,
            accumulated_rotation: total_rot,
            camera: child_camera,
            world_3d: child_world_3d,
            preserve_3d: is_preserve_3d,
            in_3d_context: ctx.pos.in_3d_context || starts_3d_context,
        },
        child_clip,
        child_viewport_clip,
        child_clip_shapes_owned,
        child_alpha_mask_owned,
        clears_alpha_mask: cached_container_overscan_margins.is_some(),
        effective_filter_owned,
        child_text_color,
        paper,
        child_scroll_key,
        suppressed_overscan,
        child_opacity,
        child_dynamic,
        starts_3d_context,
        is_preserve_3d,
        self_atom_3d,
    };
    if skipped_cached {
        EnterOutcome::SkippedCachedScroll(entered)
    } else {
        EnterOutcome::Descend(entered)
    }
}

/// Geometry and transform state computed for a node before emitting its text.
struct NodeTextFrame {
    base_x: f32,
    base_y: f32,
    base_width: f32,
    base_height: f32,
    frame_x: f32,
    frame_y: f32,
    width: f32,
    height: f32,
    tx: f32,
    ty: f32,
    scale: f32,
    accumulated_scale: f32,
    total_rot: f32,
    effective_z: f32,
    opacity_mult: f32,
    apply_transform: bool,
    node_mat4: Option<glam::Mat4>,
    node_plane_3d: Option<crate::math::transform3d::PlaneTransform3D>,
    camera: Option<crate::api::PerspectiveCamera>,
}

enum ScrollEntryOutcome {
    SkippedCached,
    Continue {
        child_scroll_key: Option<std::sync::Arc<str>>,
        overscan_margins: Option<[f32; 4]>,
        suppressed_overscan: bool,
    },
}

enum ReplayOutcome {
    Miss,
    Hit { skipped_cached_scroll: bool },
}

/// Replays a keyed subtree's cached scene fragment if position, size, and
/// traversal context all still match. Returns [`ReplayOutcome::Hit`] when
/// replayed (caller should skip the subtree), reporting whether any cached
/// scroll container content was omitted so enclosing ancestors never cache a
/// partial fragment.
#[allow(clippy::too_many_arguments)]
fn try_replay_scene_fragment(
    tree: &ViewTree,
    view: &View,
    ctx: &TraversalContext<'_>,
    scoped_ancestor: bool,
    scene_cache: Option<&super::scene_cache::SceneCache>,
    cached_scroll_keys: &std::collections::HashSet<String>,
    (base_x, base_y, base_width, base_height): (f32, f32, f32, f32),
    (accumulated_scale, parent_rot, accumulated_opacity): (f32, f32, f32),
    node_transform_moves: bool,
    quads: &mut Vec<RawQuad>,
    text_items: &mut Vec<PositionedText>,
    scroll_containers: &mut Vec<ScrollContainerInfo>,
) -> ReplayOutcome {
    let Some(ref key) = view.key else {
        return ReplayOutcome::Miss;
    };
    if scoped_ancestor || ctx.pos.in_3d_context {
        return ReplayOutcome::Miss;
    }
    let Some(cache) = scene_cache else {
        return ReplayOutcome::Miss;
    };
    if cache.is_dirty(key) {
        return ReplayOutcome::Miss;
    }
    let Some(cached) = cache.get(key) else {
        return ReplayOutcome::Miss;
    };

    // Replay is safe iff every traversal input matches its cached counterpart
    // (position, size, clip chain, scale, rotation, opacity, camera, paper,
    // inherited text color, and inherited font family).
    let cache_static = geometry_is_static(
        ctx.dynamic,
        node_transform_moves,
        accumulated_scale,
        parent_rot,
        ctx.pos.camera.is_some(),
        ctx.pos.world_3d.is_some() || ctx.pos.in_3d_context,
        &view.style,
    );
    let cache_snap = {
        let s = tree.scale_factor();
        (cache_static && s > 0.0).then_some(s)
    };
    let (x, y) = compute_absolute_position(
        tree,
        base_x,
        base_y,
        base_width,
        base_height,
        accumulated_scale,
        parent_rot,
        ctx.apply_transform,
        &view.style,
        cache_snap,
    );
    let current_size = (base_width, base_height);
    let current_ctx_hash = super::scene_cache::hash_traversal_context(
        ctx.clip,
        ctx.viewport_clip,
        ctx.clip_shapes,
        ctx.alpha_mask,
        ctx.filter,
        ctx.pos.parent_z,
        accumulated_scale,
        parent_rot,
        accumulated_opacity,
        ctx.pos.camera,
        ctx.pos.world_3d,
        ctx.pos.preserve_3d,
        ctx.pos.in_3d_context,
        ctx.scroll_content,
        ctx.paper,
        ctx.inherited_text_color,
        ctx.inherited_font_family,
        ctx.inherited_typography,
        ctx.inherited_font_features,
    );

    if (x, y) != cached.position
        || current_size != cached.size
        || current_ctx_hash != cached.context_hash
    {
        return ReplayOutcome::Miss;
    }

    // Replaying `cached.scroll_containers` bakes in each container's
    // interpolated offset at cache time; miss if any descendant scroll offset
    // has moved (e.g. a sub-tick `alpha` frame between physics ticks).
    let scroll_offsets_fresh = cached.scroll_containers.iter().all(|sc| {
        let live_offset = tree
            .find_view_by_key(&sc.key)
            .and_then(|id| tree.get_scroll_offset_interpolated(id, ctx.alpha))
            .unwrap_or((0.0, 0.0));
        live_offset == sc.offset
    });
    if !scroll_offsets_fresh {
        return ReplayOutcome::Miss;
    }

    let replay_scroll_key: Option<std::sync::Arc<str>> =
        if view.style.overflow == Overflow::Scroll && view.style.cache_scroll_content {
            view.key.as_deref().map(std::sync::Arc::from)
        } else {
            None
        };

    let mut skipped_cached_scroll = cached
        .scroll_containers
        .iter()
        .any(|sc| cached_scroll_keys.contains(&sc.key));

    // Drop content belonging to a descendant container with a valid RTT so
    // the compositor blits that container's cached texture instead.
    quads.reserve(cached.raw_quads.len());
    for cq in &cached.raw_quads {
        if cq
            .scroll_key
            .as_deref()
            .is_some_and(|sk| cached_scroll_keys.contains(sk))
        {
            skipped_cached_scroll = true;
            continue;
        }
        quads.push((
            cq.z,
            cq.clip,
            cq.clip_shapes.clone(),
            cq.alpha_mask.clone(),
            cq.filter.clone(),
            cq.quad.clone(),
            cq.scroll_key.clone(),
            cq.lowered,
        ));
    }
    text_items.reserve(cached.text.len());
    for text in cached.text.iter() {
        if text
            .scroll_container_key
            .as_deref()
            .is_some_and(|sk| cached_scroll_keys.contains(sk))
        {
            skipped_cached_scroll = true;
            continue;
        }
        let mut text = text.clone();
        if text.scroll_container_key.is_none()
            && let Some(ref sk) = replay_scroll_key
        {
            if cached_scroll_keys.contains(sk.as_ref()) {
                skipped_cached_scroll = true;
                continue;
            }
            text.scroll_container_key = Some(std::sync::Arc::clone(sk));
        }
        text_items.push(text);
    }
    scroll_containers.extend(cached.scroll_containers.clone());
    ReplayOutcome::Hit {
        skipped_cached_scroll,
    }
}

/// Computes positioned text geometry, clipping, color, and spans for a view's
/// laid-out [`TextContent`](crate::api::TextContent).
#[allow(clippy::too_many_arguments)]
fn emit_node_text(
    tree: &ViewTree,
    view: &View,
    tc: &crate::api::TextContent,
    layout: &taffy::Layout,
    geom: &NodeTextFrame,
    effective_text_color: Option<Color>,
    inherited_text_color: Option<Color>,
    effective_font_family: Option<&str>,
    effective_typography: crate::api::TextMetricOverrides,
    effective_font_features: Option<&crate::api::FontFeatures>,
    paper: Option<[f32; 3]>,
    current_clip: Option<[f32; 4]>,
    current_clip_shapes: &[ClipRegion],
    current_scroll_key: Option<&std::sync::Arc<str>>,
    effective_filter: Option<&FilterRegion>,
    text_items: &mut Vec<PositionedText>,
) {
    let metrics = tc.resolved_metrics(effective_typography);
    let insets = tree.text_insets(view.id(), layout);
    let insets_scaled = [
        insets.top * geom.accumulated_scale,
        insets.right * geom.accumulated_scale,
        insets.bottom * geom.accumulated_scale,
        insets.left * geom.accumulated_scale,
    ];

    let content_width = geom.width - insets_scaled[1] - insets_scaled[3];
    let content_height = geom.height - insets_scaled[0] - insets_scaled[2];

    let content_width_base = layout.size.width - insets.right - insets.left;
    let content_height_base = layout.size.height - insets.top - insets.bottom;

    let (text_width_base, text_height_base) = tree
        .get_text_measurement(view.id())
        .unwrap_or((0.0, metrics.line_height));
    let intrinsic_width_base = tree
        .get_intrinsic_text_measurement(view.id())
        .map_or(text_width_base, |(w, _)| w);

    let text_width = super::view_tree_text::aligned_width(
        tc,
        text_width_base,
        intrinsic_width_base,
        content_width_base,
    ) * geom.accumulated_scale;
    let text_height = text_height_base * geom.accumulated_scale;

    let resolved_dir = tree.resolved_direction(view.id());
    let resolved_align = tc.resolved_align(&view.style);
    let breaks_box =
        super::view_tree_text::breaking_width(tc, intrinsic_width_base, content_width_base)
            .is_some();
    let is_multi_line_wrap = matches!(tc.overflow, TextOverflow::Wrap { .. })
        && (breaks_box || tc.text.contains(['\n', '\r']));
    let is_ellipsized = matches!(
        tc.overflow,
        TextOverflow::Ellipsis | TextOverflow::MiddleEllipsis
    ) && breaks_box;
    let align_in_buffer = is_multi_line_wrap || is_ellipsized;
    // Overflowing ellipsized runs align to the inline-start edge (CSS rule).
    let effective_align = if is_ellipsized {
        TextAlign::Start
    } else {
        resolved_align
    };

    let local_text_x = if align_in_buffer {
        insets_scaled[3]
    } else {
        match (resolved_align, resolved_dir) {
            (TextAlign::Start, crate::api::ResolvedDirection::Ltr)
            | (TextAlign::End, crate::api::ResolvedDirection::Rtl) => insets_scaled[3],
            (TextAlign::Center, _) => insets_scaled[3] + (content_width - text_width) / 2.0,
            (TextAlign::End, crate::api::ResolvedDirection::Ltr)
            | (TextAlign::Start, crate::api::ResolvedDirection::Rtl) => {
                insets_scaled[3] + content_width - text_width
            }
        }
    };
    let paragraph_direction = if view.style.direction == Some(crate::api::Direction::Auto)
        && tc.text.contains(['\n', '\r'])
    {
        None
    } else {
        Some(resolved_dir)
    };
    let local_text_y = match tc.resolved_valign(&view.style) {
        TextValign::Top => insets_scaled[0],
        TextValign::Center => insets_scaled[0] + (content_height - text_height) / 2.0,
        TextValign::Bottom => insets_scaled[0] + content_height - text_height,
    };

    let (final_text_x, final_text_y) = if geom.total_rot != 0.0 {
        let (rdx, rdy) = rotate_vec(
            local_text_x * geom.scale,
            local_text_y * geom.scale,
            geom.total_rot,
        );
        (geom.frame_x + rdx, geom.frame_y + rdy)
    } else {
        let layout_text_x = geom.base_x + local_text_x;
        let layout_text_y = geom.base_y + local_text_y;
        if geom.apply_transform {
            if let Some(transform) = tree.effective_render_transform() {
                let bounds = tree.cached_root_bounds().unwrap_or(Rect::new(
                    0.0,
                    0.0,
                    geom.base_width,
                    geom.base_height,
                ));
                let (rt_x, rt_y) = transform.apply_scale(layout_text_x, layout_text_y, &bounds);
                (rt_x + geom.tx, rt_y + geom.ty)
            } else {
                (layout_text_x + geom.tx, layout_text_y + geom.ty)
            }
        } else {
            (layout_text_x + geom.tx, layout_text_y + geom.ty)
        }
    };

    let own_clip = matches!(
        tc.overflow,
        TextOverflow::Clip | TextOverflow::Ellipsis | TextOverflow::MiddleEllipsis
    )
    .then(|| {
        if let Some(ref node_plane) = geom.node_plane_3d {
            let [ax, ay, aw, ah] = node_plane.projected_rect_aabb(
                insets_scaled[3] * geom.scale,
                insets_scaled[0] * geom.scale,
                content_width * geom.scale,
                content_height * geom.scale,
            );
            [ax - 1.0, ay - 1.0, aw + 2.0, ah + 2.0]
        } else if geom.total_rot != 0.0 {
            let cw = content_width * geom.scale;
            let ch = content_height * geom.scale;
            let (cdx, cdy) = rotate_vec(
                insets_scaled[3] * geom.scale + cw * 0.5,
                insets_scaled[0] * geom.scale + ch * 0.5,
                geom.total_rot,
            );
            let cx = geom.frame_x + cdx;
            let cy = geom.frame_y + cdy;
            let r = rotated_aabb(
                &Rect::new(cx - cw * 0.5, cy - ch * 0.5, cw, ch),
                (cx, cy),
                geom.total_rot,
            );
            [r.x, r.y, r.width, r.height]
        } else {
            let content_x = geom.base_x + insets_scaled[3];
            let content_y = geom.base_y + insets_scaled[0];
            match tree
                .effective_render_transform()
                .filter(|_| geom.apply_transform)
            {
                Some(transform) => {
                    let bounds = tree.cached_root_bounds().unwrap_or(Rect::new(
                        0.0,
                        0.0,
                        geom.base_width,
                        geom.base_height,
                    ));
                    let (clip_x, clip_y) = transform.apply_scale(content_x, content_y, &bounds);
                    [
                        clip_x + geom.tx,
                        clip_y + geom.ty,
                        content_width * geom.scale,
                        content_height * geom.scale,
                    ]
                }
                None => [
                    content_x + geom.tx,
                    content_y + geom.ty,
                    content_width,
                    content_height,
                ],
            }
        }
    });
    let clip_bounds = match own_clip {
        Some(own) => Some(intersect_clip_rects(current_clip, own)),
        None => current_clip,
    };

    let effective_width_base =
        super::view_tree_text::shaping_width(tc, intrinsic_width_base, content_width_base);

    let resolved_color = effective_text_color
        .or(inherited_text_color)
        .unwrap_or_else(|| {
            #[cfg(debug_assertions)]
            tree.warn_black_text_fallback(view);
            Color::BLACK
        });
    let [r, g, b, a] = resolved_color.to_linear_rgba();
    let color = [r, g, b, a * geom.opacity_mult];

    let spans = if tc.spans.is_empty() {
        Vec::new()
    } else {
        tc.spans
            .iter()
            .map(|span| crate::api::StyledSpan {
                range: span.range.clone(),
                style: span.style.scaled_and_faded(geom.scale, geom.opacity_mult),
            })
            .collect()
    };

    let plane_3d = geom.node_mat4.map(|m| {
        crate::math::transform3d::PlaneTransform3D::for_text_origin(
            m,
            [local_text_x * geom.scale, local_text_y * geom.scale],
            [final_text_x, final_text_y],
            geom.camera,
        )
    });
    let text_rotation = if plane_3d.is_some() {
        0.0
    } else {
        geom.total_rot
    };

    text_items.push(PositionedText {
        view_id: view.id(),
        text: tc.text.clone(),
        spans,
        x: final_text_x,
        y: final_text_y,
        z_index: geom.effective_z,
        width: effective_width_base * geom.scale,
        height: text_height_base.min(content_height_base) * geom.scale,
        font_size: metrics.font_size * geom.scale,
        line_height: metrics.line_height * geom.scale,
        color,
        paper,
        overflow: tc.overflow,
        clip_bounds,
        clip_shapes: current_clip_shapes.to_vec(),
        shadow: tc.shadow,
        outline: tc.outline,
        vibrant: tc.vibrant,
        font_family: tc
            .font_family
            .clone()
            .or_else(|| effective_font_family.map(str::to_owned)),
        letter_spacing: metrics.letter_spacing * geom.scale,
        font_weight: metrics.weight.map(|w| w.to_value()),
        font_style: tc.style,
        font_features: crate::api::text_content::merge_font_features(
            effective_font_features,
            tc.font_features.as_ref(),
        )
        .map(std::borrow::Cow::into_owned),
        font_variations: tc.font_variations.clone(),
        render_layer: Default::default(),
        text_scale: geom.accumulated_scale,
        rotation: text_rotation,
        scroll_container_key: current_scroll_key.cloned(),
        filter_layer: effective_filter.map(FilterRegion::identity),
        isolated_layer: None,
        screen_layer: None,
        view_key: view.key.as_deref().map(std::sync::Arc::from),
        edit_info: tc.edit_info.clone(),
        scalable: tc.scalable,
        direction: resolved_dir,
        align: effective_align,
        paragraph_direction,
        align_in_buffer,
        plane_3d,
    });
}

/// Resolves whether a cached scroll container's inherited / own clip mask can
/// be hoisted to its blit destination (`BlitPositionedParams` SDF rounded
/// corners).
///
/// Returns `None` when an ancestor or the container itself carries stencil
/// `clip_shapes`, a feathered/non-`RoundedRect` alpha mask, or two distinct
/// rounded masks — in those cases the container must render inline rather than
/// baking a fixed window-space mask into an overscanned RTT.
fn hoistable_scroll_rounded_clip(
    view: &View,
    ctx: &TraversalContext<'_>,
    padding_box: [f32; 4],
    padding_corner_radii: [f32; 4],
) -> Option<Option<([f32; 4], [f32; 4])>> {
    if !ctx.clip_shapes.is_empty()
        || view.style.clip_shape_ref().is_some()
        || view.view_mask.is_some()
        || view
            .style
            .texture_mask_ref()
            .is_some_and(|m| m.texture != crate::api::TextureId::NONE)
    {
        return None;
    }
    let own_mask: Option<([f32; 4], [f32; 4])> = if let Some(mask_shape) =
        view.style.alpha_mask_ref()
    {
        if matches!(mask_shape, Shape::RoundedRect) && view.style.alpha_mask_feather_val() == 0.0 {
            Some((padding_box, padding_corner_radii))
        } else {
            return None;
        }
    } else if padding_corner_radii.iter().any(|&r| r > 0.0) {
        Some((padding_box, padding_corner_radii))
    } else {
        None
    };

    let ancestor_mask: Option<([f32; 4], [f32; 4])> = match ctx.alpha_mask {
        None => None,
        Some(m) if matches!(m.shape, Shape::RoundedRect) && m.feather == 0.0 => {
            Some((m.bounds, m.corner_radii))
        }
        Some(_) => return None,
    };

    match (own_mask, ancestor_mask) {
        (None, None) => Some(None),
        (Some(m), None) | (None, Some(m)) => Some(Some(m)),
        (Some(a), Some(b)) if a == b => Some(Some(a)),
        (Some(_), Some(_)) => None,
    }
}

/// Registers an opt-in cached scroll container (`cache_scroll_content`), and
/// signals the caller to short-circuit the subtree walk when a valid cached
/// RTT exists (the caller then walks visible children lightly to collect nested
/// scroll containers and emit any `exclude_from_scroll_cache` subtrees).
#[allow(clippy::too_many_arguments)]
fn enter_cached_scroll_container(
    tree: &ViewTree,
    view: &View,
    ctx: &TraversalContext<'_>,
    in_filter: bool,
    layout: &taffy::Layout,
    (x, y, width, height): (f32, f32, f32, f32),
    padding_box: [f32; 4],
    padding_corner_radii: [f32; 4],
    effective_z: f32,
    cached_scroll_keys: &std::collections::HashSet<String>,
    scroll_containers: &mut Vec<ScrollContainerInfo>,
) -> ScrollEntryOutcome {
    let caches_scroll_content = !ctx.flat
        && !in_filter
        && ctx.scroll_content == ScrollContent::Layered
        && view.style.overflow == Overflow::Scroll
        && view.style.cache_scroll_content;
    if !caches_scroll_content {
        return ScrollEntryOutcome::Continue {
            child_scroll_key: None,
            overscan_margins: None,
            suppressed_overscan: false,
        };
    }
    let Some(clip_rounded_rect) =
        hoistable_scroll_rounded_clip(view, ctx, padding_box, padding_corner_radii)
    else {
        return ScrollEntryOutcome::Continue {
            child_scroll_key: None,
            overscan_margins: None,
            suppressed_overscan: false,
        };
    };
    let Some(ref key) = view.key else {
        return ScrollEntryOutcome::Continue {
            child_scroll_key: None,
            overscan_margins: None,
            suppressed_overscan: false,
        };
    };

    let suppressed_overscan = tree.suppress_scroll_overscan_for(view.id());
    let overscan = cached_container_overscan(
        tree,
        view,
        (layout.size.width, layout.size.height),
        (width, height),
        ctx.alpha,
    );
    let key_str = key.to_string();
    let visible_clip = intersect_clip_rects(ctx.viewport_clip, padding_box);
    scroll_containers.push(ScrollContainerInfo {
        key: key_str.clone(),
        bounds: [x, y, width, height],
        clip: visible_clip,
        offset: tree
            .get_scroll_offset_interpolated(view.id(), ctx.alpha)
            .unwrap_or((0.0, 0.0)),
        overscan,
        z: effective_z,
        clip_rounded_rect,
        nested_filters: 0,
        call_order: 0,
    });

    if cached_scroll_keys.contains(&key_str) {
        return ScrollEntryOutcome::SkippedCached;
    }

    ScrollEntryOutcome::Continue {
        child_scroll_key: Some(std::sync::Arc::from(key.as_ref())),
        overscan_margins: Some(overscan),
        suppressed_overscan,
    }
}

/// Whether a container's own fill quad can fold into its auto-promoted rounded
/// `overflow: hidden` alpha mask to eliminate the `c(1 - c)` container-background
/// fringe along clipped corners.
///
/// Folding draws the container fill square inside the same `AlphaMaskRegion` as
/// its children so corner AA coverage `c` is applied once to the flattened
/// surface. When no child touches a corner, `plan_analytical_rounded_clips`
/// promotes the lone fill back to single-pass analytical clipping with zero RTT
/// cost; when a child overlaps a corner, both share the 2-pass analytical
/// rounded-rect RTT.
fn can_fold_fill_into_rounded_mask(
    view: &View,
    main_quad: &Quad,
    borders: [f32; 4],
    total_rot: f32,
    has_ancestor_mask: bool,
    has_auto_rounded_mask: bool,
) -> bool {
    if !has_auto_rounded_mask
        || has_ancestor_mask
        || view.children.is_empty()
        || main_quad.camera.is_some()
        || total_rot != 0.0
    {
        return false;
    }
    let s = &main_quad.style;
    let has_border = borders.iter().any(|&w| w > 0.0) || s.border_gradient_def().is_some();
    if has_border
        || s.backdrop
        || s.material_id > 0
        || s.inline_material.is_some()
        || !matches!(s.shape_ref(), Shape::RoundedRect)
        || s.skew_x != 0.0
        || !s.rotation_3d_val().is_identity()
        || s.scale_3d_val() != [1.0, 1.0, 1.0]
        || s.distortion_val() != 0.0
    {
        return false;
    }
    let shadows = s.box_shadows();
    shadows.is_empty() || (!shadows.iter().any(|sh| sh.inset) && (s.opacity - 1.0).abs() <= 1e-6)
}

/// Derives the clip rect, stencil clip-shape stack, and alpha mask passed to
/// a view's children.
#[allow(clippy::too_many_arguments)]
fn build_child_clip_and_mask(
    view: &View,
    flat: bool,
    current_clip: Option<[f32; 4]>,
    current_viewport_clip: Option<[f32; 4]>,
    current_clip_shapes: &[ClipRegion],
    bounds: [f32; 4],
    rotation: f32,
    clip_corner_radii: [f32; 4],
    padding_box: [f32; 4],
    padding_corner_radii: [f32; 4],
    cached_container_overscan_margins: Option<[f32; 4]>,
    drops: &mut SceneDrops,
) -> (
    Option<[f32; 4]>,
    Option<[f32; 4]>,
    Option<Box<Vec<ClipRegion>>>,
    Option<Box<AlphaMaskRegion>>,
) {
    let [x, y, width, height] = bounds;
    // Cached scroll containers clip children to the overscan coverage window
    // rather than ancestor clips (enforced at blit destination instead).
    let child_clip = if let Some([l, t, r, b]) = cached_container_overscan_margins {
        Some([x - l, y - t, width + l + r, height + t + b])
    } else if !flat && view.style.overflow.clips() {
        Some(intersect_clip_rects(current_clip, padding_box))
    } else {
        current_clip
    };

    // True visible viewport clip never expands by overscan so nested cached
    // scroll containers always clip their composite destination to every
    // ancestor viewport.
    let child_viewport_clip = if !flat && view.style.overflow.clips() {
        Some(intersect_clip_rects(current_viewport_clip, padding_box))
    } else {
        current_viewport_clip
    };

    let child_clip_shapes_owned =
        view.style
            .clip_shape_ref()
            .filter(|_| !flat)
            .and_then(|clip_shape| {
                if current_clip_shapes.len() >= usize::from(crate::api::MAX_STENCIL_MASK_DEPTH) {
                    drops.stencil_mask_depth += 1;
                    return None;
                }
                let depth = (current_clip_shapes.len() as u8) + 1;
                let mut shapes = current_clip_shapes.to_vec();
                shapes.push(
                    ClipRegion::new(clip_shape.clone(), bounds, clip_corner_radii, depth)
                        .with_rotation(rotation),
                );
                Some(Box::new(shapes))
            });

    let child_alpha_mask_owned = if flat || cached_container_overscan_margins.is_some() {
        None
    } else if let Some(mask_shape) = view.style.alpha_mask_ref() {
        Some(Box::new(AlphaMaskRegion {
            shape: mask_shape.clone(),
            bounds,
            corner_radii: clip_corner_radii,
            feather: view.style.alpha_mask_feather_val(),
        }))
    } else if view.style.clip_shape_ref().is_none()
        && view.style.overflow.clips()
        && padding_corner_radii.iter().any(|&r| r > 0.0)
    {
        Some(Box::new(AlphaMaskRegion {
            shape: Shape::RoundedRect,
            bounds: padding_box,
            corner_radii: padding_corner_radii,
            feather: 0.0,
        }))
    } else {
        None
    };

    (
        child_clip,
        child_viewport_clip,
        child_clip_shapes_owned,
        child_alpha_mask_owned,
    )
}

#[inline(never)]
fn exit_scene_node(
    view: &View,
    ctx: &TraversalContext<'_>,
    entered: &EnteredSceneNode<'_>,
    state: Option<&InteractionContext>,
    skipped_cached_scroll: bool,
    quads: &mut [RawQuad],
    text_items: &mut [PositionedText],
    scroll_containers: &[ScrollContainerInfo],
    scene_cache: Option<&mut super::scene_cache::SceneCache>,
) {
    if let Some(region) = entered.effective_filter_owned.as_deref() {
        grow_filter_layer(
            region,
            &mut quads[entered.quads_start..],
            &mut text_items[entered.text_start..],
        );
    }

    // ===================================================================
    // SCENE FRAGMENT CACHE: Store output for this keyed subtree
    // ===================================================================
    if let Some(ref key) = view.key
        && !entered.scoped_ancestor
        && !ctx.pos.in_3d_context
        && let Some(cache) = scene_cache
        && let Some(state) = state
    {
        if skipped_cached_scroll {
            // A descendant cached scroll container short-circuited during this
            // walk, so `quads`/`text_items` omit its subtree. Never store a
            // partial fragment (and clear any stale prior fragment).
            cache.remove(key);
            return;
        }
        let raw_quads: Vec<_> = quads[entered.quads_start..]
            .iter()
            .map(
                |(z, clip, clip_shapes, alpha_mask, filter, quad, scroll_key, lowered)| {
                    super::scene_cache::CachedRawQuad {
                        z: *z,
                        clip: *clip,
                        clip_shapes: clip_shapes.clone(),
                        alpha_mask: alpha_mask.clone(),
                        filter: filter.clone(),
                        quad: quad.clone(),
                        scroll_key: scroll_key.clone(),
                        lowered: lowered.or_else(|| quad.to_instance_pure()),
                    }
                },
            )
            .collect();
        let text = text_items[entered.text_start..].to_vec();
        let scroll_containers_cached = scroll_containers[entered.scroll_start..].to_vec();

        let interaction_hash = super::scene_cache::compute_interaction_hash(key, state);
        let context_hash = super::scene_cache::hash_traversal_context(
            ctx.clip,
            ctx.viewport_clip,
            ctx.clip_shapes,
            ctx.alpha_mask,
            ctx.filter,
            ctx.pos.parent_z,
            entered.accumulated_scale,
            ctx.pos.accumulated_rotation,
            entered.accumulated_opacity,
            ctx.pos.camera,
            ctx.pos.world_3d,
            ctx.pos.preserve_3d,
            ctx.pos.in_3d_context,
            ctx.scroll_content,
            ctx.paper,
            ctx.inherited_text_color,
            ctx.inherited_font_family,
            ctx.inherited_typography,
            ctx.inherited_font_features,
        );

        cache.insert(
            key.clone(),
            super::scene_cache::CachedSceneFragment {
                raw_quads,
                text,
                scroll_containers: scroll_containers_cached,
                position: (entered.x, entered.y),
                size: (entered.base_width, entered.base_height),
                context_hash,
                interaction_hash,
                inherited: super::scene_cache::InheritedRegions {
                    clip: ctx.clip,
                    clip_shapes: ctx.clip_shapes.len(),
                    alpha_mask: ctx.alpha_mask.cloned(),
                    filter: ctx.filter.cloned(),
                },
                generation: 0,
            },
        );
    }
}

/// Computes a cached scroll container's overscan margins
/// `[left, top, right, bottom]`, in the same units as its scaled bounds.
///
/// Each scrolled axis extends up to `DEFAULT_OVERSCAN_FACTOR ×` the viewport
/// on both sides, clamped to the content that actually exists beyond the
/// current interpolated offset — the top of a list has no upward overscan,
/// the bottom none downward. An axis whose content fits its viewport gets
/// zero, so an unscrollable container's coverage is exactly its clip rect.
fn cached_container_overscan(
    tree: &ViewTree,
    view: &View,
    layout_size: (f32, f32),
    scaled_size: (f32, f32),
    alpha: f32,
) -> [f32; 4] {
    let (vw, vh) = layout_size;
    if vw <= 0.0 || vh <= 0.0 || tree.suppress_scroll_overscan_for(view.id()) {
        return [0.0; 4];
    }
    let Some((content_w, content_h)) = tree.content_size(view.id()) else {
        return [0.0; 4];
    };
    let (off_x, off_y) = tree
        .get_scroll_offset_interpolated(view.id(), alpha)
        .unwrap_or((0.0, 0.0));
    let factor = crate::compositor::content_layer::DEFAULT_OVERSCAN_FACTOR;

    // Scroll position: the content coordinate at the viewport's leading edge.
    // Offsets shift children by +offset, so position = -offset.
    let margins = |viewport: f32, content: f32, position: f32| -> (f32, f32) {
        // Half-pixel tolerance: measurement rounding must not turn a
        // fits-exactly container into a "scrollable" one.
        if content <= viewport + 0.5 {
            return (0.0, 0.0);
        }
        let want = viewport * factor;
        let before = want.min(position).max(0.0);
        let after = want.min(content - (position + viewport)).max(0.0);
        (before, after)
    };
    let (left, right) = if tree.resolved_direction(view.id()).is_rtl() {
        // In RTL, content overflows toward the left edge and `off_x` is
        // positive as the user scrolls left-overflowing children into view:
        // `off_x` pixels sit hidden past the right edge, and the remaining
        // overflow sits hidden past the left edge.
        let (hidden_right, hidden_left) = margins(vw, content_w, off_x);
        (hidden_left, hidden_right)
    } else {
        margins(vw, content_w, -off_x)
    };
    let (top, bottom) = margins(vh, content_h, -off_y);

    // Report in the scaled space the bounds live in.
    let kx = scaled_size.0 / vw;
    let ky = scaled_size.1 / vh;
    [left * kx, top * ky, right * kx, bottom * ky]
}

/// Lightweight walk of a skipped cached scroll container's visible descendants:
///
/// 1. Collects a [`ScrollContainerInfo`] for every nested `cache_scroll_content`
///    scroll container so Phase 0c blits them with their live bounds and clip.
/// 2. Emits any descendant subtree marked `exclude_from_scroll_cache` via the
///    normal [`generate_clipped_scene_recursive`] walk in the main pass
///    (`scroll_key: None`), clipped to the ancestor's live visible viewport.
///
/// Geometry, clip-shape, opacity, camera, paper, and inherited text context
/// mirror `enter_scene_node` so excluded subtrees produce identical output
/// whether the enclosing cached scroll container was walked fresh or skipped.
#[allow(clippy::too_many_arguments)]
fn walk_skipped_cached_scroll_subtree(
    tree: &ViewTree,
    state: Option<&InteractionContext>,
    view: &View,
    ctx: TraversalContext<'_>,
    cached_scroll_keys: &std::collections::HashSet<String>,
    quads: &mut Vec<RawQuad>,
    text_items: &mut Vec<PositionedText>,
    scroll_containers: &mut Vec<ScrollContainerInfo>,
    drops: &mut SceneDrops,
    mut scene_cache: Option<&mut super::scene_cache::SceneCache>,
) {
    if view.style.exclude_from_scroll_cache {
        let mut excluded_z3d_lifts: Vec<(f32, usize, usize)> = Vec::new();
        generate_clipped_scene_recursive(
            tree,
            state,
            view,
            TraversalContext {
                clip: ctx.viewport_clip,
                scroll_key: None,
                ..ctx
            },
            cached_scroll_keys,
            quads,
            text_items,
            scroll_containers,
            drops,
            scene_cache,
            None,
            None,
            &mut excluded_z3d_lifts,
        );
        return;
    }

    let Some(node) = tree.get_node_for_view(view.id()) else {
        return;
    };
    let Ok(layout) = tree.get_layout(node) else {
        return;
    };

    let TraversalPosition {
        parent_x,
        parent_y,
        parent_z,
        mut accumulated_scale,
        accumulated_rotation: parent_rot,
        ..
    } = ctx.pos;

    let (loc_x, loc_y) = rotate_vec(
        layout.location.x * accumulated_scale,
        layout.location.y * accumulated_scale,
        parent_rot,
    );
    let mut base_x = parent_x + loc_x;
    let mut base_y = parent_y + loc_y;
    let mut incoming_opacity = ctx.accumulated_opacity;
    if let Some(nt) = tree.render_node_transform(view) {
        if nt.opacity <= FADE_OPACITY_MIN {
            return;
        }
        let (nt_dx, nt_dy) = rotate_vec(
            nt.offset.0 * accumulated_scale,
            nt.offset.1 * accumulated_scale,
            parent_rot,
        );
        base_x += nt_dx;
        base_y += nt_dy;
        accumulated_scale *= nt.scale;
        incoming_opacity *= nt.opacity;
    }
    let base_width = layout.size.width * accumulated_scale;
    let base_height = layout.size.height * accumulated_scale;

    let (x, y, width, height, opacity_mult, transform_scale) = if ctx.apply_transform
        && let Some(transform) = tree.effective_render_transform()
    {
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
    };

    let combined_scale = transform_scale * accumulated_scale;
    let mut effective_style = effective_style(tree, view, state);
    let child_opacity = incoming_opacity * effective_style.subtree_opacity;
    effective_style.opacity *= opacity_mult * child_opacity;
    let (tx, ty) = rotate_vec(
        effective_style.translation[0] * combined_scale,
        effective_style.translation[1] * combined_scale,
        parent_rot,
    );
    let (tx_tree, ty_tree) = rotate_vec(
        effective_style.translation[0] * accumulated_scale,
        effective_style.translation[1] * accumulated_scale,
        parent_rot,
    );
    let (x, y) = (x + tx, y + ty);
    let own_rot = planar_rotation(&effective_style).unwrap_or(0.0);
    let total_rot = parent_rot + own_rot;
    let (tree_frame_x, tree_frame_y) = if own_rot != 0.0 {
        let ox = base_width * effective_style.transform_origin[0];
        let oy = base_height * effective_style.transform_origin[1];
        let (pdx, pdy) = rotate_vec(ox, oy, parent_rot);
        let (odx, ody) = rotate_vec(ox, oy, total_rot);
        (base_x + tx_tree + pdx - odx, base_y + ty_tree + pdy - ody)
    } else {
        (base_x + tx_tree, base_y + ty_tree)
    };
    let child_camera = ctx
        .pos
        .child_camera(&effective_style, x, y, width, height, combined_scale);
    let effective_z = parent_z + effective_style.z_index;

    effective_style.scale_borders(combined_scale);
    effective_style.scale_corner_radii(combined_scale);
    let clip_corner_radii =
        crate::math::normalize_corner_radii(effective_style.corner_radii_px(), width, height);
    let [bt, br, bb, bl] = effective_style.border_widths();
    let padding_box = [
        x + bl,
        y + bt,
        (width - bl - br).max(0.0),
        (height - bt - bb).max(0.0),
    ];
    let padding_corner_radii = [
        (clip_corner_radii[0] - bl.max(bt)).max(0.0),
        (clip_corner_radii[1] - br.max(bt)).max(0.0),
        (clip_corner_radii[2] - br.max(bb)).max(0.0),
        (clip_corner_radii[3] - bl.max(bb)).max(0.0),
    ];

    if view.style.overflow == Overflow::Scroll
        && view.style.cache_scroll_content
        && let Some(ref key) = view.key
        && let Some(clip_rounded_rect) =
            hoistable_scroll_rounded_clip(view, &ctx, padding_box, padding_corner_radii)
    {
        scroll_containers.push(ScrollContainerInfo {
            key: key.to_string(),
            bounds: [x, y, width, height],
            clip: intersect_clip_rects(ctx.viewport_clip, padding_box),
            offset: tree
                .get_scroll_offset_interpolated(view.id(), ctx.alpha)
                .unwrap_or((0.0, 0.0)),
            overscan: cached_container_overscan(
                tree,
                view,
                (layout.size.width, layout.size.height),
                (width, height),
                ctx.alpha,
            ),
            z: effective_z,
            clip_rounded_rect,
            nested_filters: 0,
            call_order: 0,
        });
    }

    let (_, child_viewport_clip, child_clip_shapes_owned, child_alpha_mask_owned) =
        build_child_clip_and_mask(
            view,
            ctx.flat,
            ctx.viewport_clip,
            ctx.viewport_clip,
            ctx.clip_shapes,
            [x, y, width, height],
            0.0,
            clip_corner_radii,
            padding_box,
            padding_corner_radii,
            None,
            drops,
        );
    let child_clip_shapes_ref: &[ClipRegion] = child_clip_shapes_owned
        .as_deref()
        .map_or(ctx.clip_shapes, Vec::as_slice);
    let child_alpha_mask: Option<&AlphaMaskRegion> =
        child_alpha_mask_owned.as_deref().or(ctx.alpha_mask);
    let child_text_color = effective_style
        .text_color
        .or(view.style.text_color)
        .or(ctx.inherited_text_color);
    let child_font_family = view
        .style
        .font_family
        .as_deref()
        .or(ctx.inherited_font_family);
    let child_typography = ctx
        .inherited_typography
        .merge(view.style.inherited_text_metrics());
    let child_font_features = view
        .style
        .inherited_font_features()
        .or(ctx.inherited_font_features);
    let paper = super::paper::paper_over(&effective_style, ctx.paper);

    let child_scale = accumulated_scale * view.style.subtree_scale;
    let (child_x, child_y) = tree
        .get_scroll_offset_interpolated(view.id(), ctx.alpha)
        .map(|(sx, sy)| {
            let (sdx, sdy) = rotate_vec(sx * accumulated_scale, sy * accumulated_scale, total_rot);
            (tree_frame_x + sdx, tree_frame_y + sdy)
        })
        .unwrap_or((tree_frame_x, tree_frame_y));

    let cull = CullContext {
        state,
        alpha: ctx.alpha,
        apply_transform: ctx.apply_transform,
    };
    let frame = PaintFrame {
        x: child_x,
        y: child_y,
        scale: child_scale,
        rotation: total_rot,
    };
    for child in &view.children {
        if child_camera.is_none()
            && is_child_outside_clip(tree, cull, child, frame, child_viewport_clip)
        {
            continue;
        }
        walk_skipped_cached_scroll_subtree(
            tree,
            state,
            child,
            TraversalContext {
                pos: TraversalPosition {
                    parent_x: child_x,
                    parent_y: child_y,
                    parent_z: effective_z,
                    accumulated_scale: child_scale,
                    accumulated_rotation: total_rot,
                    camera: child_camera,
                    world_3d: None,
                    preserve_3d: false,
                    in_3d_context: false,
                },
                clip: child_viewport_clip,
                viewport_clip: child_viewport_clip,
                clip_shapes: child_clip_shapes_ref,
                alpha_mask: child_alpha_mask,
                filter: ctx.filter,
                inherited_text_color: child_text_color,
                inherited_font_family: child_font_family,
                inherited_typography: child_typography,
                inherited_font_features: child_font_features,
                paper,
                scroll_key: None,
                apply_transform: ctx.apply_transform,
                alpha: ctx.alpha,
                accumulated_opacity: child_opacity,
                fade_capture: ctx.fade_capture,
                dynamic: true,
                flat: ctx.flat,
                scroll_content: ctx.scroll_content,
            },
            cached_scroll_keys,
            quads,
            text_items,
            scroll_containers,
            drops,
            scene_cache.as_deref_mut(),
        );
    }
}

/// Computes the absolute position of a view, applying render transforms if active.
///
/// Used by the scene cache to determine position deltas without computing
/// the full effective style.
/// Whether a node's geometry sits on the settled layout grid — the gate for
/// device-pixel snapping ([`crate::math::snap_rect_to_device`]).
///
/// False for anything moved off that grid: an inherited-`dynamic` subtree
/// (animation, scroll, or an *animating* whole-tree render transform above —
/// a settled pure-translation transform is device-snapped and stays static),
/// this node's own *moving* `NodeTransform`, a non-unit accumulated scale, an
/// inherited planar rotation, an active perspective camera, a rotation, or a
/// `translation`. When true, the emitted rect equals the settled layout rect,
/// so snapping it cannot quantise in-flight motion into judder. Called
/// identically from the emit path (with the effective style) and the
/// cache-check path (with the base style) so a snapped fragment's stored
/// position matches on replay — for a non-dirty (replayed) fragment the two
/// styles agree on rotation/translation, since a change to either dirties it.
fn geometry_is_static(
    dynamic: bool,
    node_transform_moves: bool,
    accumulated_scale: f32,
    parent_rot: f32,
    camera_present: bool,
    in_3d: bool,
    style: &crate::api::Style,
) -> bool {
    !dynamic
        && !node_transform_moves
        && (accumulated_scale - 1.0).abs() < 1e-4
        && parent_rot == 0.0
        && !camera_present
        && !in_3d
        && style.rotation == 0.0
        && style.rotation_3d_val().is_identity()
        && style.translate_z_val() == 0.0
        && style.transform_style_val() == crate::api::TransformStyle::Flat
        && style.translation == [0.0, 0.0]
}

/// `view`'s style as `state` animates it: hover, press and focus styles and
/// scroll keyframes applied — or, with no state, the style as written.
fn effective_style(
    tree: &ViewTree,
    view: &View,
    state: Option<&InteractionContext>,
) -> crate::api::Style {
    state.map_or_else(
        || {
            let mut style = view.style.clone();
            style.resolve_logical_visual_edges_in_place(tree.resolved_direction(view.id()));
            style
        },
        |state| tree.compute_effective_style(view, state),
    )
}

#[allow(clippy::too_many_arguments)]
fn compute_absolute_position(
    tree: &ViewTree,
    base_x: f32,
    base_y: f32,
    base_width: f32,
    base_height: f32,
    accumulated_scale: f32,
    parent_rot: f32,
    apply_transform: bool,
    style: &crate::api::Style,
    // When `Some(scale)`, this node is snap-eligible (see `geometry_is_static`):
    // snap the resolved position to the device grid exactly as the emit path
    // does, so the cached position key matches the emitted quads and tracks DPR.
    snap: Option<f32>,
) -> (f32, f32) {
    let (x, y) = if apply_transform {
        if let Some(transform) = tree.effective_render_transform() {
            let bounds =
                tree.cached_root_bounds()
                    .unwrap_or(Rect::new(0.0, 0.0, base_width, base_height));
            transform.apply_scale(base_x, base_y, &bounds)
        } else {
            (base_x, base_y)
        }
    } else {
        (base_x, base_y)
    };

    let scale = if apply_transform {
        tree.effective_render_transform()
            .map(|t| t.scale)
            .unwrap_or(1.0)
    } else {
        1.0
    };

    let combined_scale = scale * accumulated_scale;
    let (tx, ty) = rotate_vec(
        style.translation[0] * combined_scale,
        style.translation[1] * combined_scale,
        parent_rot,
    );
    let (x, y) = (x + tx, y + ty);

    if let Some(s) = snap {
        // Snap the same rect the emit path snaps: size is base × render scale.
        let (sx, sy, _, _) =
            crate::math::snap_rect_to_device(x, y, base_width * scale, base_height * scale, s);
        (sx, sy)
    } else {
        (x, y)
    }
}

/// Generates a host node's companion view-mask scene out of line so
/// [`enter_scene_node`]'s recursive stack frame does not reserve stack slots
/// for [`InteractionContext`] and [`SceneOutput`] on unmasked nodes.
#[inline(never)]
fn build_active_view_mask(
    mask_tree: &ViewTree,
    mut cfg: crate::api::ViewMaskConfig,
    mask_scale: f32,
    alpha: f32,
    drops: &mut SceneDrops,
) -> std::sync::Arc<super::types::ViewMaskData> {
    let mut mask_scene =
        mask_tree.generate_clipped_scene_uncached(&InteractionContext::new(), alpha);
    if (mask_scale - 1.0).abs() > 1e-4 {
        let xform = super::LayerTransform {
            scale: [mask_scale, mask_scale],
            anchor: [0.0, 0.0],
            offset: [0.0, 0.0],
            opacity: 1.0,
            z_offset: 0.0,
        };
        for group in &mut mask_scene.quad_groups {
            xform.apply_group(group);
        }
        for item in &mut mask_scene.text {
            xform.apply_text(item);
        }
        cfg.offset.0 *= mask_scale;
        cfg.offset.1 *= mask_scale;
        cfg.blur_radius =
            (cfg.blur_radius * mask_scale).clamp(0.0, crate::api::MAX_MASK_BLUR_RADIUS);
    }
    drops.nested_filters += mask_scene.drops.nested_filters;
    drops.stencil_mask_depth += mask_scene.drops.stencil_mask_depth;
    std::sync::Arc::new(super::types::ViewMaskData::new(
        cfg,
        mask_scene.quad_groups,
        mask_scene.text,
    ))
}

#[cfg(test)]
#[path = "walk_parity_tests.rs"]
mod walk_parity_tests;

#[cfg(test)]
mod preserve_3d_tests {
    use crate::api::{
        BackfaceVisibility, Color, Position, Rotation3D, Style, StyleOverride, TransformStyle, View,
    };
    use crate::compositor::{BackdropConfig, BackdropRegion};
    use crate::layout::ViewTree;

    fn build_and_layout(root: View, w: f32, h: f32) -> ViewTree {
        let mut tree = ViewTree::new(root).expect("ViewTree::new");
        tree.compute_layout(w, h).expect("compute_layout");
        tree
    }

    #[test]
    fn style_3d_fields_affect_visual_hash_not_layout_hash() {
        let base = Style::new().width(100.0).height(100.0);
        let with_p3d = base.clone().preserve_3d();
        let with_tz = base.clone().translate_z(40.0);
        let with_bf = base.clone().backface_hidden();

        assert_eq!(base.layout_hash(), with_p3d.layout_hash());
        assert_eq!(base.layout_hash(), with_tz.layout_hash());
        assert_eq!(base.layout_hash(), with_bf.layout_hash());

        assert_ne!(base.visual_hash(), with_p3d.visual_hash());
        assert_ne!(base.visual_hash(), with_tz.visual_hash());
        assert_ne!(base.visual_hash(), with_bf.visual_hash());

        // StyleOverride::translate_z interpolates linearly.
        let target = StyleOverride::new().translate_z(100.0);
        let half = base.apply_override(&target, 0.5);
        assert!((half.translate_z_val() - 50.0).abs() < 1e-4);
    }

    #[test]
    fn preserve_3d_depth_sorts_and_swaps_on_rotation() {
        let make_scene = |yaw_deg: f32| {
            let root = View::new()
                .style(Style::new().width(400.0).height(300.0).perspective(800.0))
                .child(
                    View::new()
                        .style(
                            Style::new()
                                .width(200.0)
                                .height(200.0)
                                .preserve_3d()
                                .rotation_3d(Rotation3D::rotate_y(yaw_deg)),
                        )
                        .child(
                            View::new().style(
                                Style::new()
                                    .position(Position::Absolute)
                                    .left(0.0)
                                    .top(0.0)
                                    .width(200.0)
                                    .height(200.0)
                                    .background(Color::BLUE)
                                    .translate_z(50.0),
                            ),
                        )
                        .child(
                            View::new().style(
                                Style::new()
                                    .position(Position::Absolute)
                                    .left(0.0)
                                    .top(0.0)
                                    .width(200.0)
                                    .height(200.0)
                                    .background(Color::RED)
                                    .translate_z(-50.0),
                            ),
                        ),
                );
            let tree = build_and_layout(root, 400.0, 300.0);
            tree.generate_quads()
        };

        // At 0°: RED (z = -50) must sort BEFORE BLUE (z = +50) even though BLUE was first in DOM.
        let q0 = make_scene(0.0);
        assert_eq!(q0.len(), 2);
        assert_eq!(q0[0].style.background, Color::RED);
        assert_eq!(q0[1].style.background, Color::BLUE);
        assert!(q0[0].position[2] < q0[1].position[2]);

        // At 180°: BLUE rotates to z = -50 and RED to z = +50 -> order swaps!
        let q180 = make_scene(180.0);
        assert_eq!(q180.len(), 2);
        assert_eq!(q180[0].style.background, Color::BLUE);
        assert_eq!(q180[1].style.background, Color::RED);
        assert!(q180[0].position[2] < q180[1].position[2]);
    }

    #[test]
    fn flat_container_flattens_child_3d_transforms() {
        // Parent is Flat (default) with rotate_y(30°); child sets translate_z(60).
        // Under CSS `transform-style: flat`, child's local Z is flattened to 0 in parent's plane.
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0).perspective(800.0))
            .child(
                View::new()
                    .style(
                        Style::new()
                            .width(200.0)
                            .height(200.0)
                            .transform_style(TransformStyle::Flat)
                            .rotation_3d(Rotation3D::rotate_y(30.0)),
                    )
                    .child(
                        View::new().style(
                            Style::new()
                                .width(200.0)
                                .height(200.0)
                                .background(Color::GREEN)
                                .translate_z(60.0),
                        ),
                    ),
            );
        let tree = build_and_layout(root, 400.0, 300.0);
        let quads = tree.generate_quads();
        assert_eq!(quads.len(), 1);
        // Centered on parent's center (which is at world z = 0) -> flattened world_z == 0!
        assert!(
            quads[0].style.translate_z_val().abs() < 1e-3,
            "flat parent must flatten child translate_z, got {}",
            quads[0].style.translate_z_val()
        );
    }

    #[test]
    fn backface_visibility_hidden_culls_flat_and_preserves_3d_back_child() {
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0).perspective(800.0))
            .child(
                View::new()
                    .style(
                        Style::new()
                            .width(200.0)
                            .height(200.0)
                            .preserve_3d()
                            .rotation_3d(Rotation3D::rotate_y(180.0)),
                    )
                    .child(
                        // Front face: now facing away -> culled (including its child)!
                        View::new()
                            .style(
                                Style::new()
                                    .position(Position::Absolute)
                                    .left(0.0)
                                    .top(0.0)
                                    .width(200.0)
                                    .height(200.0)
                                    .background(Color::RED)
                                    .backface_visibility(BackfaceVisibility::Hidden),
                            )
                            .child(
                                View::new().style(
                                    Style::new()
                                        .width(50.0)
                                        .height(50.0)
                                        .background(Color::rgb(255, 220, 40)),
                                ),
                            ),
                    )
                    .child(
                        // Back face rotated another 180° -> 360° front-facing -> kept!
                        View::new().style(
                            Style::new()
                                .position(Position::Absolute)
                                .left(0.0)
                                .top(0.0)
                                .width(200.0)
                                .height(200.0)
                                .background(Color::BLUE)
                                .rotation_3d(Rotation3D::rotate_y(180.0))
                                .backface_visibility(BackfaceVisibility::Hidden),
                        ),
                    ),
            );
        let tree = build_and_layout(root, 400.0, 300.0);
        let quads = tree.generate_quads();
        assert_eq!(quads.len(), 1, "only front-facing back face should survive");
        assert_eq!(quads[0].style.background, Color::BLUE);
    }

    #[test]
    fn projected_text_receives_plane_3d_on_tilted_card() {
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0).perspective(700.0))
            .child(
                View::new()
                    .style(
                        Style::new()
                            .width(200.0)
                            .height(100.0)
                            .background(Color::BLUE)
                            .rotation_3d(Rotation3D::rotate_y(35.0)),
                    )
                    .text("Projected"),
            );
        let mut tree = build_and_layout(root, 400.0, 300.0);
        let scene = tree.generate_clipped_scene(&crate::layout::InteractionContext::new(), 1.0);
        assert_eq!(scene.text.len(), 1);
        let plane = scene.text[0]
            .plane_3d
            .expect("3D-rotated view text must carry plane_3d");
        assert!(plane.is_active());
        assert!((plane.camera[0] - 700.0).abs() < 1e-3);
    }

    #[test]
    fn preserve_3d_sibling_z_slots_preserve_order_past_limit() {
        // Build PRESERVE_3D_Z_SLOTS + 2 sibling preserve-3d containers at z=0,
        // followed by a flat sibling at z=0. All 3D containers must emit cleanly
        // and the later flat sibling must still sort strictly AFTER all of them.
        let mut root =
            View::new().style(Style::new().width(400.0).height(300.0).perspective(800.0));
        for _ in 0..(super::PRESERVE_3D_Z_SLOTS + 2) {
            root = root.child(
                View::new()
                    .style(Style::new().width(50.0).height(50.0).preserve_3d())
                    .child(
                        View::new().style(
                            Style::new()
                                .width(50.0)
                                .height(50.0)
                                .background(Color::BLUE)
                                .translate_z(10.0),
                        ),
                    ),
            );
        }
        root = root.child(
            View::new().style(
                Style::new()
                    .width(50.0)
                    .height(50.0)
                    .background(Color::GREEN),
            ),
        );
        let tree = build_and_layout(root, 400.0, 300.0);
        let quads = tree.generate_quads();
        assert_eq!(quads.len(), super::PRESERVE_3D_Z_SLOTS + 3);
        let last = quads.last().expect("non-empty");
        assert_eq!(last.style.background, Color::GREEN);
        assert!(
            quads[..quads.len() - 1]
                .iter()
                .all(|q| q.position[2] < last.position[2]),
            "DOM-later flat sibling must paint after earlier preserve-3d siblings"
        );
    }

    #[test]
    fn translate_z_disables_occlusion_and_backdrop_region_projects_aabb() {
        use crate::backend::buffers::QuadInstance;

        let flat = QuadInstance::new()
            .at(100.0, 100.0)
            .size(200.0, 100.0)
            .color(Color::RED);
        assert!(flat.is_opaque_for_occlusion());

        let lifted = flat.translate_z(40.0);
        assert!(lifted.has_world_z_translate());
        assert!(!lifted.is_opaque_for_occlusion());

        let tilted_glass = QuadInstance::new()
            .at(100.0, 100.0)
            .size(200.0, 100.0)
            .rotation_3d(Rotation3D::rotate_y(45.0))
            .perspective(600.0, [200.0, 150.0]);
        let region = BackdropRegion::from_quad(&tilted_glass, BackdropConfig::frosted_glass());
        assert!(region.has_3d_transform());
        let (_, _, aw, ah) = region.aabb();
        // Perspective foreshortening tilts left edge closer (height > 100) and shrinks width < 200.
        assert!(
            ah > 102.0,
            "tilted AABB height should grow toward camera, got {ah}"
        );
        assert!(
            aw < 195.0,
            "tilted AABB width should narrow under rotate_y, got {aw}"
        );
    }
}

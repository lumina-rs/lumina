//! The scene one frame draws, assembled without a window.
//!
//! [`Frame`](super::Frame) draws into a window's surface and
//! [`HeadlessFrame`](super::HeadlessFrame) into an offscreen target. Both
//! assemble their frame here — trees with their screen transitions,
//! shared-element morphs and overlays, explicit quads, and the image of each
//! transformed tree — and draw it with [`FrameScene::draw`], so a frame
//! rendered headless takes the path a window's frame takes.

use std::borrow::Cow;

use crate::CursorPosition;
use crate::api::{CursorStyle, Quad, Style, TextureId};
use crate::backend::buffers::QuadInstance;
use crate::backend::textures::TextureManager;
use crate::compositor::transformed_tree::{TransformedTree, physical_extent};
use crate::compositor::{
    AutoBackdropRequest, Compositor, CompositorError, Degraded, Dropped, InstanceRenderRequest,
    OpaqueRegion, ScreenComposite,
};
use crate::engine::DamageRegion;
use crate::layout::{
    ClippedQuadGroup, FocusedIme, InteractionContext, LayerTransform, OverlayLayer, PositionedText,
    Rect, SceneDrops, ScrollContainerInfo, ViewTree,
};

/// The z distance between overlays: overlay `i` draws from
/// `OVERLAY_Z_STEP * (i + 1)`, which leaves room for a whole UI below each.
const OVERLAY_Z_STEP: f32 = 1000.0;

/// The opacity below which an overlay draws nothing this frame.
const OVERLAY_MIN_OPACITY: f32 = 0.001;

/// What one frame draws, gathered from the frame's verbs.
#[derive(Default)]
pub(crate) struct FrameScene<'r> {
    /// A quads-only frame's quads, borrowed until anything joins them.
    quads: Option<&'r [Quad]>,
    /// Quads from trees and the quads around them, paired with their
    /// submission order so equal-`z` quads and text across separate frame verbs
    /// draw in call order. `None` until the first tree, or quads after one, arrive.
    accumulated: Option<Vec<(Quad, u32)>>,
    /// Monotone counter assigning a call order to each flat-path frame verb.
    next_call_order: u32,
    /// Trees whose transform draws them as one image, rendered when the frame
    /// draws — each with its call order, so its image keeps its `(z, call_order)`
    /// among equal-z content.
    transformed_trees: Vec<(u32, TransformedTree)>,
    /// Texels those trees' images take, against
    /// [`Compositor::transformed_tree_budget`].
    image_texels: u64,
    /// A clipped frame's content; when set, the frame draws on the clipped
    /// path.
    clipped: Option<ClippedScene>,
    /// The cursor the frame's hovered views ask for.
    cursor: Option<CursorStyle>,
    /// The focused view's text input, when it wants IME.
    ime: Option<FocusedIme>,
    /// Accessibility identity of the focused IME view, when it wants IME.
    ime_field_identity: Option<crate::api::ImeFieldIdentity>,
    /// Prepared text the frame draws over its scene, such as IME preedit.
    #[cfg(feature = "text")]
    text_instances: Option<&'r [crate::TextInstance]>,
    /// Pre-built GPU quad instances (e.g., from `InterpolatedState`). When set,
    /// the frame renders via `Compositor::render_instances` instead of high-level
    /// `Quad` auto-backdrop compositing.
    instances: Option<&'r [QuadInstance]>,
    /// Optional damage region restricting the scissor rect of an `instances`
    /// render pass.
    damage: Option<&'r DamageRegion>,
}

/// A clipped frame's groups, and what the compositor caches them by.
#[derive(Default)]
struct ClippedScene {
    groups: Vec<ClippedQuadGroup>,
    scroll_containers: Vec<ScrollContainerInfo>,
    /// Each screen of an in-flight transition, and where its image lands.
    screen_composites: Vec<ScreenComposite>,
    rebuild_counter: u64,
    scroll_container_epochs: std::collections::HashMap<String, u64>,
    /// No content-cache bypass was active when the scene was generated, so
    /// content layers rendered this frame hold settled values and may be
    /// reused. False wherever it is not computed, so no path can validate an
    /// in-motion snapshot.
    content_quiescent: bool,
    /// Per-container non-quiescent set when keyed interaction/content changes
    /// are active without a global bypass, allowing untouched sibling scroll
    /// containers to stay quiescent.
    non_quiescent_scroll_containers: Option<std::collections::HashSet<String>>,
    /// Cached scroll containers that have an uncached scrolled descendant this
    /// frame and therefore cannot reuse prior RTT pixels via strip copy.
    strip_reuse_blocked: std::collections::HashSet<String>,
    /// Number of trees accumulated into this clipped scene so far.
    tree_count: usize,
    /// Next overlay phase index to assign (ensures overlays from separate trees
    /// on one frame never collide on the same overlay index).
    next_overlay_index: usize,
    /// Next screen-transition layer index to assign across trees.
    next_screen_layer: u8,
}

/// How a clipped frame's tree is walked.
pub(crate) enum ClippedTree<'t> {
    /// Through the tree's caches, as a window renders it: scene fragments
    /// carry over between frames, and scroll content still valid in its
    /// content layer is blitted from there rather than walked.
    Cached {
        /// The laid-out tree.
        tree: &'t mut ViewTree,
        /// How far between engine ticks the frame falls, for scroll offsets.
        alpha: f32,
    },
    /// In full, with scroll content drawn inline: what a tree borrowed
    /// immutably allows, since its caches cannot be updated.
    Uncached {
        /// The laid-out tree.
        tree: &'t ViewTree,
        /// How far between engine ticks the frame falls, for scroll offsets.
        alpha: f32,
    },
}

/// Where a frame's scene is drawn, and with what.
pub(crate) struct SceneTarget<'a> {
    pub(crate) device: &'a wgpu::Device,
    pub(crate) queue: &'a wgpu::Queue,
    pub(crate) compositor: &'a mut Compositor,
    /// Transformed trees' images are bound here until
    /// [`release_frame_targets`].
    pub(crate) textures: &'a mut TextureManager,
    pub(crate) encoder: &'a mut wgpu::CommandEncoder,
    pub(crate) output: &'a wgpu::TextureView,
    pub(crate) clear_color: wgpu::Color,
    pub(crate) time: f64,
    /// The texture bound for quads that sample one — a bind group, or failing
    /// that the id of a texture in `textures`.
    pub(crate) texture: Option<&'a wgpu::BindGroup>,
    pub(crate) texture_id: Option<TextureId>,
    /// Where cursor-lit materials take their light from.
    pub(crate) cursor: Option<&'a CursorPosition>,
}

impl<'r> FrameScene<'r> {
    /// Adds quads. A quads-only frame draws them from the borrowed slice,
    /// replacing any set before; once a tree has joined, they join the
    /// accumulated scene with their monotone call order.
    pub(crate) fn quads(&mut self, quads: &'r [Quad]) {
        if self.accumulated.is_some() || self.clipped.is_some() {
            let order = self.take_call_order();
            self.extend_with_order(quads.iter().cloned(), order);
        } else {
            self.quads = Some(quads);
        }
    }

    /// Sets pre-built GPU quad instances for this frame.
    pub(crate) fn instances(&mut self, instances: &'r [QuadInstance]) {
        self.instances = Some(instances);
    }

    /// Sets an optional damage region for scissor-based partial redraws on an
    /// `instances` frame.
    pub(crate) fn damage(&mut self, damage: &'r DamageRegion) {
        self.damage = Some(damage);
    }

    /// Adds quads and text that come from no tree.
    pub(crate) fn add_render_data(
        &mut self,
        compositor: &mut Compositor,
        quads: Vec<Quad>,
        text: Vec<PositionedText>,
    ) {
        let order = self.take_call_order();
        queue_text(compositor, text, None, order);
        self.extend_with_order(quads, order);
    }

    /// Adds positioned text that comes from no tree, preserving its call order
    /// among equal-`z` flat quads and trees.
    #[cfg(feature = "text")]
    pub(crate) fn add_positioned_text(
        &mut self,
        compositor: &mut Compositor,
        text: Vec<PositionedText>,
    ) {
        let order = self.take_call_order();
        queue_text(compositor, text, None, order);
    }

    /// Sets the prepared text the frame draws over its scene, replacing any
    /// set before.
    #[cfg(feature = "text")]
    pub(crate) fn text_instances(&mut self, instances: &'r [crate::TextInstance]) {
        self.text_instances = Some(instances);
    }

    /// Makes `groups` the frame's clipped content, replacing any set before.
    pub(crate) fn clipped_groups(&mut self, groups: Vec<ClippedQuadGroup>) {
        self.clipped = Some(ClippedScene {
            groups,
            ..ClippedScene::default()
        });
    }

    /// Adds a laid-out tree to the frame's unified clipped scene: its clipped
    /// groups (or, when its transform draws it as one image and the image fits
    /// the frame's budget, that image), then its screen transition's screens,
    /// shared-element morphs, and overlays drawn in phases above it.
    ///
    /// Accumulates across repeated calls so multiple trees (and mixed `quads` /
    /// `add_render_data` / `positioned_text`) composite in `(z, call_order)`
    /// order. With `animated`, content carries the hover, press, and focus
    /// styles of `interaction`.
    pub(crate) fn add_tree(
        &mut self,
        compositor: &mut Compositor,
        interaction: &mut InteractionContext,
        source: ClippedTree<'_>,
        animated: bool,
    ) {
        let viewport = compositor.logical_size();
        let main_order = self.take_call_order();

        let idle_interaction = (!animated).then(InteractionContext::new);
        let walk_interaction: &InteractionContext =
            idle_interaction.as_ref().unwrap_or(interaction);

        let needs_rtt = match &source {
            ClippedTree::Cached { tree, .. } => tree.needs_rtt(),
            ClippedTree::Uncached { tree, .. } => tree.needs_rtt(),
        };
        let mut rendered_as_image = false;
        if needs_rtt {
            let bounds = match &source {
                ClippedTree::Cached { tree, .. } => tree.cached_bounds().unwrap_or_default(),
                ClippedTree::Uncached { tree, .. } => tree.cached_bounds().unwrap_or_default(),
            };
            let (width, height) = physical_extent(bounds, compositor.scale_factor());
            let texels = u64::from(width) * u64::from(height);
            let fits_device = width.max(height) <= compositor.max_texture_side();
            if !fits_device || self.image_texels + texels > compositor.transformed_tree_budget() {
                compositor.note_degraded(Degraded::TransformedTree, 1);
            } else {
                let tree_ref: &ViewTree = match &source {
                    ClippedTree::Cached { tree, .. } => tree,
                    ClippedTree::Uncached { tree, .. } => tree,
                };
                self.image_texels += texels;
                let transformed =
                    TransformedTree::capture(tree_ref, animated.then_some(walk_interaction));
                self.transformed_trees.push((main_order, transformed));
                rendered_as_image = true;
            }
        }

        // Overlays are walked like their tree, and only those that draw this
        // frame: a cached walk warms fragments that exit ghosts later freeze.
        let (
            tree,
            main_scene,
            poses,
            overlay_scenes,
            content_quiescent,
            non_quiescent_scroll_containers,
            strip_reuse_blocked,
        ) = match source {
            ClippedTree::Cached { tree, alpha } => {
                use crate::layout::ContentCacheQuiescence;
                let (scene, all_quiescent, non_quiescent_containers, strip_reuse_blocked) =
                    if rendered_as_image {
                        (None, false, None, std::collections::HashSet::new())
                    } else {
                        let quiescence = tree.content_cache_quiescence(walk_interaction);
                        let all_quiescent =
                            matches!(quiescence, ContentCacheQuiescence::AllQuiescent);
                        let cached_keys = match &quiescence {
                            ContentCacheQuiescence::NoneQuiescent => {
                                std::collections::HashSet::new()
                            }
                            ContentCacheQuiescence::AllQuiescent => compositor
                                .valid_content_layer_keys_for_frame(
                                    tree,
                                    alpha,
                                    tree.rebuild_counter(),
                                ),
                            ContentCacheQuiescence::DirtyKeys { .. } => {
                                let mut keys = compositor.valid_content_layer_keys_for_frame(
                                    tree,
                                    alpha,
                                    tree.rebuild_counter(),
                                );
                                let rejected: Vec<String> = keys
                                    .iter()
                                    .filter(|k| {
                                        !tree.is_scroll_container_quiescent(
                                            k,
                                            &quiescence,
                                            walk_interaction,
                                        )
                                    })
                                    .cloned()
                                    .collect();
                                for k in &rejected {
                                    keys.remove(k);
                                }
                                if !rejected.is_empty() && !keys.is_empty() {
                                    keys.retain(|outer| {
                                        !rejected.iter().any(|inner| {
                                            tree.key_is_strict_descendant_of(inner, outer)
                                        })
                                    });
                                }
                                keys
                            }
                        };
                        let scene = tree.generate_clipped_scene_with_cache(
                            walk_interaction,
                            alpha,
                            &cached_keys,
                        );
                        let non_quiescent_containers = match &quiescence {
                            ContentCacheQuiescence::DirtyKeys { .. } => {
                                let mut dirty = std::collections::HashSet::new();
                                for sc in &scene.scroll_containers {
                                    if !tree.is_scroll_container_quiescent(
                                        &sc.key,
                                        &quiescence,
                                        walk_interaction,
                                    ) {
                                        dirty.insert(sc.key.clone());
                                    }
                                }
                                if !dirty.is_empty() {
                                    let dirty_snapshot: Vec<String> =
                                        dirty.iter().cloned().collect();
                                    for sc in &scene.scroll_containers {
                                        if !dirty.contains(&sc.key)
                                            && dirty_snapshot.iter().any(|inner| {
                                                tree.key_is_strict_descendant_of(inner, &sc.key)
                                            })
                                        {
                                            dirty.insert(sc.key.clone());
                                        }
                                    }
                                }
                                Some(dirty)
                            }
                            ContentCacheQuiescence::AllQuiescent
                            | ContentCacheQuiescence::NoneQuiescent => None,
                        };
                        let stale_scrolled = tree.scroll_views_with_unbaked_offsets(alpha);
                        let strip_reuse_blocked: std::collections::HashSet<String> =
                            if stale_scrolled.is_empty() {
                                std::collections::HashSet::new()
                            } else {
                                let cached_ids: std::collections::HashSet<crate::ViewId> = scene
                                    .scroll_containers
                                    .iter()
                                    .filter_map(|sc| tree.find_view_by_key(&sc.key))
                                    .collect();
                                let uncached_stale: Vec<crate::ViewId> = stale_scrolled
                                    .into_iter()
                                    .filter(|vid| !cached_ids.contains(vid))
                                    .collect();
                                if uncached_stale.is_empty() {
                                    std::collections::HashSet::new()
                                } else {
                                    scene
                                        .scroll_containers
                                        .iter()
                                        .filter(|sc| {
                                            let self_id = tree.find_view_by_key(&sc.key);
                                            uncached_stale.iter().any(|&vid| {
                                                Some(vid) != self_id
                                                    && tree.view_bakes_into_scroll_container(
                                                        vid, &sc.key,
                                                    )
                                            })
                                        })
                                        .map(|sc| sc.key.clone())
                                        .collect()
                                }
                            };
                        (
                            Some(scene),
                            all_quiescent,
                            non_quiescent_containers,
                            strip_reuse_blocked,
                        )
                    };
                // The scene reflects any interaction flip; acknowledging the
                // edge lets steady frames serve the content caches again.
                if animated && !rendered_as_image {
                    interaction.clear_state_changed();
                }
                let walk_interaction: &InteractionContext =
                    idle_interaction.as_ref().unwrap_or(interaction);
                let poses = crate::layout::overlay_poses(tree, viewport, OVERLAY_Z_STEP);
                let overlay_scenes: Vec<_> = tree
                    .overlays_mut()
                    .zip(&poses)
                    .map(|(overlay, pose)| {
                        draws(pose).then(|| {
                            overlay
                                .tree
                                .generate_clipped_scene_for_overlay(walk_interaction, 1.0)
                        })
                    })
                    .collect();
                (
                    &*tree,
                    scene,
                    poses,
                    overlay_scenes,
                    all_quiescent,
                    non_quiescent_containers,
                    strip_reuse_blocked,
                )
            }
            ClippedTree::Uncached { tree, alpha } => {
                let scene = (!rendered_as_image)
                    .then(|| tree.generate_clipped_scene_uncached(walk_interaction, alpha));
                let poses = crate::layout::overlay_poses(tree, viewport, OVERLAY_Z_STEP);
                let overlay_scenes: Vec<_> = tree
                    .overlays()
                    .zip(&poses)
                    .map(|(overlay, pose)| {
                        draws(pose).then(|| {
                            overlay
                                .tree
                                .generate_clipped_scene_uncached(walk_interaction, 1.0)
                        })
                    })
                    .collect();
                (
                    tree,
                    scene,
                    poses,
                    overlay_scenes,
                    false,
                    None,
                    std::collections::HashSet::new(),
                )
            }
        };

        self.note_platform_state(tree, interaction);
        let clipped = self.clipped.get_or_insert_with(ClippedScene::default);

        if let Some(mut scene) = main_scene {
            note_scene_drops(compositor, scene.drops);
            queue_text(compositor, scene.text, None, main_order);
            for group in &mut scene.quad_groups {
                group.call_order = main_order;
            }
            for sc in &mut scene.scroll_containers {
                sc.call_order = main_order;
            }
            clipped.groups.extend(scene.quad_groups);
            clipped.scroll_containers.extend(scene.scroll_containers);
            clipped
                .scroll_container_epochs
                .extend(scene.scroll_container_epochs);
            clipped.strip_reuse_blocked.extend(strip_reuse_blocked);
            if clipped.tree_count == 0 {
                clipped.rebuild_counter = scene.rebuild_counter;
                clipped.content_quiescent = content_quiescent;
                clipped.non_quiescent_scroll_containers = non_quiescent_scroll_containers;
            } else {
                clipped.rebuild_counter = clipped
                    .rebuild_counter
                    .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                    .wrapping_add(scene.rebuild_counter);
                let prev_quiescent = clipped.content_quiescent;
                clipped.content_quiescent = prev_quiescent && content_quiescent;
                clipped.non_quiescent_scroll_containers = match (
                    clipped.non_quiescent_scroll_containers.take(),
                    non_quiescent_scroll_containers,
                ) {
                    (Some(mut a), Some(b)) => {
                        a.extend(b);
                        Some(a)
                    }
                    (Some(a), None) if content_quiescent => Some(a),
                    (None, Some(b)) if prev_quiescent => Some(b),
                    _ => None,
                };
            }
        }
        clipped.tree_count += 1;

        // Each screen renders into a target of its own and composites
        // between the main content and the overlays: two-screen occlusion
        // without a depth buffer, and an isolated layer per screen.
        let walk_interaction: &InteractionContext =
            idle_interaction.as_ref().unwrap_or(interaction);
        if let Some(transition) = tree.screen_transition() {
            let base_layer = clipped.next_screen_layer;
            let mut max_layer_seen: Option<u8> = None;
            let order = self.take_call_order();
            let clipped = self.clipped.get_or_insert_with(ClippedScene::default);
            for mut layer in crate::layout::collect_screen_transition_layers(
                transition,
                walk_interaction,
                viewport,
            ) {
                let assigned_layer = base_layer.saturating_add(layer.layer);
                max_layer_seen =
                    Some(max_layer_seen.map_or(assigned_layer, |m| m.max(assigned_layer)));
                let bounds = [
                    layer.bounds.x,
                    layer.bounds.y,
                    layer.bounds.width,
                    layer.bounds.height,
                ];
                clipped.screen_composites.push(ScreenComposite {
                    layer: assigned_layer,
                    content_key: (transition.id(), transition.content_generation()),
                    cacheable: layer.content_is_static,
                    bounds,
                    dest_rect: layer.transform.apply_rect(bounds),
                    opacity: layer.transform.opacity,
                    clip_rect: layer.clip_rect,
                    clip_rounded: layer.clip_rounded,
                });
                for group in &mut layer.groups {
                    group.screen_layer = Some(assigned_layer);
                    group.call_order = order;
                }
                for text in &mut layer.text {
                    text.screen_layer = Some(assigned_layer);
                }
                clipped.groups.extend(layer.groups);
                queue_text(compositor, layer.text, None, order);
            }
            if let Some(max_l) = max_layer_seen {
                clipped.next_screen_layer = max_l.saturating_add(1);
            }
        }

        // One group per flying hero, clipped to its interpolated rounded
        // rect; the compositor draws them between the screens and overlays.
        if let Some(shared) = tree.shared_transition() {
            let order = self.take_call_order();
            let clipped = self.clipped.get_or_insert_with(ClippedScene::default);
            let (mut groups, text) = crate::layout::collect_shared_element_clipped(shared);
            for group in &mut groups {
                group.call_order = order;
            }
            clipped.groups.extend(groups);
            queue_text(compositor, text, None, order);
        }

        // Every overlay group carries its overlay's index, so the compositor
        // draws each overlay's quads and text in a phase of its own: an
        // overlay's background occludes the text below it.
        let overlays = tree.overlays().zip(poses).zip(overlay_scenes);
        for ((overlay, pose), scene) in overlays {
            let Some(scene) = scene else { continue };
            let order = self.take_call_order();
            let clipped = self.clipped.get_or_insert_with(ClippedScene::default);
            let overlay_idx = clipped.next_overlay_index;
            clipped.next_overlay_index += 1;
            note_scene_drops(compositor, scene.drops);
            if let Some(backdrop) = overlay_backdrop(overlay, overlay_idx, &pose, viewport) {
                clipped.groups.push(ClippedQuadGroup {
                    quads: vec![backdrop],
                    overlay_index: Some(overlay_idx),
                    call_order: order,
                    ..ClippedQuadGroup::default()
                });
            }
            for mut group in scene.quad_groups {
                pose.apply_group(&mut group);
                group.overlay_index = Some(overlay_idx);
                group.call_order = order;
                clipped.groups.push(group);
            }
            queue_text(
                compositor,
                posed_text(scene.text, &pose),
                Some((&overlay.key, overlay_idx)),
                order,
            );
            self.note_overlay_cursor(&overlay.tree, interaction);
        }
    }

    /// Convenience alias for tests calling the animated clipped entry point.
    #[cfg(test)]
    pub(crate) fn clipped_tree(
        &mut self,
        compositor: &mut Compositor,
        interaction: &mut InteractionContext,
        source: ClippedTree<'_>,
    ) {
        self.add_tree(compositor, interaction, source, true);
    }

    /// Appends quads as a single flat-path verb and returns its assigned call
    /// order so companion text shares the same order.
    #[cfg(feature = "profiler")]
    pub(crate) fn extend(&mut self, quads: impl IntoIterator<Item = Quad>) -> u32 {
        let order = self.take_call_order();
        self.extend_with_order(quads, order);
        order
    }

    fn extend_with_order(&mut self, quads: impl IntoIterator<Item = Quad>, order: u32) {
        self.accumulated_mut()
            .extend(quads.into_iter().map(|q| (q, order)));
    }

    /// Allocates the next monotone call order, promoting any earlier borrowed
    /// `quads` slice first so it retains a strictly smaller order.
    fn take_call_order(&mut self) -> u32 {
        if self.quads.is_some() {
            let _ = self.accumulated_mut();
        }
        let order = self.next_call_order;
        self.next_call_order = self.next_call_order.saturating_add(1);
        order
    }

    /// The cursor the frame's hovered views ask for, if any tree was added.
    pub(crate) fn cursor(&self) -> Option<CursorStyle> {
        self.cursor
    }

    /// The focused view's text input, when it wants IME.
    pub(crate) fn take_ime(&mut self) -> Option<FocusedIme> {
        self.ime.take()
    }

    /// The focused IME view's accessibility identity, when it wants IME.
    pub(crate) fn take_ime_field_identity(&mut self) -> Option<crate::api::ImeFieldIdentity> {
        self.ime_field_identity.take()
    }

    /// Records into `target.encoder` everything the frame draws.
    ///
    /// The images of transformed trees are rendered first and join the flat
    /// quads where their trees were added. A clipped frame then draws its
    /// groups, with the flat quads as one unclipped group after them; any
    /// other frame draws the flat quads z-sorted, less those that opaque
    /// quads above hide entirely. Run [`release_frame_targets`] once the
    /// encoder is submitted.
    ///
    /// # Errors
    ///
    /// Whatever the compositor's render call returns.
    pub(crate) fn draw(self, target: SceneTarget<'_>) -> Result<(), CompositorError> {
        #[cfg(feature = "text")]
        let text_instances = self.text_instances;
        let SceneTarget {
            device,
            queue,
            compositor,
            textures,
            encoder,
            output,
            clear_color,
            time,
            texture,
            texture_id,
            cursor,
        } = target;
        self.draw_scene(SceneTarget {
            device,
            queue,
            compositor: &mut *compositor,
            textures,
            encoder: &mut *encoder,
            output,
            clear_color,
            time,
            texture,
            texture_id,
            cursor,
        })?;
        #[cfg(feature = "text")]
        if let Some(instances) = text_instances {
            compositor.render_extra_text(encoder, device, queue, output, instances)?;
        }
        Ok(())
    }

    /// Draws the scene: everything [`draw`](Self::draw) does but the text set
    /// with [`text_instances`](Self::text_instances).
    fn draw_scene(mut self, target: SceneTarget<'_>) -> Result<(), CompositorError> {
        let SceneTarget {
            device,
            queue,
            compositor,
            textures,
            encoder,
            output,
            clear_color,
            time,
            texture,
            texture_id,
            cursor,
        } = target;

        #[cfg(feature = "profiler")]
        let prepare_start = web_time::Instant::now();

        compositor.note_dropped(Dropped::Image, textures.take_failed_images());
        compositor.note_degraded(Degraded::Image, textures.take_shrunk_images());

        // Paint layout-managed GPU canvases into the frame's encoder before
        // transformed-tree RTTs or the main compositor pass sample them.
        textures.paint_pending_canvases(device, queue, encoder, time);

        for (call_order, tree) in std::mem::take(&mut self.transformed_trees) {
            let quad = compositor
                .transformed_tree_quad(device, queue, encoder, textures, &tree, time, cursor)?;
            self.accumulated_mut().push((quad, call_order));
        }

        if let Some(mut clipped) = self.clipped {
            // Flat quads (including transformed-tree RTT quads and explicit
            // `quads()` / `add_render_data()` calls) keep their exact
            // `call_order` as unclipped groups so `(z, call_order)` ordering
            // matches across mixed trees and quads. Overlay-layer quads still
            // lift into a phase of their own.
            match self.accumulated {
                Some(accumulated) => {
                    let mut by_order: std::collections::BTreeMap<u32, Vec<Quad>> =
                        std::collections::BTreeMap::new();
                    for (q, ord) in accumulated {
                        by_order.entry(ord).or_default().push(q);
                    }
                    for (ord, quads) in by_order {
                        clipped
                            .groups
                            .extend(ClippedQuadGroup::unclipped_with_order(quads, ord));
                    }
                }
                None => {
                    if let Some(slice) = self.quads {
                        clipped
                            .groups
                            .extend(ClippedQuadGroup::unclipped_with_order(slice.to_vec(), 0));
                    }
                }
            }
            sort_multi_order_main_groups(&mut clipped.groups);
            #[cfg(feature = "profiler")]
            let render_start = record_prepare(compositor, prepare_start);

            let clear = crate::api::Color::linear(
                clear_color.r as f32,
                clear_color.g as f32,
                clear_color.b as f32,
                clear_color.a as f32,
            );
            compositor
                .content_layer_cache
                .set_frame_epochs(clipped.scroll_container_epochs);
            compositor
                .content_layer_cache
                .set_frame_non_quiescent(clipped.non_quiescent_scroll_containers);
            compositor
                .content_layer_cache
                .set_frame_strip_blocked(clipped.strip_reuse_blocked);
            let drawn = compositor.render_clipped_quads(
                encoder,
                output,
                &clipped.groups,
                Some(clear),
                time,
                Some(textures),
                clipped.rebuild_counter,
                &clipped.scroll_containers,
                &clipped.screen_composites,
                clipped.content_quiescent,
                cursor,
            );
            #[cfg(feature = "profiler")]
            compositor
                .profiler
                .record_phase("render", render_start.elapsed());
            return drawn;
        }

        if let Some(base_instances) = self.instances {
            let texture = texture.or_else(|| texture_id.and_then(|id| textures.bind_group(id)));
            let instances: Cow<'_, [QuadInstance]> = match self.accumulated {
                Some(extra_quads) if !extra_quads.is_empty() => {
                    let mut combined = Vec::with_capacity(base_instances.len() + extra_quads.len());
                    combined.extend_from_slice(base_instances);
                    for (quad, _) in extra_quads {
                        combined.push(quad.to_instance(compositor));
                    }
                    Cow::Owned(combined)
                }
                _ => Cow::Borrowed(base_instances),
            };
            #[cfg(feature = "profiler")]
            let render_start = record_prepare(compositor, prepare_start);
            let drawn = compositor.render_instances(
                device,
                queue,
                InstanceRenderRequest {
                    encoder,
                    output,
                    instances: &instances,
                    clear_color,
                    time,
                    damage: self.damage,
                    texture,
                    textures: Some(textures),
                    backdrop: None,
                },
            );
            #[cfg(feature = "profiler")]
            compositor
                .profiler
                .record_phase("render", render_start.elapsed());
            return drawn;
        }

        let (quads, quad_orders): (Cow<'_, [Quad]>, Vec<u32>) = match self.accumulated {
            Some(mut accumulated) => {
                // Stable, so equal (z, call_order) keeps intra-tree paint order.
                accumulated.sort_by(|(a, a_ord), (b, b_ord)| {
                    a.position[2]
                        .partial_cmp(&b.position[2])
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a_ord.cmp(b_ord))
                });
                let (quads, orders) = cull_occluded_ordered(compositor, accumulated);
                (Cow::Owned(quads), orders)
            }
            None => (
                cull_occluded(compositor, Cow::Borrowed(self.quads.unwrap_or_default())),
                Vec::new(),
            ),
        };
        compositor.set_flat_quad_orders(quad_orders);
        let texture = texture.or_else(|| texture_id.and_then(|id| textures.bind_group(id)));
        #[cfg(feature = "profiler")]
        let render_start = record_prepare(compositor, prepare_start);

        let drawn = compositor.render_with_auto_backdrop(
            device,
            queue,
            AutoBackdropRequest {
                encoder,
                output,
                quads: &quads,
                clear_color,
                time,
                texture,
                textures: Some(textures),
                cursor,
            },
        );
        #[cfg(feature = "profiler")]
        compositor
            .profiler
            .record_phase("render", render_start.elapsed());
        drawn
    }

    /// The owned accumulation, promoting a quads-only frame's borrowed slice
    /// into it first under the next call order.
    fn accumulated_mut(&mut self) -> &mut Vec<(Quad, u32)> {
        let quads = &mut self.quads;
        let next_order = &mut self.next_call_order;
        self.accumulated.get_or_insert_with(|| match quads.take() {
            Some(slice) => {
                let order = *next_order;
                *next_order = next_order.saturating_add(1);
                slice.iter().cloned().map(|q| (q, order)).collect()
            }
            None => Vec::new(),
        })
    }

    /// Records the cursor and IME `tree` asks for. Platform state accumulates
    /// across trees: the last with a non-default cursor wins, and any with a
    /// focused text input enables IME.
    fn note_platform_state(&mut self, tree: &ViewTree, interaction: &InteractionContext) {
        let cursor = tree.hovered_cursor(interaction);
        if cursor != CursorStyle::Default || self.cursor.is_none() {
            self.cursor = Some(cursor);
        }
        if let Some(ime) = tree.focused_ime(interaction) {
            self.ime = Some(ime);
            self.ime_field_identity = tree.focused_ime_identity(interaction);
        }
    }

    /// Records an overlay's cursor, which outranks its tree's: the overlay is
    /// on top.
    fn note_overlay_cursor(&mut self, overlay: &ViewTree, interaction: &InteractionContext) {
        let cursor = overlay.hovered_cursor(interaction);
        if cursor != CursorStyle::Default {
            self.cursor = Some(cursor);
        }
    }
}

/// Returns a frame's transformed-tree targets to the pool and unbinds them.
/// Run once the encoder [`FrameScene::draw`] recorded into is submitted.
pub(crate) fn release_frame_targets(compositor: &mut Compositor, textures: &mut TextureManager) {
    compositor.reset_view_tree_targets();
    textures.release_frame_targets();
}

/// Counts the filters a scene walk met but could not apply.
fn note_scene_drops(compositor: &mut Compositor, drops: SceneDrops) {
    compositor.note_dropped(Dropped::NestedFilter, drops.nested_filters);
    compositor.note_dropped(Dropped::StencilMaskDepth, drops.stencil_mask_depth);
}

/// When a clipped frame combines groups from multiple submission `call_order`s
/// (layered `view_tree`s, transformed trees, or `quads()` mixed with a tree),
/// splits plain unclipped main-phase groups across distinct `z` values and
/// stably orders main-phase groups by `(min_z, call_order)` so higher `z`
/// always paints above lower `z` across separate frame verbs while equal `z`
/// preserves call order.
///
/// No-op on single-tree frames (`<= 1` distinct main-phase `call_order`).
fn sort_multi_order_main_groups(groups: &mut Vec<ClippedQuadGroup>) {
    let is_main = |g: &ClippedQuadGroup| {
        g.overlay_index.is_none()
            && g.screen_layer.is_none()
            && !g.shared_element
            && g.scroll_container_key.is_none()
    };
    let mut first_order: Option<u32> = None;
    let mut has_multiple_orders = false;
    for g in groups.iter().filter(|g| is_main(g)) {
        match first_order {
            None => first_order = Some(g.call_order),
            Some(first) if first != g.call_order => {
                has_multiple_orders = true;
                break;
            }
            Some(_) => {}
        }
    }
    if !has_multiple_orders {
        return;
    }

    let mut main_groups = Vec::new();
    let mut other_groups = Vec::new();
    for g in std::mem::take(groups) {
        if !is_main(&g) {
            other_groups.push(g);
            continue;
        }
        let is_plain_unclipped = g.clip_rect.is_none()
            && g.clip_shapes.is_empty()
            && g.alpha_mask.is_none()
            && g.filter.is_none()
            && g.isolated_layer.is_none();
        if is_plain_unclipped && g.quads.len() > 1 {
            // Split contiguous runs by `z` so quads at different z from one
            // call can interleave around quads from another call.
            let mut cur_quads = Vec::new();
            let mut cur_pre = Vec::new();
            let has_pre = g.prelowered.len() == g.quads.len();
            let mut cur_z: Option<f32> = None;
            for (idx, q) in g.quads.into_iter().enumerate() {
                let qz = q.position[2];
                if cur_z.is_some_and(|z| z != qz) && !cur_quads.is_empty() {
                    main_groups.push(ClippedQuadGroup {
                        quads: std::mem::take(&mut cur_quads),
                        prelowered: std::mem::take(&mut cur_pre),
                        call_order: g.call_order,
                        ..ClippedQuadGroup::default()
                    });
                }
                cur_z = Some(qz);
                cur_quads.push(q);
                if has_pre {
                    cur_pre.push(g.prelowered[idx]);
                }
            }
            if !cur_quads.is_empty() {
                main_groups.push(ClippedQuadGroup {
                    quads: cur_quads,
                    prelowered: cur_pre,
                    call_order: g.call_order,
                    ..ClippedQuadGroup::default()
                });
            }
        } else {
            main_groups.push(g);
        }
    }

    let min_z = |g: &ClippedQuadGroup| -> f32 {
        g.quads
            .iter()
            .map(|q| q.position[2])
            .filter(|z| z.is_finite())
            .fold(f32::INFINITY, f32::min)
    };
    main_groups.sort_by(|a, b| {
        let za = min_z(a);
        let zb = min_z(b);
        za.partial_cmp(&zb)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.call_order.cmp(&b.call_order))
    });
    *groups = main_groups;
    groups.extend(other_groups);
}

/// Queues a scene's text for rasterization — or, without the `text` feature,
/// skips it with a one-time debug line: scenes generate text regardless of
/// features, only the glyph pipeline is missing.
/// Queues one tree's text; `overlay` is the overlay layer's key and phase
/// index (`None` for the main tree, screen transitions, and shared elements),
/// which files edited text for accessibility and tags overlay text with its
/// clipped phase.
#[cfg_attr(not(feature = "text"), allow(unused_variables))]
fn queue_text(
    compositor: &mut Compositor,
    text: Vec<PositionedText>,
    overlay: Option<(&str, usize)>,
    call_order: u32,
) {
    #[cfg(feature = "text")]
    compositor.queue_overlay_text_ordered(
        text,
        overlay.map(|(k, _)| k),
        overlay.map(|(_, i)| i),
        call_order,
    );
    #[cfg(not(feature = "text"))]
    {
        crate::compositor::note_dropped_text(text.len());
        compositor.note_dropped(Dropped::TextFeature, text.len());
    }
}

/// Whether an overlay posed by `pose` draws anything.
fn draws(pose: &LayerTransform) -> bool {
    pose.opacity >= OVERLAY_MIN_OPACITY
}

/// The quad that dims or blurs what lies below overlay `index`, faded with
/// the overlay, or `None` when the overlay has no backdrop.
fn overlay_backdrop(
    overlay: &OverlayLayer,
    index: usize,
    pose: &LayerTransform,
    (width, height): (f32, f32),
) -> Option<Quad> {
    let backdrop = overlay.backdrop.as_ref()?;
    if backdrop.color.is_none() && backdrop.blur_radius <= 0.0 {
        return None;
    }
    let mut style = Style::new();
    if let Some(mut color) = backdrop.color {
        color = color.with_alpha(color.alpha() * pose.opacity);
        style = style.background(color);
    }
    if backdrop.blur_radius > 0.0 {
        style = style.backdrop(backdrop.blur_radius * pose.opacity);
    }
    Some(
        Quad::new()
            .at(0.0, 0.0)
            .z(OVERLAY_Z_STEP * (index + 1) as f32)
            .size(width, height)
            .with_style(style),
    )
}

/// `text` placed by an overlay's pose.
fn posed_text(text: Vec<PositionedText>, pose: &LayerTransform) -> Vec<PositionedText> {
    text.into_iter()
        .map(|mut text| {
            pose.apply_text(&mut text);
            text
        })
        .collect()
}

/// Like [`cull_occluded`], keeping each surviving quad's submission order.
fn cull_occluded_ordered(
    compositor: &mut Compositor,
    quads: Vec<(Quad, u32)>,
) -> (Vec<Quad>, Vec<u32>) {
    if !compositor.occlusion_culling_enabled() {
        return quads.into_iter().unzip();
    }
    compositor.clear_occlusion();
    if let Some(tracker) = compositor.occlusion_tracker_mut() {
        for (quad, _) in quads.iter().rev().filter(|(quad, _)| quad.is_opaque()) {
            if let Some(region) = OpaqueRegion::from_quad_bounds(
                quad.position[0],
                quad.position[1],
                quad.size[0],
                quad.size[1],
                quad.style.max_corner_radius(),
                quad.position[2] as i32,
            ) {
                tracker.add_opaque(region);
            }
        }
    }
    quads
        .into_iter()
        .filter(|(quad, _)| {
            let bounds = Rect::new(
                quad.position[0],
                quad.position[1],
                quad.size[0],
                quad.size[1],
            );
            compositor.is_layer_visible(&bounds, quad.position[2] as i32)
        })
        .unzip()
}

/// `quads` less those that opaque quads above them hide entirely. `quads` are
/// sorted back to front; occluders are gathered front to back.
fn cull_occluded<'q>(compositor: &mut Compositor, quads: Cow<'q, [Quad]>) -> Cow<'q, [Quad]> {
    if !compositor.occlusion_culling_enabled() {
        return quads;
    }
    compositor.clear_occlusion();
    if let Some(tracker) = compositor.occlusion_tracker_mut() {
        for quad in quads.iter().rev().filter(|quad| quad.is_opaque()) {
            if let Some(region) = OpaqueRegion::from_quad_bounds(
                quad.position[0],
                quad.position[1],
                quad.size[0],
                quad.size[1],
                quad.style.max_corner_radius(),
                quad.position[2] as i32,
            ) {
                tracker.add_opaque(region);
            }
        }
    }
    let mut visible = |quad: &Quad| {
        let bounds = Rect::new(
            quad.position[0],
            quad.position[1],
            quad.size[0],
            quad.size[1],
        );
        compositor.is_layer_visible(&bounds, quad.position[2] as i32)
    };
    if quads.iter().all(&mut visible) {
        quads
    } else {
        Cow::Owned(
            quads
                .iter()
                .filter(|&quad| visible(quad))
                .cloned()
                .collect(),
        )
    }
}

/// Records the frame's preparation as the profiler's "prepare" phase and
/// returns when rendering starts.
#[cfg(feature = "profiler")]
fn record_prepare(compositor: &Compositor, prepare_start: web_time::Instant) -> web_time::Instant {
    compositor
        .profiler
        .record_phase("prepare", prepare_start.elapsed());
    web_time::Instant::now()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Color, TextOverflow, View, ViewId};
    use crate::backend::buffers::RenderLayer;
    use crate::layout::{Backdrop, OverlayLayer};

    fn solid_quad(x: f32, y: f32, w: f32, h: f32, z: f32) -> Quad {
        Quad::new()
            .at(x, y)
            .z(z)
            .size(w, h)
            .background(Color::WHITE)
    }

    fn flat_len(scene: &FrameScene<'_>) -> usize {
        if let Some(ref acc) = scene.accumulated {
            acc.len()
        } else if let Some(quads) = scene.quads {
            quads.len()
        } else {
            0
        }
    }

    #[test]
    fn quads_borrowed_slice_and_promotion_on_extend_preserve_order_and_len() {
        let mut scene = FrameScene::default();
        assert_eq!(flat_len(&scene), 0);

        let initial = [
            solid_quad(0.0, 0.0, 10.0, 10.0, 0.0),
            solid_quad(20.0, 0.0, 10.0, 10.0, 1.0),
        ];
        scene.quads(&initial);
        assert_eq!(flat_len(&scene), 2);
        assert!(scene.accumulated.is_none());

        // Replacing quads while still borrowed updates the slice.
        let replacement = [solid_quad(5.0, 5.0, 15.0, 15.0, 0.0)];
        scene.quads(&replacement);
        assert_eq!(flat_len(&scene), 1);
        assert!(scene.accumulated.is_none());

        // Promoting via accumulated_mut() moves borrowed quads into owned vec and clears `quads`.
        let acc = scene.accumulated_mut();
        assert_eq!(acc.len(), 1);
        assert_eq!(acc[0].0.position[0], 5.0);
        acc.push((solid_quad(30.0, 30.0, 10.0, 10.0, 2.0), 0));
        assert!(scene.quads.is_none());
        assert_eq!(flat_len(&scene), 2);

        // Calling quads() after promotion appends to accumulated rather than discarding it.
        scene.quads(&initial);
        assert_eq!(flat_len(&scene), 4);
        let acc = scene.accumulated.as_ref().expect("accumulated");
        assert_eq!(acc[0].0.position[0], 5.0);
        assert_eq!(acc[1].0.position[0], 30.0);
        assert_eq!(acc[2].0.position[0], 0.0);
        assert_eq!(acc[3].0.position[0], 20.0);
    }

    #[test]
    fn draws_threshold_respects_overlay_min_opacity() {
        let mut pose = LayerTransform::fade(OVERLAY_MIN_OPACITY);
        assert!(draws(&pose));

        pose.opacity = OVERLAY_MIN_OPACITY * 0.5;
        assert!(!draws(&pose));

        pose.opacity = 0.0;
        assert!(!draws(&pose));

        pose.opacity = 1.0;
        assert!(draws(&pose));
    }

    #[test]
    fn overlay_backdrop_scales_color_and_blur_by_opacity_and_stacks_z() {
        let tree = ViewTree::new(View::new()).expect("view tree");
        let mut overlay = OverlayLayer::new("modal", tree);
        let pose = LayerTransform::fade(0.5);

        // No backdrop -> None.
        overlay.backdrop = None;
        assert!(overlay_backdrop(&overlay, 0, &pose, (800.0, 600.0)).is_none());

        // Empty backdrop (no color and blur_radius <= 0) -> None.
        overlay.backdrop = Some(Backdrop {
            color: None,
            blur_radius: 0.0,
        });
        assert!(overlay_backdrop(&overlay, 0, &pose, (800.0, 600.0)).is_none());

        // Color + blur both scale by pose.opacity, cover full viewport, and place at OVERLAY_Z_STEP * (index + 1).
        overlay.backdrop = Some(Backdrop {
            color: Some(Color::srgba(0.0, 0.0, 0.0, 0.8)),
            blur_radius: 20.0,
        });
        let q = overlay_backdrop(&overlay, 2, &pose, (800.0, 600.0)).expect("backdrop quad");
        assert_eq!(q.position, [0.0, 0.0, OVERLAY_Z_STEP * 3.0]);
        assert_eq!(q.size, [800.0, 600.0]);
        assert!(
            (q.style.background.alpha() - 0.4).abs() < 1e-5,
            "expected alpha 0.4, got {}",
            q.style.background.alpha()
        );
        assert!(q.style.backdrop);
        assert!(
            (q.style.backdrop_blur - 10.0).abs() < 1e-5,
            "expected blur 10.0, got {}",
            q.style.backdrop_blur
        );
    }

    #[test]
    fn posed_text_applies_layer_transform_to_every_item() {
        let mut pose = LayerTransform::fade(0.5);
        pose.offset = [25.0, -10.0];
        pose.z_offset = 1000.0;

        let make_text = |s: &str, x: f32, y: f32, z_index: f32| PositionedText {
            view_id: ViewId(0),
            text: s.to_string(),
            spans: Vec::new(),
            x,
            y,
            z_index,
            width: 100.0,
            height: 24.0,
            font_size: 16.0,
            line_height: 20.0,
            color: [1.0, 1.0, 1.0, 1.0],
            paper: None,
            overflow: TextOverflow::default(),
            clip_bounds: None,
            shadow: None,
            outline: None,
            vibrant: None,
            font_family: None,
            letter_spacing: 0.0,
            font_weight: None,
            font_style: None,
            font_features: None,
            render_layer: RenderLayer::Background,
            text_scale: 1.0,
            rotation: 0.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
            ..PositionedText::default()
        };

        let out = posed_text(
            vec![
                make_text("hello", 10.0, 20.0, 1.0),
                make_text("world", 50.0, 60.0, 2.0),
            ],
            &pose,
        );
        assert_eq!(out.len(), 2);
        assert!((out[0].x - 35.0).abs() < 1e-4);
        assert!((out[0].y - 10.0).abs() < 1e-4);
        assert!((out[0].z_index - 1001.0).abs() < 1e-4);
        assert!((out[0].color[3] - 0.5).abs() < 1e-4);
        assert!((out[1].x - 75.0).abs() < 1e-4);
        assert!((out[1].y - 50.0).abs() < 1e-4);
        assert!((out[1].z_index - 1002.0).abs() < 1e-4);
    }

    #[test]
    fn cull_occluded_respects_enabled_flag_and_drops_fully_covered_quads() {
        let mut comp = Compositor::create_empty(400, 300, 1.0);
        let back = solid_quad(50.0, 50.0, 40.0, 40.0, 0.0);
        let peek = solid_quad(10.0, 10.0, 40.0, 40.0, 0.0);
        let cover = solid_quad(40.0, 40.0, 80.0, 80.0, 10.0);
        let input = vec![back.clone(), peek.clone(), cover.clone()];

        // Disabled by default -> returns all 3 quads unchanged.
        assert!(!comp.occlusion_culling_enabled());
        let unc = cull_occluded(&mut comp, Cow::Borrowed(&input));
        assert_eq!(unc.len(), 3);

        // Enabled -> `back` is completely behind opaque `cover`, so only `peek` and `cover` remain.
        comp.enable_occlusion_culling();
        let culled = cull_occluded(&mut comp, Cow::Borrowed(&input));
        assert_eq!(culled.len(), 2);
        assert_eq!(culled[0].position, peek.position);
        assert_eq!(culled[1].position, cover.position);

        // When nothing is occluded, returns borrowed slice without dropping anything.
        let visible_only = vec![peek, cover];
        let kept = cull_occluded(&mut comp, Cow::Borrowed(&visible_only));
        assert!(matches!(kept, Cow::Borrowed(_)));
        assert_eq!(kept.len(), 2);
    }

    #[test]
    fn cursor_platform_state_follows_priority_rules() {
        let mut tree_ptr = ViewTree::new(
            View::new()
                .key("ptr")
                .style(Style::new().size(100.0, 100.0).cursor(CursorStyle::Pointer)),
        )
        .expect("tree_ptr");
        tree_ptr.compute_layout(200.0, 200.0).expect("layout");

        let mut tree_text = ViewTree::new(
            View::new()
                .key("txt")
                .style(Style::new().size(100.0, 100.0).cursor(CursorStyle::Text)),
        )
        .expect("tree_text");
        tree_text.compute_layout(200.0, 200.0).expect("layout");

        let mut tree_def = ViewTree::new(
            View::new()
                .key("def")
                .style(Style::new().size(100.0, 100.0)),
        )
        .expect("tree_def");
        tree_def.compute_layout(200.0, 200.0).expect("layout");

        let mut interaction = InteractionContext::new();
        interaction.set_hovered(Some("ptr"));

        let mut scene = FrameScene::default();
        assert_eq!(scene.cursor(), None);

        // First tree sets Pointer cursor.
        scene.note_platform_state(&tree_ptr, &interaction);
        // Second tree has Default cursor -> must NOT overwrite Pointer.
        let mut def_interaction = InteractionContext::new();
        def_interaction.set_hovered(Some("def"));
        scene.note_platform_state(&tree_def, &def_interaction);
        assert_eq!(scene.cursor(), Some(CursorStyle::Pointer));

        // Overlay with Default cursor preserves tree's Pointer cursor.
        scene.note_overlay_cursor(&tree_def, &def_interaction);
        assert_eq!(scene.cursor(), Some(CursorStyle::Pointer));

        // Overlay with Text cursor outranks tree's Pointer cursor.
        let mut text_interaction = InteractionContext::new();
        text_interaction.set_hovered(Some("txt"));
        scene.note_overlay_cursor(&tree_text, &text_interaction);
        assert_eq!(scene.cursor(), Some(CursorStyle::Text));
    }

    #[test]
    fn add_tree_and_clipped_tree_populate_scene_and_clear_interaction_state_changed() {
        let mut comp = Compositor::create_empty(300, 200, 1.0);
        let mut tree = ViewTree::new(
            View::new()
                .key("root")
                .style(Style::new().size(120.0, 60.0))
                .background(Color::RED),
        )
        .expect("tree");
        tree.compute_layout(300.0, 200.0).expect("layout");

        // Unanimated tree via add_tree populates clipped scene.
        let mut interaction = InteractionContext::new();
        let mut static_scene = FrameScene::default();
        static_scene.add_tree(
            &mut comp,
            &mut interaction,
            ClippedTree::Uncached {
                tree: &tree,
                alpha: 1.0,
            },
            false,
        );
        let static_clipped = static_scene.clipped.as_ref().expect("clipped scene");
        assert_eq!(static_clipped.groups.len(), 1);
        assert_eq!(static_clipped.groups[0].quads.len(), 1);

        // Transformed tree via add_tree keeps its overlays and overlay cursor.
        let mut overlay_tree = ViewTree::new(
            View::new()
                .key("ov-btn")
                .style(Style::new().size(40.0, 40.0).cursor(CursorStyle::Pointer))
                .background(Color::BLUE),
        )
        .expect("overlay");
        overlay_tree.compute_layout(300.0, 200.0).expect("layout");
        let mut layer = OverlayLayer::new("ov", overlay_tree);
        layer.animation_progress = 1.0;
        let mut xform_tree = ViewTree::new(
            View::new()
                .key("root")
                .style(Style::new().size(120.0, 60.0))
                .background(Color::RED),
        )
        .expect("tree");
        xform_tree.set_overlay(layer);
        xform_tree.compute_layout(300.0, 200.0).expect("layout");
        xform_tree.set_transform(crate::layout::RenderTransform::new().scale(0.9));
        let mut ov_interaction = InteractionContext::new();
        ov_interaction.set_hovered(Some("ov-btn"));
        let mut xform_scene = FrameScene::default();
        xform_scene.add_tree(
            &mut comp,
            &mut ov_interaction,
            ClippedTree::Uncached {
                tree: &xform_tree,
                alpha: 1.0,
            },
            false,
        );
        assert_eq!(xform_scene.transformed_trees.len(), 1);
        assert_eq!(xform_scene.transformed_trees[0].0, 0);
        let xform_clipped = xform_scene.clipped.as_ref().expect("clipped scene");
        assert_eq!(
            xform_clipped.groups.len(),
            1,
            "overlay clipped group must be appended"
        );
        assert_eq!(xform_clipped.groups[0].overlay_index, Some(0));
        assert_eq!(xform_scene.cursor(), Some(CursorStyle::Pointer));

        // Clipped path (Uncached) sets content_quiescent = false and records groups.
        let mut uncached_scene = FrameScene::default();
        uncached_scene.clipped_tree(
            &mut comp,
            &mut interaction,
            ClippedTree::Uncached {
                tree: &tree,
                alpha: 1.0,
            },
        );
        let clipped_u = uncached_scene.clipped.as_ref().expect("clipped scene");
        assert!(!clipped_u.groups.is_empty());
        assert!(!clipped_u.content_quiescent);

        // Clipped path (Cached) on a hover-edge frame bypasses content caches
        // (`content_quiescent = false`) and clears `interaction.state_changed()`.
        interaction.set_hovered(Some("root"));
        assert!(interaction.state_changed());
        let mut cached_edge_scene = FrameScene::default();
        cached_edge_scene.clipped_tree(
            &mut comp,
            &mut interaction,
            ClippedTree::Cached {
                tree: &mut tree,
                alpha: 1.0,
            },
        );
        let clipped_edge = cached_edge_scene
            .clipped
            .as_ref()
            .expect("cached edge clipped scene");
        assert!(!clipped_edge.groups.is_empty());
        assert!(!clipped_edge.content_quiescent);
        assert!(!interaction.state_changed());

        // On the subsequent steady frame (no interaction change), `content_quiescent` is true.
        let mut cached_steady_scene = FrameScene::default();
        cached_steady_scene.clipped_tree(
            &mut comp,
            &mut interaction,
            ClippedTree::Cached {
                tree: &mut tree,
                alpha: 1.0,
            },
        );
        let clipped_steady = cached_steady_scene
            .clipped
            .as_ref()
            .expect("cached steady clipped scene");
        assert!(!clipped_steady.groups.is_empty());
        assert!(clipped_steady.content_quiescent);
    }

    #[test]
    fn per_subtree_quiescence_isolates_sibling_scroll_containers() {
        let mut comp = Compositor::create_empty(400, 300, 1.0);
        let root = View::new()
            .key("workspace")
            .style(Style::new().size(400.0, 300.0).row())
            .child(
                View::new()
                    .key("toolbar-btn")
                    .style(Style::new().size(40.0, 30.0))
                    .background(Color::BLUE)
                    .hover_style(crate::api::StyleOverride::new().background(Color::RED)),
            )
            .child(
                View::new()
                    .key("scroll-a")
                    .style(
                        Style::new()
                            .size(160.0, 200.0)
                            .column()
                            .overflow(crate::api::Overflow::Scroll)
                            .cache_scroll_content(true),
                    )
                    .child(
                        View::new()
                            .key("item-a")
                            .style(Style::new().size(150.0, 400.0).flex_shrink(0.0))
                            .background(Color::GREEN)
                            .hover_style(crate::api::StyleOverride::new().background(Color::BLUE)),
                    ),
            )
            .child(
                View::new()
                    .key("scroll-b")
                    .style(
                        Style::new()
                            .size(160.0, 200.0)
                            .column()
                            .overflow(crate::api::Overflow::Scroll)
                            .cache_scroll_content(true),
                    )
                    .child(
                        View::new()
                            .key("item-b")
                            .style(Style::new().size(150.0, 400.0).flex_shrink(0.0))
                            .background(Color::WHITE),
                    ),
            );
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).expect("layout");
        let mut interaction = InteractionContext::new();
        interaction.init_animations_from_tree(&tree, crate::api::Transition::default());

        // Prime scene_cache ancestor chains with one steady walk.
        let mut warm = FrameScene::default();
        warm.clipped_tree(
            &mut comp,
            &mut interaction,
            ClippedTree::Cached {
                tree: &mut tree,
                alpha: 1.0,
            },
        );
        let warm_clipped = warm.clipped.as_ref().unwrap();
        assert!(warm_clipped.content_quiescent);
        assert_eq!(warm_clipped.scroll_containers.len(), 2);

        // Hovering a toolbar button outside both scroll containers keeps both quiescent.
        interaction.set_hover_path([
            std::borrow::Cow::Borrowed("toolbar-btn"),
            std::borrow::Cow::Borrowed("workspace"),
        ]);
        let mut toolbar_hover = FrameScene::default();
        toolbar_hover.clipped_tree(
            &mut comp,
            &mut interaction,
            ClippedTree::Cached {
                tree: &mut tree,
                alpha: 1.0,
            },
        );
        let dirty = toolbar_hover
            .clipped
            .as_ref()
            .unwrap()
            .non_quiescent_scroll_containers
            .as_ref()
            .expect("per-container quiescence active");
        assert!(!dirty.contains("scroll-a"));
        assert!(!dirty.contains("scroll-b"));

        // Hovering an item inside `scroll-a` dirties ONLY `scroll-a`, not `scroll-b`.
        interaction.set_hover_path([
            std::borrow::Cow::Borrowed("item-a"),
            std::borrow::Cow::Borrowed("scroll-a"),
            std::borrow::Cow::Borrowed("workspace"),
        ]);
        let mut scroll_a_hover = FrameScene::default();
        scroll_a_hover.clipped_tree(
            &mut comp,
            &mut interaction,
            ClippedTree::Cached {
                tree: &mut tree,
                alpha: 1.0,
            },
        );
        let dirty_a = scroll_a_hover
            .clipped
            .as_ref()
            .unwrap()
            .non_quiescent_scroll_containers
            .as_ref()
            .expect("per-container quiescence active");
        assert!(dirty_a.contains("scroll-a"));
        assert!(!dirty_a.contains("scroll-b"));
    }

    #[test]
    fn offset_only_ancestor_transform_keeps_scroll_container_quiescent_after_walk() {
        use crate::api::{Color, Overflow, Style, View};
        use crate::layout::{InteractionContext, NodeTransform, ViewTree};

        let mut comp = Compositor::create_empty(400, 300, 1.0);
        let root = View::new()
            .key("desktop")
            .style(Style::new().width(400.0).height(300.0))
            .child(
                View::new()
                    .key("window")
                    .style(Style::new().width(200.0).height(180.0).column())
                    .child(
                        View::new()
                            .key("window-scroll")
                            .style(
                                Style::new()
                                    .width(200.0)
                                    .height(140.0)
                                    .column()
                                    .overflow(Overflow::Scroll)
                                    .cache_scroll_content(true),
                            )
                            .child(
                                View::new().key("row-0").style(
                                    Style::new()
                                        .width(200.0)
                                        .height(300.0)
                                        .background(Color::BLUE),
                                ),
                            ),
                    ),
            );

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).expect("layout");
        let mut interaction = InteractionContext::new();

        // Warm scene cache on frame 1.
        let mut warm = FrameScene::default();
        warm.clipped_tree(
            &mut comp,
            &mut interaction,
            ClippedTree::Cached {
                tree: &mut tree,
                alpha: 1.0,
            },
        );
        assert!(warm.clipped.as_ref().unwrap().content_quiescent);

        // Apply a pure offset-only NodeTransform (titlebar drag) on the scroll
        // container's ancestor. Pre-walk quiescence treats `window-scroll` as
        // quiescent (eligible for cached RTT blit), so post-walk classification
        // must also keep `window-scroll` out of `non_quiescent_scroll_containers`
        // even after `generate_clipped_scene_with_cache` clears per-frame keys.
        assert!(tree.set_node_transform_by_key(
            "window",
            NodeTransform {
                offset: (24.0, 12.0),
                ..NodeTransform::default()
            },
        ));
        let mut dragged = FrameScene::default();
        dragged.clipped_tree(
            &mut comp,
            &mut interaction,
            ClippedTree::Cached {
                tree: &mut tree,
                alpha: 1.0,
            },
        );
        let dirty = dragged
            .clipped
            .as_ref()
            .unwrap()
            .non_quiescent_scroll_containers
            .as_ref()
            .expect("per-container quiescence active");
        assert!(
            !dirty.contains("window-scroll"),
            "offset-only ancestor drag must not flip window-scroll non-quiescent after scene walk"
        );
    }

    #[test]
    fn continuous_animation_isolates_sibling_and_nested_scroll_containers() {
        use crate::api::{Color, ContinuousAnimation, Overflow, Style, View};
        use crate::layout::{InteractionContext, ViewTree};

        let make_scroll = |key: &str, h: f32, children: Vec<View>| {
            View::new()
                .key(key.to_string())
                .style(
                    Style::new()
                        .width(200.0)
                        .height(h)
                        .column()
                        .overflow(Overflow::Scroll)
                        .cache_scroll_content(true),
                )
                .children(children)
        };

        // 1. Spinner inside `outer` (sibling of nested `inner-log`), plus a
        //    sibling `sidebar` scroll container: ONLY `outer` is non-quiescent.
        let spinner = View::new()
            .style(
                Style::new()
                    .width(14.0)
                    .height(14.0)
                    .background(Color::WHITE),
            )
            .animate(ContinuousAnimation::Rotate(1.0));
        let inner_log = make_scroll(
            "inner-log",
            100.0,
            vec![
                View::new().style(
                    Style::new()
                        .width(180.0)
                        .height(400.0)
                        .background(Color::BLACK),
                ),
            ],
        );
        let outer = make_scroll("outer", 220.0, vec![spinner, inner_log]);
        let sidebar = make_scroll(
            "sidebar",
            220.0,
            vec![
                View::new().style(
                    Style::new()
                        .width(180.0)
                        .height(400.0)
                        .background(Color::BLUE),
                ),
            ],
        );
        let root = View::new()
            .key("workspace")
            .style(Style::new().width(500.0).height(300.0).row())
            .children(vec![sidebar, outer]);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(500.0, 300.0).expect("layout");
        let mut interaction = InteractionContext::new();
        let mut comp = Compositor::create_empty(500, 300, 1.0);

        let mut frame = FrameScene::default();
        frame.clipped_tree(
            &mut comp,
            &mut interaction,
            ClippedTree::Cached {
                tree: &mut tree,
                alpha: 1.0,
            },
        );
        let clipped = frame.clipped.as_ref().unwrap();
        let dirty = clipped
            .non_quiescent_scroll_containers
            .as_ref()
            .expect("per-container quiescence should be active when spinner is inside a scroller");
        assert!(dirty.contains("outer"), "outer contains the spinner");
        assert!(
            !dirty.contains("sidebar"),
            "sibling sidebar must remain quiescent"
        );
        assert!(
            !dirty.contains("inner-log"),
            "nested inner-log does not contain the spinner and must remain quiescent"
        );

        // 2. Spinner in a top toolbar outside every scroll container keeps all
        //    scroll containers quiescent (`AllQuiescent`).
        let toolbar_spinner = View::new()
            .style(
                Style::new()
                    .width(14.0)
                    .height(14.0)
                    .background(Color::WHITE),
            )
            .animate(ContinuousAnimation::Rotate(1.0));
        let clean_scroll = make_scroll(
            "clean-scroll",
            200.0,
            vec![
                View::new().style(
                    Style::new()
                        .width(180.0)
                        .height(400.0)
                        .background(Color::RED),
                ),
            ],
        );
        let root2 = View::new()
            .key("workspace2")
            .style(Style::new().width(400.0).height(300.0).column())
            .children(vec![toolbar_spinner, clean_scroll]);
        let mut tree2 = ViewTree::new(root2).expect("tree2");
        tree2.compute_layout(400.0, 300.0).expect("layout2");
        let mut frame2 = FrameScene::default();
        frame2.clipped_tree(
            &mut comp,
            &mut interaction,
            ClippedTree::Cached {
                tree: &mut tree2,
                alpha: 1.0,
            },
        );
        assert!(
            frame2.clipped.as_ref().unwrap().content_quiescent,
            "spinner outside all scroll containers must not poison scroll caches"
        );
    }

    #[cfg(feature = "webgpu")]
    #[test]
    fn non_quiescent_scroll_container_renders_directly_without_rtt_allocation() {
        use crate::api::{Color, ContinuousAnimation, Overflow, Style, View};
        use crate::backend::headless::{HeadlessConfig, HeadlessContext};
        use crate::layout::{InteractionContext, ViewTree};

        let ctx = pollster::block_on(HeadlessContext::new(
            HeadlessConfig::new(400, 300).software(),
        ))
        .expect("headless GPU");
        let mut comp = Compositor::builder()
            .size(400, 300)
            .scale(1.0)
            .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
            .expect("compositor");
        let mut textures = TextureManager::new(ctx.device());
        let output_tex = ctx.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("test-output"),
            size: wgpu::Extent3d {
                width: 400,
                height: 300,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: ctx.format(),
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let output_view = output_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let spinner_scroller = View::new()
            .key("busy-scroll")
            .style(
                Style::new()
                    .width(200.0)
                    .height(200.0)
                    .column()
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true),
            )
            .child(
                View::new()
                    .style(
                        Style::new()
                            .width(180.0)
                            .height(600.0)
                            .background(Color::srgb(0.2, 0.3, 0.4)),
                    )
                    .animate(ContinuousAnimation::Rotate(1.0)),
            );
        let calm_scroller = View::new()
            .key("calm-scroll")
            .style(
                Style::new()
                    .width(200.0)
                    .height(200.0)
                    .column()
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true),
            )
            .child(
                View::new().style(
                    Style::new()
                        .width(180.0)
                        .height(600.0)
                        .background(Color::RED),
                ),
            );

        let root = View::new()
            .key("root")
            .style(Style::new().width(400.0).height(300.0).row())
            .children(vec![spinner_scroller, calm_scroller]);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).expect("layout");
        let mut interaction = InteractionContext::new();

        for frame_idx in 0..2 {
            let mut scene = FrameScene::default();
            scene.clipped_tree(
                &mut comp,
                &mut interaction,
                ClippedTree::Cached {
                    tree: &mut tree,
                    alpha: 1.0,
                },
            );
            let mut encoder = ctx
                .device()
                .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
            scene
                .draw(SceneTarget {
                    device: ctx.device(),
                    queue: ctx.queue(),
                    compositor: &mut comp,
                    textures: &mut textures,
                    encoder: &mut encoder,
                    output: &output_view,
                    clear_color: wgpu::Color::BLACK,
                    time: frame_idx as f64 * 0.016,
                    texture: None,
                    texture_id: None,
                    cursor: None,
                })
                .expect("draw");
            ctx.queue().submit(std::iter::once(encoder.finish()));
            release_frame_targets(&mut comp, &mut textures);
        }

        assert!(
            comp.content_layer_cache
                .get("busy-scroll")
                .is_some_and(|e| e.target.is_none()),
            "non-quiescent scroll container must render directly without holding an RTT target"
        );
        assert!(
            comp.content_layer_cache
                .get("calm-scroll")
                .is_some_and(|e| e.target.is_some() && e.quiescent),
            "quiescent sibling scroll container must keep its cached RTT target"
        );
    }

    #[test]
    fn note_scene_drops_forwards_counts_to_compositor_fidelity_report() {
        let mut comp = Compositor::create_empty(200, 200, 1.0);
        note_scene_drops(
            &mut comp,
            SceneDrops {
                nested_filters: 2,
                stencil_mask_depth: 0,
            },
        );
        let report = comp.take_fidelity_report();
        assert_eq!(report.dropped(Dropped::NestedFilter), 2);
    }

    #[cfg(all(feature = "text", feature = "default-fonts"))]
    #[test]
    fn nested_cached_scroll_matches_uncached_across_clip_and_scroll() {
        use crate::api::{Color, Overflow, Position, Radius, Space, Style, View};
        use crate::backend::headless::{HeadlessConfig, HeadlessContext};
        use crate::layout::{InteractionContext, NodeTransform, ViewTree};

        let scale = 2.0_f32;
        let logical_w = 600_u32;
        let logical_h = 480_u32;
        let phys_w = (logical_w as f32 * scale) as u32;
        let phys_h = (logical_h as f32 * scale) as u32;

        let mut ctx_cached = pollster::block_on(HeadlessContext::new(
            HeadlessConfig::new(phys_w, phys_h)
                .software()
                .scale_factor(scale)
                .with_text()
                .bundled_fonts_only(),
        ))
        .expect("cached headless GPU");
        let ctx_ref = pollster::block_on(HeadlessContext::new(
            HeadlessConfig::new(phys_w, phys_h)
                .software()
                .scale_factor(scale)
                .with_text()
                .bundled_fonts_only(),
        ))
        .expect("ref headless GPU");

        let mut comp_cached = Compositor::builder()
            .size(phys_w, phys_h)
            .scale(scale)
            .with_text()
            .bundled_fonts_only()
            .build(
                ctx_cached.device_arc(),
                ctx_cached.queue_arc(),
                ctx_cached.format(),
            )
            .expect("cached compositor");
        let mut comp_ref = Compositor::builder()
            .size(phys_w, phys_h)
            .scale(scale)
            .with_text()
            .bundled_fonts_only()
            .build(ctx_ref.device_arc(), ctx_ref.queue_arc(), ctx_ref.format())
            .expect("ref compositor");
        let mut textures_cached = TextureManager::new(ctx_cached.device());
        let mut textures_ref = TextureManager::new(ctx_ref.device());

        let mut log_text = String::new();
        for i in 1..=120 {
            log_text.push_str(&format!(
                "Build & Test\tRun cargo test\t2026-12-17T06:00:{:02}Z [LINE {:03}] src/widgets/panel_{:03}.rs\n",
                i % 60,
                i,
                i
            ));
        }

        let header = View::new()
            .key("header")
            .style(
                Style::new()
                    .width_percent(100.0)
                    .height(60.0)
                    .flex_shrink(0.0)
                    .background(Color::srgb(0.14, 0.14, 0.17))
                    .padding(Space::Px(16.0)),
            )
            .text("HEADER: lumina-rs/lumina-ui")
            .font_size(16.0)
            .line_height(22.0)
            .text_color(Color::WHITE);

        let footer = View::new()
            .key("footer")
            .style(
                Style::new()
                    .width_percent(100.0)
                    .height(40.0)
                    .flex_shrink(0.0)
                    .background(Color::srgb(0.14, 0.14, 0.17))
                    .padding(Space::Px(10.0)),
            )
            .text("FOOTER: Auto-refresh in 60s")
            .font_size(12.0)
            .line_height(16.0)
            .text_color(Color::srgb(0.8, 0.8, 0.85));

        let log_label = View::new()
            .style(Style::new().width_percent(100.0).padding(Space::Px(10.0)))
            .text(log_text)
            .font_size(12.0)
            .line_height(16.0)
            .text_color(Color::srgb(0.92, 0.92, 0.96));
        let inner_content = View::new()
            .key("run-log-scroll-content")
            .style(
                Style::new()
                    .position(Position::Relative)
                    .column()
                    .width_percent(100.0)
                    .min_width(0.0)
                    .flex_shrink(0.0),
            )
            .child(log_label);
        let inner_viewport = View::new()
            .key("run-log-scroll-viewport")
            .style(
                Style::new()
                    .width_percent(100.0)
                    .min_width(0.0)
                    .flex_grow(1.0)
                    .flex_shrink(1.0)
                    .flex_basis(0.0)
                    .min_height(0.0)
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true)
                    .position(Position::Relative),
            )
            .child(inner_content);
        let inner_bar = View::new()
            .key("run-log-scroll-bar-v")
            .style(
                Style::new()
                    .position(Position::Absolute)
                    .top(0.0)
                    .right(2.0)
                    .width(6.0)
                    .height(180.0),
            )
            .child(
                View::new()
                    .key("run-log-scroll-thumb-v-holder")
                    .style(Style::new().width(6.0).height(180.0))
                    .child(
                        View::new().style(
                            Style::new()
                                .width(6.0)
                                .height(40.0)
                                .corner_radius(Radius::Px(3.0))
                                .background(Color::srgb(0.6, 0.6, 0.65)),
                        ),
                    ),
            );
        let inner_bars = View::new()
            .key("run-log-scroll-bars")
            .style(
                Style::new()
                    .position(Position::Absolute)
                    .top(0.0)
                    .left(0.0)
                    .right(0.0)
                    .bottom(0.0)
                    .pointer_events(false),
            )
            .child(inner_bar);
        let log_box = View::new()
            .key("run-log-scroll-with-scrollbar")
            .style(
                Style::new()
                    .column()
                    .width_percent(100.0)
                    .height(180.0)
                    .flex_shrink(0.0)
                    .overflow(Overflow::Hidden)
                    .position(Position::Relative)
                    .padding_right(Space::Px(10.0))
                    .background(Color::srgb(0.07, 0.07, 0.09))
                    .border(1.0, Color::srgb(0.25, 0.25, 0.3))
                    .corner_radius(Radius::Px(6.0)),
            )
            .children(vec![inner_viewport, inner_bars]);

        let run_card = View::new()
            .key("run-card")
            .style(
                Style::new()
                    .column()
                    .width_percent(100.0)
                    .flex_shrink(0.0)
                    .background(Color::srgb(0.11, 0.12, 0.15))
                    .border(1.0, Color::srgb(0.22, 0.22, 0.28))
                    .corner_radius(Radius::Px(8.0))
                    .overflow(Overflow::Hidden)
                    .padding(Space::Px(12.0))
                    .gap(Space::Px(8.0)),
            )
            .children(vec![
                View::new()
                    .key("run-card-title")
                    .style(Style::new().width_percent(100.0))
                    .text("Build & Test — Failed step #11")
                    .font_size(13.0)
                    .line_height(18.0)
                    .text_color(Color::srgb(0.95, 0.4, 0.4)),
                log_box,
            ]);

        let top_card = View::new()
            .key("top-card")
            .style(
                Style::new()
                    .width_percent(100.0)
                    .height(140.0)
                    .flex_shrink(0.0)
                    .background(Color::srgb(0.11, 0.12, 0.15))
                    .border(1.0, Color::srgb(0.22, 0.22, 0.28))
                    .corner_radius(Radius::Px(6.0))
                    .padding(Space::Px(12.0)),
            )
            .text("Workflows / Run Header Card")
            .font_size(14.0)
            .line_height(20.0)
            .text_color(Color::WHITE);

        let bottom_card = View::new()
            .key("bottom-card")
            .style(
                Style::new()
                    .width_percent(100.0)
                    .height(500.0)
                    .flex_shrink(0.0)
                    .background(Color::srgb(0.11, 0.12, 0.15))
                    .border(1.0, Color::srgb(0.22, 0.22, 0.28))
                    .corner_radius(Radius::Px(6.0))
                    .padding(Space::Px(12.0)),
            )
            .text("More Recent Runs Below")
            .font_size(14.0)
            .line_height(20.0)
            .text_color(Color::WHITE);

        let outer_body = View::new()
            .key("repo-detail-scroll-content")
            .style(
                Style::new()
                    .position(Position::Relative)
                    .column()
                    .width_percent(100.0)
                    .padding(Space::Px(12.0))
                    .gap(Space::Px(12.0))
                    .flex_shrink(0.0),
            )
            .children(vec![top_card, run_card, bottom_card]);

        let outer_viewport = View::new()
            .key("repo-detail-scroll-viewport")
            .style(
                Style::new()
                    .width_percent(100.0)
                    .min_width(0.0)
                    .flex_grow(1.0)
                    .flex_shrink(1.0)
                    .flex_basis(0.0)
                    .min_height(0.0)
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true)
                    .position(Position::Relative),
            )
            .child(outer_body);

        let outer_wrap = View::new()
            .key("repo-detail-scroll-with-scrollbar")
            .style(
                Style::new()
                    .column()
                    .width_percent(100.0)
                    .flex_grow(1.0)
                    .flex_shrink(1.0)
                    .flex_basis(0.0)
                    .min_height(0.0)
                    .overflow(Overflow::Hidden)
                    .position(Position::Relative),
            )
            .child(outer_viewport);

        let root = View::new()
            .key("root")
            .style(
                Style::new()
                    .column()
                    .width_percent(100.0)
                    .height_percent(100.0)
                    .background(Color::srgb(0.09, 0.09, 0.11))
                    .overflow(Overflow::Hidden),
            )
            .children(vec![header, outer_wrap, footer]);

        let mut tree = ViewTree::new(root).expect("tree");
        ctx_cached
            .layout_view_tree(&mut tree, logical_w as f32, logical_h as f32, 0.0)
            .expect("layout");
        tree.set_scale_factor(scale);
        let mut interaction = InteractionContext::new();

        // Covers: bottom-edge straddle, scrolled into view, inner scroll with
        // scrollbar fade + thumb motion, overscan miss, fractional settle,
        // top-edge clipping, and scrolled completely past top into outer overscan.
        let steps: &[(&str, f32, f32, f32, f32)] = &[
            ("bottom_straddle_init", 0.0, 0.0, 1.0, 0.0),
            ("bottom_straddle_steady", 0.0, 0.0, 1.0, 0.0),
            ("inner_scroll_fade", -150.0, -40.0, 0.5, 0.5),
            ("inner_scroll_hit", -150.0, -90.0, 0.7, 1.0),
            ("inner_scroll_overscan_miss", -150.0, -260.0, 1.0, 1.0),
            ("top_edge_clipped_walked", -220.0, -120.0, 1.0, 0.6),
            ("top_edge_clipped_skipped", -220.0, -120.0, 1.0, 0.6),
            ("past_top_in_overscan", -380.0, -40.0, 1.0, 0.5),
            ("return_to_view", -150.0, -40.0, 1.0, 0.0),
        ];

        let mut prev_bar = -1.0_f32;
        for (idx, &(label, outer_y, inner_y, alpha, bar_op)) in steps.iter().enumerate() {
            tree.tick_scroll_offsets();
            tree.set_scroll_offset_current_by_key("repo-detail-scroll-viewport", 0.0, outer_y);
            tree.set_scroll_offset_current_by_key("run-log-scroll-viewport", 0.0, inner_y);
            let thumb_y = ((-inner_y) / 1500.0).clamp(0.0, 1.0) * 140.0;
            tree.set_scroll_offset_current_by_key("run-log-scroll-thumb-v-holder", 0.0, thumb_y);
            if (bar_op - prev_bar).abs() > 1e-4 {
                tree.set_node_transform_by_key(
                    "run-log-scroll-bar-v",
                    NodeTransform {
                        opacity: bar_op,
                        ..NodeTransform::default()
                    },
                );
                prev_bar = bar_op;
            }

            {
                let mut scene = FrameScene::default();
                scene.clipped_tree(
                    &mut comp_cached,
                    &mut interaction,
                    ClippedTree::Cached {
                        tree: &mut tree,
                        alpha,
                    },
                );
                let mut encoder = ctx_cached
                    .device()
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
                scene
                    .draw(SceneTarget {
                        device: ctx_cached.device(),
                        queue: ctx_cached.queue(),
                        compositor: &mut comp_cached,
                        textures: &mut textures_cached,
                        encoder: &mut encoder,
                        output: &ctx_cached.render_target().view,
                        clear_color: wgpu::Color::BLACK,
                        time: idx as f64 * 0.016,
                        texture: None,
                        texture_id: None,
                        cursor: None,
                    })
                    .expect("draw cached");
                ctx_cached.queue().submit(std::iter::once(encoder.finish()));
                release_frame_targets(&mut comp_cached, &mut textures_cached);
            }

            {
                let mut scene = FrameScene::default();
                scene.clipped_tree(
                    &mut comp_ref,
                    &mut interaction,
                    ClippedTree::Uncached { tree: &tree, alpha },
                );
                let mut encoder = ctx_ref
                    .device()
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
                scene
                    .draw(SceneTarget {
                        device: ctx_ref.device(),
                        queue: ctx_ref.queue(),
                        compositor: &mut comp_ref,
                        textures: &mut textures_ref,
                        encoder: &mut encoder,
                        output: &ctx_ref.render_target().view,
                        clear_color: wgpu::Color::BLACK,
                        time: idx as f64 * 0.016,
                        texture: None,
                        texture_id: None,
                        cursor: None,
                    })
                    .expect("draw ref");
                ctx_ref.queue().submit(std::iter::once(encoder.finish()));
                release_frame_targets(&mut comp_ref, &mut textures_ref);
            }

            let px_cached = ctx_cached.read_pixels().expect("read cached");
            let px_ref = ctx_ref.read_pixels().expect("read ref");
            let mut diff_pixels = 0usize;
            let mut max_diff = 0u8;
            for i in (0..px_cached.len()).step_by(4) {
                let d = px_cached[i]
                    .abs_diff(px_ref[i])
                    .max(px_cached[i + 1].abs_diff(px_ref[i + 1]))
                    .max(px_cached[i + 2].abs_diff(px_ref[i + 2]));
                if d > 8 {
                    diff_pixels += 1;
                    max_diff = max_diff.max(d);
                }
            }
            assert_eq!(
                diff_pixels, 0,
                "step {label}: cached nested scroll diverged from uncached reference ({diff_pixels} pixels, max_diff={max_diff})"
            );
        }
    }

    /// Verifies that marking a nested scrollbar overlay with
    /// `exclude_from_scroll_cache(true)` keeps the outer cached scroll
    /// container valid and quiescent across inner scroll, thumb motion, and
    /// bar fade ticks while preserving pixel parity with uncached rendering —
    /// including when the overlay scrollbar (`z_index = 10.0`) paints directly
    /// over the inner scroll container's right edge.
    #[test]
    #[cfg(all(feature = "text", feature = "default-fonts"))]
    fn nested_cached_scroll_excluded_scrollbar_preserves_outer_cache_and_pixel_parity() {
        use crate::api::{Overflow, Position, Radius, Space};
        use crate::backend::headless::{HeadlessConfig, HeadlessContext};
        use crate::layout::NodeTransform;

        let logical_w = 560u32;
        let logical_h = 340u32;
        let scale = 2.0_f32;
        let phys_w = (logical_w as f32 * scale) as u32;
        let phys_h = (logical_h as f32 * scale) as u32;

        let mut ctx_cached = pollster::block_on(HeadlessContext::new(
            HeadlessConfig::new(phys_w, phys_h)
                .software()
                .scale_factor(scale)
                .with_text()
                .bundled_fonts_only(),
        ))
        .expect("headless cached");
        let ctx_ref = pollster::block_on(HeadlessContext::new(
            HeadlessConfig::new(phys_w, phys_h)
                .software()
                .scale_factor(scale)
                .with_text()
                .bundled_fonts_only(),
        ))
        .expect("headless ref");

        let mut comp_cached = Compositor::builder()
            .size(phys_w, phys_h)
            .scale(scale)
            .with_text()
            .bundled_fonts_only()
            .build(
                ctx_cached.device_arc(),
                ctx_cached.queue_arc(),
                ctx_cached.format(),
            )
            .expect("comp cached");
        let mut comp_ref = Compositor::builder()
            .size(phys_w, phys_h)
            .scale(scale)
            .with_text()
            .bundled_fonts_only()
            .build(ctx_ref.device_arc(), ctx_ref.queue_arc(), ctx_ref.format())
            .expect("comp ref");
        let mut textures_cached = TextureManager::new(ctx_cached.device());
        let mut textures_ref = TextureManager::new(ctx_ref.device());

        let lines: Vec<View> = (0..60)
            .map(|i| {
                View::new()
                    .key(format!("ex-log-line-{i}"))
                    .style(
                        Style::new()
                            .width_percent(100.0)
                            .height(22.0)
                            .padding_left(Space::Px(8.0))
                            .flex_shrink(0.0)
                            .background(if i % 2 == 0 {
                                Color::srgb(0.08, 0.09, 0.12)
                            } else {
                                Color::srgb(0.11, 0.12, 0.16)
                            }),
                    )
                    .text(format!("2026-12-16 line {i:03} build output"))
                    .font_size(12.0)
                    .line_height(18.0)
                    .text_color(Color::srgb(0.9, 0.92, 0.96))
            })
            .collect();

        let inner_viewport = View::new()
            .key("inner-vp")
            .style(
                Style::new()
                    .width_percent(100.0)
                    .flex_grow(1.0)
                    .flex_shrink(1.0)
                    .flex_basis(0.0)
                    .min_height(0.0)
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true)
                    .position(Position::Relative),
            )
            .child(
                View::new()
                    .key("inner-content")
                    .style(Style::new().column().width_percent(100.0).flex_shrink(0.0))
                    .children(lines),
            );

        // Overlay scrollbar (sits directly over `inner-vp`'s right edge at z=10).
        let inner_bar = View::new()
            .key("inner-bar-v")
            .style(
                Style::new()
                    .position(Position::Absolute)
                    .right(2.0)
                    .top(0.0)
                    .width(8.0)
                    .height(160.0)
                    .z_index(10.0),
            )
            .child(
                View::new()
                    .key("inner-thumb-v")
                    .style(
                        Style::new()
                            .position(Position::Absolute)
                            .left(0.0)
                            .top(4.0)
                            .width(8.0)
                            .height(36.0),
                    )
                    .child(
                        View::new().key("inner-thumb-vis").style(
                            Style::new()
                                .width_percent(100.0)
                                .height_percent(100.0)
                                .background(Color::srgb(0.85, 0.9, 1.0))
                                .corner_radius(Radius::Px(4.0)),
                        ),
                    ),
            );

        let inner_bars = View::new()
            .key("inner-bars")
            .style(
                Style::new()
                    .position(Position::Absolute)
                    .top(0.0)
                    .left(0.0)
                    .right(0.0)
                    .bottom(0.0)
                    .exclude_from_scroll_cache(true),
            )
            .child(inner_bar);

        let inner_wrap = View::new()
            .key("inner-wrap")
            .style(
                Style::new()
                    .column()
                    .width_percent(100.0)
                    .height(160.0)
                    .flex_shrink(0.0)
                    .overflow(Overflow::Hidden)
                    .position(Position::Relative)
                    .background(Color::srgb(0.06, 0.07, 0.09))
                    .border(1.0, Color::srgb(0.25, 0.28, 0.34))
                    .corner_radius(Radius::Px(6.0)),
            )
            .children(vec![inner_viewport, inner_bars]);

        let outer_viewport = View::new()
            .key("outer-vp")
            .style(
                Style::new()
                    .width_percent(100.0)
                    .flex_grow(1.0)
                    .flex_shrink(1.0)
                    .flex_basis(0.0)
                    .min_height(0.0)
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true)
                    .position(Position::Relative),
            )
            .child(
                View::new()
                    .key("outer-body")
                    .style(
                        Style::new()
                            .column()
                            .width_percent(100.0)
                            .padding(Space::Px(12.0))
                            .gap(Space::Px(12.0))
                            .flex_shrink(0.0),
                    )
                    .children(vec![
                        View::new()
                            .key("outer-top")
                            .style(
                                Style::new()
                                    .width_percent(100.0)
                                    .height(120.0)
                                    .flex_shrink(0.0)
                                    .background(Color::srgb(0.14, 0.15, 0.19)),
                            )
                            .text("Outer Header Card")
                            .font_size(14.0)
                            .line_height(20.0)
                            .text_color(Color::WHITE),
                        inner_wrap,
                        View::new()
                            .key("outer-bottom")
                            .style(
                                Style::new()
                                    .width_percent(100.0)
                                    .height(400.0)
                                    .flex_shrink(0.0)
                                    .background(Color::srgb(0.12, 0.13, 0.17)),
                            )
                            .text("Outer Footer Card")
                            .font_size(14.0)
                            .line_height(20.0)
                            .text_color(Color::WHITE),
                    ]),
            );

        let root = View::new()
            .key("root")
            .style(
                Style::new()
                    .column()
                    .width_percent(100.0)
                    .height_percent(100.0)
                    .background(Color::srgb(0.09, 0.09, 0.11))
                    .overflow(Overflow::Hidden),
            )
            .children(vec![
                View::new().key("app-header").style(
                    Style::new()
                        .width_percent(100.0)
                        .height(40.0)
                        .flex_shrink(0.0)
                        .background(Color::srgb(0.15, 0.16, 0.2)),
                ),
                outer_viewport,
            ]);

        let mut tree = ViewTree::new(root).expect("tree");
        ctx_cached
            .layout_view_tree(&mut tree, logical_w as f32, logical_h as f32, 0.0)
            .expect("layout");
        tree.set_scale_factor(scale);
        let mut interaction = InteractionContext::new();

        // Step 0 seeds both caches; steps 1..=3 scroll `inner-vp` within its
        // overscan while moving `inner-thumb-v` and fading `inner-bar-v` — `outer-vp`
        // MUST stay cached and quiescent on steps 1..=3! Steps 4..=5 scroll `outer-vp`
        // to clip `inner-bars` at the top viewport edge.
        let steps: &[(&str, f32, f32, f32, bool)] = &[
            ("seed", -60.0, 0.0, 1.0, false),
            ("inner_scroll_1_fade", -60.0, -25.0, 0.8, true),
            ("inner_scroll_2_fade", -60.0, -50.0, 0.5, true),
            ("inner_scroll_3_fade", -60.0, -75.0, 1.0, true),
            ("outer_scroll_top_clip", -180.0, -75.0, 0.7, true),
            ("outer_scroll_return", -60.0, -40.0, 0.4, true),
        ];

        for (idx, &(label, outer_y, inner_y, bar_op, expect_outer_cached)) in
            steps.iter().enumerate()
        {
            tree.tick_scroll_offsets();
            tree.set_scroll_offset_by_key("outer-vp", 0.0, outer_y);
            tree.set_scroll_offset_by_key("inner-vp", 0.0, inner_y);
            let thumb_y = ((-inner_y) / 1160.0).clamp(0.0, 1.0) * 116.0;
            tree.set_scroll_offset_by_key("inner-thumb-v", 0.0, thumb_y);
            tree.set_node_transform_by_key(
                "inner-bar-v",
                NodeTransform {
                    opacity: bar_op,
                    ..NodeTransform::default()
                },
            );

            if expect_outer_cached {
                let valid = comp_cached.valid_content_layer_keys_for_frame(
                    &tree,
                    1.0,
                    tree.rebuild_counter(),
                );
                let quiescence = tree.content_cache_quiescence(&interaction);
                assert!(
                    valid.contains("outer-vp"),
                    "step {label}: outer-vp should remain valid in ContentLayerCache"
                );
                assert!(
                    tree.is_scroll_container_quiescent("outer-vp", &quiescence, &interaction),
                    "step {label}: outer-vp should remain quiescent across inner scrollbar updates"
                );
            }

            {
                let mut scene = FrameScene::default();
                scene.clipped_tree(
                    &mut comp_cached,
                    &mut interaction,
                    ClippedTree::Cached {
                        tree: &mut tree,
                        alpha: 1.0,
                    },
                );
                let mut encoder = ctx_cached
                    .device()
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
                scene
                    .draw(SceneTarget {
                        device: ctx_cached.device(),
                        queue: ctx_cached.queue(),
                        compositor: &mut comp_cached,
                        textures: &mut textures_cached,
                        encoder: &mut encoder,
                        output: &ctx_cached.render_target().view,
                        clear_color: wgpu::Color::BLACK,
                        time: idx as f64 * 0.016,
                        texture: None,
                        texture_id: None,
                        cursor: None,
                    })
                    .expect("draw cached");
                ctx_cached.queue().submit(std::iter::once(encoder.finish()));
                release_frame_targets(&mut comp_cached, &mut textures_cached);
            }

            {
                let mut scene = FrameScene::default();
                scene.clipped_tree(
                    &mut comp_ref,
                    &mut interaction,
                    ClippedTree::Uncached {
                        tree: &tree,
                        alpha: 1.0,
                    },
                );
                let mut encoder = ctx_ref
                    .device()
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
                scene
                    .draw(SceneTarget {
                        device: ctx_ref.device(),
                        queue: ctx_ref.queue(),
                        compositor: &mut comp_ref,
                        textures: &mut textures_ref,
                        encoder: &mut encoder,
                        output: &ctx_ref.render_target().view,
                        clear_color: wgpu::Color::BLACK,
                        time: idx as f64 * 0.016,
                        texture: None,
                        texture_id: None,
                        cursor: None,
                    })
                    .expect("draw ref");
                ctx_ref.queue().submit(std::iter::once(encoder.finish()));
                release_frame_targets(&mut comp_ref, &mut textures_ref);
            }

            let px_cached = ctx_cached.read_pixels().expect("read cached");
            let px_ref = ctx_ref.read_pixels().expect("read ref");
            let mut diff_pixels = 0usize;
            let mut max_diff = 0u8;
            let mut min_dx = u32::MAX;
            let mut min_dy = u32::MAX;
            let mut max_dx = 0u32;
            let mut max_dy = 0u32;
            let mut sample = None;
            for y in 0..phys_h {
                for x in 0..phys_w {
                    let i = ((y * phys_w + x) * 4) as usize;
                    let d = px_cached[i]
                        .abs_diff(px_ref[i])
                        .max(px_cached[i + 1].abs_diff(px_ref[i + 1]))
                        .max(px_cached[i + 2].abs_diff(px_ref[i + 2]));
                    if d > 8 {
                        diff_pixels += 1;
                        max_diff = max_diff.max(d);
                        min_dx = min_dx.min(x);
                        min_dy = min_dy.min(y);
                        max_dx = max_dx.max(x);
                        max_dy = max_dy.max(y);
                        if sample.is_none() {
                            sample = Some((
                                x,
                                y,
                                [px_cached[i], px_cached[i + 1], px_cached[i + 2]],
                                [px_ref[i], px_ref[i + 1], px_ref[i + 2]],
                            ));
                        }
                    }
                }
            }
            assert_eq!(
                diff_pixels, 0,
                "step {label}: cached nested scroll with excluded scrollbar diverged from uncached ({diff_pixels} pixels, max_diff={max_diff}, bbox=({min_dx}..={max_dx}, {min_dy}..={max_dy}), sample={sample:?})"
            );
        }
    }

    #[cfg(feature = "text")]
    #[test]
    fn flat_frame_verbs_assign_monotone_call_orders() {
        let mut comp = Compositor::create_empty(400, 300, 1.0);
        let mut interaction = InteractionContext::new();

        let make_tree = |label: &str| {
            let mut tree = ViewTree::new(
                View::new()
                    .style(Style::new().size(100.0, 40.0).background(Color::RED))
                    .text(label),
            )
            .expect("tree");
            tree.compute_layout(400.0, 300.0).expect("layout");
            tree
        };
        let tree_a = make_tree("A");
        let tree_b = make_tree("B");
        let bg = [solid_quad(0.0, 0.0, 400.0, 300.0, 0.0)];
        let scrim = [solid_quad(0.0, 0.0, 400.0, 300.0, 0.0)];

        // Leading borrowed quads promote under order 0 before tree_a (1), scrim (2), tree_b (3).
        let mut scene = FrameScene::default();
        scene.quads(&bg);
        scene.add_tree(
            &mut comp,
            &mut interaction,
            ClippedTree::Uncached {
                tree: &tree_a,
                alpha: 1.0,
            },
            false,
        );
        scene.quads(&scrim);
        scene.add_tree(
            &mut comp,
            &mut interaction,
            ClippedTree::Uncached {
                tree: &tree_b,
                alpha: 1.0,
            },
            false,
        );

        let flat_orders: Vec<u32> = scene
            .accumulated
            .as_ref()
            .expect("accumulated")
            .iter()
            .map(|(_, order)| *order)
            .collect();
        assert_eq!(flat_orders, vec![0, 2]);

        let tree_orders: Vec<u32> = scene
            .clipped
            .as_ref()
            .expect("clipped")
            .groups
            .iter()
            .map(|g| g.call_order)
            .collect();
        assert_eq!(tree_orders, vec![1, 3]);

        let text_orders: Vec<u32> = comp
            .state
            .text
            .queued_text
            .iter()
            .map(|t| t.call_order)
            .collect();
        assert_eq!(text_orders, vec![1, 3]);
    }
}

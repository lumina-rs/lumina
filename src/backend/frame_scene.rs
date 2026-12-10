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
    /// Quads from trees and the quads around them, z-sorted when drawn.
    /// `None` until the first tree, or quads after one, arrive.
    accumulated: Option<Vec<Quad>>,
    /// Trees whose transform draws them as one image, rendered when the frame
    /// draws — each with how many flat quads came before it, so its image
    /// keeps its call order among equal-z content.
    transformed_trees: Vec<(usize, TransformedTree)>,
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
    /// No content-cache bypass was active when the scene was generated, so
    /// content layers rendered this frame hold settled values and may be
    /// reused. False wherever it is not computed, so no path can validate an
    /// in-motion snapshot.
    content_quiescent: bool,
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
    /// accumulated scene.
    pub(crate) fn quads(&mut self, quads: &'r [Quad]) {
        match &mut self.accumulated {
            Some(accumulated) => accumulated.extend_from_slice(quads),
            None => self.quads = Some(quads),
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
        queue_text(compositor, text, None);
        self.extend(quads);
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

    /// Adds a laid-out tree to the flat scene: its content, then its screen
    /// transition, shared-element morphs and overlays above it — or, when its
    /// transform draws it as one image and the image fits the frame's budget,
    /// that image. With `animated`, content carries the hover, press and focus
    /// styles of `interaction`.
    pub(crate) fn add_tree(
        &mut self,
        compositor: &mut Compositor,
        interaction: &InteractionContext,
        tree: &ViewTree,
        animated: bool,
    ) {
        self.note_platform_state(tree, interaction);

        if tree.needs_rtt() {
            let (width, height) = physical_extent(
                tree.cached_bounds().unwrap_or_default(),
                compositor.scale_factor(),
            );
            let texels = u64::from(width) * u64::from(height);
            let fits_device = width.max(height) <= compositor.max_texture_side();
            if !fits_device || self.image_texels + texels > compositor.transformed_tree_budget() {
                compositor.note_degraded(Degraded::TransformedTree, 1);
            } else {
                self.add_tree_image(compositor, interaction, tree, animated, texels);
                return;
            }
        }

        let scene = tree.flat_scene(animated.then_some(interaction));
        note_scene_drops(compositor, scene.drops);
        queue_text(compositor, scene.text, None);
        self.extend(scene.quads);

        let viewport = compositor.logical_size();

        // The non-clipped path orders everything by z, so the per-screen and
        // per-overlay z bands are all it takes to stack these correctly.
        if let Some(transition) = tree.screen_transition() {
            let (quads, text) = crate::layout::collect_screen_transition_render_data(
                transition,
                interaction,
                viewport,
                animated,
            );
            queue_text(compositor, text, None);
            self.extend(quads);
        }
        if let Some(shared) = tree.shared_transition() {
            let (quads, text) = crate::layout::collect_shared_element_render_data(shared);
            queue_text(compositor, text, None);
            self.extend(quads);
        }

        let poses = crate::layout::overlay_poses(tree, viewport, OVERLAY_Z_STEP);
        for (index, (overlay, pose)) in tree.overlays().zip(poses).enumerate() {
            if !draws(&pose) {
                continue;
            }
            self.extend(overlay_backdrop(overlay, index, &pose, viewport));
            let scene = overlay.tree.flat_scene(animated.then_some(interaction));
            note_scene_drops(compositor, scene.drops);
            self.extend(scene.quads.into_iter().map(|mut quad| {
                pose.apply_quad(&mut quad);
                quad
            }));
            queue_text(
                compositor,
                posed_text(scene.text, &pose),
                Some(&overlay.key),
            );
            self.note_overlay_cursor(&overlay.tree, interaction);
        }
    }

    /// Adds `tree` as one image of `texels` texels, rendered when the frame
    /// draws. The image is the tree's content alone.
    fn add_tree_image(
        &mut self,
        compositor: &mut Compositor,
        interaction: &InteractionContext,
        tree: &ViewTree,
        animated: bool,
        texels: u64,
    ) {
        self.image_texels += texels;
        let transformed = TransformedTree::capture(tree, animated.then_some(interaction));
        self.transformed_trees.push((self.flat_len(), transformed));
        let overlay_draws =
            crate::layout::overlay_poses(tree, compositor.logical_size(), OVERLAY_Z_STEP)
                .iter()
                .any(draws);
        if tree.screen_transition().is_some() || tree.shared_transition().is_some() || overlay_draws
        {
            compositor.note_dropped(Dropped::TransformedTreeOverlays, 1);
        }
    }

    /// Makes a laid-out tree the frame's clipped content: its clipped groups,
    /// then its screen transition's screens, shared-element morphs and
    /// overlays as groups the compositor draws in phases above it.
    pub(crate) fn clipped_tree(
        &mut self,
        compositor: &mut Compositor,
        interaction: &mut InteractionContext,
        source: ClippedTree<'_>,
    ) {
        let viewport = compositor.logical_size();

        // Overlays are walked like their tree, and only those that draw this
        // frame: a cached walk warms fragments that exit ghosts later freeze.
        let (tree, scene, poses, overlay_scenes, content_quiescent) = match source {
            ClippedTree::Cached { tree, alpha } => {
                let quiescent = !tree.should_bypass_content_caches(interaction);
                let cached_keys = if quiescent {
                    compositor.valid_content_layer_keys_for_frame(
                        tree,
                        alpha,
                        tree.rebuild_counter(),
                    )
                } else {
                    std::collections::HashSet::new()
                };
                let scene =
                    tree.generate_clipped_scene_with_cache(interaction, alpha, &cached_keys);
                // The scene reflects any interaction flip; acknowledging the
                // edge lets steady frames serve the content caches again.
                interaction.clear_state_changed();
                let poses = crate::layout::overlay_poses(tree, viewport, OVERLAY_Z_STEP);
                let overlay_scenes: Vec<_> = tree
                    .overlays_mut()
                    .zip(&poses)
                    .map(|(overlay, pose)| {
                        draws(pose).then(|| {
                            overlay
                                .tree
                                .generate_clipped_scene_for_overlay(interaction, 1.0)
                        })
                    })
                    .collect();
                (&*tree, scene, poses, overlay_scenes, quiescent)
            }
            ClippedTree::Uncached { tree, alpha } => {
                let scene = tree.generate_clipped_scene_uncached(interaction, alpha);
                let poses = crate::layout::overlay_poses(tree, viewport, OVERLAY_Z_STEP);
                let overlay_scenes: Vec<_> = tree
                    .overlays()
                    .zip(&poses)
                    .map(|(overlay, pose)| {
                        draws(pose).then(|| {
                            overlay
                                .tree
                                .generate_clipped_scene_uncached(interaction, 1.0)
                        })
                    })
                    .collect();
                (tree, scene, poses, overlay_scenes, false)
            }
        };

        self.note_platform_state(tree, interaction);
        note_scene_drops(compositor, scene.drops);
        queue_text(compositor, scene.text, None);
        let mut clipped = ClippedScene {
            groups: scene.quad_groups,
            scroll_containers: scene.scroll_containers,
            screen_composites: Vec::new(),
            rebuild_counter: scene.rebuild_counter,
            content_quiescent,
        };

        // Each screen renders into a target of its own and composites
        // between the main content and the overlays: two-screen occlusion
        // without a depth buffer, and an isolated layer per screen.
        if let Some(transition) = tree.screen_transition() {
            for layer in
                crate::layout::collect_screen_transition_layers(transition, interaction, viewport)
            {
                let bounds = [
                    layer.bounds.x,
                    layer.bounds.y,
                    layer.bounds.width,
                    layer.bounds.height,
                ];
                clipped.screen_composites.push(ScreenComposite {
                    layer: layer.layer,
                    content_key: (transition.id(), transition.content_generation()),
                    cacheable: layer.content_is_static,
                    bounds,
                    dest_rect: layer.transform.apply_rect(bounds),
                    opacity: layer.transform.opacity,
                    clip_rect: layer.clip_rect,
                });
                clipped.groups.extend(layer.groups);
                queue_text(compositor, layer.text, None);
            }
        }

        // One group per flying hero, clipped to its interpolated rounded
        // rect; the compositor draws them between the screens and overlays.
        if let Some(shared) = tree.shared_transition() {
            let (groups, text) = crate::layout::collect_shared_element_clipped(shared);
            clipped.groups.extend(groups);
            queue_text(compositor, text, None);
        }

        // Every overlay group carries its overlay's index, so the compositor
        // draws each overlay's quads and text in a phase of its own: an
        // overlay's background occludes the text below it.
        let overlays = tree.overlays().zip(poses).zip(overlay_scenes);
        for (index, ((overlay, pose), scene)) in overlays.enumerate() {
            let Some(scene) = scene else { continue };
            note_scene_drops(compositor, scene.drops);
            if let Some(backdrop) = overlay_backdrop(overlay, index, &pose, viewport) {
                clipped.groups.push(ClippedQuadGroup {
                    quads: vec![backdrop],
                    overlay_index: Some(index),
                    ..ClippedQuadGroup::default()
                });
            }
            for mut group in scene.quad_groups {
                pose.apply_group(&mut group);
                group.overlay_index = Some(index);
                clipped.groups.push(group);
            }
            queue_text(
                compositor,
                posed_text(scene.text, &pose),
                Some(&overlay.key),
            );
            self.note_overlay_cursor(&overlay.tree, interaction);
        }

        self.clipped = Some(clipped);
    }

    /// Adds quads to the accumulated scene. A quads-only frame's borrowed
    /// quads seed it first, keeping their place ahead of later content.
    pub(crate) fn extend(&mut self, quads: impl IntoIterator<Item = Quad>) {
        self.accumulated_mut().extend(quads);
    }

    /// The cursor the frame's hovered views ask for, if any tree was added.
    pub(crate) fn cursor(&self) -> Option<CursorStyle> {
        self.cursor
    }

    /// The focused view's text input, when it wants IME.
    pub(crate) fn take_ime(&mut self) -> Option<FocusedIme> {
        self.ime.take()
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

        for (inserted, (quads_before, tree)) in std::mem::take(&mut self.transformed_trees)
            .into_iter()
            .enumerate()
        {
            let quad = compositor
                .transformed_tree_quad(device, queue, encoder, textures, &tree, time, cursor)?;
            let accumulated = self.accumulated_mut();
            let index = (quads_before + inserted).min(accumulated.len());
            accumulated.insert(index, quad);
        }

        if let Some(mut clipped) = self.clipped {
            // Overlay-layer quads among the flat ones still draw above
            // everything: the compositor lifts them into a phase of their own.
            let flat = match self.accumulated {
                Some(accumulated) => accumulated,
                None => self.quads.map(<[Quad]>::to_vec).unwrap_or_default(),
            };
            clipped.groups.extend(ClippedQuadGroup::unclipped(flat));
            #[cfg(feature = "profiler")]
            let render_start = record_prepare(compositor, prepare_start);

            let clear = crate::api::Color::linear(
                clear_color.r as f32,
                clear_color.g as f32,
                clear_color.b as f32,
                clear_color.a as f32,
            );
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
                    for quad in extra_quads {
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

        let quads = match self.accumulated {
            Some(mut accumulated) => {
                // Stable, so equal z keeps the order content was added in.
                accumulated.sort_by(|a, b| {
                    a.position[2]
                        .partial_cmp(&b.position[2])
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                Cow::Owned(accumulated)
            }
            None => Cow::Borrowed(self.quads.unwrap_or_default()),
        };
        let quads = cull_occluded(compositor, quads);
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

    /// How many flat quads the frame holds so far.
    fn flat_len(&self) -> usize {
        self.accumulated
            .as_ref()
            .map_or_else(|| self.quads.map_or(0, <[Quad]>::len), Vec::len)
    }

    /// The owned accumulation, promoting a quads-only frame's borrowed slice
    /// into it first.
    fn accumulated_mut(&mut self) -> &mut Vec<Quad> {
        let quads = &mut self.quads;
        self.accumulated
            .get_or_insert_with(|| quads.take().map(<[Quad]>::to_vec).unwrap_or_default())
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
    compositor.note_dropped(Dropped::FlatPathFilter, drops.flat_filters);
}

/// Queues a scene's text for rasterization — or, without the `text` feature,
/// skips it with a one-time debug line: scenes generate text regardless of
/// features, only the glyph pipeline is missing.
/// Queues one tree's text; `layer` is the overlay layer the tree is (`None`
/// for the main tree), which files an edited text for the accessibility tree.
#[cfg_attr(not(feature = "text"), allow(unused_variables))]
fn queue_text(compositor: &mut Compositor, text: Vec<PositionedText>, layer: Option<&str>) {
    #[cfg(feature = "text")]
    compositor.queue_layer_text(text, layer);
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
        color.a *= pose.opacity;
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

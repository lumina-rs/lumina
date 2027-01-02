//! Clipped-path text accumulation and per-phase glyph drawing.

use crate::compositor::Compositor;
use crate::compositor::clip_planning::*;
#[cfg(feature = "text")]
use crate::compositor::compositor::GlyphSource;
use crate::compositor::error::CompositorError;
#[cfg(feature = "text")]
use crate::compositor::layer_overlay::{OverlayPhases, is_layer_overlay_text};
#[cfg(feature = "text")]
use crate::compositor::resources::CompositorResources;

impl Compositor {
    /// Builds the frame's [`ClippedTextPlan`]: partitions the queued text
    /// between the render phases (main, screen-transition layers, overlays,
    /// scroll containers, filter layers) and the z-bands within each, then
    /// accumulates every phase's glyph instances into the shared text
    /// buffers and uploads each buffer once — multiple `queue.write_buffer`
    /// calls to the same offset before submit would clobber each other, so
    /// every phase draws sub-ranges of this single upload.
    ///
    /// Filtered text is routed into its layer's entry in `group_ranges`
    /// (extending the layer's cache key so a text edit re-blurs) rather than
    /// into the plan's phases.
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn accumulate_clipped_text(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scale: f32,
        num_screen_layers: usize,
        has_shared_phase: bool,
        overlays: OverlayPhases,
        phase_cuts: &PhaseCuts,
        direct_scroll_keys: &std::collections::HashSet<String>,
        scroll_containers: &[crate::layout::ScrollContainerInfo],
        group_ranges: &mut [ClippedGroupRange],
        scroll_fidelity: &mut std::collections::HashMap<String, crate::compositor::FidelityReport>,
    ) -> Result<ClippedTextPlan, CompositorError> {
        // Overlay and screen-transition counts were computed from group
        // metadata before quad conversion (the z-band cut computation needs
        // them), with the same emptiness rule the range-building loop uses —
        // so they match group_ranges exactly. Screen transitions composite
        // two whole screens in a band between the main content and the
        // overlays, each screen in its own phase so the on-top screen
        // occludes the beneath screen's text.
        let max_side = self.max_texture_side();
        // Take all queued text for partitioning between phases
        let all_text = std::mem::take(&mut self.state.text.queued_text);

        // Carve out filtered text first: glyphs inside a `filter` subtree are drawn
        // into that layer's RTT by the filter dispatch arm (so they blur *with* the
        // layer's quads), never in the normal phases below. Vibrant text samples the
        // live backdrop and is not blurred yet, so it stays in the normal flow and
        // renders unfiltered (as before) rather than vanishing.
        let (filtered_text, all_text): (Vec<_>, Vec<_>) = all_text
            .into_iter()
            .partition(|t| t.filter_layer.is_some() && t.vibrant.is_none());
        let unfiltered_vibrant = all_text.iter().filter(|t| t.filter_layer.is_some()).count();
        if unfiltered_vibrant > 0 {
            tracing::debug!(
                "vibrant text inside a layer filter is not blurred yet (it samples \
                 the live backdrop); rendering it unfiltered"
            );
            self.state.fidelity.note_dropped(
                crate::compositor::Dropped::VibrantTextFilter,
                unfiltered_vibrant,
            );
            for t in all_text.iter().filter(|t| t.filter_layer.is_some()) {
                if let Some(ref key) = t.scroll_container_key {
                    scroll_fidelity
                        .entry(key.as_ref().to_owned())
                        .or_default()
                        .note_dropped(crate::compositor::Dropped::VibrantTextFilter, 1);
                }
            }
        }

        // Isolated-layer text carves out the same way and for the same reason:
        // a morph fragment's glyphs must flatten *with* their layer's quads so
        // the pair's weighted sum sees one finished image per endpoint. Left in
        // normal flow they would composite source-over above the sum and bring
        // the cross-fade sag back with them.
        let (isolated_text, all_text): (Vec<_>, Vec<_>) =
            all_text.into_iter().partition(is_isolation_carved_text);
        if all_text.iter().any(|t| t.isolated_layer.is_some()) {
            tracing::debug!(
                "vibrant text inside an isolated layer cannot flatten with it (it \
                 samples the live backdrop); compositing it above the sum"
            );
        }

        // Overlay-layer text renders in the layer-overlay phase, above every
        // other, whatever its z.
        let (mut layer_overlay_text, all_text): (Vec<_>, Vec<_>) =
            all_text.into_iter().partition(is_layer_overlay_text);

        // Main-phase text first — the shared predicate keeps this partition
        // and the z-band cut computation in exact agreement about which text
        // the main phase owns. Everything else cascades into the special
        // phases below.
        let (main_text, special_text): (Vec<_>, Vec<_>) = all_text
            .into_iter()
            .partition(|t| is_main_phase_text(t, has_shared_phase));

        let (below_overlay, overlay_text): (Vec<_>, Vec<_>) = special_text
            .into_iter()
            .partition(|t| t.overlay_index.is_none());

        // Below-overlay specials are screen-transition text, shared-element
        // text, or scroll-container text. The screen tag and the shared band
        // are carved first: a scroll-keyed item belonging to a screen or a
        // morph left the scroll flow with it, matching the group routing.
        let (screen_text, below_screen): (Vec<_>, Vec<_>) = if num_screen_layers > 0 {
            below_overlay
                .into_iter()
                .partition(crate::compositor::clip_planning::is_screen_transition_text)
        } else {
            (Vec::new(), below_overlay)
        };
        let (shared_text, scroll_text): (Vec<_>, Vec<_>) = if has_shared_phase {
            below_screen.into_iter().partition(|t| {
                crate::compositor::clip_planning::in_shared_element_band(t.z_index, true)
            })
        } else {
            (Vec::new(), below_screen)
        };

        // Partitions one phase's text into its z-bands: band k renders
        // between that phase's quad bands k and k+1. One band (everything in
        // band 0) when the phase has no cuts — the unbanded structure.
        let band_partition = |items: Vec<crate::compositor::state::QueuedText>,
                              cuts: &[crate::compositor::z_band::ZOrder]|
         -> Vec<Vec<crate::compositor::state::QueuedText>> {
            let mut bands: Vec<Vec<_>> = (0..=cuts.len()).map(|_| Vec::new()).collect();
            for t in items {
                // band_of returns at most cuts.len(), the last band's index.
                let band = crate::compositor::z_band::band_of(
                    cuts,
                    crate::compositor::z_band::ZOrder::new(t.z_index, t.call_order),
                ) as usize;
                if let Some(bucket) = bands.get_mut(band) {
                    bucket.push(t);
                }
            }
            bands
        };
        let main_text_bands = band_partition(main_text, &phase_cuts.main);

        // =====================================================================
        // PREPARE: Accumulate ALL text instances across all phases into one
        // buffer, tracking per-phase clip groups for later draw calls.
        // This mirrors the non-clipped path's accumulate_text_instances pattern.
        // =====================================================================

        // Phases, in render order: main, screen layers, shared elements,
        // overlays — each indexed [phase][z_band] (band count varies per
        // phase).
        let num_phases = 1 + num_screen_layers + usize::from(has_shared_phase) + overlays.count();
        let mut phase_bands: Vec<Vec<BandText>> = Vec::with_capacity(num_phases);

        self.state.text.begin_frame();

        // Accumulates one band's text, in z order, into the shared instance
        // buffers, returning the runs that draw it.
        let accumulate_phase =
            |items: &[crate::compositor::state::QueuedText],
             state: &mut crate::compositor::state::CompositorState,
             resources: &mut crate::compositor::resources::CompositorResources,
             queue: &wgpu::Queue,
             scale: f32|
             -> Result<BandText, CompositorError> {
                #[cfg(feature = "text-sdf")]
                let sdf_ready = resources.has_sdf_text_support();
                // The lanes draw in passes of their own, so the runs, not the
                // pipelines, must carry the band's paint order: by z, and in
                // queue order at equal z, as the flat path sorts.
                let mut in_z_order: Vec<&crate::compositor::state::QueuedText> =
                    items.iter().collect();
                in_z_order.sort_by(|a, b| {
                    a.z_index
                        .total_cmp(&b.z_index)
                        .then_with(|| a.call_order.cmp(&b.call_order))
                });
                let mut band = BandText::default();

                // When a band carries multiple scalable items, shape them once
                // and generate all unique missing SDF glyphs in a single
                // frame-level batch before building instances in z-order.
                #[cfg(feature = "text-sdf")]
                let mut preshaped_sdf: std::collections::HashMap<
                    usize,
                    crate::text::TextBuffer,
                > = {
                    let scalable_indices: Vec<usize> = in_z_order
                        .iter()
                        .enumerate()
                        .filter_map(|(idx, text)| {
                            (text.vibrant.is_none() && text.draws_scalable(sdf_ready))
                                .then_some(idx)
                        })
                        .collect();
                    if scalable_indices.len() >= 2 {
                        let refs: Vec<&crate::compositor::state::QueuedText> = scalable_indices
                            .iter()
                            .map(|&idx| in_z_order[idx])
                            .collect();
                        let buffers =
                            crate::compositor::render::text_helpers::prewarm_sdf_text_batch(
                                resources, queue, &refs,
                            )?;
                        scalable_indices
                            .into_iter()
                            .zip(buffers)
                            .filter_map(|(idx, buf)| buf.map(|b| (idx, b)))
                            .collect()
                    } else {
                        std::collections::HashMap::new()
                    }
                };

                for (item_idx, text) in in_z_order.into_iter().enumerate() {
                    let phys_clip = crate::backend::buffers::physical_clip(text.clip_bounds, scale);
                    let phys_plane = text.plane_3d.map(|p| p.scaled(scale));
                    let color_before = state.text.scaled_color_text_buffer.len();
                    if let Some(config) = text.vibrant {
                        let before = state.text.scaled_vibrant_text_buffer.len();
                        crate::compositor::render::text_helpers::accumulate_vibrant_text_instances(
                            state, resources, queue, text, scale,
                        )?;
                        let added = &mut state.text.scaled_vibrant_text_buffer[before..];
                        for instance in added.iter_mut() {
                            instance.set_clip_rect(phys_clip);
                        }
                        band.push_vibrant_3d(before as u32, added.len() as u32, config, phys_plane);
                        let color = &mut state.text.scaled_color_text_buffer[color_before..];
                        for instance in color.iter_mut() {
                            instance.set_clip_rect(phys_clip);
                        }
                        band.push_glyphs_stenciled(
                            GlyphLane::Color,
                            color_before as u32,
                            color.len() as u32,
                            phys_plane,
                            text.prepared_stencil_range,
                        );
                        continue;
                    }

                    // SDF instances take their clip from the text at
                    // accumulation.
                    #[cfg(feature = "text-sdf")]
                    if text.draws_scalable(sdf_ready) {
                        let before = state.text.scaled_sdf_text_buffer.len() as u32;
                        let buf = preshaped_sdf.remove(&item_idx);
                        crate::compositor::render::text_helpers::accumulate_sdf_text_instances_with_buffer(
                            state,
                            resources,
                            queue,
                            text,
                            buf.as_ref(),
                            scale,
                        )?;
                        let after = state.text.scaled_sdf_text_buffer.len() as u32;
                        band.push_glyphs_stenciled(
                            GlyphLane::Scalable,
                            before,
                            after - before,
                            phys_plane,
                            text.prepared_stencil_range,
                        );
                        let color = &mut state.text.scaled_color_text_buffer[color_before..];
                        for instance in color.iter_mut() {
                            instance.set_clip_rect(phys_clip);
                        }
                        band.push_glyphs_stenciled(
                            GlyphLane::Color,
                            color_before as u32,
                            color.len() as u32,
                            phys_plane,
                            text.prepared_stencil_range,
                        );
                        continue;
                    }
                    let _ = item_idx;

                    let plain_before = state.text.scaled_text_buffer.len();
                    let styled_before = state.text.scaled_styled_text_buffer.len();
                    crate::compositor::render::text_helpers::accumulate_text_instances(
                        state, resources, queue, text, scale,
                    )?;
                    let plain = &mut state.text.scaled_text_buffer[plain_before..];
                    for instance in plain.iter_mut() {
                        instance.set_clip_rect(phys_clip);
                    }
                    band.push_glyphs_stenciled(
                        GlyphLane::Plain,
                        plain_before as u32,
                        plain.len() as u32,
                        phys_plane,
                        text.prepared_stencil_range,
                    );
                    let styled = &mut state.text.scaled_styled_text_buffer[styled_before..];
                    for instance in styled.iter_mut() {
                        instance.set_clip_rect(phys_clip);
                    }
                    band.push_glyphs_stenciled(
                        GlyphLane::Styled,
                        styled_before as u32,
                        styled.len() as u32,
                        phys_plane,
                        text.prepared_stencil_range,
                    );
                    let color = &mut state.text.scaled_color_text_buffer[color_before..];
                    for instance in color.iter_mut() {
                        instance.set_clip_rect(phys_clip);
                    }
                    band.push_glyphs_stenciled(
                        GlyphLane::Color,
                        color_before as u32,
                        color.len() as u32,
                        phys_plane,
                        text.prepared_stencil_range,
                    );
                }

                Ok(band)
            };

        // Phase 0: main (non-scroll) text, one entry per z-band.
        {
            let mut bands = Vec::with_capacity(main_text_bands.len());
            for band_text in &main_text_bands {
                bands.push(accumulate_phase(
                    band_text,
                    &mut self.state,
                    self.resources
                        .as_mut()
                        .ok_or(CompositorError::NotInitialized)?,
                    queue,
                    scale,
                )?);
            }
            phase_bands.push(bands);
        }

        // Accumulate scroll container text (per-key, per-band groups for RTT
        // rendering — each container is banded by its own cuts).
        let mut scroll_text_phases: Vec<(String, Vec<BandText>)> = Vec::new();
        {
            // Group scroll text by container key
            let mut by_key: std::collections::HashMap<String, Vec<_>> =
                std::collections::HashMap::new();
            for t in scroll_text {
                if let Some(ref key) = t.scroll_container_key {
                    by_key.entry(key.as_ref().to_owned()).or_default().push(t);
                }
            }
            for (key, mut items) in by_key {
                // Direct-to-scene scroll containers skip the RTT blit whose
                // destination clips overscanned content back to the viewport,
                // so clip their glyphs to `ScrollContainerInfo::clip` here.
                if direct_scroll_keys.contains(&key)
                    && let Some(sc) = scroll_containers.iter().find(|sc| sc.key == key)
                {
                    for t in &mut items {
                        t.clip_bounds = Some(super::intersect_logical_clip(t.clip_bounds, sc.clip));
                    }
                }
                let cuts = phase_cuts
                    .scroll
                    .get(&key)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let mut bands = Vec::with_capacity(cuts.len() + 1);
                let fidelity_before = self.state.fidelity;
                let (skipped_before, degraded_before) = self
                    .resources
                    .as_ref()
                    .and_then(|r| r.text.text_renderer.as_ref())
                    .map_or((0, 0), |tr| (tr.skipped_glyphs(), tr.degraded_glyphs()));
                for band_text in band_partition(items, cuts) {
                    bands.push(accumulate_phase(
                        &band_text,
                        &mut self.state,
                        self.resources
                            .as_mut()
                            .ok_or(CompositorError::NotInitialized)?,
                        queue,
                        scale,
                    )?);
                }
                let mut delta = self.state.fidelity.saturating_sub(&fidelity_before);
                if let Some(tr) = self
                    .resources
                    .as_ref()
                    .and_then(|r| r.text.text_renderer.as_ref())
                {
                    delta.note_dropped(
                        crate::compositor::Dropped::Glyph,
                        tr.skipped_glyphs().saturating_sub(skipped_before),
                    );
                    delta.note_degraded(
                        crate::compositor::Degraded::Glyph,
                        tr.degraded_glyphs().saturating_sub(degraded_before),
                    );
                }
                if !delta.is_empty() {
                    scroll_fidelity
                        .entry(key.clone())
                        .or_default()
                        .merge(&delta);
                }
                scroll_text_phases.push((key, bands));
            }
        }

        // Filtered text: route each filtered subtree's glyphs into its layer's RTT.
        // Like the scroll phase above, each layer's text is accumulated into the
        // shared instance buffers and tracked as its own ranges — but in that
        // layer's RTT-local space (positions shifted by the padded RTT origin), and
        // handed to the matching group so the filter dispatch arm draws it between
        // the layer's quad pass and its blur.
        {
            // Key by (filter identity, screen layer, scroll container) in a
            // BTreeMap so two transition screens or scroll containers with an
            // identically placed filtered element never collide, and glyphs
            // land in the shared atlas in deterministic order.
            type FilterLayerTextKey = (u64, Option<u8>, Option<std::sync::Arc<str>>);
            let mut by_layer: std::collections::BTreeMap<FilterLayerTextKey, Vec<_>> =
                std::collections::BTreeMap::new();
            for t in filtered_text {
                if let Some(id) = t.filter_layer {
                    let key = (id, t.screen_layer, t.scroll_container_key.clone());
                    by_layer.entry(key).or_default().push(t);
                }
            }
            for ((id, screen_layer, scroll_key), items) in by_layer {
                // Match this glyph run to all member groups of its filter
                // layer (sharing identity and owning layer target). If the
                // filtered element produced no quad group this frame, drop the
                // text rather than mis-route it — it has no layer to blur into.
                let matching_groups: Vec<usize> = group_ranges
                    .iter()
                    .enumerate()
                    .filter(|(_, gr)| {
                        gr.filter.as_ref().map(|f| f.region.identity()) == Some(id)
                            && gr.screen_layer == screen_layer
                            && gr.scroll_container_key == scroll_key
                    })
                    .map(|(gi, _)| gi)
                    .collect();
                let Some(&head_gi) = matching_groups.first() else {
                    continue;
                };
                // The layer's origin in LOGICAL px — the arm's, so glyphs land
                // where its quads do. Shifting glyph positions by -origin lands
                // them in RTT-local space; accumulation then scales by `scale` to
                // physical, matching the viewport the arm renders the RTT at.
                let Some(f) = group_ranges[head_gi].filter.as_ref() else {
                    continue;
                };
                let (origin_x, origin_y) = (f.target.origin.0 / scale, f.target.origin.1 / scale);
                let ancestor_clip = f.ancestor_clip;
                let shifted: Vec<_> = items
                    .into_iter()
                    .map(|mut t| {
                        t.position[0] -= origin_x;
                        t.position[1] -= origin_y;
                        if let Some(ref mut plane) = t.plane_3d {
                            *plane = plane.shifted_text_origin(-origin_x, -origin_y);
                        }
                        // The ancestor clip applies at the composite (filter first,
                        // ancestor clip second), exactly as it does for the layer's
                        // quads, so a run clipped by it alone renders full-bleed. A
                        // run with a clip of its own — an inner clipped container
                        // or truncated label box — keeps it inside the layer.
                        t.clip_bounds = t
                            .clip_bounds
                            .filter(|&clip| Some(clip) != ancestor_clip)
                            .map(|[x, y, w, h]| [x - origin_x, y - origin_y, w, h]);
                        t
                    })
                    .collect();
                // Extend the layer's cache key with its text so an edit re-blurs —
                // the quad-only fingerprint can't see the glyphs.
                if let Some(layer) = group_ranges[head_gi].filter.as_mut()
                    && let Some(base) = layer.cache_key
                {
                    use std::hash::{Hash, Hasher};
                    let mut h = crate::hash::FastHasher::default();
                    base.hash(&mut h);
                    self.state.text.text_blend_space.hash(&mut h);
                    for t in &shifted {
                        hash_filtered_text(t, &mut h);
                    }
                    layer.cache_key = Some(h.finish());
                }
                // Place each glyph run after the last member group whose quads
                // sit at or below its `z_index` so same-z cards never bury text
                // while higher-z cards inside the filter layer still cover it.
                let mut by_group: std::collections::BTreeMap<usize, Vec<_>> =
                    std::collections::BTreeMap::new();
                for t in shifted {
                    let target_gi = matching_groups
                        .iter()
                        .copied()
                        .rfind(|&gi| group_ranges[gi].min_z <= t.z_index)
                        .unwrap_or(head_gi);
                    by_group.entry(target_gi).or_default().push(t);
                }
                let fidelity_before = self.state.fidelity;
                let (skipped_before, degraded_before) = self
                    .resources
                    .as_ref()
                    .and_then(|r| r.text.text_renderer.as_ref())
                    .map_or((0, 0), |tr| (tr.skipped_glyphs(), tr.degraded_glyphs()));
                for (target_gi, group_items) in by_group {
                    let band = accumulate_phase(
                        &group_items,
                        &mut self.state,
                        self.resources
                            .as_mut()
                            .ok_or(CompositorError::NotInitialized)?,
                        queue,
                        scale,
                    )?;
                    group_ranges[target_gi].filter_text = band.into_glyph_runs();
                }
                if let Some(key) = scroll_key.as_deref() {
                    let mut delta = self.state.fidelity.saturating_sub(&fidelity_before);
                    if let Some(tr) = self
                        .resources
                        .as_ref()
                        .and_then(|r| r.text.text_renderer.as_ref())
                    {
                        delta.note_dropped(
                            crate::compositor::Dropped::Glyph,
                            tr.skipped_glyphs().saturating_sub(skipped_before),
                        );
                        delta.note_degraded(
                            crate::compositor::Degraded::Glyph,
                            tr.degraded_glyphs().saturating_sub(degraded_before),
                        );
                    }
                    if !delta.is_empty() {
                        scroll_fidelity
                            .entry(key.to_owned())
                            .or_default()
                            .merge(&delta);
                    }
                }
            }
        }

        // View-mask text: accumulate text belonging to any `View::mask` subtree
        // into the same frame's shared text buffers (at `mask_scale`, in local
        // mask coordinates `[0..ew, 0..eh]`) so `filter_layer.rs` draws crisp
        // text-as-mask letterforms into the offscreen mask RTT in a single submit.
        for gr in group_ranges.iter_mut() {
            let Some(filter_layer) = gr.filter.as_mut() else {
                continue;
            };
            let Some(pvm) = filter_layer.prepared_view_mask.as_mut() else {
                continue;
            };
            let Some(vm) = filter_layer.region.view_mask() else {
                continue;
            };
            if vm.text.is_empty() {
                continue;
            }
            let mask_items: Vec<crate::compositor::state::QueuedText> = vm
                .text
                .iter()
                .enumerate()
                .map(|(idx, item)| {
                    let style = if item.shadow.is_some() || item.outline.is_some() {
                        let mut ts = crate::text::TextStyle::new().fill(item.color);
                        if let Some(shadow) = &item.shadow {
                            let sc = shadow.color.to_linear_rgba();
                            if shadow.blur > 0.0 {
                                ts = ts.shadow_blur(sc, shadow.offset, shadow.blur);
                            } else {
                                ts = ts.shadow(sc, shadow.offset);
                            }
                        }
                        if let Some(outline) = &item.outline {
                            ts = ts.outline(outline.color.to_linear_rgba(), outline.width);
                        }
                        Some(ts)
                    } else {
                        None
                    };
                    let prepared_stencil_range =
                        pvm.text_stencil_ranges.get(idx).copied().flatten();
                    crate::compositor::state::QueuedText {
                        content: item.text.clone(),
                        spans: item.spans.clone(),
                        position: [item.x, item.y],
                        z_index: item.z_index,
                        font_size: item.font_size,
                        line_height: item.line_height,
                        color: crate::api::Color::from_linear_array(item.color),
                        paper: item
                            .paper
                            .map(|[r, g, b]| crate::api::Color::linear_rgb(r, g, b)),
                        max_width: Some(item.width),
                        scalable: item.scalable,
                        style,
                        clip_bounds: item.clip_bounds,
                        vibrant: None,
                        render_layer: item.render_layer,
                        font_family: item.font_family.clone(),
                        letter_spacing: item.letter_spacing,
                        font_weight: item.font_weight,
                        font_style: item.font_style,
                        font_features: item.font_features.clone(),
                        font_variations: item.font_variations.clone(),
                        text_scale: item.text_scale,
                        rotation: item.rotation,
                        overflow: item.overflow,
                        scroll_container_key: None,
                        filter_layer: None,
                        isolated_layer: None,
                        screen_layer: None,
                        overlay_index: None,
                        view_key: None,
                        edit_text_id: None,
                        edit_info: None,
                        direction: item.direction,
                        align: item.align,
                        paragraph_direction: item.paragraph_direction,
                        align_in_buffer: item.align_in_buffer,
                        call_order: 0,
                        plane_3d: item.plane_3d,
                        clip_shapes: Vec::new(),
                        prepared_stencil_range,
                    }
                })
                .collect();
            let band = accumulate_phase(
                &mask_items,
                &mut self.state,
                self.resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?,
                queue,
                pvm.mask_scale,
            )?;
            pvm.text_runs = band.into_glyph_runs();
        }

        // Isolated-layer text: the filtered-text phase's shape, one layer at a
        // time — accumulate each layer's glyphs in *its* local space so the
        // isolation arm can draw them into the layer's target between the
        // quad pass and the weighted add. No cache key to extend: an isolated
        // layer is rebuilt every frame (its weight moves every frame), so
        // there is nothing to reuse across frames.
        {
            // Keyed order, not hash order: the layers' glyphs land in the shared
            // atlas in iteration order, so a `HashMap` here makes the atlas
            // layout — and with it every glyph's texel sampling — vary run to
            // run. Ids are handed out in paint order, so this is paint order.
            let mut by_layer: std::collections::BTreeMap<u64, Vec<_>> =
                std::collections::BTreeMap::new();
            for t in isolated_text {
                if let Some(id) = t.isolated_layer {
                    by_layer.entry(id).or_default().push(t);
                }
            }
            for (id, items) in by_layer {
                let Some(gi) = group_ranges
                    .iter()
                    .position(|gr| gr.isolated_layer.as_ref().map(|l| l.id) == Some(id))
                else {
                    continue;
                };
                // Only isolated groups reach this arm; a missing layer is a
                // grouping bug upstream — skip rather than panic.
                let Some(layer) = group_ranges[gi].isolated_layer.as_ref() else {
                    continue;
                };
                // The layer's origin as its target renders it: the same
                // extent the isolation arm computes, in logical pixels.
                let [ex, ey, ..] = crate::compositor::render::backdrop_subpass::isolation_extent(
                    layer.bounds,
                    scale,
                    max_side,
                    self.state.physical_size,
                );
                let (origin_x, origin_y) = (ex / scale, ey / scale);
                let shifted: Vec<_> = items
                    .into_iter()
                    .map(|mut t| {
                        t.position[0] -= origin_x;
                        t.position[1] -= origin_y;
                        if let Some(ref mut plane) = t.plane_3d {
                            *plane = plane.shifted_text_origin(-origin_x, -origin_y);
                        }
                        // Full-bleed: the layer's rounded clip applies at the
                        // composite, exactly as its quads' does.
                        t.clip_bounds = None;
                        t
                    })
                    .collect();
                group_ranges[gi].layer_text = accumulate_phase(
                    &shifted,
                    &mut self.state,
                    self.resources
                        .as_mut()
                        .ok_or(CompositorError::NotInitialized)?,
                    queue,
                    scale,
                )?
                .into_glyph_runs();
            }
        }

        // Screen-transition phases: per-layer text, partitioned by the z
        // range each screen was placed in, then banded by the layer's cuts.
        // Pushed before the overlay phases so the phase vectors read
        // [main, screen.., overlay..].
        let mut remaining_screen_text = screen_text;
        for layer in 0..num_screen_layers {
            let layer_marker = layer as u8;
            let (this_text, rest): (Vec<_>, Vec<_>) = remaining_screen_text
                .into_iter()
                .partition(|t| t.screen_layer == Some(layer_marker));
            remaining_screen_text = rest;

            let cuts = phase_cuts
                .screen
                .get(layer)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let mut bands = Vec::with_capacity(cuts.len() + 1);
            for band_text in band_partition(this_text, cuts) {
                bands.push(accumulate_phase(
                    &band_text,
                    &mut self.state,
                    self.resources
                        .as_mut()
                        .ok_or(CompositorError::NotInitialized)?,
                    queue,
                    scale,
                )?);
            }
            phase_bands.push(bands);
        }

        // Shared-element phase text, banded by the shared cuts. Pushed after
        // the screen phases and before the overlays, matching the draw order.
        if has_shared_phase {
            let cuts = phase_cuts.shared.as_slice();
            let mut bands = Vec::with_capacity(cuts.len() + 1);
            for band_text in band_partition(shared_text, cuts) {
                bands.push(accumulate_phase(
                    &band_text,
                    &mut self.state,
                    self.resources
                        .as_mut()
                        .ok_or(CompositorError::NotInitialized)?,
                    queue,
                    scale,
                )?);
            }
            phase_bands.push(bands);
        }

        // Phases after screen layers: per-overlay text, banded per overlay.
        let mut remaining_overlay_text = overlay_text;
        for overlay_idx in 0..overlays.count() {
            let this_text = if overlays.layer_index() == Some(overlay_idx) {
                std::mem::take(&mut layer_overlay_text)
            } else {
                let (this_text, rest): (Vec<_>, Vec<_>) = remaining_overlay_text
                    .into_iter()
                    .partition(|t| t.overlay_index == Some(overlay_idx));
                remaining_overlay_text = rest;
                this_text
            };

            let cuts = phase_cuts
                .overlay
                .get(overlay_idx)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let mut bands = Vec::with_capacity(cuts.len() + 1);
            for band_text in band_partition(this_text, cuts) {
                bands.push(accumulate_phase(
                    &band_text,
                    &mut self.state,
                    self.resources
                        .as_mut()
                        .ok_or(CompositorError::NotInitialized)?,
                    queue,
                    scale,
                )?);
            }
            phase_bands.push(bands);
        }
        // Text banded above every overlay this frame has no phase to draw in.
        self.state.fidelity.note_dropped(
            crate::compositor::Dropped::OverlayText,
            remaining_overlay_text.len(),
        );

        // The draw loops below index these as [main, screen layers, shared
        // elements, overlays] (each phase holding its z-bands) — accumulation
        // order must have produced exactly that.
        debug_assert_eq!(phase_bands.len(), num_phases);

        // =====================================================================
        // Z-NORMALIZE all accumulated instances once
        // =====================================================================
        let global_max_z = self.state.current_max_z.unwrap_or_else(|| {
            let plain_max = self
                .state
                .text
                .scaled_text_buffer
                .iter()
                .map(|i| i.z_index())
                .fold(1.0_f32, f32::max);
            let styled_max = self
                .state
                .text
                .scaled_styled_text_buffer
                .iter()
                .map(|i| i.z_index())
                .fold(1.0_f32, f32::max);
            let color_max = self
                .state
                .text
                .scaled_color_text_buffer
                .iter()
                .map(|i| i.z_index())
                .fold(1.0_f32, f32::max);
            #[cfg(feature = "text-sdf")]
            let sdf_max = self
                .state
                .text
                .scaled_sdf_text_buffer
                .iter()
                .map(|i| i.z_index())
                .fold(1.0_f32, f32::max);
            #[cfg(not(feature = "text-sdf"))]
            let sdf_max = 1.0_f32;
            plain_max.max(styled_max).max(color_max).max(sdf_max)
        });

        if global_max_z > 0.0 {
            let z_scale = 0.999 / global_max_z;
            for inst in &mut self.state.text.scaled_text_buffer {
                inst.set_z(inst.z_index() * z_scale);
            }
            for inst in &mut self.state.text.scaled_styled_text_buffer {
                inst.set_z(inst.z_index() * z_scale);
            }
            for inst in &mut self.state.text.scaled_vibrant_text_buffer {
                inst.set_z(inst.z_index() * z_scale);
            }
            for inst in &mut self.state.text.scaled_color_text_buffer {
                inst.set_z(inst.z_index() * z_scale);
            }
            #[cfg(feature = "text-sdf")]
            for inst in &mut self.state.text.scaled_sdf_text_buffer {
                inst.set_z(inst.z_index() * z_scale);
            }
        }

        // =====================================================================
        // UPLOAD: Single write per buffer type
        // =====================================================================
        {
            let device = self
                .state
                .stored_device
                .clone()
                .ok_or(CompositorError::NotInitialized)?;
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            let state = &self.state;
            if let Some(buf) = resources.text.text_instance_buffer.as_mut() {
                let _ = buf.upload_delta_staged(
                    &device,
                    queue,
                    encoder,
                    &mut resources.staging_uploader,
                    &state.text.scaled_text_buffer,
                );
            }
            if let Some(buf) = resources.text.styled_text_instance_buffer.as_mut() {
                let _ = buf.upload_delta_staged(
                    &device,
                    queue,
                    encoder,
                    &mut resources.staging_uploader,
                    &state.text.scaled_styled_text_buffer,
                );
            }
            if let Some(buf) = resources.text.vibrant_text_instance_buffer.as_mut() {
                let _ = buf.upload_delta_staged(
                    &device,
                    queue,
                    encoder,
                    &mut resources.staging_uploader,
                    &state.text.scaled_vibrant_text_buffer,
                );
            }
            if !state.text.scaled_color_text_buffer.is_empty() {
                resources.ensure_color_text_pipeline(&device, queue);
            }
            if let Some(buf) = resources.text.color_text_instance_buffer.as_mut() {
                let _ = buf.upload_delta_staged(
                    &device,
                    queue,
                    encoder,
                    &mut resources.staging_uploader,
                    &state.text.scaled_color_text_buffer,
                );
            }
            #[cfg(feature = "text-sdf")]
            if let Some(buf) = resources.text.sdf_text_instance_buffer.as_mut() {
                let _ = buf.upload_delta_staged(
                    &device,
                    queue,
                    encoder,
                    &mut resources.staging_uploader,
                    &state.text.scaled_sdf_text_buffer,
                );
            }
            resources.sync_glyph_styles_staged(&device, queue, encoder)?;
        }

        Ok(ClippedTextPlan {
            bands: phase_bands,
            scroll: scroll_text_phases,
        })
    }

    /// No-`text` counterpart to the method below: nothing ever accumulates
    /// into a [`ClippedTextPlan`] without the feature, so every band is
    /// empty and there is nothing to draw. Keeping the call valid preserves
    /// the interleaved phase structure of `render_clipped_quads` without a
    /// cfg island at each of its call sites.
    #[cfg(not(feature = "text"))]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_clipped_text_phase(
        &mut self,
        _device: &wgpu::Device,
        _encoder: &mut wgpu::CommandEncoder,
        _target: &wgpu::TextureView,
        _band: &BandText,
        _width: u32,
        _height: u32,
        _scissor_rect: Option<[u32; 4]>,
    ) -> Result<(), CompositorError> {
        Ok(())
    }

    #[cfg(not(feature = "text"))]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_clipped_text_phase_from(
        &mut self,
        _device: &wgpu::Device,
        _encoder: &mut wgpu::CommandEncoder,
        _target: &wgpu::TextureView,
        _band: &BandText,
        _width: u32,
        _height: u32,
        _scissor_rect: Option<[u32; 4]>,
        _skip_runs: usize,
    ) -> Result<(), CompositorError> {
        Ok(())
    }

    /// Draws one band of a clipped phase's pre-accumulated text into the
    /// frame's target.
    ///
    /// Text instances must already be in the GPU buffers (uploaded once for
    /// all phases).
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_clipped_text_phase(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        band: &BandText,
        width: u32,
        height: u32,
        scissor_rect: Option<[u32; 4]>,
    ) -> Result<(), CompositorError> {
        self.draw_clipped_text_phase_from(
            device,
            encoder,
            target,
            band,
            width,
            height,
            scissor_rect,
            0,
        )
    }

    /// Draws a band's remaining text runs starting at `skip_runs` (after any
    /// leading glyph runs already fused into the preceding quad render pass).
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_clipped_text_phase_from(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        band: &BandText,
        width: u32,
        height: u32,
        scissor_rect: Option<[u32; 4]>,
        skip_runs: usize,
    ) -> Result<(), CompositorError> {
        if skip_runs >= band.runs().len() {
            return Ok(());
        }
        let queue = self
            .state
            .stored_queue
            .clone()
            .ok_or(CompositorError::NotInitialized)?;
        self.draw_text_runs_from(
            device,
            &queue,
            encoder,
            target,
            band,
            width,
            height,
            [0.0, 0.0],
            scissor_rect,
            skip_runs,
        )?;
        Ok(())
    }

    /// Draws a band's remaining text runs starting at `skip_runs`, in order,
    /// into `target`, projected onto `width` × `height` with `viewport_offset`
    /// subtracted from positions. Consecutive non-vibrant glyph runs share a
    /// single render pass to avoid redundant DRAM tile load/store round-trips;
    /// a vibrant line draws after a copy of the target as it stands.
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_text_runs_from(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        band: &BandText,
        width: u32,
        height: u32,
        viewport_offset: [f32; 2],
        scissor_rect: Option<[u32; 4]>,
        skip_runs: usize,
    ) -> Result<(), CompositorError> {
        use crate::compositor::render::glyph_draw::{
            PreparedGlyphDraw, encode_prepared_glyph_draw, prepare_frame_glyph_run,
        };

        let runs = band.runs();
        let mut idx = skip_runs;
        while idx < runs.len() {
            match &runs[idx] {
                TextRun::Glyphs(first) if first.stencil_range.is_some() => {
                    let run = *first;
                    idx += 1;
                    let Some((stencil_start, stencil_count)) = run.stencil_range else {
                        continue;
                    };
                    let clamped_scissor = scissor_rect.and_then(|[x, y, sw, sh]| {
                        crate::compositor::clamp_scissor_rect(x, y, sw, sh, width, height)
                    });
                    if scissor_rect.is_some() && clamped_scissor.is_none() {
                        continue;
                    }
                    let is_scene = viewport_offset == [0.0, 0.0]
                        && self.resources.as_ref().is_some_and(|r| {
                            r.clip_stencil_buffer
                                .as_ref()
                                .is_some_and(|ds| ds.width == width && ds.height == height)
                        });
                    let transient_ds = if is_scene {
                        None
                    } else {
                        crate::backend::render_targets::DepthStencilBuffer::new(
                            device,
                            width,
                            height,
                            crate::backend::render_targets::DepthStencilMode::StencilOnly,
                            Some("Lumina Text Stencil Buffer"),
                        )
                        .ok()
                    };
                    let sdf_uniforms = crate::backend::pipelines::SdfFrameUniforms::new(
                        [width as f32, height as f32],
                        0.0,
                        None,
                    )
                    .for_rtt([width as f32, height as f32], viewport_offset);
                    let frame_bg = {
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        resources
                            .sdf_pipeline
                            .create_frame_bind_group(device, &sdf_uniforms, None)
                    };
                    self.encode_stencil_intersection_write(
                        encoder,
                        target,
                        (width, height),
                        is_scene,
                        clamped_scissor,
                        &frame_bg,
                        transient_ds.as_ref(),
                        stencil_start,
                        stencil_count,
                    )?;
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let ds = match transient_ds.as_ref() {
                        Some(ds) => ds,
                        None => resources.clip_stencil_buffer.as_ref().ok_or_else(|| {
                            CompositorError::RenderFailed(
                                "clip stencil buffer not initialized".into(),
                            )
                        })?,
                    };
                    draw_glyph_run_stenciled(
                        resources,
                        device,
                        encoder,
                        target,
                        run,
                        width,
                        height,
                        viewport_offset,
                        scissor_rect,
                        Some((ds, stencil_count)),
                        None,
                    )?;
                    self.record_capture_phase(run.lane.label(), 1, run.count, (width, height));
                }
                TextRun::Glyphs(_) => {
                    let run_start = idx;
                    while idx < runs.len()
                        && matches!(runs[idx], TextRun::Glyphs(g) if g.stencil_range.is_none())
                    {
                        idx += 1;
                    }
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let mut prepared_runs: Vec<PreparedGlyphDraw> = Vec::new();
                    let mut pass_label = "Lumina Plain Text";
                    for run in &runs[run_start..idx] {
                        if let TextRun::Glyphs(glyphs) = *run {
                            if prepared_runs.is_empty() {
                                pass_label = glyphs.lane.label();
                            }
                            if let Some(p) = prepare_frame_glyph_run(
                                resources,
                                device,
                                glyphs,
                                width,
                                height,
                                viewport_offset,
                                scissor_rect,
                            )? {
                                prepared_runs.push(p);
                            }
                        }
                    }
                    if !prepared_runs.is_empty() {
                        crate::compositor::gpu_timestamps::with_timestamped_pass(
                            self.gpu_timestamps.as_ref(),
                            pass_label,
                            encoder,
                            |encoder, timestamp_writes| {
                                let mut pass =
                                    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                        label: Some(pass_label),
                                        color_attachments: &[Some(
                                            wgpu::RenderPassColorAttachment {
                                                view: target,
                                                resolve_target: None,
                                                ops: wgpu::Operations {
                                                    load: wgpu::LoadOp::Load,
                                                    store: wgpu::StoreOp::Store,
                                                },
                                                depth_slice: None,
                                            },
                                        )],
                                        depth_stencil_attachment: None,
                                        timestamp_writes,
                                        occlusion_query_set: None,
                                        multiview_mask: None,
                                    });
                                for prepared in &prepared_runs {
                                    encode_prepared_glyph_draw(
                                        &mut pass,
                                        resources,
                                        prepared,
                                        (width, height),
                                    );
                                }
                            },
                        );
                        for prepared in &prepared_runs {
                            self.record_capture_phase(
                                prepared.lane.label(),
                                1,
                                prepared.instances.len() as u32,
                                (width, height),
                            );
                        }
                    }
                }
                TextRun::Vibrant(lines) => {
                    for &(start, count, ref config, plane_3d) in lines {
                        if plane_3d.is_none()
                            && let Some(sc) = scissor_rect
                            && viewport_offset == [0.0, 0.0]
                        {
                            let sc_region =
                                crate::engine::DamageRegion::new(sc[0], sc[1], sc[2], sc[3]);
                            let s = start as usize;
                            let e = (s + count as usize)
                                .min(self.state.text.scaled_vibrant_text_buffer.len());
                            let any_overlaps = self.state.text.scaled_vibrant_text_buffer[s..e]
                                .iter()
                                .any(|inst| {
                                    crate::compositor::damage::physical_glyph_bounds(
                                        inst.position(),
                                        inst.size(),
                                        inst.transform(),
                                        inst.raw_origin(),
                                        inst.clip_rect(),
                                        (width, height),
                                        None,
                                    )
                                    .overlaps(&sc_region)
                                });
                            if !any_overlaps {
                                continue;
                            }
                        }
                        self.render_vibrant_text_instance_range(
                            device,
                            queue,
                            encoder,
                            target,
                            start,
                            count,
                            GlyphSource::Frame,
                            config,
                            None,
                            width,
                            height,
                            viewport_offset,
                            scissor_rect,
                            plane_3d,
                        )?;
                    }
                    idx += 1;
                }
            }
        }
        Ok(())
    }
}

/// Pre-prepares all leading non-vibrant glyph runs of `band` so they can be
/// encoded directly inside the preceding quad render pass.
#[cfg(feature = "text")]
#[allow(clippy::too_many_arguments)]
pub(super) fn prepare_leading_glyph_runs(
    resources: &CompositorResources,
    device: &wgpu::Device,
    band: &BandText,
    width: u32,
    height: u32,
    viewport_offset: [f32; 2],
    scissor_rect: Option<[u32; 4]>,
) -> Result<
    (
        Vec<crate::compositor::render::glyph_draw::PreparedGlyphDraw>,
        usize,
    ),
    CompositorError,
> {
    use crate::compositor::render::glyph_draw::prepare_frame_glyph_run;

    let mut prepared = Vec::new();
    let mut consumed = 0usize;
    for run in band.runs() {
        match *run {
            TextRun::Glyphs(glyphs) => {
                // Stencil-clipped text requires a Stencil8 attachment and a
                // stencil write pass, so it cannot fuse into a plain quad pass.
                if glyphs.stencil_range.is_some() {
                    break;
                }
                // Multi-glyph blurred shadows render through a per-run R8Unorm
                // coverage target before compositing onto the destination, so
                // they cannot fuse into the preceding quad render pass.
                if glyphs.lane == GlyphLane::Styled
                    && glyphs.plane_3d.is_none()
                    && crate::compositor::render::glyph_draw::styled_run_has_multi_glyph_blurred_shadow(
                        resources,
                        glyphs.start..glyphs.start + glyphs.count,
                    )
                {
                    break;
                }
                if let Some(p) = prepare_frame_glyph_run(
                    resources,
                    device,
                    glyphs,
                    width,
                    height,
                    viewport_offset,
                    scissor_rect,
                )? {
                    prepared.push(p);
                }
                consumed += 1;
            }
            TextRun::Vibrant(_) => break,
        }
    }
    Ok((prepared, consumed))
}

/// Draws one run of glyphs into `target`, over what it holds, in a pass of
/// the run's lane projected onto `width` × `height` with `viewport_offset`
/// subtracted from glyph positions.
///
/// The pass binds uniforms of its own (`create_uniform_bind_group`): targets
/// differ in size and a frame has no bound on them, so they cannot take the
/// pipelines' fixed per-frame slots. A free function, so a caller can draw
/// while it holds other parts of the compositor.
#[cfg(feature = "text")]
#[allow(clippy::too_many_arguments)]
fn draw_glyph_run_stenciled(
    resources: &CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    run: GlyphRun,
    width: u32,
    height: u32,
    viewport_offset: [f32; 2],
    scissor_rect: Option<[u32; 4]>,
    stencil: Option<(&crate::backend::render_targets::DepthStencilBuffer, u32)>,
    timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'_>>,
) -> Result<(), CompositorError> {
    use crate::compositor::render::glyph_draw::{
        GlyphDrawKind, GlyphPassSpec, PlainGlyphSource, draw_glyph_pass_stenciled,
    };
    let kind = match run.lane {
        GlyphLane::Plain => GlyphDrawKind::Plain {
            source: PlainGlyphSource::Frame,
        },
        GlyphLane::Color => GlyphDrawKind::Color {
            source: GlyphSource::Frame,
        },
        GlyphLane::Styled => GlyphDrawKind::Styled {
            source: GlyphSource::Frame,
        },
        #[cfg(feature = "text-sdf")]
        GlyphLane::Scalable => GlyphDrawKind::Scalable {
            source: GlyphSource::Frame,
        },
    };
    draw_glyph_pass_stenciled(
        resources,
        device,
        encoder,
        GlyphPassSpec {
            label: run.lane.label(),
            target,
            load_op: wgpu::LoadOp::Load,
            width,
            height,
            viewport_offset,
            explicit_viewport: true,
            scissor_rect,
            instances: run.start..run.start + run.count,
            plane_3d: run.plane_3d,
            kind,
        },
        stencil,
        timestamp_writes,
    )
}

/// Draws glyph runs, in order, into an offscreen layer in its local space,
/// over what the layer holds (its quad pass). `(width, height)` is the
/// layer's size, its projection viewport; positions were shifted into its
/// space at accumulation, so the viewport offset is zero.
#[cfg(feature = "text")]
pub(super) fn draw_glyph_runs(
    resources: &CompositorResources,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    runs: &[GlyphRun],
    width: u32,
    height: u32,
) -> Result<(), CompositorError> {
    for &run in runs {
        draw_glyph_run_stenciled(
            resources,
            device,
            encoder,
            target,
            run,
            width,
            height,
            [0.0, 0.0],
            None,
            None,
            None,
        )?;
    }
    Ok(())
}

impl Compositor {
    /// Draws glyph runs into an offscreen layer (`FilterLayer` or `View::mask`
    /// RTT), honouring any `clip_shape` stencil ranges on individual runs by
    /// writing their nested stencil intersection into `layer_stencil` first.
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_layer_glyph_runs(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        runs: &[GlyphRun],
        width: u32,
        height: u32,
        frame_bind_group: &wgpu::BindGroup,
        layer_stencil: Option<&crate::backend::render_targets::DepthStencilBuffer>,
    ) -> Result<(), CompositorError> {
        for &run in runs {
            if let Some((stencil_start, stencil_count)) = run.stencil_range
                && let Some(ds) = layer_stencil
            {
                self.encode_stencil_intersection_write(
                    encoder,
                    target,
                    (width, height),
                    false,
                    None,
                    frame_bind_group,
                    Some(ds),
                    stencil_start,
                    stencil_count,
                )?;
                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                draw_glyph_run_stenciled(
                    resources,
                    device,
                    encoder,
                    target,
                    run,
                    width,
                    height,
                    [0.0, 0.0],
                    None,
                    Some((ds, stencil_count)),
                    None,
                )?;
            } else {
                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                draw_glyph_run_stenciled(
                    resources,
                    device,
                    encoder,
                    target,
                    run,
                    width,
                    height,
                    [0.0, 0.0],
                    None,
                    None,
                    None,
                )?;
            }
        }
        Ok(())
    }
}

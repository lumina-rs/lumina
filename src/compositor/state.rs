//! Mutable per-frame state for the compositor.
//!
//! This module contains state that changes during rendering, such as
//! instance buffers and configuration. By separating it from immutable
//! GPU resources, we enable clean borrowing patterns.

use std::collections::HashMap;
use std::sync::Arc;

#[cfg(feature = "text")]
use crate::api::Color;
use crate::backend::buffers::{CompactInstance, QuadInstance, RenderLayer};
use crate::compositor::config::BlurAlgorithm;

/// Error when a text batch has no computed text ranges.
///
/// This indicates that text accumulation was incomplete - a Text or VibrantText
/// batch exists in `SortedRenderData` but no corresponding entry was added to
/// the `text_ranges` HashMap during the text preparation pass.
#[cfg(feature = "text")]
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct TextRangeError {
    /// The batch index that was missing text ranges.
    pub batch_index: usize,
    /// The type of batch (for debugging).
    pub batch_type: &'static str,
}

#[cfg(feature = "text")]
impl std::fmt::Display for TextRangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} batch {} has no computed text ranges (text accumulation incomplete)",
            self.batch_type, self.batch_index
        )
    }
}

#[cfg(feature = "text")]
impl std::error::Error for TextRangeError {}
use crate::compositor::render::ContentSelector;
#[cfg(feature = "text")]
use crate::compositor::render::{BatchRef, TextBatchRange};

/// Normalizes a z-index value to the [0.0005, 0.9995] range for GPU depth buffer.
///
/// This function maps any z-index range (including negative values) to the valid
/// WebGPU depth range, ensuring correct rendering regardless of the absolute z values.
///
/// # Arguments
/// * `z` - The z-index value to normalize
/// * `min_z` - Minimum z-index in the scene
/// * `max_z` - Maximum z-index in the scene
///
/// # Returns
/// Normalized z value in [0.0005, 0.9995], or 0.5 if all z values are equal.
#[inline]
pub fn normalize_z(z: f32, min_z: f32, max_z: f32) -> f32 {
    let z_range = max_z - min_z;
    if z_range > 0.0 {
        ((z - min_z) / z_range) * 0.999 + 0.0005
    } else {
        0.5 // All same z, use constant
    }
}

/// Per-layer z-offsets for clean Background < Foreground < Overlay separation.
///
/// Computed from quad z-indices to ensure layers don't overlap in z-space.
/// Used by both `from_quads` and `from_items` to apply identical offset arithmetic.
struct LayerOffsets {
    /// Offset to add to Foreground quad z-indices.
    fg_offset: f32,
    /// Offset to add to Overlay quad z-indices (on top of fg_offset).
    overlay_offset: f32,
    /// Minimum z-index of Foreground quads (used for text layer promotion in `from_items`).
    #[cfg_attr(not(feature = "text"), allow(dead_code))]
    fg_min: f32,
}

/// Per-layer z-offsets and order metadata extracted in one pass over `quads`.
struct QuadScan {
    offsets: LayerOffsets,
    already_sorted: bool,
    single_layer: bool,
    min_z: f32,
    max_z: f32,
}

/// Scans `quads` once to compute per-layer z-offsets, monotonicity, single-layer
/// status, and raw z bounds.
fn scan_quads(quads: &[QuadInstance]) -> QuadScan {
    let mut bg_max = f32::NEG_INFINITY;
    let mut fg_min = f32::INFINITY;
    let mut fg_max = f32::NEG_INFINITY;
    let mut overlay_min = f32::INFINITY;
    let mut min_z = f32::INFINITY;
    let mut max_z = f32::NEG_INFINITY;

    let mut already_sorted = true;
    let mut single_layer = true;
    let mut prev_layer = RenderLayer::Background;
    let mut prev_z = f32::NEG_INFINITY;
    let mut first_layer = RenderLayer::Background;

    for (i, q) in quads.iter().enumerate() {
        let layer = q.render_layer();
        let z = q.position[2];

        match layer {
            RenderLayer::Background => bg_max = bg_max.max(z),
            RenderLayer::Foreground => {
                fg_min = fg_min.min(z);
                fg_max = fg_max.max(z);
            }
            RenderLayer::Overlay => overlay_min = overlay_min.min(z),
        }

        min_z = min_z.min(z);
        max_z = max_z.max(z);

        if i == 0 {
            first_layer = layer;
        } else {
            if layer != first_layer {
                single_layer = false;
            }
            if already_sorted
                && (z.is_nan()
                    || matches!(
                        cmp_layer_z(prev_layer, prev_z, layer, z),
                        std::cmp::Ordering::Greater
                    ))
            {
                already_sorted = false;
            }
        }
        prev_layer = layer;
        prev_z = z;
    }

    let fg_offset = if !fg_min.is_infinite() && !bg_max.is_infinite() && fg_min <= bg_max {
        bg_max - fg_min + 1.0
    } else {
        0.0
    };

    let adjusted_fg_max = if fg_offset > 0.0 && !fg_max.is_infinite() {
        fg_max + fg_offset
    } else if !fg_max.is_infinite() {
        fg_max
    } else if !bg_max.is_infinite() {
        bg_max
    } else {
        0.0
    };

    let overlay_offset = if !overlay_min.is_infinite() && overlay_min <= adjusted_fg_max {
        adjusted_fg_max - overlay_min + 1.0
    } else {
        0.0
    };

    QuadScan {
        offsets: LayerOffsets {
            fg_offset,
            overlay_offset,
            fg_min,
        },
        already_sorted,
        single_layer,
        min_z: if min_z.is_infinite() { 0.0 } else { min_z },
        max_z: if max_z.is_infinite() { 0.0 } else { max_z },
    }
}

/// Compact 12-byte sort key for reordering [`QuadInstance`]s without moving
/// 200-byte structs during sorting.
#[derive(Clone, Copy)]
struct QuadSortKey {
    z: f32,
    index: u32,
    layer: RenderLayer,
}

#[cfg(feature = "text")]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ItemKind {
    Quad = 0,
    UnderText = 1,
    Text = 2,
    OverText = 3,
}

/// Compact 16-byte sort key for interleaving quads, text decorations, and text
/// without moving 168-byte quads or queued texts during sorting.
#[cfg(feature = "text")]
#[derive(Clone, Copy)]
struct ItemSortKey {
    z: f32,
    index: u32,
    order: u32,
    layer: RenderLayer,
    kind: ItemKind,
}

#[cfg(feature = "text")]
#[inline]
fn cmp_item_key(a: &ItemSortKey, b: &ItemSortKey) -> std::cmp::Ordering {
    cmp_layer_z(a.layer, a.z, b.layer, b.z)
        .then_with(|| a.order.cmp(&b.order))
        .then_with(|| a.kind.cmp(&b.kind))
}

/// A batch of consecutive render items of the same type.
///
/// Items are grouped into batches to minimize pipeline switches during rendering.
/// For example, `[Quad(z=10), Quad(z=20), Text(z=30), Quad(z=50)]` becomes:
/// - `QuadBatch { start: 0, count: 2 }` (indices into sorted_quads)
/// - `TextBatch([Text(z=30)])`
/// - `QuadBatch { start: 2, count: 1 }`
#[non_exhaustive]
pub enum RenderBatch {
    /// Range of consecutive quads in the sorted buffer.
    /// Uses instance ranges for efficient GPU rendering without multiple uploads.
    Quads {
        /// Start index in the sorted quad buffer.
        start: u32,
        /// Number of quads in this batch.
        count: u32,
    },
    /// A batch of consecutive non-vibrant text items that draw through one
    /// lane, so batches drawn in z order draw every lane in z order.
    #[cfg(feature = "text")]
    Text {
        /// The lane every text in the batch draws through.
        lane: TextLane,
        /// The texts, in draw order.
        texts: Vec<QueuedText>,
    },
    /// A batch of consecutive vibrant (backdrop-adaptive) text items that
    /// share one config.
    ///
    /// Vibrant text requires special handling: before rendering each batch,
    /// the current output must be blitted to the scene texture so the shader
    /// can sample the correct backdrop for luminance-adaptive coloring.
    #[cfg(feature = "text")]
    VibrantText {
        /// The config every text in the batch draws with.
        config: crate::api::text_content::VibrantTextConfig,
        /// The texts, in draw order.
        texts: Vec<QueuedText>,
    },
}

/// Result of sorting render items by z-index.
///
/// Contains all quads in a single sorted buffer (for one GPU upload) plus
/// batches that reference ranges into that buffer or own text items.
pub struct SortedRenderData {
    /// All quads sorted by z-index, ready for single buffer upload.
    pub sorted_quads: Vec<QuadInstance>,
    /// Batches in z-sorted order. Quad batches reference ranges in `sorted_quads`.
    pub batches: Vec<RenderBatch>,
    /// Minimum z-index across ALL items (quads and text) for consistent normalization.
    pub min_z: f32,
    /// Maximum z-index across ALL items (quads and text) for consistent normalization.
    pub max_z: f32,
}

/// Debug check that quads requesting a backdrop are not left in the Background
/// layer (which is captured *into* the backdrop rather than composited over it).
#[cfg(debug_assertions)]
fn validate_backdrop_layers(quads: &[QuadInstance]) {
    for quad in quads {
        if quad.has_backdrop() && quad.render_layer() == RenderLayer::Background {
            debug_assert!(
                false,
                "Quad has needs_backdrop but RenderLayer::Background. \
                 Use .needs_backdrop() which automatically sets Foreground layer, \
                 or explicitly set .layer(RenderLayer::Foreground)."
            );
        }
    }
}

#[cfg(not(debug_assertions))]
fn validate_backdrop_layers(_quads: &[QuadInstance]) {}

/// Applies the per-layer z-offset so Background < Foreground < Overlay stay
/// cleanly separated for z-threshold content selection.
#[inline]
fn adjust_layer_z(z: f32, layer: RenderLayer, offsets: &LayerOffsets) -> f32 {
    match layer {
        RenderLayer::Background => z,
        RenderLayer::Foreground => z + offsets.fg_offset,
        RenderLayer::Overlay => z + offsets.fg_offset + offsets.overlay_offset,
    }
}

#[inline]
fn adjust_quad_z(quad: &QuadInstance, offsets: &LayerOffsets) -> QuadInstance {
    let mut adjusted = *quad;
    adjusted.position[2] = adjust_layer_z(adjusted.position[2], quad.render_layer(), offsets);
    adjusted
}

#[inline]
fn cmp_layer_z(
    a_layer: RenderLayer,
    a_z: f32,
    b_layer: RenderLayer,
    b_z: f32,
) -> std::cmp::Ordering {
    (a_layer as u8)
        .cmp(&(b_layer as u8))
        .then_with(|| a_z.partial_cmp(&b_z).unwrap_or(std::cmp::Ordering::Equal))
}

/// Extends the trailing `RenderBatch::Quads` or starts a new one for a quad
/// at `quad_index` on `layer`.
///
/// Batches extend across material changes because `material_id` is per-instance
/// data resolved in the SDF fragment shader, and break only at render-layer
/// transitions so z-threshold content selection never has to split a batch.
/// Splitting finer (e.g. per material run) shreds mixed-material scenes into
/// thousands of render passes and can exhaust Metal's 4096 command buffers.
#[cfg(feature = "text")]
#[inline]
fn push_quad_to_batches(
    batches: &mut Vec<RenderBatch>,
    quad_index: u32,
    layer: RenderLayer,
    last_quad_layer: &mut Option<RenderLayer>,
) {
    if *last_quad_layer == Some(layer)
        && let Some(RenderBatch::Quads { count, .. }) = batches.last_mut()
    {
        *count += 1;
    } else {
        batches.push(RenderBatch::Quads {
            start: quad_index,
            count: 1,
        });
        *last_quad_layer = Some(layer);
    }
}

/// Builds layer-contiguous [`RenderBatch::Quads`] ranges for a sorted quad slice.
fn build_quad_batches(sorted_quads: &[QuadInstance], single_layer: bool) -> Vec<RenderBatch> {
    if sorted_quads.is_empty() {
        return Vec::new();
    }
    if single_layer {
        return vec![RenderBatch::Quads {
            start: 0,
            count: sorted_quads.len() as u32,
        }];
    }
    let mut batches = Vec::with_capacity(3);
    let mut run_start = 0u32;
    let mut run_layer = sorted_quads[0].render_layer();
    for (i, q) in sorted_quads.iter().enumerate().skip(1) {
        let layer = q.render_layer();
        if layer != run_layer {
            batches.push(RenderBatch::Quads {
                start: run_start,
                count: i as u32 - run_start,
            });
            run_start = i as u32;
            run_layer = layer;
        }
    }
    batches.push(RenderBatch::Quads {
        start: run_start,
        count: sorted_quads.len() as u32 - run_start,
    });
    batches
}

impl SortedRenderData {
    /// Creates sorted render data from quads only (no text interleaving).
    ///
    /// This is the quad-only equivalent of `from_items` — it applies the same
    /// per-layer z-offset arithmetic to ensure clean Background < Foreground < Overlay
    /// separation, then sorts and batches quads for efficient GPU upload.
    ///
    /// Available without the `text` feature for embedded/minimal builds that
    /// need backdrop blur, feedback effects, and texture compositing.
    #[cfg(test)]
    pub fn from_quads(quads: &[QuadInstance]) -> Self {
        Self::from_quads_into(quads, Vec::with_capacity(quads.len()), true)
    }

    /// Like [`from_quads`](Self::from_quads), reusing `sorted_quads` backing
    /// memory across frames to avoid per-frame large allocations.
    pub(crate) fn from_quads_into(
        quads: &[QuadInstance],
        mut sorted_quads: Vec<QuadInstance>,
        validate_backdrop: bool,
    ) -> Self {
        if validate_backdrop {
            validate_backdrop_layers(quads);
        }
        sorted_quads.clear();
        if quads.is_empty() {
            return Self {
                sorted_quads,
                batches: Vec::new(),
                min_z: 0.0,
                max_z: 0.0,
            };
        }

        let scan = scan_quads(quads);
        let has_offsets = scan.offsets.fg_offset != 0.0 || scan.offsets.overlay_offset != 0.0;

        let (min_z, max_z) = if scan.already_sorted {
            if !has_offsets {
                sorted_quads.extend_from_slice(quads);
                (scan.min_z, scan.max_z)
            } else {
                sorted_quads.reserve(quads.len());
                let mut min_z = f32::INFINITY;
                let mut max_z = f32::NEG_INFINITY;
                for quad in quads {
                    let adjusted = adjust_quad_z(quad, &scan.offsets);
                    min_z = min_z.min(adjusted.position[2]);
                    max_z = max_z.max(adjusted.position[2]);
                    sorted_quads.push(adjusted);
                }
                (min_z, max_z)
            }
        } else {
            let mut keys: Vec<QuadSortKey> = quads
                .iter()
                .enumerate()
                .map(|(i, q)| QuadSortKey {
                    z: q.position[2],
                    index: i as u32,
                    layer: q.render_layer(),
                })
                .collect();
            keys.sort_by(|a, b| cmp_layer_z(a.layer, a.z, b.layer, b.z));

            sorted_quads.reserve(quads.len());
            if !has_offsets {
                for key in keys {
                    sorted_quads.push(quads[key.index as usize]);
                }
                (scan.min_z, scan.max_z)
            } else {
                let mut min_z = f32::INFINITY;
                let mut max_z = f32::NEG_INFINITY;
                for key in keys {
                    let adjusted = adjust_quad_z(&quads[key.index as usize], &scan.offsets);
                    min_z = min_z.min(adjusted.position[2]);
                    max_z = max_z.max(adjusted.position[2]);
                    sorted_quads.push(adjusted);
                }
                (min_z, max_z)
            }
        };

        let batches = build_quad_batches(&sorted_quads, scan.single_layer);

        Self {
            sorted_quads,
            batches,
            min_z,
            max_z,
        }
    }

    /// Creates sorted render data from quads and text items using painter's algorithm.
    ///
    /// Items are sorted by (layer, z-index) for correct layer separation. Quads in
    /// higher layers (Foreground, Overlay) have their z-indices automatically adjusted
    /// to ensure clean separation from lower layers. This enables z-based content
    /// selection (ContentSelector::ZBelow/ZAboveOrEqual) to work correctly.
    ///
    /// All quads are collected into a single sorted buffer for efficient GPU upload,
    /// with batches referencing ranges into that buffer.
    ///
    /// Consecutive text items share a `Text` batch while they draw through one
    /// [`TextLane`], and a `VibrantText` batch while they share a vibrant
    /// config (vibrant text copies its backdrop before each batch). A batch
    /// draws in one go, so a lane change breaks it and every lane keeps its
    /// place in z order.
    ///
    /// # Arguments
    /// * `quads` - Quad instances to include
    /// * `text` - All text items to include (both vibrant and non-vibrant)
    /// * `sdf_ready` - Whether the compositor has SDF resources, so scalable
    ///   text draws through the scalable lane
    ///
    /// # Returns
    /// Sorted render data with quads buffer and batch list.
    #[cfg(all(test, feature = "text"))]
    pub fn from_items(quads: &[QuadInstance], text: Vec<QueuedText>, sdf_ready: bool) -> Self {
        Self::from_items_into_with_orders(
            quads,
            &[],
            &[],
            &[],
            &[],
            &[],
            text,
            sdf_ready,
            Vec::with_capacity(quads.len()),
            true,
        )
    }

    /// Sorts quads, text decoration quads (`under_text` / `over_text`), and
    /// queued text by `(layer, z, call_order, kind)`, reusing `sorted_quads`
    /// backing memory across frames.
    ///
    /// Within one submission (`call_order`), items tie-break as
    /// `Quad < UnderText < Text < OverText`, keeping labels over their own
    /// background, span highlights between background and glyphs, and
    /// underlines/carets above glyphs without synthetic `z` offsets. Across
    /// separate frame verbs, later `call_order` wins ties so a later tree's
    /// quads occlude an earlier tree's text at equal `z`.
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_items_into_with_orders(
        quads: &[QuadInstance],
        quad_orders: &[u32],
        under_text: &[QuadInstance],
        under_text_orders: &[u32],
        over_text: &[QuadInstance],
        over_text_orders: &[u32],
        text: Vec<QueuedText>,
        sdf_ready: bool,
        mut sorted_quads: Vec<QuadInstance>,
        validate_backdrop: bool,
    ) -> Self {
        if text.is_empty() && under_text.is_empty() && over_text.is_empty() {
            return Self::from_quads_into(quads, sorted_quads, validate_backdrop);
        }

        if validate_backdrop {
            validate_backdrop_layers(quads);
        }
        let offsets = scan_quads(quads).offsets;

        let mut text_slots: Vec<Option<QueuedText>> = Vec::with_capacity(text.len());
        let mut keys: Vec<ItemSortKey> =
            Vec::with_capacity(quads.len() + under_text.len() + over_text.len() + text.len());
        let mut min_z = f32::INFINITY;
        let mut max_z = f32::NEG_INFINITY;
        let mut already_sorted = true;
        let mut prev_key: Option<ItemSortKey> = None;

        let mut push_key = |key: ItemSortKey| {
            min_z = min_z.min(key.z);
            max_z = max_z.max(key.z);
            if let Some(prev) = prev_key
                && already_sorted
                && (key.z.is_nan()
                    || matches!(cmp_item_key(&prev, &key), std::cmp::Ordering::Greater))
            {
                already_sorted = false;
            }
            prev_key = Some(key);
            keys.push(key);
        };

        for (i, quad) in quads.iter().enumerate() {
            let layer = quad.render_layer();
            let z = adjust_layer_z(quad.position[2], layer, &offsets);
            push_key(ItemSortKey {
                z,
                index: i as u32,
                order: quad_orders.get(i).copied().unwrap_or(0),
                layer,
                kind: ItemKind::Quad,
            });
        }

        let mut push_deco_quads = |decos: &[QuadInstance], orders: &[u32], kind: ItemKind| {
            for (i, quad) in decos.iter().enumerate() {
                let mut layer = quad.render_layer();
                if !offsets.fg_min.is_infinite()
                    && quad.position[2] >= offsets.fg_min
                    && layer == RenderLayer::Background
                {
                    layer = RenderLayer::Foreground;
                }
                let z = adjust_layer_z(quad.position[2], layer, &offsets);
                push_key(ItemSortKey {
                    z,
                    index: i as u32,
                    order: orders.get(i).copied().unwrap_or(0),
                    layer,
                    kind,
                });
            }
        };
        push_deco_quads(under_text, under_text_orders, ItemKind::UnderText);
        push_deco_quads(over_text, over_text_orders, ItemKind::OverText);

        // Assign text to the correct render layer based on z-index relative to
        // foreground quads. Text with z >= min foreground z should render ON TOP
        // of backdrop blur effects, not get captured as background content.
        for (i, mut t) in text.into_iter().enumerate() {
            if !offsets.fg_min.is_infinite()
                && t.z_index >= offsets.fg_min
                && t.render_layer == RenderLayer::Background
            {
                t.render_layer = RenderLayer::Foreground;
            }
            t.z_index = adjust_layer_z(t.z_index, t.render_layer, &offsets);
            push_key(ItemSortKey {
                z: t.z_index,
                index: i as u32,
                order: t.call_order,
                layer: t.render_layer,
                kind: ItemKind::Text,
            });
            text_slots.push(Some(t));
        }

        if !already_sorted {
            keys.sort_by(cmp_item_key);
        }

        sorted_quads.clear();
        sorted_quads.reserve(quads.len() + under_text.len() + over_text.len());
        let mut batches: Vec<RenderBatch> = Vec::new();
        let mut last_quad_layer: Option<RenderLayer> = None;

        for key in keys {
            match key.kind {
                ItemKind::Quad | ItemKind::UnderText | ItemKind::OverText => {
                    let source = match key.kind {
                        ItemKind::Quad => quads,
                        ItemKind::UnderText => under_text,
                        ItemKind::OverText => over_text,
                        ItemKind::Text => continue,
                    };
                    let quad_index = sorted_quads.len() as u32;
                    let mut quad = source[key.index as usize];
                    quad = quad.layer(key.layer);
                    quad.position[2] = key.z;
                    sorted_quads.push(quad);
                    push_quad_to_batches(&mut batches, quad_index, key.layer, &mut last_quad_layer);
                }
                ItemKind::Text => {
                    last_quad_layer = None;
                    let Some(t) = text_slots[key.index as usize].take() else {
                        continue;
                    };
                    if let Some(config) = t.vibrant {
                        match batches.last_mut() {
                            Some(RenderBatch::VibrantText {
                                config: batch_config,
                                texts,
                            }) if *batch_config == config
                                && texts.last().map(|x| x.plane_3d) == Some(t.plane_3d) =>
                            {
                                texts.push(t)
                            }
                            _ => batches.push(RenderBatch::VibrantText {
                                config,
                                texts: vec![t],
                            }),
                        }
                    } else {
                        let lane = t.lane(sdf_ready);
                        match batches.last_mut() {
                            Some(RenderBatch::Text {
                                lane: batch_lane,
                                texts,
                            }) if *batch_lane == lane
                                && texts.last().map(|x| x.plane_3d) == Some(t.plane_3d) =>
                            {
                                texts.push(t)
                            }
                            _ => batches.push(RenderBatch::Text {
                                lane,
                                texts: vec![t],
                            }),
                        }
                    }
                }
            }
        }

        Self {
            sorted_quads,
            batches,
            min_z: if min_z.is_infinite() { 0.0 } else { min_z },
            max_z: if max_z.is_infinite() { 0.0 } else { max_z },
        }
    }

    /// Returns the minimum z-index for a batch at the given index.
    ///
    /// For `Quads` batches, looks up the first quad's z in `sorted_quads`.
    fn batch_min_z(&self, batch_idx: usize) -> f32 {
        match &self.batches[batch_idx] {
            RenderBatch::Quads { start, .. } => self
                .sorted_quads
                .get(*start as usize)
                .map(|q| q.position[2])
                .unwrap_or(f32::MAX),
            #[cfg(feature = "text")]
            RenderBatch::Text { texts, .. } | RenderBatch::VibrantText { texts, .. } => {
                texts.first().map(|t| t.z_index).unwrap_or(f32::MAX)
            }
        }
    }

    /// Returns the uniform [`RenderLayer`] of the batch at `batch_idx`.
    ///
    /// Batch formation splits whenever `render_layer()` changes, so the first
    /// item's layer applies to the whole batch.
    fn batch_layer(&self, batch_idx: usize) -> RenderLayer {
        match &self.batches[batch_idx] {
            RenderBatch::Quads { start, .. } => self
                .sorted_quads
                .get(*start as usize)
                .map(|q| q.render_layer())
                .unwrap_or(RenderLayer::Background),
            #[cfg(feature = "text")]
            RenderBatch::Text { texts, .. } | RenderBatch::VibrantText { texts, .. } => texts
                .first()
                .map(|t| t.render_layer)
                .unwrap_or(RenderLayer::Background),
        }
    }

    /// Whether any batch in this frame belongs to [`RenderLayer::Overlay`].
    pub(crate) fn has_overlay(&self) -> bool {
        (0..self.batches.len()).any(|idx| self.batch_layer(idx) == RenderLayer::Overlay)
    }

    /// Selects batches matching a content selector.
    ///
    /// Requires the `text` feature — text batches need `TextBatchRange` for
    /// buffer range lookup, and the return type uses `BatchRef`.
    ///
    /// Returns `BatchRef`s with pre-computed buffer ranges for text batches.
    /// The `text_ranges` map should be populated during the text accumulation
    /// phase before any render passes begin.
    ///
    /// # Arguments
    /// * `selector` - Which batches to select (all, below z, above z, or range)
    /// * `text_ranges` - Pre-computed buffer ranges for text batches (batch index → ranges)
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Select all batches
    /// let all = sorted_data.select_batches(&ContentSelector::All, &text_ranges)?;
    ///
    /// // Select background content (for backdrop blur source) - preferred
    /// let bg = sorted_data.select_batches(&ContentSelector::backdrop_source(), &text_ranges)?;
    ///
    /// // Select foreground content (above backdrop) - preferred
    /// let fg = sorted_data.select_batches(&ContentSelector::foreground(), &text_ranges)?;
    ///
    /// // Legacy: raw z-threshold (prefer layer-based methods above)
    /// let bg_legacy = sorted_data.select_batches(&ContentSelector::ZBelow(25.0), &text_ranges)?;
    /// ```
    ///
    /// # Errors
    ///
    /// Returns `TextRangeError` if a Text or VibrantText batch has no corresponding
    /// entry in `text_ranges`. This indicates incomplete text accumulation.
    /// Whether the batch at `idx` matches `selector`.
    ///
    /// The one selector interpretation both feature configurations share:
    /// `select_batches` attaches text ranges on top of it in text builds and
    /// returns the bare batches without it.
    fn batch_selected(
        &self,
        idx: usize,
        selector: &ContentSelector,
        dynamic_threshold: Option<f32>,
    ) -> bool {
        let batch_min_z = self.batch_min_z(idx);
        match selector {
            ContentSelector::All => true,
            ContentSelector::BelowLayer(layer) => batch_min_z < layer.z_threshold(),
            ContentSelector::AtOrAboveLayer(layer) => batch_min_z >= layer.z_threshold(),
            ContentSelector::BelowContentBoundary => batch_min_z < dynamic_threshold.unwrap_or(0.0),
            ContentSelector::AtOrAboveContentBoundary => {
                batch_min_z >= dynamic_threshold.unwrap_or(0.0)
            }
            ContentSelector::NonOverlay => self.batch_layer(idx) != RenderLayer::Overlay,
            ContentSelector::Overlay => self.batch_layer(idx) == RenderLayer::Overlay,
            ContentSelector::ZBelow(threshold) => batch_min_z < *threshold,
            ContentSelector::ZAboveOrEqual(threshold) => batch_min_z >= *threshold,
            ContentSelector::BatchRange { start, end } => idx >= *start && idx < *end,
            // Handled separately by the executor - not from SortedRenderData
            ContentSelector::SolidRegions { .. } => false,
        }
    }

    /// Selects the batches matching `selector`, without text ranges.
    ///
    /// The no-text counterpart of the text build's `select_batches`: the same
    /// batch predicate, returning the bare batches (there is no text to
    /// attach ranges for).
    #[cfg(not(feature = "text"))]
    pub fn select_batches(&self, selector: &ContentSelector) -> Vec<&RenderBatch> {
        if matches!(selector, ContentSelector::SolidRegions { .. }) {
            return Vec::new();
        }
        let dynamic_threshold = selector.is_dynamic().then(|| self.layer_z_threshold());
        self.batches
            .iter()
            .enumerate()
            .filter(|(idx, _)| self.batch_selected(*idx, selector, dynamic_threshold))
            .map(|(_, batch)| batch)
            .collect()
    }

    #[cfg(feature = "text")]
    pub fn select_batches<'a>(
        &'a self,
        selector: &ContentSelector,
        text_ranges: &HashMap<usize, TextBatchRange>,
    ) -> Result<Vec<BatchRef<'a>>, TextRangeError> {
        // SolidRegions is handled separately by the executor - not from SortedRenderData
        if matches!(selector, ContentSelector::SolidRegions { .. }) {
            return Ok(Vec::new());
        }

        let mut result = Vec::with_capacity(self.batches.len());

        // Compute dynamic threshold once if needed
        let dynamic_threshold = if selector.is_dynamic() {
            Some(self.layer_z_threshold())
        } else {
            None
        };

        for (idx, batch) in self.batches.iter().enumerate() {
            if self.batch_selected(idx, selector, dynamic_threshold) {
                // For text batches, require an entry in text_ranges
                // For quad batches, use default (empty) ranges
                let ranges = match batch {
                    RenderBatch::Text { .. } => {
                        text_ranges.get(&idx).cloned().ok_or(TextRangeError {
                            batch_index: idx,
                            batch_type: "Text",
                        })?
                    }
                    RenderBatch::VibrantText { .. } => {
                        text_ranges.get(&idx).cloned().ok_or(TextRangeError {
                            batch_index: idx,
                            batch_type: "VibrantText",
                        })?
                    }
                    RenderBatch::Quads { .. } => {
                        // Quad batches don't need text ranges - use default
                        text_ranges.get(&idx).cloned().unwrap_or_default()
                    }
                };

                result.push(BatchRef {
                    batch,
                    text_range: ranges.plain,
                    styled_text_range: ranges.styled,
                    vibrant_range: ranges.vibrant,
                    color_text_range: ranges.color,
                    #[cfg(feature = "text-sdf")]
                    sdf_range: ranges.sdf,
                    plane_3d: ranges.plane_3d,
                });
            }
        }

        Ok(result)
    }

    /// Returns the z-threshold separating Background from Foreground layers.
    ///
    /// All Background quads have z < threshold, all Foreground quads have z >= threshold.
    /// This is used by the backdrop blur system to partition content.
    ///
    /// The threshold is computed as the maximum z-index of Background layer quads + 0.001,
    /// ensuring a clean separation between layers.
    pub fn layer_z_threshold(&self) -> f32 {
        // Find max z in Background layer
        let bg_max = self
            .sorted_quads
            .iter()
            .filter(|q| q.render_layer() == RenderLayer::Background)
            .map(|q| q.position[2])
            .fold(f32::NEG_INFINITY, f32::max);

        // Threshold is just above background max
        // If no background quads, use 0.0 as default threshold
        if bg_max.is_infinite() {
            0.0
        } else {
            bg_max + 0.001
        }
    }
}

#[cfg(feature = "text")]
use crate::api::text_content::VibrantTextConfig;
#[cfg(feature = "text")]
use crate::backend::buffers::TextInstance;
use crate::compositor::config::BackdropConfig;
use crate::compositor::feedback::FeedbackConfig;
use crate::compositor::occlusion::OcclusionTracker;
use crate::compositor::region_blur_pool::DEFAULT_MAX_REGIONS;
use crate::compositor::resources::{DEFAULT_SOLID_REGION_CAPACITY, InstanceBuffer};

/// Text queued for rendering via the high-level `text()` API.
///
/// Requires the `text` feature.
#[cfg(feature = "text")]
#[derive(Clone)]
pub struct QueuedText {
    /// The text content to render.
    pub content: String,
    /// Per-range style overrides over UTF-8 byte ranges of [`content`](Self::content).
    ///
    /// Empty for uniform plain text.
    pub spans: Vec<crate::api::StyledSpan>,
    /// Position [x, y] in logical pixels.
    pub position: [f32; 2],
    /// Z-index for depth ordering (cumulative from view hierarchy).
    ///
    /// Text respects the same z-ordering as quads, enabling proper layering
    /// for modals, tooltips, and other overlay UI that contains text.
    pub z_index: f32,
    /// Font size in logical pixels.
    pub font_size: f32,
    /// Line height in logical pixels.
    pub line_height: f32,
    /// Text color (used when style is None).
    pub color: Color,
    /// The solid colour the text is drawn over, where it is known; `None`
    /// has one assumed from the ink. Read only where the target blends in
    /// linear light (see [`QueuedText::blend_paper`]).
    pub paper: Option<Color>,
    /// Maximum width for text wrapping (None = no wrapping).
    pub max_width: Option<f32>,
    /// Whether to use SDF rendering for resolution-independent scaling.
    ///
    /// When true, text is rendered using MTSDF (Multi-channel Signed Distance Fields),
    /// which remains sharp at any size. Ideal for:
    /// - Animated text with size changes
    /// - Zoom features
    /// - Headlines and titles
    ///
    /// When false (default), text uses raster rendering which is more memory-efficient
    /// but requires caching each unique size.
    //
    // Read only under the `text-sdf` feature, which routes scalable text to the
    // SDF pipeline. Carried in every build so the text-builder and layout APIs
    // stay feature-independent; without `text-sdf`, scalable text falls back to
    // raster and this flag goes unread.
    #[cfg_attr(not(feature = "text-sdf"), allow(dead_code))]
    pub scalable: bool,
    /// Optional text style with effects (shadow, outline, transform).
    ///
    /// When set, enables styled text rendering with drop shadows, outlines,
    /// and transforms. When None, uses simple color-only rendering.
    pub style: Option<crate::text::TextStyle>,
    /// Optional clip bounds [x, y, width, height] for scroll containers.
    ///
    /// When set, text glyphs are clipped to these bounds. Used for
    /// scrollable text areas where content extends beyond visible region.
    pub clip_bounds: Option<[f32; 4]>,
    /// Optional vibrant text configuration for backdrop-adaptive rendering.
    ///
    /// When set, text color automatically adapts based on the luminance of
    /// the backdrop behind it (adaptive vibrancy). This requires the
    /// backdrop blur system to be enabled.
    pub vibrant: Option<VibrantTextConfig>,
    /// Render layer for backdrop blur partitioning.
    ///
    /// Defaults to `Background`. Auto-promoted to `Foreground` by
    /// `SortedRenderData::from_items()` when above the foreground z-threshold,
    /// or set explicitly by `render_with_auto_backdrop` for text above the
    /// backdrop blur boundary.
    pub render_layer: RenderLayer,
    /// Font family name (None = system default).
    pub font_family: Option<String>,
    /// Letter spacing (tracking) in logical pixels.
    pub letter_spacing: f32,
    /// Font weight as numeric value (100-900). None = default (400/Normal).
    pub font_weight: Option<u16>,
    /// Font style (Normal, Italic, Oblique). None = default (Normal).
    pub font_style: Option<crate::api::FontStyle>,
    /// OpenType font features. None = font defaults.
    pub font_features: Option<crate::api::FontFeatures>,
    /// Variable font axis overrides (`wght`, `opsz`, `wdth`, etc.).
    pub font_variations: Option<crate::api::FontVariations>,
    /// Subtree scale for GPU-level glyph scaling.
    ///
    /// When != 1.0, glyph quad positions/sizes are scaled relative to the
    /// text origin after shaping. This keeps the glyph atlas stable during
    /// zoom (text is shaped at the base font_size, then scaled on the GPU).
    pub text_scale: f32,
    /// Planar 2D clockwise rotation in radians about `position`, accumulated
    /// from the text view and any rotated ancestors. Default is `0.0`.
    pub rotation: f32,
    /// Text overflow mode for ellipsizing.
    ///
    /// When set to `Ellipsis` or `MiddleEllipsis`, truncation with `…` is
    /// applied to the shaped buffer before rasterization.
    pub overflow: crate::api::TextOverflow,
    /// Key of the scroll container this text belongs to, if any.
    pub scroll_container_key: Option<std::sync::Arc<str>>,
    /// Identity of the `filter` layer this text belongs to, if any
    /// ([`crate::layout::FilterRegion::identity`]). When set, the compositor
    /// renders this glyph into that filter layer's offscreen RTT (before the
    /// chain) so it blurs with the layer's quads. Carried over from
    /// [`crate::layout::PositionedText::filter_layer`].
    pub filter_layer: Option<u64>,
    /// Identity of the [`IsolatedLayer`](crate::layout::IsolatedLayer) this
    /// text belongs to, if any. When set, the compositor renders this glyph
    /// into that layer's offscreen target so it flattens with the layer's
    /// quads and takes the layer's weight in the sum. Carried over from
    /// [`crate::layout::PositionedText::isolated_layer`].
    pub isolated_layer: Option<u64>,
    /// Which screen of an in-flight transition this glyph belongs to. When
    /// set, the compositor renders it into that screen's own target rather
    /// than into the scene. Carried over from
    /// [`crate::layout::PositionedText::screen_layer`].
    pub screen_layer: Option<u8>,
    /// Which tree overlay phase this glyph belongs to (`None` for the main
    /// tree, screen transitions, and shared elements). Routing by tag rather
    /// than z-band lets text-only overlays create their phase and keeps
    /// high-z main-tree text in the main phase.
    pub overlay_index: Option<usize>,
    /// The view's own key, if set. Used as the preferred cache key for
    /// text hit-testing so widgets can look up click-to-position results
    /// by the key they assigned to the text view.
    pub view_key: Option<std::sync::Arc<str>>,
    /// For edited text a view tree laid out, the published identity of the
    /// view holding it: its tree's layer and its key, which a rebuild and a
    /// cached scene's replay both keep, where a `ViewId` is renumbered. The
    /// text's layout is recorded under it, for the field holding the text to
    /// publish; only the desktop AccessKit bridge reads it.
    #[cfg_attr(
        not(all(feature = "a11y", not(target_arch = "wasm32"))),
        allow(dead_code)
    )]
    pub edit_text_id: Option<crate::a11y::PublishedNodeId>,
    /// Text editing decorations (caret, selection).
    /// Propagated from the view tree; the compositor uses this to emit
    /// caret and selection quads from the shaped text buffer.
    pub edit_info: Option<crate::api::text_content::TextEditInfo>,
    /// Resolved inline direction of the owning view (defaults to LTR).
    pub direction: crate::api::ResolvedDirection,
    /// Resolved logical horizontal text alignment (`Start`, `Center`, `End`).
    pub align: crate::api::TextAlign,
    /// Explicit paragraph base direction passed to text shaping (`None` = auto).
    pub(crate) paragraph_direction: Option<crate::api::ResolvedDirection>,
    /// When `true`, horizontal alignment is applied per line inside the shaped
    /// buffer; when `false`, `position[0]` already aligns the single-line run
    /// and the buffer anchors glyphs at `x = 0`.
    pub(crate) align_in_buffer: bool,
    /// Monotone frame-submission order from `FrameScene` so equal-`z` text and
    /// quads across separate `.view_tree()` / `.quads()` calls keep call order.
    pub(crate) call_order: u32,
    /// Optional 3D planar transform + perspective camera (logical px).
    pub(crate) plane_3d: Option<crate::math::transform3d::PlaneTransform3D>,
    /// Stack of stencil clip shapes (`Style::clip_shape`) carried over from
    /// [`crate::layout::PositionedText::clip_shapes`].
    pub(crate) clip_shapes: Vec<crate::layout::ClipRegion>,
    /// `(stencil_start, stencil_count)` range inside `background_buffer`
    /// populated by `prepare_clipped_frame` for stencil-clipped text runs.
    pub(crate) prepared_stencil_range: Option<(u32, u32)>,
}

/// The pipeline a non-vibrant text draws through.
#[cfg(feature = "text")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TextLane {
    /// Raster glyphs in the text's colour.
    Plain,
    /// Raster glyphs with a shadow, an outline or a transform.
    Styled,
    /// Distance-field glyphs, sharp at any scale.
    #[cfg(feature = "text-sdf")]
    Scalable,
}

#[cfg(feature = "text")]
impl QueuedText {
    /// Physical alignment passed to buffer layout for this queued text.
    ///
    /// Wrapped and overflowing-ellipsized items align each line inside the
    /// buffer width using `(align, direction)`. Single-line box-aligned items
    /// (`Clip` and fitting `Ellipsis`) already placed `position[0]`, so their
    /// buffer anchors glyphs at `x = 0` (`PhysicalAlign::Left`) to avoid
    /// double-offsetting RTL runs.
    pub(crate) fn buffer_align(&self) -> Option<crate::text::PhysicalAlign> {
        if self.align_in_buffer {
            Some(crate::text::PhysicalAlign::from_logical(
                self.align,
                self.direction,
            ))
        } else {
            Some(crate::text::PhysicalAlign::Left)
        }
    }

    /// The paper its glyph instances carry, [r, g, b, strength] in linear
    /// light, for text whose coverage blends in `space`. In
    /// [`BlendSpace::Srgb`](crate::backend::BlendSpace::Srgb): the stated
    /// paper in full, or the one assumed from the ink at the strength the
    /// ink allows (`math::text_blend`). In
    /// [`BlendSpace::Linear`](crate::backend::BlendSpace::Linear): no
    /// strength at all, which leaves coverage as it is.
    pub(crate) fn blend_paper(&self, space: crate::backend::BlendSpace) -> [f32; 4] {
        if space.is_linear() {
            return [0.0; 4];
        }
        if let Some(paper) = self.paper {
            return [paper.linear_r(), paper.linear_g(), paper.linear_b(), 1.0];
        }
        let ink = self.style.map_or(self.color, |style| {
            let [r, g, b, a] = style.fill;
            Color::linear(r, g, b, a)
        });
        let assumed = crate::math::text_blend::assumed_paper([
            ink.linear_r(),
            ink.linear_g(),
            ink.linear_b(),
        ]);
        let [r, g, b] = assumed.paper;
        [r, g, b, assumed.strength]
    }

    /// The lane this non-vibrant text draws through, given whether the
    /// compositor has SDF resources.
    pub(crate) fn lane(
        &self,
        #[cfg_attr(not(feature = "text-sdf"), allow(unused_variables))] sdf_ready: bool,
    ) -> TextLane {
        #[cfg(feature = "text-sdf")]
        if self.draws_scalable(sdf_ready) {
            return TextLane::Scalable;
        }
        if self.style.is_some() {
            TextLane::Styled
        } else {
            TextLane::Plain
        }
    }

    /// Whether this text draws in the scalable (SDF) lane, given whether the
    /// compositor has SDF resources: it asked to be scalable and is not
    /// vibrant, which has its own lane. Every render path routes by this.
    #[cfg(feature = "text-sdf")]
    pub(crate) fn draws_scalable(&self, sdf_ready: bool) -> bool {
        sdf_ready && self.scalable && self.vibrant.is_none()
    }
}

/// The laid-out grapheme boundaries of an edited text, for hit testing and
/// caret placement.
///
/// Recorded for the edited text ([`TextEditInfo`](crate::api::TextEditInfo)) a frame shows: by the
/// edit-decoration pass for text it draws, and from a served content layer's
/// records for text the layer's texture shows. Boundaries are stored per
/// visual row — a line that
/// wraps contributes one row per wrap — so the y coordinate selects the row
/// before x is searched within it.
#[cfg(feature = "text")]
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct TextHitCache {
    /// Absolute screen position of the text origin [x, y].
    pub text_origin: [f32; 2],
    /// Visual rows, top to bottom. Each holds grapheme boundary x-positions
    /// (logical px, relative to the text origin) paired with byte offsets,
    /// sorted by x. An empty line's row holds its start offset at x = 0.
    pub rows: Vec<Vec<(f32, usize)>>,
    /// Per-row vertical bounds `(top, height)` in logical pixels relative to
    /// `text_origin`. When empty, [`hit_test`](Self::hit_test) falls back to
    /// uniform [`line_height`](Self::line_height) steps.
    pub row_bounds: Vec<(f32, f32)>,
    /// Fallback row height in logical pixels when [`row_bounds`](Self::row_bounds) is empty.
    pub line_height: f32,
    /// Whether the text's base paragraph direction is right-to-left.
    pub rtl: bool,
}

#[cfg(feature = "text")]
impl TextHitCache {
    /// Maps window coordinates to a byte offset in the text string.
    ///
    /// The y coordinate selects the visual row, clamped to the first and
    /// last; the boundary in that row nearest to x wins. Returns `None` if
    /// the cache holds no rows.
    pub fn hit_test(&self, window_x: f32, window_y: f32) -> Option<usize> {
        let last_row = self.rows.len().checked_sub(1)?;
        let rel_y = window_y - self.text_origin[1];
        let row = if self.row_bounds.len() == self.rows.len() {
            let mut chosen = 0;
            for (idx, &(top, height)) in self.row_bounds.iter().enumerate() {
                if rel_y < top {
                    break;
                }
                chosen = idx;
                if rel_y < top + height {
                    break;
                }
            }
            chosen
        } else if self.line_height > 0.0 {
            (rel_y / self.line_height).floor().max(0.0) as usize
        } else {
            0
        };
        self.offset_in_row(row.min(last_row), window_x - self.text_origin[0])
    }

    /// The byte offset in visual row `row` nearest to `x`, which is relative
    /// to the text origin. A point midway between two boundaries takes the
    /// earlier one. Returns `None` if there is no such row.
    pub fn offset_in_row(&self, row: usize, x: f32) -> Option<usize> {
        let boundaries = self.rows.get(row)?;
        let right_i = boundaries.partition_point(|&(bx, _)| bx < x);
        let left = right_i.checked_sub(1).and_then(|i| boundaries.get(i));
        match (left, boundaries.get(right_i)) {
            (Some(&(lx, left)), Some(&(rx, right))) => {
                Some(if x - lx <= rx - x { left } else { right })
            }
            (Some(&(_, byte)), None) | (None, Some(&(_, byte))) => Some(byte),
            (None, None) => None,
        }
    }

    /// The visual row a caret at `byte_offset` is drawn on, and its x
    /// relative to the text origin.
    ///
    /// Where a line wraps, the offset that ends one row also starts the next;
    /// the caret belongs to the first, as
    /// [`TextRenderer::get_cursor_pos`](crate::text::TextRenderer::get_cursor_pos)
    /// draws it. An offset between boundaries — inside a ligature, or past
    /// the end of the text — takes the boundary before it. Returns `None` if
    /// no boundary is at or before the offset.
    pub fn caret_position(&self, byte_offset: usize) -> Option<(usize, f32)> {
        let mut before: Option<(usize, f32, usize)> = None;
        for (row, boundaries) in self.rows.iter().enumerate() {
            for &(x, byte) in boundaries {
                if byte == byte_offset {
                    return Some((row, x));
                }
                if byte < byte_offset && before.is_none_or(|(_, _, best)| byte > best) {
                    before = Some((row, x, byte));
                }
            }
        }
        before.map(|(row, x, _)| (row, x))
    }

    /// Steps one grapheme boundary visually to the left from `byte_offset`,
    /// crossing bidirectional run boundaries in visual order.
    ///
    /// At the leftmost boundary of a visual row, wraps to the adjacent row in
    /// reading order (previous row when LTR, next row when RTL). Returns
    /// `None` if the cache is empty or already at the visual boundary of the
    /// text.
    pub fn visual_step_left(&self, byte_offset: usize) -> Option<usize> {
        self.visual_step(byte_offset, -1)
    }

    /// Steps one grapheme boundary visually to the right from `byte_offset`,
    /// crossing bidirectional run boundaries in visual order.
    ///
    /// At the rightmost boundary of a visual row, wraps to the adjacent row in
    /// reading order (next row when LTR, previous row when RTL). Returns
    /// `None` if the cache is empty or already at the visual boundary of the
    /// text.
    pub fn visual_step_right(&self, byte_offset: usize) -> Option<usize> {
        self.visual_step(byte_offset, 1)
    }

    fn visual_step(&self, byte_offset: usize, delta: isize) -> Option<usize> {
        if self.rows.is_empty() || delta == 0 {
            return None;
        }
        let mut found: Option<(usize, usize)> = None;
        for (row_idx, boundaries) in self.rows.iter().enumerate() {
            if let Some(col_idx) = boundaries.iter().position(|&(_, b)| b == byte_offset) {
                found = Some((row_idx, col_idx));
                break;
            }
        }
        let (row_idx, col_idx) = found.or_else(|| {
            let mut best: Option<(usize, usize, usize)> = None;
            for (r, boundaries) in self.rows.iter().enumerate() {
                for (c, &(_, b)) in boundaries.iter().enumerate() {
                    if b <= byte_offset && best.is_none_or(|(_, _, best_b)| b >= best_b) {
                        best = Some((r, c, b));
                    }
                }
            }
            best.map(|(r, c, _)| (r, c))
        })?;
        let row = self.rows.get(row_idx)?;
        if delta < 0 {
            if let Some(prev) = col_idx.checked_sub(1) {
                return row.get(prev).map(|&(_, b)| b);
            }
            let target_row = if self.rtl {
                row_idx + 1
            } else {
                row_idx.checked_sub(1)?
            };
            self.rows.get(target_row)?.last().map(|&(_, b)| b)
        } else {
            if let Some(&(_, b)) = row.get(col_idx + 1) {
                return Some(b);
            }
            let target_row = if self.rtl {
                row_idx.checked_sub(1)?
            } else {
                row_idx + 1
            };
            self.rows.get(target_row)?.first().map(|&(_, b)| b)
        }
    }
}

/// What a frame keeps of one edited text it shows, beyond its pixels: the
/// rows click-to-position searches, the caret the IME anchors to, and the
/// layout assistive technology reads.
///
/// A frame that serves a scroll container from its cached texture never walks
/// the text inside it, so the container's cache entry keeps the records its
/// render made, and the frame files them again where the blit puts the
/// texture.
#[cfg(feature = "text")]
#[derive(Debug, Clone)]
pub(crate) struct EditTextRecord {
    /// The key click-to-position finds the text by.
    pub hit_key: String,
    /// The text's grapheme boundaries, for click-to-position.
    pub hit: TextHitCache,
    /// The caret's rect, when the text shows one.
    pub caret: Option<crate::layout::Rect>,
    /// Logical window-space edge rects `(start, end)` for a non-empty text
    /// selection, in logical text order (`anchor.min(active)` .. `anchor.max(active)`).
    pub selection_endpoints: Option<(crate::layout::Rect, crate::layout::Rect)>,
    /// The text's layout, filed under the published identity of the view
    /// holding it.
    #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
    pub layout: Option<(
        crate::a11y::PublishedNodeId,
        crate::a11y::text_layout::EditTextLayout,
    )>,
}

#[cfg(feature = "text")]
impl EditTextRecord {
    /// The record moved by `(dx, dy)` logical pixels.
    pub fn moved(&self, dx: f32, dy: f32) -> Self {
        let mut moved = self.clone();
        moved.hit.text_origin[0] += dx;
        moved.hit.text_origin[1] += dy;
        if let Some(caret) = &mut moved.caret {
            caret.x += dx;
            caret.y += dy;
        }
        if let Some((start, end)) = &mut moved.selection_endpoints {
            start.x += dx;
            start.y += dy;
            end.x += dx;
            end.y += dy;
        }
        #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
        if let Some((_, layout)) = &mut moved.layout {
            layout.translate(dx, dy);
        }
        moved
    }

    /// Files the record among the frame's records of the text it shows. A
    /// caret replaces any filed before it; a layout whose identity is already
    /// filed keeps the first (the outgoing and incoming screens of a
    /// transition can draw one key twice, and the tree's own walk comes
    /// first).
    pub fn file(self, state: &mut CompositorState) {
        if let Some(endpoints) = self.selection_endpoints {
            state
                .text
                .text_selection_endpoints
                .insert(self.hit_key.clone(), endpoints);
            state.text.ime_selection_rects = Some(endpoints);
        }
        state.text.text_hit_caches.insert(self.hit_key, self.hit);
        if let Some(caret) = self.caret {
            state.text.ime_caret_rect = Some(caret);
        }
        #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
        if let Some((id, layout)) = self.layout {
            state.edit_text_layouts.entry(id).or_insert(layout);
        }
    }
}

#[cfg(all(test, feature = "text"))]
mod text_hit_cache_tests {
    use super::TextHitCache;

    fn single_line_cache() -> TextHitCache {
        // "Hello" — 5 grapheme boundaries at x=0,10,20,30,40 + end at 50
        TextHitCache {
            text_origin: [100.0, 200.0],
            rows: vec![vec![
                (0.0, 0),
                (10.0, 1),
                (20.0, 2),
                (30.0, 3),
                (40.0, 4),
                (50.0, 5),
            ]],
            row_bounds: Vec::new(),
            line_height: 20.0,
            rtl: false,
        }
    }

    fn multi_line_cache() -> TextHitCache {
        // Line 0: "Hi" — bytes 0..2, line 1: "World" — bytes 3..8
        TextHitCache {
            text_origin: [50.0, 100.0],
            rows: vec![
                vec![(0.0, 0), (10.0, 1), (20.0, 2)],
                vec![
                    (0.0, 3),
                    (12.0, 4),
                    (24.0, 5),
                    (36.0, 6),
                    (48.0, 7),
                    (60.0, 8),
                ],
            ],
            row_bounds: Vec::new(),
            line_height: 18.0,
            rtl: false,
        }
    }

    /// "ab cd" wrapped after the space: row 0 is "ab " (bytes 0..3), row 1
    /// is "cd" (bytes 3..5). Byte 3 ends row 0 and starts row 1.
    fn wrapped_cache() -> TextHitCache {
        TextHitCache {
            text_origin: [0.0, 0.0],
            rows: vec![
                vec![(0.0, 0), (10.0, 1), (20.0, 2), (25.0, 3)],
                vec![(0.0, 3), (10.0, 4), (20.0, 5)],
            ],
            row_bounds: Vec::new(),
            line_height: 20.0,
            rtl: false,
        }
    }

    #[test]
    fn hit_test_single_line_exact() {
        let cache = single_line_cache();
        // Click exactly on grapheme boundary at x=20 (byte 2)
        assert_eq!(cache.hit_test(120.0, 210.0), Some(2));
    }

    #[test]
    fn hit_test_single_line_between() {
        let cache = single_line_cache();
        // Click between boundaries at x=14 — closer to 10 (byte 1) than 20 (byte 2)
        assert_eq!(cache.hit_test(114.0, 210.0), Some(1));
        // Click at x=16 — closer to 20 (byte 2)
        assert_eq!(cache.hit_test(116.0, 210.0), Some(2));
        // Midway takes the earlier boundary
        assert_eq!(cache.hit_test(115.0, 210.0), Some(1));
    }

    #[test]
    fn hit_test_single_line_before_start() {
        let cache = single_line_cache();
        assert_eq!(cache.hit_test(90.0, 210.0), Some(0));
    }

    #[test]
    fn hit_test_single_line_after_end() {
        let cache = single_line_cache();
        assert_eq!(cache.hit_test(200.0, 210.0), Some(5));
    }

    #[test]
    fn hit_test_multiline_selects_correct_line() {
        let cache = multi_line_cache();
        // Click on line 0 (y < 18): x=5 → nearest is byte 0 or 1
        assert_eq!(cache.hit_test(55.0, 108.0), Some(0));
        // Click on line 1 (y >= 18): x=5 → nearest is byte 3 (start of "World")
        assert_eq!(cache.hit_test(55.0, 120.0), Some(3));
    }

    #[test]
    fn hit_test_multiline_same_x_different_lines() {
        let cache = multi_line_cache();
        // x=10 on line 0 → byte 1 ("i" in "Hi")
        assert_eq!(cache.hit_test(60.0, 108.0), Some(1));
        // x=10 on line 1 → byte 4, whose boundary is 2 px away (byte 3 is 10 px)
        assert_eq!(cache.hit_test(60.0, 120.0), Some(4));
    }

    #[test]
    fn hit_test_clamps_to_last_line() {
        let cache = multi_line_cache();
        // Click far below text — should clamp to last line
        assert_eq!(cache.hit_test(50.0, 500.0), Some(3));
    }

    #[test]
    fn hit_test_above_text_clamps_to_first_row() {
        let cache = multi_line_cache();
        assert_eq!(cache.hit_test(70.0, 0.0), Some(2));
    }

    #[test]
    fn hit_test_empty_cache() {
        let cache = TextHitCache {
            text_origin: [0.0, 0.0],
            rows: vec![],
            row_bounds: Vec::new(),
            line_height: 20.0,
            rtl: false,
        };
        assert_eq!(cache.hit_test(10.0, 10.0), None);
        assert_eq!(cache.caret_position(0), None);
    }

    #[test]
    fn hit_test_on_an_empty_line_lands_on_it() {
        // "hello\n\nworld": the blank line is its own row, holding its start.
        let cache = TextHitCache {
            text_origin: [0.0, 0.0],
            rows: vec![
                vec![(0.0, 0), (10.0, 5)],
                vec![(0.0, 6)],
                vec![(0.0, 7), (10.0, 12)],
            ],
            row_bounds: Vec::new(),
            line_height: 20.0,
            rtl: false,
        };
        assert_eq!(cache.hit_test(5.0, 25.0), Some(6));
        assert_eq!(cache.hit_test(80.0, 25.0), Some(6));
    }

    #[test]
    fn hit_test_on_a_wrapped_row_resolves_within_that_row() {
        let cache = wrapped_cache();
        // The second visual row of the same line, not the first.
        assert_eq!(cache.hit_test(11.0, 30.0), Some(4));
        assert_eq!(cache.hit_test(100.0, 30.0), Some(5));
        assert_eq!(cache.hit_test(100.0, 10.0), Some(3));
    }

    #[test]
    fn offset_in_row_rejects_a_missing_row() {
        assert_eq!(wrapped_cache().offset_in_row(2, 0.0), None);
        assert_eq!(wrapped_cache().offset_in_row(1, 0.0), Some(3));
    }

    #[test]
    fn caret_position_finds_row_and_x() {
        let cache = multi_line_cache();
        assert_eq!(cache.caret_position(0), Some((0, 0.0)));
        assert_eq!(cache.caret_position(2), Some((0, 20.0)));
        assert_eq!(cache.caret_position(5), Some((1, 24.0)));
    }

    #[test]
    fn caret_position_at_a_wrap_is_on_the_earlier_row() {
        assert_eq!(wrapped_cache().caret_position(3), Some((0, 25.0)));
        assert_eq!(wrapped_cache().caret_position(4), Some((1, 10.0)));
    }

    #[test]
    fn caret_position_between_boundaries_takes_the_one_before() {
        // A two-byte cluster: no boundary at byte 1.
        let cache = TextHitCache {
            text_origin: [0.0, 0.0],
            rows: vec![vec![(0.0, 0), (10.0, 2), (20.0, 3)]],
            row_bounds: Vec::new(),
            line_height: 20.0,
            rtl: false,
        };
        assert_eq!(cache.caret_position(1), Some((0, 0.0)));
        assert_eq!(cache.caret_position(99), Some((0, 20.0)));
    }

    #[test]
    fn hit_test_uses_mixed_height_row_bounds() {
        // Row 0 is 36px tall (0..36), Row 1 is 16px tall (36..52).
        let cache = TextHitCache {
            text_origin: [10.0, 20.0],
            rows: vec![
                vec![(0.0, 0), (20.0, 1), (40.0, 2)],
                vec![(0.0, 3), (10.0, 4), (20.0, 5)],
            ],
            row_bounds: vec![(0.0, 36.0), (36.0, 16.0)],
            line_height: 16.0,
            rtl: false,
        };
        // y = 48 => local_y = 28, which falls in row 0 (0..36), NOT row 1!
        assert_eq!(cache.hit_test(30.0, 48.0), Some(1));
        // y = 60 => local_y = 40, which falls in row 1 (36..52).
        assert_eq!(cache.hit_test(20.0, 60.0), Some(4));
        // Below all rows clamps to last row.
        assert_eq!(cache.hit_test(30.0, 120.0), Some(5));
    }

    #[test]
    fn visual_step_left_and_right_follow_rtl_and_mixed_rows() {
        // Multi-line RTL: row 0 = "שלום" (bytes 0..8, visual L->R: 8,6,4,2,0),
        // row 1 = "עולם" (bytes 9..17, visual L->R: 17,15,13,11,9).
        let rtl_cache = TextHitCache {
            text_origin: [0.0, 0.0],
            rows: vec![
                vec![(160.0, 8), (170.0, 6), (180.0, 4), (190.0, 2), (200.0, 0)],
                vec![
                    (160.0, 17),
                    (170.0, 15),
                    (180.0, 13),
                    (190.0, 11),
                    (200.0, 9),
                ],
            ],
            row_bounds: Vec::new(),
            line_height: 20.0,
            rtl: true,
        };
        assert_eq!(rtl_cache.visual_step_left(0), Some(2));
        assert_eq!(rtl_cache.visual_step_left(2), Some(4));
        assert_eq!(rtl_cache.visual_step_left(8), Some(9));
        assert_eq!(rtl_cache.visual_step_right(9), Some(8));
        assert_eq!(rtl_cache.visual_step_right(0), None);
        assert_eq!(rtl_cache.visual_step_left(17), None);
    }
}

/// Default buffer capacity for quad instances
pub const DEFAULT_BUFFER_CAPACITY: usize = 1024;

/// Largest compact-instance batch that uses per-instance delta diffing on the
/// flat render path. Past this count, comparing and cloning the previous-frame
/// mirror costs more CPU memory traffic than uploading the contiguous buffer
/// directly.
pub(crate) const DELTA_UPLOAD_MAX_INSTANCES: usize = 8_192;

/// Minimum scale factor to prevent division by zero in coordinate transforms.
///
/// This value is chosen to be small enough to never affect normal rendering
/// (no display has 1000:1 logical-to-physical ratio) while preventing
/// floating-point edge cases. Scale factors below this are clamped.
pub const MIN_SCALE_FACTOR: f32 = 0.001;

/// Epsilon for scale factor comparisons.
///
/// Used when checking if scaling is needed (i.e., scale factor differs from 1.0).
/// This matches `MIN_SCALE_FACTOR` to ensure consistent behavior.
pub const SCALE_FACTOR_EPSILON: f32 = 0.001;

/// Cached blur result for a single backdrop region.
///
/// Stored across frames to avoid re-executing blur passes when the source
/// content hasn't changed. Invalidated when damage overlaps the region's
/// source area, blur parameters change, or the region moves.
#[derive(Debug, Clone, PartialEq)]
pub struct BlurCacheEntry {
    /// Whether the blur result is in buffer A (true) or buffer B (false).
    pub result_in_a: bool,
    /// Blur algorithm used to produce this result.
    pub algorithm: BlurAlgorithm,
    /// Blur radius used to produce this result.
    pub radius: f32,
    pub filter_space: crate::backend::BlendSpace,
    /// Blit source rect (UV coordinates) used to sample the scene.
    /// Invalidated if the region moves, since the source area changes.
    pub source_rect: [f32; 4],
    /// Destination placement `[x, y, width, height]` inside the pool slot (`[0.0; 4]` when full-slot).
    pub dest_rect: [f32; 4],
    /// The ramp the result was resolved with, if any.
    pub progressive: Option<crate::compositor::backdrop::ProgressiveBackdrop>,
    /// Slot texels per logical pixel the blur ran at.
    pub texel_scale: f32,
    /// Whether the blur captured the persistent main scene (`true`) rather than an offscreen layer.
    pub source_is_scene: bool,
    /// Index in `SceneDamageState::prev_items` strictly preceding this region's backdrop pass.
    pub scene_item_cut: usize,
    /// Frame number on which this blur slot was last rendered.
    pub generation: u64,
}

// ---------------------------------------------------------------------------
// Delta upload tracking (Phase 11: Persistent Instance Buffer)
// ---------------------------------------------------------------------------

// Re-export DeltaUploadStats from resources where the implementation lives.
pub use super::resources::DeltaUploadStats;

/// Stores the most recent delta upload statistics for the public API.
///
/// The actual delta comparison and upload logic lives in [`InstanceBuffer::upload_delta`].
/// This tracker simply holds the stats from the last upload so callers can query
/// bandwidth usage via [`Compositor::delta_upload_stats()`].
pub(crate) struct DeltaUploadTracker {
    /// Upload statistics from the most recent frame.
    pub stats: DeltaUploadStats,
}

impl DeltaUploadTracker {
    pub fn new() -> Self {
        Self {
            stats: DeltaUploadStats::default(),
        }
    }
}

/// Per-frame text rendering state owned by [`CompositorState`].
///
/// Collapsed to a zero-sized stub when the `text` feature is disabled so
/// compositor initialization, frame resets, and IME queries stay unconditional.
#[cfg(feature = "text")]
pub(crate) struct TextState {
    /// Reusable buffer for scaled text instances (avoids per-frame allocations)
    pub scaled_text_buffer: Vec<TextInstance>,

    /// Reusable buffer for scaled styled text instances (shadow/outline effects)
    pub scaled_styled_text_buffer: Vec<crate::backend::buffers::StyledTextInstance>,

    /// Reusable buffer for scaled vibrant text instances (backdrop-adaptive)
    pub scaled_vibrant_text_buffer: Vec<TextInstance>,

    /// Reusable buffer for scaled RGBA color glyph instances (emoji, COLR, CBDT/sbix)
    pub scaled_color_text_buffer: Vec<TextInstance>,

    /// Reusable buffer for accumulated SDF (scalable) text instances — the
    /// clipped path's fourth text lane, mirroring
    /// [`scaled_text_buffer`](Self::scaled_text_buffer).
    #[cfg(feature = "text-sdf")]
    pub scaled_sdf_text_buffer: Vec<crate::backend::buffers::SdfTextInstance>,

    /// Queued text for high-level text API.
    /// Text is added via `compositor.text().queue()` and rendered in `render()`.
    pub queued_text: Vec<QueuedText>,

    /// The space glyph coverage is blended in (see
    /// [`Compositor::set_text_blend_space`](crate::compositor::Compositor::set_text_blend_space)).
    pub text_blend_space: crate::backend::BlendSpace,

    /// The platform contrast curve applied to monochrome glyph coverage (see
    /// [`Compositor::set_glyph_contrast`](crate::compositor::Compositor::set_glyph_contrast)).
    pub glyph_contrast: crate::text::GlyphContrast,

    /// Hit-test caches for the edited text the frame shows, keyed by the text
    /// content's view key: filed by the edit-decoration pass and by served
    /// content layers (`EditTextRecord`), cleared at the start of each frame.
    pub text_hit_caches: std::collections::HashMap<String, TextHitCache>,

    /// The records this frame's edited texts made, by the scroll container
    /// whose content layer each was drawn into, for the container's cache
    /// entry to keep when it renders. Populated and cleared with
    /// `text_hit_caches`.
    pub(crate) edit_text_in_containers: std::collections::HashMap<String, Vec<EditTextRecord>>,

    /// Caret rectangle of the editable text rendered this frame, in logical
    /// window coordinates — the anchor platform IMEs place their candidate
    /// window at. Filed with the hit caches (even on blink-off frames) and
    /// cleared with them. At most one editable shows a caret at a time; if
    /// several do, the last filed wins.
    pub ime_caret_rect: Option<crate::layout::Rect>,

    /// Start and end edge rectangles of the active text selection rendered
    /// this frame, in logical window coordinates. Filed and cleared alongside
    /// [`ime_caret_rect`](Self::ime_caret_rect).
    pub ime_selection_rects: Option<(crate::layout::Rect, crate::layout::Rect)>,

    /// Per-key logical window-space selection endpoint rects `(start, end)`
    /// for every keyed text item with a non-empty selection rendered this frame.
    pub text_selection_endpoints:
        std::collections::HashMap<String, (crate::layout::Rect, crate::layout::Rect)>,

    /// Cache for text instance generation results (Phase 5 optimization).
    /// Stores `Vec<TextInstance>` / `Vec<StyledTextInstance>` keyed by content hash,
    /// skipping `prepare_buffer()` on cache hits.
    pub text_instance_cache: crate::text::instance_cache::TextInstanceCache,
}

/// Zero-sized stub for [`CompositorState::text`] when the `text` feature is
/// disabled.
#[cfg(not(feature = "text"))]
pub(crate) struct TextState;

#[cfg(feature = "text")]
impl TextState {
    /// Creates default per-frame text state with preallocated scratch buffers.
    pub(crate) fn new() -> Self {
        Self {
            scaled_text_buffer: Vec::with_capacity(256),
            scaled_styled_text_buffer: Vec::with_capacity(256),
            scaled_vibrant_text_buffer: Vec::with_capacity(256),
            scaled_color_text_buffer: Vec::new(),
            #[cfg(feature = "text-sdf")]
            scaled_sdf_text_buffer: Vec::with_capacity(256),
            queued_text: Vec::new(),
            text_blend_space: crate::backend::BlendSpace::Srgb,
            glyph_contrast: crate::text::GlyphContrast::default(),
            text_hit_caches: std::collections::HashMap::new(),
            edit_text_in_containers: std::collections::HashMap::new(),
            ime_caret_rect: None,
            ime_selection_rects: None,
            text_selection_endpoints: std::collections::HashMap::new(),
            text_instance_cache: crate::text::instance_cache::TextInstanceCache::new(),
        }
    }

    /// Resets per-frame scaled text instance scratch buffers and advances the
    /// text instance cache frame counter.
    pub(crate) fn begin_frame(&mut self) {
        self.scaled_text_buffer.clear();
        self.scaled_styled_text_buffer.clear();
        self.scaled_vibrant_text_buffer.clear();
        self.scaled_color_text_buffer.clear();
        #[cfg(feature = "text-sdf")]
        self.scaled_sdf_text_buffer.clear();
        self.text_instance_cache.advance_frame();
    }

    /// Returns true if any queued text belongs to the lifted layer-overlay
    /// phase.
    #[inline]
    pub(crate) fn has_layer_overlay_text(&self) -> bool {
        self.queued_text
            .iter()
            .any(crate::compositor::layer_overlay::is_layer_overlay_text)
    }

    /// Overlay phase indices claimed by queued text that renders in a tree
    /// overlay phase (not carved into a filter/isolated layer or lifted to the
    /// layer-overlay phase).
    pub(crate) fn overlay_phase_indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.queued_text.iter().filter_map(|t| {
            if !crate::compositor::clip_planning::is_filter_carved_text(t)
                && !crate::compositor::clip_planning::is_isolation_carved_text(t)
                && !crate::compositor::layer_overlay::is_layer_overlay_text(t)
            {
                t.overlay_index
            } else {
                None
            }
        })
    }

    /// Returns the number of text items currently queued for this frame.
    #[inline]
    pub(crate) fn queued_len(&self) -> usize {
        self.queued_text.len()
    }

    /// Promotes queued background texts above `min_backdrop_z` to the
    /// foreground layer so they draw sharp over blurred backdrops.
    pub(crate) fn promote_queued_above(&mut self, min_backdrop_z: f32) {
        for text in &mut self.queued_text {
            if text.z_index > min_backdrop_z && text.render_layer == RenderLayer::Background {
                text.render_layer = RenderLayer::Foreground;
            }
        }
    }

    /// Clears per-frame edit hit-test caches, selection endpoints, and IME
    /// anchors before recording a new frame's edited text.
    pub(crate) fn clear_edit_records(&mut self) {
        self.text_hit_caches.clear();
        self.text_selection_endpoints.clear();
        self.edit_text_in_containers.clear();
        self.ime_caret_rect = None;
        self.ime_selection_rects = None;
    }

    /// Returns the caret rectangle recorded for this frame, if any.
    #[inline]
    pub(crate) fn ime_caret_rect(&self) -> Option<crate::layout::Rect> {
        self.ime_caret_rect
    }

    /// Returns the active selection endpoint rectangles recorded for this
    /// frame, if any.
    #[inline]
    pub(crate) fn ime_selection_rects(&self) -> Option<(crate::layout::Rect, crate::layout::Rect)> {
        self.ime_selection_rects
    }

    /// Returns the selection endpoint rectangles recorded for `key`, if any.
    #[inline]
    pub(crate) fn text_selection_endpoints(
        &self,
        key: &str,
    ) -> Option<(crate::layout::Rect, crate::layout::Rect)> {
        self.text_selection_endpoints.get(key).copied()
    }
}

#[cfg(not(feature = "text"))]
impl TextState {
    #[inline]
    pub(crate) fn new() -> Self {
        Self
    }

    #[inline]
    pub(crate) fn has_layer_overlay_text(&self) -> bool {
        false
    }

    #[inline]
    pub(crate) fn overlay_phase_indices(&self) -> std::iter::Empty<usize> {
        std::iter::empty()
    }

    #[inline]
    pub(crate) fn queued_len(&self) -> usize {
        0
    }

    #[inline]
    pub(crate) fn promote_queued_above(&mut self, _min_backdrop_z: f32) {}

    #[inline]
    pub(crate) fn ime_caret_rect(&self) -> Option<crate::layout::Rect> {
        None
    }

    #[inline]
    pub(crate) fn ime_selection_rects(&self) -> Option<(crate::layout::Rect, crate::layout::Rect)> {
        None
    }

    #[inline]
    pub(crate) fn text_selection_endpoints(
        &self,
        _key: &str,
    ) -> Option<(crate::layout::Rect, crate::layout::Rect)> {
        None
    }
}

/// Mutable per-frame state owned by the compositor.
///
/// This state can be mutated independently from GPU resources, enabling
/// clean borrowing patterns in the render path. For example, we can
/// mutate `scaled_quad_buffer` while holding an immutable reference to
/// pipeline resources.
///
/// # Buffer Pooling
///
/// The `scaled_quad_buffer` and `text.scaled_text_buffer` are reused across
/// frames to avoid per-frame allocations. This significantly reduces
/// allocation overhead at high refresh rates (120Hz+).
pub struct CompositorState {
    /// Physical viewport size in pixels
    pub physical_size: (u32, u32),

    /// Display scale factor (1.0 = standard, 2.0 = Retina)
    pub scale_factor: f32,

    /// Cached surface format
    pub surface_format: Option<wgpu::TextureFormat>,

    /// Surface alpha compositing mode negotiated with the swapchain.
    /// Defaults to `Opaque`; transparent windows set `PreMultiplied` or
    /// `PostMultiplied` so clears premultiply and `PostMultiplied` swapchains
    /// un-premultiply in the final pass.
    pub surface_alpha_mode: wgpu::CompositeAlphaMode,

    /// Backdrop blur effect configuration
    pub backdrop_config: BackdropConfig,

    /// The user's display preferences the frame follows: under reduced
    /// transparency every backdrop region draws its solid fallback, coloured
    /// for the colour scheme when its config names none.
    pub preferences: crate::api::SystemPreferences,

    /// Whether backdrop blur effects are enabled
    pub backdrop_enabled: bool,

    /// Active whole-frame colour filter, applied as a final post-process over
    /// the composited output (CSS `filter`-style grading: grayscale, sepia,
    /// brightness, …). `None` means no filter. Set via
    /// [`Compositor::set_output_filter`](crate::Compositor::set_output_filter).
    pub output_filter: Option<crate::api::FilterChain>,

    /// GPU instance buffer capacity for background/foreground (number of quads)
    pub buffer_capacity: usize,

    /// GPU instance buffer capacity for solid regions (accessibility fallback)
    pub solid_region_capacity: usize,

    /// Reusable buffer for scaled quad instances (avoids per-frame allocations)
    pub scaled_quad_buffer: Vec<QuadInstance>,

    /// Reusable buffer for compact instances after style extraction (avoids per-frame allocations)
    pub compact_instance_buffer: Vec<CompactInstance>,

    /// Recycled backing storage for `SortedRenderData::sorted_quads` on the flat
    /// render path, eliminating per-frame large allocations at high quad counts.
    pub(crate) sorted_quads_scratch: Vec<QuadInstance>,

    /// Per-quad submission order parallel to the flat-path quad slice, set by
    /// `FrameScene` before `render_with_auto_backdrop` and cleared after sorting.
    pub(crate) flat_quad_orders: Vec<u32>,

    /// Per-frame text rendering state (zero-sized stub when the `text` feature
    /// is disabled).
    pub(crate) text: TextState,

    /// Stored device reference (for game engine integration)
    pub stored_device: Option<Arc<wgpu::Device>>,

    /// Stored queue reference (for game engine integration)
    pub stored_queue: Option<Arc<wgpu::Queue>>,

    /// True once the per-frame registries and append cursors (materials,
    /// styles, instance buffers, uniform slots) have been prepared for the
    /// frame being built. RTT prep passes (transformed trees) record deferred
    /// render passes whose material/style slots and uniform offsets must
    /// survive until submit, so the frame must begin before the *first*
    /// registration — not at the terminal render call, whose immediate
    /// buffer writes would clobber what the recorded passes read.
    pub frame_resources_prepared: bool,

    /// Occlusion tracker for render culling optimization
    pub occlusion_tracker: Option<OcclusionTracker>,

    /// How each edited text the frame shows was drawn, by the view holding
    /// it: the runs and caret its field publishes to assistive technology.
    /// Populated and cleared with `text.text_hit_caches`.
    #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
    pub edit_text_layouts: std::collections::HashMap<
        crate::a11y::PublishedNodeId,
        crate::a11y::text_layout::EditTextLayout,
    >,

    /// Maximum number of backdrop regions for lazy pool initialization.
    /// This stores the configured value so lazy init uses the right capacity.
    pub max_backdrop_regions: usize,

    /// The last over-budget `(requested, capacity)` pair reported by
    /// [`budget_backdrop_regions`](Self::budget_backdrop_regions), so a scene
    /// that stays over budget warns once instead of once per frame. `None` once
    /// the scene fits again, which re-arms the warning.
    backdrop_budget_warned: Option<(usize, usize)>,

    /// Global min z-index for consistent normalization between quads and text.
    /// Set before rendering interleaved quads/text, read by text rendering functions.
    #[cfg_attr(not(feature = "text"), allow(dead_code))]
    pub current_min_z: Option<f32>,

    /// Global max z-index for consistent normalization between quads and text.
    /// Set before rendering interleaved quads/text, used by text rendering functions.
    pub current_max_z: Option<f32>,

    /// Feedback effect configuration.
    /// When Some, feedback effects are enabled.
    pub feedback_config: Option<FeedbackConfig>,

    /// Current feedback buffer index (0 or 1 for ping-pong).
    /// Alternates each frame to avoid read-write conflicts.
    pub feedback_buffer_index: usize,

    /// Whether feedback textures need to be cleared (first frame or reset).
    pub feedback_needs_clear: bool,

    /// Tracks which ping-pong buffer contains the blur result for each region.
    /// Key: pool region index, Value: true = result in buffer A, false = buffer B.
    /// Populated during blur execution (or from cache on cache hit).
    ///
    /// Uses HashMap instead of Vec to ensure explicit tracking - if a composite
    /// step references a region that was never blurred, we return an error
    /// instead of silently defaulting to buffer A.
    pub blur_results_in_a: HashMap<usize, bool>,

    /// Cached blur results persisted across frames.
    ///
    /// When a blur region's source content has no damage and the blur parameters
    /// haven't changed, the cached result in the RegionBlurPool textures is still
    /// valid. The executor skips the Blit+Blur passes and uses the cached result
    /// directly, saving 2-4 GPU passes per undamaged region per frame.
    ///
    /// Invalidated when:
    /// - Damage overlaps the region's source area
    /// - Blur parameters (algorithm, radius, linear_space) change
    /// - The region moves (source_rect changes)
    /// - The scale factor changes
    /// - The blur pool is resized
    pub blur_cache: HashMap<usize, BlurCacheEntry>,

    /// Validated region indices from `prepare_region_uniforms()`.
    /// These are used by the executor to call `encode_composite_with_region_index()`.
    /// Cleared and repopulated at the start of each backdrop render.
    pub region_indices: Vec<crate::backend::pipelines::RegionIndex>,

    /// Debug overlay mode (shader value). 0 = off, 1-4 = various debug modes.
    /// Written into `SdfFrameUniforms::debug_mode` each frame.
    pub debug_mode: u32,

    /// Spring-damped cursor smoothing for refractive glass highlight inertia.
    /// `None` = disabled (raw cursor position reaches shaders unmodified).
    /// Set via [`Compositor::enable_cursor_smoothing`](crate::Compositor::enable_cursor_smoothing).
    pub cursor_smoothing: Option<crate::backend::cursors::SmoothedCursor>,

    /// Delta upload statistics for the most recent frame (Phase 7).
    ///
    /// Stats are forwarded from [`InstanceBuffer::upload_delta`] after each upload.
    /// Query via [`Compositor::delta_upload_stats()`].
    pub(crate) delta_tracker: DeltaUploadTracker,

    /// What frames since the last
    /// [`take_fidelity_report`](crate::Compositor::take_fidelity_report)
    /// dropped or approximated.
    pub(crate) fidelity: super::FidelityReport,

    /// Cross-frame scene damage tracker and paint-order item diffing state.
    pub(crate) scene_damage: super::damage::SceneDamageState,
}

impl CompositorState {
    /// Creates a new state with default values.
    pub fn new(width: u32, height: u32, scale: f32) -> Self {
        Self::with_capacity(width, height, scale, DEFAULT_BUFFER_CAPACITY)
    }

    /// Creates a new state with a specific buffer capacity.
    pub fn with_capacity(width: u32, height: u32, scale: f32, buffer_capacity: usize) -> Self {
        Self {
            physical_size: (width, height),
            scale_factor: scale.max(MIN_SCALE_FACTOR),
            surface_format: None,
            surface_alpha_mode: wgpu::CompositeAlphaMode::Opaque,
            backdrop_config: BackdropConfig::default(),
            preferences: crate::api::SystemPreferences::default(),
            backdrop_enabled: true,
            output_filter: None,
            buffer_capacity,
            solid_region_capacity: DEFAULT_SOLID_REGION_CAPACITY,
            scaled_quad_buffer: Vec::with_capacity(buffer_capacity.min(4096)),
            compact_instance_buffer: Vec::with_capacity(buffer_capacity.min(4096)),
            sorted_quads_scratch: Vec::new(),
            flat_quad_orders: Vec::new(),
            text: TextState::new(),
            stored_device: None,
            stored_queue: None,
            frame_resources_prepared: false,
            occlusion_tracker: None,
            #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
            edit_text_layouts: std::collections::HashMap::new(),
            max_backdrop_regions: DEFAULT_MAX_REGIONS,
            backdrop_budget_warned: None,
            current_min_z: None,
            current_max_z: None,
            feedback_config: None,
            feedback_buffer_index: 0,
            feedback_needs_clear: true,
            blur_results_in_a: HashMap::new(),
            blur_cache: HashMap::new(),
            region_indices: Vec::new(),
            debug_mode: 0,
            cursor_smoothing: None,
            delta_tracker: DeltaUploadTracker::new(),
            fidelity: super::FidelityReport::default(),
            scene_damage: super::damage::SceneDamageState::new(width, height),
        }
    }

    /// Sets the maximum number of backdrop regions for lazy pool initialization.
    pub fn set_max_backdrop_regions(&mut self, max_regions: usize) {
        self.max_backdrop_regions = crate::compositor::clamp_max_regions(max_regions);
    }

    /// Returns how many of `requested` backdrop regions this frame may blur.
    ///
    /// A frame that asks for more regions than the blur pool can hold is not an
    /// error: the regions past the cut skip their composite and keep only their
    /// own quad. Shape, corner radii, border, and surface lighting still paint —
    /// what those panels lose is the frosting, so they read as clear glass over
    /// sharp content. A frame missing some blur beats no frame at all.
    ///
    /// Warns once per distinct over-budget `(requested, capacity)` pair rather
    /// than once per frame; a scene that comes back under budget re-arms it.
    pub fn budget_backdrop_regions(&mut self, requested: usize, capacity: usize) -> usize {
        if requested <= capacity {
            self.backdrop_budget_warned = None;
            return requested;
        }
        self.fidelity
            .note_dropped(super::Dropped::BackdropBlur, requested - capacity);

        if self.backdrop_budget_warned != Some((requested, capacity)) {
            self.backdrop_budget_warned = Some((requested, capacity));
            tracing::warn!(
                requested,
                capacity,
                unblurred = requested - capacity,
                "Backdrop regions exceed blur capacity — rendering the excess without blur. \
                 Raise it with CompositorBuilder::max_backdrop_regions() (max {}), \
                 RendererConfig::with_max_backdrop_regions(), or Compositor::set_max_backdrop_regions()",
                crate::compositor::MAX_REGIONS_LIMIT,
            );
        }

        capacity
    }

    /// Returns `data.sorted_quads`'s allocation to `sorted_quads_scratch` for
    /// reuse on the next flat frame.
    pub(crate) fn recycle_sorted_render_data(&mut self, mut data: SortedRenderData) {
        data.sorted_quads.clear();
        if data.sorted_quads.capacity() >= self.sorted_quads_scratch.capacity() {
            self.sorted_quads_scratch = data.sorted_quads;
        }
    }

    /// Fuses optional HiDPI scaling, z-normalization, style compaction, and GPU
    /// upload directly into `compact_instance_buffer` without materializing a
    /// `scaled_quad_buffer` copy.
    ///
    /// Used by the flat render path (`prepare_flat_frame`), which reads quad
    /// metadata from `SortedRenderData::sorted_quads` rather than
    /// `scaled_quad_buffer`. Past [`DELTA_UPLOAD_MAX_INSTANCES`], uploads
    /// directly via [`InstanceBuffer::upload`] instead of byte-diffing and
    /// cloning a previous-frame mirror.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn compact_and_upload_to_buffer_with_z_range(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        buffer: &mut InstanceBuffer,
        styles: &mut crate::backend::style_buffer::StyleBuffer,
        quads: &[QuadInstance],
        global_min_z: Option<f32>,
        global_max_z: Option<f32>,
    ) -> (usize, crate::backend::SyncResult) {
        if quads.is_empty() {
            let (count, stats, sync) = buffer.upload_delta(device, queue, &[]);
            self.delta_tracker.stats = stats;
            return (count, sync);
        }

        let (min_z, max_z) = match (global_min_z, global_max_z) {
            (Some(lo), Some(hi)) => (lo, hi),
            _ => {
                let mut lo = f32::INFINITY;
                let mut hi = f32::NEG_INFINITY;
                for q in quads {
                    lo = lo.min(q.position[2]);
                    hi = hi.max(q.position[2]);
                }
                (
                    global_min_z.unwrap_or(if lo.is_infinite() { 0.0 } else { lo }),
                    global_max_z.unwrap_or(if hi.is_infinite() { 0.0 } else { hi }),
                )
            }
        };

        let needs_scaling = self.needs_scaling();
        let scale_factor = self.scale_factor;
        let z_range = max_z - min_z;
        let inv_z_range = if z_range > 0.0 { 0.999 / z_range } else { 0.0 };

        self.compact_instance_buffer.clear();
        self.compact_instance_buffer.reserve(quads.len());
        if needs_scaling {
            for q in quads {
                let mut scaled = q.scaled(scale_factor);
                scaled.position[2] = if inv_z_range > 0.0 {
                    (q.position[2] - min_z) * inv_z_range + 0.0005
                } else {
                    0.5
                };
                self.compact_instance_buffer.push(styles.compact(&scaled));
            }
        } else {
            for q in quads {
                let norm_z = if inv_z_range > 0.0 {
                    (q.position[2] - min_z) * inv_z_range + 0.0005
                } else {
                    0.5
                };
                self.compact_instance_buffer
                    .push(styles.compact_with_z(q, norm_z));
            }
        }

        if self.compact_instance_buffer.len() > DELTA_UPLOAD_MAX_INSTANCES {
            let (count, sync) = buffer.upload(device, queue, &self.compact_instance_buffer);
            let bytes = count as u64 * std::mem::size_of::<CompactInstance>() as u64;
            self.delta_tracker.stats = DeltaUploadStats {
                total_instances: count as u32,
                dirty_instances: count as u32,
                bytes_uploaded: bytes,
                full_upload: true,
            };
            (count, sync)
        } else {
            let (count, stats, sync) =
                buffer.upload_delta(device, queue, &self.compact_instance_buffer);
            self.delta_tracker.stats = stats;
            (count, sync)
        }
    }

    /// Like [`compact_and_upload_to_buffer_with_z_range`](Self::compact_and_upload_to_buffer_with_z_range),
    /// staging changed bytes through `uploader` onto `encoder`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn compact_and_upload_to_buffer_with_z_range_staged(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        uploader: &mut crate::backend::staging::StagingUploader,
        buffer: &mut InstanceBuffer,
        styles: &mut crate::backend::style_buffer::StyleBuffer,
        quads: &[QuadInstance],
        global_min_z: Option<f32>,
        global_max_z: Option<f32>,
    ) -> (usize, crate::backend::SyncResult) {
        if quads.is_empty() {
            let (count, stats, sync) =
                buffer.upload_delta_staged(device, queue, encoder, uploader, &[]);
            self.delta_tracker.stats = stats;
            return (count, sync);
        }

        let (min_z, max_z) = match (global_min_z, global_max_z) {
            (Some(lo), Some(hi)) => (lo, hi),
            _ => {
                let mut lo = f32::INFINITY;
                let mut hi = f32::NEG_INFINITY;
                for q in quads {
                    lo = lo.min(q.position[2]);
                    hi = hi.max(q.position[2]);
                }
                (
                    global_min_z.unwrap_or(if lo.is_infinite() { 0.0 } else { lo }),
                    global_max_z.unwrap_or(if hi.is_infinite() { 0.0 } else { hi }),
                )
            }
        };

        let needs_scaling = self.needs_scaling();
        let scale_factor = self.scale_factor;
        let z_range = max_z - min_z;
        let inv_z_range = if z_range > 0.0 { 0.999 / z_range } else { 0.0 };

        self.compact_instance_buffer.clear();
        self.compact_instance_buffer.reserve(quads.len());
        if needs_scaling {
            for q in quads {
                let mut scaled = q.scaled(scale_factor);
                scaled.position[2] = if inv_z_range > 0.0 {
                    (q.position[2] - min_z) * inv_z_range + 0.0005
                } else {
                    0.5
                };
                self.compact_instance_buffer.push(styles.compact(&scaled));
            }
        } else {
            for q in quads {
                let norm_z = if inv_z_range > 0.0 {
                    (q.position[2] - min_z) * inv_z_range + 0.0005
                } else {
                    0.5
                };
                self.compact_instance_buffer
                    .push(styles.compact_with_z(q, norm_z));
            }
        }

        if self.compact_instance_buffer.len() > DELTA_UPLOAD_MAX_INSTANCES {
            let (count, sync) = buffer.upload_staged(
                device,
                queue,
                encoder,
                uploader,
                &self.compact_instance_buffer,
            );
            let bytes = count as u64 * std::mem::size_of::<CompactInstance>() as u64;
            self.delta_tracker.stats = DeltaUploadStats {
                total_instances: count as u32,
                dirty_instances: count as u32,
                bytes_uploaded: bytes,
                full_upload: true,
            };
            (count, sync)
        } else {
            let (count, stats, sync) = buffer.upload_delta_staged(
                device,
                queue,
                encoder,
                uploader,
                &self.compact_instance_buffer,
            );
            self.delta_tracker.stats = stats;
            (count, sync)
        }
    }

    /// Scales quad instances for HiDPI and uploads to an InstanceBuffer with
    /// explicit z range for consistent normalization.
    ///
    /// When quads and text are interleaved, pass the global min_z and max_z from `SortedRenderData`
    /// to ensure both use the same z-normalization scale.
    ///
    /// Performs style-indexed instancing (Phase 15): extracts appearance fields into the
    /// shared `StyleBuffer` and uploads compact geometry-only instances to the vertex buffer.
    ///
    /// Returns `(instance_count, sync_result)`. `sync_result` is
    /// [`SyncResult::Reallocated`] if the buffer grew — callers holding
    /// references to the backing `wgpu::Buffer` (e.g. in bind groups) must
    /// rebuild them.
    #[allow(clippy::too_many_arguments)]
    pub fn scale_and_upload_to_buffer_with_z_range(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        buffer: &mut InstanceBuffer,
        styles: &mut crate::backend::style_buffer::StyleBuffer,
        quads: &[QuadInstance],
        global_min_z: Option<f32>,
        global_max_z: Option<f32>,
    ) -> (usize, crate::backend::SyncResult) {
        if quads.is_empty() {
            let (count, stats, sync) = buffer.upload_delta(device, queue, &[]);
            self.delta_tracker.stats = stats;
            return (count, sync);
        }

        // Use provided z range or compute from quads alone
        let min_z = global_min_z.unwrap_or_else(|| {
            quads
                .iter()
                .map(|q| q.position[2])
                .fold(f32::INFINITY, |acc, z| acc.min(z))
        });
        let max_z = global_max_z.unwrap_or_else(|| {
            quads
                .iter()
                .map(|q| q.position[2])
                .fold(f32::NEG_INFINITY, |acc, z| acc.max(z))
        });
        let min_z = if min_z.is_infinite() { 0.0 } else { min_z };
        let max_z = if max_z.is_infinite() { 0.0 } else { max_z };

        // Cache values before closure
        let needs_scaling = self.needs_scaling();
        let scale_factor = self.scale_factor;

        // Phase 15: Scale quads, extract styles, and build compact instances
        self.scaled_quad_buffer.clear();
        self.scaled_quad_buffer.extend(quads.iter().map(|q| {
            let mut scaled = if needs_scaling {
                q.scaled(scale_factor)
            } else {
                *q
            };
            // Normalize z to [0.0005, 0.9995] range to avoid GPU clipping
            // Supports negative z-indices by shifting the entire range
            scaled.position[2] = normalize_z(q.position[2], min_z, max_z);
            scaled
        }));

        // Phase 15: Extract styles and build compact instances
        self.compact_instance_buffer.clear();
        self.compact_instance_buffer
            .extend(self.scaled_quad_buffer.iter().map(|q| styles.compact(q)));

        // Delta upload: skip unchanged, partial-write dirty ranges, full-write on structural change or overflow
        let (count, stats, sync) =
            buffer.upload_delta(device, queue, &self.compact_instance_buffer);
        self.delta_tracker.stats = stats;
        (count, sync)
    }

    /// Scales and style-extracts quads like
    /// [`scale_and_upload_to_buffer_with_z_range`](Self::scale_and_upload_to_buffer_with_z_range),
    /// but **appends** them at the buffer's per-frame cursor instead of
    /// writing at offset 0.
    ///
    /// For buffers that serve several deferred render passes in one frame —
    /// the RTT loop encodes one pass per transformed tree, and
    /// buffer writes execute at submit time, so a later offset-0 write would
    /// clobber an earlier pass's instances before the GPU reads them.
    ///
    /// Returns `(base, count)`: the caller's draw range is
    /// `base..base + count`.
    #[allow(clippy::too_many_arguments)]
    pub fn scale_and_append_to_buffer(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        buffer: &mut InstanceBuffer,
        styles: &mut crate::backend::style_buffer::StyleBuffer,
        quads: &[QuadInstance],
        global_min_z: Option<f32>,
        global_max_z: Option<f32>,
    ) -> (u32, u32) {
        if quads.is_empty() {
            return (0, 0);
        }

        let min_z = global_min_z.unwrap_or_else(|| {
            quads
                .iter()
                .map(|q| q.position[2])
                .fold(f32::INFINITY, |acc, z| acc.min(z))
        });
        let max_z = global_max_z.unwrap_or_else(|| {
            quads
                .iter()
                .map(|q| q.position[2])
                .fold(f32::NEG_INFINITY, |acc, z| acc.max(z))
        });
        let min_z = if min_z.is_infinite() { 0.0 } else { min_z };
        let max_z = if max_z.is_infinite() { 0.0 } else { max_z };

        let needs_scaling = self.needs_scaling();
        let scale_factor = self.scale_factor;

        self.scaled_quad_buffer.clear();
        self.scaled_quad_buffer.extend(quads.iter().map(|q| {
            let mut scaled = if needs_scaling {
                q.scaled(scale_factor)
            } else {
                *q
            };
            scaled.position[2] = normalize_z(q.position[2], min_z, max_z);
            scaled
        }));

        self.compact_instance_buffer.clear();
        self.compact_instance_buffer
            .extend(self.scaled_quad_buffer.iter().map(|q| styles.compact(q)));

        let base = buffer
            .append_writer(device)
            .write(queue, &self.compact_instance_buffer);
        (base, self.compact_instance_buffer.len() as u32)
    }

    /// `text` in physical pixels: itself at 1x, otherwise scaled into a
    /// buffer reused frame to frame.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn scaled_text<'a>(&'a mut self, text: &'a [TextInstance]) -> &'a [TextInstance] {
        if !self.needs_scaling() {
            return text;
        }
        self.text.scaled_text_buffer.clear();
        self.text
            .scaled_text_buffer
            .extend(text.iter().map(|i| i.scaled(self.scale_factor)));
        &self.text.scaled_text_buffer
    }

    /// Returns true if HiDPI scaling is needed.
    /// Returns true if the scale factor differs from 1.0 (standard density).
    ///
    /// When true, coordinates need to be scaled for HiDPI rendering.
    #[inline]
    pub fn needs_scaling(&self) -> bool {
        (self.scale_factor - 1.0).abs() >= SCALE_FACTOR_EPSILON
    }

    /// Returns the physical width.
    // Read by the text render paths; quad paths destructure `physical_size`.
    #[cfg_attr(not(feature = "text"), allow(dead_code))]
    #[inline]
    pub fn width(&self) -> u32 {
        self.physical_size.0
    }

    /// Returns the physical height.
    #[cfg_attr(not(feature = "text"), allow(dead_code))]
    #[inline]
    pub fn height(&self) -> u32 {
        self.physical_size.1
    }
}

impl Default for CompositorState {
    fn default() -> Self {
        Self::new(800, 600, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_new_sets_physical_size() {
        let state = CompositorState::new(1920, 1080, 1.0);
        assert_eq!(state.physical_size, (1920, 1080));
    }

    #[test]
    fn state_new_sets_scale_factor() {
        let state = CompositorState::new(800, 600, 2.0);
        assert!((state.scale_factor - 2.0).abs() < SCALE_FACTOR_EPSILON);
    }

    #[test]
    fn state_scale_factor_clamped_to_positive() {
        let state = CompositorState::new(800, 600, 0.0);
        assert!(state.scale_factor > 0.0);

        let state = CompositorState::new(800, 600, -1.0);
        assert!(state.scale_factor > 0.0);
    }

    #[test]
    fn state_with_capacity() {
        let state = CompositorState::with_capacity(800, 600, 1.0, 2048);
        assert_eq!(state.buffer_capacity, 2048);
    }

    #[test]
    fn state_default() {
        let state = CompositorState::default();
        assert_eq!(state.physical_size, (800, 600));
        assert!((state.scale_factor - 1.0).abs() < SCALE_FACTOR_EPSILON);
    }

    #[test]
    fn needs_scaling_true_for_hidpi() {
        let state = CompositorState::new(800, 600, 2.0);
        assert!(state.needs_scaling());
    }

    #[test]
    fn needs_scaling_false_for_standard() {
        let state = CompositorState::new(800, 600, 1.0);
        assert!(!state.needs_scaling());
    }

    #[test]
    fn scale_factor_constants_consistent() {
        // Verify the constants are sensible
        const { assert!(MIN_SCALE_FACTOR > 0.0) };
        const { assert!(MIN_SCALE_FACTOR < 0.01) }; // Should be very small
        assert_eq!(MIN_SCALE_FACTOR, SCALE_FACTOR_EPSILON);
    }

    #[test]
    fn state_width_height_accessors() {
        let state = CompositorState::new(1280, 720, 1.0);
        assert_eq!(state.width(), 1280);
        assert_eq!(state.height(), 720);
    }

    #[test]
    fn state_needs_scaling_at_1_0() {
        let state = CompositorState::new(800, 600, 1.0);
        assert!(!state.needs_scaling());
    }

    #[test]
    fn state_needs_scaling_at_2_0() {
        let state = CompositorState::new(800, 600, 2.0);
        assert!(state.needs_scaling());
    }

    #[test]
    fn state_needs_scaling_at_0_5() {
        let state = CompositorState::new(800, 600, 0.5);
        assert!(state.needs_scaling());
    }

    #[test]
    fn state_needs_scaling_at_1_001() {
        // Just above threshold
        let state = CompositorState::new(800, 600, 1.001);
        assert!(state.needs_scaling());
    }

    #[test]
    fn state_needs_scaling_at_0_998() {
        // Below threshold - should need scaling
        let state = CompositorState::new(800, 600, 0.998);
        assert!(state.needs_scaling());
    }

    #[test]
    fn state_needs_scaling_at_0_999() {
        // 0.999 is exactly at the epsilon boundary (|0.999 - 1.0| = 0.001)
        // This is considered "close enough" to 1.0, so no scaling needed
        let state = CompositorState::new(800, 600, 0.999);
        assert!(!state.needs_scaling());
    }

    #[test]
    fn state_needs_scaling_at_1_0005() {
        // Within epsilon - should NOT need scaling
        let state = CompositorState::new(800, 600, 1.0005);
        assert!(!state.needs_scaling());
    }

    #[test]
    fn state_backdrop_enabled_by_default() {
        let state = CompositorState::new(800, 600, 1.0);
        assert!(state.backdrop_enabled);
    }

    #[test]
    fn state_occlusion_tracker_none_by_default() {
        let state = CompositorState::new(800, 600, 1.0);
        assert!(state.occlusion_tracker.is_none());
    }

    #[test]
    fn state_max_backdrop_regions_default() {
        let state = CompositorState::new(800, 600, 1.0);
        assert_eq!(state.max_backdrop_regions, DEFAULT_MAX_REGIONS);
    }

    #[test]
    fn state_set_max_backdrop_regions() {
        let mut state = CompositorState::new(800, 600, 1.0);
        state.set_max_backdrop_regions(16);
        assert_eq!(state.max_backdrop_regions, 16);
    }

    #[test]
    fn state_set_max_backdrop_regions_clamps_to_supported_range() {
        let mut state = CompositorState::new(800, 600, 1.0);

        state.set_max_backdrop_regions(0);
        assert_eq!(state.max_backdrop_regions, 1);

        state.set_max_backdrop_regions(100);
        assert_eq!(
            state.max_backdrop_regions,
            crate::compositor::MAX_REGIONS_LIMIT
        );
    }

    #[test]
    fn budget_backdrop_regions_passes_through_when_within_capacity() {
        let mut state = CompositorState::new(800, 600, 1.0);
        assert_eq!(state.budget_backdrop_regions(0, 8), 0);
        assert_eq!(state.budget_backdrop_regions(3, 8), 3);
        assert_eq!(state.budget_backdrop_regions(8, 8), 8);
    }

    #[test]
    fn budget_backdrop_regions_clamps_over_budget_scene() {
        let mut state = CompositorState::new(800, 600, 1.0);
        // Nine glass cards against the default eight-region budget: the ninth
        // renders without blur rather than costing the frame.
        assert_eq!(state.budget_backdrop_regions(9, 8), 8);
    }

    #[test]
    fn budget_backdrop_regions_clamps_to_zero_without_backdrop_resources() {
        let mut state = CompositorState::new(800, 600, 1.0);
        assert_eq!(state.budget_backdrop_regions(4, 0), 0);
    }

    #[test]
    fn budget_backdrop_regions_warns_once_per_distinct_overflow() {
        let mut state = CompositorState::new(800, 600, 1.0);

        // A steady over-budget scene arms the warning once and stays armed
        // across repeat frames.
        state.budget_backdrop_regions(9, 8);
        assert_eq!(state.backdrop_budget_warned, Some((9, 8)));
        state.budget_backdrop_regions(9, 8);
        assert_eq!(state.backdrop_budget_warned, Some((9, 8)));

        // A different overflow is news again.
        state.budget_backdrop_regions(12, 8);
        assert_eq!(state.backdrop_budget_warned, Some((12, 8)));

        // Coming back under budget re-arms it, so a later overflow warns again.
        state.budget_backdrop_regions(2, 8);
        assert_eq!(state.backdrop_budget_warned, None);
        state.budget_backdrop_regions(12, 8);
        assert_eq!(state.backdrop_budget_warned, Some((12, 8)));
    }

    #[test]
    fn state_surface_format_none_initially() {
        let state = CompositorState::new(800, 600, 1.0);
        assert!(state.surface_format.is_none());
    }

    #[test]
    fn state_stored_device_queue_none_initially() {
        let state = CompositorState::new(800, 600, 1.0);
        assert!(state.stored_device.is_none());
        assert!(state.stored_queue.is_none());
    }

    #[test]
    fn state_scaled_quad_buffer_preallocated() {
        let state = CompositorState::with_capacity(800, 600, 1.0, 1024);
        // Buffer should be pre-allocated but empty
        assert!(state.scaled_quad_buffer.is_empty());
        assert!(state.scaled_quad_buffer.capacity() > 0);
    }

    #[cfg(feature = "text")]
    #[test]
    fn state_queued_text_empty_initially() {
        let state = CompositorState::new(800, 600, 1.0);
        assert!(state.text.queued_text.is_empty());
    }

    #[cfg(feature = "text")]
    #[test]
    fn state_scaled_text_buffer_preallocated() {
        let state = CompositorState::new(800, 600, 1.0);
        assert!(state.text.scaled_text_buffer.is_empty());
        assert!(state.text.scaled_text_buffer.capacity() > 0);
    }

    #[cfg(feature = "text")]
    #[test]
    fn sorted_render_data_select_batches_all() {
        use crate::backend::buffers::QuadInstance;

        let quads = vec![
            QuadInstance {
                position: [0.0, 0.0, 10.0],
                ..Default::default()
            },
            QuadInstance {
                position: [0.0, 0.0, 50.0],
                ..Default::default()
            },
        ];
        let sorted = SortedRenderData::from_items(&quads, vec![], false);
        let text_ranges = HashMap::new();

        let selected = sorted
            .select_batches(&ContentSelector::All, &text_ranges)
            .unwrap();
        assert_eq!(selected.len(), 1); // One quad batch
        assert!(matches!(
            selected[0].batch,
            RenderBatch::Quads { count: 2, .. }
        ));
    }

    #[cfg(feature = "text")]
    #[test]
    fn sorted_render_data_select_batches_z_below() {
        use crate::backend::buffers::QuadInstance;

        let quads = vec![
            QuadInstance {
                position: [0.0, 0.0, 10.0],
                ..Default::default()
            },
            QuadInstance {
                position: [0.0, 0.0, 50.0],
                ..Default::default()
            },
        ];
        let text = vec![QueuedText {
            content: "hello".to_string(),
            spans: Vec::new(),
            position: [0.0, 0.0],
            z_index: 30.0,
            font_size: 16.0,
            line_height: 20.0,
            color: Color::WHITE,
            paper: None,
            max_width: None,
            scalable: false,
            style: None,
            clip_bounds: None,
            vibrant: None,
            render_layer: RenderLayer::Background,
            font_family: None,
            letter_spacing: 0.0,
            font_weight: None,
            font_style: None,
            font_features: None,
            font_variations: None,
            text_scale: 1.0,
            rotation: 0.0,
            overflow: crate::api::TextOverflow::Clip,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            overlay_index: None,
            view_key: None,
            edit_text_id: None,
            edit_info: None,
            direction: crate::api::ResolvedDirection::Ltr,
            align: crate::api::TextAlign::Start,
            paragraph_direction: Some(crate::api::ResolvedDirection::Ltr),
            align_in_buffer: false,
            call_order: 0,
            plane_3d: None,
            clip_shapes: Vec::new(),
            prepared_stencil_range: None,
        }];
        let sorted = SortedRenderData::from_items(&quads, text, false);
        let text_ranges = HashMap::new();

        // z < 25 should include first quad batch only (no text batch, so no ranges needed)
        let selected = sorted
            .select_batches(&ContentSelector::ZBelow(25.0), &text_ranges)
            .unwrap();
        assert_eq!(selected.len(), 1);
        assert!(matches!(
            selected[0].batch,
            RenderBatch::Quads { start: 0, count: 1 }
        ));
    }

    /// Consecutive vibrant texts share a batch only when they share a
    /// config, since a batch draws with one.
    #[cfg(feature = "text")]
    #[test]
    fn vibrant_texts_batch_by_config() {
        use crate::api::text_content::VibrantTextConfig;

        let auto = VibrantTextConfig::default();
        let blue = VibrantTextConfig {
            primary_color: [0.8, 0.9, 1.0, 1.0],
            secondary_color: [0.0, 0.1, 0.3, 1.0],
            ..auto
        };
        let text = |vibrant| QueuedText {
            content: "vibrant".to_string(),
            spans: Vec::new(),
            position: [0.0, 0.0],
            z_index: 0.0,
            font_size: 16.0,
            line_height: 20.0,
            color: Color::WHITE,
            paper: None,
            max_width: None,
            scalable: false,
            style: None,
            clip_bounds: None,
            vibrant: Some(vibrant),
            render_layer: RenderLayer::Background,
            font_family: None,
            letter_spacing: 0.0,
            font_weight: None,
            font_style: None,
            font_features: None,
            font_variations: None,
            text_scale: 1.0,
            rotation: 0.0,
            overflow: crate::api::TextOverflow::Clip,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            overlay_index: None,
            view_key: None,
            edit_text_id: None,
            edit_info: None,
            direction: crate::api::ResolvedDirection::Ltr,
            align: crate::api::TextAlign::Start,
            paragraph_direction: Some(crate::api::ResolvedDirection::Ltr),
            align_in_buffer: false,
            call_order: 0,
            plane_3d: None,
            clip_shapes: Vec::new(),
            prepared_stencil_range: None,
        };
        let sorted =
            SortedRenderData::from_items(&[], vec![text(auto), text(auto), text(blue)], false);
        let batches: Vec<_> = sorted
            .batches
            .iter()
            .map(|batch| match batch {
                RenderBatch::VibrantText { config, texts } => (*config, texts.len()),
                _ => panic!("vibrant texts batch as vibrant text"),
            })
            .collect();
        assert_eq!(batches, vec![(auto, 2), (blue, 1)]);
    }

    /// A text's paper is carried in full where it is stated and at the
    /// ink's strength where it is assumed, and not at all where coverage
    /// blends in linear light.
    #[cfg(feature = "text")]
    #[test]
    fn a_texts_paper_follows_what_is_stated_and_the_blend_space() {
        use crate::backend::BlendSpace;
        let white = QueuedText {
            color: Color::WHITE,
            ..lane_text(0.0)
        };
        let stated = QueuedText {
            paper: Some(Color::linear_rgb(0.0, 0.1, 0.5)),
            ..white.clone()
        };
        assert_eq!(stated.blend_paper(BlendSpace::Srgb), [0.0, 0.1, 0.5, 1.0]);

        let [r, g, b, strength] = white.blend_paper(BlendSpace::Srgb);
        assert_eq!(strength, 1.0, "white reads only on darker papers");
        assert!(r == g && g == b && r < 0.1, "a dark grey: {r}");

        assert_eq!(stated.blend_paper(BlendSpace::Linear), [0.0; 4]);
        assert_eq!(white.blend_paper(BlendSpace::Linear), [0.0; 4]);
    }

    /// A text's style row holds its colours as queued, the paper its
    /// coverage blends for, and its outline and shadow at the size its
    /// glyphs are drawn.
    #[cfg(feature = "text")]
    #[test]
    fn a_texts_style_row_scales_its_lengths_with_its_glyphs() {
        use crate::backend::{BlendSpace, GlyphStyle};
        use crate::compositor::render::text_helpers::glyph_style;
        use crate::text::{GlyphDilation, TextStyle, TextTransform};

        let undilated = GlyphDilation::Undilated;
        let plain = QueuedText {
            color: Color::linear(0.2, 0.4, 0.6, 0.8),
            paper: Some(Color::WHITE),
            ..lane_text(0.0)
        };
        assert_eq!(
            glyph_style(&plain, BlendSpace::Srgb, 2.0, undilated),
            GlyphStyle::plain([0.2, 0.4, 0.6, 0.8], [1.0; 4])
        );
        assert_eq!(
            glyph_style(&plain, BlendSpace::Linear, 2.0, undilated).paper,
            [0.0; 4],
            "coverage blended as it is carries no paper"
        );

        let styled = QueuedText {
            style: Some(TextStyle {
                fill: [1.0, 0.0, 0.0, 1.0],
                shadow_color: [0.0, 0.0, 0.0, 0.5],
                shadow_offset: [3.0, -2.0],
                shadow_blur: 2.5,
                outline_color: [0.0, 0.0, 1.0, 1.0],
                outline_width: 1.5,
                transform: TextTransform::default(),
                letter_spacing: 0.0,
            }),
            ..plain.clone()
        };
        assert_eq!(
            glyph_style(&styled, BlendSpace::Srgb, 2.0, undilated),
            GlyphStyle {
                fill: [1.0, 0.0, 0.0, 1.0],
                outline_color: [0.0, 0.0, 1.0, 1.0],
                shadow_color: [0.0, 0.0, 0.0, 0.5],
                paper: [1.0; 4],
                shadow_offset: [6.0, -4.0],
                shadow_blur: 5.0,
                outline_width: 3.0,
                ..GlyphStyle::plain([0.0; 4], [0.0; 4])
            }
        );

        // A 16 px text drawn twice as large is 32 device px per em: the
        // fill's colour and the size drawn set the distance.
        let dilated = |text: &QueuedText| {
            glyph_style(text, BlendSpace::Srgb, 2.0, GlyphDilation::ByInkAndSize).dilation
        };
        assert_eq!(
            dilated(&styled),
            GlyphDilation::ByInkAndSize.px(32.0, [1.0, 0.0, 0.0])
        );
        assert_eq!(
            dilated(&plain),
            GlyphDilation::ByInkAndSize.px(32.0, [0.2, 0.4, 0.6])
        );
        assert!(dilated(&plain) > 0.0);
    }

    /// An unstyled, non-vibrant raster text at `z_index`.
    #[cfg(feature = "text")]
    fn lane_text(z_index: f32) -> QueuedText {
        QueuedText {
            content: "lane".to_string(),
            spans: Vec::new(),
            position: [0.0, 0.0],
            z_index,
            font_size: 16.0,
            line_height: 20.0,
            color: Color::WHITE,
            paper: None,
            max_width: None,
            scalable: false,
            style: None,
            clip_bounds: None,
            vibrant: None,
            render_layer: RenderLayer::Background,
            font_family: None,
            letter_spacing: 0.0,
            font_weight: None,
            font_style: None,
            font_features: None,
            font_variations: None,
            text_scale: 1.0,
            rotation: 0.0,
            overflow: crate::api::TextOverflow::Clip,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            overlay_index: None,
            view_key: None,
            edit_text_id: None,
            edit_info: None,
            direction: crate::api::ResolvedDirection::Ltr,
            align: crate::api::TextAlign::Start,
            paragraph_direction: Some(crate::api::ResolvedDirection::Ltr),
            align_in_buffer: false,
            call_order: 0,
            plane_3d: None,
            clip_shapes: Vec::new(),
            prepared_stencil_range: None,
        }
    }

    /// Each text batch's lane and how many texts it holds.
    #[cfg(feature = "text")]
    fn text_batches(sorted: &SortedRenderData) -> Vec<(TextLane, Vec<f32>)> {
        sorted
            .batches
            .iter()
            .map(|batch| match batch {
                RenderBatch::Text { lane, texts } => {
                    (*lane, texts.iter().map(|t| t.z_index).collect())
                }
                _ => panic!("non-vibrant texts batch as text"),
            })
            .collect()
    }

    /// Consecutive texts share a batch while they draw through one lane, and
    /// a lane change starts a new one, so a styled label between plain ones
    /// keeps its place in z order.
    #[cfg(feature = "text")]
    #[test]
    fn texts_batch_by_lane() {
        let shadowed = QueuedText {
            style: Some(crate::text::TextStyle::new().shadow([0.0, 0.0, 0.0, 1.0], [1.0, 1.0])),
            ..lane_text(3.0)
        };
        let sorted = SortedRenderData::from_items(
            &[],
            vec![lane_text(4.0), lane_text(1.0), lane_text(2.0), shadowed],
            false,
        );
        assert_eq!(
            text_batches(&sorted),
            vec![
                (TextLane::Plain, vec![1.0, 2.0]),
                (TextLane::Styled, vec![3.0]),
                (TextLane::Plain, vec![4.0]),
            ]
        );
    }

    /// Scalable text batches apart from the raster text around it when the
    /// compositor can draw it scalable, and with it when it cannot.
    #[cfg(feature = "text-sdf")]
    #[test]
    fn scalable_texts_batch_apart_when_drawn_scalable() {
        let texts = || {
            vec![
                lane_text(1.0),
                QueuedText {
                    scalable: true,
                    ..lane_text(2.0)
                },
                lane_text(3.0),
            ]
        };
        assert_eq!(
            text_batches(&SortedRenderData::from_items(&[], texts(), true)),
            vec![
                (TextLane::Plain, vec![1.0]),
                (TextLane::Scalable, vec![2.0]),
                (TextLane::Plain, vec![3.0]),
            ]
        );
        assert_eq!(
            text_batches(&SortedRenderData::from_items(&[], texts(), false)),
            vec![(TextLane::Plain, vec![1.0, 2.0, 3.0])]
        );
    }

    #[cfg(feature = "text")]
    #[test]
    fn sorted_render_data_select_batches_z_above_or_equal() {
        use crate::backend::buffers::QuadInstance;
        use crate::compositor::render::TextBatchRange;

        let quads = vec![
            QuadInstance {
                position: [0.0, 0.0, 10.0],
                ..Default::default()
            },
            QuadInstance {
                position: [0.0, 0.0, 50.0],
                ..Default::default()
            },
        ];
        let text = vec![QueuedText {
            content: "hello".to_string(),
            spans: Vec::new(),
            position: [0.0, 0.0],
            z_index: 30.0,
            font_size: 16.0,
            line_height: 20.0,
            color: Color::WHITE,
            paper: None,
            max_width: None,
            scalable: false,
            style: None,
            clip_bounds: None,
            vibrant: None,
            render_layer: RenderLayer::Background,
            font_family: None,
            letter_spacing: 0.0,
            font_weight: None,
            font_style: None,
            font_features: None,
            font_variations: None,
            text_scale: 1.0,
            rotation: 0.0,
            overflow: crate::api::TextOverflow::Clip,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            overlay_index: None,
            view_key: None,
            edit_text_id: None,
            edit_info: None,
            direction: crate::api::ResolvedDirection::Ltr,
            align: crate::api::TextAlign::Start,
            paragraph_direction: Some(crate::api::ResolvedDirection::Ltr),
            align_in_buffer: false,
            call_order: 0,
            plane_3d: None,
            clip_shapes: Vec::new(),
            prepared_stencil_range: None,
        }];
        let sorted = SortedRenderData::from_items(&quads, text, false);

        // Provide text_ranges for the text batch (index 1: z=10 quad, z=30 text, z=50 quad)
        let mut text_ranges = HashMap::new();
        text_ranges.insert(
            1,
            TextBatchRange {
                plain: Some((0, 5)), // 5 glyphs for "hello"
                ..TextBatchRange::default()
            },
        );

        // z >= 25 should include text batch and second quad
        let selected = sorted
            .select_batches(&ContentSelector::ZAboveOrEqual(25.0), &text_ranges)
            .unwrap();
        assert_eq!(selected.len(), 2); // Text batch (z=30) and second quad batch (z=50)
    }

    #[cfg(feature = "text")]
    #[test]
    fn sorted_render_data_select_batches_missing_text_ranges_error() {
        use crate::backend::buffers::QuadInstance;

        let quads = vec![QuadInstance {
            position: [0.0, 0.0, 10.0],
            ..Default::default()
        }];
        let text = vec![QueuedText {
            content: "hello".to_string(),
            spans: Vec::new(),
            position: [0.0, 0.0],
            z_index: 30.0,
            font_size: 16.0,
            line_height: 20.0,
            color: Color::WHITE,
            paper: None,
            max_width: None,
            scalable: false,
            style: None,
            clip_bounds: None,
            vibrant: None,
            render_layer: RenderLayer::Background,
            font_family: None,
            letter_spacing: 0.0,
            font_weight: None,
            font_style: None,
            font_features: None,
            font_variations: None,
            text_scale: 1.0,
            rotation: 0.0,
            overflow: crate::api::TextOverflow::Clip,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            overlay_index: None,
            view_key: None,
            edit_text_id: None,
            edit_info: None,
            direction: crate::api::ResolvedDirection::Ltr,
            align: crate::api::TextAlign::Start,
            paragraph_direction: Some(crate::api::ResolvedDirection::Ltr),
            align_in_buffer: false,
            call_order: 0,
            plane_3d: None,
            clip_shapes: Vec::new(),
            prepared_stencil_range: None,
        }];
        let sorted = SortedRenderData::from_items(&quads, text, false);
        let text_ranges = HashMap::new(); // No ranges provided

        // Should error because text batch has no ranges
        let result = sorted.select_batches(&ContentSelector::All, &text_ranges);
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert_eq!(err.batch_type, "Text");
        assert!(err.to_string().contains("text accumulation incomplete"));
    }

    #[cfg(feature = "text")]
    #[test]
    fn sorted_render_data_select_batches_layer_based() {
        use crate::RenderLayer;

        // Test the layer-based selectors against raw z-threshold selectors
        // to verify they produce equivalent results.

        // Verify layer thresholds are as expected
        assert_eq!(RenderLayer::Foreground.z_threshold(), 25.0);
        assert_eq!(RenderLayer::Overlay.z_threshold(), 75.0);

        // Verify ContentSelector methods return correct layer variants
        let backdrop_sel = ContentSelector::backdrop_source();
        assert!(matches!(
            backdrop_sel,
            ContentSelector::BelowLayer(RenderLayer::Foreground)
        ));

        let fg_sel = ContentSelector::foreground();
        assert!(matches!(
            fg_sel,
            ContentSelector::AtOrAboveLayer(RenderLayer::Foreground)
        ));

        // Verify z_threshold() method returns correct values
        assert_eq!(
            ContentSelector::BelowLayer(RenderLayer::Foreground).z_threshold(),
            Some(25.0)
        );
        assert_eq!(
            ContentSelector::AtOrAboveLayer(RenderLayer::Foreground).z_threshold(),
            Some(25.0)
        );
        assert_eq!(
            ContentSelector::ZBelow(25.0).z_threshold(),
            ContentSelector::BelowLayer(RenderLayer::Foreground).z_threshold()
        );
    }

    #[cfg(feature = "text")]
    #[test]
    fn sorted_render_data_select_batches_content_boundary() {
        use crate::RenderLayer;
        use crate::backend::buffers::QuadInstance;

        // Create quads with explicit RenderLayer assignments using .layer() builder
        // Background layer: z = 0..49 (base_offset = 0)
        // Foreground layer: z = 50..99 (base_offset = 50)
        let quads = vec![
            QuadInstance::new()
                .at(0.0, 0.0)
                .z(10.0)
                .layer(RenderLayer::Background),
            QuadInstance::new()
                .at(0.0, 0.0)
                .z(20.0)
                .layer(RenderLayer::Background),
            QuadInstance::new()
                .at(0.0, 0.0)
                .z(60.0)
                .layer(RenderLayer::Foreground),
            QuadInstance::new()
                .at(0.0, 0.0)
                .z(70.0)
                .layer(RenderLayer::Foreground),
        ];

        let sorted = SortedRenderData::from_items(&quads, vec![], false);
        let text_ranges = std::collections::HashMap::new();

        // The layer_z_threshold should be max_bg_z + 0.001 = 20.001
        let threshold = sorted.layer_z_threshold();
        assert!(threshold > 20.0 && threshold < 21.0);

        // Batches break at the layer transition, so min-z selection is exact:
        // the background batch falls below the boundary, the foreground batch
        // at or above it. (Before layer-boundary splitting, one batch spanned
        // both layers and AtOrAboveContentBoundary lost the foreground quads.)
        let below = sorted
            .select_batches(&ContentSelector::BelowContentBoundary, &text_ranges)
            .unwrap();
        assert_eq!(below.len(), 1);

        let above = sorted
            .select_batches(&ContentSelector::AtOrAboveContentBoundary, &text_ranges)
            .unwrap();
        assert_eq!(above.len(), 1);
    }

    #[cfg(feature = "text")]
    #[test]
    fn sorted_render_data_content_boundary_computes_correctly() {
        use crate::RenderLayer;
        use crate::backend::buffers::QuadInstance;

        // Create quads with different layers
        // Note: All quads end up in a single batch (quads don't split on material_id)
        // but we can still verify the threshold is computed correctly
        let quads = vec![
            QuadInstance::new()
                .at(0.0, 0.0)
                .z(10.0)
                .layer(RenderLayer::Background),
            QuadInstance::new()
                .at(0.0, 0.0)
                .z(60.0)
                .layer(RenderLayer::Foreground),
        ];

        let sorted = SortedRenderData::from_items(&quads, vec![], false);

        // Threshold should be 10.001 (max Background z + epsilon)
        // The z-offset adjustment adds RenderLayer::Foreground.base_offset() (50.0) to fg quads
        // So actual z values are: bg=10.0, fg=60.0+some_offset
        // But layer_z_threshold finds max_bg_z based on render_layer, not adjusted z
        let threshold = sorted.layer_z_threshold();

        // With the z-offset adjustment:
        // - Background quad at z=10 stays at z=10
        // - Foreground quad gets offset to ensure it's above background
        // The threshold is computed from the sorted_quads, which have adjusted z values
        // For background quads with layer=Background, max z is 10.0
        assert!(
            threshold > 10.0,
            "Threshold should be above background max z"
        );
        assert!(
            threshold < 50.0,
            "Threshold should be below foreground layer offset"
        );
    }

    // =========================================================================
    // RenderLayer sorting tests
    // =========================================================================

    #[cfg(feature = "text")]
    #[test]
    fn sorted_render_data_layer_based_sorting() {
        use crate::backend::buffers::QuadInstance;

        // Create quads with different layers and z-indices
        // Foreground quad at z=10 should come after Background quad at z=100
        let quads = vec![
            QuadInstance::new().z(100.0).layer(RenderLayer::Background),
            QuadInstance::new().z(10.0).layer(RenderLayer::Foreground),
            QuadInstance::new().z(50.0).layer(RenderLayer::Background),
            QuadInstance::new().z(5.0).layer(RenderLayer::Overlay),
        ];
        let sorted = SortedRenderData::from_items(&quads, vec![], false);

        // Should have one batch with 4 quads
        assert_eq!(sorted.sorted_quads.len(), 4);

        // Order should be: Background(z=50), Background(z=100), Foreground, Overlay
        // Note: z-indices are adjusted for layer separation:
        // - Background: z unchanged (50, 100)
        // - Foreground: z = original + offset (10 + 91 = 101, because bg_max=100, fg_min=10)
        // - Overlay: z = original + fg_offset + overlay_offset
        assert_eq!(
            sorted.sorted_quads[0].render_layer(),
            RenderLayer::Background
        );
        assert_eq!(sorted.sorted_quads[0].position[2], 50.0);

        assert_eq!(
            sorted.sorted_quads[1].render_layer(),
            RenderLayer::Background
        );
        assert_eq!(sorted.sorted_quads[1].position[2], 100.0);

        assert_eq!(
            sorted.sorted_quads[2].render_layer(),
            RenderLayer::Foreground
        );
        // Foreground offset: bg_max(100) - fg_min(10) + 1 = 91
        // Adjusted z: 10 + 91 = 101
        assert_eq!(sorted.sorted_quads[2].position[2], 101.0);

        assert_eq!(sorted.sorted_quads[3].render_layer(), RenderLayer::Overlay);
        // Overlay offset: adjusted_fg_max(101) - overlay_min(5) + 1 = 97
        // Total offset for overlay: 91 + 97 = 188
        // Adjusted z: 5 + 188 = 193
        assert_eq!(sorted.sorted_quads[3].position[2], 193.0);
    }

    #[cfg(feature = "text")]
    #[test]
    fn sorted_render_data_layer_z_threshold() {
        use crate::backend::buffers::QuadInstance;

        let quads = vec![
            QuadInstance::new().z(50.0).layer(RenderLayer::Background),
            QuadInstance::new().z(100.0).layer(RenderLayer::Background),
            QuadInstance::new().z(10.0).layer(RenderLayer::Foreground),
        ];
        let sorted = SortedRenderData::from_items(&quads, vec![], false);

        // Threshold should be just above max Background z (100.0)
        let threshold = sorted.layer_z_threshold();
        assert!(threshold > 100.0);
        assert!(threshold < 100.1); // Should be 100.001
    }

    #[cfg(feature = "text")]
    #[test]
    fn sorted_render_data_layer_z_threshold_no_background() {
        use crate::backend::buffers::QuadInstance;

        // All quads are Foreground
        let quads = vec![
            QuadInstance::new().z(10.0).layer(RenderLayer::Foreground),
            QuadInstance::new().z(50.0).layer(RenderLayer::Foreground),
        ];
        let sorted = SortedRenderData::from_items(&quads, vec![], false);

        // No background quads, threshold should be 0.0
        let threshold = sorted.layer_z_threshold();
        assert_eq!(threshold, 0.0);
    }

    // Delta upload tests moved to resources.rs (Phase 7: Damage-Gated Buffer Uploads).
    // The compute_dirty_ranges logic and InstanceBuffer::upload_delta live there now.

    // =========================================================================
    // from_quads / from_items equivalence tests
    // =========================================================================

    #[test]
    fn from_quads_empty() {
        let result = SortedRenderData::from_quads(&[]);
        assert!(result.sorted_quads.is_empty());
        assert!(result.batches.is_empty());
        assert_eq!(result.min_z, 0.0);
        assert_eq!(result.max_z, 0.0);
    }

    #[test]
    fn from_quads_single_batch_same_material() {
        let quads = vec![
            QuadInstance::new().at(0.0, 0.0).size(10.0, 10.0).z(5.0),
            QuadInstance::new().at(10.0, 0.0).size(10.0, 10.0).z(10.0),
            QuadInstance::new().at(20.0, 0.0).size(10.0, 10.0).z(15.0),
        ];
        let result = SortedRenderData::from_quads(&quads);
        assert_eq!(result.sorted_quads.len(), 3);
        // All same material_id (0) → single batch
        assert_eq!(result.batches.len(), 1);
        match &result.batches[0] {
            RenderBatch::Quads { start, count } => {
                assert_eq!(*start, 0);
                assert_eq!(*count, 3);
            }
            _ => panic!("expected Quads batch"),
        }
        assert!((result.min_z - 5.0).abs() < 0.01);
        assert!((result.max_z - 15.0).abs() < 0.01);
    }

    /// Material changes never split a batch: material_id is per-instance
    /// data the shader resolves per fragment, so one draw covers any mix.
    /// (Splitting per material run once shredded mixed scenes into one
    /// render pass per run — thousands of passes at scale, enough to
    /// exhaust Metal's 4096 command buffers in a single frame.)
    #[test]
    fn from_quads_batches_span_material_changes() {
        let quads: Vec<QuadInstance> = (0..100)
            .map(|i| {
                QuadInstance::new()
                    .at(i as f32, 0.0)
                    .size(10.0, 10.0)
                    .z(i as f32)
                    // Alternate through 3 materials — worst case for a
                    // material-based splitter (a break at every quad).
                    .material(i % 3)
            })
            .collect();
        let result = SortedRenderData::from_quads(&quads);
        assert_eq!(result.sorted_quads.len(), 100);
        assert_eq!(result.batches.len(), 1);
        match &result.batches[0] {
            RenderBatch::Quads { start, count } => {
                assert_eq!(*start, 0);
                assert_eq!(*count, 100);
            }
            _ => panic!("expected Quads batch"),
        }
    }

    /// Batches break exactly at render-layer transitions: content selection
    /// (BelowContentBoundary / AtOrAboveContentBoundary) slices batches by
    /// min-z at the background/foreground boundary, so a batch must never
    /// span layers.
    #[test]
    fn from_quads_batches_split_at_layer_transitions() {
        let quads = vec![
            QuadInstance::new()
                .at(0.0, 0.0)
                .size(10.0, 10.0)
                .z(1.0)
                .layer(RenderLayer::Background),
            QuadInstance::new()
                .at(10.0, 0.0)
                .size(10.0, 10.0)
                .z(2.0)
                .layer(RenderLayer::Background),
            QuadInstance::new()
                .at(20.0, 0.0)
                .size(10.0, 10.0)
                .z(1.0)
                .layer(RenderLayer::Foreground),
            QuadInstance::new()
                .at(30.0, 0.0)
                .size(10.0, 10.0)
                .z(2.0)
                .layer(RenderLayer::Overlay),
        ];
        let result = SortedRenderData::from_quads(&quads);
        assert_eq!(result.batches.len(), 3);
        let counts: Vec<u32> = result
            .batches
            .iter()
            .map(|b| match b {
                RenderBatch::Quads { count, .. } => *count,
                _ => panic!("expected Quads batch"),
            })
            .collect();
        assert_eq!(counts, vec![2, 1, 1]);
    }

    #[test]
    fn from_quads_sorts_by_z() {
        let quads = vec![
            QuadInstance::new().at(0.0, 0.0).size(10.0, 10.0).z(30.0),
            QuadInstance::new().at(0.0, 0.0).size(10.0, 10.0).z(10.0),
            QuadInstance::new().at(0.0, 0.0).size(10.0, 10.0).z(20.0),
        ];
        let result = SortedRenderData::from_quads(&quads);
        assert!((result.sorted_quads[0].position[2] - 10.0).abs() < 0.01);
        assert!((result.sorted_quads[1].position[2] - 20.0).abs() < 0.01);
        assert!((result.sorted_quads[2].position[2] - 30.0).abs() < 0.01);
    }

    #[test]
    fn from_quads_layer_offsets_separate_bg_fg() {
        let quads = vec![
            QuadInstance::new()
                .at(0.0, 0.0)
                .size(10.0, 10.0)
                .z(5.0)
                .layer(RenderLayer::Background),
            QuadInstance::new()
                .at(0.0, 0.0)
                .size(10.0, 10.0)
                .z(3.0)
                .layer(RenderLayer::Foreground),
        ];
        let result = SortedRenderData::from_quads(&quads);
        // Foreground z=3 should be offset above Background z=5
        let bg_z = result
            .sorted_quads
            .iter()
            .find(|q| q.render_layer() == RenderLayer::Background)
            .unwrap()
            .position[2];
        let fg_z = result
            .sorted_quads
            .iter()
            .find(|q| q.render_layer() == RenderLayer::Foreground)
            .unwrap()
            .position[2];
        assert!(
            fg_z > bg_z,
            "Foreground z ({fg_z}) should be above Background z ({bg_z})"
        );
    }

    /// Proves from_quads produces identical output to from_items with empty text.
    #[cfg(feature = "text")]
    #[test]
    fn from_quads_matches_from_items_with_empty_text() {
        let quads = vec![
            QuadInstance::new()
                .at(0.0, 0.0)
                .size(10.0, 10.0)
                .z(5.0)
                .layer(RenderLayer::Background),
            QuadInstance::new()
                .at(10.0, 0.0)
                .size(20.0, 20.0)
                .z(3.0)
                .layer(RenderLayer::Foreground),
            QuadInstance::new()
                .at(30.0, 0.0)
                .size(15.0, 15.0)
                .z(100.0)
                .layer(RenderLayer::Overlay),
            QuadInstance::new()
                .at(40.0, 0.0)
                .size(5.0, 5.0)
                .z(1.0)
                .layer(RenderLayer::Background),
        ];

        let from_quads_result = SortedRenderData::from_quads(&quads);
        let from_items_result = SortedRenderData::from_items(&quads, Vec::new(), false);

        // Same min/max z
        assert!(
            (from_quads_result.min_z - from_items_result.min_z).abs() < f32::EPSILON,
            "min_z mismatch: from_quads={}, from_items={}",
            from_quads_result.min_z,
            from_items_result.min_z,
        );
        assert!(
            (from_quads_result.max_z - from_items_result.max_z).abs() < f32::EPSILON,
            "max_z mismatch: from_quads={}, from_items={}",
            from_quads_result.max_z,
            from_items_result.max_z,
        );

        // Same sorted quads
        assert_eq!(
            from_quads_result.sorted_quads.len(),
            from_items_result.sorted_quads.len(),
            "sorted_quads length mismatch"
        );
        for (i, (a, b)) in from_quads_result
            .sorted_quads
            .iter()
            .zip(from_items_result.sorted_quads.iter())
            .enumerate()
        {
            assert!(
                (a.position[2] - b.position[2]).abs() < f32::EPSILON,
                "quad {i} z mismatch: from_quads={}, from_items={}",
                a.position[2],
                b.position[2],
            );
            assert_eq!(
                a.material_id, b.material_id,
                "quad {i} material_id mismatch"
            );
        }

        // Same batch structure
        assert_eq!(
            from_quads_result.batches.len(),
            from_items_result.batches.len(),
            "batch count mismatch"
        );
        for (i, (a, b)) in from_quads_result
            .batches
            .iter()
            .zip(from_items_result.batches.iter())
            .enumerate()
        {
            match (a, b) {
                (
                    RenderBatch::Quads {
                        start: s1,
                        count: c1,
                    },
                    RenderBatch::Quads {
                        start: s2,
                        count: c2,
                    },
                ) => {
                    assert_eq!(s1, s2, "batch {i} start mismatch");
                    assert_eq!(c1, c2, "batch {i} count mismatch");
                }
                _ => panic!("batch {i} type mismatch"),
            }
        }
    }

    // =========================================================================
    // Auto-growth through scale_and_upload_to_buffer
    //
    // Higher-level coverage of the InstanceBuffer growth path exercised via the
    // public API callers use in the render loop. Complements the unit tests in
    // `resources::tests` which hit `upload` / `upload_delta` directly.
    // =========================================================================

    #[test]
    fn scale_and_upload_grows_through_the_wrapper() {
        use crate::backend::headless::{HeadlessConfig, HeadlessContext};
        use crate::backend::style_buffer::StyleBuffer;
        use crate::compositor::resources::InstanceBuffer;

        let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(64, 64).software()))
            .expect("acquire GPU device for scale_and_upload growth test");
        let device = ctx.device();
        let queue = ctx.queue();

        // Start with a tiny capacity — the regression required an overflow on
        // the delta path, so `upload_delta` is what runs under the wrapper.
        let mut buffer = InstanceBuffer::new(device, 8, "test_state_grow");
        let mut styles = StyleBuffer::new(device).expect("style table");
        let mut state = CompositorState::new(800, 600, 1.0);

        let quads: Vec<QuadInstance> = (0..64)
            .map(|i| QuadInstance::new().at(i as f32, i as f32).size(10.0, 10.0))
            .collect();

        let (count, sync) = state.scale_and_upload_to_buffer_with_z_range(
            device,
            queue,
            &mut buffer,
            &mut styles,
            &quads,
            Some(0.0),
            Some(0.0),
        );

        assert_eq!(count, 64);
        assert_eq!(sync, crate::backend::SyncResult::Reallocated);
        assert_eq!(buffer.len(), 64);

        // Flush so wgpu surfaces any overflow error that slipped past growth.
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
    }

    #[test]
    fn from_quads_into_reuses_scratch_and_preserves_stable_tie_order() {
        let unsorted = vec![
            QuadInstance::new()
                .at(1.0, 0.0)
                .z(10.0)
                .layer(RenderLayer::Overlay),
            QuadInstance::new()
                .at(2.0, 0.0)
                .z(5.0)
                .layer(RenderLayer::Background),
            QuadInstance::new()
                .at(3.0, 0.0)
                .z(5.0)
                .layer(RenderLayer::Background),
            QuadInstance::new()
                .at(4.0, 0.0)
                .z(2.0)
                .layer(RenderLayer::Foreground),
            QuadInstance::new()
                .at(5.0, 0.0)
                .z(1.0)
                .layer(RenderLayer::Background),
        ];

        let mut state = CompositorState::new(800, 600, 1.0);
        let scratch = std::mem::take(&mut state.sorted_quads_scratch);
        let sorted = SortedRenderData::from_quads_into(&unsorted, scratch, true);

        // Background (z=1, z=5 [x=2], z=5 [x=3]), then Foreground (shifted above 5 -> 6),
        // then Overlay (shifted above 6 -> 10).
        let xs: Vec<f32> = sorted.sorted_quads.iter().map(|q| q.position[0]).collect();
        assert_eq!(xs, vec![5.0, 2.0, 3.0, 4.0, 1.0]);
        assert_eq!(sorted.batches.len(), 3);
        assert!(sorted.sorted_quads[3].position[2] > sorted.sorted_quads[2].position[2]);
        assert!(sorted.sorted_quads[4].position[2] > sorted.sorted_quads[3].position[2]);

        let cap = sorted.sorted_quads.capacity();
        state.recycle_sorted_render_data(sorted);
        assert!(state.sorted_quads_scratch.is_empty());
        assert!(state.sorted_quads_scratch.capacity() >= cap);
    }

    #[test]
    fn compact_and_upload_past_delta_limit_uploads_in_full_and_recovers() {
        use crate::backend::headless::{HeadlessConfig, HeadlessContext};
        use crate::backend::style_buffer::StyleBuffer;
        use crate::compositor::resources::InstanceBuffer;

        let ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(64, 64).software()))
            .expect("software GPU");
        let device = ctx.device();
        let queue = ctx.queue();

        let over = DELTA_UPLOAD_MAX_INSTANCES + 1;
        let mut buffer = InstanceBuffer::new(device, over, "test_delta_limit");
        let mut styles = StyleBuffer::new(device).expect("style table");
        let mut state = CompositorState::new(800, 600, 1.0);

        let many: Vec<QuadInstance> = (0..over)
            .map(|i| QuadInstance::new().at(i as f32, 0.0).size(2.0, 2.0))
            .collect();

        // Two identical frames past the delta limit both upload directly in full.
        for _ in 0..2 {
            buffer.begin_frame();
            styles.clear();
            let (count, _sync) = state.compact_and_upload_to_buffer_with_z_range(
                device,
                queue,
                &mut buffer,
                &mut styles,
                &many,
                Some(0.0),
                Some(0.0),
            );
            assert_eq!(count, over);
            assert!(state.delta_tracker.stats.full_upload);
            assert_eq!(state.delta_tracker.stats.dirty_instances, over as u32);
        }

        // Dropping back below the limit cleanly re-seeds delta tracking: first
        // frame uploads in full, second identical frame skips GPU writes.
        let few = &many[..16];
        buffer.begin_frame();
        styles.clear();
        state.compact_and_upload_to_buffer_with_z_range(
            device,
            queue,
            &mut buffer,
            &mut styles,
            few,
            Some(0.0),
            Some(0.0),
        );
        assert!(state.delta_tracker.stats.full_upload);

        buffer.begin_frame();
        styles.clear();
        state.compact_and_upload_to_buffer_with_z_range(
            device,
            queue,
            &mut buffer,
            &mut styles,
            few,
            Some(0.0),
            Some(0.0),
        );
        assert!(!state.delta_tracker.stats.full_upload);
        assert_eq!(state.delta_tracker.stats.dirty_instances, 0);
    }

    #[cfg(feature = "text")]
    #[test]
    fn equal_z_respects_call_order_and_decoration_kind_without_splitting_single_tree() {
        // Tree 0 (order=0, z=0): view bg + span bg (under_text) + text + underline (over_text)
        // Scrim (order=1, z=0): quad
        // Tree 2 (order=2, z=0): modal bg + modal text
        // Plus a high-z quad from tree 0 (order=0, z=10) that must still rise above z=0.
        let quads = vec![
            QuadInstance::new().at(1.0, 0.0).z(0.0),  // order 0: view bg
            QuadInstance::new().at(9.0, 0.0).z(10.0), // order 0: high-z badge
            QuadInstance::new().at(4.0, 0.0).z(0.0),  // order 1: scrim
            QuadInstance::new().at(5.0, 0.0).z(0.0),  // order 2: modal bg
        ];
        let quad_orders = vec![0, 0, 1, 2];
        let under_text = vec![QuadInstance::new().at(2.0, 0.0).z(0.0)];
        let under_text_orders = vec![0];
        let over_text = vec![QuadInstance::new().at(3.0, 0.0).z(0.0)];
        let over_text_orders = vec![0];
        let mut t0 = lane_text(0.0);
        t0.content = "main".to_string();
        t0.call_order = 0;
        let mut t2 = lane_text(0.0);
        t2.content = "modal".to_string();
        t2.call_order = 2;

        let sorted = SortedRenderData::from_items_into_with_orders(
            &quads,
            &quad_orders,
            &under_text,
            &under_text_orders,
            &over_text,
            &over_text_orders,
            vec![t0, t2],
            false,
            Vec::new(),
            true,
        );

        // Expected draw sequence:
        // 1. Quads batch [view bg (x=1), span bg (x=2)]  (order 0: Quad + UnderText merge!)
        // 2. Text batch ["main"]                          (order 0: Text)
        // 3. Quads batch [underline (x=3), scrim (x=4), modal bg (x=5)] (order 0 OverText, order 1 Quad, order 2 Quad merge!)
        // 4. Text batch ["modal"]                         (order 2: Text)
        // 5. Quads batch [high-z badge (x=9)]             (z=10 beats z=0 regardless of order)
        let xs: Vec<f32> = sorted.sorted_quads.iter().map(|q| q.position[0]).collect();
        assert_eq!(xs, vec![1.0, 2.0, 3.0, 4.0, 5.0, 9.0]);
        assert_eq!(sorted.batches.len(), 5);
        assert!(matches!(
            sorted.batches[0],
            RenderBatch::Quads { start: 0, count: 2 }
        ));
        assert!(matches!(
            &sorted.batches[1],
            RenderBatch::Text { texts, .. } if texts.len() == 1 && texts[0].content == "main"
        ));
        assert!(matches!(
            sorted.batches[2],
            RenderBatch::Quads { start: 2, count: 3 }
        ));
        assert!(matches!(
            &sorted.batches[3],
            RenderBatch::Text { texts, .. } if texts.len() == 1 && texts[0].content == "modal"
        ));
        assert!(matches!(
            sorted.batches[4],
            RenderBatch::Quads { start: 5, count: 1 }
        ));

        // Single-order scene with 50 quads and 50 texts at z=0 must stay 2 batches (no shattering).
        let many_quads: Vec<QuadInstance> = (0..50)
            .map(|i| QuadInstance::new().at(i as f32, 0.0).z(0.0))
            .collect();
        let many_orders = vec![0u32; 50];
        let many_texts: Vec<QueuedText> = (0..50).map(|_| lane_text(0.0)).collect();
        let single = SortedRenderData::from_items_into_with_orders(
            &many_quads,
            &many_orders,
            &[],
            &[],
            &[],
            &[],
            many_texts,
            false,
            Vec::new(),
            true,
        );
        assert_eq!(single.batches.len(), 2);
        assert!(matches!(
            single.batches[0],
            RenderBatch::Quads {
                start: 0,
                count: 50
            }
        ));
        assert!(matches!(
            &single.batches[1],
            RenderBatch::Text { texts, .. } if texts.len() == 50
        ));
    }
}

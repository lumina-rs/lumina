//! Mutable per-frame state for the compositor.
//!
//! This module contains state that changes during rendering, such as
//! instance buffers and configuration. By separating it from immutable
//! GPU resources, we enable clean borrowing patterns.

use std::collections::HashMap;
use std::sync::Arc;

#[cfg(feature = "text")]
use crate::api::Color;
use crate::backend::buffers::{CompactInstance, InstanceStyle, QuadInstance, RenderLayer};
use crate::compositor::config::BlurAlgorithm;
use crate::compositor::render::RenderPlan;

/// Error when a text batch has no computed text ranges.
///
/// This indicates that text accumulation was incomplete - a Text or VibrantText
/// batch exists in `SortedRenderData` but no corresponding entry was added to
/// the `text_ranges` HashMap during the text preparation pass.
#[cfg(feature = "text")]
#[derive(Debug, Clone)]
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

/// Type of cached render plan for cache validation.
///
/// When checking if a cached plan can be reused, we compare the requested
/// plan type to the cached type. If they differ, the cache is invalidated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CachedPlanType {
    /// Simple path - all content to output.
    Simple,
    /// Feedback path - transform + render + blit.
    Feedback,
    /// Backdrop path - multi-pass blur with material effects.
    Backdrop,
    /// Solid backdrop path - accessibility mode.
    SolidBackdrop,
}

/// A render item for the unified render queue.
///
/// The compositor uses painter's algorithm for correct transparency: all render
/// items (quads and text) are sorted by z-index and rendered back-to-front.
/// This ensures that semi-transparent quads correctly blend with content behind them.
#[cfg(feature = "text")]
#[derive(Clone)]
#[allow(clippy::large_enum_variant)]
pub enum RenderItem {
    /// A quad instance to render.
    Quad(QuadInstance),
    /// A text item to render (will be shaped into glyphs during rendering).
    Text(QueuedText),
}

#[cfg(feature = "text")]
impl RenderItem {
    /// Returns the z-index for sorting.
    pub fn z_index(&self) -> f32 {
        match self {
            RenderItem::Quad(q) => q.position[2],
            RenderItem::Text(t) => t.z_index,
        }
    }

    /// Returns the render layer for sorting.
    ///
    /// Both quads and text return their explicit layer. Text above a backdrop
    /// blur boundary is promoted to `Foreground` (either by the caller or
    /// auto-promoted in `SortedRenderData::from_items()`) so it renders sharp
    /// on top.
    pub fn render_layer(&self) -> RenderLayer {
        match self {
            RenderItem::Quad(q) => q.render_layer(),
            RenderItem::Text(t) => t.render_layer,
        }
    }
}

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

/// Computes per-layer z-offsets from quad z-indices.
///
/// Ensures Background quads have z < Foreground quads have z < Overlay quads
/// by computing the necessary offsets when layers overlap.
fn compute_layer_offsets(quads: &[QuadInstance]) -> LayerOffsets {
    let bg_max = quads
        .iter()
        .filter(|q| q.render_layer() == RenderLayer::Background)
        .map(|q| q.position[2])
        .fold(f32::NEG_INFINITY, f32::max);

    let fg_min = quads
        .iter()
        .filter(|q| q.render_layer() == RenderLayer::Foreground)
        .map(|q| q.position[2])
        .fold(f32::INFINITY, f32::min);

    let fg_max = quads
        .iter()
        .filter(|q| q.render_layer() == RenderLayer::Foreground)
        .map(|q| q.position[2])
        .fold(f32::NEG_INFINITY, f32::max);

    let overlay_min = quads
        .iter()
        .filter(|q| q.render_layer() == RenderLayer::Overlay)
        .map(|q| q.position[2])
        .fold(f32::INFINITY, f32::min);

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

    LayerOffsets {
        fg_offset,
        overlay_offset,
        fg_min,
    }
}

/// A batch of consecutive render items of the same type.
///
/// Items are grouped into batches to minimize pipeline switches during rendering.
/// For example, `[Quad(z=10), Quad(z=20), Text(z=30), Quad(z=50)]` becomes:
/// - `QuadBatch { start: 0, count: 2 }` (indices into sorted_quads)
/// - `TextBatch([Text(z=30)])`
/// - `QuadBatch { start: 2, count: 1 }`
pub enum RenderBatch {
    /// Range of consecutive quads in the sorted buffer.
    /// Uses instance ranges for efficient GPU rendering without multiple uploads.
    Quads {
        /// Start index in the sorted quad buffer.
        start: u32,
        /// Number of quads in this batch.
        count: u32,
    },
    /// A batch of consecutive non-vibrant text items.
    #[cfg(feature = "text")]
    Text(Vec<QueuedText>),
    /// A batch of consecutive vibrant (backdrop-adaptive) text items.
    ///
    /// Vibrant text requires special handling: before rendering each batch,
    /// the current output must be blitted to the scene texture so the shader
    /// can sample the correct backdrop for luminance-adaptive coloring.
    #[cfg(feature = "text")]
    VibrantText(Vec<QueuedText>),
    /// An offscreen-rendered ViewTree texture to composite.
    ///
    /// Used for render-to-texture ViewTrees that have non-identity transforms
    /// (scale != 1.0 or opacity < 1.0). The ViewTree is rendered at 100% scale
    /// to an offscreen texture, then composited here with the transform applied.
    /// This avoids font atlas exhaustion during scale animations.
    TextureQuad {
        /// Index into ViewTreeTargetPool.active
        target_index: usize,
        /// Destination rect in logical pixels (x, y, width, height).
        /// Computed from ViewTree bounds + RenderTransform.
        dest_rect: [f32; 4],
        /// Opacity from RenderTransform (0.0 to 1.0).
        opacity: f32,
        /// Corner radii for rounded clipping (logical pixels).
        corner_radii: [f32; 4],
        /// Z-index for batch ordering (typically the ViewTree's base z-index).
        z_index: f32,
        /// Content size [width, height] in logical pixels.
        /// Used to calculate source UV rect since the texture may be larger (power-of-2).
        content_size: [f32; 2],
    },
    /// A foreign texture to composite at a specific z-position.
    ///
    /// Unlike `TextureQuad` which references a pool target by index, this holds
    /// a direct reference to an externally-owned texture view. Used for foreign
    /// texture compositing (web engines, terminals, game viewports).
    ForeignTextureQuad {
        /// Direct reference to the foreign texture view.
        view: std::sync::Arc<wgpu::TextureView>,
        /// Destination rect in logical pixels (x, y, width, height).
        dest_rect: [f32; 4],
        /// Opacity (0.0 to 1.0).
        opacity: f32,
        /// Z-index for batch ordering.
        z_index: f32,
    },
}

impl RenderBatch {
    /// Returns the minimum z-index for this batch.
    ///
    /// For `Quads` batches, this requires access to the sorted quad buffer
    /// and is computed separately. Use `SortedRenderData::batch_min_z()` instead.
    /// This method returns `f32::MAX` for `Quads` as a sentinel.
    pub fn min_z(&self) -> f32 {
        match self {
            RenderBatch::Quads { .. } => f32::MAX, // Use batch_min_z for quads
            #[cfg(feature = "text")]
            RenderBatch::Text(texts) => texts.first().map(|t| t.z_index).unwrap_or(f32::MAX),
            #[cfg(feature = "text")]
            RenderBatch::VibrantText(texts) => texts.first().map(|t| t.z_index).unwrap_or(f32::MAX),
            RenderBatch::TextureQuad { z_index, .. } => *z_index,
            RenderBatch::ForeignTextureQuad { z_index, .. } => *z_index,
        }
    }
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

impl SortedRenderData {
    /// Creates sorted render data from quads only (no text interleaving).
    ///
    /// This is the quad-only equivalent of `from_items` — it applies the same
    /// per-layer z-offset arithmetic to ensure clean Background < Foreground < Overlay
    /// separation, then sorts and batches quads for efficient GPU upload.
    ///
    /// Available without the `text` feature for embedded/minimal builds that
    /// need backdrop blur, feedback effects, and texture compositing.
    // Live only under `#[cfg(not(feature = "text"))]` (see render/mod.rs) and in
    // tests; the default text-on build reaches the equivalent via `from_items`.
    #[cfg_attr(feature = "text", allow(dead_code))]
    pub fn from_quads(quads: &[QuadInstance]) -> Self {
        // Debug validation
        #[cfg(debug_assertions)]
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

        let offsets = compute_layer_offsets(quads);

        // Collect quads with adjusted z-indices
        let mut sorted_quads: Vec<QuadInstance> = Vec::with_capacity(quads.len());
        for quad in quads {
            let mut adjusted = *quad;
            match quad.render_layer() {
                RenderLayer::Background => {}
                RenderLayer::Foreground => {
                    adjusted.position[2] += offsets.fg_offset;
                }
                RenderLayer::Overlay => {
                    adjusted.position[2] += offsets.fg_offset + offsets.overlay_offset;
                }
            }
            sorted_quads.push(adjusted);
        }

        // Sort by (layer, z-index)
        sorted_quads.sort_by(|a, b| {
            let layer_cmp = (a.render_layer() as u8).cmp(&(b.render_layer() as u8));
            if layer_cmp != std::cmp::Ordering::Equal {
                return layer_cmp;
            }
            a.position[2]
                .partial_cmp(&b.position[2])
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        // Compute min/max z
        let (min_z, max_z) = {
            let mut min = f32::INFINITY;
            let mut max = f32::NEG_INFINITY;
            for q in &sorted_quads {
                let z = q.position[2];
                min = min.min(z);
                max = max.max(z);
            }
            (
                if min.is_infinite() { 0.0 } else { min },
                if max.is_infinite() { 0.0 } else { max },
            )
        };

        // Build batches. A batch extends across material changes — material_id
        // is per-instance data the SDF shader resolves per fragment, so a
        // single draw handles any material mix. Batches break only at render
        // layer transitions: content selection (BelowContentBoundary /
        // AtOrAboveContentBoundary) slices batches by min-z at the
        // background/foreground boundary, so a batch must never span layers.
        // Splitting any finer (e.g. per material run) shreds mixed-material
        // scenes into one render pass per run — thousands of passes per frame
        // at scale, enough to exhaust Metal's 4096 command buffers.
        let mut batches: Vec<RenderBatch> = Vec::new();
        for (i, q) in sorted_quads.iter().enumerate() {
            let can_extend = if let Some(RenderBatch::Quads { start, count }) = batches.last() {
                sorted_quads
                    .get((*start + *count - 1) as usize)
                    .map(|prev| prev.render_layer() == q.render_layer())
                    .unwrap_or(false)
            } else {
                false
            };

            if can_extend {
                if let Some(RenderBatch::Quads { count, .. }) = batches.last_mut() {
                    *count += 1;
                }
            } else {
                batches.push(RenderBatch::Quads {
                    start: i as u32,
                    count: 1,
                });
            }
        }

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
    /// Text items are sorted into `Text` (plain/styled) or `VibrantText` batches
    /// based on whether they have vibrant configuration. Vibrant text requires
    /// special handling (scene texture blit before each batch).
    ///
    /// # Arguments
    /// * `quads` - Quad instances to include
    /// * `text` - All text items to include (both vibrant and non-vibrant)
    ///
    /// # Returns
    /// Sorted render data with quads buffer and batch list.
    #[cfg(feature = "text")]
    pub fn from_items(quads: &[QuadInstance], text: Vec<QueuedText>) -> Self {
        // =========================================================================
        // Debug validation: Check for layer/backdrop consistency
        // =========================================================================
        #[cfg(debug_assertions)]
        for quad in quads {
            // Warn if a quad needs backdrop but is in Background layer
            // (This shouldn't happen if using .needs_backdrop() which auto-sets Foreground)
            if quad.has_backdrop() && quad.render_layer() == RenderLayer::Background {
                debug_assert!(
                    false,
                    "Quad has needs_backdrop but RenderLayer::Background. \
                     Use .needs_backdrop() which automatically sets Foreground layer, \
                     or explicitly set .layer(RenderLayer::Foreground)."
                );
            }
        }

        // =========================================================================
        // Step 1: Calculate per-layer z-offsets to ensure clean layer separation
        // =========================================================================
        let offsets = compute_layer_offsets(quads);

        // =========================================================================
        // Step 2: Collect items with adjusted z-indices
        // =========================================================================
        let mut items: Vec<RenderItem> = Vec::with_capacity(quads.len() + text.len());

        for quad in quads {
            let mut adjusted = *quad;
            match quad.render_layer() {
                RenderLayer::Background => {} // No adjustment
                RenderLayer::Foreground => {
                    adjusted.position[2] += offsets.fg_offset;
                }
                RenderLayer::Overlay => {
                    adjusted.position[2] += offsets.fg_offset + offsets.overlay_offset;
                }
            }
            items.push(RenderItem::Quad(adjusted));
        }

        // Assign text to the correct render layer based on z-index relative to
        // foreground quads. Text with z >= min foreground z should render ON TOP
        // of backdrop blur effects, not get captured as background content.
        for mut t in text {
            // Auto-promote background text above the foreground threshold
            if !offsets.fg_min.is_infinite()
                && t.z_index >= offsets.fg_min
                && t.render_layer == RenderLayer::Background
            {
                t.render_layer = RenderLayer::Foreground;
            }
            // Apply z-offset based on final render layer
            match t.render_layer {
                RenderLayer::Background => {} // No adjustment
                RenderLayer::Foreground => {
                    t.z_index += offsets.fg_offset;
                }
                RenderLayer::Overlay => {
                    t.z_index += offsets.fg_offset + offsets.overlay_offset;
                }
            }
            items.push(RenderItem::Text(t));
        }

        // =========================================================================
        // Step 3: Sort by (layer, z-index)
        // =========================================================================
        items.sort_by(|a, b| {
            let layer_cmp = (a.render_layer() as u8).cmp(&(b.render_layer() as u8));
            if layer_cmp != std::cmp::Ordering::Equal {
                return layer_cmp;
            }
            a.z_index()
                .partial_cmp(&b.z_index())
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        // =========================================================================
        // Step 4: Compute global min/max z (after adjustments)
        // =========================================================================
        let (min_z, max_z) = {
            let mut min = f32::INFINITY;
            let mut max = f32::NEG_INFINITY;
            for item in &items {
                let z = item.z_index();
                min = min.min(z);
                max = max.max(z);
            }
            let min = if min.is_infinite() { 0.0 } else { min };
            let max = if max.is_infinite() { 0.0 } else { max };
            (min, max)
        };

        // =========================================================================
        // Step 5: Build sorted_quads buffer and batches
        // =========================================================================
        let mut sorted_quads: Vec<QuadInstance> = Vec::with_capacity(quads.len());
        let mut batches: Vec<RenderBatch> = Vec::new();

        for item in items {
            match item {
                RenderItem::Quad(q) => {
                    let quad_index = sorted_quads.len() as u32;
                    sorted_quads.push(q);

                    // Extend the current quad batch across material changes —
                    // material_id is per-instance data the SDF shader resolves
                    // per fragment, so one draw handles any material mix.
                    // Break only at render layer transitions: content
                    // selection slices batches by min-z at the background/
                    // foreground boundary, so a batch must never span layers.
                    // Finer splits (per material run) shred mixed-material
                    // scenes into one render pass per run and can exhaust
                    // Metal's 4096 command buffers in a single large frame.
                    let can_extend =
                        if let Some(RenderBatch::Quads { start, count }) = batches.last() {
                            let prev_quad_idx = (*start + *count - 1) as usize;
                            sorted_quads
                                .get(prev_quad_idx)
                                .map(|prev| prev.render_layer() == q.render_layer())
                                .unwrap_or(false)
                        } else {
                            false
                        };

                    if can_extend {
                        if let Some(RenderBatch::Quads { count, .. }) = batches.last_mut() {
                            *count += 1;
                        }
                    } else {
                        batches.push(RenderBatch::Quads {
                            start: quad_index,
                            count: 1,
                        });
                    }
                }
                RenderItem::Text(t) => {
                    if t.vibrant.is_some() {
                        // Vibrant text - separate batch type
                        if let Some(RenderBatch::VibrantText(texts)) = batches.last_mut() {
                            texts.push(t);
                        } else {
                            batches.push(RenderBatch::VibrantText(vec![t]));
                        }
                    } else {
                        // Plain/styled text
                        if let Some(RenderBatch::Text(texts)) = batches.last_mut() {
                            texts.push(t);
                        } else {
                            batches.push(RenderBatch::Text(vec![t]));
                        }
                    }
                }
            }
        }

        Self {
            sorted_quads,
            batches,
            min_z,
            max_z,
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
            other => other.min_z(),
        }
    }

    /// Inserts a TextureQuad batch at the appropriate z-position.
    ///
    /// The batch is inserted to maintain z-sorted order among all batches.
    /// Use this after `render_quads_and_text_to_texture()` to composite an
    /// offscreen ViewTree at its proper z-position relative to other content.
    ///
    /// # Arguments
    /// * `target_index` - Index from `render_quads_and_text_to_texture()`
    /// * `dest_rect` - Destination in logical pixels [x, y, width, height]
    /// * `opacity` - Opacity from RenderTransform (0.0 to 1.0)
    /// * `corner_radii` - Corner radii for rounded clipping
    /// * `z_index` - Z-index for batch ordering
    /// * `content_size` - Content size in logical pixels for source UV calculation
    pub fn insert_texture_quad(
        &mut self,
        target_index: usize,
        dest_rect: [f32; 4],
        opacity: f32,
        corner_radii: [f32; 4],
        z_index: f32,
        content_size: [f32; 2],
    ) {
        let batch = RenderBatch::TextureQuad {
            target_index,
            dest_rect,
            opacity,
            corner_radii,
            z_index,
            content_size,
        };
        self.insert_composite_batch(batch, z_index);
    }

    /// Inserts a z-ordered composite batch, splitting a straddled quad batch.
    ///
    /// The batch lands after every batch wholly below `z_index`. When a
    /// `Quads` batch's z-span straddles `z_index` (its first quad below, a
    /// later quad above), that batch splits at the first quad above
    /// `z_index` so the composite interleaves at its exact z-position —
    /// placement must not depend on where other batch boundaries happen to
    /// fall.
    fn insert_composite_batch(&mut self, batch: RenderBatch, z_index: f32) {
        let pos = self
            .batches
            .iter()
            .enumerate()
            .position(|(i, _)| self.batch_min_z(i) > z_index)
            .unwrap_or(self.batches.len());

        if pos > 0
            && let RenderBatch::Quads { start, count } = self.batches[pos - 1]
            && let Some(quads) = self
                .sorted_quads
                .get(start as usize..(start + count) as usize)
        {
            // Quads within a batch are z-sorted; find the first strictly
            // above the insertion z. `split` is at least 1 here: if every
            // quad were above z_index, this batch's min z would have placed
            // the insertion point before it.
            let split = quads.partition_point(|q| q.position[2] <= z_index) as u32;
            if split < count {
                self.batches[pos - 1] = RenderBatch::Quads {
                    start,
                    count: split,
                };
                self.batches.insert(
                    pos,
                    RenderBatch::Quads {
                        start: start + split,
                        count: count - split,
                    },
                );
            }
        }

        self.batches.insert(pos, batch);

        if z_index > self.max_z {
            self.max_z = z_index;
        }
    }

    /// Inserts a ForeignTextureQuad batch at the appropriate z-position.
    ///
    /// Foreign texture quads are composited inline with other content,
    /// respecting z-ordering so shell chrome renders on top.
    pub fn insert_foreign_texture_quad(
        &mut self,
        view: std::sync::Arc<wgpu::TextureView>,
        dest_rect: [f32; 4],
        opacity: f32,
        z_index: f32,
    ) {
        let batch = RenderBatch::ForeignTextureQuad {
            view,
            dest_rect,
            opacity,
            z_index,
        };
        self.insert_composite_batch(batch, z_index);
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
                    RenderBatch::Text(_) => {
                        text_ranges.get(&idx).cloned().ok_or(TextRangeError {
                            batch_index: idx,
                            batch_type: "Text",
                        })?
                    }
                    RenderBatch::VibrantText(_) => {
                        text_ranges.get(&idx).cloned().ok_or(TextRangeError {
                            batch_index: idx,
                            batch_type: "VibrantText",
                        })?
                    }
                    RenderBatch::Quads { .. }
                    | RenderBatch::TextureQuad { .. }
                    | RenderBatch::ForeignTextureQuad { .. } => {
                        // Quad batches don't need text ranges - use default
                        text_ranges.get(&idx).cloned().unwrap_or_default()
                    }
                };

                result.push(BatchRef {
                    batch,
                    text_range: ranges.plain,
                    styled_text_range: ranges.styled,
                    vibrant_range: ranges.vibrant,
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

/// Configuration for vibrant (backdrop-adaptive) text rendering.
///
/// Vibrant text automatically adjusts its color based on the luminance
/// of the backdrop behind it, similar to Apple's vibrancy text effects.
///
/// # Example
///
/// ```ignore
/// compositor.text("Menu Item")
///     .at(100.0, 50.0)
///     .vibrant(VibrantTextConfig::default())
///     .queue();
/// ```
///
/// Always available — this is a plain POD config type with no cosmic-text
/// dependency. It's referenced from `PositionedText` in `layout::types`,
/// which is built unconditionally, so gating the struct would cascade
/// across the whole layout module for no benefit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VibrantTextConfig {
    /// Primary color used for dark backgrounds (usually white/light).
    pub primary_color: [f32; 4],
    /// Secondary color used for light backgrounds (usually dark).
    pub secondary_color: [f32; 4],
    /// Minimum luminance threshold (below this, use primary color).
    /// Default: 0.3
    pub lum_min: f32,
    /// Maximum luminance threshold (above this, use secondary color).
    /// Default: 0.7
    pub lum_max: f32,
    /// Contrast boost factor (0.0-1.0) for improved readability.
    /// Default: 0.2
    pub contrast_boost: f32,
}

impl Default for VibrantTextConfig {
    fn default() -> Self {
        Self {
            primary_color: [1.0, 1.0, 1.0, 1.0], // White for dark backgrounds
            secondary_color: [0.1, 0.1, 0.1, 1.0], // Dark for light backgrounds
            lum_min: 0.3,
            lum_max: 0.7,
            contrast_boost: 0.2,
        }
    }
}

impl VibrantTextConfig {
    /// Creates a new VibrantTextConfig with custom colors.
    pub fn with_colors(primary: [f32; 4], secondary: [f32; 4]) -> Self {
        Self {
            primary_color: primary,
            secondary_color: secondary,
            ..Default::default()
        }
    }

    /// Sets the luminance thresholds.
    pub fn with_thresholds(mut self, min: f32, max: f32) -> Self {
        self.lum_min = min;
        self.lum_max = max;
        self
    }

    /// Sets the contrast boost factor.
    pub fn with_contrast_boost(mut self, boost: f32) -> Self {
        self.contrast_boost = boost;
        self
    }
}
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
    /// the backdrop behind it (Apple-style vibrancy). This requires the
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
    /// Subtree scale for GPU-level glyph scaling.
    ///
    /// When != 1.0, glyph quad positions/sizes are scaled relative to the
    /// text origin after shaping. This keeps the glyph atlas stable during
    /// zoom (text is shaped at the base font_size, then scaled on the GPU).
    pub text_scale: f32,
    /// Text overflow mode for ellipsizing.
    ///
    /// When set to `Ellipsis` or `MiddleEllipsis`, cosmic-text's native
    /// ellipsizing is applied to the buffer before rasterization.
    pub overflow: crate::api::TextOverflow,
    /// Key of the scroll container this text belongs to, if any.
    pub scroll_container_key: Option<String>,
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
    /// The view's own key, if set. Used as the preferred cache key for
    /// text hit-testing so widgets can look up click-to-position results
    /// by the key they assigned to the text view.
    pub view_key: Option<String>,
    /// Text editing decorations (caret, selection).
    /// Propagated from the view tree; the compositor uses this to emit
    /// caret and selection quads from the shaped text buffer.
    pub edit_info: Option<crate::api::text_content::TextEditInfo>,
}

/// Cached grapheme boundary positions for text hit testing.
///
/// Populated during edit decoration quad generation for text items
/// with [`TextEditInfo`]. Enables click-to-position by mapping window
/// coordinates to byte offsets in the text string.
///
/// Positions are stored per-line so the y coordinate selects the correct
/// line before binary-searching x within it.
#[cfg(feature = "text")]
#[derive(Debug, Clone)]
pub struct TextHitCache {
    /// Absolute screen position of the text origin [x, y].
    pub text_origin: [f32; 2],
    /// Per-line grapheme boundary x-positions (logical px, relative to text
    /// origin) paired with byte offsets. Each inner Vec is sorted by x.
    pub lines: Vec<Vec<(f32, usize)>>,
    /// Line height in logical pixels (for y-axis hit testing in multiline text).
    pub line_height: f32,
}

#[cfg(feature = "text")]
impl TextHitCache {
    /// Maps window coordinates to a byte offset in the text string.
    ///
    /// Uses the y coordinate to select the line, then binary search on
    /// grapheme boundary x-positions within that line. Returns `None` if
    /// the cache is empty.
    pub fn hit_test(&self, window_x: f32, window_y: f32) -> Option<usize> {
        if self.lines.is_empty() {
            return None;
        }

        let rel_x = window_x - self.text_origin[0];
        let rel_y = window_y - self.text_origin[1];

        // Determine which line was clicked
        let line_idx = if self.line_height > 0.0 {
            (rel_y / self.line_height).floor().max(0.0) as usize
        } else {
            0
        };
        let line_idx = line_idx.min(self.lines.len() - 1);

        let positions = &self.lines[line_idx];
        if positions.is_empty() {
            // Empty line — return the byte offset at the start of the next
            // non-empty line, or the last offset of the previous line.
            for after in (line_idx + 1)..self.lines.len() {
                if let Some(&(_, byte)) = self.lines[after].first() {
                    return Some(byte);
                }
            }
            // Fall back to last known position
            for before in (0..line_idx).rev() {
                if let Some(&(_, byte)) = self.lines[before].last() {
                    return Some(byte);
                }
            }
            return None;
        }

        // Binary search for the nearest grapheme boundary within this line
        let result = positions.binary_search_by(|(gx, _)| {
            gx.partial_cmp(&rel_x).unwrap_or(std::cmp::Ordering::Equal)
        });

        match result {
            Ok(idx) => Some(positions[idx].1),
            Err(idx) => {
                if idx == 0 {
                    Some(positions[0].1)
                } else if idx >= positions.len() {
                    Some(positions.last().map(|(_, b)| *b).unwrap_or(0))
                } else {
                    // Pick the closer of the two neighboring boundaries
                    let (left_x, left_byte) = positions[idx - 1];
                    let (right_x, right_byte) = positions[idx];
                    if (rel_x - left_x).abs() <= (right_x - rel_x).abs() {
                        Some(left_byte)
                    } else {
                        Some(right_byte)
                    }
                }
            }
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
            lines: vec![vec![
                (0.0, 0),
                (10.0, 1),
                (20.0, 2),
                (30.0, 3),
                (40.0, 4),
                (50.0, 5),
            ]],
            line_height: 20.0,
        }
    }

    fn multi_line_cache() -> TextHitCache {
        // Line 0: "Hi" — bytes 0..2, line 1: "World" — bytes 3..8
        TextHitCache {
            text_origin: [50.0, 100.0],
            lines: vec![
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
            line_height: 18.0,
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
    }

    #[test]
    fn hit_test_single_line_before_start() {
        let cache = single_line_cache();
        // Click before first boundary
        assert_eq!(cache.hit_test(90.0, 210.0), Some(0));
    }

    #[test]
    fn hit_test_single_line_after_end() {
        let cache = single_line_cache();
        // Click after last boundary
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
        // x=10 on line 1 → byte 3 or 4 (between "W" and "o")
        let result = cache.hit_test(60.0, 120.0);
        assert!(result == Some(3) || result == Some(4));
    }

    #[test]
    fn hit_test_clamps_to_last_line() {
        let cache = multi_line_cache();
        // Click far below text — should clamp to last line
        assert_eq!(cache.hit_test(50.0, 500.0), Some(3));
    }

    #[test]
    fn hit_test_empty_cache() {
        let cache = TextHitCache {
            text_origin: [0.0, 0.0],
            lines: vec![],
            line_height: 20.0,
        };
        assert_eq!(cache.hit_test(10.0, 10.0), None);
    }

    #[test]
    fn hit_test_empty_line_falls_through() {
        // Line 0 has content, line 1 is empty, line 2 has content
        let cache = TextHitCache {
            text_origin: [0.0, 0.0],
            lines: vec![
                vec![(0.0, 0), (10.0, 5)],
                vec![], // empty line (e.g., blank line in text)
                vec![(0.0, 7), (10.0, 12)],
            ],
            line_height: 20.0,
        };
        // Click on empty line 1 → should get byte offset from next non-empty line
        assert_eq!(cache.hit_test(5.0, 25.0), Some(7));
    }
}

/// Default buffer capacity for quad instances
pub const DEFAULT_BUFFER_CAPACITY: usize = 1024;

/// Default maximum text buffer capacity for auto-growth (65536 instances).
///
/// Text buffers start at `buffer_capacity` and double each frame they overflow,
/// up to this limit. At 80 bytes per `TextInstance`, 65536 instances = ~5.1 MB.
pub const DEFAULT_MAX_TEXT_BUFFER_CAPACITY: usize = 65536;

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
#[derive(Debug, Clone)]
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

/// Mutable per-frame state owned by the compositor.
///
/// This state can be mutated independently from GPU resources, enabling
/// clean borrowing patterns in the render path. For example, we can
/// mutate `scaled_quad_buffer` while holding an immutable reference to
/// pipeline resources.
///
/// # Buffer Pooling
///
/// The `scaled_quad_buffer` and `scaled_text_buffer` are reused across
/// frames to avoid per-frame allocations. This significantly reduces
/// allocation overhead at high refresh rates (120Hz+).
pub struct CompositorState {
    /// Physical viewport size in pixels
    pub physical_size: (u32, u32),

    /// Display scale factor (1.0 = standard, 2.0 = Retina)
    pub scale_factor: f32,

    /// Cached surface format
    pub surface_format: Option<wgpu::TextureFormat>,

    /// Backdrop blur effect configuration
    pub backdrop_config: BackdropConfig,

    /// Whether backdrop blur effects are enabled
    pub backdrop_enabled: bool,

    /// Active whole-frame colour filter, applied as a final post-process over
    /// the composited output (CSS `filter`-style grading: grayscale, sepia,
    /// brightness, …). `None` means no filter. Set via
    /// [`Compositor::set_output_filter`](crate::Compositor::set_output_filter).
    pub output_filter: Option<crate::api::FilterChain>,

    /// GPU instance buffer capacity for background/foreground (number of quads)
    pub buffer_capacity: usize,

    /// GPU instance buffer capacity for text (number of instances per buffer type).
    /// Starts equal to `buffer_capacity` and grows independently via auto-growth.
    #[cfg(feature = "text")]
    pub text_buffer_capacity: usize,

    /// Maximum text buffer capacity for auto-growth.
    /// Defaults to 65536 instances. Growth stops at this limit.
    #[cfg(feature = "text")]
    pub max_text_buffer_capacity: usize,

    /// Whether any text buffer overflowed this frame and needs growth next frame.
    /// Mirrors `GlyphAtlas::needs_growth` — set during upload, consumed in `begin_frame`.
    #[cfg(feature = "text")]
    pub text_buffer_needs_growth: bool,

    /// The largest instance count any lane asked for while overflowing, so the
    /// next frame can size the buffers for what the scene actually needs.
    ///
    /// A scene can overshoot the capacity by more than a factor of two — a
    /// screen transition renders both screens on top of the live tree, roughly
    /// tripling the glyph count in one frame — and doubling alone would take
    /// several frames to catch up, dropping text on every one of them.
    #[cfg(feature = "text")]
    pub text_buffer_growth_target: usize,

    /// GPU instance buffer capacity for solid regions (accessibility fallback)
    pub solid_region_capacity: usize,

    /// Reusable buffer for scaled quad instances (avoids per-frame allocations)
    pub scaled_quad_buffer: Vec<QuadInstance>,

    /// Reusable buffer for compact instances after style extraction (avoids per-frame allocations)
    pub compact_instance_buffer: Vec<CompactInstance>,

    /// Reusable buffer for scaled text instances (avoids per-frame allocations)
    #[cfg(feature = "text")]
    pub scaled_text_buffer: Vec<TextInstance>,

    /// Reusable buffer for scaled styled text instances (shadow/outline effects)
    #[cfg(feature = "text")]
    pub scaled_styled_text_buffer: Vec<crate::backend::buffers::StyledTextInstance>,

    /// Reusable buffer for scaled vibrant text instances (backdrop-adaptive)
    #[cfg(feature = "text")]
    pub scaled_vibrant_text_buffer: Vec<TextInstance>,

    /// Reusable buffer for accumulated SDF (scalable) text instances — the
    /// clipped path's fourth text lane, mirroring
    /// [`scaled_text_buffer`](Self::scaled_text_buffer).
    #[cfg(feature = "text-sdf")]
    pub scaled_sdf_text_buffer: Vec<crate::backend::buffers::SdfTextInstance>,

    /// Stored device reference (for game engine integration)
    pub stored_device: Option<Arc<wgpu::Device>>,

    /// Stored queue reference (for game engine integration)
    pub stored_queue: Option<Arc<wgpu::Queue>>,

    /// True once the per-frame registries and append cursors (materials,
    /// styles, instance buffers, uniform slots) have been prepared for the
    /// frame being built. RTT prep passes (fade flattening) record deferred
    /// render passes whose material/style slots and uniform offsets must
    /// survive until submit, so the frame must begin before the *first*
    /// registration — not at the terminal render call, whose immediate
    /// buffer writes would clobber what the recorded passes read.
    pub frame_resources_prepared: bool,

    /// Occlusion tracker for render culling optimization
    pub occlusion_tracker: Option<OcclusionTracker>,

    /// Queued text for high-level text API.
    /// Text is added via `compositor.text().queue()` and rendered in `render()`.
    #[cfg(feature = "text")]
    pub queued_text: Vec<QueuedText>,

    /// Hit-test caches for text items with edit decorations.
    /// Keyed by the text content's view key. Populated during edit decoration
    /// quad generation, cleared at the start of each frame.
    #[cfg(feature = "text")]
    pub text_hit_caches: std::collections::HashMap<String, TextHitCache>,

    /// Caret rectangle of the editable text rendered this frame, in logical
    /// window coordinates — the anchor platform IMEs place their candidate
    /// window at. Recorded during edit decoration quad generation (even on
    /// blink-off frames), cleared with the hit caches. At most one editable
    /// shows a caret at a time; if several do, the last rendered wins.
    #[cfg(feature = "text")]
    pub ime_caret_rect: Option<crate::layout::Rect>,

    /// Cache for text instance generation results (Phase 5 optimization).
    /// Stores `Vec<TextInstance>` / `Vec<StyledTextInstance>` keyed by content hash,
    /// skipping `prepare_buffer()` on cache hits.
    #[cfg(feature = "text")]
    pub text_instance_cache: crate::text::instance_cache::TextInstanceCache,

    /// Whether any text instance buffer was modified this frame.
    /// When false after accumulation, GPU upload can be skipped entirely.
    #[cfg(feature = "text")]
    pub text_upload_needed: bool,

    /// Previous frame's text buffer lengths for upload-skip detection.
    /// If buffer lengths match and no text was modified, upload can be skipped.
    #[cfg(feature = "text")]
    pub prev_text_buffer_lens: (usize, usize, usize),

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

    /// Pending RTT composites to inject into SortedRenderData.
    /// Set by render_with_auto_backdrop, consumed by render_simple.
    pub pending_rtt_composites: Vec<crate::compositor::request::RttComposite>,

    /// Pending foreign texture composites to inject into SortedRenderData.
    /// Set by render_with_auto_backdrop, consumed by render_simple.
    pub pending_foreign_composites: Vec<crate::api::ForeignComposite>,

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
    /// - The render plan is rebuilt (plan_dirty)
    /// - The blur pool is resized
    pub blur_cache: HashMap<usize, BlurCacheEntry>,

    /// Validated region indices from `prepare_region_uniforms()`.
    /// These are used by the executor to call `encode_composite_with_region_index()`.
    /// Cleared and repopulated at the start of each backdrop render.
    pub region_indices: Vec<crate::backend::pipelines::RegionIndex>,

    /// Cached render plan for reuse across frames.
    ///
    /// Plans are cached when the render configuration (backdrop regions, feedback,
    /// reduced transparency) hasn't changed. This saves ~10-50µs per frame for static UIs.
    /// Set to `None` when `plan_dirty` is true or when the plan needs rebuilding.
    pub cached_plan: Option<RenderPlan>,

    /// Type of the cached plan, used to validate cache before reuse.
    ///
    /// If the requested plan type differs from the cached type, the cache is
    /// invalidated and a new plan is built.
    pub cached_plan_type: Option<CachedPlanType>,

    /// Whether the cached plan is dirty and needs rebuilding.
    ///
    /// Set to `true` when:
    /// - Backdrop regions are added/removed/modified
    /// - Feedback config is enabled/disabled/changed
    /// - Reduced transparency setting changes
    /// - Scale factor changes (affects physical rect calculations)
    pub plan_dirty: bool,

    /// Debug overlay mode (shader value). 0 = off, 1-4 = various debug modes.
    /// Written into `SdfFrameUniforms::debug_mode` each frame.
    pub debug_mode: u32,

    /// Spring-damped cursor smoothing for Liquid Glass highlight inertia.
    /// `None` = disabled (raw cursor position reaches shaders unmodified).
    /// Set via [`Compositor::enable_cursor_smoothing`](crate::Compositor::enable_cursor_smoothing).
    pub cursor_smoothing: Option<crate::backend::cursors::SmoothedCursor>,

    /// Delta upload statistics for the most recent frame (Phase 7).
    ///
    /// Stats are forwarded from [`InstanceBuffer::upload_delta`] after each upload.
    /// Query via [`Compositor::delta_upload_stats()`].
    pub(crate) delta_tracker: DeltaUploadTracker,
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
            backdrop_config: BackdropConfig::default(),
            backdrop_enabled: true,
            output_filter: None,
            buffer_capacity,
            #[cfg(feature = "text")]
            text_buffer_capacity: buffer_capacity,
            #[cfg(feature = "text")]
            max_text_buffer_capacity: DEFAULT_MAX_TEXT_BUFFER_CAPACITY,
            #[cfg(feature = "text")]
            text_buffer_needs_growth: false,
            #[cfg(feature = "text")]
            text_buffer_growth_target: 0,
            solid_region_capacity: DEFAULT_SOLID_REGION_CAPACITY,
            scaled_quad_buffer: Vec::with_capacity(buffer_capacity.min(4096)),
            compact_instance_buffer: Vec::with_capacity(buffer_capacity.min(4096)),
            #[cfg(feature = "text")]
            scaled_text_buffer: Vec::with_capacity(256),
            #[cfg(feature = "text")]
            scaled_styled_text_buffer: Vec::with_capacity(256),
            #[cfg(feature = "text")]
            scaled_vibrant_text_buffer: Vec::with_capacity(256),
            #[cfg(feature = "text-sdf")]
            scaled_sdf_text_buffer: Vec::with_capacity(256),
            stored_device: None,
            stored_queue: None,
            frame_resources_prepared: false,
            occlusion_tracker: None,
            #[cfg(feature = "text")]
            queued_text: Vec::new(),
            #[cfg(feature = "text")]
            text_hit_caches: std::collections::HashMap::new(),
            #[cfg(feature = "text")]
            ime_caret_rect: None,
            #[cfg(feature = "text")]
            text_instance_cache: crate::text::instance_cache::TextInstanceCache::new(),
            #[cfg(feature = "text")]
            text_upload_needed: true,
            #[cfg(feature = "text")]
            prev_text_buffer_lens: (0, 0, 0),
            max_backdrop_regions: DEFAULT_MAX_REGIONS,
            backdrop_budget_warned: None,
            current_min_z: None,
            current_max_z: None,
            feedback_config: None,
            feedback_buffer_index: 0,
            feedback_needs_clear: true,
            pending_rtt_composites: Vec::new(),
            pending_foreign_composites: Vec::new(),
            blur_results_in_a: HashMap::new(),
            blur_cache: HashMap::new(),
            region_indices: Vec::new(),
            cached_plan: None,
            cached_plan_type: None,
            plan_dirty: true, // Start dirty to force initial plan build
            debug_mode: 0,
            cursor_smoothing: None,
            delta_tracker: DeltaUploadTracker::new(),
        }
    }

    /// Clamps `needed` instances to `text_buffer_capacity`, flagging growth if overflow.
    ///
    /// Returns the clamped count. If `needed > text_buffer_capacity`, sets
    /// `text_buffer_needs_growth` and raises
    /// [`text_buffer_growth_target`](Self::text_buffer_growth_target) so the next
    /// frame allocates buffers that fit this scene in one step.
    /// This mirrors [`GlyphAtlas::insert`] setting `needs_growth` on allocation failure.
    #[cfg(feature = "text")]
    pub fn clamp_text_instances(&mut self, needed: usize, label: &str) -> usize {
        let cap = self.text_buffer_capacity;
        if needed > cap {
            if cap < self.max_text_buffer_capacity {
                self.text_buffer_needs_growth = true;
                self.text_buffer_growth_target = self.text_buffer_growth_target.max(needed);
                tracing::debug!(
                    needed,
                    capacity = cap,
                    max = self.max_text_buffer_capacity,
                    buffer = label,
                    "Text instance buffer overflow — growth scheduled for next frame"
                );
            } else {
                tracing::warn!(
                    needed,
                    capacity = cap,
                    buffer = label,
                    "Text instance buffer overflow — at max capacity, instances truncated"
                );
            }
            cap
        } else {
            needed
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

    /// Invalidates the cached render plan, forcing a rebuild on next render.
    ///
    /// Call this when render configuration changes:
    /// - Backdrop regions added/removed/modified
    /// - Feedback config enabled/disabled/changed
    /// - Reduced transparency setting changed
    /// - Scale factor changed
    #[inline]
    pub fn invalidate_plan(&mut self) {
        self.plan_dirty = true;
        self.cached_plan = None;
        self.cached_plan_type = None;
        self.blur_cache.clear();
    }

    /// Gets the cached plan if it's valid for the requested type.
    ///
    /// Returns `Some(&RenderPlan)` if:
    /// - A cached plan exists
    /// - The cached plan type matches the requested type
    /// - The plan is not marked dirty
    ///
    /// Otherwise returns `None` and the caller should build a new plan.
    #[inline]
    pub fn get_cached_plan(&self, plan_type: CachedPlanType) -> Option<&RenderPlan> {
        if self.plan_dirty {
            return None;
        }
        if self.cached_plan_type != Some(plan_type) {
            return None;
        }
        self.cached_plan.as_ref()
    }

    /// Caches a plan for reuse in subsequent frames.
    ///
    /// After caching, `get_cached_plan` will return this plan until
    /// `invalidate_plan` is called or a different plan type is requested.
    #[inline]
    pub fn cache_plan(&mut self, plan: RenderPlan, plan_type: CachedPlanType) {
        self.cached_plan = Some(plan);
        self.cached_plan_type = Some(plan_type);
        self.plan_dirty = false;
    }

    /// Scales quad instances for HiDPI and uploads to an InstanceBuffer.
    ///
    /// This is the preferred method for uploading quads - each render stage
    /// should use its own InstanceBuffer to prevent buffer overwrites.
    ///
    /// Returns `(instance_count, sync_result)`. `sync_result` is
    /// [`SyncResult::Reallocated`] if the buffer grew (callers must refresh
    /// any references to the backing `wgpu::Buffer`).
    pub fn scale_and_upload_to_buffer(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        buffer: &mut InstanceBuffer,
        styles: &mut crate::backend::style_buffer::StyleBuffer,
        quads: &[QuadInstance],
    ) -> (usize, crate::backend::SyncResult) {
        self.scale_and_upload_to_buffer_with_z_range(
            device, queue, buffer, styles, quads, None, None,
        )
    }

    /// Same as `scale_and_upload_to_buffer` but with explicit z range for consistent normalization.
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
            .extend(self.scaled_quad_buffer.iter().map(|q| {
                let style = InstanceStyle::from_quad(q);
                let style_id = styles.add_or_get(style);
                CompactInstance::from_quad(q, style_id)
            }));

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
    /// the RTT loop encodes one pass per fade layer / transformed tree, and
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
            .extend(self.scaled_quad_buffer.iter().map(|q| {
                let style = InstanceStyle::from_quad(q);
                let style_id = styles.add_or_get(style);
                CompactInstance::from_quad(q, style_id)
            }));

        let base = buffer
            .append_writer(device)
            .write(queue, &self.compact_instance_buffer);
        (base, self.compact_instance_buffer.len() as u32)
    }

    /// Scales text instances for HiDPI and uploads to the GPU buffer.
    ///
    /// Returns the number of instances uploaded. Clamps to `text_buffer_capacity`
    /// and flags growth if overflow is detected.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn scale_and_upload_text(
        &mut self,
        queue: &wgpu::Queue,
        buffer: &wgpu::Buffer,
        text: &[TextInstance],
    ) -> usize {
        if text.is_empty() {
            return 0;
        }

        let count = self.clamp_text_instances(text.len(), "scale_upload");

        if self.needs_scaling() {
            self.scaled_text_buffer.clear();
            self.scaled_text_buffer
                .extend(text[..count].iter().map(|i| i.scaled(self.scale_factor)));
            queue.write_buffer(buffer, 0, bytemuck::cast_slice(&self.scaled_text_buffer));
        } else {
            queue.write_buffer(buffer, 0, bytemuck::cast_slice(&text[..count]));
        }

        count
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
        assert!(state.queued_text.is_empty());
    }

    #[cfg(feature = "text")]
    #[test]
    fn state_scaled_text_buffer_preallocated() {
        let state = CompositorState::new(800, 600, 1.0);
        assert!(state.scaled_text_buffer.is_empty());
        assert!(state.scaled_text_buffer.capacity() > 0);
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
        let sorted = SortedRenderData::from_items(&quads, vec![]);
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
            position: [0.0, 0.0],
            z_index: 30.0,
            font_size: 16.0,
            line_height: 20.0,
            color: Color::WHITE,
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
            text_scale: 1.0,
            overflow: crate::api::TextOverflow::Clip,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
        }];
        let sorted = SortedRenderData::from_items(&quads, text);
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
            position: [0.0, 0.0],
            z_index: 30.0,
            font_size: 16.0,
            line_height: 20.0,
            color: Color::WHITE,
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
            text_scale: 1.0,
            overflow: crate::api::TextOverflow::Clip,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
        }];
        let sorted = SortedRenderData::from_items(&quads, text);

        // Provide text_ranges for the text batch (index 1: z=10 quad, z=30 text, z=50 quad)
        let mut text_ranges = HashMap::new();
        text_ranges.insert(
            1,
            TextBatchRange {
                plain: Some((0, 5)), // 5 glyphs for "hello"
                styled: None,
                vibrant: None,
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
            position: [0.0, 0.0],
            z_index: 30.0,
            font_size: 16.0,
            line_height: 20.0,
            color: Color::WHITE,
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
            text_scale: 1.0,
            overflow: crate::api::TextOverflow::Clip,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
        }];
        let sorted = SortedRenderData::from_items(&quads, text);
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

        let sorted = SortedRenderData::from_items(&quads, vec![]);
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

        let sorted = SortedRenderData::from_items(&quads, vec![]);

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
    // Plan caching tests
    // =========================================================================

    #[test]
    fn state_plan_dirty_initially() {
        let state = CompositorState::new(800, 600, 1.0);
        assert!(state.plan_dirty);
        assert!(state.cached_plan.is_none());
        assert!(state.cached_plan_type.is_none());
    }

    #[test]
    fn state_invalidate_plan() {
        let mut state = CompositorState::new(800, 600, 1.0);

        // Simulate caching a plan
        state.plan_dirty = false;
        state.cached_plan = Some(RenderPlan::default());
        state.cached_plan_type = Some(CachedPlanType::Simple);

        // Invalidate
        state.invalidate_plan();

        assert!(state.plan_dirty);
        assert!(state.cached_plan.is_none());
        assert!(state.cached_plan_type.is_none());
    }

    #[test]
    fn state_cache_plan() {
        let mut state = CompositorState::new(800, 600, 1.0);

        let plan = RenderPlan::default();
        state.cache_plan(plan, CachedPlanType::Feedback);

        assert!(!state.plan_dirty);
        assert!(state.cached_plan.is_some());
        assert_eq!(state.cached_plan_type, Some(CachedPlanType::Feedback));
    }

    #[test]
    fn state_get_cached_plan_match() {
        let mut state = CompositorState::new(800, 600, 1.0);

        let plan = RenderPlan::default();
        state.cache_plan(plan, CachedPlanType::Backdrop);

        // Should return cached plan for matching type
        assert!(state.get_cached_plan(CachedPlanType::Backdrop).is_some());
    }

    #[test]
    fn state_get_cached_plan_mismatch() {
        let mut state = CompositorState::new(800, 600, 1.0);

        let plan = RenderPlan::default();
        state.cache_plan(plan, CachedPlanType::Backdrop);

        // Should return None for different type
        assert!(state.get_cached_plan(CachedPlanType::Simple).is_none());
        assert!(state.get_cached_plan(CachedPlanType::Feedback).is_none());
    }

    #[test]
    fn state_get_cached_plan_dirty() {
        let mut state = CompositorState::new(800, 600, 1.0);

        let plan = RenderPlan::default();
        state.cache_plan(plan, CachedPlanType::Simple);

        // Mark dirty
        state.plan_dirty = true;

        // Should return None when dirty
        assert!(state.get_cached_plan(CachedPlanType::Simple).is_none());
    }

    #[test]
    fn cached_plan_type_equality() {
        assert_eq!(CachedPlanType::Simple, CachedPlanType::Simple);
        assert_ne!(CachedPlanType::Simple, CachedPlanType::Feedback);
        assert_ne!(CachedPlanType::SolidBackdrop, CachedPlanType::Backdrop);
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
        let sorted = SortedRenderData::from_items(&quads, vec![]);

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
        let sorted = SortedRenderData::from_items(&quads, vec![]);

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
        let sorted = SortedRenderData::from_items(&quads, vec![]);

        // No background quads, threshold should be 0.0
        let threshold = sorted.layer_z_threshold();
        assert_eq!(threshold, 0.0);
    }

    #[cfg(feature = "text")]
    #[test]
    fn render_item_render_layer_quad() {
        use crate::backend::buffers::QuadInstance;

        let quad = QuadInstance::new().layer(RenderLayer::Overlay);
        let item = RenderItem::Quad(quad);

        assert_eq!(item.render_layer(), RenderLayer::Overlay);
    }

    #[cfg(feature = "text")]
    #[test]
    fn render_item_render_layer_text() {
        let text = QueuedText {
            content: "test".to_string(),
            position: [0.0, 0.0],
            z_index: 100.0,
            font_size: 16.0,
            line_height: 20.0,
            color: Color::WHITE,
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
            text_scale: 1.0,
            overflow: crate::api::TextOverflow::Clip,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
        };
        let item = RenderItem::Text(text.clone());
        assert_eq!(item.render_layer(), RenderLayer::Background);

        let fg_text = QueuedText {
            render_layer: RenderLayer::Foreground,
            ..text
        };
        let item = RenderItem::Text(fg_text);
        assert_eq!(item.render_layer(), RenderLayer::Foreground);
    }

    #[cfg(feature = "text")]
    #[test]
    fn text_buffer_capacity_defaults_to_buffer_capacity() {
        let state = CompositorState::with_capacity(800, 600, 1.0, 2048);
        assert_eq!(state.text_buffer_capacity, 2048);
        assert_eq!(
            state.max_text_buffer_capacity,
            DEFAULT_MAX_TEXT_BUFFER_CAPACITY
        );
        assert!(!state.text_buffer_needs_growth);
    }

    #[cfg(feature = "text")]
    #[test]
    fn clamp_text_instances_within_capacity() {
        let mut state = CompositorState::with_capacity(800, 600, 1.0, 1024);
        let count = state.clamp_text_instances(500, "test");
        assert_eq!(count, 500);
        assert!(!state.text_buffer_needs_growth);
    }

    #[cfg(feature = "text")]
    #[test]
    fn clamp_text_instances_at_exact_capacity() {
        let mut state = CompositorState::with_capacity(800, 600, 1.0, 1024);
        let count = state.clamp_text_instances(1024, "test");
        assert_eq!(count, 1024);
        assert!(!state.text_buffer_needs_growth);
    }

    #[cfg(feature = "text")]
    #[test]
    fn clamp_text_instances_overflow_flags_growth() {
        let mut state = CompositorState::with_capacity(800, 600, 1.0, 1024);
        let count = state.clamp_text_instances(2000, "test");
        assert_eq!(count, 1024);
        assert!(state.text_buffer_needs_growth);
    }

    #[cfg(feature = "text")]
    #[test]
    fn clamp_text_instances_records_the_largest_overflow_as_the_growth_target() {
        let mut state = CompositorState::with_capacity(800, 600, 1.0, 1024);
        state.clamp_text_instances(2318, "plain");
        state.clamp_text_instances(1500, "styled");
        assert_eq!(
            state.text_buffer_growth_target, 2318,
            "one frame's growth must cover its hungriest lane, not its last"
        );
    }

    #[cfg(feature = "text")]
    #[test]
    fn clamp_text_instances_at_max_does_not_flag_growth() {
        let mut state = CompositorState::with_capacity(800, 600, 1.0, 1024);
        state.text_buffer_capacity = state.max_text_buffer_capacity;
        let count = state.clamp_text_instances(state.max_text_buffer_capacity + 100, "test");
        assert_eq!(count, state.max_text_buffer_capacity);
        assert!(!state.text_buffer_needs_growth);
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

    /// A TextureQuad injected mid-batch splits the straddled quad batch so
    /// the composite interleaves at its exact z-position — RTT composites
    /// interleave with quads regardless of where batch boundaries fall.
    #[test]
    fn from_quads_texture_quad_injection_z_interleaves() {
        let quads = vec![
            QuadInstance::new()
                .at(0.0, 0.0)
                .size(10.0, 10.0)
                .z(5.0)
                .material(0),
            QuadInstance::new()
                .at(0.0, 0.0)
                .size(10.0, 10.0)
                .z(90.0)
                .material(1),
        ];
        let mut result = SortedRenderData::from_quads(&quads);
        assert_eq!(result.batches.len(), 1, "one z-sorted quad batch");

        // Inject inside the batch's z-span: the batch must split around it.
        result.insert_texture_quad(0, [0.0, 0.0, 10.0, 10.0], 1.0, [0.0; 4], 50.0, [10.0, 10.0]);

        assert_eq!(result.batches.len(), 3);
        assert!(
            matches!(result.batches[0], RenderBatch::Quads { start: 0, count: 1 }),
            "z=5 quad renders below the composite"
        );
        assert!(
            matches!(result.batches[1], RenderBatch::TextureQuad { z_index, .. } if z_index == 50.0),
            "TextureQuad should sort between the two quads"
        );
        assert!(
            matches!(result.batches[2], RenderBatch::Quads { start: 1, count: 1 }),
            "z=90 quad renders above the composite"
        );
    }

    /// A composite whose z lies above a batch's entire span inserts after it
    /// without splitting.
    #[test]
    fn texture_quad_above_batch_span_does_not_split() {
        let quads = vec![
            QuadInstance::new().at(0.0, 0.0).size(10.0, 10.0).z(5.0),
            QuadInstance::new().at(0.0, 0.0).size(10.0, 10.0).z(10.0),
        ];
        let mut result = SortedRenderData::from_quads(&quads);
        result.insert_texture_quad(0, [0.0, 0.0, 10.0, 10.0], 1.0, [0.0; 4], 50.0, [10.0, 10.0]);
        assert_eq!(result.batches.len(), 2);
        assert!(matches!(
            result.batches[0],
            RenderBatch::Quads { start: 0, count: 2 }
        ));
        assert!(matches!(result.batches[1], RenderBatch::TextureQuad { .. }));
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
        let from_items_result = SortedRenderData::from_items(&quads, Vec::new());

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

        let ctx = pollster::block_on(HeadlessContext::new(
            HeadlessConfig::new(64, 64).force_software(true),
        ))
        .expect("acquire GPU device for scale_and_upload growth test");
        let device = ctx.device();
        let queue = ctx.queue();

        // Start with a tiny capacity — the regression required an overflow on
        // the delta path, so `upload_delta` is what runs under the wrapper.
        let mut buffer = InstanceBuffer::new(device, 8, "test_state_grow");
        let mut styles = StyleBuffer::new(device);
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
}

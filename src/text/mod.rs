//! Text rendering with Parley, HarfRust, and Fontique.
//!
//! This module handles:
//! - Font loading and fallback
//! - Text shaping and layout
//! - GPU texture atlas for glyph caching
//! - Automatic HiDPI scaling for crisp text on Retina displays
//! - **Undo/redo** with intelligent command grouping
//!
//! # HiDPI Support
//!
//! The TextRenderer supports HiDPI displays transparently. Set the scale factor
//! once via [`TextRenderer::set_scale_factor`], and text will be rendered at the
//! appropriate resolution while all coordinates remain in logical pixels.
//!
//! ## Important: Both TextRenderer and Compositor Need Scale Factor
//!
//! If you're using text with the compositor, you must set the scale factor on
//! **both** components to ensure consistent scaling:
//!
//! ```ignore
//! // Setup (once, when creating renderers)
//! let scale = window.scale_factor() as f32;
//!
//! // IMPORTANT: Set scale factor on BOTH text renderer and compositor
//! text_renderer.set_scale_factor(scale);
//! compositor.set_scale_factor(scale);
//!
//! // In render loop - work entirely in logical coordinates
//! let buffer = text_renderer.create_buffer("Hello", 16.0, 24.0);  // logical font size
//! let instances = text_renderer.prepare_buffer(&buffer, ..., [24.0, 50.0], ...);  // logical position
//! // instances are in logical coordinates, compositor handles scaling
//! ```
//!
//! If you forget to set the scale factor on either component, text or shapes
//! will appear at the wrong size on HiDPI displays.
//!
//! # Undo/Redo
//!
//! Enable undo support on a [`TextField`] with [`TextField::with_undo()`]:
//!
//! ```rust
//! use lumina::text::TextField;
//!
//! let mut field = TextField::new("Hello").with_undo(100);
//! field.set_cursor(5);
//!
//! field.insert_text(" World");
//! assert_eq!(field.text(), "Hello World");
//!
//! field.undo();
//! assert_eq!(field.text(), "Hello");
//!
//! field.redo();
//! assert_eq!(field.text(), "Hello World");
//! ```
//!
//! For lower-level control, use [`UndoManager`] with [`EditCommand`] directly.
//!
//! # SDF Text (feature: `text-sdf`)
//!
//! When the `text-sdf` feature is enabled, this module also provides SDF-based
//! text rendering for resolution-independent text that scales without blur.
//! See `SdfAtlas` for details.

mod atlas;
pub(crate) mod bidi;
mod clipboard;
mod color_atlas;
#[cfg(feature = "color-fonts")]
pub(crate) mod colr;
mod commands;
mod contrast;
mod dilation;
mod document;
mod fallback;
mod field;
mod hinting;
pub(crate) mod instance_cache;
mod raster_placement;
mod rasterizer;
mod renderer;
mod rope;
mod selection;
mod selection_set;
pub(crate) mod shelf_packer;
mod shortcuts;
pub(crate) mod size;
pub(crate) mod snap;
pub(crate) mod spans;
mod style;
mod transform;
mod undo;

#[cfg(feature = "text-sdf")]
mod sdf_atlas;

/// The most glyphs one logical desktop screen shows: a 1920 × 1080 logical
/// viewport (e.g. a 4K display at 2× HiDPI or 1080p at 1×) filled with 12 px
/// text, whose advance averages 7 px and whose lines are 16 px apart, holds
/// 274 columns of 67 lines (18,358 glyphs).
///
/// The text caches keep this many glyphs' worth of runs the frame no longer
/// draws, so a screen of text that leaves (a page scrolled past, a closed
/// panel, the route navigated away from) draws again without being remade.
/// Runs the current frame draws are always kept regardless of this budget.
const SCREEN_GLYPHS: usize = (1920 / 7) * (1080 / 16);

#[cfg(feature = "text-sdf")]
mod sdf_generator;

// Re-exports
pub use atlas::{
    AtlasError, AtlasGlyph, AtlasStats, FontId, GlyphAtlas, GlyphKey, GlyphLocation, GlyphPlacement,
};
pub(crate) use bidi::PhysicalAlign;
pub use clipboard::{EditableText, TextClipboard};
pub use color_atlas::ColorGlyphAtlas;
pub use commands::{DeleteText, EditCommand, InsertText, ReplaceSelection};
pub use contrast::GlyphContrast;
pub use dilation::GlyphDilation;
pub use document::{DocumentBuffer, LineEnding, TextEdit};
pub use fallback::{
    CssFetch, FallbackEngine, FallbackResolver, FetchFailure, FetchPlan, FontFetch, FontSlice,
    FontSliceManifest,
};
pub use field::TextField;
pub use hinting::GlyphHinting;
pub use instance_cache::TextInstanceCacheStats;
pub use raster_placement::{MAX_PEN_PX, MAX_RASTER_PX_PER_EM};
pub(crate) use renderer::Ellipsize;
pub use renderer::{
    BufferCacheStats, CursorAffinity, ShapedGlyphInfo, TextBuffer, TextCursor, TextPrepareOptions,
    TextRenderer, TextRun, TextSelection,
};
pub use rope::{EditDelta, RopeChunks, RopeSnapshot, TextPosition, TextRope, TextSummary};
pub use selection::{
    SelectionGranularity, expand_selection, find_line_boundaries, find_paragraph_boundaries,
    find_word_boundaries, grapheme_at, line_end, line_start, next_grapheme, next_word,
    prev_grapheme, prev_word,
};
pub use selection_set::{SelectionRange, SelectionSet};
pub use shortcuts::{
    TextEditAction, base_movement_action, is_selection_action, match_text_edit_action,
};
pub use style::TextStyle;
pub use transform::TextTransform;
pub use undo::{DEFAULT_GROUP_TIMEOUT_MS, DEFAULT_MAX_HISTORY, UndoManager};

#[cfg(feature = "text-sdf")]
pub use sdf_atlas::{SdfAtlas, SdfAtlasError, SdfCacheKey, SdfGlyphLocation, SdfGlyphMetrics};

#[cfg(feature = "text-sdf")]
pub use sdf_generator::{GeneratedSdfGlyph, GlyphPlaneBounds, SdfGenerator, SdfGeneratorConfig};
